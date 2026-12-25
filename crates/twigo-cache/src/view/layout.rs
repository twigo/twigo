//! The columns of a list: what a query asks of its rows, checked once, and the query resolved
//! against the server's columns.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use jiff::Timestamp;
use twigo_ipc::{
    self as ipc, ColumnValues, Grouping, IpcError, ListQuery, PodCounts, PodsJoin, RowHealth,
    RowId, SetView,
};

use super::QueryView;
use super::filter::{self, TextFilter};
use super::health::{self, HealthFrom, READY, Rule, STATUS, Wanted};
use super::labels::Selector;
use super::sort::SortKey;
use crate::metrics::{Kind, Sample};
use crate::owners;
use crate::printed;
use crate::table::{Cell, Column, ColumnKind, Row, ratio};

/// The column a list whose rows have no health is sorted by without a sort of its own, and which
/// the text filter always reads.
pub(super) const NAME: &str = "Name";
/// The column Rust adds after Name for a namespaced resource shown in
/// more than one namespace (ARCHITECTURE 4.4).
const NAMESPACE: &str = "Namespace";
const CPU: &str = "CPU";
const MEMORY: &str = "Memory";
/// The column Rust adds to a list whose rows have a health (ARCHITECTURE 3.4).
const HEALTH: &str = "Health";
/// The column Rust adds to a pods list: the workload each pod is of (ARCHITECTURE 3.4).
pub(super) const WORKLOAD: &str = "Workload";
/// The column of a pods Table that holds how often a pod's containers restarted.
pub(super) const RESTARTS: &str = "Restarts";
/// What a Job's Status reads once it ran to completion or failed (`printJob` in kubernetes
/// v1.37.3).
const COMPLETE: &str = "Complete";
const FAILED: &str = "Failed";
/// The column that holds how many replicas a DaemonSet or a ReplicaSet wants.
const DESIRED: &str = "Desired";

/// What a query asks of its rows, checked once.
#[derive(Debug, Clone)]
pub struct Spec {
    pub(super) context: String,
    namespace_column: bool,
    pub(super) labels: Option<Selector>,
    pub(super) owners: Option<HashSet<String>>,
    name_only: bool,
    pub(super) shape: Shape,
    pub(super) metrics: Option<Kind>,
    pub(super) health: Option<Rule>,
    /// Rows that fail or wait have a second line, and each health a caption.
    pub(super) annotated: bool,
    /// The list reads all namespaces from the cluster-wide upstream, so the
    /// cluster's metrics may be asked for them too.
    pub(super) cluster_wide: bool,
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
            name_only: query.name_only,
            shape: Shape::parse(
                query.text.as_deref(),
                query.columns.as_ref(),
                query.sort.as_ref(),
                query.count_by.as_deref(),
                query.group_by.as_ref(),
                query.values.as_ref(),
            )?,
            metrics: Kind::of(&query.gvr.group, &query.gvr.version, &query.gvr.resource),
            health: health::rule(&query.gvr.group, &query.gvr.resource),
            annotated: query.annotated,
            cluster_wide: query.namespaced && query.namespaces.is_empty(),
        })
    }

    pub fn metrics(&self) -> Option<Kind> {
        self.metrics
    }

    /// Every row of the source is one of the view's.
    pub(super) fn takes_all(&self) -> bool {
        self.labels.is_none() && self.owners.is_none() && self.shape.text.is_none()
    }

    /// Whether the rows are pods, which the Workload column says the workloads of.
    pub fn is_pods(&self) -> bool {
        matches!(self.health, Some(Rule::Pod))
    }

    /// Whether the query groups a pods list by workload, which reads its ReplicaSets.
    pub(super) fn groups_by_workload(&self) -> bool {
        self.is_pods()
            && self
                .shape
                .group_by
                .as_ref()
                .is_some_and(|grouping| grouping.column == WORKLOAD)
    }
}

/// The part of a query that a list changes in place (ARCHITECTURE 3.4): which
/// rows show, in which order, and how they are counted and grouped.
#[derive(Debug, Clone)]
pub struct Shape {
    pub(super) text: Option<TextFilter>,
    pub(super) choices: Option<BTreeMap<String, bool>>,
    sort: Option<ipc::Sort>,
    pub(super) count_by: Option<String>,
    group_by: Option<Grouping>,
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
            group_by: group_by.cloned(),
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
    Workload,
    Health,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Metric {
    Cpu,
    Memory,
}

/// What a row is read with besides its own cells: what its list joins to it from outside its
/// upstream.
#[derive(Clone, Copy, Default)]
pub(super) struct Joins<'a> {
    pub(super) sample: Option<&'a Sample>,
    pub(super) health: Option<RowHealth>,
    /// The workload of a pod, as the Workload column says it.
    pub(super) workload: Option<&'a str>,
    /// Of a workload's row, how many of its pods that have not finished are healthy, of how many.
    pub(super) wanted: Option<(u64, u64)>,
    /// How the pods of a workload's row stand.
    pub(super) pods: Option<PodCounts>,
}

