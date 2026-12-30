//! What the plans of a delete and a scale list of what an object owns where
//! an extension says what its kind owns, over a core.

use std::path::Path;

use serde_json::{Value, json};
use twigo_cache::fake::Group;
use twigo_ipc::{Environment, Gvr, Plan, PlanRequest, ResourceRef};

use crate::Core;
use crate::testing::{self, Cluster, Script, TestCore};
use crate::windows::Windows;

const KINDS: &str = "\
- group: example.com
  kind: Widget
  resource: widgets
  versions: [v1]
  owns:
    - { group: apps, kind: Deployment }
    - { group: \"\", kind: Secret }
- group: example.com
  kind: Fleet
  resource: fleets
  versions: [v1]
  owns:
    - { group: apps, kind: Deployment }";

fn install(data: &Path) {
    let folder = data.join("settings/extensions/widgets");
    std::fs::create_dir_all(&folder).unwrap();
    let file = twigo_extension::testing::file("Widgets", KINDS);
    std::fs::write(folder.join("extension.yaml"), file).unwrap();
}

fn object(kind: &str, namespace: Option<&str>, name: &str, owners: &[&str]) -> Value {
    let api_version = match kind {
        "Secret" | "Pod" => "v1",
        "Deployment" | "ReplicaSet" => "apps/v1",
        _ => "example.com/v1",
    };
    let owners: Vec<Value> = owners
        .iter()
        .map(|owner| json!({ "apiVersion": "v1", "kind": "Owner", "name": owner, "uid": format!("uid-{owner}") }))
        .collect();
    let mut object = json!({
        "apiVersion": api_version,
        "kind": kind,
        "metadata": { "name": name, "uid": format!("uid-{name}"), "ownerReferences": owners },
    });
    if let Some(namespace) = namespace {
        object["metadata"]["namespace"] = json!(namespace);
    }
    object
}

fn cluster() -> Cluster {
    let cluster = Cluster::default();
    cluster.fake.state().served.insert(
        "example.com".to_owned(),
        Group {
            version: "v1".to_owned(),
            stale: false,
            resources: vec![
                ("widgets".to_owned(), "Widget".to_owned(), true),
                ("fleets".to_owned(), "Fleet".to_owned(), false),
            ],
            verbs: vec!["get", "list", "watch"],
        },
    );
    for (group, resource, kind, name, owners) in [
        ("example.com", "widgets", "Widget", "w", &[][..]),
        ("apps", "deployments", "Deployment", "web", &["w"]),
        ("apps", "replicasets", "ReplicaSet", "web-1", &["web"]),
        ("", "pods", "Pod", "web-1-x", &["web-1"]),
        ("", "secrets", "Secret", "key", &["w"]),
        ("", "secrets", "Secret", "shared", &["w", "keeper"]),
    ] {
        let object = object(kind, Some("a"), name, owners);
        cluster.fake.put(group, resource, Some("a"), object);
    }
    cluster
}

fn target(group: &str, resource: &str, namespace: Option<&str>, name: &str) -> ResourceRef {
    ResourceRef {
        gvr: Gvr {
            group: group.to_owned(),
            version: "v1".to_owned(),
            resource: resource.to_owned(),
        },
        namespaced: namespace.is_some(),
        namespace: namespace.map(str::to_owned),
        name: name.to_owned(),
    }
}

fn widget() -> ResourceRef {
    target("example.com", "widgets", Some("a"), "w")
}

async fn command_plan(core: &Core, windows: &Windows, target: ResourceRef) -> Plan {
    core.policy
        .set_environment("kind-a", Some(Environment::Local))
        .unwrap();
    let space = core.state.open_space("kind-a").id;
    let request = PlanRequest::Delete {
        space,
        targets: vec![target],
    };
    core.command_plan(&windows.open("main"), request)
        .await
        .unwrap()
}

async fn delete(cluster: &Cluster, target: ResourceRef) -> Plan {
    let data = tempfile::tempdir().unwrap();
    install(data.path());
    let (core, windows) = cluster
        .core(&testing::kubeconfig(&[], None), data.path())
        .await;
    command_plan(&core, &windows, target).await
}

fn going(plan: &Plan) -> Vec<(&str, Option<&str>, &str)> {
    let mut going: Vec<_> = plan
        .affected
        .iter()
        .filter(|affected| affected.title == "With it go")
        .flat_map(|affected| &affected.objects)
        .map(|object| {
            (
                object.kind.as_str(),
                object.namespace.as_deref(),
                object.name.as_str(),
            )
        })
        .collect();
    going.sort_unstable();
    going
}

const DEPLOYMENT: [(&str, Option<&str>, &str); 3] = [
    ("Deployment", Some("a"), "web"),
    ("Pod", Some("a"), "web-1-x"),
    ("ReplicaSet", Some("a"), "web-1"),
];

#[tokio::test]
async fn a_delete_lists_what_goes_with_a_custom_resource_at_every_depth() {
    let plan = delete(&cluster(), widget()).await;
    let [deployment, pod, replica_set] = DEPLOYMENT;
    let secret = ("Secret", Some("a"), "key");
    assert_eq!(going(&plan), [deployment, pod, replica_set, secret]);
    assert_eq!(plan.consequences, Vec::<String>::new());
}

#[tokio::test]
async fn a_refused_kind_is_said_to_be_unknown_beside_what_goes() {
    let cluster = cluster();
    cluster
        .fake
        .state()
        .forbidden
        .insert("/api/v1/namespaces/a/secrets".to_owned());
    let plan = delete(&cluster, widget()).await;
    assert_eq!(going(&plan), DEPLOYMENT);
    assert_eq!(
        plan.consequences,
        ["Twigo cannot list secrets in a, so it cannot say which go with it."]
    );
}

#[tokio::test]
async fn discovery_that_cannot_be_read_says_which_kinds_are_unknown() {
    let cluster = cluster();
    cluster.fake.state().forbidden.insert("/apis".to_owned());
    let plan = delete(&cluster, widget()).await;
    assert_eq!(going(&plan), []);
    assert_eq!(
        plan.consequences,
        [
            "Twigo cannot read what the cluster serves, so it cannot say which deployments and secrets go with it."
        ]
    );
}

#[tokio::test]
async fn a_kind_of_which_no_extension_says_what_it_owns_goes_with_a_warning() {
    let cluster = cluster();
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = cluster
        .core(&testing::kubeconfig(&[], None), data.path())
        .await;
    let plan = command_plan(&core, &windows, widget()).await;
    assert_eq!(going(&plan), []);
    assert_eq!(
        plan.consequences,
        ["No extension says what widgets own, so Twigo cannot say what goes with it."]
    );
}

#[tokio::test]
async fn discovery_is_not_read_where_no_extension_says_anything() {
    let cluster = cluster();
    let data = tempfile::tempdir().unwrap();
    install(data.path());
    let (core, windows) = cluster
        .core(&testing::kubeconfig(&[], None), data.path())
        .await;
    cluster.sent();
    let deployment = target("apps", "deployments", Some("a"), "web");
    let plan = command_plan(&core, &windows, deployment).await;
    let [_, pod, replica_set] = DEPLOYMENT;
    assert_eq!(going(&plan), [pod, replica_set]);
    let sent = cluster.sent();
    assert!(
        !sent
            .iter()
            .any(|request| request == "/api" || request == "/apis"),
        "{sent:?}"
    );
}

#[tokio::test]
async fn a_cluster_scoped_object_takes_what_it_owns_in_every_namespace() {
    let cluster = cluster();
    let fleet = object("Fleet", None, "all", &[]);
    cluster.fake.put("example.com", "fleets", None, fleet);
    let away = object("Deployment", Some("b"), "away", &["all"]);
    cluster.fake.put("apps", "deployments", Some("b"), away);
    let plan = delete(&cluster, target("example.com", "fleets", None, "all")).await;
    assert_eq!(going(&plan), [("Deployment", Some("b"), "away")]);
}

/// The plan of a scale to zero of `target`, and the lines the server saw,
/// which answers `answers` and refuses any other.
async fn emptied(target: ResourceRef, answers: Vec<(&'static str, Value)>) -> (Plan, Vec<String>) {
    let server = Script::new(move |line, _| {
        let found = answers.iter().find(|(asked, _)| *asked == line);
        let status = |code: u16| json!({ "kind": "Status", "apiVersion": "v1", "code": code });
        found.map_or_else(
            || (403, status(403).to_string()),
            |(_, answer)| (200, answer.to_string()),
        )
    });
    let data = tempfile::tempdir().unwrap();
    install(data.path());
    let (core, windows) = TestCore::new(data.path())
        .kubeconfig(&testing::kubeconfig(&[], None))
        .mark("kind-a", Environment::Local)
        .serving(server.pipe())
        .started()
        .await;
    let space = core.state.open_space("kind-a").id;
    let request = PlanRequest::Scale {
        space,
        target,
        replicas: 0,
    };
    let plan = core
        .command_plan(&windows.open("main"), request)
        .await
        .unwrap();
    let asked = server.seen().into_iter().map(|(line, _)| line).collect();
    (plan, asked)
}

fn scale() -> Value {
    json!({
        "apiVersion": "autoscaling/v1",
        "kind": "Scale",
        "metadata": { "name": "w", "namespace": "a" },
        "spec": { "replicas": 2 },
    })
}

#[tokio::test]
async fn a_scale_to_zero_names_no_more_than_what_the_core_s_controllers_make() {
    const WIDGET: &str = "GET /apis/example.com/v1/namespaces/a/widgets/w";
    const SCALE: &str = "GET /apis/example.com/v1/namespaces/a/widgets/w/scale";
    let itself = object("Widget", Some("a"), "w", &[]);
    let (plan, asked) = emptied(widget(), vec![(WIDGET, itself), (SCALE, scale())]).await;
    assert_eq!(
        plan.consequences,
        ["Its pods go, and none take their place."]
    );
    assert_eq!(plan.affected, []);
    assert_eq!(asked, [WIDGET, SCALE]);
}

#[tokio::test]
async fn a_scale_to_zero_reads_only_what_leads_to_its_pods() {
    const SET: &str = "GET /apis/apps/v1/namespaces/a/statefulsets/w";
    const SCALE: &str = "GET /apis/apps/v1/namespaces/a/statefulsets/w/scale";
    const PODS: &str = "GET /api/v1/namespaces/a/pods?limit=500";
    let mut itself = object("StatefulSet", Some("a"), "w", &[]);
    itself["apiVersion"] = json!("apps/v1");
    let pods = json!({
        "metadata": {},
        "items": [object("Pod", Some("a"), "w-0", &["w"]), object("Pod", Some("a"), "x", &["y"])],
    });
    let (plan, asked) = emptied(
        target("apps", "statefulsets", Some("a"), "w"),
        vec![(SET, itself), (SCALE, scale()), (PODS, pods)],
    )
    .await;
    assert_eq!(
        plan.consequences,
        ["Its pods go, and none take their place."]
    );
    let [affected] = &plan.affected[..] else {
        panic!("{:?}", plan.affected);
    };
    let names: Vec<&str> = affected.objects.iter().map(|pod| &*pod.name).collect();
    assert_eq!(names, ["w-0"]);
    assert_eq!(asked, [SET, SCALE, PODS]);
}
