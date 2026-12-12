//! The pod-owner index (ARCHITECTURE 3.4): which workloads have pods that fail or wait, from the
//! pods' Table rows and the ReplicaSets' Metadata rows of one scope.
//!
//! It keeps only the pods whose Status [`status_tone`] calls Danger or Warning, each with its
//! controller, and the controller of each ReplicaSet, so what it holds follows the pods that are
//! wrong and the ReplicaSets there are, not the pods there are. A workload is the controller of its
//! pods; a ReplicaSet's pods are also its controller's, a Deployment's.

use std::collections::{HashMap, HashSet};

use twigo_ipc::Tone;
use twigo_kinds::pod::status_tone;

use crate::hub::Delta;
use crate::meta::Meta;
use crate::store::RowKey;
use crate::table::{Cell, Row};

/// The column of a pods Table that holds what printPod prints as a pod's Status.
const STATUS: &str = "Status";

/// What a workload's pods say, the worse of them first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// A pod fails: its Status is none that a pod prints while it runs, after it completed or
    /// while it waits.
    Failing,
    /// A pod waits, as one that is being made, scheduled or stopped does.
    Waiting,
}

/// The pods of one workload that fail or wait, and the Status words they print.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    pub failing: u32,
    pub waiting: u32,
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

    fn add(&mut self, status: &str, tone: Tone) {
        match tone {
            Tone::Danger => self.failing += 1,
            _ => self.waiting += 1,
        }
        match self
            .statuses
            .iter_mut()
            .find(|(known, _)| &**known == status)
        {
            Some((_, count)) => *count += 1,
            None => self.statuses.push((status.into(), 1)),
        }
    }

    fn remove(&mut self, status: &str, tone: Tone) {
        match tone {
            Tone::Danger => self.failing -= 1,
            _ => self.waiting -= 1,
        }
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

/// The uids of the workloads whose [`Tally`] changed.
pub type Changed = HashSet<Box<str>>;

/// A pod that fails or waits.
struct Unwell {
    controller: Box<str>,
    status: Box<str>,
    tone: Tone,
}

#[derive(Default)]
pub struct Owners {
    /// Where the pods' Status is among their cells.
    status_at: Option<usize>,
    /// By pod uid.
    pods: HashMap<Box<str>, Unwell>,
    /// A ReplicaSet's uid to the uid of its controller.
    replica_sets: HashMap<Box<str>, Box<str>>,
    /// By the uid of the workloads that have pods which fail or wait: the controllers of those
    /// pods, and the controllers of those controllers where they are ReplicaSets.
    tallies: HashMap<Box<str>, Tally>,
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

    /// Takes in what changed in the pods' Table rows, and says which workloads' tallies changed.
    /// A pod with no controller or no uid belongs to no workload.
    pub fn pods(&mut self, delta: &Delta<Row>) -> Changed {
        let mut changed = Changed::new();
        match delta {
            Delta::Reset { rows, columns } => {
                if let Some(columns) = columns {
                    self.status_at = columns.iter().position(|column| &*column.name == STATUS);
                }
                self.pods.clear();
                changed.extend(self.tallies.drain().map(|(uid, _)| uid));
                for row in rows {
                    self.upsert(row, &mut changed);
                }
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

    /// Takes in what changed in the ReplicaSets' Metadata rows, which says whose pods are a
    /// Deployment's.
    pub fn replica_sets(&mut self, delta: &Delta<Row>) -> Changed {
        let mut changed = Changed::new();
        match delta {
            Delta::Reset { rows, .. } => {
                self.replica_sets = rows
                    .iter()
                    .filter_map(|row| Some((row.meta.uid.clone()?, controller(&row.meta)?.into())))
                    .collect();
                changed.extend(self.tallies.drain().map(|(uid, _)| uid));
                for unwell in self.pods.values() {
                    attach(&mut self.tallies, &self.replica_sets, unwell, &mut changed);
                }
            }
            Delta::Changed { upserted, removed } => {
                for key in removed {
                    if let RowKey::Uid(uid) = key {
                        self.set_controller(uid, None, &mut changed);
                    }
                }
                for row in upserted {
                    if let Some(uid) = &row.meta.uid {
                        self.set_controller(
                            uid,
                            controller(&row.meta).map(Box::from),
                            &mut changed,
                        );
                    }
                }
            }
        }
        changed
    }

    fn upsert(&mut self, row: &Row, changed: &mut Changed) {
        let Some(uid) = &row.meta.uid else {
            return;
        };
        let now = self
            .status_at
            .and_then(|at| match row.cells.get(at)? {
                Cell::Text(status) => Some(status),
                _ => None,
            })
            .zip(controller(&row.meta))
            .map(|(status, controller)| (status, status_tone(status), controller))
            .filter(|(_, tone, _)| matches!(tone, Tone::Danger | Tone::Warning));
        let held = self.pods.get(uid);
        let same = match (held, &now) {
            (Some(held), Some((status, tone, controller))) => {
                *held.status == ***status && held.tone == *tone && *held.controller == **controller
            }
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.forget(uid, changed);
        if let Some((status, tone, controller)) = now {
            let unwell = Unwell {
                controller: (*controller).into(),
                status: status.clone(),
                tone,
            };
            attach(&mut self.tallies, &self.replica_sets, &unwell, changed);
            self.pods.insert(uid.clone(), unwell);
        }
    }

    fn forget(&mut self, uid: &str, changed: &mut Changed) {
        if let Some(unwell) = self.pods.remove(uid) {
            detach(&mut self.tallies, &self.replica_sets, &unwell, changed);
        }
    }

    /// A ReplicaSet's controller came, changed or went: the pods it has that fail or wait move
    /// from the tally of the old controller to that of the new.
    fn set_controller(&mut self, replica_set: &str, now: Option<Box<str>>, changed: &mut Changed) {
        let held = self.replica_sets.get(replica_set);
        if held == now.as_ref() {
            return;
        }
        if self.tallies.contains_key(replica_set) {
            for unwell in self
                .pods
                .values()
                .filter(|unwell| &*unwell.controller == replica_set)
            {
                if let Some(old) = held {
                    remove_from(&mut self.tallies, old, unwell, changed);
                }
                if let Some(new) = &now {
                    add_to(&mut self.tallies, new, unwell, changed);
                }
            }
        }
        match now {
            Some(controller) => {
                self.replica_sets.insert(replica_set.into(), controller);
            }
            None => {
                self.replica_sets.remove(replica_set);
            }
        }
    }
}

fn controller(meta: &Meta) -> Option<&str> {
    meta.owners
        .iter()
        .find(|owner| owner.controller)
        .map(|owner| &*owner.uid)
}

fn attach(
    tallies: &mut HashMap<Box<str>, Tally>,
    replica_sets: &HashMap<Box<str>, Box<str>>,
    unwell: &Unwell,
    changed: &mut Changed,
) {
    add_to(tallies, &unwell.controller, unwell, changed);
    if let Some(owner) = replica_sets.get(&unwell.controller) {
        add_to(tallies, owner, unwell, changed);
    }
}

fn detach(
    tallies: &mut HashMap<Box<str>, Tally>,
    replica_sets: &HashMap<Box<str>, Box<str>>,
    unwell: &Unwell,
    changed: &mut Changed,
) {
    remove_from(tallies, &unwell.controller, unwell, changed);
    if let Some(owner) = replica_sets.get(&unwell.controller) {
        remove_from(tallies, owner, unwell, changed);
    }
}

fn add_to(
    tallies: &mut HashMap<Box<str>, Tally>,
    workload: &str,
    unwell: &Unwell,
    changed: &mut Changed,
) {
    tallies
        .entry(workload.into())
        .or_default()
        .add(&unwell.status, unwell.tone);
    changed.insert(workload.into());
}

fn remove_from(
    tallies: &mut HashMap<Box<str>, Tally>,
    workload: &str,
    unwell: &Unwell,
    changed: &mut Changed,
) {
    if let Some(tally) = tallies.get_mut(workload) {
        tally.remove(&unwell.status, unwell.tone);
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
    use crate::meta::Owner;
    use crate::table::{Column, ColumnKind};

    fn columns() -> Arc<[Column]> {
        ["Name", "Ready", "Status"]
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
                        Box::new([Owner {
                            kind: "ReplicaSet".into(),
                            name: owner.into(),
                            uid: owner.into(),
                            controller: true,
                        }]) as Box<[Owner]>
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
        row(
            uid,
            owner,
            vec![
                Cell::Text(uid.into()),
                Cell::Text("0/1".into()),
                Cell::Text(status.into()),
            ],
        )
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
    fn a_pod_with_no_controller_belongs_to_no_workload() {
        let mut owners = owners(vec![]);
        let said = owners.pods(&reset(vec![pod("bare", None, "CrashLoopBackOff")]));
        assert!(said.is_empty());
        assert!(owners.tallies.is_empty() && owners.pods.is_empty());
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
        let said = owners.replica_sets(&changed(Vec::new(), &["rs-4"]));
        assert_eq!(names(&said), ["web"]);
        assert_eq!(owners.standing("web"), None);
        assert_eq!(owners.standing("rs-4"), Some(Standing::Failing));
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
}
