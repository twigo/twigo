//! The groups of a grouped view. The index keeps the rows of each group together under the
//! group's id, byte by byte, which never changes, so a group that moves among the shown groups
//! re-places none of its rows. The order they show in is kept apart, and a group takes its place
//! in it anew, and a workload's its row, once for all the changes of its rows since it last did.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use super::index::{by_key, uncount};
use super::sort::{SortKey, natural};
use super::workload::Summary;
use crate::store::RowKey;

/// Where a group stands among those shown: by a sort key, then by its id.
#[derive(Debug, Clone)]
pub(super) struct Place {
    pub(super) key: SortKey,
    pub(super) id: Arc<str>,
    descending: bool,
    empty_last: bool,
}

impl Place {
    /// The place by a sort key in the query's direction, an empty one last where `empty_last`
    /// says so.
    pub(super) fn new(key: SortKey, id: &Arc<str>, descending: bool, empty_last: bool) -> Self {
        Self {
            key,
            id: Arc::clone(id),
            descending,
            empty_last,
        }
    }

    /// The place of a group of a column's value: in the natural order of the values, the empty
    /// value last.
    pub(super) fn of_value(id: &Arc<str>) -> Self {
        let key = if id.is_empty() {
            SortKey::Null
        } else {
            SortKey::Text((**id).into())
        };
        Self::new(key, id, false, true)
    }
}

impl Ord for Place {
    fn cmp(&self, other: &Self) -> Ordering {
        by_key(&self.key, &other.key, self.descending, self.empty_last)
            .then_with(|| natural(&self.id, &other.id))
    }
}

impl PartialOrd for Place {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Place {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Place {}

/// The rows of one group that the labels and the text keep, which its counts count.
#[derive(Default)]
pub(super) struct Group {
    tracked: u32,
    /// Those the values keep.
    pub(super) rows: u32,
    pub(super) counts: HashMap<Arc<str>, u32>,
    /// Of a workload's group, every row of it, the values' aside, of which its row is made.
    pub(super) members: HashSet<RowKey>,
    /// A workload's row and what goes with it, once settled.
    pub(super) workload: Option<Box<Summary>>,
    place: Option<Place>,
}

#[derive(Default)]
pub(super) struct Groups {
    /// In the index's order, so that the rows before a group's are those of the groups before it.
    by_id: BTreeMap<Arc<str>, Group>,
    /// Those with rows, in the order they show.
    order: BTreeSet<Place>,
    /// Those whose rows changed since they took their place.
    dirty: HashSet<Arc<str>>,
}

impl Groups {
    /// The one text of the group `id`, which every row of it holds.
    pub(super) fn id(&self, id: &str) -> Arc<str> {
        match self.by_id.get_key_value(id) {
            Some((held, _)) => Arc::clone(held),
            None => id.into(),
        }
    }

    pub(super) fn get(&self, id: &str) -> &Group {
        &self.by_id[id]
    }

    /// Counts a row into the group `id`, and takes it as a `member` of a workload's.
    pub(super) fn add(
        &mut self,
        id: &Arc<str>,
        kept: bool,
        count: Option<&Arc<str>>,
        member: Option<&RowKey>,
    ) {
        let group = self.by_id.entry(Arc::clone(id)).or_default();
        group.tracked += 1;
        group.rows += u32::from(kept);
        if let Some(count) = count {
            *group.counts.entry(Arc::clone(count)).or_default() += 1;
        }
        if let Some(member) = member {
            group.members.insert(member.clone());
        }
        self.dirty.insert(Arc::clone(id));
    }

    pub(super) fn remove(
        &mut self,
        id: &Arc<str>,
        kept: bool,
        count: Option<&Arc<str>>,
        member: &RowKey,
    ) {
        let Some(group) = self.by_id.get_mut(id) else {
            return;
        };
        group.tracked -= 1;
        group.rows -= u32::from(kept);
        if let Some(count) = count {
            uncount(&mut group.counts, count);
        }
        group.members.remove(member);
        self.dirty.insert(Arc::clone(id));
    }

    /// A row of the group `id` changed where it is, so the group's sums may have.
    pub(super) fn touch(&mut self, id: &Arc<str>) {
        self.dirty.insert(Arc::clone(id));
    }

    /// Every group takes its place anew at the next [`Groups::settle`], in an order whose places
    /// may compare otherwise than those it had.
    pub(super) fn unsettle(&mut self) {
        self.order.clear();
        for (id, group) in &mut self.by_id {
            group.place = None;
            self.dirty.insert(Arc::clone(id));
        }
    }

    /// Takes the groups whose rows changed to their places, and a workload's to its row, which
    /// `place` says of one that has rows, and drops those that hold none. Returns whether any
    /// had changed.
    pub(super) fn settle(
        &mut self,
        mut place: impl FnMut(&Arc<str>, &Group) -> (Place, Option<Box<Summary>>),
    ) -> bool {
        let changed = !self.dirty.is_empty();
        for id in self.dirty.drain() {
            let Some(group) = self.by_id.get_mut(&id) else {
                continue;
            };
            let (now, workload) = match (group.rows > 0).then(|| place(&id, group)) {
                Some((place, workload)) => (Some(place), workload),
                None => (None, None),
            };
            group.workload = workload;
            if group.place != now {
                if let Some(held) = group.place.take() {
                    self.order.remove(&held);
                }
                if let Some(now) = &now {
                    self.order.insert(now.clone());
                }
                group.place = now;
            }
            if group.tracked == 0 {
                self.by_id.remove(&id);
            }
        }
        changed
    }

    /// The groups with rows in the order they show, once settled.
    pub(super) fn shown(&self) -> impl Iterator<Item = (&Arc<str>, &Group)> {
        self.order
            .iter()
            .map(|place| (&place.id, &self.by_id[&place.id]))
    }

    /// Of the groups shown, the first and the last.
    pub(super) fn ends(&self) -> Option<(&Group, &Group)> {
        let group = |place: &Place| &self.by_id[&place.id];
        Some((group(self.order.first()?), group(self.order.last()?)))
    }

    /// Where the rows of each group start in the index.
    pub(super) fn starts(&self) -> HashMap<&str, usize> {
        let mut at = 0;
        self.by_id
            .iter()
            .map(|(id, group)| {
                let start = at;
                at += group.rows as usize;
                (&**id, start)
            })
            .collect()
    }

    pub(super) fn clear(&mut self) {
        self.by_id.clear();
        self.order.clear();
        self.dirty.clear();
    }
}
