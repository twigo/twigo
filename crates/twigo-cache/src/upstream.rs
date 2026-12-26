//! One upstream's list and watch (ARCHITECTURE 3.2, 3.7): the initial list,
//! streamed where the server compresses streaming lists and in pages
//! elsewhere, then a watch resumed from its last `resourceVersion`, a relist
//! on `410 Gone`, a probe when it goes quiet, and a backoff after failures,
//! refusals included; rejected credentials wait until the cluster takes them.
//!
//! Each line of a watch is decoded and stored as it arrives, so a slow
//! reader never holds the connection back.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use backon::{BackoffBuilder, ExponentialBackoff, ExponentialBuilder};
use bytes::Bytes;
use futures::{AsyncBufRead, AsyncBufReadExt};
use http::header::ACCEPT_ENCODING;
use http::response::Parts;
use http::{HeaderMap, Request};
use http_body_util::BodyExt;
use jiff::Timestamp;
use kube::client::Body;
use tokio::sync::futures::Notified;
use tokio::sync::{Notify, watch};
use tokio::time::Instant;
use twigo_ipc::{ErrorCode, IpcError, ViewState};
use twigo_kube::client::{Build, Clients, InitialEvents, InitialSlot, Waiting, WatchConnection};
use twigo_kube::errors::{Class, classify};

use crate::cluster::{Cluster, REFUSED_FOR};
use crate::decode::{Decode, DecodeError, Event, Page};
use crate::encoding;
use crate::hub::ContextName;
use crate::rejected::Rejected;
use crate::request::{self, Collection, Format, Selectors, WatchFrom};
use crate::store::{Item, Items, Store};

/// Items per list page.
const LIMIT: u32 = 500;
/// kube's default for watches (`kube-core` 5.1, `params.rs`).
const TIMEOUT_SECONDS: u32 = 290;
/// The API server's watch cache sends a bookmark roughly every minute
/// (`cacheWatcher.nextBookmarkTime`, Kubernetes v1.37.0), so two missing
/// mean the watch has stalled.
pub(crate) const IDLE: Duration = Duration::from_secs(120);
/// The longest a streaming list goes without a line before its server is
/// asked whether it answers at all. The server sends its initial events back
/// to back, flushing whenever its queue is empty.
pub(crate) const INITIAL_IDLE: Duration = Duration::from_secs(30);
/// How long the probe's body has, from its headers on, to count as an
/// answer; client-go's ping timeout. A connection whose window unread streams
/// fill still gives headers and never a body. The headers are timed by the
/// client stack, which starts once a request slot admits the probe.
const PROBE: Duration = Duration::from_secs(15);
/// The longest an upstream waits after a failure before it tries again.
pub const RETRY_WITHIN: Duration = Duration::from_secs(5);
/// How often a resource the server cannot watch is listed again.
const POLL: Duration = Duration::from_secs(15);

/// Gets a context's clients, or says why the upstream cannot have them.
pub type Connect = Arc<
    dyn Fn(ContextName) -> futures::future::BoxFuture<'static, Result<Arc<Clients>, ConnectError>>
        + Send
        + Sync,
>;

/// Why a context's clients could not be had, with the class a reader
/// branches on: no request has left Twigo by then, so the cluster has refused
/// nothing, and a plugin that is not trusted yet is a `Credential` that
/// trusting it ends with nothing run.
#[derive(Debug, Clone)]
pub struct ConnectError {
    error: IpcError,
    class: Class,
}

impl ConnectError {
    pub fn new(error: IpcError, class: Class) -> Self {
        Self { error, class }
    }

    pub fn class(&self) -> Class {
        self.class
    }

    pub fn into_error(self) -> IpcError {
        self.error
    }
}

impl From<ConnectError> for IpcError {
    fn from(error: ConnectError) -> Self {
        error.into_error()
    }
}

/// The time now, which stamps what the server answers.
pub(crate) type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// What an upstream watches.
#[derive(Debug, Clone)]
pub(crate) struct Spec {
    pub context: ContextName,
    /// The group-version, which the cluster keeps what it learnt of lists by.
    pub group: String,
    pub version: String,
    pub path: String,
    pub format: Format,
    pub selectors: Selectors,
    /// How a 403 names it: `pods`, or `deployments.apps`.
    pub resource: String,
}

impl Spec {
    pub fn collection(&self) -> Collection<'_> {
        Collection {
            path: &self.path,
            format: self.format,
            selectors: &self.selectors,
        }
    }
}

/// An upstream's store and state, which its subscriptions read.
pub(crate) struct Upstream<T> {
    pub store: Store<T>,
    status: Mutex<Status>,
    state: watch::Sender<ViewState>,
    /// It holds a watch open, so evicting it frees one.
    watching: AtomicBool,
    /// A new subscription cuts short the wait of a part that RBAC refused.
    retry: Notify,
    /// The person cuts short the pause after any failure.
    now: Notify,
}

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    Connecting,
    Syncing(u32),
    Ready,
    Relisting,
    Stale,
    /// Refused, `forbidden` or an error, while it retries.
    Refused(ViewState),
    /// The context's clients could not be had, or the cluster took none of
    /// its credentials: a new hold ends the wait.
    Unconnected(ViewState),
    /// Its run panicked: a new hold starts another.
    Failed(ViewState),
}

#[derive(Debug)]
struct Status {
    phase: Phase,
    /// What its request waits for in the context's stream counter.
    waits: Option<Wait>,
    /// The store has held a whole list of the cluster it reaches since the
    /// upstream started.
    listed: bool,
    /// The cluster its last clients reached, whose items the store holds.
    reached: Option<twigo_kube::client::Cluster>,
    /// The last failure that may pass, which `connecting` and `stale` wait
    /// out; it goes with any other phase, as a part that lists again has
    /// none.
    cause: Option<IpcError>,
    /// The cluster took none of the context's credentials, and has answered
    /// no try since. A failure that may pass says nothing of a credential.
    rejected: Option<Rejected>,
    /// The credentials rejected before the tries somebody asked for since,
    /// until the cluster answers.
    told: Option<Rejected>,
}

