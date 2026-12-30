//! A view's subscription: the parts it reads, one per upstream, and what changed in their rows.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use futures::FutureExt;
use futures::future::{BoxFuture, select_all};
use tokio::sync::watch;
use tokio::time::Instant;
use twigo_ipc::{self as ipc, IpcError, PartState, Parts, ViewState};
use twigo_kinds::Scope;
use twigo_kube::client::Cluster;

use super::access::Unsettled;
use super::registry::{Guard, Spawn};
use super::{Hub, Key, Query, STALE_FOR, failed};
use crate::store::{Drained, Feed, Item, RowKey};
use crate::table::{Column, Row};
use crate::upstream::{Look, Upstream};

pub(super) struct Part<T> {
    pub(super) upstream: Arc<Upstream<T>>,
    /// The namespaces a cluster-wide upstream serves this subscription.
    pub(super) filter: Option<Arc<HashSet<String>>>,
    /// What changed in the upstream's store since [`Subscription::drain`].
    pub(super) feed: Feed,
    pub(super) guard: Guard,
    /// Its rows are in what the subscription drains, as of its last read.
    pub(super) showing: bool,
}

impl<T> Part<T> {
    fn borrowed_from(&self, key: &Key) -> bool {
        matches!(&self.guard, Guard::Borrow { key: borrowed, .. } if borrowed == key)
    }

    /// What the part reads, as a list names it.
    fn scope(&self) -> ipc::Part {
        let (Guard::Hold { key, .. } | Guard::Borrow { key, .. }) = &self.guard;
        match &key.scope {
            Scope::Cluster => ipc::Part::Cluster,
            Scope::Namespace(name) => ipc::Part::Namespace { name: name.clone() },
        }
    }
}

impl<T: Item> Part<T> {
    fn serves(&self, item: &T) -> bool {
        match &self.filter {
            Some(namespaces) => item
                .meta()
                .namespace
                .as_deref()
                .is_some_and(|namespace| namespaces.contains(namespace)),
            None => true,
        }
    }

    fn items(&self) -> Vec<Arc<T>> {
        self.upstream.store.items(|item| self.serves(item))
    }
}

/// What changed in a subscription's rows since it was last drained.
pub enum Delta<T> {
    /// Every row, which replaces what the reader holds, and the columns of
    /// a Table upstream: the first drain, and the one after a relist, new
    /// columns, new parts, or a part that starts or stops showing.
    Reset {
        rows: Vec<Arc<T>>,
        columns: Option<Arc<[Column]>>,
    },
    Changed {
        upserted: Vec<Arc<T>>,
        /// Rows gone, and rows of namespaces the subscription does not
        /// show, which it never held.
        removed: Vec<RowKey>,
    },
}

impl<T> Delta<T> {
    pub(crate) fn is_empty(&self) -> bool {
        matches!(self, Delta::Changed { upserted, removed }
            if upserted.is_empty() && removed.is_empty())
    }
}

/// What a list reads of its subscription at one moment.
pub struct Shown<T> {
    pub delta: Delta<T>,
    /// As [`ListBatch::status`](ipc::ListBatch::status) says.
    pub status: ViewState,
    pub parts: Parts,
    /// As [`Look::rejected`] says, of any part.
    pub rejected: bool,
}

impl<T> Shown<T> {
    /// Every part has listed or been refused, so nothing more is on its way: the rows show and
    /// no part that is yet to list is left, or the whole list is refused.
    pub fn settled(&self) -> bool {
        failed(&self.status)
            || (matches!(
                self.status,
                ViewState::Ready | ViewState::Relisting | ViewState::Stale { .. }
            ) && self
                .parts
                .unready
                .iter()
                .all(|part| part.shown || failed(&part.state)))
    }
}

/// A view's subscription: the upstreams its namespaces need, whose rows
/// it reads as one.
pub struct Subscription<T> {
    pub(super) inner: Arc<SubscriptionInner<T>>,
    seen: Seen,
}

pub(super) struct SubscriptionInner<T> {
    key: Key,
    pub(super) namespaces: Vec<String>,
    /// For all namespaces settled on parts per namespace, how many of the
    /// cluster's namespaces they leave out; none otherwise, the cluster part
    /// included.
    omitted: Mutex<Option<u32>>,
    /// What the subscription says while it has no part: `connecting`, or the
    /// error of what its settling waits on.
    waiting: Mutex<ViewState>,
    parts: Mutex<Vec<Part<T>>>,
    /// Counts the times the parts changed.
    swapped: watch::Sender<u64>,
}

