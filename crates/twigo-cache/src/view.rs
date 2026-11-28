//! Query views (ARCHITECTURE 3.4): a subscription's rows filtered, counted,
//! grouped, sorted and windowed in Rust, kept in an ordered index that each
//! change updates in O(log n), and the batches that tell the webview what
//! changed in its window.
//!
//! A list of pods or nodes joins their metrics as two columns (ARCHITECTURE
//! 3.6): each row reads the sample of its namespace and name, kept apart
//! from the row.

mod filter;
pub(crate) mod labels;
mod sort;

use std::borrow::Cow;
#[cfg(test)]
use std::cell::Cell as Counter;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use indexset::BTreeSet;
use jiff::Timestamp;
use twigo_ipc::{
    self as ipc, ColumnValues, Grouping, IpcError, ListBatch, ListQuery, MetricsState, Parts,
    RowGroup, RowId, SetView, ValueCount, ViewState,
};

use crate::hub::Delta;
use crate::metrics::{self, Api, Kind, Sample, Scope};
use crate::printed;
use crate::store::RowKey;
use crate::table::{Cell, Column, ColumnKind, Row};

use labels::Selector;
use sort::{SortKey, natural};

pub use filter::TextFilter;

#[cfg(test)]
thread_local! {
    /// The rows `insert` was asked to place on this thread, which a test of one runtime counts.
    static INSERTS: Counter<usize> = const { Counter::new(0) };
}

#[cfg(test)]
pub(crate) fn take_inserts() -> usize {
    INSERTS.with(|inserts| inserts.replace(0))
}

#[cfg(test)]
thread_local! {
    /// The batches `batch` computed on this thread, which a test of one runtime counts.
    static COMPUTES: Counter<usize> = const { Counter::new(0) };
}

#[cfg(test)]
pub(crate) fn take_computes() -> usize {
    COMPUTES.with(|computes| computes.replace(0))
}

/// The column a list without a sort of its own is sorted by, and which
/// the text filter always reads.
const NAME: &str = "Name";
/// The column Rust adds after Name for a namespaced resource shown in
/// more than one namespace (ARCHITECTURE 4.4).
const NAMESPACE: &str = "Namespace";
const CPU: &str = "CPU";
const MEMORY: &str = "Memory";

/// What a query asks of its rows, checked once.
#[derive(Debug, Clone)]
pub struct Spec {
    context: String,
    namespace_column: bool,
    labels: Option<Selector>,
    owners: Option<HashSet<String>>,
    shape: Shape,
    metrics: Option<Kind>,
    /// The list reads all namespaces from the cluster-wide upstream, so the
    /// cluster's metrics may be asked for them too.
    cluster_wide: bool,
}

impl Spec {
    /// Refuses a label selector or a regex that does not parse.
    pub fn new(context: &str, query: &ListQuery) -> Result<Self, IpcError> {
        Ok(Self {
            context: context.to_owned(),
            namespace_column: query.namespaced
                && query.namespaces.iter().collect::<HashSet<_>>().len() != 1,
            labels: query
                .label_selector
                .as_deref()
                .map(Selector::parse)
                .transpose()?,
            owners: query
                .owners
                .as_ref()
                .map(|uids| uids.iter().cloned().collect()),
            shape: Shape::parse(
                query.text.as_deref(),
                query.columns.as_ref(),
                query.sort.as_ref(),
                query.count_by.as_deref(),
                query.group_by.as_ref(),
                query.values.as_ref(),
            )?,
            metrics: Kind::of(&query.gvr.group, &query.gvr.version, &query.gvr.resource),
            cluster_wide: query.namespaced && query.namespaces.is_empty(),
        })
    }

    pub fn metrics(&self) -> Option<Kind> {
        self.metrics
    }
}

/// The part of a query that a list changes in place (ARCHITECTURE 3.4): which
/// rows show, in which order, and how they are counted and grouped.
#[derive(Debug, Clone)]
pub struct Shape {
    text: Option<TextFilter>,
    choices: Option<BTreeMap<String, bool>>,
    sort: Option<ipc::Sort>,
    count_by: Option<String>,
    group_by: Option<(String, HashSet<String>)>,
    values: Option<(String, HashSet<String>)>,
}

impl Shape {
    /// Refuses a regex that does not parse.
    pub fn new(request: &SetView) -> Result<Self, IpcError> {
        Self::parse(
            request.text.as_deref(),
            request.columns.as_ref(),
            request.sort.as_ref(),
            request.count_by.as_deref(),
            request.group_by.as_ref(),
            request.values.as_ref(),
        )
    }

