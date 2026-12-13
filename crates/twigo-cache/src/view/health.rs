//! The health a list of a kind that owns pods joins to its rows (ARCHITECTURE 3.4): a row is
//! `failing` where a pod of its workload fails, `pending` where one waits or the row's Ready says
//! that pods are short, else `healthy`.

use std::sync::Arc;

use twigo_ipc::PodsJoin;

use super::QueryView;
use super::layout::Reads;
use crate::hub::JoinRead;
use crate::owners::{Changed, Owners, Standing};
use crate::store::RowKey;
use crate::table::Row;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Health {
    #[default]
    Healthy,
    Pending,
    Failing,
}

impl Health {
    pub(super) fn word(self) -> &'static str {
        match self {
            Health::Healthy => "healthy",
            Health::Pending => "pending",
            Health::Failing => "failing",
        }
    }
}

pub(super) struct Pods {
    owners: Owners,
    state: PodsJoin,
}

impl QueryView {
    /// The list joins the pods of its rows from now on, as a Health column.
    pub fn joining(&mut self) {
        self.pods = Some(Pods {
            owners: Owners::default(),
            state: PodsJoin::Read,
        });
        self.dirty = true;
        self.rebuild();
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
        match standing {
            Some(Standing::Failing) => Health::Failing,
            Some(Standing::Waiting) => Health::Pending,
            None if self.layout.short(row) => Health::Pending,
            None => Health::Healthy,
        }
    }

    /// What its pods and ReplicaSets changed: the rows whose workloads' pods now say another
    /// health are placed again, and the column comes or goes with whether the pods are read.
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
            let reading = self.reads();
            self.dirty = true;
            if let Some(pods) = &mut self.pods {
                pods.state = read.state;
            }
            if self.reads() != reading {
                self.rebuild();
                return;
            }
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
