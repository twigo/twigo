//! The arguments and results of an MCP client's reads, which the core's
//! `Agent` answers and the MCP server derives each tool's input and output
//! schema from: a field's doc comment is the description an agent reads.
//! Every result's root is an object, never an enum, as MCP clients read an
//! output schema's root only as one.

use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use ts_rs::TS;

use crate::{
    ApplyConflict, ApplyStrategy, DraftId, Environment, Level, LevelFilter, Mode, Namespaces,
    ObjectEvent,
};

/// How many rows, events or log entries a read returns when its `limit` is
/// not given.
pub const LIMIT: u32 = 100;
/// The most rows or events a read returns.
pub const MOST: u32 = 500;
/// The most characters of a kind or of an object's name that a call names,
/// as Kubernetes bounds most names, a DNS subdomain
/// ([validation.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apimachinery/pkg/util/validation/validation.go#L190-L191)),
/// and joins the plural and group of a custom resource's kind in such a
/// name
/// ([validation.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiextensions-apiserver/pkg/apis/apiextensions/validation/validation.go#L78-L81)).
pub const NAME: usize = 253;
/// The most characters of a namespace that a call names, as Kubernetes
/// bounds a namespace's name, a DNS label
/// ([generic.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apimachinery/pkg/api/validation/generic.go#L66-L69)).
pub const NAMESPACE: usize = 63;
/// The most namespaces a `list`, or a table `open_in_twigo` opens, names,
/// each a request of its own.
pub const NAMESPACES: usize = 50;
/// The most checks an `access` asks, each a review of its own, two for
/// Helm releases.
pub const CHECKS: usize = 50;
/// The most fields a `get` asks for, each parsed as JSONPath.
pub const FIELDS: usize = 50;
/// The most characters of a field of `get`, or of `schema`'s `path`.
pub const FIELD: usize = 512;
/// How deep the brackets and parentheses of a field of `get` nest at most,
/// as the JSONPath parser recurses at each. A field also holds at most one
/// filter and one `..`, no `$` but its first, no `@` alone and no comma, and
/// at most one field of a call a filter or a `..`, which the core checks with
/// this bound.
pub const DEPTH: usize = 8;
/// The most characters of a filter: `logs`' `filter`, whose regex's parse
/// costs time for each, the case folding of a large class most, and
/// `open_in_twigo`'s `text`, a substring in the same dialect.
pub const FILTER: usize = 128;
/// The most characters of `logs`' `sinceTime`: an RFC 3339 time with
/// nanoseconds and an offset has 35.
pub const TIME: usize = 64;
/// The most characters of `open_in_twigo`'s label selector, which the
/// window matches against each row of its table.
pub const SELECTOR: usize = 512;
/// The most requirements of `open_in_twigo`'s label selector.
pub const REQUIREMENTS: usize = 20;
/// The most operations of a `diff`'s patch.
pub const OPERATIONS: usize = 100;
/// The most bytes of a `diff`'s manifest, or of an operation's value, as
/// JSON.
pub const VALUE: usize = 256 << 10;
/// How deep the arrays and objects of a `diff`'s manifest, or of an
/// operation's value, nest at most: deeper than a Kubernetes object needs,
/// a CRD's schema among them, and half the 128 that serde_json reads, so
/// that a value this deep set in an object as deep still reads back.
pub const NESTING: usize = 64;

/// What every result but `contexts` starts with: the context it read, and
/// what Twigo knows of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
    /// The cluster the context reaches, as a SHA-256 of its address, the
    /// name its certificate is checked against and the certificates it is
    /// trusted with: a grant holds while this stays the same.
    pub cluster: String,
}

/// The arguments of `contexts`, which takes none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContextsArgs {}

/// The contexts of the person's kubeconfigs and what this agent may read
/// in each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ContextsResult {
    pub contexts: Vec<ContextEntry>,
    /// Set when the result's size cap left the last contexts out.
    pub truncated: Option<Truncated>,
}

/// One context, as `contexts` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GrantEntry {
    pub namespaces: Namespaces,
    /// Whether it reads the pods' logs.
    pub logs: bool,
    /// Whether the context names another cluster now than the one the grant
    /// was given on, so every other tool answers that this agent has no
    /// grant there until the person grants it again.
    pub moved: bool,
}

