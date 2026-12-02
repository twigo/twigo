//! The pods a forward can reach, read through the hub (ARCHITECTURE 4.6): a
//! pod by name, the pods behind a Service by its EndpointSlices, or the
//! Ready pods a workload controls. The subscriptions exist only while the
//! forward needs them.

use std::collections::BTreeMap;
use std::sync::Arc;

use futures::FutureExt;
use futures::future::{BoxFuture, select_all};
use serde::{Deserialize, Deserializer};
use twigo_cache::hub::{Hub, Subscription};
use twigo_cache::object::Object;
use twigo_cache::request::Selectors;
use twigo_ipc::{ErrorCode, IpcError, ViewState};
use twigo_kinds::{ENDPOINT_SLICES, PODS, SERVICES};

use super::cause::Cause;
use super::pick::Known;
use super::{Config, Kind};
use crate::pods::Subscriptions;

const SERVICE_NAME: &str = "kubernetes.io/service-name";

pub(super) fn unanswered_yet() -> IpcError {
    IpcError::new(
        ErrorCode::ForwardClusterUnanswered,
        "the cluster has not answered yet",
    )
}

/// A pod a connection can go to, and the port it reaches there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Candidate {
    /// What tells it from the others: its name for the pod a forward was
    /// made for, since a pod of that name made again is the same target, and
    /// its uid for the pods behind a Service or a workload.
    pub key: Box<str>,
    pub name: Box<str>,
    pub port: u16,
}

pub(super) enum Watching {
    Pod(Subscription<Object>),
    Service {
        service: Subscription<Object>,
        slices: Subscription<Object>,
    },
    Workload(Box<Subscriptions>),
}

impl Watching {
    pub(super) async fn new(hub: &Hub, config: &Config) -> Result<Self, IpcError> {
        let Config {
            context, target, ..
        } = config;
        let namespace = Some(target.namespace.clone());
        Ok(match target.kind {
            Kind::Pod => {
                Watching::Pod(hub.object(context, PODS.resource(), namespace, &target.name)?)
            }
            Kind::Service => Watching::Service {
                service: hub.object(
                    context,
                    SERVICES.resource(),
                    namespace.clone(),
                    &target.name,
                )?,
                slices: hub.selected(
                    context,
                    ENDPOINT_SLICES.resource(),
                    namespace,
                    Selectors {
                        field: None,
                        label: Some(format!("{SERVICE_NAME}={}", target.name)),
                    },
                )?,
            },
            Kind::Workload(reach) => Watching::Workload(Box::new(
                Subscriptions::new(
                    hub,
                    context,
                    crate::pods::Target::new(
                        reach,
                        target.resource.clone(),
                        target.namespace.clone(),
                        target.name.clone(),
                    ),
                )
                .await?,
            )),
        })
    }

