//! The causes of attention, folded from the pod-owner index (ARCHITECTURE 3.4) and the
//! Deployments that are short of ready, and phrased as the describers phrase findings.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use jiff::Timestamp;
use twigo_cache::hub::Delta;
use twigo_cache::meta::Owner;
use twigo_cache::owners::{Failing, Owners, controller};
use twigo_cache::store::RowKey;
use twigo_cache::table::{self, Cell, Row};
use twigo_describe::{failing_pods, running_pods};
use twigo_ipc::{Cause, Finding, ObjectRef, Span, Tone};
use twigo_kinds::pod::failure;
use twigo_kinds::{DEPLOYMENTS, Kind, PODS, by_kind, split_api_version};

use super::READY;
use super::lines::Chosen;
use crate::actions::counted;

pub(super) const MOST: usize = 20;

const NAMED: usize = 3;

/// What the causes are.
#[derive(Default)]
pub(super) struct Folded {
    pub total: u32,
    pub causes: Vec<Cause>,
    pub replaced: u32,
    /// The pod of each cause whose container's line is read, if it has one.
    pub chosen: Vec<Option<Chosen>>,
    /// The earliest creation of the failing pods of each failing cause, by the uid of its workload.
    pub started: HashMap<Box<str>, Timestamp>,
}

/// A Deployment whose Ready says that fewer of its pods are ready than it wants.
pub(super) struct Short {
    row: Arc<Row>,
    ready: u64,
    wanted: u64,
}

impl Short {
    /// The Deployment of `row`, if it is short, by the column its Ready is in.
    pub(super) fn of(row: &Arc<Row>, ready_at: Option<usize>) -> Option<Self> {
        let (ready, wanted) = ratio(row, ready_at)?;
        (ready != wanted).then(|| Self {
            row: Arc::clone(row),
            ready,
            wanted,
        })
    }

    pub(super) fn same(&self, other: &Self) -> bool {
        (self.ready, self.wanted) == (other.ready, other.wanted)
    }
}

/// What a Ready cell says, `3/5`, by the column it is in.
fn ratio(row: &Row, ready_at: Option<usize>) -> Option<(u64, u64)> {
    let Cell::Text(text) = row.cells.get(ready_at?)? else {
        return None;
    };
    table::ratio(text)
}

struct Workload<'a> {
    uid: &'a str,
    name: &'a str,
    /// The owner reference that names it, none for a pod that is its own cause.
    owner: Option<&'a Owner>,
}

impl<'a> Workload<'a> {
    /// What `failing` is a cause of: the workload that the pod-owner index counts it under, but
    /// for its own controller of a kind Twigo does not know to make pods, where the pod is its own
    /// cause.
    fn of(failing: &Failing<'a>) -> Option<Self> {
        let pod = &failing.pod.meta;
        let named = |owner: &&Owner| {
            controller(pod) != Some(&*owner.uid)
                || kind_of(owner).is_some_and(|kind| kind.makes.contains(&PODS))
        };
        Some(match failing.workload.filter(named) {
            Some(owner) => Self {
                uid: &owner.uid,
                name: &owner.name,
                owner: Some(owner),
            },
            None => Self {
                uid: pod.uid.as_deref()?,
                name: &pod.name,
                owner: None,
            },
        })
    }

    fn is_deployment(&self) -> bool {
        self.owner.and_then(kind_of) == Some(&DEPLOYMENTS)
    }

    fn reference(&self, namespace: Option<&str>) -> ObjectRef {
        let Some(owner) = self.owner else {
            return reference(PODS, namespace, self.name);
        };
        let (group, version) = split_api_version(&owner.api_version);
        ObjectRef {
            group: group.to_owned(),
            version: version.to_owned(),
            kind: owner.kind.to_string(),
            namespace: namespace.map(str::to_owned),
            name: owner.name.to_string(),
        }
    }
}

fn kind_of(owner: &Owner) -> Option<&'static Kind> {
    by_kind(split_api_version(&owner.api_version).0, &owner.kind)
}

