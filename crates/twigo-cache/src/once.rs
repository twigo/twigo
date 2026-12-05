//! A list read once (ARCHITECTURE 3.4): the rows of a subscription put through the query view
//! a list's batcher uses, until every part has listed or been refused, and answered as they
//! stand. The subscription ends with the answer, its upstreams lingering as a closed list's do.
//! A `group_by` orders the rows by group as a list does and leaves out those of its collapsed
//! groups. It joins no metrics, so the answer has no CPU and Memory columns, and a sort by either
//! is by Name, as by any column the list lacks.
//!
//! [`paged`] reads a collection once in pages with clients it is given, with no hub and no watch,
//! and [`named`] one object of it by name.

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use tokio::time::{Instant, timeout_at};
use twigo_ipc::{IpcError, ListedRows};
use twigo_kube::client::Clients;

use crate::decode::Decode;
use crate::hub::{Hub, Query, Shown};
use crate::request::{Collection, Format, Selectors, field_value};
pub use crate::upstream::Paged;
use crate::upstream::{self, Unread};
use crate::view::{QueryView, Spec};

/// How long a read waits, from its start, for its clients, its access review and the parts of
/// its list, whose answer then holds what they have.
pub const SETTLE: Duration = Duration::from_secs(3);

/// The first `rows` rows of the rows `spec` keeps among those `query` reads. The hub settles
/// what all namespaces, or more than four, read apart from the subscription, which has no part
/// until then, so a list still waiting by the bound answers `connecting`, as one waiting for its
/// clients does: nothing, and one part with nothing unready.
pub async fn read(hub: &Hub, query: Query, spec: Spec, rows: u32) -> Result<ListedRows, IpcError> {
    let until = Instant::now() + SETTLE;
    let mut view = QueryView::new(spec);
    let mut subscription = hub.rows(query).await?;
    let (mut late, mut passed) = (false, false);
    loop {
        let shown = subscription.drain_shown(false);
        if late || shown.settled() {
            let Shown {
                delta,
                status,
                parts,
            } = if passed {
                subscription.drain_shown(true)
            } else {
                shown
            };
            view.apply(delta);
            return Ok(view.listed(rows, status, parts));
        }
        passed = true;
        late = timeout_at(until, subscription.changed()).await.is_err();
    }
}

/// At most `most` items of a collection, read once in pages with `clients`,
/// each stamped with the time its page arrived, and whether more were left
/// unread; a request's failure as [`twigo_kube::errors::request`] says it.
pub async fn paged<D: Decode>(
    clients: &Clients,
    collection: &Collection<'_>,
    decoder: &mut D,
    most: usize,
) -> Result<Paged<D::Item>, IpcError> {
    let clock: upstream::Clock = Arc::new(Timestamp::now);
    let read = upstream::pages(clients, &clock, collection, decoder, most).await;
    read.map_err(|unread| match unread {
        Unread::Request(error) => twigo_kube::errors::request(&error),
        Unread::Undecodable(error) => upstream::undecodable(&error),
    })
}

/// The object named `name` of the collection at `path`, read once in `format` with `clients` as a
/// list of that name, as kubectl's describe reads one; none where the collection holds none.
pub async fn named<D: Decode>(
    clients: &Clients,
    path: &str,
    format: Format,
    name: &str,
    decoder: &mut D,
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
    let read = paged(clients, &collection, decoder, 1).await?;
    Ok(read.items.into_iter().next())
}