    pub(super) async fn changed(&mut self) {
        let waits: Vec<BoxFuture<'_, ()>> = match self {
            Watching::Pod(pod) => vec![pod.changed().boxed()],
            Watching::Service { service, slices } => {
                vec![service.changed().boxed(), slices.changed().boxed()]
            }
            Watching::Workload(workload) => vec![workload.changed().boxed()],
        };
        select_all(waits).await;
    }

    /// What the subscriptions say. The target is gone once its own
    /// subscription has listed it missing, whatever the others say, and
    /// their refusals count only once it has found it.
    pub(super) fn look(&self, config: &Config) -> Known {
        let label = &config.target.label;
        let name = &config.target.name;
        match self {
            Watching::Pod(pod) => {
                let Ok(object) = listed(pod) else {
                    return Known::Fault(Cause::gone(label, name));
                };
                let states = [pod.state()];
                if let Some(seen) = refusal(&states) {
                    return seen;
                }
                let Some(object) = object else {
                    return Known::Unknown(unanswered(&states));
                };
                let Ok(doc) = serde_json::from_str::<PodDoc>(object.json.get()) else {
                    return Known::Listed {
                        candidates: Vec::new(),
                        why: format!("{label} {name} could not be read"),
                    };
                };
                if doc.status.finished() {
                    return Known::Listed {
                        candidates: Vec::new(),
                        why: format!("{label} {name} has finished"),
                    };
                }
                if !doc.status.running() {
                    return Known::Listed {
                        candidates: Vec::new(),
                        why: format!("{label} {name} is not running yet"),
                    };
                }
                Known::Listed {
                    candidates: vec![Candidate {
                        key: name.as_str().into(),
                        name: name.as_str().into(),
                        port: config.port,
                    }],
                    why: String::new(),
                }
            }
            Watching::Service { service, slices } => {
                let Ok(object) = listed(service) else {
                    return Known::Fault(Cause::gone(label, name));
                };
                let states = [service.state(), slices.state()];
                if let Some(seen) = refusal(counted(&states, object.is_some())) {
                    return seen;
                }
                let Some(object) = object.filter(|_| slices.listed()) else {
                    return Known::Unknown(unanswered(&states));
                };
                let (candidates, why) =
                    behind(&object, &slices.items(), name, config.port_name.as_deref());
                Known::Listed { candidates, why }
            }
            Watching::Workload(workload) => {
                if workload.target_missing() {
                    return Known::Fault(Cause::gone(label, name));
                }
                let states = workload.states();
                if let Some(seen) = refusal(counted(&states, workload.target_listed())) {
                    return seen;
                }
                let Some(pods) = workload.pods() else {
                    return Known::Unknown(unanswered(&states));
                };
                let candidates = ready(&pods, config.port, config.port_name.as_deref());
                let why = if candidates.is_empty() {
                    format!("no pod of {label} {name} is ready")
                } else {
                    String::new()
                };
                Known::Listed { candidates, why }
            }
        }
    }
}

/// The target as its own subscription has it, once that has listed; `Err`
/// once it has listed it missing.
fn listed(target: &Subscription<Object>) -> Result<Option<Arc<Object>>, ()> {
    let listed = target.listed();
    match target.items().into_iter().next() {
        None if listed => Err(()),
        object => Ok(object.filter(|_| listed)),
    }
}

/// The target's own state, which comes first, and the others' too once its
/// own subscription has found it.
fn counted(states: &[ViewState], found: bool) -> &[ViewState] {
    if found { states } else { &states[..1] }
}

/// What the hub's states say of the cluster's refusals: a rejected
/// credential is final, though the hub may try it again; any other refusal
/// may pass, a 403 too, which an API server answers for a while after it
/// restarts (ARCHITECTURE 3.2).
fn refusal(states: &[ViewState]) -> Option<Known> {
    if let Some(rejected) = states.iter().find(|state| rejects(state)) {
        return rejected
            .refusal()
            .map(|error| Known::Fault(Cause::credential(error)));
    }
    states
        .iter()
        .find_map(ViewState::refusal)
        .map(Known::Refused)
}

/// Whether a state says that no credential is to be had: the cluster
/// rejected it, or the context's plugin is not trusted yet.
fn rejects(state: &ViewState) -> bool {
    match state {
        ViewState::Unauthorized => true,
        ViewState::Error { error } => error.code == ErrorCode::CredentialsUntrusted,
        _ => false,
    }
}

/// Why nothing is listed yet, when it is known: a subscription is queued for
/// a stream slot of the context, which a watch waits for while all its
/// watches are taken and a paged list while all its requests are, and the
/// cluster does not answer when one that has listed nothing yet is
/// reconnecting.
fn unanswered(states: &[ViewState]) -> Option<IpcError> {
    if states.contains(&ViewState::Queued) {
        return Some(IpcError::new(
            ErrorCode::ForwardWaitingForSlot,
            "waiting for a stream slot of this context",
        ));
    }
    states
        .iter()
        .any(|state| matches!(state, ViewState::Stale { .. }))
        .then(|| {
            IpcError::new(
                ErrorCode::ForwardClusterUnanswered,
                "the cluster does not answer",
            )
        })
}

