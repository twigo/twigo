//! The arguments and results of an MCP client's reads, which the core's
//! `Agent` answers and the MCP server derives each tool's input and output
//! schema from: a field's doc comment is the description an agent reads.
//! Every result's root is an object, never an enum, as MCP clients read an
//! output schema's root only as one.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Environment, Mode};

/// How many rows or events a read returns when its `limit` is not given.
pub const LIMIT: u32 = 100;
/// The most rows or events a read returns.
pub const MOST: u32 = 500;

/// What every result but `contexts` starts with: the context it read, and
/// what Twigo knows of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Header {
    /// The context, by its kubeconfig name.
    pub context: String,
    /// What the person marked the context as, or its kubeconfig says; none
    /// when nobody marked it.
    pub environment: Option<Environment>,
    /// What Twigo lets the person change in the context. An agent only
    /// reads, whatever the mode.
    pub mode: Mode,
    /// The cluster the context reaches, as a SHA-256 of its address and the
    /// certificates it is trusted with: a grant holds while this stays the
    /// same.
    pub cluster: String,
}

/// The arguments of `contexts`, which takes none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContextsArgs {}

/// The contexts of the person's kubeconfigs and what this agent may read
/// in each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ContextsResult {
    pub contexts: Vec<ContextEntry>,
}

/// One context, as `contexts` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ContextEntry {
    /// The context's name, which the other tools take as `context`.
    pub name: String,
    /// What the person marked the context as, or its kubeconfig says; none
    /// when nobody marked it.
    pub environment: Option<Environment>,
    /// What Twigo lets the person change in the context.
    pub mode: Mode,
    /// The cluster the context reaches, as `Header.cluster` says it; none
    /// until Twigo has connected to it.
    pub cluster: Option<String>,
    /// What this agent may read in the context; none when the person gave
    /// it no grant there, so every other tool refuses the context.
    pub grant: Option<GrantEntry>,
}

/// What a grant lets an agent read in a context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GrantEntry {
    pub namespaces: GrantedNamespaces,
    /// Whether it reads the pods' logs.
    pub logs: bool,
}

/// The namespaces a grant reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum GrantedNamespaces {
    /// Every namespace, and the kinds that live in none, such as nodes.
    All,
    /// Only these, and no kind that lives in no namespace.
    Only(Vec<String>),
}

/// The arguments of `list`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListArgs {
    /// The context to read, by its name in `contexts`.
    pub context: String,
    /// The kind, as kubectl names it: plural, singular, kind or short name
    /// (`deployments`, `deployment`, `Deployment`, `deploy`), with `.group`
    /// where two groups serve the name (`certificates.cert-manager.io`).
    pub kind: String,
    /// The namespaces to list; none lists every namespace the grant reads:
    /// the whole cluster under a grant on all namespaces, else each granted
    /// namespace. Give none for a kind that lives in no namespace.
    #[serde(default)]
    pub namespaces: Vec<String>,
    /// Lists only the objects whose labels match, as kubectl's `-l`:
    /// `app=web,tier!=cache`.
    #[serde(default)]
    pub label_selector: Option<String>,
    /// Lists only the objects whose fields match, as kubectl's
    /// `--field-selector`: `status.phase=Running`.
    #[serde(default)]
    pub field_selector: Option<String>,
    /// How many rows to return at most: 100 when not given, 500 at most.
    #[serde(default)]
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<u32>,
}

/// The rows of a kind, as `kubectl get` prints them.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListResult {
    pub header: Header,
    /// The kind as the cluster serves it: `deployments.apps`.
    pub kind: String,
    /// The names of the printer's columns, wide ones included, which each
    /// row's `cells` follow. A column of ages holds each object's creation
    /// time, RFC 3339.
    pub columns: Vec<String>,
    pub rows: Vec<ListRow>,
    /// Set when the read stopped at the limit with rows left unread.
    pub truncated: Option<Truncated>,
}

/// One object of a list.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListRow {
    /// None for a kind that lives in no namespace.
    pub namespace: Option<String>,
    pub name: String,
    /// The printer's cells, in the order of `columns`: text, a number, a
    /// boolean or null.
    pub cells: Vec<Value>,
}

/// What a read the limit cut returned, and how to narrow it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Truncated {
    /// How many it returned: the limit.
    pub returned: u32,
    /// The arguments that narrow the read to fewer.
    pub narrow_with: Vec<String>,
}

/// The arguments of `get`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetArgs {
    /// The context to read, by its name in `contexts`.
    pub context: String,
    /// The kind, as `list` takes it.
    pub kind: String,
    /// The object's namespace; none for a kind that lives in no namespace.
    #[serde(default)]
    pub namespace: Option<String>,
    pub name: String,
    /// JSONPath expressions (RFC 9535) of the parts to return, such as
    /// `$.spec.template.spec.containers[*].image`; none returns the whole
    /// object. `apiVersion`, `kind` and the namespace and name always come.
    #[serde(default)]
    pub fields: Vec<String>,
}

/// One object, as the API server returns it, with what Twigo masks.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GetResult {
    pub header: Header,
    /// The object, `metadata.managedFields` and the last-applied annotation
    /// left out, a Helm release's values masked as `<N bytes>`, cut to
    /// `fields` when given.
    pub object: Map<String, Value>,
}
