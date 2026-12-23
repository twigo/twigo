//! The line under a cause (ARCHITECTURE 4.1): one read of one of its failing pods finds the
//! container that waits, and one read of that container's log takes its line, each again only
//! when the pod's restart count moves or the cluster did not answer for now. The reads are futures
//! of the items, which poll them in their own tasks, so a panic in one ends the items that poll it
//! as any does and nothing runs on its own.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use futures::FutureExt;
use futures::future::{BoxFuture, Shared, WeakShared};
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
use twigo_kube::errors::{self, Class};

use super::Kept;
use super::causes::Folded;
use crate::last_line::{Cache, Instance, KEPT, passes};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Chosen {
    uid: Arc<str>,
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
type Key = (Arc<str>, u32);

struct Pod {
    /// The last answer, which every item shows, and the restart count it was read at.
    answer: Option<(u32, Option<FindingLogs>)>,
    /// What the read of the pod found at a restart count whose log did not answer for now, which
    /// the next read for that count takes in place of reading the pod again.
    found: Option<(u32, Crashed)>,
    used: Instant,
}

/// A read that the cluster did not answer for now, with what the read of the pod found where only
/// the log's failed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Unanswered {
    found: Option<Crashed>,
}

type Read = BoxFuture<'static, Result<Option<FindingLogs>, Unanswered>>;

#[derive(Default)]
struct Held {
    answers: HashMap<String, HashMap<Arc<str>, Pod>>,
    /// The reads on their way, which an item that wants one polls in place of making its own, for
    /// as long as an item holds it.
    reading: HashMap<(String, Key), WeakShared<Read>>,
}

/// What the reads found, by context and pod: the last answer of each pod, which every item that
/// opens takes as it is, and which is read again only when the pod's restart count moves; and the
/// reads on their way, so that items that want the same one run it once. A read that the cluster
/// did not answer for now is no answer, so an item that opens later makes it again, reading only
/// the log where the pod's read answered.
#[derive(Default)]
pub(super) struct Answers {
    held: Mutex<Held>,
}

impl Answers {
    fn lock(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().expect("answers lock")
    }

    /// The last answer for the pod, and the restart count it was read at.
    fn of(&self, context: &str, uid: &str) -> Option<(u32, Option<FindingLogs>)> {
        let mut held = self.lock();
        let pod = held.answers.get_mut(context)?.get_mut(uid)?;
        pod.used = Instant::now();
        pod.answer.clone()
    }

    /// The read of `key` that is on its way for another item, else the one that `start` makes
    /// from what the pod's read found at that restart count, where no answer is held for it.
    fn read(
        &self,
        context: &str,
        key: Key,
        start: impl FnOnce(Option<Crashed>) -> Read,
    ) -> Option<Shared<Read>> {
        let mut held = self.lock();
        let mut found = None;
        if let Some(pod) = held
            .answers
            .get_mut(context)
            .and_then(|pods| pods.get_mut(&key.0))
        {
            pod.used = Instant::now();
            if pod
                .answer
                .as_ref()
                .is_some_and(|(restarts, _)| *restarts == key.1)
            {
                return None;
            }
            found = pod
                .found
                .as_ref()
                .filter(|(restarts, _)| *restarts == key.1)
                .map(|(_, crashed)| crashed.clone());
        }
        held.reading
            .retain(|_, on_its_way| on_its_way.upgrade().is_some());
        let id = (context.to_owned(), key);
        if let Some(on_its_way) = held.reading.get(&id).and_then(WeakShared::upgrade) {
            return Some(on_its_way);
        }
        let read = start(found).shared();
        if let Some(on_its_way) = read.downgrade() {
            held.reading.insert(id, on_its_way);
        }
        Some(read)
    }

