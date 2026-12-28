//! An open object's tree, over the fake API server, its discovery and the extensions that say
//! what a kind owns.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep, timeout, timeout_at};
use twigo_cache::batcher::{Batcher, Lent as ListLent};
use twigo_cache::discovery::Followers;
use twigo_cache::fake::{Fake, Group};
use twigo_cache::hub::{Hub, Query, RowFormat, Through};
use twigo_cache::view::Spec;
use twigo_extension::{Extension, Extensions};
use twigo_ipc::{
    ErrorCode, Gvr, ListQuery, ObjectBatch, ObjectParts, OwnedObject, RowHealth, Tree,
    UnreadHealth, ViewState,
};
use twigo_kinds::{DEPLOYMENTS, Resource};
use twigo_kube::client::{Budgets, Clients};
use twigo_kube::discovery::Cache;

use super::WALKS;
use crate::objects::{Lent, Opened, Target};

const TREE: ObjectParts = ObjectParts {
    overview: false,
    manifest: false,
    events: false,
    tree: true,
    usage: false,
    history: false,
};
const WIDGET: (&str, &str) = ("example.com", "widgets");
const DEPLOYMENT: &str = "- { group: apps, kind: Deployment }";
const SECRET: &str = "- { group: \"\", kind: Secret }";
const GADGET: &str = "- { group: example.com, kind: Gadget }";
const WIDGETS: &str = "- { group: example.com, kind: Widget }";
const PODS: &str = "/api/v1/namespaces/a/pods";

fn says(name: &str, kind: &str, owns: &[&str]) -> Arc<Extension> {
    let resource = format!("{}s", kind.to_lowercase());
    let owns: String = owns.iter().map(|owned| format!("\n    {owned}")).collect();
    let kinds = format!(
        "- group: example.com\n  kind: {kind}\n  resource: {resource}\n  versions: [v1]\n  owns:{owns}"
    );
    twigo_extension::testing::extension(name, name, &kinds)
}

/// Gadgets are what `rule` says of their Phase column.
fn gadget_health(rule: &str) -> Arc<Extension> {
    let kinds = format!(
        "- group: example.com\n  kind: Gadget\n  resource: gadgets\n  versions: [v1]\n  health: >-\n    ${{{rule}}}"
    );
    twigo_extension::testing::extension("gadgets", "Gadgets", &kinds)
}

fn serve(fake: &Fake, group: &str, resources: &[(&str, &str, bool)]) {
    let resources = resources
        .iter()
        .map(|&(plural, kind, namespaced)| (plural.to_owned(), kind.to_owned(), namespaced))
        .collect();
    let served = Group {
        version: "v1".to_owned(),
        stale: false,
        resources,
        verbs: vec!["get", "list", "watch"],
    };
    fake.state().served.insert(group.to_owned(), served);
}

fn put(fake: &Fake, group: &str, resource: &str, namespace: Option<&str>, name: &str, owner: &str) {
    let owners: &[&str] = if owner.is_empty() { &[] } else { &[owner] };
    put_with(fake, group, resource, namespace, name, owners, json!({}));
}

/// An object whose first owner is its controller, with `fields` beside its metadata.
fn put_with(
    fake: &Fake,
    group: &str,
    resource: &str,
    namespace: Option<&str>,
    name: &str,
    owners: &[&str],
    fields: Value,
) {
    let api_version = if group.is_empty() {
        "v1".to_owned()
    } else {
        format!("{group}/v1")
    };
    let owners: Vec<Value> = owners
        .iter()
        .enumerate()
        .map(|(at, owner)| {
            json!({
                "apiVersion": "example.com/v1",
                "kind": "Widget",
                "name": owner,
                "uid": format!("uid-{owner}"),
                "controller": at == 0,
            })
        })
        .collect();
    let mut object = json!({
        "apiVersion": api_version,
        "kind": kind_of(resource),
        "metadata": { "name": name, "uid": format!("uid-{name}"), "ownerReferences": owners },
    });
    if let Some(namespace) = namespace {
        object["metadata"]["namespace"] = json!(namespace);
    }
    for (key, value) in fields.as_object().expect("fields") {
        object[key] = value.clone();
    }
    fake.put(group, resource, namespace, object);
}

fn kind_of(resource: &str) -> &'static str {
    match resource {
        "widgets" => "Widget",
        "fleets" => "Fleet",
        "gadgets" => "Gadget",
        "deployments" => "Deployment",
        "replicasets" => "ReplicaSet",
        "statefulsets" => "StatefulSet",
        "jobs" => "Job",
        "controllerrevisions" => "ControllerRevision",
        "pods" => "Pod",
        "secrets" => "Secret",
        other => panic!("no kind of {other}"),
    }
}

