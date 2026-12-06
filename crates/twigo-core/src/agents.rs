//! What the pages hear of the agents connected to Twigo (ARCHITECTURE 6.4):
//! an agent that asked to read a context it has no grant on, which a page
//! offers to grant, and the end of that ask, which the core alone says, each
//! change of the clients and their grants, their last uses among them, so
//! that a page's list of them reads them again, what an agent opens in
//! Twigo's window, and each draft an agent's `diff` keeps and its end.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use jiff::Timestamp;
use tokio::sync::watch;
use tokio::time::Instant;
use twigo_ipc::{AgentEvent, DraftId, Opening, Space};
use twigo_kube::client::ProxyEnv;
use twigo_policy::{ClientId, ClusterDigest, Policy};

use crate::catalog::Contexts;
use crate::connections::Connections;
use crate::drafts::{Drafts, Kept};
use crate::windows::{Followers, Unfollow, WindowId};

/// How long the pages hear no second ask of one client for one context.
const QUIET: Duration = Duration::from_mins(1);

/// How long an ask waits for the person, as the window shows it.
const HELD: Duration = Duration::from_mins(10);

pub(crate) struct Agents {
    /// Whose grants an ask is weighed against before it is kept.
    policy: Arc<Policy>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    followers: Followers<AgentEvent>,
    /// Each client's last ask of a context, for ten minutes.
    asks: HashMap<(ClientId, String), Ask>,
    drafts: Drafts,
}

struct Ask {
    label: String,
    /// When the pages heard it, in milliseconds since the epoch.
    at: i64,
    told: Instant,
    /// Whether it still waits for the person: until a grant of its client and
    /// context, a Not now, the client forgotten or its grant holding again.
    waits: bool,
}

impl State {
    /// Drops the asks of more than ten minutes ago.
    fn expire(&mut self, now: Instant) {
        self.asks
            .retain(|_, ask| now.duration_since(ask.told) < HELD);
    }

    /// Tells every page that the ask of `client` for `context` ended.
    fn end(&mut self, client: ClientId, context: &str) {
        self.followers.tell_all(&AgentEvent::Dismissed {
            client: client.to_string(),
            context: context.to_owned(),
        });
    }

    /// Ends the drafts `ends` says end: every page puts each away.
    fn end_drafts(&mut self, ends: impl Fn(&Kept) -> bool) {
        for id in self.drafts.end_where(ends) {
            self.followers.tell_all(&AgentEvent::DraftEnded { id });
        }
    }

    /// The contexts of the asks that still wait for the person, and of the
    /// drafts.
    fn asked_for(&self) -> BTreeSet<String> {
        let mut contexts = self.drafts.contexts();
        contexts.extend(
            self.asks
                .iter()
                .filter(|(_, ask)| ask.waits)
                .map(|((_, context), _)| context.clone()),
        );
        contexts
    }

    /// The asks that still wait for the person, oldest first, each as the
    /// pages hear it.
    fn waiting(&self) -> Vec<AgentEvent> {
        let mut waiting: Vec<(i64, String, &str, &str)> = self
            .asks
            .iter()
            .filter(|(_, ask)| ask.waits)
            .map(|((client, context), ask)| (ask.at, client.to_string(), &**context, &*ask.label))
            .collect();
        waiting.sort_unstable();
        waiting
            .into_iter()
            .map(|(at, client, context, label)| AgentEvent::Asked {
                client,
                label: label.to_owned(),
                context: context.to_owned(),
                at,
            })
            .collect()
    }
}

impl Agents {
    pub(crate) fn new(policy: Arc<Policy>) -> Self {
        Self {
            policy,
            state: Mutex::default(),
        }
    }

