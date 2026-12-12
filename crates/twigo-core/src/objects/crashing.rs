//! What an open workload says of the pods of its namespace that fail, over the fake API server.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::timeout;
use twigo_cache::fake::Fake;
use twigo_kinds::{DEPLOYMENTS, Resource};
use twigo_kube::client::Budgets;

use super::*;

const NAMESPACE: &str = "payments";

const OVERVIEW: ObjectParts = ObjectParts {
    overview: true,
    manifest: false,
    events: false,
    related: false,
    usage: false,
    history: false,
};

fn template(image: &str) -> Value {
    json!({
        "metadata": { "labels": { "app": "checkout-api" } },
        "spec": { "containers": [{ "name": "api", "image": image }] },
    })
}

fn put(fake: &Fake, group: &str, resource: &str, object: Value) {
    fake.put(group, resource, Some(NAMESPACE), object);
}

/// `checkout-api`, whose revision 4 wants two pods and has none ready, while the three pods of
/// revision 3 run.
fn rolling_out(fake: &Fake) {
    put(
        fake,
        "apps",
        "deployments",
        json!({
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "metadata": {
                "name": "checkout-api",
                "namespace": NAMESPACE,
                "uid": "uid-checkout-api",
                "creationTimestamp": "2026-12-01T10:00:00Z",
                "annotations": { "deployment.kubernetes.io/revision": "4" },
            },
            "spec": {
                "replicas": 5,
                "selector": { "matchLabels": { "app": "checkout-api" } },
                "template": template("checkout-api:4"),
            },
            "status": {
                "replicas": 5,
                "updatedReplicas": 2,
                "readyReplicas": 3,
                "availableReplicas": 3,
                "conditions": [],
            },
        }),
    );
    for (revision, wanted, ready) in [(3, 3, 3), (4, 2, 0)] {
        put(
            fake,
            "apps",
            "replicasets",
            json!({
                "apiVersion": "apps/v1",
                "kind": "ReplicaSet",
                "metadata": {
                    "name": format!("checkout-api-{revision}"),
                    "namespace": NAMESPACE,
                    "uid": format!("uid-checkout-api-{revision}"),
                    "creationTimestamp": format!("2026-12-01T10:0{revision}:00Z"),
                    "annotations": {
                        "deployment.kubernetes.io/revision": revision.to_string(),
                    },
                    "ownerReferences": [{
                        "apiVersion": "apps/v1",
                        "kind": "Deployment",
                        "name": "checkout-api",
                        "uid": "uid-checkout-api",
                        "controller": true,
                    }],
                },
                "spec": {
                    "replicas": wanted,
                    "template": template(&format!("checkout-api:{revision}")),
                },
                "status": { "replicas": wanted, "readyReplicas": ready },
            }),
        );
    }
}

fn pod(fake: &Fake, name: &str, replica_set: &str, status: &str) {
    put(
        fake,
        "",
        "pods",
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "name": name,
                "namespace": NAMESPACE,
                "uid": format!("uid-{name}"),
                "ownerReferences": [{
                    "apiVersion": "apps/v1",
                    "kind": "ReplicaSet",
                    "name": replica_set,
                    "uid": format!("uid-{replica_set}"),
                    "controller": true,
                }],
            },
            "status": { "printed": status },
        }),
    );
}

fn cluster() -> Fake {
    let fake = Fake::default();
    fake.print(
        "",
        "pods",
        &[
            ("Name", "string"),
            ("Ready", "string"),
            ("Status", "string"),
        ],
        |object| {
            vec![
                object["metadata"]["name"].clone(),
                json!("0/1"),
                object["status"]["printed"].clone(),
            ]
        },
    );
    rolling_out(&fake);
    for at in 0..2 {
        pod(
            &fake,
            &format!("checkout-api-4-{at}"),
            "checkout-api-4",
            "CrashLoopBackOff",
        );
    }
    fake
}

struct Page {
    fake: Fake,
    hub: Hub,
    _clients: Arc<twigo_kube::client::Clients>,
    opened: Opened,
    batches: mpsc::UnboundedReceiver<ObjectBatch>,
    sentence: Option<String>,
}

