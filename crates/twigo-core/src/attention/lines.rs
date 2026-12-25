//! Why pods fail or wait (ARCHITECTURE 3.4, 4.1), under a cause of the home and under the lined
//! items of a list: one read of a failing pod finds what its status says and the container that
//! waits, and one read of that container's log takes its line, which holds until the container
//! restarts. A waiting pod is read for what the scheduler says of it, else for its newest Warning
//! event, else for why it is not ready, and a workload that is short of pods with none to speak of
//! for the newest Warning event of its owner. An answer holds while the pod is unchanged, what an
//! event said or that none did for [`AGAIN`] at most, and where the events are refused for
//! [`KEPT`] at most; a refused read of a pod or of an owner's events holds for [`KEPT`] whatever
//! it becomes. The reads are futures of the items, which poll them in their own tasks, so a panic
//! in one ends the items that poll it as any does and nothing runs on its own.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::{BoxFuture, Shared, WeakShared};
use futures::stream::{FuturesUnordered, StreamExt};
use serde_json::Value;
use tokio::time::{Instant, sleep_until};
use twigo_cache::hub::Hub;
use twigo_cache::object::ObjectDecoder;
use twigo_cache::once::{self, Here};
use twigo_cache::owners::Failing;
use twigo_cache::reasons::{Ailing, At, Pod, Reasons};
use twigo_cache::request::{Collection, Format, Selectors};
use twigo_describe::{event, exited, newest_first};
use twigo_ipc::{FindingLogs, ObjectEvent};
use twigo_kinds::{EVENTS, PODS, Scope};
use twigo_kube::errors::{self, Class};

use super::Kept;
use super::causes::Folded;
use crate::last_line::{Cache, Instance, KEPT, passes};
use crate::objects::{events_selector, regarding};

/// How long what an event said of a waiting pod stands, and how long a list waits to make again
/// a read that got no answer.
const AGAIN: Duration = Duration::from_secs(60);

/// The pods a list reads at once.
const AT_ONCE: usize = 4;

const NONE_YET: &str = "No warnings yet";

pub(super) fn ailing(pod: &Failing<'_>) -> Option<Ailing> {
    Some(Ailing::Pod(Pod {
        uid: pod.pod.meta.uid.clone()?,
        namespace: pod.pod.meta.namespace.clone()?,
        name: pod.pod.meta.name.clone(),
        at: At::Failing {
            restarts: pod.restarts,
            resource_version: pod.pod.meta.resource_version.clone(),
        },
    }))
}

/// A uid with what a pod of it was asked at, none of an owner, which a read answers.
type Key = (Arc<str>, Option<At>);

/// What each last answer is kept of: a pod read as failing, one read as waiting, an owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Of {
    Failing,
    Waiting,
    Owner,
}

type Slot = (Arc<str>, Of);

fn key(ailing: &Ailing) -> Key {
    let at = match ailing {
        Ailing::Pod(pod) => Some(pod.at.clone()),
        Ailing::Owner { .. } => None,
    };
    (Arc::clone(ailing.uid()), at)
}

fn slot_of((uid, at): &Key) -> Slot {
    let of = match at {
        Some(At::Failing { .. }) => Of::Failing,
        Some(At::Waiting { .. }) => Of::Waiting,
        None => Of::Owner,
    };
    (Arc::clone(uid), of)
}

fn slot(ailing: &Ailing) -> Slot {
    slot_of(&key(ailing))
}

/// What the reads of a pod said of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Answer {
    /// Of a failing pod, its container and its line, which a cause shows.
    logs: Option<FindingLogs>,
    /// The line a list shows under the pod's name.
    said: Option<String>,
    holds: Holds,
}

/// How long an answer stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Holds {
    /// While the pod is as it was read.
    #[default]
    Unchanged,
    /// While the pod is as it was read, and until then at most.
    Until(Instant),
    /// Until then, whatever the pod becomes.
    Refused(Instant),
}

impl Answer {
    fn refused() -> Self {
        Self {
            holds: Holds::Refused(Instant::now() + KEPT),
            ..Self::default()
        }
    }

    fn stands(&self, unchanged: bool) -> bool {
        match self.holds {
            Holds::Unchanged => unchanged,
            Holds::Until(until) => unchanged && Instant::now() < until,
            Holds::Refused(until) => Instant::now() < until,
        }
    }

    /// When it is read again though the pod has not changed.
    fn due(&self) -> Option<Instant> {
        match self.holds {
            Holds::Unchanged => None,
            Holds::Until(until) | Holds::Refused(until) => Some(until),
        }
    }
}

struct Entry {
    /// The last answer, which every item shows, and what it was read at.
    answer: Option<(Option<At>, Answer)>,
    /// When the read of what it holds began.
    began: Instant,
    /// What the read of the pod found where its log did not answer for now, which the next read
    /// of it as it is takes in place of reading the pod again.
    found: Option<(Option<At>, Crashed)>,
    used: Instant,
}

/// A read that got no answer ([`passes`]), with what the read of the pod found where only the
/// log's got none.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Unanswered {
    found: Option<Crashed>,
}

type Read = BoxFuture<'static, Result<Answer, Unanswered>>;

#[derive(Default)]
struct Held {
    answers: HashMap<String, HashMap<Slot, Entry>>,
    /// The reads on their way, which an item that wants one polls in place of making its own, for
    /// as long as an item holds it.
    reading: HashMap<(String, Key), WeakShared<Read>>,
}

/// What the reads found, by context and pod: the last answer of each pod, which every item that
/// opens takes as it is, and which is read again once it no longer stands; and the reads on their
/// way, so that items that want the same one run it once. A read that got no answer leaves none,
/// so an item that opens later makes it again, reading only the log where the pod's read answered.
#[derive(Default)]
pub(super) struct Answers {
    held: Mutex<Held>,
}

impl Answers {
    fn lock(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().expect("answers lock")
    }

    fn of(&self, context: &str, slot: &Slot) -> Option<Answer> {
        let mut held = self.lock();
        let pod = held.answers.get_mut(context)?.get_mut(slot)?;
        pod.used = Instant::now();
        Some(pod.answer.as_ref()?.1.clone())
    }