/// The arguments of `list`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListArgs {
    /// A name from `contexts`.
    pub context: String,
    /// The kind, as kubectl names it: plural, singular, kind or short name
    /// (`deployments`, `deployment`, `Deployment`, `deploy`), with `.group`
    /// where two groups serve the name (`certificates.cert-manager.io`).
    #[schemars(length(max = NAME))]
    pub kind: String,
    /// None lists every namespace the grant reads, and a kind that lives in
    /// no namespace.
    #[serde(default)]
    #[schemars(length(max = NAMESPACES), inner(length(max = NAMESPACE)))]
    pub namespaces: Vec<String>,
    /// Lists only the objects whose labels match, as kubectl's `-l`:
    /// `app=web,tier!=cache`.
    #[serde(default)]
    pub label_selector: Option<String>,
    /// Lists only the objects whose fields match, as kubectl's
    /// `--field-selector`: `status.phase=Running`.
    #[serde(default)]
    pub field_selector: Option<String>,
    /// How many rows to return at most: 100 when not given.
    #[serde(default)]
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<u32>,
}

/// The rows of a kind, as `kubectl get` prints them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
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
    /// Set when the read stopped at the limit with rows left unread, or the
    /// result's size cap left the last rows out.
    pub truncated: Option<Truncated>,
}

/// One object of a list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListRow {
    /// None for a kind that lives in no namespace.
    pub namespace: Option<String>,
    pub name: String,
    /// The printer's cells, in the order of `columns`: text, a number, a
    /// boolean or null.
    pub cells: Vec<Value>,
    /// A Secret as `get` shows it, which its cells do not: its metadata, its
    /// type and each key with its value's size, never a value. None for
    /// any other kind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object: Option<Map<String, Value>>,
}

/// What a read the limit or the size cap cut returned, and how to narrow it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Truncated {
    /// How many it returned: the limit, or fewer where the cap cut it.
    pub returned: u32,
    /// The arguments that narrow the read to fewer.
    pub narrow_with: Vec<String>,
    /// The most characters a result holds, when it cut this one: fewer came
    /// back than the limit asked for.
    pub cap: Option<u32>,
}

/// The arguments of `get`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetArgs {
    /// A name from `contexts`.
    pub context: String,
    /// The kind, as `list` takes it.
    #[schemars(length(max = NAME))]
    pub kind: String,
    /// None for a kind that lives in no namespace.
    #[serde(default)]
    #[schemars(length(max = NAMESPACE))]
    pub namespace: Option<String>,
    #[schemars(length(max = NAME))]
    pub name: String,
    /// JSONPath expressions (RFC 9535) of the parts to return, such as
    /// `$.spec.template.spec.containers[*].image`, with no comma and
    /// brackets and parentheses nested at most 8 deep; at most one of them
    /// holds a filter or a `..`, one of each, whose queries are paths from
    /// `@` such as `@.name`, never `@` alone; none returns the whole object.
    /// `apiVersion`, `kind` and the namespace and name always come.
    #[serde(default)]
    #[schemars(length(max = FIELDS), inner(length(max = FIELD)))]
    pub fields: Vec<String>,
}

/// One object, as the API server returns it, with what Twigo masks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GetResult {
    pub header: Header,
    /// The object, `metadata.managedFields` left out and the release a
    /// ConfigMap of Helm's holds masked as `<N bytes>`, cut to `fields` when
    /// given. A Secret has only its metadata, each annotation's value as
    /// its size and the last-applied one left out, its type and each key of
    /// `data` with its value's size as `<N bytes>`: never a value.
    pub object: Map<String, Value>,
}

/// The arguments of `describe`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DescribeArgs {
    /// A name from `contexts`.
    pub context: String,
    /// The kind, as `list` takes it.
    #[schemars(length(max = NAME))]
    pub kind: String,
    /// None for a kind that lives in no namespace.
    #[serde(default)]
    #[schemars(length(max = NAMESPACE))]
    pub namespace: Option<String>,
    #[schemars(length(max = NAME))]
    pub name: String,
}

/// What Twigo's object page says of an object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DescribeResult {
    pub header: Header,
    /// The object's overview, as `kubectl describe` would say it: its
    /// header, its findings (what is wrong and why), its sections of fields,
    /// conditions and containers, its events, and a Deployment's,
    /// StatefulSet's or DaemonSet's revisions.
    pub overview: Map<String, Value>,
}

