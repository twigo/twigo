//! What an open workload says of the pods of its namespace that fail, over the fake API server.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::timeout;
use twigo_cache::fake::{Fake, Streams};
use twigo_kinds::{DEPLOYMENTS, REPLICA_SETS, Resource};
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

fn pod(fake: &Fake, name: &str, replica_set: &str, status: &str, restarts: &str) {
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
            "status": { "printed": status, "restarts": restarts },
        }),
    );
}

fn cluster() -> Fake {
    let fake = Fake::default();
    fake.print_pods();
    rolling_out(&fake);
    for (at, restarts) in ["12 (2m ago)", "9 (30s ago)"].into_iter().enumerate() {
        pod(
            &fake,
            &format!("checkout-api-4-{at}"),
            "checkout-api-4",
            "CrashLoopBackOff",
            restarts,
        );
    }
    fake
}

fn back_off(fake: &Fake, pod: &str, count: u64, last: &str) {
    put(
        fake,
        "events.k8s.io",
        "events",
        json!({
            "apiVersion": "events.k8s.io/v1",
            "kind": "Event",
            "metadata": { "name": format!("{pod}.back-off"), "namespace": NAMESPACE },
            "regarding": { "kind": "Pod", "namespace": NAMESPACE, "name": pod, "uid": format!("uid-{pod}") },
            "reason": "BackOff",
            "type": "Warning",
            "note": "Back-off restarting failed container api",
            "reportingController": "kubelet",
            "eventTime": "2026-12-01T10:00:00.000000Z",
            "series": { "count": count, "lastObservedTime": last },
        }),
    );
}

fn back_off_row(overview: &Overview) -> Option<String> {
    let changes = overview
        .sections
        .iter()
        .find(|section| section.id == "core.changes")?;
    let rows = changes.blocks.iter().filter_map(|block| match block {
        Block::Fields { fields } => Some(fields),
        _ => None,
    });
    match &rows.flatten().find(|field| field.label == "BackOff")?.value {
        twigo_ipc::Value::Text { text } => Some(text.clone()),
        twigo_ipc::Value::Spans { spans } => Some(
            spans
                .iter()
                .map(|span| match span {
                    twigo_ipc::Span::Text { text } => text.as_str(),
                    twigo_ipc::Span::Ago { at } | twigo_ipc::Span::Until { at } => at.as_str(),
                })
                .collect(),
        ),
        other => panic!("{other:?}"),
    }
}