struct Group<'a> {
    workload: Workload<'a>,
    pods: Vec<Failing<'a>>,
}

/// The causes of `owners`' failing pods, where the pods are read, then the Deployments of `short`
/// that none of the causes is, the first [`MOST`] of them phrased. `pods` lists every pod, which
/// `running` reads only when the ReplicaSets of the Deployments among the causes change.
pub(super) fn fold(
    owners: &Owners,
    reading_pods: bool,
    short: &HashMap<Box<str>, Short>,
    running: &mut RunningPods,
    pods: impl FnOnce() -> Vec<Arc<Row>>,
) -> Folded {
    let mut groups: HashMap<&str, Group<'_>> = HashMap::new();
    if reading_pods {
        for failing in owners.failing() {
            if let Some(workload) = Workload::of(&failing) {
                groups
                    .entry(workload.uid)
                    .or_insert_with(|| Group {
                        workload,
                        pods: Vec::new(),
                    })
                    .pods
                    .push(failing);
            }
        }
    }
    let mut shorts: Vec<&Short> = short
        .iter()
        .filter(|(uid, _)| !groups.contains_key(&***uid))
        .map(|(_, short)| short)
        .collect();
    shorts.sort_by(|a, b| {
        (&a.row.meta.namespace, &a.row.meta.name).cmp(&(&b.row.meta.namespace, &b.row.meta.name))
    });
    let mut groups: Vec<Group<'_>> = groups.into_values().collect();
    groups.sort_by(|a, b| {
        b.pods
            .len()
            .cmp(&a.pods.len())
            .then_with(|| a.workload.name.cmp(b.workload.name))
            .then_with(|| a.workload.uid.cmp(b.workload.uid))
    });
    let total = u32::try_from(groups.len() + shorts.len()).unwrap_or(u32::MAX);
    groups.truncate(MOST);
    let started = groups
        .iter()
        .filter_map(|group| Some((Box::from(group.workload.uid), earliest(&group.pods)?)))
        .collect();
    let watched = groups
        .iter()
        .filter(|group| group.workload.is_deployment())
        .flat_map(|group| owners.replica_sets_of(group.workload.uid))
        .filter_map(|replica_set| replica_set.meta.uid.clone())
        .collect();
    running.watch(watched, owners, pods);
    let (mut causes, mut chosen): (Vec<Cause>, Vec<Option<Chosen>>) = groups
        .into_iter()
        .map(|group| failing_cause(owners, group, running))
        .unzip();
    for short in shorts.into_iter().take(MOST.saturating_sub(causes.len())) {
        causes.push(short_cause(short));
        chosen.push(None);
    }
    let replaced = if reading_pods {
        u32::try_from(owners.replaced()).unwrap_or(u32::MAX)
    } else {
        0
    };
    Folded {
        total,
        causes,
        replaced,
        chosen,
        started,
    }
}

/// The pods that run of the ReplicaSets of the Deployments among the causes, which say which
/// revisions still run: counted by ReplicaSet as the pods' changes come, and anew from every pod
/// only when those ReplicaSets change.
#[derive(Default)]
pub(super) struct RunningPods {
    /// Where the pods' Table keeps their Ready.
    ready_at: Option<usize>,
    watched: HashSet<Box<str>>,
    /// The ReplicaSet of each pod that runs, by the pod's uid.
    pods: HashMap<Box<str>, Box<str>>,
    /// How many pods run, by the uid of their ReplicaSet.
    counts: HashMap<Box<str>, u32>,
}

