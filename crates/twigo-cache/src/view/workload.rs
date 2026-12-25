//! The workloads of a pods list (ARCHITECTURE 3.4): which workload each pod is of, and of a
//! list grouped by workload the row that stands for each, made of its pods.

use std::collections::HashMap;
use std::sync::Arc;

use twigo_ipc::{ObjectRef, PodCounts, RowHealth};
use twigo_kinds::{NODES, PODS, REPLICA_SETS};

use super::QueryView;
use super::health::{self, READY, STATUS};
use super::index::Tracked;
use super::layout::{Joins, NAME, RESTARTS};
use crate::meta::{Meta, Owner};
use crate::metrics::Sample;
use crate::owners::{Owners, controlling, speaker};
use crate::printed::Printed;
use crate::table::{Cell, Column, ColumnKind, Row};

const POD_TEMPLATE_HASH: &str = "pod-template-hash";

/// What a pod is part of, in its namespace.
#[derive(PartialEq, Eq)]
pub(super) struct Workload<'a> {
    kind: &'a str,
    group: &'a str,
    version: &'a str,
    name: &'a str,
}

impl<'a> Workload<'a> {
    /// The controller of the pod's ReplicaSet where `replica_sets` holds its row; else the
    /// Deployment that a ReplicaSet named by the pod's template hash is of; else the pod's own
    /// controller; else the pod. A static pod's mirror, which its Node controls, is the pod of
    /// its name without the node's.
    pub(super) fn of(meta: &'a Meta, replica_sets: &'a Owners) -> Self {
        let Some(controller) = controlling(meta) else {
            return Self::pod(&meta.name);
        };
        if controller.known() == Some(&NODES) {
            // The kubelet names a mirror pod `<name>-<node>`, the node's name in lower case.
            let node = format!("-{}", controller.name.to_lowercase());
            if let Some(name) = meta.name.strip_suffix(&node) {
                return Self::pod(name);
            }
        }
        if controller.known() == Some(&REPLICA_SETS) {
            if let Some(replica_set) = replica_sets.replica_set(&controller.uid) {
                return Self::owned(controlling(&replica_set.meta).unwrap_or(controller));
            }
            if let Some(name) = deployment(meta, controller) {
                let kind = &twigo_kinds::DEPLOYMENTS;
                return Self {
                    kind: kind.kind,
                    group: kind.group,
                    version: kind.version,
                    name,
                };
            }
        }
        Self::owned(controller)
    }

    fn pod(name: &'a str) -> Self {
        Self {
            kind: PODS.kind,
            group: PODS.group,
            version: PODS.version,
            name,
        }
    }

    fn owned(owner: &'a Owner) -> Self {
        let (group, version) = owner.group_version();
        Self {
            kind: owner.kind(),
            group,
            version,
            name: &owner.name,
        }
    }

    fn is_pod(&self) -> bool {
        self.group == PODS.group && self.kind == PODS.kind
    }

    /// `{Kind}.{group}/{namespace}/{name}`: the text of the Workload column.
    pub(super) fn id(&self, meta: &Meta) -> String {
        format!(
            "{}.{}/{}/{}",
            self.kind,
            self.group,
            meta.namespace.as_deref().unwrap_or_default(),
            self.name
        )
    }
}

/// The uid of the ReplicaSet that controls the pod.
pub(super) fn replica_set(meta: &Meta) -> Option<&str> {
    controlling(meta)
        .filter(|controller| controller.known() == Some(&REPLICA_SETS))
        .map(|controller| &*controller.uid)
}

impl QueryView {
    /// The workload of a pod, as the Workload column says it; none for a list of another kind.
    pub(super) fn workload_of(&self, row: &Row) -> Option<String> {
        self.spec
            .is_pods()
            .then(|| Workload::of(&row.meta, &self.replica_sets).id(&row.meta))
    }
}

/// The Deployment `<name>` of a ReplicaSet named `<name>-<hash>`, where the pod's
/// `pod-template-hash` label is that hash.
fn deployment<'a>(meta: &Meta, replica_set: &'a Owner) -> Option<&'a str> {
    let (name, hash) = replica_set.name.rsplit_once('-')?;
    meta.labels
        .iter()
        .any(|(key, value)| &**key == POD_TEMPLATE_HASH && &**value == hash)
        .then_some(name)
}