    /// The read of `key` that is on its way for another item, else the one that `start` makes
    /// from what the pod's read found of it as it is, where no held answer stands.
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
            .and_then(|pods| pods.get_mut(&slot_of(&key)))
        {
            pod.used = Instant::now();
            if pod
                .answer
                .as_ref()
                .is_some_and(|(at, answer)| answer.stands(*at == key.1))
            {
                return None;
            }
            found = pod
                .found
                .as_ref()
                .filter(|(at, _)| *at == key.1)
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

    /// Takes in what a read of the pod came to: an answer, or what the pod's read found where only
    /// the log's failed, unless one that began later has ended; and lets go of the pods that no
    /// item has asked for in [`KEPT`].
    fn put(&self, context: &str, key: Key, began: Instant, read: &Result<Answer, Unanswered>) {
        let now = Instant::now();
        let mut held = self.lock();
        held.answers.retain(|_, pods| {
            pods.retain(|_, pod| now.duration_since(pod.used) < KEPT);
            !pods.is_empty()
        });
        let context = context.to_owned();
        let slot = slot_of(&key);
        let id = (context, key);
        held.reading.remove(&id);
        if let Err(Unanswered { found: None }) = read {
            return;
        }
        let (context, (_, at)) = id;
        let pod = held
            .answers
            .entry(context)
            .or_default()
            .entry(slot)
            .or_insert(Entry {
                answer: None,
                began,
                found: None,
                used: now,
            });
        pod.used = now;
        if began < pod.began {
            return;
        }
        pod.began = began;
        match read {
            Ok(answer) => pod.answer = Some((at, answer.clone())),
            Err(Unanswered { found }) => {
                pod.found = found.clone().map(|crashed| (at, crashed));
            }
        }
    }
}

/// Where an ask of an item stands.
#[derive(Debug, Clone, Copy)]
enum Asked {
    Reading,
    /// No answer came: it may be made again from then, never where none.
    Unanswered(Option<Instant>),
    /// An answer came, which is due then where it is due at all.
    Answered(Option<Instant>),
}

/// The reads of one item: the home's attention, which reads every pod of its causes at once, or a
/// list, which reads those its window speaks of, a few at a time in its order.
pub(super) struct Lines {
    hub: Hub,
    context: String,
    kept: Arc<Kept>,
    at_once: usize,
    /// How long after a read that got no answer this item makes it again; never where none.
    retries: Option<Duration>,
    wanted: Vec<Ailing>,
    /// So that no pod is asked about twice as it is unless it is due: another item that holds
    /// another version of it may have read it since.
    asked: HashMap<Key, Asked>,
    /// It came upon an answer that another item had read, which it may not have shown.
    found: bool,
    /// The reads on their way, each with when its answer is due.
    pending: FuturesUnordered<Arriving>,
}

type Arriving = BoxFuture<'static, (Key, Result<Option<Instant>, Unanswered>)>;

impl Lines {
    pub(super) fn new(hub: Hub, context: String, kept: Arc<Kept>) -> Self {
        Self {
            hub,
            context,
            kept,
            at_once: usize::MAX,
            retries: None,
            wanted: Vec::new(),
            asked: HashMap::new(),
            found: false,
            pending: FuturesUnordered::new(),
        }
    }

    /// Those of a list.
    pub(super) fn of_list(hub: Hub, context: String, kept: Arc<Kept>) -> Self {
        Self {
            at_once: AT_ONCE,
            retries: Some(AGAIN),
            ..Self::new(hub, context, kept)
        }
    }

    /// Asks about `ailing`, in their order, for what the core holds no answer to.
    pub(super) fn want(&mut self, ailing: &[Ailing]) {
        self.wanted = ailing.to_vec();
        let now = Instant::now();
        let wanted: HashSet<Key> = ailing.iter().map(key).collect();
        self.asked.retain(|key, asked| match asked {
            Asked::Reading => true,
            Asked::Unanswered(retry) => wanted.contains(key) || retry.is_some_and(|at| now < at),
            Asked::Answered(_) => wanted.contains(key),
        });
        self.start();
    }

    fn start(&mut self) {
        let now = Instant::now();
        for ailing in &self.wanted {
            if self.pending.len() >= self.at_once {
                break;
            }
            let key = key(ailing);
            let held = || self.kept.lines.of(&self.context, &slot(ailing));
            let asks = match self.asked.get(&key) {
                None => true,
                Some(Asked::Reading) => false,
                Some(Asked::Unanswered(retry)) => retry.is_some_and(|at| now >= at),
                // An answer that nothing asked for is let go of, and read anew.
                Some(Asked::Answered(due)) => due.is_some_and(|at| now >= at) || held().is_none(),
            };
            if !asks {
                continue;
            }
            let read = self
                .kept
                .lines
                .read(&self.context, key.clone(), |found| self.read(ailing, found));
            let Some(read) = read else {
                self.found = true;
                let due = held().and_then(|answer| answer.due());
                self.asked.insert(key, Asked::Answered(due));
                continue;
            };
            self.asked.insert(key.clone(), Asked::Reading);
            self.pending
                .push(async move { (key, read.await.map(|answer| answer.due())) }.boxed());
        }
    }

    /// The read of it, which puts its answer where every item finds it; only the log's where a
    /// pod's read `found` its container.
    fn read(&self, ailing: &Ailing, found: Option<Crashed>) -> Read {
        let (hub, context, kept, ailing) = (
            self.hub.clone(),
            self.context.clone(),
            Arc::clone(&self.kept),
            ailing.clone(),
        );
        let began = Instant::now();
        async move {
            let read = match &ailing {
                Ailing::Pod(pod) => match pod.at {
                    At::Failing { .. } => {
                        failing(&hub, &kept.last_lines, &context, pod, found).await
                    }
                    At::Waiting { .. } => waiting(&hub, &context, pod).await,
                },
                Ailing::Owner { uid, namespace } => owner(&hub, &context, uid, namespace).await,
            };
            kept.lines.put(&context, key(&ailing), began, &read);
            read
        }
        .boxed()
    }

    pub(super) fn fill(&self, folded: &mut Folded) {
        for (cause, chosen) in folded.causes.iter_mut().zip(&folded.chosen) {
            cause.finding.logs = chosen
                .as_ref()
                .and_then(|pod| self.kept.lines.of(&self.context, &slot(pod)))
                .and_then(|answer| answer.logs);
        }
    }

    /// When the first of what it wants and has no read on its way for is read again, none while
    /// it can start none.
    fn due(&self) -> Option<Instant> {
        if self.pending.len() >= self.at_once {
            return None;
        }
        self.wanted
            .iter()
            .filter_map(|ailing| match *self.asked.get(&key(ailing))? {
                Asked::Reading => None,
                Asked::Unanswered(due) | Asked::Answered(due) => due,
            })
            .min()
    }

