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
    CompareWorkloadRevisions, ErrorCode, Friction, History, Mode, OperationEvent, Plan,
    PlanRequest, PreviewId, ResourceRef, RollbackPreviewed, RollbackRequest, WorkloadRef,
};

use super::apply::{read, settled};
use super::{Cluster, core, eventually, kubectl, line, plan, reference, run};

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

const LAST_APPLIED: &str = "kubectl.kubernetes.io/last-applied-configuration";

const REVISION: &str = "deployment.kubernetes.io/revision";

const REVISION_HASH: &str = "controller-revision-hash";

const TEMPLATE_HASH: &str = "pod-template-hash";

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
    let path = Kind::Deployment.path(&namespace, "deployment");
    let before = settled(&cluster.admin, &path).await;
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
    let after = read(&cluster.admin, &path).await;
    for field in ["generation", "resourceVersion"] {
        assert_eq!(
            after["metadata"][field], before["metadata"][field],
            "{field}"
        );
    }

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

/// The id of a preview that is ready.
fn ready(previewed: RollbackPreviewed) -> PreviewId {
    match previewed {
        RollbackPreviewed::Ready { id, .. } => id,
        other => panic!("{other:?}"),
    }
}

fn rollback(cluster: &Cluster, preview: PreviewId) -> PlanRequest {
    PlanRequest::Rollback {
        space: cluster.context.clone(),
        preview,
    }
}

fn done(told: &[OperationEvent]) -> (&str, Option<i64>) {
    match told.last() {
        Some(OperationEvent::Done { text, undo_until }) => (text, *undo_until),
        other => panic!("{other:?}"),
    }
}

fn replaces(plan: &Plan) -> Vec<String> {
    plan.affected
        .iter()
        .filter(|affected| affected.title == "Replaces")
        .flat_map(|affected| affected.objects.iter().map(|pod| pod.name.clone()))
        .collect()
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_rollback_plans_from_its_preview_and_says_who_puts_it_back() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("rollback-plan").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let space = &cluster.context;
    let kind = Kind::Deployment;
    workload(&cluster, &namespace, kind, "web", &["fake:1", "fake:2"]).await;
    let marks = json!({ "metadata": {
        "labels": {
            "kustomize.toolkit.fluxcd.io/name": "apps",
            "kustomize.toolkit.fluxcd.io/namespace": "flux-system",
        },
        "annotations": {
            "argocd.argoproj.io/tracking-id": "shop:apps/Deployment:default/web",
            "meta.helm.sh/release-name": "web",
            "meta.helm.sh/release-namespace": "default",
            "kubectl.kubernetes.io/last-applied-configuration": "{}",
        },
    } });
    let api = kind.api(&cluster, &namespace);
    api.patch("web", &PatchParams::default(), &Patch::Merge(marks))
        .await
        .unwrap();
    let pods: Api<k8s_openapi::api::core::v1::Pod> =
        Api::namespaced(cluster.admin.clone(), &namespace);
    eventually("the rollout to fake:2", || async {
        let listed = pods
            .list(&ListParams::default().labels("app=web"))
            .await
            .unwrap()
            .items;
        listed.len() == 1
            && listed.iter().all(|pod| {
                pod.spec.as_ref().unwrap().containers[0].image.as_deref() == Some("fake:2")
            })
    })
    .await;
    settled(&cluster.admin, &kind.path(&namespace, "web")).await;
    let revisions = history(&core, space, kind, &namespace, "web")
        .await
        .revisions;
    let previewed = preview(
        &core,
        &window,
        space,
        kind.target(&namespace, "web"),
        &revisions[1].name,
    )
    .await
    .unwrap();

    let planned = plan(&core, &window, rollback(&cluster, ready(previewed)))
        .await
        .unwrap();
    assert_eq!(
        planned.question,
        format!("Roll back deployment web to revision 1 in {namespace} on {space}?")
    );
    assert_eq!(planned.confirm, "Roll Back");
    assert_eq!(planned.friction, Friction::AtOnce);
    assert!(!planned.destructive);
    assert_eq!(
        line(&planned),
        format!(
            "kubectl --context {space} rollout undo deployments.apps/web --to-revision 1 -n {namespace}"
        )
    );
    let replaced: Vec<String> = pods
        .list(&ListParams::default().labels("app=web"))
        .await
        .unwrap()
        .items
        .into_iter()
        .filter(|pod| {
            !pod.metadata
                .owner_references
                .iter()
                .flatten()
                .any(|owner| owner.uid == revisions[1].uid)
        })
        .filter_map(|pod| pod.metadata.name)
        .collect();
    assert_eq!(replaces(&planned), replaced);
    assert_eq!(
        planned.consequences,
        [
            "Its pods are replaced in turn, as its update strategy says.",
            "Argo CD's application shop tracks it: its next sync, or its self-heal, puts back the template its source holds.",
            "Flux's Kustomization apps in flux-system applies it: its next reconciliation puts back the template its source holds.",
            "Helm's release web in default installs it: its next upgrade puts back the template its chart renders.",
            "It was applied with kubectl apply, and the rollback leaves its kubectl.kubernetes.io/last-applied-configuration as it is, which the next kubectl apply compares with: apply the earlier configuration file instead to keep the two together.",
        ]
    );
    let told = run(&core, &window, &planned, None).await.unwrap();
    assert_eq!(done(&told).0, "Rolled back deployment web to revision 1");
    let rolled = read(&cluster.admin, &kind.path(&namespace, "web")).await;
    assert_eq!(image(&rolled), &json!("fake:1"));
    cluster.delete(&namespace).await;
}

