//! Open objects against a kind or kwok cluster: their batches wait for their
//! acks, they follow an edit and their events, they hold their events'
//! upstream and what their describer needs only while a view shows them,
//! they say why events or a need cannot be listed, and a deleted object
//! keeps no owners; a Deployment's tree goes down to its pods and follows a
//! scale; and a list sends its field selector to the server.
//!
//! TWIGO_TEST_KUBECONFIG=… cargo test -p twigo-core --features live --test live objects:: -- --ignored

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::authentication::v1::TokenRequest;
use k8s_openapi::api::core::v1::{ConfigMap, Namespace, Node, Pod, ServiceAccount};
use k8s_openapi::api::rbac::v1::{Role, RoleBinding};
use kube::Api;
use kube::api::{ApiResource, DeleteParams, DynamicObject, Patch, PatchParams, PostParams};
use kube::config::Kubeconfig;
use serde_json::json;
use tokio::sync::{mpsc, watch};
use twigo_core::testing::TestCore;
use twigo_core::{Core, Started, Window};
use twigo_env::{ShellEnv, Status};
use twigo_ipc::{
    Ack, Block, ErrorCode, EventList, Gvr, History, ObjectBatch, ObjectParts, ObjectQuery,
    OpenObject, ResourceRef, RowHealth, SetParts, SubscriptionId, Tree, Value, ViewState,
    WorkloadRef,
};
use twigo_kube::testing::unique;

const WAIT: Duration = Duration::from_secs(30);

/// The test cluster: its kubeconfig, its context and an admin client.
struct Cluster {
    path: PathBuf,
    kubeconfig: Kubeconfig,
    context: String,
    admin: kube::Client,
}

impl Cluster {
    async fn connect() -> Self {
        let twigo_kube::testing::Cluster {
            path,
            kubeconfig,
            context,
            config,
            ..
        } = twigo_kube::testing::cluster().await;
        let admin = kube::Client::try_from(config).unwrap();
        Cluster {
            path,
            kubeconfig,
            context,
            admin,
        }
    }

    async fn namespace(&self, prefix: &str) -> String {
        let namespace = format!("core-objects-{prefix}-{}", unique());
        Api::<Namespace>::all(self.admin.clone())
            .create(
                &PostParams::default(),
                &serde_json::from_value(json!({ "metadata": { "name": namespace } })).unwrap(),
            )
            .await
            .unwrap();
        namespace
    }

    async fn delete(&self, namespace: &str) {
        Api::<Namespace>::all(self.admin.clone())
            .delete(namespace, &DeleteParams::default())
            .await
            .unwrap();
    }

    /// A pod on a kwok node, its owner references `owners`; its uid.
    async fn pod(&self, namespace: &str, owners: serde_json::Value) -> String {
        let pod: Pod = serde_json::from_value(json!({
            "metadata": { "name": "p1", "ownerReferences": owners },
            "spec": { "nodeName": "kwok-node-0", "containers": [{ "name": "app", "image": "fake" }] },
        }))
        .unwrap();
        Api::<Pod>::namespaced(self.admin.clone(), namespace)
            .create(&PostParams::default(), &pod)
            .await
            .unwrap()
            .metadata
            .uid
            .unwrap()
    }

    /// A kubeconfig in `dir` for a service account of `namespace` that may
    /// get, list and watch the core `resources` there and nothing else; and
    /// its context.
    async fn reader(&self, namespace: &str, dir: &Path, resources: &[&str]) -> (PathBuf, String) {
        self.reader_of(namespace, dir, "", resources).await
    }

