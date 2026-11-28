use serde::{Deserialize, Serialize};

/// Names a kind of the cluster a space reaches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SchemaQuery {
    pub space: String,
    /// Empty for the core group.
    pub group: String,
    pub version: String,
    pub kind: String,
}
