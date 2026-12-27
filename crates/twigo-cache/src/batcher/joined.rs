//! The lists of kinds that own pods, which read their pods: what they say of their rows' health,
//! and when they read no pods.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use http::StatusCode;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep};
use twigo_ipc::{ColumnKind, ErrorCode, Grouping, Gvr, ListQuery, PodsJoin, ValueCount, ViewState};
use twigo_kinds::{DEPLOYMENTS, REPLICA_SETS};
use twigo_kube::client::{Budgets, Clients};

use super::*;
use crate::fake::{Fake, switching};
use crate::hub::{Connect, ConnectError, Hub, Query, RowFormat, Through};
use crate::request::Selectors;
use crate::view::Shape;

const NAMESPACE: &str = "payments";

fn printed(object: &Value, key: &str) -> Value {
    object["status"][key].clone()
}

fn cluster() -> Fake {
    let fake = Fake::default();
    fake.print(
        "apps",
        "deployments",
        &[("Name", "string"), ("Ready", "string")],
        |object| vec![object["metadata"]["name"].clone(), printed(object, "ready")],
    );
    fake.print(
        "apps",
        "statefulsets",
        &[("Name", "string"), ("Ready", "string")],
        |object| vec![object["metadata"]["name"].clone(), printed(object, "ready")],
    );
    fake.print(
        "apps",
        "daemonsets",
        &[("Name", "string"), ("Ready", "integer")],
        |object| vec![object["metadata"]["name"].clone(), printed(object, "ready")],
    );
    fake.print(
        "batch",
        "jobs",
        &[
            ("Name", "string"),
            ("Status", "string"),
            ("Completions", "string"),
        ],
        |object| {
            vec![
                object["metadata"]["name"].clone(),
                printed(object, "job"),
                json!("1/1"),
            ]
        },
    );
    fake.print(
        "apps",
        "replicasets",
        &[("Name", "string"), ("Ready", "integer")],
        |object| vec![object["metadata"]["name"].clone(), printed(object, "ready")],
    );
    fake.print_pods();
    fake
}

fn workload(fake: &Fake, group: &str, resource: &str, name: &str, ready: Value) {
    workload_in(fake, NAMESPACE, group, resource, name, ready);
}

fn workload_in(
    fake: &Fake,
    namespace: &str,
    group: &str,
    resource: &str,
    name: &str,
    ready: Value,
) {
    fake.put(
        group,
        resource,
        Some(namespace),
        json!({
            "kind": "PartialObjectMetadata",
            "apiVersion": "meta.k8s.io/v1",
            "metadata": { "name": name, "namespace": namespace, "uid": format!("uid-{name}") },
            "status": { "ready": ready },
        }),
    );
}

fn replica_set(fake: &Fake, name: &str, of: &str) {
    fake.put(
        "apps",
        "replicasets",
        Some(NAMESPACE),
        json!({
            "kind": "PartialObjectMetadata",
            "apiVersion": "meta.k8s.io/v1",
            "metadata": {
                "name": name,
                "namespace": NAMESPACE,
                "uid": format!("uid-{name}"),
                "ownerReferences": [{
                    "apiVersion": "apps/v1",
                    "kind": "Deployment",
                    "name": of,
                    "uid": format!("uid-{of}"),
                    "controller": true,
                }],
            },
        }),
    );
}

fn pod(fake: &Fake, name: &str, of: (&str, &str), status: &str) {
    pod_in(fake, NAMESPACE, name, of, status);
}

fn pod_in(fake: &Fake, namespace: &str, name: &str, of: (&str, &str), status: &str) {
    fake.put(
        "",
        "pods",
        Some(namespace),
        json!({
            "kind": "PartialObjectMetadata",
            "apiVersion": "meta.k8s.io/v1",
            "metadata": {
                "name": name,
                "namespace": namespace,
                "uid": format!("uid-{name}"),
                "ownerReferences": [{
                    "apiVersion": "apps/v1",
                    "kind": of.0,
                    "name": of.1,
                    "uid": format!("uid-{}", of.1),
                    "controller": true,
                }],
            },
            "status": { "printed": status },
        }),
    );
}

fn checkout(fake: &Fake) {
    workload(fake, "apps", "deployments", "checkout-api", json!("3/5"));
    workload(fake, "apps", "deployments", "search", json!("2/2"));
    replica_set(fake, "checkout-api-3", "checkout-api");
    replica_set(fake, "checkout-api-4", "checkout-api");
    replica_set(fake, "search-1", "search");
    for at in 0..3 {
        pod(
            fake,
            &format!("checkout-api-3-{at}"),
            ("ReplicaSet", "checkout-api-3"),
            "Running",
        );
    }
    for at in 0..2 {
        pod(
            fake,
            &format!("checkout-api-4-{at}"),
            ("ReplicaSet", "checkout-api-4"),
            "CrashLoopBackOff",
        );
    }
    for at in 0..2 {
        pod(
            fake,
            &format!("search-1-{at}"),
            ("ReplicaSet", "search-1"),
            "Running",
        );
    }
}

fn query(group: &str, resource: &str, namespaces: &[&str]) -> ListQuery {
    ListQuery {
        space: "kind-test".to_owned(),
        gvr: Gvr {
            group: group.to_owned(),
            version: "v1".to_owned(),
            resource: resource.to_owned(),
        },
        namespaced: true,
        namespaces: namespaces.iter().map(|name| (*name).to_owned()).collect(),
        label_selector: None,
        field_selector: None,
        owners: None,
        text: None,
        name_only: false,
        columns: None,
        sort: None,
        count_by: Some("Health".to_owned()),
        group_by: None,
        values: None,
        annotated: false,
    }
}

