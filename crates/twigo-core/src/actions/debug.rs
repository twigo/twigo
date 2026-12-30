//! Adds a debug container to a pod and opens a shell in it (ARCHITECTURE
//! 4.6, 6.4), as `kubectl debug` does (kubectl v0.37.1,
//! `pkg/cmd/debug/debug.go`), with two differences. Its main process only
//! waits, held by the session, and the shell runs beside it, so what is typed
//! stays out of the pod's log and the container ends with its tab. And its
//! rights are those of the container it looks into, which every namespace
//! that let that one in lets in too, where kubectl's default asks for a
//! capability that Pod Security's `baseline` refuses.

use std::sync::Arc;

use futures::FutureExt;
use http::Method;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Map, Value, json};
use twigo_ipc::{
    DebugContainer, DebugContainers, DebugRights, DebugSession, ErrorCode, IpcError, ShellPod,
    ShellTarget,
};
use twigo_kinds::PODS;
use twigo_kube::client::Class;
use twigo_policy::Attributes;
use twigo_policy::friction::Risk;
use twigo_sessions::shell::{Added, HELD, Session, Spec};

use super::shell::{DEFAULT_CONTAINER, finished, name, pods, relocked};
use super::{
    AsOf, Check, STRATEGIC_MERGE_PATCH, Target, get, same, shell_line, suffix, write_as_of,
};
use crate::bus::{self, Acts, Finished, OnContext, PlanCx, Planned, RunCx};
use crate::terminal::Shell;
use crate::{Core, Window, errors, windows};

const EPHEMERAL: &str = "ephemeralcontainers";

/// The label of a node's operating system, which a pod may choose its node by.
const OS: &str = "kubernetes.io/os";

/// The annotation of a static pod's copy on the API server.
const MIRROR: &str = "kubernetes.io/config.mirror";

/// How long a container runs without any problem until the kubelet resets its
/// restart back-off (<https://kubernetes.io/docs/concepts/workloads/pods/pod-lifecycle/#restart-policy>).
const SETTLED: SignedDuration = SignedDuration::from_mins(10);

/// What a pod's spec and status say of a container of it.
struct Looked<'a> {
    pod: &'a Value,
    spec: &'a Value,
    status: &'a Value,
}

impl Looked<'_> {
    fn name(&self) -> &str {
        self.spec["name"].as_str().unwrap_or_default()
    }

    /// Whether it runs, and not since a restart of the last [`SETTLED`]: one
    /// that keeps restarting takes a debug container that shares its
    /// processes with it each time it ends.
    fn steady(&self) -> bool {
        let running = &self.status["state"]["running"];
        let restarted = self.status["lastState"]["terminated"].is_object();
        let started: Option<Timestamp> = running["startedAt"]
            .as_str()
            .and_then(|started| started.parse().ok());
        running.is_object()
            && !(restarted && started.is_some_and(|started| started + SETTLED > Timestamp::now()))
    }

    /// Whether it is known which user it runs as. Its status says it once it
    /// has run, from 1.33 and where the runtime reports it, as containerd
    /// does from 2.0; else only a `runAsUser` does, since the user of its
    /// image is not in the pod.
    fn user_known(&self) -> bool {
        [
            &self.status["user"]["linux"]["uid"],
            &self.spec["securityContext"]["runAsUser"],
            &self.pod["spec"]["securityContext"]["runAsUser"],
        ]
        .into_iter()
        .any(Value::is_number)
    }
}

fn looked(pod: &Value) -> impl Iterator<Item = Looked<'_>> {
    [
        ("containers", "containerStatuses"),
        ("initContainers", "initContainerStatuses"),
    ]
    .into_iter()
    .flat_map(move |(specs, statuses)| {
        let specs = pod["spec"][specs].as_array().into_iter().flatten();
        specs.map(move |spec| Looked {
            pod,
            spec,
            status: pod["status"][statuses]
                .as_array()
                .into_iter()
                .flatten()
                .find(|status| status["name"] == spec["name"])
                .unwrap_or(&Value::Null),
        })
    })
}

