//! The pods a target controls (ARCHITECTURE 4.6): a pod itself, or the pods
//! a workload controls by their controller reference, a Deployment's through
//! its ReplicaSets and a CronJob's through its Jobs, read through the hub as
//! whole objects. Logs follow them for their containers' states, and
//! port-forwards for the pods that can be reached. A read that holds no hub
//! (`logs::once`) lists the objects itself and derives the same pods.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use futures::FutureExt;
use futures::future::{BoxFuture, select_all};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
use kube::core::{Expression, Selector};
use serde::Deserialize;
use serde::de::IgnoredAny;
use twigo_cache::hub::{self, Delta, Hub, Query, RowFormat, Subscription};
use twigo_cache::meta::Meta;
use twigo_cache::object::Object;
use twigo_cache::request::Selectors;
use twigo_cache::store::Item;
use twigo_cache::table::{Column, Row};
use twigo_ipc::{ErrorCode, IpcError, ViewState};
use twigo_kinds::{PODS, Reach, Resource};
use twigo_kube::client::Cluster;

#[derive(Debug, Clone)]
pub(crate) struct Target {
    pub reach: Reach,
    pub resource: Resource,
    pub namespace: String,
    pub name: String,
}

impl Target {
    pub(crate) fn new(reach: Reach, resource: Resource, namespace: String, name: String) -> Self {
        Self {
            reach,
            resource,
            namespace,
            name,
        }
    }

    /// What it says once nothing by its name is there.
    pub(crate) fn gone(&self) -> IpcError {
        IpcError::new(
            ErrorCode::TargetGone,
            format!("{} {} is gone", self.resource.name(), self.name),
        )
    }
}

/// The label a Job's pods carry to name it, which its generated selector
/// picks them by.
const JOB_UID: &str = "batch.kubernetes.io/controller-uid";

/// The target's subscriptions in the hub.
pub(crate) struct Subscriptions {
    hub: Hub,
    context: String,
    target: Target,
    /// The target itself.
    object: Subscription<Object>,
    /// The ReplicaSets or Jobs of the namespace, for a target that controls
    /// its pods through them.
    controlled: Option<Subscription<Row>>,
    /// The namespace's pods the target's selector picks, for a workload.
    pods: Option<Following>,
    /// What a changed selector picks, which takes the place of `pods` once
    /// it has listed or waits for a stream slot: the old pods answer until
    /// then.
    next: Option<Following>,
    /// What [`Subscriptions::lists`] said at the last look.
    listed: [bool; 3],
}

enum Following {
    /// Nothing says yet which pods are the target's: it has not been listed.
    Waiting,
    /// Its selector picks none, as a CronJob's does while it has no Job.
    Nothing,
    Selector {
        selector: String,
        pods: Subscription<Object>,
    },
}

impl Subscriptions {
    pub(crate) async fn new(hub: &Hub, context: &str, target: Target) -> Result<Self, IpcError> {
        let namespace = Some(target.namespace.clone());
        let object = hub.object(
            context,
            target.resource.clone(),
            namespace.clone(),
            &target.name,
        )?;
        let reach = target.reach;
        let controlled = match reach {
            Reach::Through(kind) => Some(
                hub.rows(Query {
                    context: context.to_owned(),
                    resource: kind.resource(),
                    format: RowFormat::Metadata,
                    namespaces: vec![target.namespace.clone()],
                    selectors: Selectors::default(),
                })
                .await?,
            ),
            Reach::Pod | Reach::Owns => None,
        };
        let mut subscriptions = Self {
            hub: hub.clone(),
            context: context.to_owned(),
            target,
            object,
            controlled,
            pods: match reach {
                Reach::Pod => None,
                Reach::Owns | Reach::Through(..) => Some(Following::Waiting),
            },
            next: None,
            listed: [false; 3],
        };
        subscriptions.follow();
        Ok(subscriptions)
    }

    pub(crate) fn target(&self) -> &Target {
        &self.target
    }

    /// Whether anything changed since the last look: a row, or which of the
    /// lists are whole, since one that ends with no row changes nothing else.
    pub(crate) fn drain(&mut self) -> bool {
        self.promote();
        let listed = self.lists();
        let mut changed = std::mem::replace(&mut self.listed, listed) != listed;
        changed |= drained(&self.object);
        if let Some(controlled) = &self.controlled {
            changed |= drained(controlled);
        }
        if changed {
            self.follow();
        }
        if let Some(Following::Selector { pods, .. }) = &self.pods {
            changed |= drained(pods);
        }
        changed
    }

