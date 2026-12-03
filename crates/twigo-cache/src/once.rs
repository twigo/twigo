//! A list read once (ARCHITECTURE 3.4): the rows of a subscription put through the query view
//! a list's batcher uses, until every part has listed or been refused, and answered as they
//! stand. The subscription ends with the answer, its upstreams lingering as a closed list's do.
//! A `group_by` orders the rows by group as a list does and leaves out those of its collapsed
//! groups. It joins no metrics, so the answer has no CPU and Memory columns, and a sort by either
//! is by Name, as by any column the list lacks.

use std::time::Duration;

use tokio::time::{Instant, timeout_at};
use twigo_ipc::{IpcError, ListedRows, Parts, ViewState};

use crate::hub::{Hub, Query, Shown};
use crate::view::{QueryView, Spec};

/// How long a read waits, from its start, for its clients, its access review and the parts of
/// its list, whose answer then holds what they have.
pub const SETTLE: Duration = Duration::from_secs(3);

/// The first `rows` rows of the rows `spec` keeps among those `query` reads. If the hub has no
/// subscription for it by then, the answer is a list that is still connecting, as one waiting
/// for its clients shows: nothing, and one part with nothing unready.
pub async fn read(hub: &Hub, query: Query, spec: Spec, rows: u32) -> Result<ListedRows, IpcError> {
    let until = Instant::now() + SETTLE;
    let mut view = QueryView::new(spec);
    let Ok(opened) = timeout_at(until, hub.rows(query)).await else {
        let status = ViewState::Connecting { cause: None };
        let parts = Parts {
            count: 1,
            unready: Vec::new(),
            omitted: 0,
        };
        return Ok(view.listed(rows, status, parts));
    };
    let mut subscription = opened?;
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
