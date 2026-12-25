//! The pod-owner index (ARCHITECTURE 3.4): which workloads have pods that fail or wait, from the
//! pods' Table rows and the ReplicaSets' Table rows of one scope.
//!
//! It keeps only the pods that fail or wait, as [`health`] says of their Status and Ready, as the
//! rows the hub holds, and the ReplicaSets' rows, so what it holds follows the pods that are wrong
//! and the ReplicaSets there are, not the pods there are. A workload is the controller of its pods; a
//! ReplicaSet's pods are also its controller's, as a Deployment's. A pod with no controller is
//! kept and belongs to no workload.
//!
//! A pod that fails and whose ReplicaSet has all its desired replicas ready is replaced: the
//! ReplicaSet makes a new pod for a pod that failed and leaves the failed one, so the pod is left
//! out of its workloads' tallies and of [`Owners::failing`] and counted by [`Owners::replaced`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use twigo_ipc::{RowHealth, Tone};
use twigo_kinds::REVISION;
use twigo_kinds::pod::{health, status_tone};

use crate::hub::Delta;
use crate::meta::{Meta, Owner};
use crate::store::RowKey;
use crate::table::{Cell, Column, Row, ratio};

/// The column of a pods Table that holds what printPod prints as a pod's Status.
pub(crate) const STATUS: &str = "Status";

/// The columns of a pods Table and of a ReplicaSets Table that hold how many are ready.
pub(crate) const READY: &str = "Ready";

/// The column of a pods Table that holds how many of its readiness gates are open: `1/2`, or
/// `<none>` without any.
const GATES: &str = "Readiness Gates";

/// The column that holds how often its containers restarted: `3`, or `3 (5m ago)` once one has a
/// last restart.
pub(crate) const RESTARTS: &str = "Restarts";

/// The column of a ReplicaSets Table that holds how many replicas it wants.
const DESIRED: &str = "Desired";

/// What a workload's pods say, the worse of them first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// A pod fails: its Status is none that a pod prints while it runs, after it completed or
    /// while it waits.
    Failing,
    /// A pod waits, as one that is being made, scheduled or stopped does, or one that runs with a
    /// container that is not ready.
    Waiting,
}

/// The pods of one workload that fail or wait, and the Status words they print.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    pub failing: u32,
    pub waiting: u32,
    /// Of those that wait, how many stop with all their containers still ready.
    pub stopping_ready: u32,
    /// The Status of the pods that fail or wait, counted, in the order they came.
    statuses: Vec<(Box<str>, u32)>,
}

impl Tally {
    pub fn standing(&self) -> Option<Standing> {
        match (self.failing, self.waiting) {
            (0, 0) => None,
            (0, _) => Some(Standing::Waiting),
            _ => Some(Standing::Failing),
        }
    }

    /// The Status most of the pods that fail print, and how many print it, the first to come of
    /// equals.
    pub fn failing_status(&self) -> Option<(&str, u32)> {
        self.statuses
            .iter()
            .filter(|(status, _)| status_tone(status) == Tone::Danger)
            .reduce(|most, next| if next.1 > most.1 { next } else { most })
            .map(|(status, count)| (&**status, *count))
    }

    fn add(&mut self, unwell: &Unwell) {
        let status = &*unwell.status;
        match unwell.failing {
            true => self.failing += 1,
            false => self.waiting += 1,
        }
        self.stopping_ready += u32::from(unwell.stopping_ready);
        match self
            .statuses
            .iter_mut()
            .find(|(known, _)| &**known == status)
        {
            Some((_, count)) => *count += 1,
            None => self.statuses.push((status.into(), 1)),
        }
    }

    fn remove(&mut self, unwell: &Unwell) {
        let status = &*unwell.status;
        match unwell.failing {
            true => self.failing -= 1,
            false => self.waiting -= 1,
        }
        self.stopping_ready -= u32::from(unwell.stopping_ready);
        if let Some(at) = self
            .statuses
            .iter()
            .position(|(known, _)| &**known == status)
        {
            self.statuses[at].1 -= 1;
            if self.statuses[at].1 == 0 {
                self.statuses.remove(at);
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.failing == 0 && self.waiting == 0
    }
}

/// The uids of the workloads whose [`Tally`], or whose pods that fail or wait, changed.
pub type Changed = HashSet<Arc<str>>;

/// Where a pods Table keeps the cells that say how a pod stands.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PodCells {
    status_at: Option<usize>,
    ready_at: Option<usize>,
    gates_at: Option<usize>,
    restarts_at: Option<usize>,
}

impl PodCells {
    pub(crate) fn of(columns: &[Column]) -> Self {
        let at = |name| columns.iter().position(|column| &*column.name == name);
        Self {
            status_at: at(STATUS),
            ready_at: at(READY),
            gates_at: at(GATES),
            restarts_at: at(RESTARTS),
        }
    }

    pub(crate) fn status<'a>(&self, row: &'a Row) -> Option<&'a str> {
        match row.cells.get(self.status_at?)? {
            Cell::Text(status) => Some(status),
            _ => None,
        }
    }

    pub(crate) fn health(&self, row: &Row) -> Option<RowHealth> {
        let status = self.status(row)?;
        let (ready, gates) = (counts(row, self.ready_at), counts(row, self.gates_at));
        Some(health(status, ready, gates))
    }

    pub(crate) fn restarts(&self, row: &Row) -> u32 {
        restarts(self.restarts_at.and_then(|at| row.cells.get(at)))
    }
}

struct Unwell {
    row: Arc<Row>,
    status: Box<str>,
    failing: bool,
    stopping_ready: bool,
    /// A pod that fails, which its ReplicaSet replaced, so that no tally holds it.
    replaced: bool,
}

impl Unwell {
    fn controller(&self) -> Option<&str> {
        controller(&self.row.meta)
    }
}

/// The ReplicaSets' rows, and where their Table keeps how many replicas they want, how many are
/// ready and their revision.
#[derive(Default)]
struct ReplicaSets {
    desired_at: Option<usize>,
    ready_at: Option<usize>,
    revision_at: Option<usize>,
    rows: HashMap<Arc<str>, Arc<Row>>,
    /// The uids of the ReplicaSets of each controller, by its uid.
    by_controller: HashMap<Box<str>, HashSet<Arc<str>>>,
}