    /// Which of its subscriptions have listed: the target, what controls its
    /// pods, the pods.
    fn lists(&self) -> [bool; 3] {
        [
            self.object.listed(),
            self.controlled.as_ref().is_some_and(Subscription::listed),
            matches!(&self.pods, Some(Following::Selector { pods, .. }) if pods.listed()),
        ]
    }

    /// Waits for a change of any subscription.
    pub(crate) async fn changed(&mut self) {
        let mut waits: Vec<BoxFuture<'_, ()>> = vec![self.object.changed().boxed()];
        if let Some(controlled) = &mut self.controlled {
            waits.push(controlled.changed().boxed());
        }
        for following in [&mut self.pods, &mut self.next] {
            if let Some(Following::Selector { pods, .. }) = following {
                waits.push(pods.changed().boxed());
            }
        }
        select_all(waits).await;
        self.promote();
        self.follow();
    }

    /// Follows the pods the target's selector picks once the target has
    /// been listed, and those of another selector once it changes.
    fn follow(&mut self) {
        if self.pods.is_none() || !self.object.listed() {
            return;
        }
        let Some(selector) = self.selector() else {
            return;
        };
        let Some(selector) = selector else {
            self.pods = Some(Following::Nothing);
            self.next = None;
            return;
        };
        if self.pods.as_ref().and_then(Following::selector) == Some(&selector) {
            self.next = None;
            return;
        }
        if self.next.as_ref().and_then(Following::selector) == Some(&selector) {
            return;
        }
        let Ok(pods) = self.hub.selected(
            &self.context,
            PODS.resource(),
            Some(self.target.namespace.clone()),
            Selectors {
                field: None,
                label: (!selector.is_empty()).then(|| selector.clone()),
            },
        ) else {
            unreachable!("the target's own subscription checked its namespace");
        };
        let following = Following::Selector { selector, pods };
        if matches!(self.pods, Some(Following::Waiting)) {
            self.pods = Some(following);
        } else {
            self.next = Some(following);
            self.promote();
        }
    }

    /// Lets the pods of a new selector take the place of the old ones once
    /// they have listed, or at once while their watch waits for one of the
    /// context's watches, which the old ones' watch may be what holds.
    fn promote(&mut self) {
        if matches!(
            &self.next,
            Some(Following::Selector { pods, .. }) if pods.listed() || pods.state() == ViewState::Queued
        ) {
            self.pods = self.next.take();
        }
    }

    /// The target's [`selector_of`], none picking no pod while it has no
    /// object; not yet known while the Jobs it needs have not been listed.
    fn selector(&self) -> Option<Option<String>> {
        let Some(object) = self.object.items().into_iter().next() else {
            return Some(None);
        };
        selector_of(&object, || {
            self.controlled
                .as_ref()
                .filter(|jobs| jobs.listed())
                .map(Subscription::items)
        })
    }

    /// The target's own state first, then the others'.
    pub(crate) fn states(&self) -> Vec<ViewState> {
        let mut states = vec![self.object.state()];
        states.extend(self.controlled.as_ref().map(Subscription::state));
        match &self.pods {
            Some(Following::Selector { pods, .. }) => states.push(pods.state()),
            Some(Following::Waiting) if self.object.listed() => {
                states.push(ViewState::Connecting { cause: None });
            }
            _ => {}
        }
        states
    }

    /// The least ready of its subscriptions' states, or an error once the
    /// target is gone.
    pub(crate) fn state(&self) -> ViewState {
        let state = hub::combine(self.states().into_iter());
        if state == ViewState::Ready && self.target_missing() {
            return ViewState::Error {
                error: self.target.gone(),
            };
        }
        state
    }

    /// The cluster its context reaches, as the target's own subscription has
    /// it.
    pub(crate) fn cluster(&self) -> Option<Cluster> {
        self.object.cluster()
    }

    /// Whether the target's own subscription has listed.
    pub(crate) fn target_listed(&self) -> bool {
        self.object.listed()
    }

    /// Whether the target's own subscription has listed it and found
    /// nothing, whatever the others say.
    pub(crate) fn target_missing(&self) -> bool {
        self.object.listed() && self.object.items().is_empty()
    }

