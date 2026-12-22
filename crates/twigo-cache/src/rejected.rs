//! A credential of a context that its cluster did not take (ARCHITECTURE 3.2): what asks again
//! with nobody asking, an upstream, the reviews of all namespaces, the resources and the usage,
//! waits and says alike.

use tokio::sync::watch;
use twigo_kube::client::{Build, Clients};
use twigo_kube::credentials::Status;

use crate::upstream::{refusal_pause, rest};

/// Until the cluster answers a try, somebody asks, or the context's clients come anew, each try
/// carries only the credential the context keeps ([`Clients::kept`]): it runs no plugin, whose
/// credential would wake every other that waits, and opens no sign-in.
#[derive(Debug, Clone)]
pub(crate) struct Rejected {
    clients: Build,
    /// The context's plugin, as it stood before the try that was refused.
    plugin: Option<watch::Receiver<Status>>,
}

impl Rejected {
    /// `before` is the clients' plugin ([`Clients::plugin_status`]) from before the try, so that
    /// a credential that comes while it is under way is not missed.
    pub fn new(clients: &Clients, before: Option<watch::Receiver<Status>>) -> Self {
        Self {
            clients: clients.build(),
            plugin: before,
        }
    }

    pub fn of(&self, clients: &Clients) -> bool {
        self.clients == clients.build()
    }

    /// Whether the plugin has given another since. Until it does, a try the cluster does not
    /// answer leaves standing that it refused this one.
    pub fn replaced(&self) -> bool {
        self.plugin.as_ref().is_some_and(|plugin| {
            plugin.has_changed().unwrap_or(false)
                && matches!(*plugin.borrow(), Status::Ready { .. })
        })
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