    /// Completes once a read has answered, its own or another item's, which a later
    /// [`Lines::fill`] or [`Reasons::said`] shows; pending while none is on its way or due.
    pub(super) async fn arrive(&mut self) {
        loop {
            self.start();
            if std::mem::take(&mut self.found) {
                return;
            }
            let due = self.due();
            tokio::select! {
                Some((key, read)) = self.pending.next() => {
                    let answered = read.is_ok();
                    let asked = match read {
                        Ok(due) => Asked::Answered(due),
                        Err(_) => {
                            let retry = self.retries.map(|after| Instant::now() + after);
                            Asked::Unanswered(retry)
                        }
                    };
                    self.asked.insert(key, asked);
                    if answered {
                        return;
                    }
                }
                () = sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {}
                else => return std::future::pending().await,
            }
        }
    }
}

impl Reasons for Lines {
    fn want(&mut self, ailing: &[Ailing]) {
        Lines::want(self, ailing);
    }

    fn said(&self, ailing: &Ailing) -> Option<String> {
        self.kept.lines.of(&self.context, &slot(ailing))?.said
    }

    fn answered(&mut self) -> BoxFuture<'_, ()> {
        self.arrive().boxed()
    }
}

/// What the read of the pod and the read of its container's log came to, a refusal of either
/// being an answer: of the pod's, with no container, of the log's, with the container and no line.
/// What the status says better than the log stands though the log got no answer, and is read
/// again after [`AGAIN`] for the line.
async fn failing(
    hub: &Hub,
    last_lines: &Arc<Cache>,
    context: &str,
    pod: &Pod,
    found: Option<Crashed>,
) -> Result<Answer, Unanswered> {
    let crashed = match found {
        Some(crashed) => crashed,
        None => match object(hub, context, pod).await {
            Ok(Some(object)) => match crashed(&object) {
                Some(crashed) => crashed,
                None => {
                    return Ok(Answer {
                        said: told_of_pod(&object),
                        ..Answer::default()
                    });
                }
            },
            Ok(None) => return Ok(Answer::default()),
            Err(class) if passes(class) => return Err(Unanswered { found: None }),
            Err(_) => return Ok(Answer::refused()),
        },
    };
    let mut holds = Holds::Unchanged;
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
                if crashed.told.is_none() {
                    return Err(Unanswered {
                        found: Some(crashed),
                    });
                }
                holds = Holds::Until(Instant::now() + AGAIN);
                None
            }
            Err(_) => None,
        }
    } else {
        None
    };
    Ok(Answer {
        said: crashed
            .told
            .or_else(|| last_line.clone())
            .or(crashed.otherwise),
        logs: Some(FindingLogs {
            container: crashed.container,
            previous: crashed.previous,
            last_line,
        }),
        holds,
    })
}

/// What the scheduler says of a pod it has not placed, else the pod's newest Warning event, else
/// why a pod that runs is not ready, else that it has no warning yet; where the cluster refuses
/// the events, what the pod alone says.
async fn waiting(hub: &Hub, context: &str, pod: &Pod) -> Result<Answer, Unanswered> {
    let answer = |said, holds| {
        Ok(Answer {
            logs: None,
            said,
            holds,
        })
    };
    let object = match object(hub, context, pod).await {
        Ok(Some(object)) => object,
        Ok(None) => return Ok(Answer::default()),
        Err(class) if passes(class) => return Err(Unanswered { found: None }),
        Err(_) => return Ok(Answer::refused()),
    };
    if let Some(message) = unscheduled(&object) {
        return answer(Some(message), Holds::Unchanged);
    }
    let placed = condition(&object, "PodScheduled").is_some_and(|one| one["status"] == "True");
    let selector = events_selector(&object, &pod.uid);
    match warning(hub, context, &pod.namespace, &selector, placed).await {
        Ok(warning) => answer(
            Some(
                warning
                    .or_else(|| not_ready(&object))
                    .unwrap_or_else(|| NONE_YET.to_owned()),
            ),
            Holds::Until(Instant::now() + AGAIN),
        ),
        Err(class) if passes(class) => Err(Unanswered { found: None }),
        Err(_) => answer(not_ready(&object), Holds::Until(Instant::now() + KEPT)),
    }
}

fn condition<'a>(pod: &'a Value, kind: &str) -> Option<&'a Value> {
    pod["status"]["conditions"]
        .as_array()?
        .iter()
        .find(|condition| condition["type"] == kind)
}

/// Of a pod that runs, why its `Ready` condition is `False`: containers that are not ready, or a
/// readiness gate.
fn not_ready(pod: &Value) -> Option<String> {
    let ready = condition(pod, "Ready").filter(|ready| ready["status"] == "False")?;
    let runs = pod["status"]["phase"] == "Running";
    filled(&ready["message"])
        .filter(|_| runs)
        .map(str::to_owned)
}

/// What the scheduler's `PostFilter` plugins put after the reasons of a `FitError`: what the
/// preemption and the freeing of resource claims came to (kubernetes v1.34.0 to v1.37.0,
/// `pkg/scheduler/framework/types.go` and the plugins).
const TRIED: [&str; 6] = [
    ". preemption:",
    ". no new claims to deallocate",
    ". still not schedulable",
    ". deallocation of ResourceClaim completed",
    ". deletion of ResourceClaim completed",
    ". deallocation of PodGroup ResourceClaim completed",
];

/// The message of the pod's `PodScheduled` condition where it is `False`, without what the
/// scheduler adds of what it tried next.
fn unscheduled(pod: &Value) -> Option<String> {
    let scheduled = condition(pod, "PodScheduled").filter(|one| one["status"] == "False")?;
    let message = filled(&scheduled["message"])?;
    let end = TRIED
        .iter()
        .filter_map(|tried| message.find(tried))
        .min()
        .unwrap_or(message.len());
    Some(message[..end].to_owned()).filter(|message| !message.is_empty())
}

/// What the newest Warning event of an object that is short of pods says, as a quota, an
/// admission webhook or a service account refuses them, else that it has none yet.
async fn owner(hub: &Hub, context: &str, uid: &str, namespace: &str) -> Result<Answer, Unanswered> {
    match warning(hub, context, namespace, &regarding(uid), false).await {
        Ok(warning) => Ok(Answer {
            logs: None,
            said: Some(warning.unwrap_or_else(|| NONE_YET.to_owned())),
            holds: Holds::Until(Instant::now() + AGAIN),
        }),
        Err(class) if passes(class) => Err(Unanswered { found: None }),
        Err(_) => Ok(Answer::refused()),
    }
}

