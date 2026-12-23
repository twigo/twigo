//! What the last hour wrote into a scope's workloads (ARCHITECTURE 4.1): the managedFields of its
//! Deployments, StatefulSets and DaemonSets, listed in pages with no upstream and no watch, again
//! while the home shows and each at most once a minute, however often it does, and folded with the
//! causes and the ReplicaSets that the item reads.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::pending;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use jiff::{SignedDuration, Timestamp};
use tokio::time::{Instant, timeout_at};
use twigo_cache::hub::Hub;
use twigo_cache::once;
use twigo_cache::owners::Owners;
use twigo_cache::request::{Collection, Format, Selectors};
use twigo_cache::writes::{HOUR, WriteDecoder};
use twigo_ipc::{Change, Changes, ErrorCode, IpcError};
use twigo_kinds::{DAEMON_SETS, DEPLOYMENTS, Kind, STATEFUL_SETS, Scope};
use twigo_kube::errors::{self, Class};

use super::Kept;
use super::causes::{MOST, reference};
use crate::trouble::Pool;

/// How long a list's writes stay as they were read, and how long after they were read a home that
/// shows reads its lists again.
const EVERY: Duration = Duration::from_secs(60);

/// The least of that time for each list, so that a scope that names many namespaces, three lists
/// each, is read less often.
const EACH: Duration = Duration::from_millis(250);

/// How long a read takes before what stands is folded again without it, and may turn out not to be
/// known: one that is answered at once brings what is new, and a page that shows again would only
/// blink before it.
const SLOW: Duration = Duration::from_secs(1);

/// How many of those times after its last read a list no more says that nothing was written since,
/// as while a read waits for the person to sign in.
const LATE: u32 = 5;

/// How long after a write the controller may take to make the ReplicaSet that it asks for.
const RIGHT_AFTER: SignedDuration = SignedDuration::from_secs(30);

const KINDS: [&Kind; 3] = [&DEPLOYMENTS, &STATEFUL_SETS, &DAEMON_SETS];

/// A moment by both clocks, which comes as soon as one of them says so: the runtime's stands still
/// while the machine sleeps, and the wall clock may be set back.
#[derive(Clone, Copy)]
struct Moment {
    instant: Instant,
    wall: Timestamp,
}

impl Moment {
    fn after(self, time: Duration) -> Self {
        Self {
            instant: self.instant + time,
            wall: self.wall + time,
        }
    }

    fn has_come(self, now: Self) -> bool {
        self.instant <= now.instant || self.wall <= now.wall
    }
}

#[derive(Debug)]
pub(super) struct Item {
    kind: &'static Kind,
    namespace: Option<Box<str>>,
    name: Box<str>,
    uid: Box<str>,
    at: Timestamp,
    manager: String,
    template: bool,
}

/// What a list's read found, and when it began.
#[derive(Clone)]
pub(super) struct Listed {
    began: Moment,
    items: Arc<[Item]>,
}

impl Listed {
    fn holds(&self, now: Moment) -> bool {
        !self.began.after(EVERY).has_come(now)
    }
}

type Read = Result<Listed, IpcError>;

type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// What each list's last read found, by context and path.
pub(crate) struct Hours {
    /// A list's slot is held through its read, so that two items open at once read it once, and
    /// reads that an item's end cuts short leave the lists they had read.
    lists: Mutex<HashMap<(String, String), Slot>>,
    clock: Clock,
}

type Slot = Arc<tokio::sync::Mutex<Option<Listed>>>;

impl Default for Hours {
    fn default() -> Self {
        Self::with_clock(Arc::new(Timestamp::now))
    }
}

impl Hours {
    /// One whose wall clock is `clock`, which a test sets.
    pub(super) fn with_clock(clock: Clock) -> Self {
        Self {
            lists: Mutex::default(),
            clock,
        }
    }

    fn now(&self) -> Moment {
        Moment {
            instant: Instant::now(),
            wall: (self.clock)(),
        }
    }

