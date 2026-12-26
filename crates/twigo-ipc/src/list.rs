//! Resource lists: a subscription per view, filtered, sorted and windowed in
//! Rust (ARCHITECTURE 3.4), delivered as batches with flow control (3.5).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ErrorCode, IpcError, ObjectRef};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Gvr {
    /// Empty for the core group.
    pub group: String,
    pub version: String,
    pub resource: String,
}

/// Asks how many objects of each kind a scope holds, which the side bar shows
/// beside the kind (ARCHITECTURE 4.1); a [`KindCount`] for each of `kinds`
/// answers, in their order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct CountKinds {
    pub space: String,
    /// The namespaces of the scope; every namespace where none.
    pub namespaces: Vec<String>,
    pub kinds: Vec<CountedKind>,
}

/// A kind to count, by its resource as discovery names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct CountedKind {
    pub gvr: Gvr,
    pub namespaced: bool,
}

/// How many objects of a kind a scope holds, as far as a list of one object
/// tells, whose answer says how many remain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum KindCount {
    /// Those of the namespaces that answered. `whole` where the server passed
    /// over the limit and sent every object, as an aggregated API may, so
    /// that each count costs the whole list.
    Counted { count: u32, whole: bool },
    /// The person may list the kind in no namespace of the scope.
    Refused,
    /// The server did not answer, or did not say how many remain.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ListQuery {
    pub space: String,
    pub gvr: Gvr,
    /// Whether the resource lives in namespaces, as discovery says: one
    /// that does not ignores `namespaces`, and one that does gets a
    /// Namespace column unless `namespaces` names one.
    pub namespaced: bool,
    /// Empty for every namespace where the person may list the resource:
    /// the cluster's when they may list it cluster-wide, else each one a
    /// review allows among the namespaces they may list. A person who may
    /// list neither gets the cluster's refusal.
    pub namespaces: Vec<String>,
    pub label_selector: Option<String>,
    /// Sent to the server, as `spec.nodeName=kind-control-plane` picks a
    /// node's pods.
    pub field_selector: Option<String>,
    /// Keeps the rows whose controller is one of the objects with these
    /// uids, as a workload's pods are its ReplicaSets'; empty keeps none.
    pub owners: Option<Vec<String>>,
    /// A substring of a shown cell in any case of ASCII letters, `!` before
    /// it to keep the rows without one, or a regex between slashes, also in
    /// any case: `/^web-\d+/`, negated as `!/…/`.
    pub text: Option<String>,
    /// True makes the text filter read the Name column alone, whatever
    /// `columns` says; false reads the shown columns too.
    pub name_only: bool,
    /// The user's column choices by name, which the text filter follows
    /// besides Name: true shows a column, false hides it, and the rest show
    /// by priority 0. The server resolves them against its own columns, so
    /// a choice for a column the list lacks, such as Namespace under one
    /// namespace, does nothing. Null shows the columns of priority 0.
    pub columns: Option<BTreeMap<String, bool>>,
    /// Null, or a column the list lacks: the worst first, by [`RowHealth`] and a row whose
    /// health is not known last, where the list has a Health column, then by Name; else by Name.
    pub sort: Option<Sort>,
    /// A column to count the matching rows by, such as a pod's Status; one
    /// the list lacks counts nothing.
    pub count_by: Option<String>,
    /// A column to group the matching rows by; one the list lacks groups
    /// nothing.
    pub group_by: Option<Grouping>,
    /// Keeps the rows whose column holds one of the values, read as text.
    /// The counts of `count_by` come before it, so the values it drops keep
    /// theirs; a column the list lacks keeps every row.
    pub values: Option<ColumnValues>,
    /// The sequence also holds a caption before the rows of each health, while the order is the
    /// worst first and there are two healths or more, and a second line under a row that fails or
    /// waits, for which the core reads why. A list is annotated or not for its life.
    pub annotated: bool,
}

