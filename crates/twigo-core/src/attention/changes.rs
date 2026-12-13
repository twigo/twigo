//! What the last hour wrote into a scope's workloads (ARCHITECTURE 4.1): the managedFields of its
//! Deployments, StatefulSets and DaemonSets, read once in pages with no upstream and no watch, at
//! most once a minute for a context however often the home shows, and folded with the causes and
//! the ReplicaSets that the item reads.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use jiff::{SignedDuration, Timestamp};
use tokio::time::Instant;
use twigo_cache::hub::{ConnectError, Hub};
use twigo_cache::once;
use twigo_cache::owners::{Owners, revision};
use twigo_cache::request::{Collection, Format, Selectors};
use twigo_cache::writes::WriteDecoder;
use twigo_ipc::{Change, Changes, IpcError};
use twigo_kinds::{DAEMON_SETS, DEPLOYMENTS, Kind, STATEFUL_SETS, Scope};

use super::causes::{MOST, reference};
use crate::trouble::Pool;

/// How long a context's writes stay as they were read.
const EVERY: Duration = Duration::from_secs(60);

/// How long after a write the controller may take to make the ReplicaSet that it asks for.
const RIGHT_AFTER: SignedDuration = SignedDuration::from_secs(30);

const KINDS: [Kind; 3] = [DEPLOYMENTS, STATEFUL_SETS, DAEMON_SETS];

/// A write of a workload, as the read found it.
#[derive(Debug)]
pub(super) struct Item {
    kind: Kind,
    namespace: Option<Box<str>>,
    name: Box<str>,
    uid: Box<str>,
    at: Timestamp,
    manager: String,
    template: bool,
}

type Read = Result<Arc<[Item]>, IpcError>;

/// What each context's last read found, the newest write first.
#[derive(Default)]
pub(crate) struct Hours {
    /// Held through a read, so that two items open at once read a context once.
    reading: tokio::sync::Mutex<()>,
    held: Mutex<HashMap<String, Held>>,
}

struct Held {
    namespaces: Vec<String>,
    /// When it may be read again: a minute after the read began.
    until: Instant,
    read: Read,
}

impl Hours {
    /// The writes of `namespaces` of `context`, read where the last read of the context was of
    /// other namespaces or began more than a minute ago.
    async fn of(&self, hub: &Hub, context: &str, namespaces: &[String]) -> Read {
        let _reading = self.reading.lock().await;
        let began = Instant::now();
        if let Some(held) = self
            .held
            .lock()
            .expect("hours lock")
            .get(context)
            .filter(|held| held.namespaces == namespaces && began < held.until)
        {
            return held.read.clone();
        }
        let read = read(hub, context, namespaces).await;
        self.held.lock().expect("hours lock").insert(
            context.to_owned(),
            Held {
                namespaces: namespaces.to_vec(),
                until: began + EVERY,
                read: read.clone(),
            },
        );
        read
    }
}

/// The writes of the last hour of every kind of [`KINDS`], a namespace after another where the scope
/// names some, the newest first. What a kind's list refused is left out while another's was read.
async fn read(hub: &Hub, context: &str, namespaces: &[String]) -> Read {
    let clients = hub
        .clients(context)
        .await
        .map_err(ConnectError::into_error)?;
    let scopes: Vec<Scope> = if namespaces.is_empty() {
        vec![Scope::Cluster]
    } else {
        namespaces.iter().cloned().map(Scope::Namespace).collect()
    };
    let mut items = Vec::new();
    let mut listed = false;
    let mut refused = None;
    for kind in KINDS {
        for scope in &scopes {
            let path = kind.resource().path(scope);
            let collection = Collection {
                path: &path,
                format: Format::Metadata,
                selectors: Selectors::NONE,
            };
            match once::paged_in(&clients, &collection, &mut WriteDecoder, usize::MAX, &Pool).await
            {
                Ok(read) => {
                    listed = true;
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
                }
                Err(error) => refused = refused.or(Some(error)),
            }
        }
    }
    match refused {
        Some(error) if !listed => Err(error),
        _ => {
            items.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.uid.cmp(&b.uid)));
            Ok(items.into())
        }
    }
}

/// What an open attention says of the writes: its read, which the item polls, and the fold of what
/// the read found with the causes and the ReplicaSets.
pub(super) struct Recent {
    reading: Option<BoxFuture<'static, Read>>,
    read: Option<Read>,
    fresh: bool,
    shown: Changes,
}

impl Recent {
    pub(super) fn new(
        hours: Arc<Hours>,
        hub: Hub,
        context: String,
        namespaces: Vec<String>,
    ) -> Self {
        Self {
            reading: Some(async move { hours.of(&hub, &context, &namespaces).await }.boxed()),
            read: None,
            fresh: false,
            shown: Changes::Reading,
        }
    }

    /// Completes once the read has answered, which a later [`Recent::fold`] shows; pending after.
    pub(super) async fn arrive(&mut self) {
        let Some(reading) = &mut self.reading else {
            return std::future::pending().await;
        };
        let read = reading.await;
        self.reading = None;
        self.read = Some(read);
        self.fresh = true;
    }

    /// Whether the read answered since the last call.
    pub(super) fn take_fresh(&mut self) -> bool {
        std::mem::take(&mut self.fresh)
    }

    pub(super) fn shown(&self) -> &Changes {
        &self.shown
    }

    /// Folds what was read with `owners`' ReplicaSets, which say what each write made, and the
    /// start of each cause, by the uid of its workload.
    pub(super) fn fold(&mut self, owners: &Owners, started: &HashMap<Box<str>, Timestamp>) {
        self.shown = match &self.read {
            None => Changes::Reading,
            Some(Err(error)) => Changes::Refused {
                error: error.clone(),
            },
            Some(Ok(items)) => fold(items, owners, started),
        };
    }
}

/// The newest [`MOST`] writes and, for each cause, the latest write to its workload at or before its
/// start, the newest first.
fn fold(items: &[Item], owners: &Owners, started: &HashMap<Box<str>, Timestamp>) -> Changes {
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
            workload: reference(item.kind, item.namespace.as_deref(), &item.name),
            revision: made(item, owners),
            manager: item.manager.clone(),
            at: item.at.to_string(),
            cause: before.contains(&at),
        })
        .collect();
    Changes::Read {
        total: u32::try_from(items.len()).unwrap_or(u32::MAX),
        writes,
    }
}

/// The revision of the first ReplicaSet of the Deployment that the controller made at or just
/// after a write that owns the template.
fn made(item: &Item, owners: &Owners) -> Option<u64> {
    if !item.template || item.kind != DEPLOYMENTS {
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
        .and_then(|(_, replica_set)| revision(replica_set))
}
