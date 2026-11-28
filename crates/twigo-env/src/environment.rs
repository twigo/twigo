use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::watch;

use crate::{Failure, Reason, ShellEnv, login_shell, resolve};

/// Where the login shell's environment stands. Connecting to a cluster
/// waits for anything but `Resolving`.
#[derive(Debug, Clone)]
pub enum Status {
    Resolving,
    Resolved(Arc<ShellEnv>),
    /// Twigo proceeds with its own process environment.
    Failed {
        env: Arc<ShellEnv>,
        failure: Arc<Failure>,
    },
}

/// The login shell's environment for the whole app, resolved once at
/// startup and again when the user retries after a failure.
pub struct Environment {
    shell: PathBuf,
    /// What Twigo proceeds with when the shell's is unknown.
    own: Arc<ShellEnv>,
    status: watch::Sender<Status>,
}

impl Default for Environment {
    fn default() -> Self {
        Self::new(login_shell(), ShellEnv::from_process())
    }
}

impl Environment {
    /// The environment of `shell`, or `own` where that is unknown.
    pub fn new(shell: PathBuf, own: ShellEnv) -> Self {
        Self {
            shell,
            own: Arc::new(own),
            status: watch::Sender::new(Status::Resolving),
        }
    }

    /// Resolves the shell's environment: at startup, which the status starts
    /// out waiting for, and after a retry.
    pub async fn resolve(&self) {
        match resolve(&self.shell).await {
            Ok(env) => {
                self.status.send_replace(Status::Resolved(Arc::new(env)));
            }
            Err(failure) => {
                tracing::warn!(%failure, "the login shell's environment is unknown");
                self.fail(failure);
            }
        }
    }

    /// Turns a failed status back to `Resolving` for a retry, and says
    /// whether it had failed; nothing changes otherwise.
    pub fn retry(&self) -> bool {
        self.status.send_if_modified(|status| {
            let failed = matches!(status, Status::Failed { .. });
            if failed {
                *status = Status::Resolving;
            }
            failed
        })
    }

    /// Proceeds with Twigo's own environment after a resolution that
    /// panicked.
    pub fn panicked(&self) {
        self.fail(Failure {
            shell: self.shell.clone(),
            reason: Reason::Panicked,
            output: String::new(),
        });
    }

    pub fn subscribe(&self) -> watch::Receiver<Status> {
        self.status.subscribe()
    }

    fn fail(&self, failure: Failure) {
        self.status.send_replace(Status::Failed {
            env: Arc::clone(&self.own),
            failure: Arc::new(failure),
        });
    }
}
