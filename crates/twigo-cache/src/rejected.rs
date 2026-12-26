//! A credential of a context that its cluster did not take (ARCHITECTURE 3.2): what asks again
//! with nobody asking, an upstream, the reviews of all namespaces, the resources, the usage and a
//! log, waits and says alike.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::watch;
use twigo_ipc::{ErrorCode, IpcError};
use twigo_kube::client::{Build, Clients};
use twigo_kube::credentials::Status;
use twigo_kube::errors::Class;

use crate::upstream::{refusal_pause, rest};

/// Until the cluster answers a try, somebody asks, or the context's clients come anew, each try
/// carries only the credential the context keeps ([`Clients::kept`]): it runs no plugin, whose
/// credential would wake every other that waits, and opens no sign-in.
#[derive(Debug, Clone)]
pub(crate) struct Rejected {
    clients: Build,
    /// The context's plugin, as it stood before the try that was refused.
    plugin: Option<watch::Receiver<Status>>,
    /// [`Self::replaced`] was true, which another run of the plugin does not undo.
    replaced: Arc<AtomicBool>,
}

impl Rejected {
    /// Made before the try that is then refused, so that a credential that comes while it is
    /// under way is not missed.
    pub fn new(clients: &Clients) -> Self {
        Self {
            clients: clients.build(),
            plugin: clients.plugin_status(),
            replaced: Arc::default(),
        }
    }

    pub fn of(&self, clients: &Clients) -> bool {
        self.clients == clients.build()
    }

    /// Whether the plugin has run since, runs or waits to, or lost the credential it gave.
    pub fn ran(&self) -> bool {
        self.plugin
            .as_ref()
            .is_some_and(|plugin| plugin.has_changed().unwrap_or(false))
    }

    /// Whether the plugin has given another since. Until it does, a try the cluster does not
    /// answer leaves standing that it refused this one.
    pub fn replaced(&self) -> bool {
        let gives =
            |plugin: &watch::Receiver<Status>| matches!(*plugin.borrow(), Status::Ready { .. });
        if self.ran() && self.plugin.as_ref().is_some_and(gives) {
            self.replaced.store(true, Ordering::Relaxed);
        }
        self.replaced.load(Ordering::Relaxed)
    }

    /// The wait before the next try: until the plugin gives another, `clients` are abandoned, or
    /// a [`refusal_pause`] has passed.
    pub async fn wait(&self, clients: &Clients) {
        let replaced = async {
            let Some(mut plugin) = self.plugin.clone() else {
                return std::future::pending().await;
            };
            loop {
                plugin.changed().await.expect("the clients hold the plugin");
                if matches!(*plugin.borrow_and_update(), Status::Ready { .. }) {
                    self.replaced.store(true, Ordering::Relaxed);
                    return;
                }
            }
        };
        tokio::select! {
            () = rest(clients, refusal_pause()) => {}
            () = replaced => {}
        }
    }
}

/// A try of a reader that asks again by itself, as [`Refusal::next`] makes it.
pub struct Try {
    pub clients: Arc<Clients>,
    rejected: Rejected,
}

/// What such a reader keeps of the last credential refused to it, with why, which it says until a
/// try is answered.
#[derive(Default)]
pub struct Refusal {
    stands: Option<(Try, IpcError)>,
    /// The last try was refused, and not only left unanswered.
    waits: bool,
}

impl Refusal {
    /// The next try over the context's `clients`: while the refusal stands, only with the
    /// credential they keep. What other clients met says nothing of these.
    pub fn next(&mut self, clients: &Arc<Clients>) -> Try {
        self.stands
            .take_if(|(refused, _)| !refused.rejected.of(clients));
        let rejected = Rejected::new(clients);
        let clients = match self.stands {
            Some(_) => Arc::new(clients.kept()),
            None => Arc::clone(clients),
        };
        Try { clients, rejected }
    }

    /// What the reader says of `tried`, which failed as `class` with `error`.
    pub fn failed(&mut self, tried: Try, class: Class, error: IpcError) -> IpcError {
        self.waits = matches!(class, Class::Credential { .. });
        // Who does not answer says nothing of the credential.
        if !self.waits && class != Class::Transient {
            self.stands = None;
        }
        // One that found no credential kept does not say why.
        let unsaid = error.code == ErrorCode::CredentialsNotKept;
        let why = match &self.stands {
            Some((refused, why)) if unsaid || !refused.rejected.replaced() => why.clone(),
            _ => error,
        };
        if self.waits {
            self.stands = Some((tried, why.clone()));
        }
        why
    }

    /// Whether what the reader `said` last is this refusal and the plugin has given another
    /// credential since.
    pub fn lapsed(&self, said: &IpcError) -> bool {
        self.stands
            .as_ref()
            .is_some_and(|(refused, why)| why == said && refused.rejected.replaced())
    }

    /// Whether the last try was refused, so that the next waits as [`Refusal::wait`] does.
    pub fn waits(&self) -> bool {
        self.waits
    }

    /// Waits once for each refusal, so that a reader which then cannot have the context's clients
    /// waits as after any failure.
    pub async fn wait(&mut self) {
        if let Some((refused, _)) = &self.stands {
            refused.rejected.wait(&refused.clients).await;
        }
        self.waits = false;
    }
}

#[cfg(test)]
mod tests {
    use twigo_kube::client::Budgets;

    use super::*;
    use crate::fake::Fake;

    #[tokio::test]
    async fn a_credential_that_ended_a_wait_replaced_the_one_before_though_the_plugin_runs_again() {
        let clients = Fake::default().clients(Budgets::default());
        let (plugin, status) = watch::channel(Status::Idle);
        let rejected = Rejected {
            plugin: Some(status),
            ..Rejected::new(&clients)
        };
        let wait = rejected.wait(&clients);
        let gives = async {
            tokio::task::yield_now().await;
            plugin.send_replace(Status::Ready { expires: None });
        };
        tokio::join!(wait, gives);
        plugin.send_replace(Status::Waiting);
        assert!(rejected.replaced());
    }
}