fn failed(told: &[OperationEvent]) -> ErrorCode {
    match told.last() {
        Some(OperationEvent::Failed { error, .. }) => error.code,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_run_writes_nothing_where_the_revision_or_the_workload_changed_since_the_preview() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("rollback-changed").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let space = &cluster.context;
    for kind in KINDS {
        let name = kind.resource().trim_end_matches('s');
        workload(
            &cluster,
            &namespace,
            kind,
            name,
            &["fake:0", "fake:1", "fake:2", "fake:3"],
        )
        .await;
        let path = kind.path(&namespace, name);
        let planned = async |revision: &str| {
            settled(&cluster.admin, &path).await;
            let previewed = preview(
                &core,
                &window,
                space,
                kind.target(&namespace, name),
                revision,
            )
            .await
            .unwrap();
            plan(&core, &window, rollback(&cluster, ready(previewed)))
                .await
                .unwrap()
        };
        let revisions = history(&core, space, kind, &namespace, name)
            .await
            .revisions;
        let (middle, oldest, first) = (&revisions[1], &revisions[2], &revisions[3]);

        let before = settled(&cluster.admin, &path).await;
        let previewed = preview(
            &core,
            &window,
            space,
            kind.target(&namespace, name),
            &first.name,
        )
        .await
        .unwrap();
        kind.revisions(&cluster, &namespace)
            .delete(&first.name, &Default::default())
            .await
            .unwrap();
        let refused = plan(&core, &window, rollback(&cluster, ready(previewed)))
            .await
            .unwrap_err();
        assert_eq!(refused.code, ErrorCode::ActionRevisionGone, "{kind:?}");
        assert_eq!(
            written(&read(&cluster.admin, &path).await),
            written(&before)
        );

        let gone = planned(&oldest.name).await;
        kind.revisions(&cluster, &namespace)
            .delete(&oldest.name, &Default::default())
            .await
            .unwrap();
        let before = read(&cluster.admin, &path).await;
        let told = run(&core, &window, &gone, None).await.unwrap();
        assert_eq!(failed(&told), ErrorCode::ActionRevisionGone, "{kind:?}");
        assert_eq!(
            written(&read(&cluster.admin, &path).await),
            written(&before)
        );

        let changed = planned(&middle.name).await;
        set_image(&kind.api(&cluster, &namespace), name, "fake:4").await;
        let before = settled(&cluster.admin, &path).await;
        let told = run(&core, &window, &changed, None).await.unwrap();
        assert_eq!(failed(&told), ErrorCode::ActionObjectChanged, "{kind:?}");
        let after = read(&cluster.admin, &path).await;
        assert_eq!(written(&after), written(&before), "{kind:?}");
        assert_eq!(image(&after), &json!("fake:4"));

        let by_hand = planned(&middle.name).await;
        numbered(&cluster, &namespace, kind, &middle.name, Some(7)).await;
        let before = settled(&cluster.admin, &path).await;
        let told = run(&core, &window, &by_hand, None).await.unwrap();
        assert_eq!(failed(&told), ErrorCode::ActionObjectChanged, "{kind:?}");
        let after = read(&cluster.admin, &path).await;
        assert_eq!(written(&after), written(&before), "{kind:?}");
        assert_eq!(
            after["metadata"]["generation"],
            before["metadata"]["generation"]
        );
        assert_eq!(image(&after), &json!("fake:4"));

        let renumbered = planned(&middle.name).await;
        set_image(&kind.api(&cluster, &namespace), name, "fake:2").await;
        eventually("the revision renumbered", || async {
            history(&core, space, kind, &namespace, name)
                .await
                .revisions[0]
                .name
                == middle.name
        })
        .await;
        let before = settled(&cluster.admin, &path).await;
        let told = run(&core, &window, &renumbered, None).await.unwrap();
        assert_eq!(failed(&told), ErrorCode::ActionObjectChanged, "{kind:?}");
        assert_eq!(
            written(&read(&cluster.admin, &path).await),
            written(&before)
        );
    }
    cluster.delete(&namespace).await;
}

async fn numbered(cluster: &Cluster, namespace: &str, kind: Kind, name: &str, number: Option<u64>) {
    let patch = match kind {
        Kind::Deployment => json!({ "metadata": { "annotations": {
            REVISION: number.map(|number| number.to_string()),
        } } }),
        Kind::StatefulSet | Kind::DaemonSet => json!({ "revision": number }),
    };
    kind.revisions(cluster, namespace)
        .patch(name, &PatchParams::default(), &Patch::Merge(patch))
        .await
        .unwrap();
}

fn undo(cluster: &Cluster) -> PlanRequest {
    PlanRequest::Undo {
        space: cluster.context.clone(),
    }
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn an_undo_rolls_back_to_the_revision_run_before_unless_the_workload_changed_since() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("rollback-undo").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let space = &cluster.context;
    for kind in KINDS {
        let name = kind.resource().trim_end_matches('s');
        let what = format!(
            "{} {name}",
            kind.name().to_lowercase().replace("set", " set")
        );
        workload(&cluster, &namespace, kind, name, &["fake:1", "fake:2"]).await;
        let applied = json!({ "metadata": { "annotations": { LAST_APPLIED: "{}" } } });
        kind.api(&cluster, &namespace)
            .patch(name, &PatchParams::default(), &Patch::Merge(applied))
            .await
            .unwrap();
        let path = kind.path(&namespace, name);
        let rolled_back = async || {
            settled(&cluster.admin, &path).await;
            let revisions = history(&core, space, kind, &namespace, name)
                .await
                .revisions;
            let target = revisions.iter().find(|revision| !revision.current).unwrap();
            let former = revisions.iter().find(|revision| revision.current).unwrap();
            let previewed = preview(
                &core,
                &window,
                space,
                kind.target(&namespace, name),
                &target.name,
            )
            .await
            .unwrap();
            let planned = plan(&core, &window, rollback(&cluster, ready(previewed)))
                .await
                .unwrap();
            let told = run(&core, &window, &planned, None).await.unwrap();
            let (text, undo_until) = done(&told);
            assert_eq!(
                text,
                format!("Rolled back {what} to revision {}", target.number)
            );
            assert!(undo_until.is_some(), "{kind:?}");
            former.name.clone()
        };

        rolled_back().await;
        assert_eq!(image(&read(&cluster.admin, &path).await), &json!("fake:1"));
        let back = plan(&core, &window, undo(&cluster)).await.unwrap();
        assert_eq!(
            back.question,
            format!("Roll back {what} to revision 2 in {namespace} on {space}?")
        );
        assert_eq!(
            line(&back),
            format!(
                "kubectl --context {space} rollout undo {}.apps/{name} --to-revision 2 -n {namespace}",
                kind.resource()
            )
        );
        assert_eq!(back.friction, Friction::AtOnce);
        assert!(!back.destructive);
        assert!(
            back.consequences
                .iter()
                .any(|said| said.contains(LAST_APPLIED)),
            "{kind:?}: {:?}",
            back.consequences
        );
        let told = run(&core, &window, &back, None).await.unwrap();
        assert_eq!(
            done(&told),
            (format!("Rolled back {what} to revision 2").as_str(), None)
        );
        assert_eq!(image(&read(&cluster.admin, &path).await), &json!("fake:2"));

        rolled_back().await;
        set_image(&kind.api(&cluster, &namespace), name, "fake:5").await;
        let back = plan(&core, &window, undo(&cluster)).await.unwrap();
        let before = settled(&cluster.admin, &path).await;
        let told = run(&core, &window, &back, None).await.unwrap();
        assert_eq!(failed(&told), ErrorCode::ActionObjectChanged, "{kind:?}");
        let after = read(&cluster.admin, &path).await;
        assert_eq!(written(&after), written(&before), "{kind:?}");
        assert_eq!(image(&after), &json!("fake:5"));

        let former = rolled_back().await;
        let back = plan(&core, &window, undo(&cluster)).await.unwrap();
        kind.revisions(&cluster, &namespace)
            .delete(&former, &Default::default())
            .await
            .unwrap();
        let before = settled(&cluster.admin, &path).await;
        let told = run(&core, &window, &back, None).await.unwrap();
        assert_eq!(failed(&told), ErrorCode::ActionRevisionGone, "{kind:?}");
        let after = read(&cluster.admin, &path).await;
        assert_eq!(written(&after), written(&before), "{kind:?}");
        assert_eq!(image(&after), &json!("fake:1"));

        let former = rolled_back().await;
        kind.revisions(&cluster, &namespace)
            .delete(&former, &Default::default())
            .await
            .unwrap();
        let gone = plan(&core, &window, undo(&cluster)).await.unwrap_err();
        assert_eq!(gone.code, ErrorCode::ActionRevisionGone, "{kind:?}");
    }
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn an_undo_that_brings_back_an_annotation_nobody_saw_asks_first() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("rollback-unseen").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let context = &cluster.context;
    let kind = Kind::Deployment;
    let api = kind.api(&cluster, &namespace);
    workload(&cluster, &namespace, kind, "web", &["fake:1"]).await;
    let second = json!({
        "metadata": { "annotations": { "example.com/b": "on" } },
        "spec": { "template": { "spec": {
            "containers": [{ "name": "app", "image": "fake:2" }],
        } } },
    });
    api.patch("web", &PatchParams::default(), &Patch::Strategic(second))
        .await
        .unwrap();
    revised(&cluster, &namespace, kind, "web", 2).await;
    let removed = json!({ "metadata": { "annotations": { "example.com/b": null } } });
    api.patch("web", &PatchParams::default(), &Patch::Merge(removed))
        .await
        .unwrap();
    let path = kind.path(&namespace, "web");
    settled(&cluster.admin, &path).await;

    let planned = planned_back(&core, &window, &cluster, kind, &namespace, "web", 1).await;
    run(&core, &window, &planned, None).await.unwrap();
    let back = plan(&core, &window, undo(&cluster)).await.unwrap();
    assert_eq!(back.friction, Friction::Confirm);
    assert!(!back.destructive);
    assert!(
        back.consequences
            .iter()
            .any(|said| said.contains("brings back example.com/b")),
        "{:?}",
        back.consequences
    );
    core.command_cancel(&window, back.id);

    core.policy()
        .set_mode(context, Some(Mode::Guarded))
        .unwrap();
    let guarded = plan(&core, &window, undo(&cluster)).await.unwrap();
    assert_eq!(
        guarded.friction,
        Friction::Typed {
            text: context.clone()
        }
    );
    let told = run(&core, &window, &guarded, Some(context)).await.unwrap();
    assert!(
        matches!(told.last(), Some(OperationEvent::Done { .. })),
        "{told:?}"
    );
    let undone = read(&cluster.admin, &path).await;
    assert_eq!(image(&undone), &json!("fake:2"));
    assert_eq!(undone["metadata"]["annotations"]["example.com/b"], "on");
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn no_kubectl_line_names_a_number_kubectl_takes_for_another_revision() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("rollback-numbers").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let space = &cluster.context;
    let kind = Kind::Deployment;
    workload(
        &cluster,
        &namespace,
        kind,
        "web",
        &["fake:1", "fake:2", "fake:3"],
    )
    .await;
    let path = kind.path(&namespace, "web");
    settled(&cluster.admin, &path).await;
    let revisions = history(&core, space, kind, &namespace, "web")
        .await
        .revisions;
    let named = |number: u64| {
        revisions
            .iter()
            .find(|revision| revision.number == number)
            .unwrap()
            .name
            .clone()
    };
    let (first, second, third) = (named(1), named(2), named(3));
    let numbered = async |name: &str, number: Option<u64>| {
        numbered(&cluster, &namespace, kind, name, number).await;
    };
    let planned = async |name: &str| {
        let previewed = preview(&core, &window, space, kind.target(&namespace, "web"), name)
            .await
            .unwrap();
        plan(&core, &window, rollback(&cluster, ready(previewed)))
            .await
            .unwrap()
    };

    numbered(&first, Some(2)).await;
    let twin = planned(&second).await;
    assert_eq!(twin.command_line, None);
    core.command_cancel(&window, twin.id);

    numbered(&first, None).await;
    let unnumbered = planned(&first).await;
    assert_eq!(unnumbered.command_line, None);
    let told = run(&core, &window, &unnumbered, None).await.unwrap();
    assert!(done(&told).1.is_some());
    assert_eq!(image(&read(&cluster.admin, &path).await), &json!("fake:1"));

    numbered(&second, Some(3)).await;
    let back = plan(&core, &window, undo(&cluster)).await.unwrap();
    assert_eq!(back.command_line, None);
    core.command_cancel(&window, back.id);

    numbered(&third, None).await;
    let back = plan(&core, &window, undo(&cluster)).await.unwrap();
    assert_eq!(back.command_line, None);
    core.command_cancel(&window, back.id);
    cluster.delete(&namespace).await;
}

/// The plan of a rollback of `name` to its revision `number`.
async fn planned_back(
    core: &Core,
    window: &Window,
    cluster: &Cluster,
    kind: Kind,
    namespace: &str,
    name: &str,
    number: u64,
) -> Plan {
    let revisions = history(core, &cluster.context, kind, namespace, name)
        .await
        .revisions;
    let revision = revisions
        .iter()
        .find(|revision| revision.number == number)
        .unwrap();
    let previewed = preview(
        core,
        window,
        &cluster.context,
        kind.target(namespace, name),
        &revision.name,
    )
    .await
    .unwrap();
    plan(core, window, rollback(cluster, ready(previewed)))
        .await
        .unwrap()
}

/// A workload whose first revision says why it was made, and whose second
/// says another reason and carries an annotation the first lacks, scaled
/// to two pods apart from its template where it has replicas.
async fn annotated(cluster: &Cluster, namespace: &str, kind: Kind, name: &str) {
    let api = kind.api(cluster, namespace);
    let mut first = manifest(kind, name, "fake:1");
    first["metadata"]["annotations"] = json!({
        "kubernetes.io/change-cause": "first",
        LAST_APPLIED: r#"{"image":"fake:1"}"#,
    });
    api.create(
        &PostParams::default(),
        &serde_json::from_value(first).unwrap(),
    )
    .await
    .unwrap();
    revised(cluster, namespace, kind, name, 1).await;
    let second = json!({
        "metadata": { "annotations": {
            "kubernetes.io/change-cause": "second",
            "example.com/added": "later",
            LAST_APPLIED: r#"{"image":"fake:2"}"#,
        } },
        "spec": { "template": { "spec": {
            "containers": [{ "name": "app", "image": "fake:2" }],
        } } },
    });
    api.patch(name, &PatchParams::default(), &Patch::Strategic(second))
        .await
        .unwrap();
    revised(cluster, namespace, kind, name, 2).await;
    if kind != Kind::DaemonSet {
        let scaled = json!({ "spec": { "replicas": 2 } });
        api.patch(name, &PatchParams::default(), &Patch::Merge(scaled))
            .await
            .unwrap();
    }
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_rollback_leaves_the_workload_as_the_kubectl_line_of_its_plan_leaves_its_twin() {
    let cluster = Cluster::connect().await;
    let by_twigo = cluster.namespace("rollback-twigo").await;
    let by_kubectl = cluster.namespace("rollback-kubectl").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, kubeconfig) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let space = &cluster.context;
    for kind in KINDS {
        let name = kind.resource().trim_end_matches('s');
        for namespace in [&by_twigo, &by_kubectl] {
            annotated(&cluster, namespace, kind, name).await;
            settled(&cluster.admin, &kind.path(namespace, name)).await;
        }

        let planned = planned_back(&core, &window, &cluster, kind, &by_twigo, name, 1).await;
        let told = run(&core, &window, &planned, None).await.unwrap();
        assert!(
            matches!(told.last(), Some(OperationEvent::Done { .. })),
            "{told:?}"
        );
        let twin = planned_back(&core, &window, &cluster, kind, &by_kubectl, name, 1).await;
        core.command_cancel(&window, twin.id);
        kubectl(&twin, &kubeconfig);

        let [rolled, twin] = [&by_twigo, &by_kubectl].map(|namespace| kind.path(namespace, name));
        let (rolled, twin) = (
            settled(&cluster.admin, &rolled).await,
            settled(&cluster.admin, &twin).await,
        );
        assert_eq!(image(&rolled), &json!("fake:1"), "{kind:?}");
        assert_eq!(
            rolled["spec"]["template"], twin["spec"]["template"],
            "{kind:?}"
        );
        assert_eq!(
            rolled["metadata"]["annotations"], twin["metadata"]["annotations"],
            "{kind:?}"
        );
        assert_eq!(
            rolled["metadata"]["annotations"][LAST_APPLIED], r#"{"image":"fake:2"}"#,
            "{kind:?}"
        );
        if kind == Kind::Deployment {
            let annotations = &rolled["metadata"]["annotations"];
            assert_eq!(annotations["kubernetes.io/change-cause"], "first");
            assert_eq!(annotations["example.com/added"], Value::Null);
        } else {
            assert_eq!(
                rolled["metadata"]["annotations"]["example.com/added"],
                "later"
            );
        }
        if kind != Kind::DaemonSet {
            assert_eq!(rolled["spec"]["replicas"], 2, "{kind:?}: its scale stays");
        }

        for namespace in [&by_twigo, &by_kubectl] {
            let revisions = history(&core, space, kind, namespace, name).await.revisions;
            let numbers: Vec<(u64, &[u64], bool)> = revisions
                .iter()
                .map(|revision| {
                    (
                        revision.number,
                        revision.earlier.as_slice(),
                        revision.current,
                    )
                })
                .collect();
            let earlier: &[u64] = if kind == Kind::Deployment { &[1] } else { &[] };
            assert_eq!(
                numbers,
                [(3, earlier, true), (2, &[][..], false)],
                "{kind:?}"
            );
        }
    }
    cluster.delete(&by_twigo).await;
    cluster.delete(&by_kubectl).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn an_undo_leaves_the_workload_as_the_kubectl_line_of_its_plan_leaves_its_twin() {
    let cluster = Cluster::connect().await;
    let by_twigo = cluster.namespace("undo-twigo").await;
    let by_kubectl = cluster.namespace("undo-kubectl").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, kubeconfig) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let space = &cluster.context;
    for kind in KINDS {
        let name = kind.resource().trim_end_matches('s');
        for namespace in [&by_twigo, &by_kubectl] {
            annotated(&cluster, namespace, kind, name).await;
            settled(&cluster.admin, &kind.path(namespace, name)).await;
            let planned = planned_back(&core, &window, &cluster, kind, namespace, name, 1).await;
            let told = run(&core, &window, &planned, None).await.unwrap();
            assert!(done(&told).1.is_some(), "{kind:?}");
            let back = plan(&core, &window, undo(&cluster)).await.unwrap();
            assert_eq!(back.friction, Friction::AtOnce, "{kind:?}");
            assert!(
                !back
                    .consequences
                    .iter()
                    .any(|said| said.starts_with("Its annotations become")),
                "{kind:?}: {:?}",
                back.consequences
            );
            if namespace == &by_twigo {
                let told = run(&core, &window, &back, None).await.unwrap();
                assert_eq!(done(&told).1, None, "{kind:?}");
            } else {
                core.command_cancel(&window, back.id);
                kubectl(&back, &kubeconfig);
            }
        }

        let [undone, twin] = [&by_twigo, &by_kubectl].map(|namespace| kind.path(namespace, name));
        let (undone, twin) = (
            settled(&cluster.admin, &undone).await,
            settled(&cluster.admin, &twin).await,
        );
        assert_eq!(image(&undone), &json!("fake:2"), "{kind:?}");
        assert_eq!(
            undone["spec"]["template"], twin["spec"]["template"],
            "{kind:?}"
        );
        assert_eq!(
            undone["metadata"]["annotations"], twin["metadata"]["annotations"],
            "{kind:?}"
        );
        let [undone, twin] = [&by_twigo, &by_kubectl].map(|namespace| {
            let core = &core;
            async move {
                history(core, space, kind, namespace, name)
                    .await
                    .revisions
                    .into_iter()
                    .map(|revision| (revision.number, revision.earlier, revision.current))
                    .collect::<Vec<_>>()
            }
        });
        assert_eq!(undone.await, twin.await, "{kind:?}");
    }
    cluster.delete(&by_twigo).await;
    cluster.delete(&by_kubectl).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_revision_a_restart_alone_made_reads_restart() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("rollback-restart").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let space = &cluster.context;
    for kind in KINDS {
        let name = kind.resource().trim_end_matches('s');
        workload(&cluster, &namespace, kind, name, &["fake:1"]).await;
        let restart = PlanRequest::Restart {
            space: space.clone(),
            target: kind.target(&namespace, name),
        };
        let planned = plan(&core, &window, restart).await.unwrap();
        run(&core, &window, &planned, None).await.unwrap();
        revised(&cluster, &namespace, kind, name, 2).await;
        let revisions = history(&core, space, kind, &namespace, name)
            .await
            .revisions;
        let restarts: Vec<bool> = revisions.iter().map(|revision| revision.restart).collect();
        assert_eq!(restarts, [true, false], "{kind:?}");
    }
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_rollback_goes_through_while_the_newest_revision_cannot_start() {
    let cluster = Cluster::connect().await;
    let node = format!(
        "{}-control-plane",
        cluster
            .context
            .strip_prefix("kind-")
            .expect("a kind cluster, whose node runs real pods")
    );
    let helper = Api::<k8s_openapi::api::core::v1::Node>::all(cluster.admin.clone())
        .get(&node)
        .await
        .unwrap()
        .status
        .and_then(|status| status.images)
        .into_iter()
        .flatten()
        .flat_map(|image| image.names.unwrap_or_default())
        .find(|name| name.starts_with("docker.io/kindest/local-path-helper:"))
        .expect("kind's node holds the local-path helper");
    let namespace = cluster.namespace("rollback-broken").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let pods: Api<k8s_openapi::api::core::v1::Pod> =
        Api::namespaced(cluster.admin.clone(), &namespace);
    for kind in KINDS {
        let name = kind.resource().trim_end_matches('s');
        let mut runs = manifest(kind, name, &helper);
        match kind {
            Kind::Deployment => {}
            Kind::StatefulSet => runs["spec"]["replicas"] = json!(2),
            Kind::DaemonSet => {
                runs["spec"]["updateStrategy"] = json!({
                    "type": "RollingUpdate",
                    "rollingUpdate": { "maxSurge": 1, "maxUnavailable": 0 },
                });
            }
        }
        let replicas = if kind == Kind::StatefulSet { 2 } else { 1 };
        let template = &mut runs["spec"]["template"]["spec"];
        template["nodeSelector"] = json!({ "kubernetes.io/hostname": node });
        template["tolerations"] = json!([{ "operator": "Exists" }]);
        template["terminationGracePeriodSeconds"] = json!(0);
        template["containers"][0]["imagePullPolicy"] = json!("Never");
        template["containers"][0]["command"] =
            json!(["bash", "-c", "coproc S { read; }; read -u \"${S[0]}\""]);
        let api = kind.api(&cluster, &namespace);
        api.create(
            &PostParams::default(),
            &serde_json::from_value(runs).unwrap(),
        )
        .await
        .unwrap();
        revised(&cluster, &namespace, kind, name, 1).await;
        let listed = || async {
            pods.list(&ListParams::default().labels(&format!("app={name}")))
                .await
                .unwrap()
                .items
        };
        let ready_pods = |count: usize| async move {
            let ready = listed().await.into_iter().filter(|pod| {
                pod.status
                    .as_ref()
                    .and_then(|status| status.conditions.as_ref())
                    .into_iter()
                    .flatten()
                    .any(|condition| condition.type_ == "Ready" && condition.status == "True")
            });
            ready.count() == count
        };
        eventually(&format!("{kind:?}'s pods run"), || ready_pods(replicas)).await;
        let before: Vec<String> = listed()
            .await
            .into_iter()
            .filter_map(|pod| pod.metadata.uid)
            .collect();
        set_image(&api, name, "twigo.invalid/never:1").await;
        revised(&cluster, &namespace, kind, name, 2).await;
        eventually(&format!("{kind:?}'s new pod cannot pull"), || async {
            listed()
                .await
                .iter()
                .flat_map(|pod| {
                    pod.status
                        .iter()
                        .flat_map(|status| status.container_statuses.iter().flatten())
                })
                .any(|container| {
                    container
                        .state
                        .as_ref()
                        .and_then(|state| state.waiting.as_ref())
                        .and_then(|waiting| waiting.reason.as_deref())
                        == Some("ErrImageNeverPull")
                })
        })
        .await;
        let path = kind.path(&namespace, name);
        settled(&cluster.admin, &path).await;
        let before = &before;
        let ran_before = |ran: bool| async move {
            let mut names: Vec<String> = listed()
                .await
                .into_iter()
                .filter(|pod| {
                    pod.metadata
                        .uid
                        .as_ref()
                        .is_some_and(|uid| before.contains(uid))
                        == ran
                })
                .filter_map(|pod| pod.metadata.name)
                .collect();
            names.sort();
            names
        };
        let sorted = |mut names: Vec<String>| {
            names.sort();
            names
        };

        let planned = planned_back(&core, &window, &cluster, kind, &namespace, name, 1).await;
        let waits = planned
            .consequences
            .iter()
            .any(|said| said.contains("not ready"));
        assert_eq!(
            waits,
            kind == Kind::StatefulSet,
            "{kind:?}: {:?}",
            planned.consequences
        );
        let (running, broken) = (ran_before(true).await, ran_before(false).await);
        assert!(!running.is_empty(), "{kind:?}: a pod runs the revision");
        assert_eq!(sorted(replaces(&planned)), broken, "{kind:?}");
        let told = run(&core, &window, &planned, None).await.unwrap();
        assert!(
            matches!(told.last(), Some(OperationEvent::Done { .. })),
            "{told:?}"
        );
        assert_eq!(image(&read(&cluster.admin, &path).await), &json!(helper));

        let back = plan(&core, &window, undo(&cluster)).await.unwrap();
        assert_eq!(
            sorted(replaces(&back)),
            ran_before(true).await,
            "{kind:?}: the undo leaves the pods of the revision it returns to"
        );
        core.command_cancel(&window, back.id);
        if kind != Kind::StatefulSet {
            eventually(&format!("{kind:?} runs its revision again"), || async {
                let object = read(&cluster.admin, &path).await;
                let status = &object["status"];
                let (updated, ready) = match kind {
                    Kind::DaemonSet => (&status["updatedNumberScheduled"], &status["numberReady"]),
                    _ => (&status["updatedReplicas"], &status["readyReplicas"]),
                };
                status["observedGeneration"] == object["metadata"]["generation"]
                    && updated == 1
                    && ready == 1
            })
            .await;
        }
    }
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_stateful_set_whose_controller_made_no_revision_of_its_template_runs_none() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("rollback-unsynced").await;
    let quotas: Api<k8s_openapi::api::core::v1::ResourceQuota> =
        Api::namespaced(cluster.admin.clone(), &namespace);
    let quota = json!({
        "metadata": { "name": "revisions" },
        "spec": { "hard": { "count/controllerrevisions.apps": "1" } },
    });
    quotas
        .create(
            &PostParams::default(),
            &serde_json::from_value(quota).unwrap(),
        )
        .await
        .unwrap();
    eventually("the quota counts revisions", || async {
        quotas
            .get("revisions")
            .await
            .unwrap()
            .status
            .and_then(|status| status.used)
            .is_some_and(|used| used.contains_key("count/controllerrevisions.apps"))
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let space = &cluster.context;
    let kind = Kind::StatefulSet;
    workload(&cluster, &namespace, kind, "db", &["fake:1"]).await;
    let path = kind.path(&namespace, "db");
    let first = owned(&cluster, &namespace, kind, "db").await[0]["metadata"]["name"].clone();
    eventually("the status names the first revision", || async {
        read(&cluster.admin, &path).await["status"]["updateRevision"] == first
    })
    .await;
    set_image(&kind.api(&cluster, &namespace), "db", "fake:2").await;
    let held = settled(&cluster.admin, &path).await;
    assert_eq!(held["status"]["updateRevision"], first);
    assert_eq!(image(&held), &json!("fake:2"));

    let revisions = history(&core, space, kind, &namespace, "db")
        .await
        .revisions;
    let runs: Vec<(&str, bool)> = revisions
        .iter()
        .map(|revision| (revision.name.as_str(), revision.current))
        .collect();
    assert_eq!(runs, [(first.as_str().unwrap(), false)]);
    let previewed = preview(
        &core,
        &window,
        space,
        kind.target(&namespace, "db"),
        &revisions[0].name,
    )
    .await
    .unwrap();
    let planned = plan(&core, &window, rollback(&cluster, ready(previewed)))
        .await
        .unwrap();
    let told = run(&core, &window, &planned, None).await.unwrap();
    assert_eq!(
        done(&told),
        ("Rolled back stateful set db to revision 1", None)
    );
    cluster.delete(&namespace).await;
}

/// A StatefulSet of two pods on [`NODE`] whose template is `image`.
async fn two_pods(cluster: &Cluster, namespace: &str, name: &str, image: &str) {
    let mut object = manifest(Kind::StatefulSet, name, image);
    object["spec"]["replicas"] = json!(2);
    Kind::StatefulSet
        .api(cluster, namespace)
        .create(
            &PostParams::default(),
            &serde_json::from_value(object).unwrap(),
        )
        .await
        .unwrap();
    revised(cluster, namespace, Kind::StatefulSet, name, 1).await;
}

/// The names of the workload's ready pods, sorted, and the revisions they
/// run, by the label `revision` their controller gives them.
async fn running(
    cluster: &Cluster,
    namespace: &str,
    name: &str,
    revision: &str,
) -> (Vec<String>, Vec<String>) {
    let mut pods: Vec<(String, String)> =
        Api::<k8s_openapi::api::core::v1::Pod>::namespaced(cluster.admin.clone(), namespace)
            .list(&ListParams::default().labels(&format!("app={name}")))
            .await
            .unwrap()
            .items
            .into_iter()
            .filter(|pod| {
                pod.status
                    .as_ref()
                    .and_then(|status| status.conditions.as_ref())
                    .into_iter()
                    .flatten()
                    .any(|condition| condition.type_ == "Ready" && condition.status == "True")
            })
            .map(|pod| {
                let labels = pod.metadata.labels.unwrap_or_default();
                let runs = labels.get(revision).cloned();
                (pod.metadata.name.unwrap(), runs.unwrap_or_default())
            })
            .collect();
    pods.sort();
    pods.into_iter().unzip()
}

/// Waits until both pods of the StatefulSet run `revision` and are ready.
async fn run_on(cluster: &Cluster, namespace: &str, name: &str, revision: &str) {
    eventually(&format!("{name}'s pods run {revision}"), || async {
        running(cluster, namespace, name, REVISION_HASH).await.1 == [revision, revision]
    })
    .await;
}

/// Puts a copy of the StatefulSet's revision `revision` in its place, its
/// data holding `"creationTimestamp": null` as a controller before
/// Kubernetes 1.34 wrote it, and waits until its pods run the copy, whose
/// name it answers.
async fn aged(cluster: &Cluster, namespace: &str, name: &str, revision: &str) -> String {
    let kind = Kind::StatefulSet;
    let revisions = kind.revisions(cluster, namespace);
    let original = serde_json::to_value(revisions.get(revision).await.unwrap()).unwrap();
    let mut data = original["data"].clone();
    data["spec"]["template"]["metadata"]["creationTimestamp"] = Value::Null;
    let copy = format!("{name}-aged");
    let object = json!({
        "apiVersion": "apps/v1",
        "kind": "ControllerRevision",
        "metadata": {
            "name": copy,
            "labels": { "app": name },
            "ownerReferences": original["metadata"]["ownerReferences"],
        },
        "data": data,
        "revision": original["revision"],
    });
    revisions
        .create(
            &PostParams::default(),
            &serde_json::from_value(object).unwrap(),
        )
        .await
        .unwrap();
    revisions
        .delete(revision, &Default::default())
        .await
        .unwrap();
    let poke = json!({ "metadata": { "annotations": { "twigo.test/poke": "aged" } } });
    kind.api(cluster, namespace)
        .patch(name, &PatchParams::default(), &Patch::Merge(poke))
        .await
        .unwrap();
    run_on(cluster, namespace, name, &copy).await;
    copy
}

/// Holds the StatefulSet's pods where they run: none is available for an
/// hour, so its controller replaces none.
async fn held(cluster: &Cluster, namespace: &str, name: &str) {
    let held = json!({ "spec": { "minReadySeconds": 3600 } });
    Kind::StatefulSet
        .api(cluster, namespace)
        .patch(name, &PatchParams::default(), &Patch::Merge(held))
        .await
        .unwrap();
}

/// What a rollback's plan to revision `number` says first of the pods it
/// lists.
fn replacing(listed: &[String], number: u64) -> String {
    if listed.is_empty() {
        format!(
            "None of its pods is replaced: those it would replace run revision {number}'s template already."
        )
    } else {
        "Its pods are replaced in turn, as its update strategy says.".to_owned()
    }
}

/// The revision the StatefulSet's controller took for its template, once it
/// synced.
async fn taken(cluster: &Cluster, path: &str) -> String {
    eventually("the controller syncs", || async {
        let object = read(&cluster.admin, path).await;
        object["status"]["observedGeneration"] == object["metadata"]["generation"]
    })
    .await;
    let object = read(&cluster.admin, path).await;
    object["status"]["updateRevision"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_stateful_set_s_rollback_replaces_the_pods_of_a_revision_its_controller_writes_anew() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("rollback-aged").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let space = &cluster.context;
    let kind = Kind::StatefulSet;
    for (name, aging) in [("aged", true), ("kept", false)] {
        two_pods(&cluster, &namespace, name, "fake:1").await;
        let first = owned(&cluster, &namespace, kind, name).await[0]["metadata"]["name"]
            .as_str()
            .unwrap()
            .to_owned();
        run_on(&cluster, &namespace, name, &first).await;
        let target = if aging {
            aged(&cluster, &namespace, name, &first).await
        } else {
            first
        };
        held(&cluster, &namespace, name).await;
        set_image(&kind.api(&cluster, &namespace), name, "fake:2").await;
        revised(&cluster, &namespace, kind, name, 2).await;
        let path = kind.path(&namespace, name);
        settled(&cluster.admin, &path).await;
        let (pods, revisions) = running(&cluster, &namespace, name, REVISION_HASH).await;
        assert_eq!(revisions, [target.as_str(), target.as_str()], "{name}");

        let previewed = preview(
            &core,
            &window,
            space,
            kind.target(&namespace, name),
            &target,
        )
        .await
        .unwrap();
        let planned = plan(&core, &window, rollback(&cluster, ready(previewed)))
            .await
            .unwrap();
        let told = run(&core, &window, &planned, None).await.unwrap();
        assert!(done(&told).1.is_some(), "{name}: {told:?}");
        let taken = taken(&cluster, &path).await;
        let replaced = if taken == target { Vec::new() } else { pods };
        let mut listed = replaces(&planned);
        listed.sort();
        assert_eq!(listed, replaced, "{name}: its controller took {taken}");
        assert_eq!(planned.consequences[0], replacing(&listed, 1), "{name}");
    }
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn an_undo_to_a_revision_an_older_release_wrote_replaces_its_pods() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("undo-aged").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let space = &cluster.context;
    let kind = Kind::StatefulSet;
    two_pods(&cluster, &namespace, "back", "fake:0").await;
    set_image(&kind.api(&cluster, &namespace), "back", "fake:1").await;
    revised(&cluster, &namespace, kind, "back", 2).await;
    let revisions = history(&core, space, kind, &namespace, "back")
        .await
        .revisions;
    run_on(&cluster, &namespace, "back", &revisions[0].name).await;
    let former = aged(&cluster, &namespace, "back", &revisions[0].name).await;
    held(&cluster, &namespace, "back").await;
    let path = kind.path(&namespace, "back");
    settled(&cluster.admin, &path).await;

    let previewed = preview(
        &core,
        &window,
        space,
        kind.target(&namespace, "back"),
        &revisions[1].name,
    )
    .await
    .unwrap();
    let planned = plan(&core, &window, rollback(&cluster, ready(previewed)))
        .await
        .unwrap();
    let told = run(&core, &window, &planned, None).await.unwrap();
    assert!(done(&told).1.is_some(), "{told:?}");
    let (pods, running_on) = running(&cluster, &namespace, "back", REVISION_HASH).await;
    assert_eq!(running_on, [former.as_str(), former.as_str()]);

    let back = plan(&core, &window, undo(&cluster)).await.unwrap();
    let told = run(&core, &window, &back, None).await.unwrap();
    assert!(
        matches!(told.last(), Some(OperationEvent::Done { .. })),
        "{told:?}"
    );
    let taken = taken(&cluster, &path).await;
    let replaced = if taken == former { Vec::new() } else { pods };
    let mut listed = replaces(&back);
    listed.sort();
    assert_eq!(listed, replaced, "its controller took {taken}");
    assert_eq!(back.consequences[0], replacing(&listed, 2));
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_stateful_set_s_rollback_to_an_aged_revision_keeps_the_pods_of_its_fresh_twin() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("rollback-twin").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let space = &cluster.context;
    let kind = Kind::StatefulSet;
    let path = kind.path(&namespace, "db");
    two_pods(&cluster, &namespace, "db", "fake:1").await;
    let first = owned(&cluster, &namespace, kind, "db").await[0]["metadata"]["name"]
        .as_str()
        .unwrap()
        .to_owned();
    run_on(&cluster, &namespace, "db", &first).await;
    let aged = aged(&cluster, &namespace, "db", &first).await;
    set_image(&kind.api(&cluster, &namespace), "db", "fake:2").await;
    revised(&cluster, &namespace, kind, "db", 2).await;
    run_on(&cluster, &namespace, "db", &taken(&cluster, &path).await).await;
    let back = || async {
        let previewed = preview(&core, &window, space, kind.target(&namespace, "db"), &aged)
            .await
            .unwrap();
        let planned = plan(&core, &window, rollback(&cluster, ready(previewed)))
            .await
            .unwrap();
        let told = run(&core, &window, &planned, None).await.unwrap();
        assert!(
            matches!(told.last(), Some(OperationEvent::Done { .. })),
            "{told:?}"
        );
        planned
    };
    back().await;
    let fresh = taken(&cluster, &path).await;
    let version = cluster.admin.apiserver_version().await.unwrap();
    let minor: u32 = version.minor.trim_end_matches('+').parse().unwrap();
    if minor >= 34 {
        assert_ne!(fresh, aged, "{}", version.git_version);
    }
    run_on(&cluster, &namespace, "db", &fresh).await;
    held(&cluster, &namespace, "db").await;
    set_image(&kind.api(&cluster, &namespace), "db", "fake:3").await;
    taken(&cluster, &path).await;
    settled(&cluster.admin, &path).await;
    let (pods, runs) = running(&cluster, &namespace, "db", REVISION_HASH).await;
    assert_eq!(runs, [fresh.as_str(), fresh.as_str()]);
    let number = history(&core, space, kind, &namespace, "db")
        .await
        .revisions
        .into_iter()
        .find(|revision| revision.name == aged)
        .unwrap()
        .number;

    let planned = back().await;
    let taken = taken(&cluster, &path).await;
    let replaced = if taken == fresh { Vec::new() } else { pods };
    let mut listed = replaces(&planned);
    listed.sort();
    assert_eq!(listed, replaced, "its controller took {taken}");
    assert_eq!(planned.consequences[0], replacing(&listed, number));
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_deployment_s_rollback_to_a_twin_keeps_the_pods_of_the_older_one() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("rollback-twins").await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, _) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let space = &cluster.context;
    let kind = Kind::Deployment;
    let mut object = manifest(kind, "web", "fake:1");
    object["spec"]["minReadySeconds"] = json!(3600);
    object["spec"]["progressDeadlineSeconds"] = json!(7200);
    object["spec"]["strategy"] = json!({
        "type": "RollingUpdate",
        "rollingUpdate": { "maxSurge": 1, "maxUnavailable": 0 },
    });
    let api = kind.api(&cluster, &namespace);
    api.create(
        &PostParams::default(),
        &serde_json::from_value(object).unwrap(),
    )
    .await
    .unwrap();
    revised(&cluster, &namespace, kind, "web", 1).await;
    set_image(&api, "web", "fake:2").await;
    revised(&cluster, &namespace, kind, "web", 2).await;
    eventually("a pod of each revision runs", || async {
        running(&cluster, &namespace, "web", TEMPLATE_HASH)
            .await
            .0
            .len()
            == 2
    })
    .await;
    let first = owned(&cluster, &namespace, kind, "web")
        .await
        .into_iter()
        .find(|replica_set| image(replica_set) == "fake:1")
        .unwrap();
    let mut template = first["spec"]["template"].clone();
    template["metadata"]["labels"][TEMPLATE_HASH] = json!("twin");
    let twin = json!({
        "apiVersion": "apps/v1",
        "kind": "ReplicaSet",
        "metadata": {
            "name": "web-twin",
            "labels": { "app": "web", TEMPLATE_HASH: "twin" },
            "ownerReferences": first["metadata"]["ownerReferences"],
        },
        "spec": {
            "replicas": 0,
            "selector": { "matchLabels": { "app": "web", TEMPLATE_HASH: "twin" } },
            "template": template,
        },
    });
    kind.revisions(&cluster, &namespace)
        .create(
            &PostParams::default(),
            &serde_json::from_value(twin).unwrap(),
        )
        .await
        .unwrap();
    let path = kind.path(&namespace, "web");
    settled(&cluster.admin, &path).await;
    let (pods, runs) = running(&cluster, &namespace, "web", TEMPLATE_HASH).await;
    assert!(
        runs.contains(
            &first["metadata"]["labels"][TEMPLATE_HASH]
                .as_str()
                .unwrap()
                .to_owned()
        ),
        "{runs:?}"
    );

    let previewed = preview(
        &core,
        &window,
        space,
        kind.target(&namespace, "web"),
        "web-twin",
    )
    .await
    .unwrap();
    let planned = plan(&core, &window, rollback(&cluster, ready(previewed)))
        .await
        .unwrap();
    let told = run(&core, &window, &planned, None).await.unwrap();
    assert!(
        matches!(told.last(), Some(OperationEvent::Done { .. })),
        "{told:?}"
    );
    eventually("the controller numbers its new replica set", || async {
        read(&cluster.admin, &path).await["metadata"]["annotations"][REVISION] == "3"
    })
    .await;
    let taken = owned(&cluster, &namespace, kind, "web")
        .await
        .into_iter()
        .find(|replica_set| replica_set["metadata"]["annotations"][REVISION] == "3")
        .unwrap();
    let hash = &taken["metadata"]["labels"][TEMPLATE_HASH];
    let replaced: Vec<&String> = pods
        .iter()
        .zip(&runs)
        .filter(|(_, runs)| *hash != runs.as_str())
        .map(|(pod, _)| pod)
        .collect();
    let mut listed = replaces(&planned);
    listed.sort();
    assert_eq!(
        listed.iter().collect::<Vec<_>>(),
        replaced,
        "its controller took {}",
        taken["metadata"]["name"]
    );
    cluster.delete(&namespace).await;
}
