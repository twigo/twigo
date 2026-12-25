//! The pods, and the ReplicaSets that say whose pods they are, that a list of a kind that owns
//! pods joins to its rows, and the home's attention and the page of such an object read, and the
//! ReplicaSets that a list of pods grouped by workload joins (ARCHITECTURE 3.4, 4.1, 3.6):
//! subscriptions of the hub like any list's, so they share upstreams with every other reader of
//! the same scope. They are opened when they are first read, in a task of their own where that
//! takes more than one poll, and only while their reader is within its share of its context's
//! watches.

use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;

use futures::FutureExt;
use futures::future::BoxFuture;
use tokio::sync::{oneshot, watch};
use tokio_util::task::AbortOnDropHandle;
use twigo_ipc::{IpcError, Part, Parts, PodsJoin, ViewState};
use twigo_kinds::{PODS, REPLICA_SETS, Reach};

use super::{Delta, Hub, Query, RowFormat, Shown, Subscription, combine};
use crate::request::Selectors;
use crate::table::Row;
use crate::upstream::backoff;

/// How a kind that owns pods reaches them, which says whether the join reads ReplicaSets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Through {
    /// Its pods are the ones it controls, and no ReplicaSet says which of them were replaced: a
    /// StatefulSet's, a DaemonSet's and a Job's.
    Directly,
    /// Its pods are the ones it controls, and it is a ReplicaSet, whose row says which of them it
    /// replaced: the join reads the ReplicaSets of its rows' own query.
    Itself,
    /// Its pods are those of the ReplicaSets it controls: a Deployment's.
    ReplicaSets,
    /// Its rows are the pods themselves, and the join reads only the ReplicaSets that say whose
    /// they are.
    Owners,
}

impl Through {
    /// How the resource `plural` of `group` reaches its pods, for the kinds whose pods are joined;
    /// none for the others, a CronJob's pods being its Jobs' and a pod's its own.
    pub fn of(group: &str, plural: &str) -> Option<Self> {
        let kind = twigo_kinds::by_plural(group, plural)?;
        match kind.reach()? {
            Reach::Owns if *kind == REPLICA_SETS => Some(Self::Itself),
            Reach::Owns => Some(Self::Directly),
            Reach::Through(made) if *made == REPLICA_SETS => Some(Self::ReplicaSets),
            Reach::Pod | Reach::Through(_) => None,
        }
    }
}

struct Held {
    pods: Option<Subscription<Row>>,
    replica_sets: Option<Subscription<Row>>,
}

enum Opened {
    Held(Held),
    PastShare,
    Refused(IpcError),
}

/// The seam of a join's opening, as `TWIGO_PANIC` names it.
const ITEM: &str = "pods join";

enum Opening {
    /// What opens the pods and the ReplicaSets, until the list first reads them.
    Asked(BoxFuture<'static, Opened>),
    /// Under way in a task of its own, which dropping the join aborts.
    Running {
        opened: oneshot::Receiver<Opened>,
        task: AbortOnDropHandle<()>,
    },
}

pub struct Read {
    /// What changed in the pods' Table rows, but those of the namespaces whose ReplicaSets the
    /// cluster refused, and in the ReplicaSets' Table rows since the last read; none before
    /// they are opened or where the list needs no ReplicaSets.
    pub pods: Option<Delta<Row>>,
    pub replica_sets: Option<Delta<Row>>,
    pub state: PodsJoin,
    /// The least ready of the pods and the ReplicaSets it reads, `connecting` while it opens them
    /// and is not refused.
    pub status: ViewState,
    /// What it reads has listed or been refused, so nothing more is on its way; true where it
    /// reads none.
    pub settled: bool,
}

pub struct Join {
    hub: Hub,
    pods: Option<Query>,
    replica_sets: Option<Query>,
    through: Through,
    state: PodsJoin,
    opening: Option<Opening>,
    /// Why the opening has yet to come to anything, where the pods' own subscription would call
    /// that a refusal.
    refused: watch::Receiver<Option<IpcError>>,
    held: Option<Held>,
    /// The namespaces whose ReplicaSets the cluster refused, whose pods it leaves out, as it
    /// cannot say whose they are.
    unowned: Vec<String>,
}

impl Join {
    /// Opens what the list reads if it can, and says what changed in it, and whether the list
    /// reads pods at all.
    pub fn read(&mut self) -> Read {
        if let Some(opened) = self.opened() {
            match opened {
                Opened::Held(held) => self.held = Some(held),
                Opened::PastShare => self.state = PodsJoin::PastShare,
                Opened::Refused(error) => self.state = PodsJoin::Refused { error },
            }
        } else if self.opening.is_some() {
            let refused = self.refused.borrow().clone();
            self.state = refused.map_or(PodsJoin::Read, |error| PodsJoin::Refused { error });
        }
        let Some(held) = &self.held else {
            let opening = self.state == PodsJoin::Read;
            return Read {
                pods: None,
                replica_sets: None,
                state: self.state.clone(),
                status: if opening {
                    ViewState::Connecting { cause: None }
                } else {
                    ViewState::Ready
                },
                settled: !opening,
            };
        };
        let replica_sets = held
            .replica_sets
            .as_ref()
            .map(|replica_sets| replica_sets.drain_shown(false));
        let mut unowned: Vec<String> = replica_sets
            .iter()
            .flat_map(|shown| refused(&shown.parts))
            .map(|(namespace, _)| namespace.to_owned())
            .collect();
        unowned.sort();
        let reset = unowned != self.unowned;
        self.unowned = unowned;
        let mut pods = held.pods.as_ref().map(|pods| pods.drain_shown(reset));
        if let Some(pods) = &mut pods
            && !self.unowned.is_empty()
        {
            let delta = std::mem::replace(
                &mut pods.delta,
                Delta::Changed {
                    upserted: Vec::new(),
                    removed: Vec::new(),
                },
            );
            pods.delta = without(delta, &self.unowned);
        }
        let read = || [pods.as_ref(), replica_sets.as_ref()].into_iter().flatten();
        self.state = match read().find_map(|shown| shown.status.refusal()) {
            Some(error) => PodsJoin::Refused { error },
            None => refused_in(read().map(|shown| &shown.parts)),
        };
        let status = combine(read().map(|shown| shown.status.clone()));
        let settled = read().all(Shown::settled);
        Read {
            pods: pods.map(|shown| shown.delta),
            replica_sets: replica_sets.map(|shown| shown.delta),
            state: self.state.clone(),
            status,
            settled,
        }
    }

