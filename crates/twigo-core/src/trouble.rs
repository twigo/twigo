//! The rail's count of each connected space's failing pods (ARCHITECTURE 3.2,
//! 4.2): a page's follower reads, once a minute, the pods of each space it
//! names whose context has its clients, as a Table without objects, through
//! those clients as they take only the credential kept, and sends the counts.
//! The reads are the core's, whatever pages follow: one at a time, and a
//! space read again no sooner than a minute after its last read started.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::Instant;
use twigo_cache::failing;
use twigo_cache::once::Jobs;
use twigo_ipc::{IpcError, SpaceScope, SpaceTrouble, Trouble, TroubleQuery};
use twigo_kube::client::{Build, Clients};
use twigo_kube::errors::Class;

use crate::Core;
use crate::windows::{Follows, Unfollow, Window};

/// How often a space is read.
const EVERY: Duration = Duration::from_secs(60);

/// What the core read of each space, by its id.
#[derive(Default)]
pub(crate) struct Counts {
    /// Held through a read, so no two run at once.
    reading: tokio::sync::Mutex<()>,
    spaces: Mutex<HashMap<String, Counted>>,
}

struct Counted {
    /// When the space may be read again.
    next: Instant,
    /// What its last read ended with; none while the first runs.
    trouble: Option<Trouble>,
    stop: Option<Stop>,
}

/// Why a space is not read even when its minute has passed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// A failed credential or a `401`, which a read would only meet again:
    /// until the space is active again.
    UntilActive,
    /// A `403`: while the context has the clients that met it.
    Forbidden(Build),
}

impl Counts {
    /// Lets a space that a failed credential stopped be read again.
    fn activate(&self, space: &str) {
        let mut spaces = self.spaces.lock().expect("counts lock");
        if let Some(counted) = spaces.get_mut(space)
            && counted.stop == Some(Stop::UntilActive)
        {
            counted.stop = None;
        }
    }

    /// The space's count, read with `clients` where its minute has passed and
    /// nothing stops it, and when it may be read next.
    async fn count(&self, scope: &SpaceScope, clients: &Clients) -> (Option<Trouble>, Instant) {
        let _reading = self.reading.lock().await;
        let now = Instant::now();
        {
            let mut spaces = self.spaces.lock().expect("counts lock");
            let counted = spaces.entry(scope.space.clone()).or_insert(Counted {
                next: now,
                trouble: None,
                stop: None,
            });
            let stopped = match counted.stop {
                Some(Stop::UntilActive) => true,
                Some(Stop::Forbidden(build)) => build == clients.build(),
                None => false,
            };
            if stopped {
                return (counted.trouble.clone(), now + EVERY);
            }
            if now < counted.next {
                return (counted.trouble.clone(), counted.next);
            }
            counted.next = now + EVERY;
        }
        let read = read(&clients.kept(), &scope.namespaces).await;
        let (trouble, stop) = match read {
            Ok(failing) => (Trouble::Counted { failing }, None),
            Err(error) => {
                let stop = match twigo_kube::errors::class(error.code) {
                    Class::Credential { .. } => Some(Stop::UntilActive),
                    Class::Forbidden => Some(Stop::Forbidden(clients.build())),
                    _ => None,
                };
                if stop.is_some() {
                    tracing::info!(space = %scope.space, code = ?error.code, "stopped counting the failing pods of a space");
                }
                (Trouble::Failed { error }, stop)
            }
        };
        let mut spaces = self.spaces.lock().expect("counts lock");
        let counted = spaces
            .get_mut(&scope.space)
            .expect("a space read stays counted");
        counted.trouble = Some(trouble.clone());
        counted.stop = stop;
        (Some(trouble), counted.next)
    }
}

/// The failing pods of `namespaces`, each read in turn, or of every
/// namespace where there are none.
async fn read(clients: &Clients, namespaces: &[String]) -> Result<u32, IpcError> {
    if namespaces.is_empty() {
        return failing::count(clients, None, &Pool).await;
    }
    let mut failing = 0;
    for namespace in namespaces {
        failing += failing::count(clients, Some(namespace), &Pool).await?;
    }
    Ok(failing)
}

/// Decodes each page on the blocking pool, off the async workers the
/// window's reads share.
pub(crate) struct Pool;

impl Jobs for Pool {
    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> impl Future<Output = T> + Send {
        twigo_panic::blocking(job)
    }
}

impl Core {
    /// The counts of failing pods of the spaces `query` names whose contexts
    /// have their clients: `send` gets them once a round of reads ends, and
    /// again whenever they change, until it says the page is gone; a space
    /// whose clients were never built is not read. The space `query` has
    /// active is read again where a failed credential stopped it. Async, as
    /// it spawns.
    pub async fn follow_trouble(
        self: &Arc<Self>,
        window: &Window,
        query: TroubleQuery,
        mut send: impl FnMut(Vec<SpaceTrouble>) -> bool + Send + 'static,
    ) {
        let turn = window.id().turn();
        let core = Arc::clone(self);
        let follower = async move {
            if let Some(active) = &query.active {
                core.trouble.activate(active);
            }
            let mut sent = None;
            loop {
                let (troubles, next) = core.trouble_round(&query.spaces).await;
                if sent.as_ref() != Some(&troubles) {
                    if !send(troubles.clone()) {
                        return;
                    }
                    sent = Some(troubles);
                }
                tokio::time::sleep_until(next).await;
            }
        };
        window.follow(Follows::Trouble, Unfollow::spawn(turn, follower));
    }

    /// Each space's count, read where its minute has passed, and when the
    /// next of them may be read.
    async fn trouble_round(&self, spaces: &[SpaceScope]) -> (Vec<SpaceTrouble>, Instant) {
        let mut next = Instant::now() + EVERY;
        let mut troubles = Vec::new();
        for scope in spaces {
            let Some(clients) = self.built(&scope.space).await else {
                continue;
            };
            let (trouble, due) = self.trouble.count(scope, &clients).await;
            next = next.min(due);
            if let Some(trouble) = trouble {
                troubles.push(SpaceTrouble {
                    space: scope.space.clone(),
                    trouble,
                });
            }
        }
        (troubles, next)
    }

    /// The clients of the space's context, where they were built from what
    /// it is now; none until then, as this builds none.
    async fn built(&self, space: &str) -> Option<Arc<Clients>> {
        let context = self.context(space).ok()?;
        let env = self.proxy_env.borrow().clone()?;
        let contexts = self.catalog.contexts().await;
        self.connections.current(contexts.find(&context)?, &env)
    }
}
