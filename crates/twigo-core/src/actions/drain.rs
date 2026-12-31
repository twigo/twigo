//! Drains a node as `kubectl drain --ignore-daemonsets` does (kubectl
//! v0.37.1, `pkg/drain`): it cordons the node, evicts its pods through the
//! Eviction API, which holds a pod back with a `429` while a
//! PodDisruptionBudget would break and so is tried again every 5 s, then
//! waits until each pod of the uid it evicted is gone. DaemonSet pods stay,
//! as their controller ignores the cordon, and so do static pods, which the
//! API cannot remove. kubectl refuses a pod that no controller replaces, or
//! one with emptyDir data, unless `--force` or `--delete-emptydir-data` say
//! so: the plan finds them, takes them too and asks for the node's name
//! typed, since those pods and that data go for good. A stop leaves the
//! node cordoned and says so.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use futures::future::join_all;
use http::Method;
use k8s_openapi::api::core::v1::Pod;
use serde_json::json;
use twigo_cache::hub::{Hub, Query, RowFormat};
use twigo_cache::request::{Selectors, field_value};
use twigo_ipc::{Affected, ErrorCode, IpcError, ObjectRef};
use twigo_kinds::{DAEMON_SETS, PODS};
use twigo_kube::client::Clients;
use twigo_policy::Attributes;
use twigo_policy::friction::Risk;

use super::cordon::{node, patch};
use super::{Found, STRATEGIC_MERGE_PATCH, Target, counted, find, get, left, same, write};
use crate::Core;
use crate::bus::{self, Acts, Finished, OnContext, PlanCx, Planned, Progress, RunCx};

/// How long kubectl waits before it asks again to evict a pod a budget
/// held back (`EvictErrorRetryDelay` in `pkg/cmd/drain`).
const RETRY: Duration = Duration::from_secs(5);

/// What a drain does with a pod on the node, as kubectl's filters decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    Evict,
    /// Its DaemonSet runs it on the node whatever the cordon says.
    LeaveDaemon,
    /// The kubelet runs it from a file; the API shows only its mirror.
    LeaveStatic,
    /// What kubectl takes only with its flags: what goes for good.
    Force {
        unmanaged: bool,
        empty_dir: bool,
    },
}

/// The flags kubectl needs for what the plan took.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Flags {
    /// `--force`: pods no controller replaces.
    unmanaged: bool,
    /// `--delete-emptydir-data`.
    empty_dir: bool,
}

