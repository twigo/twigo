//! The causes of attention, folded from the pod-owner index (ARCHITECTURE 3.4) and the
//! Deployments that are short of ready, and phrased as the describers phrase findings.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use jiff::Timestamp;
use twigo_cache::owners::{Failing, Owners, controller, revision};
use twigo_cache::table::{Cell, Row};
use twigo_ipc::{Cause, Finding, ObjectRef, Span, Tone};
use twigo_kinds::pod::failure;
use twigo_kinds::{DAEMON_SETS, DEPLOYMENTS, JOBS, Kind, PODS, REPLICA_SETS, STATEFUL_SETS};

use super::lines::Chosen;

pub(super) const MOST: usize = 20;

const NAMED: usize = 3;

/// What the causes are, and which ReplicaSets' pods they were read from.
#[derive(Default)]
pub(super) struct Folded {
    pub total: u32,
    pub causes: Vec<Cause>,
    pub replaced: u32,
    /// The pod of each cause whose container's line is read, if it has one.
    pub chosen: Vec<Option<Chosen>>,
    /// The ReplicaSets of the Deployments among the causes: a change of their pods that run
    /// changes what a cause says of the revisions that still run.
    pub watched: HashSet<Box<str>>,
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
    let (ready, total) = text.split_once('/')?;
    Some((ready.parse().ok()?, total.parse().ok()?))
}

struct Workload<'a> {
    kind: Kind,
    name: &'a str,
    uid: &'a str,
}

struct Group<'a> {
    workload: Workload<'a>,
    pods: Vec<Failing<'a>>,
}