    /// The writes of the list at `path`: what a read that began within the last minute found, else
    /// what one finds now, with `kept` for the credential alone that the context keeps.
    pub(super) async fn list(
        &self,
        hub: &Hub,
        context: &str,
        kind: &'static Kind,
        path: &str,
        kept: bool,
    ) -> Read {
        let slot = self.slot(context, path);
        let mut held = slot.lock().await;
        let began = self.now();
        if let Some(listed) = held.as_ref().filter(|listed| listed.holds(began)) {
            return Ok(listed.clone());
        }
        let items = read_list(hub, context, kind, path, kept).await;
        let read = items.map(|items| Listed { began, items });
        *held = read.as_ref().ok().cloned();
        read
    }

    /// The slot of a list, which lets go of those whose minute has passed.
    fn slot(&self, context: &str, path: &str) -> Slot {
        let now = self.now();
        let mut lists = self.lists.lock().expect("hours lock");
        lists.retain(|_, slot| {
            slot.try_lock().map_or(true, |held| {
                held.as_ref().is_none_or(|listed| listed.holds(now))
            })
        });
        Arc::clone(
            lists
                .entry((context.to_owned(), path.to_owned()))
                .or_default(),
        )
    }
}

async fn read_list(
    hub: &Hub,
    context: &str,
    kind: &'static Kind,
    path: &str,
    kept: bool,
) -> Result<Arc<[Item]>, IpcError> {
    let collection = &Collection {
        path,
        format: Format::Metadata,
        selectors: Selectors::NONE,
    };
    let read = hub
        .over(context, |clients| async move {
            let clients = if kept { &clients.kept() } else { &*clients };
            once::paged_in(clients, collection, &mut WriteDecoder, usize::MAX, &Pool).await
        })
        .await??;
    let mut items = Vec::new();
    for object in read.items {
        for write in object.writes {
            let Some(at) = write.time else { continue };
            items.push(Item {
                kind,
                namespace: object.namespace.clone(),
                name: object.name.clone(),
                uid: object.uid.clone(),
                at,
                manager: write.manager,
                template: write.template,
            });
        }
    }
    Ok(items.into())
}

/// What an open attention says of the writes: what its lists found, read again while the home
/// shows, folded with the causes and the ReplicaSets.
pub(super) struct Recent {
    asked: Arc<Asked>,
    /// How long after they were last read its lists are read again.
    every: Duration,
    /// What came of each of its lists, in their order.
    came: Vec<Came>,
    reads: Reads,
    fresh: bool,
    shown: Changes,
}

struct Asked {
    kept: Arc<Kept>,
    hub: Hub,
    context: String,
    lists: Vec<(&'static Kind, String)>,
}

#[derive(Clone, Default)]
struct Came {
    /// What the last read that was answered found.
    listed: Option<Listed>,
    /// Why the last read failed.
    error: Option<IpcError>,
}

enum Reads {
    /// Of all the lists, which the item polls.
    UnderWay {
        reads: BoxFuture<'static, Vec<Read>>,
        /// Whether what the attention follows came to be answered since they began.
        answered_since: bool,
        /// When what stands is folded again, since it grows old while they wait.
        ages: Instant,
        /// They have taken [`SLOW`].
        slow: bool,
    },
    /// At that moment, or as soon as the page shows after it.
    Due(Moment),
}

fn no_credential(error: &IpcError) -> bool {
    matches!(errors::class(error.code), Class::Credential { .. })
}

impl Recent {
    /// The writes of the kinds of [`KINDS`] in `namespaces`, or in all where they name none.
    pub(super) fn new(kept: Arc<Kept>, hub: Hub, context: String, namespaces: Vec<String>) -> Self {
        let scopes: Vec<Scope> = if namespaces.is_empty() {
            vec![Scope::Cluster]
        } else {
            let namespaces = BTreeSet::from_iter(namespaces);
            namespaces.into_iter().map(Scope::Namespace).collect()
        };
        let lists: Vec<_> = KINDS
            .into_iter()
            .flat_map(|kind| {
                scopes
                    .iter()
                    .map(move |scope| (kind, kind.resource().path(scope)))
            })
            .collect();
        let mut recent = Self {
            every: EVERY.max(EACH * u32::try_from(lists.len()).unwrap_or(u32::MAX)),
            came: vec![Came::default(); lists.len()],
            reads: Reads::Due(kept.hours.now()),
            asked: Arc::new(Asked {
                kept,
                hub,
                context,
                lists,
            }),
            fresh: false,
            shown: Changes::Reading,
        };
        recent.read();
        recent
    }

