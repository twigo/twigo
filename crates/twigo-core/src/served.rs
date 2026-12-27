//! What a context serves, as the core reads it: followed for what stays
//! open, and read once with a caller's own clients, over the discovery Twigo
//! keeps of each cluster.

use futures::future::BoxFuture;
use twigo_cache::discovery::{self, Resources};
use twigo_ipc::{Discovered, IpcError, Resource};
use twigo_kube::client::Clients;
use twigo_kube::discovery::Discovery;

use crate::Core;

/// The context's discovery, once its follower is at hand.
pub(crate) type Following = BoxFuture<'static, Resources>;

/// What the space's discovery answers, as an open item reads it: what it
/// serves, or why that cannot be read, and nothing until the follower is at
/// hand and has answered, nor while it names a cluster it has not asked yet.
pub(crate) struct Served {
    opening: Option<Following>,
    followed: Option<Resources>,
    answer: Option<Result<Vec<Resource>, IpcError>>,
}

impl Served {
    pub(crate) fn new(opening: Following) -> Self {
        Self {
            opening: Some(opening),
            followed: None,
            answer: None,
        }
    }

    pub(crate) fn answer(&self) -> Option<Result<&[Resource], &IpcError>> {
        self.answer.as_ref().map(|answer| answer.as_deref())
    }

    /// Waits until discovery answers otherwise than it last did.
    pub(crate) async fn changed(&mut self) {
        loop {
            if let Some(opening) = &mut self.opening {
                self.followed = Some(opening.await);
                self.opening = None;
            }
            let Some(followed) = &mut self.followed else {
                return std::future::pending().await;
            };
            let answer = match followed.next().await {
                Some(Discovered::Ready { resources, .. }) => Some(Ok(resources)),
                Some(Discovered::Failed { error }) => Some(Err(error)),
                Some(Discovered::Pending { .. }) => None,
                None => {
                    self.followed = None;
                    continue;
                }
            };
            if answer != self.answer {
                self.answer = answer;
                return;
            }
        }
    }
}

/// What the context serves, read as these clients with the ETags of the
/// discovery Twigo keeps of its cluster. What the server answers anew is
/// kept in its place, as the window's discovery follower keeps it.
pub(crate) async fn read(core: &Core, clients: &Clients) -> Result<Vec<Resource>, IpcError> {
    let cluster = clients.cluster();
    let kept = discovery::load(&core.discovery, cluster).await;
    let refreshed = Discovery::refresh(&clients.api, kept.as_ref())
        .await
        .map_err(|error| IpcError::from(&error))?;
    let discovery = match refreshed {
        Some(answered) => {
            discovery::store(&core.discovery, cluster, &answered).await;
            answered
        }
        None => kept.expect("only discovery asked with its ETags answers that it holds"),
    };
    Ok(discovery.resources())
}