/// A list the API server sends as `null` when it is empty.
fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Deserialize)]
struct PodDoc {
    metadata: PodMeta,
    #[serde(default)]
    spec: PodSpec,
    #[serde(default)]
    status: PodStatus,
}

#[derive(Deserialize)]
struct PodMeta {
    #[serde(default)]
    name: String,
    #[serde(default)]
    uid: String,
    #[serde(default, rename = "deletionTimestamp")]
    deleted: Option<String>,
}

#[derive(Default, Deserialize)]
struct PodSpec {
    #[serde(default, deserialize_with = "lenient")]
    containers: Vec<ContainerDoc>,
    #[serde(default, deserialize_with = "lenient", rename = "initContainers")]
    init_containers: Vec<ContainerDoc>,
}

#[derive(Deserialize)]
struct ContainerDoc {
    #[serde(default, deserialize_with = "lenient")]
    ports: Vec<ContainerPort>,
    /// `Always` makes an init container a sidecar, which keeps running.
    #[serde(default, rename = "restartPolicy")]
    restart_policy: Option<String>,
}

#[derive(Deserialize)]
struct ContainerPort {
    #[serde(rename = "containerPort")]
    port: u16,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    protocol: Option<String>,
}

#[derive(Default, Deserialize)]
struct PodStatus {
    #[serde(default)]
    phase: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    conditions: Vec<Condition>,
}

#[derive(Deserialize)]
struct Condition {
    #[serde(rename = "type")]
    kind: String,
    status: String,
}

impl PodStatus {
    fn finished(&self) -> bool {
        matches!(self.phase.as_deref(), Some("Succeeded" | "Failed"))
    }

    /// kubectl forwards only to a running pod
    /// ([`portforward.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/cmd/portforward/portforward.go#L427-L428)).
    fn running(&self) -> bool {
        self.phase.as_deref() == Some("Running")
    }

    fn ready(&self) -> bool {
        self.conditions
            .iter()
            .any(|condition| condition.kind == "Ready" && condition.status == "True")
    }
}

fn is_tcp(protocol: Option<&str>) -> bool {
    protocol.is_none_or(|protocol| protocol == "TCP")
}

impl PodSpec {
    /// The container port called `name`, in the containers that run for the
    /// pod's life.
    fn port_named(&self, name: &str) -> Option<u16> {
        let sidecars = self
            .init_containers
            .iter()
            .filter(|container| container.restart_policy.as_deref() == Some("Always"));
        self.containers
            .iter()
            .chain(sidecars)
            .flat_map(|container| &container.ports)
            .find(|port| port.name.as_deref() == Some(name) && is_tcp(port.protocol.as_deref()))
            .map(|port| port.port)
    }
}

/// The Ready pods of a workload, by name, each with the port a forward
/// reaches in it: the container port of the same name where the workload's
/// port has a name, which a pod of another version may number differently,
/// else the number.
fn ready(pods: &[Arc<Object>], port: u16, name: Option<&str>) -> Vec<Candidate> {
    let mut candidates: Vec<Candidate> = pods
        .iter()
        .filter_map(|object| {
            let doc: PodDoc = serde_json::from_str(object.json.get()).ok()?;
            if doc.metadata.deleted.is_some() || doc.status.finished() || !doc.status.ready() {
                return None;
            }
            let port = match name {
                Some(name) => doc.spec.port_named(name)?,
                None => port,
            };
            Some(Candidate {
                key: doc.metadata.uid.as_str().into(),
                name: doc.metadata.name.as_str().into(),
                port,
            })
        })
        .collect();
    candidates.sort_by(|a, b| a.name.cmp(&b.name));
    candidates
}

