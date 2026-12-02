//! Why a forward fails and what starts it again.

use twigo_ipc::{ErrorCode, IpcError};
use twigo_kube::errors::{Class, classify, request};

/// An error that fails a forward. Only a watch of the target itself that
/// finds it missing and a 404 on the upgrade to a pod that is the target say
/// the target is gone, which a forward looks at again with its next
/// connection: no other error becomes one by its class, since the hub answers
/// `NotFound` as well for a context that no source lists and for a list the
/// server does not have.
#[derive(Debug, Clone)]
pub(super) struct Cause {
    error: IpcError,
    lift: Lift,
}

/// What starts a failed forward again besides a person's start or resume
/// and a lifted refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lift {
    /// Nothing else.
    Asked,
    /// Its target was gone: its next connection looks at it again.
    Connection,
    /// The cluster refused the credentials: its space connecting, which
    /// builds the context's clients anew, proves it, and so does a sign-in
    /// the person started. Trying again at each connection would run a
    /// credential plugin again and again.
    Clients,
}

impl Cause {
    /// A watch of the target itself lists nothing.
    pub(super) fn gone(label: &str, name: &str) -> Self {
        Self {
            error: IpcError::new(ErrorCode::TargetGone, format!("{label} {name} is gone")),
            lift: Lift::Connection,
        }
    }

    /// The upgrade to the pod answered 404: a pod that is the target is
    /// gone, and one behind a Service or a workload is avoided in its words.
    pub(super) fn upgrade(error: &kube::Error) -> Option<Self> {
        (classify(error) == Class::NotFound).then(|| Self {
            error: request(error),
            lift: Lift::Connection,
        })
    }

    pub(super) fn credential(error: IpcError) -> Self {
        Self {
            error,
            lift: Lift::Clients,
        }
    }

    pub(super) fn is_gone(&self) -> bool {
        self.lift == Lift::Connection
    }

    pub(super) fn lift(&self) -> Lift {
        self.lift
    }

    pub(super) fn error(&self) -> &IpcError {
        &self.error
    }

    pub(super) fn into_error(self) -> IpcError {
        self.error
    }
}

impl From<IpcError> for Cause {
    fn from(error: IpcError) -> Self {
        Self {
            error,
            lift: Lift::Asked,
        }
    }
}