    /// [`Cluster::reader`] of `resources` in `group`.
    async fn reader_of(
        &self,
        namespace: &str,
        dir: &Path,
        group: &str,
        resources: &[&str],
    ) -> (PathBuf, String) {
        let accounts = Api::<ServiceAccount>::namespaced(self.admin.clone(), namespace);
        accounts
            .create(
                &PostParams::default(),
                &serde_json::from_value(json!({ "metadata": { "name": "reader" } })).unwrap(),
            )
            .await
            .unwrap();
        let role: Role = serde_json::from_value(json!({
            "metadata": { "name": "pods" },
            "rules": [{ "apiGroups": [group], "resources": resources, "verbs": ["get", "list", "watch"] }],
        }))
        .unwrap();
        Api::<Role>::namespaced(self.admin.clone(), namespace)
            .create(&PostParams::default(), &role)
            .await
            .unwrap();
        let binding: RoleBinding = serde_json::from_value(json!({
            "metadata": { "name": "reader-pods" },
            "roleRef": { "apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": "pods" },
            "subjects": [{ "kind": "ServiceAccount", "name": "reader", "namespace": namespace }],
        }))
        .unwrap();
        Api::<RoleBinding>::namespaced(self.admin.clone(), namespace)
            .create(&PostParams::default(), &binding)
            .await
            .unwrap();
        let request: TokenRequest =
            serde_json::from_value(json!({ "spec": { "audiences": [] } })).unwrap();
        let token = accounts
            .create_token_request("reader", &PostParams::default(), &request)
            .await
            .unwrap()
            .status
            .unwrap()
            .token;
        let cluster = self.kubeconfig.clusters[0]
            .cluster
            .clone()
            .expect("the test cluster");
        let context = "kind-pod-reader".to_owned();
        let kubeconfig = json!({
            "apiVersion": "v1",
            "kind": "Config",
            "clusters": [{ "name": "test", "cluster": {
                "server": cluster.server,
                "certificate-authority-data": cluster.certificate_authority_data,
            } }],
            "users": [{ "name": "reader", "user": { "token": token } }],
            "contexts": [{ "name": context, "context": { "cluster": "test", "user": "reader" } }],
            "current-context": context,
        });
        let path = dir.join("reader.kubeconfig");
        std::fs::write(&path, kubeconfig.to_string()).unwrap();
        (path, context)
    }
}

/// A core that reads only `kubeconfig`, with a space for `context`.
fn core(dir: &Path, kubeconfig: &Path, context: &str) -> (Started, Arc<Window>, String) {
    let (core, windows) = TestCore::new(dir).core();
    let space = core.state().open_space(context).id;
    let (_status, followed) = watch::channel(Status::Resolved(Arc::new(ShellEnv::from_iter(
        std::iter::empty::<(OsString, OsString)>(),
    ))));
    let kubeconfig = kubeconfig.to_owned();
    let core = core.start_for_tests(followed, Some(kubeconfig));
    (core, windows.open("main"), space)
}

struct Opened {
    window: Arc<Window>,
    id: SubscriptionId,
    batches: mpsc::UnboundedReceiver<ObjectBatch>,
}

impl Opened {
    async fn pod(
        core: &Core,
        window: &Arc<Window>,
        space: String,
        namespace: &str,
        parts: ObjectParts,
    ) -> Self {
        Self::open(core, window, space, "pods", namespace, "p1", parts).await
    }

    async fn open(
        core: &Core,
        window: &Arc<Window>,
        space: String,
        resource: &str,
        namespace: &str,
        name: &str,
        parts: ObjectParts,
    ) -> Self {
        Self::open_in(core, window, space, "", resource, namespace, name, parts).await
    }

    #[expect(clippy::too_many_arguments, reason = "a test's helper names each part")]
    async fn open_in(
        core: &Core,
        window: &Arc<Window>,
        space: String,
        group: &str,
        resource: &str,
        namespace: &str,
        name: &str,
        parts: ObjectParts,
    ) -> Self {
        let (sender, batches) = mpsc::unbounded_channel();
        let object = ObjectQuery {
            space,
            gvr: Gvr {
                group: group.to_owned(),
                version: "v1".to_owned(),
                resource: resource.to_owned(),
            },
            namespaced: true,
            namespace: Some(namespace.to_owned()),
            name: name.to_owned(),
        };
        let id = core
            .object_open(window, OpenObject { object, parts }, move |batch| {
                sender.send(batch).is_ok()
            })
            .await
            .unwrap();
        Opened {
            window: Arc::clone(window),
            id,
            batches,
        }
    }

    /// The next batch, acknowledged.
    async fn next(&mut self) -> ObjectBatch {
        let batch = tokio::time::timeout(WAIT, self.batches.recv())
            .await
            .expect("a batch within 30 s")
            .expect("the object is open");
        let ack = Ack {
            id: self.id,
            seq: batch.seq,
        };
        self.window.object_ack(ack).unwrap();
        batch
    }

