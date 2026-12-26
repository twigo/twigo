//! What the hub learns about a context's cluster over its clients: which
//! group-versions page their lists, and what RBAC lets the person do. A
//! rebuild of the clients may point them at another server, so the facts go
//! with the clients they were learnt over, and clients that others replaced
//! neither find nor keep any.

use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use tokio::sync::Notify;
use tokio::sync::futures::Notified;
use tokio::time::Instant;

use twigo_ipc::{Access, IpcError, ViewState};
use twigo_kube::client::{Build, Clients};

use crate::upstream::Failure;

/// How long RBAC's no holds before it is asked again, so a RoleBinding
/// granted since counts; a yes holds, as the server still decides.
pub(crate) const REFUSED_FOR: Duration = Duration::from_secs(30);

/// How long the namespaces a person may list a resource in hold once they
/// are resolved, so each list of all namespaces opened meanwhile reads them
/// and asks nothing.
pub(crate) const RESOLVED_FOR: Duration = Duration::from_secs(300);

/// What "all namespaces" of a resource came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Resolved {
    /// The namespaces they may list it in, sorted; none when the cluster part
    /// reads it, for a cluster-wide yes as for a refusal.
    pub allowed: Vec<String>,
    /// How many of the cluster's namespaces that leaves out.
    pub omitted: u32,
}

pub(crate) struct Kept {
    pub resolved: Resolved,
    /// It is due, past [`RESOLVED_FOR`], and the asker is the one to resolve
    /// it again.
    pub renew: bool,
}

/// What all namespaces of a resource came to, and until when it is read as
/// it is.
struct Memo {
    resolved: Resolved,
    /// From then on the first list that reads it resolves it again.
    due: Instant,
    /// Someone resolves it again.
    renewing: bool,
}

/// What a review asks: the namespace, none for every namespace, and the access.
type Asked = (Option<String>, Access);

/// A review under way, whose answer every asker of it takes.
type Review = Shared<BoxFuture<'static, Result<bool, Failure>>>;

#[derive(Default)]
pub(crate) struct Cluster {
    facts: Mutex<Facts>,
    /// The person cuts short the pauses of what all namespaces come to.
    now: Notify,
}

#[derive(Default)]
struct Facts {
    /// The build of the clients they were learnt over.
    build: Option<Build>,
    /// The group-versions, each by its group and version, whose streaming
    /// lists were refused or came uncompressed; an APIService serves one.
    paged: HashSet<(String, String)>,
    /// By namespace, none for all of them, and what is asked: the answer,
    /// and when it came.
    may: HashMap<Asked, (bool, Instant)>,
    /// The reviews under way, by what they ask, which each asker of the same
    /// waits for instead of sending its own; those of [`Clients::kept`] apart,
    /// whose `401` is no answer to who may get another credential.
    reviewing: HashMap<(Asked, bool), Review>,
    /// By group and resource, what its all namespaces came to.
    resolved: HashMap<(String, String), Memo>,
}

impl Cluster {
    pub fn retry_now(&self) {
        self.now.notify_waiters();
    }