/// The query resolved against the server's columns: a choice, a sort, a
/// count, a group or values for a column the list lacks does nothing.
pub(super) struct Layout {
    pub(super) server: Arc<[Column]>,
    pub(super) metrics: bool,
    /// Where the health of the rows comes from, none without a Health column.
    pub(super) health: Option<HealthFrom>,
    /// Where the server's Ready is, where its cells are `ready/wanted`, and its Status.
    ratio: Option<usize>,
    status: Option<usize>,
    restarts: Option<usize>,
    /// Where a row of a kind with pods says how many are ready and, unless that cell says both,
    /// how many it wants.
    wanted: Option<(usize, Option<usize>)>,
    /// The pods it says are ready include those that stop.
    pub(super) counts_stopping: bool,
    pub(super) wire: Vec<ipc::Column>,
    sources: Vec<Source>,
    /// What the text filter reads.
    pub(super) text: Vec<usize>,
    sort: Option<usize>,
    /// The worst first, then by Name: the order of a list with a health and no sort of its own.
    pub(super) worst: bool,
    /// The sequence says where the rows of each health start.
    pub(super) captions: bool,
    pub(super) descending: bool,
    pub(super) sort_metric: bool,
    pub(super) count: Option<usize>,
    /// The group column, whether groups start closed and the groups that are the other way
    /// round.
    pub(super) group: Option<(usize, bool, HashSet<String>)>,
    /// The group column is Workload, whose groups have rows of their own.
    pub(super) by_workload: bool,
    pub(super) values: Option<(usize, HashSet<String>)>,
}