impl ReplicaSets {
    fn set(&mut self, uid: &Arc<str>, row: Option<Arc<Row>>) {
        let held = match row {
            Some(row) => self.rows.insert(Arc::clone(uid), row),
            None => self.rows.remove(uid),
        };
        let before = held.as_deref().and_then(|held| controller(&held.meta));
        let now = self.rows.get(uid).and_then(|row| controller(&row.meta));
        if before == now {
            return;
        }
        if let Some(before) = before
            && let Some(uids) = self.by_controller.get_mut(before)
        {
            uids.remove(uid);
            if uids.is_empty() {
                self.by_controller.remove(before);
            }
        }
        if let Some(now) = now {
            self.by_controller
                .entry(now.into())
                .or_default()
                .insert(Arc::clone(uid));
        }
    }

    fn revision(&self, row: &Row) -> Option<u64> {
        match row.cells.get(self.revision_at?)? {
            Cell::Text(revision) => revision.parse().ok(),
            _ => None,
        }
    }

    /// Whether the row says that all the replicas it wants are ready, none included; a row with no
    /// such columns says no.
    fn complete(&self, row: &Row) -> bool {
        let count = |at: Option<usize>| match row.cells.get(at?) {
            Some(Cell::Int(count)) => Some(*count),
            _ => None,
        };
        matches!((count(self.desired_at), count(self.ready_at)), (Some(desired), Some(ready)) if desired == ready)
    }

    fn replaces(&self, meta: &Meta, failing: bool) -> bool {
        failing
            && controller(meta)
                .and_then(|uid| self.rows.get(uid))
                .is_some_and(|row| self.complete(row))
    }

    /// The uids of what the pod of `meta` counts under: its controller's, and that of the
    /// controller of its ReplicaSet.
    fn holding<'a>(&'a self, meta: &'a Meta) -> impl Iterator<Item = &'a str> {
        let own = controller(meta);
        let top = own.and_then(|uid| self.owner_of(uid));
        [own, top.map(|owner| &*owner.uid)].into_iter().flatten()
    }

    fn owner_of(&self, uid: &str) -> Option<&Owner> {
        self.rows
            .get(uid)
            .and_then(|replica_set| controlling(&replica_set.meta))
    }
}

/// A pod whose Status is Danger, as the hub holds its row.
#[derive(Debug, Clone, Copy)]
pub struct Failing<'a> {
    pub pod: &'a Row,
    pub status: &'a str,
    /// The owner reference of the workload that the tallies count it under last: the controller
    /// of its ReplicaSet where that has one, else its own controller.
    pub workload: Option<&'a Owner>,
}

/// Of the pods of one workload that fail or wait, the one that speaks for it, as `of` says of
/// each whether it fails and its revision: one that fails before one that waits, then of the
/// newest revision, the oldest, then the first by name.
pub fn speaker<'a, T>(
    pods: impl IntoIterator<Item = T>,
    of: impl Fn(&T) -> (bool, Option<u64>, &'a Meta),
) -> Option<T> {
    pods.into_iter().min_by(|a, b| {
        let ((a_fails, a_revision, a), (b_fails, b_revision, b)) = (of(a), of(b));
        b_fails
            .cmp(&a_fails)
            .then_with(|| b_revision.cmp(&a_revision))
            .then_with(|| (a.created, &a.name).cmp(&(b.created, &b.name)))
    })
}

/// The pod that speaks for a workload's pods which fail or wait.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Spoken<'a> {
    pub pod: &'a Row,
    pub status: &'a str,
    pub failing: bool,
}

/// What a pod's Restarts cell counts: `3`, or `3 (5m ago)`.
pub(crate) fn restarts(cell: Option<&Cell>) -> u32 {
    match cell {
        Some(Cell::Text(text)) => text
            .split_whitespace()
            .next()
            .and_then(|count| count.parse().ok()),
        Some(Cell::Int(count)) => u32::try_from(*count).ok(),
        _ => None,
    }
    .unwrap_or_default()
}

#[derive(Default)]
pub struct Owners {
    cells: PodCells,
    /// By pod uid.
    pods: HashMap<Arc<str>, Unwell>,
    replica_sets: ReplicaSets,
    /// By the uid of the workloads that have pods which fail or wait and no ReplicaSet replaced:
    /// the controllers of those pods, and the controllers of those controllers where they are
    /// ReplicaSets.
    tallies: HashMap<Arc<str>, Tally>,
    /// A pod that fails or waits came or went, or changed its Status, controller or restarts, or
    /// was replaced or no more, or a ReplicaSet's controller or revision changed, since
    /// [`Owners::take_moved`].
    moved: bool,
}

impl Owners {
    /// What the pods of the workload with `uid` say; none where none fails or waits.
    pub fn tally(&self, uid: &str) -> Option<&Tally> {
        self.tallies.get(uid)
    }

    pub fn standing(&self, uid: &str) -> Option<Standing> {
        self.tally(uid).and_then(Tally::standing)
    }

    /// Every workload that has pods which fail or wait, by uid.
    pub fn tallies(&self) -> impl Iterator<Item = (&str, &Tally)> {
        self.tallies.iter().map(|(uid, tally)| (&**uid, tally))
    }