/// The rows grouped by the text of a column, the rows of each group in the
/// query's sort. The groups of the Workload column stand in the query's order
/// by the cells of their workload's row, those of any other column in the
/// natural order of their values, runs of ASCII digits by their value and
/// ASCII letters folded, the empty value last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Grouping {
    /// A column name from [`ListBatch::columns`].
    pub column: String,
    /// Groups start closed, as a workload's, or open, as a namespace's.
    pub closed: bool,
    /// The ids of the groups that are the other way round. The rows of a
    /// closed group still count in `total`, in `counts` and in their group's
    /// `rows`; an id no group has does nothing.
    pub toggled: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ColumnValues {
    /// A column name from [`ListBatch::columns`].
    pub column: String,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Sort {
    /// A column name from [`ListBatch::columns`].
    pub column: String,
    pub descending: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
pub struct SubscriptionId(pub u32);

/// `start` and `end` index the items of the list's sequence: its captions,
/// its groups and the rows, those of closed groups aside, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SetWindow {
    pub id: SubscriptionId,
    pub start: u32,
    /// Exclusive.
    pub end: u32,
    /// Whether the list reads its metric columns now, which takes the
    /// document visible, the list's editor on screen, and the list not one
    /// inside an Overview narrower than 640 px, which always says false.
    /// Before the list's columns are known it says true, so that a list
    /// sorted by a metric is held from its first rows; once they are known,
    /// while a metric column is drawn or sorted by. Only then are the
    /// namespaces of the window's rows polled (ARCHITECTURE 3.6).
    pub metrics: bool,
    /// Whether the list is looked at: the document is visible and the list's editor on screen,
    /// whatever its columns. While it is not, nothing is read of why its items fail or wait, and
    /// what it holds stays drawn.
    pub seen: bool,
}

/// Changes the view of a list in place: the fields of [`ListQuery`] that
/// choose which of the list's rows show, in which order and how they are
/// counted and grouped. A change of anything else in a query, the space, the
/// resource, the namespaces, the selectors, the owners or `name_only`, is a
/// new subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SetView {
    pub id: SubscriptionId,
    /// The number of this view, which the webview counts up from 1: the
    /// query the list subscribed with is view 0. The first batch that
    /// reflects this view carries it in [`ListBatch::view`], so the webview
    /// knows which rows answer which query.
    pub view: u32,
    pub text: Option<String>,
    pub columns: Option<BTreeMap<String, bool>>,
    pub sort: Option<Sort>,
    pub count_by: Option<String>,
    pub group_by: Option<Grouping>,
    pub values: Option<ColumnValues>,
}

/// What `list_query` reads: the first `rows` of the rows `query` keeps, in its order
/// (ARCHITECTURE 3.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct FirstRows {
    pub query: ListQuery,
    pub rows: u32,
}

/// What [`FirstRows`] reads, as a list's batch holds it once its parts have settled: `rows` come
/// in the query's order with the cells of `columns`, and the rest is as [`ListBatch`] says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ListedRows {
    pub total: u32,
    /// Empty until a part has listed.
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    /// With `count_by`, as [`ListBatch::counts`] says.
    pub counts: Option<Vec<ValueCount>>,
    pub status: ViewState,
    pub parts: Parts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Ack {
    pub id: SubscriptionId,
    pub seq: u32,
}

/// One flush of a subscription. Rust sends the next batch only after the
/// webview acknowledged this one's `seq`, and coalesces changes meanwhile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ListBatch {
    pub seq: u32,
    /// The number of the view this batch reflects: that of the last
    /// [`SetView`] the list had taken when it built the batch, 0 before any.
    /// Several changes that arrive while a batch waits for its ack are taken
    /// together, so a batch may skip the numbers between.
    pub view: u32,
    /// Rows matching the query, in or out of the window, those of closed
    /// groups included.
    pub total: u32,
    /// Present in the first batch and whenever the server's columns change.
    pub columns: Option<Vec<Column>>,
    /// Present when the window's items or their order changed. The view keeps
    /// exactly these items, and the rows and groups they name.
    pub window: Option<Window>,
    /// Rows of the window that entered it or changed.
    pub upserts: Vec<Row>,
    /// Groups of the window that entered it or changed; the whole list of
    /// groups is never sent.
    pub groups: Vec<RowGroup>,
    /// The whole sequence, present in the first batch and whenever it changes.
    pub runs: Option<Vec<Run>>,
    /// The largest CPU and Memory among the workloads' groups where the list
    /// is grouped by Workload, else among its rows; present with the first
    /// sample of any and whenever either changes.
    pub largest: Option<Largest>,
    /// The state of the rows the list shows: the least ready of the parts
    /// whose rows it holds, a part that has listed and waits for a watch
    /// counting as `stale`. While it holds no part's rows, the least ready
    /// of the parts still on their way, one whose first list broke off
    /// counting as `connecting`, and once none is, the worst refusal. So
    /// `ready`, `relisting` and `stale` say that some part's rows are shown.
    pub status: ViewState,
    /// Present in the first batch and whenever a part's state changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parts: Option<Parts>,
    /// With `count_by`: the matching rows per value of that column, an empty
    /// one for a Health that is not known, so they sum to every row; present
    /// in the first batch and whenever a count changes.
    pub counts: Option<Vec<ValueCount>>,
    /// For a list with metric columns: whether their samples arrive,
    /// present once a scope has answered or failed, and whenever it
    /// changes. Before a scope has answered, a list says the failure its
    /// last request ended in, if the core remembers one, so its first batch
    /// that shows rows has it, and the first answers correct it; with none
    /// remembered it says none, but for a stale API, which says
    /// `unavailable` with the columns. It keeps the state it said while its
    /// scopes are asked again.
    pub metrics: Option<MetricsState>,
    /// For a list of a kind that owns pods: whether it reads their pods, which its Health column
    /// says what they say, present in the first batch and whenever it changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub joined: Option<PodsJoin>,
    /// The rows an extension's rule could not tell the health of, present
    /// whenever that changes, with no rows once it told every one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub health_unread: Option<HealthUnread>,
}

