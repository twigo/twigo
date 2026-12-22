//! What a context serves (ARCHITECTURE 3.6), followed: discovery comes from
//! the disk cache revalidated with its ETags, and again after the CRDs or
//! APIServices the hub lists change, every minute while the person may not
//! list them, after the hub's longest backoff while it fails, which keeps
//! the resources the server last answered, once the cluster takes a
//! credential it refused, and once the context's entry in the kubeconfig
//! changes. It lasts as long as something follows the context, with a
//! follower shared by all that do.

mod followed;

pub use followed::{Followed, Followers, Resources};

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::{Instant, sleep_until};
use twigo_ipc::{Discovered, IpcError, ViewState};
use twigo_kinds::{API_SERVICES, CUSTOM_RESOURCE_DEFINITIONS, Kind};
use twigo_kube::client::{Build, Clients, Cluster};
use twigo_kube::credentials::Status;
use twigo_kube::discovery::{Cache, Discovery, Error};
use twigo_kube::errors::{Class, classify};
use twigo_kube::kubeconfig::Fingerprint;

use crate::hub::{Hub, Query, RETRY_WITHIN, RowFormat, Subscription};
use crate::metrics::Api;
use crate::request::Selectors;
use crate::table::Row;
use crate::upstream::unasked;

/// The API server updates its discovery from a change of a CRD or an
/// APIService in a controller of its own, which may not be done when the
/// change reaches Twigo: discovery is fetched once the changes settle, or
/// the first recheck after the first of them, whichever comes first, and
/// at the rechecks after the last of them.
const SETTLE: Duration = Duration::from_millis(500);
const RECHECKS: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(10)];
/// kube-aggregator's `discoveryRefreshInterval`, how often the API server
/// asks an aggregated server for its discovery.
pub const POLL: Duration = Duration::from_secs(60);

pub struct Follower {
    hub: Hub,
    cache: Arc<Cache>,
    context: String,
    /// The context's fingerprint, whose change restarts the follower.
    entry: watch::Receiver<Option<Fingerprint>>,
    indexes: [Index; 2],
    /// The discovery last answered, or cached, by the cluster.
    known: Option<(Cluster, Discovery)>,
    /// Whether the server answered `known` to this follower: a cached copy
    /// may be another cluster's at the same address and with the same
    /// trust, as behind a load balancer, which only the server's ETags tell
    /// apart.
    confirmed: bool,
    /// Whether the clients of the last fetch were replaced.
    abandoned: Option<watch::Receiver<bool>>,
    /// The fetches due after a change, soonest first.
    due: Vec<Instant>,
    /// When the first change since the last fetch came.
    burst: Option<Instant>,
    poll: Instant,
    /// What the last fetch's failure asks for.
    failed: Option<Failed>,
    refused: Option<Refused>,
    /// The cluster the last `Pending` named.
    named: Option<Cluster>,
    last: Option<Discovered>,
    /// What the context served of the Metrics API when `last` was sent.
    served: Api,
    asked: Arc<watch::Sender<()>>,
    /// Whether it was asked since the last fetch began.
    heard: watch::Receiver<()>,
}

enum Failed {
    Retry,
    /// The context's credential failed with these clients, whose plugin
    /// stood so before the fetch: the next waits as the hub's upstreams do,
    /// unless the person changes the context's entry or whoever follows the
    /// context again asks for it (ARCHITECTURE 3.6).
    Credential(Arc<Clients>, Option<watch::Receiver<Status>>),
}

/// A credential the cluster did not take: until it answers, or somebody asks,
/// the fetches over the same clients carry only the one the context keeps.
struct Refused {
    clients: Build,
    /// Why, which each fetch that fails says again until the context's plugin
    /// gives another.
    why: Option<IpcError>,
}

#[derive(Clone)]
pub struct Retry(Arc<watch::Sender<()>>);

impl Retry {
    pub fn ask(&self) {
        self.0.send_replace(());
    }
}

/// CRDs or APIServices, as the hub lists their metadata.
struct Index {
    rows: Subscription<Row>,
    /// A digest of the rows' names and versions, once listed.
    seen: Option<u64>,
}

