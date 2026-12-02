//! Who is asking (ARCHITECTURE 6.4), which the layer knows from the clients
//! the request came through.

use twigo_ipc::{BlockReason, Mode, RequestClass};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Actor {
    /// The webview's views and commands, the hub and discovery. It writes
    /// only through the clients of a plan a person confirmed.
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

    /// What the mode does with the class, on a context nobody marked where
    /// `unmarked`: reads, dry runs and reads of Secrets always pass, as both
    /// actors read Secrets in any mode. A write or an exec passes only where
    /// `approved` says the person allowed it: the UI's in every mode once a
    /// plan they confirmed lists it, and then as the mode lets it; a
    /// terminal's in `guarded` by an approval its request asked for.
    pub(crate) fn decide(
        self,
        class: RequestClass,
        mode: Mode,
        unmarked: bool,
        allow_port_forward: bool,
        approved: impl Fn() -> bool,
    ) -> Result<(), BlockReason> {
        use RequestClass::{DryRun, Exec, Forward, Read, SecretRead, Write};
        match (class, mode) {
            (Read | DryRun | SecretRead, _) => Ok(()),
            (Write | Exec, _) if self == Actor::Ui && !approved() => Err(BlockReason::Unplanned),
            (Write | Exec, _) if unmarked => Err(BlockReason::Unmarked),
            (_, Mode::ReadWrite) | (Forward, Mode::Guarded) => Ok(()),
            (Forward, Mode::ReadOnly) if allow_port_forward => Ok(()),
            (Write | Exec, Mode::Guarded) => match self {
                Actor::Ui => Ok(()),
                Actor::Terminal if approved() => Ok(()),
                Actor::Terminal => Err(BlockReason::NoApproval),
            },
            (_, Mode::ReadOnly) => Err(BlockReason::Mode),
        }
    }
}