/// The message of the newest Warning event that `regarding` selects, none where there is none.
/// Once a pod is `placed`, what the scheduler warned of before is left out.
async fn warning(
    hub: &Hub,
    context: &str,
    namespace: &str,
    regarding: &str,
    placed: bool,
) -> Result<Option<String>, Class> {
    let path = EVENTS
        .resource()
        .path(&Scope::Namespace(namespace.to_owned()));
    let selectors = Selectors {
        field: Some(format!("{regarding},type=Warning")),
        label: None,
    };
    let (path, selectors) = (path.as_str(), &selectors);
    let read = hub
        .over(context, |clients| async move {
            let collection = Collection {
                path,
                format: Format::Object,
                selectors,
            };
            let mut decoder = ObjectDecoder::new();
            once::paged_in(&clients, &collection, &mut decoder, usize::MAX, &Here).await
        })
        .await
        .map_err(|error| error.class())?
        .map_err(|error| errors::class(error.code))?;
    let mut events: Vec<ObjectEvent> = read
        .items
        .iter()
        .filter_map(|read| serde_json::from_str::<Value>(read.json.get()).ok())
        .map(|object| event(&object))
        .filter(|event| !(placed && event.reason == "FailedScheduling"))
        .collect();
    newest_first(&mut events);
    Ok(events
        .into_iter()
        .map(|event| event.message)
        .find(|message| !message.is_empty()))
}

/// The pod, from one read of it; none where it is gone.
async fn object(hub: &Hub, context: &str, pod: &Pod) -> Result<Option<Value>, Class> {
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
    Ok(read.and_then(|read| serde_json::from_str::<Value>(read.json.get()).ok()))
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
    /// What the status says of why it fails, which a log line does not say better.
    told: Option<String>,
    /// What the status says where the log gives no line.
    otherwise: Option<String>,
}

/// What a pod that was evicted, lost or refused says of itself.
fn told_of_pod(pod: &Value) -> Option<String> {
    filled(&pod["status"]["reason"])?;
    filled(&pod["status"]["message"]).map(str::to_owned)
}

fn filled(text: &Value) -> Option<&str> {
    text.as_str().filter(|text| !text.is_empty())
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
    let waiting = &status["state"]["waiting"];
    let message = filled(&waiting["message"]);
    let ended = [
        &status["state"]["terminated"],
        &status["lastState"]["terminated"],
    ]
    .into_iter()
    .find(|ended| ended.is_object());
    let killed = ended.filter(|ended| ended["reason"] == "OOMKilled");
    let told = told_of_pod(pod)
        // The kubelet's back-off says when it starts again, not why it fails.
        .or_else(|| {
            message
                .filter(|_| waiting["reason"] != "CrashLoopBackOff")
                .map(str::to_owned)
        })
        .or_else(|| killed.map(exited));
    let otherwise = ended
        .map(|ended| last_words(ended).unwrap_or_else(|| exited(ended)))
        .or_else(|| message.map(str::to_owned));
    Some(Crashed {
        container: status["name"].as_str()?.to_owned(),
        restarts: status["restartCount"].as_u64().unwrap_or_default(),
        ended: previous || status["state"]["terminated"].is_object(),
        previous,
        told,
        otherwise,
    })
}

