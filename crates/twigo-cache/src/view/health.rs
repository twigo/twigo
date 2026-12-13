//! The health a list of a kind that owns pods joins to its rows (ARCHITECTURE 3.4): a row is
//! `failing` where a pod of its workload fails, `pending` where one waits or the row's Ready says
//! that pods are short, else `healthy`; none in a namespace whose pods the cluster refused where
//! the row's own columns say none.

use std::sync::Arc;

use twigo_ipc::PodsJoin;

use super::QueryView;
use super::layout::Reads;
use crate::hub::{Delta, JoinRead};
use crate::owners::{Changed, Owners, Standing};
use crate::store::RowKey;
use crate::table::Row;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Health {
    #[default]
    Healthy,
    Pending,
    Failing,
    /// Its pods were not read, and its own columns say nothing of it.
    Unknown,
}

impl Health {
    /// What its cell says; none where it is not known.
    pub(super) fn word(self) -> Option<&'static str> {
        match self {
            Health::Healthy => Some("healthy"),
            Health::Pending => Some("pending"),
            Health::Failing => Some("failing"),
            Health::Unknown => None,
        }
    }
}

pub(super) struct Pods {
    owners: Owners,
    state: PodsJoin,
}

impl QueryView {
    /// The list joins the pods of its rows, as a Health column laid out when its columns come:
    /// called on a view that holds none yet.
    pub fn joining(&mut self) {
        self.pods = Some(Pods {
            owners: Owners::default(),
            state: PodsJoin::Read,
        });
    }

    pub(super) fn reads(&self) -> Option<Reads> {
        self.pods.as_ref().map(|pods| match pods.state {
            PodsJoin::Read | PodsJoin::RefusedIn { .. } => Reads::Pods,
            PodsJoin::PastShare | PodsJoin::Refused { .. } => Reads::NoPods,
        })
    }

    /// Whether the list reads the pods of its rows, and why not, as the webview is told.
    pub(super) fn joined(&self) -> Option<&PodsJoin> {
        self.pods.as_ref().map(|pods| &pods.state)
    }

    /// A list of ReplicaSets reads which of its pods each replaced from its own rows, which come
    /// before they are placed.
    pub(super) fn take_replica_sets(&mut self, delta: &Delta<Row>) {
        if self.spec.replica_sets
            && let Some(pods) = &mut self.pods
        {
            pods.owners.replica_sets(delta);
        }
    }

    pub(super) fn health_of(&self, row: &Row) -> Health {
        let Some(pods) = self.pods.as_ref().filter(|_| self.layout.health) else {
            return Health::default();
        };
        if let Some(ended) = self.layout.ended(row) {
            return ended;
        }
        let standing = row
            .meta
            .uid
            .as_deref()
            .and_then(|uid| pods.owners.standing(uid));
        match (standing, self.layout.short(row)) {
            (Some(Standing::Failing), _) => Health::Failing,
            (Some(Standing::Waiting), _) | (None, Some(true)) => Health::Pending,
            (None, None) if refused_in(&pods.state, row) => Health::Unknown,
            (None, _) => Health::Healthy,
        }
    }

    /// What its pods and ReplicaSets changed: the rows whose workloads' pods now say another
    /// health are placed again, and every row where whether and where the pods are read changed,
    /// the column coming or going with it.
    pub fn join(&mut self, read: JoinRead) {
        let Some(pods) = &mut self.pods else {
            return;
        };
        let mut changed = Changed::new();
        if let Some(delta) = &read.replica_sets {
            changed.extend(pods.owners.replica_sets(delta));
        }
        if let Some(delta) = &read.pods {
            changed.extend(pods.owners.pods(delta));
        }
        if pods.state != read.state {
            pods.state = read.state;
            self.dirty = true;
            self.rebuild();
            return;
        }
        for uid in changed {
            let key = RowKey::Uid(uid);
            let Some(tracked) = self.rows.get(&key) else {
                continue;
            };
            if tracked
                .entry
                .as_ref()
                .is_some_and(|entry| entry.health == self.health_of(&tracked.row))
            {
                continue;
            }
            let row = Arc::clone(&tracked.row);
            let sample = self.remove(&key);
            self.insert(row, sample);
            self.dirty = true;
        }
    }
}

/// The row is of a namespace whose pods the cluster refused while it answered in others.
fn refused_in(state: &PodsJoin, row: &Row) -> bool {
    let PodsJoin::RefusedIn { namespaces, .. } = state else {
        return false;
    };
    row.meta
        .namespace
        .as_deref()
        .is_some_and(|namespace| namespaces.iter().any(|name| name == namespace))
}
