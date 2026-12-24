//! A shell, an attach and a port-forward as a person whose role grants only
//! some of the verbs they need: the API server of each release authorizes
//! Twigo's WebSocket upgrade as `get` and, from 1.35, as `create` too, and the
//! refusal says which verb is missing, as the access review does before it
//! (ARCHITECTURE 6.3).

use std::sync::{Arc, Mutex};

use k8s_openapi::api::core::v1::{Node, Pod};
use k8s_openapi::api::rbac::v1::Role;
use kube::Api;
use kube::api::{Patch, PatchParams};
use serde_json::json;
use tokio::io::AsyncWriteExt;
use twigo_core::{Core, Started, Window, Windows};
use twigo_ipc::{
    Access, AccessQuery, DebugSession, ErrorCode, ForwardStarted, ForwardState, ForwardTarget, Gvr,
    OpenShell, OperationEvent, PlanRequest, ShellEnd, ShellEvent, ShellInput, ShellKind,
    ShellMessage, ShellTarget, StartForward, SubscriptionId,
};

use super::shell::{helper, running};
use super::{Cluster, as_account, create, eventually, plan, run};

const ROLES: [&[&str]; 3] = [&["create"], &["get"], &["get", "create"]];

async fn needs_create(cluster: &Cluster) -> bool {
    let info = cluster.admin.apiserver_version().await.unwrap();
    info.minor.trim_end_matches('+').parse::<u32>().unwrap() >= 35
}

fn refusal(granted: &[&str], needs_create: bool) -> Option<ErrorCode> {
    if !granted.contains(&"get") {
        Some(ErrorCode::StreamGetRefused)
    } else if needs_create && !granted.contains(&"create") {
        Some(ErrorCode::StreamCreateRefused)
    } else {
        None
    }
}

fn rules(granted: &[&str]) -> serde_json::Value {
    json!([
        { "apiGroups": [""], "resources": ["pods"], "verbs": ["get", "list", "watch"] },
        {
            "apiGroups": [""],
            "resources": ["pods/exec", "pods/attach", "pods/portforward"],
            "verbs": granted,
        },
    ])
}

async fn account(
    cluster: &Cluster,
    namespace: &str,
    granted: &[&str],
) -> (tempfile::TempDir, Started, Windows, String) {
    let name = format!("viewer-{}", granted.join("-"));
    create(
        &Api::<Role>::namespaced(cluster.admin.clone(), namespace),
        json!({ "metadata": { "name": name }, "rules": rules(granted) }),
    )
    .await;
    as_account(
        cluster,
        namespace,
        &name,
        json!({ "kind": "Role", "name": name }),
    )
    .await
}

#[derive(Default)]
pub(super) struct Told {
    pub(super) events: Vec<ShellEvent>,
    output: Vec<u8>,
}

impl Told {
    pub(super) fn ended(&self) -> Option<ShellEnd> {
        self.events.iter().find_map(|event| match event {
            ShellEvent::Ended { end } => Some(end.clone()),
            _ => None,
        })
    }

    fn running(&self) -> bool {
        self.events.contains(&ShellEvent::Running)
    }

    pub(super) fn printed(&self, wanted: &str) -> bool {
        String::from_utf8_lossy(&self.output).contains(wanted)
    }
}

pub(super) async fn typed(window: &Window, id: SubscriptionId, line: &str) {
    let data = line.as_bytes().to_vec();
    window.shell_input(ShellInput { id, data }).await.unwrap();
}

