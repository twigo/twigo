//! What the webview holds of a list, and the batch that tells it what changed in its window.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use twigo_ipc::{
    self as ipc, HealthUnread, Item, Largest, ListBatch, ListedRows, MetricsState, Parts,
    PodCounts, PodsJoin, RowGroup, RowHealth, RowId, Run, ValueCount, ViewState, Why,
};

#[cfg(test)]
use super::COMPUTES;
use super::QueryView;
use super::index::Entry;
use super::layout::Joins;
use super::sequence::Shown;
use crate::table::Row;

/// What the webview holds: the last batches' window, rows, groups and counts.
#[derive(Default)]
pub(super) struct Sent {
    pub(super) view: u32,
    columns: Option<Vec<ipc::Column>>,
    start: u32,
    pub(super) items: Vec<Item>,
    rows: HashMap<Arc<str>, SentRow>,
    /// Those the window shows.
    pub(super) groups: HashMap<Arc<str>, RowGroup>,
    runs: Option<Vec<Run>>,
    largest: Option<Largest>,
    pub(super) total: u32,
    status: Option<ViewState>,
    parts: Option<Parts>,
    pub(super) counts: Option<Vec<ValueCount>>,
    metrics: Option<MetricsState>,
    joined: Option<PodsJoin>,
    health_unread: Option<HealthUnread>,
}

/// What a row the webview holds was sent with.
struct SentRow {
    row: Arc<Row>,
    usage: Option<(i64, i64)>,
    health: Option<RowHealth>,
    pods: Option<PodCounts>,
    why: Option<Why>,
    /// What the Workload column of a pod said, which its ReplicaSet's row can change.
    workload: Option<String>,
}

impl QueryView {
    /// The items from `start` up to `end`, exclusive, of the list's sequence: its captions,
    /// its groups and the rows of the open ones.
    pub fn set_window(&mut self, start: u32, end: u32) {
        self.dirty |= self.window != (start, end);
        self.window = (start, end);
        if start < end && self.index.is_none() {
            self.order();
        }
    }

    /// The rows that match, those of closed groups included.
    fn total(&self) -> u32 {
        self.kept
    }

    /// The matching rows per value of the count column, largest first.
    fn counts(&self) -> Option<Vec<ValueCount>> {
        self.spec.shape.count_by.as_ref()?;
        Some(sorted(&self.counts))
    }

    fn row_group(&self, id: &str, why: Option<Why>) -> RowGroup {
        let group = self.groups.get(id);
        RowGroup {
            id: id.to_owned(),
            rows: group.rows,
            counts: sorted(&group.counts),
            workload: group.workload.as_ref().map(|workload| ipc::Workload {
                row: ipc::Row {
                    why,
                    ..self.layout.wire_row(&workload.row, workload.joins(id), id)
                },
                object: workload.object.clone(),
            }),
        }
    }

    fn wire(&self, entry: &Entry, why: Option<Why>) -> ipc::Row {
        let tracked = &self.rows[&entry.row];
        let workload = self.workload_of(&tracked.row);
        let joins = Joins {
            workload: workload.as_deref(),
            pods: self.pods_of(&tracked.row),
            ..tracked.joins()
        };
        ipc::Row {
            why,
            ..self.layout.wire_row(&tracked.row, joins, &entry.id)
        }
    }

    /// The matching rows from `range.start` up to `range.end` of those the sequence holds, which
    /// are in the query's order, as the webview gets them: with the cells of the columns it holds.
    pub(super) fn ordered(&mut self, range: Range<u32>) -> Vec<ipc::Row> {
        let sequence = self.sequence();
        self.rows_in(&sequence, range)
            .into_iter()
            .map(|entry| self.wire(entry, None))
            .collect()
    }

    /// What a read of the rows of the window answers, with the state and the parts of the list
    /// the rows come from: the total, the columns and the counts as a first batch has them, and
    /// the rows in the query's order.
    pub fn listed(&mut self, status: ViewState, parts: Parts) -> ListedRows {
        ListedRows {
            total: self.total(),
            columns: self.layout.wire.clone(),
            rows: self.ordered(self.window.0..self.window.1),
            counts: self.counts(),
            status,
            parts,
        }
    }

    /// What changed for the webview since the last batch, if anything did:
    /// the window when its items or their order changed, the rows and the
    /// groups that entered it or changed, and the total, the status, the parts,
    /// the columns, the counts and the runs when they changed. The view
    /// holds the rows of the parts that show, so what it sends is theirs.
    /// `seq` numbers the batch, which the caller counts.
    pub fn batch(&mut self, seq: u32, status: ViewState, parts: Parts) -> Option<ListBatch> {
        let reads = self.seen && !self.rejected;
        let batch = self.changes(seq, status, parts);
        if let Some(reader) = &mut self.reasons {
            reader.want(if reads { &self.ailing } else { &[] });
        }
        batch
    }

