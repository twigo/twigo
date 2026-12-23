//! What the last hour wrote into a scope's workloads (ARCHITECTURE 4.1): the managedFields of its
//! Deployments, StatefulSets and DaemonSets, listed in pages with no upstream and no watch, each
//! list until the cluster answers it, an answer kept for a minute however often the home shows,
//! and folded with the causes and the ReplicaSets that the item reads.

use std::collections::{HashMap, HashSet};
use std::future::pending;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use jiff::{SignedDuration, Timestamp};
use tokio::time::{Instant, sleep_until};
use twigo_cache::hub::{Hub, refusal_pause};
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

/// How long a context's writes stay as they were read.
const EVERY: Duration = Duration::from_secs(60);

/// How long after a write the controller may take to make the ReplicaSet that it asks for.
const RIGHT_AFTER: SignedDuration = SignedDuration::from_secs(30);

const KINDS: [&Kind; 3] = [&DEPLOYMENTS, &STATEFUL_SETS, &DAEMON_SETS];

#[derive(Debug, Clone)]
pub(super) struct Item {
    kind: &'static Kind,
    namespace: Option<Box<str>>,
    name: Box<str>,
    uid: Box<str>,
    at: Timestamp,
    /// When it turns an hour old, as a timer reads it: the wall clock is read once, as the list arrives.
    until: Instant,
    manager: String,
    template: bool,
}

type Read = Result<Arc<[Item]>, IpcError>;

/// What the cluster last answered each list, by context and path.
#[derive(Default)]
pub(crate) struct Hours {
    /// A list's slot is held through its read, so that two items open at once read it once, and
    /// reads that an item's end cuts short leave the lists that were answered.
    lists: Mutex<HashMap<(String, String), Slot>>,
}

struct Held {
    until: Instant,
    read: Read,
}

type Slot = Arc<tokio::sync::Mutex<Option<Held>>>;

impl Hours {
    /// The writes of the list at `path`: what the cluster answered a read that began within the
    /// last minute, else what it answers now, with `kept` for the credential alone that the
    /// context keeps.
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
        let began = Instant::now();
        if let Some(held) = held.as_ref().filter(|held| began < held.until) {
            return held.read.clone();
        }
        let read = read_list(hub, context, kind, path, kept).await;
        *held = answered(&read).then(|| Held {
            until: began + EVERY,
            read: read.clone(),
        });
        read
    }

    /// The slot of a list, which lets go of those whose minute has passed.
    fn slot(&self, context: &str, path: &str) -> Slot {
        let now = Instant::now();
        let mut lists = self.lists.lock().expect("hours lock");
        lists.retain(|_, slot| {
            slot.try_lock().map_or(true, |held| {
                held.as_ref().is_none_or(|held| now < held.until)
            })
        });
        Arc::clone(
            lists
                .entry((context.to_owned(), path.to_owned()))
                .or_default(),
        )
    }
}

/// Whether the cluster answered a list, with its objects or RBAC's no.
fn answered<T>(read: &Result<T, IpcError>) -> bool {
    read.as_ref()
        .err()
        .is_none_or(|error| errors::class(error.code) == Class::Forbidden)
}

async fn read_list(hub: &Hub, context: &str, kind: &'static Kind, path: &str, kept: bool) -> Read {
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
    let (now, since) = (Timestamp::now(), Instant::now());
    let mut items = Vec::new();
    for object in read.items {
        for write in object.writes {
            let Some(at) = write.time else { continue };
            let left = at
                .checked_add(HOUR)
                .ok()
                .and_then(|end| Duration::try_from(end.duration_since(now)).ok())
                .unwrap_or_default();
            items.push(Item {
                kind,
                namespace: object.namespace.clone(),
                name: object.name.clone(),
                uid: object.uid.clone(),
                at,
                until: since + left,
                manager: write.manager,
                template: write.template,
            });
        }
    }
    Ok(items.into())
}