/// The last line of what the container left as it ended.
fn last_words(ended: &Value) -> Option<String> {
    let message = ended["message"].as_str()?;
    message
        .lines()
        .rev()
        .map(twigo_sessions::logs::line::unstyled)
        .find(|line| !line.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use twigo_cache::fake::Fake;
    use twigo_kube::client::{Budgets, Clients};

    use super::*;

    struct Read {
        fake: Fake,
        lines: Lines,
        _clients: Arc<Clients>,
    }

    impl Read {
        fn new() -> Self {
            let fake = Fake::default();
            let (hub, clients) = fake.hub(Budgets::default());
            let lines = Lines::of_list(hub, "kind-test".to_owned(), Arc::default());
            Self {
                fake,
                lines,
                _clients: clients,
            }
        }

        fn pod(&self, name: &str, status: Value) {
            let metadata = json!({ "name": name, "namespace": "shop", "uid": name });
            let pod = json!({
                "kind": "Pod",
                "apiVersion": "v1",
                "metadata": metadata,
                "status": status,
            });
            self.fake.put("", "pods", Some("shop"), pod);
        }

        fn event(&self, of: &str, kind: &str, at: &str, note: &str) {
            let event = json!({
                "kind": "Event",
                "apiVersion": "events.k8s.io/v1",
                "metadata": { "name": format!("{of}.{at}"), "namespace": "shop" },
                "regarding": { "uid": of },
                "type": kind,
                "note": note,
                "deprecatedLastTimestamp": format!("2026-12-04T10:{at}:00Z"),
            });
            self.fake
                .put("events.k8s.io", "events", Some("shop"), event);
        }

        async fn arrived(&mut self) {
            tokio::time::timeout(Duration::from_secs(600), self.lines.arrive())
                .await
                .expect("an answer within ten minutes");
        }

        async fn said(&mut self, pods: &[Ailing]) -> Vec<Option<String>> {
            self.lines.want(pods);
            let answered = |lines: &Lines| {
                pods.iter()
                    .all(|pod| lines.kept.lines.of("kind-test", &slot(pod)).is_some())
            };
            while !answered(&self.lines) {
                self.arrived().await;
            }
            pods.iter().map(|pod| self.lines.said(pod)).collect()
        }
    }

    fn pod_at(name: &str, at: At) -> Ailing {
        Ailing::Pod(Pod {
            uid: name.into(),
            namespace: "shop".into(),
            name: name.into(),
            at,
        })
    }

    fn waiting_at(name: &str, resource_version: &str) -> Ailing {
        let resource_version = resource_version.into();
        pod_at(name, At::Waiting { resource_version })
    }

    fn waiting_pod(name: &str) -> Ailing {
        waiting_at(name, "1")
    }

    fn failing_at(restarts: u32, resource_version: &str) -> At {
        At::Failing {
            restarts,
            resource_version: resource_version.into(),
        }
    }

    fn failing_pod(name: &str) -> Ailing {
        pod_at(name, failing_at(3, "1"))
    }

    fn unscheduled_status(message: &str) -> Value {
        json!({ "conditions": [
            { "type": "PodScheduled", "status": "False", "message": message },
        ] })
    }

    fn text(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    #[tokio::test(start_paused = true)]
    async fn a_pod_the_scheduler_has_not_placed_says_why_without_what_it_tried_next() {
        let mut read = Read::new();
        let preemption = "0/3 nodes are available: 3 Insufficient cpu. preemption: 0/3 nodes are \
                          available: 3 No preemption victims found for incoming pod.";
        let claims = "0/3 nodes are available: 3 cannot allocate all claims. no new claims to \
                      deallocate, preemption: 0/3 nodes are available.";
        read.pod("cpu", unscheduled_status(preemption));
        read.pod("claim", unscheduled_status(claims));
        read.pod(
            "bare",
            unscheduled_status("no nodes available to schedule pods"),
        );
        let pods = ["cpu", "claim", "bare"].map(waiting_pod);
        assert_eq!(
            read.said(&pods).await,
            [
                text("0/3 nodes are available: 3 Insufficient cpu"),
                text("0/3 nodes are available: 3 cannot allocate all claims"),
                text("no nodes available to schedule pods"),
            ]
        );
        assert_eq!(read.fake.count("/events"), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiting_pod_says_its_newest_warning_and_asks_again_a_minute_later() {
        let mut read = Read::new();
        for name in ["probed", "quiet"] {
            read.pod(name, json!({ "phase": "Running" }));
        }
        read.event("probed", "Warning", "01", "Readiness probe failed: 503");
        read.event("probed", "Warning", "02", "Readiness probe failed: timeout");
        read.event("probed", "Normal", "03", "Pulled the image");
        let pods = ["probed", "quiet"].map(waiting_pod);
        assert_eq!(
            read.said(&pods).await,
            [
                text("Readiness probe failed: timeout"),
                text("No warnings yet")
            ]
        );

        read.event("quiet", "Warning", "04", "Liveness probe failed: 500");
        let early = tokio::time::timeout(AGAIN - Duration::from_secs(1), read.lines.arrive());
        assert!(early.await.is_err(), "it is not asked again yet");
        read.arrived().await;
        read.arrived().await;
        assert_eq!(
            read.lines.said(&pods[1]),
            text("Liveness probe failed: 500")
        );
    }

    fn container(state: Value, last: Value) -> Value {
        json!({ "containerStatuses": [
            { "name": "api", "restartCount": 3, "state": state, "lastState": last },
        ] })
    }

    fn waits(reason: &str, message: &str) -> Value {
        json!({ "waiting": { "reason": reason, "message": message } })
    }

    fn back_off() -> Value {
        waits(
            "CrashLoopBackOff",
            "back-off 5m0s restarting failed container=api",
        )
    }

    fn ended(code: i64, reason: &str) -> Value {
        json!({ "terminated": { "exitCode": code, "reason": reason } })
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_pod_says_its_last_line_else_how_its_container_ended() {
        let mut read = Read::new();
        read.pod("silent", container(back_off(), ended(1, "Error")));
        let mut start = ended(128, "StartError");
        start["terminated"]["message"] =
            json!("runc create failed:\nexec: \"serve\": executable file not found in $PATH\n\n");
        read.pod("start", container(back_off(), start));
        read.pod("never", container(back_off(), json!({})));
        let pods = ["silent", "start", "never"].map(failing_pod);
        assert_eq!(
            read.said(&pods).await,
            [
                text("Exited with code 1"),
                text("exec: \"serve\": executable file not found in $PATH"),
                text("back-off 5m0s restarting failed container=api"),
            ]
        );

        read.fake
            .log("2026-12-04T10:00:00Z panic: PAYMENTS_DB_URL is not set\n");
        read.pod("panicked", container(back_off(), ended(2, "Error")));
        assert_eq!(
            read.said(&[failing_pod("panicked")]).await,
            [text("panic: PAYMENTS_DB_URL is not set")]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn what_the_status_says_of_why_it_fails_comes_before_what_it_logged() {
        let mut read = Read::new();
        read.fake
            .log("2026-12-04T10:00:00Z GET /healthz 200 0.4ms\n");
        read.pod("oom", container(back_off(), ended(137, "OOMKilled")));
        let pull = waits("ImagePullBackOff", "Back-off pulling image \"shop/api:2\"");
        read.pod("pulling", container(pull, ended(2, "Error")));
        let pods = ["oom", "pulling"].map(failing_pod);
        assert_eq!(
            read.said(&pods).await,
            [
                text("Killed for running out of memory (exit code 137)"),
                text("Back-off pulling image \"shop/api:2\""),
            ]
        );
        let kept = &read.lines.kept.lines;
        let shown = kept.of("kind-test", &slot(&pods[0]));
        assert_eq!(
            shown.and_then(|answer| answer.logs?.last_line),
            text("GET /healthz 200 0.4ms"),
            "the home shows the log line all the same"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_pod_whose_status_has_a_message_says_it() {
        let mut read = Read::new();
        let low = "The node was low on resource: memory. ";
        read.pod(
            "evicted",
            json!({ "phase": "Failed", "reason": "Evicted", "message": low }),
        );
        let mut ended = container(ended(137, "ContainerStatusUnknown"), json!({}));
        ended["reason"] = json!("Evicted");
        ended["message"] = json!(low);
        read.pod("evicted-later", ended);
        let mut running = container(json!({ "running": {} }), json!({}));
        running["reason"] = json!("NodeLost");
        running["message"] = json!("Node n1 which was running pod lost is unresponsive");
        read.pod("lost", running);
        let pods = ["evicted", "evicted-later", "lost"].map(failing_pod);
        assert_eq!(
            read.said(&pods).await,
            [
                text(low),
                text(low),
                text("Node n1 which was running pod lost is unresponsive"),
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_log_that_did_not_answer_does_not_keep_back_what_the_status_says() {
        let mut read = Read::new();
        read.pod("oom", container(back_off(), ended(137, "OOMKilled")));
        read.fake
            .state()
            .no_endpoints
            .insert("/api/v1/namespaces/shop/pods/oom/log".to_owned());
        assert_eq!(
            read.said(&[failing_pod("oom")]).await,
            [text("Killed for running out of memory (exit code 137)")]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn what_the_scheduler_tried_after_the_reasons_is_cut_off() {
        let mut read = Read::new();
        let tried = [
            "no new claims to deallocate",
            "still not schedulable",
            "deallocation of ResourceClaim completed",
            "deletion of ResourceClaim completed",
            "deallocation of PodGroup ResourceClaim completed",
        ];
        let pods: Vec<Ailing> = (0..tried.len())
            .map(|at| {
                let name = format!("claims-{at}");
                let message = format!(
                    "0/3 nodes are available: 3 cannot allocate all claims. {}, preemption: 0/3 \
                     nodes are available: 3 Preemption is not helpful for scheduling.",
                    tried[at]
                );
                read.pod(&name, unscheduled_status(&message));
                waiting_pod(&name)
            })
            .collect();
        let cut = text("0/3 nodes are available: 3 cannot allocate all claims");
        assert_eq!(read.said(&pods).await, vec![cut; tried.len()]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_pod_the_scheduler_placed_does_not_say_what_it_said_before() {
        let mut read = Read::new();
        read.pod(
            "placed",
            json!({
                "phase": "Pending",
                "conditions": [{ "type": "PodScheduled", "status": "True" }],
            }),
        );
        let event = json!({
            "kind": "Event",
            "apiVersion": "events.k8s.io/v1",
            "metadata": { "name": "placed.1", "namespace": "shop" },
            "regarding": { "uid": "placed" },
            "type": "Warning",
            "reason": "FailedScheduling",
            "note": "0/3 nodes are available: 3 Insufficient cpu.",
            "deprecatedLastTimestamp": "2026-12-04T10:01:00Z",
        });
        read.fake
            .put("events.k8s.io", "events", Some("shop"), event);
        let said = read.said(&[waiting_pod("placed")]).await;
        assert_eq!(said, [text("No warnings yet")]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_pod_that_runs_and_is_not_ready_says_why_where_nothing_warned() {
        let mut read = Read::new();
        let unready = |phase: &str, message: &str| {
            json!({
                "phase": phase,
                "conditions": [{ "type": "Ready", "status": "False", "message": message }],
            })
        };
        let containers = "containers with unready status: [api]";
        read.pod("api", unready("Running", containers));
        read.pod("warned", unready("Running", containers));
        read.pod("starting", unready("Pending", containers));
        read.event("warned", "Warning", "01", "Readiness probe failed: 503");
        let pods = ["api", "warned", "starting"].map(waiting_pod);
        assert_eq!(
            read.said(&pods).await,
            [
                text(containers),
                text("Readiness probe failed: 503"),
                text("No warnings yet"),
            ]
        );

        read.pod(
            "gated",
            unready("Running", "the status of pod readiness gate is not True"),
        );
        read.fake
            .state()
            .forbidden
            .insert("/apis/events.k8s.io/v1/namespaces/shop/events".to_owned());
        assert_eq!(
            read.said(&[waiting_pod("gated")]).await,
            [text("the status of pod readiness gate is not True")]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_pod_whose_events_are_refused_says_what_it_says_of_itself_now() {
        let mut read = Read::new();
        read.pod("api", json!({ "phase": "Pending" }));
        read.fake
            .state()
            .forbidden
            .insert("/apis/events.k8s.io/v1/namespaces/shop/events".to_owned());
        assert_eq!(read.said(&[waiting_pod("api")]).await, [None]);
        let containers = "containers with unready status: [api]";
        read.pod(
            "api",
            json!({
                "phase": "Running",
                "conditions": [{ "type": "Ready", "status": "False", "message": containers }],
            }),
        );
        show(&mut read, &[waiting_at("api", "2")], Duration::from_secs(1)).await;
        assert_eq!(read.lines.said(&waiting_pod("api")), text(containers));
        let asked = read.fake.count("/events");
        show(
            &mut read,
            &[waiting_at("api", "2")],
            KEPT - Duration::from_secs(2),
        )
        .await;
        assert_eq!(read.fake.count("/events"), asked, "the refusal is kept");
    }

    #[tokio::test(start_paused = true)]
    async fn an_owner_says_its_newest_warning_and_asks_again_a_minute_later() {
        let mut read = Read::new();
        read.event(
            "api-7f9",
            "Warning",
            "01",
            "Error creating: admission refused it",
        );
        read.event("api-7f9", "Warning", "02", "Error creating: exceeded quota");
        read.event("api-7f9", "Normal", "03", "Scaled up");
        let owner = |uid: &str| Ailing::Owner {
            uid: uid.into(),
            namespace: "shop".into(),
        };
        let owners = ["api-7f9", "quiet"].map(owner);
        assert_eq!(
            read.said(&owners).await,
            [
                text("Error creating: exceeded quota"),
                text("No warnings yet")
            ]
        );
        assert_eq!(read.fake.count("/pods"), 0);

        read.event(
            "quiet",
            "Warning",
            "04",
            "Error creating: no service account",
        );
        read.arrived().await;
        read.arrived().await;
        assert_eq!(
            read.lines.said(&owners[1]),
            text("Error creating: no service account")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_the_cluster_refuses_says_nothing() {
        let mut read = Read::new();
        read.pod("hidden", unscheduled_status("unread"));
        read.pod("probed", json!({ "phase": "Running" }));
        read.fake
            .state()
            .forbidden
            .insert("/apis/events.k8s.io/v1/namespaces/shop/events".to_owned());
        assert_eq!(read.said(&[waiting_pod("probed")]).await, [None]);
        read.fake
            .state()
            .forbidden
            .insert("/api/v1/namespaces/shop/pods".to_owned());
        assert_eq!(read.said(&[waiting_pod("hidden")]).await, [None]);
    }

    async fn show(read: &mut Read, pods: &[Ailing], time: Duration) {
        let until = Instant::now() + time;
        while Instant::now() < until {
            read.lines.want(pods);
            let _ = tokio::time::timeout_at(until, read.lines.arrive()).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_pod_whose_reason_changes_with_no_restart_says_the_new_one() {
        let mut read = Read::new();
        let config =
            |message: &str| container(waits("CreateContainerConfigError", message), json!({}));
        let at = |version| pod_at("api", failing_at(3, version));
        read.pod("api", config("secret \"db\" not found"));
        assert_eq!(
            read.said(&[at("1")]).await,
            [text("secret \"db\" not found")]
        );
        read.pod("api", config("couldn't find key url in Secret shop/db"));
        show(&mut read, &[at("2")], Duration::from_secs(5)).await;
        assert_eq!(
            read.lines.said(&at("2")),
            text("couldn't find key url in Secret shop/db")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_pod_whose_version_moved_reads_its_log_no_more() {
        let mut read = Read::new();
        read.fake.log("2026-12-04T10:00:00Z boom\n");
        read.pod("api", container(back_off(), ended(1, "Error")));
        let at = |version| pod_at("api", failing_at(3, version));
        assert_eq!(read.said(&[at("1")]).await, [text("boom")]);
        show(&mut read, &[at("2")], Duration::from_secs(5)).await;
        assert_eq!(read.fake.count("metadata.name%3Dapi"), 2);
        assert_eq!(read.fake.count("/log"), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn items_that_hold_other_versions_of_a_pod_read_it_once_each() {
        let fake = Fake::default();
        let (hub, _clients) = fake.hub(Budgets::default());
        let kept: Arc<Kept> = Arc::default();
        let mut lists = [(); 2]
            .map(|()| Lines::of_list(hub.clone(), "kind-test".to_owned(), Arc::clone(&kept)));
        let pod = json!({
            "kind": "Pod", "apiVersion": "v1",
            "metadata": { "name": "cpu", "namespace": "shop", "uid": "cpu" },
            "status": unscheduled_status("3 Insufficient cpu"),
        });
        fake.put("", "pods", Some("shop"), pod);
        for _ in 0..20 {
            for (list, version) in lists.iter_mut().zip(["4", "5"]) {
                list.want(&[waiting_at("cpu", version)]);
                let _ = tokio::time::timeout(Duration::from_millis(50), list.arrive()).await;
            }
        }
        assert_eq!(fake.count("metadata.name%3Dcpu"), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_the_cluster_did_not_authorize_is_made_again_a_minute_later() {
        let mut read = Read::new();
        read.pod("cpu", unscheduled_status("3 Insufficient cpu"));
        let path = "/api/v1/namespaces/shop/pods";
        read.fake.state().unauthorized.insert(path.to_owned());
        read.lines.want(&[waiting_pod("cpu")]);
        let early = tokio::time::timeout(AGAIN - Duration::from_secs(1), read.lines.arrive());
        assert!(early.await.is_err());
        read.fake.state().unauthorized.clear();
        read.arrived().await;
        assert_eq!(
            read.lines.said(&waiting_pod("cpu")),
            text("3 Insufficient cpu")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_holds_for_ten_minutes_whatever_the_pod_becomes() {
        let mut read = Read::new();
        read.pod("cpu", unscheduled_status("3 Insufficient cpu"));
        let path = "/api/v1/namespaces/shop/pods";
        read.fake.state().forbidden.insert(path.to_owned());
        assert_eq!(read.said(&[waiting_pod("cpu")]).await, [None]);
        read.fake.state().forbidden.clear();
        let early = KEPT - Duration::from_secs(1);
        show(&mut read, &[waiting_at("cpu", "2")], early).await;
        assert_eq!(read.fake.count("metadata.name%3Dcpu"), 1);
        show(&mut read, &[waiting_at("cpu", "2")], Duration::from_secs(2)).await;
        assert_eq!(
            read.lines.said(&waiting_pod("cpu")),
            text("3 Insufficient cpu")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn two_hundred_failing_pods_take_two_requests_each_and_four_at_a_time() {
        let mut read = Read::new();
        read.fake.log("2026-12-04T10:00:00Z boom\n");
        read.fake.state().body_takes = Duration::from_millis(50);
        let pods: Vec<Ailing> = (0..200)
            .map(|at| {
                let name = format!("p{at}");
                read.pod(&name, container(back_off(), ended(1, "Error")));
                failing_pod(&name)
            })
            .collect();
        show(&mut read, &pods, Duration::from_secs(3_600)).await;
        let state = read.fake.state();
        assert_eq!(state.requests.len(), 400);
        let reads: Vec<Instant> = state
            .requests
            .iter()
            .filter(|(_, path)| path.contains("fieldSelector"))
            .map(|(at, _)| *at)
            .collect();
        let together = |from: &Instant| {
            let until = *from + state.body_takes;
            reads
                .iter()
                .filter(|at| (*from..until).contains(at))
                .count()
        };
        assert_eq!(reads.iter().map(together).max(), Some(4));
    }

    #[tokio::test(start_paused = true)]
    async fn a_list_reads_four_pods_at_a_time_and_none_that_left_before_its_turn() {
        let mut read = Read::new();
        let names = ["a", "b", "c", "d", "e", "f"];
        for name in names {
            read.pod(name, unscheduled_status(name));
        }
        let pods = names.map(waiting_pod);
        read.lines.want(&pods);
        assert_eq!(read.lines.pending.len(), 4);
        let stayed: Vec<Ailing> = pods
            .iter()
            .filter(|pod| &**pod.uid() != "e")
            .cloned()
            .collect();
        assert_eq!(read.said(&stayed).await.len(), 5);
        assert_eq!(read.fake.count("metadata.name%3De"), 0);
        assert_eq!(read.fake.count("metadata.name%3Df"), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_list_makes_a_read_the_cluster_did_not_answer_again_a_minute_later() {
        let mut read = Read::new();
        read.pod("cpu", unscheduled_status("3 Insufficient cpu"));
        let path = "/api/v1/namespaces/shop/pods";
        read.fake.state().no_endpoints.insert(path.to_owned());
        read.lines.want(&[waiting_pod("cpu")]);
        let early = tokio::time::timeout(AGAIN - Duration::from_secs(1), read.lines.arrive());
        assert!(early.await.is_err());
        read.fake.state().no_endpoints.clear();
        read.arrived().await;
        assert_eq!(
            read.lines.said(&waiting_pod("cpu")),
            text("3 Insufficient cpu")
        );
    }

    fn logs(container: &str) -> Answer {
        Answer {
            logs: Some(FindingLogs {
                container: container.to_owned(),
                previous: true,
                last_line: None,
            }),
            ..Answer::default()
        }
    }

    fn answer_of(uid: &str, restarts: u32) -> Key {
        (uid.into(), Some(failing_at(restarts, "1")))
    }

    fn shown(answers: &Answers, context: &str, uid: &str) -> Option<Answer> {
        answers.of(context, &(uid.into(), Of::Failing))
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_no_fold_asked_for_in_ten_minutes_goes_with_the_next_one() {
        let answers = Answers::default();
        answers.put(
            "kind-a",
            answer_of("shown", 1),
            Instant::now(),
            &Ok(logs("api")),
        );
        answers.put(
            "kind-a",
            answer_of("unshown", 1),
            Instant::now(),
            &Ok(logs("api")),
        );
        tokio::time::sleep(Duration::from_secs(300)).await;
        assert!(shown(&answers, "kind-a", "shown").is_some());
        tokio::time::sleep(Duration::from_secs(301)).await;
        answers.put(
            "kind-b",
            answer_of("other", 1),
            Instant::now(),
            &Ok(logs("web")),
        );
        assert!(
            shown(&answers, "kind-a", "shown").is_some(),
            "shown 301 s ago"
        );
        assert!(
            shown(&answers, "kind-a", "unshown").is_none(),
            "unshown for 601 s"
        );
        assert!(shown(&answers, "kind-b", "other").is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_on_its_way_runs_once_and_goes_on_for_the_other_item_after_the_first_left() {
        let answers = Answers::default();
        let (release, gate) = tokio::sync::oneshot::channel::<()>();
        let key = answer_of("p", 1);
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
        answers.put(
            "kind-a",
            answer_of("p", 1),
            Instant::now(),
            &Ok(logs("api")),
        );
        answers.put(
            "kind-a",
            answer_of("p", 2),
            Instant::now(),
            &Ok(Answer::default()),
        );
        assert_eq!(shown(&answers, "kind-a", "p"), Some(Answer::default()));
        let again = answers.read("kind-a", answer_of("p", 2), |_| {
            async { panic!("a read of what is answered") }.boxed()
        });
        assert!(again.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_another_item_read_reaches_an_item_that_asks_later() {
        let fake = Fake::default();
        let (hub, _clients) = fake.hub(Budgets::default());
        let kept: Arc<Kept> = Arc::default();
        let [mut shown, mut hidden] = [(); 2]
            .map(|()| Lines::of_list(hub.clone(), "kind-test".to_owned(), Arc::clone(&kept)));
        let pod = json!({
            "kind": "Pod", "apiVersion": "v1",
            "metadata": { "name": "cpu", "namespace": "shop", "uid": "cpu" },
            "status": unscheduled_status("3 Insufficient cpu"),
        });
        fake.put("", "pods", Some("shop"), pod);
        hidden.want(&[]);
        let drawn = hidden.said(&waiting_pod("cpu"));
        assert_eq!(drawn, None, "what the hidden list drew");
        shown.want(&[waiting_pod("cpu")]);
        shown.arrive().await;
        hidden.want(&[waiting_pod("cpu")]);
        assert_ne!(
            hidden.said(&waiting_pod("cpu")),
            drawn,
            "there is something else to draw"
        );
        let told = tokio::time::timeout(Duration::from_secs(3_600), hidden.arrive()).await;
        assert!(told.is_ok(), "the hidden list was never told in an hour");
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_another_item_read_that_says_nothing_takes_back_what_this_one_drew() {
        let fake = Fake::default();
        let (hub, _clients) = fake.hub(Budgets::default());
        let kept: Arc<Kept> = Arc::default();
        let [mut shown, mut hidden] = [(); 2]
            .map(|()| Lines::of_list(hub.clone(), "kind-test".to_owned(), Arc::clone(&kept)));
        let put = |status: Value| {
            let pod = json!({
                "kind": "Pod", "apiVersion": "v1",
                "metadata": { "name": "cpu", "namespace": "shop", "uid": "cpu" },
                "status": status,
            });
            fake.put("", "pods", Some("shop"), pod);
        };
        put(unscheduled_status("3 Insufficient cpu"));
        hidden.want(&[waiting_at("cpu", "1")]);
        hidden.arrive().await;
        assert_eq!(
            hidden.said(&waiting_at("cpu", "1")),
            text("3 Insufficient cpu")
        );
        hidden.want(&[]);

        put(json!({ "phase": "Pending" }));
        fake.state()
            .forbidden
            .insert("/apis/events.k8s.io/v1/namespaces/shop/events".to_owned());
        shown.want(&[waiting_at("cpu", "2")]);
        shown.arrive().await;
        assert_eq!(shown.said(&waiting_at("cpu", "2")), None);
        hidden.want(&[waiting_at("cpu", "2")]);
        let told = tokio::time::timeout(Duration::from_secs(60), hidden.arrive()).await;
        assert!(told.is_ok(), "the hidden list was not told in a minute");
    }

    #[tokio::test(start_paused = true)]
    async fn an_older_read_that_ends_later_does_not_replace_a_newer_answer() {
        let mut read = Read::new();
        read.pod("api", json!({ "phase": "Pending" }));
        read.fake.state().body_takes = Duration::from_millis(400);
        read.lines.want(&[waiting_at("api", "1")]);
        let _ = tokio::time::timeout(Duration::from_millis(600), read.lines.arrive()).await;
        read.fake.state().body_takes = Duration::ZERO;
        read.pod("api", unscheduled_status("3 Insufficient cpu"));
        show(
            &mut read,
            &[waiting_at("api", "2")],
            Duration::from_millis(100),
        )
        .await;
        let first = read.lines.said(&waiting_at("api", "2"));
        assert_eq!(first, text("3 Insufficient cpu"), "the newer read answered");
        show(
            &mut read,
            &[waiting_at("api", "2")],
            Duration::from_secs(3_600),
        )
        .await;
        assert_eq!(
            read.lines.said(&waiting_at("api", "2")),
            first,
            "an hour later"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_pod_that_cannot_pull_its_image_does_not_say_how_a_former_instance_ended() {
        let mut read = Read::new();
        let pull = waits("ImagePullBackOff", "Back-off pulling image \"shop/api:2\"");
        read.pod("pulling", container(pull, ended(137, "OOMKilled")));
        assert_eq!(
            read.said(&[failing_pod("pulling")]).await,
            [text("Back-off pulling image \"shop/api:2\"")]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn escapes_of_a_termination_message_do_not_reach_the_line() {
        let mut read = Read::new();
        let mut last = ended(1, "Error");
        last["terminated"]["message"] = json!("starting\n\u{1b}[31mpanic: boom\u{1b}[0m\r\n");
        read.pod("api", container(back_off(), last));
        assert_eq!(
            read.said(&[failing_pod("api")]).await,
            [text("panic: boom")]
        );
    }
}