    fn parse(
        text: Option<&str>,
        choices: Option<&BTreeMap<String, bool>>,
        sort: Option<&ipc::Sort>,
        count_by: Option<&str>,
        group_by: Option<&Grouping>,
        values: Option<&ColumnValues>,
    ) -> Result<Self, IpcError> {
        Ok(Self {
            text: match text {
                Some(text) => TextFilter::parse(text)?,
                None => None,
            },
            choices: choices.cloned(),
            sort: sort.cloned(),
            count_by: count_by.map(str::to_owned),
            group_by: group_by.map(|grouping| {
                (
                    grouping.column.clone(),
                    grouping.collapsed.iter().cloned().collect(),
                )
            }),
            values: values.map(|values| {
                (
                    values.column.clone(),
                    values.values.iter().cloned().collect(),
                )
            }),
        })
    }
}

#[cfg(test)]
impl Shape {
    pub(crate) fn of(change: impl FnOnce(&mut SetView)) -> Self {
        let mut view = SetView {
            id: ipc::SubscriptionId(0),
            view: 0,
            text: None,
            columns: None,
            sort: None,
            count_by: None,
            group_by: None,
            values: None,
        };
        change(&mut view);
        Self::new(&view).expect("a shape that parses")
    }
}

/// Where a column of the webview's comes from.
#[derive(Debug, Clone, Copy)]
enum Source {
    Namespace,
    Cell(usize),
    Metric(Metric),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Metric {
    Cpu,
    Memory,
}

/// The query resolved against the server's columns: a choice, a sort, a
/// count, a group or values for a column the list lacks does nothing.
struct Layout {
    server: Arc<[Column]>,
    metrics: bool,
    wire: Vec<ipc::Column>,
    sources: Vec<Source>,
    /// What the text filter reads.
    text: Vec<usize>,
    sort: Option<usize>,
    descending: bool,
    sort_metric: bool,
    count: Option<usize>,
    /// The group column and the collapsed values.
    group: Option<(usize, HashSet<String>)>,
    values: Option<(usize, HashSet<String>)>,
}

impl Layout {
    fn new(spec: &Spec, server: Arc<[Column]>, metrics: bool) -> Self {
        // The metric columns come with the server's, in one batch.
        let metrics = metrics && !server.is_empty();
        let mut wire = Vec::with_capacity(server.len() + 3);
        let mut sources = Vec::with_capacity(server.len() + 3);
        let metric_columns = |wire: &mut Vec<ipc::Column>, sources: &mut Vec<Source>| {
            for (name, kind, metric) in [
                (CPU, ipc::ColumnKind::Cpu, Metric::Cpu),
                (MEMORY, ipc::ColumnKind::Memory, Metric::Memory),
            ] {
                wire.push(added(name, kind));
                sources.push(Source::Metric(metric));
            }
        };
        let mut placed = !metrics;
        for (at, column) in server.iter().enumerate() {
            if !placed && column.kind == ColumnKind::Age {
                metric_columns(&mut wire, &mut sources);
                placed = true;
            }
            wire.push(ipc::Column {
                name: column.name.to_string(),
                kind: kind(column.kind),
                priority: column.priority,
                prints_duration: column.prints_duration,
            });
            sources.push(Source::Cell(at));
            if at == 0 && spec.namespace_column {
                wire.push(added(NAMESPACE, ipc::ColumnKind::String));
                sources.push(Source::Namespace);
            }
        }
        if !placed {
            metric_columns(&mut wire, &mut sources);
        }
        let shape = &spec.shape;
        let find = |name: &str| wire.iter().position(|column| column.name == name);
        let find_text =
            |name: &str| find(name).filter(|&at| !matches!(sources[at], Source::Metric(_)));
        let text = wire
            .iter()
            .enumerate()
            .filter(|(at, column)| {
                !matches!(sources[*at], Source::Metric(_))
                    && (column.name == NAME
                        || shape
                            .choices
                            .as_ref()
                            .and_then(|choices| choices.get(&column.name).copied())
                            .unwrap_or(column.priority == 0))
            })
            .map(|(at, _)| at)
            .collect();
        let chosen = shape
            .sort
            .as_ref()
            .and_then(|sort| Some((find(&sort.column)?, sort.descending)));
        let (sort, descending) = match chosen {
            Some((at, descending)) => (Some(at), descending),
            None => (find(NAME), false),
        };
        let sort_metric = sort.is_some_and(|at| matches!(sources[at], Source::Metric(_)));
        let count = shape.count_by.as_deref().and_then(find_text);
        let group = shape
            .group_by
            .as_ref()
            .and_then(|(column, collapsed)| Some((find_text(column)?, collapsed.clone())));
        let values = shape
            .values
            .as_ref()
            .and_then(|(column, values)| Some((find_text(column)?, values.clone())));
        Self {
            server,
            metrics,
            wire,
            sources,
            text,
            sort,
            descending,
            sort_metric,
            count,
            group,
            values,
        }
    }