    /// The pods whose Status is Danger and no ReplicaSet replaced, whatever controls them.
    pub fn failing(&self) -> impl Iterator<Item = Failing<'_>> {
        self.pods
            .values()
            .filter(|unwell| unwell.failing && !unwell.replaced)
            .map(|unwell| Failing {
                pod: &unwell.row,
                status: &unwell.status,
                workload: self.workload(&unwell.row.meta),
            })
    }

    fn workload<'a>(&'a self, meta: &'a Meta) -> Option<&'a Owner> {
        let controller = controlling(meta)?;
        Some(
            self.replica_sets
                .owner_of(&controller.uid)
                .unwrap_or(controller),
        )
    }

    /// How many pods whose Status is Danger a ReplicaSet with all its replicas ready has left.
    pub fn replaced(&self) -> usize {
        self.pods.values().filter(|unwell| unwell.replaced).count()
    }

    pub fn replica_set(&self, uid: &str) -> Option<&Row> {
        self.replica_sets.rows.get(uid).map(|row| &**row)
    }

    /// Whether the ReplicaSet with `uid` says that all the replicas it wants are ready, so that
    /// it replaced the pods of its that fail.
    pub(crate) fn complete(&self, uid: &str) -> bool {
        self.replica_set(uid)
            .is_some_and(|row| self.replica_sets.complete(row))
    }

    /// The revision a Deployment's controller numbered the ReplicaSet of `replica_set` by.
    pub fn revision(&self, replica_set: &Row) -> Option<u64> {
        self.replica_sets.revision(replica_set)
    }

    pub fn replica_sets_of<'a>(&'a self, uid: &'a str) -> impl Iterator<Item = &'a Row> {
        self.replica_sets
            .by_controller
            .get(uid)
            .into_iter()
            .flatten()
            .filter_map(|uid| self.replica_sets.rows.get(uid))
            .map(|row| &**row)
    }

    pub fn is_unwell(&self, uid: &str) -> bool {
        self.pods.contains_key(uid)
    }

    /// Whether what [`Owners::failing`] and [`Owners::replica_set`] say changed since the last
    /// call, which a pod's restarts count as and a row that changed in nothing else does not.
    pub fn take_moved(&mut self) -> bool {
        std::mem::take(&mut self.moved)
    }

    /// The pod that speaks for each of `workloads` whose pods fail or wait, as [`speaker`] chooses.
    pub(crate) fn speakers<'a>(
        &'a self,
        workloads: &HashSet<&str>,
    ) -> HashMap<&'a str, Spoken<'a>> {
        if workloads.is_empty() {
            return HashMap::new();
        }
        let mut unwell: HashMap<&'a str, Vec<Spoken<'a>>> = HashMap::new();
        for pod in self.pods.values().filter(|pod| !pod.replaced) {
            for uid in self.replica_sets.holding(&pod.row.meta) {
                if workloads.contains(uid) {
                    unwell.entry(uid).or_default().push(Spoken {
                        pod: &pod.row,
                        status: &pod.status,
                        failing: pod.failing,
                    });
                }
            }
        }
        unwell
            .into_iter()
            .filter_map(|(uid, pods)| {
                let chosen = speaker(pods, |spoken| {
                    let meta = &spoken.pod.meta;
                    (spoken.failing, self.revision_of(meta), meta)
                })?;
                Some((uid, chosen))
            })
            .collect()
    }

    pub(crate) fn replaces(&self, meta: &Meta, failing: bool) -> bool {
        self.replica_sets.replaces(meta, failing)
    }

    /// The revision of the ReplicaSet that controls the pod of `meta`.
    pub fn revision_of(&self, meta: &Meta) -> Option<u64> {
        let replica_set = self.replica_set(&controlling(meta)?.uid)?;
        self.revision(replica_set)
    }

    /// Each pod that fails or waits and has a controller, by its uid, with its controller and the
    /// restarts it prints.
    pub fn unwell(&self) -> impl Iterator<Item = (&str, &str, u32)> {
        self.pods.iter().filter_map(|(uid, unwell)| {
            let restarts = self.cells.restarts(&unwell.row);
            Some((&**uid, unwell.controller()?, restarts))
        })
    }

    /// Takes in what changed in the pods' Table rows, and says which workloads' tallies changed.
    /// A pod with no controller belongs to no workload.
    pub fn pods(&mut self, delta: &Delta<Row>) -> Changed {
        let mut changed = Changed::new();
        match delta {
            Delta::Reset { rows, columns } => {
                if let Some(columns) = columns {
                    self.cells = PodCells::of(columns);
                }
                self.pods.clear();
                changed.extend(self.tallies.drain().map(|(uid, _)| uid));
                for row in rows {
                    self.upsert(row, &mut changed);
                }
                self.moved = true;
            }
            Delta::Changed { upserted, removed } => {
                for key in removed {
                    if let RowKey::Uid(uid) = key {
                        self.forget(uid, &mut changed);
                    }
                }
                for row in upserted {
                    self.upsert(row, &mut changed);
                }
            }
        }
        changed
    }

    /// Takes in what changed in the ReplicaSets' Table rows, which says whose pods are a
    /// Deployment's and which pods a ReplicaSet with all its replicas ready replaced.
    pub fn replica_sets(&mut self, delta: &Delta<Row>) -> Changed {
        let mut changed = Changed::new();
        match delta {
            Delta::Reset { rows, columns } => {
                if let Some(columns) = columns {
                    let at = |name| columns.iter().position(|column| &*column.name == name);
                    self.replica_sets.desired_at = at(DESIRED);
                    self.replica_sets.ready_at = at(READY);
                    self.replica_sets.revision_at = at(REVISION);
                }
                self.replica_sets.rows.clear();
                self.replica_sets.by_controller.clear();
                for row in rows {
                    if let Some(uid) = &row.meta.uid {
                        self.replica_sets.set(uid, Some(Arc::clone(row)));
                    }
                }
                changed.extend(self.tallies.drain().map(|(uid, _)| uid));
                for unwell in self.pods.values_mut() {
                    unwell.replaced = self.replica_sets.replaces(&unwell.row.meta, unwell.failing);
                    attach(&mut self.tallies, &self.replica_sets, unwell, &mut changed);
                }
                self.moved = true;
            }
            Delta::Changed { upserted, removed } => {
                for key in removed {
                    if let RowKey::Uid(uid) = key {
                        self.set_replica_set(uid, None, &mut changed);
                    }
                }
                for row in upserted {
                    if let Some(uid) = &row.meta.uid {
                        self.set_replica_set(uid, Some(row), &mut changed);
                    }
                }
            }
        }
        changed
    }

    fn upsert(&mut self, row: &Arc<Row>, changed: &mut Changed) {
        let Some(uid) = &row.meta.uid else {
            return;
        };
        let now = self.ailing(row);
        let same = match (self.pods.get(uid), &now) {
            (Some(held), Some((status, failing))) => {
                *held.status == **status
                    && held.failing == *failing
                    && held.stopping_ready == self.stops_ready(row, status)
                    && held.controller() == controller(&row.meta)
                    && self.cells.restarts(&held.row) == self.cells.restarts(row)
            }
            (None, None) => true,
            _ => false,
        };
        if same {
            if let Some(held) = self.pods.get_mut(uid) {
                // What is read of a pod that fails or waits holds for its version.
                if held.row.meta.resource_version != row.meta.resource_version {
                    let workloads = self
                        .replica_sets
                        .holding(&held.row.meta)
                        .filter_map(|uid| self.tallies.get_key_value(uid));
                    changed.extend(workloads.map(|(uid, _)| Arc::clone(uid)));
                }
                held.row = Arc::clone(row);
            }
            return;
        }
        self.forget(uid, changed);
        if let Some((status, failing)) = now {
            let mut unwell = Unwell {
                row: Arc::clone(row),
                status: status.into(),
                failing,
                stopping_ready: self.stops_ready(row, status),
                replaced: false,
            };
            unwell.replaced = self.replica_sets.replaces(&row.meta, failing);
            attach(&mut self.tallies, &self.replica_sets, &unwell, changed);
            self.pods.insert(Arc::clone(uid), unwell);
            self.moved = true;
        }
    }

    /// The pod's Status where it fails or waits, and whether it fails.
    fn ailing<'a>(&self, row: &'a Row) -> Option<(&'a str, bool)> {
        let status = self.cells.status(row)?;
        match self.cells.health(row)? {
            RowHealth::Failing => Some((status, true)),
            RowHealth::Pending => Some((status, false)),
            RowHealth::Healthy | RowHealth::Finished => None,
        }
    }

    fn stops_ready(&self, row: &Row, status: &str) -> bool {
        let full = |(ready, of)| ready == of;
        status == "Terminating"
            && counts(row, self.cells.ready_at).is_some_and(full)
            && counts(row, self.cells.gates_at).is_none_or(full)
    }

    fn forget(&mut self, uid: &str, changed: &mut Changed) {
        if let Some(unwell) = self.pods.remove(uid) {
            detach(&mut self.tallies, &self.replica_sets, &unwell, changed);
            self.moved = true;
        }
    }

    /// A ReplicaSet came, changed or went: where its controller changed, the pods it has that
    /// fail or wait move from the tally of the old controller to that of the new, and where its
    /// row crossed the line of having all its replicas ready, the pods that fail leave its tallies
    /// or come back to them.
    fn set_replica_set(&mut self, uid: &Arc<str>, row: Option<&Arc<Row>>, changed: &mut Changed) {
        let held = self.replica_sets.rows.get(uid);
        let (before, now) = (
            held.and_then(|held| controller(&held.meta)).map(Box::from),
            row.and_then(|row| controller(&row.meta)),
        );
        let revision = |row: &Arc<Row>| self.replica_sets.revision(row);
        let revised = held.map(revision) != row.map(revision);
        let moves = before.as_deref() != now;
        let complete =
            |row: Option<&Arc<Row>>| row.is_some_and(|row| self.replica_sets.complete(row));
        let crosses = complete(held) != complete(row);
        if crosses || (moves && self.tallies.contains_key(uid)) {
            let replaces = complete(row);
            for unwell in self
                .pods
                .values_mut()
                .filter(|unwell| unwell.controller() == Some(uid))
            {
                let replaced = replaces && unwell.failing;
                match (unwell.replaced, replaced) {
                    (false, false) => {
                        if let Some(old) = &before {
                            remove_from(&mut self.tallies, old, unwell, changed);
                        }
                        if let Some(new) = now {
                            add_to(&mut self.tallies, new, unwell, changed);
                        }
                    }
                    (false, true) => {
                        remove_from(&mut self.tallies, uid, unwell, changed);
                        if let Some(old) = &before {
                            remove_from(&mut self.tallies, old, unwell, changed);
                        }
                    }
                    (true, false) => {
                        add_to(&mut self.tallies, uid, unwell, changed);
                        if let Some(new) = now {
                            add_to(&mut self.tallies, new, unwell, changed);
                        }
                    }
                    (true, true) => {}
                }
                self.moved |= unwell.replaced != replaced;
                unwell.replaced = replaced;
            }
        }
        self.moved |= moves || revised;
        self.replica_sets.set(uid, row.map(Arc::clone));
    }
}

