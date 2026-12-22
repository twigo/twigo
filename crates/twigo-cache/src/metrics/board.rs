//! The scopes polled for one resource of a context, and the readers that want them.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::{Semaphore, watch};
use tokio_util::sync::{CancellationToken, DropGuard};
use tokio_util::task::AbortOnDropHandle;
use twigo_ipc::{ErrorCode, MetricsState};
use twigo_kube::client::Clients;
use twigo_log::Repeats;

use super::fetch::{Failure, fetch};
use super::refusals::Refusals;
use super::sample::{Sample, Samples};
use super::{Api, Context, INTERVAL, Kind, worse};
use crate::hub::Hub;
use crate::rejected::Rejected;
use crate::upstream::{abandoned, rest};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Scope {
    Cluster,
    Namespace(Box<str>),
    /// One pod, asked for by `metadata.name` when no list reads its namespace.
    Named {
        namespace: Box<str>,
        name: Box<str>,
    },
}

impl Scope {
    pub fn covers(&self, other: &Scope) -> bool {
        match (self, other) {
            (Scope::Cluster, _) => true,
            (Scope::Namespace(namespace), Scope::Namespace(other)) => namespace == other,
            (
                Scope::Namespace(namespace),
                Scope::Named {
                    namespace: other, ..
                },
            ) => namespace == other,
            (Scope::Named { .. }, Scope::Named { .. }) => self == other,
            _ => false,
        }
    }

    pub fn holds(&self, namespace: &str, name: &str) -> bool {
        match self {
            Scope::Cluster => true,
            Scope::Namespace(wanted) => **wanted == *namespace,
            Scope::Named {
                namespace: wanted,
                name: pod,
            } => **wanted == *namespace && **pod == *name,
        }
    }
}

/// A scope's whole answer, from which a key it lacks has no sample.
#[derive(Debug, Clone)]
pub struct Reset {
    pub scope: Scope,
    pub samples: Arc<Samples>,
}

#[derive(Debug, Clone)]
pub struct Change {
    pub namespace: Box<str>,
    pub name: Box<str>,
    pub sample: Option<Arc<Sample>>,
}

/// Its resets are read first, then each changed key.
#[derive(Debug, Default)]
pub struct Update {
    /// None while the reader wants nothing, or none of its scopes has answered or failed yet.
    pub state: Option<MetricsState>,
    /// What the scopes that have not answered yet last failed with, as the poller remembers it.
    pub remembered: Option<MetricsState>,
    pub resets: Vec<Reset>,
    pub changes: Vec<Change>,
}

impl Update {
    /// The state the reader knows: the answers' and, for the scopes still waiting for theirs, the
    /// failures they ended in last.
    pub fn said(&self) -> Option<MetricsState> {
        self.state.into_iter().chain(self.remembered).reduce(worse)
    }
}

pub(crate) struct Board {
    context: Box<str>,
    kind: Kind,
    hub: Hub,
    api: watch::Receiver<Api>,
    /// The context's, shared by its boards: one per request under way.
    turns: Arc<Semaphore>,
    /// The poller's, which outlives the context.
    refusals: Arc<Mutex<Refusals>>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    next: u64,
    members: HashMap<u64, Member>,
    requests: HashMap<Scope, Request>,
    /// Those no reader wants any more whose try has the plugin run, until it ends.
    finishing: HashMap<Scope, Request>,
    /// The scopes the cluster took no credential for, until it answers for them or a list asks.
    rejected: HashMap<Scope, Rejected>,
    /// How many lists have asked.
    asks: u64,
}

struct Member {
    wants: Wants,
    /// It has wanted something since it joined. A list asks as it first does, so one that
    /// scrolls on, or whose rows go and come back, does not.
    wanted: bool,
    feed: Arc<Mutex<Pending>>,
}

#[derive(Default)]
struct Wants {
    scopes: HashSet<Scope>,
    cluster: bool,
    namespaces: HashSet<Box<str>>,
}