/// The widget `w` of namespace `a`, the Deployment `web` and the Secret `key` that it owns.
fn cluster() -> Fake {
    let fake = Fake::default();
    fake.print_pods();
    fake.print_replica_sets();
    for resource in ["deployments", "statefulsets"] {
        fake.print(
            "apps",
            resource,
            &[("Name", "string"), ("Ready", "string")],
            |object| {
                vec![
                    object["metadata"]["name"].clone(),
                    object["status"]["ready"].clone(),
                ]
            },
        );
    }
    fake.print(
        "example.com",
        "gadgets",
        &[("Name", "string"), ("Phase", "string")],
        |object| {
            vec![
                object["metadata"]["name"].clone(),
                object["status"]["phase"].clone(),
            ]
        },
    );
    serve(&fake, "", &[("secrets", "Secret", true)]);
    serve(&fake, "apps", &[("deployments", "Deployment", true)]);
    serve(
        &fake,
        "example.com",
        &[
            ("widgets", "Widget", true),
            ("fleets", "Fleet", false),
            ("gadgets", "Gadget", true),
        ],
    );
    put(&fake, "example.com", "widgets", Some("a"), "w", "");
    put(&fake, "apps", "deployments", Some("a"), "web", "w");
    put(&fake, "", "secrets", Some("a"), "key", "w");
    put(&fake, "", "secrets", Some("a"), "other", "");
    fake
}

fn replica_set(fake: &Fake, namespace: &str, name: &str, of: &str, desired: u64, ready: u64) {
    put_with(
        fake,
        "apps",
        "replicasets",
        Some(namespace),
        name,
        &[of],
        json!({ "spec": { "replicas": desired }, "status": { "readyReplicas": ready } }),
    );
}

fn pod(fake: &Fake, namespace: &str, name: &str, of: &str, status: &str) {
    put_with(
        fake,
        "",
        "pods",
        Some(namespace),
        name,
        &[of],
        json!({ "status": { "printed": status } }),
    );
}

fn deployment(fake: &Fake, ready: &str) {
    put_with(
        fake,
        "apps",
        "deployments",
        Some("a"),
        "web",
        &["w"],
        json!({ "status": { "ready": ready } }),
    );
}

struct Tab {
    fake: Fake,
    hub: Hub,
    _clients: Arc<Clients>,
    _cache: tempfile::TempDir,
    followers: Arc<Followers>,
    set: watch::Sender<Arc<Extensions>>,
    opened: Opened,
    batches: mpsc::UnboundedReceiver<ObjectBatch>,
}

impl Tab {
    fn open(fake: Fake, extensions: Vec<Arc<Extension>>) -> Self {
        Self::of(fake, WIDGET, Some("a"), "w", extensions)
    }

    fn of(
        fake: Fake,
        (group, resource): (&str, &str),
        namespace: Option<&str>,
        name: &str,
        extensions: Vec<Arc<Extension>>,
    ) -> Self {
        let cache = tempfile::tempdir().unwrap();
        let (hub, clients) = fake.hub(Budgets::default());
        let followers = Arc::new(Followers::new(
            hub.clone(),
            Arc::new(Cache::new(cache.path())),
        ));
        let resource = Resource {
            group: group.to_owned(),
            version: "v1".to_owned(),
            resource: resource.to_owned(),
            namespaced: namespace.is_some(),
        };
        let object = hub
            .object("kind-test", resource, namespace.map(str::to_owned), name)
            .unwrap();
        let set = watch::Sender::new(Arc::new(Extensions::new(extensions)));
        let shared = Arc::clone(&followers);
        let (sender, batches) = mpsc::unbounded_channel();
        let opened = Opened::spawn(
            hub.clone(),
            Target {
                context: "kind-test".to_owned(),
                namespace: namespace.map(str::to_owned),
            },
            object,
            TREE,
            None,
            Lent {
                extensions: set.subscribe(),
                discovery: Box::new(move || {
                    let followers = Arc::clone(&shared);
                    Box::pin(async move {
                        followers
                            .get("kind-test", async { watch::channel(None).1 })
                            .await
                            .follow()
                    })
                }),
                ..Lent::default()
            },
            move |batch| sender.send(batch).is_ok(),
        );
        Self {
            fake,
            hub,
            _clients: clients,
            _cache: cache,
            followers,
            set,
            opened,
            batches,
        }
    }

    fn take(&self, extensions: Vec<Arc<Extension>>) {
        self.set.send_replace(Arc::new(Extensions::new(extensions)));
    }

    async fn next(&mut self, wait: Duration) -> Option<Tree> {
        let until = Instant::now() + wait;
        loop {
            let batch = timeout_at(until, self.batches.recv()).await.ok()?;
            let batch = batch.expect("the page runs");
            self.opened.ack(batch.seq);
            if batch.tree.is_some() {
                return batch.tree;
            }
        }
    }

    async fn until(
        &mut self,
        holds: impl Fn(&Tree) -> bool,
        meanwhile: impl Fn(&Tree) -> bool,
    ) -> Tree {
        let mut last = None;
        while let Some(tree) = self.next(Duration::from_secs(30)).await {
            if holds(&tree) {
                return tree;
            }
            assert!(meanwhile(&tree), "{tree:#?}");
            last = Some(tree);
        }
        panic!("the page stays {last:#?}")
    }

    async fn listed(&mut self) -> Tree {
        self.until(|tree| tree.listed, |_| true).await
    }

    /// The last tree once the page has said nothing for a while.
    async fn rest(&mut self) -> Tree {
        let mut last = self.listed().await;
        while let Some(tree) = self.next(Duration::from_secs(5)).await {
            last = tree;
        }
        last
    }