    /// Whether the same rows pass, count and group, a collapsed group aside.
    fn keeps_rows_of(&self, other: &Self) -> bool {
        self.text == other.text
            && self.count == other.count
            && self.values == other.values
            && self.group.as_ref().map(|(at, _)| at) == other.group.as_ref().map(|(at, _)| at)
    }

    fn orders_as(&self, other: &Self) -> bool {
        self.sort == other.sort
            && self.descending == other.descending
            && self.sort_metric == other.sort_metric
    }

    fn cell<'a>(&self, row: &'a Row, sample: Option<&Sample>, at: usize) -> Cow<'a, Cell> {
        match self.sources[at] {
            Source::Namespace => Cow::Owned(match &row.meta.namespace {
                Some(namespace) => Cell::Text(namespace.clone()),
                None => Cell::Null,
            }),
            Source::Cell(at) => row
                .cells
                .get(at)
                .map_or(Cow::Owned(Cell::Null), Cow::Borrowed),
            Source::Metric(metric) => Cow::Owned(match (metric, sample) {
                (_, None) => Cell::Null,
                (Metric::Cpu, Some(sample)) => Cell::Int(sample.cpu),
                (Metric::Memory, Some(sample)) => Cell::Int(sample.memory),
            }),
        }
    }

    /// A metric is no text for the filter, the counts, the groups or the values.
    fn text<'a>(&self, row: &'a Row, at: usize) -> Cow<'a, str> {
        match self.sources[at] {
            Source::Namespace => row.meta.namespace.as_deref().unwrap_or_default().into(),
            Source::Cell(at) => row.cells.get(at).map_or("".into(), filter::text),
            Source::Metric(_) => "".into(),
        }
    }

    /// What the text filter reads of a column: of a duration the server
    /// printed, the count only, since its age on screen is no longer the
    /// printed one.
    fn filtered<'a>(&self, row: &'a Row, at: usize) -> Cow<'a, str> {
        match self.cell(row, None, at) {
            Cow::Borrowed(Cell::Text(text)) if self.wire[at].prints_duration => {
                printed::filtered(text).into()
            }
            _ => self.text(row, at),
        }
    }

    fn sort_key(&self, row: &Row, sample: Option<&Sample>) -> SortKey {
        let Some(at) = self.sort else {
            return SortKey::Null;
        };
        match &*self.cell(row, sample, at) {
            Cell::Text(text) if self.wire[at].prints_duration => {
                SortKey::printed(text, row.meta.received)
            }
            cell => SortKey::of(cell, row.meta.created),
        }
    }

    fn wire_row(&self, row: &Row, sample: Option<&Sample>, id: &str) -> ipc::Row {
        let cells = (0..self.wire.len())
            .map(|at| match &*self.cell(row, sample, at) {
                Cell::Null | Cell::Age => ipc::Cell::Null,
                Cell::Bool(value) => ipc::Cell::Bool(*value),
                Cell::Int(value) => ipc::Cell::Int(*value),
                Cell::Number(value) => ipc::Cell::Number(*value),
                Cell::Text(text) => ipc::Cell::Text(text.to_string()),
            })
            .collect();
        ipc::Row {
            id: RowId(id.to_owned()),
            created: row.meta.created_at().map(|created| created.to_string()),
            received: format!(
                "{:.3}",
                Timestamp::from_millisecond(row.meta.received)
                    .expect("milliseconds that a Timestamp gave")
            ),
            generated: row.meta.generated,
            cells,
        }
    }
}

/// A column Rust adds to the server's: always shown, printing no duration.
fn added(name: &str, kind: ipc::ColumnKind) -> ipc::Column {
    ipc::Column {
        name: name.to_owned(),
        kind,
        priority: 0,
        prints_duration: false,
    }
}

fn kind(kind: ColumnKind) -> ipc::ColumnKind {
    match kind {
        ColumnKind::String => ipc::ColumnKind::String,
        ColumnKind::Integer => ipc::ColumnKind::Integer,
        ColumnKind::Number => ipc::ColumnKind::Number,
        ColumnKind::Boolean => ipc::ColumnKind::Boolean,
        ColumnKind::Date => ipc::ColumnKind::Date,
        ColumnKind::Age => ipc::ColumnKind::Age,
        ColumnKind::Other => ipc::ColumnKind::Other,
    }
}

/// A group column's text, ordered as groups are: naturally, the empty
/// value last.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GroupKey(Arc<str>);

impl Ord for GroupKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0
            .is_empty()
            .cmp(&other.0.is_empty())
            .then_with(|| natural(&self.0, &other.0))
    }
}