pub(crate) async fn drain(
    core: &Core,
    cx: &mut PlanCx<'_>,
    space: &str,
    name: String,
) -> Result<Planned, IpcError> {
    let target = node(core.context(space)?, name)?;
    let cordon = target.attributes(Method::PATCH, None);
    let named = format!("nodes/{}", target.name);
    cx.authorize(
        &target.context,
        "drain",
        &named,
        std::slice::from_ref(&cordon),
    )?;
    let clients = cx.clients(&target.context).await?;
    let uid = get(&clients, &target.path).await?["metadata"]["uid"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let pods = sorted(&clients, &target.name).await?;
    let pick = |wanted: &dyn Fn(Fate) -> bool| -> Vec<ObjectRef> {
        pods.iter()
            .filter(|(_, fate)| wanted(*fate))
            .map(|(pod, _)| pod_ref(pod))
            .collect()
    };
    let flags = pods
        .iter()
        .fold(Flags::default(), |flags, (_, fate)| match fate {
            Fate::Force {
                unmanaged,
                empty_dir,
            } => Flags {
                unmanaged: flags.unmanaged || *unmanaged,
                empty_dir: flags.empty_dir || *empty_dir,
            },
            _ => flags,
        });
    let evicted = pick(&|fate| matches!(fate, Fate::Evict | Fate::Force { .. }));
    let mut affected = vec![Affected {
        title: "Evicts".to_owned(),
        objects: evicted.clone(),
    }];
    for (title, objects) in [
        (
            "Gone for good, with no controller to replace them",
            pick(&|fate| {
                matches!(
                    fate,
                    Fate::Force {
                        unmanaged: true,
                        ..
                    }
                )
            }),
        ),
        (
            "Their emptyDir data goes with them",
            pick(&|fate| {
                matches!(
                    fate,
                    Fate::Force {
                        empty_dir: true,
                        ..
                    }
                )
            }),
        ),
        (
            "Stay, as their daemon sets run them on every node",
            pick(&|fate| fate == Fate::LeaveDaemon),
        ),
        (
            "Stay, as the kubelet runs them from files",
            pick(&|fate| fate == Fate::LeaveStatic),
        ),
    ] {
        if !objects.is_empty() {
            affected.push(Affected {
                title: title.to_owned(),
                objects,
            });
        }
    }
    affected.retain(|group| !group.objects.is_empty());
    let evictions = evicted
        .iter()
        .map(|pod| eviction(pod.namespace.as_deref(), &pod.name).map(|(path, _)| path))
        .collect::<Result<Vec<_>, _>>()?;
    let mut writes = vec![cordon];
    writes.extend(
        evictions
            .iter()
            .map(|path| Attributes::request(Method::POST, path)),
    );
    let mut words = vec!["drain", target.name.as_str(), "--ignore-daemonsets"];
    if flags.empty_dir {
        words.push("--delete-emptydir-data");
    }
    if flags.unmanaged {
        words.push("--force");
    }
    let kubectl = target.kubectl(&words)?;
    let forced = flags != Flags::default();
    let risk = if forced {
        Risk::Wide {
            name: target.name.clone(),
        }
    } else {
        Risk::Lasting
    };
    let consequences = vec![
        "It is cordoned first, and stays cordoned.".to_owned(),
        format!(
            "A disruption budget may hold a pod back; Twigo asks again every {} s.",
            RETRY.as_secs()
        ),
    ];
    let name = target.name.clone();
    let context = target.context.clone();
    let forced_uids = pods
        .iter()
        .filter(|(_, fate)| matches!(fate, Fate::Force { .. }))
        .filter_map(|(pod, _)| pod.metadata.uid.clone())
        .collect();
    let run = Run {
        hub: core.hub.clone(),
        target,
        uid,
        evictions: evictions.into_iter().collect(),
        forced: forced_uids,
    };
    Ok(Planned {
        question: format!("Drain node {name} on {context}?"),
        confirm: if forced {
            "Drain node with force".to_owned()
        } else {
            "Drain node".to_owned()
        },
        doing: format!("Draining node {name}"),
        destructive: true,
        consequences,
        affected,
        command_line: Some(kubectl),
        command: "drain".into(),
        dry_run: None,
        target: named,
        acts: Acts::OnContext(Box::new(OnContext {
            writes,
            context,
            space: Some(space.to_owned()),
            risk,
            previewed: None,
            run: bus::Run::Sends(Box::new(move |cx| Box::pin(run.run(cx)))),
        })),
    })
}

fn pod_ref(pod: &Pod) -> ObjectRef {
    ObjectRef {
        group: String::new(),
        version: "v1".to_owned(),
        kind: "Pod".to_owned(),
        namespace: pod.metadata.namespace.clone(),
        name: pod.metadata.name.clone().unwrap_or_default(),
    }
}

/// The node's pods, each with what a drain does with it.
async fn sorted(clients: &Clients, node: &str) -> Result<Vec<(Pod, Fate)>, IpcError> {
    let pods = pods_on(clients, node).await?;
    let resource = DAEMON_SETS.resource();
    let mut daemon_sets: HashMap<(String, String), bool> = HashMap::new();
    let mut sorted = Vec::with_capacity(pods.len());
    for pod in pods {
        let exists = match daemon_set_of(&pod) {
            Some(key) => match daemon_sets.get(&key) {
                Some(exists) => *exists,
                None => {
                    let path = resource.object_path(Some(&key.0), &key.1)?;
                    let exists = matches!(find(clients, &path).await?, Found::Object(_));
                    daemon_sets.insert(key, exists);
                    exists
                }
            },
            None => false,
        };
        let fate = fate(&pod, exists);
        sorted.push((pod, fate));
    }
    Ok(sorted)
}

fn finished(pod: &Pod) -> bool {
    matches!(
        pod.status
            .as_ref()
            .and_then(|status| status.phase.as_deref()),
        Some("Succeeded" | "Failed")
    )
}

/// The namespace and name of the DaemonSet whose running pod it is.
fn daemon_set_of(pod: &Pod) -> Option<(String, String)> {
    let owner = pod
        .metadata
        .owner_references
        .iter()
        .flatten()
        .find(|owner| owner.controller == Some(true))?;
    (owner.api_version == "apps/v1" && owner.kind == "DaemonSet" && !finished(pod)).then(|| {
        (
            pod.metadata.namespace.clone().unwrap_or_default(),
            owner.name.clone(),
        )
    })
}

/// What a drain does with a pod, as kubectl's filters decide in turn:
/// DaemonSet, mirror, local storage, unreplicated (`pkg/drain/filters.go`).
/// A pod of a DaemonSet that is gone is one no controller replaces.
fn fate(pod: &Pod, daemon_set_exists: bool) -> Fate {
    let daemon_set = daemon_set_of(pod).is_some();
    if daemon_set && daemon_set_exists {
        return Fate::LeaveDaemon;
    }
    let mirror = pod
        .metadata
        .annotations
        .as_ref()
        .is_some_and(|annotations| annotations.contains_key("kubernetes.io/config.mirror"));
    if mirror {
        return Fate::LeaveStatic;
    }
    let running = !finished(pod);
    let controlled = pod
        .metadata
        .owner_references
        .iter()
        .flatten()
        .any(|owner| owner.controller == Some(true));
    let unmanaged = daemon_set || (running && !controlled);
    let empty_dir = running
        && pod
            .spec
            .as_ref()
            .and_then(|spec| spec.volumes.as_ref())
            .is_some_and(|volumes| volumes.iter().any(|volume| volume.empty_dir.is_some()));
    if unmanaged || empty_dir {
        Fate::Force {
            unmanaged,
            empty_dir,
        }
    } else {
        Fate::Evict
    }
}

/// Every pod on the node, a page at a time, as kubectl lists them.
async fn pods_on(clients: &Clients, node: &str) -> Result<Vec<Pod>, IpcError> {
    let mut pods = Vec::new();
    let mut next: Option<String> = None;
    loop {
        let query = {
            let mut query = form_urlencoded::Serializer::new(String::new());
            query.append_pair(
                "fieldSelector",
                &format!("spec.nodeName={}", field_value(node)),
            );
            query.append_pair("limit", "500");
            if let Some(token) = &next {
                query.append_pair("continue", token);
            }
            query.finish()
        };
        let request = http::Request::get(format!("/api/v1/pods?{query}"))
            .body(Vec::new())
            .expect("a collection's path makes a request");
        let page: k8s_openapi::List<Pod> = clients
            .api
            .request(request)
            .await
            .map_err(|error| twigo_kube::errors::request(&error))?;
        pods.extend(page.items);
        match page.metadata.continue_.filter(|token| !token.is_empty()) {
            Some(token) => next = Some(token),
            None => return Ok(pods),
        }
    }
}

struct Run {
    hub: Hub,
    target: Target,
    /// The node its plan read.
    uid: String,
    /// The paths that evict the pods its plan listed, and the uids of those
    /// it listed as gone for good, so the run takes no other: one that came
    /// since, the person never saw.
    evictions: HashSet<String>,
    forced: HashSet<String>,
}

impl Run {
    async fn run(self, cx: RunCx) -> Result<Finished, IpcError> {
        let target = &self.target;
        let name = &target.name;
        let clients = cx.clients("drained nothing").await?;
        let node = get(&clients, &target.path).await?;
        same(&node, &self.uid, &format!("node {name}"), "drained nothing")?;
        if node["spec"]["unschedulable"] != true {
            clients
                .api
                .request_text(write(
                    Method::PATCH,
                    &target.path,
                    STRATEGIC_MERGE_PATCH,
                    &patch(true),
                ))
                .await
                .map_err(|error| twigo_kube::errors::request(&error))?;
        }
        let pods = sorted(&clients, name)
            .await
            .map_err(|error| stays(name, error.message))?;
        let (mut evicted, mut finished_since, mut refused) = (Vec::new(), Vec::new(), Vec::new());
        for (pod, fate) in &pods {
            let paths = eviction(
                pod.metadata.namespace.as_deref(),
                pod.metadata.name.as_deref().unwrap_or_default(),
            );
            let listed = match fate {
                Fate::Evict => paths
                    .as_ref()
                    .is_ok_and(|(path, _)| self.evictions.contains(path)),
                Fate::Force { .. } => pod
                    .metadata
                    .uid
                    .as_ref()
                    .is_some_and(|uid| self.forced.contains(uid)),
                Fate::LeaveDaemon | Fate::LeaveStatic => continue,
            };
            match paths {
                Ok(paths) if listed => evicted.push((pod, paths)),
                // Nobody confirmed its eviction, and it holds nothing on the node.
                _ if finished(pod) => finished_since.push(pod_name(pod)),
                _ => refused.push(pod_name(pod)),
            }
        }
        if !refused.is_empty() {
            return Err(stays(
                name,
                format!(
                    "{} came that the plan did not take: {}; drain the node again to take {}",
                    counted(refused.len(), "pod"),
                    refused.join(", "),
                    them(&refused)
                ),
            ));
        }
        let mut ended = self.evict_all(&clients, &cx.progress, &evicted).await;
        tell_left(&mut ended, &finished_since);
        ended
    }

    /// Evicts the pods the run took, each with the paths that evict it and
    /// its own, and waits until they leave the node.
    async fn evict_all(
        &self,
        clients: &Clients,
        progress: &Progress,
        evicted: &[(&Pod, (String, String))],
    ) -> Result<Finished, IpcError> {
        let target = &self.target;
        let name = &target.name;
        let total = evicted.len();
        if total == 0 {
            return Ok(Finished::Done(format!("Drained node {name}")));
        }
        // Listed while the evictions go, so none that goes is missed.
        let mut followed = self
            .hub
            .rows(Query {
                context: target.context.clone(),
                resource: PODS.resource(),
                format: RowFormat::Metadata,
                namespaces: Vec::new(),
                selectors: Selectors {
                    field: Some(format!("spec.nodeName={}", field_value(name))),
                    label: None,
                },
            })
            .await
            .map_err(|error| stays(name, error.message))?;
        progress.sending(format!(
            "Evicting {} from node {name}",
            counted(total, "pod")
        ));
        // As kubectl's evictPods: one pod's failure stops none of the others,
        // and the failures are told once the rest have gone. A stop sends no
        // more and lets those in flight answer, so it knows what went.
        let evicting = &progress.until_stopped(clients);
        let results = join_all(evicted.iter().map(|(pod, paths)| async move {
            (
                pod.metadata.uid.clone(),
                evict(evicting, pod, paths, progress).await,
            )
        }))
        .await;
        let uids: HashSet<String> = results
            .iter()
            .filter(|(_, evicted)| matches!(evicted, Ok(true)))
            .filter_map(|(uid, _)| uid.clone())
            .collect();
        let failed: Vec<IpcError> = results
            .into_iter()
            .filter_map(|(_, evicted)| evicted.err())
            .collect();
        let stopped = || Finished::Stopped {
            text: format!(
                "Stopped draining node {name}, which stays cordoned; it evicted {} of {}",
                uids.len(),
                counted(total, "pod")
            ),
            failed: failed.clone(),
            done: Vec::new(),
        };
        if progress.stopping() {
            return Ok(stopped());
        }
        let finish = |done: String| {
            let text = if failed.is_empty() {
                done
            } else {
                format!("Node {name} stays cordoned")
            };
            Ok(Finished::ended(text, failed.clone(), Vec::new()))
        };
        let unseen = || {
            finish(format!(
                "Evicted {} from node {name}; Twigo cannot watch them go",
                counted(uids.len(), "pod")
            ))
        };
        let mut told = None;
        let mut wait = |left: usize| {
            if told != Some(left) {
                progress.running(format!(
                    "Waiting for {left} of {} to leave node {name}",
                    counted(uids.len(), "pod")
                ));
                told = Some(left);
            }
        };
        // The list may take its time, and by now a stop keeps no eviction back.
        if !uids.is_empty() {
            wait(uids.len());
        }
        tokio::select! {
            whole = followed.whole() => if whole.is_err() {
                return unseen();
            },
            () = progress.stopped() => return Ok(stopped()),
        }
        loop {
            let Some(left) = left(&followed, clients.cluster(), &uids) else {
                return unseen();
            };
            if left == 0 {
                return finish(format!("Drained node {name}"));
            }
            wait(left);
            tokio::select! {
                () = followed.changed() => {}
                () = progress.stopped() => return Ok(stopped()),
            }
        }
    }
}

/// Names at the end of whatever the run ended with the pods that came after
/// the plan and finished, which it left.
fn tell_left(ended: &mut Result<Finished, IpcError>, left: &[String]) {
    if !left.is_empty()
        && let Ok(
            Finished::Done(text) | Finished::Stopped { text, .. } | Finished::Failed { text, .. },
        )
        | Err(IpcError { message: text, .. }) = ended
    {
        text.push_str(&format!(
            "; {} came after the plan and finished, so Twigo left {}: {}",
            counted(left.len(), "pod"),
            them(left),
            left.join(", ")
        ));
    }
}

fn them(pods: &[String]) -> &'static str {
    if pods.len() == 1 { "it" } else { "them" }
}