impl Follower {
    pub async fn new(
        hub: Hub,
        cache: Arc<Cache>,
        context: String,
        mut entry: watch::Receiver<Option<Fingerprint>>,
    ) -> Self {
        entry.borrow_and_update();
        let indexes = indexes(&hub, &context).await;
        let listed = indexes.iter().any(|index| index.seen.is_some());
        let (asked, heard) = watch::channel(());
        let mut follower = Self {
            hub,
            cache,
            context,
            entry,
            indexes,
            known: None,
            confirmed: false,
            abandoned: None,
            due: Vec::new(),
            burst: None,
            poll: Instant::now() + POLL,
            failed: None,
            refused: None,
            named: None,
            last: None,
            served: Api::Absent,
            asked: Arc::new(asked),
            heard,
        };
        // Indexes that another follower left listed have told it changes
        // whose discovery may still lag.
        if listed {
            follower.schedule();
        }
        follower
    }

    /// The cluster the context reaches at first, as soon as its clients
    /// are built, then its resources, then each time they change or what
    /// they say of the Metrics API does, which a stale version and an absent
    /// group both leave out of the resources, with the cluster named first
    /// again whenever an edit moves the context to another.
    pub async fn next(&mut self) -> Discovered {
        let mut wait = !matches!(self.last, None | Some(Discovered::Pending { .. }));
        loop {
            if wait {
                self.wait().await;
            }
            wait = true;
            self.burst = None;
            let Some(discovered) = self.fetch().await else {
                wait = false;
                continue;
            };
            self.poll = Instant::now() + POLL;
            let served = match discovered {
                Discovered::Ready { .. } => self.confirmed().map_or(Api::Absent, Api::of),
                Discovered::Pending { .. } | Discovered::Failed { .. } => Api::Absent,
            };
            if self.last.as_ref() != Some(&discovered) || self.served != served {
                self.last = Some(discovered.clone());
                self.served = served;
                return discovered;
            }
        }
    }

    /// Asks it to fetch again, as a new follower would, when its last fetch failed or the one
    /// under way does, with whichever credential the context gets.
    pub fn retry(&self) -> Retry {
        Retry(Arc::clone(&self.asked))
    }

    /// The discovery the cluster last answered to this follower, or
    /// confirmed against its ETags, as the last [`Self::next`] sent it.
    pub fn confirmed(&self) -> Option<&Discovery> {
        self.known
            .as_ref()
            .filter(|_| self.confirmed)
            .map(|(_, discovery)| discovery)
    }

    /// What the context serves of the Metrics API, as the last [`Self::next`] sent it.
    pub fn api(&self) -> Api {
        self.served
    }

    pub fn fingerprint(&self) -> Option<Fingerprint> {
        *self.entry.borrow()
    }

    async fn wait(&mut self) {
        if let Some(Failed::Credential(clients, plugin)) = &mut self.failed {
            tokio::select! {
                () = edited(&mut self.entry) => {}
                _ = self.heard.changed() => {}
                given = unasked(clients, plugin) => {
                    if given && let Some(refused) = &mut self.refused {
                        refused.why = None;
                    }
                    return;
                }
            }
            return self.restart().await;
        }
        let retry = self.failed.is_some().then(|| Instant::now() + RETRY_WITHIN);
        loop {
            let refused = self.indexes.iter().any(Index::refused);
            let due = self.due.first().copied();
            let [crds, apiservices] = &mut self.indexes;
            // In order, so an edit restarts before a change its new
            // subscriptions tell again.
            let changed = tokio::select! {
                biased;
                () = edited(&mut self.entry) => return self.restart().await,
                _ = self.heard.changed(), if retry.is_some() => return self.restart().await,
                () = replaced(&mut self.abandoned) => return,
                () = sleep_until(due.unwrap_or(self.poll)), if due.is_some() => {
                    self.due.remove(0);
                    return;
                }
                () = sleep_until(retry.unwrap_or(self.poll)), if retry.is_some() => return,
                () = sleep_until(self.poll), if refused => return,
                changed = crds.changed() => changed,
                changed = apiservices.changed() => changed,
            };
            if changed {
                self.schedule();
            }
        }
    }