impl Status {
    /// The next try says itself, in place of what the ones before met, and
    /// carries whichever credential the context gets. A list that has listed
    /// is stale until the cluster answers it.
    fn again(&mut self) {
        self.cause = None;
        let rejected = self.rejected.take();
        if self.phase == Phase::Unconnected(ViewState::Unauthorized) {
            self.told = rejected;
        }
        self.phase = if self.listed {
            Phase::Stale
        } else {
            Phase::Connecting
        };
    }

    /// Somebody asks for what waits for its clients, or for credentials the
    /// cluster takes.
    fn asked(&mut self) {
        if matches!(self.phase, Phase::Unconnected(_)) {
            self.again();
        }
        self.rejected = None;
    }

    /// The cluster answers, and what it has is still to be listed again.
    fn answered(&mut self) {
        if self.listed {
            self.phase = Phase::Relisting;
        }
    }
}

/// What a person sees of an upstream, which outlives credentials the cluster
/// rejects: its rows stay, and until the cluster answers or the context has
/// another credential they go on reading the refusal, through each try, since
/// what tells them so would else blink.
pub struct Look {
    pub state: ViewState,
    /// Whether its rows show.
    pub shown: bool,
    /// The cluster rejected the credentials and has answered no try since, so
    /// a reader sends nothing that nobody asked for: it would be rejected too,
    /// and may run the credential plugin.
    pub rejected: bool,
}

impl<T: Item> Upstream<T> {
    pub fn new() -> Self {
        Self {
            store: Store::default(),
            status: Mutex::new(Status {
                phase: Phase::Connecting,
                waits: None,
                listed: false,
                reached: None,
                cause: None,
                rejected: None,
                told: None,
            }),
            state: watch::Sender::new(ViewState::Connecting { cause: None }),
            watching: AtomicBool::new(false),
            retry: Notify::new(),
            now: Notify::new(),
        }
    }

    pub fn state(&self) -> watch::Receiver<ViewState> {
        self.state.subscribe()
    }

    pub fn current(&self) -> ViewState {
        self.state.borrow().clone()
    }

    /// Its state and whether it has listed, read together: `update` sets
    /// both under the lock.
    pub fn standing(&self) -> (ViewState, bool) {
        let status = self.status();
        (self.current(), status.listed)
    }

    pub fn look(&self) -> Look {
        let status = self.status();
        let rejected = status.rejected.as_ref().or(status.told.as_ref());
        let refused = rejected.is_some_and(|it| !it.replaced());
        let state = match self.current() {
            ViewState::Unauthorized if status.listed => ViewState::Stale {
                cause: refused.then(|| ViewState::Unauthorized.refusal()).flatten(),
            },
            ViewState::Unauthorized if !refused => ViewState::Connecting { cause: None },
            ViewState::Stale { .. } | ViewState::Queued if refused && status.told.is_some() => {
                ViewState::Stale {
                    cause: ViewState::Unauthorized.refusal(),
                }
            }
            state => state,
        };
        Look {
            shown: status.listed && state.refusal().is_none(),
            state,
            rejected: rejected.is_some(),
        }
    }

    /// The store has held a whole list of the cluster it reaches since the
    /// upstream started.
    pub fn listed(&self) -> bool {
        self.status().listed
    }

    /// [`Upstream::listed`], and the cluster it reaches is `cluster`.
    pub fn listed_in(&self, cluster: &twigo_kube::client::Cluster) -> bool {
        let status = self.status();
        status.listed && status.reached.as_ref() == Some(cluster)
    }

    /// The cluster its last clients reached, none before the first.
    pub fn cluster(&self) -> Option<twigo_kube::client::Cluster> {
        self.status().reached.clone()
    }

    /// A panic ended its run.
    pub fn ended(&self) -> bool {
        matches!(self.status().phase, Phase::Failed(_))
    }

    pub fn watching(&self) -> bool {
        self.watching.load(Ordering::Relaxed)
    }

    /// Ends the wait of a part whose first list RBAC refused once it has run
    /// [`RETRY_WITHIN`], so the one who subscribes anew finds out within that
    /// whether the refusal still holds. An upstream that waits for its
    /// clients, or for credentials the cluster takes, shows the try it is
    /// about to make, as [`Upstream::restart`] does, and makes it now, so a
    /// plugin trusted since is not read as untrusted again.
    pub fn retry(&self) {
        self.update(Status::asked);
        self.retry.notify_waiters();
    }

    /// [`Upstream::retry`] for a person who does not wait: it ends the pause
    /// after a failure that may pass too, which new subscriptions leave be.
    pub fn retry_now(&self) {
        self.retry();
        self.now.notify_waiters();
    }

    /// The state of a run about to start, set before it does, so nobody
    /// reads a failure it is about to retry.
    pub fn restart(&self) {
        self.store.recover();
        self.update(|status| {
            status.waits = None;
            status.again();
        });
    }

    /// It has clients, so it says no more why there were none, and its
    /// requests go to `cluster` from now on. The items of another one go, and
    /// the next list is a first one, since they would show as this cluster's
    /// until a relist ended.
    fn reach(&self, cluster: &twigo_kube::client::Cluster) {
        let before = self.status().reached.replace(cluster.clone());
        let moved = before.is_some_and(|before| before != *cluster);
        // First, so who reads the emptied store and then asks whether it has
        // listed hears no.
        self.update(|status| {
            status.listed &= !moved;
            if moved || matches!(status.phase, Phase::Unconnected(ViewState::Error { .. })) {
                status.again();
            }
        });
        if moved {
            self.store.replace(Items::new());
        }
    }