    /// Waits for the list of the Deployments of namespace `a` to say nothing more, and returns how
    /// many of its rows it counts by health.
    async fn list_counts(&self) -> Vec<(String, u32)> {
        let query = ListQuery {
            space: "kind-test".to_owned(),
            gvr: Gvr {
                group: "apps".to_owned(),
                version: "v1".to_owned(),
                resource: "deployments".to_owned(),
            },
            namespaced: true,
            namespaces: vec!["a".to_owned()],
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
        };
        let rows = Query {
            context: "kind-test".to_owned(),
            resource: DEPLOYMENTS.resource(),
            format: RowFormat::Table,
            namespaces: query.namespaces.clone(),
            selectors: Default::default(),
        };
        let (sender, mut batches) = mpsc::unbounded_channel();
        let list = Batcher::spawn(
            "list",
            self.hub.rows(rows.clone()).await.unwrap(),
            Spec::new("kind-test", &query).unwrap(),
            ListLent {
                join: Some(self.hub.join(&rows, Through::ReplicaSets)),
                ..ListLent::default()
            },
            move |batch| sender.send(batch).is_ok(),
        );
        list.set_window(0, 100, false);
        let mut counts = Vec::new();
        while let Ok(Some(batch)) = timeout(Duration::from_secs(5), batches.recv()).await {
            list.ack(batch.seq);
            assert_ne!(batch.status, ViewState::Unauthorized);
            if let Some(counted) = batch.counts {
                counts = counted
                    .into_iter()
                    .map(|count| (count.value, count.count))
                    .collect();
            }
        }
        counts
    }

    fn asked(&self, path: &str) -> usize {
        let requests = &self.fake.state().requests;
        requests
            .iter()
            .filter(|(_, request)| request.split('?').next() == Some(path))
            .count()
    }
}

fn owned(tree: &Tree) -> Vec<(&str, Option<&str>, &str)> {
    tree.owned
        .iter()
        .map(|owned| {
            let target = &owned.target;
            (
                target.kind.as_str(),
                target.namespace.as_deref(),
                target.name.as_str(),
            )
        })
        .collect()
}

/// Each object's name with the names of its owners in the tree.
fn edges(tree: &Tree) -> Vec<(&str, Vec<&str>)> {
    tree.owned
        .iter()
        .map(|owned| {
            let owners = owned
                .owners
                .iter()
                .map(|uid| uid.trim_start_matches("uid-"))
                .collect();
            (owned.target.name.as_str(), owners)
        })
        .collect()
}

fn node<'a>(tree: &'a Tree, name: &str) -> &'a OwnedObject {
    tree.owned
        .iter()
        .find(|owned| owned.target.name == name)
        .unwrap_or_else(|| panic!("no {name} in {tree:#?}"))
}

fn said(tree: &Tree, name: &str) -> (Option<RowHealth>, Option<String>) {
    let node = node(tree, name);
    (node.health, node.status.clone())
}

fn unread(tree: &Tree) -> Vec<(&str, &str, ErrorCode)> {
    tree.unavailable
        .iter()
        .map(|kind| (kind.group.as_str(), kind.kind.as_str(), kind.error.code))
        .collect()
}

const WEB: (&str, Option<&str>, &str) = ("Deployment", Some("a"), "web");
const KEY: (&str, Option<&str>, &str) = ("Secret", Some("a"), "key");

#[tokio::test(start_paused = true)]
async fn a_custom_resource_lists_what_an_extension_says_it_owns() {
    let mut tab = Tab::open(
        cluster(),
        vec![says("one", "Widget", &[DEPLOYMENT, SECRET])],
    );
    let tree = tab.listed().await;
    assert_eq!(tree.root, "uid-w");
    assert_eq!(owned(&tree), [WEB, KEY]);
    assert_eq!(unread(&tree), []);
}

#[tokio::test(start_paused = true)]
async fn the_tree_goes_down_to_the_pods_of_what_the_object_owns() {
    let fake = cluster();
    replica_set(&fake, "a", "web-1", "web", 2, 2);
    pod(&fake, "a", "web-1-b", "web-1", "Running");
    pod(&fake, "a", "web-1-a", "web-1", "Running");
    pod(&fake, "a", "stray", "gone", "Running");
    let mut tab = Tab::open(fake, vec![says("one", "Widget", &[DEPLOYMENT, SECRET])]);
    let tree = tab.rest().await;
    assert_eq!(
        owned(&tree),
        [
            WEB,
            KEY,
            ("ReplicaSet", Some("a"), "web-1"),
            ("Pod", Some("a"), "web-1-a"),
            ("Pod", Some("a"), "web-1-b"),
        ]
    );
    assert_eq!(
        edges(&tree),
        [
            ("web", vec!["w"]),
            ("key", vec!["w"]),
            ("web-1", vec!["web"]),
            ("web-1-a", vec!["web-1"]),
            ("web-1-b", vec!["web-1"]),
        ]
    );
    assert_eq!(
        said(&tree, "web-1-a"),
        (Some(RowHealth::Healthy), Some("Running".to_owned()))
    );
    assert_eq!(said(&tree, "key"), (None, None));
}