    /// The fetches after a change, from now.
    fn schedule(&mut self) {
        let now = Instant::now();
        let burst = *self.burst.get_or_insert(now);
        let settled = (now + SETTLE).min(burst + RECHECKS[0]);
        self.due = std::iter::once(settled)
            .chain(RECHECKS.map(|after| now + after))
            .collect();
    }

    /// Holds the indexes anew, which ends the wait of those that failed too,
    /// and forgets the failure. The fetches due after a change stay,
    /// since the server's discovery may still lag it, and a change the old
    /// subscriptions had not told yet is one too.
    async fn restart(&mut self) {
        let indexes = indexes(&self.hub, &self.context).await;
        let untold = indexes
            .iter()
            .zip(&self.indexes)
            .any(|(new, old)| new.seen.is_some() && new.seen != old.seen);
        self.indexes = indexes;
        self.failed = None;
        self.refused = None;
        if untold {
            self.schedule();
        }
    }

    /// The cluster when the clients reach another than the one named last,
    /// else discovery; none when an edit came while it was asked.
    async fn fetch(&mut self) -> Option<Discovered> {
        if self.heard.borrow_and_update().has_changed() {
            self.refused = None;
        }
        let clients = match self.hub.clients(&self.context).await {
            Ok(clients) => clients,
            Err(error) => {
                // Whatever server the context now reaches, it is not known.
                self.abandoned = None;
                self.known = None;
                return Some(self.failure(error.into_error(), Failed::Retry));
            }
        };
        self.abandoned = Some(clients.connections().abandoned());
        let cluster = clients.cluster().to_owned();
        if self.named.as_ref() != Some(&cluster) {
            self.named = Some(cluster.clone());
            return Some(Discovered::Pending {
                cluster: cluster.as_str().to_owned(),
            });
        }
        if self
            .known
            .as_ref()
            .is_none_or(|(known, _)| *known != cluster)
        {
            self.known = load(&self.cache, &cluster)
                .await
                .map(|found| (cluster.clone(), found));
            self.confirmed = false;
        }
        let cached = self.known.as_ref().map(|(_, discovery)| discovery);
        let plugin = clients.plugin_status();
        self.refused
            .take_if(|refused| refused.clients != clients.build());
        let api = match self.refused {
            Some(_) => clients.kept().api,
            None => clients.api.clone(),
        };
        let refreshed = tokio::select! {
            biased;
            () = edited(&mut self.entry) => None,
            refreshed = Discovery::refresh(&api, cached) => Some(refreshed),
        };
        let Some(refreshed) = refreshed else {
            // The request may wait on the old cluster's timeout or sign-in,
            // while the edit may have moved the context to another one.
            self.restart().await;
            return None;
        };
        match refreshed {
            Ok(None) => self.confirmed = true,
            Ok(Some(discovery)) => {
                store(&self.cache, &cluster, &discovery).await;
                self.known = Some((cluster, discovery));
                self.confirmed = true;
            }
            Err(error) => {
                let class = match &error {
                    Error::Request(request) => Some(classify(request)),
                    _ => None,
                };
                let error = IpcError::from(&error);
                let failed = match class {
                    Some(Class::Credential { .. }) => {
                        let refused = self.refused.get_or_insert(Refused {
                            clients: clients.build(),
                            why: None,
                        });
                        refused.why.get_or_insert_with(|| error.clone());
                        Failed::Credential(clients, plugin)
                    }
                    // Who does not answer says nothing of the credential.
                    Some(Class::Transient) => Failed::Retry,
                    _ => {
                        self.refused = None;
                        Failed::Retry
                    }
                };
                let why = self
                    .refused
                    .as_ref()
                    .and_then(|refused| refused.why.clone());
                return Some(self.failure(why.unwrap_or(error), failed));
            }
        }
        self.failed = None;
        self.refused = None;
        let (cluster, discovery) = self.known.as_ref().expect("refreshed or revalidated");
        Some(Discovered::Ready {
            cluster: cluster.as_str().to_owned(),
            resources: discovery.resources(),
        })
    }

