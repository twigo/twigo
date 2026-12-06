//! A kind's JSON Schema one node at a time, as an agent walks it by a
//! path of field names: a whole kind's schema is several times what one
//! answer of an MCP client holds.

use serde_json::{Map, Value};
use twigo_ipc::IpcError;
use twigo_ipc::mcp::SchemaField;

use super::invalid;

/// A node of a kind's JSON Schema: its type, its definition, its
/// description and its own fields.
pub(super) struct Node {
    pub kind: String,
    pub definition: Option<String>,
    pub description: Option<String>,
    pub fields: Vec<SchemaField>,
}

/// What a field holds, past an array's items and a map's values.
struct Shape<'a> {
    kind: String,
    definition: Option<&'a str>,
    /// The schema whose properties are its fields, where it has any.
    fields: Option<&'a Map<String, Value>>,
}

/// The node at `path` of the JSON Schema `root`, which holds the definitions
/// it reaches under `definitions`: the root where `path` is none, else the
/// field its names reach from the root, joined by dots, an array's items and
/// a map's values read past it.
pub(super) fn node(root: &Map<String, Value>, path: Option<&str>) -> Result<Node, IpcError> {
    let none = Map::new();
    let walk = Walk {
        definitions: root
            .get("definitions")
            .and_then(Value::as_object)
            .unwrap_or(&none),
    };
    let mut shape = Shape {
        kind: "object".to_owned(),
        definition: None,
        fields: Some(root),
    };
    let mut description = text(root, "description");
    for (index, name) in path
        .into_iter()
        .flat_map(|path| path.split('.'))
        .enumerate()
    {
        let at = index + 1;
        let Some(fields) = shape.fields else {
            return Err(invalid(format!(
                "name {at} of `path` reads into a field that holds no fields"
            )));
        };
        let field = fields
            .get("properties")
            .and_then(|properties| properties.get(name))
            .and_then(Value::as_object)
            .ok_or_else(|| {
                let of = if index == 0 {
                    "the kind"
                } else {
                    "the field before it"
                };
                invalid(format!("name {at} of `path` is no field of {of}"))
            })?;
        let (_, followed) = walk.follow(field);
        description = text(field, "description").or_else(|| text(followed, "description"));
        shape = walk.shape(field);
    }
    Ok(Node {
        kind: shape.kind,
        definition: shape.definition.map(short),
        description,
        fields: shape
            .fields
            .map(|fields| walk.fields(fields))
            .unwrap_or_default(),
    })
}

struct Walk<'a> {
    definitions: &'a Map<String, Value>,
}

impl<'a> Walk<'a> {
    /// The definition `schema` refers to, by its name, else `schema` itself.
    fn follow(&self, schema: &'a Map<String, Value>) -> (Option<&'a str>, &'a Map<String, Value>) {
        let name = schema
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|reference| reference.strip_prefix("#/definitions/"));
        match name.and_then(|name| Some((name, self.definitions.get(name)?.as_object()?))) {
            Some((name, definition)) => (Some(name), definition),
            None => (None, schema),
        }
    }

    fn shape(&self, schema: &'a Map<String, Value>) -> Shape<'a> {
        let (definition, schema) = self.follow(schema);
        let inner = |field: &str, words: &str| {
            let inner = self.shape(schema.get(field)?.as_object()?);
            Some(Shape {
                kind: format!("{words} {}", inner.kind),
                ..inner
            })
        };
        let typed = |kind: String| Shape {
            kind,
            definition,
            fields: None,
        };
        match schema.get("type").and_then(Value::as_str) {
            Some("array") => {
                inner("items", "array of").unwrap_or_else(|| typed("array".to_owned()))
            }
            Some("object") | None if has_properties(schema) => Shape {
                kind: "object".to_owned(),
                definition,
                fields: Some(schema),
            },
            Some("object") => inner("additionalProperties", "map of")
                .unwrap_or_else(|| typed("object".to_owned())),
            Some(kind) => typed(match text(schema, "format") {
                Some(format) => format!("{kind} ({format})"),
                None => kind.to_owned(),
            }),
            None => typed(alternatives(schema).unwrap_or_else(|| "any".to_owned())),
        }
    }

    fn fields(&self, schema: &Map<String, Value>) -> Vec<SchemaField> {
        let required: Vec<&str> = schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        schema
            .get("properties")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(name, field)| {
                let field = field.as_object()?;
                let (_, followed) = self.follow(field);
                let shape = self.shape(field);
                Some(SchemaField {
                    name: name.clone(),
                    r#type: shape.kind,
                    definition: shape.definition.map(short),
                    description: text(field, "description")
                        .or_else(|| text(followed, "description")),
                    required: required.contains(&name.as_str()),
                    nested: shape.fields.is_some(),
                })
            })
            .collect()
    }
}