    /// Until the person asks again at once.
    pub fn retried(&self) -> Notified<'_> {
        self.now.notified()
    }

    /// Whether a list of the group-version asks for a stream: until one
    /// failed to give it (ARCHITECTURE 3.2, "Initial list").
    pub fn streams(&self, clients: &Clients, group: &str, version: &str) -> bool {
        let served = (group.to_owned(), version.to_owned());
        self.facts(clients)
            .is_none_or(|facts| !facts.paged.contains(&served))
    }

    /// The group-version's lists come in pages from now on.
    pub fn page(&self, clients: &Clients, group: &str, version: &str) {
        if let Some(mut facts) = self.facts(clients) {
            facts.paged.insert((group.to_owned(), version.to_owned()));
        }
    }

    /// Whether RBAC lets the person do `access` in `namespace`, or with none
    /// in every namespace: the answer kept, else the one `ask` sends, which
    /// every asker of the same review shares while it is under way. Only an
    /// answer is kept. A review runs to its end whoever waits for it, so an
    /// asker that leaves never parks it with its request slot held.
    pub async fn review(
        self: &Arc<Self>,
        clients: &Arc<Clients>,
        namespace: Option<&str>,
        access: &Access,
        ask: impl FnOnce() -> BoxFuture<'static, Result<bool, Failure>>,
    ) -> Result<bool, Failure> {
        let asked: Asked = (namespace.map(str::to_owned), access.clone());
        let review = {
            let Some(mut facts) = self.facts(clients) else {
                return ask().await;
            };
            if let Some(&(may, at)) = facts.may.get(&asked)
                && (may || at.elapsed() < REFUSED_FOR)
            {
                return Ok(may);
            }
            let review = (asked.clone(), clients.are_kept());
            facts
                .reviewing
                .entry(review.clone())
                .or_insert_with(|| {
                    let (cluster, clients, ask) = (Arc::clone(self), Arc::clone(clients), ask());
                    #[expect(clippy::disallowed_methods, reason = "joined by every asker through twigo_panic::joined; the ask's own panic is caught and answered as `internal.panic`")]
                    let answer = tokio::spawn(async move {
                        let may = AssertUnwindSafe(ask)
                            .catch_unwind()
                            .await
                            .unwrap_or_else(|_| {
                                Err(Failure::Refused(ViewState::Error {
                                    error: IpcError::panicked("this access check"),
                                }))
                            });
                        if let Some(mut facts) = cluster.facts(&clients) {
                            facts.reviewing.remove(&review);
                            if let Ok(may) = may {
                                facts.may.insert(asked, (may, Instant::now()));
                            }
                        }
                        may
                    });
                    async move { twigo_panic::joined(answer.await) }
                        .boxed()
                        .shared()
                })
                .clone()
        };
        review.await
    }

    /// What all namespaces of the resource `access` names came to, if it is
    /// kept. A set of namespaces stays past its time and is read by every
    /// asker, the first of whom resolves it again; a set with no namespace,
    /// which the cluster-wide yes and a refusal come to, lasts
    /// [`REFUSED_FOR`], as a review's no.
    pub fn resolved(&self, clients: &Clients, access: &Access) -> Option<Kept> {
        let mut facts = self.facts(clients)?;
        let memo = facts
            .resolved
            .get_mut(&(access.group.clone(), access.resource.clone()))?;
        let due = Instant::now() >= memo.due;
        if memo.resolved.allowed.is_empty() {
            return (!due).then(|| Kept {
                resolved: memo.resolved.clone(),
                renew: false,
            });
        }
        let renew = due && !std::mem::replace(&mut memo.renewing, true);
        Some(Kept {
            resolved: memo.resolved.clone(),
            renew,
        })
    }

    /// The namespaces a resolution of the resource `access` names kept as allowed, as it holds
    /// them, past their time too; none where nothing is kept with these clients or none is
    /// allowed, which a cluster-wide yes and a refusal come to. It resolves nothing and asks
    /// nothing.
    pub fn allowed(&self, clients: &Clients, access: &Access) -> Option<Vec<String>> {
        let facts = self.facts(clients)?;
        let memo = facts
            .resolved
            .get(&(access.group.clone(), access.resource.clone()))?;
        Some(memo.resolved.allowed.clone()).filter(|allowed| !allowed.is_empty())
    }

    /// What every question of a resolution answered replaces what was kept.
    pub fn set_resolved(&self, clients: &Clients, access: &Access, resolved: Resolved) {
        let kept = if resolved.allowed.is_empty() {
            REFUSED_FOR
        } else {
            RESOLVED_FOR
        };
        if let Some(mut facts) = self.facts(clients) {
            facts.resolved.insert(
                (access.group.clone(), access.resource.clone()),
                Memo {
                    resolved,
                    due: Instant::now() + kept,
                    renewing: false,
                },
            );
        }
    }

    /// A resolution that did not answer every question leaves the set it
    /// renews as it is, for the next list to resolve again.
    pub fn set_unsettled(&self, clients: &Clients, access: &Access) {
        let resource = (access.group.clone(), access.resource.clone());
        if let Some(mut facts) = self.facts(clients)
            && let Some(memo) = facts.resolved.get_mut(&resource)
        {
            memo.renewing = false;
        }
    }

    /// The facts learnt over `clients`, none yet for the first who ask over
    /// new ones; `None` once others replaced them.
    fn facts(&self, clients: &Clients) -> Option<MutexGuard<'_, Facts>> {
        let mut facts = self.facts.lock().expect("cluster lock");
        if clients.connections().are_abandoned() {
            return None;
        }
        let build = Some(clients.build());
        if facts.build != build {
            *facts = Facts {
                build,
                ..Facts::default()
            };
        }
        Some(facts)
    }
}

