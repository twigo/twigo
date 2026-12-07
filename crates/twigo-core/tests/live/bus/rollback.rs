//! Rollbacks of Deployments, StatefulSets and DaemonSets to one of their
//! revisions: the comparison of two revisions, the dry run of a rollback,
//! its plan and run, each seen in the workload afterwards beside what
//! kubectl's line of the same plan leaves, the refusals proven by what the
//! server holds, and the undo.

use kube::Api;
use kube::api::{ApiResource, DynamicObject, ListParams, Patch, PatchParams, PostParams};
use serde_json::{Value, json};
use twigo_core::{Core, Window};
use twigo_ipc::{
    CompareWorkloadRevisions, ErrorCode, History, ResourceRef, RollbackPreviewed, RollbackRequest,
    WorkloadRef,
};

use super::apply::{read, settled};
use super::{Cluster, core, eventually, reference};

/// The kinds a rollback acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Deployment,
    StatefulSet,
    DaemonSet,
}

const KINDS: [Kind; 3] = [Kind::Deployment, Kind::StatefulSet, Kind::DaemonSet];

/// The kwok node the tests' pods run on.
const NODE: &str = "kwok-node-4";

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Deployment => "Deployment",
            Kind::StatefulSet => "StatefulSet",
            Kind::DaemonSet => "DaemonSet",
        }
    }

    fn resource(self) -> &'static str {
        match self {
            Kind::Deployment => "deployments",
            Kind::StatefulSet => "statefulsets",
            Kind::DaemonSet => "daemonsets",
        }
    }

    fn api(self, cluster: &Cluster, namespace: &str) -> Api<DynamicObject> {
        apps(cluster, namespace, self.name(), self.resource())
    }

    /// Its revisions' objects.
    fn revisions(self, cluster: &Cluster, namespace: &str) -> Api<DynamicObject> {
        match self {
            Kind::Deployment => apps(cluster, namespace, "ReplicaSet", "replicasets"),
            Kind::StatefulSet | Kind::DaemonSet => apps(
                cluster,
                namespace,
                "ControllerRevision",
                "controllerrevisions",
            ),
        }
    }

    fn target(self, namespace: &str, name: &str) -> ResourceRef {
        reference("apps", "v1", self.resource(), Some(namespace), name)
    }

    fn path(self, namespace: &str, name: &str) -> String {
        format!(
            "/apis/apps/v1/namespaces/{namespace}/{}/{name}",
            self.resource()
        )
    }
}

fn apps(cluster: &Cluster, namespace: &str, kind: &str, plural: &str) -> Api<DynamicObject> {
    Api::namespaced_with(
        cluster.admin.clone(),
        namespace,
        &ApiResource {
            group: "apps".to_owned(),
            version: "v1".to_owned(),
            api_version: "apps/v1".to_owned(),
            kind: kind.to_owned(),
            plural: plural.to_owned(),
        },
    )
}

/// A workload of one pod on [`NODE`] whose template is `image`.
fn manifest(kind: Kind, name: &str, image: &str) -> Value {
    let mut spec = json!({
        "selector": { "matchLabels": { "app": name } },
        "template": {
            "metadata": { "labels": { "app": name } },
            "spec": {
                "nodeSelector": { "kubernetes.io/hostname": NODE },
                "tolerations": [{ "key": "kwok.x-k8s.io/node", "operator": "Exists" }],
                "containers": [{ "name": "app", "image": image }],
            },
        },
    });
    match kind {
        Kind::Deployment => spec["replicas"] = json!(1),
        Kind::StatefulSet => {
            spec["replicas"] = json!(1);
            spec["serviceName"] = json!(name);
        }
        Kind::DaemonSet => {}
    }
    json!({
        "apiVersion": "apps/v1",
        "kind": kind.name(),
        "metadata": { "name": name },
        "spec": spec,
    })
}

/// A workload of `kind` rolled out once per image of `images`, each
/// revision made before the next.
async fn workload(cluster: &Cluster, namespace: &str, kind: Kind, name: &str, images: &[&str]) {
    let api = kind.api(cluster, namespace);
    api.create(
        &PostParams::default(),
        &serde_json::from_value(manifest(kind, name, images[0])).unwrap(),
    )
    .await
    .unwrap();
    revised(cluster, namespace, kind, name, 1).await;
    for (at, image) in images.iter().enumerate().skip(1) {
        set_image(&api, name, image).await;
        revised(cluster, namespace, kind, name, at + 1).await;
    }
}

async fn set_image(api: &Api<DynamicObject>, name: &str, image: &str) {
    let patch = json!({ "spec": { "template": { "spec": {
        "containers": [{ "name": "app", "image": image }],
    } } } });
    api.patch(name, &PatchParams::default(), &Patch::Strategic(patch))
        .await
        .unwrap();
}

/// Waits until the workload has `count` revisions.
async fn revised(cluster: &Cluster, namespace: &str, kind: Kind, name: &str, count: usize) {
    eventually(&format!("{count} revisions of {name}"), || async {
        owned(cluster, namespace, kind, name).await.len() == count
    })
    .await;
}

/// The revisions' objects the workload controls.
async fn owned(cluster: &Cluster, namespace: &str, kind: Kind, name: &str) -> Vec<Value> {
    let Some(workload) = kind.api(cluster, namespace).get_opt(name).await.unwrap() else {
        return Vec::new();
    };
    let uid = workload.metadata.uid.unwrap();
    kind.revisions(cluster, namespace)
        .list(&ListParams::default())
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|object| serde_json::to_value(object).unwrap())
        .filter(|object| {
            object["metadata"]["ownerReferences"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|owner| owner["uid"] == uid.as_str() && owner["controller"] == true)
        })
        .collect()
}

