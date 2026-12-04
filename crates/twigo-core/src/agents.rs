//! What the pages hear of the agents connected to Twigo (ARCHITECTURE 6.4):
//! an agent that asked to read a context it has no grant on, which a page
//! offers to grant, each change of the clients and their grants, so that a
//! page's list of them reads them again, and what an agent opens in Twigo's
//! window.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use jiff::Timestamp;
use tokio::time::Instant;
use twigo_ipc::{AgentEvent, Space};
use twigo_policy::ClientId;

use crate::windows::{Followers, Unfollow, WindowId};

/// How long the pages hear no second ask of one client for one context.
const QUIET: Duration = Duration::from_mins(1);

#[derive(Default)]
pub(crate) struct Agents {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    followers: Followers<AgentEvent>,
    /// When the pages last heard each client's ask of a context, for a
    /// minute.
    told: HashMap<(ClientId, String), Instant>,
}

impl Agents {
    /// `send` gets what `window` hears of the agents from now on, until it
    /// says the page is gone or the page drops what this returns; none for a
    /// page that ended.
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
        let (agents, window) = (Arc::downgrade(self), window.clone());
        Some(Unfollow::new(turn, move || {
            if let Some(agents) = agents.upgrade() {
                agents.state().followers.remove(&window, turn);
            }
        }))
    }

    /// Tells every page that the client `client`, named `label`, asked to
    /// read `context`, unless they heard so less than a minute ago.
    pub(crate) fn asked(&self, client: ClientId, label: &str, context: &str) {
        let now = Instant::now();
        let mut state = self.state();
        state
            .told
            .retain(|_, told| now.duration_since(*told) < QUIET);
        let key = (client, context.to_owned());
        if state.told.contains_key(&key) {
            return;
        }
        state.told.insert(key, now);
        state.followers.tell_all(&AgentEvent::Asked {
            client: client.to_string(),
            label: label.to_owned(),
            context: context.to_owned(),
            at: Timestamp::now().as_millisecond(),
        });
    }

    /// Tells the page of `first`, else one other page, to open `address`, an
    /// editor of `space`; whether a page was told.
    pub(crate) fn open(&self, first: Option<&WindowId>, space: Space, address: String) -> bool {
        let event = AgentEvent::Open { space, address };
        let mut state = self.state();
        first.is_some_and(|first| state.followers.tell(first, event.clone()))
            || state.followers.tell_one(&event)
    }

    /// Tells every page that the clients or their grants changed.
    pub(crate) fn changed(&self) {
        self.state().followers.tell_all(&AgentEvent::Changed);
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("agents lock")
    }
}