/// How many rows have no health since an extension's rule failed on them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct HealthUnread {
    pub rows: u32,
    /// The extension's title.
    pub extension: String,
    /// What the rule failed with on the first row it failed on, which may be
    /// told by now, or that it took too long and is not asked again.
    pub message: String,
}

/// Whether a list of a kind that owns pods reads their pods (ARCHITECTURE 3.4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum PodsJoin {
    /// It reads them, in the scope of the list: its Health column says what they say.
    Read,
    /// The list reads more namespaces than its share of its context's watches, those it names or,
    /// for all namespaces, those the person may list, so it reads no pods, and its health comes
    /// from its own columns alone.
    PastShare,
    /// The cluster refused the pods, or the ReplicaSets that say whose pods they are, or opening
    /// them panicked (`internal.panic`), so the list reads none.
    Refused { error: IpcError },
    /// It reads them in the list's other namespaces, but the cluster refused the pods, or the
    /// ReplicaSets that say whose pods they are, in `namespaces`, whose rows take their health
    /// from their own columns alone, and have none where those say none; `error` is one of those
    /// refusals, the pods' before the ReplicaSets'.
    RefusedIn {
        namespaces: Vec<String>,
        error: IpcError,
    },
}

/// The upstreams a list reads: one for the cluster, or one per namespace
/// (ARCHITECTURE 3.7). A part's rows are in the list once it has listed and
/// while it is not refused, whatever the other parts are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Parts {
    pub count: u32,
    /// The parts that are not ready, each with its own state.
    pub unready: Vec<PartState>,
    /// For every namespace, the namespaces it leaves out because the person
    /// may not list the resource there; 0 for a selection, or for a
    /// cluster-wide part.
    pub omitted: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PartState {
    pub part: Part,
    pub state: ViewState,
    /// Its rows are in the list: it has listed and is not refused.
    pub shown: bool,
}

/// What one part reads. A webview that meets a kind it does not know
/// counts the part without naming it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Part {
    Cluster,
    Namespace { name: String },
}

/// What the Metrics API of a context answers. A context that does not
/// serve it has no metric columns and no usage, and so no state, but for
/// the one `Absent` says to an open object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum MetricsState {
    /// It answers, and a row without a sample has none yet; also what a
    /// `waiting` usage says before any answer came.
    Ready,
    /// Served and not answering, as while metrics-server is down.
    Unavailable,
    /// The person may not list these metrics.
    Forbidden,
    /// Said only in a `Usage`, once, when the context stops serving the
    /// resource while the usage part is shown: the usage holds no figures
    /// and the webview draws none.
    Absent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ValueCount {
    pub value: String,
    pub count: u32,
}

/// A group of a list's sequence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct RowGroup {
    /// The column's text, empty for the rows that have none, and of the
    /// Workload column the workload, as `Deployment.apps/payments/api`: what
    /// [`Grouping::toggled`] names.
    pub id: String,
    /// The group's matching rows, open or closed.
    pub rows: u32,
    /// With `count_by`: the group's rows per value of that column, counted
    /// before `values` drops any and ordered as the list's counts are,
    /// largest first; empty without it.
    pub counts: Vec<ValueCount>,
    /// With the Workload column: the workload the group is of.
    pub workload: Option<Workload>,
}

/// The workload of a group, over the pods the labels and the text keep,
/// whatever `values` drops.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Workload {
    /// The workload as a row of the list's own columns, its id the group's.
    pub row: Row,
    /// What it opens: the Deployment, StatefulSet, …; the pod itself where
    /// nothing owns it; none for static pods of one name on several nodes.
    pub object: Option<ObjectRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Window {
    /// An index into the items, as in [`SetWindow`].
    pub start: u32,
    pub items: Vec<Item>,
}

impl Window {
    /// The rows among its items, in their order.
    pub fn rows(&self) -> impl Iterator<Item = &RowId> {
        self.items.iter().filter_map(|item| match item {
            Item::Row(id) => Some(id),
            Item::Group { .. } | Item::Caption { .. } => None,
        })
    }
}

/// One item of a list's sequence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(untagged)]
pub enum Item {
    Row(RowId),
    /// The header of a group, by its [`RowGroup::id`], whose rows follow it
    /// where it is open.
    Group {
        group: String,
        open: bool,
    },
    /// What stands before the rows, or the groups, of one health.
    Caption {
        caption: RowHealth,
    },
}