/// The run's refusal, which leaves the node cordoned.
fn stays(node: &str, why: String) -> IpcError {
    IpcError::new(
        ErrorCode::ActionDrainRefused,
        format!("Node {node} stays cordoned: {why}"),
    )
}

fn pod_name(pod: &Pod) -> String {
    format!(
        "{}/{}",
        pod.metadata.namespace.as_deref().unwrap_or_default(),
        pod.metadata.name.as_deref().unwrap_or_default()
    )
}

/// The path that evicts the pod `name` in `namespace`, and its own.
fn eviction(namespace: Option<&str>, name: &str) -> Result<(String, String), IpcError> {
    let object = PODS.resource().object_path(namespace, name)?;
    Ok((format!("{object}/eviction"), object))
}

/// Evicts a pod as kubectl does, by the paths that evict it and its own,
/// asking again while a budget holds it back: whether it went, a pod gone
/// already among them, or the drain stopped first. `clients` are those of
/// [`Progress::until_stopped`].
async fn evict(
    clients: &Clients,
    pod: &Pod,
    (path, object): &(String, String),
    progress: &Progress,
) -> Result<bool, IpcError> {
    let namespace = pod.metadata.namespace.as_deref().unwrap_or_default();
    let name = pod.metadata.name.as_deref().unwrap_or_default();
    let eviction = json!({
        "apiVersion": "policy/v1",
        "kind": "Eviction",
        "metadata": { "name": name, "namespace": namespace },
        "deleteOptions": { "preconditions": { "uid": pod.metadata.uid } },
    });
    let terminating = pod.metadata.deletion_timestamp.is_some();
    loop {
        let waiting = match clients
            .api
            .request_text(write(Method::POST, path, "application/json", &eviction))
            .await
        {
            Ok(_) => return Ok(true),
            Err(kube::Error::Api(status)) if status.code == 404 => return Ok(true),
            // Another pod of its name, or the budget's status lost a race.
            Err(kube::Error::Api(status)) if status.code == 409 => {
                format!("The budget of pod {namespace}/{name} changed meanwhile")
            }
            Err(kube::Error::Api(status)) if status.code == 429 => {
                format!("A disruption budget holds pod {namespace}/{name} back")
            }
            Err(kube::Error::Api(status))
                if status.code == 403 && namespace_terminating(status.details.as_ref()) =>
            {
                if terminating {
                    return Ok(true);
                }
                format!("Namespace {namespace} is going, and with it pod {name}")
            }
            Err(error) => {
                let error = twigo_kube::errors::request(&error);
                if error.code == ErrorCode::ActionStopped {
                    return Ok(false);
                }
                return Err(IpcError::new(
                    error.code,
                    format!("evicting pod {namespace}/{name} failed: {}", error.message),
                ));
            }
        };
        // The budget is checked before the uid, so a new pod of its name
        // holds the eviction back while the pod the drain listed is gone.
        if went(clients, object, pod).await {
            return Ok(true);
        }
        progress.sending(format!("{waiting}; asking again in {} s", RETRY.as_secs()));
        tokio::select! {
            () = tokio::time::sleep(RETRY) => {}
            () = progress.stopped() => return Ok(false),
        }
    }
}

