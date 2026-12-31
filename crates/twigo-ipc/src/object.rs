//! An open object (ARCHITECTURE 3.6, 4.3): what the drawer and the resource
//! editor show of it, described in Rust and delivered with flow control, as
//! lists are (3.5).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    ActionRef, Gvr, HealthUnread, History, IpcError, MetricsState, RowAction, RowHealth,
    SubscriptionId, ViewState,
};

/// Names one object of a space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ObjectQuery {
    pub space: String,
    pub gvr: Gvr,
    /// Whether the resource lives in namespaces, as discovery says.
    pub namespaced: bool,
    /// None for a cluster-scoped object.
    pub namespace: Option<String>,
    pub name: String,
}

/// What the views of an open object ask for; Rust follows only these. The page
/// asks for the Overview on every view, so that its header and its keys hold on
/// all of them. It asks for the events, the tree and a workload's
/// revisions only while their view is shown, for the manifest while the YAML
/// view is shown or, in an editor, an edit is held, and for the usage only of a
/// pod or a node, on the Overview, in a visible window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ObjectParts {
    /// The Overview document, its events included: Rust watches the object's
    /// events for as long as it is asked, whichever view is shown.
    pub overview: bool,
    /// The object as the YAML tab shows it, while that view is shown or an
    /// edit is held.
    pub manifest: bool,
    /// The object's events as the Events tab lists them, while that view is
    /// shown.
    pub events: bool,
    /// Its owners and everything it owns, while the Tree tab is shown.
    pub tree: bool,
    /// What a pod or a node uses, read while the Overview is shown and the
    /// document is visible.
    pub usage: bool,
    /// The revisions of a Deployment, a StatefulSet or a DaemonSet, while the
    /// History view is shown; ignored for any other kind.
    pub history: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct OpenObject {
    pub object: ObjectQuery,
    pub parts: ObjectParts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SetParts {
    pub id: SubscriptionId,
    pub parts: ObjectParts,
}

/// Asks for the values of a ConfigMap's keys, which its Overview lists with
/// their sizes only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct GetValues {
    pub id: SubscriptionId,
    pub keys: Vec<String>,
}

/// One flush of an open object. Rust sends the next only after the webview
/// acknowledged this one's `seq`, and coalesces changes meanwhile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ObjectBatch {
    pub seq: u32,
    pub status: ViewState,
    /// False until the object is listed, and once it is deleted.
    pub exists: bool,
    /// Present when it changed, while the overview part is shown.
    pub overview: Option<Overview>,
    /// The object's JSON with managedFields dropped and a Secret's values
    /// replaced by their sizes; present when it changed, while the manifest
    /// part is shown.
    pub manifest: Option<String>,
    /// Present when they changed, while the events part is shown.
    pub events: Option<EventList>,
    /// Present when it changed, while the tree part is shown.
    pub tree: Option<Tree>,
    /// Present when it changed, while the usage part is shown, for a pod
    /// or a node of a context that serves the Metrics API: in the batch that
    /// brings the object once the context's discovery is known, else in a
    /// later one, which the usual order of events, resources first, makes
    /// rare; and in the next one when the part is asked for later. Until the
    /// scope that serves the object has answered once it is `waiting`, or
    /// says the failure its last request ended in, or `unavailable` where the
    /// API is stale; after that a `ready` usage whose `used` is null says
    /// that an answer came without the object, with the containers that run
    /// listed all the same. An object that had an answer keeps its figures
    /// while the request that serves it is asked anew.
    pub usage: Option<Usage>,
    /// Present when it changed, while the history part is shown.
    pub history: Option<History>,
}