/// A session that runs or has ended, and the debug container it runs in.
pub(super) async fn opened(
    core: &Core,
    window: &Window,
    request: PlanRequest,
) -> (SubscriptionId, Option<DebugSession>, Arc<Mutex<Told>>) {
    let planned = plan(core, window, request).await.unwrap();
    let (id, debug) = run(core, window, &planned, None)
        .await
        .unwrap()
        .into_iter()
        .find_map(|event| match event {
            OperationEvent::Session { id, debug, .. } => Some((id, debug)),
            _ => None,
        })
        .expect("the run parks a session");
    let told: Arc<Mutex<Told>> = Arc::default();
    let sent = Arc::clone(&told);
    window
        .shell_open(
            OpenShell {
                id,
                cols: 80,
                rows: 24,
            },
            move |frame| {
                let mut told = sent.lock().unwrap();
                match frame {
                    ShellMessage::Event(event) => told.events.push(event),
                    ShellMessage::Output(bytes) => told.output.extend_from_slice(&bytes),
                }
                true
            },
        )
        .await
        .unwrap();
    eventually("the session runs or ends", || async {
        let told = told.lock().unwrap();
        told.running() || told.ended().is_some()
    })
    .await;
    (id, debug, told)
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_shell_and_an_attach_say_which_verb_a_role_lacks_where_the_server_refuses() {
    let cluster = Cluster::connect().await;
    let needs_create = needs_create(&cluster).await;
    let namespace = cluster.namespace("streams").await;
    let node = format!(
        "{}-control-plane",
        cluster
            .context
            .strip_prefix("kind-")
            .expect("a kind cluster, whose node runs real pods")
    );
    let image = helper(
        &Api::<Node>::all(cluster.admin.clone())
            .get(&node)
            .await
            .unwrap(),
    );
    running(
        &Api::<Pod>::namespaced(cluster.admin.clone(), &namespace),
        "tools",
        &node,
        &image,
        "coproc S { read; }; for i in {1..600}; do echo tick; read -t 1 -u \"${S[0]}\"; done",
    )
    .await;

    for granted in ROLES {
        let (_dir, core, windows, space) = account(&cluster, &namespace, granted).await;
        let window = windows.open("main");
        let yes = |verb: &str| granted.contains(&verb);

        let checks = ["get", "create"]
            .iter()
            .flat_map(|verb| {
                ["exec", "attach", "portforward"].map(|subresource| Access {
                    verb: (*verb).to_owned(),
                    group: String::new(),
                    resource: "pods".to_owned(),
                    subresource: Some(subresource.to_owned()),
                    name: Some("tools".to_owned()),
                })
            })
            .collect();
        let answers = core
            .access_review(AccessQuery {
                space: space.clone(),
                namespace: Some(namespace.clone()),
                checks,
            })
            .await
            .unwrap();
        let (get, create) = (yes("get"), yes("create"));
        assert_eq!(
            answers,
            [get, get, get, create, create, create],
            "{granted:?}"
        );

        let target = ShellTarget {
            space,
            namespace: namespace.clone(),
            pod: "tools".to_owned(),
            container: "app".to_owned(),
        };
        let refused = refusal(granted, needs_create);
        for kind in [ShellKind::Shell, ShellKind::Attach] {
            let request = PlanRequest::Shell {
                target: target.clone(),
                kind,
            };
            let (id, _, told) = opened(&core, &window, request).await;
            let ended = told.lock().unwrap().ended();
            match refused {
                Some(code) => {
                    let Some(ShellEnd::Failed { error }) = ended else {
                        panic!("{granted:?} {kind:?}: {:?}", told.lock().unwrap().events);
                    };
                    assert_eq!(error.code, code, "{granted:?} {kind:?}");
                    assert_eq!(
                        error.server.as_ref().map(|server| server.reason.as_str()),
                        Some("Forbidden"),
                        "{granted:?} {kind:?}"
                    );
                }
                None => {
                    assert_eq!(ended, None, "{granted:?} {kind:?}");
                    let wanted = if kind == ShellKind::Shell {
                        typed(&window, id, "echo PICKED-$0\n").await;
                        "PICKED-bash"
                    } else {
                        "tick"
                    };
                    eventually("the process answers", || async {
                        told.lock().unwrap().printed(wanted)
                    })
                    .await;
                    window.shell_close(id).unwrap();
                }
            }
        }
    }
    cluster.delete(&namespace).await;
}

const COREDNS: &str = "registry.k8s.io/coredns/coredns:";
const COREFILE: &str = ".:5353 {\n    health :8080\n    whoami\n}\n";

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_forward_says_which_verb_a_role_lacks_where_the_server_refuses() {
    let cluster = Cluster::connect().await;
    let needs_create = needs_create(&cluster).await;
    let namespace = cluster.namespace("forwards").await;
    let node = format!(
        "{}-control-plane",
        cluster
            .context
            .strip_prefix("kind-")
            .expect("a kind cluster, whose node runs real pods")
    );
    let image = Api::<Node>::all(cluster.admin.clone())
        .get(&node)
        .await
        .unwrap()
        .status
        .and_then(|status| status.images)
        .into_iter()
        .flatten()
        .flat_map(|image| image.names.into_iter().flatten())
        .find(|name| name.starts_with(COREDNS))
        .unwrap_or_else(|| panic!("{node} holds no {COREDNS}*"));
    create(
        &Api::<k8s_openapi::api::core::v1::ConfigMap>::namespaced(
            cluster.admin.clone(),
            &namespace,
        ),
        json!({
            "metadata": { "name": "corefile" },
            "data": { "Corefile": COREFILE },
        }),
    )
    .await;
    let pods = Api::<Pod>::namespaced(cluster.admin.clone(), &namespace);
    create(
        &pods,
        json!({
            "metadata": { "name": "dns" },
            "spec": {
                "nodeName": node,
                "terminationGracePeriodSeconds": 0,
                "containers": [{
                    "name": "dns",
                    "image": image,
                    "imagePullPolicy": "Never",
                    "args": ["-conf", "/etc/coredns/Corefile"],
                    "ports": [{ "name": "web", "containerPort": 8080 }],
                    "readinessProbe": { "httpGet": { "path": "/health", "port": 8080 } },
                    "volumeMounts": [{ "name": "corefile", "mountPath": "/etc/coredns" }],
                }],
                "volumes": [{ "name": "corefile", "configMap": { "name": "corefile" } }],
            },
        }),
    )
    .await;
    eventually("the pod is ready", || async {
        pods.get("dns").await.unwrap().status.is_some_and(|status| {
            status
                .conditions
                .into_iter()
                .flatten()
                .any(|condition| condition.type_ == "Ready" && condition.status == "True")
        })
    })
    .await;

    for granted in ROLES {
        let (_dir, core, windows, space) = account(&cluster, &namespace, granted).await;
        let window = windows.open("poll");
        let local = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let started = match core
            .forward_start(StartForward {
                target: ForwardTarget {
                    space,
                    gvr: Gvr {
                        group: String::new(),
                        version: "v1".to_owned(),
                        resource: "pods".to_owned(),
                    },
                    namespace: namespace.clone(),
                    name: "dns".to_owned(),
                },
                port: 8080,
                local: Some(local),
            })
            .await
            .unwrap()
        {
            ForwardStarted::Started { forward } => *forward,
            ForwardStarted::Busy { local, why, .. } => panic!("port {local} is busy: {why:?}"),
        };
        let state = || {
            core.follow_forwards(&window, |_| false)
                .into_iter()
                .find(|forward| forward.id == started.id)
                .expect("the forward is listed")
                .state
        };
        let refused = refusal(granted, needs_create);
        eventually("the forward settles", || async {
            !matches!(state(), ForwardState::Starting)
        })
        .await;
        match (refused, state()) {
            (None, ForwardState::Ready) => {}
            (Some(code), ForwardState::Failed { error }) => {
                assert_eq!(error.code, code, "{granted:?}");
            }
            (refused, state) => panic!("{granted:?}: {refused:?} but {state:?}"),
        }
        if refused.is_some() {
            continue;
        }
        for left in [&["get"][..], &["create"]] {
            let Some(code) = refusal(left, needs_create) else {
                continue;
            };
            Api::<Role>::namespaced(cluster.admin.clone(), &namespace)
                .patch(
                    &format!("viewer-{}", granted.join("-")),
                    &PatchParams::default(),
                    &Patch::Merge(json!({ "rules": rules(left) })),
                )
                .await
                .unwrap();
            let client = Mutex::new(None);
            eventually("the forward reconnects, saying what is missing", || async {
                let mut connected = tokio::net::TcpStream::connect(("127.0.0.1", local))
                    .await
                    .unwrap();
                connected.write_all(b"x").await.unwrap();
                *client.lock().unwrap() = Some(connected);
                matches!(state(), ForwardState::Reconnecting { reason } if reason.code == code)
            })
            .await;
        }
    }
    cluster.delete(&namespace).await;
}