/// The health a pod counts with in its workload: finished once its ReplicaSet replaced it.
fn counted(pod: &Tracked, replica_sets: &Owners) -> Option<RowHealth> {
    let replaced = pod.health == Some(RowHealth::Failing)
        && controlling(&pod.row.meta)
            .is_some_and(|controller| replica_sets.complete(&controller.uid));
    if replaced {
        Some(RowHealth::Finished)
    } else {
        pod.health
    }
}

/// The row of a workload and what goes with it, of the pods the labels and the text keep.
pub(super) struct Summary {
    pub(super) row: Row,
    /// The pod that says why the workload fails or waits, and whether it fails.
    pub(super) speaker: Option<(Arc<Row>, bool)>,
    pub(super) sample: Option<Sample>,
    pub(super) health: Option<RowHealth>,
    pods: PodCounts,
    pub(super) object: Option<ObjectRef>,
}

impl Summary {
    /// What the workload's row is read with besides its cells, whose Workload says `id`.
    pub(super) fn joins<'a>(&'a self, id: &'a str) -> Joins<'a> {
        let live = self.pods.failing + self.pods.pending + self.pods.healthy;
        Joins {
            sample: self.sample.as_ref(),
            health: self.health,
            workload: Some(id),
            wanted: Some((self.pods.healthy.into(), live.into())),
            pods: Some(self.pods),
        }
    }

    pub(super) fn lined(&self) -> bool {
        matches!(self.health, Some(RowHealth::Failing | RowHealth::Pending))
    }

    /// The summary of the pods of one workload, at least one, under the server's columns.
    pub(super) fn of(pods: &[&Tracked], replica_sets: &Owners, columns: &[Column]) -> Self {
        let counted: Vec<Option<RowHealth>> =
            pods.iter().map(|pod| counted(pod, replica_sets)).collect();
        let health = counted
            .iter()
            .copied()
            .min_by_key(|&health| health::rank(health))
            .flatten();
        let mut count = PodCounts::default();
        for health in counted.iter().flatten() {
            *match health {
                RowHealth::Failing => &mut count.failing,
                RowHealth::Pending => &mut count.pending,
                RowHealth::Healthy => &mut count.healthy,
                RowHealth::Finished => &mut count.finished,
            } += 1;
        }
        let sample = pods.iter().filter_map(|pod| pod.sample.as_deref()).fold(
            None,
            |sum: Option<Sample>, sample| {
                let (cpu, memory) = sum.map_or((0, 0), |sum| (sum.cpu, sum.memory));
                Some(Sample {
                    sampled: None,
                    cpu: cpu.saturating_add(sample.cpu),
                    memory: memory.saturating_add(sample.memory),
                    containers: Box::default(),
                })
            },
        );
        let failing = health == Some(RowHealth::Failing);
        let ailing = pods.iter().zip(&counted).filter(|(_, counted)| {
            let wanted = if failing {
                RowHealth::Failing
            } else {
                RowHealth::Pending
            };
            **counted == Some(wanted)
        });
        let speaks = speaker(ailing.map(|(pod, _)| *pod), |pod| {
            let revision = failing.then(|| replica_sets.revision_of(&pod.row.meta));
            (revision.flatten(), &pod.row.meta)
        })
        .map(|pod| (Arc::clone(&pod.row), failing));
        let at = |name: &str| columns.iter().position(|column| &*column.name == name);
        let (name_at, ready_at, status_at, restarts_at) =
            (at(NAME), at(READY), at(STATUS), at(RESTARTS));
        let first = &pods[0].row;
        let workload = Workload::of(&first.meta, replica_sets);
        let alone = (pods.len() == 1).then_some(&first.meta);
        let restarts = restarts_at.map(|at| restarts(pods, at));
        let cells = columns
            .iter()
            .enumerate()
            .map(|(at, column)| {
                if Some(at) == name_at {
                    Cell::Text(workload.name.into())
                } else if Some(at) == ready_at {
                    let live = count.failing + count.pending + count.healthy;
                    Cell::Text(format!("{}/{live}", count.healthy).into())
                } else if Some(at) == status_at {
                    let worst = pods
                        .iter()
                        .zip(&counted)
                        .filter(|(_, counted)| **counted == health)
                        .map(|(pod, _)| *pod);
                    most_printed(worst, at)
                } else if Some(at) == restarts_at {
                    let (sum, last) = restarts.as_ref().expect("a Restarts column");
                    match last {
                        _ if column.kind == ColumnKind::Integer => {
                            Cell::Int(i64::try_from(*sum).unwrap_or(i64::MAX))
                        }
                        Some((age, _)) => Cell::Text(format!("{sum} ({age} ago)").into()),
                        None => Cell::Text(sum.to_string().into()),
                    }
                } else if column.kind == ColumnKind::Age {
                    Cell::Age
                } else {
                    shared(pods, at)
                }
            })
            .collect();
        let row = Row {
            meta: Meta {
                name: workload.name.into(),
                namespace: first.meta.namespace.clone(),
                uid: None,
                resource_version: "".into(),
                labels: Box::default(),
                owners: Box::default(),
                created: pods.iter().filter_map(|pod| pod.row.meta.created).max(),
                received: restarts
                    .and_then(|(_, last)| last)
                    .map_or(0, |(_, received)| received),
                generated: alone
                    .filter(|meta| *meta.name == *workload.name)
                    .and_then(|meta| meta.generated),
            },
            cells,
        };
        let object = |group: &str, version: &str, kind: &str, name: &str| ObjectRef {
            group: group.to_owned(),
            version: version.to_owned(),
            kind: kind.to_owned(),
            namespace: first.meta.namespace.as_deref().map(str::to_owned),
            name: name.to_owned(),
        };
        let object = if workload.is_pod() {
            alone.map(|meta| object(PODS.group, PODS.version, PODS.kind, &meta.name))
        } else {
            Some(object(
                workload.group,
                workload.version,
                workload.kind,
                workload.name,
            ))
        };
        Self {
            row,
            speaker: speaks,
            sample,
            health,
            pods: count,
            object,
        }
    }
}

