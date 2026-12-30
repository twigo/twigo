//! The watch hub (ARCHITECTURE 3.2): one upstream per context, resource,
//! scope, server-side selectors and form, shared by every subscription.
//!
//! - An upstream counts its subscriptions and lingers for [`LINGER`] after
//!   the last leaves, so going back and forth costs nothing.
//! - When a watch waits for the context's budget, the least recently used
//!   idle upstream of the context is evicted; with none, the watch stays
//!   `queued`.
//! - A subscription to one named namespace gets its upstream at once.
//!   A subscription to two or more gets an upstream per namespace while it
//!   names no more than its share, a quarter of the watches its context may
//!   hold when the subscription settles; to more, one cluster-wide upstream
//!   when the person may list the resource cluster-wide, filtered by
//!   namespace in Rust. What such a subscription reads is settled apart from
//!   it, as for all namespaces below: it has no part, and says `connecting`,
//!   until the context's clients have come and, past its share, the review
//!   has answered.
//! - A subscription to every namespace gets that upstream too, whole; else
//!   an upstream per namespace where a review allows listing the resource,
//!   a set kept with the clients for five minutes, and the cluster's own
//!   refusal when there is none. It has no part, and says what it waits on,
//!   until what it reads is settled.
//! - Hysteresis: a cluster-wide upstream serves narrower subscriptions too,
//!   without holding it. Once it has lingered, they move to upstreams per
//!   namespace, keeping its rows until theirs are listed.
//! - A list shows the rows of each part that has listed and is not refused,
//!   whatever the others are ([`Subscription::drain_shown`]); what needs
//!   every part, such as an object's page, reads their least ready state
//!   ([`combine`]).
//! - Rejected credentials refuse what acts or answers for a person
//!   ([`Subscription::state`], [`Subscription::whole`]) and leave in place
//!   what they look at, `stale` ([`Subscription::shown_state`]).

mod access;
mod join;
mod registry;
mod subscription;

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::Timestamp;
use twigo_ipc::{IpcError, ViewState};
use twigo_kinds::{PODS, Resource, Scope, segment};
use twigo_kube::client::Clients;

use crate::cluster::Cluster;
use crate::failing;
use crate::object::Object;
use crate::request::{Format, Selectors, field_value};
use crate::table::Row;
use crate::upstream::{Clock, Spec};

use registry::Registry;
use subscription::settle;

pub use crate::rejected::{Refusal, Try};
pub use crate::upstream::{Connect, ConnectError, RETRY_WITHIN, backoff, refusal_pause};
pub use access::{allows, authorized_in};
pub use join::{Join, Read as JoinRead, Through, pods_join, refused};
pub use subscription::{Delta, Shown, Subscription, combine};