/// What a pod or a node uses, from the sample its list's rows show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Usage {
    pub state: MetricsState,
    /// True in a usage sent before the request that serves the object has
    /// answered once: the state is `ready`, the figures are null, and
    /// `containers` names the pod's running containers by its own status,
    /// in the order the answer lists them and with their requests and
    /// limits, so the webview draws the section at its height at once; an
    /// answer that comes without the pod lists them as well, with `waiting`
    /// false. False for a stale API, which says `unavailable` at once since
    /// discovery knows it without a request, and for a scope whose last
    /// request failed, which says that failure at once and is asked all the
    /// same.
    pub waiting: bool,
    /// RFC 3339, when the sample was taken; null without one, as for a
    /// pod that is not running or started a moment ago.
    pub sampled: Option<String>,
    /// A pod's sum over its containers, or the node's own figures.
    pub cpu: Measure,
    pub memory: Measure,
    /// A ready usage lists every container that runs by the pod's own status
    /// and every one that has a sample, in the pod's order, each with its
    /// request and limit; `used` is null for one the answer lacks, as for a
    /// container that has just started or restarted, whose pod metrics-server
    /// leaves out while any of its containers has no earlier point. Empty for
    /// a node and for a usage that is not ready.
    pub containers: Vec<ContainerUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ContainerUsage {
    pub name: String,
    pub cpu: Measure,
    pub memory: Measure,
}

/// One resource, in nanocores for CPU and bytes for memory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Measure {
    /// Null without a sample.
    pub used: Option<i64>,
    /// A container's request, or a pod's when every container counted in
    /// `used` has one.
    pub request: Option<i64>,
    /// A container's limit, or a pod's when every container counted in
    /// `used` has one.
    pub limit: Option<i64>,
    /// A node's allocatable.
    pub allocatable: Option<i64>,
}

/// An object described for people: what its header says, then sections in
/// their order, each a list of blocks from a closed set (ARCHITECTURE 4.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Overview {
    pub header: Header,
    pub sections: Vec<Section>,
}

/// What the object's page says around its name and under its views, the
/// same in the inspector and on the full page.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct Header {
    /// The controller at the top of its owners: a pod's Deployment through
    /// its ReplicaSet, a Job's CronJob. The direct controller while the one
    /// above it is not listed; None without a controller.
    pub owner: Option<ObjectRef>,
    /// The node a pod is bound to; None before it is scheduled, and for
    /// other kinds.
    pub node: Option<String>,
    /// RFC 3339, `metadata.creationTimestamp`: the object's age, which an
    /// object opened on its own has no list row to take it from.
    pub created: Option<String>,
    /// Where the generated part of its name starts, in UTF-16 units, as a
    /// list row's [`generated`](crate::Row::generated) says it, so that an
    /// object opened on its own cuts its name as the list does. The core
    /// fills it: the rule lives with the rows.
    pub generated: Option<u32>,
    /// The cells the server prints for it in a list, Name, Namespace and Age
    /// left out, from which the page takes the word of its list's health
    /// column, so the two always say the same.
    pub printed: Vec<Printed>,
    /// One sentence after that word: the first finding's title, else the
    /// object's vitals in words; empty when neither says anything.
    pub sentence: Vec<Span>,
    /// The strip under the views, in order; empty for a kind without one.
    /// A pod's CPU and Memory are not among them: they come with its usage.
    pub vitals: Vec<Vital>,
    /// The actions of extensions that can be done with the object now; none
    /// for who can do nothing with it, as an agent and a preview.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<ActionRef>>")]
    pub actions: Vec<ActionRef>,
}

/// A cell the server printed for an object, as text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Printed {
    pub column: String,
    pub value: String,
}