impl PartialOrd for GroupKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A row's place in the index: by its group, then by its sort key in the
/// query's direction, then by its id, ascending either way.
#[derive(Debug, Clone)]
struct Entry {
    group: Option<GroupKey>,
    key: SortKey,
    id: Arc<str>,
    row: RowKey,
    descending: bool,
    /// A row without a sample is no zero, so it comes last whichever the direction.
    empty_last: bool,
}

impl Ord for Entry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.group.cmp(&other.group).then_with(|| {
            let order = match (&self.key, &other.key) {
                (SortKey::Null, SortKey::Null) => Ordering::Equal,
                (SortKey::Null, _) if self.empty_last => Ordering::Greater,
                (_, SortKey::Null) if self.empty_last => Ordering::Less,
                (a, b) if self.descending => b.cmp(a),
                (a, b) => a.cmp(b),
            };
            order.then_with(|| natural(&self.id, &other.id))
        })
    }
}

impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Entry {}

/// A row that passes the labels and the text: it is counted, and is in the
/// index unless the values drop it.
struct Tracked {
    row: Arc<Row>,
    sample: Option<Arc<Sample>>,
    id: Arc<str>,
    count: Option<Box<str>>,
    group: Option<GroupKey>,
    entry: Option<Entry>,
}

/// The rows of one value of the group column that the labels and the text
/// keep, which its counts count.
#[derive(Default)]
struct Group {
    tracked: u32,
    /// Those in the index.
    rows: u32,
    counts: HashMap<Box<str>, u32>,
}

/// What the webview holds: the last batches' window, rows and counts.
#[derive(Default)]
struct Sent {
    view: u32,
    columns: Option<Vec<ipc::Column>>,
    start: u32,
    ids: Vec<Arc<str>>,
    rows: HashMap<Arc<str>, (Arc<Row>, Option<Usage>)>,
    total: u32,
    status: Option<ViewState>,
    parts: Option<Parts>,
    counts: Option<Vec<ValueCount>>,
    groups: Option<Vec<RowGroup>>,
    metrics: Option<MetricsState>,
}

type Usage = (i64, i64);

struct Metrics {
    kind: Kind,
    reported: Option<MetricsState>,
    stale: bool,
    /// By namespace, none for a node, and name.
    names: HashMap<Box<str>, HashMap<Box<str>, RowKey>>,
}

pub struct QueryView {
    spec: Spec,
    layout: Layout,
    rows: HashMap<RowKey, Tracked>,
    index: BTreeSet<Entry>,
    counts: HashMap<Box<str>, u32>,
    /// In the index's order, so the groups' rows add up to their place in it.
    groups: BTreeMap<GroupKey, Group>,
    window: (u32, u32),
    sent: Sent,
    seq: u32,
    /// The view the batches reflect, as the webview numbered it.
    view: u32,
    /// None while the context serves no metrics for the list's resource.
    metrics: Option<Metrics>,
    /// Rows that entered the index without a sample since `sample_entered` last ran.
    entered: Vec<RowKey>,
    /// After a change of text the view holds no row and no index, only the samples its rows had,
    /// until the source's `Delta::Reset` of every row the text keeps.
    awaiting: Option<HashMap<RowKey, Arc<Sample>>>,
    /// Something a batch compares changed since the last one was computed.
    dirty: bool,
}

impl QueryView {
    pub fn new(spec: Spec) -> Self {
        let layout = Layout::new(&spec, Arc::default(), false);
        Self {
            spec,
            layout,
            rows: HashMap::new(),
            index: BTreeSet::new(),
            counts: HashMap::new(),
            groups: BTreeMap::new(),
            window: (0, 0),
            sent: Sent::default(),
            seq: 0,
            view: 0,
            metrics: None,
            entered: Vec::new(),
            awaiting: None,
            dirty: true,
        }
    }

    pub fn apply(&mut self, delta: Delta<Row>) {
        match &delta {
            Delta::Changed { upserted, removed } if upserted.is_empty() && removed.is_empty() => {
                return;
            }
            _ => self.dirty = true,
        }
        match delta {
            Delta::Reset { rows, columns } => {
                let columns = columns.unwrap_or_default();
                if *columns != *self.layout.server {
                    self.layout = Layout::new(&self.spec, columns, self.metrics.is_some());
                }
                let held = match self.awaiting.take() {
                    Some(held) => held,
                    None => self.forget_rows(),
                };
                for row in rows {
                    let sample = held.get(&RowKey::of(&row.meta)).cloned();
                    self.insert(row, sample);
                }
            }
            Delta::Changed { .. } if self.awaiting.is_some() => {}
            Delta::Changed { upserted, removed } => {
                for key in &removed {
                    self.remove(key);
                }
                for row in upserted {
                    let sample = self.remove(&RowKey::of(&row.meta));
                    self.insert(row, sample);
                }
            }
        }
    }

    pub fn sorts_by_metric(&self) -> bool {
        self.layout.sort_metric
    }