    /// Takes in what a read of the pod came to: an answer, which is nothing where it found no
    /// container to read, or what the pod's read found where only the log's failed; and lets go
    /// of the pods that no fold has asked for in [`KEPT`].
    fn put(&self, context: &str, key: Key, read: &Result<Option<FindingLogs>, Unanswered>) {
        let now = Instant::now();
        let mut held = self.lock();
        held.answers.retain(|_, pods| {
            pods.retain(|_, pod| now.duration_since(pod.used) < KEPT);
            !pods.is_empty()
        });
        let (context, (uid, restarts)) = (context.to_owned(), key);
        held.reading
            .remove(&(context.clone(), (uid.clone(), restarts)));
        if let Err(Unanswered { found: None }) = read {
            return;
        }
        let pod = held
            .answers
            .entry(context)
            .or_default()
            .entry(uid)
            .or_insert(Pod {
                answer: None,
                found: None,
                used: now,
            });
        pod.used = now;
        match read {
            Ok(logs) => pod.answer = Some((restarts, logs.clone())),
            Err(Unanswered { found }) => {
                pod.found = found.clone().map(|crashed| (restarts, crashed));
            }
        }
    }
}

pub(super) struct Lines {
    hub: Hub,
    context: String,
    kept: Arc<Kept>,
    /// What this item asked for that no answer came to: the reads on their way, and those that
    /// failed, which it does not make again.
    asked: HashSet<Key>,
    /// The reads on their way, each with whether it answered.
    pending: FuturesUnordered<BoxFuture<'static, (Key, bool)>>,
}

impl Lines {
    pub(super) fn new(hub: Hub, context: String, kept: Arc<Kept>) -> Self {
        Self {
            hub,
            context,
            kept,
            asked: HashSet::new(),
            pending: FuturesUnordered::new(),
        }
    }

    /// Asks for what the core holds no answer to and this item has not asked for.
    pub(super) fn want(&mut self, chosen: &[Option<Chosen>]) {
        for pod in chosen.iter().flatten() {
            let key = pod.key();
            if self.asked.contains(&key) {
                continue;
            }
            let Some(read) = self
                .kept
                .lines
                .read(&self.context, key.clone(), |found| self.start(pod, found))
            else {
                continue;
            };
            self.asked.insert(key.clone());
            self.pending
                .push(async move { (key, read.await.is_ok()) }.boxed());
        }
    }

    /// The read of the pod's line, which puts its answer where every item finds it; only the
    /// log's where the pod's read `found` its container.
    fn start(&self, pod: &Chosen, found: Option<Crashed>) -> Read {
        let (hub, context, kept, pod) = (
            self.hub.clone(),
            self.context.clone(),
            Arc::clone(&self.kept),
            pod.clone(),
        );
        async move {
            let read = logs(&hub, &kept.last_lines, &context, &pod, found).await;
            kept.lines.put(&context, pod.key(), &read);
            read
        }
        .boxed()
    }

    pub(super) fn fill(&self, folded: &mut Folded) {
        for (cause, chosen) in folded.causes.iter_mut().zip(&folded.chosen) {
            cause.finding.logs = chosen
                .as_ref()
                .and_then(|chosen| self.kept.lines.of(&self.context, &chosen.uid))
                .and_then(|(_, logs)| logs);
        }
    }

    /// Completes once a read has answered, which a later [`Lines::fill`] shows; pending while
    /// none is on its way.
    pub(super) async fn arrive(&mut self) {
        loop {
            let Some((key, answered)) = self.pending.next().await else {
                return std::future::pending().await;
            };
            if answered {
                self.asked.remove(&key);
                return;
            }
        }
    }
}