/// What a `ready/of` cell counts.
fn counts(row: &Row, at: Option<usize>) -> Option<(u64, u64)> {
    match row.cells.get(at?)? {
        Cell::Text(text) => ratio(text),
        _ => None,
    }
}

pub fn controller(meta: &Meta) -> Option<&str> {
    controlling(meta).map(|owner| &*owner.uid)
}

pub(crate) fn controlling(meta: &Meta) -> Option<&Owner> {
    meta.owners.iter().find(|owner| owner.controller)
}

fn attach(
    tallies: &mut HashMap<Arc<str>, Tally>,
    replica_sets: &ReplicaSets,
    unwell: &Unwell,
    changed: &mut Changed,
) {
    if unwell.replaced {
        return;
    }
    for uid in replica_sets.holding(&unwell.row.meta) {
        add_to(tallies, uid, unwell, changed);
    }
}

fn detach(
    tallies: &mut HashMap<Arc<str>, Tally>,
    replica_sets: &ReplicaSets,
    unwell: &Unwell,
    changed: &mut Changed,
) {
    if unwell.replaced {
        return;
    }
    for uid in replica_sets.holding(&unwell.row.meta) {
        remove_from(tallies, uid, unwell, changed);
    }
}

fn add_to(
    tallies: &mut HashMap<Arc<str>, Tally>,
    workload: &str,
    unwell: &Unwell,
    changed: &mut Changed,
) {
    tallies.entry(workload.into()).or_default().add(unwell);
    changed.insert(workload.into());
}

