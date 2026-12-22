//! Exec credential plugins (ARCHITECTURE 6.2), which Twigo runs rather than
//! kube: kube runs one with a blocking `Command::output`, no timeout and the
//! terminal's stdin and stderr, three times for each client it builds
//! (`kube-client/src/client/auth/mod.rs`, `client/builder.rs`).

mod allow;
mod exec;
mod lookup;
mod oidc;
mod output;
mod run;
mod sign_in;
mod source;
#[cfg(test)]
mod tests;

pub(crate) use exec::token_or_basic;
pub use exec::{ApiVersion, Exec, ExecError, Mode, Plugin};
pub(crate) use lookup::clean;
pub use oidc::{Oidc, OidcEntry, OidcError};
pub use output::{Credential, OutputError};
pub use run::RunError;
pub use source::{CredentialError, Registry, Source, Status, Timeouts};

/// Where a context's credential comes from when Twigo, not kube, gets it.
#[derive(Debug, Clone)]
pub enum Provider {
    Exec(std::sync::Arc<Source>),
    Oidc(std::sync::Arc<Oidc>),
}

/// What a request may do to get its credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Getting {
    /// Run the plugin, waiting for the person to sign in where it may ask
    /// them.
    Waits,
    /// Never wait for a person ([`Source::credential_now`]).
    Unattended,
    /// Only what the provider keeps: no plugin runs and no token is
    /// refreshed ([`Source::kept`], [`Oidc::kept`]).
    Kept,
}

impl Provider {
    /// Its credential, got as `getting` lets the request.
    pub(crate) async fn credential(
        &self,
        getting: Getting,
    ) -> Result<std::sync::Arc<Credential>, tower::BoxError> {
        Ok(match (self, getting) {
            (Provider::Exec(source), Getting::Waits) => source.credential().await?,
            (Provider::Exec(source), Getting::Unattended) => source.credential_now().await?,
            (Provider::Exec(source), Getting::Kept) => source.kept()?,
            (Provider::Oidc(oidc), Getting::Kept) => oidc.kept().ok_or(CredentialError::NotKept)?,
            (Provider::Oidc(oidc), Getting::Waits | Getting::Unattended) => {
                oidc.credential().await?
            }
        })
    }

    pub(crate) fn plugin_status(&self) -> Option<tokio::sync::watch::Receiver<Status>> {
        match self {
            Provider::Exec(source) => Some(source.status()),
            Provider::Oidc(_) => None,
        }
    }

    /// Tells the provider the server rejected `used`.
    pub(crate) fn reject(&self, used: &std::sync::Arc<Credential>) {
        match self {
            Provider::Exec(source) => source.reject(used),
            Provider::Oidc(oidc) => oidc.reject(used),
        }
    }
}
