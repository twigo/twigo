//! The ordered index of the rows a query keeps, with the counts and groups that go with it.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use indexset::BTreeSet;
use twigo_ipc::RowHealth;

#[cfg(test)]
use super::INSERTS;
use super::QueryView;
use super::layout::{Joins, Layout};
use super::sort::{SortKey, natural};
use crate::metrics::Sample;
use crate::store::RowKey;
use crate::table::Row;

/// A group column's text, ordered as groups are: naturally, the empty
/// value last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GroupKey(pub(super) Arc<str>);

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
pub(super) struct Entry {
    group: Option<GroupKey>,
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

/// A row that passes the labels and the text: it is counted, and kept unless
/// the values drop it.
pub(super) struct Tracked {
    pub(super) row: Arc<Row>,
    pub(super) sample: Option<Arc<Sample>>,
    pub(super) health: Option<RowHealth>,
    /// What it is counted under, one text for every row counted so.
    count: Option<Arc<str>>,
    group: Option<GroupKey>,
    kept: bool,
    /// Its place in the index, of a kept row in a view that has one.
    pub(super) entry: Option<Box<Entry>>,
}

impl Tracked {
    pub(super) fn joins(&self) -> Joins<'_> {
        Joins {
            sample: self.sample.as_deref(),
            health: self.health,
        }
    }
}

/// The rows of one value of the group column that the labels and the text
/// keep, which its counts count.
#[derive(Default)]
pub(super) struct Group {
    tracked: u32,
    /// Those the values keep.
    pub(super) rows: u32,
    pub(super) counts: HashMap<Arc<str>, u32>,
}

impl QueryView {
    fn clear(&mut self) {
        self.kept = 0;
        if let Some(index) = &mut self.index {
            index.clear();
        }
        self.counts.clear();
        self.groups.clear();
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
            .map(|(_, tracked)| (tracked.row, tracked.sample))
            .collect();
        self.clear();
        for (row, sample) in tracked {
            self.insert(row, sample.filter(|_| self.metrics.is_some()));
        }
    }

    /// Orders the rows it holds anew, which counts, groups and keeps as before.
    pub(super) fn order_again(&mut self) {
        let Some(index) = &mut self.index else {
            return;
        };
        index.clear();
        let mut entries = Vec::with_capacity(self.kept as usize);
        for (key, tracked) in self.rows.iter_mut().filter(|(_, tracked)| tracked.kept) {
            let entry = Entry::of(&self.layout, &self.spec.context, key, tracked);
            entries.push(entry.clone());
            tracked.entry = Some(Box::new(entry));
        }
        entries.sort_unstable();
        for entry in entries {
            index.insert(entry);
        }
    }

    pub(super) fn insert(&mut self, row: Arc<Row>, sample: Option<Arc<Sample>>) {
        #[cfg(test)]
        INSERTS.with(|inserts| inserts.set(inserts.get() + 1));
        let health = self.health_of(&row);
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
                    .map(|&at| layout.filtered(&row, health, at)),
            )
        {
            return;
        }
        let count = layout.counted(&row, health).map(|text| {
            let text = match self.counts.get_key_value(&*text) {
                Some((held, _)) => Arc::clone(held),
                None => text.into(),
            };
            *self.counts.entry(Arc::clone(&text)).or_default() += 1;
            text
        });
        let kept = match &layout.values {
            Some((at, values)) => values.contains(&*layout.text(&row, health, *at)),
            None => true,
        };
        let group = layout
            .group
            .as_ref()
            .map(|(at, ..)| GroupKey(layout.text(&row, health, *at).into()));
        if let Some(group) = &group {
            let tally = self.groups.entry(group.clone()).or_default();
            tally.tracked += 1;
            tally.rows += u32::from(kept);
            if let Some(count) = &count {
                *tally.counts.entry(Arc::clone(count)).or_default() += 1;
            }
        }
        self.kept += u32::from(kept);
        let key = RowKey::of(&row.meta);
        let mut tracked = Tracked {
            row,
            sample,
            health,
            count,
            group,
            kept,
            entry: None,
        };
        if let Some(index) = &mut self.index {
            if kept {
                let entry = Entry::of(layout, &self.spec.context, &key, &tracked);
                index.insert(entry.clone());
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
        self.kept -= u32::from(tracked.kept);
        if let Some(value) = &tracked.count {
            uncount(&mut self.counts, value);
        }
        if let Some(group) = &tracked.group
            && let Some(tally) = self.groups.get_mut(group)
        {
            tally.tracked -= 1;
            tally.rows -= u32::from(tracked.kept);
            if let Some(value) = &tracked.count {
                uncount(&mut tally.counts, value);
            }
            if tally.tracked == 0 {
                self.groups.remove(group);
            }
        }
        if let (Some(index), Some(entry)) = (&mut self.index, &tracked.entry) {
            index.remove(&**entry);
        }
        tracked.sample
    }
}

fn uncount(counts: &mut HashMap<Arc<str>, u32>, value: &str) {
    if let Some(count) = counts.get_mut(value) {
        *count -= 1;
        if *count == 0 {
            counts.remove(value);
        }
    }
}
