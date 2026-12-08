//! How the core's errors reach the webview (`IpcError`).

use std::fmt::Display;
use std::path::Path;

use twigo_cache::hub::ConnectError;
use twigo_ipc::{ErrorCode, IpcError};
use twigo_kube::errors::Class;
use twigo_policy::Refused;
use twigo_policy::friction::Unmet;

use crate::ClientsError;

/// No source lists the context: the one place that says so, for a command, a session, a policy
/// change and the webview's own ask.
pub(crate) fn unlisted(context: &str) -> IpcError {
    IpcError::new(
        ErrorCode::ContextNotListed,
        format!("no source lists the context {context:?}"),
    )
}

/// The core is gone, as it is once the app quits.
pub(crate) fn quitting() -> IpcError {
    IpcError::new(ErrorCode::AppQuitting, "Twigo is quitting")
}

/// A file Twigo writes for the person or a process could not be written.
pub(crate) fn unwritten(path: &Path, error: impl Display) -> IpcError {
    IpcError::new(
        ErrorCode::FileUnwritten,
        format!("could not write {}: {error}", path.display()),
    )
}

impl From<&ClientsError> for IpcError {
    fn from(error: &ClientsError) -> Self {
        let code = match error {
            ClientsError::NoContext(context) => return unlisted(context),
            ClientsError::NoPlugin(_) => ErrorCode::ContextNoPlugin,
            ClientsError::Invalid(..) | ClientsError::Connect(..) => ErrorCode::ContextInvalid,
            ClientsError::Oidc(..) => ErrorCode::CredentialsOidcConfig,
            ClientsError::Missing(..) => ErrorCode::CredentialsPluginMissing,
            ClientsError::Denied(..) => ErrorCode::CredentialsPluginDenied,
            ClientsError::Untrusted(..) => ErrorCode::CredentialsUntrusted,
        };
        IpcError::new(code, error.to_string())
    }
}

impl From<&ClientsError> for ConnectError {
    fn from(error: &ClientsError) -> Self {
        let class = match error {
            ClientsError::Missing(..) | ClientsError::Denied(..) | ClientsError::Untrusted(..) => {
                Class::Credential { unanswered: false }
            }
            ClientsError::NoContext(_) | ClientsError::NoPlugin(_) => Class::NotFound,
            ClientsError::Invalid(..) | ClientsError::Oidc(..) | ClientsError::Connect(..) => {
                Class::Refused
            }
        };
        ConnectError::new(IpcError::from(error), class)
    }
}

pub(crate) fn refused(error: &Refused) -> IpcError {
    let code = match error {
        Refused::PolicyFile(..) => ErrorCode::PolicyFileSetsMode,
        Refused::PolicyFileUnreadable(_) => ErrorCode::PolicyFileUnreadable,
        Refused::ProtectionUnreadable(_) => ErrorCode::ProtectionUnreadable,
        Refused::Unsaved(..) => ErrorCode::ProtectionUnsaved,
        Refused::ProtectionReadable(_) => ErrorCode::ProtectionReadable,
        Refused::Restored(_) => ErrorCode::ProtectionRestored,
        Refused::Unmoved(..) => ErrorCode::ProtectionUnmoved,
        Refused::NotLocked(..) => ErrorCode::PolicyNotLocked,
        Refused::Unlisted(context) => return unlisted(context),
        Refused::Changed(_) => ErrorCode::PolicyChanged,
    };
    IpcError::new(code, error.to_string())
}

/// What the webview is told of a friction the person did not go through.
pub(crate) fn unmet(error: &Unmet) -> IpcError {
    let code = match error {
        Unmet::Countdown => ErrorCode::ConfirmCountdown,
        Unmet::Typed(_) => ErrorCode::ConfirmNameMismatch,
    };
    IpcError::new(code, error.to_string())
}