    fn changes(&mut self, seq: u32, status: ViewState, parts: Parts) -> Option<ListBatch> {
        if !self.dirty
            && self.sent.status.as_ref() == Some(&status)
            && self.sent.parts.as_ref() == Some(&parts)
        {
            return None;
        }
        self.dirty = false;
        #[cfg(test)]
        COMPUTES.with(|computes| computes.set(computes.get() + 1));
        let first = self.sent.status.is_none();
        let view_changed = self.view != self.sent.view;
        let columns_changed = self
            .sent
            .columns
            .as_ref()
            .is_none_or(|sent| *sent != self.layout.wire);
        if columns_changed {
            self.sent.rows.clear();
            self.sent.groups.clear();
        }
        let sequence = self.sequence();
        let runs = self.runs(&sequence);
        let shown = self.windowed(&sequence);
        let mut items = Vec::with_capacity(shown.len());
        let mut rows = HashMap::with_capacity(shown.len());
        let mut upserts = Vec::new();
        let mut groups = HashMap::new();
        let mut changed_groups = Vec::new();
        let speakers = self.speakers(&shown);
        let mut ailing = Vec::new();
        for item in shown {
            let entry = match item {
                Shown::Caption(caption) => {
                    items.push(Item::Caption { caption });
                    continue;
                }
                Shown::Group { id, open } => {
                    items.push(Item::Group {
                        group: id.to_string(),
                        open,
                    });
                    let why = self
                        .said_by_group(id)
                        .map(|said| self.why(said, &mut ailing));
                    let group = self.row_group(id, why);
                    if self.sent.groups.get(id) != Some(&group) {
                        changed_groups.push(group.clone());
                    }
                    groups.insert(Arc::clone(id), group);
                    continue;
                }
                Shown::Row(entry) => entry,
            };
            items.push(Item::Row(RowId(entry.id.to_string())));
            let tracked = &self.rows[&entry.row];
            let usage = tracked
                .sample
                .as_deref()
                .map(|sample| (sample.cpu, sample.memory));
            let pods = self.pods_of(&tracked.row);
            let why = self
                .said_by_row(tracked, &speakers)
                .map(|said| self.why(said, &mut ailing));
            let workload = self.workload_of(&tracked.row);
            let same = self.sent.rows.get(&entry.id).is_some_and(|sent| {
                unchanged(&sent.row, &tracked.row)
                    && sent.usage == usage
                    && sent.health == tracked.health
                    && sent.pods == pods
                    && sent.why == why
                    && sent.workload == workload
            });
            if !same {
                upserts.push(self.wire(entry, why.clone()));
            }
            let sent = SentRow {
                row: Arc::clone(&tracked.row),
                usage,
                health: tracked.health,
                pods,
                why,
                workload,
            };
            rows.insert(Arc::clone(&entry.id), sent);
        }
        self.ailing = ailing;
        let window_changed = first || self.window.0 != self.sent.start || items != self.sent.items;
        let runs_changed = self.sent.runs.as_ref() != Some(&runs);
        let total = self.total();
        let counts = self.counts();
        let counts_changed = first || counts != self.sent.counts;
        let parts_changed = self.sent.parts.as_ref() != Some(&parts);
        let largest = self.largest();
        let largest_changed = largest.is_some() && largest != self.sent.largest;
        let metrics = self.metrics_state();
        let metrics_changed = metrics != self.sent.metrics;
        let joined = self.joined().cloned();
        let joined_changed = joined != self.sent.joined;
        let health_unread = self.health_unread();
        let unread_changed = health_unread != self.sent.health_unread;
        if !window_changed
            && !view_changed
            && !columns_changed
            && !counts_changed
            && changed_groups.is_empty()
            && !runs_changed
            && !largest_changed
            && !parts_changed
            && !metrics_changed
            && !joined_changed
            && !unread_changed
            && upserts.is_empty()
            && total == self.sent.total
            && self.sent.status.as_ref() == Some(&status)
        {
            return None;
        }
        let batch = ListBatch {
            seq,
            view: self.view,
            total,
            columns: columns_changed.then(|| self.layout.wire.clone()),
            window: window_changed.then(|| ipc::Window {
                start: self.window.0,
                items: items.clone(),
            }),
            upserts,
            status: status.clone(),
            parts: parts_changed.then(|| parts.clone()),
            counts: if counts_changed { counts.clone() } else { None },
            groups: changed_groups,
            runs: runs_changed.then(|| runs.clone()),
            largest: largest.filter(|_| largest_changed),
            metrics: metrics.filter(|_| metrics_changed),
            joined: joined.clone().filter(|_| joined_changed),
            health_unread: unread_changed.then(|| {
                health_unread.clone().unwrap_or_else(|| HealthUnread {
                    rows: 0,
                    extension: String::new(),
                    message: String::new(),
                })
            }),
        };
        self.sent = Sent {
            view: self.view,
            columns: Some(self.layout.wire.clone()),
            start: self.window.0,
            items,
            rows,
            groups,
            runs: Some(runs),
            largest,
            total,
            status: Some(status),
            parts: Some(parts),
            counts,
            metrics,
            joined,
            health_unread,
        };
        Some(batch)
    }

    /// The batch that ends a list that panicked, numbered `seq`: it changes nothing but the
    /// state, which says why, so it names the view and the total the last batch sent.
    pub fn ended(&self, seq: u32, status: ViewState) -> ListBatch {
        ListBatch {
            seq,
            view: self.sent.view,
            total: self.sent.total,
            columns: None,
            window: None,
            upserts: Vec::new(),
            status,
            parts: None,
            counts: None,
            groups: Vec::new(),
            runs: None,
            largest: None,
            metrics: None,
            joined: None,
            health_unread: None,
        }
    }
}

/// Counts largest first, then by value.
fn sorted(counts: &HashMap<Arc<str>, u32>) -> Vec<ValueCount> {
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

/// Nothing the webview shows of the row changed, its stamp included, which
/// its printed ages count back from.
fn unchanged(sent: &Arc<Row>, row: &Arc<Row>) -> bool {
    Arc::ptr_eq(sent, row)
        || (sent.cells == row.cells
            && sent.meta.created == row.meta.created
            && sent.meta.received == row.meta.received
            && sent.meta.generated == row.meta.generated)
}