    /// The target's pods, once its subscriptions have listed them.
    pub(crate) fn pods(&self) -> Option<Vec<Arc<Object>>> {
        if !self.object.listed() {
            return None;
        }
        let object = self.object.items().into_iter().next();
        if self.target.reach == Reach::Pod {
            return Some(object.into_iter().collect());
        }
        let controlled = self.controlled.as_ref();
        if controlled.is_some_and(|controlled| !controlled.listed()) {
            return None;
        }
        let pods = match self.pods.as_ref().expect("a workload follows its pods") {
            Following::Waiting => return None,
            Following::Nothing => return Some(Vec::new()),
            Following::Selector { pods, .. } if !pods.listed() => return None,
            Following::Selector { pods, .. } => pods,
        };
        let Some(object) = object else {
            return Some(Vec::new());
        };
        let controlled = controlled.map(Subscription::items);
        Some(controlled_pods(
            &object,
            controlled.as_deref(),
            pods.items(),
        ))
    }

    /// The columns the server prints for pods, Status among them.
    pub(crate) fn columns(&self) -> Option<Arc<[Column]>> {
        match &self.pods {
            Some(Following::Selector { pods, .. }) => pods.columns(),
            _ => self.object.columns(),
        }
    }
}

impl Following {
    fn selector(&self) -> Option<&String> {
        match self {
            Following::Selector { selector, .. } => Some(selector),
            Following::Waiting | Following::Nothing => None,
        }
    }
}

#[derive(Deserialize)]
struct Selecting {
    #[serde(default)]
    spec: Spec,
}

#[derive(Default, Deserialize)]
struct Spec {
    selector: Option<LabelSelector>,
    #[serde(rename = "jobTemplate")]
    job_template: Option<IgnoredAny>,
}

#[cfg(test)]
impl Subscriptions {
    /// What the hub holds of the namespace's pods for the target, before
    /// the owners filter.
    pub(crate) fn held(&self) -> Vec<Arc<Object>> {
        match &self.pods {
            Some(Following::Selector { pods, .. }) => pods.items(),
            _ => Vec::new(),
        }
    }
}

/// The label selector that picks the pods of `object`, which its
/// controller adopts only if they match: its own, or the one a CronJob's
/// Jobs have, which `jobs` gives, the namespace's Jobs; empty when it
/// picks every pod, as a Job's `manualSelector` may, and none when it
/// picks no pod. Not yet known while `jobs` has none.
pub(crate) fn selector_of(
    object: &Object,
    jobs: impl FnOnce() -> Option<Vec<Arc<Row>>>,
) -> Option<Option<String>> {
    let Ok(Selecting { spec }) = serde_json::from_str(object.json.get()) else {
        return Some(None);
    };
    let picked = match spec {
        Spec {
            selector: Some(selector),
            ..
        } => Selector::try_from(selector).ok(),
        Spec {
            job_template: Some(_),
            ..
        } => {
            let jobs = jobs()?;
            let uid = object.meta.uid.as_deref()?;
            let uids: BTreeSet<String> = jobs
                .iter()
                .filter(|row| controlled_by(row.meta(), |owner| owner == uid))
                .filter_map(|row| row.meta.uid.as_deref().map(str::to_owned))
                .collect();
            (!uids.is_empty()).then(|| Selector::from(Expression::In(JOB_UID.to_owned(), uids)))
        }
        Spec { .. } => None,
    };
    Some(picked.map(|selector| selector.to_string()))
}

/// The pods among those its selector picked that `object` controls: its
/// own, or the ones of the ReplicaSets or Jobs among `controlled` that it
/// controls.
pub(crate) fn controlled_pods<T: Item>(
    object: &Object,
    controlled: Option<&[Arc<Row>]>,
    pods: Vec<Arc<T>>,
) -> Vec<Arc<T>> {
    let Some(uid) = object.meta.uid.as_deref() else {
        return Vec::new();
    };
    let owners: HashSet<&str> = match controlled {
        Some(controlled) => controlled
            .iter()
            .filter(|row| controlled_by(row.meta(), |owner| owner == uid))
            .filter_map(|row| row.meta.uid.as_deref())
            .collect(),
        None => HashSet::from([uid]),
    };
    pods.into_iter()
        .filter(|pod| controlled_by(pod.meta(), |owner| owners.contains(owner)))
        .collect()
}

/// Whether a controller owner reference names an owner `owners` takes.
fn controlled_by(meta: &Meta, owners: impl Fn(&str) -> bool) -> bool {
    meta.owners
        .iter()
        .any(|owner| owner.controller && owners(&owner.uid))
}

fn drained<T: Item>(subscription: &Subscription<T>) -> bool {
    match subscription.drain() {
        Delta::Reset { .. } => true,
        Delta::Changed { upserted, removed } => !upserted.is_empty() || !removed.is_empty(),
    }
}