    fn ack_arrived(&mut self) {
        while let Ok(batch) = self.batches.try_recv() {
            let ack = Ack {
                id: self.id,
                seq: batch.seq,
            };
            self.window.object_ack(ack).unwrap();
        }
    }

    /// Batches until one passes `wanted`, within 30 s.
    async fn until(&mut self, wanted: impl Fn(&ObjectBatch) -> bool) -> ObjectBatch {
        tokio::time::timeout(WAIT, async {
            loop {
                let batch = self.next().await;
                if wanted(&batch) {
                    return batch;
                }
            }
        })
        .await
        .expect("a wanted batch within 30 s")
    }
}

fn fields(batch: &ObjectBatch, label: &str) -> Option<Value> {
    batch
        .overview
        .as_ref()?
        .sections
        .iter()
        .find_map(|section| {
            section.blocks.iter().find_map(|block| match block {
                Block::Fields { fields } => fields
                    .iter()
                    .find(|field| field.label == label)
                    .map(|field| field.value.clone()),
                _ => None,
            })
        })
}

fn events(batch: &ObjectBatch) -> Option<&EventList> {
    batch
        .overview
        .as_ref()?
        .sections
        .iter()
        .find_map(|section| {
            section.blocks.iter().find_map(|block| match block {
                Block::Events(list) => Some(list),
                _ => None,
            })
        })
}

fn cell(batch: &ObjectBatch, section: &str, row: usize, column: &str) -> Option<String> {
    let section = batch
        .overview
        .as_ref()?
        .sections
        .iter()
        .find(|candidate| candidate.id == section)?;
    section.blocks.iter().find_map(|block| match block {
        Block::Table { columns, rows } => {
            let at = columns.iter().position(|name| name == column)?;
            match rows.get(row)?.cells.get(at)? {
                Value::Text { text } | Value::Code { text } | Value::Toned { text, .. } => {
                    Some(text.clone())
                }
                _ => None,
            }
        }
        _ => None,
    })
}