    /// The CPU and Memory columns come and go with the API, as a change of the columns.
    pub fn set_api(&mut self, api: Api) {
        let Some(kind) = self.spec.metrics else {
            return;
        };
        let served = api.columns(kind);
        let stale = api.stale();
        match (&mut self.metrics, served) {
            (Some(metrics), true) => {
                self.dirty |= metrics.stale != stale;
                metrics.stale = stale;
            }
            (None, false) => {}
            (_, served) => {
                self.dirty = true;
                self.metrics = served.then(|| Metrics {
                    kind,
                    reported: None,
                    stale,
                    names: HashMap::new(),
                });
                self.rebuild();
            }
        }
    }

    fn clear(&mut self) {
        self.index.clear();
        self.counts.clear();
        self.groups.clear();
    }

    /// Drops every row and its place, and gives back the samples the rows had.
    fn forget_rows(&mut self) -> HashMap<RowKey, Arc<Sample>> {
        let samples = self
            .rows
            .drain()
            .filter_map(|(key, tracked)| Some((key, tracked.sample?)))
            .collect();
        self.clear();
        if let Some(metrics) = &mut self.metrics {
            metrics.names.clear();
        }
        samples
    }

    fn layout(&self) -> Layout {
        Layout::new(
            &self.spec,
            Arc::clone(&self.layout.server),
            self.metrics.is_some(),
        )
    }

    fn rebuild(&mut self) {
        self.layout = self.layout();
        self.place_again();
    }

    fn place_again(&mut self) {
        let tracked: Vec<_> = self
            .rows
            .drain()
            .map(|(_, tracked)| (tracked.row, tracked.sample))
            .collect();
        self.clear();
        for (row, sample) in tracked {
            self.insert(row, sample.filter(|_| self.metrics.is_some()));
        }
    }

    /// Orders the rows it holds anew, which counts, groups and keeps as before.
    fn order_again(&mut self) {
        self.index.clear();
        let layout = &self.layout;
        let mut entries = Vec::with_capacity(self.rows.len());
        for tracked in self.rows.values_mut() {
            let Some(entry) = &mut tracked.entry else {
                continue;
            };
            entry.key = layout.sort_key(&tracked.row, tracked.sample.as_deref());
            entry.descending = layout.descending;
            entry.empty_last = layout.sort_metric;
            entries.push(entry.clone());
        }
        entries.sort_unstable();
        for entry in entries {
            self.index.insert(entry);
        }
    }

    /// Changes the shape of the query in place, and numbers it `view`, which the batches
    /// reflect from the next on. Returns whether the rows must come again from their source:
    /// the view holds only the rows its text keeps, so it drops its rows and waits for a
    /// `Delta::Reset` of every row the labels keep, which a `Delta::Changed` meanwhile has no
    /// index to join. Any other change is made of the rows it holds.
    #[must_use]
    pub fn reshape(&mut self, view: u32, shape: Shape) -> bool {
        self.dirty = true;
        self.view = view;
        let old = &self.spec.shape;
        let again =
            old.text != shape.text || (shape.text.is_some() && old.choices != shape.choices);
        self.spec.shape = shape;
        let layout = self.layout();
        let held = std::mem::replace(&mut self.layout, layout);
        if again {
            let samples = self.forget_rows();
            self.awaiting.get_or_insert_default().extend(samples);
            return true;
        }
        if !held.keeps_rows_of(&self.layout) {
            self.place_again();
        } else if !held.orders_as(&self.layout) {
            self.order_again();
        }
        false
    }

    /// The hub settled the list's all namespaces on the namespaces the person
    /// may list, so the cluster's metrics are never asked for it.
    pub fn resolved(&mut self) {
        self.spec.cluster_wide = false;
    }

    /// The namespaces of the window's rows, or every one of the list when it is sorted by a
    /// metric, which for a list of all namespaces adds the cluster: one request, with the
    /// namespaces to fall back on when it is refused (ARCHITECTURE 3.6).
    pub fn wants(&self, reading: bool) -> HashSet<Scope> {
        let Some(metrics) = self.metrics.as_ref().filter(|_| reading) else {
            return HashSet::new();
        };
        if self.rows.is_empty() {
            return HashSet::new();
        }
        if metrics.kind == Kind::Nodes {
            return HashSet::from([Scope::Cluster]);
        }
        let namespaces: HashSet<&str> = if self.layout.sort_metric {
            metrics.names.keys().map(|name| &**name).collect()
        } else {
            self.shown()
                .iter()
                .filter_map(|entry| self.rows[&entry.row].row.meta.namespace.as_deref())
                .collect()
        };
        let cluster = self.layout.sort_metric && self.spec.cluster_wide;
        namespaces
            .into_iter()
            .map(|namespace| Scope::Namespace(namespace.into()))
            .chain(cluster.then_some(Scope::Cluster))
            .collect()
    }