impl Wants {
    fn new(scopes: HashSet<Scope>) -> Self {
        Self {
            cluster: scopes.contains(&Scope::Cluster),
            namespaces: scopes
                .iter()
                .filter_map(|scope| match scope {
                    Scope::Namespace(namespace) => Some(namespace.clone()),
                    _ => None,
                })
                .collect(),
            scopes,
        }
    }

    fn hears(&self, namespace: &str, name: &str) -> bool {
        self.cluster
            || self.namespaces.contains(namespace)
            || self
                .scopes
                .iter()
                .any(|scope| matches!(scope, Scope::Named { .. }) && scope.holds(namespace, name))
    }

    fn relates(&self, scope: &Scope) -> bool {
        self.scopes
            .iter()
            .any(|wanted| scope.covers(wanted) || wanted.covers(scope))
    }
}

type Key = (Box<str>, Box<str>);

#[derive(Default)]
struct Pending {
    resets: Vec<Reset>,
    changes: HashMap<Key, Option<Arc<Sample>>>,
}

impl Pending {
    fn reset(&mut self, reset: Reset) {
        self.changes
            .retain(|(namespace, name), _| !reset.scope.holds(namespace, name));
        self.resets
            .retain(|earlier| !reset.scope.covers(&earlier.scope));
        self.resets.push(reset);
    }
}

struct Request {
    answer: Option<Answer>,
    /// Another reader wants the scope, which ends the wait after a credential failure.
    again: watch::Sender<()>,
    /// The try under way, or the last.
    tried: Option<Try>,
    _task: AbortOnDropHandle<()>,
}

#[derive(Clone)]
struct Try {
    rejected: Rejected,
    /// It takes only the credential the context keeps.
    kept: bool,
    /// The lists that had asked as it began.
    asks: u64,
    /// Cancelled as it ends, or its task does.
    over: CancellationToken,
}

impl Try {
    /// Whether it is under way and the plugin has run since it began, runs or waits to: its end
    /// tells what the cluster makes of the next credential.
    fn renews(&self) -> bool {
        !self.kept && !self.over.is_cancelled() && self.rejected.ran()
    }
}

impl State {
    /// The request that answers a want: the cluster's while it answers, else the want's own or,
    /// for a pod, its namespace's.
    fn serving(&self, want: &Scope) -> Option<&Request> {
        self.requests
            .get(&Scope::Cluster)
            .filter(|cluster| cluster.answers())
            .or_else(|| self.requests.get(want))
            .or_else(|| match want {
                Scope::Named { namespace, .. } => {
                    self.requests.get(&Scope::Namespace(namespace.clone()))
                }
                _ => None,
            })
    }

    /// The try that has the plugin run, if one does.
    fn renewal(&self) -> Option<&Try> {
        self.requests
            .values()
            .chain(self.finishing.values())
            .filter_map(|request| request.tried.as_ref())
            .find(|tried| tried.renews())
    }

    fn begin(&mut self, scope: &Scope, clients: &Clients) -> (Try, DropGuard) {
        self.rejected.retain(|_, rejected| rejected.of(clients));
        let tried = Try {
            rejected: Rejected::new(clients),
            kept: !self.rejected.is_empty(),
            asks: self.asks,
            over: CancellationToken::new(),
        };
        if let Some(request) = self.requests.get_mut(scope) {
            request.tried = Some(tried.clone());
        }
        let under_way = tried.over.clone().drop_guard();
        (tried, under_way)
    }
}

impl Request {
    /// Not answered yet counts as answering.
    fn answers(&self) -> bool {
        self.answer
            .as_ref()
            .is_none_or(|answer| answer.health == MetricsState::Ready)
    }
}

struct Answer {
    health: MetricsState,
    samples: Arc<Samples>,
}