const OVERVIEW: ObjectParts = ObjectParts {
    overview: true,
    manifest: false,
    events: false,
    tree: false,
    usage: false,
    history: false,
};

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn an_open_object_follows_an_edit_and_its_events_while_they_are_shown() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("follow").await;
    let uid = cluster.pod(&namespace, json!([])).await;
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = core(dir.path(), &cluster.path, &cluster.context);
    let mut opened = Opened::pod(&core, &window, space, &namespace, OVERVIEW).await;

    let first = tokio::time::timeout(WAIT, opened.batches.recv())
        .await
        .unwrap()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        opened.batches.try_recv().is_err(),
        "no second batch before the first is acknowledged"
    );
    let id = opened.id;
    window.object_ack(Ack { id, seq: first.seq }).unwrap();
    opened
        .until(|batch| {
            fields(batch, "Name")
                == Some(Value::Text {
                    text: "p1".to_owned(),
                })
        })
        .await;
    assert_eq!(
        core.hub().subscribers("events"),
        1,
        "the overview shows events"
    );

    let api: Api<DynamicObject> = Api::namespaced_with(
        cluster.admin.clone(),
        &namespace,
        &ApiResource {
            group: "events.k8s.io".to_owned(),
            version: "v1".to_owned(),
            api_version: "events.k8s.io/v1".to_owned(),
            kind: "Event".to_owned(),
            plural: "events".to_owned(),
        },
    );
    let event: DynamicObject = serde_json::from_value(json!({
        "apiVersion": "events.k8s.io/v1",
        "kind": "Event",
        "metadata": { "name": "probed" },
        "eventTime": "2026-11-02T10:00:00.000000Z",
        "reportingController": "twigo.io/test",
        "reportingInstance": "test",
        "action": "Probe",
        "reason": "Probed",
        "type": "Normal",
        "note": "probed by the test",
        "regarding": { "apiVersion": "v1", "kind": "Pod", "namespace": namespace, "name": "p1", "uid": uid },
    }))
    .unwrap();
    api.create(&PostParams::default(), &event).await.unwrap();
    opened
        .until(|batch| {
            events(batch)
                .is_some_and(|list| list.listed && list.events.iter().any(|e| e.reason == "Probed"))
        })
        .await;

    let patch = json!({ "metadata": { "labels": { "edited": "yes" } } });
    Api::<Pod>::namespaced(cluster.admin.clone(), &namespace)
        .patch("p1", &PatchParams::default(), &Patch::Merge(&patch))
        .await
        .unwrap();
    opened
        .until(|batch| match fields(batch, "Labels") {
            Some(Value::Labels { labels }) => labels
                .iter()
                .any(|label| label.key == "edited" && label.value == "yes"),
            _ => false,
        })
        .await;

    window
        .object_set_parts(SetParts {
            id,
            parts: ObjectParts::default(),
        })
        .unwrap();
    let released = tokio::time::timeout(WAIT, async {
        while core.hub().subscribers("events") > 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(
        released.is_ok(),
        "the events' upstream is let go once hidden"
    );

    window.object_close(id).unwrap();
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn events_that_may_not_be_listed_say_why() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("forbidden").await;
    cluster.pod(&namespace, json!([])).await;
    let dir = tempfile::tempdir().unwrap();
    let (kubeconfig, context) = cluster.reader(&namespace, dir.path(), &["pods"]).await;
    let (core, window, space) = core(dir.path(), &kubeconfig, &context);
    let mut opened = Opened::pod(&core, &window, space, &namespace, OVERVIEW).await;
    let batch = opened
        .until(|batch| events(batch).is_some_and(|list| list.unavailable.is_some()))
        .await;
    let reason = events(&batch).and_then(|list| list.unavailable.clone());
    assert!(
        reason
            .as_ref()
            .is_some_and(|why| why.code == twigo_ipc::ErrorCode::ServerForbidden),
        "{reason:?}"
    );
    assert!(
        events(&batch).is_some_and(|list| !list.listed),
        "events that cannot be listed were never listed"
    );
    assert!(batch.exists, "the pod itself may be read");
    window.object_close(opened.id).unwrap();
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_deleted_object_keeps_no_owners() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("deleted").await;
    let owner: ConfigMap =
        serde_json::from_value(json!({ "metadata": { "name": "owner" } })).unwrap();
    let owner = Api::<ConfigMap>::namespaced(cluster.admin.clone(), &namespace)
        .create(&PostParams::default(), &owner)
        .await
        .unwrap();
    let owners = json!([{
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "name": "owner",
        "uid": owner.metadata.uid,
    }]);
    cluster.pod(&namespace, owners).await;
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = core(dir.path(), &cluster.path, &cluster.context);
    let parts = ObjectParts {
        tree: true,
        ..OVERVIEW
    };
    let mut opened = Opened::pod(&core, &window, space, &namespace, parts).await;
    opened
        .until(|batch| {
            batch
                .tree
                .as_ref()
                .is_some_and(|tree| tree.owners.len() == 1)
        })
        .await;
    Api::<Pod>::namespaced(cluster.admin.clone(), &namespace)
        .delete("p1", &DeleteParams::default().grace_period(0))
        .await
        .unwrap();
    let gone = opened
        .until(|batch| !batch.exists && batch.status == ViewState::Ready)
        .await;
    assert_eq!(gone.tree, Some(Tree::default()));
    window.object_close(opened.id).unwrap();
    cluster.delete(&namespace).await;
}

/// Each object of the tree: its kind, its health and its word, without its name, which the
/// controllers make.
fn states(tree: &Tree) -> Vec<(&str, Option<RowHealth>, Option<&str>)> {
    tree.owned
        .iter()
        .map(|owned| {
            (
                owned.target.kind.as_str(),
                owned.health,
                owned.status.as_deref(),
            )
        })
        .collect()
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_deployments_tree_goes_down_to_its_pods_and_follows_a_scale_up_and_down() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("tree").await;
    let deployments = Api::<Deployment>::namespaced(cluster.admin.clone(), &namespace);
    let web: Deployment = serde_json::from_value(json!({
        "metadata": { "name": "web" },
        "spec": {
            "replicas": 2,
            "selector": { "matchLabels": { "app": "web" } },
            "template": {
                "metadata": { "labels": { "app": "web" } },
                "spec": {
                    "nodeSelector": { "type": "kwok" },
                    "tolerations": [{ "key": "kwok.x-k8s.io/node", "operator": "Exists" }],
                    "containers": [{ "name": "app", "image": "fake" }],
                },
            },
        },
    }))
    .unwrap();
    deployments
        .create(&PostParams::default(), &web)
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = core(dir.path(), &cluster.path, &cluster.context);
    let parts = ObjectParts {
        tree: true,
        ..OVERVIEW
    };
    let mut opened = Opened::open_in(
        &core,
        &window,
        space,
        "apps",
        "deployments",
        &namespace,
        "web",
        parts,
    )
    .await;

    for (replicas, word) in [(2, "2/2"), (3, "3/3"), (1, "1/1")] {
        let scale = json!({ "spec": { "replicas": replicas } });
        deployments
            .patch("web", &PatchParams::default(), &Patch::Merge(&scale))
            .await
            .unwrap();
        let healthy = Some(RowHealth::Healthy);
        let mut wanted = vec![("ReplicaSet", healthy, Some(word))];
        wanted.resize(1 + replicas, ("Pod", healthy, Some("Running")));
        opened
            .until(|batch| {
                batch.tree.as_ref().is_some_and(|tree| {
                    tree.listed && tree.unavailable.is_empty() && states(tree) == wanted
                })
            })
            .await;
    }
    window.object_close(opened.id).unwrap();
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_describer_follows_the_objects_it_needs_while_the_overview_is_shown() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("needs").await;
    let service: DynamicObject = serde_json::from_value(json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": { "name": "web" },
        "spec": { "ports": [{ "name": "http", "port": 80, "targetPort": 8080 }] },
    }))
    .unwrap();
    let services: Api<DynamicObject> = Api::namespaced_with(
        cluster.admin.clone(),
        &namespace,
        &ApiResource::erase::<k8s_openapi::api::core::v1::Service>(&()),
    );
    services
        .create(&PostParams::default(), &service)
        .await
        .unwrap();
    let slices: Api<DynamicObject> = Api::namespaced_with(
        cluster.admin.clone(),
        &namespace,
        &ApiResource {
            group: "discovery.k8s.io".to_owned(),
            version: "v1".to_owned(),
            api_version: "discovery.k8s.io/v1".to_owned(),
            kind: "EndpointSlice".to_owned(),
            plural: "endpointslices".to_owned(),
        },
    );
    let slice = |addresses: &[&str]| {
        json!({
            "apiVersion": "discovery.k8s.io/v1",
            "kind": "EndpointSlice",
            "metadata": { "name": "web-1", "labels": { "kubernetes.io/service-name": "web" } },
            "addressType": "IPv4",
            "ports": [{ "name": "http", "port": 8080, "protocol": "TCP" }],
            "endpoints": addresses
                .iter()
                .map(|address| json!({ "addresses": [address], "conditions": { "ready": true } }))
                .collect::<Vec<_>>(),
        })
    };
    slices
        .create(
            &PostParams::default(),
            &serde_json::from_value(slice(&["10.1.2.3"])).unwrap(),
        )
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = core(dir.path(), &cluster.path, &cluster.context);
    let mut opened = Opened::open(
        &core, &window, space, "services", &namespace, "web", OVERVIEW,
    )
    .await;
    opened
        .until(|batch| {
            cell(batch, "core.ports", 0, "Endpoints").as_deref() == Some("10.1.2.3:8080")
        })
        .await;
    assert_eq!(core.hub().subscribers("endpointslices"), 1);

    let edited = slice(&["10.1.2.3", "10.1.2.4"]);
    slices
        .patch(
            "web-1",
            &PatchParams::apply("twigo-test").force(),
            &Patch::Apply(&edited),
        )
        .await
        .unwrap();
    opened
        .until(|batch| {
            cell(batch, "core.ports", 0, "Endpoints").as_deref()
                == Some("10.1.2.3:8080, 10.1.2.4:8080")
        })
        .await;

    window
        .object_set_parts(SetParts {
            id: opened.id,
            parts: ObjectParts::default(),
        })
        .unwrap();
    let released = tokio::time::timeout(WAIT, async {
        while core.hub().subscribers("endpointslices") > 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(released.is_ok(), "the slices are let go once hidden");
    window
        .object_set_parts(SetParts {
            id: opened.id,
            parts: OVERVIEW,
        })
        .unwrap();
    opened
        .until(|batch| {
            cell(batch, "core.ports", 0, "Endpoints").as_deref()
                == Some("10.1.2.3:8080, 10.1.2.4:8080")
        })
        .await;
    window.object_close(opened.id).unwrap();
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_list_with_a_field_selector_keeps_what_the_server_selects() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("fields").await;
    let pods = Api::<Pod>::namespaced(cluster.admin.clone(), &namespace);
    for (name, node) in [("p1", "kwok-node-0"), ("p2", "kwok-node-1")] {
        let pod: Pod = serde_json::from_value(json!({
            "metadata": { "name": name },
            "spec": { "nodeName": node, "containers": [{ "name": "app", "image": "fake" }] },
        }))
        .unwrap();
        pods.create(&PostParams::default(), &pod).await.unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = core(dir.path(), &cluster.path, &cluster.context);
    let query = twigo_ipc::ListQuery {
        space,
        gvr: Gvr {
            group: String::new(),
            version: "v1".to_owned(),
            resource: "pods".to_owned(),
        },
        namespaced: true,
        namespaces: Vec::new(),
        label_selector: None,
        field_selector: Some("spec.nodeName=kwok-node-0".to_owned()),
        owners: None,
        text: None,
        name_only: false,
        columns: None,
        sort: None,
        count_by: None,
        group_by: None,
        values: None,
        annotated: false,
    };
    let (sender, mut batches) = mpsc::unbounded_channel();
    let id = core
        .list_subscribe(&window, query, move |batch| sender.send(batch).is_ok())
        .await
        .unwrap();
    window
        .list_set_window(twigo_ipc::SetWindow {
            id,
            start: 0,
            end: u32::MAX,
            metrics: false,
            seen: true,
        })
        .unwrap();
    let listed = tokio::time::timeout(WAIT, async {
        loop {
            let batch = batches.recv().await.expect("the list is open");
            window.list_ack(Ack { id, seq: batch.seq }).unwrap();
            if batch.status == ViewState::Ready
                && let Some(listed) = batch.window
            {
                return listed;
            }
        }
    })
    .await
    .expect("the list is ready within 30 s");
    let mine: Vec<&String> = listed
        .rows()
        .map(|id| &id.0)
        .filter(|id| id.contains(&format!("/{namespace}/")))
        .collect();
    assert_eq!(mine, [&format!("{}/{namespace}/p1", cluster.context)]);
    window.list_unsubscribe(id).unwrap();
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_need_that_may_not_be_read_says_why() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("refused").await;
    let service: DynamicObject = serde_json::from_value(json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": { "name": "web" },
        "spec": { "ports": [{ "name": "http", "port": 80 }] },
    }))
    .unwrap();
    Api::<DynamicObject>::namespaced_with(
        cluster.admin.clone(),
        &namespace,
        &ApiResource::erase::<k8s_openapi::api::core::v1::Service>(&()),
    )
    .create(&PostParams::default(), &service)
    .await
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (kubeconfig, context) = cluster
        .reader(&namespace, dir.path(), &["services", "events"])
        .await;
    let (core, window, space) = core(dir.path(), &kubeconfig, &context);
    let mut opened = Opened::open(
        &core, &window, space, "services", &namespace, "web", OVERVIEW,
    )
    .await;
    let batch = opened
        .until(|batch| {
            cell(batch, "core.ports", 0, "Endpoints")
                .is_some_and(|text| text.starts_with("You may not"))
        })
        .await;
    let refused = cell(&batch, "core.ports", 0, "Endpoints").unwrap();
    assert!(refused.contains("endpointslices"), "{refused}");
    window.object_close(opened.id).unwrap();
    cluster.delete(&namespace).await;
}

