//! The registry of upstreams: which are running and who holds them, how they linger, which goes
//! at once while nobody shows it and its request waits for the stream counter, and which is
//! evicted for a watch that waits for the budget.

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, MutexGuard, Weak};

use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::task::AbortOnDropHandle;
use twigo_ipc::ViewState;
use twigo_kinds::Scope;

use super::subscription::{Part, SubscriptionInner, move_off};
use super::{ContextName, Hub, Inner, Key, LINGER, Query, failed};
use crate::decode::Decode;
use crate::meta::MetaDecoder;
use crate::object::{Object, ObjectDecoder};
use crate::request::Format;
use crate::store::Item;
use crate::table::{Row, TableDecoder};
use crate::upstream::{self, Env, Look, Upstream, Wait};

#[derive(Default)]
pub(super) struct Registry {
    pub(super) entries: HashMap<Key, Entry>,
    next_borrower: u64,
    /// Numbers every linger, so the timer of one that ended does nothing,
    /// in this entry or in one created for the same key since.
    next_linger: u64,
    /// Numbers every run, so what an aborted one says when it goes is not
    /// taken for its successor's.
    next_run: u64,
}

impl Registry {
    fn take(&mut self, key: &Key) {
        self.entries.remove(key);
    }
}

pub(super) struct Entry {
    upstream: Arc<dyn Running>,
    state: watch::Receiver<ViewState>,
    task: AbortOnDropHandle<()>,
    run: u64,
    subscribers: usize,
    /// Subscriptions it serves without being held, each told to move off
    /// once it has lingered.
    borrowers: HashMap<u64, Arc<dyn Fn() + Send + Sync>>,
    /// Since when nothing holds it.
    idle_since: Option<Instant>,
    linger: u64,
    /// It has lingered out while subscriptions borrowed it.
    expired: bool,
    /// What its run waits for in the context's stream counter.
    waits: Option<Waits>,
}

enum Waits {
    /// A watch of the budget, since `since`; `served` once an eviction was
    /// made for it.
    Watch { since: Instant, served: bool },
    /// A request slot for its list, which no eviction frees.
    Request,
}

impl Entry {
    fn failed(&self) -> bool {
        failed(&self.state.borrow())
    }

    /// Nothing shows it.
    fn idle(&self) -> bool {
        self.subscribers == 0 && self.borrowers.is_empty()
    }

    /// Evicting it frees a watch.
    fn evictable(&self) -> bool {
        self.idle() && self.upstream.watching()
    }

    pub(super) fn upstream<T: Item>(&self) -> Arc<Upstream<T>> {
        Arc::clone(&self.upstream)
            .into_any()
            .downcast::<Upstream<T>>()
            .expect("a key's form fixes its upstream's items")
    }
}

/// What the registry asks of an upstream, whatever its items.
trait Running: Send + Sync {
    fn watching(&self) -> bool;
    fn retry_now(&self);
    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync>;
}

impl<T: Item> Running for Upstream<T> {
    fn watching(&self) -> bool {
        Upstream::watching(self)
    }

    fn retry_now(&self) {
        Upstream::retry_now(self);
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }
}

impl Hub {
    /// The scope of the upstream behind each key held, for tests.
    #[cfg(test)]
    pub(super) fn scopes(&self) -> Vec<Scope> {
        let registry = self.inner.registry();
        let mut scopes: Vec<Scope> = registry
            .entries
            .keys()
            .map(|key| key.scope.clone())
            .collect();
        scopes.sort_by_key(|scope| format!("{scope:?}"));
        scopes
    }

    /// The subscriptions that hold the upstreams of a resource, by its
    /// plural, such as `events`, for tests of the hub's users.
    #[cfg(any(test, feature = "test-util"))]
    pub fn subscribers(&self, resource: &str) -> usize {
        self.inner
            .registry()
            .entries
            .iter()
            .filter(|(key, _)| key.resource.resource == resource)
            .map(|(_, entry)| entry.subscribers)
            .sum()
    }

    /// The upstreams of a resource, by its plural, which subscriptions of
    /// one key share, for tests of the hub's users.
    #[cfg(any(test, feature = "test-util"))]
    pub fn upstreams(&self, resource: &str) -> usize {
        self.inner
            .registry()
            .entries
            .keys()
            .filter(|key| key.resource.resource == resource)
            .count()
    }