    /// While its watch waits for the budget, the upstream is `queued`; a
    /// list that waits for a request slot keeps the state of its phase, but
    /// a first list whose try failed is `connecting` again, since no try is
    /// out.
    pub fn wait(&self, waits: Option<Wait>) {
        self.update(|status| status.waits = waits);
    }

    fn update(&self, change: impl FnOnce(&mut Status)) {
        let mut status = self.status();
        change(&mut status);
        if !matches!(status.phase, Phase::Connecting | Phase::Stale) {
            status.cause = None;
        }
        if status.phase != Phase::Stale {
            status.told = None;
        }
        if matches!(
            status.phase,
            Phase::Syncing(_) | Phase::Ready | Phase::Relisting | Phase::Refused(_)
        ) {
            status.rejected = None;
        }
        let view = match (&status.phase, status.waits) {
            (Phase::Failed(view) | Phase::Refused(view) | Phase::Unconnected(view), _) => {
                view.clone()
            }
            (_, Some(Wait::Watch)) => ViewState::Queued,
            (Phase::Connecting, _) => ViewState::Connecting {
                cause: status.cause.clone(),
            },
            (Phase::Stale, Some(Wait::Request)) if !status.listed => ViewState::Connecting {
                cause: status.cause.clone(),
            },
            (Phase::Syncing(loaded), _) => ViewState::Syncing { loaded: *loaded },
            (Phase::Ready, _) => ViewState::Ready,
            (Phase::Relisting, _) => ViewState::Relisting,
            (Phase::Stale, _) => ViewState::Stale {
                cause: status.cause.clone(),
            },
        };
        // Under the lock, so states go out in the order they were set.
        self.state.send_if_modified(|state| {
            let changed = *state != view;
            *state = view;
            changed
        });
    }

    fn status(&self) -> MutexGuard<'_, Status> {
        self.status.lock().expect("upstream lock")
    }
}

/// What a run of the upstream needs from the hub.
pub(crate) struct Env {
    pub connect: Connect,
    pub clock: Clock,
    pub cluster: Arc<Cluster>,
    /// Told what the upstream waits for in the context's stream counter,
    /// and none once it stops waiting, so the hub can drop it while nobody
    /// shows it, or evict an idle upstream for its watch.
    pub waiting: Arc<dyn Fn(Option<Wait>) + Send + Sync>,
}

/// What an upstream's request waits for in the context's stream counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wait {
    /// A watch of the budget, which shows as `queued`.
    Watch,
    /// A request slot for its list, which no evicted watch frees.
    Request,
}

/// Runs the upstream until the hub aborts it. A run after a panic starts from
/// the items the store kept.
pub(crate) async fn run<D: Decode>(
    env: Env,
    spec: Spec,
    decoder: D,
    upstream: Arc<Upstream<D::Item>>,
) where
    D::Item: Item,
{
    start(env, spec, decoder, upstream, Next::List).await;
}

/// Runs the upstream as if its watch had stopped at `from`.
#[cfg(test)]
pub(crate) async fn resume<D: Decode>(
    env: Env,
    spec: Spec,
    decoder: D,
    upstream: Arc<Upstream<D::Item>>,
    from: &str,
) where
    D::Item: Item,
{
    start(env, spec, decoder, upstream, Next::Watch(from.into())).await;
}

async fn start<D: Decode>(
    env: Env,
    spec: Spec,
    decoder: D,
    upstream: Arc<Upstream<D::Item>>,
    next: Next,
) where
    D::Item: Item,
{
    upstream.restart();
    let mut run = Run {
        watch_waiting: waiting(&upstream, &env.waiting, Wait::Watch),
        list_waiting: waiting(&upstream, &env.waiting, Wait::Request),
        env,
        spec,
        decoder,
        upstream,
        build: None,
        backoff: backoff(),
        unwatchable: false,
    };
    let ended = twigo_panic::contain("hub upstream", run.run(next)).await;
    // A panic ends the upstream as a failure: the lists on it say so, and the
    // next list that holds it starts it again.
    if ended.is_err() {
        run.upstream.update(|status| {
            status.waits = None;
            status.phase = Phase::Failed(ViewState::Error {
                error: IpcError::panicked("the watch behind this list"),
            });
        });
    }
}

/// The pause between a failure and the next try: 0.5–5 s in all, as the
/// upstreams, log streams and forwards wait.
pub fn backoff() -> ExponentialBackoff {
    paced(Duration::from_millis(500), RETRY_WITHIN / 2)
}

/// The pause before what RBAC refused is asked again, as a part whose first
/// list it refused waits, and one whose credentials the cluster rejected: the
/// hub's own lifetime of RBAC's no, `REFUSED_FOR`, 30–60 s.
pub fn refusal_pause() -> Duration {
    paced(REFUSED_FOR, REFUSED_FOR)
        .next()
        .expect("the backoff has no maximum of attempts")
}

fn paced(min: Duration, max: Duration) -> ExponentialBackoff {
    // Jitter adds up to the delay again (ARCHITECTURE 3.2).
    ExponentialBuilder::new()
        .with_min_delay(min)
        .with_max_delay(max)
        .with_jitter()
        .without_max_times()
        .build()
}

/// Tells the upstream and the hub when a request of the upstream waits for
/// `wait` and when it stops.
fn waiting<T: Item>(
    upstream: &Arc<Upstream<T>>,
    hub: &Arc<dyn Fn(Option<Wait>) + Send + Sync>,
    wait: Wait,
) -> Waiting {
    let upstream = Arc::downgrade(upstream);
    let hub = Arc::clone(hub);
    Waiting(Arc::new(move |waits| {
        let waits = waits.then_some(wait);
        if let Some(upstream) = upstream.upgrade() {
            upstream.wait(waits);
        }
        hub(waits);
    }))
}

