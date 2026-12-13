use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout};
use twigo_cache::fake::Fake;
use twigo_cache::hub::{Hub, LINGER};
use twigo_ipc::{Cause, ErrorCode, FindingLogs, ObjectRef, Span, Tone};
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
    let owners: Vec<Value> = owner
        .map(|(kind, owner)| {
            json!({
                "apiVersion": "apps/v1",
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
            "status": { "printed": status },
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
        &[
            ("Name", "string"),
            ("Ready", "string"),
            ("Status", "string"),
            ("Restarts", "string"),
        ],
        |object| {
            vec![
                object["metadata"]["name"].clone(),
                json!("0/1"),
                object["status"]["printed"].clone(),
                object["status"]["restarts"]
                    .as_str()
                    .map_or(json!("0"), |restarts| json!(restarts)),
            ]
        },
    );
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
    _clients: Arc<Clients>,
    opened: Opened,
    batches: mpsc::UnboundedReceiver<AttentionBatch>,
    numbers: Vec<u32>,
    said: Vec<Attention>,
}

impl Attended {
    async fn open(fake: &Fake) -> Self {
        Self::open_in(fake, Budgets::default(), &[NAMESPACE]).await
    }

    async fn open_in(fake: &Fake, budgets: Budgets, namespaces: &[&str]) -> Self {
        let (hub, clients) = fake.hub(budgets);
        let namespaces = namespaces.iter().map(|name| (*name).to_owned()).collect();
        let reading = Reading::open(&hub, CONTEXT.to_owned(), namespaces, true)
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
        "2 pods print CrashLoopBackOff; 3 pods still run revision 3. Failing since [2026-12-01T10:03:00Z]."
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
        "3 pods print Error. Failing since [2026-12-01T10:02:00Z]."
    );
    assert_eq!(
        said(&attention.causes[2].finding.detail),
        "1 pod prints ImagePullBackOff. Failing since [2026-12-01T10:01:00Z]."
    );
}

#[tokio::test(start_paused = true)]
async fn a_pod_with_no_workload_the_core_knows_is_its_own_cause_and_names_no_pods() {
    let fake = cluster();
    pod(
        &fake,
        "debug",
        None,
        "CrashLoopBackOff",
        "2026-12-01T10:00:00Z",
    );
    pod(
        &fake,
        "cache-0",
        Some(("Redis", "cache")),
        "ErrImagePull",
        "2026-12-01T10:00:00Z",
    );
    pod(&fake, "oneshot", None, "Error", "2026-12-01T10:00:00Z");
    let mut attended = Attended::open(&fake).await;
    let attention = attended
        .until("three causes", |attention| attention.causes.len() == 3)
        .await;
    assert_eq!(
        titles(&attention),
        [
            "cache-0 can't pull its image",
            "debug can't start",
            "oneshot fails"
        ]
    );
    assert_eq!(
        attention.causes[1].workload,
        reference("", "v1", "Pod", "debug")
    );
    assert!(attention.causes.iter().all(|cause| cause.pods.is_empty()));
    assert_eq!(attention.causes[1].failing, 1);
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
        "5 pods fail, most print CrashLoopBackOff. Failing since [2026-12-01T10:01:00Z]."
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
            detail(attention)
                .is_some_and(|said| said.contains("no pod of an earlier revision runs"))
        })
        .await;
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
    assert_eq!(titles(&attention), ["checkout-api is short of ready"]);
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
    assert_eq!(answer, sent);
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