impl Layout {
    /// `joins` says whether the list joins its pods, which it then reads or not.
    pub(super) fn new(
        spec: &Spec,
        server: Arc<[Column]>,
        metrics: bool,
        joins: Option<&PodsJoin>,
    ) -> Self {
        // The metric columns come with the server's, in one batch.
        let metrics = metrics && !server.is_empty();
        let ratio = server
            .iter()
            .position(|column| &*column.name == READY && column.kind == ColumnKind::String);
        let status = server
            .iter()
            .position(|column| &*column.name == STATUS && column.kind == ColumnKind::String);
        let restarts = server.iter().position(|column| &*column.name == RESTARTS);
        let number = |name: &str| {
            server
                .iter()
                .position(|column| &*column.name == name && column.kind == ColumnKind::Integer)
        };
        let wanted = match spec.health {
            Some(Rule::Wants { wanted, .. }) => match wanted {
                Wanted::Ratio => ratio.map(|ready| (ready, None)),
                Wanted::Desired => number(READY).zip(number(DESIRED).map(Some)),
            },
            _ => None,
        };
        let health = HealthFrom::of(spec.health, &server, joins, wanted.is_some());
        let mut wire = Vec::with_capacity(server.len() + 4);
        let mut sources = Vec::with_capacity(server.len() + 4);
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
            let Some(shown) = kind(column.kind) else {
                continue;
            };
            if !placed && column.kind == ColumnKind::Age {
                metric_columns(&mut wire, &mut sources);
                placed = true;
            }
            wire.push(ipc::Column {
                name: column.name.to_string(),
                kind: shown,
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
        if spec.is_pods() && !server.is_empty() {
            wire.push(ipc::Column {
                name: WORKLOAD.to_owned(),
                kind: ipc::ColumnKind::Workload,
                priority: 1,
                prints_duration: false,
            });
            sources.push(Source::Workload);
        }
        if health.is_some() {
            wire.push(ipc::Column {
                name: HEALTH.to_owned(),
                kind: ipc::ColumnKind::Health,
                priority: 1,
                prints_duration: false,
            });
            sources.push(Source::Health);
        }
        let shape = &spec.shape;
        let find = |name: &str| wire.iter().position(|column| column.name == name);
        let find_text =
            |name: &str| find(name).filter(|&at| !matches!(sources[at], Source::Metric(_)));
        let text = wire
            .iter()
            .enumerate()
            .filter(|(at, column)| {
                matches!(sources[*at], Source::Namespace | Source::Cell(_))
                    && (column.name == NAME
                        || (!spec.name_only
                            && shape
                                .choices
                                .as_ref()
                                .and_then(|choices| choices.get(&column.name).copied())
                                .unwrap_or(column.priority == 0)))
            })
            .map(|(at, _)| at)
            .collect();
        let chosen = shape.sort.as_ref().and_then(|sort| {
            let at = find(&sort.column).filter(|&at| !matches!(sources[at], Source::Workload))?;
            Some((at, sort.descending))
        });
        let (sort, descending) = match chosen {
            Some((at, descending)) => (Some(at), descending),
            None => (find(NAME), false),
        };
        let worst = chosen.is_none() && health.is_some();
        let sort_metric = sort.is_some_and(|at| matches!(sources[at], Source::Metric(_)));
        let count = shape.count_by.as_deref().and_then(find_text);
        let group = shape.group_by.as_ref().and_then(|grouping| {
            Some((
                find_text(&grouping.column)?,
                grouping.closed,
                grouping.toggled.iter().cloned().collect(),
            ))
        });
        let values = shape
            .values
            .as_ref()
            .and_then(|(column, values)| Some((find_text(column)?, values.clone())));
        let by_workload = group
            .as_ref()
            .is_some_and(|(at, ..)| matches!(sources[*at], Source::Workload));
        let captions = spec.annotated && worst && (group.is_none() || by_workload);
        Self {
            server,
            metrics,
            health,
            ratio,
            status,
            restarts,
            wanted,
            counts_stopping: matches!(spec.health, Some(Rule::Wants { stopping: true, .. })),
            wire,
            sources,
            text,
            sort,
            worst,
            captions,
            descending,
            sort_metric,
            count,
            group,
            by_workload,
            values,
        }
    }

    /// Whether the same rows pass, count and group, which groups are closed aside.
    pub(super) fn keeps_rows_of(&self, other: &Self) -> bool {
        self.text == other.text
            && self.count == other.count
            && self.values == other.values
            && self.group.as_ref().map(|(at, ..)| at) == other.group.as_ref().map(|(at, ..)| at)
    }

    pub(super) fn orders_as(&self, other: &Self) -> bool {
        self.sort == other.sort
            && self.worst == other.worst
            && self.descending == other.descending
            && self.sort_metric == other.sort_metric
    }

    /// Whether the row says that pods are short, none where the list's rows say nothing of it:
    /// of a kind with pods, that fewer are ready than it wants; of any other, that its Ready,
    /// where it is a ratio, is not full.
    pub(super) fn short(&self, row: &Row) -> Option<bool> {
        if self.wanted.is_some() {
            return Some(
                self.wanted(row)
                    .is_some_and(|(ready, wanted)| ready < wanted),
            );
        }
        let at = self.ratio?;
        Some(match row.cells.get(at) {
            Some(Cell::Text(text)) => ratio(text).is_some_and(|(ready, wanted)| ready != wanted),
            _ => false,
        })
    }

    pub(super) fn restarts(&self, pod: &Row) -> u32 {
        owners::restarts(self.restarts.and_then(|at| pod.cells.get(at)))
    }

    pub(super) fn status<'a>(&self, row: &'a Row) -> Option<&'a str> {
        match row.cells.get(self.status?)? {
            Cell::Text(status) => Some(status),
            _ => None,
        }
    }

    /// How many of the pods a row wants are ready, of how many; none for a kind without pods.
    pub(super) fn wanted(&self, row: &Row) -> Option<(u64, u64)> {
        let (ready, wanted) = self.wanted?;
        match wanted {
            None => match row.cells.get(ready)? {
                Cell::Text(text) => ratio(text),
                _ => None,
            },
            Some(wanted) => match (row.cells.get(ready)?, row.cells.get(wanted)?) {
                (Cell::Int(ready), Cell::Int(wanted)) => {
                    Some((u64::try_from(*ready).ok()?, u64::try_from(*wanted).ok()?))
                }
                _ => None,
            },
        }
    }

    /// The health the row's Status says its object ended in, whatever pods of its tries are
    /// left: finished once it ran to completion, failing once it failed, as the job controller
    /// deletes the pods that still run when it fails a Job.
    pub(super) fn ended(&self, row: &Row) -> Option<RowHealth> {
        match self.status.and_then(|at| row.cells.get(at)) {
            Some(Cell::Text(text)) if &**text == COMPLETE => Some(RowHealth::Finished),
            Some(Cell::Text(text)) if &**text == FAILED => Some(RowHealth::Failing),
            _ => None,
        }
    }