    pub fn pods(&self) -> Option<&Subscription<Row>> {
        self.held.as_ref()?.pods.as_ref()
    }

    /// Ends what it reads, if it reads anything; the next read opens it anew.
    pub fn rest(&mut self) {
        if matches!(self.opening, Some(Opening::Asked(_))) {
            return;
        }
        let (refuse, refused) = watch::channel(None);
        let hub = self.hub.clone();
        let (pods, replica_sets, through) =
            (self.pods.clone(), self.replica_sets.clone(), self.through);
        self.state = PodsJoin::Read;
        self.opening = Some(Opening::Asked(
            async move { hub.open(pods, replica_sets, through, &refuse).await }.boxed(),
        ));
        self.refused = refused;
        self.held = None;
        self.unowned = Vec::new();
    }

    /// What opening the pods and the ReplicaSets came to, once it has. The first call starts it,
    /// and leaves it to a task of its own unless its first poll ends it, so that its reviews go
    /// at their own pace and not at the reader's; a panic of it refuses them with
    /// `internal.panic`.
    fn opened(&mut self) -> Option<Opened> {
        match self.opening.take()? {
            Opening::Asked(open) => {
                let mut open = async {
                    twigo_panic::contain(ITEM, open)
                        .await
                        .unwrap_or_else(|_| Opened::Refused(IpcError::panicked("reading the pods")))
                }
                .boxed();
                if let Some(opened) = (&mut open).now_or_never() {
                    return Some(opened);
                }
                let (sender, opened) = oneshot::channel();
                #[expect(
                    clippy::disallowed_methods,
                    reason = "an item: the opening runs under contain, and a panic refuses the pods with `internal.panic`, which the list says; dropping the join aborts the task"
                )]
                let task = tokio::spawn(async move {
                    let _ = sender.send(open.await);
                });
                self.opening = Some(Opening::Running {
                    opened,
                    task: AbortOnDropHandle::new(task),
                });
                None
            }
            Opening::Running { mut opened, task } => match opened.try_recv() {
                Ok(opened) => Some(opened),
                Err(oneshot::error::TryRecvError::Empty) => {
                    self.opening = Some(Opening::Running { opened, task });
                    None
                }
                Err(oneshot::error::TryRecvError::Closed) => {
                    unreachable!("the task sends what the opening came to, a panic included")
                }
            },
        }
    }
}

/// The namespaces of the parts the cluster refused, each with what it answered.
fn refused(parts: &Parts) -> impl Iterator<Item = (&str, IpcError)> {
    parts.unready.iter().filter_map(|part| match &part.part {
        Part::Namespace { name } => Some((name.as_str(), part.state.refusal()?)),
        Part::Cluster => None,
    })
}

/// Read where no part of `parts` was refused, else the namespaces of those that were and the
/// first refusal.
fn refused_in<'a>(parts: impl Iterator<Item = &'a Parts>) -> PodsJoin {
    let mut namespaces = Vec::new();
    let mut first = None;
    for (namespace, error) in parts.flat_map(refused) {
        first.get_or_insert(error);
        namespaces.push(namespace.to_owned());
    }
    namespaces.sort();
    namespaces.dedup();
    first.map_or(PodsJoin::Read, |error| PodsJoin::RefusedIn {
        namespaces,
        error,
    })
}

fn without(delta: Delta<Row>, namespaces: &[String]) -> Delta<Row> {
    let kept = |row: &Arc<Row>| {
        row.meta
            .namespace
            .as_deref()
            .is_none_or(|namespace| !namespaces.iter().any(|name| name == namespace))
    };
    match delta {
        Delta::Reset { rows, columns } => Delta::Reset {
            rows: rows.into_iter().filter(kept).collect(),
            columns,
        },
        Delta::Changed { upserted, removed } => Delta::Changed {
            upserted: upserted.into_iter().filter(kept).collect(),
            removed,
        },
    }
}