    /// Asks the context's cluster again at once for each list that waits out a failure, for a
    /// person who does not wait.
    pub fn retry_now(&self, context: &str) {
        let context = ContextName::new(context);
        self.inner.cluster(&context).retry_now();
        let registry = self.inner.registry();
        for (key, entry) in &registry.entries {
            if key.context == context {
                entry.upstream.retry_now();
            }
        }
    }

    /// What a person sees of the cluster-wide upstream of `query`, if it shows them a whole list
    /// of `cluster`.
    pub(super) fn held(
        &self,
        query: &Query,
        cluster: &twigo_kube::client::Cluster,
    ) -> Option<Look> {
        let registry = self.inner.registry();
        let upstream = registry
            .entries
            .get(&Key::cluster_wide(query))?
            .upstream::<Row>();
        let look = upstream.listed_in(cluster).then(|| upstream.look())?;
        look.shown.then_some(look)
    }

    pub(super) fn per_namespace<T: Item>(&self, key: &Key, namespaces: &[String]) -> Vec<Part<T>>
    where
        Self: Spawn<T>,
    {
        namespaces
            .iter()
            .map(|namespace| self.hold(&key.with_scope(Scope::Namespace(namespace.clone())), None))
            .collect()
    }

    /// Holds the upstream of `key`, started if there is none or if its run
    /// ended, as a panic ends it.
    pub(super) fn hold<T: Item>(&self, key: &Key, filter: Option<Arc<HashSet<String>>>) -> Part<T>
    where
        Self: Spawn<T>,
    {
        let upstream = {
            let mut registry = self.inner.registry();
            registry.next_run += 1;
            let run = registry.next_run;
            match registry.entries.get_mut(key) {
                Some(entry) => {
                    entry.subscribers += 1;
                    entry.idle_since = None;
                    entry.expired = false;
                    let upstream = entry.upstream::<T>();
                    if upstream.ended() {
                        upstream.restart();
                        entry.run = run;
                        entry.task =
                            AbortOnDropHandle::new(self.spawn(key, Arc::clone(&upstream), run));
                    }
                    upstream.retry();
                    upstream
                }
                None => {
                    let upstream = Arc::new(Upstream::<T>::new());
                    let entry = Entry {
                        upstream: Arc::clone(&upstream) as Arc<dyn Running>,
                        state: upstream.state(),
                        task: AbortOnDropHandle::new(self.spawn(key, Arc::clone(&upstream), run)),
                        run,
                        subscribers: 1,
                        borrowers: HashMap::new(),
                        idle_since: None,
                        linger: 0,
                        expired: false,
                        waits: None,
                    };
                    registry.entries.insert(key.clone(), entry);
                    upstream
                }
            }
        };
        // Before the feed, which panics on a store a panic poisoned: the
        // guard then gives the count back as it unwinds.
        let guard = Guard::Hold {
            hub: Arc::downgrade(&self.inner),
            key: key.clone(),
        };
        Part {
            feed: upstream.store.feed(),
            upstream,
            filter,
            guard,
            showing: true,
        }
    }

    /// Puts in place the parts of a subscription to its namespaces: the
    /// cluster-wide upstream's where `cluster_wide`, which a resource with no
    /// namespaces always is; else the running cluster-wide upstream's, which
    /// serves it without being held, if there is one, or one per namespace.
    pub(super) fn place(
        &self,
        key: &Key,
        subscription: &Arc<SubscriptionInner<Row>>,
        cluster_wide: bool,
    ) {
        if cluster_wide {
            subscription.set_parts(vec![self.hold(key, subscription.filter())]);
        } else if let Some(part) = self.borrow(key, subscription) {
            subscription.set_parts(vec![part]);
            // It may have lingered out before the part was in place.
            if self.inner.expired(key) {
                let moving = Arc::downgrade(subscription);
                #[expect(
                    clippy::disallowed_methods,
                    reason = "uncontained: a panic leaves the list on the cluster-wide upstream it should have left, which stays open as long as the list lives, with every namespace's rows and one of the context's watches, while the list's rows keep changing; only the log shows it"
                )]
                tokio::spawn(move_off(moving, self.clone(), key.clone()));
            }
        } else {
            subscription.set_parts(self.per_namespace(key, &subscription.namespaces));
        }
    }

    /// A part served by the running cluster-wide upstream of `key`, if
    /// there is one that has not failed or lingered out.
    fn borrow<T: Item>(
        &self,
        key: &Key,
        subscription: &Arc<SubscriptionInner<T>>,
    ) -> Option<Part<T>>
    where
        Self: Spawn<T>,
    {
        let mut registry = self.inner.registry();
        let id = registry.next_borrower;
        let entry = registry
            .entries
            .get_mut(key)
            .filter(|entry| !entry.failed() && !entry.expired)?;
        let upstream = entry.upstream::<T>();
        let moving = Arc::downgrade(subscription);
        let hub = Arc::downgrade(&self.inner);
        let from = key.clone();
        entry.borrowers.insert(
            id,
            Arc::new(move || {
                if let Some(inner) = hub.upgrade() {
                    let hub = Hub { inner };
                    #[expect(clippy::disallowed_methods, reason = "uncontained: a panic leaves the list on the cluster-wide upstream it should have left, which stays open as long as the list lives, with every namespace's rows and one of the context's watches, while the list's rows keep changing; only the log shows it")]
                    tokio::spawn(move_off(moving.clone(), hub, from.clone()));
                }
            }),
        );
        registry.next_borrower += 1;
        drop(registry);
        Some(Part {
            feed: upstream.store.feed(),
            upstream,
            filter: subscription.filter(),
            guard: Guard::Borrow {
                hub: Arc::downgrade(&self.inner),
                key: key.clone(),
                id,
            },
            showing: true,
        })
    }
}