/// The arguments of `events`: a kind, a namespace and a name for one
/// object's events, or a namespace alone for all of the namespace's.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventsArgs {
    /// A name from `contexts`.
    pub context: String,
    /// The object's kind, as `list` takes it; none for a namespace's events.
    #[serde(default)]
    #[schemars(length(max = NAME))]
    pub kind: Option<String>,
    /// The namespace; none only for an object that lives in no namespace.
    #[serde(default)]
    #[schemars(length(max = NAMESPACE))]
    pub namespace: Option<String>,
    /// The object's name, given with `kind`.
    #[serde(default)]
    #[schemars(length(max = NAME))]
    pub name: Option<String>,
    /// How many events to return at most, the newest: 100 when not given.
    #[serde(default)]
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<u32>,
}

/// Events, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EventsResult {
    pub header: Header,
    pub events: Vec<Event>,
    /// Set when there were more events than the limit or the result's size
    /// cap holds: the older were left out.
    pub truncated: Option<Truncated>,
}

/// One event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    /// The object it is about.
    pub regarding: Regarding,
    #[serde(flatten)]
    pub event: ObjectEvent,
}

/// An object an event is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Regarding {
    pub kind: String,
    pub namespace: Option<String>,
    pub name: String,
}

/// The arguments of `logs`: the last lines of a pod's containers, or of
/// the pods a workload controls, read once.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LogsArgs {
    /// A name from `contexts`.
    pub context: String,
    /// A pod, or a Deployment, ReplicaSet, StatefulSet, DaemonSet, Job or
    /// CronJob, as `list` takes the kind.
    #[schemars(length(max = NAME))]
    pub kind: String,
    #[schemars(length(max = NAMESPACE))]
    pub namespace: String,
    #[schemars(length(max = NAME))]
    pub name: String,
    /// The container to read in each pod, an init container too; none reads
    /// every container but the init ones.
    #[serde(default)]
    pub container: Option<String>,
    /// Reads each container's previous instance, as after a restart.
    #[serde(default)]
    pub previous: bool,
    /// Only the lines of the last this many seconds.
    #[serde(default)]
    pub since_seconds: Option<u64>,
    /// Only the lines since this time, RFC 3339; not with `sinceSeconds`.
    #[serde(default)]
    #[schemars(length(max = TIME))]
    pub since_time: Option<String>,
    /// Only warnings and errors, or only errors, as each line's level reads;
    /// every line when not given.
    #[serde(default)]
    pub level: Option<LevelFilter>,
    /// Only the lines that match, in the syntax of a logs tab's filter, a
    /// regex's word boundary written `(?-u:\b)`.
    #[serde(default)]
    #[schemars(length(max = FILTER))]
    pub filter: Option<String>,
    /// How many entries to return at most, the newest: 100 when not given.
    #[serde(default)]
    #[schemars(range(min = 1, max = 1000))]
    pub limit: Option<u32>,
}

/// The newest lines of the containers read, merged in time order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LogsResult {
    pub header: Header,
    /// Oldest first.
    pub entries: Vec<LogEntry>,
    /// The pods read, the newest of the target's, by name.
    pub pods: Vec<String>,
    /// The pods the target has: more than `pods` where `truncated` says
    /// `pods`, or where a pod went before it was read.
    pub pods_total: u32,
    /// What cut the entries short of what the cluster had; empty when
    /// nothing did.
    pub truncated: Vec<LogBound>,
}

/// One line of a container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    /// When the runtime wrote it, RFC 3339.
    pub at: String,
    pub pod: String,
    pub container: String,
    /// As the line reads; none where it says none.
    pub level: Option<Level>,
    /// Its text, terminal styles dropped.
    pub text: String,
}

/// What cut a read of logs short, and how to narrow it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LogBound {
    /// The workload has more pods than were read: name one.
    Pods,
    /// A container had more lines than were asked of it: narrow with a
    /// `sinceSeconds` or `sinceTime`.
    Lines,
    /// A container's share of the read's 1 MiB ended before its lines did:
    /// narrow with a time or `container`.
    Bytes,
    /// More entries passed than `limit` keeps, the oldest dropped: narrow
    /// with a time, `level` or `filter`, or raise `limit`.
    Limit,
    /// The result was over the characters an agent's client takes of one
    /// result, and Twigo dropped its oldest entries: narrow with a time,
    /// `level`, `filter` or `container`.
    Cap,
}