/// How long an upstream outlives its last subscription.
pub const LINGER: Duration = Duration::from_secs(60);
/// A subscription to named namespaces takes an upstream for each of at most
/// one in this many of the watches its context may hold.
const SHARE: usize = 4;
/// How long a reader that needs a whole list waits for a stale upstream to
/// answer: two of the longest backoffs.
const STALE_FOR: Duration = RETRY_WITHIN.saturating_mul(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowFormat {
    Table,
    Metadata,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub context: String,
    pub resource: Resource,
    pub format: RowFormat,
    /// Empty for every namespace where the person may list the resource.
    pub namespaces: Vec<String>,
    pub selectors: Selectors,
}

/// A context's name, which the cache keeps what it holds of the context by
/// and gets the context's clients for; made from the core's at the cache's
/// door.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContextName(String);

impl ContextName {
    pub(crate) fn new(name: &str) -> Self {
        Self(name.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ContextName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    context: ContextName,
    resource: Resource,
    format: Format,
    scope: Scope,
    selectors: Selectors,
}

impl Key {
    /// The upstream that reads `query` in every namespace.
    fn cluster_wide(query: &Query) -> Self {
        Key {
            context: ContextName::new(&query.context),
            resource: query.resource.clone(),
            format: match query.format {
                RowFormat::Table => Format::Table,
                RowFormat::Metadata => Format::Metadata,
            },
            scope: Scope::Cluster,
            selectors: query.selectors.clone(),
        }
    }

    fn with_scope(&self, scope: Scope) -> Self {
        Key {
            scope,
            ..self.clone()
        }
    }

    fn spec(&self) -> Spec {
        Spec {
            context: self.context.clone(),
            group: self.resource.group.clone(),
            version: self.resource.version.clone(),
            path: self.resource.path(&self.scope),
            format: self.format,
            selectors: self.selectors.clone(),
            resource: self.resource.name(),
        }
    }
}

#[derive(Clone)]
pub struct Hub {
    inner: Arc<Inner>,
}

struct Inner {
    connect: Connect,
    clock: Clock,
    clusters: Mutex<HashMap<ContextName, Arc<Cluster>>>,
    registry: Mutex<Registry>,
}

fn failed(state: &ViewState) -> bool {
    matches!(
        state,
        ViewState::Forbidden { .. } | ViewState::Unauthorized | ViewState::Error { .. }
    )
}

impl Hub {
    pub fn new(connect: Connect) -> Self {
        Self::with_clock(connect, Arc::new(Timestamp::now))
    }

    /// A hub whose rows are stamped by `clock`, which a test sets.
    pub(crate) fn with_clock(connect: Connect, clock: Clock) -> Self {
        Self {
            inner: Arc::new(Inner {
                connect,
                clock,
                clusters: Mutex::default(),
                registry: Mutex::default(),
            }),
        }
    }

    /// The context's clients, as its upstreams get them.
    pub async fn clients(&self, context: &str) -> Result<Arc<Clients>, ConnectError> {
        (self.inner.connect)(ContextName::new(context)).await
    }

    /// What `read` gives over the context's clients, for what is read once
    /// and no upstream follows: asked anew over the next clients as soon as
    /// they replace those it runs over, which may reach another cluster.
    pub async fn over<F: Future>(
        &self,
        context: &str,
        read: impl Fn(Arc<Clients>) -> F,
    ) -> Result<F::Output, ConnectError> {
        loop {
            let clients = self.clients(context).await?;
            tokio::select! {
                biased;
                () = clients.connections().abandoned() => {}
                read = read(Arc::clone(&clients)) => return Ok(read),
            }
        }
    }

    /// How many named namespaces a list of the context may take an upstream
    /// each for, a quarter of the watches the context may hold now.
    async fn share(&self, context: &str) -> Result<usize, ConnectError> {
        let clients = self.clients(context).await?;
        let capacity = clients.usage().borrow().capacity;
        Ok(capacity / SHARE)
    }

    /// The rows of a resource in the query's namespaces, unless a name
    /// can be no path segment. It never waits: what all namespaces, or
    /// several, read is settled in the background, so the subscription may
    /// have no part yet.
    pub async fn rows(&self, query: Query) -> Result<Subscription<Row>, IpcError> {
        query.resource.check()?;
        for namespace in &query.namespaces {
            segment(namespace)?;
        }
        let key = Key::cluster_wide(&query);
        // A cluster-scoped resource has no namespaces to filter by, and a
        // namespace named twice gets one part.
        let mut namespaces = if query.resource.namespaced {
            query.namespaces.clone()
        } else {
            Vec::new()
        };
        namespaces.sort();
        namespaces.dedup();
        let mut subscription = Subscription::new(key.clone(), &namespaces);
        if query.resource.namespaced && namespaces.len() != 1 {
            // The clients may take long to come, as they do while a credential
            // plugin signs the person in, and the access review after them,
            // and the list says `connecting` until they have, so what it reads
            // is settled apart from this call.
            // A namespace named twice counts once toward the share.
            let query = Query {
                namespaces: namespaces.clone(),
                ..query
            };
            let mut settling = Box::pin(settle(
                Arc::downgrade(&subscription.inner),
                self.clone(),
                query,
                key,
            ));
            if futures::poll!(&mut settling).is_pending() {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "an item: `settle` runs under contain; a panic ends the list waiting with `internal.panic`, which its owner shows"
                )]
                tokio::spawn(settling);
            }
            return Ok(subscription);
        }
        self.place(&key, &subscription.inner, namespaces.is_empty());
        subscription.mark_seen();
        Ok(subscription)
    }

    /// An object, followed by an Object upstream for its editor, unless its
    /// namespace can be no path segment.
    pub fn object(
        &self,
        context: &str,
        resource: Resource,
        namespace: Option<String>,
        name: &str,
    ) -> Result<Subscription<Object>, IpcError> {
        self.selected(
            context,
            resource,
            namespace,
            Selectors {
                field: Some(format!("metadata.name={}", field_value(name))),
                label: None,
            },
        )
    }

    /// The objects the selectors pick, or all of them, in a namespace or,
    /// with none, in every namespace, followed whole by an Object upstream,
    /// as an object's events are.
    pub fn selected(
        &self,
        context: &str,
        resource: Resource,
        namespace: Option<String>,
        selectors: Selectors,
    ) -> Result<Subscription<Object>, IpcError> {
        resource.check()?;
        if let Some(namespace) = &namespace {
            segment(namespace)?;
        }
        let key = Key {
            context: ContextName::new(context),
            resource,
            format: Format::Object,
            scope: namespace.map_or(Scope::Cluster, Scope::Namespace),
            selectors,
        };
        let mut subscription = Subscription::new(key.clone(), &[]);
        let part = self.hold(&key, None);
        subscription.set_parts(vec![part]);
        Ok(subscription)
    }

    /// How many pods of the context in `namespace`, else in every namespace,
    /// a read of their pages would count as failing ([`failing::count`]),
    /// counted over the rows of the pods Table upstream that runs for the
    /// namespace, else for the cluster, while it has listed and is ready,
    /// since the rows of a stale, relisting, queued, refused or failed one may
    /// be old; none where no such upstream runs. It holds none, so none
    /// starts, lingers longer or counts toward a share for it.
    pub fn failing_pods(&self, context: &str, namespace: Option<&str>) -> Option<u32> {
        let cluster = Key {
            context: ContextName::new(context),
            resource: PODS.resource(),
            format: Format::Table,
            scope: Scope::Cluster,
            selectors: Selectors::default(),
        };
        let own = namespace.map(|name| cluster.with_scope(Scope::Namespace(name.to_owned())));
        own.into_iter().chain([cluster]).find_map(|key| {
            let upstream = self.inner.registry().entries.get(&key)?.upstream::<Row>();
            let (state, listed) = upstream.standing();
            if !listed || state != ViewState::Ready {
                return None;
            }
            upstream.store.read(|columns, rows| {
                let rows = rows.map(|row| &**row).filter(|row| {
                    namespace.is_none_or(|name| row.meta.namespace.as_deref() == Some(name))
                });
                failing::held(columns?, rows)
            })
        })
    }
}

impl Inner {
    fn cluster(&self, context: &ContextName) -> Arc<Cluster> {
        let mut clusters = self.clusters.lock().expect("clusters lock");
        Arc::clone(clusters.entry(context.clone()).or_default())
    }
}

#[cfg(test)]
mod join_tests;
#[cfg(test)]
pub(crate) mod live;
#[cfg(test)]
mod parts_tests;
#[cfg(test)]
mod tests;
