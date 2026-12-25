//! What the webview holds of a list, and the batch that tells it what changed in its window.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use twigo_ipc::{
    self as ipc, Item, ListBatch, ListedRows, MetricsState, Parts, PodsJoin, RowGroup, RowHealth,
    RowId, ValueCount, ViewState,
};

#[cfg(test)]
use super::COMPUTES;
use super::QueryView;
use super::index::Entry;
use crate::table::Row;

/// What the webview holds: the last batches' window, rows and counts.
#[derive(Default)]
pub(super) struct Sent {
    pub(super) view: u32,
    columns: Option<Vec<ipc::Column>>,
    start: u32,
    pub(super) ids: Vec<Arc<str>>,
    rows: HashMap<Arc<str>, SentRow>,
    pub(super) total: u32,
    status: Option<ViewState>,
    parts: Option<Parts>,
    pub(super) counts: Option<Vec<ValueCount>>,
    pub(super) groups: Option<Vec<RowGroup>>,
    metrics: Option<MetricsState>,
    joined: Option<PodsJoin>,
}

/// What a row the webview holds was sent with.
struct SentRow {
    row: Arc<Row>,
    usage: Option<(i64, i64)>,
    health: Option<RowHealth>,
}

impl QueryView {
    /// The rows from `start` up to `end`, exclusive, of those the window
    /// reads: every row in the index, or those of the groups not collapsed.
    pub fn set_window(&mut self, start: u32, end: u32) {
        self.dirty |= self.window != (start, end);
        self.window = (start, end);
        if start < end && self.index.is_none() {
            self.order();
        }
    }

    /// The rows that match, those of collapsed groups included.
    fn total(&self) -> u32 {
        self.kept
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
                    id: value.0.to_string(),
                    rows: group.rows,
                    counts: sorted(&group.counts),
                    workload: None,
                })
                .collect(),
        )
    }

    /// The ranges of the index that the window reads, in order: all of it,
    /// or with a group column those of the groups not collapsed.
    fn readable(&self) -> Vec<Range<usize>> {
        let Some((_, closed, toggled)) = &self.layout.group else {
            return std::iter::once(0..self.kept as usize).collect();
        };
        let mut ranges: Vec<Range<usize>> = Vec::new();
        let mut at = 0;
        for (value, group) in &self.groups {
            let next = at + group.rows as usize;
            if at < next && *closed == toggled.contains(&*value.0) {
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
    pub(super) fn shown(&self) -> Vec<&Entry> {
        self.read(self.window.0..self.window.1)
    }

    /// The entries from `wanted.start` up to `wanted.end`, of the rows a window reads.
    fn read(&self, wanted: Range<u32>) -> Vec<&Entry> {
        let Some(index) = &self.index else {
            return Vec::new();
        };
        let (start, end) = (wanted.start as usize, wanted.end as usize);
        let mut shown = Vec::new();
        let mut before = 0;
        for range in self.readable() {
            let from = start.max(before) - before;
            let to = end.min(before + range.len()).saturating_sub(before);
            if from < to {
                shown.extend(index.range_idx(range.start + from..range.start + to));
            }
            before += range.len();
        }
        shown
    }

    /// The matching rows from `range.start` up to `range.end`, in the query's order, as the
    /// webview gets them: the rows a window of that range reads, with the cells of the columns
    /// it holds.
    pub(super) fn ordered(&self, range: Range<u32>) -> Vec<ipc::Row> {
        self.read(range)
            .into_iter()
            .map(|entry| {
                let tracked = &self.rows[&entry.row];
                self.layout
                    .wire_row(&tracked.row, tracked.joins(), &entry.id)
            })
            .collect()
    }

    /// What a read of the rows of the window answers, with the state and the parts of the list
    /// the rows come from: the total, the columns and the counts as a first batch has them, and
    /// the rows in the query's order.
    pub fn listed(&self, status: ViewState, parts: Parts) -> ListedRows {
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
    /// the window when its rows or their order changed, the rows that
    /// entered it or changed, and the total, the status, the parts, the
    /// columns and the counts and the groups when they changed. The view
    /// holds the rows of the parts that show, so what it sends is theirs.
    /// `seq` numbers the batch, which the caller counts.
    pub fn batch(&mut self, seq: u32, status: ViewState, parts: Parts) -> Option<ListBatch> {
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
        }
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
            let same = self.sent.rows.get(&entry.id).is_some_and(|sent| {
                unchanged(&sent.row, &tracked.row)
                    && sent.usage == usage
                    && sent.health == tracked.health
            });
            if !same {
                upserts.push(
                    self.layout
                        .wire_row(&tracked.row, tracked.joins(), &entry.id),
                );
            }
            let sent = SentRow {
                row: Arc::clone(&tracked.row),
                usage,
                health: tracked.health,
            };
            rows.insert(Arc::clone(&entry.id), sent);
        }
        let total = self.total();
        let counts = self.counts();
        let counts_changed = first || counts != self.sent.counts;
        let groups = self.groups();
        let groups_changed = groups != self.sent.groups;
        let parts_changed = self.sent.parts.as_ref() != Some(&parts);
        let metrics = self.metrics_state();
        let metrics_changed = metrics != self.sent.metrics;
        let joined = self.joined().cloned();
        let joined_changed = joined != self.sent.joined;
        if !window_changed
            && !view_changed
            && !columns_changed
            && !counts_changed
            && !groups_changed
            && !parts_changed
            && !metrics_changed
            && !joined_changed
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
                items: ids
                    .iter()
                    .map(|id| Item::Row(RowId(id.to_string())))
                    .collect(),
            }),
            upserts,
            status: status.clone(),
            parts: parts_changed.then(|| parts.clone()),
            counts: if counts_changed { counts.clone() } else { None },
            groups: groups
                .clone()
                .filter(|_| groups_changed)
                .unwrap_or_default(),
            runs: None,
            largest: None,
            metrics: metrics.filter(|_| metrics_changed),
            joined: joined.clone().filter(|_| joined_changed),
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
            joined,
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
