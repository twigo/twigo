use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use http::StatusCode;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout, timeout_at};
use twigo_cache::fake::Fake;
use twigo_cache::hub::{Connect, ConnectError, Hub, LINGER, RETRY_WITHIN};
use twigo_ipc::{Cause, Change, ErrorCode, FindingLogs, ObjectRef, Span, Tone};
use twigo_kube::client::{Budgets, Clients};
use twigo_kube::errors::Class;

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

fn replica_set(fake: &Fake, name: &str, deployment: Option<&str>, revision: u64) {
    let owners: Vec<Value> = deployment
        .map(|deployment| {
            json!({
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "name": deployment,
                "uid": format!("uid-{deployment}"),
                "controller": true,
            })
        })
        .into_iter()
        .collect();
    put(
        fake,
        "apps",
        "replicasets",
        json!({
            "apiVersion": "apps/v1",
            "kind": "ReplicaSet",
            "metadata": {
                "name": name,
                "namespace": NAMESPACE,
                "uid": format!("uid-{name}"),
                "annotations": { "deployment.kubernetes.io/revision": revision.to_string() },
                "ownerReferences": owners,
            },
        }),
    );
}

fn pod(fake: &Fake, name: &str, owner: Option<(&str, &str)>, status: &str, created: &str) {
    let ready = if status == "Running" { "1/1" } else { "0/1" };
    pod_ready(fake, name, owner, (status, ready), created);
}

fn pod_ready(
    fake: &Fake,
    name: &str,
    owner: Option<(&str, &str)>,
    (status, ready): (&str, &str),
    created: &str,
) {
    let owners: Vec<Value> = owner
        .map(|(kind, owner)| {
            json!({
                "apiVersion": match kind {
                    "Job" => "batch/v1",
                    "Node" => "v1",
                    _ => "apps/v1",
                },
                "kind": kind,
                "name": owner,
                "uid": format!("uid-{owner}"),
                "controller": true,
            })
        })
        .into_iter()
        .collect();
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
                "creationTimestamp": created,
                "ownerReferences": owners,
            },
            "status": { "printed": status, "ready": ready },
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
    fake.print_pods();
    deployment(&fake, "checkout-api", 5, 5);
    fake
}

fn crashing(fake: &Fake) {
    deployment(fake, "checkout-api", 5, 3);
    replica_set(fake, "checkout-api-3", Some("checkout-api"), 3);
    replica_set(fake, "checkout-api-4", Some("checkout-api"), 4);
    for at in 0..3 {
        pod(
            fake,
            &format!("checkout-api-3-{at}"),
            Some(("ReplicaSet", "checkout-api-3")),
            "Running",
            "2026-12-01T09:00:00Z",
        );
    }
    for (at, created) in ["2026-12-01T10:04:00Z", "2026-12-01T10:03:00Z"]
        .into_iter()
        .enumerate()
    {
        pod(
            fake,
            &format!("checkout-api-4-{at}"),
            Some(("ReplicaSet", "checkout-api-4")),
            "CrashLoopBackOff",
            created,
        );
    }
}

struct Attended {
    hub: Hub,
    clients: Arc<Clients>,
    opened: Opened,
    batches: mpsc::UnboundedReceiver<AttentionBatch>,
    numbers: Vec<u32>,
    said: Vec<Attention>,
}

fn kept(slept: &Arc<AtomicI64>) -> Arc<Kept> {
    let (slept, wall, start) = (Arc::clone(slept), Timestamp::now(), Instant::now());
    let clock = move || {
        let slept = SignedDuration::from_secs(slept.load(Ordering::Relaxed));
        wall + start.elapsed() + slept
    };
    Arc::new(Kept {
        hours: Hours::with_clock(Arc::new(clock)),
        ..Kept::default()
    })
}

impl Attended {
    async fn open(fake: &Fake) -> Self {
        Self::open_in(fake, Budgets::default(), &[NAMESPACE]).await
    }

    async fn open_in(fake: &Fake, budgets: Budgets, namespaces: &[&str]) -> Self {
        Self::open_with(fake, budgets, namespaces, kept(&Arc::default())).await
    }

    async fn open_with(
        fake: &Fake,
        budgets: Budgets,
        namespaces: &[&str],
        kept: Arc<Kept>,
    ) -> Self {
        let (hub, clients) = fake.hub(budgets);
        let namespaces = namespaces.iter().map(|name| (*name).to_owned()).collect();
        let reading = Reading::open(&hub, CONTEXT.to_owned(), namespaces, Some(kept))
            .await
            .unwrap();
        let (sender, batches) = mpsc::unbounded_channel();
        let opened = Opened::spawn(reading, move |batch| sender.send(batch).is_ok());
        Self {
            hub,
            clients,
            opened,
            batches,
            numbers: Vec::new(),
            said: Vec::new(),
        }
    }

    async fn until(&mut self, what: &str, done: impl Fn(&Attention) -> bool) -> Attention {
        let waited = async {
            loop {
                let batch = self.batches.recv().await.expect("the attention runs");
                self.opened.ack(batch.seq);
                self.numbers.push(batch.seq);
                self.said.push(batch.attention.clone());
                if done(&batch.attention) {
                    return batch.attention;
                }
            }
        };
        timeout(Duration::from_secs(600), waited)
            .await
            .unwrap_or_else(|_| panic!("no attention said {what}"))
    }