impl RunningPods {
    /// Takes in what changed in the pods, once `owners` has; whether what it counts changed.
    pub(super) fn take(&mut self, delta: &Delta<Row>, owners: &Owners) -> bool {
        match delta {
            Delta::Reset { rows, columns } => {
                if let Some(columns) = columns {
                    self.ready_at = columns.iter().position(|column| &*column.name == READY);
                }
                self.count(rows, owners);
                !self.watched.is_empty()
            }
            Delta::Changed { upserted, removed } => {
                if self.watched.is_empty() {
                    return false;
                }
                let mut moved = false;
                for key in removed {
                    if let RowKey::Uid(uid) = key {
                        moved |= self.forget(uid);
                    }
                }
                for row in upserted {
                    let Some(uid) = &row.meta.uid else { continue };
                    let now = self.runs(row, owners);
                    if self.pods.get(uid).map(|held| &**held) != now {
                        self.forget(uid);
                        if let Some(replica_set) = now {
                            self.add(uid, replica_set);
                        }
                        moved = true;
                    }
                }
                moved
            }
        }
    }

    /// Watches the ReplicaSets `watched`, and counts their pods that run anew from every pod
    /// `pods` lists where they are not those it watched.
    fn watch(
        &mut self,
        watched: HashSet<Box<str>>,
        owners: &Owners,
        pods: impl FnOnce() -> Vec<Arc<Row>>,
    ) {
        if watched == self.watched {
            return;
        }
        self.watched = watched;
        let pods = if self.watched.is_empty() {
            Vec::new()
        } else {
            pods()
        };
        self.count(&pods, owners);
    }

    fn of(&self, replica_set: &str) -> u32 {
        self.counts.get(replica_set).copied().unwrap_or_default()
    }

    fn count(&mut self, pods: &[Arc<Row>], owners: &Owners) {
        self.pods.clear();
        self.counts.clear();
        if self.watched.is_empty() {
            return;
        }
        for pod in pods {
            if let Some(uid) = &pod.meta.uid
                && let Some(replica_set) = self.runs(pod, owners)
            {
                self.add(uid, replica_set);
            }
        }
    }

    /// The ReplicaSet of `pod` where it is one of those watched and the pod runs: its Ready cell
    /// says that all its containers are ready, as a ReplicaSet's `readyReplicas` counts them but
    /// for a pod whose readiness gate is not `True`, and it neither fails nor waits.
    fn runs<'a>(&self, pod: &'a Row, owners: &Owners) -> Option<&'a str> {
        let uid = pod.meta.uid.as_deref()?;
        controller(&pod.meta).filter(|replica_set| {
            self.watched.contains(*replica_set)
                && !owners.is_unwell(uid)
                && ratio(pod, self.ready_at)
                    .is_some_and(|(ready, total)| ready == total && total > 0)
        })
    }

    fn add(&mut self, uid: &str, replica_set: &str) {
        self.pods.insert(uid.into(), replica_set.into());
        *self.counts.entry(replica_set.into()).or_default() += 1;
    }

    fn forget(&mut self, uid: &str) -> bool {
        let Some(replica_set) = self.pods.remove(uid) else {
            return false;
        };
        if let Some(count) = self.counts.get_mut(&replica_set) {
            *count -= 1;
            if *count == 0 {
                self.counts.remove(&replica_set);
            }
        }
        true
    }
}

pub(super) fn reference(kind: Kind, namespace: Option<&str>, name: &str) -> ObjectRef {
    ObjectRef {
        group: kind.group.to_owned(),
        version: kind.version.to_owned(),
        kind: kind.kind.to_owned(),
        namespace: namespace.map(str::to_owned),
        name: name.to_owned(),
    }
}

fn span(text: String) -> Span {
    Span::Text { text }
}

/// What a workload cannot do while its pods print this Status, as a verb phrase; a pod that has
/// no workload is the one that fails.
fn cannot(status: &str, pod: bool) -> &'static str {
    match failure(status) {
        Some(failure) => failure.home,
        None if pod => "fails",
        None => "has failing pods",
    }
}

/// The Status most of the pods print, and how many do, the oldest pod's of equals.
fn printed<'a>(pods: &[Failing<'a>]) -> (&'a str, u32) {
    let mut counted: Vec<(&str, u32)> = Vec::new();
    for pod in pods {
        match counted.iter_mut().find(|(status, _)| *status == pod.status) {
            Some((_, count)) => *count += 1,
            None => counted.push((pod.status, 1)),
        }
    }
    counted
        .into_iter()
        .reduce(|most, next| if next.1 > most.1 { next } else { most })
        .unwrap_or_default()
}

