//! What a space keeps of its forwards (ARCHITECTURE 4.6, 4.8): the forwards
//! and the local port each target's port had last, which removing a forward
//! leaves, and the id the last forward got.

use serde::{Deserialize, Serialize};
use twigo_ipc::{ForwardId, ForwardTarget};

use crate::state::{Named, Section, State};

/// A space's forwards, which only the port-forward manager writes.
pub(crate) struct SavedForwards;

impl Section for SavedForwards {
    const KEY: &'static str = "forwards";
    type Value = Saved;

    fn names(saved: &Saved, named: &mut Named) {
        for forward in &saved.forwards {
            named.namespaces.insert(forward.target.namespace.clone());
            named.objects.insert(forward.target.name.clone());
        }
    }
}

/// The id the last forward got, in the app's scope, so that no id is used
/// twice across restarts.
pub(crate) struct LastForward;

impl Section for LastForward {
    const KEY: &'static str = "forwards/last";
    type Value = u32;
}

/// The next forward's id, which is greater than every one given before, this
/// run or earlier, and `taken` ones the table holds.
pub(crate) fn next_id(state: &State, taken: u32) -> ForwardId {
    state.update_app::<LastForward, _>(|last| {
        *last = (*last).max(taken) + 1;
        ForwardId(*last)
    })
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Saved {
    #[serde(default)]
    pub forwards: Vec<SavedForward>,
    #[serde(default)]
    pub ports: Vec<Remembered>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SavedForward {
    pub id: ForwardId,
    pub target: ForwardTarget,
    pub kind: String,
    pub port: u16,
    pub port_name: Option<String>,
    pub app_protocol: Option<String>,
    pub local: u16,
    pub detour: bool,
    /// Whether it listens: a stopped forward is kept, not started again.
    pub runs: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Remembered {
    pub target: ForwardTarget,
    pub port: u16,
    pub local: u16,
}