#[cfg(test)]
mod tests {
    use twigo_ipc::ErrorCode;
    use twigo_kube::client::Budgets;

    use super::*;
    use crate::fake::Fake;

    fn list_pods() -> Access {
        Access {
            verb: "list".to_owned(),
            group: String::new(),
            resource: "pods".to_owned(),
            subresource: None,
            name: None,
        }
    }

    fn bug() -> Failure {
        panic!("a review's bug")
    }

    #[tokio::test]
    async fn a_review_with_the_kept_credential_answers_nobody_who_may_get_another() {
        let (_hub, clients) = Fake::default().hub(Budgets::default());
        let (cluster, kept) = (Arc::new(Cluster::default()), Arc::new(clients.kept()));
        let access = list_pods();
        let refused = || async { Err(Failure::Unauthorized) }.boxed();
        let allowed = || async { Ok(true) }.boxed();
        let (unasked, asked) = tokio::join!(
            cluster.review(&kept, Some("a"), &access, refused),
            cluster.review(&clients, Some("a"), &access, allowed),
        );
        assert!(matches!(unasked, Err(Failure::Unauthorized)));
        assert!(matches!(asked, Ok(true)));
    }

    #[tokio::test]
    async fn a_review_over_replaced_clients_leaves_what_the_next_ones_learnt() {
        let (_hub, former) = Fake::default().hub(Budgets::default());
        let (_hub, clients) = Fake::default().hub(Budgets::default());
        let (cluster, access) = (Arc::new(Cluster::default()), list_pods());
        let (answers, answered) = tokio::sync::oneshot::channel();
        let slow = || async { Ok(answered.await.unwrap()) }.boxed();
        let learns = async {
            former.connections().abandon();
            let may = cluster.review(&clients, None, &access, || async { Ok(true) }.boxed());
            assert!(matches!(may.await, Ok(true)));
            answers.send(false).unwrap();
        };
        let (no, ()) = tokio::join!(cluster.review(&former, None, &access, slow), learns);
        assert!(matches!(no, Ok(false)));

        let kept = cluster.review(&clients, None, &access, || async { Err(bug()) }.boxed());
        assert!(matches!(kept.await, Ok(true)));
        let no = cluster.review(&former, None, &access, || async { Ok(false) }.boxed());
        assert!(matches!(no.await, Ok(false)), "nor do they find it");
    }

    #[tokio::test]
    async fn a_review_that_panics_answers_its_askers_and_leaves_nothing_for_the_next() {
        let (_hub, clients) = Fake::default().hub(Budgets::default());
        let cluster = Arc::new(Cluster::default());
        let ask = || async { Err(bug()) }.boxed();
        let access = list_pods();
        let (first, second) = tokio::join!(
            cluster.review(&clients, Some("a"), &access, ask),
            cluster.review(&clients, Some("a"), &access, ask),
        );
        for answer in [first, second] {
            let Err(Failure::Refused(ViewState::Error { error })) = answer else {
                panic!("a refusal that says why");
            };
            assert_eq!(error.code, ErrorCode::InternalPanic);
        }
        let again = cluster
            .review(&clients, Some("a"), &access, || async { Ok(true) }.boxed())
            .await;
        assert!(matches!(again, Ok(true)), "the next asker sends its own");
    }
}
