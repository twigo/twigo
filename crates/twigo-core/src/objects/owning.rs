//! What an open object lists as its own where extensions say what its kind
//! owns, over the fake API server and its discovery.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, timeout_at};
use twigo_cache::discovery::Followers;
use twigo_cache::fake::{Fake, Group};
use twigo_extension::{Extension, Extensions};
use twigo_kinds::Resource;
use twigo_kube::client::{Budgets, Clients};
use twigo_kube::discovery::Cache;

use super::*;

const RELATED: ObjectParts = ObjectParts {
    overview: false,
    manifest: false,
    events: false,
    related: true,
    usage: false,
    history: false,
};
const WIDGET: (&str, &str) = ("example.com", "widgets");
const DEPLOYMENT: &str = "- { group: apps, kind: Deployment }";
const SECRET: &str = "- { group: \"\", kind: Secret }";
const GADGET: &str = "- { group: example.com, kind: Gadget }";

fn says(name: &str, kind: &str, owns: &[&str]) -> Arc<Extension> {
    let resource = format!("{}s", kind.to_lowercase());
    let owns: String = owns.iter().map(|owned| format!("\n    {owned}")).collect();
    let kinds = format!(
        "- group: example.com\n  kind: {kind}\n  resource: {resource}\n  versions: [v1]\n  owns:{owns}"
    );
    twigo_extension::testing::extension(name, name, &kinds)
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
    let api_version = if group.is_empty() {
        "v1".to_owned()
    } else {
        format!("{group}/v1")
    };
    let owners = match owner {
        "" => json!([]),
        owner => json!([{
            "apiVersion": "example.com/v1",
            "kind": "Widget",
            "name": owner,
            "uid": format!("uid-{owner}"),
            "controller": true,
        }]),
    };
    let mut object = json!({
        "apiVersion": api_version,
        "kind": kind_of(resource),
        "metadata": { "name": name, "uid": format!("uid-{name}"), "ownerReferences": owners },
    });
    if let Some(namespace) = namespace {
        object["metadata"]["namespace"] = json!(namespace);
    }
    fake.put(group, resource, namespace, object);
}

fn kind_of(resource: &str) -> &'static str {
    match resource {
        "widgets" => "Widget",
        "fleets" => "Fleet",
        "gadgets" => "Gadget",
        "deployments" => "Deployment",
        "statefulsets" => "StatefulSet",
        "controllerrevisions" => "ControllerRevision",
        "pods" => "Pod",
        "secrets" => "Secret",
        other => panic!("no kind of {other}"),
    }
}

fn cluster() -> Fake {
    let fake = Fake::default();
    serve(&fake, "", &[("secrets", "Secret", true)]);
    serve(&fake, "apps", &[("deployments", "Deployment", true)]);
    serve(
        &fake,
        "example.com",
        &[("widgets", "Widget", true), ("fleets", "Fleet", false)],
    );
    put(&fake, "example.com", "widgets", Some("a"), "w", "");
    put(&fake, "apps", "deployments", Some("a"), "web", "w");
    put(&fake, "", "secrets", Some("a"), "key", "w");
    put(&fake, "", "secrets", Some("a"), "other", "");
    fake
}