impl Board {
    pub(super) fn new(
        context: &str,
        kind: Kind,
        hub: Hub,
        api: watch::Receiver<Api>,
        turns: Arc<Semaphore>,
        refusals: Arc<Mutex<Refusals>>,
    ) -> Self {
        Self {
            context: context.into(),
            kind,
            hub,
            api,
            turns,
            refusals,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("board lock")
    }

    fn join(&self) -> (u64, Arc<Mutex<Pending>>) {
        let mut state = self.state();
        state.next += 1;
        let id = state.next;
        let feed = Arc::default();
        state.members.insert(
            id,
            Member {
                wants: Wants::default(),
                wanted: false,
                feed: Arc::clone(&feed),
            },
        );
        (id, feed)
    }

    fn leave(self: &Arc<Self>, id: u64) {
        let mut state = self.state();
        state.members.remove(&id);
        self.replan(&mut state);
    }

    fn want(self: &Arc<Self>, id: u64, scopes: HashSet<Scope>, asks: bool) {
        let mut guard = self.state();
        let state = &mut *guard;
        let Some(member) = state.members.get_mut(&id) else {
            return;
        };
        let added: Vec<Scope> = scopes.difference(&member.wants.scopes).cloned().collect();
        let first = !member.wanted && !scopes.is_empty();
        member.wanted |= first;
        member.wants = Wants::new(scopes);
        self.replan(state);
        if first {
            if asks {
                state.asks += 1;
                state.rejected.clear();
            }
            for request in added.iter().filter_map(|want| state.serving(want)) {
                request.again.send_replace(());
            }
        }
        let member = &state.members[&id];
        for want in &added {
            for (scope, request) in &state.requests {
                let answer = request.answer.as_ref();
                if let Some(answer) = answer
                    .filter(|answer| answer.health == MetricsState::Ready && scope.covers(want))
                {
                    member.feed.lock().expect("feed lock").reset(Reset {
                        scope: scope.clone(),
                        samples: Arc::clone(&answer.samples),
                    });
                }
            }
        }
    }

    fn answered(&self, scope: &Scope) -> Option<Arc<Samples>> {
        let state = self.state();
        let answer = state.requests.get(scope)?.answer.as_ref()?;
        Some(Arc::clone(&answer.samples))
    }

    /// Begins a try for `scope`, under way until its end or until the guard goes. It takes only
    /// the credential the context keeps while one stands refused for any scope, since each would
    /// else run the plugin in its turn, and waits for one that has it run, to go by what it met.
    async fn begin(&self, scope: &Scope, clients: &Clients) -> (Try, DropGuard) {
        loop {
            let renewal = {
                let mut state = self.state();
                match state.renewal() {
                    None => return state.begin(scope, clients),
                    Some(renewal) => renewal.over.clone(),
                }
            };
            renewal.cancelled().await;
        }
    }

    /// Ends the try for `scope` that is `under_way` by how it failed, if it did.
    fn end(&self, scope: &Scope, tried: &Try, under_way: DropGuard, failed: Option<Failure>) {
        let mut guard = self.state();
        let state = &mut *guard;
        match failed {
            // It ran no plugin for the list that has asked meanwhile.
            Some(Failure::Unauthorized) if tried.kept && tried.asks != state.asks => {}
            Some(Failure::Unauthorized) => {
                let rejected = tried.rejected.clone();
                state.rejected.insert(scope.clone(), rejected);
            }
            // A connection that fails says nothing of the credential.
            Some(Failure::Unavailable) => {}
            // The cluster takes it again, so what nobody wants now is refused no longer either.
            _ => state.rejected.retain(|refused, _| {
                !scope.covers(refused) && state.requests.contains_key(refused)
            }),
        }
        drop(under_way);
        state.finishing.remove(scope);
    }

    fn settled(&self, id: u64) -> bool {
        let state = self.state();
        state.members.get(&id).is_none_or(|member| {
            member.wants.scopes.iter().all(|want| {
                state
                    .serving(want)
                    .is_some_and(|request| request.answer.is_some())
            })
        })
    }

    fn sample(&self, id: u64, namespace: &str, name: &str) -> Option<Arc<Sample>> {
        let state = self.state();
        let member = state.members.get(&id)?;
        if !member.wants.hears(namespace, name) {
            return None;
        }
        state.requests.values().find_map(|request| {
            request
                .answer
                .as_ref()?
                .samples
                .get(namespace, name)
                .cloned()
        })
    }

    /// A scope covered by another has no request of its own. The cluster covers the others
    /// only while it answers, so one that is forbidden or unavailable hides no namespace.
    fn replan(self: &Arc<Self>, state: &mut State) {
        let wanted: HashSet<&Scope> = state
            .members
            .values()
            .flat_map(|member| &member.wants.scopes)
            .collect();
        let cluster = wanted.contains(&Scope::Cluster);
        let covered = cluster
            && state
                .requests
                .get(&Scope::Cluster)
                .is_none_or(Request::answers);
        let mut needed: HashSet<Scope> = HashSet::new();
        if cluster {
            needed.insert(Scope::Cluster);
        }
        if !covered {
            let namespaces: HashSet<&str> = wanted
                .iter()
                .filter_map(|scope| match scope {
                    Scope::Namespace(namespace) => Some(&**namespace),
                    _ => None,
                })
                .collect();
            needed.extend(
                wanted
                    .iter()
                    .filter(|scope| match scope {
                        Scope::Cluster => false,
                        Scope::Named { namespace, .. } => !namespaces.contains(&**namespace),
                        Scope::Namespace(_) => true,
                    })
                    .map(|scope| (*scope).clone()),
            );
        }
        // A try that has the plugin run goes on while a reader of usage is there, or each scope
        // that is scrolled past before its answer would run it anew.
        let dropped = state
            .requests
            .extract_if(|scope, _| !needed.contains(scope))
            .filter(|(_, request)| request.tried.as_ref().is_some_and(Try::renews));
        state.finishing.extend(dropped);
        if !state.members.values().any(|member| member.wanted) {
            state.finishing.clear();
        }
        for scope in needed {
            #[expect(
                clippy::disallowed_methods,
                reason = "left to tokio (ARCHITECTURE 2.1): a panic stops this scope's metrics at their last state for good; only the log shows it"
            )]
            state.requests.entry(scope.clone()).or_insert_with(|| {
                let (again, heard) = watch::channel(());
                Request {
                    answer: None,
                    again,
                    tried: None,
                    _task: AbortOnDropHandle::new(tokio::spawn(poll(
                        Arc::clone(self),
                        scope,
                        heard,
                    ))),
                }
            });
        }
    }

    /// A request of `scope` ended in `health` over the clients that `over` follows, if it had any.
    pub(super) fn land(
        self: &Arc<Self>,
        scope: &Scope,
        health: MetricsState,
        samples: Samples,
        over: Option<&watch::Receiver<bool>>,
    ) {
        let mut guard = self.state();
        let state = &mut *guard;
        let Some(request) = state.requests.get_mut(scope) else {
            return;
        };
        self.refusals
            .lock()
            .expect("refusals lock")
            .say(self.kind, scope, health, over);
        let samples = Arc::new(samples);
        let was_answering = request.answers();
        let previous = request.answer.replace(Answer {
            health,
            samples: Arc::clone(&samples),
        });
        if *scope == Scope::Cluster && was_answering != request.answers() {
            self.replan(state);
        }
        let answers = health == MetricsState::Ready;
        let reset = answers && (previous.is_none() || (*scope == Scope::Cluster && !was_answering));
        if reset {
            for member in state.members.values().filter(|m| m.wants.relates(scope)) {
                member.feed.lock().expect("feed lock").reset(Reset {
                    scope: scope.clone(),
                    samples: Arc::clone(&samples),
                });
            }
            return;
        }
        let Some(previous) = previous else {
            return;
        };
        let tell = |namespace: &str, name: &str, sample: Option<&Arc<Sample>>| {
            for member in state.members.values() {
                if member.wants.hears(namespace, name) {
                    member
                        .feed
                        .lock()
                        .expect("feed lock")
                        .changes
                        .insert((namespace.into(), name.into()), sample.cloned());
                }
            }
        };
        for (namespace, name, old) in previous.samples.iter() {
            match samples.get(namespace, name) {
                None => tell(namespace, name, None),
                Some(new) if new != old => tell(namespace, name, Some(new)),
                Some(_) => {}
            }
        }
        for (namespace, name, new) in samples.iter() {
            if previous.samples.get(namespace, name).is_none() {
                tell(namespace, name, Some(new));
            }
        }
    }

    /// The worst of what the scopes that have not answered yet last failed with. A reader that
    /// wants the cluster and namespaces too is told by the namespaces, as when the cluster fails.
    fn remembered(&self, state: &State, wants: &Wants) -> Option<MetricsState> {
        let mut refusals = self.refusals.lock().expect("refusals lock");
        wants
            .scopes
            .iter()
            .filter(|want| !(**want == Scope::Cluster && wants.scopes.len() > 1))
            .filter(|want| {
                state
                    .serving(want)
                    .is_none_or(|request| request.answer.is_none())
            })
            .filter_map(|want| refusals.recall(self.kind, want))
            .reduce(worse)
    }

    /// The worst state among the scopes that have answered or failed once, none while none has:
    /// a scope still waiting for its first answer adds nothing. A reader that wants the cluster
    /// and namespaces too is told by the namespaces while the cluster does not answer.
    fn health(&self, state: &State, wants: &Wants) -> Option<MetricsState> {
        let fallen_back = wants.cluster
            && wants.scopes.len() > 1
            && state
                .requests
                .get(&Scope::Cluster)
                .is_some_and(|request| !request.answers());
        wants
            .scopes
            .iter()
            .filter(|want| !(fallen_back && **want == Scope::Cluster))
            .filter_map(|want| {
                state
                    .serving(want)?
                    .answer
                    .as_ref()
                    .map(|answer| answer.health)
            })
            .reduce(worse)
    }
}

