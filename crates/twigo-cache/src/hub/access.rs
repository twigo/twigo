//! What a person may do, asked of the cluster: the namespaces of a context, and the access
//! reviews that settle which namespaces a list of all of them reads.

use std::sync::Arc;

use futures::FutureExt;
use futures::StreamExt;
use futures::future::BoxFuture;
use k8s_openapi::api::authorization::v1::{
    ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
};
use kube::Api;
use kube::api::PostParams;
use tokio::time::Instant;
use twigo_ipc::{Access, ViewState};
use twigo_kinds::{Resource, Scope};
use twigo_kube::client::Clients;

use super::{ContextName, Hub, Query, STALE_FOR};
use crate::cluster::{Cluster, Resolved};
use crate::meta::MetaDecoder;
use crate::rejected::Rejected;
use crate::request::{Collection, Format, Selectors};
use crate::upstream::{self, Failure, backoff};

/// The reviews of all namespaces that are under way at once.
const REVIEWS: usize = 8;

/// What all namespaces are until it is known what they come to.
pub(super) enum Unsettled {
    /// They wait on this.
    Waits(ViewState),
    /// The cluster-wide upstream shows a list of the cluster to read meanwhile.
    Held,
}

/// The seam of a renewal of the kept namespaces, as `TWIGO_PANIC` names it.
const RENEWAL: &str = "namespaces renewal";

impl Hub {
    /// The names of the context's namespaces, sorted, from one list of their
    /// metadata, which takes a request slot and no watch; or the state that
    /// refuses it. A transient failure is tried again with the backoff for
    /// two of its longest waits from the first failure, and says `stale`
    /// after; a try under way is never cut.
    pub async fn namespaces(&self, context: &str) -> Result<Vec<String>, ViewState> {
        let mut backoff = backoff();
        let mut failed_at = None;
        loop {
            let read = self
                .over(context, |clients| async move {
                    self.read_namespaces(&clients).await
                })
                .await
                .unwrap_or_else(|cause| {
                    Err(ViewState::Error {
                        error: cause.into_error(),
                    })
                });
            let cause = match read {
                Err(ViewState::Stale { cause }) => cause,
                answered => return answered,
            };
            let failed_at = *failed_at.get_or_insert_with(Instant::now);
            let left = STALE_FOR.saturating_sub(failed_at.elapsed());
            if left.is_zero() {
                return Err(ViewState::Stale { cause });
            }
            let pause = backoff
                .next()
                .expect("the backoff has no maximum of attempts");
            tokio::time::sleep(pause.min(left)).await;
        }
    }

    /// One try of [`namespaces`](Self::namespaces).
    async fn read_namespaces(&self, clients: &Clients) -> Result<Vec<String>, ViewState> {
        let resource = twigo_kinds::NAMESPACES.resource();
        let path = resource.path(&Scope::Cluster);
        let collection = Collection {
            path: &path,
            format: Format::Metadata,
            selectors: Selectors::NONE,
        };
        let rows = upstream::read(
            clients,
            &self.inner.clock,
            &collection,
            &resource.name(),
            MetaDecoder,
        )
        .await?;
        let mut names: Vec<String> = rows.iter().map(|row| row.meta.name.to_string()).collect();
        names.sort();
        Ok(names)
    }

