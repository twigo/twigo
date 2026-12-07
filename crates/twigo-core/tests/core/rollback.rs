use serde_json::{Value, json};
use twigo_core::testing;
use twigo_ipc::{CompareWorkloadRevisions, Gvr, ResourceRef};

fn replica_set(name: &str, revision: &str, metadata: Value) -> Value {
    json!({
        "apiVersion": "apps/v1",
        "kind": "ReplicaSet",
        "metadata": {
            "name": name,
            "namespace": "a",
            "uid": format!("{name}-uid"),
            "labels": { "app": "web" },
            "annotations": { "deployment.kubernetes.io/revision": revision },
            "ownerReferences": [{
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "name": "web",
                "uid": "web-uid",
                "controller": true,
            }],
        },
        "spec": { "template": {
            "metadata": metadata,
            "spec": { "containers": [{ "name": "app", "image": "web:1" }] },
        } },
    })
}

#[tokio::test]
async fn a_comparison_leaves_out_the_null_fields_the_equality_ignores() {
    let cluster = testing::Cluster::default();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster
        .core(&testing::kubeconfig(&[], None), data.path())
        .await;
    cluster.fake.put(
        "apps",
        "deployments",
        Some("a"),
        json!({
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "metadata": { "name": "web", "namespace": "a", "uid": "web-uid" },
            "spec": {
                "selector": { "matchLabels": { "app": "web" } },
                "template": {
                    "metadata": { "labels": { "app": "web" } },
                    "spec": { "containers": [{ "name": "app", "image": "web:1" }] },
                },
            },
        }),
    );
    let labels = json!({ "app": "web" });
    let written = json!({ "creationTimestamp": null, "labels": labels });
    cluster.fake.put(
        "apps",
        "replicasets",
        Some("a"),
        replica_set("web-1", "1", written),
    );
    cluster.fake.put(
        "apps",
        "replicasets",
        Some("a"),
        replica_set("web-2", "2", json!({ "labels": labels })),
    );

    let space = core.space_open("kind-a").await.unwrap();
    let compared = core
        .revisions_compare(CompareWorkloadRevisions {
            space: space.id,
            target: ResourceRef {
                gvr: Gvr {
                    group: "apps".to_owned(),
                    version: "v1".to_owned(),
                    resource: "deployments".to_owned(),
                },
                namespaced: true,
                namespace: Some("a".to_owned()),
                name: "web".to_owned(),
            },
            from: "web-1".to_owned(),
            to: "web-2".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(compared.from, compared.to);
    assert_eq!(compared.from["metadata"], json!({ "labels": labels }));
}