impl Page {
    fn open(fake: Fake) -> Self {
        let (hub, clients) = fake.hub(Budgets::default());
        let object = hub
            .object(
                "kind-test",
                DEPLOYMENTS.resource(),
                Some(NAMESPACE.to_owned()),
                "checkout-api",
            )
            .unwrap();
        let (sender, batches) = mpsc::unbounded_channel();
        let opened = Opened::spawn(
            hub.clone(),
            Target {
                context: "kind-test".to_owned(),
                namespace: Some(NAMESPACE.to_owned()),
            },
            object,
            OVERVIEW,
            None,
            move |batch| sender.send(batch).is_ok(),
        );
        Self {
            fake,
            hub,
            _clients: clients,
            opened,
            batches,
            sentence: None,
        }
    }

    /// Reads batches until the header's sentence is `wanted`.
    async fn until_it_says(&mut self, wanted: &str) -> Overview {
        let waited = async {
            loop {
                let batch = self.batches.recv().await.expect("the page runs");
                self.opened.ack(batch.seq);
                if let Some(overview) = batch.overview {
                    let sentence: String = overview
                        .header
                        .sentence
                        .iter()
                        .filter_map(|span| match span {
                            twigo_ipc::Span::Text { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect();
                    self.sentence = Some(sentence.clone());
                    if sentence == wanted {
                        return overview;
                    }
                }
            }
        };
        timeout(Duration::from_secs(600), waited)
            .await
            .unwrap_or_else(|_| panic!("the page said {wanted:?}, not {:?}", self.sentence))
    }
}

#[tokio::test(start_paused = true)]
async fn a_deployment_whose_pods_crash_says_so_until_they_run_again() {
    let mut page = Page::open(cluster());
    let overview = page
        .until_it_says("Revision 4 crashes on start; 3 of 5 pods still run revision 3.")
        .await;
    let rollout = overview
        .sections
        .iter()
        .find(|section| section.id == "core.rollout")
        .unwrap();
    let [Block::Replicas(replicas)] = &rollout.blocks[..] else {
        panic!("the rollout's lines: {:?}", rollout.blocks);
    };
    assert_eq!(
        replicas
            .groups
            .iter()
            .map(|group| group.crashing)
            .collect::<Vec<_>>(),
        [0, 2]
    );
    assert_eq!(page.hub.subscribers("pods"), 1);

    for at in 0..2 {
        pod(
            &page.fake,
            &format!("checkout-api-4-{at}"),
            "checkout-api-4",
            "Running",
        );
    }
    page.until_it_says("Rolling out revision 4: 2/5 updated, 3/5 ready")
        .await;
}

#[tokio::test(start_paused = true)]
async fn the_pods_are_read_only_while_the_overview_is_shown_and_never_by_a_kind_that_owns_none() {
    let mut page = Page::open(cluster());
    page.until_it_says("Revision 4 crashes on start; 3 of 5 pods still run revision 3.")
        .await;
    page.opened.set_parts(ObjectParts {
        overview: false,
        manifest: true,
        ..OVERVIEW
    });
    tokio::time::sleep(Duration::from_secs(5)).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(page.hub.subscribers("pods"), 0, "the pods are let go");
    drop(page);

    let fake = cluster();
    put(
        &fake,
        "",
        "configmaps",
        json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": { "name": "settings", "namespace": NAMESPACE, "uid": "uid-settings" },
            "data": { "key": "value" },
        }),
    );
    let (hub, _clients) = fake.hub(Budgets::default());
    let object = hub
        .object(
            "kind-test",
            Resource {
                group: String::new(),
                version: "v1".to_owned(),
                resource: "configmaps".to_owned(),
                namespaced: true,
            },
            Some(NAMESPACE.to_owned()),
            "settings",
        )
        .unwrap();
    let (sender, mut batches) = mpsc::unbounded_channel();
    let opened = Opened::spawn(
        hub.clone(),
        Target {
            context: "kind-test".to_owned(),
            namespace: Some(NAMESPACE.to_owned()),
        },
        object,
        OVERVIEW,
        None,
        move |batch| sender.send(batch).is_ok(),
    );
    loop {
        let batch = batches.recv().await.unwrap();
        opened.ack(batch.seq);
        if batch.overview.is_some() {
            break;
        }
    }
    assert_eq!(hub.subscribers("pods"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_deployment_whose_pods_the_cluster_refuses_says_what_it_always_did() {
    let fake = cluster();
    fake.state()
        .forbidden
        .insert(format!("/api/v1/namespaces/{NAMESPACE}/pods"));
    let mut page = Page::open(fake);
    page.until_it_says("Rolling out revision 4: 2/5 updated, 3/5 ready")
        .await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(
        page.sentence.as_deref(),
        Some("Rolling out revision 4: 2/5 updated, 3/5 ready")
    );
}