    /// What all namespaces of the query's resource come to, asked until it
    /// answers: again with the hub's backoff while it fails, and as
    /// [`Rejected`] says where the cluster took none of the context's
    /// credentials. `hears` is told what it waits on, and that the cluster-wide upstream shows a
    /// list of the cluster to read meanwhile: clients built anew forget what the ones before
    /// found, and those rows are on screen elsewhere.
    pub(super) async fn resolved(
        &self,
        query: &Query,
        mut hears: impl FnMut(Unsettled),
    ) -> Resolved {
        let mut backoff = backoff();
        let mut had = None;
        let mut rejected: Option<Rejected> = None;
        let cluster = self.inner.cluster(&ContextName::new(&query.context));
        loop {
            // Before the try, so none who asks while it is under way falls between.
            let retried = cluster.retried();
            match self.clients(&query.context).await {
                Ok(clients) => {
                    let held = || self.held(query, clients.cluster());
                    let build = Some(clients.build());
                    if std::mem::replace(&mut had, build) != build {
                        rejected = None;
                        hears(Unsettled::Waits(ViewState::Connecting { cause: None }));
                    }
                    // The review would be rejected too, and may take long to say so.
                    if held().is_some_and(|look| look.rejected) {
                        hears(Unsettled::Held);
                    }
                    let tried = Rejected::new(&clients);
                    let asks = match rejected {
                        Some(_) => &Arc::new(clients.kept()),
                        None => &clients,
                    };
                    let answered = tokio::select! {
                        biased;
                        () = clients.connections().abandoned() => continue,
                        answered = self.resolve(query, asks) => answered,
                    };
                    if answered.is_err() && held().is_some() {
                        hears(Unsettled::Held);
                    }
                    match answered {
                        Ok(resolved) => return resolved,
                        Err(ViewState::Unauthorized) => {
                            hears(Unsettled::Waits(ViewState::Unauthorized));
                            tokio::select! {
                                () = rejected.insert(tried).wait(&clients) => {}
                                () = retried => rejected = None,
                            }
                            if rejected.as_ref().is_none_or(Rejected::replaced) {
                                hears(Unsettled::Waits(ViewState::Connecting { cause: None }));
                            }
                            continue;
                        }
                        Err(waiting) => {
                            if rejected.as_ref().is_none_or(Rejected::replaced) {
                                hears(Unsettled::Waits(waiting));
                            }
                        }
                    }
                }
                Err(cause) => {
                    had = None;
                    hears(Unsettled::Waits(ViewState::Error {
                        error: cause.into_error(),
                    }));
                }
            }
            let pause = backoff
                .next()
                .expect("the backoff has no maximum of attempts");
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                () = retried => rejected = None,
            }
        }
    }

    /// What all namespaces of the query's resource come to for a person who
    /// may not list it cluster-wide, as kept with the context's clients or
    /// asked anew: the namespaces where a review allows listing it. No
    /// namespace when they may list it cluster-wide, or may list it nowhere,
    /// or the namespaces are refused, which the cluster part then answers,
    /// with its rows or its own refusal.
    ///
    /// A set kept past its time is read at once, and resolved again in the
    /// background for the lists after it; a resolution that fails or leaves a
    /// review unanswered keeps the set, which the next list resolves again.
    /// What does not answer is no answer:
    /// when the cluster-wide review or the list of namespaces fail with
    /// anything but a refusal, the state the subscription waits on comes
    /// instead, and a review the server refuses leaves the cluster part to
    /// say what it answers.
    async fn resolve(&self, query: &Query, clients: &Arc<Clients>) -> Result<Resolved, ViewState> {
        let access = list_access(&query.resource);
        let cluster = self.inner.cluster(&ContextName::new(&query.context));
        let Some(kept) = cluster.resolved(clients, &access) else {
            return self.renew(query, clients, &cluster).await;
        };
        if kept.renew {
            let (hub, query, clients) = (self.clone(), query.clone(), Arc::clone(clients));
            #[expect(
                clippy::disallowed_methods,
                reason = "an item: the renewal of the kept namespaces runs under contain; a panic leaves the set unsettled, so the next resolve renews again"
            )]
            tokio::spawn(async move {
                if twigo_panic::contain(RENEWAL, hub.renew(&query, &clients, &cluster))
                    .await
                    .is_err()
                {
                    cluster.set_unsettled(&clients, &access);
                }
            });
        }
        Ok(kept.resolved)
    }

    /// Asks what all namespaces come to and keeps it: what every question
    /// answers replaces the set it renews, and what does not leaves it be.
    async fn renew(
        &self,
        query: &Query,
        clients: &Arc<Clients>,
        cluster: &Arc<Cluster>,
    ) -> Result<Resolved, ViewState> {
        let access = list_access(&query.resource);
        match self.ask(clients, cluster, &access).await {
            Ok((resolved, true)) => {
                cluster.set_resolved(clients, &access, resolved.clone());
                Ok(resolved)
            }
            unsettled => {
                cluster.set_unsettled(clients, &access);
                unsettled.map(|(resolved, _)| resolved)
            }
        }
    }

    /// The namespaces where the person may list the resource, with whether
    /// every question answered. A cluster-wide yes, a review the server
    /// refuses and namespaces it refuses are no namespace, which the cluster
    /// part then answers as the cluster does.
    async fn ask(
        &self,
        clients: &Arc<Clients>,
        cluster: &Arc<Cluster>,
        access: &Access,
    ) -> Result<(Resolved, bool), ViewState> {
        let none = (Resolved::default(), true);
        match review(clients, cluster, None, access).await {
            Ok(true) | Err(Failure::Refused(_)) => return Ok(none),
            Ok(false) => {}
            Err(Failure::Unauthorized) => return Err(ViewState::Unauthorized),
            Err(failure) => {
                return Err(ViewState::Connecting {
                    cause: failure.cause(),
                });
            }
        }
        let names = match self.read_namespaces(clients).await {
            Ok(names) => names,
            Err(ViewState::Forbidden { .. }) => return Ok(none),
            Err(ViewState::Unauthorized) => return Err(ViewState::Unauthorized),
            Err(ViewState::Stale { cause }) => return Err(ViewState::Connecting { cause }),
            Err(ViewState::Error { error }) => {
                return Err(ViewState::Connecting { cause: Some(error) });
            }
            Err(_) => return Err(ViewState::Connecting { cause: None }),
        };
        let reviews: Vec<BoxFuture<'static, Result<bool, Failure>>> = names
            .iter()
            .map(|name| {
                let (clients, cluster) = (Arc::clone(clients), Arc::clone(cluster));
                let (access, name) = (access.clone(), name.clone());
                async move { review(&clients, &cluster, Some(&name), &access).await }.boxed()
            })
            .collect();
        let mut asked = futures::stream::iter(reviews).buffered(REVIEWS);
        let mut answers: Vec<Option<bool>> = Vec::with_capacity(names.len());
        while let Some(answer) = asked.next().await {
            if matches!(answer, Err(Failure::Unauthorized)) {
                return Err(ViewState::Unauthorized);
            }
            answers.push(answer.ok());
        }
        let allowed: Vec<String> = names
            .iter()
            .zip(&answers)
            .filter(|(_, may)| **may != Some(false))
            .map(|(name, _)| name.clone())
            .collect();
        let resolved = Resolved {
            omitted: u32::try_from(names.len() - allowed.len()).unwrap_or(u32::MAX),
            allowed,
        };
        Ok((resolved, answers.iter().all(Option::is_some)))
    }

    /// The namespaces where a resolution of all namespaces of `resource` kept for `context` says
    /// the person may list it, as `clients` keep them, however old; none where none was kept,
    /// where the clients were rebuilt since, and where they may list it cluster-wide or nowhere.
    /// It sends no request and no review, so a reader that may not wait for either can take it.
    pub fn allowed_namespaces(
        &self,
        context: &str,
        clients: &Arc<Clients>,
        resource: &Resource,
    ) -> Option<Vec<String>> {
        self.inner
            .cluster(&ContextName::new(context))
            .allowed(clients, &list_access(resource))
    }

    /// Whether the person may list the query's resource cluster-wide.
    pub(super) async fn may_list(&self, query: &Query) -> bool {
        self.may(&query.context, None, &list_access(&query.resource))
            .await
            .unwrap_or(false)
    }

    /// Whether RBAC lets the person do `access` in `namespace`, or with
    /// none in every namespace: a SelfSubjectAccessReview, kept with the
    /// context's clients; none when the cluster cannot answer. An access to
    /// one object asks for the whole resource first, which a rule without
    /// `resourceNames` grants, and for the object by name only when that
    /// says no, since a rule that lists names grants only them.
    pub async fn may(
        &self,
        context: &str,
        namespace: Option<&str>,
        access: &Access,
    ) -> Option<bool> {
        let cluster = &self.inner.cluster(&ContextName::new(context));
        self.over(context, |clients| async move {
            if access.name.is_some() {
                let whole = Access {
                    name: None,
                    ..access.clone()
                };
                if matches!(review(&clients, cluster, namespace, &whole).await, Ok(true)) {
                    return Some(true);
                }
            }
            review(&clients, cluster, namespace, access).await.ok()
        })
        .await
        .ok()?
    }
}

