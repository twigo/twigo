//! A debug container on kind's own node: beside a container that has no
//! shell, whose files it reads as the user that container runs as; in place
//! of one that does not run, with its variables; as its kubectl line adds it;
//! and for a role that may not.

use std::time::Duration;

use k8s_openapi::api::core::v1::{Node, Pod};
use k8s_openapi::api::rbac::v1::Role;
use kube::Api;
use kube::api::LogParams;
use serde_json::{Value, json};
use twigo_ipc::{
    DebugRights, ErrorCode, OperationEvent, PlanRequest, ShellEnd, ShellEvent, ShellTarget,
};

use super::shell::{helper, image};
use super::streams::{opened, typed};
use super::{Cluster, as_account, core, create, eventually, fed_in, plan, run};

/// An image with no shell, whose one file is `/pause`.
const PAUSE: &str = "registry.k8s.io/pause:3.10";

/// Says who the shell is and whether it reads the other container's files,
/// in bash's own words: the image holds no `id` and no `ls`.
const WHO: &str = "[ -r /proc/1/root/pause ] && echo \"IT-IS-$UID-${GROUPS[0]}\"\n";
const IT_IS: &str = "IT-IS-4321-1234";

struct Setting {
    cluster: Cluster,
    namespace: String,
    pods: Api<Pod>,
    node: Node,
    image: String,
}

/// A pod with `app`, which has no shell, runs as a user of its own and may
/// do nothing, and `broken`, which ends as it starts.
async fn setting(name: &str) -> Setting {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace(name).await;
    let node = Api::<Node>::all(cluster.admin.clone())
        .get(&format!(
            "{}-control-plane",
            cluster
                .context
                .strip_prefix("kind-")
                .expect("a kind cluster, whose node runs real pods")
        ))
        .await
        .unwrap();
    let helper = helper(&node);
    let pods = Api::<Pod>::namespaced(cluster.admin.clone(), &namespace);
    create(
        &pods,
        json!({
            "metadata": { "name": "web" },
            "spec": {
                "nodeName": node.metadata.name,
                "terminationGracePeriodSeconds": 0,
                "containers": [
                    {
                        "name": "app",
                        "image": PAUSE,
                        "securityContext": {
                            "runAsUser": 4321,
                            "runAsGroup": 1234,
                            "readOnlyRootFilesystem": true,
                            "allowPrivilegeEscalation": false,
                            "capabilities": { "drop": ["ALL"] },
                        },
                    },
                    {
                        "name": "broken",
                        "image": helper,
                        "command": ["sh", "-c", "exit 1"],
                        "env": [{ "name": "MODE", "value": "slow" }],
                    },
                ],
            },
        }),
    )
    .await;
    eventually("app runs and broken has ended", || async {
        let pod = serde_json::to_value(pods.get("web").await.unwrap()).unwrap();
        let state = |name: &str| status(&pod, "containerStatuses", name)["state"].clone();
        state("app")["running"].is_object()
            && state("broken").is_object()
            && !state("broken")["running"].is_object()
    })
    .await;
    Setting {
        cluster,
        namespace,
        pods,
        node,
        image: helper,
    }
}

fn status<'a>(pod: &'a Value, list: &str, name: &str) -> &'a Value {
    pod["status"][list]
        .as_array()
        .into_iter()
        .flatten()
        .find(|status| status["name"] == name)
        .unwrap_or(&Value::Null)
}

impl Setting {
    fn request(&self, space: &str, container: &str) -> PlanRequest {
        self.with(space, container, DebugRights::Same)
    }

    fn with(&self, space: &str, container: &str, rights: DebugRights) -> PlanRequest {
        PlanRequest::Debug {
            target: ShellTarget {
                space: space.to_owned(),
                namespace: self.namespace.clone(),
                pod: "web".to_owned(),
                container: container.to_owned(),
            },
            image: self.image.clone(),
            rights,
        }
    }

    async fn pod(&self) -> Value {
        serde_json::to_value(self.pods.get("web").await.unwrap()).unwrap()
    }

    async fn ends(&self, container: &str) {
        eventually("the debug container ends", || async {
            status(&self.pod().await, "ephemeralContainerStatuses", container)["state"]["terminated"]
                .is_object()
        })
        .await;
    }
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_debug_container_reads_the_files_of_a_container_with_no_shell_and_ends_with_its_tab() {
    let setting = setting("debug-running").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &setting.cluster).await;
    let window = windows.open("main");
    let request = setting.request(&setting.cluster.context, "app");
    let (id, debug, told) = opened(&core, &window, request).await;
    let debug = debug.expect("a debug session");
    assert_eq!(debug.files.as_deref(), Some("/proc/1/root"));
    assert!(told.lock().unwrap().events.contains(&ShellEvent::Running));

    typed(&window, id, WHO).await;
    eventually(
        "the shell reads the container's files as its user",
        || async { told.lock().unwrap().printed(IT_IS) },
    )
    .await;