/// Starts the run of an upstream with the decoder of its items.
pub(super) trait Spawn<T> {
    fn spawn(&self, key: &Key, upstream: Arc<Upstream<T>>, run: u64) -> JoinHandle<()>;
}

impl Spawn<Row> for Hub {
    fn spawn(&self, key: &Key, upstream: Arc<Upstream<Row>>, run: u64) -> JoinHandle<()> {
        match key.format {
            Format::Table => {
                let numbered = twigo_kinds::by_plural(&key.resource.group, &key.resource.resource)
                    .is_some_and(twigo_kinds::Kind::numbered);
                let decoder = TableDecoder::new(&key.resource.name()).numbered(numbered);
                self.start(key, decoder, upstream, run)
            }
            Format::Metadata => self.start(key, MetaDecoder, upstream, run),
            Format::Object => unreachable!("an Object upstream keeps objects"),
            Format::Cells => unreachable!("no upstream reads cells alone"),
        }
    }
}

impl Spawn<Object> for Hub {
    fn spawn(&self, key: &Key, upstream: Arc<Upstream<Object>>, run: u64) -> JoinHandle<()> {
        self.start(key, ObjectDecoder::new(), upstream, run)
    }
}

impl Hub {
    #[expect(
        clippy::disallowed_methods,
        reason = "an item: `upstream::run` runs under contain, so a panic ends the upstream `Failed`, which its lists show; the entry's handle aborts it"
    )]
    fn start<D: Decode>(
        &self,
        key: &Key,
        decoder: D,
        upstream: Arc<Upstream<D::Item>>,
        run: u64,
    ) -> JoinHandle<()>
    where
        D::Item: Item,
    {
        let hub = Arc::downgrade(&self.inner);
        let waiting = key.clone();
        let env = Env {
            connect: Arc::clone(&self.inner.connect),
            clock: Arc::clone(&self.inner.clock),
            cluster: self.inner.cluster(&key.context),
            waiting: Arc::new(move |wait| {
                if let Some(hub) = hub.upgrade() {
                    hub.waiting(&waiting, run, wait);
                }
            }),
        };
        tokio::spawn(upstream::run(env, key.spec(), decoder, upstream))
    }
}

impl Inner {
    pub(super) fn registry(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().expect("hub lock")
    }

    pub(super) fn expired(&self, key: &Key) -> bool {
        self.registry()
            .entries
            .get(key)
            .is_some_and(|entry| entry.expired)
    }

    /// A request of `key`'s `run` waits for `wait`, or none once it stops
    /// waiting.
    fn waiting(&self, key: &Key, run: u64, wait: Option<Wait>) {
        let mut registry = self.registry();
        let Some(entry) = registry
            .entries
            .get_mut(key)
            .filter(|entry| entry.run == run)
        else {
            return;
        };
        entry.waits = wait.map(|wait| match wait {
            Wait::Watch => Waits::Watch {
                since: Instant::now(),
                served: false,
            },
            Wait::Request => Waits::Request,
        });
        if wait.is_none() {
            return;
        }
        if entry.idle() {
            // Nobody shows it: it would take a slot from one that is shown.
            registry.take(key);
        } else if wait == Some(Wait::Watch) {
            evict(&mut registry, &key.context);
        }
    }