/// What [`Subscription::changed`] has seen of each part.
struct Seen {
    swapped: watch::Receiver<u64>,
    parts: Vec<(watch::Receiver<ViewState>, watch::Receiver<u64>)>,
}

impl<T: Item> Subscription<T> {
    pub(super) fn new(key: Key, namespaces: &[String]) -> Self {
        let swapped = watch::Sender::new(0);
        Self {
            seen: Seen {
                swapped: swapped.subscribe(),
                parts: Vec::new(),
            },
            inner: Arc::new(SubscriptionInner {
                key,
                namespaces: namespaces.to_vec(),
                omitted: Mutex::new(None),
                waiting: Mutex::new(ViewState::Connecting { cause: None }),
                parts: Mutex::default(),
                swapped,
            }),
        }
    }

    /// It reads parts per namespace, the namespaces that all of them came to
    /// for a person who may not list the resource cluster-wide.
    pub fn resolved(&self) -> bool {
        self.inner.omitted().is_some()
    }

    pub(super) fn set_parts(&mut self, parts: Vec<Part<T>>) {
        self.inner.set_parts(parts);
        self.mark_seen();
    }

    /// Marks the parts as they are now as seen, so what its reader finds in place when it
    /// starts is no change.
    pub(super) fn mark_seen(&mut self) {
        self.seen.refresh(&self.inner);
    }

    /// The state of the subscription: its least ready part's, or what it
    /// waits on while it has none, as all namespaces have until what they read
    /// is settled. It says that the credentials were rejected whatever was
    /// listed before.
    pub fn state(&self) -> ViewState {
        self.combined(|upstream| upstream.current())
    }

    /// [`Subscription::state`] for a person who looks at the rows: each part
    /// as [`Subscription::drain_shown`] says it.
    pub fn shown_state(&self) -> ViewState {
        self.combined(|upstream| upstream.look().state)
    }

    fn combined(&self, state: impl Fn(&Upstream<T>) -> ViewState) -> ViewState {
        let parts = self.inner.parts();
        if parts.is_empty() {
            return self.inner.waiting();
        }
        combine(parts.iter().map(|part| state(&part.upstream)))
    }

    /// Every part has held a whole list of the cluster it reaches since it
    /// started, so the rows are all there, if maybe stale.
    pub fn listed(&self) -> bool {
        let parts = self.inner.parts();
        !parts.is_empty() && parts.iter().all(|part| part.upstream.listed())
    }

    /// [`Subscription::listed`], and the cluster it reaches is `cluster`: a
    /// context may come to reach another while something waits on its rows.
    pub fn listed_in(&self, cluster: &Cluster) -> bool {
        let parts = self.inner.parts();
        !parts.is_empty() && parts.iter().all(|part| part.upstream.listed_in(cluster))
    }

    /// The cluster its first part's clients reached last, none before the
    /// first: its context's.
    pub fn cluster(&self) -> Option<Cluster> {
        self.inner.parts().first()?.upstream.cluster()
    }

    /// Its rows once every part has listed them, if maybe stale since, or
    /// the state that refuses them. It reads [`Subscription::state`], where
    /// one part's wait outranks another's `stale`. It counts the time that
    /// state is `stale` from this call on, and gives up with it once the
    /// count reaches two of the longest backoffs. The count pauses while the
    /// state is `queued`, or `connecting` with a cause, which is also the
    /// state of a list whose namespaces are still being settled after a
    /// failed review. Any other state starts the count again.
    pub async fn whole(&mut self) -> Result<Vec<Arc<T>>, ViewState> {
        let mut failing = Duration::ZERO;
        loop {
            match self.state() {
                state if failed(&state) => return Err(state),
                _ if self.listed() => return Ok(self.items()),
                stale @ ViewState::Stale { .. } if failing >= STALE_FOR => return Err(stale),
                ViewState::Stale { .. } => {
                    let since = Instant::now();
                    let _ = tokio::time::timeout(STALE_FOR - failing, self.changed()).await;
                    failing += since.elapsed();
                }
                ViewState::Connecting { cause: Some(_) } | ViewState::Queued => {
                    self.changed().await;
                }
                _ => {
                    failing = Duration::ZERO;
                    self.changed().await;
                }
            }
        }
    }

    /// Its rows, from every part.
    pub fn items(&self) -> Vec<Arc<T>> {
        self.inner.parts().iter().flat_map(Part::items).collect()
    }

