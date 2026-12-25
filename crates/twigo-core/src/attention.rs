//! What needs attention in a space (ARCHITECTURE 4.1): the Deployments and the pods of its
//! scope, which the home's counts hold already, read through the hub and folded by cause. The home
//! opens it as an item that sends batches with flow control, as an open object does (3.5), and
//! quick access reads it once.

mod causes;
mod changes;
mod lines;

use std::collections::HashMap;
use std::sync::Arc;

use tokio::time::{Instant, sleep_until};
use twigo_cache::flush::{Batches, FLUSH, Running};
use twigo_cache::hub::{Delta, Hub, Join, Query, RowFormat, Subscription, Through, combine};
use twigo_cache::once::SETTLE;
use twigo_cache::owners::Owners;
use twigo_cache::reasons::Reasons;
use twigo_cache::request::Selectors;
use twigo_cache::store::RowKey;
use twigo_cache::table::Row;
use twigo_ipc::{Attention, AttentionBatch, Changes, IpcError, PodsJoin, ViewState};
use twigo_kinds::DEPLOYMENTS;

use causes::{Folded, RunningPods, Short, fold as fold_causes};
use changes::{Hours, Recent};
use lines::{Answers, Lines};

use crate::last_line;
use crate::objects::moved;

const READY: &str = "Ready";

/// What the open items of a core keep for each other: what the last read of each list of writes
/// found, the containers that the reads under the causes found, and the lines of their instances,
/// which the open pods read too.
#[derive(Default)]
pub(crate) struct Kept {
    hours: Hours,
    lines: Answers,
    last_lines: Arc<last_line::Cache>,
}

impl Kept {
    pub(crate) fn new(last_lines: Arc<last_line::Cache>) -> Self {
        Self {
            last_lines,
            ..Self::default()
        }
    }
}

/// What reads why the lined items of a list of `context` fail or wait.
pub(crate) fn reasons(hub: Hub, context: String, kept: Arc<Kept>) -> Box<dyn Reasons> {
    Box::new(Lines::of_list(hub, context, kept))
}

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
/// the pods and the ReplicaSets as Table rows, the upstreams a list of
/// Deployments holds, so that nothing is read twice. It holds, beyond them, the pod-owner index
/// over the pods and ReplicaSets, whose size follows the pods that are wrong, the Deployments
/// short of ready, and the causes it folded.
pub(crate) struct Reading {
    deployments: Subscription<Row>,
    join: Join,
    owners: Owners,
    short: HashMap<Arc<str>, Short>,
    ready_at: Option<usize>,
    running: RunningPods,
    status: ViewState,
    joined: PodsJoin,
    /// The pods and the ReplicaSets have listed, in every namespace or in those the cluster did
    /// not refuse, so a pod's workload is known.
    pods_read: bool,
    /// As [`Shown::rejected`] says, of what it reads.
    rejected: bool,
    settled: bool,
    folded: Folded,
    /// The reads of the lines under the causes, which only an open attention makes.
    lines: Option<Lines>,
    /// The writes of the last hour, which only an open attention reads.
    changes: Option<Recent>,
    arrived: bool,
}

impl Reading {
    pub(crate) async fn open(
        hub: &Hub,
        context: String,
        namespaces: Vec<String>,
        kept: Option<Arc<Kept>>,
    ) -> Result<Self, IpcError> {
        let lines = kept
            .as_ref()
            .map(|kept| Lines::new(hub.clone(), context.clone(), Arc::clone(kept)));
        let query = Query {
            context: context.clone(),
            resource: DEPLOYMENTS.resource(),
            format: RowFormat::Table,
            namespaces: namespaces.clone(),
            selectors: Selectors::default(),
        };
        let join = hub.join(&query, Through::ReplicaSets);
        let deployments = hub.rows(query).await?;
        let changes = kept.map(|kept| Recent::new(kept, hub.clone(), context, namespaces));
        Ok(Self {
            deployments,
            join,
            owners: Owners::default(),
            short: HashMap::new(),
            ready_at: None,
            running: RunningPods::default(),
            status: ViewState::Connecting { cause: None },
            joined: PodsJoin::Read,
            pods_read: false,
            rejected: false,
            settled: false,
            folded: Folded::default(),
            lines,
            changes,
            arrived: false,
        })
    }

