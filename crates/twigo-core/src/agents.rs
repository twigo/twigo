//! What the pages hear of the agents connected to Twigo (ARCHITECTURE 6.4):
//! an agent that asked to read a context it has no grant on, which a page
//! offers to grant, the person's Not now to it, each change of the clients
//! and their grants, their last uses among them, so that a page's list of
//! them reads them again, and what an agent opens in Twigo's window.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use jiff::Timestamp;
use tokio::sync::watch;
use tokio::time::Instant;
use twigo_ipc::{AgentEvent, Opening, Space};
use twigo_policy::ClientId;

use crate::windows::{Followers, Unfollow, WindowId};

/// How long the pages hear no second ask of one client for one context.
const QUIET: Duration = Duration::from_mins(1);

/// How long an ask waits for the person, as the window shows it.
const HELD: Duration = Duration::from_mins(10);

#[derive(Default)]
pub(crate) struct Agents {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    followers: Followers<AgentEvent>,
    /// Each client's last ask of a context, for ten minutes.
    asks: HashMap<(ClientId, String), Ask>,
}

struct Ask {
    label: String,
    /// When the pages heard it, in milliseconds since the epoch.
    at: i64,
    told: Instant,
    /// Whether it still waits for the person: until a grant of its client and
    /// context, a Not now or the client forgotten.
    waits: bool,
}

impl State {
    /// Drops the asks of more than ten minutes ago.
    fn expire(&mut self, now: Instant) {
        self.asks
            .retain(|_, ask| now.duration_since(ask.told) < HELD);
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
    /// Tells every page each change of the clients and their grants, a
    /// grant's last use included, that `changes` ticks at, for as long as
    /// the policy lives.
    pub(crate) async fn follow_grants(&self, mut changes: watch::Receiver<u64>) {
        while changes.changed().await.is_ok() {
            self.state().followers.tell_all(&AgentEvent::Changed);
        }
    }

    /// `send` gets what `window` hears of the agents from now on, the asks
    /// that still wait for the person first, until it says the page is gone
    /// or the page drops what this returns; none for a page that ended.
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
        for ask in state.waiting() {
            if !state.followers.tell(window, ask) {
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
    /// keeps the ask for the pages that follow later. Where its grant there
    /// `moved` to another cluster, the pages hear first that the clients
    /// changed, so that a page reads the grant's state before it weighs the
    /// ask.
    pub(crate) fn asked(&self, client: ClientId, label: &str, context: &str, moved: bool) {
        let now = Instant::now();
        let mut state = self.state();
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
        if moved {
            state.followers.tell_all(&AgentEvent::Changed);
        }
        state.followers.tell_all(&AgentEvent::Asked {
            client: client.to_string(),
            label: label.to_owned(),
            context: context.to_owned(),
            at,
        });
    }

    /// Forgets the ask of `client` for `context`, which a grant answered.
    pub(crate) fn granted(&self, client: ClientId, context: &str) {
        self.state().asks.remove(&(client, context.to_owned()));
    }

    /// The person's Not now to the ask of `client` for `context`: every page
    /// hears it, no page that follows later hears the ask, and the client's
    /// next ask is heard once its quiet minute ends.
    pub(crate) fn dismissed(&self, client: ClientId, context: &str) {
        let mut state = self.state();
        if let Some(ask) = state.asks.get_mut(&(client, context.to_owned())) {
            ask.waits = false;
        }
        state.followers.tell_all(&AgentEvent::Dismissed {
            client: client.to_string(),
            context: context.to_owned(),
        });
    }

    /// Forgets every ask of `client`, which the person forgot.
    pub(crate) fn forgot(&self, client: ClientId) {
        self.state().asks.retain(|(asking, _), _| *asking != client);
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