/// What an open attention says of the writes: what its lists found, each read until the cluster
/// answers it, folded with the causes and the ReplicaSets.
pub(super) struct Recent {
    asked: Arc<Asked>,
    /// What came of each of its lists, in their order; none where it was not tried.
    came: Vec<Option<Result<(), IpcError>>>,
    /// What the lists that were read found, the newest write first.
    items: Vec<Item>,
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

enum Reads {
    /// Lists by their place, which the item polls.
    UnderWay(BoxFuture<'static, Vec<(usize, Read)>>),
    /// The lists that the cluster did not answer are read again then.
    Due(Instant),
    Done,
}

impl Recent {
    /// The writes of the kinds of [`KINDS`] in `namespaces`, or in all where they name none.
    pub(super) fn new(kept: Arc<Kept>, hub: Hub, context: String, namespaces: Vec<String>) -> Self {
        let scopes: Vec<Scope> = if namespaces.is_empty() {
            vec![Scope::Cluster]
        } else {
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
            came: vec![None; lists.len()],
            asked: Arc::new(Asked {
                kept,
                hub,
                context,
                lists,
            }),
            items: Vec::new(),
            reads: Reads::Done,
            fresh: false,
            shown: Changes::Reading,
        };
        recent.read(false);
        recent
    }

    fn unanswered(&self) -> impl Iterator<Item = usize> {
        self.came
            .iter()
            .enumerate()
            .filter(|(_, came)| !came.as_ref().is_some_and(answered))
            .map(|(at, _)| at)
    }

    /// Reads the lists that are left, one after another; a credential that failed for one is not
    /// tried for those after it.
    fn read(&mut self, kept: bool) {
        let asked = Arc::clone(&self.asked);
        let left: Vec<usize> = self.unanswered().collect();
        let reads = async move {
            let (hub, context) = (&asked.hub, &asked.context);
            let mut reads = Vec::new();
            for at in left {
                let (kind, path) = &asked.lists[at];
                let read = asked.kept.hours.list(hub, context, kind, path, kept).await;
                let class = read.as_ref().err().map(|error| errors::class(error.code));
                reads.push((at, read));
                if matches!(class, Some(Class::Credential { .. })) {
                    break;
                }
            }
            reads
        };
        self.reads = Reads::UnderWay(reads.boxed());
    }

    fn take(&mut self, reads: Vec<(usize, Read)>) {
        for (at, read) in reads {
            match read {
                Ok(writes) => {
                    self.items.extend(writes.iter().cloned());
                    self.came[at] = Some(Ok(()));
                }
                // It does not say why none is kept, as the error before it does.
                Err(error) if error.code == ErrorCode::CredentialsNotKept => {}
                Err(error) => self.came[at] = Some(Err(error)),
            }
        }
        self.items
            .sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.uid.cmp(&b.uid)));
        self.reads = if self.unanswered().next().is_some() {
            Reads::Due(Instant::now() + refusal_pause())
        } else {
            Reads::Done
        };
        self.fresh = true;
    }

    /// Reads the lists that are left at once, since the cluster answers again.
    pub(super) fn due(&mut self) {
        if let Reads::Due(due) = &mut self.reads {
            *due = Instant::now();
        }
    }

    /// Completes once reads have ended, and when a write that they found turns an hour old, which
    /// a later [`Recent::fold`] shows; pending while neither is to come.
    pub(super) async fn arrive(&mut self) {
        loop {
            let now = Instant::now();
            let until = self.items.iter().map(|item| item.until);
            let next = until.filter(|until| *until > now).min();
            let turns = async {
                match next {
                    Some(next) => sleep_until(next).await,
                    None => pending().await,
                }
            };
            let reads = async {
                match &mut self.reads {
                    Reads::UnderWay(reads) => Some(reads.await),
                    Reads::Due(due) => {
                        sleep_until(*due).await;
                        None
                    }
                    Reads::Done => pending().await,
                }
            };
            tokio::select! {
                reads = reads => match reads {
                    Some(reads) => return self.take(reads),
                    None => self.read(true),
                },
                () = turns => {
                    self.fresh = true;
                    return;
                }
            }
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
        let mut came = self.came.iter().flatten();
        let refused = came.clone().find_map(|came| came.as_ref().err()).cloned();
        self.shown = match refused {
            _ if came.any(Result::is_ok) => {
                fold(&self.items, refused, owners, started, Instant::now())
            }
            Some(error) => Changes::Refused { error },
            None => Changes::Reading,
        };
    }
}

/// The newest [`MOST`] writes of the last hour and, for each cause, the latest write to its
/// workload at or before its start, the newest first.
fn fold(
    items: &[Item],
    refused: Option<IpcError>,
    owners: &Owners,
    started: &HashMap<Box<str>, Timestamp>,
    now: Instant,
) -> Changes {
    let items: Vec<&Item> = items.iter().filter(|item| item.until > now).collect();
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
        *hours.slot("kind-a", "/deployments").lock().await = Some(Held {
            until: Instant::now() + EVERY,
            read: Ok(Arc::from([])),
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
