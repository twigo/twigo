//! The MCP clients a person connected and their grants (ARCHITECTURE 6.4,
//! 6.6): what the window lists and changes, and the snippets that connect
//! an agent to Twigo.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The namespaces a grant reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Namespaces {
    /// Every namespace, and what is in none.
    All,
    Only(BTreeSet<String>),
}

/// An MCP client the person connected, as `mcp_clients` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct McpClient {
    /// What its launch command carries.
    pub id: String,
    /// What the person named it.
    pub label: String,
    /// When it was made, in milliseconds since the epoch.
    pub made: i64,
    /// By the name of the context each is on.
    pub grants: Vec<McpGrant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct McpGrant {
    pub context: String,
    pub namespaces: Namespaces,
    /// Whether it reads the pods' logs.
    pub logs: bool,
    /// When it last let a request through, as last written, in milliseconds
    /// since the epoch.
    pub used: Option<i64>,
    pub holds: GrantHolds,
}

/// Whether a grant lets its client read now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum GrantHolds {
    /// The context's clients reach the cluster it was given on.
    Holds,
    /// The context names another cluster now, or one Twigo cannot build
    /// clients for.
    Moved,
    /// No source lists the context.
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct MakeMcpClient {
    pub label: String,
}

/// A client just made, with what connects each agent to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct McpClientMade {
    pub id: String,
    pub snippets: Vec<McpSnippet>,
}

/// How a person connects one agent: exact, as pasted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct McpSnippet {
    /// The agents it connects: `Claude Code`.
    pub agent: String,
    pub place: SnippetPlace,
    pub text: String,
}

/// Where a snippet goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SnippetPlace {
    /// A command, run once in a terminal.
    Terminal,
    /// JSON for the file at `path`, merged with what the file holds.
    File { path: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct WithdrawMcpGrant {
    pub client: String,
    pub context: String,
}
