//! Who is asking (ARCHITECTURE 6.4), which the layer knows from the clients
//! the request came through.

use twigo_ipc::{BlockReason, Mode, RequestClass};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Actor {
    /// The webview's views and commands, the hub and discovery. Its commands
    /// confirm above the layer.
    Ui,
    /// A terminal, reading Secrets as the user's own shell does.
    Terminal,
}

impl Actor {
    /// As the audit log names it.
    pub fn name(self) -> &'static str {
        match self {
            Actor::Ui => "ui",
            Actor::Terminal => "terminal",
        }
    }

    /// What the mode does with the class: reads, dry runs and reads of
    /// Secrets always pass, as both actors read Secrets in any mode. In
    /// `guarded` the UI's write or exec passes, and a terminal's only when
    /// `approved` says the person allowed it: only a terminal's request
    /// takes an approval.
    pub(crate) fn decide(
        self,
        class: RequestClass,
        mode: Mode,
        allow_port_forward: bool,
        approved: impl Fn() -> bool,
    ) -> Result<(), BlockReason> {
        match (class, mode) {
            (RequestClass::Read | RequestClass::DryRun | RequestClass::SecretRead, _) => Ok(()),
            (_, Mode::ReadWrite) | (RequestClass::Forward, Mode::Guarded) => Ok(()),
            (RequestClass::Forward, Mode::ReadOnly) if allow_port_forward => Ok(()),
            (RequestClass::Write | RequestClass::Exec, Mode::Guarded) => match self {
                Actor::Ui => Ok(()),
                Actor::Terminal if approved() => Ok(()),
                Actor::Terminal => Err(BlockReason::NoApproval),
            },
            (_, Mode::ReadOnly) => Err(BlockReason::Mode),
        }
    }
}
