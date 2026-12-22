//! The pods, and the ReplicaSets that say whose pods they are, that a list of a kind that owns
//! pods joins to its rows, and the home's attention and the page of such an object read
//! (ARCHITECTURE 3.4, 4.1, 3.6):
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
    pods: Subscription<Row>,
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
        let mut pods = held.pods.drain_shown(reset);
        if !self.unowned.is_empty() {
            pods.delta = without(pods.delta, &self.unowned);
        }
        let refusal = pods.status.refusal().or_else(|| {
            replica_sets
                .as_ref()
                .and_then(|replica_sets| replica_sets.status.refusal())
        });
        self.state = match refusal {
            Some(error) => PodsJoin::Refused { error },
            None => refused_in(
                [
                    Some(&pods.parts),
                    replica_sets.as_ref().map(|shown| &shown.parts),
                ]
                .into_iter()
                .flatten(),
            ),
        };
        let status = combine(
            [
                Some(&pods.status),
                replica_sets.as_ref().map(|shown| &shown.status),
            ]
            .into_iter()
            .flatten()
            .cloned(),
        );
        let settled = pods.settled() && replica_sets.as_ref().is_none_or(Shown::settled);
        Read {
            pods: Some(pods.delta),
            replica_sets: replica_sets.map(|shown| shown.delta),
            state: self.state.clone(),
            status,
            settled,
        }
    }

    pub fn pods(&self) -> Option<&Subscription<Row>> {
        self.held.as_ref().map(|held| &held.pods)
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
        let hub = self.clone();
        let query = |resource: &twigo_kinds::Kind| Query {
            context: rows.context.clone(),
            resource: resource.resource(),
            format: RowFormat::Table,
            namespaces: rows.namespaces.clone(),
            selectors: Selectors::default(),
        };
        let pods = query(&PODS);
        let replica_sets = match through {
            Through::Directly => None,
            Through::Itself => Some(rows.clone()),
            Through::ReplicaSets => Some(query(&REPLICA_SETS)),
        };
        let (refuse, refused) = watch::channel(None);
        Join {
            state: PodsJoin::Read,
            opening: Some(Opening::Asked(
                async move { hub.open(pods, replica_sets, through, &refuse).await }.boxed(),
            )),
            refused,
            held: None,
            unowned: Vec::new(),
        }
    }

    /// Subscribes to `pods`, and to `replica_sets`, unless either would take an upstream for more
    /// namespaces than the share of the context's watches that a list may take: those it names,
    /// or for all namespaces those it resolves to. The ReplicaSets of a ReplicaSet's rows are
    /// those rows' own, whose upstreams the rows already hold, so only its pods count. It asks
    /// until it knows, and `refuse` tells what it was refused meanwhile.
    async fn open(
        &self,
        pods: Query,
        replica_sets: Option<Query>,
        through: Through,
        refuse: &watch::Sender<Option<IpcError>>,
    ) -> Opened {
        let mut namespaces = pods.namespaces.clone();
        namespaces.sort();
        namespaces.dedup();
        if namespaces.len() != 1 {
            let mut backoff = backoff();
            let share = loop {
                match self.share(&pods.context).await {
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
            let past = if namespaces.is_empty() {
                let counted = replica_sets
                    .as_ref()
                    .filter(|_| through == Through::ReplicaSets);
                self.all_past(&pods, counted, share, refuse).await
            } else {
                namespaces.len() > share
            };
            if past {
                return Opened::PastShare;
            }
        }
        let pods = match self.rows(pods).await {
            Ok(pods) => pods,
            Err(error) => return Opened::Refused(error),
        };
        let replica_sets = match replica_sets {
            Some(query) => match self.rows(query).await {
                Ok(replica_sets) => Some(replica_sets),
                Err(error) => return Opened::Refused(error),
            },
            None => None,
        };
        Opened::Held(Held { pods, replica_sets })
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