/// Where the next attempt starts.
#[derive(Clone)]
enum Next {
    List,
    Watch(Box<str>),
}

/// How a list or a watch ended.
enum Outcome {
    /// The server closed the response; `quiet` if it sent nothing.
    Ended { next: Next, quiet: bool },
    /// The connection was retired under the watch.
    Retired(Next),
    /// No line within [`IDLE`] on `connection`.
    Idle {
        next: Next,
        connection: WatchConnection,
    },
    Failed {
        error: kube::Error,
        verb: &'static str,
        next: Next,
    },
    /// Rows came before any column definitions, which a new connection
    /// sends again.
    NoColumns(Next),
    /// The server's answer makes no sense to the decoder.
    Undecodable(DecodeError),
    /// A list of a resource the server cannot watch ended.
    Polled,
    /// The server does not stream a list: it refused, or answered
    /// without compression, or without the end the stream must have, or
    /// not at all.
    NotStreamed,
}

struct Run<D: Decode> {
    env: Env,
    spec: Spec,
    decoder: D,
    upstream: Arc<Upstream<D::Item>>,
    /// The build of the clients the store's items came over.
    build: Option<Build>,
    backoff: ExponentialBackoff,
    watch_waiting: Waiting,
    list_waiting: Waiting,
    /// The server answered a watch with 405, as for ComponentStatus: the
    /// upstream lists again every [`POLL`].
    unwatchable: bool,
}

type Lines = Pin<Box<dyn AsyncBufRead + Send>>;

/// A list under way: a relist collects its items apart and puts them in
/// the store at its end, while a first list stores each as it comes.
struct Listing<T> {
    collected: Option<Items<T>>,
    loaded: u32,
}