    fn now(&self) -> Moment {
        self.asked.kept.hours.now()
    }

    fn failed(&self) -> impl Iterator<Item = &IpcError> {
        self.came.iter().filter_map(|came| came.error.as_ref())
    }

    /// Reads the lists, one after another; a credential that failed for one has failed for those
    /// after it, and the next reads take only one that the context keeps, until it does not fail.
    fn read(&mut self) {
        let asked = Arc::clone(&self.asked);
        let refused = self.failed().find(|error| no_credential(error)).cloned();
        let kept = refused.is_some();
        let reads = async move {
            let (hub, context) = (&asked.hub, &asked.context);
            let mut reads: Vec<Read> = Vec::with_capacity(asked.lists.len());
            for (kind, path) in &asked.lists {
                let read = match reads.last() {
                    Some(Err(error)) if no_credential(error) => Err(error.clone()),
                    _ => asked.kept.hours.list(hub, context, kind, path, kept).await,
                };
                // One that found no credential kept does not say why.
                reads.push(read.map_err(|error| match &refused {
                    Some(why) if error.code == ErrorCode::CredentialsNotKept => why.clone(),
                    _ => error,
                }));
            }
            reads
        };
        self.reads = Reads::UnderWay {
            reads: reads.boxed(),
            answered_since: false,
            ages: Instant::now() + SLOW,
            slow: false,
        };
    }

    fn take(&mut self, reads: Vec<Read>) {
        let answered_since =
            matches!(&self.reads, Reads::UnderWay { answered_since, .. } if *answered_since);
        let now = self.now();
        let began = reads.iter().flatten().map(|listed| listed.began);
        let began = began.max_by_key(|began| began.instant).unwrap_or(now);
        for (came, read) in self.came.iter_mut().zip(reads) {
            let refused = came.error.as_ref().is_some_and(no_credential);
            match read {
                Ok(listed) => {
                    *came = Came {
                        listed: Some(listed),
                        error: None,
                    };
                }
                // Who does not answer says nothing of the credential.
                Err(error) if refused && errors::class(error.code) == Class::Transient => {}
                Err(error) => came.error = Some(error),
            }
        }
        self.reads = Reads::Due(if answered_since {
            now
        } else {
            began.after(self.every)
        });
        self.fresh = true;
    }

    /// The cluster has come to answer what the attention follows, so the lists are due at once, or
    /// as the reads under way end; one read within its minute is not read again.
    pub(super) fn answered(&mut self) {
        let now = self.now();
        match &mut self.reads {
            Reads::UnderWay { answered_since, .. } => *answered_since = true,
            Reads::Due(due) => *due = now,
        }
    }

    /// Whether the lists are read again as soon as the page acknowledges a batch.
    pub(super) fn due(&self) -> bool {
        matches!(self.reads, Reads::Due(due) if due.has_come(self.now()))
    }

    /// The page has acknowledged a batch, which it does only while it shows.
    pub(super) fn acked(&mut self) {
        if self.due() {
            self.read();
        }
    }

    /// Completes once reads have ended, and once they are slow and each minute after; pending while
    /// none are under way.
    pub(super) async fn arrive(&mut self) {
        match &mut self.reads {
            Reads::UnderWay {
                reads, ages, slow, ..
            } => match timeout_at(*ages, reads).await {
                Ok(reads) => self.take(reads),
                Err(_) => {
                    *ages = Instant::now() + EVERY;
                    *slow = true;
                    self.fresh = true;
                }
            },
            Reads::Due(_) => pending().await,
        }
    }

    pub(super) fn take_fresh(&mut self) -> bool {
        std::mem::take(&mut self.fresh)
    }