async fn history(core: &Core, space: &str, kind: Kind, namespace: &str, name: &str) -> History {
    core.revisions_get(WorkloadRef {
        space: space.to_owned(),
        target: kind.target(namespace, name),
    })
    .await
    .unwrap()
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_comparison_reads_both_revisions_templates_as_a_rollback_writes_them() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("rollback-compare").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows, _) = core(dir.path(), &cluster).await;
    let space = &cluster.context;
    for kind in KINDS {
        let name = kind.resource().trim_end_matches('s');
        workload(&cluster, &namespace, kind, name, &["fake:1", "fake:2"]).await;
        workload(&cluster, &namespace, kind, "other", &["fake:9"]).await;
        let revisions = history(&core, space, kind, &namespace, name)
            .await
            .revisions;
        let compare = |from: &str, to: &str| CompareWorkloadRevisions {
            space: space.clone(),
            target: kind.target(&namespace, name),
            from: from.to_owned(),
            to: to.to_owned(),
        };
        let compared = core
            .revisions_compare(compare(&revisions[1].name, &revisions[0].name))
            .await
            .unwrap();
        let image = |template: &Value| template["spec"]["containers"][0]["image"].clone();
        assert_eq!(
            (image(&compared.from), image(&compared.to)),
            (json!("fake:1"), json!("fake:2")),
            "{kind:?}"
        );
        for template in [&compared.from, &compared.to] {
            assert_eq!(template["metadata"]["labels"], json!({ "app": name }));
            assert!(template.get("$patch").is_none(), "{template}");
        }

        let other = history(&core, space, kind, &namespace, "other")
            .await
            .revisions;
        for name in [other[0].name.as_str(), "no-such-revision"] {
            let gone = core
                .revisions_compare(compare(&revisions[0].name, name))
                .await
                .unwrap_err();
            assert_eq!(gone.code, ErrorCode::ActionRevisionGone, "{kind:?} {name}");
        }
        kind.api(&cluster, &namespace)
            .delete("other", &Default::default())
            .await
            .unwrap();
    }
    cluster.delete(&namespace).await;
}

async fn preview(
    core: &Core,
    window: &Window,
    space: &str,
    target: ResourceRef,
    revision: &str,
) -> Result<RollbackPreviewed, twigo_ipc::IpcError> {
    core.rollback_preview(
        window,
        RollbackRequest {
            space: space.to_owned(),
            target,
            revision: revision.to_owned(),
        },
    )
    .await
}

/// What a write would move: its generation and its resourceVersion.
fn written(object: &Value) -> (Value, Value) {
    let metadata = &object["metadata"];
    (
        metadata["generation"].clone(),
        metadata["resourceVersion"].clone(),
    )
}

fn image(object: &Value) -> &Value {
    &object["spec"]["template"]["spec"]["containers"][0]["image"]
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_preview_dry_runs_the_rollback_and_sends_nothing_where_the_revision_runs_already() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("rollback-preview").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let space = &cluster.context;
    for kind in KINDS {
        let name = kind.resource().trim_end_matches('s');
        workload(&cluster, &namespace, kind, name, &["fake:1", "fake:2"]).await;
        let path = kind.path(&namespace, name);
        let before = settled(&cluster.admin, &path).await;
        let revisions = history(&core, space, kind, &namespace, name)
            .await
            .revisions;
        let target = || kind.target(&namespace, name);

        let previewed = preview(&core, &window, space, target(), &revisions[1].name)
            .await
            .unwrap();
        let RollbackPreviewed::Ready {
            number,
            live,
            result,
            ..
        } = previewed
        else {
            panic!("{kind:?}: {previewed:?}");
        };
        assert_eq!(number, 1);
        assert_eq!(
            (image(&live), image(&result)),
            (&json!("fake:2"), &json!("fake:1"))
        );
        for side in [&live, &result] {
            assert_eq!(written(side), (Value::Null, Value::Null), "{kind:?}");
        }
        let unchanged = preview(&core, &window, space, target(), &revisions[0].name)
            .await
            .unwrap();
        assert_eq!(unchanged, RollbackPreviewed::Unchanged { number: 2 });
        let after = read(&cluster.admin, &path).await;
        assert_eq!(
            written(&after),
            written(&before),
            "{kind:?}: nothing was written"
        );

        let other = format!("{name}-other");
        workload(&cluster, &namespace, kind, &other, &["fake:9"]).await;
        let elsewhere = history(&core, space, kind, &namespace, &other)
            .await
            .revisions;
        let gone = preview(&core, &window, space, target(), &elsewhere[0].name)
            .await
            .unwrap_err();
        assert_eq!(gone.code, ErrorCode::ActionRevisionGone, "{kind:?}");
    }

    let deployments = Kind::Deployment.api(&cluster, &namespace);
    deployments
        .patch(
            "deployment",
            &PatchParams::default(),
            &Patch::Merge(json!({ "spec": { "paused": true } })),
        )
        .await
        .unwrap();
    let revisions = history(&core, space, Kind::Deployment, &namespace, "deployment")
        .await
        .revisions;
    let paused = preview(
        &core,
        &window,
        space,
        Kind::Deployment.target(&namespace, "deployment"),
        &revisions[1].name,
    )
    .await
    .unwrap_err();
    assert_eq!(paused.code, ErrorCode::ActionPaused);

    let replica_set = reference(
        "apps",
        "v1",
        "replicasets",
        Some(&namespace),
        &revisions[0].name,
    );
    let unsupported = preview(&core, &window, space, replica_set, &revisions[1].name)
        .await
        .unwrap_err();
    assert_eq!(unsupported.code, ErrorCode::ActionUnsupportedKind);
    cluster.delete(&namespace).await;
}
