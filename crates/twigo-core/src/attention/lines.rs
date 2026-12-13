//! The line under a cause (ARCHITECTURE 4.1): one read of one of its failing pods finds the
//! container that waits, and one read of that container's log takes its line, each again only
//! when the pod's restart count moves. The reads are futures of the item, which polls them in its
//! own task, so a panic in one ends the item as any does and nothing runs on its own.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use futures::stream::{FuturesUnordered, StreamExt};
use serde_json::Value;
use tokio::time::Instant;
use twigo_cache::hub::Hub;
use twigo_cache::object::ObjectDecoder;
use twigo_cache::once::{self, Here};
use twigo_cache::owners::Failing;
use twigo_cache::request::Format;
use twigo_ipc::FindingLogs;
use twigo_kinds::{PODS, Scope};

use super::Kept;
use super::causes::Folded;
use crate::last_line;

/// How long an answer that no item shows stays, until the next answer comes.
const KEPT: Duration = Duration::from_secs(600);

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

struct Answer {
    restarts: u32,
    logs: FindingLogs,
    used: Instant,
}

/// What the reads found, by context and pod: the last answer of each pod, which every item that
/// opens takes as it is, and which is read again only when the pod's restart count moves.
#[derive(Default)]
pub(super) struct Answers {
    held: Mutex<HashMap<String, HashMap<Box<str>, Answer>>>,
}

impl Answers {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, HashMap<Box<str>, Answer>>> {
        self.held.lock().expect("answers lock")
    }

    /// The last answer for the pod, and the restart count it was read at.
    fn of(&self, context: &str, uid: &str) -> Option<(u32, FindingLogs)> {
        let mut held = self.lock();
        let answer = held.get_mut(context)?.get_mut(uid)?;
        answer.used = Instant::now();
        Some((answer.restarts, answer.logs.clone()))
    }

    /// Takes in what a read of the pod answered, which is nothing where it found no container
    /// to read, and lets go of the answers that no item has shown for [`KEPT`].
    fn put(&self, context: &str, (uid, restarts): Key, logs: Option<FindingLogs>) {
        let now = Instant::now();
        let mut held = self.lock();
        held.retain(|_, pods| {
            pods.retain(|_, answer| now.duration_since(answer.used) < KEPT);
            !pods.is_empty()
        });
        let pods = held.entry(context.to_owned()).or_default();
        match logs {
            Some(logs) => {
                pods.insert(
                    uid,
                    Answer {
                        restarts,
                        logs,
                        used: now,
                    },
                );
            }
            None => {
                pods.remove(&uid);
            }
        }
    }
}

pub(super) struct Lines {
    hub: Hub,
    context: String,
    kept: Arc<Kept>,
    /// What was asked for, and whether it answered.
    reads: HashMap<Key, bool>,
    pending: FuturesUnordered<BoxFuture<'static, (Key, Option<FindingLogs>)>>,
}

impl Lines {
    pub(super) fn new(hub: Hub, context: String, kept: Arc<Kept>) -> Self {
        Self {
            hub,
            context,
            kept,
            reads: HashMap::new(),
            pending: FuturesUnordered::new(),
        }
    }

    /// Asks for what no read has answered or is on its way for, and lets go of what a pod that
    /// the causes no longer name answered.
    pub(super) fn want(&mut self, chosen: &[Option<Chosen>]) {
        let wanted: HashSet<Key> = chosen.iter().flatten().map(Chosen::key).collect();
        self.reads
            .retain(|key, answered| wanted.contains(key) || !*answered);
        for pod in chosen.iter().flatten() {
            let key = pod.key();
            let answered = self
                .kept
                .lines
                .of(&self.context, &pod.uid)
                .is_some_and(|(restarts, _)| restarts == pod.restarts);
            if answered || self.reads.contains_key(&key) {
                continue;
            }
            self.reads.insert(key.clone(), false);
            let (hub, context, pod) = (self.hub.clone(), self.context.clone(), pod.clone());
            self.pending
                .push(async move { (key, logs(&hub, &context, &pod).await) }.boxed());
        }
    }

    pub(super) fn fill(&self, folded: &mut Folded) {
        for (cause, chosen) in folded.causes.iter_mut().zip(&folded.chosen) {
            cause.finding.logs = chosen
                .as_ref()
                .and_then(|chosen| self.kept.lines.of(&self.context, &chosen.uid))
                .map(|(_, logs)| logs);
        }
    }

    /// Completes once a read has answered, which a later [`Lines::fill`] shows; pending while
    /// none is on its way.
    pub(super) async fn arrive(&mut self) {
        let Some((key, logs)) = self.pending.next().await else {
            return std::future::pending().await;
        };
        self.reads.insert(key.clone(), true);
        self.kept.lines.put(&self.context, key, logs);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn logs(container: &str) -> Option<FindingLogs> {
        Some(FindingLogs {
            container: container.to_owned(),
            previous: true,
            last_line: None,
        })
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_no_item_showed_for_ten_minutes_goes_with_the_next_one() {
        let answers = Answers::default();
        answers.put("kind-a", ("shown".into(), 1), logs("api"));
        answers.put("kind-a", ("unshown".into(), 1), logs("api"));
        tokio::time::sleep(Duration::from_secs(300)).await;
        assert!(answers.of("kind-a", "shown").is_some());
        tokio::time::sleep(Duration::from_secs(301)).await;
        answers.put("kind-b", ("other".into(), 1), logs("web"));
        assert!(answers.of("kind-a", "shown").is_some(), "shown 301 s ago");
        assert!(
            answers.of("kind-a", "unshown").is_none(),
            "unshown for 601 s"
        );
        assert!(answers.of("kind-b", "other").is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_that_found_no_container_takes_the_pods_answer_away() {
        let answers = Answers::default();
        answers.put("kind-a", ("p".into(), 1), logs("api"));
        answers.put("kind-a", ("p".into(), 2), None);
        assert!(answers.of("kind-a", "p").is_none());
    }
}