fn failing_cause(
    owners: &Owners,
    group: Group<'_>,
    running: &RunningPods,
) -> (Cause, Option<Chosen>) {
    let Group { workload, mut pods } = group;
    pods.sort_by(|a, b| {
        (a.pod.meta.created, &a.pod.meta.name).cmp(&(b.pod.meta.created, &b.pod.meta.name))
    });
    let namespace = pods
        .first()
        .and_then(|pod| pod.pod.meta.namespace.as_deref());
    let failing = u32::try_from(pods.len()).unwrap_or(u32::MAX);
    let (status, count) = printed(&pods);
    let mut sentence = failing_pods(&counted(pods.len(), "pod"), failing, Some((status, count)));
    let mut title = format!(
        "{} {}",
        workload.name,
        cannot(status, workload.owner.is_none())
    );
    let revision_of = |pod: &Failing<'_>| {
        controller(&pod.pod.meta)
            .and_then(|uid| owners.replica_set(uid))
            .and_then(|replica_set| owners.revision(replica_set))
    };
    let failed = pods
        .iter()
        .filter_map(revision_of)
        .max()
        .filter(|_| workload.is_deployment());
    if let Some(failed) = failed {
        title = format!("{title} on revision {failed}");
        sentence = format!(
            "{sentence}; {}",
            still_running(owners, workload.uid, failed, running)
        );
    }
    let chosen = pods
        .iter()
        .find(|pod| failed.is_none() || revision_of(pod) == failed)
        .and_then(Chosen::of);
    let mut detail = vec![span(format!("{sentence}."))];
    if let Some(since) = earliest(&pods) {
        detail = vec![
            span(format!("{sentence}. Oldest failing pod created ")),
            Span::Ago {
                at: since.to_string(),
            },
            span(".".to_owned()),
        ];
    }
    let cause = Cause {
        workload: workload.reference(namespace),
        finding: Finding {
            tone: Tone::Danger,
            title,
            detail,
            message: None,
            logs: None,
        },
        failing,
        pods: if workload.owner.is_none() {
            Vec::new()
        } else {
            pods.iter()
                .take(NAMED)
                .map(|pod| reference(PODS, namespace, &pod.pod.meta.name))
                .collect()
        },
    };
    (cause, chosen)
}

fn earliest(pods: &[Failing<'_>]) -> Option<Timestamp> {
    pods.iter()
        .filter_map(|pod| pod.pod.meta.created)
        .min()
        .and_then(|created| Timestamp::from_millisecond(created).ok())
}

/// How many pods of the Deployment `uid` run, those of the `failed` revision included, worded by
/// the revisions they run.
fn still_running(owners: &Owners, uid: &str, failed: u64, running: &RunningPods) -> String {
    let mut own = 0;
    let mut others = Vec::new();
    for replica_set in owners.replica_sets_of(uid) {
        let runs = replica_set
            .meta
            .uid
            .as_deref()
            .map_or(0, |uid| u64::from(running.of(uid)));
        match owners.revision(replica_set) {
            Some(revision) if revision == failed => own += runs,
            revision => others.push((revision, runs)),
        }
    }
    running_pods(Some(failed), own, &others, None)
}

fn short_cause(short: &Short) -> Cause {
    let Short { row, ready, wanted } = short;
    Cause {
        workload: reference(DEPLOYMENTS, row.meta.namespace.as_deref(), &row.meta.name),
        finding: Finding {
            tone: Tone::Warning,
            title: format!("{} is short of ready", row.meta.name),
            detail: vec![span(format!(
                "{ready} of {wanted} {} ready.",
                if *wanted == 1 { "pod is" } else { "pods are" }
            ))],
            message: None,
            logs: None,
        },
        failing: 0,
        pods: Vec::new(),
    }
}
