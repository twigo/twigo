//! The MCP clients a person connected and their grants (ARCHITECTURE 6.4,
//! 6.6): what the window lists and changes, the snippets that connect an
//! agent to Twigo, and what a page hears of the agents.

use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::mcp::Health;
use crate::{Gvr, Space};

/// The namespaces a grant reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Namespaces {
    /// Every namespace, and the kinds that live in none, such as nodes.
    All,
    /// Only these, and no kind that lives in no namespace.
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

/// The MCP client `client` on `context`: its grant there, which the person
/// withdraws, or its ask for it, which the person answers with Not now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct McpClientContext {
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
    /// A client was made or forgotten, a grant given or withdrawn, a grant's
    /// last use moved, or the catalog's contexts changed, which can move a
    /// granted context to another cluster or back, so what `mcp_clients`
    /// answers may have changed.
    Changed,
    /// The ask of the client `client` for `context` ended, so every page puts
    /// it away: the person answered it with Not now on a page, or gave its
    /// grant, or forgot the client, or the client's grant holds again, as the
    /// context reaches the cluster it was given on once more.
    Dismissed { client: String, context: String },
    /// The agent of the client the person named `label` opened `opening`, an
    /// editor of `space`, the space of the context it read, which Twigo found
    /// or opened: told to the page that had the focus last, else to one other
    /// page.
    Open {
        space: Space,
        opening: Opening,
        label: String,
    },
}

/// What an agent opens in Twigo's window: the kind of editor and its fields,
/// which the page writes as the address of that kind (ARCHITECTURE 4.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Opening {
    /// One object, in no namespace where `namespace` is none.
    Object {
        gvr: Gvr,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        namespace: Option<String>,
        name: String,
    },
    /// A kind's table.
    List {
        gvr: Gvr,
        #[serde(flatten)]
        #[ts(flatten)]
        filters: ListFilters,
    },
    /// The logs of a pod, or of a workload's pods.
    Logs {
        gvr: Gvr,
        namespace: String,
        name: String,
    },
    /// One Helm release, at `revision`, else its latest.
    Helm {
        namespace: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        revision: Option<u32>,
    },
    /// The Helm releases, as a table.
    HelmList(ListFilters),
}

/// What a table shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ListFilters {
    /// Every namespace where empty.
    #[serde(default)]
    pub namespaces: BTreeSet<String>,
    /// The rows whose text holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub text: Option<String>,
    /// A label selector, as kubectl's `-l`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub labels: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub health: Option<Health>,
}