struct Joined {
    fake: Fake,
    hub: Hub,
    _clients: Arc<Clients>,
    batcher: Batcher,
    batches: mpsc::UnboundedReceiver<ListBatch>,
    columns: Vec<twigo_ipc::Column>,
    counts: Vec<ValueCount>,
    joined: Option<PodsJoin>,
    status: Option<ViewState>,
    total: u32,
    groups: Vec<String>,
}

fn rows_of(query: &ListQuery) -> Query {
    Query {
        context: "kind-test".to_owned(),
        resource: twigo_kinds::by_plural(&query.gvr.group, &query.gvr.resource)
            .unwrap()
            .resource(),
        format: RowFormat::Table,
        namespaces: query.namespaces.clone(),
        selectors: Selectors::default(),
    }
}

impl Joined {
    async fn open(fake: Fake, budgets: Budgets, query: ListQuery) -> Self {
        Self::with_window(fake, budgets, query, 100).await
    }

    async fn with_window(fake: Fake, budgets: Budgets, query: ListQuery, rows: u32) -> Self {
        let (hub, clients) = fake.hub(budgets);
        let read = hub.rows(rows_of(&query)).await.unwrap();
        let list = Self::unwindowed(fake, hub, clients, read, &query);
        list.batcher.set_window(0, rows, false);
        list
    }

    fn spawn(
        fake: Fake,
        hub: Hub,
        clients: Arc<Clients>,
        rows: Subscription<Row>,
        query: &ListQuery,
    ) -> Self {
        let list = Self::unwindowed(fake, hub, clients, rows, query);
        list.batcher.set_window(0, 100, false);
        list
    }

    fn unwindowed(
        fake: Fake,
        hub: Hub,
        clients: Arc<Clients>,
        rows: Subscription<Row>,
        query: &ListQuery,
    ) -> Self {
        let through = Through::of(&query.gvr.group, &query.gvr.resource).unwrap_or(Through::Owners);
        let (sender, batches) = mpsc::unbounded_channel();
        let batcher = Batcher::spawn(
            "list",
            rows,
            Spec::new("kind-test", query).unwrap(),
            Lent {
                join: Some(hub.join(&rows_of(query), through)),
                ..Lent::default()
            },
            move |batch| sender.send(batch).is_ok(),
        );
        Self {
            fake,
            hub,
            _clients: clients,
            batcher,
            batches,
            columns: Vec::new(),
            counts: Vec::new(),
            joined: None,
            status: None,
            total: 0,
            groups: Vec::new(),
        }
    }

    async fn until(&mut self, wanted: impl Fn(&Self) -> bool) {
        let waited = async {
            while !wanted(self) {
                let batch = self.batches.recv().await.expect("the list runs");
                self.batcher.ack(batch.seq);
                self.columns = batch.columns.unwrap_or(std::mem::take(&mut self.columns));
                self.counts = batch.counts.unwrap_or(std::mem::take(&mut self.counts));
                self.joined = batch.joined.or(self.joined.take());
                self.status = Some(batch.status);
                self.total = batch.total;
                if !batch.groups.is_empty() {
                    self.groups = batch.groups.into_iter().map(|group| group.id).collect();
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(600), waited)
            .await
            .expect("the list said it within ten minutes");
    }

    fn counted(&self) -> Vec<(&str, u32)> {
        self.counts
            .iter()
            .map(|count| (count.value.as_str(), count.count))
            .collect()
    }

    fn has_health_column(&self) -> bool {
        self.columns
            .iter()
            .any(|column| column.kind == ColumnKind::Health)
    }
}

fn counts_are(wanted: &'static [(&'static str, u32)]) -> impl Fn(&Joined) -> bool {
    move |list| list.status == Some(ViewState::Ready) && list.counted() == wanted
}

#[tokio::test(start_paused = true)]
async fn a_deployments_list_counts_the_deployment_whose_pods_crash_as_failing_until_they_run() {
    let fake = cluster();
    checkout(&fake);
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("apps", "deployments", &[NAMESPACE]),
    )
    .await;
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
    assert_eq!(list.joined, Some(PodsJoin::Read));
    assert!(list.has_health_column());

    for at in 0..2 {
        pod(
            &list.fake,
            &format!("checkout-api-4-{at}"),
            ("ReplicaSet", "checkout-api-4"),
            "Running",
        );
    }
    list.until(counts_are(&[("healthy", 1), ("pending", 1)]))
        .await;

    pod(
        &list.fake,
        "checkout-api-4-0",
        ("ReplicaSet", "checkout-api-4"),
        "ImagePullBackOff",
    );
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
    list.fake
        .delete("pods", Some(NAMESPACE), "checkout-api-4-0");
    list.until(counts_are(&[("healthy", 1), ("pending", 1)]))
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_list_that_shows_no_rows_counts_their_health_as_their_pods_change() {
    let fake = cluster();
    checkout(&fake);
    let mut list = Joined::with_window(
        fake,
        Budgets::default(),
        query("apps", "deployments", &[NAMESPACE]),
        0,
    )
    .await;
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
    for at in 0..2 {
        pod(
            &list.fake,
            &format!("checkout-api-4-{at}"),
            ("ReplicaSet", "checkout-api-4"),
            "Running",
        );
    }
    list.until(counts_are(&[("healthy", 1), ("pending", 1)]))
        .await;
    pod(
        &list.fake,
        "checkout-api-4-0",
        ("ReplicaSet", "checkout-api-4"),
        "ImagePullBackOff",
    );
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_pod_that_waits_makes_its_deployment_pending_though_its_ready_is_whole() {
    let fake = cluster();
    checkout(&fake);
    workload(&fake, "apps", "deployments", "checkout-api", json!("5/5"));
    for at in 0..2 {
        pod(
            &fake,
            &format!("checkout-api-4-{at}"),
            ("ReplicaSet", "checkout-api-4"),
            "ContainerCreating",
        );
    }
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("apps", "deployments", &[NAMESPACE]),
    )
    .await;
    list.until(counts_are(&[("healthy", 1), ("pending", 1)]))
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_stateful_set_s_pod_that_fails_fails_it_with_no_replica_set_between() {
    let fake = cluster();
    workload(&fake, "apps", "statefulsets", "db", json!("1/2"));
    workload(&fake, "apps", "statefulsets", "queue", json!("1/1"));
    pod(&fake, "db-0", ("StatefulSet", "db"), "Running");
    pod(
        &fake,
        "db-1",
        ("StatefulSet", "db"),
        "CreateContainerConfigError",
    );
    pod(&fake, "queue-0", ("StatefulSet", "queue"), "Running");
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("apps", "statefulsets", &[NAMESPACE]),
    )
    .await;
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
    assert_eq!(list.hub.subscribers("replicasets"), 0, "it reads none");
}