/// What kind of item a [`Run`] is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ItemKind {
    Caption,
    Group,
    Row,
}

/// Alike items one after another in the sequence, which say the height of each
/// before it loads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Run {
    pub of: ItemKind,
    /// Each has a second line, as a row that fails or waits does in an
    /// annotated list.
    pub lined: bool,
    pub count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Largest {
    /// Nanocores.
    pub cpu: i64,
    /// Bytes.
    pub memory: i64,
}

/// The health of a row, the worst first, which is the order they sort in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum RowHealth {
    Failing,
    Pending,
    Healthy,
    Finished,
}

/// How the pods of a workload stand.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PodCounts {
    pub failing: u32,
    pub pending: u32,
    pub healthy: u32,
    pub finished: u32,
}

/// The second line of a row that fails or waits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Why {
    /// The Status of the pod it speaks of; none where the row is that pod, or where it speaks of
    /// no pod but of the events of a workload that is short of them.
    pub status: Option<String>,
    /// None until it is read, and where it could not be.
    pub said: Option<String>,
}

/// `context/namespace/name`, or `context/name` for cluster-scoped objects.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
pub struct RowId(pub String);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Row {
    pub id: RowId,
    /// RFC 3339; the webview renders Age columns from it.
    pub created: Option<String>,
    /// RFC 3339; when the core received the print of the durations in the
    /// columns that say `printsDuration`, such as `3 (5m ago)`, which count
    /// back from this time, so the webview draws them as of now. It moves
    /// when such a duration reads another age, or the same one after its
    /// step (an event that repeated), and a list sorted by those columns
    /// reads it too.
    pub received: String,
    /// Where the generated part of the object's name starts, in UTF-16
    /// units: after its `metadata.generateName`, or at a pod's
    /// `pod-template-hash` within it, so `api-7f9c8d6b5-x2kq9` reads `api-`
    /// before what was generated. Null for a name the API server did not
    /// generate.
    pub generated: Option<u32>,
    /// One per column; null in Age columns.
    pub cells: Vec<Cell>,
    /// How the pods of a workload stand: of a workload's row, and of a row of
    /// a Deployment, a StatefulSet, a DaemonSet or a ReplicaSet that wants
    /// pods.
    pub pods: Option<PodCounts>,
    /// Present where the row's second line speaks of a pod.
    pub why: Option<Why>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(untagged)]
pub enum Cell {
    Null,
    Bool(bool),
    Int(i64),
    Number(f64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    pub name: String,
    pub kind: ColumnKind,
    /// 0 is shown by default; higher only in the wide view.
    pub priority: i32,
    /// Its text cells hold a duration the server printed, alone (`5m`) or
    /// after a pod's count of restarts (`3 (5m ago)`), which counts back
    /// from the row's `received`; absent where false, as for most columns.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prints_duration: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ColumnKind {
    String,
    Integer,
    Number,
    Boolean,
    Date,
    Age,
    /// Measured CPU, an integer of nanocores; null without a sample.
    Cpu,
    /// Measured memory, an integer of bytes; null without a sample.
    Memory,
    /// The health of each row, a [`RowHealth`] as text, empty where it is not known: the list's
    /// health column, which nothing draws.
    Health,
    /// The workload a pod is part of, as `Deployment.apps/payments/api`: a pods list's column to
    /// group by, which nothing draws.
    Workload,
    Other,
}

/// The state of a subscription, or of one part of a list (ARCHITECTURE 3.7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum ViewState {
    /// Waiting for a stream slot of its context.
    Queued,
    Connecting {
        /// The last failure that may pass, which each retry meets.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        cause: Option<IpcError>,
    },
    Syncing {
        loaded: u32,
    },
    Ready,
    /// The cluster answers, and what it has is listed again.
    Relisting,
    /// No event or bookmark in time, the stream broke, or the credentials were
    /// rejected after a whole list; reconnecting.
    Stale {
        /// The last failure that may pass, which each retry meets:
        /// `server.unauthorized` for rejected credentials.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        cause: Option<IpcError>,
    },
    Forbidden {
        verb: String,
        resource: String,
    },
    /// The credentials were rejected before a whole list, so there is nothing
    /// to show; the view offers to sign in.
    Unauthorized,
    Error {
        error: IpcError,
    },
}

impl ViewState {
    /// What the cluster's refusal says as an error: none for a state that is
    /// not one.
    pub fn refusal(&self) -> Option<IpcError> {
        match self {
            ViewState::Forbidden { verb, resource } => Some(IpcError::new(
                ErrorCode::ServerForbidden,
                format!("You may not {verb} {resource}."),
            )),
            ViewState::Unauthorized => Some(IpcError::new(
                ErrorCode::ServerUnauthorized,
                "The cluster does not accept the credentials.",
            )),
            ViewState::Error { error } => Some(error.clone()),
            _ => None,
        }
    }
}
