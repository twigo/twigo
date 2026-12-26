//! The ordered index of the rows a query keeps, with the counts and groups that go with it.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use indexset::BTreeSet;
use twigo_ipc::RowHealth;

#[cfg(test)]
use super::INSERTS;
use super::QueryView;
use super::groups::Place;
use super::health;
use super::layout::{Joins, Layout};
use super::sort::{SortKey, natural};
use super::workload::{Summary, replica_set};
use crate::metrics::Sample;
use crate::store::RowKey;
use crate::table::Row;

/// A row's place in the index: by its group's id, byte by byte, then by its sort key in the
/// query's direction, then by its id, ascending either way.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    group: Option<Arc<str>>,
    pub(super) key: SortKey,
    pub(super) id: Arc<str>,
    pub(super) row: RowKey,
    descending: bool,
    /// A row without a sample is no zero, so it comes last whichever the direction.
    empty_last: bool,
}

impl Entry {
    /// Where `tracked` stands among the rows of a view, under the id it has there already.
    fn of(layout: &Layout, context: &str, key: &RowKey, tracked: &Tracked) -> Self {
        Self {
            group: tracked.group.clone(),
            key: layout.sort_key(&tracked.row, tracked.joins()),
            id: match &tracked.entry {
                Some(entry) => Arc::clone(&entry.id),
                None => id(context, &tracked.row),
            },
            row: key.clone(),
            descending: layout.descending,
            empty_last: layout.sort_metric,
        }
    }
}

fn id(context: &str, row: &Row) -> Arc<str> {
    let name = &row.meta.name;
    match &row.meta.namespace {
        Some(namespace) => format!("{context}/{namespace}/{name}").into(),
        None => format!("{context}/{name}").into(),
    }
}

/// Sort keys in the query's direction, but an empty one last where `empty_last` says so.
pub(super) fn by_key(a: &SortKey, b: &SortKey, descending: bool, empty_last: bool) -> Ordering {
    match (a, b) {
        (SortKey::Null, SortKey::Null) => Ordering::Equal,
        (SortKey::Null, _) if empty_last => Ordering::Greater,
        (_, SortKey::Null) if empty_last => Ordering::Less,
        (a, b) if descending => b.cmp(a),
        (a, b) => a.cmp(b),
    }
}

