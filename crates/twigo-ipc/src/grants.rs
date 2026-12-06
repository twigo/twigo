//! The MCP clients a person connected and their grants (ARCHITECTURE 6.4,
//! 6.6): what the window lists and changes, the snippets that connect an
//! agent to Twigo, and what a page hears of the agents.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::mcp::{DiffAction, Health};
use crate::{Gvr, OpenedEdit, Space};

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
    /// An agent's `diff` kept `draft` for the person, in place of the draft
    /// it kept before of the same object, which ended first.
    Drafted { draft: Draft },
    /// The draft `id` ended: the person applied or dismissed it, its client
    /// made another of the same object or more than it keeps, or the client
    /// was forgotten, its grant on the context withdrawn, the context reaches
    /// another cluster than the draft was made on, or the kubeconfig no
    /// longer names the context.
    DraftEnded { id: DraftId },
}

/// A change an agent proposed with `diff`, which the server's dry run took
/// and Twigo keeps in memory for the person to see and apply as their own
/// edit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub id: DraftId,
    pub client: String,
    /// What the person named the client.
    pub label: String,
    pub context: String,
    pub action: DiffAction,
    pub gvr: Gvr,
    /// None for a kind that lives in no namespace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub namespace: Option<String>,
    pub name: String,
    /// When the agent made it, in milliseconds since the epoch.
    pub at: i64,
}

/// A draft, by 128 random bits as 32 lowercase hexadecimal digits, which
/// names nothing else.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, TS)]
#[ts(type = "string")]
pub struct DraftId([u8; 16]);

impl DraftId {
    /// The draft of these random bits.
    pub fn new(bits: [u8; 16]) -> Self {
        Self(bits)
    }
}

impl fmt::Display for DraftId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for DraftId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DraftId({self})")
    }
}

/// Text that is not 32 lowercase hexadecimal digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotDraftId;

impl fmt::Display for NotDraftId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not 32 lowercase hexadecimal digits")
    }
}

impl FromStr for DraftId {
    type Err = NotDraftId;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let digits = text.as_bytes();
        if digits.len() != 32 {
            return Err(NotDraftId);
        }
        let mut bits = [0; 16];
        for (byte, [high, low]) in bits.iter_mut().zip(digits.as_chunks::<2>().0) {
            let (Some(high), Some(low)) = (nibble(*high), nibble(*low)) else {
                return Err(NotDraftId);
            };
            *byte = high << 4 | low;
        }
        Ok(Self(bits))
    }
}

fn nibble(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

impl Serialize for DraftId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for DraftId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(|_| {
            serde::de::Error::custom("a draft's id is 32 lowercase hexadecimal digits")
        })
    }
}

impl JsonSchema for DraftId {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "DraftId".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({"type": "string"})
    }
}

/// What `draft_open` opens of a draft for the page that asked: the edit
/// the person applies as their own, of the object as the agent read it, or
/// none for a new object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DraftOpened {
    pub space: String,
    pub opened: Option<OpenedEdit>,
    /// The object as the agent's change leaves it.
    #[ts(type = "unknown")]
    pub edited: serde_json::Value,
    /// What the person named the agent's client.
    pub label: String,
}

/// Opens a draft in the page that asks (`draft_open`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct OpenDraft {
    pub id: DraftId,
}

/// Ends a draft the person put away (`draft_dismiss`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DismissDraft {
    pub id: DraftId,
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
    /// A draft an agent's `diff` kept, which the page opens by `draft_open`.
    Draft { id: DraftId },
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
