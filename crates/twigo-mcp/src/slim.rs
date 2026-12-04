//! The schemas of a tool as a client lists them: what schemars writes for a
//! Rust type, less what neither a model nor a validator gains from. A client
//! puts a tool's input schema in the model's context, and an output schema
//! only checks the result.

use rmcp::model::JsonObject;
use serde_json::Value;

/// Slims the schema of a tool's arguments. A field the agent may leave out
/// is left out of the schema's `required`, so it is not also a union with
/// `null`.
pub(crate) fn input(schema: &mut JsonObject) {
    schema.remove("$schema");
    node(schema, true);
}

/// Slims the schema of a tool's result, which keeps each `null` a result may
/// hold.
pub(crate) fn output(schema: &mut JsonObject) {
    schema.remove("$schema");
    node(schema, false);
}

fn node(schema: &mut JsonObject, input: bool) {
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
    for (keyword, value) in schema.iter_mut() {
        match (keyword.as_str(), value) {
            ("properties", Value::Object(properties)) => {
                for property in properties.values_mut().filter_map(Value::as_object_mut) {
                    node(property, input);
                }
            }
            ("$defs", Value::Object(definitions)) => {
                for definition in definitions.values_mut().filter_map(Value::as_object_mut) {
                    definition.remove("description");
                    node(definition, input);
                }
            }
            ("items" | "additionalProperties", Value::Object(inner)) => node(inner, input),
            ("anyOf" | "oneOf" | "allOf", Value::Array(branches)) => {
                for branch in branches.iter_mut().filter_map(Value::as_object_mut) {
                    node(branch, input);
                }
            }
            _ => {}
        }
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

    fn object(value: Value) -> JsonObject {
        let Value::Object(object) = value else {
            panic!("an object");
        };
        object
    }

    #[test]
    fn a_schema_loses_its_dialect_defaults_numeric_formats_and_line_breaks() {
        let mut schema = object(json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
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
        }));
        input(&mut schema);
        assert_eq!(
            Value::Object(schema),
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
        let mut schema = object(json!({
            "$defs": {
                "Mode": {"description": "How much it lets through.", "type": "string"},
                "Header": {
                    "description": "What every result starts with.",
                    "type": "object",
                    "properties": {"mode": {"$ref": "#/$defs/Mode", "description": "Its mode."}}
                }
            },
            "properties": {"header": {"$ref": "#/$defs/Header"}}
        }));
        output(&mut schema);
        assert_eq!(
            Value::Object(schema),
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
        let mut arguments = object(source.clone());
        input(&mut arguments);
        assert_eq!(
            Value::Object(arguments),
            json!({
                "properties": {
                    "namespace": {"type": "string"},
                    "level": {"$ref": "#/$defs/Level", "description": "Only these."},
                    "either": {"type": ["string", "integer"]},
                    "many": {"anyOf": [{"type": "string"}, {"type": "integer"}]}
                }
            })
        );

        let mut result = object(source.clone());
        output(&mut result);
        assert_eq!(Value::Object(result), source);
    }

    #[test]
    fn the_schemas_inside_items_and_alternatives_are_slimmed_too() {
        let mut schema = object(json!({
            "properties": {
                "rows": {"items": {"properties": {"n": {"format": "uint64", "type": "integer"}}}},
                "granted": {"oneOf": [{"const": "all", "description": "Every\nnamespace."}]}
            }
        }));
        output(&mut schema);
        assert_eq!(
            Value::Object(schema),
            json!({
                "properties": {
                    "rows": {"items": {"properties": {"n": {"type": "integer"}}}},
                    "granted": {"oneOf": [{"const": "all", "description": "Every namespace."}]}
                }
            })
        );
    }
}