    /// The resources the server last answered, a failed refresh
    /// notwithstanding, or the failure when it answered none.
    fn failure(&mut self, error: IpcError, failed: Failed) -> Discovered {
        self.failed = Some(failed);
        match &self.known {
            Some((cluster, discovery)) if self.confirmed => Discovered::Ready {
                cluster: cluster.as_str().to_owned(),
                resources: discovery.resources(),
            },
            _ => Discovered::Failed { error },
        }
    }
}

/// The discovery of `cluster` that `cache` keeps, read on the blocking pool;
/// none where it keeps none or cannot read it, which the log says.
pub async fn load(cache: &Arc<Cache>, cluster: &Cluster) -> Option<Discovery> {
    let (cache, key) = (Arc::clone(cache), cluster.clone());
    let loaded = twigo_panic::blocking(move || cache.load(&key)).await;
    loaded.unwrap_or_else(|error| {
        tracing::warn!(server = cluster.url(), %error, "could not read the cached discovery");
        None
    })
}

/// Keeps `discovery` of `cluster` in `cache`, written on the blocking pool;
/// a write that fails the log says.
pub async fn store(cache: &Arc<Cache>, cluster: &Cluster, discovery: &Discovery) {
    let (cache, key) = (Arc::clone(cache), cluster.clone());
    let discovery = discovery.clone();
    let stored = twigo_panic::blocking(move || cache.store(&key, &discovery)).await;
    if let Err(error) = stored {
        tracing::warn!(server = cluster.url(), %error, "could not cache the discovery");
    }
}

impl Index {
    fn new(rows: Subscription<Row>) -> Self {
        let mut index = Self { rows, seen: None };
        index.seen = index.digest();
        index
    }

    fn refused(&self) -> bool {
        matches!(
            self.rows.state(),
            ViewState::Forbidden { .. } | ViewState::Error { .. }
        )
    }

    fn digest(&self) -> Option<u64> {
        if !self.rows.listed() {
            return None;
        }
        let mut rows: Vec<(Box<str>, Box<str>)> = self
            .rows
            .items()
            .iter()
            .map(|row| (row.meta.name.clone(), row.meta.resource_version.clone()))
            .collect();
        rows.sort();
        let mut hasher = DefaultHasher::new();
        rows.hash(&mut hasher);
        Some(hasher.finish())
    }

    /// Waits for a change of its rows or its state; whether its rows
    /// changed, their first whole list included.
    async fn changed(&mut self) -> bool {
        self.rows.changed().await;
        let seen = self.digest();
        if seen.is_none() || seen == self.seen {
            return false;
        }
        self.seen = seen;
        true
    }
}

/// The CRDs and the APIServices of the context, as the hub lists their
/// metadata.
async fn indexes(hub: &Hub, context: &str) -> [Index; 2] {
    let index = async |kind: Kind| {
        let rows = hub
            .rows(Query {
                context: context.to_owned(),
                resource: kind.resource(),
                format: RowFormat::Metadata,
                namespaces: Vec::new(),
                selectors: Selectors::default(),
            })
            .await
            .expect("its names are path segments");
        Index::new(rows)
    };
    [
        index(CUSTOM_RESOURCE_DEFINITIONS).await,
        index(API_SERVICES).await,
    ]
}

/// Waits for the context's entry to change; never once nothing follows it.
async fn edited(entry: &mut watch::Receiver<Option<Fingerprint>>) {
    if entry.changed().await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn replaced(abandoned: &mut Option<watch::Receiver<bool>>) {
    let Some(abandoned) = abandoned else {
        return std::future::pending().await;
    };
    if abandoned.wait_for(|abandoned| *abandoned).await.is_err() {
        std::future::pending::<()>().await;
    }
}

#[cfg(test)]
mod live;
#[cfg(test)]
mod tests;