    /// Tells every page each change of the clients and their grants, a
    /// grant's last use included, that `grants` ticks at, and each change of
    /// the contexts, which can move a granted context to another cluster or
    /// back, for as long as the policy and the catalog live; and after each,
    /// ends the asks that a grant answers again and the drafts of a context
    /// that reaches another cluster, or that the catalog no longer lists, by
    /// the cluster each context reaches now, which `connections` and `env`
    /// say without connecting.
    pub(crate) async fn follow_changes(
        &self,
        mut grants: watch::Receiver<u64>,
        mut contexts: watch::Receiver<Option<Arc<Contexts>>>,
        connections: &Connections,
        env: &watch::Sender<Option<ProxyEnv>>,
    ) {
        loop {
            let changed = tokio::select! {
                changed = grants.changed() => changed,
                changed = contexts.changed() => changed,
            };
            if changed.is_err() {
                return;
            }
            self.state().followers.tell_all(&AgentEvent::Changed);
            let listed = contexts.borrow().clone();
            let asked = self.state().asked_for();
            let named = asked
                .iter()
                .filter_map(|context| listed.as_ref()?.find(context));
            let env = env.borrow().clone();
            let mut reached = connections.reached(named, env.as_ref()).await;
            if listed.is_some() {
                for context in asked {
                    reached.entry(context).or_insert(None);
                }
            }
            self.answered(&reached);
        }
    }

    /// Ends each ask that still waits whose client's grant on its context was
    /// given on the cluster `reached` says the context reaches: every page
    /// puts it away, as at a grant, and no page that follows later hears it.
    /// Ends each draft of a context that `reached` says reaches another
    /// cluster than the draft's, or none.
    pub(crate) fn answered(&self, reached: &HashMap<String, Option<ClusterDigest>>) {
        let mut state = self.state();
        state.expire(Instant::now());
        let holds = |client: ClientId, context: &str| {
            let Some(&Some(cluster)) = reached.get(context) else {
                return false;
            };
            let Ok(Some(held)) = self.policy.client(client) else {
                return false;
            };
            held.contexts()
                .get(context)
                .is_some_and(|grant| grant.cluster() == cluster)
        };
        let mut ended = Vec::new();
        state.asks.retain(|(client, context), ask| {
            let ends = ask.waits && holds(*client, context);
            if ends {
                ended.push((*client, context.clone()));
            }
            !ends
        });
        for (client, context) in ended {
            state.end(client, &context);
        }
        state.end_drafts(|kept| {
            reached
                .get(&kept.draft.context)
                .is_some_and(|&reached| reached != Some(kept.cluster))
        });
    }

    /// `send` gets what `window` hears of the agents from now on, the asks
    /// that still wait for the person and the drafts kept first, oldest
    /// first, until it says the page is gone or the page drops what this
    /// returns; none for a page that ended.
    pub(crate) fn follow(
        self: &Arc<Self>,
        window: &WindowId,
        send: impl FnMut(AgentEvent) -> bool + Send + 'static,
    ) -> Option<Unfollow> {
        let mut state = self.state();
        if window.ended() {
            return None;
        }
        let turn = state.followers.insert(window, Box::new(send));
        state.expire(Instant::now());
        let mut told = state.waiting();
        told.extend(state.drafts.told());
        for event in told {
            if !state.followers.tell(window, event) {
                break;
            }
        }
        let (agents, window) = (Arc::downgrade(self), window.clone());
        Some(Unfollow::new(turn, move || {
            if let Some(agents) = agents.upgrade() {
                agents.state().followers.remove(&window, turn);
            }
        }))
    }

    /// Tells every page that the client `client`, named `label`, asked to
    /// read `context`, unless they heard so less than a minute ago, and
    /// keeps the ask for the pages that follow later. Nothing where the
    /// grants, read under the lock that a grant's or a forget's end of an
    /// ask takes, hold no such client, or a grant of its on `context` that
    /// answers the ask: one on `reached`, the cluster the context's clients
    /// reach where the call built them, else any.
    pub(crate) fn asked(
        &self,
        client: ClientId,
        label: &str,
        context: &str,
        reached: Option<ClusterDigest>,
    ) {
        let now = Instant::now();
        let mut state = self.state();
        let Ok(Some(held)) = self.policy.client(client) else {
            return;
        };
        let answered = held
            .contexts()
            .get(context)
            .is_some_and(|grant| reached.is_none_or(|reached| grant.cluster() == reached));
        if answered {
            return;
        }
        state.expire(now);
        let key = (client, context.to_owned());
        if state
            .asks
            .get(&key)
            .is_some_and(|ask| now.duration_since(ask.told) < QUIET)
        {
            return;
        }
        let at = Timestamp::now().as_millisecond();
        state.asks.insert(
            key,
            Ask {
                label: label.to_owned(),
                at,
                told: now,
                waits: true,
            },
        );
        state.followers.tell_all(&AgentEvent::Asked {
            client: client.to_string(),
            label: label.to_owned(),
            context: context.to_owned(),
            at,
        });
    }