/// The causes of `owners`' failing pods, where the pods are read, then the Deployments of `short`
/// that none of the causes is, the first [`MOST`] of them phrased. `pods` lists every pod, which a
/// Deployment's cause reads only to say which revisions still run, by the column its Ready is in.
pub(super) fn fold(
    owners: &Owners,
    reading_pods: bool,
    short: &HashMap<Box<str>, Short>,
    ready_at: Option<usize>,
    pods: impl FnOnce() -> Vec<Arc<Row>>,
) -> Folded {
    let mut groups: HashMap<&str, Group<'_>> = HashMap::new();
    if reading_pods {
        for failing in owners.failing() {
            if let Some(workload) = workload_of(owners, failing.pod) {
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
    let (running, watched) = runs(owners, &groups, ready_at, pods);
    let (mut causes, mut chosen): (Vec<Cause>, Vec<Option<Chosen>>) = groups
        .into_iter()
        .map(|group| failing_cause(owners, group, &running))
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
        watched,
        started,
    }
}

fn workload_of<'a>(owners: &'a Owners, pod: &'a Row) -> Option<Workload<'a>> {
    let itself = || {
        Some(Workload {
            kind: PODS,
            name: &pod.meta.name,
            uid: pod.meta.uid.as_deref()?,
        })
    };
    let Some(owner) = pod.meta.owners.iter().find(|owner| owner.controller) else {
        return itself();
    };
    let owned = |kind| {
        Some(Workload {
            kind,
            name: &owner.name,
            uid: &owner.uid,
        })
    };
    match &*owner.kind {
        "ReplicaSet" => {
            let deployment = owners
                .replica_set(&owner.uid)
                .and_then(|replica_set| replica_set.meta.owners.iter().find(|o| o.controller))
                .filter(|deployment| &*deployment.kind == DEPLOYMENTS.kind);
            match deployment {
                Some(deployment) => Some(Workload {
                    kind: DEPLOYMENTS,
                    name: &deployment.name,
                    uid: &deployment.uid,
                }),
                None => owned(REPLICA_SETS),
            }
        }
        "StatefulSet" => owned(STATEFUL_SETS),
        "DaemonSet" => owned(DAEMON_SETS),
        "Job" => owned(JOBS),
        _ => itself(),
    }
}

/// How many pods run of each ReplicaSet of the Deployments among `groups`, those whose Ready cell
/// says that all their containers are ready, as a ReplicaSet's `readyReplicas` counts them but for
/// a pod whose readiness gate is not `True`, and that neither fail nor wait; and those ReplicaSets.
fn runs(
    owners: &Owners,
    groups: &[Group<'_>],
    ready_at: Option<usize>,
    pods: impl FnOnce() -> Vec<Arc<Row>>,
) -> (HashMap<Box<str>, u32>, HashSet<Box<str>>) {
    let watched: HashSet<Box<str>> = groups
        .iter()
        .filter(|group| group.workload.kind == DEPLOYMENTS)
        .flat_map(|group| owners.replica_sets_of(group.workload.uid))
        .filter_map(|replica_set| replica_set.meta.uid.clone())
        .collect();
    let mut running = HashMap::new();
    if watched.is_empty() {
        return (running, watched);
    }
    for pod in pods() {
        let Some(uid) = &pod.meta.uid else { continue };
        if let Some(owner) = controller(&pod.meta).filter(|owner| watched.contains(*owner))
            && !owners.is_unwell(uid)
            && ratio(&pod, ready_at).is_some_and(|(ready, total)| ready == total && total > 0)
        {
            *running.entry(Box::from(owner)).or_default() += 1;
        }
    }
    (running, watched)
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

fn pods_of(count: u32) -> String {
    match count {
        1 => "1 pod".to_owned(),
        count => format!("{count} pods"),
    }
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
    running: &HashMap<Box<str>, u32>,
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
    let mut sentence = match (count == failing, failing) {
        (true, 1) => format!("1 pod prints {status}"),
        (true, _) => format!("{} print {status}", pods_of(failing)),
        (false, _) => format!("{} fail, most print {status}", pods_of(failing)),
    };
    let mut title = format!(
        "{} {}",
        workload.name,
        cannot(status, workload.kind == PODS)
    );
    let revision_of = |pod: &Failing<'_>| {
        controller(&pod.pod.meta)
            .and_then(|uid| owners.replica_set(uid))
            .and_then(revision)
    };
    let failed = pods
        .iter()
        .filter_map(revision_of)
        .max()
        .filter(|_| workload.kind == DEPLOYMENTS);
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
        workload: reference(workload.kind, namespace, workload.name),
        finding: Finding {
            tone: Tone::Danger,
            title,
            detail,
            message: None,
            logs: None,
        },
        failing,
        pods: if workload.kind == PODS {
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
fn still_running(
    owners: &Owners,
    uid: &str,
    failed: u64,
    running: &HashMap<Box<str>, u32>,
) -> String {
    let counted = |replica_set: &Row| {
        replica_set
            .meta
            .uid
            .as_deref()
            .and_then(|uid| running.get(uid))
            .copied()
            .unwrap_or_default()
    };
    let own: u32 = owners
        .replica_sets_of(uid)
        .filter(|replica_set| revision(replica_set) == Some(failed))
        .map(counted)
        .sum();
    let mut others: Vec<(Option<u64>, u32)> = owners
        .replica_sets_of(uid)
        .filter(|replica_set| revision(replica_set) != Some(failed))
        .map(|replica_set| (revision(replica_set), counted(replica_set)))
        .filter(|(_, count)| *count > 0)
        .collect();
    others.sort_unstable();
    let total = own + others.iter().map(|(_, count)| count).sum::<u32>();
    let run = if total == 1 { "runs" } else { "run" };
    let earlier = |other: Option<u64>| other.is_some_and(|other| other < failed);
    match others.as_slice() {
        _ if total == 0 => "no pod runs".to_owned(),
        _ if own > 0 => format!("{} {run}", pods_of(total)),
        [(Some(other), _)] if earlier(Some(*other)) => {
            format!("{} still {run} revision {other}", pods_of(total))
        }
        [(Some(other), _)] => format!("{} {run} revision {other}", pods_of(total)),
        _ if others.iter().all(|(other, _)| earlier(*other)) => {
            format!("{} still {run} an earlier revision", pods_of(total))
        }
        _ => format!("{} {run} other revisions", pods_of(total)),
    }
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