    tokio::time::sleep(Duration::from_secs(32)).await;
    assert_eq!(told.lock().unwrap().ended(), None, "it is held past 30 s");

    window.shell_close(id).unwrap();
    setting.ends(&debug.container).await;

    let request = setting.with(&setting.cluster.context, "app", DebugRights::Root);
    let (root, _, told) = opened(&core, &window, request).await;
    typed(&window, root, WHO).await;
    eventually("root reads the container's files", || async {
        told.lock().unwrap().printed("IT-IS-0-0")
    })
    .await;
    window.shell_close(root).unwrap();

    let log = LogParams {
        container: Some(debug.container),
        ..LogParams::default()
    };
    assert_eq!(setting.pods.logs("web", &log).await.unwrap(), "");
    setting.cluster.delete(&setting.namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_debug_container_nobody_took_hold_of_ends_by_itself() {
    let mut setting = setting("debug-unheld").await;
    setting.image = image(&setting.node, "docker.io/kindest/kindnetd:");
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &setting.cluster).await;
    let window = windows.open("main");
    let request = setting.request(&setting.cluster.context, "app");
    let planned = plan(&core, &window, request).await.unwrap();
    let told = run(&core, &window, &planned, None).await.unwrap();
    let Some(OperationEvent::Session {
        id,
        debug: Some(debug),
        ..
    }) = told.last()
    else {
        panic!("{told:?}");
    };
    window.shell_close(*id).unwrap();
    eventually("the debug container runs", || async {
        status(
            &setting.pod().await,
            "ephemeralContainerStatuses",
            &debug.container,
        )["state"]["running"]
            .is_object()
    })
    .await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    setting.ends(&debug.container).await;
    setting.cluster.delete(&setting.namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_container_that_does_not_run_gives_its_variables_and_an_image_with_no_shell_says_so() {
    let setting = setting("debug-broken").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &setting.cluster).await;
    let window = windows.open("main");
    let space = &setting.cluster.context;
    let (id, debug, told) = opened(&core, &window, setting.request(space, "broken")).await;
    assert_eq!(debug.unwrap().files, None);
    typed(&window, id, "echo MODE-$MODE\n").await;
    eventually("the shell answers", || async {
        told.lock().unwrap().printed("MODE-slow")
    })
    .await;
    window.shell_close(id).unwrap();

    let PlanRequest::Debug { target, rights, .. } = setting.request(space, "app") else {
        unreachable!();
    };
    let request = PlanRequest::Debug {
        target,
        image: PAUSE.to_owned(),
        rights,
    };
    let (_, _, told) = opened(&core, &window, request).await;
    let ended = told.lock().unwrap().ended();
    assert!(matches!(ended, Some(ShellEnd::NoShell { .. })), "{ended:?}");
    setting.cluster.delete(&setting.namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn its_kubectl_line_adds_one_with_the_same_rights() {
    let setting = setting("debug-kubectl").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, kubeconfig) = core(dir.path(), &setting.cluster).await;
    let window = windows.open("main");
    let request = setting.request(&setting.cluster.context, "app");
    let planned = plan(&core, &window, request).await.unwrap();
    fed_in("bash", &planned, &kubeconfig, "");

    run(&core, &window, &planned, None).await.unwrap();
    let pod = setting.pod().await;
    let added = pod["spec"]["ephemeralContainers"].as_array().unwrap();
    let [kubectl, ours] = &added[..] else {
        panic!("{added:?}");
    };
    for field in ["securityContext", "targetContainerName", "image"] {
        assert_eq!(kubectl[field], ours[field], "{field}");
    }
    setting.cluster.delete(&setting.namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_role_that_may_open_a_shell_and_not_add_a_container_is_refused_by_the_server() {
    let setting = setting("debug-role").await;
    create(
        &Api::<Role>::namespaced(setting.cluster.admin.clone(), &setting.namespace),
        json!({
            "metadata": { "name": "shells" },
            "rules": [
                { "apiGroups": [""], "resources": ["pods"], "verbs": ["get", "list", "watch"] },
                { "apiGroups": [""], "resources": ["pods/exec", "pods/attach"], "verbs": ["get", "create"] },
            ],
        }),
    )
    .await;
    let (_dir, core, windows, space) = as_account(
        &setting.cluster,
        &setting.namespace,
        "shells",
        json!({ "kind": "Role", "name": "shells" }),
    )
    .await;
    let window = windows.open("main");
    let planned = plan(&core, &window, setting.request(&space, "app"))
        .await
        .unwrap();
    let told = run(&core, &window, &planned, None).await.unwrap();
    let Some(OperationEvent::Failed { error, .. }) = told.last() else {
        panic!("{told:?}");
    };
    assert_eq!(error.code, ErrorCode::ServerForbidden);
    assert!(setting.pod().await["spec"]["ephemeralContainers"].is_null());
    setting.cluster.delete(&setting.namespace).await;
}