    /// Ends the ask of `client` for `context`, which a grant answered: every
    /// page puts it away.
    pub(crate) fn granted(&self, client: ClientId, context: &str) {
        let mut state = self.state();
        state.expire(Instant::now());
        let ask = state.asks.remove(&(client, context.to_owned()));
        if ask.is_some_and(|ask| ask.waits) {
            state.end(client, context);
        }
    }

    /// The person's Not now to the ask of `client` for `context`: every page
    /// hears it, no page that follows later hears the ask, and the client's
    /// next ask is heard once its quiet minute ends.
    pub(crate) fn dismissed(&self, client: ClientId, context: &str) {
        let mut state = self.state();
        if let Some(ask) = state.asks.get_mut(&(client, context.to_owned())) {
            ask.waits = false;
        }
        state.end(client, context);
    }

    /// Keeps `kept` for the person and tells every page, ending first its
    /// client's draft of the same object and its oldest past the most it
    /// keeps; nothing where its context `reaches` another cluster now, or
    /// none, or where the grants, read under the lock that a forget's or a
    /// withdrawal's end of a draft takes, hold no grant of its client on its
    /// context given on its cluster. Whether it was kept.
    pub(crate) fn drafted(&self, kept: Kept, reaches: Option<ClusterDigest>) -> bool {
        if reaches != Some(kept.cluster) {
            return false;
        }
        let mut state = self.state();
        let Ok(Some(held)) = self.policy.client(kept.client) else {
            return false;
        };
        let holds = held
            .contexts()
            .get(&kept.draft.context)
            .is_some_and(|grant| grant.cluster() == kept.cluster);
        if !holds {
            return false;
        }
        let draft = kept.draft.clone();
        for id in state.drafts.keep(kept) {
            state.followers.tell_all(&AgentEvent::DraftEnded { id });
        }
        state.followers.tell_all(&AgentEvent::Drafted { draft });
        true
    }

    /// The draft `id`, while it is kept.
    pub(crate) fn draft(&self, id: DraftId) -> Option<Arc<Kept>> {
        self.state().drafts.get(id).cloned()
    }

    /// Ends the draft `id`: every page puts it away.
    pub(crate) fn end_draft(&self, id: DraftId) {
        self.state().end_drafts(|kept| kept.draft.id == id);
    }

    /// Ends the drafts of `client` on `context`, whose grant there the
    /// person withdrew: every page puts each away.
    pub(crate) fn withdrawn(&self, client: ClientId, context: &str) {
        self.state()
            .end_drafts(|kept| kept.client == client && kept.draft.context == context);
    }

    /// Ends every ask and every draft of `client`, which the person forgot:
    /// every page puts each away.
    pub(crate) fn forgot(&self, client: ClientId) {
        let mut state = self.state();
        state.expire(Instant::now());
        let mut ended = Vec::new();
        state.asks.retain(|(asking, context), ask| {
            let gone = *asking == client;
            if gone && ask.waits {
                ended.push(context.clone());
            }
            !gone
        });
        for context in ended {
            state.end(client, &context);
        }
        state.end_drafts(|kept| kept.client == client);
    }

    /// Tells the page of `first`, else one other page, to open `opening` in
    /// the space that `space` makes, for the client the person named
    /// `label`; whether a page was told. With no page following, `space`
    /// never runs.
    pub(crate) fn open(
        &self,
        first: Option<&WindowId>,
        label: &str,
        opening: &Opening,
        space: impl FnOnce() -> Space,
    ) -> bool {
        let mut state = self.state();
        let mut pages = state.followers.pages();
        if let Some(at) = pages.iter().position(|page| Some(page) == first) {
            pages.swap(0, at);
        }
        if pages.is_empty() {
            return false;
        }
        let event = AgentEvent::Open {
            space: space(),
            opening: opening.clone(),
            label: label.to_owned(),
        };
        pages
            .iter()
            .any(|page| state.followers.tell(page, event.clone()))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("agents lock")
    }
}