fn remove_from(
    tallies: &mut HashMap<Arc<str>, Tally>,
    workload: &str,
    unwell: &Unwell,
    changed: &mut Changed,
) {
    if let Some(tally) = tallies.get_mut(workload) {
        tally.remove(unwell);
        if tally.is_empty() {
            tallies.remove(workload);
        }
    }
    changed.insert(workload.into());
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::table::{Column, ColumnKind};

    fn columns() -> Arc<[Column]> {
        ["Name", "Ready", "Status", "Restarts", "Readiness Gates"]
            .into_iter()
            .map(|name| Column {
                name: name.into(),
                kind: ColumnKind::String,
                format: "".into(),
                priority: 0,
                prints_duration: false,
            })
            .collect()
    }

    fn row(uid: &str, owner: Option<&str>, cells: Vec<Cell>) -> Arc<Row> {
        Arc::new(Row {
            meta: Meta {
                name: uid.into(),
                namespace: Some("payments".into()),
                uid: Some(uid.into()),
                resource_version: "1".into(),
                labels: Box::default(),
                owners: owner
                    .map(|owner| {
                        Box::new([Owner::new(
                            "apps/v1".into(),
                            "ReplicaSet".into(),
                            owner.into(),
                            owner.into(),
                            true,
                        )]) as Box<[Owner]>
                    })
                    .unwrap_or_default(),
                created: None,
                received: 0,
                generated: None,
            },
            cells: cells.into(),
        })
    }

    fn pod(uid: &str, owner: Option<&str>, status: &str) -> Arc<Row> {
        restarted(uid, owner, status, "0")
    }

    fn restarted(uid: &str, owner: Option<&str>, status: &str, restarts: &str) -> Arc<Row> {
        let ready = if status == "Running" { "1/1" } else { "0/1" };
        row(
            uid,
            owner,
            vec![
                Cell::Text(uid.into()),
                Cell::Text(ready.into()),
                Cell::Text(status.into()),
                Cell::Text(restarts.into()),
            ],
        )
    }

    #[test]
    fn a_pod_that_runs_with_a_readiness_gate_shut_waits() {
        let mut owners = Owners::default();
        let gated = |uid: &str, gates: &str| {
            let mut pod = (*pod(uid, Some("api"), "Running")).clone();
            let mut cells = pod.cells.to_vec();
            cells.push(Cell::Text(gates.into()));
            pod.cells = cells.into();
            Arc::new(pod)
        };
        owners.pods(&reset(vec![
            gated("open", "1/1"),
            gated("shut", "0/1"),
            gated("none", "<none>"),
        ]));
        let tally = owners.tally("api").unwrap();
        assert_eq!((tally.failing, tally.waiting), (0, 1));
    }

    #[test]
    fn a_troubled_pod_whose_version_alone_moved_changes_its_workloads() {
        let mut owners = Owners::default();
        owners.replica_sets(&reset(vec![set("api-1", Some("api"))]));
        let crashed = pod("p", Some("api-1"), "Error");
        owners.pods(&reset(vec![crashed.clone()]));
        owners.take_moved();
        let mut newer = (*crashed).clone();
        newer.meta.resource_version = "2".into();
        let changed_of = owners.pods(&changed(vec![Arc::new(newer.clone())], &[]));
        let mut uids: Vec<&str> = changed_of.iter().map(|uid| &**uid).collect();
        uids.sort_unstable();
        assert_eq!(uids, ["api", "api-1"]);
        assert!(!owners.take_moved(), "no home says it otherwise");
        let same = owners.pods(&changed(vec![Arc::new(newer)], &[]));
        assert!(same.is_empty(), "{same:?}");
    }

    fn set(uid: &str, owner: Option<&str>) -> Arc<Row> {
        row(uid, owner, Vec::new())
    }

    fn reset(rows: Vec<Arc<Row>>) -> Delta<Row> {
        Delta::Reset {
            rows,
            columns: Some(columns()),
        }
    }

    fn changed(upserted: Vec<Arc<Row>>, removed: &[&str]) -> Delta<Row> {
        Delta::Changed {
            upserted,
            removed: removed
                .iter()
                .map(|uid| RowKey::Uid((*uid).into()))
                .collect(),
        }
    }

    fn names(changed: &Changed) -> Vec<&str> {
        let mut names: Vec<&str> = changed.iter().map(|uid| &**uid).collect();
        names.sort_unstable();
        names
    }

    fn owners(sets: Vec<Arc<Row>>) -> Owners {
        let mut owners = Owners::default();
        owners.replica_sets(&reset(sets));
        owners.pods(&reset(Vec::new()));
        owners
    }

    #[test]
    fn a_pod_that_crashes_fails_its_replica_set_and_its_deployment_until_it_runs_again() {
        let mut owners = owners(vec![set("rs-4", Some("api"))]);
        let said = owners.pods(&changed(
            vec![pod("p1", Some("rs-4"), "CrashLoopBackOff")],
            &[],
        ));
        assert_eq!(names(&said), ["api", "rs-4"]);
        for uid in ["api", "rs-4"] {
            assert_eq!(owners.standing(uid), Some(Standing::Failing), "{uid}");
        }
        let said = owners.pods(&changed(vec![pod("p1", Some("rs-4"), "Running")], &[]));
        assert_eq!(names(&said), ["api", "rs-4"]);
        assert_eq!(owners.standing("api"), None);
        assert!(owners.tallies.is_empty() && owners.pods.is_empty());
    }

    #[test]
    fn a_pod_that_waits_makes_its_workload_wait_and_one_that_fails_outranks_it() {
        let mut owners = owners(vec![set("rs-4", Some("api"))]);
        owners.pods(&changed(
            vec![pod("p1", Some("rs-4"), "ContainerCreating")],
            &[],
        ));
        assert_eq!(owners.standing("api"), Some(Standing::Waiting));
        owners.pods(&changed(vec![pod("p2", Some("rs-4"), "ErrImagePull")], &[]));
        assert_eq!(owners.standing("api"), Some(Standing::Failing));
        let tally = owners.tally("api").unwrap();
        assert_eq!((tally.failing, tally.waiting), (1, 1));
    }

    #[test]
    fn a_pod_that_runs_with_a_container_not_ready_waits() {
        let mut owners = owners(vec![set("rs-4", Some("api"))]);
        let half = row(
            "p1",
            Some("rs-4"),
            vec![
                Cell::Text("p1".into()),
                Cell::Text("1/2".into()),
                Cell::Text("Running".into()),
                Cell::Text("0".into()),
            ],
        );
        owners.pods(&changed(vec![half], &[]));
        assert_eq!(owners.standing("api"), Some(Standing::Waiting));
        assert_eq!(owners.tally("api").unwrap().failing_status(), None);
        owners.pods(&changed(vec![pod("p1", Some("rs-4"), "Running")], &[]));
        assert_eq!(owners.standing("api"), None);
    }

    #[test]
    fn the_status_most_of_its_failing_pods_print_is_the_workload_s() {
        let mut owners = owners(vec![]);
        owners.pods(&reset(vec![
            pod("p1", Some("db"), "CrashLoopBackOff"),
            pod("p2", Some("db"), "ImagePullBackOff"),
            pod("p3", Some("db"), "ImagePullBackOff"),
            pod("p4", Some("db"), "Pending"),
        ]));
        let tally = owners.tally("db").unwrap();
        assert_eq!(tally.failing_status(), Some(("ImagePullBackOff", 2)));
        assert_eq!((tally.failing, tally.waiting), (3, 1));
    }

    #[test]
    fn a_deleted_pod_leaves_its_workload() {
        let mut owners = owners(vec![set("rs-4", Some("api"))]);
        owners.pods(&changed(vec![pod("p1", Some("rs-4"), "Error")], &[]));
        let said = owners.pods(&changed(Vec::new(), &["p1"]));
        assert_eq!(names(&said), ["api", "rs-4"]);
        assert_eq!(owners.standing("api"), None);
    }

    #[test]
    fn a_pod_with_no_controller_belongs_to_no_workload_and_is_still_a_failing_pod() {
        let mut owners = owners(vec![]);
        let said = owners.pods(&reset(vec![pod("bare", None, "CrashLoopBackOff")]));
        assert!(said.is_empty());
        assert!(owners.tallies.is_empty());
        let failing: Vec<_> = owners.failing().map(|failing| failing.status).collect();
        assert_eq!(failing, ["CrashLoopBackOff"]);
    }

    #[test]
    fn the_failing_pods_come_with_their_rows_and_the_waiting_ones_do_not() {
        let mut owners = owners(vec![set("rs-4", Some("api"))]);
        owners.pods(&reset(vec![
            restarted("p1", Some("rs-4"), "CrashLoopBackOff", "3 (5m ago)"),
            restarted("p2", Some("rs-4"), "ContainerCreating", "0"),
            restarted("p3", Some("rs-4"), "Running", "0"),
        ]));
        let failing: Vec<_> = owners
            .failing()
            .map(|failing| failing.pod.meta.name.to_string())
            .collect();
        assert_eq!(failing, ["p1"]);
        assert_eq!(restarts(&owners)[0].2, 3);
        assert!(owners.is_unwell("p2") && !owners.is_unwell("p3"));
    }

    #[test]
    fn a_pod_that_restarts_again_moves_the_index_and_says_its_workloads() {
        let mut owners = owners(vec![set("rs-4", Some("api"))]);
        owners.pods(&reset(vec![restarted(
            "p1",
            Some("rs-4"),
            "CrashLoopBackOff",
            "3 (5m ago)",
        )]));
        assert!(owners.take_moved());
        assert!(!owners.take_moved(), "taken");
        let said = owners.pods(&changed(
            vec![restarted(
                "p1",
                Some("rs-4"),
                "CrashLoopBackOff",
                "4 (10s ago)",
            )],
            &[],
        ));
        assert_eq!(names(&said), ["api", "rs-4"]);
        assert!(owners.take_moved());
        assert_eq!(restarts(&owners)[0].2, 4);
        owners.pods(&changed(vec![pod("p9", Some("rs-4"), "Running")], &[]));
        assert!(!owners.take_moved(), "a pod that runs moves nothing");
    }

    #[test]
    fn a_failing_pod_whose_row_changed_in_nothing_the_index_reads_moves_nothing() {
        let mut owners = owners(vec![set("rs-4", Some("api"))]);
        owners.pods(&reset(vec![restarted(
            "p1",
            Some("rs-4"),
            "CrashLoopBackOff",
            "3 (5m ago)",
        )]));
        assert!(owners.take_moved());
        let ready = row(
            "p1",
            Some("rs-4"),
            vec![
                Cell::Text("p1".into()),
                Cell::Text("1/2".into()),
                Cell::Text("CrashLoopBackOff".into()),
                Cell::Text("3 (6m ago)".into()),
            ],
        );
        let said = owners.pods(&changed(vec![ready], &[]));
        assert!(said.is_empty());
        assert!(!owners.take_moved(), "its Ready and its last restart's age");
        assert_eq!(restarts(&owners)[0].2, 3);
    }

    #[test]
    fn a_replica_set_keeps_its_row_and_its_revision_moves_the_index() {
        let mut owners = Owners::default();
        let named = |name: &str| Column {
            name: name.into(),
            kind: ColumnKind::String,
            format: "".into(),
            priority: 0,
            prints_duration: false,
        };
        owners.replica_sets(&Delta::Reset {
            rows: Vec::new(),
            columns: Some([named(REVISION), named("Name")].into()),
        });
        let versioned = |revision: &str| {
            let mut replica_set = (*set("rs-4", Some("api"))).clone();
            replica_set.cells = Box::new([Cell::Text(revision.into()), Cell::Text("api".into())]);
            Arc::new(replica_set)
        };
        let revision = |owners: &Owners| {
            owners
                .replica_set("rs-4")
                .and_then(|row| owners.revision(row))
        };
        owners.replica_sets(&changed(vec![versioned("4")], &[]));
        assert!(owners.take_moved());
        assert_eq!(revision(&owners), Some(4));
        owners.replica_sets(&changed(vec![versioned("4")], &[]));
        assert!(
            !owners.take_moved(),
            "a write that changed neither moves nothing"
        );
        owners.replica_sets(&changed(vec![versioned("6")], &[]));
        assert!(owners.take_moved());
        assert_eq!(revision(&owners), Some(6));
        assert_eq!(owners.replica_sets_of("api").count(), 1);
        assert_eq!(owners.replica_sets_of("web").count(), 0);
    }

    #[test]
    fn a_job_s_pods_fold_into_the_job_alone() {
        let mut owners = owners(vec![set("rs-4", Some("api"))]);
        owners.pods(&reset(vec![
            pod("p1", Some("migrate"), "Error"),
            pod("p2", Some("migrate"), "Error"),
        ]));
        assert_eq!(owners.tally("migrate").map(|tally| tally.failing), Some(2));
        assert_eq!(owners.tallies.len(), 1);
    }

    #[test]
    fn a_replica_set_with_no_deployment_is_its_own_workload() {
        let mut owners = owners(vec![set("rs-1", None)]);
        owners.pods(&reset(vec![pod("p1", Some("rs-1"), "CrashLoopBackOff")]));
        assert_eq!(owners.standing("rs-1"), Some(Standing::Failing));
        assert_eq!(owners.tallies.len(), 1);
    }

    #[test]
    fn a_replica_set_that_comes_after_its_pods_gives_them_to_its_deployment() {
        let mut owners = Owners::default();
        owners.pods(&reset(vec![pod("p1", Some("rs-4"), "CrashLoopBackOff")]));
        assert_eq!(owners.standing("api"), None);
        let said = owners.replica_sets(&changed(vec![set("rs-4", Some("api"))], &[]));
        assert_eq!(names(&said), ["api"]);
        assert_eq!(owners.standing("api"), Some(Standing::Failing));
        assert_eq!(owners.standing("rs-4"), Some(Standing::Failing));
    }

    #[test]
    fn a_replica_set_that_changes_or_loses_its_controller_moves_its_pods() {
        let mut owners = owners(vec![set("rs-4", Some("api"))]);
        owners.pods(&reset(vec![pod("p1", Some("rs-4"), "Error")]));
        let said = owners.replica_sets(&changed(vec![set("rs-4", Some("web"))], &[]));
        assert_eq!(names(&said), ["api", "web"]);
        assert_eq!(owners.standing("api"), None);
        assert_eq!(owners.standing("web"), Some(Standing::Failing));
        assert_eq!(owners.replica_sets_of("api").count(), 0);
        assert_eq!(owners.replica_sets_of("web").count(), 1);
        let said = owners.replica_sets(&changed(Vec::new(), &["rs-4"]));
        assert_eq!(names(&said), ["web"]);
        assert_eq!(owners.standing("web"), None);
        assert_eq!(owners.standing("rs-4"), Some(Standing::Failing));
        assert_eq!(owners.replica_sets_of("web").count(), 0);
    }

    #[test]
    fn a_relist_of_the_replica_sets_or_the_pods_starts_the_tallies_again() {
        let mut owners = owners(vec![set("rs-4", Some("api"))]);
        owners.pods(&reset(vec![pod("p1", Some("rs-4"), "Error")]));
        owners.replica_sets(&reset(vec![set("rs-4", Some("web"))]));
        assert_eq!(owners.standing("api"), None);
        assert_eq!(owners.standing("web"), Some(Standing::Failing));
        let said = owners.pods(&reset(vec![pod("p2", Some("rs-4"), "Running")]));
        assert_eq!(names(&said), ["rs-4", "web"]);
        assert!(owners.tallies.is_empty());
    }

    #[test]
    fn it_holds_nothing_for_pods_that_run() {
        let mut owners = owners(vec![set("rs-4", Some("api"))]);
        owners.pods(&reset(
            (0..100)
                .map(|at| pod(&format!("p{at}"), Some("rs-4"), "Running"))
                .collect(),
        ));
        assert!(owners.pods.is_empty() && owners.tallies.is_empty());
    }

    fn restarts(owners: &Owners) -> Vec<(String, String, u32)> {
        let mut unwell: Vec<(String, String, u32)> = owners
            .unwell()
            .map(|(uid, controller, restarts)| (uid.to_owned(), controller.to_owned(), restarts))
            .collect();
        unwell.sort();
        unwell
    }

    #[test]
    fn a_pod_that_fails_says_how_often_it_restarted_where_its_row_prints_it() {
        let mut owners = owners(vec![]);
        owners.pods(&reset(vec![
            restarted("p1", Some("rs-4"), "CrashLoopBackOff", "12 (3m ago)"),
            restarted("p2", Some("rs-4"), "CrashLoopBackOff", "0"),
            restarted("p3", Some("rs-4"), "ContainerCreating", "<unknown>"),
            restarted("fine", Some("rs-4"), "Running", "5"),
            pod("p4", Some("rs-4"), "Error"),
        ]));
        assert_eq!(
            restarts(&owners),
            [
                ("p1".to_owned(), "rs-4".to_owned(), 12),
                ("p2".to_owned(), "rs-4".to_owned(), 0),
                ("p3".to_owned(), "rs-4".to_owned(), 0),
                ("p4".to_owned(), "rs-4".to_owned(), 0),
            ]
        );
    }

    #[test]
    fn a_pod_that_restarted_again_changes_its_workload_and_one_that_did_not_changes_none() {
        let mut owners = owners(vec![]);
        owners.pods(&reset(vec![restarted(
            "p1",
            Some("db"),
            "CrashLoopBackOff",
            "3 (5m ago)",
        )]));
        let same = owners.pods(&changed(
            vec![restarted(
                "p1",
                Some("db"),
                "CrashLoopBackOff",
                "3 (6m ago)",
            )],
            &[],
        ));
        assert!(same.is_empty());
        let again = owners.pods(&changed(
            vec![restarted(
                "p1",
                Some("db"),
                "CrashLoopBackOff",
                "4 (10s ago)",
            )],
            &[],
        ));
        assert_eq!(names(&again), ["db"]);
        assert_eq!(restarts(&owners)[0].2, 4);
        assert_eq!(owners.tally("db").map(|tally| tally.failing), Some(1));
    }

    #[test]
    fn a_pod_whose_status_did_not_change_changes_no_tally() {
        let mut owners = owners(vec![set("rs-4", Some("api"))]);
        owners.pods(&reset(vec![pod("p1", Some("rs-4"), "CrashLoopBackOff")]));
        let said = owners.pods(&changed(
            vec![pod("p1", Some("rs-4"), "CrashLoopBackOff")],
            &[],
        ));
        assert!(said.is_empty());
    }

    fn counted(owners: &Owners) -> (usize, usize) {
        (owners.failing().count(), owners.replaced())
    }

    fn sized(uid: &str, owner: Option<&str>, desired: i64, ready: i64) -> Arc<Row> {
        row(
            uid,
            owner,
            vec![
                Cell::Text(uid.into()),
                Cell::Int(desired),
                Cell::Int(ready),
                Cell::Int(ready),
                Cell::Age,
                Cell::Text("4".into()),
            ],
        )
    }

    fn sized_columns() -> Arc<[Column]> {
        ["Name", "Desired", "Current", "Ready", "Age"]
            .into_iter()
            .map(|name| Column {
                name: name.into(),
                kind: ColumnKind::String,
                format: "".into(),
                priority: 0,
                prints_duration: false,
            })
            .collect()
    }

    fn sets_of(rows: Vec<Arc<Row>>) -> Owners {
        let mut owners = Owners::default();
        owners.replica_sets(&Delta::Reset {
            rows,
            columns: Some(sized_columns()),
        });
        owners.pods(&reset(Vec::new()));
        owners
    }

    #[test]
    fn an_evicted_pod_its_replica_set_replaced_leaves_its_deployment_healthy_and_counts_as_replaced()
     {
        let mut owners = sets_of(vec![sized("rs-1", Some("web"), 3, 3)]);
        owners.pods(&reset(vec![pod("p4", Some("rs-1"), "Evicted")]));
        assert_eq!(owners.standing("web"), None);
        assert_eq!(owners.standing("rs-1"), None);
        assert_eq!(counted(&owners), (0, 1));
        assert!(owners.is_unwell("p4"), "it is still no pod that runs");
    }

    #[test]
    fn a_pod_that_waits_stays_waiting_whatever_its_replica_set_says() {
        let mut owners = sets_of(vec![sized("rs-1", Some("web"), 3, 3)]);
        owners.pods(&reset(vec![pod("p4", Some("rs-1"), "Terminating")]));
        assert_eq!(owners.standing("web"), Some(Standing::Waiting));
        assert_eq!(counted(&owners), (0, 0));
    }

    #[test]
    fn the_same_pod_of_a_replica_set_short_of_ready_fails_its_deployment() {
        let mut owners = sets_of(vec![sized("rs-1", Some("web"), 3, 2)]);
        owners.pods(&reset(vec![pod("p4", Some("rs-1"), "Evicted")]));
        assert_eq!(owners.standing("web"), Some(Standing::Failing));
        assert_eq!(counted(&owners), (1, 0));
    }

    #[test]
    fn a_pod_left_by_a_replica_set_scaled_to_none_is_replaced() {
        let mut owners = sets_of(vec![sized("rs-1", Some("web"), 0, 0)]);
        owners.pods(&reset(vec![pod("p4", Some("rs-1"), "Evicted")]));
        assert_eq!(owners.standing("web"), None);
        assert_eq!(counted(&owners), (0, 1));
    }

    #[test]
    fn a_pod_that_crash_loops_in_a_replica_set_short_of_ready_fails_its_deployment() {
        let mut owners = sets_of(vec![sized("rs-1", Some("web"), 3, 2)]);
        owners.pods(&reset(vec![pod("p4", Some("rs-1"), "CrashLoopBackOff")]));
        assert_eq!(owners.standing("web"), Some(Standing::Failing));
        assert_eq!(counted(&owners), (1, 0));
    }

    #[test]
    fn a_replica_set_s_readiness_moves_its_pods_standing_both_ways_and_says_the_workloads() {
        let mut owners = sets_of(vec![sized("rs-1", Some("web"), 3, 2)]);
        owners.pods(&reset(vec![pod("p4", Some("rs-1"), "Evicted")]));
        assert!(owners.take_moved());
        let said = owners.replica_sets(&changed(vec![sized("rs-1", Some("web"), 3, 3)], &[]));
        assert_eq!(names(&said), ["rs-1", "web"]);
        assert_eq!(owners.standing("web"), None);
        assert_eq!(counted(&owners), (0, 1));
        assert!(owners.take_moved());
        let said = owners.replica_sets(&changed(vec![sized("rs-1", Some("web"), 3, 2)], &[]));
        assert_eq!(names(&said), ["rs-1", "web"]);
        assert_eq!(owners.standing("web"), Some(Standing::Failing));
        assert_eq!(counted(&owners), (1, 0));
        assert!(owners.take_moved());
    }

    #[test]
    fn a_replica_set_row_that_stays_on_one_side_moves_nothing() {
        let mut owners = sets_of(vec![sized("rs-1", Some("web"), 3, 3)]);
        owners.pods(&reset(vec![pod("p4", Some("rs-1"), "Evicted")]));
        assert!(owners.take_moved());
        let said = owners.replica_sets(&changed(vec![sized("rs-1", Some("web"), 5, 5)], &[]));
        assert!(said.is_empty());
        assert!(!owners.take_moved());
    }

    #[test]
    fn a_replica_set_that_comes_after_its_pods_replaces_them_and_one_that_goes_gives_them_back() {
        let mut owners = Owners::default();
        owners.pods(&reset(vec![pod("p4", Some("rs-1"), "Evicted")]));
        assert_eq!(owners.standing("rs-1"), Some(Standing::Failing));
        owners.replica_sets(&Delta::Reset {
            rows: vec![sized("rs-1", Some("web"), 3, 3)],
            columns: Some(sized_columns()),
        });
        assert_eq!(owners.standing("rs-1"), None);
        assert_eq!(owners.standing("web"), None);
        assert_eq!(counted(&owners), (0, 1));
        let said = owners.replica_sets(&changed(Vec::new(), &["rs-1"]));
        assert_eq!(names(&said), ["rs-1"]);
        assert_eq!(owners.standing("rs-1"), Some(Standing::Failing));
        assert_eq!(counted(&owners), (1, 0));
    }

    #[test]
    fn a_replica_set_that_changes_its_deployment_and_its_readiness_at_once_moves_its_pods_once() {
        let mut owners = sets_of(vec![sized("rs-1", Some("api"), 3, 2)]);
        owners.pods(&reset(vec![pod("p4", Some("rs-1"), "Evicted")]));
        let said = owners.replica_sets(&changed(vec![sized("rs-1", Some("web"), 3, 3)], &[]));
        assert_eq!(names(&said), ["api", "rs-1"]);
        assert_eq!(owners.standing("api"), None);
        assert_eq!(counted(&owners), (0, 1));
        let said = owners.replica_sets(&changed(vec![sized("rs-1", Some("api"), 3, 2)], &[]));
        assert_eq!(names(&said), ["api", "rs-1"]);
        assert_eq!(owners.standing("api"), Some(Standing::Failing));
        assert_eq!(owners.standing("web"), None);
    }

    #[test]
    fn a_pod_that_waits_stays_waiting_when_its_replica_set_turns_ready() {
        let mut owners = sets_of(vec![sized("rs-1", Some("web"), 3, 2)]);
        owners.pods(&reset(vec![pod("p4", Some("rs-1"), "Terminating")]));
        owners.replica_sets(&changed(vec![sized("rs-1", Some("web"), 3, 3)], &[]));
        assert_eq!(owners.standing("web"), Some(Standing::Waiting));
        assert_eq!(counted(&owners), (0, 0));
    }

    #[test]
    fn a_replaced_pod_that_goes_leaves_the_waiting_pods_of_its_workload_as_they_were() {
        let mut owners = sets_of(vec![sized("rs-1", Some("web"), 3, 3)]);
        owners.pods(&reset(vec![
            pod("p4", Some("rs-1"), "Evicted"),
            pod("p5", Some("rs-1"), "Terminating"),
        ]));
        assert_eq!(owners.standing("web"), Some(Standing::Waiting));
        owners.pods(&changed(Vec::new(), &["p4"]));
        assert_eq!(
            owners
                .tally("web")
                .map(|tally| (tally.failing, tally.waiting)),
            Some((0, 1))
        );
        assert_eq!(counted(&owners), (0, 0));
    }
}