struct Tab {
    fake: Fake,
    _clients: Arc<Clients>,
    _cache: tempfile::TempDir,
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
        let (sender, batches) = mpsc::unbounded_channel();
        let opened = Opened::spawn(
            hub,
            Target {
                context: "kind-test".to_owned(),
                namespace: namespace.map(str::to_owned),
            },
            object,
            RELATED,
            None,
            Lent {
                extensions: set.subscribe(),
                discovery: Box::new(move || {
                    let followers = Arc::clone(&followers);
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
            _clients: clients,
            _cache: cache,
            set,
            opened,
            batches,
        }
    }

    fn take(&self, extensions: Vec<Arc<Extension>>) {
        self.set.send_replace(Arc::new(Extensions::new(extensions)));
    }

    async fn next(&mut self, wait: Duration) -> Option<Related> {
        let until = Instant::now() + wait;
        loop {
            let batch = timeout_at(until, self.batches.recv()).await.ok()?;
            let batch = batch.expect("the page runs");
            self.opened.ack(batch.seq);
            if batch.related.is_some() {
                return batch.related;
            }
        }
    }

    async fn until(
        &mut self,
        holds: impl Fn(&Related) -> bool,
        meanwhile: impl Fn(&Related) -> bool,
    ) -> Related {
        let mut last = None;
        while let Some(related) = self.next(Duration::from_secs(30)).await {
            if holds(&related) {
                return related;
            }
            assert!(meanwhile(&related), "{related:#?}");
            last = Some(related);
        }
        panic!("the page stays {last:#?}")
    }

    async fn listed(&mut self) -> Related {
        self.until(|related| related.listed, |_| true).await
    }

    fn asked(&self, path: &str) -> usize {
        let requests = &self.fake.state().requests;
        requests
            .iter()
            .filter(|(_, request)| request.split('?').next() == Some(path))
            .count()
    }
}

fn owned(related: &Related) -> Vec<(&str, Option<&str>, &str)> {
    related
        .owned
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

fn unread(related: &Related) -> Vec<(&str, &str, ErrorCode)> {
    related
        .unavailable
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
    let related = tab.listed().await;
    assert_eq!(owned(&related), [WEB, KEY]);
    assert_eq!(unread(&related), []);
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
    let related = tab.listed().await;
    assert_eq!(
        owned(&related),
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
    let related = tab.listed().await;
    assert_eq!(owned(&related), [WEB]);
    assert_eq!(
        unread(&related),
        [("", "Secret", ErrorCode::ServerForbidden)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_kind_the_cluster_does_not_serve_or_no_namespaced_object_can_own_is_passed_over() {
    let owns = [DEPLOYMENT, GADGET, "- { group: example.com, kind: Fleet }"];
    let mut tab = Tab::open(cluster(), vec![says("one", "Widget", &owns)]);
    let related = tab.listed().await;
    assert_eq!(owned(&related), [WEB]);
    assert_eq!(unread(&related), []);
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
    let keeps = |related: &Related| owned(related).contains(&away);

    tab.take(vec![
        Arc::clone(&deployments),
        says("two", "Fleet", &[SECRET]),
    ]);
    tab.until(
        |related| owned(related) == [away, far] && related.listed,
        keeps,
    )
    .await;
    tab.take(vec![deployments]);
    tab.until(|related| owned(related) == [away] && related.listed, keeps)
        .await;
    assert_eq!(tab.asked("/apis/apps/v1/deployments"), 1);

    tab.take(Vec::new());
    tab.until(
        |related| owned(related).is_empty() && related.listed,
        |_| true,
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_kind_that_the_cluster_comes_to_serve_is_read() {
    let mut tab = Tab::open(cluster(), vec![says("one", "Widget", &[GADGET])]);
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
    tab.until(
        |related| owned(related) == [("Gadget", Some("a"), "g")],
        |_| true,
    )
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
    let related = tab.listed().await;
    assert_eq!(owned(&related), []);
    assert_eq!(
        unread(&related),
        [
            ("apps", "Deployment", ErrorCode::ServerForbidden),
            ("", "Secret", ErrorCode::ServerForbidden),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_cluster_scoped_object_lists_what_it_owns_in_any_namespace() {
    let fake = cluster();
    put(&fake, "example.com", "fleets", None, "all", "");
    put(&fake, "apps", "deployments", Some("b"), "away", "all");
    let mut tab = Tab::of(
        fake,
        ("example.com", "fleets"),
        None,
        "all",
        vec![says("one", "Fleet", &[DEPLOYMENT])],
    );
    let related = tab.listed().await;
    assert_eq!(owned(&related), [("Deployment", Some("b"), "away")]);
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
    let related = tab.listed().await;
    assert_eq!(owned(&related), [("Deployment", Some("a"), "near")]);
    assert_eq!(
        unread(&related),
        [("apps", "Deployment", ErrorCode::ServerForbidden)]
    );
    let message = &related.unavailable[0].error.message;
    assert!(message.contains("deployments in 2 namespaces"), "{message}");
}

#[tokio::test(start_paused = true)]
async fn a_kind_nothing_says_anything_of_asks_no_discovery() {
    let mut tab = Tab::open(cluster(), Vec::new());
    let related = tab.listed().await;
    assert_eq!(owned(&related), []);
    assert_eq!(tab.asked("/apis"), 0);
}