    /// The rows of the parts that showed at the last [`drain_shown`](Self::drain_shown).
    pub fn shown_items(&self) -> Vec<Arc<T>> {
        let parts = self.inner.parts();
        let showing = parts.iter().filter(|part| part.showing);
        showing.flat_map(Part::items).collect()
    }

    /// What changed in its rows since the last drain: each part's changes
    /// coalesced by key, or every row once any part was reset, as a new
    /// part always is. Each part's rows are read under its store's lock
    /// together with its feed, so the feed holds what the reader holds: a
    /// second read of the items would see changes the feed then drops.
    pub fn drain(&self) -> Delta<T> {
        drain_parts(&self.inner.parts(), false)
    }

    /// What a list reads: [`drain`](Self::drain) over the parts whose rows
    /// show, and the state and parts that say which these are. It looks at
    /// each part once, so what it returns agrees: a part's rows show once
    /// it has listed and while it is not refused, whatever the others are,
    /// and a part that starts or stops showing resets the drain. A part that
    /// has listed keeps its rows over rejected credentials, `stale` for that.
    /// With `all`, every row of the parts that show comes, as after a relist.
    pub fn drain_shown(&self, all: bool) -> Shown<T> {
        let mut parts = self.inner.parts();
        let looks: Vec<Look> = parts.iter().map(|part| part.upstream.look()).collect();
        let mut flipped = all;
        for (part, Look { shown, .. }) in parts.iter_mut().zip(&looks) {
            flipped |= part.showing != *shown;
            part.showing = *shown;
        }
        let rejected = looks.iter().any(|look| look.rejected);
        let delta = drain_parts(&parts, flipped);
        let (status, count) = if parts.is_empty() {
            (self.inner.waiting(), 1)
        } else {
            (
                status(&looks),
                u32::try_from(parts.len()).unwrap_or(u32::MAX),
            )
        };
        let unready = parts
            .iter()
            .zip(looks)
            .filter(|(_, look)| look.state != ViewState::Ready)
            .map(|(part, Look { state, shown, .. })| PartState {
                part: part.scope(),
                state,
                shown,
            })
            .collect();
        Shown {
            delta,
            status,
            parts: Parts {
                count,
                unready,
                omitted: self.inner.omitted().unwrap_or(0),
            },
            rejected,
        }
    }

    /// Waits for a change of its rows, its columns or its state.
    pub async fn changed(&mut self) {
        if self.seen.swapped.has_changed().unwrap_or(false) {
            self.seen.refresh(&self.inner);
            return;
        }
        let mut waits: Vec<BoxFuture<'_, ()>> = Vec::new();
        waits.push(
            async {
                if self.seen.swapped.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
            .boxed(),
        );
        for (state, version) in &mut self.seen.parts {
            waits.push(
                async {
                    tokio::select! {
                        changed = state.changed() => if changed.is_err() { std::future::pending::<()>().await },
                        changed = version.changed() => if changed.is_err() { std::future::pending::<()>().await },
                    }
                }
                .boxed(),
            );
        }
        select_all(waits).await;
        // A swap may be what woke it, and its parts' receivers are the old
        // ones until then.
        self.seen.refresh(&self.inner);
    }
}

impl Seen {
    /// Marks the parts as they are now as seen.
    fn refresh<T: Item>(&mut self, subscription: &SubscriptionInner<T>) {
        self.swapped.borrow_and_update();
        self.parts = subscription
            .parts()
            .iter()
            .map(|part| {
                let mut state = part.upstream.state();
                let mut version = part.upstream.store.version();
                state.borrow_and_update();
                version.borrow_and_update();
                (state, version)
            })
            .collect();
    }
}

impl<T: Item> Subscription<T> {
    /// The columns of a Table or Object upstream.
    pub fn columns(&self) -> Option<Arc<[Column]>> {
        let parts = self.inner.parts();
        parts.iter().find_map(|part| part.upstream.store.columns())
    }
}

impl<T> SubscriptionInner<T> {
    fn parts(&self) -> MutexGuard<'_, Vec<Part<T>>> {
        self.parts.lock().expect("subscription lock")
    }

    pub(super) fn filter(&self) -> Option<Arc<HashSet<String>>> {
        (!self.namespaces.is_empty()).then(|| Arc::new(self.namespaces.iter().cloned().collect()))
    }

    /// Puts `parts` in place and tells the reader that they changed.
    pub(super) fn set_parts(&self, parts: Vec<Part<T>>) {
        *self.parts() = parts;
        self.swapped.send_modify(|swaps| *swaps += 1);
    }

