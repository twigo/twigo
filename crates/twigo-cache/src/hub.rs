//! The watch hub (ARCHITECTURE 3.2): one upstream per context, resource,
//! scope, server-side selectors and form, shared by every subscription.
//!
//! - An upstream counts its subscriptions and lingers for [`LINGER`] after
//!   the last leaves, so going back and forth costs nothing.
//! - When a watch waits for the context's budget, the least recently used
//!   idle upstream of the context is evicted; with none, the watch stays
//!   `queued`.
//! - A subscription to a few namespaces gets an upstream per namespace;
//!   to more than four, one cluster-wide upstream when the person may list
//!   the resource cluster-wide, filtered by namespace in Rust.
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

mod access;
mod registry;
mod subscription;

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::Timestamp;
use twigo_ipc::{IpcError, ViewState};
use twigo_kinds::{Resource, Scope, segment};
use twigo_kube::client::Clients;

use crate::cluster::Cluster;
use crate::object::Object;
use crate::request::{Format, Selectors, field_value};
use crate::table::Row;
use crate::upstream::{Clock, Spec};

use registry::Registry;
use subscription::{move_off, settle};

pub use crate::upstream::{Connect, ConnectError, RETRY_WITHIN, backoff, refusal_pause};
pub use subscription::{Delta, Shown, Subscription, combine};

/// How long an upstream outlives its last subscription.
pub const LINGER: Duration = Duration::from_secs(60);
/// More namespaces than this share one cluster-wide upstream.
const NAMESPACES: usize = 4;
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

    /// The rows of a resource in the query's namespaces, unless a name
    /// can be no path segment.
    pub async fn rows(&self, query: Query) -> Result<Subscription<Row>, IpcError> {
        query.resource.check()?;
        for namespace in &query.namespaces {
            segment(namespace)?;
        }
        let format = match query.format {
            RowFormat::Table => Format::Table,
            RowFormat::Metadata => Format::Metadata,
        };
        let key = Key {
            context: ContextName::new(&query.context),
            resource: query.resource.clone(),
            format,
            scope: Scope::Cluster,
            selectors: query.selectors.clone(),
        };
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
        if query.resource.namespaced && namespaces.is_empty() {
            // The clients may take long to come, as they do while a credential
            // plugin signs the person in, and the list says `connecting` until
            // they do, so what it reads is settled apart from this call.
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
        let cluster_wide =
            namespaces.is_empty() || (namespaces.len() > NAMESPACES && self.may_list(&query).await);
        let namespaces = &namespaces[..];
        if cluster_wide {
            let part = self.hold(&key, subscription.filter());
            subscription.set_parts(vec![part]);
        } else if let Some(part) = self.borrow(&key, &subscription) {
            subscription.set_parts(vec![part]);
            // It may have lingered out before the part was in place.
            if self.inner.expired(&key) {
                let moving = Arc::downgrade(&subscription.inner);
                #[expect(
                    clippy::disallowed_methods,
                    reason = "uncontained: a panic leaves the list on the cluster-wide upstream it should have left, which stays open as long as the list lives, with every namespace's rows and one of the context's watches, while the list's rows keep changing; only the log shows it"
                )]
                tokio::spawn(move_off(moving, self.clone(), key));
            }
        } else {
            let parts = self.per_namespace(&key, namespaces);
            subscription.set_parts(parts);
        }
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
}

impl Inner {
    fn cluster(&self, context: &ContextName) -> Arc<Cluster> {
        let mut clusters = self.clusters.lock().expect("clusters lock");
        Arc::clone(clusters.entry(context.clone()).or_default())
    }
}

#[cfg(test)]
pub(crate) mod live;
#[cfg(test)]
mod parts_tests;
#[cfg(test)]
mod tests;