#[derive(Deserialize)]
struct ServiceDoc {
    #[serde(default)]
    spec: ServiceSpec,
}

#[derive(Default, Deserialize)]
struct ServiceSpec {
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
struct SliceDoc {
    #[serde(default, deserialize_with = "lenient")]
    endpoints: Vec<Endpoint>,
    #[serde(default, deserialize_with = "lenient")]
    ports: Vec<SlicePort>,
}

#[derive(Deserialize)]
struct Endpoint {
    #[serde(default)]
    conditions: Conditions,
    #[serde(default, rename = "targetRef")]
    target: Option<TargetRef>,
}

#[derive(Default, Deserialize)]
struct Conditions {
    #[serde(default)]
    serving: Option<bool>,
    #[serde(default)]
    terminating: Option<bool>,
}

#[derive(Deserialize)]
struct TargetRef {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    uid: String,
}

#[derive(Deserialize)]
struct SlicePort {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    protocol: Option<String>,
}

/// The pods behind a Service that serve and are not going away, one per pod
/// whatever the address families it has, each with the port its slice names
/// for the Service port: slices group pods by what their named `targetPort`s
/// resolve to, so no pod spec is read
/// ([`endpointslice` utils](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/endpointslice/utils.go#L76-L102)).
/// Without one, why.
fn behind(
    service: &Object,
    slices: &[Arc<Object>],
    name: &str,
    port_name: Option<&str>,
) -> (Vec<Candidate>, String) {
    if let Ok(doc) = serde_json::from_str::<ServiceDoc>(service.json.get())
        && doc.spec.kind.as_deref() == Some("ExternalName")
    {
        return (
            Vec::new(),
            format!("Service {name} is of type ExternalName: it names a DNS record and has no pod"),
        );
    }
    let wanted = port_name.unwrap_or_default();
    let mut found: BTreeMap<Box<str>, Candidate> = BTreeMap::new();
    let (mut endpoints, mut pods, mut ready) = (0, 0, 0);
    let mut slices: Vec<&Arc<Object>> = slices
        .iter()
        .filter(|slice| {
            slice
                .meta
                .labels
                .iter()
                .any(|(key, value)| &**key == SERVICE_NAME && &**value == name)
        })
        .collect();
    slices.sort_by(|a, b| a.meta.name.cmp(&b.meta.name));
    for slice in slices {
        let Ok(doc) = serde_json::from_str::<SliceDoc>(slice.json.get()) else {
            continue;
        };
        let port = doc.ports.iter().find_map(|port| {
            (port.name.as_deref().unwrap_or_default() == wanted && is_tcp(port.protocol.as_deref()))
                .then_some(port.port)
                .flatten()
        });
        for endpoint in &doc.endpoints {
            endpoints += 1;
            let Some(target) = endpoint.target.as_ref().filter(|t| t.kind == "Pod") else {
                continue;
            };
            pods += 1;
            let serving = endpoint.conditions.serving != Some(false)
                && endpoint.conditions.terminating != Some(true);
            if !serving {
                continue;
            }
            ready += 1;
            if let Some(port) = port {
                found
                    .entry(target.uid.as_str().into())
                    .or_insert(Candidate {
                        key: target.uid.as_str().into(),
                        name: target.name.as_str().into(),
                        port,
                    });
            }
        }
    }
    let why = if !found.is_empty() {
        String::new()
    } else if endpoints > 0 && pods == 0 {
        format!("the endpoints of Service {name} are not pods, and only a pod can be forwarded to")
    } else if ready > 0 {
        let port = if wanted.is_empty() {
            "unnamed port".to_owned()
        } else {
            format!("port {wanted}")
        };
        format!("no ready pod behind Service {name} has its {port}")
    } else {
        format!("no pod behind Service {name} is ready")
    };
    let mut candidates: Vec<Candidate> = found.into_values().collect();
    candidates.sort_by(|a, b| a.name.cmp(&b.name));
    (candidates, why)
}