/// Refuses, in words, a pod whose kubelet would never start one.
fn takes_one(pod: &Value) -> Result<(), IpcError> {
    finished(pod)?;
    let unsupported = |why: &str| {
        Err(IpcError::new(
            ErrorCode::DebugUnsupportedPod,
            format!("Pod {} {why}", name(pod)),
        ))
    };
    if pod["metadata"]["annotations"][MIRROR].is_string() {
        return unsupported("is static: only a file on its node changes what runs in it");
    }
    if pod["spec"]["os"]["name"] == "windows" || pod["spec"]["nodeSelector"][OS] == "windows" {
        return unsupported("runs on Windows, where a debug container has no shell Twigo can open");
    }
    if pod["spec"]["nodeName"]
        .as_str()
        .unwrap_or_default()
        .is_empty()
    {
        return Err(IpcError::new(
            ErrorCode::ShellPodNotRunning,
            format!(
                "Pod {} is not on a node yet, so nothing runs in it",
                name(pod)
            ),
        ));
    }
    Ok(())
}

fn offered(pod: &Value) -> Result<DebugContainers, IpcError> {
    takes_one(pod)?;
    let containers: Vec<_> = looked(pod)
        .map(|container| DebugContainer {
            name: container.name().to_owned(),
            steady: container.steady(),
            user_known: container.user_known(),
        })
        .collect();
    let named = pod["metadata"]["annotations"][DEFAULT_CONTAINER].as_str();
    let default = containers
        .iter()
        .find(|container| Some(container.name.as_str()) == named)
        .or(containers.first())
        .map(|container| container.name.clone())
        .unwrap_or_default();
    Ok(DebugContainers {
        containers,
        default,
    })
}

pub(crate) async fn debug_containers(
    core: &Core,
    request: ShellPod,
) -> Result<DebugContainers, IpcError> {
    let ShellPod {
        space,
        namespace,
        pod,
    } = request;
    let context = core.context(&space)?;
    let path = &pods(context.clone(), namespace, pod)?.path;
    let live = core
        .hub
        .over(&context, |clients| async move { get(&clients, path).await })
        .await??;
    offered(&live)
}

/// The security context of a debug container that looks into `container`.
/// Its files are open to its own user and group alone, or to one that may
/// trace processes (`ptrace(2)`, "Ptrace access mode checking"), so the copy
/// takes the user and the group it really runs as, where its status says
/// them. Its root filesystem is its own, so it need not be read-only.
fn security_context(container: &Looked<'_>, rights: DebugRights) -> Value {
    match rights {
        DebugRights::Root => json!({
            "runAsUser": 0,
            "runAsGroup": 0,
            "runAsNonRoot": false,
            "capabilities": { "add": ["SYS_PTRACE"] },
        }),
        DebugRights::Same => {
            let mut context = container.spec["securityContext"]
                .as_object()
                .cloned()
                .unwrap_or_default();
            context.remove("readOnlyRootFilesystem");
            let user = &container.status["user"]["linux"];
            for (field, id) in [("runAsUser", "uid"), ("runAsGroup", "gid")] {
                if user[id].is_number() {
                    context.insert(field.to_owned(), user[id].clone());
                }
            }
            Value::Object(context)
        }
    }
}