fn sentence(overview: &Overview) -> String {
    overview
        .header
        .sentence
        .iter()
        .filter_map(|span| match span {
            twigo_ipc::Span::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

struct Page {
    fake: Fake,
    hub: Hub,
    _clients: Arc<twigo_kube::client::Clients>,
    opened: Opened,
    batches: mpsc::UnboundedReceiver<ObjectBatch>,
    sentence: Option<String>,
}

fn unread(overview: &Overview) -> Option<String> {
    field_text(overview, "core.diagnostics", "Pods")
}

fn field_text(overview: &Overview, section: &str, label: &str) -> Option<String> {
    overview
        .sections
        .iter()
        .filter(|found| found.id == section)
        .flat_map(|section| &section.blocks)
        .find_map(|block| match block {
            Block::Fields { fields } => fields.iter().find(|field| field.label == label),
            _ => None,
        })
        .and_then(|field| match &field.value {
            twigo_ipc::Value::Text { text } => Some(text.clone()),
            _ => None,
        })
}

fn deployment_page(hub: &Hub, name: &str) -> (Opened, mpsc::UnboundedReceiver<ObjectBatch>) {
    page_of(hub, DEPLOYMENTS.resource(), name)
}

fn page_of(
    hub: &Hub,
    resource: Resource,
    name: &str,
) -> (Opened, mpsc::UnboundedReceiver<ObjectBatch>) {
    let object = hub
        .object("kind-test", resource, Some(NAMESPACE.to_owned()), name)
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
        Lent::default(),
        move |batch| sender.send(batch).is_ok(),
    );
    (opened, batches)
}

impl Page {
    fn open(fake: Fake) -> Self {
        Self::of(fake, DEPLOYMENTS.resource(), "checkout-api")
    }

    fn of(fake: Fake, resource: Resource, name: &str) -> Self {
        let (hub, clients) = fake.hub(Budgets::default());
        let (opened, batches) = page_of(&hub, resource, name);
        Self {
            fake,
            hub,
            _clients: clients,
            opened,
            batches,
            sentence: None,
        }
    }

    async fn until_it_counts(&mut self, wanted: &str) -> Overview {
        let waited = async {
            loop {
                let batch = self.batches.recv().await.expect("the page runs");
                self.opened.ack(batch.seq);
                if let Some(overview) = batch.overview {
                    let said = back_off_row(&overview);
                    if said.as_deref() == Some(wanted) {
                        return overview;
                    }
                    self.sentence = said;
                }
            }
        };
        timeout(Duration::from_secs(600), waited)
            .await
            .unwrap_or_else(|_| panic!("the page counted {wanted:?}, not {:?}", self.sentence))
    }

    async fn until_unread(&mut self, wanted: &str) -> Overview {
        self.until_pods_say(Some(wanted)).await
    }

    async fn until_read(&mut self) -> Overview {
        self.until_pods_say(None).await
    }

    async fn until_pods_say(&mut self, wanted: Option<&str>) -> Overview {
        let waited = async {
            loop {
                let batch = self.batches.recv().await.expect("the page runs");
                self.opened.ack(batch.seq);
                if let Some(overview) = batch.overview {
                    self.sentence = unread(&overview);
                    if self.sentence.as_deref() == wanted {
                        return overview;
                    }
                }
            }
        };
        timeout(Duration::from_secs(600), waited)
            .await
            .unwrap_or_else(|_| panic!("the page said {:?}, not {wanted:?}", self.sentence))
    }

    async fn batches_until_it_rests(&mut self) -> Vec<ObjectBatch> {
        let mut said = Vec::new();
        while let Ok(Some(batch)) = timeout(Duration::from_secs(90), self.batches.recv()).await {
            self.opened.ack(batch.seq);
            said.push(batch);
        }
        said
    }

    async fn overviews_until_it_rests(&mut self) -> Vec<Overview> {
        let said = self.batches_until_it_rests().await;
        said.into_iter()
            .filter_map(|batch| batch.overview)
            .collect()
    }

    async fn sentences_until_it_rests(&mut self) -> Vec<String> {
        let said = self.overviews_until_it_rests().await;
        said.iter().map(sentence).collect()
    }

    async fn until_it_says(&mut self, wanted: &str) -> Overview {
        let waited = async {
            loop {
                let batch = self.batches.recv().await.expect("the page runs");
                self.opened.ack(batch.seq);
                if let Some(overview) = batch.overview {
                    let sentence = sentence(&overview);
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
            "0",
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
    assert_eq!(page.hub.subscribers("events"), 0, "and so are the events");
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
        Lent::default(),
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

#[tokio::test(start_paused = true)]
async fn a_deployment_whose_pods_the_cluster_refuses_says_they_were_not_read() {
    let fake = cluster();
    fake.state()
        .forbidden
        .insert(format!("/api/v1/namespaces/{NAMESPACE}/pods"));
    let mut page = Page::open(fake);
    let overview = page.until_unread("not read: You may not watch pods.").await;
    assert_eq!(
        sentence(&overview),
        "Rolling out revision 4: 2/5 updated, 3/5 ready"
    );
}

#[tokio::test(start_paused = true)]
async fn a_deployment_whose_replica_sets_the_cluster_refuses_says_so_once() {
    let fake = cluster();
    fake.state()
        .forbidden
        .insert(format!("/apis/apps/v1/namespaces/{NAMESPACE}/replicasets"));
    let mut page = Page::open(fake);
    let said = page.overviews_until_it_rests().await;
    assert_eq!(
        said.last()
            .and_then(|overview| field_text(overview, "core.rollout", "ReplicaSets"))
            .as_deref(),
        Some("You may not watch replicasets.apps.")
    );
    assert_eq!(
        said.iter().filter_map(unread).collect::<Vec<_>>(),
        Vec::<String>::new()
    );
}

#[tokio::test(start_paused = true)]
async fn a_page_stops_saying_its_pods_were_not_read_once_the_cluster_lets_it_read_them() {
    let fake = all_running();
    let pods = format!("/api/v1/namespaces/{NAMESPACE}/pods");
    fake.state().forbidden.insert(pods.clone());
    let mut page = Page::of(fake, REPLICA_SETS.resource(), "checkout-api-1");
    page.until_unread("not read: You may not watch pods.").await;
    page.fake.state().forbidden.remove(&pods);
    page.until_read().await;
}

#[tokio::test(start_paused = true)]
async fn a_page_says_its_pods_were_not_read_once_the_cluster_stops_letting_it_read_them() {
    let mut page = Page::of(all_running(), REPLICA_SETS.resource(), "checkout-api-1");
    page.sentences_until_it_rests().await;
    page.fake
        .state()
        .forbidden
        .insert(format!("/api/v1/namespaces/{NAMESPACE}/pods"));
    page.fake.compact();
    page.fake.end_watches();
    page.until_unread("not read: You may not watch pods.").await;
}

#[tokio::test(start_paused = true)]
async fn a_page_whose_credentials_are_rejected_keeps_what_it_shows_and_says_only_that_it_is_old() {
    let fake = cluster();
    back_off(&fake, "checkout-api-4-0", 7, "2026-12-01T10:12:00.000000Z");
    let mut page = Page::open(fake);
    page.opened.set_parts(ObjectParts {
        overview: true,
        manifest: true,
        events: true,
        related: true,
        usage: false,
        history: true,
    });
    let shown = page.batches_until_it_rests().await;
    assert_eq!(shown.last().unwrap().status, ViewState::Ready);

    page.fake.state().unauthorized.extend([
        format!("/apis/apps/v1/namespaces/{NAMESPACE}/deployments"),
        format!("/apis/apps/v1/namespaces/{NAMESPACE}/replicasets"),
        format!("/apis/events.k8s.io/v1/namespaces/{NAMESPACE}/events"),
        format!("/api/v1/namespaces/{NAMESPACE}/pods"),
    ]);
    page.fake.end_watches();
    let refused = page.batches_until_it_rests().await;
    assert_eq!(
        refused.last().unwrap().status,
        ViewState::Stale {
            cause: ViewState::Unauthorized.refusal()
        }
    );
    page.fake.state().unauthorized.clear();
    let taken = page.batches_until_it_rests().await;
    assert_eq!(taken.last().unwrap().status, ViewState::Ready);
    for batch in refused.iter().chain(&taken) {
        assert!(batch.exists);
        assert!(
            batch.overview.is_none()
                && batch.manifest.is_none()
                && batch.events.is_none()
                && batch.related.is_none()
                && batch.history.is_none(),
            "{batch:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_page_whose_pods_join_panics_says_its_pods_were_not_read() {
    twigo_panic::inject::arm("pods join", 1);
    let mut page = Page::open(cluster());
    page.until_unread("not read: Twigo stopped reading the pods on an internal error")
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_deployment_counts_the_back_off_events_of_its_pods_that_fail() {
    let fake = cluster();
    back_off(&fake, "checkout-api-4-0", 7, "2026-12-01T10:12:00.000000Z");
    back_off(&fake, "checkout-api-4-1", 5, "2026-12-01T10:11:00.000000Z");
    back_off(&fake, "checkout-api-3-0", 40, "2026-12-01T10:13:00.000000Z");
    let mut page = Page::open(fake);
    page.until_it_counts("×12 · 2 pods · last 2026-12-01T10:12:00.000000Z")
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_deployment_counts_the_back_off_events_of_a_pod_that_runs_again() {
    let fake = cluster();
    pod(
        &fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "Running",
        "9 (30s ago)",
    );
    back_off(&fake, "checkout-api-4-0", 7, "2026-12-01T10:12:00.000000Z");
    back_off(&fake, "checkout-api-4-1", 5, "2026-12-01T10:11:00.000000Z");
    let mut page = Page::open(fake);
    page.until_it_counts("×12 · 2 pods · last 2026-12-01T10:12:00.000000Z")
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_deployment_whose_pods_all_run_again_still_counts_their_back_off_events() {
    let fake = cluster();
    for (at, restarts) in ["12 (2m ago)", "9 (30s ago)"].into_iter().enumerate() {
        pod(
            &fake,
            &format!("checkout-api-4-{at}"),
            "checkout-api-4",
            "Running",
            restarts,
        );
    }
    back_off(&fake, "checkout-api-4-0", 7, "2026-12-01T10:12:00.000000Z");
    back_off(&fake, "checkout-api-4-1", 5, "2026-12-01T10:11:00.000000Z");
    let mut page = Page::open(fake);
    page.until_it_counts("×12 · 2 pods · last 2026-12-01T10:12:00.000000Z")
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_deployment_stops_counting_the_back_off_events_of_a_pod_that_ran_again_once_it_is_gone() {
    let fake = cluster();
    pod(
        &fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "Running",
        "9 (30s ago)",
    );
    back_off(&fake, "checkout-api-4-0", 7, "2026-12-01T10:12:00.000000Z");
    back_off(&fake, "checkout-api-4-1", 5, "2026-12-01T10:11:00.000000Z");
    let mut page = Page::open(fake);
    page.until_it_counts("×12 · 2 pods · last 2026-12-01T10:12:00.000000Z")
        .await;
    page.fake
        .delete("pods", Some(NAMESPACE), "checkout-api-4-1");
    page.until_it_counts("×7 · 1 pod · last 2026-12-01T10:12:00.000000Z")
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_deployment_stops_counting_the_back_off_events_of_a_pod_that_ran_again_once_it_leaves() {
    let fake = cluster();
    pod(
        &fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "Running",
        "9 (30s ago)",
    );
    back_off(&fake, "checkout-api-4-0", 7, "2026-12-01T10:12:00.000000Z");
    back_off(&fake, "checkout-api-4-1", 5, "2026-12-01T10:11:00.000000Z");
    let mut page = Page::open(fake);
    page.until_it_counts("×12 · 2 pods · last 2026-12-01T10:12:00.000000Z")
        .await;
    put(
        &page.fake,
        "",
        "pods",
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "name": "checkout-api-4-1",
                "namespace": NAMESPACE,
                "uid": "uid-checkout-api-4-1",
            },
            "status": { "printed": "Running", "restarts": "9 (30s ago)" },
        }),
    );
    page.until_it_counts("×7 · 1 pod · last 2026-12-01T10:12:00.000000Z")
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_pod_row_that_moves_nothing_the_page_says_sends_no_new_overview() {
    let fake = cluster();
    pod(
        &fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "Running",
        "9 (30s ago)",
    );
    back_off(&fake, "checkout-api-4-0", 7, "2026-12-01T10:12:00.000000Z");
    back_off(&fake, "checkout-api-4-1", 5, "2026-12-01T10:11:00.000000Z");
    let mut page = Page::open(fake);
    page.until_it_counts("×12 · 2 pods · last 2026-12-01T10:12:00.000000Z")
        .await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    while let Ok(batch) = page.batches.try_recv() {
        page.opened.ack(batch.seq);
    }
    pod(
        &page.fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "Running",
        "9 (30s ago)",
    );
    tokio::time::sleep(Duration::from_secs(5)).await;
    while let Ok(batch) = page.batches.try_recv() {
        page.opened.ack(batch.seq);
        assert!(
            batch.overview.is_none(),
            "the page sent the same overview again"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_pod_of_another_workload_in_the_namespace_sends_the_page_no_new_batch() {
    let mut page = Page::open(cluster());
    page.until_it_counts("none left · 2 pods restarted 12 and 9 times")
        .await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    while let Ok(batch) = page.batches.try_recv() {
        page.opened.ack(batch.seq);
    }
    let other = |page: &Page, status: &str, restarts: &str| {
        pod(
            &page.fake,
            "billing-api-1-0",
            "billing-api-1",
            status,
            restarts,
        );
    };
    other(&page, "Running", "0");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(page.batches.try_recv().is_err(), "a pod came");
    other(&page, "CrashLoopBackOff", "3 (5s ago)");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(page.batches.try_recv().is_err(), "a pod failed");
    other(&page, "CrashLoopBackOff", "4 (1s ago)");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(page.batches.try_recv().is_err(), "a pod restarted");
    page.fake.delete("pods", Some(NAMESPACE), "billing-api-1-0");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(page.batches.try_recv().is_err(), "a pod went");
}

#[tokio::test(start_paused = true)]
async fn a_pod_of_one_of_its_replica_sets_that_comes_is_counted_by_the_page() {
    let fake = cluster();
    back_off(&fake, "checkout-api-3-0", 5, "2026-12-01T10:12:00.000000Z");
    let mut page = Page::open(fake);
    page.until_it_counts("none left · 2 pods restarted 12 and 9 times")
        .await;
    pod(
        &page.fake,
        "checkout-api-3-0",
        "checkout-api-3",
        "Running",
        "0",
    );
    page.until_it_counts("×5 · 1 pod · last 2026-12-01T10:12:00.000000Z")
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_deployment_whose_back_off_events_are_gone_says_how_often_its_pods_restarted() {
    let mut page = Page::open(cluster());
    page.until_it_counts("none left · 2 pods restarted 12 and 9 times")
        .await;
}

#[tokio::test(start_paused = true)]
async fn the_events_of_a_namespace_are_one_upstream_for_every_deployment_page_in_it() {
    let fake = cluster();
    put(
        &fake,
        "apps",
        "deployments",
        json!({
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "metadata": { "name": "billing-api", "namespace": NAMESPACE, "uid": "uid-billing-api" },
            "spec": { "replicas": 1 },
        }),
    );
    let mut page = Page::open(fake);
    page.until_it_counts("none left · 2 pods restarted 12 and 9 times")
        .await;
    assert_eq!(
        page.hub.upstreams("events"),
        2,
        "its own events, and the namespace's BackOff events"
    );
    let (second, mut batches) = deployment_page(&page.hub, "billing-api");
    while batches.recv().await.is_some_and(|batch| {
        second.ack(batch.seq);
        batch.overview.is_none()
    }) {}
    assert_eq!(
        page.hub.upstreams("events"),
        3,
        "the second page adds its own events and shares the namespace's"
    );
}

fn replica_set(fake: &Fake, desired: u64, ready: u64) {
    put(
        fake,
        "apps",
        "replicasets",
        json!({
            "apiVersion": "apps/v1",
            "kind": "ReplicaSet",
            "metadata": {
                "name": "checkout-api-1",
                "namespace": NAMESPACE,
                "uid": "uid-checkout-api-1",
                "creationTimestamp": "2026-12-01T10:01:00Z",
                "annotations": { "deployment.kubernetes.io/revision": "1" },
                "ownerReferences": [{
                    "apiVersion": "apps/v1",
                    "kind": "Deployment",
                    "name": "checkout-api",
                    "uid": "uid-checkout-api",
                    "controller": true,
                }],
            },
            "spec": { "replicas": desired, "template": template("checkout-api:1") },
            "status": { "replicas": desired, "readyReplicas": ready },
        }),
    );
}

fn with_an_evicted_pod(ready: u64) -> Fake {
    let fake = Fake::default();
    fake.print_pods();
    fake.print_replica_sets();
    put(
        &fake,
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
                "annotations": { "deployment.kubernetes.io/revision": "1" },
            },
            "spec": {
                "replicas": 3,
                "selector": { "matchLabels": { "app": "checkout-api" } },
                "template": template("checkout-api:1"),
            },
            "status": {
                "replicas": 3,
                "updatedReplicas": 3,
                "readyReplicas": ready,
                "availableReplicas": ready,
                "conditions": [],
            },
        }),
    );
    replica_set(&fake, 3, ready);
    for at in 0..3 {
        pod(
            &fake,
            &format!("checkout-api-1-{at}"),
            "checkout-api-1",
            "Running",
            "0",
        );
    }
    pod(
        &fake,
        "checkout-api-1-evicted",
        "checkout-api-1",
        "Evicted",
        "0",
    );
    fake
}

#[tokio::test(start_paused = true)]
async fn a_deployment_does_not_count_a_failed_pod_its_replica_set_replaced() {
    let mut page = Page::open(with_an_evicted_pod(3));
    let said = page.sentences_until_it_rests().await;
    assert_eq!(page.hub.subscribers("pods"), 1);
    assert!(
        !said.is_empty()
            && said
                .iter()
                .all(|said| said.starts_with("3/3 ready · revision 1")),
        "{said:?}"
    );

    replica_set(&page.fake, 3, 2);
    page.until_it_says("Revision 1 fails; 2 of 3 pods run.")
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_replica_set_s_page_does_not_count_a_failed_pod_it_replaced() {
    let mut page = Page::of(
        with_an_evicted_pod(3),
        REPLICA_SETS.resource(),
        "checkout-api-1",
    );
    let said = page.sentences_until_it_rests().await;
    assert!(
        !said.is_empty() && said.iter().all(String::is_empty),
        "{said:?}"
    );

    replica_set(&page.fake, 3, 2);
    page.until_it_says("1 of its pods prints Evicted").await;
}

fn told(kind: &str, held: &mut Option<PodRows>, hub: &Hub) -> Option<Pods> {
    let object = json!({ "apiVersion": "apps/v1", "kind": kind });
    let uid = match kind {
        "Deployment" => "uid-checkout-api",
        _ => "uid-checkout-api-1",
    };
    let target = Target {
        context: "kind-test".to_owned(),
        namespace: Some(NAMESPACE.to_owned()),
    };
    follow_pods(held, true, &object, uid, hub, &target)
}

fn pods_of(kind: &str, held: &mut Option<PodRows>, hub: &Hub) -> Option<Vec<Controlled>> {
    told(kind, held, hub).map(|told| told.controlled)
}

fn failing(pods: &[Controlled]) -> u32 {
    pods.iter().map(|pods| pods.failing).sum()
}

#[tokio::test(start_paused = true)]
async fn the_pods_say_which_fail_only_once_the_replica_sets_are_listed() {
    let fake = with_an_evicted_pod(3);
    fake.streams("apps", Streams::Plain);
    fake.state().body_takes = Duration::from_secs(10);
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut held = None;
    pods_of("Deployment", &mut held, &hub);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(pods_of("Deployment", &mut held, &hub), None);

    tokio::time::sleep(Duration::from_secs(10)).await;
    let said = pods_of("Deployment", &mut held, &hub).unwrap();
    assert_eq!(failing(&said), 0, "{said:?}");
}

fn all_running() -> Fake {
    let fake = with_an_evicted_pod(3);
    fake.delete_from("", "pods", Some(NAMESPACE), "checkout-api-1-evicted");
    fake
}

fn well(pods: &[Controlled]) -> usize {
    pods.iter().map(|pods| pods.well.len()).sum()
}

#[tokio::test(start_paused = true)]
async fn pods_that_all_run_are_told_once_the_replica_sets_list_after_them() {
    let fake = all_running();
    fake.streams("apps", Streams::Plain);
    fake.state().body_takes = Duration::from_secs(10);
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut held = None;
    pods_of("Deployment", &mut held, &hub);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(pods_of("Deployment", &mut held, &hub), None);

    tokio::time::sleep(Duration::from_secs(10)).await;
    let said = pods_of("Deployment", &mut held, &hub).unwrap();
    assert_eq!(well(&said), 3, "{said:?}");
}

#[tokio::test(start_paused = true)]
async fn replica_sets_the_cluster_refuses_tell_that_the_pods_were_not_read() {
    let fake = with_an_evicted_pod(3);
    fake.state()
        .forbidden
        .insert(format!("/apis/apps/v1/namespaces/{NAMESPACE}/replicasets"));
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut held = None;
    told("Deployment", &mut held, &hub);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        told("Deployment", &mut held, &hub),
        Some(Pods {
            controlled: Vec::new(),
            unread: Some("You may not watch replicasets.apps.".to_owned()),
        })
    );
}

#[tokio::test(start_paused = true)]
async fn a_namespace_with_no_replica_sets_lets_the_pods_be_told() {
    let fake = all_running();
    fake.delete_from("apps", "replicasets", Some(NAMESPACE), "checkout-api-1");
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut held = None;
    pods_of("Deployment", &mut held, &hub);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let said = pods_of("Deployment", &mut held, &hub).unwrap();
    assert!(said.is_empty(), "{said:?}");
}

#[tokio::test(start_paused = true)]
async fn a_replica_set_does_not_count_a_failed_pod_it_replaced() {
    let fake = with_an_evicted_pod(3);
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut held = None;
    pods_of("ReplicaSet", &mut held, &hub);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let said = pods_of("ReplicaSet", &mut held, &hub).unwrap();
    assert_eq!(failing(&said), 0);
    assert_eq!(hub.subscribers("replicasets"), 1);
}

#[tokio::test(start_paused = true)]
async fn a_kind_whose_pods_no_replica_set_replaces_reads_no_replica_sets() {
    let fake = with_an_evicted_pod(3);
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut held = None;
    pods_of("StatefulSet", &mut held, &hub);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(pods_of("StatefulSet", &mut held, &hub).is_some());
    assert_eq!(hub.subscribers("pods"), 1);
    assert_eq!(hub.subscribers("replicasets"), 0);
}