    async fn drain_for(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while let Ok(Some(batch)) = timeout_at(end, self.batches.recv()).await {
            self.opened.ack(batch.seq);
            self.numbers.push(batch.seq);
            self.said.push(batch.attention);
        }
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

#[tokio::test(start_paused = true)]
async fn a_query_of_all_namespaces_answers_at_once_where_the_cluster_takes_no_credentials() {
    let fake = cluster();
    {
        let mut state = fake.state();
        state.reviews_fail.insert(None, StatusCode::UNAUTHORIZED);
        state.unauthorized.insert("/api/v1/namespaces".to_owned());
    }
    let (hub, _clients) = fake.hub(Budgets::default());
    let started = Instant::now();
    let answer = read_once(&hub, CONTEXT.to_owned(), Vec::new())
        .await
        .unwrap();
    assert_eq!(answer.status, ViewState::Unauthorized);
    assert!(started.elapsed() < SETTLE, "{:?}", started.elapsed());
}

#[tokio::test(start_paused = true)]
async fn a_query_answers_at_once_why_the_clients_of_its_context_cannot_be_had() {
    let error = IpcError::new(
        ErrorCode::CredentialsUntrusted,
        "Twigo runs aws only once you trust it",
    );
    let cause = ConnectError::new(error.clone(), Class::Credential { unanswered: false });
    let hub = Hub::new(Arc::new(move |_context| {
        let cause = cause.clone();
        Box::pin(async move { Err(cause) })
    }));
    let started = Instant::now();
    let answer = read_once(&hub, CONTEXT.to_owned(), Vec::new())
        .await
        .unwrap();
    assert_eq!(answer.status, ViewState::Error { error });
    assert!(started.elapsed() < SETTLE, "{:?}", started.elapsed());
}

fn said(spans: &[Span]) -> String {
    spans
        .iter()
        .map(|span| match span {
            Span::Text { text } => text.clone(),
            Span::Ago { at } => format!("[{at}]"),
            Span::Until { at } => format!("<{at}>"),
        })
        .collect()
}

fn titles(attention: &Attention) -> Vec<&str> {
    attention
        .causes
        .iter()
        .map(|cause| cause.finding.title.as_str())
        .collect()
}

fn named(cause: &Cause) -> Vec<&str> {
    cause.pods.iter().map(|pod| pod.name.as_str()).collect()
}

fn reference(group: &str, version: &str, kind: &str, name: &str) -> ObjectRef {
    ObjectRef {
        group: group.to_owned(),
        version: version.to_owned(),
        kind: kind.to_owned(),
        namespace: Some(NAMESPACE.to_owned()),
        name: name.to_owned(),
    }
}

#[tokio::test(start_paused = true)]
async fn two_crashing_pods_of_a_deployment_fold_into_one_cause_with_its_revisions_and_its_start() {
    let fake = cluster();
    crashing(&fake);
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("the cause", |attention| !attention.causes.is_empty())
        .await;
    assert_eq!(attention.total, 1);
    let [cause] = &attention.causes[..] else {
        panic!("{:?}", attention.causes);
    };
    assert_eq!(
        cause.workload,
        reference("apps", "v1", "Deployment", "checkout-api")
    );
    assert_eq!(cause.finding.tone, Tone::Danger);
    assert_eq!(
        cause.finding.title,
        "checkout-api can't start on revision 4"
    );
    assert_eq!(
        said(&cause.finding.detail),
        "2 pods print CrashLoopBackOff; 3 pods still run revision 3. Oldest failing pod created [2026-12-01T10:03:00Z]."
    );
    assert_eq!(cause.failing, 2);
    assert_eq!(named(cause), ["checkout-api-4-1", "checkout-api-4-0"]);
    assert_eq!(
        cause.pods[0],
        reference("", "v1", "Pod", "checkout-api-4-1")
    );
}

#[tokio::test(start_paused = true)]
async fn a_statefulset_a_daemonset_and_a_job_whose_pods_crash_fold_into_their_own_workload() {
    let fake = cluster();
    for (name, status) in [("db-0", "CrashLoopBackOff"), ("db-1", "CrashLoopBackOff")] {
        pod(
            &fake,
            name,
            Some(("StatefulSet", "db")),
            status,
            "2026-12-01T10:00:00Z",
        );
    }
    pod(
        &fake,
        "agent-x",
        Some(("DaemonSet", "agent")),
        "ImagePullBackOff",
        "2026-12-01T10:01:00Z",
    );
    for at in 0..3 {
        pod(
            &fake,
            &format!("migrate-{at}"),
            Some(("Job", "migrate")),
            "Error",
            "2026-12-01T10:02:00Z",
        );
    }
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("three causes", |attention| attention.causes.len() == 3)
        .await;
    assert_eq!(
        titles(&attention),
        [
            "migrate has failing pods",
            "db can't start",
            "agent can't pull its image"
        ]
    );
    let workloads: Vec<_> = attention
        .causes
        .iter()
        .map(|cause| cause.workload.clone())
        .collect();
    assert_eq!(
        workloads,
        [
            reference("batch", "v1", "Job", "migrate"),
            reference("apps", "v1", "StatefulSet", "db"),
            reference("apps", "v1", "DaemonSet", "agent"),
        ]
    );
    assert_eq!(
        said(&attention.causes[0].finding.detail),
        "3 pods print Error. Oldest failing pod created [2026-12-01T10:02:00Z]."
    );
    assert_eq!(
        said(&attention.causes[2].finding.detail),
        "1 pod prints ImagePullBackOff. Oldest failing pod created [2026-12-01T10:01:00Z]."
    );
}

#[tokio::test(start_paused = true)]
async fn a_pod_with_no_controller_is_its_own_cause_and_names_no_pods() {
    let fake = cluster();
    pod(
        &fake,
        "debug",
        None,
        "CrashLoopBackOff",
        "2026-12-01T10:00:00Z",
    );
    pod(&fake, "oneshot", None, "Error", "2026-12-01T10:00:00Z");
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("two causes", |attention| attention.causes.len() == 2)
        .await;
    assert_eq!(titles(&attention), ["debug can't start", "oneshot fails"]);
    assert_eq!(
        attention.causes[0].workload,
        reference("", "v1", "Pod", "debug")
    );
    assert_eq!(attention.causes[0].uid, "uid-debug");
    assert!(attention.causes.iter().all(|cause| cause.pods.is_empty()));
    assert_eq!(attention.causes[0].failing, 1);
}

#[tokio::test(start_paused = true)]
async fn a_deployment_made_again_while_the_old_one_s_pods_fail_is_a_cause_beside_it_told_apart_by_uid()
 {
    let fake = cluster();
    deployment(&fake, "checkout-api", 2, 0);
    replica_set(&fake, "checkout-api-4", Some("checkout-api"), 4);
    let path = format!("/apis/apps/v1/namespaces/{NAMESPACE}/replicasets/checkout-api-4");
    let mut object = fake.object(&path).unwrap();
    object["metadata"]["ownerReferences"][0]["uid"] = json!("uid-checkout-api-before");
    put(&fake, "apps", "replicasets", object);
    pod(
        &fake,
        "checkout-api-4-0",
        Some(("ReplicaSet", "checkout-api-4")),
        "CrashLoopBackOff",
        "2026-12-01T10:04:00Z",
    );
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("two causes", |attention| attention.causes.len() == 2)
        .await;
    let [failing, short] = &attention.causes[..] else {
        panic!("{:?}", attention.causes);
    };
    assert_eq!(failing.workload, short.workload);
    assert_eq!(
        [failing.uid.as_str(), short.uid.as_str()],
        ["uid-checkout-api-before", "uid-checkout-api"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_static_pod_whose_controller_is_its_node_is_its_own_cause_and_not_the_nodes() {
    let fake = cluster();
    for name in ["kube-scheduler-cp-1", "etcd-cp-1"] {
        pod(
            &fake,
            name,
            Some(("Node", "cp-1")),
            "CrashLoopBackOff",
            "2026-12-01T10:00:00Z",
        );
    }
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("two causes", |attention| attention.causes.len() == 2)
        .await;
    assert_eq!(
        titles(&attention),
        ["etcd-cp-1 can't start", "kube-scheduler-cp-1 can't start"]
    );
    assert_eq!(
        attention.causes[0].workload,
        reference("", "v1", "Pod", "etcd-cp-1")
    );
    assert!(attention.causes.iter().all(|cause| cause.pods.is_empty()));
}

#[tokio::test(start_paused = true)]
async fn the_pods_of_a_controller_of_a_kind_the_core_does_not_know_fold_into_it_as_the_tallies_count_them()
 {
    let fake = cluster();
    for at in 0..2 {
        pod(
            &fake,
            &format!("cache-{at}"),
            Some(("Redis", "cache")),
            "ErrImagePull",
            "2026-12-01T10:00:00Z",
        );
    }
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut reading = Reading::open(&hub, CONTEXT.to_owned(), vec![NAMESPACE.to_owned()], None)
        .await
        .unwrap();
    timeout(Duration::from_secs(600), async {
        while !reading.settled || reading.folded.causes.is_empty() {
            tokio::time::sleep(FLUSH).await;
            reading.drain();
        }
    })
    .await
    .expect("the cause");
    let attention = reading.attention();
    assert_eq!(titles(&attention), ["cache can't pull its image"]);
    let cause = &attention.causes[0];
    assert_eq!(cause.workload, reference("apps", "v1", "Redis", "cache"));
    assert_eq!(named(cause), ["cache-0", "cache-1"]);
    assert_eq!(
        reading.owners.tally("uid-cache").map(|tally| tally.failing),
        Some(cause.failing)
    );
}

#[tokio::test(start_paused = true)]
async fn a_replica_set_with_no_deployment_is_its_own_cause() {
    let fake = cluster();
    replica_set(&fake, "web-5f7", None, 1);
    pod(
        &fake,
        "web-5f7-a",
        Some(("ReplicaSet", "web-5f7")),
        "CrashLoopBackOff",
        "2026-12-01T10:00:00Z",
    );
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("the cause", |attention| !attention.causes.is_empty())
        .await;
    assert_eq!(titles(&attention), ["web-5f7 can't start"]);
    assert_eq!(
        attention.causes[0].workload,
        reference("apps", "v1", "ReplicaSet", "web-5f7")
    );
}

#[tokio::test(start_paused = true)]
async fn the_pods_of_a_replica_set_that_a_rollout_controls_fold_into_the_rollout_that_tallies_them()
{
    let fake = cluster();
    put(
        &fake,
        "apps",
        "replicasets",
        json!({
            "apiVersion": "apps/v1",
            "kind": "ReplicaSet",
            "metadata": {
                "name": "web-6d8f",
                "namespace": NAMESPACE,
                "uid": "uid-web-6d8f",
                "ownerReferences": [{
                    "apiVersion": "argoproj.io/v1alpha1",
                    "kind": "Rollout",
                    "name": "web",
                    "uid": "uid-web",
                    "controller": true,
                }],
            },
        }),
    );
    for at in 0..2 {
        pod(
            &fake,
            &format!("web-6d8f-{at}"),
            Some(("ReplicaSet", "web-6d8f")),
            "CrashLoopBackOff",
            "2026-12-01T10:00:00Z",
        );
    }
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut reading = Reading::open(&hub, CONTEXT.to_owned(), vec![NAMESPACE.to_owned()], None)
        .await
        .unwrap();
    timeout(Duration::from_secs(600), async {
        while !reading.settled || reading.folded.causes.is_empty() {
            tokio::time::sleep(FLUSH).await;
            reading.drain();
        }
    })
    .await
    .expect("the cause");
    let attention = reading.attention();
    assert_eq!(titles(&attention), ["web can't start"]);
    let cause = &attention.causes[0];
    assert_eq!(
        cause.workload,
        reference("argoproj.io", "v1alpha1", "Rollout", "web")
    );
    assert_eq!(named(cause), ["web-6d8f-0", "web-6d8f-1"]);
    assert_eq!(
        reading.owners.tally("uid-web").map(|tally| tally.failing),
        Some(cause.failing)
    );
}

#[tokio::test(start_paused = true)]
async fn a_deployment_short_of_ready_with_no_failing_pod_is_its_own_row_after_the_failing_ones() {
    let fake = cluster();
    crashing(&fake);
    deployment(&fake, "web", 3, 2);
    pod(
        &fake,
        "web-0",
        Some(("ReplicaSet", "web-1")),
        "Pending",
        "2026-12-01T10:00:00Z",
    );
    replica_set(&fake, "web-1", Some("web"), 1);
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("two causes", |attention| attention.causes.len() == 2)
        .await;
    assert_eq!(
        titles(&attention),
        [
            "checkout-api can't start on revision 4",
            "web is short of ready"
        ]
    );
    let short = &attention.causes[1];
    assert_eq!(short.finding.tone, Tone::Warning);
    assert_eq!(said(&short.finding.detail), "2 of 3 pods are ready.");
    assert_eq!((short.failing, short.pods.len()), (0, 0));
    assert_eq!(short.workload, reference("apps", "v1", "Deployment", "web"));
}

#[tokio::test(start_paused = true)]
async fn the_three_oldest_failing_pods_are_named_and_all_of_them_counted() {
    let fake = cluster();
    for (at, status) in [
        "CrashLoopBackOff",
        "Error",
        "CrashLoopBackOff",
        "CrashLoopBackOff",
        "Error",
    ]
    .into_iter()
    .enumerate()
    {
        pod(
            &fake,
            &format!("db-{at}"),
            Some(("StatefulSet", "db")),
            status,
            &format!("2026-12-01T10:0{}:00Z", 5 - at),
        );
    }
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("the cause", |attention| !attention.causes.is_empty())
        .await;
    let cause = &attention.causes[0];
    assert_eq!(cause.failing, 5);
    assert_eq!(named(cause), ["db-4", "db-3", "db-2"]);
    assert_eq!(
        said(&cause.finding.detail),
        "5 pods fail, most print CrashLoopBackOff. Oldest failing pod created [2026-12-01T10:01:00Z]."
    );
}

#[tokio::test(start_paused = true)]
async fn a_pod_that_runs_again_takes_its_cause_away_and_a_new_crash_brings_it_back() {
    let fake = cluster();
    crashing(&fake);
    let mut attended = Attended::open(&fake).await;
    attended
        .until("the cause", |attention| !attention.causes.is_empty())
        .await;
    for at in 0..2 {
        pod(
            &fake,
            &format!("checkout-api-4-{at}"),
            Some(("ReplicaSet", "checkout-api-4")),
            "Running",
            "2026-12-01T10:03:00Z",
        );
    }
    deployment(&fake, "checkout-api", 5, 5);
    let gone = attended
        .until("no cause", |attention| attention.causes.is_empty())
        .await;
    assert_eq!(gone.total, 0);
    pod(
        &fake,
        "checkout-api-4-0",
        Some(("ReplicaSet", "checkout-api-4")),
        "ImagePullBackOff",
        "2026-12-01T10:03:00Z",
    );
    let again = attended
        .until("the cause again", |attention| !attention.causes.is_empty())
        .await;
    assert_eq!(
        again.causes[0].finding.title,
        "checkout-api can't pull its image on revision 4"
    );
}

#[tokio::test(start_paused = true)]
async fn the_revisions_that_still_run_follow_the_pods_that_go() {
    let fake = cluster();
    crashing(&fake);
    let mut attended = Attended::open(&fake).await;
    let detail = |attention: &Attention| {
        attention
            .causes
            .first()
            .map(|cause| said(&cause.finding.detail))
    };
    attended
        .until("three run", |attention| {
            detail(attention).is_some_and(|said| said.contains("3 pods still run revision 3"))
        })
        .await;
    fake.delete("pods", Some(NAMESPACE), "checkout-api-3-0");
    fake.delete("pods", Some(NAMESPACE), "checkout-api-3-1");
    attended
        .until("one runs", |attention| {
            detail(attention).is_some_and(|said| said.contains("1 pod still runs revision 3"))
        })
        .await;
    fake.delete("pods", Some(NAMESPACE), "checkout-api-3-2");
    attended
        .until("none runs", |attention| {
            detail(attention).is_some_and(|said| said.contains("no pod runs"))
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_failing_revision_whose_own_pods_run_says_they_run_and_a_newer_one_never_still_runs() {
    let fake = cluster();
    crashing(&fake);
    pod(
        &fake,
        "checkout-api-4-2",
        Some(("ReplicaSet", "checkout-api-4")),
        "Running",
        "2026-12-01T10:05:00Z",
    );
    let mut attended = Attended::open(&fake).await;
    let detail = |attention: &Attention| {
        attention
            .causes
            .first()
            .map(|cause| said(&cause.finding.detail))
    };
    attended
        .until("four run", |attention| {
            detail(attention).is_some_and(|said| said.contains("; 4 pods run."))
        })
        .await;

    let fake = cluster();
    deployment(&fake, "checkout-api", 5, 3);
    replica_set(&fake, "checkout-api-3", Some("checkout-api"), 3);
    replica_set(&fake, "checkout-api-4", Some("checkout-api"), 4);
    pod(
        &fake,
        "checkout-api-3-0",
        Some(("ReplicaSet", "checkout-api-3")),
        "CrashLoopBackOff",
        "2026-12-01T09:00:00Z",
    );
    for at in 0..3 {
        pod(
            &fake,
            &format!("checkout-api-4-{at}"),
            Some(("ReplicaSet", "checkout-api-4")),
            "Running",
            "2026-12-01T10:00:00Z",
        );
    }
    let mut attended = Attended::open(&fake).await;
    attended
        .until("the newer runs", |attention| {
            detail(attention).is_some_and(|said| said.contains("3 pods run revision 4"))
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_pod_that_goes_or_changes_and_moves_no_count_of_the_pods_that_run_sends_no_batch() {
    let fake = cluster();
    crashing(&fake);
    pod(
        &fake,
        "worker-0",
        Some(("StatefulSet", "worker")),
        "Running",
        "2026-12-01T09:00:00Z",
    );
    let mut attended = Attended::open(&fake).await;
    let detail = |attention: &Attention| {
        attention
            .causes
            .first()
            .map(|cause| said(&cause.finding.detail))
    };
    attended
        .until("three run", |attention| {
            detail(attention).is_some_and(|said| said.contains("3 pods still run revision 3"))
        })
        .await;
    attended.drain_for(Duration::from_secs(5)).await;
    let sent = attended.said.len();
    fake.delete("pods", Some(NAMESPACE), "worker-0");
    attended.drain_for(Duration::from_secs(5)).await;
    assert_eq!(attended.said.len(), sent, "a pod of another workload went");
    pod(
        &fake,
        "checkout-api-3-0",
        Some(("ReplicaSet", "checkout-api-3")),
        "Running",
        "2026-12-01T09:00:00Z",
    );
    attended.drain_for(Duration::from_secs(5)).await;
    assert_eq!(
        attended.said.len(),
        sent,
        "a pod that runs was written again"
    );
    fake.delete("pods", Some(NAMESPACE), "checkout-api-3-0");
    attended
        .until("two run", |attention| {
            detail(attention).is_some_and(|said| said.contains("2 pods still run revision 3"))
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_fold_that_changes_nothing_the_attention_says_sends_no_batch() {
    let fake = cluster();
    crashing(&fake);
    let mut attended = Attended::open(&fake).await;
    attended
        .until("the cause", |attention| !attention.causes.is_empty())
        .await;
    attended.drain_for(Duration::from_secs(5)).await;
    let sent = attended.said.len();
    deployment(&fake, "checkout-api", 5, 2);
    attended.drain_for(Duration::from_secs(5)).await;
    assert_eq!(
        attended.said.len(),
        sent,
        "a Deployment among the causes is still short"
    );
    deployment(&fake, "web", 3, 2);
    attended
        .until("the short one", |attention| attention.causes.len() == 2)
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_failing_pod_that_prints_running_between_two_crashes_does_not_count_as_running() {
    let fake = cluster();
    crashing(&fake);
    let mut attended = Attended::open(&fake).await;
    let detail = |attention: &Attention| {
        attention
            .causes
            .first()
            .map(|cause| said(&cause.finding.detail))
    };
    attended
        .until("three run", |attention| {
            detail(attention).is_some_and(|said| {
                said.contains("2 pods print CrashLoopBackOff; 3 pods still run revision 3.")
            })
        })
        .await;
    pod_ready(
        &fake,
        "checkout-api-4-1",
        Some(("ReplicaSet", "checkout-api-4")),
        ("Running", "1/2"),
        "2026-12-01T10:03:00Z",
    );
    let attention = attended
        .until("one fails", |attention| {
            detail(attention).is_some_and(|said| said.contains("1 pod prints CrashLoopBackOff"))
        })
        .await;
    assert!(
        detail(&attention)
            .unwrap()
            .contains("; 3 pods still run revision 3."),
        "{:?}",
        detail(&attention)
    );
}

#[tokio::test(start_paused = true)]
async fn a_batch_carries_the_first_twenty_causes_and_the_total() {
    let fake = cluster();
    for at in 0..25 {
        pod(
            &fake,
            &format!("debug-{at:02}"),
            None,
            "CrashLoopBackOff",
            "2026-12-01T10:00:00Z",
        );
    }
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("the causes", |attention| attention.total == 25)
        .await;
    assert_eq!(attention.causes.len(), 20);
    assert_eq!(attention.causes[19].finding.title, "debug-19 can't start");
}

#[tokio::test(start_paused = true)]
async fn past_its_share_it_says_why_names_no_pod_and_still_shows_the_deployments_short_of_ready() {
    let fake = cluster();
    crashing(&fake);
    let mut attended = Attended::open_in(
        &fake,
        Budgets {
            watches: 8,
            ..Budgets::default()
        },
        &[NAMESPACE, "a", "b"],
    )
    .await;
    let attention = attended
        .until("past its share", |attention| {
            attention.joined == PodsJoin::PastShare && !attention.causes.is_empty()
        })
        .await;
    assert_eq!(titles(&attention), ["checkout-api is short of ready"]);
    assert_eq!(fake.count("/pods"), 0, "no request for a pod");
}

#[tokio::test(start_paused = true)]
async fn with_the_pods_refused_it_says_why_and_still_shows_the_deployments_short_of_ready() {
    let fake = cluster();
    crashing(&fake);
    fake.state()
        .forbidden
        .insert(format!("/api/v1/namespaces/{NAMESPACE}/pods"));
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("refused", |attention| {
            matches!(attention.joined, PodsJoin::Refused { .. }) && !attention.causes.is_empty()
        })
        .await;
    let PodsJoin::Refused { error } = &attention.joined else {
        unreachable!();
    };
    assert_eq!(error.code, ErrorCode::ServerForbidden);
    assert_eq!(
        attention.status,
        ViewState::Ready,
        "joined says the refusal"
    );
    assert_eq!(titles(&attention), ["checkout-api is short of ready"]);
}

#[tokio::test(start_paused = true)]
async fn with_the_replica_sets_refused_and_the_pods_read_it_names_no_pod_and_still_shows_the_deployments_short_of_ready()
 {
    let fake = cluster();
    crashing(&fake);
    fake.state()
        .forbidden
        .insert(format!("/apis/apps/v1/namespaces/{NAMESPACE}/replicasets"));
    let (hub, _clients) = fake.hub(Budgets::default());
    let started = Instant::now();
    let answer = read_once(&hub, CONTEXT.to_owned(), vec![NAMESPACE.to_owned()])
        .await
        .unwrap();
    assert!(
        started.elapsed() < SETTLE,
        "it answers once the pods listed"
    );
    assert!(
        matches!(answer.joined, PodsJoin::Refused { .. }),
        "{:?}",
        answer.joined
    );
    assert_eq!(answer.status, ViewState::Ready, "joined says the refusal");
    assert_eq!(titles(&answer), ["checkout-api is short of ready"]);
}

#[tokio::test(start_paused = true)]
async fn with_the_pods_or_the_replica_sets_refused_in_some_namespaces_it_names_them_and_folds_the_others()
 {
    let fake = cluster();
    crashing(&fake);
    fake.put(
        "",
        "pods",
        Some("other"),
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "name": "web-1-0",
                "namespace": "other",
                "uid": "uid-web-1-0",
                "creationTimestamp": "2026-12-01T10:00:00Z",
                "ownerReferences": [{
                    "apiVersion": "apps/v1",
                    "kind": "ReplicaSet",
                    "name": "web-1",
                    "uid": "uid-web-1",
                    "controller": true,
                }],
            },
            "status": { "printed": "CrashLoopBackOff" },
        }),
    );
    fake.state()
        .forbidden
        .insert("/apis/apps/v1/namespaces/other/replicasets".to_owned());
    fake.state()
        .forbidden
        .insert("/api/v1/namespaces/third/pods".to_owned());
    let (hub, _clients) = fake.hub(Budgets::default());
    let started = Instant::now();
    let answer = read_once(
        &hub,
        CONTEXT.to_owned(),
        vec![NAMESPACE.to_owned(), "other".to_owned(), "third".to_owned()],
    )
    .await
    .unwrap();
    assert!(
        started.elapsed() < SETTLE,
        "it answers once the pods listed"
    );
    let PodsJoin::RefusedIn { namespaces, error } = &answer.joined else {
        panic!("refused in some: {:?}", answer.joined);
    };
    assert_eq!(namespaces, &["other", "third"]);
    assert_eq!(error.code, ErrorCode::ServerForbidden);
    assert_eq!(titles(&answer), ["checkout-api can't start on revision 4"]);
}

#[tokio::test(start_paused = true)]
async fn a_refusal_of_one_namespace_s_replica_sets_after_its_pods_were_read_takes_their_causes_away()
 {
    let fake = cluster();
    crashing(&fake);
    fake.put(
        "apps",
        "replicasets",
        Some("other"),
        json!({
            "apiVersion": "apps/v1",
            "kind": "ReplicaSet",
            "metadata": {
                "name": "web-1",
                "namespace": "other",
                "uid": "uid-web-1",
                "annotations": { "deployment.kubernetes.io/revision": "1" },
                "ownerReferences": [{
                    "apiVersion": "apps/v1",
                    "kind": "Deployment",
                    "name": "web",
                    "uid": "uid-web",
                    "controller": true,
                }],
            },
        }),
    );
    fake.put(
        "",
        "pods",
        Some("other"),
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "name": "web-1-0",
                "namespace": "other",
                "uid": "uid-web-1-0",
                "creationTimestamp": "2026-12-01T10:00:00Z",
                "ownerReferences": [{
                    "apiVersion": "apps/v1",
                    "kind": "ReplicaSet",
                    "name": "web-1",
                    "uid": "uid-web-1",
                    "controller": true,
                }],
            },
            "status": { "printed": "CrashLoopBackOff" },
        }),
    );
    let mut attended = Attended::open_in(&fake, Budgets::default(), &[NAMESPACE, "other"]).await;
    attended
        .until("both causes", |attention| attention.causes.len() == 2)
        .await;
    fake.state()
        .forbidden
        .insert("/apis/apps/v1/namespaces/other/replicasets".to_owned());
    fake.end_watches();
    let refused = attended
        .until("refused in other", |attention| {
            matches!(attention.joined, PodsJoin::RefusedIn { .. })
        })
        .await;
    assert_eq!(titles(&refused), ["checkout-api can't start on revision 4"]);
}

#[tokio::test(start_paused = true)]
async fn the_query_answers_the_causes_the_open_attention_sends() {
    let fake = cluster();
    crashing(&fake);
    deployment(&fake, "web", 3, 2);
    let mut attended = Attended::open(&fake).await;
    let sent = attended
        .until("two causes", |attention| {
            attention.causes.len() == 2 && attention.status == ViewState::Ready
        })
        .await;
    let (hub, _clients) = fake.hub(Budgets::default());
    let answer = read_once(&hub, CONTEXT.to_owned(), vec![NAMESPACE.to_owned()])
        .await
        .unwrap();
    assert_eq!(
        answer,
        Attention {
            changes: Changes::Reading,
            ..sent
        }
    );
}

fn replicas_ready(fake: &Fake, name: &str, deployment: &str, desired: u64, ready: u64) {
    put(
        fake,
        "apps",
        "replicasets",
        json!({
            "apiVersion": "apps/v1",
            "kind": "ReplicaSet",
            "metadata": {
                "name": name,
                "namespace": NAMESPACE,
                "uid": format!("uid-{name}"),
                "annotations": { "deployment.kubernetes.io/revision": "1" },
                "ownerReferences": [{
                    "apiVersion": "apps/v1",
                    "kind": "Deployment",
                    "name": deployment,
                    "uid": format!("uid-{deployment}"),
                    "controller": true,
                }],
            },
            "spec": { "replicas": desired },
            "status": { "readyReplicas": ready },
        }),
    );
}

#[tokio::test(start_paused = true)]
async fn a_failed_pod_its_replica_set_replaced_is_no_cause_and_is_counted_until_the_replica_set_falls_short()
 {
    let fake = cluster();
    fake.print_replica_sets();
    deployment(&fake, "web", 3, 3);
    replicas_ready(&fake, "web-1", "web", 3, 3);
    for at in 0..3 {
        pod(
            &fake,
            &format!("web-1-{at}"),
            Some(("ReplicaSet", "web-1")),
            "Running",
            "2026-12-01T09:00:00Z",
        );
    }
    pod(
        &fake,
        "web-1-evicted",
        Some(("ReplicaSet", "web-1")),
        "Evicted",
        "2026-12-01T09:00:00Z",
    );
    let mut attended = Attended::open(&fake).await;
    let replaced = attended
        .until("the pod replaced", |attention| {
            attention.status == ViewState::Ready && attention.replaced == 1
        })
        .await;
    assert_eq!((replaced.total, replaced.causes.len()), (0, 0));
    assert_eq!(replaced.joined, PodsJoin::Read);

    replicas_ready(&fake, "web-1", "web", 3, 2);
    let failing = attended
        .until("the cause", |attention| {
            titles(attention) == ["web has failing pods on revision 1"]
        })
        .await;
    assert_eq!(failing.replaced, 0);

    replicas_ready(&fake, "web-1", "web", 3, 3);
    let again = attended
        .until("the pod replaced again", |attention| {
            attention.replaced == 1
        })
        .await;
    assert!(again.causes.is_empty());

    let (hub, _clients) = fake.hub(Budgets::default());
    let answer = read_once(&hub, CONTEXT.to_owned(), vec![NAMESPACE.to_owned()])
        .await
        .unwrap();
    assert_eq!(answer.replaced, 1);
}

#[tokio::test(start_paused = true)]
async fn a_refusal_after_the_pods_were_read_takes_their_causes_away() {
    let fake = cluster();
    crashing(&fake);
    let mut attended = Attended::open(&fake).await;
    attended
        .until("the cause", |attention| {
            titles(attention) == ["checkout-api can't start on revision 4"]
        })
        .await;
    fake.state()
        .forbidden
        .insert(format!("/api/v1/namespaces/{NAMESPACE}/pods"));
    fake.end_watches();
    let refused = attended
        .until("refused", |attention| {
            matches!(attention.joined, PodsJoin::Refused { .. })
        })
        .await;
    assert_eq!(titles(&refused), ["checkout-api is short of ready"]);
}

fn crash(fake: &Fake, name: &str, owner: &str, created: &str, restarts: u32) {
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
                "creationTimestamp": created,
                "ownerReferences": [{
                    "apiVersion": "apps/v1",
                    "kind": "ReplicaSet",
                    "name": owner,
                    "uid": format!("uid-{owner}"),
                    "controller": true,
                }],
            },
            "status": {
                "printed": "CrashLoopBackOff",
                "restarts": format!("{restarts} (5m ago)"),
                "containerStatuses": [
                    { "name": "proxy", "ready": true, "state": { "running": {} } },
                    {
                        "name": "api",
                        "restartCount": restarts,
                        "state": { "waiting": { "reason": "CrashLoopBackOff" } },
                        "lastState": { "terminated": { "exitCode": 2 } },
                    },
                ],
            },
        }),
    );
}

fn stamped(lines: &[&str]) -> String {
    lines
        .iter()
        .enumerate()
        .map(|(at, line)| format!("2026-12-04T10:00:{at:02}.000000000Z {line}\n"))
        .collect()
}

const PANIC: &[&str] = &[
    "panic: PAYMENTS_DB_URL is not set",
    "",
    "goroutine 1 [running]:",
    "main.main()",
    "\t/app/main.go:12 +0x1d",
];

fn logs_of(cause: &Cause) -> Option<&FindingLogs> {
    cause.finding.logs.as_ref()
}

fn pod_reads(fake: &Fake, name: &str) -> usize {
    fake.count(&format!("metadata.name%3D{name}"))
}

fn log_reads(fake: &Fake, name: &str) -> usize {
    fake.count(&format!("/pods/{name}/log"))
}

#[tokio::test(start_paused = true)]
async fn the_line_under_a_cause_is_the_panic_of_the_container_that_waits_in_its_failing_revision() {
    let fake = cluster();
    crashing(&fake);
    crash(
        &fake,
        "checkout-api-4-0",
        "checkout-api-4",
        "2026-12-01T10:04:00Z",
        3,
    );
    crash(
        &fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "2026-12-01T10:03:00Z",
        3,
    );
    fake.log(stamped(PANIC));
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("its line", |attention| {
            attention.causes.first().and_then(logs_of).is_some()
        })
        .await;
    assert_eq!(
        logs_of(&attention.causes[0]),
        Some(&FindingLogs {
            container: "api".to_owned(),
            previous: true,
            last_line: Some("panic: PAYMENTS_DB_URL is not set".to_owned()),
        })
    );
    assert_eq!(pod_reads(&fake, "checkout-api-4-1"), 1);
    assert_eq!(log_reads(&fake, "checkout-api-4-1"), 1);
    assert_eq!(fake.count("/log"), 1, "one log read for the cause");
    assert!(
        fake.count("container=api&tailLines=20&timestamps=true") == 1,
        "{:?}",
        fake.state().requests
    );
}

#[tokio::test(start_paused = true)]
async fn a_pods_line_is_read_once_per_restart_count_and_again_when_that_moves() {
    let fake = cluster();
    crashing(&fake);
    crash(
        &fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "2026-12-01T10:03:00Z",
        3,
    );
    fake.log(stamped(PANIC));
    let mut attended = Attended::open(&fake).await;
    attended
        .until("its line", |attention| {
            attention.causes.first().and_then(logs_of).is_some()
        })
        .await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    crash(
        &fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "2026-12-01T10:03:00Z",
        3,
    );
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(
        (
            pod_reads(&fake, "checkout-api-4-1"),
            log_reads(&fake, "checkout-api-4-1")
        ),
        (1, 1),
        "a write that moved no restart reads nothing"
    );

    fake.log(stamped(&["panic: the next one"]));
    crash(
        &fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "2026-12-01T10:03:00Z",
        4,
    );
    attended
        .until("the next line", |attention| {
            attention
                .causes
                .first()
                .and_then(logs_of)
                .and_then(|logs| logs.last_line.as_deref())
                == Some("panic: the next one")
        })
        .await;
    assert_eq!(
        (
            pod_reads(&fake, "checkout-api-4-1"),
            log_reads(&fake, "checkout-api-4-1")
        ),
        (2, 2)
    );
    let first = attended
        .said
        .iter()
        .position(|attention| attention.causes.first().and_then(logs_of).is_some())
        .unwrap();
    assert!(
        attended.said[first..].iter().all(|attention| attention
            .causes
            .first()
            .and_then(logs_of)
            .is_some()),
        "the line stays under its cause while the next is read"
    );
}

#[tokio::test(start_paused = true)]
async fn a_pods_line_is_read_once_per_restart_count_however_often_the_home_shows() {
    let fake = cluster();
    crashing(&fake);
    crash(
        &fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "2026-12-01T10:03:00Z",
        3,
    );
    fake.log(stamped(PANIC));
    let kept = Arc::new(Kept::default());
    for _ in 0..3 {
        let mut attended =
            Attended::open_with(&fake, Budgets::default(), &[NAMESPACE], Arc::clone(&kept)).await;
        attended
            .until("its line", |attention| {
                attention.causes.first().and_then(logs_of).is_some()
            })
            .await;
        drop(attended);
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    assert_eq!(
        (
            pod_reads(&fake, "checkout-api-4-1"),
            log_reads(&fake, "checkout-api-4-1")
        ),
        (1, 1)
    );
}

#[tokio::test(start_paused = true)]
async fn two_homes_shown_at_once_read_a_pods_line_once_per_restart_count_between_them() {
    let fake = cluster();
    crashing(&fake);
    crash(
        &fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "2026-12-01T10:03:00Z",
        3,
    );
    fake.log(stamped(PANIC));
    let kept = Arc::new(Kept::default());
    let mut first =
        Attended::open_with(&fake, Budgets::default(), &[NAMESPACE], Arc::clone(&kept)).await;
    let mut second =
        Attended::open_with(&fake, Budgets::default(), &[NAMESPACE], Arc::clone(&kept)).await;
    let reads = |fake: &Fake| {
        (
            pod_reads(fake, "checkout-api-4-1"),
            log_reads(fake, "checkout-api-4-1"),
        )
    };
    let said = |line: &'static str| {
        move |attention: &Attention| {
            attention
                .causes
                .first()
                .and_then(logs_of)
                .and_then(|logs| logs.last_line.as_deref())
                == Some(line)
        }
    };
    first
        .until("its line", said("panic: PAYMENTS_DB_URL is not set"))
        .await;
    second
        .until("its line", said("panic: PAYMENTS_DB_URL is not set"))
        .await;
    assert_eq!(reads(&fake), (1, 1), "at open");

    fake.log(stamped(&["panic: the next one"]));
    crash(
        &fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "2026-12-01T10:03:00Z",
        4,
    );
    first
        .until("the next line", said("panic: the next one"))
        .await;
    second
        .until("the next line", said("panic: the next one"))
        .await;
    assert_eq!(reads(&fake), (2, 2), "after a restart");
}

fn page_of(
    hub: &Hub,
    kept: &Kept,
    name: &str,
) -> (
    crate::objects::Opened,
    mpsc::UnboundedReceiver<twigo_ipc::ObjectBatch>,
) {
    let object = hub
        .object(
            CONTEXT,
            twigo_kinds::PODS.resource(),
            Some(NAMESPACE.to_owned()),
            name,
        )
        .unwrap();
    let (sender, batches) = mpsc::unbounded_channel();
    let opened = crate::objects::Opened::spawn(
        hub.clone(),
        crate::objects::Target {
            context: CONTEXT.to_owned(),
            namespace: Some(NAMESPACE.to_owned()),
        },
        object,
        twigo_ipc::ObjectParts {
            overview: true,
            ..Default::default()
        },
        None,
        crate::objects::Lent {
            last_lines: Arc::clone(&kept.last_lines),
            ..Default::default()
        },
        move |batch| sender.send(batch).is_ok(),
    );
    (opened, batches)
}

async fn until_the_page_shows(
    opened: &crate::objects::Opened,
    batches: &mut mpsc::UnboundedReceiver<twigo_ipc::ObjectBatch>,
    line: &str,
) {
    let shown = |batch: &twigo_ipc::ObjectBatch| {
        batch.overview.iter().any(|overview| {
            overview
                .sections
                .iter()
                .flat_map(|section| &section.blocks)
                .any(|block| match block {
                    twigo_ipc::Block::Diagnostics { findings } => findings.iter().any(|finding| {
                        finding
                            .logs
                            .as_ref()
                            .is_some_and(|logs| logs.last_line.as_deref() == Some(line))
                    }),
                    _ => false,
                })
        })
    };
    let waited = async {
        loop {
            let batch = batches.recv().await.expect("the page runs");
            opened.ack(batch.seq);
            if shown(&batch) {
                return;
            }
        }
    };
    timeout(Duration::from_secs(600), waited)
        .await
        .unwrap_or_else(|_| panic!("no page showed {line:?}"));
}

#[tokio::test(start_paused = true)]
async fn a_pod_page_opened_beside_the_home_shows_the_line_the_home_read_without_reading_it_again() {
    let fake = cluster();
    crashing(&fake);
    crash(
        &fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "2026-12-01T10:03:00Z",
        3,
    );
    fake.log(stamped(PANIC));
    let kept = Arc::new(Kept::default());
    let mut attended =
        Attended::open_with(&fake, Budgets::default(), &[NAMESPACE], Arc::clone(&kept)).await;
    attended
        .until("its line", |attention| {
            attention.causes.first().and_then(logs_of).is_some()
        })
        .await;
    assert_eq!(log_reads(&fake, "checkout-api-4-1"), 1);

    let (page, mut batches) = page_of(&attended.hub, &kept, "checkout-api-4-1");
    until_the_page_shows(&page, &mut batches, PANIC[0]).await;
    assert_eq!(log_reads(&fake, "checkout-api-4-1"), 1);
}

#[tokio::test(start_paused = true)]
async fn a_home_opened_beside_a_pod_page_shows_the_line_the_page_read_without_reading_it_again() {
    let fake = cluster();
    crashing(&fake);
    crash(
        &fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "2026-12-01T10:03:00Z",
        3,
    );
    fake.log(stamped(PANIC));
    let kept = Arc::new(Kept::default());
    let (hub, _clients) = fake.hub(Budgets::default());
    let (page, mut batches) = page_of(&hub, &kept, "checkout-api-4-1");
    until_the_page_shows(&page, &mut batches, PANIC[0]).await;
    assert_eq!(log_reads(&fake, "checkout-api-4-1"), 1);

    let mut attended =
        Attended::open_with(&fake, Budgets::default(), &[NAMESPACE], Arc::clone(&kept)).await;
    attended
        .until("its line", |attention| {
            attention
                .causes
                .first()
                .and_then(logs_of)
                .and_then(|logs| logs.last_line.as_deref())
                == Some(PANIC[0])
        })
        .await;
    assert_eq!(log_reads(&fake, "checkout-api-4-1"), 1);
}

#[tokio::test(start_paused = true)]
async fn the_oldest_pod_that_passes_through_running_is_read_again_at_its_next_restart_and_the_other_is_not()
 {
    let fake = cluster();
    crashing(&fake);
    for (name, created) in [
        ("checkout-api-4-0", "2026-12-01T10:04:00Z"),
        ("checkout-api-4-1", "2026-12-01T10:03:00Z"),
    ] {
        crash(&fake, name, "checkout-api-4", created, 3);
    }
    fake.log(stamped(PANIC));
    let mut attended = Attended::open(&fake).await;
    attended
        .until("its line", |attention| {
            attention.causes.first().and_then(logs_of).is_some()
        })
        .await;
    let reads = |fake: &Fake| {
        ["checkout-api-4-1", "checkout-api-4-0"]
            .map(|name| (pod_reads(fake, name), log_reads(fake, name)))
    };
    assert_eq!(reads(&fake), [(1, 1), (0, 0)], "the oldest and the other");

    for restarts in [4, 5] {
        pod(
            &fake,
            "checkout-api-4-1",
            Some(("ReplicaSet", "checkout-api-4")),
            "Running",
            "2026-12-01T10:03:00Z",
        );
        attended.drain_for(Duration::from_secs(5)).await;
        crash(
            &fake,
            "checkout-api-4-1",
            "checkout-api-4",
            "2026-12-01T10:03:00Z",
            restarts,
        );
        attended.drain_for(Duration::from_secs(5)).await;
        let last = attended.said.last().unwrap();
        assert!(logs_of(&last.causes[0]).is_some());
    }
    assert_eq!(
        reads(&fake),
        [(3, 3), (1, 1)],
        "the oldest at each restart, the other once"
    );
}

#[tokio::test(start_paused = true)]
async fn a_pod_that_never_ran_names_its_container_and_has_no_line_to_read() {
    let fake = cluster();
    put(
        &fake,
        "",
        "pods",
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": { "name": "web-0", "namespace": NAMESPACE, "uid": "uid-web-0" },
            "status": {
                "printed": "ImagePullBackOff",
                "containerStatuses": [{
                    "name": "web",
                    "state": { "waiting": { "reason": "ImagePullBackOff" } },
                }],
            },
        }),
    );
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("its container", |attention| {
            attention.causes.first().and_then(logs_of).is_some()
        })
        .await;
    assert_eq!(
        logs_of(&attention.causes[0]),
        Some(&FindingLogs {
            container: "web".to_owned(),
            previous: false,
            last_line: None,
        })
    );
    assert_eq!(fake.count("/log"), 0);
}

fn never_ran(fake: &Fake, namespace: &str, name: &str) {
    fake.put(
        "",
        "pods",
        Some(namespace),
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": { "name": name, "namespace": namespace, "uid": format!("uid-{name}") },
            "status": {
                "printed": "ImagePullBackOff",
                "containerStatuses": [{
                    "name": "web",
                    "state": { "waiting": { "reason": "ImagePullBackOff" } },
                }],
            },
        }),
    );
}

fn cause_of<'a>(attention: &'a Attention, name: &str) -> Option<&'a Cause> {
    attention
        .causes
        .iter()
        .find(|cause| cause.workload.name == name)
}

