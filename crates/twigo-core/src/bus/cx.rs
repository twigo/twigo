//! What the bus gives an action: a context to plan with, and one for its
//! run (ARCHITECTURE 5.1).

use std::sync::{Arc, Weak};

use jiff::Timestamp;
use twigo_ipc::{ErrorCode, IpcError, PreviewId};
use twigo_kube::client::Clients;
use twigo_policy::{Attributes, Connection, Steward};

use super::{Bus, ContextClients, FromPreview, Kept, Progress};
use crate::Window;
use crate::actions::undo::Revert;
use crate::actions::{Prepared, rollback};

/// What an action plans with for a page: the policy refuses the writes it
/// knows of before it reads anything, and the clients it reads with are bound
/// to their connection, the one the plan then runs on.
pub(crate) struct PlanCx<'a> {
    pub(super) bus: &'a Bus,
    pub(super) window: &'a Window,
    /// What the plan stands on once it took a preview or an undo, or read
    /// with clients: the first of them, as a preview's read and the action an
    /// undo puts back came before any read of the plan's own.
    pub(super) connection: Option<Option<Connection>>,
}

impl PlanCx<'_> {
    /// Refuses `writes`, which `command` on `target` is known to send, before
    /// anything is read: a command the gate refuses leaves one `refused` line
    /// in the audit log, not one per write.
    pub(crate) fn authorize(
        &self,
        context: &str,
        command: &str,
        target: &str,
        writes: &[Attributes],
    ) -> Result<(), IpcError> {
        self.bus.authorize(context, command, target, writes)
    }

    /// The page the plan is made for, which a session its run opens belongs
    /// to.
    pub(crate) fn page(&self) -> Weak<Window> {
        self.window.weak()
    }

    /// The context's clients, whose connection the plan runs on unless it
    /// stands on one already.
    pub(crate) async fn clients(&mut self, context: &str) -> Result<Arc<Clients>, IpcError> {
        let clients = (self.bus.clients)(context).await?;
        self.connection.get_or_insert(clients.connection());
        Ok(clients)
    }

    /// The clients for a dry run that the plan shows before it asks
    /// ([`Bus::previewing`]).
    pub(crate) fn previewing(&self, clients: &Clients, dry_run: &Attributes) -> Clients {
        self.bus.previewing(clients, dry_run)
    }

    /// Takes what an apply's preview prepared ([`PlanCx::take`]).
    pub(crate) fn take_preview(
        &mut self,
        id: PreviewId,
    ) -> Result<(Prepared, FromPreview), IpcError> {
        match self.take(id, |kept| matches!(kept, Kept::Apply(_)))? {
            (Kept::Apply(prepared), from) => Ok((prepared, from)),
            _ => unreachable!("checked as it was taken"),
        }
    }

    /// Takes what a rollback's preview prepared ([`PlanCx::take`]).
    pub(crate) fn take_rollback(
        &mut self,
        id: PreviewId,
    ) -> Result<(rollback::Prepared, FromPreview), IpcError> {
        match self.take(id, |kept| matches!(kept, Kept::Rollback(_)))? {
            (Kept::Rollback(prepared), from) => Ok((prepared, from)),
            _ => unreachable!("checked as it was taken"),
        }
    }

    /// Takes what a preview of the kind `of` prepared, with the preview it
    /// came from, once the policy lets its writes, so a refused one, or one
    /// of another kind, stays for its page; the plan stands on the
    /// connection the preview read with.
    fn take(
        &mut self,
        id: PreviewId,
        of: impl FnOnce(&Kept) -> bool,
    ) -> Result<(Kept, FromPreview), IpcError> {
        let (kept, from) = self.bus.take_preview(self.window, id, |kept| {
            if !of(kept) {
                return Err(IpcError::new(
                    ErrorCode::BusNotWaiting,
                    format!("preview {} is of another command", id.0),
                ));
            }
            let (command, target) = kept.audited();
            self.authorize(kept.context(), command, &target, kept.writes())
        })?;
        self.connection.get_or_insert(kept.connection());
        Ok((kept, from))
    }

    /// The space's undo while it lasts, with the connection of the action it
    /// puts back, which the plan stands on.
    pub(crate) fn undo(&mut self, space: &str) -> Option<(u64, Option<Connection>, Revert)> {
        let (id, connection, revert) = self.bus.undos.get(space, Timestamp::now())?;
        self.connection.get_or_insert(connection);
        Some((id, connection, revert))
    }
}

/// What a plan's run sends with: how it tells the webview how it goes and
/// hears to stop, and the clients of its context once the bus checked that
/// they reach the cluster the plan was made for, which send the writes the
/// plan lists and no other.
pub(crate) struct RunCx {
    pub progress: Progress,
    pub(super) context: String,
    pub(super) connection: Option<Connection>,
    pub(super) clients: ContextClients,
    pub(super) steward: Arc<Steward>,
    pub(super) writes: Vec<Attributes>,
}

impl RunCx {
    /// The clients of the plan's context for its writes, refused once it
    /// names another cluster than when the plan was made: the run then
    /// `sent` nothing, as in `scaled nothing`.
    pub(crate) async fn clients(&self, sent: &str) -> Result<Arc<Clients>, IpcError> {
        let clients = (self.clients)(&self.context).await?;
        if clients.connection() != self.connection {
            return Err(IpcError::new(
                ErrorCode::ActionClusterChanged,
                format!(
                    "{} names another cluster now than when Twigo asked, so it {sent}",
                    self.context
                ),
            ));
        }
        Ok(Arc::new(clients.planned(&self.steward, &self.writes)))
    }
}

#[cfg(test)]
impl Bus {
    /// What a run of a plan made on `context` for `connection`, which lists
    /// no write, sends with, its events dropped.
    pub(crate) fn run_cx(&self, context: &str, connection: Option<Connection>) -> RunCx {
        RunCx {
            progress: Progress::new(|_| true).0,
            context: context.to_owned(),
            connection,
            clients: Arc::clone(&self.clients),
            steward: Arc::clone(&self.steward),
            writes: Vec::new(),
        }
    }
}
