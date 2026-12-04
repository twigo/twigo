//! What a command's channel carries to its page: each message as JSON, or a
//! terminal's output as bytes a transport sends as they are.

use std::fmt;

use serde::Serialize;
use ts_rs::{Config, TS};

/// A message as a transport sends it. `Debug` prints sizes, as a message may
/// hold a secret's value or a terminal's output.
#[derive(Clone, PartialEq, Eq)]
pub enum Frame {
    Json(String),
    Raw(Vec<u8>),
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(text) => write!(f, "Json({} bytes)", text.len()),
            Self::Raw(bytes) => write!(f, "Raw({} bytes)", bytes.len()),
        }
    }
}

/// What a command's channel carries, which frames itself.
pub trait Message: TS + Send + 'static {
    /// Whether a command with this message opens a channel.
    const CHANNEL: bool = true;

    fn frame(self) -> serde_json::Result<Frame>;
}

impl<T: Serialize + TS + Send + 'static> Message for T {
    fn frame(self) -> serde_json::Result<Frame> {
        serde_json::to_string(&self).map(Frame::Json)
    }
}

/// The message of a command with no channel, which never has one to send;
/// TypeScript reads it as `null`.
#[derive(Debug)]
pub enum NoChannel {}

impl Message for NoChannel {
    const CHANNEL: bool = false;

    fn frame(self) -> serde_json::Result<Frame> {
        match self {}
    }
}

impl TS for NoChannel {
    type WithoutGenerics = Self;
    type OptionInnerType = Self;

    fn name(_: &Config) -> String {
        "null".to_owned()
    }

    fn inline(cfg: &Config) -> String {
        Self::name(cfg)
    }
}
