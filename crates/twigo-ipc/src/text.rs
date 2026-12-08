use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Indexes a text in UTF-16 code units from its start, as the editor's
/// model counts (`getPositionAt`); `end` is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct TextRange {
    pub start: u32,
    pub end: u32,
}
