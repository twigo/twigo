//! The MCP clients a person connected and their grants (ARCHITECTURE 6.4,
//! 6.6): what the window lists and changes, the snippets that connect an
//! agent to Twigo, and what a page hears of the agents.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::Space;

/// The namespaces a grant reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Namespaces {
    /// Every namespace, and what is in none.
    All,
    Only(BTreeSet<String>),
}

impl Namespaces {
    /// Whether a grant on these reads what is in `namespace`, or with none
    /// what is in no namespace or in every one.
    pub fn read(&self, namespace: Option<&str>) -> bool {
        match (self, namespace) {
            (Namespaces::All, _) => true,
            (Namespaces::Only(namespaces), Some(namespace)) => namespaces.contains(namespace),
            (Namespaces::Only(_), None) => false,
        }
    }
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

/// The person's Not now to the ask of the MCP client `client` for `context`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DismissMcpAsk {
    pub client: String,
    pub context: String,
}

/// What a page hears of the agents connected to Twigo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "event",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AgentEvent {
    /// The client `client`, which the person named `label`, asked to read a
    /// context it has no grant on, at `at`, in milliseconds since the epoch:
    /// once a minute at most for one client and context.
    Asked {
        client: String,
        label: String,
        context: String,
        at: i64,
    },
    /// A client was made or forgotten, a grant given or withdrawn, a call
    /// found a grant whose context moved to another cluster, told before
    /// that call's ask, or a call's requests wrote a grant's last use, so
    /// what `mcp_clients` answers may have changed.
    Changed,
    /// The person answered the ask of the client `client` for `context` with
    /// Not now on a page, so every page puts it away.
    Dismissed { client: String, context: String },
    /// The agent of the client the person named `label` opened `address`, an
    /// editor of `space`, the space of the context it read, which Twigo found
    /// or opened: told to the page that had the focus last, else to one other
    /// page.
    Open {
        space: Space,
        address: String,
        label: String,
    },
}