/// What the read of the pod and the read of its container's log came to, a refusal of either
/// being an answer: of the pod's, with no container, of the log's, with the container and no line.
async fn logs(
    hub: &Hub,
    last_lines: &Arc<Cache>,
    context: &str,
    pod: &Chosen,
    found: Option<Crashed>,
) -> Result<Option<FindingLogs>, Unanswered> {
    let crashed = match found {
        Some(crashed) => crashed,
        None => match container(hub, context, pod).await {
            Ok(Some(crashed)) => crashed,
            Ok(None) => return Ok(None),
            Err(class) if passes(class) => return Err(Unanswered { found: None }),
            Err(_) => return Ok(None),
        },
    };
    let last_line = if crashed.ended {
        let instance = Instance {
            context: context.to_owned(),
            uid: pod.uid.clone(),
            container: crashed.container.clone(),
            restarts: crashed.restarts,
            running: false,
        };
        match last_lines
            .read(hub, instance, &pod.namespace, &pod.name)
            .await
        {
            Ok(line) => line,
            Err(class) if passes(class) => {
                return Err(Unanswered {
                    found: Some(crashed),
                });
            }
            Err(_) => None,
        }
    } else {
        None
    };
    Ok(Some(FindingLogs {
        container: crashed.container,
        previous: crashed.previous,
        last_line,
    }))
}

/// The pod's container to read, from one read of the pod; none where the pod is gone or none
/// crashed.
async fn container(hub: &Hub, context: &str, pod: &Chosen) -> Result<Option<Crashed>, Class> {
    let path = &PODS
        .resource()
        .path(&Scope::Namespace(pod.namespace.to_string()));
    let read = hub
        .over(context, |clients| async move {
            let mut decoder = ObjectDecoder::new();
            once::named(
                &clients,
                path,
                Format::Object,
                &pod.name,
                &mut decoder,
                &Here,
            )
            .await
        })
        .await
        .map_err(|error| error.class())?
        .map_err(|error| errors::class(error.code))?;
    Ok(read
        .and_then(|read| serde_json::from_str::<Value>(read.json.get()).ok())
        .and_then(|object| crashed(&object)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Crashed {
    container: String,
    /// The container's own restart count, which the pod's Restarts column sums over its containers.
    restarts: u64,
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
        restarts: status["restartCount"].as_u64().unwrap_or_default(),
        ended: previous || status["state"]["terminated"].is_object(),
        previous,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn logs(container: &str) -> Option<FindingLogs> {
        Some(FindingLogs {
            container: container.to_owned(),
            previous: true,
            last_line: None,
        })
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_no_fold_asked_for_in_ten_minutes_goes_with_the_next_one() {
        let answers = Answers::default();
        answers.put("kind-a", ("shown".into(), 1), &Ok(logs("api")));
        answers.put("kind-a", ("unshown".into(), 1), &Ok(logs("api")));
        tokio::time::sleep(Duration::from_secs(300)).await;
        assert!(answers.of("kind-a", "shown").is_some());
        tokio::time::sleep(Duration::from_secs(301)).await;
        answers.put("kind-b", ("other".into(), 1), &Ok(logs("web")));
        assert!(answers.of("kind-a", "shown").is_some(), "shown 301 s ago");
        assert!(
            answers.of("kind-a", "unshown").is_none(),
            "unshown for 601 s"
        );
        assert!(answers.of("kind-b", "other").is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_on_its_way_runs_once_and_goes_on_for_the_other_item_after_the_first_left() {
        let answers = Answers::default();
        let (release, gate) = tokio::sync::oneshot::channel::<()>();
        let key: Key = ("p".into(), 1);
        let first = answers.read("kind-a", key.clone(), |_| {
            async move {
                gate.await.unwrap();
                Ok(logs("api"))
            }
            .boxed()
        });
        let second = answers.read("kind-a", key, |_| {
            async { panic!("a second read of the same pod") }.boxed()
        });
        drop(first);
        release.send(()).unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), second.unwrap()).await,
            Ok(Ok(logs("api")))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_that_found_no_container_answers_for_its_restart_count_with_no_line() {
        let answers = Answers::default();
        answers.put("kind-a", ("p".into(), 1), &Ok(logs("api")));
        answers.put("kind-a", ("p".into(), 2), &Ok(None));
        assert_eq!(answers.of("kind-a", "p"), Some((2, None)));
    }
}