/// One cell of the vitals strip, such as `Restarts` `4` `11 d ago`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Vital {
    pub label: String,
    /// Toned only when it is abnormal.
    pub value: Value,
    /// What follows the value, quieter, such as when a pod last restarted.
    pub note: Vec<Span>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Section {
    /// Stable, such as `core.metadata`; folding is kept by it.
    pub id: String,
    pub title: String,
    /// What its header says at its end, so that it answers while folded,
    /// such as `2 volumes · 1 claim`; empty where nothing would.
    pub summary: Vec<Span>,
    /// Danger or warning when it holds what is wrong with the object, which
    /// its header marks with an edge in that tone.
    pub tone: Option<Tone>,
    /// How it opens until the person folds or opens it.
    pub fold: Fold,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Fold {
    /// Open, as the sections a triage reads first are.
    Open,
    /// One line with its summary.
    Folded,
    /// Open over what the person last chose for the kind, since it holds a
    /// finding that the Diagnostics section does not explain.
    Finding,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Block {
    Fields {
        fields: Vec<Field>,
    },
    Conditions {
        conditions: Vec<Condition>,
    },
    /// A ConfigMap's or Secret's keys with their sizes.
    Data {
        entries: Vec<DataEntry>,
        /// Whether [`GetValues`] sends their values: a ConfigMap's text
        /// values, never a Secret's.
        readable: bool,
    },
    /// A part of the object, such as its spec, as nested keys.
    Tree {
        nodes: Vec<TreeNode>,
    },
    Events(EventList),
    /// What is wrong with the object, in words, first in its Overview.
    Diagnostics {
        findings: Vec<Finding>,
    },
    /// A pod's containers, or those of a pod template.
    Containers {
        containers: Vec<Container>,
    },
    /// Values under named columns, such as a pod's volumes.
    Table {
        columns: Vec<String>,
        rows: Vec<TableRow>,
    },
    /// A live resource list, such as a workload's pods.
    List(EmbeddedList),
    /// A Deployment's pods by the ReplicaSet that runs them.
    Replicas(Replicas),
    /// A Deployment's newest revision and the one before it, by their ReplicaSets, which the page
    /// offers to compare and to roll back to.
    Revisions {
        current: ObjectRef,
        previous: ObjectRef,
    },
}

impl Block {
    /// A table whose rows do nothing.
    pub fn table<const COLUMNS: usize>(columns: [&str; COLUMNS], rows: Vec<Vec<Value>>) -> Self {
        Block::Table {
            columns: columns.map(str::to_owned).to_vec(),
            rows: rows
                .into_iter()
                .map(|cells| TableRow {
                    cells,
                    actions: Vec::new(),
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TableRow {
    /// One for each column.
    pub cells: Vec<Value>,
    /// What can be done from the row now, as an extension's table says it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<RowAction>>")]
    pub actions: Vec<RowAction>,
}

/// What a Deployment wants and what its ReplicaSets run of it, which the page
/// draws as a bar of one segment for each pod and a line for each ReplicaSet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Replicas {
    /// The Deployment's `spec.replicas`.
    pub desired: u32,
    /// The ReplicaSets that have pods or want them, oldest revision first.
    pub groups: Vec<ReplicaSetPods>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReplicaSetPods {
    /// Its `deployment.kubernetes.io/revision`; none where it has none.
    pub revision: Option<u64>,
    pub replica_set: ObjectRef,
    /// Its pods that are ready.
    pub ready: u32,
    /// Its pods that exist and are not ready.
    pub unready: u32,
    /// The pods it wants and has not made.
    pub missing: u32,
    /// Of its pods that exist and are not ready, those that fail, as a pod
    /// in `CrashLoopBackOff` or `ImagePullBackOff` does; none where the
    /// core does not know its pods' Status.
    pub crashing: u32,
    /// Success while every pod it wants is ready; else Warning, or Danger
    /// where a finding says the rollout is stuck or a pod of it fails. The
    /// tone of its pods that are not ready and of its count.
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Finding {
    /// Danger for what keeps the object from working, warning for what
    /// may.
    pub tone: Tone,
    /// What is wrong: "Container api keeps crashing".
    pub title: String,
    /// Why, as a sentence whose times are read when shown.
    pub detail: Vec<Span>,
    /// What the component that saw it said, shown as it said it: a
    /// termination message, a waiting reason's message, an event's note.
    pub message: Option<String>,
    /// A container's finding's logs, for its Previous logs and the last
    /// line its previous instance wrote.
    pub logs: Option<FindingLogs>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FindingLogs {
    pub container: String,
    /// It has a previous instance, which a logs tab reads with `previous`.
    pub previous: bool,
    /// The last line of its instance that ended last, without its escapes,
    /// once it has a previous one: null until Twigo has read it, or when it
    /// wrote none.
    pub last_line: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Span {
    Text {
        text: String,
    },
    /// RFC 3339, in the past: "2 m ago".
    Ago {
        at: String,
    },
    /// RFC 3339, in the future: "in 2 m 40 s", or "now" once it passed.
    Until {
        at: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Container {
    pub name: String,
    pub role: ContainerRole,
    pub image: String,
    /// None in a pod template, and until the kubelet reports it.
    pub state: Option<ContainerState>,
    /// As kubectl prints them: `8080/TCP (http)`.
    pub ports: Vec<String>,
    /// What its card shows: how it ended, as its code and when, `Exited` for
    /// a termination that is its state now, whose reason the state says, and
    /// `Last exit`, with its reason, for an earlier one. Empty for a container
    /// that never ended.
    pub fields: Vec<Field>,
    /// What else kubectl describe prints of it, folded: when it started, the
    /// last termination's message, its requests and limits, command,
    /// arguments, working directory, pull policy, probes, security, image and
    /// container IDs.
    pub details: Vec<Field>,
    /// Each variable by name, then each source of many as "From".
    pub env: Vec<Field>,
    /// By the path it is mounted at.
    pub mounts: Vec<Field>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ContainerRole {
    Init,
    /// An init container that keeps running, its restart policy Always.
    Sidecar,
    Regular,
    Ephemeral,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ContainerState {
    /// "Running", "Waiting · CrashLoopBackOff", "Terminated · Completed".
    pub text: String,
    pub tone: Tone,
    pub ready: bool,
    /// Its process runs, which a shell or an attach needs.
    pub running: bool,
    pub restarts: u32,
}

/// A list of objects of one resource, run as any list is: the webview
/// subscribes with it in the object's space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddedList {
    pub gvr: Gvr,
    /// The kind of its objects, which opening a row names.
    pub kind: String,
    pub namespaced: bool,
    /// None for every namespace, as a node's pods are.
    pub namespace: Option<String>,
    pub field_selector: Option<String>,
    /// As in [`crate::ListQuery`].
    pub owners: Option<Vec<String>>,
}

/// An object's events, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct EventList {
    pub events: Vec<ObjectEvent>,
    /// They have been listed, so that an empty list means there are none:
    /// false while they are still coming, and once true it stays true,
    /// whatever `unavailable` says of a later relist.
    pub listed: bool,
    /// Why they cannot be listed, as when the person may not list events;
    /// None while they are listed or still coming.
    pub unavailable: Option<IpcError>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Field {
    pub label: String,
    pub value: Value,
    /// It holds the cluster's default, as a pod's Restart policy Always:
    /// its section folds such fields behind their count.
    pub default: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Value {
    Text {
        text: String,
    },
    /// RFC 3339, shown as an age, with the date in its tooltip.
    Time {
        at: String,
    },
    Link {
        target: ObjectRef,
        text: String,
    },
    Labels {
        labels: Vec<Label>,
    },
    List {
        items: Vec<Value>,
    },
    /// Text that is read as code, such as an IP, an image or a command.
    Code {
        text: String,
    },
    /// Text in a tone, such as a Ready of `0/1`.
    Toned {
        text: String,
        tone: Tone,
    },
    /// Text and times in one line that ticks, such as `code 1 (Error) · 11d
    /// ago`.
    Spans {
        spans: Vec<Span>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Tone {
    Neutral,
    Success,
    Warning,
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Label {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Condition {
    #[serde(rename = "type")]
    pub kind: String,
    pub status: String,
    /// Whether this status is good news, as Ready=True is and
    /// MemoryPressure=True is not.
    pub tone: Tone,
    pub reason: Option<String>,
    pub message: Option<String>,
    /// RFC 3339.
    pub last_transition: Option<String>,
    /// RFC 3339, when its reporter last confirmed it, as a node's kubelet
    /// does.
    pub last_heartbeat: Option<String>,
    /// The Diagnostics section already says why it is wrong, so it shows
    /// only as its chip.
    pub explained: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DataEntry {
    pub key: String,
    pub bytes: u64,
    /// From `binaryData`, or a Secret value that is not UTF-8.
    pub binary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct TreeNode {
    /// A map's key, or a list item's name, else its index.
    pub key: String,
    /// The key as people read it: a field's name in words, such as
    /// "Termination grace period seconds"; other keys as they are.
    pub label: String,
    pub value: TreeValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum TreeValue {
    Scalar { text: String },
    Map { entries: Vec<TreeNode> },
    List { items: Vec<TreeNode> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ObjectEvent {
    /// Normal or Warning.
    #[serde(rename = "type")]
    pub kind: String,
    pub reason: String,
    pub message: String,
    /// The component that reported it.
    pub source: String,
    /// How often it happened; 1 for a single event.
    pub count: u32,
    /// RFC 3339.
    pub first: Option<String>,
    /// RFC 3339.
    pub last: Option<String>,
    /// The part of the object it is about, such as `spec.containers{app}`.
    pub field_path: Option<String>,
}

/// An object a link points at, by kind: the webview finds its resource
/// through discovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ObjectRef {
    /// Empty for the core group.
    pub group: String,
    /// Empty in a link an extension makes, which names a kind at no version.
    pub version: String,
    pub kind: String,
    /// Its own where Twigo read the object, else that of the object which
    /// points at it, which the webview drops when discovery says the kind is
    /// cluster-scoped.
    pub namespace: Option<String>,
    pub name: String,
}

/// What an open object belongs to and what it owns at every depth, as owner
/// references say.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Tree {
    /// The open object's uid, which the `owners` of what it owns name it by;
    /// empty while there is no object.
    pub root: String,
    /// What its owner references name.
    pub owners: Vec<OwnerRef>,
    /// What it owns at every depth, an object after the first of its owners
    /// here.
    pub owned: Vec<OwnedObject>,
    /// Nobody says what its kind owns, neither Kubernetes nor an extension, so
    /// that `owned` is empty whatever it owns.
    pub unsaid: bool,
    /// The kinds of the tree that could not be read.
    pub unavailable: Vec<UnreadKind>,
    /// The kinds of which an extension's rule failed on an object here.
    pub health_unread: Vec<UnreadHealth>,
    /// Each kind of the tree has been read or refused: false while some are
    /// still coming.
    pub listed: bool,
}

/// What an owner reference of the open object names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct OwnerRef {
    pub target: ObjectRef,
    /// The reference is the controller's.
    pub controller: bool,
}

/// An object of the tree below the open one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct OwnedObject {
    pub uid: String,
    pub target: ObjectRef,
    /// The uids of its owners in the tree: the open object's, or another's
    /// here.
    pub owners: Vec<String>,
    /// As its kind's list says it: none where that list has no health, and
    /// where it is not known.
    pub health: Option<RowHealth>,
    /// The word its list prints for that health: a pod's Status, a workload's
    /// ready of wanted.
    pub status: Option<String>,
    /// RFC 3339.
    pub created: Option<String>,
}

/// A kind of owned objects that could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct UnreadKind {
    pub group: String,
    pub kind: String,
    pub error: IpcError,
}

/// A kind of owned objects of which an extension's rule could not tell the health of some.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct UnreadHealth {
    pub group: String,
    pub kind: String,
    /// Counts the objects of the kind in the tree.
    pub unread: HealthUnread,
}