    fn cell<'a>(&self, row: &'a Row, joins: Joins<'a>, at: usize) -> Cow<'a, Cell> {
        match self.sources[at] {
            Source::Namespace => Cow::Owned(match &row.meta.namespace {
                Some(namespace) => Cell::Text(namespace.clone()),
                None => Cell::Null,
            }),
            Source::Cell(at) => row
                .cells
                .get(at)
                .map_or(Cow::Owned(Cell::Null), Cow::Borrowed),
            Source::Metric(metric) => Cow::Owned(match (metric, joins.sample) {
                (_, None) => Cell::Null,
                (Metric::Cpu, Some(sample)) => Cell::Int(sample.cpu),
                (Metric::Memory, Some(sample)) => Cell::Int(sample.memory),
            }),
            Source::Workload => Cow::Owned(
                joins
                    .workload
                    .map_or(Cell::Null, |workload| Cell::Text(workload.into())),
            ),
            Source::Health => Cow::Owned(
                joins
                    .health
                    .map_or(Cell::Null, |health| Cell::Text(health::word(health).into())),
            ),
        }
    }

    /// A metric is no text for the filter, the counts, the groups or the values.
    pub(super) fn text<'a>(&self, row: &'a Row, joins: Joins<'a>, at: usize) -> Cow<'a, str> {
        match self.sources[at] {
            Source::Namespace => row.meta.namespace.as_deref().unwrap_or_default().into(),
            Source::Cell(at) => row.cells.get(at).map_or("".into(), filter::text),
            Source::Metric(_) => "".into(),
            Source::Workload => joins.workload.unwrap_or_default().into(),
            Source::Health => joins.health.map(health::word).unwrap_or_default().into(),
        }
    }

    /// What the row is counted under in the count column: its text, but none for a Health that
    /// is not known.
    pub(super) fn counted<'a>(&self, row: &'a Row, joins: Joins<'a>) -> Option<Cow<'a, str>> {
        let at = self.count?;
        if matches!(self.sources[at], Source::Health) && joins.health.is_none() {
            return None;
        }
        Some(self.text(row, joins, at))
    }

    /// What the text filter reads of a column: of a duration the server
    /// printed, the count only, since its age on screen is no longer the
    /// printed one.
    pub(super) fn filtered<'a>(&self, row: &'a Row, joins: Joins<'a>, at: usize) -> Cow<'a, str> {
        match self.cell(row, Joins::default(), at) {
            Cow::Borrowed(Cell::Text(text)) if self.wire[at].prints_duration => {
                printed::filtered(text).into()
            }
            _ => self.text(row, joins, at),
        }
    }

    /// Of a troubled row of a kind with pods, or of a workload's, the share of them that are
    /// ready, else 1.
    fn share(&self, row: &Row, joins: Joins<'_>) -> f64 {
        match (joins.health, joins.wanted.or_else(|| self.wanted(row))) {
            (Some(RowHealth::Failing | RowHealth::Pending), Some((ready, wanted)))
                if wanted > 0 =>
            {
                ready.min(wanted) as f64 / wanted as f64
            }
            _ => 1.0,
        }
    }

    pub(super) fn sort_key(&self, row: &Row, joins: Joins<'_>) -> SortKey {
        if self.worst {
            return SortKey::Worst {
                rank: health::rank(joins.health),
                share: self.share(row, joins),
                name: row.meta.name.clone(),
            };
        }
        let Some(at) = self.sort else {
            return SortKey::Null;
        };
        match &*self.cell(row, joins, at) {
            Cell::Text(text) if self.wire[at].prints_duration => {
                SortKey::printed(text, row.meta.received)
            }
            cell => SortKey::of(cell, row.meta.created),
        }
    }

    pub(super) fn wire_row(&self, row: &Row, joins: Joins<'_>, id: &str) -> ipc::Row {
        let cells = (0..self.wire.len())
            .map(|at| match &*self.cell(row, joins, at) {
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
            pods: joins.pods,
            why: None,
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

/// None for a column the list never shows.
fn kind(kind: ColumnKind) -> Option<ipc::ColumnKind> {
    Some(match kind {
        ColumnKind::String => ipc::ColumnKind::String,
        ColumnKind::Integer => ipc::ColumnKind::Integer,
        ColumnKind::Number => ipc::ColumnKind::Number,
        ColumnKind::Boolean => ipc::ColumnKind::Boolean,
        ColumnKind::Date => ipc::ColumnKind::Date,
        ColumnKind::Age => ipc::ColumnKind::Age,
        ColumnKind::Annotation => return None,
        ColumnKind::Other => ipc::ColumnKind::Other,
    })
}

impl QueryView {
    pub(super) fn layout(&self) -> Layout {
        Layout::new(
            &self.spec,
            Arc::clone(&self.layout.server),
            self.metrics.is_some(),
            self.joined(),
        )
    }
}