impl<D: Decode> Run<D>
where
    D::Item: Item,
{
    async fn run(&mut self, mut next: Next) -> Infallible {
        let upstream = Arc::clone(&self.upstream);
        loop {
            let clients = match (self.env.connect)(self.spec.context.clone()).await {
                Ok(clients) => clients,
                Err(cause) => {
                    self.unconnected(cause.into_error()).await;
                    continue;
                }
            };
            let before = self.build.replace(clients.build());
            self.upstream.reach(clients.cluster());
            if before.is_some_and(|before| before != clients.build()) {
                // Rebuilt clients may reach another server.
                next = Next::List;
                self.upstream.update(|status| {
                    status.again();
                    status.told = None;
                });
            }
            let tried = Rejected::new(&clients);
            // Before the mark is read, so none who asks falls between.
            let asked = upstream.retry.notified();
            let kept = upstream.status().rejected.is_some();
            let clients = if kept {
                Arc::new(clients.kept())
            } else {
                clients
            };
            let outcome = tokio::select! {
                biased;
                () = clients.connections().abandoned() => Outcome::Retired(Next::List),
                outcome = self.attempt(&clients, next) => outcome,
            };
            next = match outcome {
                Outcome::Ended { next, quiet } => {
                    if quiet {
                        // A server or proxy that ends watches at once must
                        // not have them reopened at once.
                        self.interrupted(None);
                        self.pause(&clients).await;
                    }
                    next
                }
                Outcome::Retired(next) => {
                    self.interrupted(None);
                    next
                }
                Outcome::Idle { next, connection } => {
                    self.interrupted(None);
                    tokio::select! {
                        () = clients.connections().abandoned() => {}
                        _ = answers(&clients, &connection) => {}
                    }
                    next
                }
                Outcome::NotStreamed => unreachable!("a streaming list is only asked for by list"),
                Outcome::NoColumns(next) => {
                    self.interrupted(None);
                    self.pause(&clients).await;
                    next
                }
                Outcome::Polled => {
                    rest(&clients, POLL).await;
                    Next::List
                }
                Outcome::Failed {
                    error: kube::Error::Api(status),
                    verb: "watch",
                    ..
                } if status.code == 405 => {
                    self.unwatchable = true;
                    Next::List
                }
                Outcome::Undecodable(error) => {
                    let error = undecodable(&error);
                    self.refused(&clients, ViewState::Error { error }).await;
                    Next::List
                }
                Outcome::Failed { error, verb, next } => {
                    match failure(&error, verb, &self.spec.resource) {
                        Failure::Gone => {
                            self.upstream.update(Status::answered);
                            Next::List
                        }
                        Failure::Transient(cause) => {
                            self.interrupted(Some(cause));
                            self.pause(&clients).await;
                            next
                        }
                        Failure::Refused(view) => {
                            self.refused(&clients, view).await;
                            next
                        }
                        Failure::Unauthorized => {
                            // An ordinary try answers who asked while it was
                            // under way, and one with the kept credential does not.
                            let asked = if kept {
                                asked
                            } else {
                                upstream.retry.notified()
                            };
                            self.unauthorized(&clients, tried, asked).await;
                            next
                        }
                    }
                }
            };
        }
    }

    async fn attempt(&mut self, clients: &Clients, from: Next) -> Outcome {
        match from {
            Next::List => self.list(clients).await,
            Next::Watch(from) => self.stream(clients, None, from).await,
        }
    }

    /// Lists the collection, by a streaming list where the server
    /// compresses them, and goes on watching.
    async fn list(&mut self, clients: &Clients) -> Outcome {
        let listed = self.upstream.status().listed;
        if !listed {
            self.forget_partial();
        }
        let listing = || Listing {
            collected: listed.then(Items::new),
            loaded: 0,
        };
        let streams = self
            .env
            .cluster
            .streams(clients, &self.spec.group, &self.spec.version);
        if streams && !self.unwatchable {
            match self.stream(clients, Some(listing()), "".into()).await {
                Outcome::NotStreamed => {
                    self.env
                        .cluster
                        .page(clients, &self.spec.group, &self.spec.version);
                    if !listed {
                        self.forget_partial();
                        self.upstream.update(Status::again);
                    }
                }
                outcome => return outcome,
            }
        }
        self.paginate(clients, listing()).await
    }

    /// What an interrupted or refused first list stored.
    fn forget_partial(&self) {
        if !self.upstream.store.is_empty() {
            self.upstream.store.replace(Items::new());
        }
    }

    /// A list in pages, then a watch from its `resourceVersion`.
    async fn paginate(&mut self, clients: &Clients, mut listing: Listing<D::Item>) -> Outcome {
        let mut token: Option<Box<str>> = None;
        let from = loop {
            let listed = match request::list(&self.spec.collection(), LIMIT, token.as_deref()) {
                Ok(mut request) => {
                    request.extensions_mut().insert(self.list_waiting.clone());
                    fetch(clients, request, &self.env.clock).await
                }
                Err(error) => Err(kube::Error::HttpError(error)),
            };
            let (body, received) = match listed {
                Ok(page) => page,
                Err(error) => {
                    return Outcome::Failed {
                        error,
                        verb: "list",
                        next: Next::List,
                    };
                }
            };
            let page = match self.decoder.decode_list(&body, received) {
                Ok(page) => page,
                Err(DecodeError::NoColumns) => return Outcome::NoColumns(Next::List),
                Err(error) => return Outcome::Undecodable(error),
            };
            self.backoff = backoff();
            self.upstream.store.set_columns(self.decoder.columns());
            for item in page.items {
                self.add(&mut listing, item);
            }
            match page.continue_token {
                Some(next) => token = Some(next),
                None => break page.resource_version,
            }
        };
        self.listed(listing);
        if self.unwatchable {
            return Outcome::Polled;
        }
        self.stream(clients, None, from).await
    }

    /// Reads a watch until it ends: the initial events of a streaming list
    /// first, given `listing`, then the changes after `from`. A streaming
    /// list the server does not stream ends as [`Outcome::NotStreamed`].
    async fn stream(
        &mut self,
        clients: &Clients,
        mut listing: Option<Listing<D::Item>>,
        mut from: Box<str>,
    ) -> Outcome {
        let again = |from: &str, listing: &Option<Listing<D::Item>>| match listing {
            Some(_) => Next::List,
            None => Next::Watch(from.into()),
        };
        let mut retired = clients.connections().retired();
        retired.mark_unchanged();
        let start = match listing {
            Some(_) => WatchFrom::InitialEvents,
            None => WatchFrom::ResourceVersion(&from),
        };
        let mut request = match request::watch(&self.spec.collection(), start, TIMEOUT_SECONDS) {
            Ok(request) => request,
            Err(error) => {
                let next = again(&from, &listing);
                let error = kube::Error::HttpError(error);
                return Outcome::Failed {
                    error,
                    verb: "watch",
                    next,
                };
            }
        };
        request.extensions_mut().insert(self.watch_waiting.clone());
        if listing.is_some() {
            let waiting = self.list_waiting.clone();
            request.extensions_mut().insert(InitialEvents(waiting));
        }
        let (mut parts, body) = tokio::select! {
            opened = open(clients, request) => match opened {
                Ok(opened) => opened,
                Err(kube::Error::Api(status))
                    if listing.is_some() && matches!(status.code, 400 | 422) =>
                {
                    return Outcome::NotStreamed;
                }
                Err(error) => {
                    let next = again(&from, &listing);
                    return Outcome::Failed { error, verb: "watch", next };
                }
            },
            _ = retired.changed() => return Outcome::Retired(again(&from, &listing)),
        };
        // A server that streams without compression, as 1.34 to 1.36 do, is
        // paged instead, since its pages come gzipped.
        if listing.is_some() && !encoding::gzipped(&parts.headers) {
            return Outcome::NotStreamed;
        }
        let connection = parts
            .extensions
            .get::<WatchConnection>()
            .cloned()
            .expect("a watch comes over a watch connection");
        let mut slot = parts.extensions.remove::<InitialSlot>();
        let mut lines: Lines = Box::pin(encoding::lines(&parts.headers, body));
        let _watching = Watching::new(&self.upstream.watching);
        if listing.is_none() {
            // The server watches from `from`, so nothing was missed.
            self.set_phase(Phase::Ready);
        }
        let mut quiet = true;
        let mut line = Vec::new();
        loop {
            line.clear();
            let idle = if listing.is_some() {
                INITIAL_IDLE
            } else {
                IDLE
            };
            let read = tokio::select! {
                read = tokio::time::timeout(idle, lines.read_until(b'\n', &mut line)) => read,
                () = connection.retired() => return Outcome::Retired(again(&from, &listing)),
            };
            match read {
                Err(_) if listing.is_some() => {
                    // A server that answers and sends nothing does not stream.
                    // The probe may wait for the request slot this list holds.
                    slot.take();
                    return if answers(clients, &connection).await {
                        Outcome::NotStreamed
                    } else {
                        Outcome::Retired(Next::List)
                    };
                }
                Err(_) => {
                    let next = again(&from, &listing);
                    return Outcome::Idle { next, connection };
                }
                Ok(Ok(0)) if listing.is_some() => return Outcome::NotStreamed,
                Ok(Ok(0)) => {
                    let next = again(&from, &listing);
                    return Outcome::Ended { next, quiet };
                }
                Ok(Err(error)) => {
                    let next = again(&from, &listing);
                    let error = kube::Error::ReadEvents(error);
                    return Outcome::Failed {
                        error,
                        verb: "watch",
                        next,
                    };
                }
                Ok(Ok(_)) => {}
            }
            quiet = false;
            let received = (self.env.clock)();
            let event = match self.decoder.decode_event(&line, received) {
                Ok(event) => event,
                Err(DecodeError::NoColumns) => return Outcome::NoColumns(again(&from, &listing)),
                Err(_) if listing.is_some() => return Outcome::NotStreamed,
                Err(error) => return Outcome::Undecodable(error),
            };
            self.upstream.store.set_columns(self.decoder.columns());
            if !matches!(event, Event::Error(_)) {
                self.backoff = backoff();
            }
            match event {
                Event::Upsert(item) => {
                    advance(&mut from, item.meta());
                    match &mut listing {
                        Some(listing) => self.add(listing, item),
                        None => self.upstream.store.upsert(item),
                    }
                }
                Event::Delete(_) if listing.is_some() => return Outcome::NotStreamed,
                Event::Delete(item) => {
                    advance(&mut from, item.meta());
                    self.upstream.store.delete(&item);
                }
                Event::Bookmark {
                    resource_version,
                    initial_events_end,
                } => {
                    if listing.is_some() && !initial_events_end {
                        return Outcome::NotStreamed;
                    }
                    from = resource_version;
                    if let Some(done) = listing.take() {
                        slot.take();
                        self.listed(done);
                    }
                }
                Event::Error(_) if listing.is_some() => return Outcome::NotStreamed,
                Event::Error(status) => {
                    let next = again(&from, &listing);
                    let error = kube::Error::Api(Box::new(
                        kube::core::Status::failure(&status.message, &status.reason)
                            .with_code(status.code),
                    ));
                    return Outcome::Failed {
                        error,
                        verb: "watch",
                        next,
                    };
                }
            }
        }
    }

    fn add(&self, listing: &mut Listing<D::Item>, item: D::Item) {
        listing.loaded = listing.loaded.saturating_add(1);
        match &mut listing.collected {
            Some(items) => {
                self.upstream.store.collect(items, item);
                if listing.loaded == 1 && !self.unwatchable {
                    self.upstream.update(Status::answered);
                }
            }
            None => {
                self.upstream.store.upsert(item);
                self.set_phase(Phase::Syncing(listing.loaded));
            }
        }
    }

    /// A list ended: a relist's items replace the store's.
    fn listed(&self, listing: Listing<D::Item>) {
        if let Some(items) = listing.collected {
            self.upstream.store.replace(items);
        }
        self.upstream.update(|status| {
            status.listed = true;
            status.phase = Phase::Ready;
        });
    }

    /// A list or watch broke off: the upstream is stale while it
    /// reconnects, but still unauthorized while the context has no credential
    /// but the one refused.
    /// `cause` is the failure that broke it, when one did; it replaces the
    /// last one, which stays till then.
    fn interrupted(&self, cause: Option<IpcError>) {
        self.upstream.update(|status| {
            if status.rejected.as_ref().is_some_and(|it| !it.replaced()) {
                return;
            }
            status.phase = Phase::Stale;
            status.cause = cause.or(status.cause.take());
        });
    }

    fn set_phase(&self, phase: Phase) {
        self.upstream.update(|status| status.phase = phase);
    }

    /// Shows why the server refused, then waits to try again: an API server
    /// that just restarted refuses for a while what it allows, so a part
    /// that has listed tries soon, while one that never did, whose RBAC said
    /// no, waits for the no to pass, or for a new subscription, which ends the
    /// wait once it has run [`RETRY_WITHIN`], so a filter typed over many
    /// refused parts asks each at most that often.
    async fn refused(&mut self, clients: &Clients, view: ViewState) {
        self.report(&view);
        if matches!(view, ViewState::Forbidden { .. }) && !self.upstream.status().listed {
            // Before the state shows, so a subscription that sees it wakes the wait.
            let retry = self.upstream.retry.notified();
            let refused = Instant::now();
            self.set_phase(Phase::Refused(view));
            tokio::select! {
                () = rest(clients, refusal_pause()) => {}
                () = retry => rest(clients, RETRY_WITHIN.saturating_sub(refused.elapsed())).await,
            }
        } else {
            self.set_phase(Phase::Refused(view));
            self.pause(clients).await;
        }
    }

    /// Shows why the context's clients could not be had, then waits to try
    /// again: nothing was run or sent, so a subscription that holds the
    /// upstream anew ends the wait, since what kept them may have passed.
    async fn unconnected(&mut self, error: IpcError) {
        let view = ViewState::Error { error };
        self.report(&view);
        let upstream = Arc::clone(&self.upstream);
        // Before the state shows, so a subscription that sees it wakes the wait.
        let retry = upstream.retry.notified();
        self.set_phase(Phase::Unconnected(view));
        tokio::select! {
            () = tokio::time::sleep(self.delay()) => {}
            () = retry => {}
        }
    }

    /// Shows that the cluster took none of the context's credentials, then
    /// waits to try the one the context keeps, or whichever it gets once a
    /// subscription that holds the upstream anew `asked`.
    async fn unauthorized(&mut self, clients: &Clients, rejected: Rejected, asked: Notified<'_>) {
        self.upstream.update(|status| {
            status.phase = Phase::Unconnected(ViewState::Unauthorized);
            status.rejected = Some(rejected.clone());
        });
        tokio::select! {
            biased;
            () = asked => self.upstream.update(Status::asked),
            () = rejected.wait(clients) => {}
        }
    }

    fn report(&self, view: &ViewState) {
        if let ViewState::Error { error } = view
            && self.upstream.current() != *view
        {
            tracing::warn!(context = %self.spec.context, resource = %self.spec.resource, code = %error.code, "a list is refused");
        }
    }

    async fn pause(&mut self, clients: &Clients) {
        let upstream = Arc::clone(&self.upstream);
        tokio::select! {
            () = rest(clients, self.delay()) => {}
            () = upstream.now.notified() => clients.connections().asked(),
        }
    }

    fn delay(&mut self) -> Duration {
        self.backoff
            .next()
            .expect("the backoff has no maximum of attempts")
    }
}

