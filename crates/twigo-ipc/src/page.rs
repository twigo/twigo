use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The page a webview window shows now, which a reload replaces with
/// another. Over Tauri, the page asks for its id once, before any other
/// command, and names it in the `twigo-page` header of each, so that a
/// command sent before a reload never lands in the page after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
pub struct PageId(pub u64);

impl PageId {
    /// The command that answers the id of the page the window shows now,
    /// Tauri's own beside those of [`commands!`](crate::commands).
    pub const COMMAND: &str = "page_id";
    /// The header of an invoke that names the page it comes from.
    pub const HEADER: &str = "twigo-page";
}

/// The header of an invoke that numbers it among the commands of its page,
/// from 1, so that the shell runs each once, however often a transport sends
/// it.
pub const SEND_HEADER: &str = "twigo-send";