#[tokio::test(start_paused = true)]
async fn a_line_that_the_core_let_go_of_while_it_was_shown_is_read_again_at_the_next_fold() {
    let fake = cluster();
    never_ran(&fake, NAMESPACE, "web-0");
    never_ran(&fake, "other", "api-0");
    let kept = Arc::new(Kept::default());
    let shown = |name: &'static str| {
        move |attention: &Attention| cause_of(attention, name).and_then(logs_of).is_some()
    };
    let mut first =
        Attended::open_with(&fake, Budgets::default(), &[NAMESPACE], Arc::clone(&kept)).await;
    first.until("its line", shown("web-0")).await;

    tokio::time::sleep(Duration::from_secs(11 * 60)).await;
    let mut beside =
        Attended::open_with(&fake, Budgets::default(), &["other"], Arc::clone(&kept)).await;
    beside.until("its line", shown("api-0")).await;

    never_ran(&fake, NAMESPACE, "web-1");
    first.drain_for(Duration::from_secs(5)).await;
    let last = first.said.last().unwrap();
    assert_eq!(titles(last).len(), 2, "{:?}", titles(last));
    assert!(
        shown("web-0")(last),
        "the line under web-0 after the next fold"
    );
    assert_eq!(pod_reads(&fake, "web-0"), 2);
}