impl Hub {
    /// The join of `rows`, of a resource that reaches its pods `through`, in the namespaces `rows`
    /// names. It subscribes to nothing until it is first read.
    pub fn join(&self, rows: &Query, through: Through) -> Join {
        let query = |resource: &twigo_kinds::Kind| Query {
            context: rows.context.clone(),
            resource: resource.resource(),
            format: RowFormat::Table,
            namespaces: rows.namespaces.clone(),
            selectors: Selectors::default(),
        };
        let pods = (through != Through::Owners).then(|| query(&PODS));
        let replica_sets = match through {
            Through::Directly => None,
            Through::Itself => Some(rows.clone()),
            Through::ReplicaSets | Through::Owners => Some(query(&REPLICA_SETS)),
        };
        let mut join = Join {
            hub: self.clone(),
            pods,
            replica_sets,
            through,
            state: PodsJoin::Read,
            opening: None,
            refused: watch::channel(None).1,
            held: None,
            unowned: Vec::new(),
        };
        join.rest();
        join
    }

    /// Subscribes to `pods`, and to `replica_sets`, unless either would take an upstream for more
    /// namespaces than the share of the context's watches that a list may take: those it names,
    /// or for all namespaces those it resolves to. The ReplicaSets of a ReplicaSet's rows are
    /// those rows' own, whose upstreams the rows already hold, so only its pods count. It asks
    /// until it knows, and `refuse` tells what it was refused meanwhile.
    async fn open(
        &self,
        pods: Option<Query>,
        replica_sets: Option<Query>,
        through: Through,
        refuse: &watch::Sender<Option<IpcError>>,
    ) -> Opened {
        let scope = pods
            .as_ref()
            .or(replica_sets.as_ref())
            .expect("a join reads the pods or the ReplicaSets");
        let mut namespaces = scope.namespaces.clone();
        namespaces.sort();
        namespaces.dedup();
        if namespaces.len() != 1 {
            let mut backoff = backoff();
            let share = loop {
                match self.share(&scope.context).await {
                    Ok(share) => break share,
                    Err(cause) => refuse.send_replace(Some(cause.into_error())),
                };
                tokio::time::sleep(
                    backoff
                        .next()
                        .expect("the backoff has no maximum of attempts"),
                )
                .await;
            };
            let past = if !namespaces.is_empty() {
                namespaces.len() > share
            } else if let Some(pods) = &pods {
                let counted = replica_sets
                    .as_ref()
                    .filter(|_| through == Through::ReplicaSets);
                self.all_past(pods, counted, share, refuse).await
            } else {
                self.resolved_past(scope, share, refuse).await
            };
            if past {
                return Opened::PastShare;
            }
        }
        let pods = match self.subscribed(pods).await {
            Ok(pods) => pods,
            Err(error) => return Opened::Refused(error),
        };
        match self.subscribed(replica_sets).await {
            Ok(replica_sets) => Opened::Held(Held { pods, replica_sets }),
            Err(error) => Opened::Refused(error),
        }
    }

    async fn subscribed(
        &self,
        query: Option<Query>,
    ) -> Result<Option<Subscription<Row>>, IpcError> {
        match query {
            Some(query) => self.rows(query).await.map(Some),
            None => Ok(None),
        }
    }

    /// Whether a subscription to all namespaces of `pods`, or then of `replica_sets`, would take
    /// an upstream for more namespaces than `share`. The ReplicaSets are resolved only once the
    /// pods are within it, since a list past it reads neither; but where what the pods resolve to
    /// is not kept and the cluster has no more namespaces than `share`, neither can be past it,
    /// and their subscriptions resolve both at once.
    async fn all_past(
        &self,
        pods: &Query,
        replica_sets: Option<&Query>,
        share: usize,
        refuse: &watch::Sender<Option<IpcError>>,
    ) -> bool {
        let mut resolving = pin!(self.resolved_past(pods, share, refuse));
        let Some(replica_sets) = replica_sets else {
            return resolving.await;
        };
        let pods_past = match futures::poll!(resolving.as_mut()) {
            Poll::Ready(past) => past,
            Poll::Pending => {
                if self
                    .namespaces(&pods.context)
                    .await
                    .is_ok_and(|names| names.len() <= share)
                {
                    return false;
                }
                resolving.await
            }
        };
        pods_past || self.resolved_past(replica_sets, share, refuse).await
    }

    /// Whether a subscription to all namespaces of `query` would take an upstream for more
    /// namespaces than `share`: one for each a review allows, where the person may not list the
    /// resource cluster-wide.
    async fn resolved_past(
        &self,
        query: &Query,
        share: usize,
        refuse: &watch::Sender<Option<IpcError>>,
    ) -> bool {
        let waits = |waiting: ViewState| {
            refuse.send_replace(waiting.refusal());
        };
        self.resolved(query, waits).await.allowed.len() > share
    }
}