#[tokio::test(start_paused = true)]
async fn a_job_that_ran_to_completion_is_finished_whatever_the_pods_of_its_tries_say() {
    let fake = cluster();
    for (name, status) in [
        ("migrate", "Complete"),
        ("seed", "Running"),
        ("load", "Failed"),
    ] {
        fake.put(
            "batch",
            "jobs",
            Some(NAMESPACE),
            json!({
                "kind": "PartialObjectMetadata",
                "apiVersion": "meta.k8s.io/v1",
                "metadata": { "name": name, "namespace": NAMESPACE, "uid": format!("uid-{name}") },
                "status": { "job": status },
            }),
        );
        pod(&fake, &format!("{name}-1"), ("Job", name), "Error");
        pod(&fake, &format!("{name}-2"), ("Job", name), "Error");
    }
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("batch", "jobs", &[NAMESPACE]),
    )
    .await;
    list.until(counts_are(&[("failing", 2), ("finished", 1)]))
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_job_that_failed_is_failing_though_its_pods_are_gone() {
    let fake = cluster();
    for (name, status) in [("load", "Failed"), ("seed", "Running")] {
        fake.put(
            "batch",
            "jobs",
            Some(NAMESPACE),
            json!({
                "kind": "PartialObjectMetadata",
                "apiVersion": "meta.k8s.io/v1",
                "metadata": { "name": name, "namespace": NAMESPACE, "uid": format!("uid-{name}") },
                "status": { "job": status },
            }),
        );
    }
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("batch", "jobs", &[NAMESPACE]),
    )
    .await;
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_replica_set_with_no_deployment_fails_with_its_own_pods() {
    let fake = cluster();
    for name in ["orphan", "fine"] {
        fake.put(
            "apps",
            "replicasets",
            Some(NAMESPACE),
            json!({
                "kind": "PartialObjectMetadata",
                "apiVersion": "meta.k8s.io/v1",
                "metadata": { "name": name, "namespace": NAMESPACE, "uid": format!("uid-{name}") },
                "status": { "ready": 1 },
            }),
        );
    }
    pod(
        &fake,
        "orphan-1",
        ("ReplicaSet", "orphan"),
        "CrashLoopBackOff",
    );
    pod(&fake, "fine-1", ("ReplicaSet", "fine"), "Running");
    pod(&fake, "bare", ("Node", "n1"), "CrashLoopBackOff");
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("apps", "replicasets", &[NAMESPACE]),
    )
    .await;
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_list_shares_the_upstreams_of_its_pods_with_the_list_of_pods() {
    let fake = cluster();
    checkout(&fake);
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("apps", "deployments", &[NAMESPACE]),
    )
    .await;
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
    let again = list
        .hub
        .rows(Query {
            context: "kind-test".to_owned(),
            resource: twigo_kinds::PODS.resource(),
            format: RowFormat::Table,
            namespaces: vec![NAMESPACE.to_owned()],
            selectors: Selectors::default(),
        })
        .await
        .unwrap();
    assert_eq!(list.hub.upstreams("pods"), 1);
    assert_eq!(list.hub.subscribers("pods"), 2);
    drop(again);
}