/// The answer `cluster` keeps for the access, else a review of `clients`.
async fn review(
    clients: &Arc<Clients>,
    cluster: &Arc<Cluster>,
    namespace: Option<&str>,
    access: &Access,
) -> Result<bool, Failure> {
    let namespace = authorized_in(namespace, access);
    let ask = || {
        let clients = Arc::clone(clients);
        let (namespace, access) = (namespace.map(str::to_owned), access.clone());
        async move {
            allows(&clients, namespace.as_deref(), &access)
                .await
                .map_err(|error| upstream::failure(&error, "create", "selfsubjectaccessreviews"))
        }
        .boxed()
    };
    cluster.review(clients, namespace, access, ask).await
}

/// Whether RBAC lets the credential of `clients` do `access` in
/// `namespace`, or with none in every namespace: one
/// SelfSubjectAccessReview, asked where kube-apiserver would authorize the
/// request.
pub async fn allows(
    clients: &Clients,
    namespace: Option<&str>,
    access: &Access,
) -> Result<bool, kube::Error> {
    let review = SelfSubjectAccessReview {
        spec: SelfSubjectAccessReviewSpec {
            resource_attributes: Some(ResourceAttributes {
                verb: Some(access.verb.clone()),
                group: Some(access.group.clone()),
                resource: Some(access.resource.clone()),
                subresource: access.subresource.clone(),
                namespace: authorized_in(namespace, access).map(str::to_owned),
                name: access.name.clone(),
                ..ResourceAttributes::default()
            }),
            ..SelfSubjectAccessReviewSpec::default()
        },
        ..SelfSubjectAccessReview::default()
    };
    let reviews = Api::<SelfSubjectAccessReview>::all(clients.api.clone());
    let answer = reviews.create(&PostParams::default(), &review).await?;
    Ok(answer.status.is_some_and(|status| status.allowed))
}

/// The namespace kube-apiserver authorizes a request of `access` in: a
/// namespace's own for a request on it (apiserver v0.37.1,
/// `endpoints/request/requestinfo.go`).
pub fn authorized_in<'a>(namespace: Option<&'a str>, access: &'a Access) -> Option<&'a str> {
    match (
        &access.name,
        access.group.as_str(),
        access.resource.as_str(),
    ) {
        (Some(name), "", "namespaces") => Some(name.as_str()),
        _ => namespace,
    }
}

pub(super) fn list_access(resource: &Resource) -> Access {
    Access {
        verb: "list".to_owned(),
        group: resource.group.clone(),
        resource: resource.resource.clone(),
        subresource: None,
        name: None,
    }
}
