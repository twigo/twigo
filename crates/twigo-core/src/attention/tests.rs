use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout};
use twigo_cache::fake::Fake;
use twigo_cache::hub::{Hub, LINGER};
use twigo_kube::client::{Budgets, Clients};

use super::*;

const NAMESPACE: &str = "payments";
const CONTEXT: &str = "kind-test";

fn put(fake: &Fake, group: &str, resource: &str, object: Value) {
    fake.put(group, resource, Some(NAMESPACE), object);
}

fn deployment(fake: &Fake, name: &str, replicas: u64, ready: u64) {
    put(
        fake,
        "apps",
        "deployments",
        json!({
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "metadata": {
                "name": name,
                "namespace": NAMESPACE,
                "uid": format!("uid-{name}"),
                "creationTimestamp": "2026-12-01T10:00:00Z",
            },
            "spec": { "replicas": replicas },
            "status": { "readyReplicas": ready },
        }),
    );
}

fn cluster() -> Fake {
    let fake = Fake::default();
    fake.print(
        "apps",
        "deployments",
        &[("Name", "string"), ("Ready", "string")],
        |object| {
            vec![
                object["metadata"]["name"].clone(),
                json!(format!(
                    "{}/{}",
                    object["status"]["readyReplicas"], object["spec"]["replicas"]
                )),
            ]
        },
    );
    fake.print(
        "",
        "pods",
        &[("Name", "string"), ("Status", "string")],
        |object| {
            vec![
                object["metadata"]["name"].clone(),
                object["status"]["printed"].clone(),
            ]
        },
    );
    deployment(&fake, "checkout-api", 5, 5);
    fake
}

struct Attended {
    hub: Hub,
    _clients: Arc<Clients>,
    opened: Opened,
    batches: mpsc::UnboundedReceiver<AttentionBatch>,
    numbers: Vec<u32>,
}

impl Attended {
    async fn open(fake: &Fake) -> Self {
        let (hub, clients) = fake.hub(Budgets::default());
        let reading = Reading::open(&hub, CONTEXT.to_owned(), vec![NAMESPACE.to_owned()])
            .await
            .unwrap();
        let (sender, batches) = mpsc::unbounded_channel();
        let opened = Opened::spawn(reading, move |batch| sender.send(batch).is_ok());
        Self {
            hub,
            _clients: clients,
            opened,
            batches,
            numbers: Vec::new(),
        }
    }

    async fn until(&mut self, what: &str, done: impl Fn(&Attention) -> bool) -> Attention {
        let waited = async {
            loop {
                let batch = self.batches.recv().await.expect("the attention runs");
                self.opened.ack(batch.seq);
                self.numbers.push(batch.seq);
                if done(&batch.attention) {
                    return batch.attention;
                }
            }
        };
        timeout(Duration::from_secs(600), waited)
            .await
            .unwrap_or_else(|_| panic!("no attention said {what}"))
    }
}

#[tokio::test(start_paused = true)]
async fn an_open_attention_sends_what_it_reads_as_it_lists_and_nothing_twice() {
    let fake = cluster();
    let mut attended = Attended::open(&fake).await;
    let ready = attended
        .until("ready", |attention| attention.status == ViewState::Ready)
        .await;
    assert_eq!(ready.joined, PodsJoin::Read);
    let numbered: Vec<u32> = (1..=u32::try_from(attended.numbers.len()).unwrap()).collect();
    assert_eq!(attended.numbers, numbered);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(attended.batches.try_recv().is_err(), "nothing changed");
}

#[tokio::test(start_paused = true)]
async fn an_attention_reads_the_deployments_the_pods_and_the_replica_sets_through_the_hub() {
    let fake = cluster();
    let mut attended = Attended::open(&fake).await;
    attended
        .until("ready", |attention| attention.status == ViewState::Ready)
        .await;
    for resource in ["deployments", "pods", "replicasets"] {
        assert_eq!(attended.hub.subscribers(resource), 1, "{resource}");
    }
    drop(attended.opened);
    tokio::time::sleep(Duration::from_secs(1)).await;
    for resource in ["deployments", "pods", "replicasets"] {
        assert_eq!(attended.hub.subscribers(resource), 0, "{resource} let go");
    }
}

#[tokio::test(start_paused = true)]
async fn a_query_answers_once_everything_it_reads_has_listed_and_leaves_its_upstreams_to_linger() {
    let fake = cluster();
    let (hub, _clients) = fake.hub(Budgets::default());
    let started = Instant::now();
    let answer = read_once(&hub, CONTEXT.to_owned(), vec![NAMESPACE.to_owned()])
        .await
        .unwrap();
    assert_eq!(answer.status, ViewState::Ready);
    assert_eq!(answer.joined, PodsJoin::Read);
    assert!(started.elapsed() < SETTLE, "{:?}", started.elapsed());
    for resource in ["deployments", "pods", "replicasets"] {
        assert_eq!(hub.subscribers(resource), 0, "{resource}");
        assert_eq!(hub.upstreams(resource), 1, "{resource} lingers");
    }
    tokio::time::sleep(LINGER + Duration::from_secs(1)).await;
    assert_eq!(hub.upstreams("pods"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_query_that_waits_on_a_list_answers_connecting_after_three_seconds() {
    let fake = cluster();
    fake.state()
        .hold_paths
        .insert(format!("/api/v1/namespaces/{NAMESPACE}/pods"));
    let (hub, _clients) = fake.hub(Budgets::default());
    let started = Instant::now();
    let answer = read_once(&hub, CONTEXT.to_owned(), vec![NAMESPACE.to_owned()])
        .await
        .unwrap();
    assert_eq!(started.elapsed(), SETTLE);
    assert!(
        matches!(answer.status, ViewState::Connecting { .. }),
        "{:?}",
        answer.status
    );
}