    /// Takes in what changed upstream, and says whether what the attention says changed.
    fn drain(&mut self) -> bool {
        let deployments = self.deployments.drain_shown(false);
        let read = self.join.read();
        let mut fold = self.take_deployments(&deployments.delta);
        let replica_sets = read.replica_sets.as_ref().is_some_and(moved);
        if let Some(delta) = &read.replica_sets {
            self.owners.replica_sets(delta);
        }
        if let Some(delta) = &read.pods {
            self.owners.pods(delta);
            fold |= self.running.take(delta, &self.owners);
        }
        fold |= self.owners.take_moved();
        let pods_read =
            read.settled && matches!(read.state, PodsJoin::Read | PodsJoin::RefusedIn { .. });
        fold |= pods_read != self.pods_read;
        let status = match read.state {
            // `joined` says the refusal, which the home and quick access would show twice.
            PodsJoin::Refused { .. } => deployments.status.clone(),
            _ => combine([deployments.status.clone(), read.status].into_iter()),
        };
        let changed = fold || status != self.status || read.state != self.joined;
        if let Some(changes) = &mut self.changes
            && status != self.status
            && answers(&status)
        {
            changes.answered();
        }
        let rejected = deployments.rejected || read.rejected;
        let turned = std::mem::replace(&mut self.rejected, rejected) != rejected;
        self.status = status;
        self.joined = read.state;
        self.pods_read = pods_read;
        self.settled = deployments.settled() && read.settled;
        let mut started = false;
        if fold {
            let folded = fold_causes(
                &self.owners,
                pods_read,
                &self.short,
                &mut self.running,
                || {
                    self.join
                        .pods()
                        .map(Subscription::items)
                        .unwrap_or_default()
                },
            );
            started = folded.started != self.folded.started;
            self.folded = folded;
        }
        if let Some(lines) = &mut self.lines
            && (fold || turned)
        {
            let chosen: Vec<_> = if rejected {
                Vec::new()
            } else {
                self.folded.chosen.iter().flatten().cloned().collect()
            };
            lines.want(&chosen);
            lines.fill(&mut self.folded);
        }
        if let Some(changes) = &mut self.changes
            && (changes.take_fresh() || started || replica_sets)
        {
            changes.fold(&self.owners, &self.folded.started);
        }
        changed | std::mem::take(&mut self.arrived)
    }

    /// Completes once a line under a cause has been read and put there, or the writes of the last
    /// hour have been read; pending while none is on its way.
    async fn arrive(&mut self) {
        let line = async {
            match &mut self.lines {
                Some(lines) => lines.arrive().await,
                None => std::future::pending().await,
            }
        };
        let writes = async {
            match &mut self.changes {
                Some(changes) => changes.arrive().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = line => {
                if let Some(lines) = &self.lines {
                    lines.fill(&mut self.folded);
                }
            }
            () = writes => {}
        }
        self.arrived = true;
    }

    fn take_deployments(&mut self, delta: &Delta<Row>) -> bool {
        match delta {
            Delta::Reset { rows, columns } => {
                if let Some(columns) = columns {
                    self.ready_at = columns.iter().position(|column| &*column.name == READY);
                }
                self.short.clear();
                for row in rows {
                    self.consider(row);
                }
                true
            }
            Delta::Changed { upserted, removed } => {
                let mut changed = false;
                for key in removed {
                    if let RowKey::Uid(uid) = key {
                        changed |= self.short.remove(uid).is_some();
                    }
                }
                for row in upserted {
                    changed |= self.consider(row);
                }
                changed
            }
        }
    }

    fn consider(&mut self, row: &Arc<Row>) -> bool {
        let Some(uid) = &row.meta.uid else {
            return false;
        };
        match Short::of(row, self.ready_at) {
            Some(short) => {
                let same = self.short.get(uid).is_some_and(|held| held.same(&short));
                self.short.insert(uid.clone(), short);
                !same
            }
            None => self.short.remove(uid).is_some(),
        }
    }

    fn attention(&self) -> Attention {
        Attention {
            status: self.status.clone(),
            joined: self.joined.clone(),
            total: self.folded.total,
            causes: self.folded.causes.clone(),
            replaced: self.folded.replaced,
            changes: self
                .changes
                .as_ref()
                .map_or(Changes::Reading, |changes| changes.shown().clone()),
        }
    }
}

/// Whether the cluster gives what the attention reads, with the rows or RBAC's no.
fn answers(status: &ViewState) -> bool {
    matches!(status, ViewState::Ready | ViewState::Forbidden { .. })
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
    let mut reading = Reading::open(hub, context, namespaces, None).await?;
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

    async fn wake(&mut self) {
        self.reading.arrive().await;
    }

    fn acked(&mut self) {
        if let Some(changes) = &mut self.reading.changes {
            changes.acked();
        }
    }

    /// One goes out unchanged too once the writes of the last hour are due to be read again, since
    /// its acknowledgement says that the page shows.
    async fn batch(&mut self, seq: u32) -> Option<AttentionBatch> {
        let due = self.reading.changes.as_ref().is_some_and(Recent::due);
        if !self.reading.drain() && self.sent.is_some() && !due {
            return None;
        }
        let attention = self.reading.attention();
        if self.sent.as_ref() == Some(&attention) && !due {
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
                replaced: 0,
                changes: Changes::Reading,
            },
        }
    }
}

#[cfg(test)]
mod tests;