/// Waits `delay` out, or until the context has other clients than `clients`,
/// of which what these met says nothing: they may reach another cluster.
pub(crate) async fn rest(clients: &Clients, delay: Duration) {
    tokio::select! {
        () = tokio::time::sleep(delay) => {}
        () = clients.connections().abandoned() => {}
    }
}

/// Marks an upstream as holding a watch while the guard lives.
struct Watching<'a>(&'a AtomicBool);

impl<'a> Watching<'a> {
    fn new(flag: &'a AtomicBool) -> Self {
        flag.store(true, Ordering::Relaxed);
        Self(flag)
    }
}

impl Drop for Watching<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

/// A watch resumes after the last change it saw; objects built without a
/// `resourceVersion`, such as ComponentStatus, leave it be.
fn advance(from: &mut Box<str>, meta: &crate::meta::Meta) {
    if !meta.resource_version.is_empty() {
        from.clone_from(&meta.resource_version);
    }
}

/// Every item of a collection, listed once in pages as an upstream lists it,
/// for a reader that needs the names and no watch: the list takes a request
/// slot, where a watch waits for one of the budget's watches.
pub(crate) async fn read<D: Decode>(
    clients: &Clients,
    clock: &Clock,
    collection: &Collection<'_>,
    resource: &str,
    mut decoder: D,
) -> Result<Vec<D::Item>, ViewState> {
    let read = pages(clients, clock, collection, &mut decoder, usize::MAX).await;
    read.map(|paged| paged.items)
        .map_err(|unread| match unread {
            Unread::Request(error) => match failure(&error, "list", resource) {
                Failure::Refused(view) => view,
                Failure::Unauthorized => ViewState::Unauthorized,
                Failure::Gone => ViewState::Stale { cause: None },
                Failure::Transient(cause) => ViewState::Stale { cause: Some(cause) },
            },
            Unread::Undecodable(error) => ViewState::Error {
                error: undecodable(&error),
            },
        })
}