/// A scope is asked again one interval after its last answer, whatever it was: a server that
/// refuses is not worth more requests than one that answers. Clients abandoned meanwhile are
/// followed as the hub's upstreams follow them, and a credential failure is waited out as they
/// do ([`Rejected`]), or until another reader wants the scope.
async fn poll(board: Arc<Board>, scope: Scope, mut again: watch::Receiver<()>) {
    let mut api = board.api.clone();
    let mut undecodable = Repeats::default();
    loop {
        again.borrow_and_update();
        let version = loop {
            if let Some(version) = api.borrow_and_update().version() {
                break version;
            }
            if api.changed().await.is_err() {
                return;
            }
        };
        let clients = match board.hub.clients(&board.context).await {
            Ok(clients) => clients,
            Err(_) => {
                board.land(&scope, MetricsState::Unavailable, Samples::default(), None);
                tokio::select! {
                    () = tokio::time::sleep(INTERVAL) => {}
                    asked = again.changed() => if asked.is_err() { return },
                }
                continue;
            }
        };
        let over = clients.connections().abandoned();
        let attempt = async {
            let _turn = board
                .turns
                .acquire()
                .await
                .expect("the semaphore stays open");
            let (tried, under_way) = board.begin(&scope, &clients).await;
            let previous = board.answered(&scope);
            let clients = if tried.kept {
                &clients.kept()
            } else {
                &*clients
            };
            let fetched = fetch(clients, board.kind, version, &scope, previous.as_deref()).await;
            board.end(&scope, &tried, under_way, fetched.as_ref().err().copied());
            (tried, fetched)
        };
        let (tried, fetched) = tokio::select! {
            biased;
            () = abandoned(&clients) => {
                board.state().finishing.remove(&scope);
                continue;
            }
            ended = attempt => ended,
        };
        let refused = matches!(fetched, Err(Failure::Unauthorized));
        match fetched {
            Ok(samples) => {
                if let Some(followed) = undecodable.ended() {
                    tracing::info!(context = %board.context, followed, "metrics-server's answer decodes again");
                }
                board.land(&scope, MetricsState::Ready, samples, Some(&over));
            }
            Err(failure) => {
                if failure == Failure::Undecodable && undecodable.failed() {
                    tracing::error!(context = %board.context, code = %ErrorCode::AnswerUndecodable, "Twigo cannot decode metrics-server's answer");
                }
                let health = match failure {
                    Failure::Forbidden => MetricsState::Forbidden,
                    _ => MetricsState::Unavailable,
                };
                board.land(&scope, health, Samples::default(), Some(&over));
            }
        }
        let pause = async {
            if refused {
                tried.rejected.wait(&clients).await;
            } else {
                rest(&clients, INTERVAL).await;
            }
        };
        tokio::select! {
            asked = again.changed(), if refused => if asked.is_err() { return },
            () = pause => {}
        }
    }
}