/// Whether the pod the drain listed is gone: none of its name, or one of
/// another uid.
async fn went(clients: &Clients, path: &str, pod: &Pod) -> bool {
    match find(clients, path).await {
        Ok(Found::Object(now)) => now["metadata"]["uid"].as_str() != pod.metadata.uid.as_deref(),
        Ok(Found::Missing(_)) => true,
        Err(_) => false,
    }
}

/// Whether a refusal says the pod's namespace is being deleted, as
/// `NamespaceTerminatingCause` names it.
fn namespace_terminating(details: Option<&kube::core::response::StatusDetails>) -> bool {
    details.is_some_and(|details| {
        details
            .causes
            .iter()
            .any(|cause| cause.reason == "NamespaceTerminating")
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use twigo_ipc::{ErrorCode, IpcError};

    use super::{Fate, fate, tell_left};
    use crate::bus::Finished;

    fn pod(metadata: Value, spec: Value, phase: &str) -> k8s_openapi::api::core::v1::Pod {
        serde_json::from_value(json!({
            "metadata": metadata,
            "spec": spec,
            "status": { "phase": phase },
        }))
        .unwrap()
    }

    fn owned(kind: &str, api_version: &str) -> Value {
        json!({ "name": "p", "namespace": "a", "ownerReferences": [{
            "apiVersion": api_version, "kind": kind, "name": "o", "uid": "u", "controller": true,
        }] })
    }

    #[test]
    fn a_drain_names_the_pods_it_left_however_it_ended() {
        let left = ["a/job-1".to_owned(), "a/job-2".to_owned()];
        let told =
            "; 2 pods came after the plan and finished, so Twigo left them: a/job-1, a/job-2";
        let mut done = Ok(Finished::Done("Drained node n".to_owned()));
        tell_left(&mut done, &left);
        assert!(
            matches!(done, Ok(Finished::Done(text)) if text == format!("Drained node n{told}"))
        );
        let mut stopped = Ok(Finished::Stopped {
            text: "Stopped draining node n".to_owned(),
            failed: Vec::new(),
            done: Vec::new(),
        });
        tell_left(&mut stopped, &left);
        assert!(matches!(
            stopped,
            Ok(Finished::Stopped { text, .. }) if text == format!("Stopped draining node n{told}")
        ));
        let refused = IpcError::new(ErrorCode::ActionDrainRefused, "Node n stays cordoned");
        let mut short = Ok(Finished::ended(
            "Node n stays cordoned".to_owned(),
            vec![refused.clone()],
            Vec::new(),
        ));
        tell_left(&mut short, &left);
        assert!(matches!(
            short,
            Ok(Finished::Failed { text, .. }) if text == format!("Node n stays cordoned{told}")
        ));
        let mut failed = Err(refused);
        tell_left(&mut failed, &left);
        assert!(
            matches!(failed, Err(error) if error.message == format!("Node n stays cordoned{told}"))
        );
        let mut alone = Ok(Finished::Done("Drained node n".to_owned()));
        tell_left(&mut alone, &[]);
        assert!(matches!(alone, Ok(Finished::Done(text)) if text == "Drained node n"));
    }

    #[test]
    fn a_pod_s_fate_follows_kubectl_s_filters_in_turn() {
        let plain = json!({ "containers": [] });
        let scratch = json!({ "containers": [], "volumes": [{ "name": "s", "emptyDir": {} }] });
        let alone = json!({ "name": "p", "namespace": "a" });
        let mirror = json!({ "name": "p", "namespace": "a",
            "annotations": { "kubernetes.io/config.mirror": "x" } });
        let replica = owned("ReplicaSet", "apps/v1");
        let daemon = owned("DaemonSet", "apps/v1");
        let force = |unmanaged, empty_dir| Fate::Force {
            unmanaged,
            empty_dir,
        };
        let cases = [
            (
                "managed",
                replica.clone(),
                plain.clone(),
                "Running",
                true,
                Fate::Evict,
            ),
            (
                "its daemon set's",
                daemon.clone(),
                plain.clone(),
                "Running",
                true,
                Fate::LeaveDaemon,
            ),
            (
                "of a daemon set that is gone",
                daemon.clone(),
                plain.clone(),
                "Running",
                false,
                force(true, false),
            ),
            (
                "a finished daemon set's",
                daemon,
                plain.clone(),
                "Succeeded",
                true,
                Fate::Evict,
            ),
            (
                "static",
                mirror,
                plain.clone(),
                "Running",
                false,
                Fate::LeaveStatic,
            ),
            (
                "unmanaged",
                alone.clone(),
                plain.clone(),
                "Running",
                false,
                force(true, false),
            ),
            (
                "finished and unmanaged",
                alone.clone(),
                plain,
                "Failed",
                false,
                Fate::Evict,
            ),
            (
                "with emptyDir data",
                replica,
                scratch.clone(),
                "Running",
                false,
                force(false, true),
            ),
            (
                "unmanaged, with emptyDir data",
                alone.clone(),
                scratch.clone(),
                "Pending",
                false,
                force(true, true),
            ),
            (
                "finished, with emptyDir data",
                alone,
                scratch,
                "Succeeded",
                false,
                Fate::Evict,
            ),
        ];
        for (what, metadata, spec, phase, exists, expected) in cases {
            assert_eq!(
                fate(&pod(metadata, spec, phase), exists),
                expected,
                "{what}"
            );
        }
    }
}