fn has_properties(schema: &Map<String, Value>) -> bool {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .is_some_and(|properties| !properties.is_empty())
}

/// The types an `anyOf` or a `oneOf` allows: `integer or string`.
fn alternatives(schema: &Map<String, Value>) -> Option<String> {
    let members = ["anyOf", "oneOf"]
        .into_iter()
        .find_map(|keyword| schema.get(keyword)?.as_array())?;
    let kinds: Vec<&str> = members
        .iter()
        .filter_map(|member| member.get("type")?.as_str())
        .collect();
    (!kinds.is_empty()).then(|| kinds.join(" or "))
}

fn text(schema: &Map<String, Value>, keyword: &str) -> Option<String> {
    schema
        .get(keyword)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// A definition's name past its package: `PodSpec` of
/// `io.k8s.api.core.v1.PodSpec`.
fn short(definition: &str) -> String {
    definition
        .rsplit_once('.')
        .map_or(definition, |(_, name)| name)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use twigo_apply::openapi::Document;
    use twigo_ipc::ErrorCode;

    use super::*;

    const APPS: &[u8] =
        include_bytes!("../../../twigo-apply/tests/fixtures/openapi/apis-apps-v1.json");
    const KWOK: &[u8] = include_bytes!(
        "../../../twigo-apply/tests/fixtures/openapi/apis-kwok.x-k8s.io-v1alpha1.json"
    );
    const MOST: usize = 24_000;

    fn kinds(document: &[u8]) -> Vec<(String, String, String)> {
        let whole: Value = serde_json::from_slice(document).unwrap();
        let mut kinds: Vec<(String, String, String)> = whole["components"]["schemas"]
            .as_object()
            .unwrap()
            .values()
            .filter_map(|schema| schema["x-kubernetes-group-version-kind"].as_array())
            .flatten()
            .map(|kind| {
                let part = |name: &str| kind[name].as_str().unwrap().to_owned();
                (part("group"), part("version"), part("kind"))
            })
            .collect();
        kinds.sort();
        kinds.dedup();
        kinds
    }

    #[test]
    fn every_node_of_every_kind_of_the_fixtures_is_a_small_answer() {
        let mut nodes = 0;
        for fixture in [APPS, KWOK] {
            let document = Document::parse(fixture).unwrap();
            for (group, version, kind) in kinds(fixture) {
                let schema = document.json_schema(&group, &version, &kind).unwrap();
                let root: Map<String, Value> = serde_json::from_str(&schema).unwrap();
                let mut paths = vec![String::new()];
                while let Some(path) = paths.pop() {
                    let node = node(&root, (!path.is_empty()).then_some(&*path)).unwrap();
                    let answer = serde_json::to_string(&(
                        &path,
                        &node.kind,
                        &node.definition,
                        &node.description,
                        &node.fields,
                    ))
                    .unwrap();
                    assert!(answer.len() < MOST, "{kind} {path}: {}", answer.len());
                    nodes += 1;
                    paths.extend(
                        node.fields
                            .iter()
                            .filter(|field| field.nested)
                            .map(|field| match path.as_str() {
                                "" => field.name.clone(),
                                path => format!("{path}.{}", field.name),
                            }),
                    );
                }
            }
        }
        assert!(nodes > 1_000, "{nodes}");
    }

    #[test]
    fn a_path_reads_past_a_map_s_values_as_past_an_array_s_items() {
        let document = Document::parse(KWOK).unwrap();
        let schema = document
            .json_schema("kwok.x-k8s.io", "v1alpha1", "ResourceUsage")
            .unwrap();
        let root: Map<String, Value> = serde_json::from_str(&schema).unwrap();
        let field = |path: &str, name: &str| {
            let node = node(&root, Some(path)).unwrap();
            let field = node.fields.into_iter().find(|field| field.name == name);
            let field = field.unwrap();
            (field.r#type, field.nested)
        };

        assert_eq!(
            field("spec.usages", "usage"),
            ("map of object".to_owned(), true)
        );
        let values = node(&root, Some("spec.usages.usage")).unwrap();
        assert_eq!(values.kind, "map of object");
        let names: Vec<&str> = values
            .fields
            .iter()
            .map(|field| field.name.as_str())
            .collect();
        assert_eq!(names, ["expression", "value"]);
        let expression = node(&root, Some("spec.usages.usage.expression")).unwrap();
        assert_eq!(expression.kind, "string");

        assert_eq!(
            field("metadata", "labels"),
            ("map of string".to_owned(), false)
        );
        let label = node(&root, Some("metadata.labels.app")).err().unwrap();
        assert_eq!(label.code, ErrorCode::McpInvalidArgument);
    }
}