pub struct Reader {
    context: Arc<Context>,
    kind: Kind,
    id: u64,
    feed: Arc<Mutex<Pending>>,
    wants: HashSet<Scope>,
}

impl Reader {
    pub(super) fn new(context: Arc<Context>, kind: Kind) -> Self {
        let (id, feed) = context.board(kind).join();
        Self {
            context,
            kind,
            id,
            feed,
            wants: HashSet::new(),
        }
    }

    pub fn api(&self) -> Api {
        self.context.api()
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// A scope no reader wants stops being polled at once, with no linger.
    pub fn want(&mut self, scopes: HashSet<Scope>) {
        self.set(scopes, true);
    }

    /// As [`want`](Self::want), with nobody asking for the plugin to run again: the details
    /// have a reader for each row they rest on.
    pub fn want_unasked(&mut self, scopes: HashSet<Scope>) {
        self.set(scopes, false);
    }

    fn set(&mut self, scopes: HashSet<Scope>, asks: bool) {
        if scopes != self.wants {
            let board = self.context.board(self.kind);
            board.want(self.id, scopes.clone(), asks);
            self.wants = scopes;
        }
    }

    pub fn wants(&self) -> &HashSet<Scope> {
        &self.wants
    }

    /// Whether every scope it wants has answered or failed once, and what the poller holds for
    /// it. The check comes first: an answer that lands between the two is in the update and
    /// counted by the next check, where one counted after the update could be left out of it.
    pub fn read(&self) -> (bool, Update) {
        self.read_with(|| {})
    }

    /// `between` runs after the check and before the drain, where a test places an answer.
    pub(super) fn read_with(&self, between: impl FnOnce()) -> (bool, Update) {
        let settled = self.context.board(self.kind).settled(self.id);
        between();
        (settled, self.drain())
    }

    /// The sample the answers hold of a key this reader wants, and none of another's.
    pub fn sample(&self, namespace: &str, name: &str) -> Option<Arc<Sample>> {
        self.context
            .board(self.kind)
            .sample(self.id, namespace, name)
    }

    pub fn drain(&self) -> Update {
        let board = self.context.board(self.kind);
        let state = board.state();
        let mut pending = self.feed.lock().expect("feed lock");
        let wants = state.members.get(&self.id).map(|member| &member.wants);
        let wants = wants.filter(|wants| !wants.scopes.is_empty());
        Update {
            state: wants.and_then(|wants| board.health(&state, wants)),
            remembered: wants.and_then(|wants| board.remembered(&state, wants)),
            resets: std::mem::take(&mut pending.resets),
            changes: pending
                .changes
                .drain()
                .map(|((namespace, name), sample)| Change {
                    namespace,
                    name,
                    sample,
                })
                .collect(),
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.context.board(self.kind).leave(self.id);
    }
}
