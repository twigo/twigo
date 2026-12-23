//! What the last hour wrote into a scope's workloads (ARCHITECTURE 4.1): the managedFields of its
//! Deployments, StatefulSets and DaemonSets, read once in pages with no upstream and no watch, each
//! list at most once a minute however often the home shows, and folded with the causes and the
//! ReplicaSets that the item reads.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use jiff::{SignedDuration, Timestamp};
use tokio::time::{Instant, sleep_until};
use twigo_cache::hub::{ConnectError, Hub};
use twigo_cache::once;
use twigo_cache::owners::Owners;
use twigo_cache::request::{Collection, Format, Selectors};
use twigo_cache::writes::{HOUR, WriteDecoder};
use twigo_ipc::{Change, Changes, IpcError};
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

/// What a read of a scope found: its writes, and the first refusal of a list that was left out.
#[derive(Clone)]
pub(super) struct Found {
    items: Arc<[Item]>,
    refused: Option<IpcError>,
}

/// What each list's last read found, by context and path, the newest write first.
#[derive(Default)]
pub(crate) struct Hours {
    /// A list's slot is held through its read, so that two items open at once read it once, and
    /// a read that an item's end cuts short leaves the lists it had read.
    lists: Mutex<HashMap<(String, String), Slot>>,
}

struct Held {
    until: Instant,
    read: Read,
}

type Slot = Arc<tokio::sync::Mutex<Option<Held>>>;

impl Hours {
    /// The writes of `namespaces` of `context`, each list read where its last answered read began
    /// more than a minute ago or none was answered, of the kinds of [`KINDS`], a namespace after
    /// another where the scope names some, the newest first. What a list refused is left out while
    /// another's was read, and a credential that failed for one is not tried for the rest.
    pub(super) async fn of(
        &self,
        hub: &Hub,
        context: &str,
        namespaces: &[String],
    ) -> Result<Found, IpcError> {
        let scopes: Vec<Scope> = if namespaces.is_empty() {
            vec![Scope::Cluster]
        } else {
            namespaces.iter().cloned().map(Scope::Namespace).collect()
        };
        let mut items = Vec::new();
        let mut listed = false;
        let mut refused = None;
        'lists: for kind in KINDS {
            for scope in &scopes {
                match self
                    .list(hub, context, kind, &kind.resource().path(scope))
                    .await
                {
                    Ok(writes) => {
                        listed = true;
                        items.extend(writes.iter().cloned());
                    }
                    Err(error) => {
                        let class = errors::class(error.code);
                        refused = refused.or(Some(error));
                        if matches!(class, Class::Credential { .. }) {
                            break 'lists;
                        }
                    }
                }
            }
        }
        match refused {
            Some(error) if !listed => Err(error),
            refused => {
                items.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.uid.cmp(&b.uid)));
                Ok(Found {
                    items: items.into(),
                    refused,
                })
            }
        }
    }

    async fn list(&self, hub: &Hub, context: &str, kind: &'static Kind, path: &str) -> Read {
        let slot = self.slot(context, path);
        let mut held = slot.lock().await;
        let began = Instant::now();
        if let Some(held) = held.as_ref().filter(|held| began < held.until) {
            return held.read.clone();
        }
        let read = read_list(hub, context, kind, path).await;
        let answered = !matches!(&read, Err(error) if unanswered(error));
        *held = answered.then(|| Held {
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

/// Whether a list failed for want of an answer, which RBAC's no is.
fn unanswered(error: &IpcError) -> bool {
    errors::class(error.code) != Class::Forbidden
}

async fn read_list(hub: &Hub, context: &str, kind: &'static Kind, path: &str) -> Read {
    let clients = hub
        .clients(context)
        .await
        .map_err(ConnectError::into_error)?;
    let collection = Collection {
        path,
        format: Format::Metadata,
        selectors: Selectors::NONE,
    };
    let read = once::paged_in(&clients, &collection, &mut WriteDecoder, usize::MAX, &Pool).await?;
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

/// What an open attention says of the writes: its read, which the item polls, and the fold of what
/// the read found with the causes and the ReplicaSets.
pub(super) struct Recent {
    read: Box<dyn Fn() -> Answer + Send>,
    writes: Writes,
    fresh: bool,
    shown: Changes,
}

type Answer = BoxFuture<'static, Result<Found, IpcError>>;

enum Writes {
    Reading(Answer),
    Read(Result<Found, IpcError>),
}

impl Recent {
    pub(super) fn new(kept: Arc<Kept>, hub: Hub, context: String, namespaces: Vec<String>) -> Self {
        let asked = Arc::new((kept, hub, context, namespaces));
        let read = move || {
            let asked = Arc::clone(&asked);
            async move {
                let (kept, hub, context, namespaces) = &*asked;
                kept.hours.of(hub, context, namespaces).await
            }
            .boxed()
        };
        Self {
            writes: Writes::Reading(read()),
            read: Box::new(read),
            fresh: false,
            shown: Changes::Reading,
        }
    }

    /// Reads the writes again where no list was answered, now that the cluster answers.
    pub(super) fn answered(&mut self) {
        if matches!(&self.writes, Writes::Read(Err(error)) if unanswered(error)) {
            self.writes = Writes::Reading((self.read)());
            self.fresh = true;
        }
    }

    /// Completes once the read has answered, and again when a write that it found turns an hour
    /// old, which a later [`Recent::fold`] shows; pending while neither is to come.
    pub(super) async fn arrive(&mut self) {
        if let Writes::Reading(reading) = &mut self.writes {
            self.writes = Writes::Read(reading.await);
            self.fresh = true;
            return;
        }
        let now = Instant::now();
        let next = match &self.writes {
            Writes::Read(Ok(found)) => found
                .items
                .iter()
                .map(|item| item.until)
                .filter(|at| *at > now)
                .min(),
            _ => None,
        };
        match next {
            Some(at) => {
                sleep_until(at).await;
                self.fresh = true;
            }
            None => std::future::pending().await,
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
        self.shown = match &self.writes {
            Writes::Reading(_) => Changes::Reading,
            Writes::Read(Err(error)) => Changes::Refused {
                error: error.clone(),
            },
            Writes::Read(Ok(found)) => fold(found, owners, started, Instant::now()),
        };
    }
}

/// The newest [`MOST`] writes of the last hour and, for each cause, the latest write to its
/// workload at or before its start, the newest first.
fn fold(
    found: &Found,
    owners: &Owners,
    started: &HashMap<Box<str>, Timestamp>,
    now: Instant,
) -> Changes {
    let items: Vec<&Item> = found.items.iter().filter(|item| item.until > now).collect();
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
        refused: found.refused.clone(),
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
