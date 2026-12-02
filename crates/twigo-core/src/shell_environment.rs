//! The login shell's environment (ARCHITECTURE 6.1), which the core
//! resolves as it starts and again when the person retries, and which the
//! windows follow.

use twigo_env::{Reason, Status};
use twigo_ipc::{ErrorCode, IpcError, ShellEnvironment};

use crate::Core;
use crate::windows::{Follows, Unfollow, Window};

/// The seam of a resolution, as `TWIGO_PANIC` names it.
const ITEM: &str = "shell environment";

impl Core {
    /// Resolves the login shell's environment; one that panics leaves
    /// Twigo's own, as a failure does, so a retry resolves again.
    pub(crate) async fn resolve_environment(&self) {
        if twigo_panic::contain(ITEM, self.environment.resolve())
            .await
            .is_err()
        {
            self.environment.panicked();
        }
    }

    /// Resolves the login shell's environment again after a failure; does
    /// nothing otherwise.
    pub async fn retry_shell_environment(&self) {
        if self.environment.retry() {
            self.resolve_environment().await;
        }
    }

    /// Where the login shell's environment stands; then `send` gets each
    /// change, until it says the page is gone. Async, as it spawns.
    pub async fn follow_shell_environment(
        &self,
        window: &Window,
        mut send: impl FnMut(ShellEnvironment) -> bool + Send + 'static,
    ) -> ShellEnvironment {
        let turn = window.id().turn();
        let mut status = self.environment.subscribe();
        let current = shown(&status.borrow_and_update());
        let follower = tokio::spawn(async move {
            while status.changed().await.is_ok() {
                let next = shown(&status.borrow_and_update());
                if !send(next) {
                    return;
                }
            }
        });
        window.follow(Follows::Environment, Unfollow::task(turn, follower));
        current
    }
}

fn shown(status: &Status) -> ShellEnvironment {
    match status {
        Status::Resolving => ShellEnvironment::Resolving,
        Status::Resolved(_) => ShellEnvironment::Resolved,
        Status::Failed { failure, .. } => ShellEnvironment::Failed {
            shell: failure.shell.display().to_string(),
            reason: IpcError::new(
                match failure.reason {
                    Reason::Panicked => ErrorCode::InternalPanic,
                    _ => ErrorCode::EnvironmentUnresolved,
                },
                failure.reason.to_string(),
            ),
            output: failure.output.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use twigo_env::{Failure, ShellEnv};

    use super::*;

    #[test]
    fn a_shell_that_gave_no_environment_reaches_the_window_with_its_code() {
        let status = Status::Failed {
            env: Arc::new(ShellEnv::from_iter([])),
            failure: Arc::new(Failure {
                shell: "/bin/zsh".into(),
                reason: Reason::Timeout,
                output: String::new(),
            }),
        };
        let ShellEnvironment::Failed { reason, .. } = shown(&status) else {
            panic!("the status failed");
        };
        assert_eq!(reason.code, ErrorCode::EnvironmentUnresolved);
        assert!(reason.message.starts_with("did not answer"), "{reason:?}");
    }
}