    fn omitted(&self) -> Option<u32> {
        *self.omitted.lock().expect("subscription lock")
    }

    fn waiting(&self) -> ViewState {
        self.waiting.lock().expect("subscription lock").clone()
    }

    fn wait(&self, state: ViewState) {
        let changed = {
            let mut waiting = self.waiting.lock().expect("subscription lock");
            std::mem::replace(&mut *waiting, state.clone()) != state
        };
        if changed {
            self.swapped.send_modify(|swaps| *swaps += 1);
        }
    }
}

/// What changed in the rows of the parts that show, or every one of their
/// rows if one was reset or `reset` says the parts changed.
fn drain_parts<T: Item>(parts: &[Part<T>], reset: bool) -> Delta<T> {
    let drained: Vec<_> = parts
        .iter()
        .map(|part| part.upstream.store.drain(&part.feed))
        .collect();
    if reset || drained.iter().any(|d| matches!(d, Drained::Reset { .. })) {
        let (mut rows, mut columns) = (Vec::new(), None);
        for (part, drained) in parts.iter().zip(drained) {
            if !part.showing {
                columns = columns.or_else(|| part.upstream.store.columns());
                continue;
            }
            let drained = match drained {
                Drained::Changed(_) => part.upstream.store.reread(&part.feed),
                reset => reset,
            };
            let Drained::Reset {
                items,
                columns: read,
            } = drained
            else {
                unreachable!("a reread resets");
            };
            columns = columns.or(read);
            rows.extend(items.into_iter().filter(|item| part.serves(item)));
        }
        return Delta::Reset { rows, columns };
    }
    let (mut upserted, mut removed) = (Vec::new(), Vec::new());
    for (part, drained) in parts.iter().zip(drained) {
        let Drained::Changed(changes) = drained else {
            unreachable!("no part was reset");
        };
        if !part.showing {
            continue;
        }
        for (key, item) in changes {
            match item {
                Some(item) if part.serves(&item) => upserted.push(item),
                _ => removed.push(key),
            }
        }
    }
    Delta::Changed { upserted, removed }
}

/// Moves off the cluster-wide upstream of `from` to upstreams per
/// namespace, once those are listed; nothing if the subscription ends
/// first.
pub(super) async fn move_off<T: Item>(subscription: Weak<SubscriptionInner<T>>, hub: Hub, from: Key)
where
    Hub: Spawn<T>,
{
    let Some((parts, mut swapped)) = subscription.upgrade().map(|subscription| {
        let parts = hub.per_namespace(&subscription.key, &subscription.namespaces);
        (parts, subscription.swapped.subscribe())
    }) else {
        return;
    };
    let listed = async {
        for part in &parts {
            // A refusal moves it too: the cluster-wide upstream would show
            // what these may not list. Rejected credentials say nothing of
            // that, and a move would lose the rows. `listed` takes the
            // upstream's lock, which its updates hold while they send: never
            // read it while the state is borrowed.
            let mut state = part.upstream.state();
            loop {
                let refused = {
                    let state = state.borrow_and_update();
                    failed(&state) && *state != ViewState::Unauthorized
                };
                if refused || part.upstream.listed() {
                    break;
                }
                // Ends with the upstream, which the part holds.
                if state.changed().await.is_err() {
                    break;
                }
            }
        }
    };
    let ended = async { while swapped.changed().await.is_ok() {} };
    tokio::select! {
        () = listed => {}
        () = ended => return,
    }
    let Some(subscription) = subscription.upgrade() else {
        return;
    };
    let replaced = {
        let mut held = subscription.parts();
        let Some(at) = held.iter().position(|part| part.borrowed_from(&from)) else {
            return;
        };
        let replaced = held.remove(at);
        held.extend(parts);
        replaced
    };
    subscription.swapped.send_modify(|swaps| *swaps += 1);
    drop(replaced);
}

/// The seam of a list's settling, as `TWIGO_PANIC` names it.
const ITEM: &str = "list settle";

/// Settles what a subscription to all namespaces, or to several, reads, and nothing if the
/// subscription ends first. What all namespaces wait on and does not answer is tried again
/// with the hub's backoff, and once the cluster takes the credentials it rejected, the
/// subscription saying what it waits on meanwhile; a panic ends it with what it waits on
/// `internal.panic`.
pub(super) async fn settle(
    subscription: Weak<SubscriptionInner<Row>>,
    hub: Hub,
    query: Query,
    key: Key,
) {
    let panicked = subscription.clone();
    if twigo_panic::contain(ITEM, settling(subscription, hub, query, key))
        .await
        .is_err()
        && let Some(subscription) = panicked.upgrade()
    {
        subscription.wait(ViewState::Error {
            error: IpcError::panicked("this list"),
        });
    }
}