/// The items a read in pages got, and whether it stopped at its most.
pub struct Paged<T> {
    pub items: Vec<T>,
    /// Whether the collection holds more than the read returned.
    pub cut: bool,
}

pub(crate) enum Unread {
    Request(kube::Error),
    Undecodable(DecodeError),
}

/// What decodes the pages of a list read once: a decoder, where the read
/// runs, or one that runs it elsewhere.
pub(crate) trait Pages {
    type Item;

    fn page(
        &mut self,
        body: Bytes,
        received: Timestamp,
    ) -> impl Future<Output = Result<Page<Self::Item>, DecodeError>> + Send;
}

impl<D: Decode> Pages for D {
    type Item = D::Item;

    fn page(
        &mut self,
        body: Bytes,
        received: Timestamp,
    ) -> impl Future<Output = Result<Page<D::Item>, DecodeError>> + Send {
        std::future::ready(self.decode_list(&body, received))
    }
}

/// At most `most` items of a collection, listed in pages as [`read`] lists
/// them, each page no larger than what is left to read and decoded by
/// `pages`.
pub(crate) async fn pages<P: Pages>(
    clients: &Clients,
    clock: &Clock,
    collection: &Collection<'_>,
    pages: &mut P,
    most: usize,
) -> Result<Paged<P::Item>, Unread> {
    let mut items = Vec::new();
    let mut token: Option<Box<str>> = None;
    loop {
        let left = most.saturating_sub(items.len()).max(1);
        let limit = u32::try_from(left).unwrap_or(LIMIT).min(LIMIT);
        let (body, received) = page(clients, clock, collection, limit, token.as_deref()).await?;
        let page = pages
            .page(body, received)
            .await
            .map_err(Unread::Undecodable)?;
        items.extend(page.items);
        let more = page.continue_token.is_some();
        if items.len() >= most {
            let cut = more || items.len() > most;
            items.truncate(most);
            return Ok(Paged { items, cut });
        }
        match page.continue_token {
            Some(next) => token = Some(next),
            None => return Ok(Paged { items, cut: false }),
        }
    }
}

/// A page of at most `limit` items of a collection from `token`, as
/// [`pages`] reads each: its body, its gzip undone, and when its response
/// started.
pub(crate) async fn page(
    clients: &Clients,
    clock: &Clock,
    collection: &Collection<'_>,
    limit: u32,
    token: Option<&str>,
) -> Result<(Bytes, Timestamp), Unread> {
    let request = request::list(collection, limit, token)
        .map_err(|error| Unread::Request(kube::Error::HttpError(error)))?;
    fetch(clients, request, clock)
        .await
        .map_err(Unread::Request)
}

pub(crate) fn undecodable(error: &DecodeError) -> IpcError {
    IpcError::new(
        ErrorCode::AnswerUndecodable,
        format!("could not decode the server's answer: {error}"),
    )
}

/// A list page, and when its response started: its status and headers have
/// arrived, which `Client::send` yields before the body. The server prints a
/// row's ages as it builds the answer, so a page stamped once its body is
/// whole, seconds later on a slow link, would count each age from a later
/// moment than it was printed at. What is left is the server's time from
/// printing to writing the first bytes, and the network's for them.
async fn fetch(
    clients: &Clients,
    request: Request<Vec<u8>>,
    clock: &Clock,
) -> Result<(Bytes, Timestamp), kube::Error> {
    let (parts, body) = open(clients, request).await?;
    let started = clock();
    Ok((whole(&parts.headers, body).await?, started))
}