const HISTORY: ObjectParts = ObjectParts {
    overview: false,
    manifest: false,
    events: false,
    tree: false,
    usage: false,
    history: true,
};

/// A workload of `resource` named `name`, whose image is `fake` and, once
/// that revision is made, `fake:2`, so it has two revisions.
async fn workload(cluster: &Cluster, namespace: &str, kind: &str, resource: &str) -> String {
    let name = resource.trim_end_matches('s').to_owned();
    let workloads: Api<DynamicObject> = Api::namespaced_with(
        cluster.admin.clone(),
        namespace,
        &ApiResource {
            group: "apps".to_owned(),
            version: "v1".to_owned(),
            api_version: "apps/v1".to_owned(),
            kind: kind.to_owned(),
            plural: resource.to_owned(),
        },
    );
    let mut spec = json!({
        "selector": { "matchLabels": { "app": name } },
        "template": {
            "metadata": { "labels": { "app": name } },
            "spec": {
                "nodeSelector": { "twigo.io/no-such-node": "anywhere" },
                "containers": [{ "name": "app", "image": "fake" }],
            },
        },
    });
    if kind == "StatefulSet" {
        spec["serviceName"] = json!(name);
    }
    let object = json!({
        "apiVersion": "apps/v1",
        "kind": kind,
        "metadata": { "name": name },
        "spec": spec,
    });
    let uid = workloads
        .create(
            &PostParams::default(),
            &serde_json::from_value(object).unwrap(),
        )
        .await
        .unwrap()
        .metadata
        .uid
        .unwrap();
    let (revision_kind, revision_resource) = if kind == "Deployment" {
        ("ReplicaSet", "replicasets")
    } else {
        ("ControllerRevision", "controllerrevisions")
    };
    let revisions: Api<DynamicObject> = Api::namespaced_with(
        cluster.admin.clone(),
        namespace,
        &ApiResource {
            group: "apps".to_owned(),
            version: "v1".to_owned(),
            api_version: "apps/v1".to_owned(),
            kind: revision_kind.to_owned(),
            plural: revision_resource.to_owned(),
        },
    );
    let first = tokio::time::timeout(WAIT, async {
        loop {
            let listed = revisions.list(&Default::default()).await.unwrap().items;
            let controlled = listed.iter().any(|revision| {
                revision
                    .metadata
                    .owner_references
                    .iter()
                    .flatten()
                    .any(|owner| owner.uid == uid && owner.controller == Some(true))
            });
            if controlled {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await;
    assert!(first.is_ok(), "the {kind}'s first revision within 30 s");
    let image = json!({ "spec": { "template": { "spec": {
        "containers": [{ "name": "app", "image": "fake:2" }],
    } } } });
    workloads
        .patch(&name, &PatchParams::default(), &Patch::Strategic(image))
        .await
        .unwrap();
    name
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_workload_s_history_is_followed_while_it_is_shown_and_read_once_alike() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("history").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = core(dir.path(), &cluster.path, &cluster.context);
    for (kind, resource, revisions) in [
        ("Deployment", "deployments", "replicasets"),
        ("StatefulSet", "statefulsets", "controllerrevisions"),
        ("DaemonSet", "daemonsets", "controllerrevisions"),
    ] {
        let name = workload(&cluster, &namespace, kind, resource).await;
        let mut opened = Opened::open_in(
            &core,
            &window,
            space.clone(),
            "apps",
            resource,
            &namespace,
            &name,
            HISTORY,
        )
        .await;
        let read = |history: &History| {
            history
                .revisions
                .iter()
                .map(|revision| (revision.number, revision.images.clone(), revision.current))
                .collect::<Vec<_>>()
        };
        let both = vec![
            (2, vec!["fake:2".to_owned()], true),
            (1, vec!["fake".to_owned()], false),
        ];
        let batch = opened
            .until(|batch| {
                batch
                    .history
                    .as_ref()
                    .is_some_and(|history| read(history) == both)
            })
            .await;
        assert_eq!(batch.history.unwrap().problem, None);
        assert_eq!(core.hub().subscribers(revisions), 1, "{kind}");
        let once = core
            .revisions_get(WorkloadRef {
                space: space.clone(),
                target: ResourceRef {
                    gvr: Gvr {
                        group: "apps".to_owned(),
                        version: "v1".to_owned(),
                        resource: resource.to_owned(),
                    },
                    namespaced: true,
                    namespace: Some(namespace.clone()),
                    name: name.clone(),
                },
            })
            .await
            .unwrap();
        assert_eq!(read(&once), both, "{kind}");

        window
            .object_set_parts(SetParts {
                id: opened.id,
                parts: ObjectParts::default(),
            })
            .unwrap();
        let released = tokio::time::timeout(WAIT, async {
            while core.hub().subscribers(revisions) > 0 {
                opened.ack_arrived();
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        assert!(
            released.is_ok(),
            "the {kind}'s revisions are let go once hidden"
        );
        window.object_close(opened.id).unwrap();
    }

    let both = ObjectParts {
        overview: true,
        ..HISTORY
    };
    let mut opened = Opened::open_in(
        &core,
        &window,
        space,
        "apps",
        "deployments",
        &namespace,
        "deployment",
        both,
    )
    .await;
    opened
        .until(|batch| batch.history.is_some() && batch.overview.is_some())
        .await;
    assert_eq!(core.hub().subscribers("replicasets"), 3);
    assert_eq!(
        core.hub().upstreams("replicasets"),
        2,
        "the Overview and the History follow one list, and the pods' index reads the Table"
    );
    window.object_close(opened.id).unwrap();
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_history_that_may_not_be_listed_says_why() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("history-refused").await;
    let name = workload(&cluster, &namespace, "StatefulSet", "statefulsets").await;
    let dir = tempfile::tempdir().unwrap();
    let (kubeconfig, context) = cluster
        .reader_of(&namespace, dir.path(), "apps", &["statefulsets"])
        .await;
    let (core, window, space) = core(dir.path(), &kubeconfig, &context);
    let mut opened = Opened::open_in(
        &core,
        &window,
        space.clone(),
        "apps",
        "statefulsets",
        &namespace,
        &name,
        HISTORY,
    )
    .await;
    let batch = opened
        .until(|batch| {
            batch
                .history
                .as_ref()
                .is_some_and(|history| history.problem.is_some())
        })
        .await;
    let history = batch.history.unwrap();
    assert!(history.revisions.is_empty());
    assert_eq!(
        history.problem.map(|problem| problem.code),
        Some(ErrorCode::ServerForbidden)
    );
    let once = core
        .revisions_get(WorkloadRef {
            space,
            target: ResourceRef {
                gvr: Gvr {
                    group: "apps".to_owned(),
                    version: "v1".to_owned(),
                    resource: "statefulsets".to_owned(),
                },
                namespaced: true,
                namespace: Some(namespace.clone()),
                name,
            },
        })
        .await
        .unwrap();
    assert_eq!(
        once.problem.map(|problem| problem.code),
        Some(ErrorCode::ServerForbidden)
    );
    window.object_close(opened.id).unwrap();
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_crashing_containers_finding_has_its_previous_instances_last_line() {
    let cluster = Cluster::connect().await;
    let node = cluster
        .context
        .strip_prefix("kind-")
        .map(|name| format!("{name}-control-plane"));
    let node = node.expect("a kubelet runs the container, so kind's node");
    let held = Api::<Node>::all(cluster.admin.clone())
        .get(&node)
        .await
        .unwrap();
    let image = held
        .status
        .and_then(|status| status.images)
        .into_iter()
        .flatten()
        .flat_map(|image| image.names.unwrap_or_default())
        .find(|name| name.starts_with("docker.io/kindest/local-path-helper:"))
        .expect("kind's local-path helper");
    let namespace = cluster.namespace("crash").await;
    let accounts = Api::<ServiceAccount>::namespaced(cluster.admin.clone(), &namespace);
    tokio::time::timeout(WAIT, async {
        while !matches!(accounts.get_opt("default").await, Ok(Some(_))) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("the default ServiceAccount");
    let pod: Pod = serde_json::from_value(json!({
        "metadata": { "name": "p1" },
        "spec": {
            "nodeName": node,
            "terminationGracePeriodSeconds": 0,
            "containers": [{
                "name": "app",
                "image": image,
                "imagePullPolicy": "Never",
                "command": ["sh", "-c", "echo starting; echo $'\\e[31mpanic: boom\\e[0m'; echo 'goroutine 1 [running]:'; exit 1"],
            }],
        },
    }))
    .unwrap();
    Api::<Pod>::namespaced(cluster.admin.clone(), &namespace)
        .create(&PostParams::default(), &pod)
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = core(dir.path(), &cluster.path, &cluster.context);
    let mut opened = Opened::pod(&core, &window, space, &namespace, OVERVIEW).await;
    let last_line = |batch: &ObjectBatch| {
        batch
            .overview
            .as_ref()?
            .sections
            .iter()
            .find_map(|section| {
                section.blocks.iter().find_map(|block| match block {
                    Block::Diagnostics { findings } => findings
                        .iter()
                        .find_map(|finding| finding.logs.as_ref()?.last_line.clone()),
                    _ => None,
                })
            })
    };
    let read = tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            if let Some(line) = last_line(&opened.next().await) {
                return line;
            }
        }
    })
    .await
    .expect("the last line within two minutes");
    assert_eq!(read, "panic: boom");
    cluster.delete(&namespace).await;
}