#[tokio::test(start_paused = true)]
async fn a_pod_with_no_container_to_read_is_read_once_however_often_the_causes_fold() {
    let fake = cluster();
    pod(&fake, "gone-0", None, "Evicted", "2026-12-01T10:00:00Z");
    let mut attended = Attended::open(&fake).await;
    attended
        .until("its cause", |attention| {
            cause_of(attention, "gone-0").is_some()
        })
        .await;
    for at in 1..4 {
        pod(
            &fake,
            &format!("gone-{at}"),
            None,
            "Evicted",
            "2026-12-01T10:00:00Z",
        );
        attended.drain_for(Duration::from_secs(5)).await;
    }
    assert_eq!(attended.said.last().unwrap().causes.len(), 4);
    assert_eq!(pod_reads(&fake, "gone-0"), 1);
}

fn errored(fake: &Fake, name: &str) {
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
                "creationTimestamp": "2026-12-01T10:00:00Z",
            },
            "status": {
                "printed": "Error",
                "containerStatuses": [{
                    "name": "job",
                    "restartCount": 0,
                    "state": { "terminated": { "exitCode": 1 } },
                }],
            },
        }),
    );
}

async fn read_again_after(
    failed: &str,
    fail: impl Fn(&Fake),
    reads: (usize, usize),
    later: (usize, usize),
) {
    let fake = cluster();
    fake.log(stamped(PANIC));
    let kept = Arc::new(Kept::default());
    let mut first =
        Attended::open_with(&fake, Budgets::default(), &[NAMESPACE], Arc::clone(&kept)).await;
    first
        .until("ready", |attention| {
            attention.status == ViewState::Ready && !matches!(attention.changes, Changes::Reading)
        })
        .await;
    fail(&fake);
    errored(&fake, "batch-0");
    first
        .until("its cause", |attention| {
            cause_of(attention, "batch-0").is_some()
        })
        .await;
    first.drain_for(Duration::from_secs(5)).await;
    fake.state().no_endpoints.clear();
    errored(&fake, "batch-1");
    first.drain_for(Duration::from_secs(5)).await;
    let last = first.said.last().unwrap();
    assert_eq!(last.causes.len(), 2, "{failed}");
    assert_eq!(
        cause_of(last, "batch-0")
            .and_then(logs_of)
            .and_then(|logs| logs.last_line.as_deref()),
        None,
        "{failed}"
    );
    assert_eq!(
        (pod_reads(&fake, "batch-0"), log_reads(&fake, "batch-0")),
        reads,
        "{failed} is not read again as the causes fold"
    );
    drop(first);

    let mut again =
        Attended::open_with(&fake, Budgets::default(), &[NAMESPACE], Arc::clone(&kept)).await;
    again
        .until("its line", |attention| {
            cause_of(attention, "batch-0")
                .and_then(logs_of)
                .and_then(|logs| logs.last_line.as_deref())
                == Some(PANIC[0])
        })
        .await;
    assert_eq!(
        (pod_reads(&fake, "batch-0"), log_reads(&fake, "batch-0")),
        later,
        "{failed}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_line_whose_read_failed_is_read_again_by_the_next_home_and_not_at_each_fold() {
    read_again_after(
        "the pod",
        |fake| fake.state().unavailable = 1,
        (1, 0),
        (2, 1),
    )
    .await;
    let log = format!("/api/v1/namespaces/{NAMESPACE}/pods/batch-0/log");
    read_again_after(
        "the log",
        |fake| {
            fake.state().no_endpoints.insert(log.clone());
        },
        (1, 1),
        (1, 2),
    )
    .await;
}

fn rejected() -> ViewState {
    ViewState::Stale {
        cause: ViewState::Unauthorized.refusal(),
    }
}

#[tokio::test(start_paused = true)]
async fn an_attention_whose_credentials_are_rejected_keeps_its_causes_and_reads_their_lines_later()
{
    for refused in [
        format!("/api/v1/namespaces/{NAMESPACE}/pods"),
        format!("/apis/apps/v1/namespaces/{NAMESPACE}/deployments"),
    ] {
        let fake = cluster();
        fake.log(stamped(PANIC));
        let log = format!("/api/v1/namespaces/{NAMESPACE}/pods/batch-0/log");
        fake.state().unauthorized.insert(log);
        errored(&fake, "batch-0");
        let mut attended = Attended::open(&fake).await;
        attended
            .until("its cause", |attention| {
                attention.status == ViewState::Ready && cause_of(attention, "batch-0").is_some()
            })
            .await;
        attended.drain_for(Duration::from_secs(5)).await;
        let read = attended.said.last().unwrap().clone();

        fake.state().unauthorized.insert(refused);
        fake.end_watches();
        let kept = attended
            .until("the refusal", |attention| attention.status == rejected())
            .await;
        assert_eq!(kept.causes, read.causes);
        assert_eq!(kept.joined, PodsJoin::Read);
        let reads = (pod_reads(&fake, "batch-0"), log_reads(&fake, "batch-0"));
        attended.drain_for(Duration::from_secs(600)).await;
        assert_eq!(attended.said.last().unwrap().causes, read.causes);
        assert_eq!(
            (pod_reads(&fake, "batch-0"), log_reads(&fake, "batch-0")),
            reads
        );

        fake.state().unauthorized.clear();
        attended
            .until("its line", |attention| {
                attention.status == ViewState::Ready
                    && cause_of(attention, "batch-0")
                        .and_then(logs_of)
                        .and_then(|logs| logs.last_line.as_deref())
                        == Some(PANIC[0])
            })
            .await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_log_read_the_cluster_refuses_answers_with_the_container_and_no_line_which_no_later_home_reads_again()
 {
    let fake = cluster();
    fake.log(stamped(PANIC));
    fake.state()
        .forbidden
        .insert(format!("/api/v1/namespaces/{NAMESPACE}/pods/batch-0/log"));
    errored(&fake, "batch-0");
    let kept = Arc::new(Kept::default());
    for _ in 0..3 {
        let mut attended =
            Attended::open_with(&fake, Budgets::default(), &[NAMESPACE], Arc::clone(&kept)).await;
        let attention = attended
            .until("its container", |attention| {
                cause_of(attention, "batch-0").and_then(logs_of).is_some()
            })
            .await;
        assert_eq!(
            cause_of(&attention, "batch-0").and_then(logs_of),
            Some(&FindingLogs {
                container: "job".to_owned(),
                previous: false,
                last_line: None,
            })
        );
        drop(attended);
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
    assert_eq!(
        (pod_reads(&fake, "batch-0"), log_reads(&fake, "batch-0")),
        (1, 1)
    );
}

#[tokio::test(start_paused = true)]
async fn a_pod_read_the_cluster_refuses_answers_with_no_container_which_no_later_home_reads_again()
{
    let fake = cluster();
    fake.log(stamped(PANIC));
    fake.state()
        .forbidden_field_selectors
        .insert("metadata.name=batch-0".to_owned());
    errored(&fake, "batch-0");
    let kept = Arc::new(Kept::default());
    for _ in 0..3 {
        let mut attended =
            Attended::open_with(&fake, Budgets::default(), &[NAMESPACE], Arc::clone(&kept)).await;
        attended
            .until("its cause", |attention| {
                cause_of(attention, "batch-0").is_some()
            })
            .await;
        attended.drain_for(Duration::from_secs(10)).await;
        let said = attended.said.last().expect("a batch");
        assert_eq!(cause_of(said, "batch-0").and_then(logs_of), None);
        drop(attended);
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
    assert_eq!(
        (pod_reads(&fake, "batch-0"), log_reads(&fake, "batch-0")),
        (1, 0)
    );
}

#[tokio::test(start_paused = true)]
async fn a_read_that_fails_after_a_restart_leaves_the_line_of_the_restart_before_until_the_next_answer()
 {
    let fake = cluster();
    crashing(&fake);
    let restart = |restarts| {
        crash(
            &fake,
            "checkout-api-4-1",
            "checkout-api-4",
            "2026-12-01T10:03:00Z",
            restarts,
        );
    };
    let line = |attention: &Attention| {
        cause_of(attention, "checkout-api")
            .and_then(logs_of)
            .and_then(|logs| logs.last_line.clone())
    };
    restart(3);
    fake.log(stamped(PANIC));
    let mut attended = Attended::open(&fake).await;
    attended
        .until("its line", |attention| line(attention).is_some())
        .await;

    let log = format!("/api/v1/namespaces/{NAMESPACE}/pods/checkout-api-4-1/log");
    fake.state().no_endpoints.insert(log.clone());
    fake.log(stamped(&["panic: the next one"]));
    restart(4);
    attended.drain_for(Duration::from_secs(30)).await;
    assert_eq!(log_reads(&fake, "checkout-api-4-1"), 2);
    pod(
        &fake,
        "other-0",
        Some(("StatefulSet", "other")),
        "CrashLoopBackOff",
        "2026-12-01T10:05:00Z",
    );
    let later = attended
        .until("the next fold", |attention| attention.causes.len() == 2)
        .await;
    assert_eq!(line(&later).as_deref(), Some(PANIC[0]));

    fake.state().no_endpoints.remove(&log);
    restart(5);
    attended
        .until("the next answer", |attention| {
            line(attention).as_deref() == Some("panic: the next one")
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn the_query_reads_no_pod_for_a_line_and_no_log() {
    let fake = cluster();
    crashing(&fake);
    crash(
        &fake,
        "checkout-api-4-1",
        "checkout-api-4",
        "2026-12-01T10:03:00Z",
        3,
    );
    fake.log(stamped(PANIC));
    let (hub, _clients) = fake.hub(Budgets::default());
    let answer = read_once(&hub, CONTEXT.to_owned(), vec![NAMESPACE.to_owned()])
        .await
        .unwrap();
    assert_eq!(answer.causes.len(), 1);
    assert_eq!(logs_of(&answer.causes[0]), None);
    assert_eq!(pod_reads(&fake, "checkout-api-4-1"), 0);
    assert_eq!(fake.count("/log"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_query_beside_an_open_attention_reads_nothing_again_and_answers_at_once() {
    let fake = cluster();
    crashing(&fake);
    let mut attended = Attended::open(&fake).await;
    let sent = attended
        .until("the cause", |attention| {
            attention.causes.len() == 1 && attention.status == ViewState::Ready
        })
        .await;
    let requests = fake.state().requests.len();
    let started = Instant::now();
    let answer = read_once(
        &attended.hub,
        CONTEXT.to_owned(),
        vec![NAMESPACE.to_owned()],
    )
    .await
    .unwrap();
    assert_eq!(started.elapsed(), Duration::ZERO);
    assert_eq!(fake.state().requests.len(), requests);
    assert_eq!(answer.causes[0].finding, {
        let mut finding = sent.causes[0].finding.clone();
        finding.logs = None;
        finding
    });
}

fn ago(seconds: i64) -> String {
    let now = Timestamp::now().as_second();
    Timestamp::from_second(now - seconds).unwrap().to_string()
}

fn minutes(count: i64) -> String {
    ago(count * 60)
}

fn managed(
    manager: &str,
    operation: &str,
    subresource: Option<&str>,
    time: &str,
    template: bool,
) -> Value {
    let mut entry = json!({
        "manager": manager,
        "operation": operation,
        "apiVersion": "apps/v1",
        "time": time,
        "fieldsType": "FieldsV1",
        "fieldsV1": if template {
            json!({ "f:spec": { "f:replicas": {}, "f:template": { "f:spec": {} } } })
        } else {
            json!({ "f:spec": { "f:replicas": {} } })
        },
    });
    if let Some(subresource) = subresource {
        entry["subresource"] = json!(subresource);
    }
    entry
}

fn written(fake: &Fake, group: &str, resource: &str, name: &str, entries: Vec<Value>) {
    let path = format!("/apis/{group}/v1/namespaces/{NAMESPACE}/{resource}/{name}");
    let mut object = fake.object(&path).unwrap_or_else(|| {
        json!({
            "apiVersion": "apps/v1",
            "metadata": {
                "name": name,
                "namespace": NAMESPACE,
                "uid": format!("uid-{name}"),
                "creationTimestamp": "2026-12-01T10:00:00Z",
            },
            "spec": { "replicas": 1 },
            "status": { "readyReplicas": 1 },
        })
    });
    object["metadata"]["managedFields"] = json!(entries);
    put(fake, group, resource, object);
}

fn made(fake: &Fake, name: &str, deployment: &str, revision: u64, created: &str) {
    replica_set(fake, name, Some(deployment), revision);
    let path = format!("/apis/apps/v1/namespaces/{NAMESPACE}/replicasets/{name}");
    let mut object = fake.object(&path).unwrap();
    object["metadata"]["creationTimestamp"] = json!(created);
    put(fake, "apps", "replicasets", object);
}

fn read(attention: &Attention) -> (u32, &[Change]) {
    match &attention.changes {
        Changes::Read { total, writes, .. } => (*total, writes),
        other => panic!("{other:?}"),
    }
}

fn managers(writes: &[Change]) -> Vec<&str> {
    writes.iter().map(|write| write.manager.as_str()).collect()
}

async fn changes_of_open(attended: &mut Attended) -> Attention {
    attended
        .until("the writes", |attention| {
            matches!(attention.changes, Changes::Read { .. })
        })
        .await
}

async fn changes_of(fake: &Fake) -> Attention {
    changes_of_open(&mut Attended::open(fake).await).await
}

fn metadata_reads_in(fake: &Fake, namespace: &str, resource: &str) -> usize {
    let path = format!("/apis/apps/v1/namespaces/{namespace}/{resource}?limit=500");
    fake.state()
        .requests
        .iter()
        .filter(|(_, uri)| *uri == path)
        .count()
}

fn metadata_reads(fake: &Fake, resource: &str) -> usize {
    metadata_reads_in(fake, NAMESPACE, resource)
}

#[tokio::test(start_paused = true)]
async fn the_last_hours_writes_of_deployments_statefulsets_and_daemonsets_come_newest_first_without_a_status_write()
 {
    let fake = cluster();
    let thirty = minutes(30);
    written(
        &fake,
        "apps",
        "deployments",
        "checkout-api",
        vec![
            managed("old-pipeline", "Apply", None, &minutes(90), true),
            managed(
                "kube-controller-manager",
                "Update",
                Some("status"),
                &minutes(1),
                false,
            ),
            managed("kubectl-client-side-apply", "Update", None, &thirty, true),
        ],
    );
    written(
        &fake,
        "apps",
        "statefulsets",
        "db",
        vec![managed("helm", "Update", None, &minutes(10), true)],
    );
    written(
        &fake,
        "apps",
        "daemonsets",
        "agent",
        vec![managed("argocd", "Apply", None, &minutes(5), false)],
    );
    let attention = changes_of(&fake).await;
    let (total, writes) = read(&attention);
    assert_eq!(total, 3);
    assert_eq!(
        managers(writes),
        ["argocd", "helm", "kubectl-client-side-apply"]
    );
    assert_eq!(
        writes[0].workload,
        reference("apps", "v1", "DaemonSet", "agent")
    );
    assert_eq!(
        writes[1].workload,
        reference("apps", "v1", "StatefulSet", "db")
    );
    assert_eq!(
        writes[2].workload,
        reference("apps", "v1", "Deployment", "checkout-api")
    );
    assert_eq!(writes[2].at, thirty);
    assert!(writes.iter().all(|write| !write.cause));
    assert!(matches!(
        attention.changes,
        Changes::Read { refused: None, .. }
    ));
}

#[tokio::test(start_paused = true)]
async fn a_write_names_the_revision_whose_replica_set_the_controller_made_right_after_it_and_else_says_nothing()
 {
    let fake = cluster();
    written(
        &fake,
        "apps",
        "deployments",
        "checkout-api",
        vec![
            managed("ci-deploy", "Apply", None, &minutes(10), true),
            managed("kubectl", "Update", Some("scale"), &minutes(5), false),
            managed("slow-pipeline", "Update", None, &minutes(20), true),
            managed("helm", "Update", None, &minutes(40), true),
        ],
    );
    made(
        &fake,
        "checkout-api-2",
        "checkout-api",
        2,
        &ago(60 * 10 + 5),
    );
    made(
        &fake,
        "checkout-api-3",
        "checkout-api",
        3,
        &ago(60 * 40 - 1),
    );
    made(
        &fake,
        "checkout-api-4",
        "checkout-api",
        4,
        &ago(60 * 10 - 2),
    );
    made(&fake, "checkout-api-5", "checkout-api", 5, &ago(60 * 5 - 1));
    made(
        &fake,
        "checkout-api-6",
        "checkout-api",
        6,
        &ago(60 * 20 - 90),
    );
    let attention = changes_of(&fake).await;
    let (_, writes) = read(&attention);
    let said: Vec<(&str, Option<u64>)> = writes
        .iter()
        .map(|write| (write.manager.as_str(), write.revision))
        .collect();
    assert_eq!(
        said,
        [
            ("kubectl", None),
            ("ci-deploy", Some(4)),
            ("slow-pipeline", None),
            ("helm", Some(3)),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_write_names_its_revision_once_the_replica_set_the_controller_made_after_it_arrives() {
    let fake = cluster();
    written(
        &fake,
        "apps",
        "deployments",
        "checkout-api",
        vec![managed("ci-deploy", "Apply", None, &minutes(10), true)],
    );
    let mut attended = Attended::open(&fake).await;
    let attention = changes_of_open(&mut attended).await;
    assert_eq!(read(&attention).1[0].revision, None);

    made(
        &fake,
        "checkout-api-4",
        "checkout-api",
        4,
        &ago(60 * 10 - 2),
    );
    let attention = attended
        .until("the revision", |attention| {
            matches!(&attention.changes, Changes::Read { writes, .. }
                if writes.iter().any(|write| write.revision.is_some()))
        })
        .await;
    assert_eq!(read(&attention).1[0].revision, Some(4));
}

#[tokio::test(start_paused = true)]
async fn the_mark_moves_to_an_earlier_write_when_the_oldest_failing_pod_of_its_cause_runs_again() {
    let fake = cluster();
    crashing(&fake);
    for (at, created) in [(0, minutes(30)), (1, minutes(10))] {
        pod(
            &fake,
            &format!("checkout-api-4-{at}"),
            Some(("ReplicaSet", "checkout-api-4")),
            "CrashLoopBackOff",
            &created,
        );
    }
    written(
        &fake,
        "apps",
        "deployments",
        "checkout-api",
        vec![
            managed("old", "Apply", None, &minutes(40), false),
            managed("ci-deploy", "Apply", None, &minutes(20), false),
            managed("late", "Update", None, &minutes(5), false),
        ],
    );
    let marks = |attention: &Attention| -> Vec<(String, bool)> {
        match &attention.changes {
            Changes::Read { writes, .. } => writes
                .iter()
                .map(|write| (write.manager.clone(), write.cause))
                .collect(),
            _ => Vec::new(),
        }
    };
    let marked = |manager: &'static str| {
        move |attention: &Attention| marks(attention).contains(&(manager.to_owned(), true))
    };
    let mut attended = Attended::open(&fake).await;
    attended.until("the first mark", marked("old")).await;

    pod(
        &fake,
        "checkout-api-4-0",
        Some(("ReplicaSet", "checkout-api-4")),
        "Running",
        &minutes(30),
    );
    let attention = attended.until("the mark moved", marked("ci-deploy")).await;
    assert_eq!(
        marks(&attention),
        [
            ("late".to_owned(), false),
            ("ci-deploy".to_owned(), true),
            ("old".to_owned(), false)
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn the_latest_write_at_or_before_the_start_of_a_cause_is_marked_and_none_after_it() {
    let fake = cluster();
    crashing(&fake);
    for (at, created) in [(0, minutes(10)), (1, minutes(9))] {
        pod(
            &fake,
            &format!("checkout-api-4-{at}"),
            Some(("ReplicaSet", "checkout-api-4")),
            "CrashLoopBackOff",
            &created,
        );
    }
    written(
        &fake,
        "apps",
        "deployments",
        "checkout-api",
        vec![
            managed("old", "Apply", None, &minutes(40), true),
            managed("ci-deploy", "Apply", None, &minutes(12), true),
            managed("late", "Update", None, &minutes(3), false),
        ],
    );
    made(
        &fake,
        "checkout-api-4",
        "checkout-api",
        4,
        &ago(60 * 12 - 1),
    );
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("the mark", |attention| {
            matches!(&attention.changes, Changes::Read { writes, .. }
                if writes.iter().any(|write| write.cause))
        })
        .await;
    let (total, writes) = read(&attention);
    assert_eq!(total, 3);
    let marks: Vec<(&str, bool)> = writes
        .iter()
        .map(|write| (write.manager.as_str(), write.cause))
        .collect();
    assert_eq!(
        marks,
        [("late", false), ("ci-deploy", true), ("old", false)]
    );
    assert_eq!(writes[1].revision, Some(4));
}

#[tokio::test(start_paused = true)]
async fn no_write_is_marked_where_every_write_came_after_the_cause_began() {
    let fake = cluster();
    crashing(&fake);
    for at in 0..2 {
        pod(
            &fake,
            &format!("checkout-api-4-{at}"),
            Some(("ReplicaSet", "checkout-api-4")),
            "CrashLoopBackOff",
            &minutes(30),
        );
    }
    written(
        &fake,
        "apps",
        "deployments",
        "checkout-api",
        vec![
            managed("a", "Apply", None, &minutes(10), true),
            managed("b", "Update", None, &minutes(3), true),
        ],
    );
    let mut attended = Attended::open(&fake).await;
    attended
        .until("the cause", |attention| !attention.causes.is_empty())
        .await;
    let attention = attended
        .until("the writes", |attention| {
            matches!(attention.changes, Changes::Read { .. })
        })
        .await;
    let (total, writes) = read(&attention);
    assert_eq!(total, 2);
    assert!(writes.iter().all(|write| !write.cause));
}

#[tokio::test(start_paused = true)]
async fn a_batch_carries_the_newest_twenty_writes_and_the_one_before_a_cause_however_old_it_is() {
    let fake = cluster();
    for at in 1..=25 {
        let name = format!("s{at}");
        written(
            &fake,
            "apps",
            "statefulsets",
            &name,
            vec![managed("ci-deploy", "Apply", None, &minutes(at), false)],
        );
    }
    pod(
        &fake,
        "s25-0",
        Some(("StatefulSet", "s25")),
        "CrashLoopBackOff",
        &ago(60 * 25 - 30),
    );
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("the mark", |attention| {
            matches!(&attention.changes, Changes::Read { writes, .. }
                if writes.iter().any(|write| write.cause))
        })
        .await;
    let (total, writes) = read(&attention);
    assert_eq!(total, 25);
    assert_eq!(writes.len(), 21);
    let names: Vec<&str> = writes
        .iter()
        .map(|write| write.workload.name.as_str())
        .collect();
    assert_eq!(names[0], "s1");
    assert_eq!(names[19], "s20");
    assert_eq!(names[20], "s25");
    assert_eq!(
        writes.iter().filter(|write| write.cause).count(),
        1,
        "only s25's"
    );
    assert!(writes[20].cause);
}

#[tokio::test(start_paused = true)]
async fn a_scope_whose_lists_all_refuse_says_so_and_one_whose_other_lists_answer_keeps_their_writes()
 {
    let fake = cluster();
    written(
        &fake,
        "apps",
        "deployments",
        "checkout-api",
        vec![managed("ci-deploy", "Apply", None, &minutes(10), true)],
    );
    for resource in ["statefulsets", "daemonsets"] {
        fake.state()
            .forbidden
            .insert(format!("/apis/apps/v1/namespaces/{NAMESPACE}/{resource}"));
    }
    let attention = changes_of(&fake).await;
    assert_eq!(managers(read(&attention).1), ["ci-deploy"]);
    let Changes::Read { refused, .. } = &attention.changes else {
        unreachable!();
    };
    assert_eq!(
        refused.as_ref().map(|error| error.code),
        Some(ErrorCode::ServerForbidden)
    );

    let refused = cluster();
    for resource in ["deployments", "statefulsets", "daemonsets"] {
        refused
            .state()
            .forbidden
            .insert(format!("/apis/apps/v1/namespaces/{NAMESPACE}/{resource}"));
    }
    let mut attended = Attended::open(&refused).await;
    let attention = attended
        .until("refused", |attention| {
            matches!(attention.changes, Changes::Refused { .. })
        })
        .await;
    let Changes::Refused { error } = &attention.changes else {
        unreachable!();
    };
    assert_eq!(error.code, ErrorCode::ServerForbidden);
}

fn lists_of_writes() -> [String; 3] {
    ["deployments", "statefulsets", "daemonsets"]
        .map(|resource| format!("/apis/apps/v1/namespaces/{NAMESPACE}/{resource}"))
}

#[tokio::test(start_paused = true)]
async fn the_writes_are_read_as_soon_as_the_cluster_answers_again() {
    let fake = cluster();
    written(
        &fake,
        "apps",
        "deployments",
        "checkout-api",
        vec![managed("ci-deploy", "Apply", None, &minutes(10), true)],
    );
    fake.state().no_endpoints.extend(lists_of_writes());
    let mut attended = Attended::open(&fake).await;
    attended
        .until("the refusal", |attention| {
            matches!(attention.changes, Changes::Refused { .. })
        })
        .await;

    fake.state().no_endpoints.clear();
    let from = Instant::now();
    let attention = changes_of_open(&mut attended).await;
    assert_eq!(managers(read(&attention).1), ["ci-deploy"]);
    assert!(from.elapsed() < 2 * RETRY_WITHIN, "{:?}", from.elapsed());
}

#[tokio::test(start_paused = true)]
async fn a_credential_that_failed_for_one_list_of_writes_is_not_tried_for_the_rest() {
    let fake = cluster();
    fake.state().unauthorized.extend(lists_of_writes());
    let mut attended = Attended::open(&fake).await;
    attended
        .until("the refusal", |attention| {
            matches!(attention.changes, Changes::Refused { .. })
        })
        .await;
    assert_eq!(metadata_reads(&fake, "statefulsets"), 0);
}

fn unread(attention: &Attention) -> Option<ErrorCode> {
    match &attention.changes {
        Changes::Read { refused, .. } => refused.as_ref().map(|error| error.code),
        Changes::Refused { error } => Some(error.code),
        Changes::Reading => None,
    }
}

fn whole(attention: &Attention) -> bool {
    matches!(attention.changes, Changes::Read { refused: None, .. })
}

#[tokio::test(start_paused = true)]
async fn a_list_of_writes_that_was_not_read_is_asked_for_again_while_the_others_stand() {
    let fake = cluster();
    for (resource, manager, age) in [("deployments", "helm", 10), ("statefulsets", "ci", 5)] {
        let write = managed(manager, "Apply", None, &minutes(age), true);
        written(&fake, "apps", resource, "web", vec![write]);
    }
    let [_, stateful_sets, daemon_sets] = lists_of_writes();
    fake.state().forbidden.insert(stateful_sets);
    fake.state().no_endpoints.insert(daemon_sets);
    let mut attended = Attended::open(&fake).await;
    attended.drain_for(Duration::from_secs(1)).await;
    let said = attended.said.pop().unwrap();
    assert_eq!(said.status, ViewState::Ready);
    assert_eq!(managers(read(&said).1), ["helm"]);
    assert_eq!(unread(&said), Some(ErrorCode::ServerForbidden));

    attended.said.clear();
    let asked = metadata_reads(&fake, "statefulsets");
    for _ in 0..5 {
        attended.drain_for(Duration::from_secs(60)).await;
        fake.bookmark();
    }
    let asked = metadata_reads(&fake, "statefulsets") - asked;
    assert!(
        (4..=5).contains(&asked),
        "asked for {asked} times in five minutes"
    );
    for again in &attended.said {
        assert_eq!(*again, said, "nothing changed");
    }

    {
        let mut state = fake.state();
        state.forbidden.clear();
        state.no_endpoints.clear();
    }
    attended.drain_for(Duration::from_secs(61)).await;
    let stood = |said: &Attention| said.status == ViewState::Ready;
    assert!(attended.said.iter().all(stood), "{:?}", attended.said);
    let last = attended.said.last().unwrap();
    assert!(whole(last), "{last:?}");
    assert_eq!(managers(read(last).1), ["ci", "helm"]);
}

#[tokio::test(start_paused = true)]
async fn what_an_api_server_refused_as_it_started_is_read_as_soon_as_it_answers_the_watches() {
    let whose_own_pause_may_end_first = 10;
    for _ in 0..whose_own_pause_may_end_first {
        let fake = cluster();
        let write = managed("helm", "Apply", None, &minutes(10), true);
        written(&fake, "apps", "deployments", "web", vec![write]);
        fake.state().forbidden.extend(lists_of_writes());
        let mut attended = Attended::open(&fake).await;
        attended.drain_for(Duration::from_secs(5)).await;
        let last = attended.said.last().unwrap();
        assert!(matches!(last.status, ViewState::Forbidden { .. }));
        assert_eq!(unread(last), Some(ErrorCode::ServerForbidden));

        fake.state().forbidden.clear();
        let answered = |attention: &Attention| attention.status == ViewState::Ready;
        attended.until("the cluster answers", answered).await;
        attended.drain_for(Duration::from_secs(1)).await;
        let last = attended.said.last().unwrap();
        assert!(whole(last), "{last:?}");
        assert_eq!(managers(read(last).1), ["helm"]);
    }
}

#[tokio::test(start_paused = true)]
async fn what_failed_in_reads_that_began_before_the_cluster_answered_is_asked_for_again_as_they_end()
 {
    let fake = cluster();
    let [_, stateful_sets, daemon_sets] = lists_of_writes();
    {
        let mut state = fake.state();
        state.forbidden.insert(stateful_sets);
        state.unauthorized.insert(daemon_sets);
        state.unauthorized_takes = Duration::from_secs(20);
    }
    let mut attended = Attended::open(&fake).await;
    let answered = |attention: &Attention| attention.status == ViewState::Ready;
    attended.until("the cluster answers", answered).await;
    {
        let mut state = fake.state();
        state.forbidden.clear();
        state.unauthorized.clear();
    }
    attended.drain_for(Duration::from_secs(21)).await;
    let last = attended.said.last().unwrap();
    assert!(whole(last), "{last:?}");
    for (resource, reads) in [("deployments", 1), ("statefulsets", 2), ("daemonsets", 2)] {
        assert_eq!(metadata_reads(&fake, resource), reads, "{resource}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_home_says_that_writes_are_missing_where_the_credential_goes_between_two_lists() {
    let fake = cluster();
    let write = managed("helm", "Apply", None, &minutes(10), true);
    written(&fake, "apps", "deployments", "web", vec![write]);
    fake.state().plugin_timed_out = true;
    let mut attended = Attended::open(&fake).await;
    attended
        .until("no writes", |attention| unread(attention).is_some())
        .await;
    {
        let mut state = fake.state();
        state.plugin_timed_out = false;
        state.body_takes = Duration::from_secs(10);
    }
    let asked_again = async {
        while metadata_reads(&fake, "deployments") == 0 {
            attended.drain_for(Duration::from_secs(1)).await;
        }
    };
    timeout(Duration::from_secs(120), asked_again)
        .await
        .expect("the lists are asked for again");
    fake.state().credential_not_kept = true;
    attended.clients.connections().retire();
    attended.said.clear();
    attended.drain_for(Duration::from_secs(300)).await;
    let last = attended.said.last().unwrap();
    assert_eq!(managers(read(last).1), ["helm"]);
    assert_eq!(metadata_reads(&fake, "statefulsets"), 0);
    let read = |said: &&Attention| matches!(said.changes, Changes::Read { .. });
    for said in attended.said.iter().filter(read) {
        assert_eq!(unread(said), Some(ErrorCode::CredentialsPluginTimeout));
    }
}

#[tokio::test(start_paused = true)]
async fn a_namespace_named_twice_says_each_write_once() {
    let fake = cluster();
    let write = managed("helm", "Apply", None, &minutes(10), true);
    written(&fake, "apps", "deployments", "web", vec![write]);
    let twice = [NAMESPACE, NAMESPACE];
    let mut attended = Attended::open_in(&fake, Budgets::default(), &twice).await;
    let attention = changes_of_open(&mut attended).await;
    assert_eq!(managers(read(&attention).1), ["helm"]);
}

#[tokio::test(start_paused = true)]
async fn the_writes_are_read_at_most_once_a_minute_for_a_scope_however_often_it_opens() {
    let fake = cluster();
    written(
        &fake,
        "apps",
        "deployments",
        "checkout-api",
        vec![managed("ci-deploy", "Apply", None, &minutes(10), true)],
    );
    let kept = Arc::new(Kept::default());
    let open = |namespaces: &'static [&'static str]| {
        Attended::open_with(&fake, Budgets::default(), namespaces, Arc::clone(&kept))
    };
    let writes = |attention: &Attention| matches!(attention.changes, Changes::Read { .. });

    let mut first = open(&[NAMESPACE]).await;
    let mut beside = open(&[NAMESPACE]).await;
    first.until("the writes", writes).await;
    beside.until("the writes", writes).await;
    assert_eq!(
        metadata_reads(&fake, "deployments"),
        1,
        "two items, one read"
    );
    drop((first, beside));

    tokio::time::sleep(Duration::from_secs(40)).await;
    let mut again = open(&[NAMESPACE]).await;
    let attention = again.until("the writes", writes).await;
    assert_eq!(managers(read(&attention).1), ["ci-deploy"]);
    assert_eq!(metadata_reads(&fake, "deployments"), 1, "40 s later");
    again.drain_for(Duration::from_secs(21)).await;
    assert_eq!(
        metadata_reads(&fake, "deployments"),
        2,
        "still open 61 s later"
    );
    drop(again);

    tokio::time::sleep(Duration::from_secs(61)).await;
    let mut later = open(&[NAMESPACE]).await;
    later.until("the writes", writes).await;
    assert_eq!(
        metadata_reads(&fake, "deployments"),
        3,
        "61 s after that read"
    );
    drop(later);

    let mut elsewhere = open(&["other"]).await;
    elsewhere.until("the writes", writes).await;
    assert_eq!(
        metadata_reads(&fake, "deployments"),
        3,
        "another scope reads its own namespace"
    );
    assert_eq!(
        fake.state()
            .requests
            .iter()
            .filter(|(_, uri)| uri == "/apis/apps/v1/namespaces/other/deployments?limit=500")
            .count(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn a_read_of_writes_that_a_hide_cut_short_goes_on_at_the_next_show() {
    let fake = cluster();
    written(
        &fake,
        "apps",
        "deployments",
        "checkout-api",
        vec![managed("ci-deploy", "Apply", None, &minutes(10), true)],
    );
    fake.state().body_takes = Duration::from_secs(10);
    let kept = Arc::new(Kept::default());
    let open = || {
        Attended::open_with(
            &fake,
            Budgets::default(),
            &[NAMESPACE, "other"],
            Arc::clone(&kept),
        )
    };
    let first = open().await;
    tokio::time::sleep(Duration::from_secs(25)).await;
    drop(first);
    tokio::time::sleep(Duration::from_secs(5)).await;

    let mut second = open().await;
    second
        .until("the writes", |attention| {
            matches!(attention.changes, Changes::Read { .. })
        })
        .await;
    for namespace in [NAMESPACE, "other"] {
        assert_eq!(
            metadata_reads_in(&fake, namespace, "deployments"),
            1,
            "{namespace}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn the_writes_of_a_scope_shown_again_within_the_minute_are_not_read_again_whatever_was_shown_between()
 {
    let fake = cluster();
    written(
        &fake,
        "apps",
        "deployments",
        "checkout-api",
        vec![managed("ci-deploy", "Apply", None, &minutes(10), true)],
    );
    let kept = Arc::new(Kept::default());
    for namespace in [NAMESPACE, "other", NAMESPACE, "other", NAMESPACE] {
        let mut attended =
            Attended::open_with(&fake, Budgets::default(), &[namespace], Arc::clone(&kept)).await;
        attended
            .until("the writes", |attention| {
                matches!(attention.changes, Changes::Read { .. })
            })
            .await;
        drop(attended);
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    for namespace in [NAMESPACE, "other"] {
        assert_eq!(
            metadata_reads_in(&fake, namespace, "deployments"),
            1,
            "{namespace}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_context_that_waits_for_its_clients_holds_back_no_other_contexts_writes() {
    let fake = cluster();
    written(
        &fake,
        "apps",
        "deployments",
        "checkout-api",
        vec![managed("ci-deploy", "Apply", None, &minutes(10), true)],
    );
    let (_, clients) = fake.hub(Budgets::default());
    let connect: Connect = Arc::new(move |context| {
        let clients = Arc::clone(&clients);
        Box::pin(async move {
            if context.as_str() == "signing-in" {
                std::future::pending::<()>().await;
            }
            Ok::<_, ConnectError>(clients)
        })
    });
    let hub = Hub::new(connect);
    let kept = Kept::default();
    let path = format!("/apis/apps/v1/namespaces/{NAMESPACE}/deployments");
    let list = |context| kept.hours.list(&hub, context, &DEPLOYMENTS, &path, false);
    let mut waiting = std::pin::pin!(list("signing-in"));
    assert!(timeout(Duration::from_secs(1), &mut waiting).await.is_err());
    let read = timeout(Duration::from_secs(5), list(CONTEXT))
        .await
        .expect("another context's read does not wait");
    assert!(read.is_ok());
}

async fn minutes_pass(fake: &Fake, attended: &mut Attended, minutes: u32) {
    for _ in 0..minutes {
        attended.drain_for(Duration::from_secs(60)).await;
        fake.bookmark();
    }
}

fn writes_of(attention: &Attention) -> Vec<&str> {
    match &attention.changes {
        Changes::Read { writes, .. } => managers(writes),
        _ => Vec::new(),
    }
}

#[tokio::test(start_paused = true)]
async fn a_home_that_stays_shown_says_a_write_made_since_it_opened_within_a_minute() {
    let fake = cluster();
    let mut attended = Attended::open(&fake).await;
    let attention = changes_of_open(&mut attended).await;
    assert_eq!(read(&attention).0, 0);

    for (count, manager) in [(1, "helm"), (2, "argocd")] {
        attended.drain_for(Duration::from_secs(20)).await;
        let write = managed(manager, "Apply", None, &minutes(0), true);
        written(&fake, "apps", "statefulsets", manager, vec![write]);
        attended.drain_for(Duration::from_secs(42)).await;
        assert_eq!(read(attended.said.last().unwrap()).0, count);
        for resource in ["deployments", "statefulsets", "daemonsets"] {
            let reads = metadata_reads(&fake, resource);
            assert_eq!(reads, 1 + count as usize, "{resource}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_hidden_home_reads_no_writes_until_it_shows() {
    let fake = cluster();
    let old = managed("ci", "Apply", None, &minutes(55), true);
    written(&fake, "apps", "deployments", "web", vec![old]);
    let mut attended = Attended::open(&fake).await;
    let attention = changes_of_open(&mut attended).await;
    assert_eq!(writes_of(&attention), ["ci"]);
    let new = managed("helm", "Apply", None, &minutes(0), true);
    written(&fake, "apps", "statefulsets", "db", vec![new]);

    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(metadata_reads(&fake, "deployments"), 1);

    let hidden = attended.said.len();
    attended.drain_for(Duration::from_secs(1)).await;
    assert_eq!(writes_of(attended.said.last().unwrap()), ["helm"]);
    assert!(attended.said[hidden..].iter().all(whole), "no blink");
    assert_eq!(metadata_reads(&fake, "deployments"), 2);
}

#[tokio::test(start_paused = true)]
async fn writes_read_before_stand_beside_why_a_later_read_failed_until_one_is_answered() {
    let fake = cluster();
    let write = managed("helm", "Apply", None, &minutes(10), true);
    written(&fake, "apps", "deployments", "web", vec![write]);
    let mut attended = Attended::open(&fake).await;
    changes_of_open(&mut attended).await;

    let [deployments, ..] = lists_of_writes();
    fake.state().no_endpoints.insert(deployments);
    let refused = |attention: &Attention| unread(attention).is_some();
    let attention = attended.until("the refusal", refused).await;
    assert_eq!(managers(read(&attention).1), ["helm"]);

    fake.state().no_endpoints.clear();
    let attention = attended.until("the answer", whole).await;
    assert_eq!(managers(read(&attention).1), ["helm"]);
}

#[tokio::test(start_paused = true)]
async fn lists_that_held_no_write_and_all_fail_later_are_said_not_to_be_read() {
    let fake = cluster();
    let mut attended = Attended::open(&fake).await;
    let attention = changes_of_open(&mut attended).await;
    assert_eq!(read(&attention).0, 0);

    fake.state().no_endpoints.extend(lists_of_writes());
    let refused = |attention: &Attention| unread(attention).is_some();
    let attention = attended.until("the refusal", refused).await;
    assert!(
        matches!(attention.changes, Changes::Refused { .. }),
        "{:?}",
        attention.changes
    );
}

#[tokio::test(start_paused = true)]
async fn a_scope_of_many_lists_is_read_again_only_after_a_quarter_of_a_second_for_each() {
    let fake = cluster();
    let names: Vec<String> = (0..100).map(|at| format!("n{at}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut attended = Attended::open_in(&fake, Budgets::default(), &names).await;
    changes_of_open(&mut attended).await;
    let reads = || metadata_reads_in(&fake, "n0", "deployments");
    attended.drain_for(Duration::from_secs(70)).await;
    assert_eq!(reads(), 1);
    attended.drain_for(Duration::from_secs(10)).await;
    assert_eq!(reads(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_home_open_through_the_machines_sleep_leaves_out_the_old_writes_and_reads_the_new_as_it_wakes()
 {
    let slept = Arc::new(AtomicI64::new(0));
    let fake = cluster();
    let write = managed("helm", "Apply", None, &minutes(10), true);
    written(&fake, "apps", "deployments", "web", vec![write]);
    let mut attended =
        Attended::open_with(&fake, Budgets::default(), &[NAMESPACE], kept(&slept)).await;
    let attention = changes_of_open(&mut attended).await;
    assert_eq!(managers(read(&attention).1), ["helm"]);

    slept.store(8 * 60 * 60, Ordering::Relaxed);
    let write = managed("argocd", "Apply", None, &ago(-8 * 60 * 60), true);
    written(&fake, "apps", "statefulsets", "db", vec![write]);
    fake.state().body_takes = Duration::from_secs(5);
    attended.drain_for(Duration::from_secs(2)).await;
    let last = attended.said.last().unwrap();
    assert_eq!(last.changes, Changes::Reading, "it is not known yet");
    attended.drain_for(Duration::from_secs(15)).await;
    assert_eq!(writes_of(attended.said.last().unwrap()), ["argocd"]);
}

#[tokio::test(start_paused = true)]
async fn a_home_stops_saying_that_nothing_was_written_while_a_read_waits_for_long() {
    let fake = cluster();
    let mut attended = Attended::open(&fake).await;
    let attention = changes_of_open(&mut attended).await;
    assert_eq!(read(&attention).0, 0);

    fake.state().body_takes = Duration::from_secs(30);
    let opened = attended.said.len();
    minutes_pass(&fake, &mut attended, 6).await;
    assert!(attended.said[opened..].iter().all(whole), "slow answers");

    fake.state().body_takes = Duration::from_secs(24 * 60 * 60);
    minutes_pass(&fake, &mut attended, 10).await;
    assert_eq!(attended.said.last().unwrap().changes, Changes::Reading);
}

#[tokio::test(start_paused = true)]
async fn a_home_whose_replica_sets_moved_while_it_was_hidden_shows_again_with_no_blink() {
    let fake = cluster();
    let mut attended = Attended::open(&fake).await;
    changes_of_open(&mut attended).await;

    tokio::time::sleep(Duration::from_secs(420)).await;
    replica_set(&fake, "web-1", Some("web"), 2);
    tokio::time::sleep(Duration::from_secs(180)).await;
    fake.state().body_takes = Duration::from_millis(200);
    let hidden = attended.said.len();
    attended.drain_for(Duration::from_secs(5)).await;
    assert!(attended.said.len() > hidden);
    assert!(attended.said[hidden..].iter().all(whole), "no blink");
}

#[tokio::test(start_paused = true)]
async fn a_home_that_waits_for_the_lists_it_may_read_does_not_say_that_all_were_refused() {
    let fake = cluster();
    let [_, stateful_sets, _] = lists_of_writes();
    fake.state().forbidden.insert(stateful_sets);
    let mut attended = Attended::open(&fake).await;
    changes_of_open(&mut attended).await;

    tokio::time::sleep(Duration::from_secs(600)).await;
    fake.state().body_takes = Duration::from_secs(5);
    attended.drain_for(Duration::from_secs(2)).await;
    assert_eq!(attended.said.last().unwrap().changes, Changes::Reading);
}

#[tokio::test(start_paused = true)]
async fn a_write_leaves_an_hour_after_it_was_made_while_a_read_waits() {
    let fake = cluster();
    let write = managed("helm", "Apply", None, &minutes(10), true);
    written(&fake, "apps", "deployments", "web", vec![write]);
    let mut attended = Attended::open(&fake).await;
    changes_of_open(&mut attended).await;

    fake.state().body_takes = Duration::from_secs(24 * 60 * 60);
    minutes_pass(&fake, &mut attended, 49).await;
    assert_eq!(writes_of(attended.said.last().unwrap()), ["helm"]);
    minutes_pass(&fake, &mut attended, 3).await;
    assert_eq!(attended.said.last().unwrap().changes, Changes::Reading);
}

#[tokio::test(start_paused = true)]
async fn a_write_leaves_the_batch_an_hour_after_it_was_made_while_the_home_stays_shown() {
    let fake = cluster();
    written(
        &fake,
        "apps",
        "deployments",
        "checkout-api",
        vec![
            managed("ci-deploy", "Apply", None, &minutes(58), true),
            managed("helm", "Update", None, &minutes(50), true),
        ],
    );
    let mut attended = Attended::open(&fake).await;
    let attention = changes_of_open(&mut attended).await;
    assert_eq!(managers(read(&attention).1), ["helm", "ci-deploy"]);

    let attention = attended
        .until(
            "the first write gone",
            |attention| matches!(&attention.changes, Changes::Read { total, .. } if *total == 1),
        )
        .await;
    assert_eq!(managers(read(&attention).1), ["helm"]);

    attended.drain_for(Duration::from_secs(60 * 9)).await;
    let last = attended.said.last().unwrap();
    assert_eq!(read(last).0, 0);
    assert!(read(last).1.is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_open_attention_that_panics_after_folding_ends_with_a_batch_that_says_so_and_names_no_cause()
 {
    let fake = cluster();
    crashing(&fake);
    let (hub, _clients) = fake.hub(Budgets::default());
    let reading = Reading::open(
        &hub,
        CONTEXT.to_owned(),
        vec![NAMESPACE.to_owned()],
        Some(Arc::default()),
    )
    .await
    .unwrap();
    let (sender, mut batches) = mpsc::unbounded_channel();
    let panicked = AtomicBool::new(false);
    let opened = Opened::spawn(reading, move |batch: AttentionBatch| {
        if !batch.attention.causes.is_empty() && !panicked.swap(true, Ordering::SeqCst) {
            panic!("a bug in the item");
        }
        sender.send(batch).is_ok()
    });
    let last = timeout(Duration::from_secs(600), async {
        loop {
            let batch = batches.recv().await.expect("the attention runs");
            opened.ack(batch.seq);
            if matches!(batch.attention.status, ViewState::Error { .. }) {
                return batch;
            }
        }
    })
    .await
    .expect("the attention ended");
    let ViewState::Error { error } = &last.attention.status else {
        unreachable!();
    };
    assert_eq!(error.code, ErrorCode::InternalPanic);
    assert_eq!(last.attention.total, 0);
    assert!(last.attention.causes.is_empty());
    assert_eq!(last.attention.changes, Changes::Reading);
    assert!(
        batches.try_recv().is_err(),
        "nothing follows the end, and nothing starts it again"
    );
}

#[tokio::test(start_paused = true)]
async fn a_query_reads_no_writes() {
    let fake = cluster();
    written(
        &fake,
        "apps",
        "deployments",
        "checkout-api",
        vec![managed("ci-deploy", "Apply", None, &minutes(10), true)],
    );
    let (hub, _clients) = fake.hub(Budgets::default());
    let answer = read_once(&hub, CONTEXT.to_owned(), vec![NAMESPACE.to_owned()])
        .await
        .unwrap();
    assert_eq!(answer.changes, Changes::Reading);
    assert_eq!(metadata_reads(&fake, "deployments"), 0);
}
