//! The line under a cause (ARCHITECTURE 4.1): one read of one of its failing pods finds the
//! container that waits, and one read of that container's log takes its line, each again only
//! when the pod's restart count moves. The reads are futures of the item, which polls them in its
//! own task, so a panic in one ends the item as any does and nothing runs on its own.

use std::collections::{HashMap, HashSet};

use futures::FutureExt;
use futures::future::BoxFuture;
use futures::stream::{FuturesUnordered, StreamExt};
use serde_json::Value;
use twigo_cache::hub::Hub;
use twigo_cache::object::ObjectDecoder;
use twigo_cache::once::{self, Here};
use twigo_cache::owners::Failing;
use twigo_cache::request::Format;
use twigo_ipc::FindingLogs;
use twigo_kinds::{PODS, Scope};

use super::causes::Folded;
use crate::last_line;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Chosen {
    uid: Box<str>,
    name: Box<str>,
    namespace: Box<str>,
    restarts: u32,
}

impl Chosen {
    pub(super) fn of(pod: &Failing<'_>) -> Option<Self> {
        Some(Self {
            uid: pod.pod.meta.uid.clone()?,
            name: pod.pod.meta.name.clone(),
            namespace: pod.pod.meta.namespace.clone()?,
            restarts: pod.restarts,
        })
    }

    fn key(&self) -> Key {
        (self.uid.clone(), self.restarts)
    }
}

/// A pod by its uid and its restart count, which a read answers for.
type Key = (Box<str>, u32);

enum Read {
    Asked,
    Done(Option<FindingLogs>),
}

pub(super) struct Lines {
    hub: Hub,
    context: String,
    reads: HashMap<Key, Read>,
    pending: FuturesUnordered<BoxFuture<'static, (Key, Option<FindingLogs>)>>,
}

impl Lines {
    pub(super) fn new(hub: Hub, context: String) -> Self {
        Self {
            hub,
            context,
            reads: HashMap::new(),
            pending: FuturesUnordered::new(),
        }
    }

    /// Asks for what no read has answered or is on its way for, and lets go of what a pod that
    /// the causes no longer name answered.
    pub(super) fn want(&mut self, chosen: &[Option<Chosen>]) {
        let wanted: HashSet<Key> = chosen.iter().flatten().map(Chosen::key).collect();
        self.reads
            .retain(|key, read| wanted.contains(key) || matches!(read, Read::Asked));
        for pod in chosen.iter().flatten() {
            let key = pod.key();
            if self.reads.contains_key(&key) {
                continue;
            }
            self.reads.insert(key.clone(), Read::Asked);
            let (hub, context, pod) = (self.hub.clone(), self.context.clone(), pod.clone());
            self.pending
                .push(async move { (key, logs(&hub, &context, &pod).await) }.boxed());
        }
    }

    pub(super) fn fill(&self, folded: &mut Folded) {
        for (cause, chosen) in folded.causes.iter_mut().zip(&folded.chosen) {
            if let Some(Read::Done(Some(logs))) = chosen
                .as_ref()
                .and_then(|chosen| self.reads.get(&chosen.key()))
            {
                cause.finding.logs = Some(logs.clone());
            }
        }
    }

    /// Completes once a read has answered, which a later [`Lines::fill`] shows; pending while
    /// none is on its way.
    pub(super) async fn arrive(&mut self) {
        match self.pending.next().await {
            Some((key, logs)) => {
                self.reads.insert(key, Read::Done(logs));
            }
            None => std::future::pending().await,
        }
    }
}

async fn logs(hub: &Hub, context: &str, pod: &Chosen) -> Option<FindingLogs> {
    let clients = hub.clients(context).await.ok()?;
    let path = PODS
        .resource()
        .path(&Scope::Namespace(pod.namespace.to_string()));
    let read = once::named(
        &clients,
        &path,
        Format::Object,
        &pod.name,
        &mut ObjectDecoder::new(),
        &Here,
    )
    .await
    .ok()??;
    let object: Value = serde_json::from_str(read.json.get()).ok()?;
    let crashed = crashed(&object)?;
    let last_line = if crashed.ended {
        last_line::read(
            hub,
            context,
            &pod.namespace,
            &pod.name,
            &crashed.container,
            false,
        )
        .await
    } else {
        None
    };
    Some(FindingLogs {
        container: crashed.container,
        previous: crashed.previous,
        last_line,
    })
}

struct Crashed {
    container: String,
    /// An instance of it ended, so its log has a line to read.
    ended: bool,
    /// As a finding of the pod's page says: it has a previous instance.
    previous: bool,
}

/// The first container, init containers first, that waits for a reason other than being made, or
/// else that ended with a code other than 0.
fn crashed(pod: &Value) -> Option<Crashed> {
    let statuses: Vec<&Value> = ["initContainerStatuses", "containerStatuses"]
        .iter()
        .flat_map(|key| pod["status"][key].as_array().into_iter().flatten())
        .collect();
    let waits = |status: &&&Value| {
        status["state"]["waiting"]["reason"]
            .as_str()
            .is_some_and(|reason| !matches!(reason, "ContainerCreating" | "PodInitializing"))
    };
    let failed = |status: &&&Value| {
        status["state"]["terminated"]["exitCode"]
            .as_i64()
            .is_some_and(|code| code != 0)
    };
    let status = statuses
        .iter()
        .find(waits)
        .or_else(|| statuses.iter().find(failed))?;
    let previous = status["lastState"]["terminated"].is_object();
    Some(Crashed {
        container: status["name"].as_str()?.to_owned(),
        ended: previous || status["state"]["terminated"].is_object(),
        previous,
    })
}