impl Ord for Entry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.group.cmp(&other.group).then_with(|| {
            by_key(&self.key, &other.key, self.descending, self.empty_last)
                .then_with(|| natural(&self.id, &other.id))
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

/// A row that passes the labels and the text: it is counted, and kept unless
/// the values drop it.
pub(super) struct Tracked {
    pub(super) row: Arc<Row>,
    pub(super) sample: Option<Arc<Sample>>,
    pub(super) health: Option<RowHealth>,
    /// `health` is what an extension's rule answered, none where it told none.
    pub(super) told: bool,
    /// What it is counted under, one text for every row counted so.
    count: Option<Arc<str>>,
    pub(super) group: Option<Arc<str>>,
    /// It has a second line: an annotated list's row that fails or waits and speaks of it.
    pub(super) lined: bool,
    pub(super) kept: bool,
    /// Its place in the index, of a kept row in a view that has one.
    pub(super) entry: Option<Box<Entry>>,
}

impl Tracked {
    pub(super) fn joins(&self) -> Joins<'_> {
        Joins {
            sample: self.sample.as_deref(),
            health: self.health,
            ..Joins::default()
        }
    }
}

impl QueryView {
    fn clear(&mut self) {
        self.kept = 0;
        if let Some(index) = &mut self.index {
            index.clear();
        }
        self.counts.clear();
        self.groups.clear();
        self.grouped = None;
        self.healths = Default::default();
        self.told.clear();
        self.lined.clear();
        self.made.clear();
        self.used = Default::default();
    }

    /// From here on the view keeps its rows in order, and what a window reads of them.
    pub(super) fn order(&mut self) {
        self.index = Some(BTreeSet::new());
        self.place_again();
    }

    /// Drops every row and its place, and gives back the samples the rows had.
    pub(super) fn forget_rows(&mut self) -> HashMap<RowKey, Arc<Sample>> {
        let samples = self
            .rows
            .drain()
            .filter_map(|(key, tracked)| Some((key, tracked.sample?)))
            .collect();
        self.clear();
        self.told.forget_why();
        if let Some(metrics) = &mut self.metrics {
            metrics.names.clear();
        }
        samples
    }

    pub(super) fn rebuild(&mut self) {
        self.layout = self.layout();
        self.place_again();
    }

    pub(super) fn place_again(&mut self) {
        let tracked: Vec<_> = self
            .rows
            .drain()
            .map(|(_, tracked)| {
                let answered = tracked.told.then_some(tracked.health);
                (tracked.row, tracked.sample, answered)
            })
            .collect();
        self.clear();
        for (row, sample, answered) in tracked {
            self.insert(row, sample.filter(|_| self.metrics.is_some()), answered);
        }
    }

    /// Orders the rows it holds anew, which counts, groups and keeps as before, and the groups
    /// that stand by the sort.
    pub(super) fn order_again(&mut self) {
        self.groups.unsettle();
        let Some(index) = &mut self.index else {
            return;
        };
        index.clear();
        self.lined.clear();
        let mut entries = Vec::with_capacity(self.kept as usize);
        for (key, tracked) in self.rows.iter_mut().filter(|(_, tracked)| tracked.kept) {
            let entry = Entry::of(&self.layout, &self.spec.context, key, tracked);
            entries.push(entry.clone());
            if tracked.lined {
                self.lined.insert(entry.clone());
            }
            tracked.entry = Some(Box::new(entry));
        }
        entries.sort_unstable();
        for entry in entries {
            index.insert(entry);
        }
    }

    pub(super) fn insert(
        &mut self,
        row: Arc<Row>,
        sample: Option<Arc<Sample>>,
        answered: Option<Option<RowHealth>>,
    ) {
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
            && !text.keeps(
                layout
                    .text
                    .iter()
                    .map(|&at| layout.filtered(&row, Joins::default(), at)),
            )
        {
            return;
        }
        let (health, told) = self.placed_health(&row, answered);
        let lined = self.spec.annotated && self.second_line(&row, health);
        let workload = self.workload_of(&row);
        let joins = Joins {
            health,
            workload: workload.as_deref(),
            ..Joins::default()
        };
        let layout = &self.layout;
        let count = layout.counted(&row, joins).map(|text| {
            let text = match self.counts.get_key_value(&*text) {
                Some((held, _)) => Arc::clone(held),
                None => text.into(),
            };
            *self.counts.entry(Arc::clone(&text)).or_default() += 1;
            text
        });
        let kept = match &layout.values {
            Some((at, values)) => values.contains(&*layout.text(&row, joins, *at)),
            None => true,
        };
        let group = layout
            .group
            .as_ref()
            .map(|(at, ..)| self.groups.id(&layout.text(&row, joins, *at)));
        let key = RowKey::of(&row.meta);
        if let Some(group) = &group {
            let member = layout.by_workload.then_some(&key);
            self.groups.add(group, kept, count.as_ref(), member);
        }
        if layout.by_workload
            && let Some(uid) = replica_set(&row.meta)
        {
            self.made.entry(uid.into()).or_default().insert(key.clone());
        }
        self.kept += u32::from(kept);
        if kept {
            self.healths[usize::from(health::rank(health))] += 1;
            self.used.add(sample.as_deref());
        }
        let mut tracked = Tracked {
            row,
            sample,
            health,
            told,
            count,
            group,
            lined,
            kept,
            entry: None,
        };
        if let Some(index) = &mut self.index {
            if kept {
                let entry = Entry::of(layout, &self.spec.context, &key, &tracked);
                index.insert(entry.clone());
                if lined {
                    self.lined.insert(entry.clone());
                }
                tracked.entry = Some(Box::new(entry));
            }
            if let Some(metrics) = &mut self.metrics {
                let meta = &tracked.row.meta;
                metrics
                    .names
                    .entry(meta.namespace.clone().unwrap_or_default())
                    .or_default()
                    .insert(meta.name.clone(), key.clone());
                if tracked.sample.is_none() {
                    self.entered.push(key.clone());
                }
            }
        }
        self.rows.insert(key, tracked);
    }

    /// Its sample goes with it, and is given back for the row's next version.
    pub(super) fn remove(&mut self, key: &RowKey) -> Option<Arc<Sample>> {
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
        if tracked.told && tracked.health.is_none() {
            self.told.forget_one();
        }
        self.kept -= u32::from(tracked.kept);
        if tracked.kept {
            self.healths[usize::from(health::rank(tracked.health))] -= 1;
            self.used.remove(tracked.sample.as_deref());
        }
        if let Some(uid) = replica_set(&tracked.row.meta)
            && let Some(keys) = self.made.get_mut(uid)
        {
            keys.remove(key);
            if keys.is_empty() {
                self.made.remove(uid);
            }
        }
        if let Some(value) = &tracked.count {
            uncount(&mut self.counts, value);
        }
        if let Some(group) = &tracked.group {
            self.groups
                .remove(group, tracked.kept, tracked.count.as_ref(), key);
        }
        if let (Some(index), Some(entry)) = (&mut self.index, &tracked.entry) {
            index.remove(&**entry);
            if tracked.lined {
                self.lined.remove(&**entry);
            }
        }
        tracked.sample
    }

    /// Takes the groups whose rows changed to their places among those shown, and makes the
    /// rows of those of workloads.
    pub(super) fn settle(&mut self) {
        let Self {
            groups,
            rows,
            replica_sets,
            layout,
            ..
        } = self;
        let changed = groups.settle(|id, group| {
            if !layout.by_workload {
                return (Place::of_value(id), None);
            }
            let pods: Vec<&Tracked> = group.members.iter().map(|key| &rows[key]).collect();
            let summary = Summary::of(&pods, replica_sets, &layout.server);
            let key = layout.sort_key(&summary.row, summary.joins(id));
            let place = Place::new(key, id, layout.descending, layout.sort_metric);
            (place, Some(Box::new(summary)))
        });
        if changed {
            self.grouped = None;
        }
    }
}

pub(super) fn uncount(counts: &mut HashMap<Arc<str>, u32>, value: &str) {
    if let Some(count) = counts.get_mut(value) {
        *count -= 1;
        if *count == 0 {
            counts.remove(value);
        }
    }
}
