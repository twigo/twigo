//! The store's index (ARCHITECTURE 5.3): the whole catalogue in one document, each extension with
//! its own text, logo and examples, which `twigo-extension index` writes and Twigo reads. A reader
//! ignores what it does not know, since an older Twigo reads a newer one.

use std::collections::BTreeMap;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Index {
    pub extensions: Vec<Entry>,
}

/// One extension, as the index holds it and as Twigo keeps one it installed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Its folder's name.
    pub name: String,
    /// The text of its `extension.yaml`.
    pub extension: String,
    /// The text of its `icon.svg`.
    pub icon: Option<String>,
    #[serde(default)]
    pub examples: Vec<Example>,
}

/// What Twigo would have in hand for one object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Example {
    pub object: Json,
    /// The row's cells by their column's name, in the columns' order.
    #[serde(default)]
    pub cells: IndexMap<String, Json>,
    /// What each of the kind's `reads` found, by its name.
    #[serde(default)]
    pub lists: BTreeMap<String, Vec<Json>>,
    pub now: Option<jiff::Timestamp>,
}