/// The arguments of `schema`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SchemaArgs {
    /// A name from `contexts`.
    pub context: String,
    /// The kind, as `list` takes it.
    #[schemars(length(max = NAME))]
    pub kind: String,
    /// The field to read, by its names from the kind's root joined by dots,
    /// an array's items and a map's values read past it:
    /// `spec.template.spec.containers`; none for the root. Each answer lists
    /// one node's own fields; a longer path reads deeper.
    #[serde(default)]
    #[schemars(length(max = FIELD))]
    pub path: Option<String>,
}

/// One node of a kind's schema, from the cluster's OpenAPI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SchemaResult {
    pub header: Header,
    /// The kind as the cluster serves it: `deployments.apps`.
    pub kind: String,
    /// The `apiVersion` the schema is of.
    pub api_version: String,
    /// The node read, as `path` named it; empty for the kind's root.
    pub path: String,
    /// What the node holds, as a field's `type` says it.
    pub r#type: String,
    /// Its definition's name, as a field's `definition` says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Its own fields, by name.
    pub fields: Vec<SchemaField>,
}

/// One field of a node of a kind's schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SchemaField {
    pub name: String,
    /// `string`, `integer`, `number`, `boolean`, `object`, alternatives
    /// such as `integer or string`, or `array of` or `map of` one of them;
    /// a format after it in parentheses: `string (date-time)`.
    pub r#type: String,
    /// The definition of what it holds, as the cluster's OpenAPI names it,
    /// past its package: `PodSpec`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub required: bool,
    /// Whether it holds fields of its own, or its items or a map's values
    /// do, which `path` read to it lists.
    pub nested: bool,
}

/// The arguments of `access`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccessArgs {
    /// A name from `contexts`.
    pub context: String,
    #[schemars(length(max = CHECKS))]
    pub checks: Vec<AccessCheck>,
}

/// One thing RBAC may allow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccessCheck {
    /// As RBAC names it: `get`, `list`, `watch`, `create`, `update`,
    /// `patch`, `delete`.
    pub verb: String,
    /// The kind, as `list` takes it. For `releases.helm.sh` with `get` or
    /// `list` and no name, it answers whether the person may list and get
    /// the namespace's Secrets, which Helm releases are read from.
    #[schemars(length(max = NAME))]
    pub kind: String,
    /// A subresource, such as `log`, `exec` or `scale`.
    #[serde(default)]
    pub subresource: Option<String>,
    /// The namespace; none asks about every namespace, or a kind that lives
    /// in none.
    #[serde(default)]
    #[schemars(length(max = NAMESPACE))]
    pub namespace: Option<String>,
    /// One object by name, for rules that name the objects they allow.
    #[serde(default)]
    #[schemars(length(max = NAME))]
    pub name: Option<String>,
}

/// What RBAC answered for each check, in their order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccessResult {
    pub header: Header,
    pub checks: Vec<AccessAnswer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccessAnswer {
    /// The check, as asked.
    pub check: AccessCheck,
    pub answer: Answer,
}

/// What the cluster said of one check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Answer {
    Allowed,
    Denied,
    /// The cluster did not answer, so nothing is known.
    Unknown,
}

/// The arguments of `open_in_twigo`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenArgs {
    /// A name from `contexts`.
    pub context: String,
    pub view: OpenView,
    /// The kind, as `list` takes it; `releases.helm.sh` opens a Helm release,
    /// or the releases' table.
    #[serde(default)]
    #[schemars(length(max = NAME))]
    pub kind: Option<String>,
    /// None for a kind that lives in no namespace.
    #[serde(default)]
    #[schemars(length(max = NAMESPACE))]
    pub namespace: Option<String>,
    #[serde(default)]
    #[schemars(length(max = NAME))]
    pub name: Option<String>,
    /// A Helm release's revision; its latest when not given.
    #[serde(default)]
    pub revision: Option<u32>,
    /// A table's namespaces; every namespace when not given.
    #[serde(default)]
    #[schemars(length(max = NAMESPACES), inner(length(max = NAMESPACE)))]
    pub namespaces: BTreeSet<String>,
    /// A table's rows that hold this text, in any case; a substring, never a
    /// regex between slashes.
    #[serde(default)]
    #[schemars(length(max = FILTER))]
    pub text: Option<String>,
    /// A table's rows that a label selector keeps, as kubectl's `-l`, of at
    /// most 20 requirements.
    #[serde(default)]
    #[schemars(length(max = SELECTOR))]
    pub label_selector: Option<String>,
    /// A table's rows that are healthy, that warn or that fail.
    #[serde(default)]
    pub health: Option<Health>,
    /// The draft's id, as `diff` answered it.
    #[serde(default)]
    pub draft: Option<DraftId>,
}

