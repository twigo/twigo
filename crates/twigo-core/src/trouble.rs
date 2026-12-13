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

/// How many namespaces a space may have to be read in turn, each a read of its own every minute.
const NAMESPACES: u32 = 30;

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
    /// A failed credential or a `401`, which a read would only meet again
    /// until the person uses the space: while it is not the active one.
    UntilActive,
    /// A `403`: while the context has the clients that met it.
    Forbidden(Build),
}

impl Counts {
    /// The space's count, read with `clients` where its minute has passed and
    /// nothing stops it, and when it may be read next. A failed credential
    /// does not stop the `active` space, whose clients get a new one with the
    /// person's next request.
    async fn count(
        &self,
        scope: &SpaceScope,
        clients: &Clients,
        active: bool,
    ) -> (Option<Trouble>, Instant) {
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
                Some(Stop::UntilActive) => !active,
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
            Ok(trouble) => (trouble, None),
            Err(error) => {
                let stop = match twigo_kube::errors::class(error.code) {
                    Class::Credential { .. } => Some(Stop::UntilActive),
                    Class::Forbidden => Some(Stop::Forbidden(clients.build())),
                    _ => None,
                };
                (Trouble::Failed { error }, stop)
            }
        };
        let mut spaces = self.spaces.lock().expect("counts lock");
        let counted = spaces
            .get_mut(&scope.space)
            .expect("a space read stays counted");
        if let (Some(stop), Trouble::Failed { error }) = (stop, &trouble)
            && counted.stop != Some(stop)
        {
            match stop {
                Stop::UntilActive => {
                    tracing::info!(space = %scope.space, code = ?error.code, "counts the failing pods of a space only while it is the active one");
                }
                Stop::Forbidden(_) => {
                    tracing::info!(space = %scope.space, code = ?error.code, "stopped counting the failing pods of a space while its context keeps these clients");
                }
            }
        }
        counted.trouble = Some(trouble.clone());
        counted.stop = stop;
        (Some(trouble), counted.next)
    }
}

/// The failing pods of `namespaces`, each read in turn, or of every
/// namespace where there are none: those of the namespaces whose pods the
/// cluster lets it list, and the others named, or the refusal where it lets
/// it list none. More than [`NAMESPACES`] are not read. Any other failure
/// ends the read, as it would meet the next namespace too.
async fn read(clients: &Clients, namespaces: &[String]) -> Result<Trouble, IpcError> {
    if namespaces.is_empty() {
        let failing = failing::count(clients, None, &Pool).await?;
        return Ok(Trouble::Counted {
            failing,
            refused: Vec::new(),
        });
    }
    let count = u32::try_from(namespaces.len()).unwrap_or(u32::MAX);
    if count > NAMESPACES {
        return Ok(Trouble::TooManyNamespaces {
            namespaces: count,
            limit: NAMESPACES,
        });
    }
    let (mut failing, mut refused, mut refusal) = (0, Vec::new(), None);
    for namespace in namespaces {
        match failing::count(clients, Some(namespace), &Pool).await {
            Ok(count) => failing += count,
            Err(error) if twigo_kube::errors::class(error.code) == Class::Forbidden => {
                refused.push(namespace.clone());
                refusal.get_or_insert(error);
            }
            Err(error) => return Err(error),
        }
    }
    match refusal {
        Some(error) if refused.len() == namespaces.len() => Err(error),
        _ => Ok(Trouble::Counted { failing, refused }),
    }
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
    /// active is read each minute where a failed credential stops the
    /// others. Async, as it spawns.
    pub async fn follow_trouble(
        self: &Arc<Self>,
        window: &Window,
        query: TroubleQuery,
        mut send: impl FnMut(Vec<SpaceTrouble>) -> bool + Send + 'static,
    ) {
        let turn = window.id().turn();
        let core = Arc::clone(self);
        let follower = async move {
            let mut sent = None;
            loop {
                let (troubles, next) = core.trouble_round(&query).await;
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
    async fn trouble_round(&self, query: &TroubleQuery) -> (Vec<SpaceTrouble>, Instant) {
        let mut next = Instant::now() + EVERY;
        let mut troubles = Vec::new();
        for scope in &query.spaces {
            let Some(clients) = self.built(&scope.space).await else {
                continue;
            };
            let active = query.active.as_ref() == Some(&scope.space);
            let (trouble, due) = self.trouble.count(scope, &clients, active).await;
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

#[cfg(test)]
mod tests {
    use twigo_cache::fake::Fake;
    use twigo_kube::client::Budgets;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn the_active_space_read_each_minute_through_a_401_logs_its_stop_once() {
        let logged = twigo_log::capture();
        let fake = Fake::default();
        fake.state()
            .unauthorized
            .insert("/api/v1/namespaces/a/pods".to_owned());
        let clients = fake.clients(Budgets::default());
        let counts = Counts::default();
        let scope = SpaceScope {
            space: "kind-a".to_owned(),
            namespaces: vec!["a".to_owned()],
        };
        for _ in 0..3 {
            let (trouble, _) = counts.count(&scope, &clients, true).await;
            assert!(matches!(trouble, Some(Trouble::Failed { .. })));
            tokio::time::sleep(EVERY).await;
        }
        assert_eq!(fake.count("/api/v1/namespaces/a/pods"), 3);
        let lines: Vec<_> = logged
            .lines()
            .into_iter()
            .filter(|line| line["target"] == "twigo_core::trouble")
            .collect();
        assert_eq!(lines.len(), 1, "{lines:?}");
    }

    fn printing_pods(fake: &Fake) {
        fake.print(
            "",
            "pods",
            &[("Name", "string"), ("Status", "string")],
            |object| {
                vec![
                    object["metadata"]["name"].clone(),
                    object["status"]["printed"].clone(),
                ]
            },
        );
    }

    fn failing_pod(fake: &Fake, namespace: &str) {
        fake.put(
            "",
            "pods",
            Some(namespace),
            serde_json::json!({
                "apiVersion": "v1",
                "kind": "Pod",
                "metadata": { "name": "p", "namespace": namespace, "uid": format!("uid-{namespace}") },
                "status": { "printed": "Error" },
            }),
        );
    }

    fn reads(fake: &Fake) -> usize {
        fake.state()
            .requests
            .iter()
            .filter(|(_, uri)| uri.contains("includeObject=None"))
            .count()
    }

    fn named(count: u32) -> SpaceScope {
        SpaceScope {
            space: "kind-a".to_owned(),
            namespaces: (0..count).map(|at| format!("ns-{at:02}")).collect(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn thirty_named_namespaces_are_read_in_turn_and_thirty_one_are_not_read_and_say_why() {
        let fake = Fake::default();
        printing_pods(&fake);
        for at in 0..=NAMESPACES {
            failing_pod(&fake, &format!("ns-{at:02}"));
        }
        let clients = fake.clients(Budgets::default());
        let counts = Counts::default();
        let (trouble, _) = counts.count(&named(NAMESPACES), &clients, true).await;
        assert_eq!(
            trouble,
            Some(Trouble::Counted {
                failing: 30,
                refused: Vec::new()
            })
        );
        assert_eq!(reads(&fake), 30);

        tokio::time::sleep(EVERY).await;
        let (trouble, _) = counts.count(&named(NAMESPACES + 1), &clients, true).await;
        assert_eq!(
            trouble,
            Some(Trouble::TooManyNamespaces {
                namespaces: 31,
                limit: 30
            })
        );
        assert_eq!(reads(&fake), 30, "it read none");
    }
}
