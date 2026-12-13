//! The columns of a list: what a query asks of its rows, checked once, and the query resolved
//! against the server's columns.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use jiff::Timestamp;
use twigo_ipc::{self as ipc, ColumnValues, Grouping, IpcError, ListQuery, RowId, SetView};

use super::QueryView;
use super::filter::{self, TextFilter};
use super::health::Health;
use super::labels::Selector;
use super::sort::SortKey;
use crate::metrics::{Kind, Sample};
use crate::printed;
use crate::table::{Cell, Column, ColumnKind, Row, ratio};

/// The column a list without a sort of its own is sorted by, and which
/// the text filter always reads.
const NAME: &str = "Name";
/// The column Rust adds after Name for a namespaced resource shown in
/// more than one namespace (ARCHITECTURE 4.4).
const NAMESPACE: &str = "Namespace";
const CPU: &str = "CPU";
const MEMORY: &str = "Memory";
/// The column Rust adds to a list of a kind that owns pods (ARCHITECTURE 3.4).
const HEALTH: &str = "Health";
/// The columns whose cells say a row's health besides its pods: a ratio of ready to wanted, as a
/// Deployment's and a StatefulSet's, and a Job's Status, which reads one of these once the Job
/// ran to completion or failed (`printJob` in kubernetes v1.37.3).
const READY: &str = "Ready";
const STATUS: &str = "Status";
const COMPLETE: &str = "Complete";
const FAILED: &str = "Failed";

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
    /// The list reads all namespaces from the cluster-wide upstream, so the
    /// cluster's metrics may be asked for them too.
    pub(super) cluster_wide: bool,
    /// The rows are ReplicaSets, whose own cells say which of their pods they replaced.
    pub(super) replica_sets: bool,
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
            cluster_wide: query.namespaced && query.namespaces.is_empty(),
            replica_sets: twigo_kinds::by_plural(&query.gvr.group, &query.gvr.resource)
                .is_some_and(|kind| *kind == twigo_kinds::REPLICA_SETS),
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
    pub(super) text: Option<TextFilter>,
    pub(super) choices: Option<BTreeMap<String, bool>>,
    sort: Option<ipc::Sort>,
    pub(super) count_by: Option<String>,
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
    pub(super) health: Health,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reads {
    Pods,
    NoPods,
}

/// The query resolved against the server's columns: a choice, a sort, a
/// count, a group or values for a column the list lacks does nothing.
pub(super) struct Layout {
    pub(super) server: Arc<[Column]>,
    pub(super) metrics: bool,
    pub(super) health: bool,
    /// Where the server's Ready is, where its cells are `ready/wanted`, and its Status.
    ratio: Option<usize>,
    status: Option<usize>,
    pub(super) wire: Vec<ipc::Column>,
    sources: Vec<Source>,
    /// What the text filter reads.
    pub(super) text: Vec<usize>,
    sort: Option<usize>,
    pub(super) descending: bool,
    pub(super) sort_metric: bool,
    pub(super) count: Option<usize>,
    /// The group column and the collapsed values.
    pub(super) group: Option<(usize, HashSet<String>)>,
    pub(super) values: Option<(usize, HashSet<String>)>,
}

impl Layout {
    /// `joins` says whether the list joins its pods, which it then reads or not: it has a Health
    /// column where it reads them, or its rows say how many are ready of how many are wanted.
    pub(super) fn new(
        spec: &Spec,
        server: Arc<[Column]>,
        metrics: bool,
        joins: Option<Reads>,
    ) -> Self {
        // The metric columns come with the server's, in one batch.
        let metrics = metrics && !server.is_empty();
        let ratio = server
            .iter()
            .position(|column| &*column.name == READY && column.kind == ColumnKind::String);
        let status = server
            .iter()
            .position(|column| &*column.name == STATUS && column.kind == ColumnKind::String);
        let health = !server.is_empty()
            && match joins {
                Some(Reads::Pods) => true,
                Some(Reads::NoPods) => ratio.is_some(),
                None => false,
            };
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
        if health {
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
                !matches!(sources[*at], Source::Metric(_))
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
            health,
            ratio,
            status,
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
    pub(super) fn keeps_rows_of(&self, other: &Self) -> bool {
        self.text == other.text
            && self.count == other.count
            && self.values == other.values
            && self.group.as_ref().map(|(at, _)| at) == other.group.as_ref().map(|(at, _)| at)
    }

    pub(super) fn orders_as(&self, other: &Self) -> bool {
        self.sort == other.sort
            && self.descending == other.descending
            && self.sort_metric == other.sort_metric
    }

    /// Whether the row's Ready says that fewer pods are ready than are wanted; none where the
    /// list has no Ready that is a ratio.
    pub(super) fn short(&self, row: &Row) -> Option<bool> {
        let at = self.ratio?;
        Some(match row.cells.get(at) {
            Some(Cell::Text(text)) => ratio(text).is_some_and(|(ready, wanted)| ready != wanted),
            _ => false,
        })
    }

    /// The health the row's Status says its object ended in, whatever pods of its tries are
    /// left: healthy once it ran to completion, failing once it failed, as the job controller
    /// deletes the pods that still run when it fails a Job.
    pub(super) fn ended(&self, row: &Row) -> Option<Health> {
        match self.status.and_then(|at| row.cells.get(at)) {
            Some(Cell::Text(text)) if &**text == COMPLETE => Some(Health::Healthy),
            Some(Cell::Text(text)) if &**text == FAILED => Some(Health::Failing),
            _ => None,
        }
    }

    fn cell<'a>(&self, row: &'a Row, joins: Joins<'_>, at: usize) -> Cow<'a, Cell> {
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
            Source::Health => Cow::Owned(
                joins
                    .health
                    .word()
                    .map_or(Cell::Null, |word| Cell::Text(word.into())),
            ),
        }
    }

    /// A metric is no text for the filter, the counts, the groups or the values.
    pub(super) fn text<'a>(&self, row: &'a Row, health: Health, at: usize) -> Cow<'a, str> {
        match self.sources[at] {
            Source::Namespace => row.meta.namespace.as_deref().unwrap_or_default().into(),
            Source::Cell(at) => row.cells.get(at).map_or("".into(), filter::text),
            Source::Metric(_) => "".into(),
            Source::Health => health.word().unwrap_or_default().into(),
        }
    }

    /// What the row is counted under in the count column: its text, but none for a Health that
    /// is not known.
    pub(super) fn counted(&self, row: &Row, health: Health) -> Option<Box<str>> {
        let at = self.count?;
        if matches!(self.sources[at], Source::Health) && health.word().is_none() {
            return None;
        }
        Some(self.text(row, health, at).into())
    }

    /// What the text filter reads of a column: of a duration the server
    /// printed, the count only, since its age on screen is no longer the
    /// printed one.
    pub(super) fn filtered<'a>(&self, row: &'a Row, health: Health, at: usize) -> Cow<'a, str> {
        match self.cell(row, Joins::default(), at) {
            Cow::Borrowed(Cell::Text(text)) if self.wire[at].prints_duration => {
                printed::filtered(text).into()
            }
            _ => self.text(row, health, at),
        }
    }

    pub(super) fn sort_key(&self, row: &Row, joins: Joins<'_>) -> SortKey {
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
            self.reads(),
        )
    }
}