    fn release(self: &Arc<Self>, key: &Key) {
        let mut registry = self.registry();
        registry.next_linger += 1;
        let linger = registry.next_linger;
        let Some(entry) = registry.entries.get_mut(key) else {
            return;
        };
        entry.subscribers -= 1;
        if entry.subscribers > 0 {
            return;
        }
        if entry.borrowers.is_empty() && entry.waits.is_some() {
            // Nobody shows it, and it would take the next free slot from one
            // that is shown.
            registry.take(key);
            return;
        }
        entry.idle_since = Some(Instant::now());
        entry.linger = linger;
        let hub = Arc::downgrade(self);
        let expiring = key.clone();
        #[expect(
            clippy::disallowed_methods,
            reason = "uncontained: a panic leaves an idle upstream lingering past its time, until `evict` takes it for a watch that waits for the budget, or a list takes it and lets it go, which starts a new linger; only the log shows it"
        )]
        tokio::spawn(async move {
            tokio::time::sleep(LINGER).await;
            if let Some(hub) = hub.upgrade() {
                hub.expire(&expiring, linger);
            }
        });
        make_way(&mut registry, key);
    }

    fn expire(&self, key: &Key, linger: u64) {
        let mut registry = self.registry();
        let Some(entry) = registry.entries.get_mut(key) else {
            return;
        };
        if entry.subscribers > 0 || entry.linger != linger {
            return;
        }
        if entry.borrowers.is_empty() {
            registry.take(key);
            return;
        }
        entry.expired = true;
        let moves: Vec<_> = entry.borrowers.values().cloned().collect();
        drop(registry);
        for move_off in moves {
            move_off();
        }
    }

    fn unborrow(&self, key: &Key, id: u64) {
        let mut registry = self.registry();
        let Some(entry) = registry.entries.get_mut(key) else {
            return;
        };
        entry.borrowers.remove(&id);
        if entry.idle() && (entry.expired || entry.waits.is_some()) {
            serve(&mut registry, &key.context, key);
            registry.take(key);
        } else {
            make_way(&mut registry, key);
        }
    }
}

/// For a watch of `context` that waits for the budget, removes the least
/// recently used idle upstream that holds a watch there.
fn evict(registry: &mut Registry, context: &ContextName) {
    let victim = registry
        .entries
        .iter()
        .filter(|(key, entry)| key.context == *context && entry.evictable())
        .min_by_key(|(_, entry)| entry.idle_since)
        .map(|(key, _)| key.clone());
    if let Some(victim) = victim {
        serve(registry, context, &victim);
        registry.take(&victim);
    }
}

/// An upstream that just went idle makes way for a watch of its context
/// that waits for the budget.
fn make_way(registry: &mut Registry, key: &Key) {
    let evictable = registry.entries.get(key).is_some_and(Entry::evictable);
    if evictable && serve(registry, &key.context, key) {
        registry.take(key);
    }
}

/// Marks the watch of `context` that has waited longest, and no eviction
/// served yet, as the one the watch `freed` holds goes to: the counter
/// admits waiters in order. Says whether one waits; nothing does if
/// `freed` holds no watch.
fn serve(registry: &mut Registry, context: &ContextName, freed: &Key) -> bool {
    if !registry
        .entries
        .get(freed)
        .is_some_and(|entry| entry.upstream.watching())
    {
        return false;
    }
    let first = registry
        .entries
        .iter_mut()
        .filter(|(key, _)| key.context == *context)
        .filter_map(|(_, entry)| match &mut entry.waits {
            Some(Waits::Watch {
                since,
                served: served @ false,
            }) => Some((*since, served)),
            _ => None,
        })
        .min_by_key(|(since, _)| *since);
    match first {
        Some((_, served)) => {
            *served = true;
            true
        }
        None => false,
    }
}

/// What a subscription's part holds of its upstream.
pub(super) enum Guard {
    Hold { hub: Weak<Inner>, key: Key },
    Borrow { hub: Weak<Inner>, key: Key, id: u64 },
}

impl Drop for Guard {
    fn drop(&mut self) {
        match self {
            Guard::Hold { hub, key } => {
                if let Some(hub) = hub.upgrade() {
                    hub.release(key);
                }
            }
            Guard::Borrow { hub, key, id } => {
                if let Some(hub) = hub.upgrade() {
                    hub.unborrow(key, *id);
                }
            }
        }
    }
}
