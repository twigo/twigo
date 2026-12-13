//! What needs attention in a space (ARCHITECTURE 3.6, 4.1): the Deployments and the pods of its
//! scope, which the home's counts hold already, read through the hub and folded by cause. The home
//! opens it as an item that sends batches with flow control, as an open object does (3.5), and
//! quick access reads it once.

use tokio::time::{Instant, sleep_until};
use twigo_cache::flush::{Batches, FLUSH, Running};
use twigo_cache::hub::{Hub, Join, Query, RowFormat, Subscription, Through, combine};
use twigo_cache::once::SETTLE;
use twigo_cache::request::Selectors;
use twigo_cache::table::Row;
use twigo_ipc::{Attention, AttentionBatch, IpcError, PodsJoin, ViewState};
use twigo_kinds::DEPLOYMENTS;

/// An open attention: dropping it ends its task and its upstreams.
pub(crate) struct Opened {
    running: Running<()>,
}

impl Opened {
    pub(crate) fn spawn(
        reading: Reading,
        send: impl FnMut(AttentionBatch) -> bool + Send + 'static,
    ) -> Self {
        Self {
            running: Running::spawn("attention", Open::new(reading), send),
        }
    }

    pub(crate) fn ack(&self, seq: u32) {
        self.running.ack(seq);
    }
}

/// What an attention reads of a scope: its Deployments as Table rows, and through the hub's join
/// the pods as Table rows and the ReplicaSets as Metadata rows, the upstreams a list of
/// Deployments holds, so that nothing is read twice.
pub(crate) struct Reading {
    deployments: Subscription<Row>,
    join: Join,
    status: ViewState,
    joined: PodsJoin,
    settled: bool,
}

impl Reading {
    pub(crate) async fn open(
        hub: &Hub,
        context: String,
        namespaces: Vec<String>,
    ) -> Result<Self, IpcError> {
        let query = Query {
            context,
            resource: DEPLOYMENTS.resource(),
            format: RowFormat::Table,
            namespaces,
            selectors: Selectors::default(),
        };
        let join = hub.join(&query, Through::ReplicaSets);
        let deployments = hub.rows(query).await?;
        Ok(Self {
            deployments,
            join,
            status: ViewState::Connecting { cause: None },
            joined: PodsJoin::Read,
            settled: false,
        })
    }

    /// Takes in what changed upstream.
    fn drain(&mut self) {
        let deployments = self.deployments.drain_shown(false);
        let read = self.join.read();
        self.status = combine([deployments.status.clone(), read.status].into_iter());
        self.joined = read.state;
        self.settled = deployments.settled() && read.settled;
    }

    fn attention(&self) -> Attention {
        Attention {
            status: self.status.clone(),
            joined: self.joined.clone(),
            total: 0,
            causes: Vec::new(),
        }
    }
}

/// What needs attention now, read once: it waits until the Deployments and the pods have listed or
/// been refused, [`SETTLE`] at most from the call, and answers with what it holds then. Its
/// upstreams end with the answer and linger as those of a closed list do.
pub(crate) async fn read_once(
    hub: &Hub,
    context: String,
    namespaces: Vec<String>,
) -> Result<Attention, IpcError> {
    let until = Instant::now() + SETTLE;
    let mut reading = Reading::open(hub, context, namespaces).await?;
    loop {
        reading.drain();
        let now = Instant::now();
        if reading.settled || now >= until {
            return Ok(reading.attention());
        }
        sleep_until((now + FLUSH).min(until)).await;
    }
}

struct Open {
    reading: Reading,
    sent: Option<Attention>,
}

impl Open {
    fn new(reading: Reading) -> Self {
        Self {
            reading,
            sent: None,
        }
    }
}

impl Batches for Open {
    type Asked = ();
    type Batch = AttentionBatch;

    fn take(&mut self, (): ()) -> bool {
        false
    }

    async fn batch(&mut self, seq: u32) -> Option<AttentionBatch> {
        self.reading.drain();
        let attention = self.reading.attention();
        if self.sent.as_ref() == Some(&attention) {
            return None;
        }
        self.sent = Some(attention.clone());
        Some(AttentionBatch { seq, attention })
    }

    fn ended(&mut self, seq: u32, _asked: &mut ()) -> AttentionBatch {
        AttentionBatch {
            seq,
            attention: Attention {
                status: ViewState::Error {
                    error: IpcError::panicked("this attention"),
                },
                joined: self.reading.joined.clone(),
                total: 0,
                causes: Vec::new(),
            },
        }
    }
}

#[cfg(test)]
mod tests;
