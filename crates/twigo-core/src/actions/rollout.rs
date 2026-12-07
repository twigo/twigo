//! What a workload's new pod template does to its pods, as its controller
//! rolls it out by its update strategy, which the plans of a restart, a
//! rollback and its undo say.

use serde_json::Value;
use twigo_ipc::{Affected, ObjectRef};
use twigo_kube::client::Clients;

use super::Target;
use super::dependents::{Deleted, dependents};

/// What a plan says of a new template's rollout.
pub(crate) struct Replacing {
    /// What its update strategy does to its pods.
    pub said: String,
    /// The pods it replaces, none where its update strategy replaces none.
    pub pods: Option<Vec<ObjectRef>>,
    /// What Twigo could not read to say which.
    pub unknown: Vec<String>,
}

impl Replacing {
    /// Its words and the pods it replaces, as a plan says them.
    pub fn told(self) -> (Vec<String>, Vec<Affected>) {
        let mut consequences = vec![self.said];
        consequences.extend(self.unknown);
        let affected = self
            .pods
            .filter(|pods| !pods.is_empty())
            .map(|objects| Affected {
                title: "Replaces".to_owned(),
                objects,
            })
            .into_iter()
            .collect();
        (consequences, affected)
    }
}

/// The pods of `object` that a new template replaces, with what its update
/// strategy does, and what Twigo could not read to say.
pub(crate) async fn replacing(clients: &Clients, target: &Target, object: &Value) -> Replacing {
    let uid = object["metadata"]["uid"].as_str().unwrap_or_default();
    let namespace = target.namespace.as_deref().unwrap_or_default();
    let following = dependents(
        clients,
        &[Deleted {
            group: &target.resource.group,
            resource: &target.resource.resource,
            namespace,
            uid,
        }],
    )
    .await;
    let pods: Vec<_> = following
        .objects
        .into_iter()
        .filter(|object| object.group.is_empty() && object.kind == "Pod")
        .collect();
    let (said, pods) = replaced(target, object, pods);
    Replacing {
        said,
        pods,
        unknown: following.unknown,
    }
}

/// What a new template does to `pods` of `object`, and those it replaces,
/// as its controller rolls it out (kubernetes v1.37.1,
/// `pkg/controller/statefulset/stateful_set_control.go`, `updateStatefulSet`;
/// `pkg/controller/daemon/daemon_controller.go`, `updateDaemonSet`).
fn replaced(
    target: &Target,
    object: &Value,
    pods: Vec<ObjectRef>,
) -> (String, Option<Vec<ObjectRef>>) {
    let strategy = if target.resource.resource == "deployments" {
        &object["spec"]["strategy"]
    } else {
        &object["spec"]["updateStrategy"]
    };
    match strategy["type"].as_str() {
        Some("OnDelete") => (
            "Its pods keep running: its update strategy is OnDelete, so each takes the new template only once it is deleted.".to_owned(),
            None,
        ),
        Some("Recreate") => (
            "All its pods stop before new ones start, as its update strategy is Recreate.".to_owned(),
            Some(pods),
        ),
        _ if target.resource.resource == "statefulsets" => {
            // Its partition counts from its first ordinal.
            let partition = strategy["rollingUpdate"]["partition"].as_u64().unwrap_or(0);
            let start = object["spec"]["ordinals"]["start"].as_u64().unwrap_or(0);
            if partition == 0 {
                return (
                    "Its pods are replaced in turn, as its update strategy says.".to_owned(),
                    Some(pods),
                );
            }
            let prefix = format!("{}-", target.name);
            let from = start + partition;
            let pods = pods
                .into_iter()
                .filter(|pod| {
                    pod.name
                        .strip_prefix(&prefix)
                        .and_then(|ordinal| ordinal.parse::<u64>().ok())
                        .is_some_and(|ordinal| ordinal >= from)
                })
                .collect();
            (
                format!(
                    "Its pods from ordinal {from} up are replaced in turn; those below its partition keep running."
                ),
                Some(pods),
            )
        }
        _ => (
            "Its pods are replaced in turn, as its update strategy says.".to_owned(),
            Some(pods),
        ),
    }
}