#[tokio::test(start_paused = true)]
async fn the_first_tree_said_has_the_owners_the_object_names() {
    let deployments = ("apps", "deployments");
    let mut tab = Tab::of(cluster(), deployments, Some("a"), "web", Vec::new());
    let first = loop {
        let batch = tab.batches.recv().await.expect("the page runs");
        tab.opened.ack(batch.seq);
        if batch.exists
            && let Some(tree) = batch.tree
        {
            break tree;
        }
    };
    assert_eq!(first.root, "uid-web");
    assert_eq!(first.owners[0].target.name, "w");
    assert!(!first.listed, "{first:#?}");
}

#[tokio::test(start_paused = true)]
async fn a_kind_is_followed_only_while_an_object_of_the_tree_may_own_it() {
    let fake = cluster();
    let mut tab = Tab::of(fake, ("apps", "deployments"), Some("a"), "web", Vec::new());
    assert_eq!(owned(&tab.rest().await), []);
    assert_eq!(tab.asked(PODS), 0);

    tab.fake.state().hold_paths.insert(PODS.to_owned());
    pod(&tab.fake, "a", "web-1-a", "web-1", "Running");
    replica_set(&tab.fake, "a", "web-1", "web", 1, 1);
    let held = tab.until(|tree| !tree.owned.is_empty(), |_| true).await;
    let early = tab.next(Duration::from_secs(1)).await.unwrap_or(held);
    assert_eq!(owned(&early), [("ReplicaSet", Some("a"), "web-1")]);
    assert!(!early.listed, "{early:#?}");

    tab.fake.release_initial();
    let tree = tab.rest().await;
    assert_eq!(
        owned(&tree),
        [
            ("ReplicaSet", Some("a"), "web-1"),
            ("Pod", Some("a"), "web-1-a")
        ]
    );
    // The object, its ReplicaSets and their pods.
    assert_eq!(tab.fake.watching(), 3);

    tab.fake
        .delete_from("apps", "replicasets", Some("a"), "web-1");
    tab.until(|tree| tree.owned.is_empty() && tree.listed, |_| true)
        .await;
    // Past the time an upstream that nothing reads lingers.
    sleep(Duration::from_secs(90)).await;
    assert_eq!(tab.fake.watching(), 2);
}