async fn settling(subscription: Weak<SubscriptionInner<Row>>, hub: Hub, query: Query, key: Key) {
    if !query.namespaces.is_empty() {
        // Clients that cannot be had, and a review that fails, are no yes: the list borrows a
        // running or lingering cluster-wide upstream, else reads the namespaces one by one.
        let cluster_wide = match hub.share(&query.context).await {
            Ok(share) if query.namespaces.len() > share => hub.may_list(&query).await,
            _ => false,
        };
        if let Some(subscription) = subscription.upgrade() {
            hub.place(&key, &subscription, cluster_wide);
        }
        return;
    }
    let Some(mut swapped) = subscription.upgrade().map(|held| held.swapped.subscribe()) else {
        return;
    };
    let ended = async { while swapped.changed().await.is_ok() {} };
    let mut told = None;
    let hold = || (vec![hub.hold(&key, None)], None);
    let mut reads_held = false;
    let resolved = hub.resolved(&query, |unsettled| {
        let waiting = match unsettled {
            Unsettled::Waits(waiting) => waiting,
            Unsettled::Held => {
                if !std::mem::replace(&mut reads_held, true)
                    && let Some(subscription) = subscription.upgrade()
                {
                    subscription.set_parts(hold().0);
                }
                return;
            }
        };
        if let ViewState::Error { error } = &waiting
            && told.as_ref() != Some(error)
        {
            tracing::warn!(context = %query.context, code = %error.code, "a list cannot get its context's clients");
            told = Some(error.clone());
        }
        if let Some(subscription) = subscription.upgrade() {
            subscription.wait(waiting);
        }
    });
    let resolved = tokio::select! {
        resolved = resolved => resolved,
        () = ended => return,
    };
    let Some(subscription) = subscription.upgrade() else {
        return;
    };
    let (parts, omitted) = if resolved.allowed.is_empty() {
        if reads_held {
            return;
        }
        hold()
    } else {
        (
            hub.per_namespace(&key, &resolved.allowed),
            Some(resolved.omitted),
        )
    };
    *subscription.omitted.lock().expect("subscription lock") = omitted;
    subscription.set_parts(parts);
}

/// The state of a list from its parts' states and whether each one's rows
/// show, as [`ListBatch::status`](ipc::ListBatch::status) says.
pub(super) fn status(looks: &[Look]) -> ViewState {
    let (shown, unshown): (Vec<_>, Vec<_>) = looks.iter().partition(|look| look.shown);
    if !shown.is_empty() {
        return combine(shown.into_iter().map(|look| match &look.state {
            ViewState::Queued => ViewState::Stale { cause: None },
            state => state.clone(),
        }));
    }
    let (refused, on_their_way): (Vec<_>, Vec<_>) = unshown
        .into_iter()
        .map(|look| look.state.clone())
        .partition(failed);
    if on_their_way.is_empty() {
        return combine(refused.into_iter());
    }
    combine(on_their_way.into_iter().map(|state| match state {
        ViewState::Stale { cause } => ViewState::Connecting { cause },
        state => state,
    }))
}

/// The least ready of `states`, the counts of syncing ones added up: of a
/// subscription's parts when it needs all of them, or of the subscriptions
/// an object reads together. A list says each part's state apart
/// ([`Subscription::drain_shown`]).
pub fn combine(states: impl Iterator<Item = ViewState>) -> ViewState {
    let rank = |state: &ViewState| match state {
        ViewState::Ready => 0,
        ViewState::Stale { .. } => 1,
        ViewState::Relisting => 2,
        ViewState::Syncing { .. } => 3,
        ViewState::Connecting { .. } => 4,
        ViewState::Queued => 5,
        ViewState::Forbidden { .. } => 6,
        ViewState::Unauthorized => 7,
        ViewState::Error { .. } => 8,
    };
    let mut worst = ViewState::Ready;
    let mut loaded = 0u32;
    for state in states {
        if let ViewState::Syncing { loaded: some } = state {
            loaded = loaded.saturating_add(some);
        }
        if rank(&state) > rank(&worst) {
            worst = state;
        }
    }
    match worst {
        ViewState::Syncing { .. } => ViewState::Syncing { loaded },
        worst => worst,
    }
}