    pub fn samples(&mut self, update: metrics::Update) {
        let Some(metrics) = &mut self.metrics else {
            return;
        };
        let reported = update.said().or(metrics.reported);
        self.dirty |= reported != metrics.reported;
        metrics.reported = reported;
        for reset in update.resets {
            for (namespace, name, key) in self.named_in(&reset.scope) {
                self.set_sample(&key, reset.samples.get(&namespace, &name).cloned());
            }
        }
        for change in update.changes {
            let key = self
                .metrics
                .as_ref()
                .and_then(|metrics| metrics.names.get(&change.namespace)?.get(&change.name))
                .cloned();
            if let Some(key) = key {
                self.set_sample(&key, change.sample);
            }
        }
    }

    /// Gives the rows that entered the index since the last call the sample the poller already
    /// holds, which it tells no more of until it changes.
    pub fn sample_entered(&mut self, held: impl Fn(&str, &str) -> Option<Arc<Sample>>) {
        for key in std::mem::take(&mut self.entered) {
            let Some(tracked) = self
                .rows
                .get(&key)
                .filter(|tracked| tracked.sample.is_none())
            else {
                continue;
            };
            let found = held(
                tracked.row.meta.namespace.as_deref().unwrap_or_default(),
                &tracked.row.meta.name,
            )
            .filter(|found| found.taken_since(tracked.row.meta.created));
            if found.is_some() {
                self.set_sample(&key, found);
            }
        }
    }

    fn named_in(&self, scope: &Scope) -> Vec<(Box<str>, Box<str>, RowKey)> {
        let Some(metrics) = &self.metrics else {
            return Vec::new();
        };
        let all = |namespace: &str, names: &HashMap<Box<str>, RowKey>| -> Vec<_> {
            names
                .iter()
                .map(|(name, key)| (namespace.into(), name.clone(), key.clone()))
                .collect()
        };
        match scope {
            Scope::Cluster => metrics
                .names
                .iter()
                .flat_map(|(namespace, names)| all(namespace, names))
                .collect(),
            Scope::Namespace(namespace) => metrics
                .names
                .get(namespace)
                .map(|names| all(namespace, names))
                .unwrap_or_default(),
            Scope::Named { namespace, name } => metrics
                .names
                .get(namespace)
                .and_then(|names| names.get(name))
                .map(|key| (namespace.clone(), name.clone(), key.clone()))
                .into_iter()
                .collect(),
        }
    }

    fn set_sample(&mut self, key: &RowKey, sample: Option<Arc<Sample>>) {
        let Some(tracked) = self.rows.get_mut(key) else {
            return;
        };
        if tracked.sample == sample {
            return;
        }
        self.dirty = true;
        tracked.sample = sample;
        if !self.layout.sort_metric {
            return;
        }
        if let Some(entry) = &mut tracked.entry {
            let moved = self
                .layout
                .sort_key(&tracked.row, tracked.sample.as_deref());
            if moved != entry.key {
                self.index.remove(entry);
                entry.key = moved;
                self.index.insert(entry.clone());
            }
        }
    }

    /// The state its scopes last said, or the failure they last ended in before their first
    /// answer, kept while it reads nothing; none until there is one, but `unavailable` for a
    /// stale API, which discovery knows without a request, once the server's columns are known:
    /// the metric columns, and so the state, come with them.
    fn metrics_state(&self) -> Option<MetricsState> {
        let metrics = self.metrics.as_ref().filter(|_| self.layout.metrics)?;
        metrics
            .reported
            .or_else(|| metrics.stale.then_some(MetricsState::Unavailable))
    }

    /// The rows from `start` up to `end`, exclusive, of those the window
    /// reads: every row in the index, or those of the groups not collapsed.
    pub fn set_window(&mut self, start: u32, end: u32) {
        self.dirty |= self.window != (start, end);
        self.window = (start, end);
    }

    fn id(&self, row: &Row) -> Arc<str> {
        let context = &self.spec.context;
        let name = &row.meta.name;
        match &row.meta.namespace {
            Some(namespace) => format!("{context}/{namespace}/{name}").into(),
            None => format!("{context}/{name}").into(),
        }
    }