#[tokio::test(start_paused = true)]
async fn an_object_with_two_owners_in_the_tree_is_one_node_with_an_edge_from_each() {
    let fake = cluster();
    put_with(
        &fake,
        "",
        "secrets",
        Some("a"),
        "shared",
        &["w", "web"],
        json!({}),
    );
    let mut tab = Tab::open(fake, vec![says("one", "Widget", &[DEPLOYMENT, SECRET])]);
    let tree = tab.rest().await;
    assert_eq!(
        edges(&tree),
        [
            ("web", vec!["w"]),
            ("key", vec!["w"]),
            ("shared", vec!["w", "web"]),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_loop_of_owners_places_each_object_once_and_never_the_open_one_below_itself() {
    let fake = cluster();
    put_with(
        &fake,
        "example.com",
        "gadgets",
        Some("a"),
        "g",
        &["w", "w2"],
        json!({ "status": { "phase": "Up" } }),
    );
    put(&fake, "example.com", "widgets", Some("a"), "w2", "g");
    let mut tab = Tab::open(
        fake,
        vec![
            says("one", "Widget", &[GADGET]),
            says("two", "Gadget", &[WIDGETS]),
        ],
    );
    let tree = tab.rest().await;
    assert_eq!(tree.owners, []);
    assert_eq!(edges(&tree), [("g", vec!["w", "w2"]), ("w2", vec!["g"])]);

    put(&tab.fake, "example.com", "widgets", Some("a"), "w", "g");
    let tree = tab.until(|tree| !tree.owners.is_empty(), |_| true).await;
    assert_eq!(tree.owners[0].target.name, "g");
    assert_eq!(edges(&tree), [("g", vec!["w", "w2"]), ("w2", vec!["g"])]);
}

#[tokio::test(start_paused = true)]
async fn a_kind_refused_in_the_middle_of_the_tree_says_why_beside_its_siblings() {
    let fake = cluster();
    replica_set(&fake, "a", "web-1", "web", 1, 1);
    fake.state()
        .forbidden
        .insert("/apis/apps/v1/namespaces/a/replicasets".to_owned());
    let mut tab = Tab::open(fake, vec![says("one", "Widget", &[DEPLOYMENT, SECRET])]);
    let tree = tab.rest().await;
    assert_eq!(owned(&tree), [WEB, KEY]);
    assert_eq!(
        unread(&tree),
        [("apps", "ReplicaSet", ErrorCode::ServerForbidden)]
    );
    assert!(tree.listed);
    assert_eq!(tab.asked(PODS), 0);
}

#[tokio::test(start_paused = true)]
async fn a_kind_that_a_node_may_own_is_read_and_said_once_however_many_owners_ask_for_it() {
    let fake = cluster();
    put(&fake, "example.com", "gadgets", Some("a"), "g", "w");
    put(&fake, "", "secrets", Some("a"), "gadget-key", "g");
    let extensions = vec![
        says("one", "Widget", &[GADGET, SECRET]),
        says("two", "Gadget", &[SECRET]),
    ];
    let mut tab = Tab::open(fake, extensions.clone());
    assert_eq!(
        owned(&tab.rest().await),
        [
            ("Gadget", Some("a"), "g"),
            KEY,
            ("Secret", Some("a"), "gadget-key")
        ]
    );

    tab.fake
        .state()
        .forbidden
        .insert("/api/v1/namespaces/a/secrets".to_owned());
    tab.fake.compact();
    tab.fake.end_watches();
    let tree = tab
        .until(|tree| !tree.unavailable.is_empty(), |_| true)
        .await;
    assert_eq!(unread(&tree), [("", "Secret", ErrorCode::ServerForbidden)]);
    assert_eq!(owned(&tree), [("Gadget", Some("a"), "g")]);
}

#[tokio::test(start_paused = true)]
async fn a_deployment_s_health_in_the_tree_is_its_list_s_with_a_pod_that_fails() {
    let fake = cluster();
    deployment(&fake, "1/2");
    replica_set(&fake, "a", "web-1", "web", 2, 1);
    pod(&fake, "a", "web-1-a", "web-1", "Running");
    pod(&fake, "a", "web-1-b", "web-1", "CrashLoopBackOff");
    let mut tab = Tab::open(fake, vec![says("one", "Widget", &[DEPLOYMENT])]);
    let tree = tab.rest().await;
    assert_eq!(
        said(&tree, "web"),
        (Some(RowHealth::Failing), Some("1/2".to_owned()))
    );
    assert_eq!(
        said(&tree, "web-1"),
        (Some(RowHealth::Failing), Some("1/2".to_owned()))
    );
    assert_eq!(
        said(&tree, "web-1-b"),
        (
            Some(RowHealth::Failing),
            Some("CrashLoopBackOff".to_owned())
        )
    );
    assert_eq!(tab.list_counts().await, [("failing".to_owned(), 1)]);
}

#[tokio::test(start_paused = true)]
async fn a_deployment_whose_replica_set_replaced_a_failed_pod_is_as_healthy_as_in_its_list() {
    let fake = cluster();
    deployment(&fake, "2/2");
    replica_set(&fake, "a", "web-1", "web", 2, 2);
    pod(&fake, "a", "web-1-a", "web-1", "Running");
    pod(&fake, "a", "web-1-b", "web-1", "Running");
    pod(&fake, "a", "web-1-c", "web-1", "Error");
    let mut tab = Tab::open(fake, vec![says("one", "Widget", &[DEPLOYMENT])]);
    let tree = tab.rest().await;
    assert_eq!(
        said(&tree, "web"),
        (Some(RowHealth::Healthy), Some("2/2".to_owned()))
    );
    assert_eq!(
        said(&tree, "web-1"),
        (Some(RowHealth::Healthy), Some("2/2".to_owned()))
    );
    assert_eq!(said(&tree, "web-1-c").0, Some(RowHealth::Failing));
    assert_eq!(tab.list_counts().await, [("healthy".to_owned(), 1)]);
}

#[tokio::test(start_paused = true)]
async fn a_deployment_whose_pods_are_refused_is_said_as_its_list_says_it() {
    let fake = cluster();
    deployment(&fake, "1/2");
    replica_set(&fake, "a", "web-1", "web", 2, 1);
    pod(&fake, "a", "web-1-a", "web-1", "CrashLoopBackOff");
    fake.state().forbidden.insert(PODS.to_owned());
    let mut tab = Tab::open(fake, vec![says("one", "Widget", &[DEPLOYMENT])]);
    let tree = tab.rest().await;
    assert_eq!(
        said(&tree, "web"),
        (Some(RowHealth::Pending), Some("1/2".to_owned()))
    );
    assert_eq!(unread(&tree), [("", "Pod", ErrorCode::ServerForbidden)]);
    assert_eq!(tab.list_counts().await, [("pending".to_owned(), 1)]);
}

#[tokio::test(start_paused = true)]
async fn a_job_whose_pods_are_refused_has_no_health_as_in_its_list() {
    let fake = cluster();
    serve(&fake, "batch", &[("jobs", "Job", true)]);
    fake.print(
        "batch",
        "jobs",
        &[("Name", "string"), ("Status", "string")],
        |object| {
            vec![
                object["metadata"]["name"].clone(),
                object["status"]["job"].clone(),
            ]
        },
    );
    put_with(
        &fake,
        "batch",
        "jobs",
        Some("a"),
        "backup",
        &["w"],
        json!({ "status": { "job": "Running" } }),
    );
    let owns = vec![says("one", "Widget", &["- { group: batch, kind: Job }"])];
    let mut tab = Tab::open(fake.clone(), owns.clone());
    assert_eq!(
        said(&tab.rest().await, "backup"),
        (Some(RowHealth::Healthy), Some("Running".to_owned()))
    );

    fake.state().forbidden.insert(PODS.to_owned());
    let mut tab = Tab::open(fake, owns);
    assert_eq!(said(&tab.rest().await, "backup"), (None, None));
}

#[tokio::test(start_paused = true)]
async fn a_node_takes_its_health_from_the_rule_of_an_extension_as_the_rule_comes_and_goes() {
    let fake = cluster();
    put_with(
        &fake,
        "example.com",
        "gadgets",
        Some("a"),
        "g",
        &["w"],
        json!({ "status": { "phase": "Down" } }),
    );
    let owns = says("one", "Widget", &[GADGET]);
    let mut tab = Tab::open(fake, vec![Arc::clone(&owns)]);
    assert_eq!(said(&tab.rest().await, "g"), (None, None));

    let by_phase = "cells.Phase == 'Up' ? 'healthy' : 'failing'";
    tab.take(vec![Arc::clone(&owns), gadget_health(by_phase)]);
    tab.until(
        |tree| {
            tree.owned
                .iter()
                .any(|one| one.health == Some(RowHealth::Failing))
        },
        |_| true,
    )
    .await;
    put_with(
        &tab.fake,
        "example.com",
        "gadgets",
        Some("a"),
        "g",
        &["w"],
        json!({ "status": { "phase": "Up" } }),
    );
    tab.until(
        |tree| {
            tree.owned
                .iter()
                .any(|one| one.health == Some(RowHealth::Healthy))
        },
        |_| true,
    )
    .await;

    tab.take(vec![Arc::clone(&owns), gadget_health("'finished'")]);
    tab.until(
        |tree| {
            tree.owned
                .iter()
                .any(|one| one.health == Some(RowHealth::Finished))
        },
        |_| true,
    )
    .await;

    tab.take(vec![owns]);
    tab.until(
        |tree| tree.listed && tree.owned.iter().any(|one| one.health.is_none()),
        |_| true,
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_rule_of_an_extension_that_fails_is_said_by_kind_with_how_many_and_why_until_it_tells_them()
 {
    fn gadget(fake: &Fake, name: &str, phase: &str) {
        let fields = json!({ "status": { "phase": phase } });
        put_with(
            fake,
            "example.com",
            "gadgets",
            Some("a"),
            name,
            &["w"],
            fields,
        );
    }
    let fake = cluster();
    gadget(&fake, "bad", "Down");
    gadget(&fake, "worse", "Broken");
    gadget(&fake, "fine", "healthy");
    let extensions = vec![
        says("one", "Widget", &[GADGET]),
        gadget_health("cells.Phase"),
    ];
    let mut tab = Tab::open(fake, extensions);
    let tree = tab.rest().await;
    assert_eq!(said(&tree, "fine"), (Some(RowHealth::Healthy), None));
    assert_eq!(said(&tree, "bad"), (None, None));
    let [untold] = &tree.health_unread[..] else {
        panic!("{tree:#?}");
    };
    let UnreadHealth {
        group,
        kind,
        unread,
    } = untold;
    assert_eq!(
        (group.as_str(), kind.as_str(), unread.rows),
        ("example.com", "Gadget", 2)
    );
    assert_eq!(unread.extension, "Gadgets");
    assert!(!unread.message.is_empty(), "{tree:#?}");

    gadget(&tab.fake, "bad", "failing");
    gadget(&tab.fake, "worse", "pending");
    let tree = tab
        .until(|tree| tree.health_unread.is_empty(), |_| true)
        .await;
    assert_eq!(said(&tree, "worse"), (Some(RowHealth::Pending), None));
}

#[tokio::test(start_paused = true)]
async fn a_kind_whose_list_has_no_health_is_followed_as_metadata() {
    let fake = cluster();
    let tables = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&tables);
    fake.print("", "secrets", &[("Name", "string")], move |object| {
        counted.fetch_add(1, Ordering::SeqCst);
        vec![object["metadata"]["name"].clone()]
    });
    let mut tab = Tab::open(fake, vec![says("one", "Widget", &[DEPLOYMENT, SECRET])]);
    assert_eq!(owned(&tab.rest().await), [WEB, KEY]);
    assert_eq!(tables.load(Ordering::SeqCst), 0);
}

#[tokio::test(start_paused = true)]
async fn an_extension_adds_to_what_the_core_s_table_says_and_each_kind_is_listed_once() {
    let fake = cluster();
    serve(
        &fake,
        "",
        &[("pods", "Pod", true), ("secrets", "Secret", true)],
    );
    put(&fake, "apps", "statefulsets", Some("a"), "db", "");
    put(&fake, "", "pods", Some("a"), "db-0", "db");
    put(
        &fake,
        "apps",
        "controllerrevisions",
        Some("a"),
        "db-1",
        "db",
    );
    put(&fake, "", "secrets", Some("a"), "made", "db");
    let stateful_set = "- group: apps
  kind: StatefulSet
  resource: statefulsets
  versions: [v1]
  owns:
    - { group: \"\", kind: Pod }
    - { group: \"\", kind: Secret }";
    let said = twigo_extension::testing::extension("one", "one", stateful_set);
    let mut tab = Tab::of(fake, ("apps", "statefulsets"), Some("a"), "db", vec![said]);
    let tree = tab.listed().await;
    assert_eq!(
        owned(&tree),
        [
            ("ControllerRevision", Some("a"), "db-1"),
            ("Pod", Some("a"), "db-0"),
            ("Secret", Some("a"), "made")
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_refused_kind_says_why_beside_what_the_others_hold() {
    let fake = cluster();
    fake.state()
        .forbidden
        .insert("/api/v1/namespaces/a/secrets".to_owned());
    let mut tab = Tab::open(fake, vec![says("one", "Widget", &[DEPLOYMENT, SECRET])]);
    let tree = tab.listed().await;
    assert_eq!(owned(&tree), [WEB]);
    assert_eq!(unread(&tree), [("", "Secret", ErrorCode::ServerForbidden)]);
}

#[tokio::test(start_paused = true)]
async fn a_kind_the_cluster_does_not_serve_or_no_namespaced_object_can_own_is_passed_over() {
    let missing = "- { group: example.com, kind: Missing }";
    let owns = [DEPLOYMENT, missing, "- { group: example.com, kind: Fleet }"];
    let mut tab = Tab::open(cluster(), vec![says("one", "Widget", &owns)]);
    let tree = tab.listed().await;
    assert_eq!(owned(&tree), [WEB]);
    assert_eq!(unread(&tree), []);
    assert_eq!(tab.asked("/apis/example.com/v1/fleets"), 0);
}

#[tokio::test(start_paused = true)]
async fn an_extension_adds_its_kind_while_the_tab_is_open_and_takes_it_away_again() {
    let fake = cluster();
    put(&fake, "example.com", "fleets", None, "all", "");
    put(&fake, "apps", "deployments", Some("b"), "away", "all");
    put(&fake, "", "secrets", Some("c"), "far", "all");
    let deployments = says("one", "Fleet", &[DEPLOYMENT]);
    let mut tab = Tab::of(
        fake,
        ("example.com", "fleets"),
        None,
        "all",
        vec![Arc::clone(&deployments)],
    );
    let away = ("Deployment", Some("b"), "away");
    let far = ("Secret", Some("c"), "far");
    assert_eq!(owned(&tab.listed().await), [away]);
    let keeps = |tree: &Tree| owned(tree).contains(&away);

    tab.take(vec![
        Arc::clone(&deployments),
        says("two", "Fleet", &[SECRET]),
    ]);
    tab.until(|tree| owned(tree) == [away, far] && tree.listed, keeps)
        .await;
    tab.take(vec![deployments]);
    tab.until(|tree| owned(tree) == [away] && tree.listed, keeps)
        .await;
    assert_eq!(tab.asked("/apis/apps/v1/deployments"), 1);

    tab.take(Vec::new());
    tab.until(|tree| owned(tree).is_empty() && tree.listed, |_| true)
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_kind_that_the_cluster_comes_to_serve_is_read() {
    let fake = cluster();
    serve(&fake, "example.com", &[("widgets", "Widget", true)]);
    let mut tab = Tab::open(fake, vec![says("one", "Widget", &[GADGET])]);
    assert_eq!(owned(&tab.listed().await), []);

    serve(
        &tab.fake,
        "example.com",
        &[("widgets", "Widget", true), ("gadgets", "Gadget", true)],
    );
    put(&tab.fake, "example.com", "gadgets", Some("a"), "g", "w");
    tab.fake.add_to(
        "apiextensions.k8s.io",
        "customresourcedefinitions",
        None,
        "gadgets.example.com",
    );
    tab.until(|tree| owned(tree) == [("Gadget", Some("a"), "g")], |_| true)
        .await;
}

#[tokio::test(start_paused = true)]
async fn discovery_that_fails_says_which_kinds_it_leaves_unknown() {
    let fake = cluster();
    fake.state().forbidden.insert("/apis".to_owned());
    let extensions = vec![
        says("one", "Widget", &[DEPLOYMENT, SECRET]),
        says("two", "Widget", &[SECRET]),
    ];
    let mut tab = Tab::open(fake, extensions);
    let tree = tab.listed().await;
    assert_eq!(owned(&tree), []);
    assert_eq!(
        unread(&tree),
        [
            ("apps", "Deployment", ErrorCode::ServerForbidden),
            ("", "Secret", ErrorCode::ServerForbidden),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_cluster_scoped_object_reads_every_kind_of_its_tree_in_any_namespace_once() {
    let fake = cluster();
    put(&fake, "example.com", "fleets", None, "all", "");
    put(&fake, "apps", "deployments", Some("b"), "away", "all");
    replica_set(&fake, "b", "away-1", "away", 1, 1);
    pod(&fake, "b", "away-1-a", "away-1", "Running");
    let mut tab = Tab::of(
        fake,
        ("example.com", "fleets"),
        None,
        "all",
        vec![says("one", "Fleet", &[DEPLOYMENT])],
    );
    let tree = tab.rest().await;
    assert_eq!(
        owned(&tree),
        [
            ("Deployment", Some("b"), "away"),
            ("ReplicaSet", Some("b"), "away-1"),
            ("Pod", Some("b"), "away-1-a"),
        ]
    );
    assert_eq!(tab.asked("/apis/apps/v1/deployments"), 1);
    assert_eq!(tab.asked("/apis/apps/v1/replicasets"), 1);
    assert_eq!(tab.asked("/api/v1/pods"), 1);
}

#[tokio::test(start_paused = true)]
async fn a_kind_that_may_be_listed_in_some_namespaces_alone_says_how_many_it_leaves_out() {
    let fake = cluster();
    put(&fake, "example.com", "fleets", None, "all", "");
    for namespace in ["a", "b", "c"] {
        fake.add("namespaces", None, namespace);
    }
    put(&fake, "apps", "deployments", Some("a"), "near", "all");
    put(&fake, "apps", "deployments", Some("b"), "away", "all");
    fake.state()
        .forbidden
        .insert("/apis/apps/v1/deployments".to_owned());
    fake.allow(Some("a"), "list", "deployments");
    let mut tab = Tab::of(
        fake,
        ("example.com", "fleets"),
        None,
        "all",
        vec![says("one", "Fleet", &[DEPLOYMENT])],
    );
    let tree = tab.listed().await;
    assert_eq!(owned(&tree), [("Deployment", Some("a"), "near")]);
    assert_eq!(
        unread(&tree),
        [("apps", "Deployment", ErrorCode::ServerForbidden)]
    );
    let message = &tree.unavailable[0].error.message;
    assert!(message.contains("deployments in 2 namespaces"), "{message}");
}

#[tokio::test(start_paused = true)]
async fn a_kind_that_one_namespace_refuses_says_which_beside_what_the_others_hold() {
    let fake = cluster();
    put(&fake, "example.com", "fleets", None, "all", "");
    for namespace in ["a", "b", "c"] {
        fake.add("namespaces", None, namespace);
    }
    for namespace in ["a", "b"] {
        fake.allow(Some(namespace), "list", "deployments");
    }
    put(&fake, "apps", "deployments", Some("a"), "near", "all");
    put(&fake, "apps", "deployments", Some("b"), "away", "all");
    for path in ["deployments", "namespaces/b/deployments"] {
        let path = format!("/apis/apps/v1/{path}");
        fake.state().forbidden.insert(path);
    }
    let mut tab = Tab::of(
        fake,
        ("example.com", "fleets"),
        None,
        "all",
        vec![says("one", "Fleet", &[DEPLOYMENT])],
    );
    let tree = tab.rest().await;
    assert_eq!(owned(&tree), [("Deployment", Some("a"), "near")]);
    assert_eq!(
        unread(&tree),
        [("apps", "Deployment", ErrorCode::ServerForbidden)]
    );
    let message = &tree.unavailable[0].error.message;
    let left_out = "These credentials may not list deployments in 1 namespace. ";
    assert!(
        message.starts_with(&format!("{left_out}In the namespace b: ")),
        "{message}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_tree_says_that_nobody_tells_what_its_kind_owns_until_an_extension_does() {
    let mut tab = Tab::open(cluster(), Vec::new());
    let tree = tab.rest().await;
    assert!(tree.unsaid && tree.owned.is_empty(), "{tree:#?}");

    tab.take(vec![says("one", "Widget", &[DEPLOYMENT])]);
    let tree = tab.rest().await;
    assert!(!tree.unsaid && !tree.owned.is_empty(), "{tree:#?}");

    let own = ("apps", "deployments");
    let mut tab = Tab::of(cluster(), own, Some("a"), "web", Vec::new());
    assert!(!tab.rest().await.unsaid);
}

#[tokio::test(start_paused = true)]
async fn the_tree_shown_again_is_whole_at_once() {
    let fake = cluster();
    replica_set(&fake, "a", "web-1", "web", 1, 1);
    pod(&fake, "a", "web-1-a", "web-1", "Running");
    let mut tab = Tab::open(fake, vec![says("one", "Widget", &[DEPLOYMENT, SECRET])]);
    // As the side bar follows it.
    let discovery = tab
        .followers
        .get("kind-test", async { watch::channel(None).1 })
        .await;
    let _followed = discovery.follow();
    let whole = tab.rest().await;
    assert_eq!(whole.owned.len(), 4);

    let away = ObjectParts {
        overview: true,
        tree: false,
        ..TREE
    };
    tab.opened.set_parts(away);
    assert_eq!(tab.next(Duration::from_secs(5)).await, None);
    tab.opened.set_parts(TREE);
    assert_eq!(tab.next(Duration::from_secs(5)).await, Some(whole));
}

#[tokio::test(start_paused = true)]
async fn the_tree_is_walked_only_when_what_it_reads_moved_and_sent_only_when_it_is_another() {
    let mut tab = Tab::open(
        cluster(),
        vec![says("one", "Widget", &[DEPLOYMENT, SECRET])],
    );
    tab.rest().await;
    let walks = WALKS.get();
    put(&tab.fake, "apps", "statefulsets", Some("a"), "apart", "w");
    sleep(Duration::from_secs(5)).await;
    assert_eq!(WALKS.get(), walks);

    put(&tab.fake, "", "secrets", Some("a"), "apart", "another");
    assert_eq!(tab.next(Duration::from_secs(5)).await, None);
    assert!(WALKS.get() > walks);

    let walks = WALKS.get();
    put(&tab.fake, "", "secrets", Some("a"), "more", "w");
    tab.until(|tree| tree.owned.len() == 3, |_| true).await;
    assert!(WALKS.get() > walks);
}

#[tokio::test(start_paused = true)]
async fn a_kind_nothing_says_anything_of_asks_no_discovery() {
    let mut tab = Tab::open(cluster(), Vec::new());
    let tree = tab.listed().await;
    assert_eq!(owned(&tree), []);
    assert_eq!(tab.asked("/apis"), 0);
}