    pub(super) fn shown(&self) -> &Changes {
        &self.shown
    }

    /// Folds what was read with `owners`' ReplicaSets, which say what each write made, and the
    /// start of each cause, by the uid of its workload.
    pub(super) fn fold(&mut self, owners: &Owners, started: &HashMap<Box<str>, Timestamp>) {
        let now = self.now();
        let listed = self.came.iter().filter_map(|came| came.listed.as_ref());
        let mut items: Vec<&Item> = listed
            .flat_map(|listed| &*listed.items)
            .filter(|item| now.wall.duration_since(item.at) < HOUR)
            .collect();
        items.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.uid.cmp(&b.uid)));
        let late = self.every * LATE;
        let read = self.came.iter().any(|came| {
            let listed = came.listed.as_ref();
            came.error.is_none()
                && listed.is_some_and(|listed| !listed.began.after(late).has_come(now))
        });
        let all_failed = self.came.iter().all(|came| came.error.is_some());
        let refused = self.failed().next().cloned();
        self.shown = match refused {
            refused if read || !items.is_empty() => fold(&items, refused, owners, started),
            Some(error) if all_failed => Changes::Refused { error },
            _ if matches!(self.reads, Reads::UnderWay { slow: true, .. }) => Changes::Reading,
            _ => return,
        };
    }
}

/// The newest [`MOST`] writes of the last hour and, for each cause, the latest write to its
/// workload at or before its start, the newest first.
fn fold(
    items: &[&Item],
    refused: Option<IpcError>,
    owners: &Owners,
    started: &HashMap<Box<str>, Timestamp>,
) -> Changes {
    let mut before = HashSet::new();
    let mut seen = HashSet::new();
    for (at, item) in items.iter().enumerate() {
        if started
            .get(&item.uid)
            .is_some_and(|start| item.at <= *start)
            && seen.insert(&item.uid)
        {
            before.insert(at);
        }
    }
    let writes = items
        .iter()
        .enumerate()
        .filter(|(at, _)| *at < MOST || before.contains(at))
        .map(|(at, item)| Change {
            workload: reference(*item.kind, item.namespace.as_deref(), &item.name),
            revision: made(item, owners),
            manager: item.manager.clone(),
            at: item.at.to_string(),
            cause: before.contains(&at),
        })
        .collect();
    Changes::Read {
        total: u32::try_from(items.len()).unwrap_or(u32::MAX),
        writes,
        refused,
    }
}

/// The revision of the first ReplicaSet of the Deployment that the controller made at or just
/// after a write that owns the template.
fn made(item: &Item, owners: &Owners) -> Option<u64> {
    if !item.template || *item.kind != DEPLOYMENTS {
        return None;
    }
    owners
        .replica_sets_of(&item.uid)
        .filter_map(|replica_set| {
            let created = Timestamp::from_millisecond(replica_set.meta.created?).ok()?;
            let after = created.duration_since(item.at);
            (SignedDuration::ZERO..=RIGHT_AFTER)
                .contains(&after)
                .then_some((created, replica_set))
        })
        .min_by_key(|(created, _)| *created)
        .and_then(|(_, replica_set)| owners.revision(replica_set))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_list_whose_minute_has_passed_is_let_go_when_the_next_one_is_asked_for() {
        let hours = Hours::default();
        *hours.slot("kind-a", "/deployments").lock().await = Some(Listed {
            began: hours.now(),
            items: Arc::from([]),
        });
        let held = |hours: &Hours| hours.lists.lock().unwrap().len();
        hours.slot("kind-a", "/statefulsets");
        assert_eq!(held(&hours), 2);
        tokio::time::sleep(EVERY - Duration::from_secs(1)).await;
        hours.slot("kind-b", "/daemonsets");
        assert_eq!(held(&hours), 3, "a second short of its minute");
        tokio::time::sleep(Duration::from_secs(2)).await;
        hours.slot("kind-b", "/daemonsets");
        assert_eq!(held(&hours), 2, "the list read a minute ago is gone");
    }
}