/// What Twigo's window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum OpenView {
    /// One object: `name`, and `namespace` for a kind that lives in one.
    Object,
    /// A kind's table, with the filters `namespaces`, `text`, `labelSelector`
    /// and `health`.
    List,
    /// The logs of a pod, or of a workload's pods: `namespace` and `name`.
    Logs,
    /// A draft `diff` kept: `draft`.
    Draft,
}

/// Which rows of a table are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub enum Health {
    Ok,
    Warn,
    Error,
}

/// What became of what the agent asked to open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OpenResult {
    /// Whether a page of Twigo's window opened it.
    pub opened: bool,
    /// What happened, in words.
    pub message: String,
}

/// The arguments of `diff`.
#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiffArgs {
    /// A name from `contexts`.
    pub context: String,
    pub action: DiffAction,
    /// The whole object, with its namespace.
    #[serde(default)]
    pub manifest: Option<Map<String, Value>>,
    /// As `list` takes it.
    #[serde(default)]
    #[schemars(length(max = NAME))]
    pub kind: Option<String>,
    /// None for a kind that lives in no namespace.
    #[serde(default)]
    #[schemars(length(max = NAMESPACE))]
    pub namespace: Option<String>,
    #[serde(default)]
    #[schemars(length(max = NAME))]
    pub name: Option<String>,
    #[serde(default)]
    #[schemars(length(max = OPERATIONS))]
    pub patch: Vec<PatchOperation>,
}

/// Whether a `diff` makes an object or changes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub enum DiffAction {
    Create,
    Update,
}

/// One JSON Patch operation (RFC 6902).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PatchOperation {
    pub op: PatchOp,
    #[schemars(length(max = FIELD))]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = FIELD))]
    pub from: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub value: Option<Value>,
}

/// A value that is there, `null` too, as `Some`: an operation may add or
/// test a `null`.
fn present<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PatchOp {
    Add,
    Remove,
    Replace,
    Move,
    Copy,
    Test,
}

/// What a `diff` found, which changed nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiffResult {
    pub header: Header,
    pub outcome: DiffOutcome,
}

/// What the server's dry run of a change answered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DiffOutcome {
    /// The server would take it: kept as `draft` for the person to see and
    /// apply in Twigo.
    Changed {
        action: DiffAction,
        /// JSON Patch operations from the object as it is, `{}` for one that
        /// does not exist, to the object as the server would make it, both as
        /// `get` shows them: the server's defaults among them.
        changes: Vec<PatchOperation>,
        /// What Twigo leaves out of a change: `status`, the server's
        /// metadata.
        ignored: Vec<String>,
        strategy: ApplyStrategy,
        /// How many warnings the server sent, which the person reads in
        /// Twigo.
        warnings: u32,
        draft: DraftId,
    },
    /// Other field managers own fields it sets: kept as `draft`, as only the
    /// person takes those fields or gives up the change to them. A path
    /// that reaches a field `get` masks ends there.
    Conflicts {
        conflicts: Vec<ApplyConflict>,
        draft: DraftId,
    },
    /// It changes nothing, and nothing is kept.
    Unchanged { ignored: Vec<String> },
    /// The server refused fields of it, and nothing is kept.
    Invalid { causes: Vec<InvalidField> },
    /// It changes fields that cannot change once set, and nothing is kept;
    /// a path that reaches a field `get` masks ends there.
    Immutable { paths: Vec<String> },
}

/// A field the server refused.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InvalidField {
    /// As the server names it, `spec.template.spec.containers[0].imagePullPolicy`,
    /// ending at a field `get` masks that it reaches.
    pub path: String,
    /// Why, as the server's cause type names it: `FieldValueInvalid`,
    /// `FieldValueRequired`, `FieldValueNotSupported`…
    #[serde(rename = "type")]
    pub cause: String,
}
