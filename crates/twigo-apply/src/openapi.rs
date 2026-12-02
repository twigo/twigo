//! The OpenAPI v3 document of one group/version (ARCHITECTURE 3.6), read as
//! the JSON Schema of a kind for the YAML editor ([`Document::json_schema`])
//! or as the shapes the server merges a kind by ([`Document::shape`]).
//!
//! # Memory
//!
//! A [`Document`] keeps only the schemas of its `components`, not the paths,
//! which make 58 % of the bytes of `apis/apps/v1` and 72 % of `api/v1` (kind
//! 1.37, 2026-11-08), and whoever loads one drops it when its answer is made:
//! the core's memory budget (ARCHITECTURE 3.8) has no room for the documents
//! of every group/version a person has edited.

mod schema;
mod shape;
#[cfg(test)]
mod tests;

use serde::Deserialize;
use serde_json::{Map, Value};

pub use shape::{ListType, Node};

/// The schemas of one group/version's OpenAPI v3 document.
#[derive(Debug)]
pub struct Document {
    pub(crate) schemas: Map<String, Value>,
}

#[derive(Deserialize)]
struct Whole {
    #[serde(default)]
    components: Components,
}

#[derive(Default, Deserialize)]
struct Components {
    #[serde(default)]
    schemas: Map<String, Value>,
}

impl Document {
    /// The document the JSON `document` holds.
    pub fn parse(document: &[u8]) -> Result<Self, serde_json::Error> {
        let whole: Whole = serde_json::from_slice(document)?;
        Ok(Self {
            schemas: whole.components.schemas,
        })
    }

    /// The JSON Schema (draft-07) of a kind for the YAML editor, or `None`
    /// when the document has no such kind. The kind is the root, `apiVersion`
    /// and `kind` are held to its values, and the definitions it reaches
    /// come under `definitions`. `group` is empty for the core group.
    pub fn json_schema(&self, group: &str, version: &str, kind: &str) -> Option<String> {
        schema::of(self, group, version, kind)
    }

    /// A cursor at the kind's root, or `None` when the document has no such
    /// kind. `group` is empty for the core group.
    pub fn shape(&self, group: &str, version: &str, kind: &str) -> Option<Node<'_>> {
        let (_, root) = self.kind(group, version, kind)?;
        Some(Node::definition(self, root))
    }

    /// The definition that declares the kind, by `x-kubernetes-group-version-kind`.
    fn kind(&self, group: &str, version: &str, kind: &str) -> Option<(&str, &Map<String, Value>)> {
        self.schemas
            .iter()
            .filter_map(|(name, schema)| Some((name.as_str(), schema.as_object()?)))
            .find(|(_, schema)| declares(schema, group, version, kind))
    }
}

fn declares(schema: &Map<String, Value>, group: &str, version: &str, kind: &str) -> bool {
    let named = |entry: &Value, field: &str, wanted: &str| entry[field].as_str() == Some(wanted);
    schema
        .get("x-kubernetes-group-version-kind")
        .and_then(Value::as_array)
        .is_some_and(|kinds| {
            kinds.iter().any(|entry| {
                named(entry, "group", group)
                    && named(entry, "version", version)
                    && named(entry, "kind", kind)
            })
        })
}