/// The debug container `name` for `container`: it shares the processes of a
/// steady one. The kubelet finds no target in one that does not run, so for
/// any other it gets what that one starts with, its variables and its
/// volumes, without those mounted by a `subPath`, which an ephemeral
/// container may not have, and with no mount that only a privileged one may
/// pass on to the node.
fn debug_container(container: &Looked<'_>, name: &str, image: &str, rights: DebugRights) -> Value {
    let mut made = Map::from_iter([
        ("name".to_owned(), json!(name)),
        ("image".to_owned(), json!(image)),
        ("command".to_owned(), json!(HELD)),
        ("stdin".to_owned(), json!(true)),
        ("stdinOnce".to_owned(), json!(true)),
        (
            "securityContext".to_owned(),
            security_context(container, rights),
        ),
    ]);
    if container.steady() {
        made.insert("targetContainerName".to_owned(), json!(container.name()));
        return Value::Object(made);
    }
    for field in ["env", "envFrom"] {
        if container.spec[field].is_array() {
            made.insert(field.to_owned(), container.spec[field].clone());
        }
    }
    let mounts: Vec<Value> = container.spec["volumeMounts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|mount| mount["subPath"].is_null() && mount["subPathExpr"].is_null())
        .cloned()
        .map(|mut mount| {
            if rights == DebugRights::Root && mount["mountPropagation"] == "Bidirectional" {
                mount["mountPropagation"] = json!("HostToContainer");
            }
            mount
        })
        .collect();
    made.insert("volumeMounts".to_owned(), json!(mounts));
    Value::Object(made)
}

/// Where a debug container finds the files of a container it shares the
/// processes of: none where the first of them is the pod's or the node's.
fn files(pod: &Value, container: &Looked<'_>) -> Option<String> {
    let own = |field: &str| pod["spec"][field] != true;
    (container.steady() && own("shareProcessNamespace") && own("hostPID"))
        .then(|| "/proc/1/root".to_owned())
}

/// `kubectl debug` with the same rights, for a steady container: its
/// `--target` names no other. kubectl reads the security context from a file.
fn kubectl_line(
    target: &Target,
    container: &Looked<'_>,
    image: &str,
    made: &Value,
) -> Result<Option<String>, IpcError> {
    if !container.steady() {
        return Ok(None);
    }
    let custom = json!({ "securityContext": made["securityContext"] }).to_string();
    let line = target.kubectl(&[
        "debug",
        "-it",
        &target.name,
        "--image",
        image,
        "--target",
        container.name(),
        "--profile",
        "baseline",
    ])?;
    let custom = shell_line(&["printf", "%s", &custom])?;
    Ok(Some(format!("{line} --custom=<({custom}) -- sh")))
}

fn consequences(container: &Looked<'_>, image: &str, rights: DebugRights) -> Vec<String> {
    let name = container.name();
    let sees = if container.steady() {
        format!(
            "It runs {image} beside container {name} and sees its processes, and its files where its rights allow."
        )
    } else {
        format!(
            "It runs {image} with the variables and the volumes of container {name}, which does not stay up."
        )
    };
    let may = match rights {
        DebugRights::Same if container.user_known() => {
            format!("It has the rights of container {name}, and no more.")
        }
        DebugRights::Same => format!(
            "It has the limits of container {name}, whose user is not known, so it runs as the user of its own image."
        ),
        DebugRights::Root => "It runs as root and may trace processes.".to_owned(),
    };
    vec![
        sees,
        may,
        "It ends with its tab; the pod lists it as ended until the pod is deleted.".to_owned(),
    ]
}

pub(crate) async fn debug(
    core: &Core,
    cx: &mut PlanCx<'_>,
    target: ShellTarget,
    image: String,
    rights: DebugRights,
) -> Result<Planned, IpcError> {
    let ShellTarget {
        space,
        namespace,
        pod,
        container,
    } = target;
    let context = core.context(&space)?;
    let object = pods(context.clone(), namespace.clone(), pod.clone())?;
    let exec = object.attributes(Method::POST, Some("exec"));
    let writes = vec![
        object.attributes(Method::PATCH, Some(EPHEMERAL)),
        object.attributes(Method::POST, Some("attach")),
        exec.clone(),
    ];
    let named = format!("{}, container {container}", writes[0].target());
    cx.authorize(&context, "debug", &named, &writes)?;
    let clients = cx.clients(&context).await?;
    let live = get(&clients, &object.path).await?;
    takes_one(&live)?;
    let into = looked(&live)
        .find(|found| found.name() == container)
        .ok_or_else(|| super::shell::no_container(&live, &container))?;
    let added = format!("debugger-{}", suffix());
    let made = debug_container(&into, &added, &image, rights);
    let kubectl = kubectl_line(&object, &into, &image, &made)?;
    let run = Run {
        this: core.this.clone(),
        page: cx.page(),
        uid: live["metadata"]["uid"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        patch: json!({ "spec": { "ephemeralContainers": [made] } }),
        spec: Spec::shell(namespace.clone(), pod.clone(), added.clone()),
        debug: DebugSession {
            container: added,
            files: files(&live, &into),
        },
        exec,
        target: object,
    };
    Ok(Planned {
        question: format!("Add a debug container to pod {pod} in {namespace} on {context}?"),
        confirm: "Add debug container".to_owned(),
        destructive: false,
        doing: format!("Adding a debug container to {pod}"),
        consequences: consequences(&into, &image, rights),
        affected: Vec::new(),
        command_line: kubectl,
        command: "debug".into(),
        dry_run: None,
        target: named,
        acts: Acts::OnContext(Box::new(OnContext {
            writes,
            context,
            space: None,
            risk: Risk::Shell,
            previewed: None,
            run: bus::Run::Sends(Box::new(move |cx| Box::pin(run.run(cx)))),
        })),
    })
}

struct Run {
    this: std::sync::Weak<Core>,
    page: std::sync::Weak<Window>,
    target: Target,
    /// The pod's, as planned.
    uid: String,
    patch: Value,
    spec: Spec,
    debug: DebugSession,
    exec: Attributes,
}

impl Run {
    async fn run(self, cx: RunCx) -> Result<Finished, IpcError> {
        let clients = cx.clients("added nothing").await?;
        let core = self.this.upgrade().ok_or_else(errors::quitting)?;
        let place = clients.try_admit(Class::Session).ok_or_else(|| {
            IpcError::new(
                ErrorCode::SessionNoPlace,
                "This cluster's sessions are all in use, so Twigo added nothing: close a shell to free one",
            )
        })?;
        let Target {
            context,
            namespace,
            name,
            ..
        } = self.target.clone();
        let written = write_as_of(
            &clients,
            &self.target.path,
            &self.target.subpath(Some(EPHEMERAL)),
            STRATEGIC_MERGE_PATCH,
            &self.patch,
            async |pod: Value| {
                same(&pod, &self.uid, &format!("pod {name}"), "added nothing")?;
                Ok(Check::Write(()))
            },
            IpcError::new(
                ErrorCode::ActionKeptChanging,
                format!("Pod {name} kept changing, so Twigo added nothing"),
            ),
        )
        .await?;
        if let AsOf::Ended(finished) = written {
            return Ok(finished);
        }
        let pod = core
            .hub
            .object(&context, PODS.resource(), namespace, &name)?;
        let policy = Arc::clone(&core.policy);
        let ends = relocked(policy, context, clients.connection(), self.exec).boxed();
        let window = self.page.upgrade().ok_or_else(|| windows::gone("shell"))?;
        let added = Added {
            pod,
            uid: self.uid,
            place,
        };
        let session = Session::debug(clients, self.spec, ends, added);
        Ok(Finished::Session {
            id: window.keep(Shell::Pod(session))?,
            tty: true,
            stdin: true,
            debug: Some(self.debug),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pod() -> Value {
        json!({
            "metadata": { "name": "web-1", "annotations": {} },
            "spec": {
                "nodeName": "node-1",
                "containers": [
                    {
                        "name": "app",
                        "securityContext": {
                            "readOnlyRootFilesystem": true,
                            "runAsNonRoot": true,
                            "capabilities": { "drop": ["ALL"] },
                        },
                        "env": [{ "name": "MODE", "value": "fast" }],
                        "volumeMounts": [{ "name": "data", "mountPath": "/data" }],
                    },
                    {
                        "name": "worker",
                        "env": [{ "name": "MODE", "value": "slow" }],
                        "envFrom": [{ "configMapRef": { "name": "shared" } }],
                        "volumeMounts": [
                            { "name": "data", "mountPath": "/data", "readOnly": true },
                            { "name": "config", "mountPath": "/etc/app.conf", "subPath": "app.conf" },
                            { "name": "logs", "mountPath": "/logs", "subPathExpr": "$(MODE)" },
                        ],
                    },
                ],
                "initContainers": [{ "name": "migrate" }],
            },
            "status": {
                "phase": "Running",
                "containerStatuses": [
                    { "name": "worker", "state": { "waiting": { "reason": "CrashLoopBackOff" } } },
                    {
                        "name": "app",
                        "state": { "running": {} },
                        "user": { "linux": { "uid": 65532, "gid": 65534, "supplementalGroups": [65534] } },
                    },
                ],
            },
        })
    }

    fn made(pod: &Value, container: &str, rights: DebugRights) -> Value {
        let found = looked(pod).find(|found| found.name() == container).unwrap();
        debug_container(&found, "debugger-x7k2p", "busybox:1.37", rights)
    }

    #[test]
    fn one_that_runs_is_looked_into_as_the_user_it_runs_as() {
        assert_eq!(
            made(&pod(), "app", DebugRights::Same),
            json!({
                "name": "debugger-x7k2p",
                "image": "busybox:1.37",
                "command": HELD,
                "stdin": true,
                "stdinOnce": true,
                "targetContainerName": "app",
                "securityContext": {
                    "runAsNonRoot": true,
                    "capabilities": { "drop": ["ALL"] },
                    "runAsUser": 65532,
                    "runAsGroup": 65534,
                },
            })
        );
    }

    #[test]
    fn root_takes_nothing_of_the_container_s_rights() {
        assert_eq!(
            made(&pod(), "app", DebugRights::Root)["securityContext"],
            json!({
                "runAsUser": 0,
                "runAsGroup": 0,
                "runAsNonRoot": false,
                "capabilities": { "add": ["SYS_PTRACE"] },
            })
        );
    }

    #[test]
    fn one_that_does_not_run_gives_its_variables_and_the_volumes_an_ephemeral_one_may_mount() {
        assert_eq!(
            made(&pod(), "worker", DebugRights::Same),
            json!({
                "name": "debugger-x7k2p",
                "image": "busybox:1.37",
                "command": HELD,
                "stdin": true,
                "stdinOnce": true,
                "securityContext": {},
                "env": [{ "name": "MODE", "value": "slow" }],
                "envFrom": [{ "configMapRef": { "name": "shared" } }],
                "volumeMounts": [{ "name": "data", "mountPath": "/data", "readOnly": true }],
            })
        );
    }

    #[test]
    fn root_asks_for_no_mount_that_only_a_privileged_container_may_have() {
        let mut pod = pod();
        pod["spec"]["containers"][1]["volumeMounts"] =
            json!([{ "name": "run", "mountPath": "/run", "mountPropagation": "Bidirectional" }]);
        let propagation = |rights: DebugRights| {
            made(&pod, "worker", rights)["volumeMounts"][0]["mountPropagation"].clone()
        };
        assert_eq!(propagation(DebugRights::Root), json!("HostToContainer"));
        assert_eq!(propagation(DebugRights::Same), json!("Bidirectional"));
    }

    #[test]
    fn a_container_whose_user_nothing_names_is_not_said_to_share_it() {
        let said = |pod: &Value| {
            let known: Vec<_> = offered(pod)
                .unwrap()
                .containers
                .iter()
                .map(|container| container.user_known)
                .collect();
            let worker = looked(pod).find(|found| found.name() == "worker").unwrap();
            let [_, may, _] = &consequences(&worker, "busybox:1.37", DebugRights::Same)[..] else {
                unreachable!();
            };
            (known, may.clone())
        };
        assert_eq!(
            said(&pod()),
            (
                vec![true, false, false],
                "It has the limits of container worker, whose user is not known, so it runs as the user of its own image.".to_owned()
            )
        );
        let named = "It has the rights of container worker, and no more.";
        let mut own = pod();
        own["spec"]["containers"][1]["securityContext"] = json!({ "runAsUser": 1000 });
        assert_eq!(said(&own), (vec![true, true, false], named.to_owned()));
        let mut shared = pod();
        shared["spec"]["securityContext"] = json!({ "runAsUser": 1000 });
        assert_eq!(said(&shared), (vec![true, true, true], named.to_owned()));
    }

    #[test]
    fn one_restarted_lately_is_no_target_and_one_that_has_settled_since_is() {
        let restarted = |minutes: i64| {
            let mut pod = pod();
            let started = Timestamp::now() - SignedDuration::from_mins(minutes);
            let app = &mut pod["status"]["containerStatuses"][1];
            app["state"]["running"]["startedAt"] = json!(started.to_string());
            app["lastState"] = json!({ "terminated": { "exitCode": 1 } });
            made(&pod, "app", DebugRights::Same)["targetContainerName"].clone()
        };
        assert_eq!(restarted(9), Value::Null);
        assert_eq!(restarted(11), json!("app"));
    }

    #[test]
    fn the_files_are_named_only_where_the_first_process_is_the_container_s() {
        let place = |pod: &Value, container: &str| {
            files(
                pod,
                &looked(pod).find(|found| found.name() == container).unwrap(),
            )
        };
        assert_eq!(place(&pod(), "app").as_deref(), Some("/proc/1/root"));
        assert_eq!(place(&pod(), "worker"), None);
        for field in ["shareProcessNamespace", "hostPID"] {
            let mut shared = pod();
            shared["spec"][field] = json!(true);
            assert_eq!(place(&shared, "app"), None, "{field}");
        }
    }

    #[test]
    fn every_container_is_offered_with_whether_it_runs_and_the_annotated_one_first_asked() {
        let mut value = pod();
        let offer = offered(&value).unwrap();
        let named: Vec<_> = offer
            .containers
            .iter()
            .map(|container| (container.name.as_str(), container.steady))
            .collect();
        assert_eq!(
            named,
            [("app", true), ("worker", false), ("migrate", false)]
        );
        assert_eq!(offer.default, "app");

        value["metadata"]["annotations"][DEFAULT_CONTAINER] = json!("worker");
        assert_eq!(offered(&value).unwrap().default, "worker");
    }

    #[test]
    fn a_pod_whose_kubelet_would_never_start_one_is_refused() {
        let refused = |pointer: &str, value: Value| {
            let mut pod = pod();
            let (at, field) = pointer.rsplit_once('/').unwrap();
            pod.pointer_mut(at).unwrap()[field] = value;
            offered(&pod).unwrap_err().code
        };
        assert_eq!(
            refused("/status/phase", json!("Succeeded")),
            ErrorCode::ShellPodNotRunning
        );
        assert_eq!(
            refused("/spec/nodeName", Value::Null),
            ErrorCode::ShellPodNotRunning
        );
        assert_eq!(
            refused("/spec/os", json!({ "name": "windows" })),
            ErrorCode::DebugUnsupportedPod
        );
        assert_eq!(
            refused("/spec/nodeSelector", json!({ OS: "windows" })),
            ErrorCode::DebugUnsupportedPod
        );
        let mut pod = pod();
        pod["metadata"]["annotations"][MIRROR] = json!("5f3c");
        assert_eq!(
            offered(&pod).unwrap_err().code,
            ErrorCode::DebugUnsupportedPod
        );
    }

    #[test]
    fn its_kubectl_line_hands_the_rights_over_and_only_for_a_container_that_runs() {
        let target = pods("kind-a".to_owned(), "ns".to_owned(), "web-1".to_owned()).unwrap();
        let line = |container: &str, rights: DebugRights| {
            let pod = pod();
            let found = looked(&pod)
                .find(|found| found.name() == container)
                .unwrap();
            let made = made(&pod, container, rights);
            kubectl_line(&target, &found, "busybox:1.37", &made).unwrap()
        };
        assert_eq!(
            line("app", DebugRights::Root).as_deref(),
            Some(
                r#"kubectl --context kind-a debug -it web-1 --image busybox:1.37 --target app --profile baseline -n ns --custom=<(printf '%s' '{"securityContext":{"capabilities":{"add":["SYS_PTRACE"]},"runAsGroup":0,"runAsNonRoot":false,"runAsUser":0}}') -- sh"#
            )
        );
        assert_eq!(line("worker", DebugRights::Same), None);
    }
}