/// A response's status and headers with its body, or the refusal in place
/// of them, to a request that asks for gzip.
async fn open(
    clients: &Clients,
    mut request: Request<Vec<u8>>,
) -> Result<(Parts, Body), kube::Error> {
    request
        .headers_mut()
        .insert(ACCEPT_ENCODING, encoding::GZIP);
    let response = clients.api.send(request.map(Body::from)).await?;
    let (parts, body) = response.into_parts();
    if !parts.status.is_success() {
        return Err(match whole(&parts.headers, body).await {
            Ok(body) => twigo_kube::errors::refused(parts.status, &body),
            Err(error) => error,
        });
    }
    Ok((parts, body))
}

async fn whole(headers: &HeaderMap, body: Body) -> Result<Bytes, kube::Error> {
    let body = body.collect().await?.to_bytes();
    encoding::page(headers, body).map_err(|error| kube::Error::Service(Box::new(error)))
}

/// Whether the watch connection still answers, any status included: a quiet
/// watch on a live one opens again alone, and a dead one is retired as
/// [`WatchConnection::retire`] says.
async fn answers(clients: &Clients, connection: &WatchConnection) -> bool {
    let mut version = Request::new(Vec::new());
    *version.uri_mut() = http::Uri::from_static("/version");
    version.extensions_mut().insert(connection.clone());
    let answered = match clients.api.send(version.map(Body::from)).await {
        Ok(response) => {
            let mut body = response.into_body();
            let drained = async {
                while body.frame().await.transpose()?.is_some() {}
                Ok::<_, kube::Error>(())
            };
            matches!(tokio::time::timeout(PROBE, drained).await, Ok(Ok(())))
        }
        Err(_) => false,
    };
    if !answered {
        connection.retire();
    }
    answered
}

#[derive(Clone)]
pub(crate) enum Failure {
    Gone,
    Transient(IpcError),
    Refused(ViewState),
    Unauthorized,
}

impl Failure {
    pub(crate) fn cause(self) -> Option<IpcError> {
        match self {
            Failure::Transient(cause) => Some(cause),
            _ => None,
        }
    }
}

pub(crate) fn failure(error: &kube::Error, verb: &str, resource: &str) -> Failure {
    match classify(error) {
        Class::Credential { .. } => Failure::Unauthorized,
        Class::Gone => Failure::Gone,
        Class::Transient => Failure::Transient(twigo_kube::errors::request(error)),
        Class::Forbidden => Failure::Refused(ViewState::Forbidden {
            verb: verb.to_owned(),
            resource: resource.to_owned(),
        }),
        Class::NotFound | Class::Blocked | Class::Refused => Failure::Refused(ViewState::Error {
            error: twigo_kube::errors::request(error),
        }),
    }
}

#[cfg(test)]
mod tests {
    use twigo_ipc::ViewState;

    use super::*;
    use crate::table::Row;

    #[test]
    fn a_failure_goes_the_way_its_class_says() {
        use twigo_kube::credentials::{CredentialError, RunError};

        let api = |code| {
            kube::Error::Api(Box::new(
                kube::core::Status::failure("no", "Reason").with_code(code),
            ))
        };
        assert!(matches!(failure(&api(410), "list", "pods"), Failure::Gone));
        assert!(matches!(
            failure(&api(401), "list", "pods"),
            Failure::Unauthorized
        ));
        let slow = RunError::Timeout {
            command: "aws".to_owned(),
            after: std::time::Duration::from_secs(120),
        };
        let slow = kube::Error::Service(CredentialError::Run(slow).into());
        assert!(matches!(
            failure(&slow, "list", "pods"),
            Failure::Unauthorized
        ));
        let Failure::Refused(forbidden) = failure(&api(403), "list", "pods") else {
            panic!("a 403 is a refusal");
        };
        assert_eq!(
            forbidden,
            ViewState::Forbidden {
                verb: "list".to_owned(),
                resource: "pods".to_owned()
            }
        );
        let Failure::Refused(ViewState::Error { error }) = failure(&api(404), "list", "pods")
        else {
            panic!("a 404 is a refusal");
        };
        assert_eq!(error.code, ErrorCode::ServerNotFound);
    }

    #[test]
    fn a_gateways_503_with_a_json_body_is_a_wait_not_a_refusal() {
        let error = twigo_kube::errors::refused(
            http::StatusCode::SERVICE_UNAVAILABLE,
            br#"{"message":"failure to get a peer from the ring-balancer"}"#,
        );
        let Failure::Transient(cause) = failure(&error, "list", "pods") else {
            panic!("a 503 is waited out");
        };
        assert_eq!(cause.code, ErrorCode::ServerUnavailable);
    }

    #[test]
    fn a_cause_goes_when_the_part_lists_again_and_stays_while_it_waits() {
        let upstream = Upstream::<Row>::new();
        let refused = IpcError::new(ErrorCode::ConnectRefused, "refused");
        upstream.update(|status| {
            status.cause = Some(refused.clone());
            status.phase = Phase::Stale;
        });
        let cause = Some(refused);
        assert_eq!(
            upstream.current(),
            ViewState::Stale {
                cause: cause.clone()
            }
        );
        upstream.update(|status| status.phase = Phase::Connecting);
        assert_eq!(upstream.current(), ViewState::Connecting { cause });

        upstream.update(|status| status.phase = Phase::Ready);
        upstream.update(|status| status.phase = Phase::Stale);
        assert_eq!(upstream.current(), ViewState::Stale { cause: None });
    }
}