    fn insert(&mut self, row: Arc<Row>, sample: Option<Arc<Sample>>) {
        #[cfg(test)]
        INSERTS.with(|inserts| inserts.set(inserts.get() + 1));
        let layout = &self.layout;
        if let Some(labels) = &self.spec.labels
            && !labels.matches(&row.meta.labels)
        {
            return;
        }
        if let Some(owners) = &self.spec.owners
            && !row
                .meta
                .owners
                .iter()
                .any(|owner| owner.controller && owners.contains(&*owner.uid))
        {
            return;
        }
        if let Some(text) = &self.spec.shape.text
            && !text.keeps(layout.text.iter().map(|&at| layout.filtered(&row, at)))
        {
            return;
        }
        let count: Option<Box<str>> = layout.count.map(|at| layout.text(&row, at).into());
        if let Some(count) = &count {
            *self.counts.entry(count.clone()).or_default() += 1;
        }
        let kept = match &layout.values {
            Some((at, values)) => values.contains(&*layout.text(&row, *at)),
            None => true,
        };
        let group = layout
            .group
            .as_ref()
            .map(|(at, _)| GroupKey(layout.text(&row, *at).into()));
        if let Some(group) = &group {
            let tally = self.groups.entry(group.clone()).or_default();
            tally.tracked += 1;
            tally.rows += u32::from(kept);
            if let Some(count) = &count {
                *tally.counts.entry(count.clone()).or_default() += 1;
            }
        }
        let id = self.id(&row);
        let key = RowKey::of(&row.meta);
        let entry = kept.then(|| Entry {
            group: group.clone(),
            key: layout.sort_key(&row, sample.as_deref()),
            id: Arc::clone(&id),
            row: key.clone(),
            descending: layout.descending,
            empty_last: layout.sort_metric,
        });
        if let Some(entry) = &entry {
            self.index.insert(entry.clone());
        }
        if let Some(metrics) = &mut self.metrics {
            metrics
                .names
                .entry(row.meta.namespace.clone().unwrap_or_default())
                .or_default()
                .insert(row.meta.name.clone(), key.clone());
            if sample.is_none() {
                self.entered.push(key.clone());
            }
        }
        self.rows.insert(
            key,
            Tracked {
                row,
                sample,
                id,
                count,
                group,
                entry,
            },
        );
    }

    /// Its sample goes with it, and is given back for the row's next version.
    fn remove(&mut self, key: &RowKey) -> Option<Arc<Sample>> {
        let tracked = self.rows.remove(key)?;
        if let Some(metrics) = &mut self.metrics {
            let namespace = tracked.row.meta.namespace.as_deref().unwrap_or_default();
            if let Some(names) = metrics.names.get_mut(namespace) {
                if names.get(&tracked.row.meta.name) == Some(key) {
                    names.remove(&tracked.row.meta.name);
                }
                if names.is_empty() {
                    metrics.names.remove(namespace);
                }
            }
        }
        if let Some(value) = &tracked.count {
            uncount(&mut self.counts, value);
        }
        if let Some(group) = &tracked.group
            && let Some(tally) = self.groups.get_mut(group)
        {
            tally.tracked -= 1;
            tally.rows -= u32::from(tracked.entry.is_some());
            if let Some(value) = &tracked.count {
                uncount(&mut tally.counts, value);
            }
            if tally.tracked == 0 {
                self.groups.remove(group);
            }
        }
        if let Some(entry) = tracked.entry {
            self.index.remove(&entry);
        }
        tracked.sample
    }

    /// The matching rows per value of the count column, largest first.
    fn counts(&self) -> Option<Vec<ValueCount>> {
        self.spec.shape.count_by.as_ref()?;
        Some(sorted(&self.counts))
    }

    /// The groups that hold matching rows, in group order; none without a
    /// group column.
    fn groups(&self) -> Option<Vec<RowGroup>> {
        self.layout.group.as_ref()?;
        Some(
            self.groups
                .iter()
                .filter(|(_, group)| group.rows > 0)
                .map(|(value, group)| RowGroup {
                    value: value.0.to_string(),
                    rows: group.rows,
                    counts: sorted(&group.counts),
                })
                .collect(),
        )
    }

    /// The ranges of the index that the window reads, in order: all of it,
    /// or with a group column those of the groups not collapsed.
    fn readable(&self) -> Vec<Range<usize>> {
        let Some((_, collapsed)) = &self.layout.group else {
            return std::iter::once(0..self.index.len()).collect();
        };
        let mut ranges: Vec<Range<usize>> = Vec::new();
        let mut at = 0;
        for (value, group) in &self.groups {
            let next = at + group.rows as usize;
            if at < next && !collapsed.contains(&*value.0) {
                match ranges.last_mut() {
                    Some(last) if last.end == at => last.end = next,
                    _ => ranges.push(at..next),
                }
            }
            at = next;
        }
        ranges
    }

    /// The window's entries, of the rows it reads.
    fn shown(&self) -> Vec<&Entry> {
        let (start, end) = (self.window.0 as usize, self.window.1 as usize);
        let mut shown = Vec::new();
        let mut before = 0;
        for range in self.readable() {
            let from = start.max(before) - before;
            let to = end.min(before + range.len()).saturating_sub(before);
            if from < to {
                shown.extend(self.index.range_idx(range.start + from..range.start + to));
            }
            before += range.len();
        }
        shown
    }

