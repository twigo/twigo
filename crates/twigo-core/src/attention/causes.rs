//! The causes of attention, folded from the pod-owner index (ARCHITECTURE 3.4) and the
//! Deployments that are short of ready, and phrased as the describers phrase findings.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use jiff::Timestamp;
use twigo_cache::meta::Owner;
use twigo_cache::owners::{Failing, Owners, controller, revision};
use twigo_cache::table::{self, Cell, Row};
use twigo_describe::{failing_pods, running_pods};
use twigo_ipc::{Cause, Finding, ObjectRef, Span, Tone};
use twigo_kinds::pod::failure;
use twigo_kinds::{DEPLOYMENTS, Kind, PODS, by_kind, split_api_version};

use super::lines::Chosen;
use crate::actions::counted;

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
        .filter(|group| group.workload.is_deployment())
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
    let mut sentence = failing_pods(&counted(pods.len(), "pod"), failing, Some((status, count)));
    let mut title = format!(
        "{} {}",
        workload.name,
        cannot(status, workload.owner.is_none())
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
fn still_running(
    owners: &Owners,
    uid: &str,
    failed: u64,
    running: &HashMap<Box<str>, u32>,
) -> String {
    let mut own = 0;
    let mut others = Vec::new();
    for replica_set in owners.replica_sets_of(uid) {
        let runs = replica_set
            .meta
            .uid
            .as_deref()
            .and_then(|uid| running.get(uid))
            .map_or(0, |count| u64::from(*count));
        match revision(replica_set) {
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
