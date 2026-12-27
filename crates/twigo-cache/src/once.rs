//! A list read once (ARCHITECTURE 3.4): the rows of a subscription put through the query view
//! a list's batcher uses, until every part has listed or been refused, and answered as they
//! stand. The subscription ends with the answer, its upstreams lingering as a closed list's do.
//! A `group_by` orders the rows by group as a list does and leaves out those of its closed
//! groups. It joins no metrics, so the answer has no CPU and Memory columns, and a sort by either
//! is the list's own order, as by any column the list lacks.
//!
//! [`paged_in`] reads a collection once in pages with clients it is given, with no hub and no
//! watch, each page decoded as a job of a caller's [`Jobs`], [`named`] one object of a collection
//! by name that way, and [`page_in`] one page of a collection.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use jiff::Timestamp;
use tokio::time::{Instant, timeout_at};
use twigo_extension::HealthRule;
use twigo_ipc::{IpcError, ListedRows};
use twigo_kube::client::Clients;

use crate::decode::{Decode, DecodeError, Page};
use crate::hub::{Hub, Query, Shown};
use crate::request::{Collection, Format, Selectors, field_value};
pub use crate::upstream::Paged;
use crate::upstream::{self, Pages, Unread};
use crate::view::{QueryView, Spec};

/// How long a read waits, from its start, for its clients, its access review and the parts of
/// its list, whose answer then holds what they have.
pub const SETTLE: Duration = Duration::from_secs(3);

/// The first `rows` rows of the rows `spec` keeps among those `query` reads. The hub settles
/// what all namespaces, or several, read apart from the subscription, which has no part
/// until then, so a list still waiting by the bound answers `connecting`, as one waiting for its
/// clients does: nothing, and one part with nothing unready. `told` is the extension's rule for
/// the rows' health, taken where the core has none.
pub async fn read(
    hub: &Hub,
    query: Query,
    spec: Spec,
    told: Option<Arc<HealthRule>>,
    rows: u32,
) -> Result<ListedRows, IpcError> {
    let until = Instant::now() + SETTLE;
    let mut view = QueryView::new(spec);
    view.told_by(told);
    view.set_window(0, rows);
    let mut subscription = hub.rows(query).await?;
    let (mut late, mut passed) = (false, false);
    loop {
        let shown = subscription.drain_shown(false);
        if late || shown.settled() {
            let Shown {
                delta,
                status,
                parts,
                ..
            } = if passed {
                subscription.drain_shown(true)
            } else {
                shown
            };
            view.apply(delta);
            return Ok(view.listed(status, parts));
        }
        passed = true;
        late = timeout_at(until, subscription.changed()).await.is_err();
    }
}

/// Where a read runs what it makes of the answers it read: an agent's call runs it as its
/// client's job on the blocking pool, so no parse of a cluster's answer for it holds an async
/// worker that the window's reads share.
pub trait Jobs: Sync {
    /// What `job` returns, run off the async workers.
    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> impl Future<Output = T> + Send;
}

/// Runs each job where its caller runs, as the window's own work does.
pub struct Here;

impl Jobs for Here {
    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> impl Future<Output = T> + Send {
        std::future::ready(job())
    }
}

/// At most `most` items of a collection, read once in pages with `clients`, each stamped with the
/// time its page arrived and decoded by `decoder` as a job of `jobs`, and whether more were left
/// unread; a request's failure as [`twigo_kube::errors::request`] says it.
pub async fn paged_in<D: Decode + Default>(
    clients: &Clients,
    collection: &Collection<'_>,
    decoder: &mut D,
    most: usize,
    jobs: &impl Jobs,
) -> Result<Paged<D::Item>, IpcError> {
    let clock: upstream::Clock = Arc::new(Timestamp::now);
    let mut pages = InJobs { decoder, jobs };
    let read = upstream::pages(clients, &clock, collection, &mut pages, most).await;
    read.map_err(unread)
}

/// A decoder whose pages are decoded as jobs.
struct InJobs<'a, D, J> {
    decoder: &'a mut D,
    jobs: &'a J,
}

impl<D: Decode + Default, J: Jobs> Pages for InJobs<'_, D, J> {
    type Item = D::Item;

    async fn page(
        &mut self,
        body: Bytes,
        received: Timestamp,
    ) -> Result<Page<D::Item>, DecodeError> {
        let mut held = std::mem::take(self.decoder);
        let (held, page) = self
            .jobs
            .run(move || {
                let page = held.decode_list(&body, received);
                (held, page)
            })
            .await;
        *self.decoder = held;
        page
    }
}

/// A page of at most `limit` items of a collection from `token`, read once
/// with `clients` and decoded by `decoder` as a job of `jobs`, for a caller
/// that decides after each page whether to read the next.
pub async fn page_in<D: Decode + Default>(
    clients: &Clients,
    collection: &Collection<'_>,
    decoder: &mut D,
    limit: u32,
    token: Option<&str>,
    jobs: &impl Jobs,
) -> Result<Page<D::Item>, IpcError> {
    let clock: upstream::Clock = Arc::new(Timestamp::now);
    let (body, received) = upstream::page(clients, &clock, collection, limit, token)
        .await
        .map_err(unread)?;
    let page = InJobs { decoder, jobs }.page(body, received).await;
    page.map_err(|error| upstream::undecodable(&error))
}

/// A read's failure as [`twigo_kube::errors::request`] says it.
fn unread(unread: Unread) -> IpcError {
    match unread {
        Unread::Request(error) => twigo_kube::errors::request(&error),
        Unread::Undecodable(error) => upstream::undecodable(&error),
    }
}

/// The object named `name` of the collection at `path`, read once in `format` with `clients` as a
/// list of that name, as kubectl's describe reads one, and decoded as a job of `jobs`; none where
/// the collection holds none.
pub async fn named<D: Decode + Default>(
    clients: &Clients,
    path: &str,
    format: Format,
    name: &str,
    decoder: &mut D,
    jobs: &impl Jobs,
) -> Result<Option<D::Item>, IpcError> {
    let selectors = Selectors {
        field: Some(format!("metadata.name={}", field_value(name))),
        label: None,
    };
    let collection = Collection {
        path,
        format,
        selectors: &selectors,
    };
    let read = paged_in(clients, &collection, decoder, 1, jobs).await?;
    Ok(read.items.into_iter().next())
}