    /// What changed for the webview since the last batch, if anything did:
    /// the window when its rows or their order changed, the rows that
    /// entered it or changed, and the total, the status, the parts, the
    /// columns and the counts and the groups when they changed. The view
    /// holds the rows of the parts that show, so what it sends is theirs.
    pub fn batch(&mut self, status: ViewState, parts: Parts) -> Option<ListBatch> {
        if !self.dirty
            && self.sent.status.as_ref() == Some(&status)
            && self.sent.parts.as_ref() == Some(&parts)
        {
            return None;
        }
        self.dirty = false;
        #[cfg(test)]
        COMPUTES.with(|computes| computes.set(computes.get() + 1));
        let first = self.seq == 0;
        let view_changed = self.view != self.sent.view;
        let columns_changed = self
            .sent
            .columns
            .as_ref()
            .is_none_or(|sent| *sent != self.layout.wire);
        if columns_changed {
            self.sent.rows.clear();
        }
        let total = self.index.len();
        let shown = self.shown();
        let ids: Vec<Arc<str>> = shown.iter().map(|entry| Arc::clone(&entry.id)).collect();
        let window_changed = first || self.window.0 != self.sent.start || ids != self.sent.ids;
        let mut rows = HashMap::with_capacity(shown.len());
        let mut upserts = Vec::new();
        for entry in &shown {
            let tracked = &self.rows[&entry.row];
            let usage = tracked
                .sample
                .as_deref()
                .map(|sample| (sample.cpu, sample.memory));
            let same = self
                .sent
                .rows
                .get(&entry.id)
                .is_some_and(|(sent, sent_usage)| {
                    unchanged(sent, &tracked.row) && *sent_usage == usage
                });
            if !same {
                upserts.push(self.layout.wire_row(
                    &tracked.row,
                    tracked.sample.as_deref(),
                    &tracked.id,
                ));
            }
            rows.insert(Arc::clone(&entry.id), (Arc::clone(&tracked.row), usage));
        }
        let total = u32::try_from(total).unwrap_or(u32::MAX);
        let counts = self.counts();
        let counts_changed = first || counts != self.sent.counts;
        let groups = self.groups();
        let groups_changed = groups != self.sent.groups;
        let parts_changed = self.sent.parts.as_ref() != Some(&parts);
        let metrics = self.metrics_state();
        let metrics_changed = metrics != self.sent.metrics;
        if !window_changed
            && !view_changed
            && !columns_changed
            && !counts_changed
            && !groups_changed
            && !parts_changed
            && !metrics_changed
            && upserts.is_empty()
            && total == self.sent.total
            && self.sent.status.as_ref() == Some(&status)
        {
            return None;
        }
        self.seq += 1;
        let batch = ListBatch {
            seq: self.seq,
            view: self.view,
            total,
            columns: columns_changed.then(|| self.layout.wire.clone()),
            window: window_changed.then(|| ipc::Window {
                start: self.window.0,
                ids: ids.iter().map(|id| RowId(id.to_string())).collect(),
            }),
            upserts,
            status: status.clone(),
            parts: parts_changed.then(|| parts.clone()),
            counts: if counts_changed { counts.clone() } else { None },
            groups: groups_changed.then(|| groups.clone().unwrap_or_default()),
            metrics: metrics.filter(|_| metrics_changed),
        };
        self.sent = Sent {
            view: self.view,
            columns: Some(self.layout.wire.clone()),
            start: self.window.0,
            ids,
            rows,
            total,
            status: Some(status),
            parts: Some(parts),
            counts,
            groups,
            metrics,
        };
        Some(batch)
    }
}

/// Counts largest first, then by value.
fn sorted(counts: &HashMap<Box<str>, u32>) -> Vec<ValueCount> {
    let mut sorted: Vec<ValueCount> = counts
        .iter()
        .map(|(value, count)| ValueCount {
            value: value.to_string(),
            count: *count,
        })
        .collect();
    sorted.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
    sorted
}

fn uncount(counts: &mut HashMap<Box<str>, u32>, value: &str) {
    if let Some(count) = counts.get_mut(value) {
        *count -= 1;
        if *count == 0 {
            counts.remove(value);
        }
    }
}

/// Nothing the webview shows of the row changed, its stamp included, which
/// its printed ages count back from.
fn unchanged(sent: &Arc<Row>, row: &Arc<Row>) -> bool {
    Arc::ptr_eq(sent, row)
        || (sent.cells == row.cells
            && sent.meta.created == row.meta.created
            && sent.meta.received == row.meta.received
            && sent.meta.generated == row.meta.generated)
}

#[cfg(test)]
mod tests;