#[tokio::test(start_paused = true)]
async fn a_pods_list_reads_replica_sets_only_while_it_is_grouped_by_workload() {
    let fake = cluster();
    checkout(&fake);
    let mut pods = query("", "pods", &[NAMESPACE]);
    pods.count_by = None;
    let mut list = Joined::open(fake, Budgets::default(), pods).await;
    list.until(|list| list.status == Some(ViewState::Ready) && list.total == 7)
        .await;
    assert_eq!(list.hub.subscribers("replicasets"), 0);

    let grouped = Shape::of(|view| {
        view.group_by = Some(Grouping {
            column: "Workload".to_owned(),
            closed: true,
            toggled: Vec::new(),
        });
    });
    list.batcher.set_view(1, grouped);
    list.until(|list| {
        list.groups
            == [
                "Deployment.apps/payments/checkout-api",
                "Deployment.apps/payments/search",
            ]
    })
    .await;
    assert_eq!(list.hub.subscribers("replicasets"), 1);

    list.batcher.set_view(2, Shape::of(|_| ()));
    list.until(|list| list.hub.subscribers("replicasets") == 0)
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_list_past_its_share_reads_no_pods_and_says_so() {
    let fake = cluster();
    checkout(&fake);
    let three = [NAMESPACE, "a", "b"];
    let mut list = Joined::open(
        fake,
        Budgets {
            watches: 8,
            ..Budgets::default()
        },
        query("apps", "deployments", &three),
    )
    .await;
    list.until(counts_are(&[("healthy", 1), ("pending", 1)]))
        .await;
    assert_eq!(list.joined, Some(PodsJoin::PastShare));
    assert!(
        list.has_health_column(),
        "its Ready still says which are short"
    );
    sleep(Duration::from_secs(5)).await;
    assert_eq!(list.hub.upstreams("pods"), 0);
    assert_eq!(list.hub.upstreams("replicasets"), 0);
    assert_eq!(list.fake.count("/pods"), 0, "no request for a pod");
}

#[tokio::test(start_paused = true)]
async fn a_list_of_all_namespaces_is_past_its_share_by_the_namespaces_its_pods_or_replica_sets_resolve_to()
 {
    let budgets = Budgets {
        watches: 12,
        ..Budgets::default()
    };
    let fake = cluster();
    checkout(&fake);
    for name in [NAMESPACE, "a", "b", "c"] {
        fake.add("namespaces", None, name);
        fake.allow(Some(name), "list", "pods");
    }
    let mut list = Joined::open(fake, budgets, query("apps", "deployments", &[])).await;
    list.until(|list| list.joined == Some(PodsJoin::PastShare))
        .await;
    list.until(counts_are(&[("healthy", 1), ("pending", 1)]))
        .await;
    sleep(Duration::from_secs(5)).await;
    assert_eq!(list.hub.upstreams("pods"), 0);
    assert_eq!(list.hub.upstreams("replicasets"), 0);

    let fake = cluster();
    checkout(&fake);
    fake.allow(None, "list", "pods");
    for name in [NAMESPACE, "a", "b", "c"] {
        fake.add("namespaces", None, name);
        fake.allow(Some(name), "list", "replicasets");
    }
    let mut list = Joined::open(fake, budgets, query("apps", "deployments", &[])).await;
    list.until(|list| list.joined == Some(PodsJoin::PastShare))
        .await;
    list.until(counts_are(&[("healthy", 1), ("pending", 1)]))
        .await;

    let fake = cluster();
    checkout(&fake);
    fake.allow(None, "list", "pods");
    let mut list = Joined::open(fake, budgets, query("apps", "deployments", &[])).await;
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
    assert_eq!(
        list.joined,
        Some(PodsJoin::Read),
        "one cluster-wide upstream of pods is within it"
    );
}

#[tokio::test(start_paused = true)]
async fn a_list_of_all_namespaces_weighs_its_share_only_once_the_cluster_takes_the_credentials() {
    let fake = cluster();
    checkout(&fake);
    for name in [NAMESPACE, "a", "b", "c"] {
        fake.add("namespaces", None, name);
        fake.allow(Some(name), "list", "pods");
    }
    fake.state()
        .reviews_fail
        .insert(None, StatusCode::UNAUTHORIZED);
    let budgets = Budgets {
        watches: 12,
        ..Budgets::default()
    };
    let mut list = Joined::open(fake, budgets, query("apps", "deployments", &[])).await;
    list.until(|list| matches!(list.joined, Some(PodsJoin::Refused { .. })))
        .await;

    list.fake.state().reviews_fail.clear();
    list.until(|list| list.joined == Some(PodsJoin::PastShare))
        .await;
    assert_eq!(list.hub.upstreams("pods"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_list_joins_the_pods_held_while_the_reviews_reject_the_credentials() {
    let fake = cluster();
    checkout(&fake);
    for resource in ["pods", "replicasets", "deployments"] {
        fake.allow(None, "list", resource);
    }
    let first = fake.clients_reaching(Budgets::default(), "one");
    let (hub, switch) = switching(&first, fake.clients_reaching(Budgets::default(), "one"));
    let listed = query("apps", "deployments", &[]);
    let of = |group, resource| hub.rows(rows_of(&query(group, resource, &[])));
    let rows = of("apps", "deployments").await.unwrap();
    let pods = of("", "pods").await.unwrap();
    let replica_sets = of("apps", "replicasets").await.unwrap();
    let ready = async || {
        for held in [&rows, &pods, &replica_sets] {
            while held.state() != ViewState::Ready {
                sleep(Duration::from_millis(10)).await;
            }
        }
    };
    ready().await;
    {
        let mut state = fake.state();
        state.reviews_fail.insert(None, StatusCode::UNAUTHORIZED);
        state.unauthorized.insert("/api/v1/namespaces".to_owned());
    }
    switch();
    sleep(Duration::from_secs(1)).await;
    ready().await;

    let again = of("apps", "deployments").await.unwrap();
    let mut list = Joined::spawn(fake, hub.clone(), Arc::clone(&first), again, &listed);
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
    assert_eq!(list.joined, Some(PodsJoin::Read));
}

#[tokio::test(start_paused = true)]
async fn a_list_that_shows_rows_says_its_pods_are_not_read_until_the_cluster_takes_the_credentials()
{
    let fake = cluster();
    checkout(&fake);
    let listed = query("apps", "deployments", &[]);
    let (hub, clients) = fake.hub(Budgets::default());
    let rows = hub.rows(rows_of(&listed)).await.unwrap();
    while rows.state() != ViewState::Ready {
        sleep(Duration::from_millis(10)).await;
    }
    {
        let mut state = fake.state();
        state.reviews_fail.insert(None, StatusCode::UNAUTHORIZED);
        state.unauthorized.insert("/api/v1/namespaces".to_owned());
    }

    let mut list = Joined::spawn(fake, hub, clients, rows, &listed);
    list.until(|list| matches!(list.joined, Some(PodsJoin::Refused { .. })))
        .await;
    let Some(PodsJoin::Refused { error }) = &list.joined else {
        panic!("the pods were refused: {:?}", list.joined);
    };
    assert_eq!(error.code, ErrorCode::ServerUnauthorized);
    list.until(counts_are(&[("healthy", 1), ("pending", 1)]))
        .await;

    {
        let mut state = list.fake.state();
        state.reviews_fail.clear();
        state.unauthorized.clear();
    }
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
    assert_eq!(list.joined, Some(PodsJoin::Read));
}

#[tokio::test(start_paused = true)]
async fn a_list_keeps_the_health_of_its_rows_while_the_cluster_rejects_the_credentials() {
    let fake = cluster();
    checkout(&fake);
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("apps", "deployments", &[NAMESPACE]),
    )
    .await;
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;

    list.fake.state().unauthorized.extend([
        format!("/api/v1/namespaces/{NAMESPACE}/pods"),
        format!("/apis/apps/v1/namespaces/{NAMESPACE}/replicasets"),
        format!("/apis/apps/v1/namespaces/{NAMESPACE}/deployments"),
    ]);
    list.fake.end_watches();
    list.until(|list| {
        list.status
            == Some(ViewState::Stale {
                cause: ViewState::Unauthorized.refusal(),
            })
    })
    .await;
    sleep(Duration::from_secs(5)).await;
    let more = list.batches.try_recv();
    assert!(more.is_err(), "it says nothing more: {more:?}");
    assert_eq!(list.counted(), [("failing", 1), ("healthy", 1)]);
    assert_eq!(list.joined, Some(PodsJoin::Read));
    assert_eq!(list.total, 2);

    for at in 0..2 {
        pod(
            &list.fake,
            &format!("checkout-api-4-{at}"),
            ("ReplicaSet", "checkout-api-4"),
            "Running",
        );
    }
    list.fake.state().unauthorized.clear();
    list.until(counts_are(&[("healthy", 1), ("pending", 1)]))
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_list_whose_pods_answer_is_kept_is_still_past_its_share_by_its_replica_sets() {
    let budgets = Budgets {
        watches: 12,
        ..Budgets::default()
    };
    let fake = cluster();
    checkout(&fake);
    fake.allow(None, "list", "pods");
    for name in [NAMESPACE, "a", "b", "c"] {
        fake.add("namespaces", None, name);
        fake.allow(Some(name), "list", "replicasets");
    }
    let (hub, clients) = fake.hub(budgets);
    let pods = hub
        .rows(Query {
            context: "kind-test".to_owned(),
            resource: twigo_kinds::PODS.resource(),
            format: RowFormat::Table,
            namespaces: Vec::new(),
            selectors: Selectors::default(),
        })
        .await
        .unwrap();
    let query = query("apps", "deployments", &[]);
    let rows = hub.rows(rows_of(&query)).await.unwrap();
    sleep(Duration::from_secs(5)).await;
    let mut list = Joined::spawn(fake, hub, clients, rows, &query);
    list.until(|list| {
        list.joined == Some(PodsJoin::PastShare) || list.hub.upstreams("replicasets") > 0
    })
    .await;
    sleep(Duration::from_secs(5)).await;
    assert_eq!(list.joined, Some(PodsJoin::PastShare));
    assert_eq!(list.hub.upstreams("replicasets"), 0);
    drop(pods);
}

fn allowed_per_namespace(fake: &Fake, others: usize) {
    let names =
        std::iter::once(NAMESPACE.to_owned()).chain((0..others).map(|at| format!("ns-{at:03}")));
    for name in names {
        fake.add("namespaces", None, &name);
        for resource in ["deployments", "pods", "replicasets"] {
            fake.allow(Some(&name), "list", resource);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_list_of_all_namespaces_joins_its_pods_as_soon_as_the_reviews_answer_whatever_its_ticks()
{
    let fake = cluster();
    checkout(&fake);
    allowed_per_namespace(&fake, 199);
    for at in 0..100 {
        fake.add("namespaces", None, &format!("other-{at:03}"));
    }
    let opened = Instant::now();
    let mut list = Joined::open(fake, Budgets::default(), query("apps", "deployments", &[])).await;
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
    assert!(
        opened.elapsed() < Duration::from_millis(500),
        "{:?}",
        opened.elapsed()
    );
    assert_eq!(list.joined, Some(PodsJoin::Read));
}

#[tokio::test(start_paused = true)]
async fn a_list_of_all_namespaces_asks_whether_its_pods_and_replica_sets_are_within_its_share_at_once()
 {
    let fake = cluster();
    checkout(&fake);
    allowed_per_namespace(&fake, 8);
    fake.state().reviews_take = Duration::from_secs(1);
    let opened = Instant::now();
    let mut list = Joined::open(fake, Budgets::default(), query("apps", "deployments", &[])).await;
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
    assert!(
        opened.elapsed() < Duration::from_secs(4),
        "a cluster-wide review and two rounds of eight, 3 s, for each: {:?}",
        opened.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn a_list_past_its_share_asks_whether_its_replica_sets_are_within_it_only_once_its_pods_are()
{
    let fake = cluster();
    checkout(&fake);
    allowed_per_namespace(&fake, 40);
    let budgets = Budgets {
        watches: 12,
        ..Budgets::default()
    };
    let (hub, clients) = fake.hub(budgets);
    let query = query("apps", "deployments", &[]);
    let rows = hub.rows(rows_of(&query)).await.unwrap();
    sleep(Duration::from_secs(60)).await;
    let before = fake.count("selfsubjectaccessreviews");
    let mut list = Joined::spawn(fake, hub, clients, rows, &query);
    list.until(|list| list.joined == Some(PodsJoin::PastShare))
        .await;
    sleep(Duration::from_secs(60)).await;
    assert_eq!(
        list.fake.count("selfsubjectaccessreviews") - before,
        42,
        "the pods' cluster-wide review and one for each of the 41 namespaces"
    );
}

fn namespace_lists(fake: &Fake) -> usize {
    fake.state()
        .requests
        .iter()
        .filter(|(_, uri)| uri.split('?').next() == Some("/api/v1/namespaces"))
        .count()
}

#[tokio::test(start_paused = true)]
async fn a_list_of_all_namespaces_opened_again_asks_the_cluster_nothing_to_join_its_pods() {
    let fake = cluster();
    checkout(&fake);
    allowed_per_namespace(&fake, 8);
    let (hub, clients) = fake.hub(Budgets::default());
    let query = query("apps", "deployments", &[]);
    let rows = hub.rows(rows_of(&query)).await.unwrap();
    let mut first = Joined::spawn(
        fake.clone(),
        hub.clone(),
        Arc::clone(&clients),
        rows,
        &query,
    );
    first
        .until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
    let asked = (
        fake.count("selfsubjectaccessreviews"),
        namespace_lists(&fake),
    );
    let rows = hub.rows(rows_of(&query)).await.unwrap();
    let mut again = Joined::spawn(fake.clone(), hub, clients, rows, &query);
    again
        .until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
    assert_eq!(again.joined, Some(PodsJoin::Read));
    assert_eq!(
        (
            fake.count("selfsubjectaccessreviews"),
            namespace_lists(&fake)
        ),
        asked
    );
}

#[tokio::test(start_paused = true)]
async fn a_list_closed_while_its_join_opens_asks_nothing_more_for_its_pods() {
    let fake = cluster();
    checkout(&fake);
    fake.allow(None, "list", "deployments");
    allowed_per_namespace(&fake, 0);
    for at in 0..40 {
        fake.add("namespaces", None, &format!("ns-{at:03}"));
    }
    fake.state().reviews_take = Duration::from_secs(1);
    let budgets = Budgets {
        watches: 12,
        ..Budgets::default()
    };
    let (hub, clients) = fake.hub(budgets);
    let query = query("apps", "deployments", &[]);
    let rows = hub.rows(rows_of(&query)).await.unwrap();
    sleep(Duration::from_secs(5)).await;
    let list = Joined::spawn(fake, hub, clients, rows, &query);
    sleep(Duration::from_millis(2500)).await;
    let reviews = list.fake.count("selfsubjectaccessreviews");
    assert!(reviews > 1, "the join is still asking: {reviews}");
    let Joined {
        fake,
        batcher,
        batches,
        ..
    } = list;
    drop((batcher, batches));
    sleep(Duration::from_secs(120)).await;
    assert_eq!(fake.count("selfsubjectaccessreviews"), reviews);
    assert_eq!(fake.count("/pods"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_join_whose_opening_panics_says_its_pods_were_not_read_and_the_list_goes_on() {
    let fake = cluster();
    checkout(&fake);
    let clients = fake.clients(Budgets::default());
    let armed = Arc::new(AtomicBool::new(false));
    let connect: Connect = {
        let (armed, clients) = (Arc::clone(&armed), Arc::clone(&clients));
        Arc::new(move |_context| {
            let panics = armed.swap(false, Ordering::SeqCst);
            let clients = Arc::clone(&clients);
            Box::pin(async move {
                if panics {
                    sleep(Duration::from_secs(1)).await;
                    panic!("a join's bug");
                }
                Ok::<_, ConnectError>(clients)
            })
        })
    };
    let hub = Hub::new(connect);
    let query = query("apps", "deployments", &[NAMESPACE, "a", "b"]);
    let rows = hub.rows(rows_of(&query)).await.unwrap();
    sleep(Duration::from_secs(1)).await;
    armed.store(true, Ordering::SeqCst);
    let mut list = Joined::spawn(fake, hub, clients, rows, &query);
    list.until(|list| matches!(list.joined, Some(PodsJoin::Refused { .. })))
        .await;
    let Some(PodsJoin::Refused { error }) = &list.joined else {
        panic!("the pods were refused: {:?}", list.joined);
    };
    assert_eq!(error.code, ErrorCode::InternalPanic);
    list.until(counts_are(&[("healthy", 1), ("pending", 1)]))
        .await;
    sleep(Duration::from_secs(600)).await;
    assert_eq!(list.hub.upstreams("pods"), 0, "nothing opens it again");
}

#[tokio::test(start_paused = true)]
async fn a_list_of_a_kind_with_no_ready_ratio_past_its_share_has_no_health_column() {
    let fake = cluster();
    workload(&fake, "apps", "daemonsets", "agent", json!(3));
    let mut list = Joined::open(
        fake,
        Budgets {
            watches: 8,
            ..Budgets::default()
        },
        query("apps", "daemonsets", &[NAMESPACE, "a", "b"]),
    )
    .await;
    list.until(|list| list.joined.is_some() && list.total == 1)
        .await;
    assert_eq!(list.joined, Some(PodsJoin::PastShare));
    assert!(!list.has_health_column());
    assert_eq!(list.counts, [], "it counts nothing");
}

#[tokio::test(start_paused = true)]
async fn a_list_whose_pods_are_refused_reads_its_ready_alone_and_says_why() {
    let fake = cluster();
    checkout(&fake);
    fake.state()
        .forbidden
        .insert(format!("/api/v1/namespaces/{NAMESPACE}/pods"));
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("apps", "deployments", &[NAMESPACE]),
    )
    .await;
    list.until(counts_are(&[("healthy", 1), ("pending", 1)]))
        .await;
    let Some(PodsJoin::Refused { error }) = &list.joined else {
        panic!("the pods were refused: {:?}", list.joined);
    };
    assert_eq!(error.code, ErrorCode::ServerForbidden);
    assert!(list.has_health_column());
}

#[tokio::test(start_paused = true)]
async fn a_list_whose_pods_are_refused_in_some_namespaces_says_which_and_reads_the_others() {
    let fake = cluster();
    checkout(&fake);
    fake.state()
        .forbidden
        .insert("/api/v1/namespaces/b/pods".to_owned());
    fake.state()
        .forbidden
        .insert("/apis/apps/v1/namespaces/c/replicasets".to_owned());
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("apps", "deployments", &[NAMESPACE, "b", "c"]),
    )
    .await;
    list.until(|list| matches!(list.joined, Some(PodsJoin::RefusedIn { .. })))
        .await;
    list.until(counts_are(&[("failing", 1), ("healthy", 1)]))
        .await;
    let Some(PodsJoin::RefusedIn { namespaces, error }) = &list.joined else {
        panic!("refused in some: {:?}", list.joined);
    };
    assert_eq!(namespaces, &["b", "c"]);
    assert_eq!(error.code, ErrorCode::ServerForbidden);
}

#[tokio::test(start_paused = true)]
async fn a_daemon_set_in_a_namespace_whose_pods_were_refused_says_no_health_and_is_counted_under_an_empty_one()
 {
    let fake = cluster();
    workload(&fake, "apps", "daemonsets", "agent", json!(1));
    pod(&fake, "agent-x", ("DaemonSet", "agent"), "Running");
    workload_in(&fake, "b", "apps", "daemonsets", "collector", json!(0));
    pod_in(
        &fake,
        "b",
        "collector-x",
        ("DaemonSet", "collector"),
        "CrashLoopBackOff",
    );
    fake.state()
        .forbidden
        .insert("/api/v1/namespaces/b/pods".to_owned());
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("apps", "daemonsets", &[NAMESPACE, "b"]),
    )
    .await;
    list.until(|list| matches!(list.joined, Some(PodsJoin::RefusedIn { .. })) && list.total == 2)
        .await;
    list.until(counts_are(&[("", 1), ("healthy", 1)])).await;
    assert!(list.has_health_column());
}

#[tokio::test(start_paused = true)]
async fn the_join_of_a_deployments_list_is_made_of_pods_and_replica_sets_it_names() {
    assert_eq!(
        Through::of(DEPLOYMENTS.group, DEPLOYMENTS.plural),
        Some(Through::ReplicaSets)
    );
    assert_eq!(
        Through::of(REPLICA_SETS.group, REPLICA_SETS.plural),
        Some(Through::Itself)
    );
    for (group, plural) in [
        ("apps", "statefulsets"),
        ("apps", "daemonsets"),
        ("batch", "jobs"),
    ] {
        assert_eq!(
            Through::of(group, plural),
            Some(Through::Directly),
            "{plural}"
        );
    }
    for (group, plural) in [
        ("", "pods"),
        ("batch", "cronjobs"),
        ("", "services"),
        ("", "nodes"),
        ("example.com", "widgets"),
    ] {
        assert_eq!(Through::of(group, plural), None, "{plural}");
    }
}

fn sized(fake: &Fake, name: &str, of: Option<&str>, desired: u64, ready: u64) {
    let owners: Vec<Value> = of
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
    fake.put(
        "apps",
        "replicasets",
        Some(NAMESPACE),
        json!({
            "kind": "PartialObjectMetadata",
            "apiVersion": "meta.k8s.io/v1",
            "metadata": {
                "name": name,
                "namespace": NAMESPACE,
                "uid": format!("uid-{name}"),
                "ownerReferences": owners,
            },
            "spec": { "replicas": desired },
            "status": { "readyReplicas": ready },
        }),
    );
}

fn web(fake: &Fake, ready: u64) {
    workload(fake, "apps", "deployments", "web", json!("3/3"));
    sized(fake, "web-1", Some("web"), 3, ready);
    for at in 0..3 {
        pod(
            fake,
            &format!("web-1-{at}"),
            ("ReplicaSet", "web-1"),
            "Running",
        );
    }
    pod(fake, "web-1-evicted", ("ReplicaSet", "web-1"), "Evicted");
}

#[tokio::test(start_paused = true)]
async fn a_deployment_at_its_ready_whose_replica_set_replaced_an_evicted_pod_is_healthy_until_the_replica_set_falls_short()
 {
    let fake = cluster();
    fake.print_replica_sets();
    web(&fake, 2);
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("apps", "deployments", &[NAMESPACE]),
    )
    .await;
    list.until(counts_are(&[("failing", 1)])).await;

    sized(&list.fake, "web-1", Some("web"), 3, 3);
    list.until(counts_are(&[("healthy", 1)])).await;

    sized(&list.fake, "web-1", Some("web"), 3, 2);
    list.until(counts_are(&[("failing", 1)])).await;
}

#[tokio::test(start_paused = true)]
async fn a_replica_set_that_replaced_its_failed_pod_or_was_scaled_to_none_is_healthy_in_its_own_list()
 {
    let fake = cluster();
    fake.print_replica_sets();
    sized(&fake, "full", None, 3, 3);
    sized(&fake, "short", None, 3, 2);
    sized(&fake, "none", None, 0, 0);
    for name in ["full", "short", "none"] {
        pod(
            &fake,
            &format!("{name}-evicted"),
            ("ReplicaSet", name),
            "Evicted",
        );
    }
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("apps", "replicasets", &[NAMESPACE]),
    )
    .await;
    list.until(counts_are(&[("healthy", 2), ("failing", 1)]))
        .await;

    sized(&list.fake, "short", None, 3, 3);
    list.until(counts_are(&[("healthy", 3)])).await;

    sized(&list.fake, "full", None, 3, 2);
    list.until(counts_are(&[("healthy", 2), ("failing", 1)]))
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_replica_sets_list_reads_its_replica_sets_from_its_own_upstream() {
    let fake = cluster();
    fake.print_replica_sets();
    sized(&fake, "full", None, 3, 3);
    pod(&fake, "full-evicted", ("ReplicaSet", "full"), "Evicted");
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("apps", "replicasets", &[NAMESPACE]),
    )
    .await;
    list.until(counts_are(&[("healthy", 1)])).await;
    assert_eq!(list.hub.upstreams("replicasets"), 1);
    assert_eq!(list.hub.subscribers("replicasets"), 2);
}

#[tokio::test(start_paused = true)]
async fn a_replica_sets_list_whose_own_namespaces_pass_its_share_still_reads_its_pods() {
    let fake = cluster();
    fake.print_replica_sets();
    fake.allow(None, "list", "pods");
    for name in [NAMESPACE, "a", "b", "c"] {
        fake.add("namespaces", None, name);
        fake.allow(Some(name), "list", "replicasets");
    }
    sized(&fake, "short", None, 3, 2);
    pod(&fake, "short-evicted", ("ReplicaSet", "short"), "Evicted");
    let mut list = Joined::open(
        fake,
        Budgets {
            watches: 12,
            ..Budgets::default()
        },
        query("apps", "replicasets", &[]),
    )
    .await;
    list.until(counts_are(&[("failing", 1)])).await;
    assert_eq!(list.joined, Some(PodsJoin::Read));
    assert_eq!(list.hub.upstreams("replicasets"), 4);
}

#[tokio::test(start_paused = true)]
async fn a_replica_sets_list_names_a_namespace_whose_replica_sets_are_refused_among_those_whose_pods_were_not_read()
 {
    let fake = cluster();
    fake.print_replica_sets();
    sized(&fake, "full", None, 3, 3);
    fake.state()
        .forbidden
        .insert("/apis/apps/v1/namespaces/b/replicasets".to_owned());
    let mut list = Joined::open(
        fake,
        Budgets::default(),
        query("apps", "replicasets", &[NAMESPACE, "b"]),
    )
    .await;
    list.until(|list| matches!(list.joined, Some(PodsJoin::RefusedIn { .. })))
        .await;
    list.until(counts_are(&[("healthy", 1)])).await;
    let Some(PodsJoin::RefusedIn { namespaces, error }) = &list.joined else {
        panic!("refused in some: {:?}", list.joined);
    };
    assert_eq!(namespaces, &["b"]);
    assert_eq!(error.code, ErrorCode::ServerForbidden);
}

#[tokio::test(start_paused = true)]
async fn a_replica_set_of_all_namespaces_that_replaced_its_failed_pod_is_never_failing_while_they_settle()
 {
    let fake = cluster();
    fake.print_replica_sets();
    fake.allow(None, "list", "pods");
    for name in [NAMESPACE, "a", "b", "c", "d", "e", "f", "g", "h"] {
        fake.add("namespaces", None, name);
        fake.allow(Some(name), "list", "replicasets");
    }
    fake.state().reviews_take = Duration::from_secs(1);
    sized(&fake, "full", None, 3, 3);
    pod(&fake, "full-evicted", ("ReplicaSet", "full"), "Evicted");
    let mut list = Joined::open(fake, Budgets::default(), query("apps", "replicasets", &[])).await;
    let failing = std::cell::Cell::new(false);
    list.until(|list| {
        failing.set(failing.get() || list.counted().iter().any(|(value, _)| *value == "failing"));
        counts_are(&[("healthy", 1)])(list)
    })
    .await;
    sleep(Duration::from_secs(30)).await;
    list.until(|list| {
        failing.set(failing.get() || list.counted().iter().any(|(value, _)| *value == "failing"));
        list.batches.is_empty()
    })
    .await;
    assert!(!failing.get(), "{:?}", list.counted());
    assert_eq!(list.hub.upstreams("replicasets"), 9);
    assert_eq!(list.hub.subscribers("replicasets"), 18);
}