/// The oldest pod first, by name among equals.
fn age(pod: &Tracked) -> (i64, &str) {
    let meta = &pod.row.meta;
    (meta.created.unwrap_or(i64::MAX), &meta.name)
}

/// The text most of `pods` print in the cell `at`, that of the oldest pod among equals.
fn most_printed<'a>(pods: impl Iterator<Item = &'a Tracked>, at: usize) -> Cell {
    let mut printed: HashMap<&str, (usize, (i64, &str))> = HashMap::new();
    for pod in pods {
        if let Some(Cell::Text(text)) = pod.row.cells.get(at) {
            let (count, oldest) = printed.entry(text).or_insert((0, age(pod)));
            *count += 1;
            *oldest = (*oldest).min(age(pod));
        }
    }
    printed
        .into_iter()
        .min_by(|(_, (a, a_oldest)), (_, (b, b_oldest))| {
            b.cmp(a).then_with(|| a_oldest.cmp(b_oldest))
        })
        .map_or(Cell::Null, |(text, _)| Cell::Text(text.into()))
}

/// The restarts of `pods` in all, and the age printed for the latest last restart among them with
/// when the server printed it.
fn restarts<'a>(pods: &[&'a Tracked], at: usize) -> (u64, Option<(&'a str, i64)>) {
    let mut sum: u64 = 0;
    let mut latest: Option<(f64, &str, i64)> = None;
    for pod in pods {
        let text = match pod.row.cells.get(at) {
            Some(Cell::Text(text)) => &**text,
            Some(Cell::Int(count)) => {
                sum = sum.saturating_add(u64::try_from(*count).unwrap_or_default());
                continue;
            }
            _ => continue,
        };
        let count = text.split(' ').next().unwrap_or_default();
        sum = sum.saturating_add(count.parse().unwrap_or_default());
        let Some(printed) = Printed::parse(text).filter(|printed| printed.count.is_some()) else {
            continue;
        };
        let received = pod.row.meta.received;
        let moment = received as f64 - printed.ago * 1000.0;
        let age = text
            .strip_suffix(" ago)")
            .and_then(|text| text.split_once(" ("))
            .map(|(_, age)| age);
        if let Some(age) = age
            && latest.is_none_or(|(held, ..)| moment > held)
        {
            latest = Some((moment, age, received));
        }
    }
    (sum, latest.map(|(_, age, received)| (age, received)))
}

/// The value the cell `at` has in every one of `pods`, else none.
fn shared(pods: &[&Tracked], at: usize) -> Cell {
    let cell = |pod: &&Tracked| pod.row.cells.get(at).cloned().unwrap_or(Cell::Null);
    let first = cell(&pods[0]);
    if pods.iter().skip(1).all(|pod| cell(pod) == first) {
        first
    } else {
        Cell::Null
    }
}
