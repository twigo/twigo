//! The schemas of a tool as a client lists them: what schemars writes for a
//! Rust type, less what neither a model nor a validator gains from. A client
//! puts a tool's input schema in the model's context, and an output schema
//! only checks the result.

use std::sync::Arc;

use rmcp::model::JsonObject;
use rmcp::schemars::generate::SchemaSettings;
use rmcp::schemars::transform::RecursiveTransform;
use rmcp::schemars::{JsonSchema, Schema};
use serde_json::Value;

/// The schema of a tool's arguments. A field the agent may leave out is left
/// out of the schema's `required`, so it is not also a union with `null`.
pub(crate) fn input<T: JsonSchema>() -> Arc<JsonObject> {
    schema::<T>(settings(true))
}

/// The schema of a tool's result, which keeps each `null` a result may hold
/// and describes what the type serializes as.
pub(crate) fn output<T: JsonSchema>() -> Arc<JsonObject> {
    schema::<T>(settings(false).for_serialize())
}

fn settings(input: bool) -> SchemaSettings {
    SchemaSettings::draft2020_12()
        .with(|settings| settings.meta_schema = None)
        .with_transform(root_without_names)
        .with_transform(RecursiveTransform(move |schema: &mut Schema| {
            node(schema, input);
        }))
}

fn schema<T: JsonSchema>(settings: SchemaSettings) -> Arc<JsonObject> {
    let Value::Object(schema) = Value::from(settings.into_generator().into_root_schema_for::<T>())
    else {
        unreachable!("the schema of a tool's arguments or result is an object");
    };
    Arc::new(schema)
}

/// The root's `title` and `description`, which rmcp's own schemas leave out
/// too, and the `description` of each type in `$defs`.
fn root_without_names(root: &mut Schema) {
    let Some(root) = root.as_object_mut() else {
        return;
    };
    root.remove("title");
    root.remove("description");
    if let Some(Value::Object(definitions)) = root.get_mut("$defs") {
        for definition in definitions.values_mut().filter_map(Value::as_object_mut) {
            definition.remove("description");
        }
    }
}

fn node(schema: &mut Schema, input: bool) {
    let Some(schema) = schema.as_object_mut() else {
        return;
    };
    schema.remove("default");
    if schema.get("format").is_some_and(is_numeric_format) {
        schema.remove("format");
    }
    if let Some(Value::String(description)) = schema.get_mut("description") {
        *description = description.replace('\n', " ");
    }
    if input {
        without_null(schema);
    }
}

/// A numeric type's `format`, which is no format a validator knows: schemars
/// writes `uint32` for a `u32`.
fn is_numeric_format(format: &Value) -> bool {
    format.as_str().is_some_and(|format| {
        ["uint", "int", "float", "double"]
            .iter()
            .any(|prefix| format.starts_with(prefix))
    })
}

/// `["string", "null"]` as `"string"`, and `anyOf: [X, {"type": "null"}]` as
/// `X`'s own keywords.
fn without_null(schema: &mut JsonObject) {
    if let Some(Value::Array(types)) = schema.get_mut("type") {
        types.retain(|name| name != "null");
        if types.len() == 1 {
            let only = types.remove(0);
            schema.insert("type".to_owned(), only);
        }
    }
    let Some(Value::Array(branches)) = schema.get_mut("anyOf") else {
        return;
    };
    branches.retain(|branch| branch.get("type") != Some(&Value::from("null")));
    if let [Value::Object(only)] = &mut branches[..] {
        let only = std::mem::take(only);
        schema.remove("anyOf");
        schema.extend(only);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn slimmed(source: Value, input: bool) -> Value {
        let mut schema = Schema::try_from(source).unwrap();
        for mut transform in settings(input).transforms {
            transform.transform(&mut schema);
        }
        schema.into()
    }

    #[test]
    fn a_schema_loses_its_names_defaults_numeric_formats_and_line_breaks() {
        let schema = slimmed(
            json!({
                "title": "ListArgs",
                "description": "What `list` takes.",
                "type": "object",
                "properties": {
                    "limit": {
                        "default": null,
                        "description": "How many\nat most.",
                        "format": "uint32",
                        "minimum": 1,
                        "type": "integer"
                    },
                    "at": {"format": "date-time", "type": "string"},
                    "default": {"type": "boolean"}
                }
            }),
            true,
        );
        assert_eq!(
            schema,
            json!({
                "type": "object",
                "properties": {
                    "limit": {"description": "How many at most.", "minimum": 1, "type": "integer"},
                    "at": {"format": "date-time", "type": "string"},
                    "default": {"type": "boolean"}
                }
            })
        );
    }

    #[test]
    fn the_description_of_a_type_goes_and_the_descriptions_of_its_fields_stay() {
        let schema = slimmed(
            json!({
                "$defs": {
                    "Mode": {"description": "How much it lets through.", "type": "string"},
                    "Header": {
                        "description": "What every result starts with.",
                        "type": "object",
                        "properties": {"mode": {"$ref": "#/$defs/Mode", "description": "Its mode."}}
                    }
                },
                "properties": {"header": {"$ref": "#/$defs/Header"}}
            }),
            false,
        );
        assert_eq!(
            schema,
            json!({
                "$defs": {
                    "Mode": {"type": "string"},
                    "Header": {
                        "type": "object",
                        "properties": {"mode": {"$ref": "#/$defs/Mode", "description": "Its mode."}}
                    }
                },
                "properties": {"header": {"$ref": "#/$defs/Header"}}
            })
        );
    }

    #[test]
    fn an_argument_that_may_be_left_out_is_no_union_with_null_but_a_result_keeps_its_null() {
        let source = json!({
            "properties": {
                "namespace": {"type": ["string", "null"]},
                "level": {
                    "anyOf": [{"$ref": "#/$defs/Level"}, {"type": "null"}],
                    "description": "Only these."
                },
                "either": {"type": ["string", "integer", "null"]},
                "many": {"anyOf": [{"type": "string"}, {"type": "integer"}, {"type": "null"}]}
            }
        });
        assert_eq!(
            slimmed(source.clone(), true),
            json!({
                "properties": {
                    "namespace": {"type": "string"},
                    "level": {"$ref": "#/$defs/Level", "description": "Only these."},
                    "either": {"type": ["string", "integer"]},
                    "many": {"anyOf": [{"type": "string"}, {"type": "integer"}]}
                }
            })
        );
        assert_eq!(slimmed(source.clone(), false), source);
    }

    #[test]
    fn the_schemas_inside_every_keyword_that_holds_one_are_slimmed_too() {
        let schema = slimmed(
            json!({
                "properties": {
                    "rows": {"items": {"properties": {"n": {"format": "uint64", "type": "integer"}}}},
                    "granted": {"oneOf": [{"const": "all", "description": "Every\nnamespace."}]},
                    "labels": {"patternProperties": {"^x-": {"format": "int32", "type": "integer"}}},
                    "other": {"not": {"format": "float", "type": "number"}}
                }
            }),
            false,
        );
        assert_eq!(
            schema,
            json!({
                "properties": {
                    "rows": {"items": {"properties": {"n": {"type": "integer"}}}},
                    "granted": {"oneOf": [{"const": "all", "description": "Every namespace."}]},
                    "labels": {"patternProperties": {"^x-": {"type": "integer"}}},
                    "other": {"not": {"type": "number"}}
                }
            })
        );
    }
}
