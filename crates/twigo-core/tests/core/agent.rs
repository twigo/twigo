//! An MCP client's reads over the cache's fake API server, which notes
//! every request it sees: what a grant does not cover is proven refused by
//! what the server did not see.
//!
//! cargo test -p twigo-core --test core agent::

use std::io::Write;
use std::ops::Deref;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use bytes::Bytes;
use flate2::Compression;
use flate2::write::GzEncoder;
use http::StatusCode;
use serde_json::{Map, Value, json};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::dynamic_filter_fn;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use twigo_cache::fake::Group;
use twigo_core::testing::{self, audited, typed};
use twigo_core::{Agent, Started, Windows};
use twigo_ipc::mcp::{
    AccessArgs, AccessCheck, AccessResult, Answer, CHECKS, ContextsArgs, ContextsResult,
    DescribeArgs, DescribeResult, EventsArgs, EventsResult, FIELD, FIELDS, FILTER, GetArgs,
    GetResult, ListArgs, ListResult, LogBound, LogsArgs, LogsResult, NAME, NAMESPACE, NAMESPACES,
    OpenArgs, OpenResult, OpenView, REQUIREMENTS, Regarding, SELECTOR, SchemaArgs, SchemaResult,
    TIME, Truncated,
};
use twigo_ipc::{
    Ack, AgentEvent, BlockReason, Environment, ErrorCode, FirstRows, Gvr, IpcError, ListQuery,
    Namespaces, ObjectParts, ObjectQuery, OpenObject, PlanRequest, ResourceRef, SetWindow,
    ViewState,
};
use twigo_policy::{ClientId, ClusterDigest, Steward};

use crate::Plugin;

const WAIT: Duration = Duration::from_secs(5);

struct Cluster {
    cluster: testing::Cluster,
    plugin: Plugin,
}

impl Deref for Cluster {
    type Target = testing::Cluster;

    fn deref(&self) -> &testing::Cluster {
        &self.cluster
    }
}

impl Cluster {
    fn new() -> Self {
        Self {
            cluster: testing::Cluster::default(),
            plugin: Plugin::new(r#"{"token":"t"}"#),
        }
    }

    fn kubeconfig(&self) -> String {
        testing::kubeconfig(&[], Some(&self.plugin.path()))
    }

    async fn core(&self, data: &Path) -> (Started, Windows) {
        self.cluster.core(&self.kubeconfig(), data).await
    }

    fn pod(&self, namespace: &str, name: &str) {
        self.fake.add("pods", Some(namespace), name);
    }

    /// Serves a Flux `HelmRelease`, an Argo CD `Application`, a
    /// helm-controller `HelmChart` and `HelmChartConfig`, a Fleet
    /// `BundleDeployment` and `Bundle` and an unknown controller's `Widget`
    /// in `a`, and a Crossplane `Release`, which lives in no namespace, each
    /// holding `value` in its Helm values, the `Bundle` in its chart's
    /// values file, and in its last-applied annotation.
    fn gitops(&self, value: &str) {
        for (group, version, resources) in [
            (
                "helm.crossplane.io",
                "v1beta1",
                &[("releases", "Release", false)][..],
            ),
            (
                "fleet.cattle.io",
                "v1alpha1",
                &[
                    ("bundledeployments", "BundleDeployment", true),
                    ("bundles", "Bundle", true),
                ],
            ),
            ("example.com", "v1", &[("widgets", "Widget", true)]),
        ] {
            self.fake.state().served.insert(
                group.to_owned(),
                Group {
                    version: version.to_owned(),
                    stale: false,
                    resources: resources
                        .iter()
                        .map(|&(resource, kind, namespaced)| {
                            (resource.to_owned(), kind.to_owned(), namespaced)
                        })
                        .collect(),
                    verbs: vec!["get", "list", "watch"],
                },
            );
        }
        let applied = |values: Value| json!({"spec": {"values": values}}).to_string();
        let flux = json!({
            "apiVersion": "helm.toolkit.fluxcd.io/v2",
            "kind": "HelmRelease",
            "metadata": {
                "name": "db",
                "namespace": "a",
                "uid": "db-flux-uid",
                "annotations": {"kubectl.kubernetes.io/last-applied-configuration": applied(json!({"password": value}))},
            },
            "spec": {
                "chart": {"spec": {"chart": "db", "version": "1.0.0"}},
                "values": {"auth": {"password": value, "port": 5432, "tls": true}},
            },
        });
        let argo = json!({
            "apiVersion": "argoproj.io/v1alpha1",
            "kind": "Application",
            "metadata": {
                "name": "db",
                "namespace": "a",
                "uid": "db-argo-uid",
                "annotations": {"kubectl.kubernetes.io/last-applied-configuration": applied(json!(value))},
            },
            "spec": {
                "project": "default",
                "sources": [{
                    "repoURL": "https://charts.example.com",
                    "chart": "db",
                    "helm": {
                        "values": format!("password: {value}\n"),
                        "valuesObject": {"password": value},
                        "parameters": [{"name": "auth.password", "value": value}],
                    },
                }],
            },
            "status": {"sync": {"comparedTo": {"source": {"helm": {"valuesObject": {"password": value}}}}}},
        });
        let chart = json!({
            "apiVersion": "helm.cattle.io/v1",
            "kind": "HelmChart",
            "metadata": {
                "name": "db",
                "namespace": "a",
                "uid": "db-chart-uid",
                "annotations": {"kubectl.kubernetes.io/last-applied-configuration": applied(json!(value))},
            },
            "spec": {
                "chart": "db",
                "valuesContent": format!("password: {value}\n"),
                "set": {"auth.password": value, "replicas": 2},
            },
        });
        let config = json!({
            "apiVersion": "helm.cattle.io/v1",
            "kind": "HelmChartConfig",
            "metadata": {
                "name": "db",
                "namespace": "a",
                "uid": "db-config-uid",
                "annotations": {"kubectl.kubernetes.io/last-applied-configuration": applied(json!(value))},
            },
            "spec": {"valuesContent": format!("password: {value}\n")},
        });
        let crossplane = json!({
            "apiVersion": "helm.crossplane.io/v1beta1",
            "kind": "Release",
            "metadata": {
                "name": "db",
                "uid": "db-crossplane-uid",
                "annotations": {"kubectl.kubernetes.io/last-applied-configuration": applied(json!(value))},
            },
            "spec": {"forProvider": {
                "chart": {"name": "db", "version": "1.0.0"},
                "namespace": "a",
                "values": {"auth": {"password": value}},
                "set": [{"name": "auth.password", "value": value}],
            }},
        });
        let fleet = json!({
            "apiVersion": "fleet.cattle.io/v1alpha1",
            "kind": "BundleDeployment",
            "metadata": {
                "name": "db",
                "namespace": "a",
                "uid": "db-fleet-uid",
                "annotations": {"kubectl.kubernetes.io/last-applied-configuration": applied(json!(value))},
            },
            "spec": {
                "options": {"helm": {"chart": "db", "values": {"password": value}}},
                "stagedOptions": {"helm": {"chart": "db", "values": {"password": value}}},
            },
        });
        let bundle = json!({
            "apiVersion": "fleet.cattle.io/v1alpha1",
            "kind": "Bundle",
            "metadata": {
                "name": "db",
                "namespace": "a",
                "uid": "db-bundle-uid",
                "annotations": {"kubectl.kubernetes.io/last-applied-configuration": applied(json!(value))},
            },
            "spec": {
                "helm": {"chart": "chart"},
                "resources": [
                    {"name": "chart/Chart.yaml", "content": "apiVersion: v2\nname: db\nversion: 1.0.0\n"},
                    {"name": "chart/values.yaml", "content": format!("password: {value}\n")},
                ],
            },
        });
        let widget = json!({
            "apiVersion": "example.com/v1",
            "kind": "Widget",
            "metadata": {
                "name": "db",
                "namespace": "a",
                "uid": "db-widget-uid",
                "annotations": {"kubectl.kubernetes.io/last-applied-configuration": applied(json!(value))},
            },
            "spec": {"size": 3, "values": {"password": value}},
        });
        for (group, resource, namespace, object) in [
            ("helm.toolkit.fluxcd.io", "helmreleases", Some("a"), flux),
            ("argoproj.io", "applications", Some("a"), argo),
            ("helm.cattle.io", "helmcharts", Some("a"), chart),
            ("helm.cattle.io", "helmchartconfigs", Some("a"), config),
            ("helm.crossplane.io", "releases", None, crossplane),
            ("fleet.cattle.io", "bundledeployments", Some("a"), fleet),
            ("fleet.cattle.io", "bundles", Some("a"), bundle),
            ("example.com", "widgets", Some("a"), widget),
        ] {
            self.fake.put(group, resource, namespace, object);
        }
    }

    /// Serves a Crossplane provider-kubernetes `Object`, which lives in no
    /// namespace, whose manifest is a Secret, and an unknown controller's
    /// `Gadget` in `a` that holds one deeper, each Secret holding `value`.
    /// A Deployment and a StatefulSet whose revisions hold `copy` in their
    /// templates and in an annotation that copies an object, each revision
    /// saying why it was made.
    fn revisions(&self, copy: &Value) {
        self.fake
            .state()
            .served
            .get_mut("apps")
            .expect("apps is served")
            .resources
            .extend(
                [
                    ("statefulsets", "StatefulSet"),
                    ("controllerrevisions", "ControllerRevision"),
                ]
                .map(|(resource, kind)| (resource.to_owned(), kind.to_owned(), true)),
            );
        let template = |app: &str| {
            json!({
                "metadata": { "labels": { "app": app } },
                "spec": { "containers": [{ "name": "app", "image": format!("{app}:1") }] },
            })
        };
        let mut held = template("db");
        held["spec"] = copy["spec"].clone();
        let revision = |kind: &str, name: &str, owner: (&str, &str)| {
            json!({
                "apiVersion": "apps/v1",
                "kind": kind,
                "metadata": {
                    "name": name,
                    "namespace": "a",
                    "uid": format!("{name}-uid"),
                    "creationTimestamp": "2026-12-01T10:00:00Z",
                    "labels": { "app": owner.1 },
                    "annotations": {
                        "deployment.kubernetes.io/revision": "1",
                        "kubernetes.io/change-cause": "first",
                        "kapp.k14s.io/original": copy.to_string(),
                    },
                    "ownerReferences": [{
                        "apiVersion": "apps/v1",
                        "kind": owner.0,
                        "name": owner.1,
                        "uid": format!("{}-uid", owner.1),
                        "controller": true,
                    }],
                },
            })
        };
        let workload = |kind: &str, app: &str| {
            json!({
                "apiVersion": "apps/v1",
                "kind": kind,
                "metadata": {
                    "name": app,
                    "namespace": "a",
                    "uid": format!("{app}-uid"),
                    "annotations": { "kapp.k14s.io/original": copy.to_string() },
                },
                "spec": {
                    "selector": { "matchLabels": { "app": app } },
                    "template": template(app),
                },
            })
        };
        self.fake.put(
            "apps",
            "deployments",
            Some("a"),
            workload("Deployment", "web"),
        );
        let mut replica_set = revision("ReplicaSet", "web-1", ("Deployment", "web"));
        replica_set["spec"] = json!({ "template": held.clone() });
        self.fake.put("apps", "replicasets", Some("a"), replica_set);
        self.fake.put(
            "apps",
            "statefulsets",
            Some("a"),
            workload("StatefulSet", "db"),
        );
        let mut stored = revision("ControllerRevision", "db-1", ("StatefulSet", "db"));
        stored["revision"] = json!(1);
        held["$patch"] = json!("replace");
        stored["data"] = json!({ "spec": { "template": held } });
        self.fake
            .put("apps", "controllerrevisions", Some("a"), stored);
    }

    fn embedded(&self, value: &str) {
        for (group, version, resource, kind, namespaced) in [
            (
                "kubernetes.crossplane.io",
                "v1alpha2",
                "objects",
                "Object",
                false,
            ),
            ("example.net", "v1", "gadgets", "Gadget", true),
        ] {
            self.fake.state().served.insert(
                group.to_owned(),
                Group {
                    version: version.to_owned(),
                    stale: false,
                    resources: vec![(resource.to_owned(), kind.to_owned(), namespaced)],
                    verbs: vec!["get", "list", "watch"],
                },
            );
        }
        let secret = json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {"name": "db", "namespace": "a", "annotations": {"note": value}},
            "data": {"password": STANDARD.encode(value)},
            "stringData": {"token": value},
        });
        let object = json!({
            "apiVersion": "kubernetes.crossplane.io/v1alpha2",
            "kind": "Object",
            "metadata": {"name": "db", "uid": "db-object-uid"},
            "spec": {"forProvider": {"manifest": secret}},
            "status": {"atProvider": {"manifest": secret}},
        });
        let gadget = json!({
            "apiVersion": "example.net/v1",
            "kind": "Gadget",
            "metadata": {"name": "db", "namespace": "a", "uid": "db-gadget-uid"},
            "spec": {"parts": [{"name": "db", "template": secret}]},
        });
        self.fake
            .put("kubernetes.crossplane.io", "objects", None, object);
        self.fake.put("example.net", "gadgets", Some("a"), gadget);
    }
}

/// A Secret Helm keeps `release`'s revision in: its JSON gzipped, in
/// Helm's base64 and the API's, or `payload` in its place.
fn release_secret(release: &Value, payload: Option<&str>) -> Value {
    let (namespace, name) = (&release["namespace"], release["name"].as_str().unwrap());
    let version = release["version"].as_u64().unwrap();
    let helm = match payload {
        Some(payload) => payload.to_owned(),
        None => {
            let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
            gzip.write_all(&serde_json::to_vec(release).unwrap())
                .unwrap();
            STANDARD.encode(gzip.finish().unwrap())
        }
    };
    json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "type": "helm.sh/release.v1",
        "metadata": {
            "name": format!("sh.helm.release.v1.{name}.v{version}"),
            "namespace": namespace,
            "uid": format!("{name}-{version}-uid"),
            "labels": {"owner": "helm", "name": name, "version": version.to_string(), "status": release["info"]["status"]},
        },
        "data": {"release": STANDARD.encode(helm)},
    })
}

/// A revision of a release of the chart `demo`, whose values a Secret of
/// its manifest and its notes print.
fn release(namespace: &str, name: &str, version: u32, status: &str) -> Value {
    json!({
        "name": name,
        "namespace": namespace,
        "version": version,
        "info": {
            "last_deployed": format!("2026-11-{version:02}T10:00:00Z"),
            "status": status,
            "notes": "Sign in as admin-user with hunter22.",
        },
        "chart": {"metadata": {"name": "demo", "version": format!("1.{version}.0"), "appVersion": "2.0"}},
        "config": {"password": "hunter22", "user": "admin-user", "replicas": 2, "debug": false},
        "manifest": concat!(
            "---\n# Source: demo/templates/secret.yaml\napiVersion: v1\nkind: Secret\nmetadata:\n  name: db\nstringData:\n  password: hunter22\n",
            "---\n# Source: demo/templates/settings.yaml\napiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: settings\ndata:\n  user: admin-user\n",
            "---\n# Source: demo/templates/elsewhere.yaml\napiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: elsewhere\n  namespace: b\ndata:\n  user: admin-user\n",
            "---\n# Source: demo/templates/namespace.yaml\napiVersion: v1\nkind: Namespace\nmetadata:\n  name: demo-admin-user\n",
        ),
    })
}

/// Whether [`Written`] keeps the events of the process.
static RECORDING: AtomicBool = AtomicBool::new(false);
/// What the process logged while [`RECORDING`], one JSON line an event.
static WRITTEN: Mutex<Vec<u8>> = Mutex::new(Vec::new());

struct Written;

impl std::io::Write for Written {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        WRITTEN.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Starts keeping every event of every thread at `trace`, the `log`
/// crate's records among them, with the fields of their spans, until the
/// returned lines are taken.
fn record_every_event() {
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| {
        tracing_subscriber::registry()
            .with(
                tracing_subscriber::fmt::layer()
                    .json()
                    .with_writer(|| Written)
                    .with_filter(dynamic_filter_fn(|_, _| RECORDING.load(Ordering::SeqCst))),
            )
            .try_init()
            .expect("nothing else in this binary sets a subscriber");
    });
    WRITTEN.lock().unwrap().clear();
    RECORDING.store(true, Ordering::SeqCst);
}

/// The lines [`record_every_event`] kept, which it stops keeping.
fn recorded() -> String {
    RECORDING.store(false, Ordering::SeqCst);
    String::from_utf8(std::mem::take(&mut *WRITTEN.lock().unwrap())).unwrap()
}

/// A client's reads in a session, each result read as its type.
struct Typed(Agent);

impl Deref for Typed {
    type Target = Agent;

    fn deref(&self) -> &Agent {
        &self.0
    }
}

impl Typed {
    async fn contexts(&self, args: ContextsArgs) -> Result<ContextsResult, IpcError> {
        typed(self.0.contexts(args).await)
    }

    async fn list(&self, args: ListArgs) -> Result<ListResult, IpcError> {
        typed(self.0.list(args).await)
    }

    async fn get(&self, args: GetArgs) -> Result<GetResult, IpcError> {
        typed(self.0.get(args).await)
    }

    async fn describe(&self, args: DescribeArgs) -> Result<DescribeResult, IpcError> {
        typed(self.0.describe(args).await)
    }

    async fn events(&self, args: EventsArgs) -> Result<EventsResult, IpcError> {
        typed(self.0.events(args).await)
    }

    async fn logs(&self, args: LogsArgs) -> Result<LogsResult, IpcError> {
        typed(self.0.logs(args).await)
    }

    async fn open(&self, args: OpenArgs) -> Result<OpenResult, IpcError> {
        typed(self.0.open(args).await)
    }

    async fn schema(&self, args: SchemaArgs) -> Result<SchemaResult, IpcError> {
        typed(self.0.schema(args).await)
    }

    async fn access(&self, args: AccessArgs) -> Result<AccessResult, IpcError> {
        typed(self.0.access(args).await)
    }
}

fn agent(core: &Started, client: ClientId, session: u64) -> Typed {
    Typed(core.agent(client, session))
}

fn steward(core: &Started) -> Steward {
    Steward::of(core.policy())
}

fn audited_by(dir: &Path, event: &str, client: ClientId) -> Vec<Value> {
    audited(dir, event)
        .into_iter()
        .filter(|line| line["client"] == json!(client))
        .collect()
}

fn only(namespaces: &[&str]) -> Namespaces {
    Namespaces::Only(namespaces.iter().map(|&n| n.to_owned()).collect())
}

fn list(context: &str, kind: &str, namespaces: &[&str]) -> ListArgs {
    ListArgs {
        context: context.to_owned(),
        kind: kind.to_owned(),
        namespaces: namespaces.iter().map(|&n| n.to_owned()).collect(),
        label_selector: None,
        field_selector: None,
        limit: None,
    }
}

fn get(kind: &str, namespace: Option<&str>, name: &str, fields: &[&str]) -> GetArgs {
    GetArgs {
        context: "kind-a".to_owned(),
        kind: kind.to_owned(),
        namespace: namespace.map(str::to_owned),
        name: name.to_owned(),
        fields: fields.iter().map(|&f| f.to_owned()).collect(),
    }
}

fn describe(kind: &str, namespace: Option<&str>, name: &str) -> DescribeArgs {
    DescribeArgs {
        context: "kind-a".to_owned(),
        kind: kind.to_owned(),
        namespace: namespace.map(str::to_owned),
        name: name.to_owned(),
    }
}

fn events(object: Option<(&str, &str)>, namespace: Option<&str>, limit: Option<u32>) -> EventsArgs {
    EventsArgs {
        context: "kind-a".to_owned(),
        kind: object.map(|(kind, _)| kind.to_owned()),
        namespace: namespace.map(str::to_owned),
        name: object.map(|(_, name)| name.to_owned()),
        limit,
    }
}

fn logs(kind: &str, name: &str, limit: Option<u32>) -> LogsArgs {
    LogsArgs {
        context: "kind-a".to_owned(),
        kind: kind.to_owned(),
        namespace: "a".to_owned(),
        name: name.to_owned(),
        container: None,
        previous: false,
        since_seconds: None,
        since_time: None,
        level: None,
        filter: None,
        limit,
    }
}

/// Opens the pod `p` of `a` on `kind-a`.
fn open_pod() -> OpenArgs {
    OpenArgs {
        context: "kind-a".to_owned(),
        view: OpenView::Object,
        kind: Some("pods".to_owned()),
        namespace: Some("a".to_owned()),
        name: Some("p".to_owned()),
        revision: None,
        namespaces: Default::default(),
        text: None,
        label_selector: None,
        health: None,
        draft: None,
    }
}

fn schema(kind: &str) -> SchemaArgs {
    SchemaArgs {
        context: "kind-a".to_owned(),
        kind: kind.to_owned(),
        path: None,
    }
}

fn access(checks: &[(&str, &str, Option<&str>, Option<&str>)]) -> AccessArgs {
    AccessArgs {
        context: "kind-a".to_owned(),
        checks: checks
            .iter()
            .map(|&(verb, kind, namespace, name)| AccessCheck {
                verb: verb.to_owned(),
                kind: kind.to_owned(),
                subresource: None,
                namespace: namespace.map(str::to_owned),
                name: name.map(str::to_owned),
            })
            .collect(),
    }
}

fn reasons(read: &EventsResult) -> Vec<&str> {
    read.events
        .iter()
        .map(|event| event.event.reason.as_str())
        .collect()
}

fn names(listed: &ListResult) -> Vec<(Option<&str>, &str)> {
    listed
        .rows
        .iter()
        .map(|row| (row.namespace.as_deref(), row.name.as_str()))
        .collect()
}

fn refused_by_policy(error: &IpcError) -> BlockReason {
    assert_eq!(error.code, ErrorCode::PolicyBlocked, "{error:?}");
    error.blocked.as_ref().expect("the refusal says why").reason
}

#[tokio::test]
async fn contexts_list_this_client_s_grants_and_connect_nowhere() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let mine = steward.make_client("mine").unwrap();
    let elsewhere = ClusterDigest::of("anywhere");
    steward
        .give(mine, "kind-a", elsewhere, only(&["a"]), true)
        .unwrap();
    steward
        .give(mine, "kind-p", elsewhere, Namespaces::All, false)
        .unwrap();

    let listed = agent(&core, mine, 1)
        .contexts(ContextsArgs {})
        .await
        .unwrap();
    assert!(cluster.sent().is_empty(), "nothing connects to answer");
    assert_eq!(cluster.plugin.runs(), 0, "no plugin runs to answer");
    let names: Vec<&str> = listed.contexts.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["kind-a", "kind-b", "kind-p"]);
    let kind_a = &listed.contexts[0];
    let grant = kind_a.grant.as_ref().expect("a grant on kind-a");
    assert_eq!(grant.namespaces, only(&["a"]));
    assert!(grant.logs);
    assert!(grant.moved, "given on another cluster");
    assert_eq!(kind_a.cluster, None, "no clients built yet");
    assert!(listed.contexts[1].grant.is_none());

    core.cluster_version("kind-a").await.unwrap();
    let listed = agent(&core, mine, 1)
        .contexts(ContextsArgs {})
        .await
        .unwrap();
    let reached = listed.contexts[0]
        .cluster
        .clone()
        .expect("once its clients are built");
    assert_eq!(listed.contexts[1].cluster, None);
    let text = serde_json::to_string(&listed).unwrap();
    assert!(!text.contains("fake.invalid"), "no server: {text}");
    steward
        .give(
            mine,
            "kind-b",
            reached.parse().unwrap(),
            Namespaces::All,
            false,
        )
        .unwrap();
    let listed = agent(&core, mine, 1)
        .contexts(ContextsArgs {})
        .await
        .unwrap();
    let moved: Vec<Option<bool>> = listed
        .contexts
        .iter()
        .map(|c| c.grant.as_ref().map(|grant| grant.moved))
        .collect();
    assert_eq!(moved, [Some(true), Some(false), Some(true)]);
}

#[tokio::test]
async fn a_client_the_grants_do_not_hold_is_refused_by_every_read() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let forgotten = steward.make_client("forgotten").unwrap();
    let digest = testing::digest(&core, "kind-a").await;
    steward
        .give(forgotten, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    steward.forget_client(forgotten).unwrap();
    cluster.sent();

    let agent = agent(&core, forgotten, 1);
    let refusals = [
        agent.contexts(ContextsArgs {}).await.map(drop).unwrap_err(),
        agent
            .list(list("kind-a", "pods", &[]))
            .await
            .map(drop)
            .unwrap_err(),
        agent
            .get(get("pods", Some("a"), "p", &[]))
            .await
            .map(drop)
            .unwrap_err(),
        agent
            .describe(describe("pods", Some("a"), "p"))
            .await
            .map(drop)
            .unwrap_err(),
        agent
            .events(events(None, Some("a"), None))
            .await
            .map(drop)
            .unwrap_err(),
        agent.schema(schema("pods")).await.map(drop).unwrap_err(),
        agent
            .access(access(&[("get", "pods", Some("a"), None)]))
            .await
            .map(drop)
            .unwrap_err(),
        agent
            .logs(logs("pods", "p", None))
            .await
            .map(drop)
            .unwrap_err(),
        agent.open(open_pod()).await.map(drop).unwrap_err(),
    ];
    for refused in refusals {
        assert_eq!(refused.code, ErrorCode::McpNotConnected);
        assert_eq!(
            refused.message,
            "this agent is not connected to Twigo; connect it with Connect an Agent… on Twigo's Agents page"
        );
    }
    assert!(cluster.sent().is_empty());
}

#[tokio::test]
async fn a_read_answers_only_what_the_grant_of_this_client_on_this_context_and_cluster_covers() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    let stranger = steward.make_client("a stranger").unwrap();
    let moved = steward.make_client("moved").unwrap();
    steward
        .give(mine, "kind-a", digest, only(&["a"]), false)
        .unwrap();
    steward
        .give(
            moved,
            "kind-a",
            ClusterDigest::of("another"),
            Namespaces::All,
            false,
        )
        .unwrap();
    cluster.pod("a", "p");
    cluster.pod("b", "q");
    cluster.fake.add("nodes", None, "n");
    cluster.sent();

    let listed = agent(&core, mine, 1)
        .list(list("kind-a", "pods", &["a"]))
        .await
        .unwrap();
    assert_eq!(names(&listed), [(Some("a"), "p")]);
    assert_eq!(listed.header.context, "kind-a");
    assert_eq!(listed.header.cluster, digest.to_string());
    assert_eq!(listed.kind, "pods");
    let got = agent(&core, mine, 1)
        .get(get("Pod", Some("a"), "p", &[]))
        .await
        .unwrap();
    assert_eq!(got.object["metadata"]["name"], "p");
    cluster.sent();

    let outside = [
        agent(&core, mine, 1)
            .list(list("kind-a", "pods", &["b"]))
            .await
            .map(drop),
        agent(&core, mine, 1)
            .list(list("kind-a", "nodes", &[]))
            .await
            .map(drop),
        agent(&core, mine, 1)
            .get(get("pods", Some("b"), "q", &[]))
            .await
            .map(drop),
        agent(&core, mine, 1)
            .get(get("nodes", None, "n", &[]))
            .await
            .map(drop),
        agent(&core, mine, 1)
            .describe(describe("pods", Some("b"), "q"))
            .await
            .map(drop),
        agent(&core, mine, 1)
            .describe(describe("nodes", None, "n"))
            .await
            .map(drop),
        agent(&core, mine, 1)
            .events(events(Some(("pods", "q")), Some("b"), None))
            .await
            .map(drop),
        agent(&core, mine, 1)
            .events(events(None, Some("b"), None))
            .await
            .map(drop),
    ];
    for refused in outside {
        assert_eq!(
            refused_by_policy(&refused.unwrap_err()),
            BlockReason::NoGrant
        );
    }
    let nodes_in_a = OpenArgs {
        view: OpenView::List,
        kind: Some("nodes".to_owned()),
        namespace: None,
        name: None,
        namespaces: ["a".to_owned()].into(),
        ..open_pod()
    };
    let invalid = [
        agent(&core, mine, 1).open(nodes_in_a).await.map(drop),
        agent(&core, mine, 1)
            .list(list("kind-a", "nodes", &["a"]))
            .await
            .map(drop),
    ];
    for refused in invalid {
        assert_eq!(refused.unwrap_err().code, ErrorCode::McpInvalidArgument);
    }
    let sent = cluster.sent();
    assert!(
        sent.iter()
            .all(|request| request == "/api" || request == "/apis"),
        "only discovery went out: {sent:?}"
    );

    let mut elsewhere = vec![
        agent(&core, mine, 1)
            .list(list("kind-b", "pods", &["a"]))
            .await
            .map(drop),
    ];
    for client in [stranger, moved] {
        let agent = agent(&core, client, 1);
        elsewhere.extend([
            agent.list(list("kind-a", "pods", &["a"])).await.map(drop),
            agent.get(get("pods", Some("a"), "p", &[])).await.map(drop),
            agent
                .describe(describe("pods", Some("a"), "p"))
                .await
                .map(drop),
            agent
                .events(events(Some(("pods", "p")), Some("a"), None))
                .await
                .map(drop),
            agent.schema(schema("pods")).await.map(drop),
            agent
                .access(access(&[("get", "pods", Some("a"), None)]))
                .await
                .map(drop),
        ]);
    }
    for refused in elsewhere {
        assert_eq!(
            refused_by_policy(&refused.unwrap_err()),
            BlockReason::NoGrant
        );
    }
    assert!(
        cluster.sent().is_empty(),
        "refused before anything went out"
    );
}

#[tokio::test]
async fn a_list_reads_each_granted_namespace_and_says_where_its_limit_cut_it() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let some = steward.make_client("some").unwrap();
    let all = steward.make_client("all").unwrap();
    steward
        .give(some, "kind-a", digest, only(&["a", "c"]), false)
        .unwrap();
    steward
        .give(all, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    for (namespace, pods) in [("a", 3), ("b", 2), ("c", 2)] {
        for pod in 0..pods {
            cluster.pod(namespace, &format!("{namespace}-{pod}"));
        }
    }
    cluster.sent();

    let listed = agent(&core, some, 1)
        .list(list("kind-a", "pods", &[]))
        .await
        .unwrap();
    assert_eq!(
        names(&listed),
        [
            (Some("a"), "a-0"),
            (Some("a"), "a-1"),
            (Some("a"), "a-2"),
            (Some("c"), "c-0"),
            (Some("c"), "c-1"),
        ]
    );
    assert_eq!(listed.truncated, None);
    assert_eq!(listed.columns, ["Age"]);
    let lists: Vec<String> = cluster
        .sent()
        .into_iter()
        .filter(|request| request.contains("/pods"))
        .collect();
    assert_eq!(lists.len(), 2, "{lists:?}");
    assert!(
        lists[0].starts_with("/api/v1/namespaces/a/pods?"),
        "{lists:?}"
    );
    assert!(
        lists[1].starts_with("/api/v1/namespaces/c/pods?"),
        "{lists:?}"
    );

    let cut = agent(&core, some, 1)
        .list(ListArgs {
            limit: Some(4),
            ..list("kind-a", "pods", &[])
        })
        .await
        .unwrap();
    assert_eq!(cut.rows.len(), 4);
    let truncated = cut.truncated.expect("the limit cut it");
    assert_eq!(truncated.returned, 4);
    assert_eq!(
        truncated.narrow_with,
        ["namespaces", "labelSelector", "fieldSelector"]
    );
    let lists: Vec<String> = cluster
        .sent()
        .into_iter()
        .filter(|request| request.contains("/pods"))
        .collect();
    assert_eq!(
        lists,
        [
            "/api/v1/namespaces/a/pods?includeObject=Metadata&limit=4",
            "/api/v1/namespaces/c/pods?includeObject=Metadata&limit=1",
        ]
    );

    let whole = agent(&core, all, 1)
        .list(list("kind-a", "pods", &[]))
        .await
        .unwrap();
    assert_eq!(whole.rows.len(), 7);
    let cut = agent(&core, all, 1)
        .list(ListArgs {
            limit: Some(2),
            ..list("kind-a", "pods", &[])
        })
        .await
        .unwrap();
    assert_eq!(cut.rows.len(), 2);
    assert!(cut.truncated.is_some());
    let lists: Vec<String> = cluster
        .sent()
        .into_iter()
        .filter(|request| request.contains("/pods"))
        .collect();
    assert_eq!(lists.len(), 2, "{lists:?}");
    assert!(
        lists.iter().all(|list| list.starts_with("/api/v1/pods?")),
        "{lists:?}"
    );
    assert!(lists[1].contains("limit=2"), "{lists:?}");

    let refused = agent(&core, all, 1)
        .list(ListArgs {
            limit: Some(501),
            ..list("kind-a", "pods", &[])
        })
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::McpInvalidArgument);

    for (namespaces, cut) in [(["a", "c"], true), (["a", "d"], false)] {
        let listed = agent(&core, all, 1)
            .list(ListArgs {
                limit: Some(3),
                ..list("kind-a", "pods", &namespaces)
            })
            .await
            .unwrap();
        assert_eq!(listed.rows.len(), 3);
        assert_eq!(listed.truncated.is_some(), cut, "{namespaces:?}");
    }
    let lists: Vec<String> = cluster
        .sent()
        .into_iter()
        .filter(|request| request.contains("/pods"))
        .collect();
    assert_eq!(
        lists,
        [
            "/api/v1/namespaces/a/pods?includeObject=Metadata&limit=3",
            "/api/v1/namespaces/c/pods?includeObject=Metadata&limit=1",
            "/api/v1/namespaces/a/pods?includeObject=Metadata&limit=3",
            "/api/v1/namespaces/d/pods?includeObject=Metadata&limit=1",
        ]
    );
}

#[tokio::test]
async fn a_get_keeps_the_identity_of_what_it_cuts() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    cluster.fake.put(
        "apps",
        "deployments",
        Some("a"),
        json!({
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "metadata": {
                "name": "web",
                "namespace": "a",
                "managedFields": [{"manager": "kubectl"}],
            },
            "spec": {"replicas": 2, "paused": false},
        }),
    );
    let agent = agent(&core, mine, 1);

    let cut = agent
        .get(get("deployment", Some("a"), "web", &["$.spec.replicas"]))
        .await
        .unwrap();
    assert_eq!(
        Value::Object(cut.object),
        json!({
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "metadata": {"name": "web", "namespace": "a"},
            "spec": {"replicas": 2},
        })
    );
    let whole = agent
        .get(get("deployments.apps", Some("a"), "web", &[]))
        .await
        .unwrap();
    assert_eq!(
        whole.object["spec"],
        json!({"replicas": 2, "paused": false})
    );
    assert!(whole.object["metadata"].get("managedFields").is_none());
    cluster.sent();

    let unparsed = agent
        .get(get("pods", Some("a"), "p", &["spec"]))
        .await
        .unwrap_err();
    assert_eq!(unparsed.code, ErrorCode::McpInvalidArgument);
    let sent = cluster.sent();
    assert!(
        sent.iter().all(|request| !request.contains("pods")),
        "{sent:?}"
    );
}

#[tokio::test]
async fn a_secret_shows_its_keys_and_sizes_where_the_grant_reads_and_no_value() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, only(&["a"]), false)
        .unwrap();
    let secret = |namespace: &str| {
        json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {
                "name": "s",
                "namespace": namespace,
                "uid": "s-uid",
                "labels": {"app": "web"},
                "annotations": {
                    "kubectl.kubernetes.io/last-applied-configuration": "{\"stringData\":{\"password\":\"hunter22\"}}",
                },
                "managedFields": [{"manager": "kubectl"}],
            },
            "type": "Opaque",
            "data": {"password": "aHVudGVyMjI=", "user": "YWRtaW4="},
            "stringData": {"token": "hunter22"},
        })
    };
    cluster.fake.put("", "secrets", Some("a"), secret("a"));
    cluster.fake.put("", "secrets", Some("b"), secret("b"));
    cluster.event("a", ("Secret", "s"), "Rotated", 1);
    cluster.sent();
    let agent = agent(&core, mine, 1);
    let shown = json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {
            "name": "s", "namespace": "a", "uid": "s-uid", "resourceVersion": "1",
            "labels": {"app": "web"}, "annotations": {},
        },
        "type": "Opaque",
        "data": {"password": "<8 bytes>", "user": "<5 bytes>"},
    });

    let listed = agent.list(list("kind-a", "secrets", &[])).await.unwrap();
    assert_eq!(names(&listed), [(Some("a"), "s")]);
    assert_eq!(
        listed.rows[0].object.clone().map(Value::Object),
        Some(shown.clone())
    );
    let got = agent.get(get("secret", Some("a"), "s", &[])).await.unwrap();
    assert_eq!(Value::Object(got.object.clone()), shown);
    let labels = agent
        .get(get("secret", Some("a"), "s", &["$.metadata.labels"]))
        .await
        .unwrap();
    assert_eq!(
        labels.object["metadata"],
        json!({"name": "s", "namespace": "a", "labels": {"app": "web"}})
    );
    let password = agent
        .get(get("secret", Some("a"), "s", &["$.data.password"]))
        .await
        .unwrap();
    assert_eq!(password.object["data"], json!({"password": "<8 bytes>"}));
    let described = agent
        .describe(describe("secrets", Some("a"), "s"))
        .await
        .unwrap();
    let said = Value::Object(described.overview).to_string();
    assert!(
        said.contains("password") && said.contains("Rotated"),
        "{said}"
    );
    let rotated = agent
        .events(events(Some(("secrets", "s")), Some("a"), None))
        .await
        .unwrap();
    assert_eq!(reasons(&rotated), ["Rotated"]);
    let answers = [
        serde_json::to_string(&listed).unwrap(),
        serde_json::to_string(&got).unwrap(),
        said,
        serde_json::to_string(&rotated).unwrap(),
    ];
    for answer in answers {
        for value in [
            "hunter22",
            "aHVudGVyMjI",
            "YWRtaW4",
            "admin",
            "token",
            "managedFields",
        ] {
            assert!(!answer.contains(value), "{value}: {answer}");
        }
    }
    cluster.sent();

    let refusals = [
        agent
            .list(list("kind-a", "secrets", &["b"]))
            .await
            .map(drop),
        agent
            .get(get("secrets", Some("b"), "s", &[]))
            .await
            .map(drop),
        agent
            .describe(describe("secrets", Some("b"), "s"))
            .await
            .map(drop),
        agent
            .events(events(Some(("secrets", "s")), Some("b"), None))
            .await
            .map(drop),
    ];
    for refused in refusals {
        assert_eq!(
            refused_by_policy(&refused.unwrap_err()),
            BlockReason::NoGrant
        );
    }
    let sent = cluster.sent();
    assert!(
        sent.iter().all(|request| !request.contains("secrets")),
        "{sent:?}"
    );

    let masked: Vec<(String, Value)> = audited_by(data.path(), "mcp", mine)
        .iter()
        .map(|line| {
            (
                line["tool"].as_str().unwrap().to_owned(),
                line["masked"].clone(),
            )
        })
        .collect();
    let named = |tool: &str, masked| (tool.to_owned(), masked);
    assert_eq!(
        masked[..7],
        [
            named("list", json!(2)),
            named("get", json!(2)),
            named("get", json!(0)),
            named("get", json!(1)),
            named("describe", json!(2)),
            named("events", json!(0)),
            named("list", Value::Null),
        ]
    );
    let requests = audited_by(data.path(), "request", mine);
    assert!(requests.is_empty(), "{requests:?}");
}

#[tokio::test]
async fn an_extension_says_to_an_agent_only_what_is_masked_for_it() {
    let cluster = Cluster::new();
    cluster.fake.state().served.insert(
        "example.com".to_owned(),
        Group {
            version: "v1".to_owned(),
            stale: false,
            resources: [("widgets", "Widget"), ("gadgets", "Gadget")]
                .map(|(resource, kind)| (resource.to_owned(), kind.to_owned(), true))
                .to_vec(),
            verbs: vec!["get", "list", "watch"],
        },
    );
    let annotations = json!({"kapp.k14s.io/original": "hunter22"});
    for (resource, kind) in [("widgets", "Widget"), ("gadgets", "Gadget")] {
        let object = json!({
            "apiVersion": "example.com/v1",
            "kind": kind,
            "metadata": {"name": "w", "namespace": "a", "uid": resource, "annotations": annotations},
            "spec": {
                "url": "postgres://app:hunter22@db:5432/app",
                "note": "GET / Authorization: Bearer hunter22",
                "header": {"name": "Authorization", "value": "Bearer hunter22"},
            },
        });
        cluster.fake.put("example.com", resource, Some("a"), object);
    }
    let release = json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {"name": "r", "namespace": "a", "uid": "r", "labels": {"owner": "helm"}},
        "data": {"release": "hunter22", "url": "postgres://app:hunter22@db:5432/app"},
    });
    cluster.fake.put("", "configmaps", Some("a"), release);
    let data = tempfile::tempdir().unwrap();
    let folder = data.path().join("settings/extensions/widgets");
    std::fs::create_dir_all(&folder).unwrap();
    let extension = r#"title: Widgets
version: 0.1.0
twigo: ">=0.1"
summary: Widgets.
kinds:
  - group: example.com
    kind: Widget
    resource: widgets
    versions: [v1]
    reads:
      gadgets: { group: example.com, version: v1, resource: gadgets }
    overview:
      vitals:
        - { label: Own, value: "${object.metadata.annotations['kapp.k14s.io/original']}" }
        - { label: Read, value: "${lists.gadgets[0].metadata.annotations['kapp.k14s.io/original']}" }
        - { label: Cut, value: "${object.spec.url.split('://')[1].split('@')[0]}" }
        - { label: Read and cut, value: "${lists.gadgets[0].spec.url.split('://')[1].split('@')[0]}" }
        - { label: Within, value: "${object.spec.note} (retrying)" }
        - { label: Header, value: "${object.spec.header.value}" }
        - { label: Read header, value: "${lists.gadgets[0].spec.header.value}" }
  - group: ""
    kind: ConfigMap
    resource: configmaps
    versions: [v1]
    overview:
      vitals:
        - { label: Release, value: "${object.data.release}" }
        - { label: Cut, value: "${object.data.url.split('://')[1].split('@')[0]}" }
"#;
    std::fs::write(folder.join("extension.yaml"), extension).unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    let agent = agent(&core, mine, 1);

    let widget = [
        ("Own", "<8 bytes>"),
        ("Read", "<8 bytes>"),
        ("Cut", "<12 bytes>"),
        ("Read and cut", "<12 bytes>"),
        ("Within", "GET / Authorization: <15 bytes> (retrying)"),
        ("Header", "<15 bytes>"),
        ("Read header", "<15 bytes>"),
    ];
    let release = [("Release", "<8 bytes>"), ("Cut", "<12 bytes>")];
    for (kind, name, masked, withheld) in [
        ("widgets", "w", &widget[..], 0),
        ("configmaps", "r", &release, 2),
    ] {
        let described = agent
            .describe(describe(kind, Some("a"), name))
            .await
            .unwrap();
        let vitals = described.overview["header"]["vitals"].as_array().unwrap();
        let said: Vec<(&str, &str)> = vitals
            .iter()
            .map(|vital| {
                let text = &vital["value"]["text"];
                (vital["label"].as_str().unwrap(), text.as_str().unwrap())
            })
            .collect();
        assert_eq!(said, masked, "{kind}");
        let text = serde_json::to_string(&described).unwrap();
        assert!(!text.contains("hunter22"), "{text}");
        let audited = audited_by(data.path(), "mcp", mine).pop().unwrap();
        let shown = text.matches(" bytes>").count();
        assert_eq!(audited["masked"], shown + withheld, "{text}");
    }
}

#[tokio::test]
async fn a_header_s_value_stays_masked_where_an_answer_parts_it_from_its_name() {
    let cluster = Cluster::new();
    cluster.fake.state().served.insert(
        "example.com".to_owned(),
        Group {
            version: "v1".to_owned(),
            stale: false,
            resources: vec![("widgets".to_owned(), "Widget".to_owned(), true)],
            verbs: vec!["get", "list", "watch"],
        },
    );
    let header = json!([{"name": "Authorization", "value": "Bearer hunter22"}]);
    let pod = json!({"containers": [{
        "name": "app",
        "image": "https://admin:hunter22@registry.example/app:1",
        "env": header,
        "livenessProbe": {"httpGet": {"port": 80, "httpHeaders": header}},
    }]});
    for (group, resource, kind, spec) in [
        ("", "pods", "Pod", pod.clone()),
        (
            "apps",
            "deployments",
            "Deployment",
            json!({"template": {"spec": pod}}),
        ),
        ("example.com", "widgets", "Widget", json!({"set": header})),
    ] {
        let version = if group.is_empty() {
            "v1".to_owned()
        } else {
            format!("{group}/v1")
        };
        let object = json!({
            "apiVersion": version,
            "kind": kind,
            "metadata": {"name": "o", "namespace": "a", "uid": resource},
            "spec": spec,
            "name": "x-api-key",
            "value": "Bearer hunter22",
        });
        cluster.fake.put(group, resource, Some("a"), object);
    }
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    let agent = agent(&core, mine, 1);
    let container = "$.spec.containers[0]";
    let probe = format!("{container}.livenessProbe.httpGet.httpHeaders[0].value");
    for (kind, field) in [
        ("pods", format!("{container}.env[0].value")),
        ("pods", probe),
        ("widgets", "$.spec.set[*].value".to_owned()),
    ] {
        let got = agent
            .get(get(kind, Some("a"), "o", &[&field]))
            .await
            .unwrap();
        let text = serde_json::to_string(&got).unwrap();
        assert!(text.contains(r#""value":"<15 bytes>""#), "{field}: {text}");
        let audited = audited_by(data.path(), "mcp", mine).pop().unwrap();
        assert_eq!(audited["masked"], 1, "{field}");
    }
    for kind in ["pods", "deployments", "widgets"] {
        let described = agent
            .describe(describe(kind, Some("a"), "o"))
            .await
            .unwrap();
        let text = serde_json::to_string(&described).unwrap();
        assert!(!text.contains("hunter22"), "{text}");
        assert!(text.contains("<15 bytes>"), "{text}");
        let audited = audited_by(data.path(), "mcp", mine).pop().unwrap();
        assert_eq!(audited["masked"], text.matches(" bytes>").count(), "{text}");
    }
}

#[tokio::test]
async fn a_revision_that_only_changes_a_credential_for_one_as_long_is_the_current_one() {
    let namespace = "glagent-my-production-cluster";
    let cluster = Cluster::new();
    let template = |token: &str| {
        json!({"spec": {"containers": [{
            "name": "app",
            "env": [
                {"name": "GITHUB_TOKEN", "value": format!("ghp_{}", token.repeat(36))},
                {"name": "AUTHORIZATION", "value": format!("Bearer {}", token.repeat(8))},
            ],
        }]}})
    };
    for (resource, kind, name, revision, token) in [
        ("deployments", "Deployment", "api", 2, "B"),
        ("replicasets", "ReplicaSet", "api-1", 1, "A"),
        ("replicasets", "ReplicaSet", "api-2", 2, "B"),
    ] {
        let mut object = json!({
            "apiVersion": "apps/v1",
            "kind": kind,
            "metadata": {
                "name": name,
                "namespace": namespace,
                "uid": name,
                "creationTimestamp": format!("2026-12-01T10:0{revision}:00Z"),
                "labels": {"app": "api"},
                "annotations": {"deployment.kubernetes.io/revision": revision.to_string()},
            },
            "spec": {"selector": {"matchLabels": {"app": "api"}}, "template": template(token)},
        });
        if kind == "ReplicaSet" {
            object["metadata"]["ownerReferences"] = json!([{
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "name": "api",
                "uid": "api",
                "controller": true,
            }]);
        }
        cluster.fake.put("apps", resource, Some(namespace), object);
    }
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    let described = agent(&core, mine, 1)
        .describe(describe("deployments", Some(namespace), "api"))
        .await
        .unwrap();
    let text = serde_json::to_string(&described).unwrap();
    assert!(!text.contains("BBBB") && !text.contains("AAAA"), "{text}");
    let sections = described.overview["sections"].as_array().unwrap();
    let revisions = sections.last().unwrap();
    assert_eq!(revisions["title"], "Revisions", "{text}");
    let current: Vec<_> = revisions["blocks"][0]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (&row[0]["text"], &row[4]["text"]))
        .collect();
    assert_eq!(
        current,
        [(&json!("2"), &json!("current")), (&json!("1"), &json!("")),]
    );
    assert!(text.contains("env[GITHUB_TOKEN].value"), "{text}");
}

#[tokio::test]
async fn gitops_helm_values_are_masked_in_what_an_agent_gets_and_describes() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    cluster.gitops("hunter22");
    let agent = agent(&core, mine, 1);

    let flux = agent
        .get(get("helmreleases", Some("a"), "db", &[]))
        .await
        .unwrap();
    assert_eq!(
        flux.object["spec"]["values"],
        json!({"auth": {"password": "<8 bytes>", "port": "<4 bytes>", "tls": true}})
    );
    assert_eq!(flux.object["metadata"]["annotations"], json!({}));
    let argo = agent
        .get(get("applications", Some("a"), "db", &[]))
        .await
        .unwrap();
    assert_eq!(
        argo.object["spec"]["sources"][0]["helm"],
        json!({
            "values": "<19 bytes>",
            "valuesObject": {"password": "<8 bytes>"},
            "parameters": [{"name": "auth.password", "value": "<8 bytes>"}],
        })
    );
    assert_eq!(
        argo.object["status"]["sync"]["comparedTo"]["source"]["helm"]["valuesObject"],
        json!({"password": "<8 bytes>"})
    );
    let chart = agent
        .get(get("helmcharts", Some("a"), "db", &[]))
        .await
        .unwrap();
    assert_eq!(
        chart.object["spec"],
        json!({"chart": "db", "valuesContent": "<19 bytes>", "set": {"auth.password": "<8 bytes>", "replicas": "<1 bytes>"}})
    );
    let config = agent
        .get(get("helmchartconfigs", Some("a"), "db", &[]))
        .await
        .unwrap();
    assert_eq!(
        config.object["spec"],
        json!({"valuesContent": "<19 bytes>"})
    );
    let crossplane = agent
        .get(get("releases.helm.crossplane.io", None, "db", &[]))
        .await
        .unwrap();
    assert_eq!(
        crossplane.object["spec"]["forProvider"],
        json!({
            "chart": {"name": "db", "version": "1.0.0"},
            "namespace": "a",
            "values": {"auth": {"password": "<8 bytes>"}},
            "set": [{"name": "auth.password", "value": "<8 bytes>"}],
        })
    );
    let fleet = agent
        .get(get("bundledeployments", Some("a"), "db", &[]))
        .await
        .unwrap();
    assert_eq!(
        fleet.object["spec"],
        json!({
            "options": {"helm": {"chart": "db", "values": {"password": "<8 bytes>"}}},
            "stagedOptions": {"helm": {"chart": "db", "values": {"password": "<8 bytes>"}}},
        })
    );
    let widget = agent
        .get(get("widgets", Some("a"), "db", &[]))
        .await
        .unwrap();
    assert_eq!(
        widget.object["spec"],
        json!({"size": 3, "values": {"password": "<8 bytes>"}})
    );
    for got in [&flux, &argo, &chart, &config, &crossplane, &fleet, &widget] {
        assert_eq!(got.object["metadata"]["annotations"], json!({}));
    }
    let mut described = Vec::new();
    for (kind, namespace) in [
        ("helmreleases", Some("a")),
        ("applications", Some("a")),
        ("helmcharts", Some("a")),
        ("helmchartconfigs", Some("a")),
        ("releases.helm.crossplane.io", None),
        ("bundledeployments", Some("a")),
        ("widgets", Some("a")),
    ] {
        described.push(
            agent
                .describe(describe(kind, namespace, "db"))
                .await
                .unwrap(),
        );
    }
    let gets = [&flux, &argo, &chart, &config, &crossplane, &fleet, &widget];
    let text = serde_json::to_string(&(gets, &described)).unwrap();
    assert!(!text.contains("hunter22"), "{text}");
    assert!(
        serde_json::to_string(&described[0])
            .unwrap()
            .contains("<8 bytes>"),
        "{text}"
    );

    let masked: Vec<(String, Value)> = audited_by(data.path(), "mcp", mine)
        .into_iter()
        .map(|line| {
            (
                line["tool"].as_str().unwrap().to_owned(),
                line["masked"].clone(),
            )
        })
        .collect();
    let named = |tool: &str, masked: u32| (tool.to_owned(), json!(masked));
    assert_eq!(
        masked,
        [
            named("get", 2),
            named("get", 4),
            named("get", 3),
            named("get", 1),
            named("get", 2),
            named("get", 2),
            named("get", 1),
            named("describe", 2),
            named("describe", 4),
            named("describe", 3),
            named("describe", 1),
            named("describe", 2),
            named("describe", 2),
            named("describe", 1),
        ]
    );
}

#[tokio::test]
async fn logs_are_read_once_where_the_grant_reads_logs() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, only(&["a"]), false)
        .unwrap();
    cluster.fake.put(
        "",
        "pods",
        Some("a"),
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {"name": "p", "namespace": "a", "uid": "p-uid", "creationTimestamp": "2026-12-04T09:00:00Z"},
            "spec": {"containers": [{"name": "app"}]},
            "status": {"containerStatuses": [{"name": "app", "state": {"running": {}}}]},
        }),
    );
    cluster.sent();
    let agent = agent(&core, mine, 1);

    let refused = agent.logs(logs("pods", "p", None)).await.unwrap_err();
    assert_eq!(refused_by_policy(&refused), BlockReason::NoGrant);
    let sent = cluster.sent();
    assert!(
        sent.iter().all(|request| !request.contains("/log")),
        "{sent:?}"
    );

    steward
        .give(mine, "kind-a", digest, only(&["a"]), true)
        .unwrap();
    let read = agent.logs(logs("pod", "p", None)).await.unwrap();
    let texts: Vec<(&str, &str, &str)> = read
        .entries
        .iter()
        .map(|entry| {
            (
                entry.at.as_str(),
                entry.container.as_str(),
                entry.text.as_str(),
            )
        })
        .collect();
    assert_eq!(
        texts,
        [
            ("2026-12-04T10:00:00Z", "app", "started"),
            ("2026-12-04T10:00:01Z", "app", "level=warn slow"),
        ]
    );
    assert_eq!((read.pods, read.pods_total), (vec!["p".to_owned()], 1));
    assert_eq!(read.truncated, []);
    let sent = cluster.sent();
    let asked: Vec<&String> = sent
        .iter()
        .filter(|request| request.contains("/log"))
        .collect();
    assert_eq!(asked.len(), 1, "{sent:?}");
    assert!(asked[0].contains("tailLines=100"), "{asked:?}");

    let newest = agent.logs(logs("pods", "p", Some(1))).await.unwrap();
    assert_eq!(newest.entries.len(), 1);
    assert_eq!(newest.entries[0].text, "level=warn slow");
    assert_eq!(newest.truncated, [LogBound::Lines, LogBound::Limit]);
    let sent = cluster.sent();
    assert!(
        sent.iter()
            .any(|request| request.contains("/log") && request.contains("tailLines=1&")),
        "{sent:?}"
    );
    let most = agent.logs(logs("pods", "p", Some(1000))).await.unwrap();
    assert_eq!(most.entries.len(), 2);
    for wrong in [
        logs("pods", "p", Some(0)),
        logs("pods", "p", Some(1001)),
        LogsArgs {
            since_seconds: Some(60),
            since_time: Some("2026-12-04T10:00:00Z".to_owned()),
            ..logs("pods", "p", None)
        },
        LogsArgs {
            since_time: Some("yesterday".to_owned()),
            ..logs("pods", "p", None)
        },
    ] {
        assert_eq!(
            agent.logs(wrong).await.unwrap_err().code,
            ErrorCode::McpInvalidArgument
        );
    }
    assert_eq!(
        agent
            .logs(logs("configmaps", "p", None))
            .await
            .unwrap_err()
            .code,
        ErrorCode::LogsUnsupportedTarget
    );
}

#[tokio::test]
async fn a_logs_filter_that_does_not_build_sends_nothing_and_one_that_builds_keeps_its_lines() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, only(&["a"]), true)
        .unwrap();
    cluster.fake.put(
        "",
        "pods",
        Some("a"),
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {"name": "p", "namespace": "a", "uid": "p-uid"},
            "spec": {"containers": [{"name": "app"}]},
            "status": {"containerStatuses": [{"name": "app", "state": {"running": {}}}]},
        }),
    );
    let agent = agent(&core, mine, 1);
    let filtered = |filter: &str| LogsArgs {
        filter: Some(filter.to_owned()),
        ..logs("pods", "p", None)
    };
    cluster.sent();

    for filter in [
        r"/\bslow\b/",
        r"/(?-i:[\x00-\x7f]?){1817}[\x{E000}-\x{F8FF}]/",
        "/slow-(/",
    ] {
        let refused = agent.logs(filtered(filter)).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::FilterInvalidRegex, "{filter}");
    }
    assert_eq!(cluster.sent(), Vec::<String>::new());

    for (filter, kept) in [
        (r"/(?-u:\b)SLOW$/", vec!["level=warn slow"]),
        ("!/slow/", vec!["started"]),
        ("START", vec!["started"]),
    ] {
        let read = agent.logs(filtered(filter)).await.unwrap();
        let texts: Vec<&str> = read
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(texts, kept, "{filter}");
    }
}

#[tokio::test]
async fn a_planted_secret_reaches_no_answer_audit_line_or_log_line() {
    const CANARY: &str = "c4n4ry-73a9e1f2b8d";
    let copy = json!({"spec": {"containers": [{"name": "app", "env": [{"name": "PASSWORD", "value": CANARY}]}]}});
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    gzip.write_all(copy.to_string().as_bytes()).unwrap();
    let applied = STANDARD_NO_PAD.encode(gzip.finish().unwrap());
    let mut gzip = GzEncoder::new(Vec::new(), Compression::best());
    gzip.write_all(format!("auth:\n  password: {CANARY}\n").as_bytes())
        .unwrap();
    let tiller = STANDARD.encode(gzip.finish().unwrap());
    let spellings = [
        CANARY.to_owned(),
        STANDARD.encode(CANARY),
        applied.clone(),
        tiller.clone(),
    ];
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    record_every_event();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, true)
        .unwrap();
    cluster.fake.put(
        "",
        "secrets",
        Some("a"),
        json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {
                "name": "s",
                "namespace": "a",
                "uid": "s-uid",
                "annotations": {
                    "kubectl.kubernetes.io/last-applied-configuration":
                        json!({"stringData": {"password": CANARY}}).to_string(),
                    "openshift.io/token-secret.value": CANARY,
                },
            },
            "type": "Opaque",
            "data": {"password": STANDARD.encode(CANARY)},
        }),
    );
    cluster.fake.put(
        "",
        "pods",
        Some("a"),
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "name": "p",
                "namespace": "a",
                "uid": "p-uid",
                "annotations": {
                    "objectset.rio.cattle.io/applied": applied,
                    "kapp.k14s.io/original": copy.to_string(),
                    "kapp.k14s.io/original-diff": format!("  1 + value: {CANARY}"),
                    "kapp.k14s.io/original-diff-full": format!("  1 + value: {CANARY}"),
                },
            },
            "spec": {
                "containers": [{
                    "name": "app",
                    "env": [{"name": "PASSWORD", "valueFrom": {"secretKeyRef": {"name": "s", "key": "password"}}}],
                    "envFrom": [{"secretRef": {"name": "s"}}],
                    "volumeMounts": [{"name": "creds", "mountPath": "/creds"}],
                }],
                "volumes": [{"name": "creds", "secret": {"secretName": "s"}}],
            },
        }),
    );
    cluster.event("a", ("Secret", "s"), "Rotated", 1);
    cluster.event("a", ("Pod", "p"), "Started", 2);
    let release = json!({
        "name": "web",
        "namespace": "a",
        "version": 1,
        "info": {
            "last_deployed": "2026-11-01T10:00:00Z",
            "status": "deployed",
            "notes": format!("Sign in with {CANARY}."),
        },
        "chart": {"metadata": {"name": "demo", "version": "1.0.0"}},
        "config": {"auth": {"password": CANARY}},
        "manifest": format!("---\napiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: web\ndata:\n  password: {CANARY}\n"),
    });
    cluster
        .fake
        .put("", "secrets", Some("a"), release_secret(&release, None));
    cluster.fake.put(
        "",
        "configmaps",
        Some("a"),
        json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {
                "name": "web.v1",
                "namespace": "a",
                "uid": "web.v1-uid",
                "labels": {"NAME": "web", "OWNER": "TILLER", "STATUS": "DEPLOYED", "VERSION": "1"},
            },
            "data": {"release": tiller},
        }),
    );
    cluster.gitops(CANARY);
    cluster.embedded(CANARY);
    cluster.revisions(&copy);
    let agent = core.agent(mine, 1);
    for (kind, name) in [("deployments", "web"), ("statefulsets", "db")] {
        let described = agent
            .describe(describe(kind, Some("a"), name))
            .await
            .unwrap();
        let revisions = described["overview"]["sections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|section| section["title"] == "Revisions")
            .unwrap_or_else(|| panic!("{kind}: {described}"));
        assert_eq!(
            revisions["blocks"][0]["rows"][0][3],
            json!({ "type": "text", "text": "first" }),
            "{kind}"
        );
    }

    let mut answers = vec![serde_json::to_string(&agent.contexts(ContextsArgs {}).await).unwrap()];
    for (kind, namespace, name) in [
        ("secrets", Some("a"), "s"),
        ("secrets", Some("a"), "sh.helm.release.v1.web.v1"),
        ("configmaps", Some("a"), "web.v1"),
        ("pods", Some("a"), "p"),
        ("deployments", Some("a"), "web"),
        ("statefulsets", Some("a"), "db"),
        ("releases.helm.sh", Some("a"), "web"),
        ("helmreleases", Some("a"), "db"),
        ("applications", Some("a"), "db"),
        ("helmcharts", Some("a"), "db"),
        ("helmchartconfigs", Some("a"), "db"),
        ("releases.helm.crossplane.io", None, "db"),
        ("bundledeployments", Some("a"), "db"),
        ("bundles", Some("a"), "db"),
        ("widgets", Some("a"), "db"),
        ("objects.kubernetes.crossplane.io", None, "db"),
        ("gadgets", Some("a"), "db"),
    ] {
        let list = agent.list(list("kind-a", kind, &[])).await;
        let get = agent.get(get(kind, namespace, name, &[])).await;
        let describe = agent.describe(describe(kind, namespace, name)).await;
        let events = agent
            .events(events(Some((kind, name)), namespace, None))
            .await;
        let access = agent
            .access(access(&[("get", kind, namespace, Some(name))]))
            .await;
        assert!(list.is_ok() && get.is_ok(), "{kind}");
        if kind != "releases.helm.sh" {
            assert!(
                describe.is_ok() && events.is_ok() && access.is_ok(),
                "{kind}"
            );
        }
        answers.push(serde_json::to_string(&(list, get, describe, events, access)).unwrap());
    }
    let namespace = agent.events(events(None, Some("a"), None)).await;
    let schema = agent.schema(schema("deployments")).await;
    answers.push(serde_json::to_string(&(namespace, schema)).unwrap());
    cluster.fake.put(
        "apiregistration.k8s.io",
        "apiservices",
        None,
        json!({
            "apiVersion": "apiregistration.k8s.io/v1",
            "kind": "APIService",
            "metadata": {"name": "v1alpha1.kwok.x-k8s.io"},
            "spec": {"group": "kwok.x-k8s.io", "version": "v1alpha1", "groupPriorityMinimum": 1000, "versionPriority": 15},
        }),
    );
    cluster.fake.put(
        "kwok.x-k8s.io",
        "stages",
        None,
        json!({
            "apiVersion": "kwok.x-k8s.io/v1alpha1",
            "kind": "Stage",
            "metadata": {"name": "db", "uid": "db-stage-uid", "annotations": {"kapp.k14s.io/original": copy.to_string()}},
            "spec": {
                "resourceRef": {"apiGroup": "v1", "kind": "Pod"},
                "values": {"password": CANARY},
                "headers": [{"name": "Accept"}, {"name": "Authorization", "value": CANARY}],
            },
        }),
    );
    let stage = |patch: Value| testing::update("kind-a", "stages", None, "db", patch);
    let changed = agent
        .diff(stage(
            json!([{"op": "add", "path": "/metadata/labels", "value": {"tier": "db"}}]),
        ))
        .await;
    let copied = agent
        .diff(stage(
            json!([{"op": "copy", "from": "/spec/values/password", "path": "/metadata/labels"}]),
        ))
        .await;
    let shifted = agent
        .diff(stage(json!([
            {"op": "add", "path": "/spec/headers/0", "value": {"name": "X-First", "value": "1"}},
            {"op": "replace", "path": "/spec/headers/2/name", "value": "X-Visible"},
        ])))
        .await;
    assert_eq!(changed.as_ref().unwrap()["outcome"]["type"], "changed");
    assert_eq!(copied.as_ref().unwrap_err().code, ErrorCode::DraftMasked);
    assert_eq!(shifted.as_ref().unwrap_err().code, ErrorCode::DraftMasked);
    answers.push(serde_json::to_string(&(changed, copied, shifted)).unwrap());
    let audit = std::fs::read_to_string(data.path().join("audit.jsonl")).unwrap();

    tracing::trace!(planted = CANARY, "the canary's own line");
    std::thread::spawn(|| tracing::trace!(planted = CANARY, "the canary's own line"))
        .join()
        .unwrap();
    let logged = recorded();
    let planted: Vec<&str> = logged
        .lines()
        .filter(|line| line.contains(CANARY))
        .collect();
    assert_eq!(planted.len(), 2, "{planted:?}");
    assert!(
        planted
            .iter()
            .all(|line| line.contains("the canary's own line")),
        "{planted:?}"
    );
    assert!(logged.lines().count() > 2, "{logged}");
    for spelling in &spellings {
        for answer in &answers {
            assert!(!answer.contains(spelling), "{spelling}: {answer}");
        }
        assert!(!audit.contains(spelling), "{spelling}: {audit}");
    }
    for spelling in &spellings[1..] {
        assert!(!logged.contains(spelling), "{spelling}: {logged}");
    }
}

#[tokio::test]
async fn a_credential_in_any_text_an_agent_reads_is_its_size_counted_as_masked() {
    const PEM: &str =
        "-----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgIUc2VjcmV0\n-----END CERTIFICATE-----";
    const AWS: &str = "AKIAIOSFODNN7EXAMPLE";
    const JWT: &str = "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJzeXN0ZW06YWRtaW4ifQ.c2lnbmF0dXJl";
    let github = format!("ghp_{}", "T0k3n".repeat(8));
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, true)
        .unwrap();
    cluster.fake.put(
        "",
        "configmaps",
        Some("a"),
        json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {
                "name": "creds",
                "namespace": "a",
                "uid": "creds-uid",
                "annotations": {
                    "example.com/call": "GET / Authorization: Bearer s3cret",
                    "example.com/from": "postgres://admin:hunter22@db:5432/app",
                },
            },
            "data": {"ca.crt": PEM, "url": "postgres://admin:hunter22@db:5432/app"},
        }),
    );
    cluster.fake.put(
        "",
        "secrets",
        Some("a"),
        json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {"name": "s", "namespace": "a", "labels": {"key-id": AWS}},
            "data": {"tls.crt": STANDARD.encode(PEM)},
        }),
    );
    cluster.fake.put(
        "events.k8s.io",
        "events",
        Some("a"),
        json!({
            "apiVersion": "events.k8s.io/v1",
            "kind": "Event",
            "metadata": {"name": "creds.1", "namespace": "a"},
            "regarding": {"kind": "ConfigMap", "namespace": "a", "name": "creds", "uid": "creds-uid"},
            "reason": "Synced",
            "note": format!("cloned with {github}"),
            "type": "Normal",
            "eventTime": "2026-12-01T10:01:00.000000Z",
        }),
    );
    cluster.fake.put(
        "",
        "pods",
        Some("a"),
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {"name": "p", "namespace": "a", "uid": "p-uid"},
            "spec": {"containers": [{
                "name": "app",
                "livenessProbe": {"exec": {"command": ["curl", "-H", "Authorization: Bearer s3cret", "localhost"]}},
            }]},
            "status": {"containerStatuses": [{"name": "app", "state": {"running": {}}}]},
        }),
    );
    cluster.logs(Bytes::from_static(
        b"2026-12-04T10:00:00.000000000Z GET / Authorization: Bearer s3cret\n",
    ));
    let agent = agent(&core, mine, 1);

    let got = agent
        .get(get("configmaps", Some("a"), "creds", &["$.data"]))
        .await
        .unwrap();
    assert_eq!(
        got.object["data"],
        json!({"ca.crt": "<82 bytes>", "url": "postgres://<14 bytes>@db:5432/app"})
    );
    let described = agent
        .describe(describe("configmaps", Some("a"), "creds"))
        .await
        .unwrap();
    let overview = serde_json::to_string(&described.overview).unwrap();
    for shown in [
        "GET / Authorization: <13 bytes>",
        "postgres://<14 bytes>@db:5432/app",
    ] {
        assert!(overview.contains(shown), "{shown}: {overview}");
    }
    let sizes = |overview: &Map<String, Value>| -> Vec<(String, u64)> {
        let blocks = overview["sections"].as_array().unwrap().iter();
        blocks
            .flat_map(|section| section["blocks"].as_array().unwrap())
            .filter_map(|block| block["entries"].as_array())
            .flatten()
            .map(|entry| {
                let key = entry["key"].as_str().unwrap().to_owned();
                (key, entry["bytes"].as_u64().unwrap())
            })
            .collect()
    };
    assert_eq!(
        sizes(&described.overview),
        [("ca.crt".to_owned(), 82), ("url".to_owned(), 37)]
    );
    let secret = agent
        .describe(describe("secrets", Some("a"), "s"))
        .await
        .unwrap();
    assert_eq!(sizes(&secret.overview), [("tls.crt".to_owned(), 82)]);
    let pod = agent
        .describe(describe("pods", Some("a"), "p"))
        .await
        .unwrap();
    let probed = serde_json::to_string(&pod.overview).unwrap();
    assert!(probed.contains("Authorization: <92 bytes>"), "{probed}");
    let listed = agent.list(list("kind-a", "secrets", &["a"])).await.unwrap();
    assert_eq!(
        listed.rows[0].object.as_ref().unwrap()["metadata"]["labels"],
        json!({"key-id": "<20 bytes>"})
    );
    let read = agent.events(events(None, Some("a"), None)).await.unwrap();
    assert_eq!(read.events[0].event.message, "cloned with <44 bytes>");
    let logged = agent.logs(logs("pods", "p", None)).await.unwrap();
    assert_eq!(logged.entries[0].text, "GET / Authorization: <13 bytes>");
    let asked = agent
        .access(access(&[("get", "configmaps", Some("a"), Some(JWT))]))
        .await
        .unwrap();
    assert_eq!(asked.checks[0].check.name.as_deref(), Some("<64 bytes>"));

    let answers =
        serde_json::to_string(&(got, described, secret, pod, listed, read, logged, asked)).unwrap();
    for credential in ["MIIBszCC", "hunter22", AWS, &github, "s3cret", JWT] {
        assert!(!answers.contains(credential), "{credential}: {answers}");
    }
    let masked: Vec<(String, Value)> = audited_by(data.path(), "mcp", mine)
        .into_iter()
        .map(|line| {
            (
                line["tool"].as_str().unwrap().to_owned(),
                line["masked"].clone(),
            )
        })
        .collect();
    let named = |tool: &str, masked: u32| (tool.to_owned(), json!(masked));
    assert_eq!(
        masked,
        [
            named("get", 2),
            named("describe", 3),
            named("describe", 2),
            named("describe", 1),
            named("list", 2),
            named("events", 1),
            named("logs", 1),
            named("access", 1),
        ]
    );
}

#[tokio::test]
async fn a_call_refused_for_no_grant_tells_a_following_page_once() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let window = windows.open("main");
    let (send, mut heard) = tokio::sync::mpsc::unbounded_channel();
    core.follow_agents(&window, move |event| send.send(event).is_ok());

    for method in [
        "list", "get", "describe", "events", "logs", "schema", "access", "open",
    ] {
        let client = steward.make_client(method).unwrap();
        let agent = agent(&core, client, 1);
        for _ in 0..2 {
            let refused = match method {
                "list" => agent.list(list("kind-a", "pods", &[])).await.map(drop),
                "get" => agent.get(get("pods", Some("a"), "p", &[])).await.map(drop),
                "describe" => agent
                    .describe(describe("pods", Some("a"), "p"))
                    .await
                    .map(drop),
                "events" => agent.events(events(None, Some("a"), None)).await.map(drop),
                "logs" => agent.logs(logs("pods", "p", None)).await.map(drop),
                "schema" => agent.schema(schema("deployments")).await.map(drop),
                "access" => agent
                    .access(access(&[("get", "pods", Some("a"), None)]))
                    .await
                    .map(drop),
                _ => agent.open(open_pod()).await.map(drop),
            };
            assert_eq!(
                refused_by_policy(&refused.unwrap_err()),
                BlockReason::NoGrant,
                "{method}"
            );
        }
        let mut asked = Vec::new();
        while let Ok(event) = heard.try_recv() {
            if let AgentEvent::Asked { label, context, .. } = event {
                asked.push((label, context));
            }
        }
        assert_eq!(
            asked,
            [(method.to_owned(), "kind-a".to_owned())],
            "{method}"
        );
    }
}

#[tokio::test]
async fn a_page_hears_a_change_of_the_contexts_which_can_move_a_granted_one() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = cluster.core(data.path()).await;
    let window = windows.open("main");
    let (send, mut heard) = tokio::sync::mpsc::unbounded_channel();
    core.follow_agents(&window, move |event| send.send(event).is_ok());
    let moved = cluster
        .kubeconfig()
        .replace("fake.invalid", "elsewhere.invalid");
    std::fs::write(data.path().join("config"), moved).unwrap();
    let heard = tokio::time::timeout(WAIT, heard.recv()).await.unwrap();
    assert!(matches!(heard, Some(AgentEvent::Changed)), "{heard:?}");
}

#[tokio::test]
async fn an_ask_ends_once_its_context_moves_back_to_the_cluster_of_its_grant() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    let window = windows.open("main");
    let (send, mut heard) = tokio::sync::mpsc::unbounded_channel();
    core.follow_agents(&window, move |event| send.send(event).is_ok());
    let mut heard = async |wanted: fn(&AgentEvent) -> bool| {
        let found = async {
            loop {
                let event = heard.recv().await.unwrap();
                if wanted(&event) {
                    return event;
                }
            }
        };
        tokio::time::timeout(WAIT, found).await.unwrap()
    };
    let config = data.path().join("config");
    let moved = async |kubeconfig: String, back: bool| {
        std::fs::write(&config, kubeconfig).unwrap();
        let read = async {
            while (testing::digest(&core, "kind-a").await == digest) != back {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(WAIT, read).await.unwrap();
    };
    let kubeconfig = cluster.kubeconfig();
    moved(
        kubeconfig.replace("fake.invalid", "elsewhere.invalid"),
        false,
    )
    .await;

    let refused = agent(&core, mine, 1)
        .list(list("kind-a", "pods", &[]))
        .await
        .unwrap_err();
    assert_eq!(refused_by_policy(&refused), BlockReason::NoGrant);
    heard(|event| matches!(event, AgentEvent::Asked { .. })).await;
    moved(kubeconfig, true).await;

    assert_eq!(
        heard(|event| matches!(event, AgentEvent::Dismissed { .. })).await,
        AgentEvent::Dismissed {
            client: mine.to_string(),
            context: "kind-a".to_owned(),
        }
    );
    let later = windows.open("later");
    let (send, mut told) = tokio::sync::mpsc::unbounded_channel();
    core.follow_agents(&later, move |event| send.send(event).is_ok());
    assert!(
        told.try_recv().is_err(),
        "a page that follows later hears no ask"
    );
}

#[tokio::test]
async fn a_page_hears_the_ask_of_a_grant_that_moved_and_each_use_a_call_noted() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    let elsewhere = ClusterDigest::of("anywhere");
    steward
        .give(mine, "kind-b", elsewhere, Namespaces::All, false)
        .unwrap();
    cluster.pod("a", "p");
    let window = windows.open("main");
    let (send, mut heard) = tokio::sync::mpsc::unbounded_channel();
    core.follow_agents(&window, move |event| send.send(event).is_ok());
    let said = |event| match event {
        AgentEvent::Changed => "changed".to_owned(),
        AgentEvent::Asked { context, .. } => format!("asked {context}"),
        other => format!("{other:?}"),
    };
    let next = async |heard: &mut tokio::sync::mpsc::UnboundedReceiver<AgentEvent>| {
        let next = tokio::time::timeout(WAIT, heard.recv()).await;
        said(next.unwrap().unwrap())
    };
    let told = |heard: &mut tokio::sync::mpsc::UnboundedReceiver<AgentEvent>| {
        std::iter::from_fn(|| heard.try_recv().ok())
            .map(said)
            .collect::<Vec<_>>()
    };
    let agent = agent(&core, mine, 1);
    assert_eq!(next(&mut heard).await, "changed", "made and given");

    agent.list(list("kind-a", "pods", &[])).await.unwrap();
    assert_eq!(next(&mut heard).await, "changed", "its first use");
    let used = || {
        let file = std::fs::read(data.path().join("grants.json")).unwrap();
        let file: Value = serde_json::from_slice(&file).unwrap();
        file["clients"][mine.to_string()]["contexts"]["kind-a"]["used"].is_string()
    };
    let written = async {
        while !used() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(WAIT, written)
        .await
        .expect("the grants' file takes the use");
    agent.list(list("kind-a", "pods", &[])).await.unwrap();
    assert!(
        told(&mut heard).is_empty(),
        "no use written within a minute"
    );
    for _ in 0..2 {
        let refused = agent.list(list("kind-b", "pods", &[])).await.unwrap_err();
        assert_eq!(refused_by_policy(&refused), BlockReason::NoGrant);
    }
    assert_eq!(told(&mut heard), ["asked kind-b"]);
}

#[tokio::test]
async fn helm_releases_list_and_get_as_a_kind_masked_where_the_grant_reads() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, only(&["a"]), false)
        .unwrap();
    for (namespace, name, version, status) in [
        ("a", "web", 1, "superseded"),
        ("a", "web", 2, "deployed"),
        ("b", "db", 1, "deployed"),
    ] {
        let release = release(namespace, name, version, status);
        cluster.fake.put(
            "",
            "secrets",
            Some(namespace),
            release_secret(&release, None),
        );
    }
    let broken = release("a", "broken", 3, "failed");
    cluster.fake.put(
        "",
        "secrets",
        Some("a"),
        release_secret(&broken, Some("no release")),
    );
    let mut loose = release_secret(&release("a", "loose", 4, "failed"), Some("no release"));
    loose["metadata"]["labels"]
        .as_object_mut()
        .unwrap()
        .remove("name");
    cluster.fake.put("", "secrets", Some("a"), loose);
    cluster.sent();
    let agent = agent(&core, mine, 1);

    let listed = agent.list(list("kind-a", "releases", &[])).await.unwrap();
    assert_eq!(listed.kind, "releases.helm.sh");
    assert_eq!(
        listed.columns,
        [
            "Revision",
            "Status",
            "Chart",
            "Chart Version",
            "App Version",
            "Updated"
        ]
    );
    assert_eq!(
        names(&listed),
        [
            (Some("a"), "broken"),
            (Some("a"), "sh.helm.release.v1.loose.v4"),
            (Some("a"), "web")
        ]
    );
    let unreadable = |revision: Value| {
        let mut cells = vec![Value::Null; 6];
        cells[..2].clone_from_slice(&[revision, json!("unreadable")]);
        cells
    };
    assert_eq!(listed.rows[0].cells, unreadable(json!(3)));
    assert_eq!(listed.rows[1].cells, unreadable(Value::Null));
    assert_eq!(
        listed.rows[2].cells,
        [
            json!(2),
            json!("deployed"),
            json!("demo"),
            json!("1.2.0"),
            json!("2.0"),
            json!("2026-11-02T10:00:00Z"),
        ]
    );
    let got = agent
        .get(get("releases.helm.sh", Some("a"), "web", &[]))
        .await
        .unwrap();
    let object = Value::Object(got.object.clone());
    assert_eq!(object["metadata"], json!({"name": "web", "namespace": "a"}));
    assert_eq!(
        (&object["apiVersion"], &object["kind"], &object["revision"]),
        (&json!("helm.sh/v1"), &json!("Release"), &json!(2))
    );
    assert_eq!(
        object["values"],
        json!({"debug": false, "password": "<8 bytes>", "replicas": "<1 bytes>", "user": "<10 bytes>"})
    );
    assert_eq!(object["notes"], "Sign in as <hidden> with <hidden>.");
    assert_eq!(
        object["objects"],
        json!([
            {"apiVersion": "v1", "kind": "Secret", "namespace": "a", "name": "db"},
            {"apiVersion": "v1", "kind": "ConfigMap", "namespace": "a", "name": "settings"},
        ])
    );
    assert!(object.get("manifest").is_none(), "{object}");
    let text = serde_json::to_string(&(&listed, &got)).unwrap();
    for value in ["hunter22", "admin-user", "elsewhere"] {
        assert!(!text.contains(value), "{value}: {text}");
    }
    let cut = agent
        .get(get("release", Some("a"), "web", &["$.status"]))
        .await
        .unwrap();
    assert_eq!(
        Value::Object(cut.object),
        json!({"apiVersion": "helm.sh/v1", "kind": "Release", "metadata": {"name": "web", "namespace": "a"}, "status": "deployed"})
    );
    let unreadable = agent
        .get(get("releases", Some("a"), "broken", &[]))
        .await
        .unwrap_err();
    assert_eq!(unreadable.code, ErrorCode::HelmNotARelease);
    let gone = agent
        .get(get("releases", Some("a"), "gone", &[]))
        .await
        .unwrap_err();
    assert_eq!(gone.code, ErrorCode::ServerNotFound);
    for refused in [
        agent
            .describe(describe("releases", Some("a"), "web"))
            .await
            .map(drop),
        agent
            .events(events(Some(("releases", "web")), Some("a"), None))
            .await
            .map(drop),
        agent.schema(schema("releases")).await.map(drop),
    ] {
        assert_eq!(refused.unwrap_err().code, ErrorCode::McpInvalidArgument);
    }
    cluster.sent();

    for refused in [
        agent
            .list(list("kind-a", "releases", &["b"]))
            .await
            .map(drop),
        agent
            .get(get("releases", Some("b"), "db", &[]))
            .await
            .map(drop),
    ] {
        assert_eq!(
            refused_by_policy(&refused.unwrap_err()),
            BlockReason::NoGrant
        );
    }
    let sent = cluster.sent();
    assert!(
        sent.iter().all(|request| !request.contains("secrets")),
        "{sent:?}"
    );

    let got_lines: Vec<Value> = audited_by(data.path(), "mcp", mine)
        .into_iter()
        .filter(|line| line["tool"] == "get")
        .collect();
    assert_eq!(
        (&got_lines[0]["targets"], &got_lines[0]["masked"]),
        (
            &json!([{"kind": "releases.helm.sh", "namespace": "a", "name": "web"}]),
            &json!(3)
        )
    );
    assert_eq!(got_lines[1]["masked"], json!(0), "cut to its status");
}

#[tokio::test]
async fn a_list_of_helm_releases_reads_no_revision_past_what_the_cap_keeps() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, only(&["a"]), false)
        .unwrap();
    for index in 0..500 {
        let release = release("a", &format!("r{index:03}"), 1, "deployed");
        cluster
            .fake
            .put("", "secrets", Some("a"), release_secret(&release, None));
    }
    cluster.sent();

    let listed = agent(&core, mine, 1)
        .list(ListArgs {
            limit: Some(500),
            ..list("kind-a", "releases", &[])
        })
        .await
        .unwrap();

    let kept = listed.rows.len();
    assert_eq!(listed.rows[kept - 1].name, format!("r{:03}", kept - 1));
    assert_eq!(listed.truncated.and_then(|cut| cut.cap), Some(40_000));
    let read = cluster
        .sent()
        .iter()
        .filter(|request| request.contains("/secrets/sh.helm.release"))
        .count();
    assert!(
        kept < read && read <= kept + 5,
        "{kept} kept of {read} read"
    );
}

#[tokio::test]
async fn a_context_that_needs_a_person_to_sign_in_answers_at_once() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-p", digest, Namespaces::All, false)
        .unwrap();
    cluster.sent();

    let untrusted = tokio::time::timeout(
        WAIT,
        agent(&core, mine, 1).list(list("kind-p", "pods", &[])),
    )
    .await
    .expect("answered at once")
    .unwrap_err();
    assert_eq!(untrusted.code, ErrorCode::CredentialsUntrusted);
    assert_eq!(untrusted.message, "sign in to kind-p in Twigo");

    let review = core.review().await;
    core.trust_plugins(vec![review.plugins[0].plugin.digest.clone()])
        .unwrap();
    for focused in [false, true] {
        windows.focus("main", focused);
        let unsigned = tokio::time::timeout(
            WAIT,
            agent(&core, mine, 1).list(list("kind-p", "pods", &[])),
        )
        .await
        .expect("answered at once")
        .unwrap_err();
        assert_eq!(unsigned.code, ErrorCode::CredentialsSignInNeeded);
        assert_eq!(unsigned.message, "sign in to kind-p in Twigo");
    }
    assert_eq!(cluster.plugin.runs(), 0, "no plugin ran");
    assert!(cluster.sent().is_empty());
}

#[tokio::test]
async fn rows_kept_for_a_person_over_rejected_credentials_answer_no_agent_and_make_no_plan() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = cluster.core(data.path()).await;
    core.space_open("kind-a").await.unwrap();
    core.policy()
        .set_environment("kind-a", Some(Environment::Local))
        .unwrap();
    let main = windows.open("main");
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    cluster.pod("a", "p");
    let pods = Gvr {
        group: String::new(),
        version: "v1".to_owned(),
        resource: "pods".to_owned(),
    };
    let query = ListQuery {
        space: "kind-a".to_owned(),
        gvr: pods.clone(),
        namespaced: true,
        namespaces: vec!["a".to_owned()],
        label_selector: None,
        field_selector: None,
        owners: None,
        text: None,
        name_only: false,
        columns: None,
        sort: None,
        count_by: None,
        group_by: None,
        values: None,
        annotated: false,
    };
    let (send, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let id = core
        .list_subscribe(&main, query.clone(), move |batch| send.send(batch).is_ok())
        .await
        .unwrap();
    let window = SetWindow {
        id,
        start: 0,
        end: 10,
        metrics: false,
        seen: true,
    };
    main.list_set_window(window).unwrap();
    let mut says = async |status: ViewState| {
        let reached = async {
            loop {
                let batch = batches.recv().await.unwrap();
                main.list_ack(Ack { id, seq: batch.seq }).unwrap();
                if batch.status == status {
                    return batch.total;
                }
            }
        };
        tokio::time::timeout(WAIT, reached).await.unwrap()
    };
    let asks = async || {
        agent(&core, mine, 1)
            .list(list("kind-a", "pods", &["a"]))
            .await
            .map(|listed| listed.rows.len())
    };
    let plans = async || {
        let target = ResourceRef {
            gvr: pods.clone(),
            namespaced: true,
            namespace: Some("a".to_owned()),
            name: "p".to_owned(),
        };
        let request = PlanRequest::Delete {
            space: "kind-a".to_owned(),
            targets: vec![target],
        };
        core.command_plan(&main, request).await.map(drop)
    };
    assert_eq!(says(ViewState::Ready).await, 1);
    assert_eq!(asks().await, Ok(1));
    plans().await.unwrap();

    cluster.fake.state().unauthorized.extend([
        "/api/v1/namespaces/a/pods".to_owned(),
        "/api/v1/namespaces/a/pods/p".to_owned(),
    ]);
    cluster.fake.end_watches();
    let rejected = ViewState::Stale {
        cause: ViewState::Unauthorized.refusal(),
    };
    assert_eq!(says(rejected).await, 1);
    assert_eq!(
        asks().await.unwrap_err().code,
        ErrorCode::ServerUnauthorized
    );
    assert_eq!(
        plans().await.unwrap_err().code,
        ErrorCode::ServerUnauthorized
    );

    let quick = core
        .list_query(FirstRows { query, rows: 10 })
        .await
        .unwrap();
    assert!(matches!(quick.status, ViewState::Stale { .. }), "{quick:?}");
    assert_eq!(quick.total, 1);
}

#[tokio::test]
async fn reads_of_secrets_and_helm_releases_answer_at_once_where_a_credential_needs_a_sign_in() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-p", digest, Namespaces::All, false)
        .unwrap();
    cluster.fake.add("secrets", Some("a"), "s");
    let web = release("a", "web", 1, "deployed");
    cluster
        .fake
        .put("", "secrets", Some("a"), release_secret(&web, None));
    let review = core.review().await;
    core.trust_plugins(vec![review.plugins[0].plugin.digest.clone()])
        .unwrap();
    let agent = agent(&core, mine, 1);
    let on_p = |kind: &str, name: &str| GetArgs {
        context: "kind-p".to_owned(),
        ..get(kind, Some("a"), name, &[])
    };
    let secrets = "/api/v1/namespaces/a/secrets";
    let revision = "/api/v1/namespaces/a/secrets/sh.helm.release.v1.web.v1";

    for (read, refused) in [
        ("the Secrets", secrets),
        ("a Secret", "/api/v1/namespaces/a/secrets/s"),
        ("the releases", revision),
        ("a release", secrets),
    ] {
        for focused in [false, true] {
            windows.focus("main", true);
            core.cluster_version("kind-p").await.unwrap();
            windows.focus("main", focused);
            cluster.fake.state().unauthorized = [refused.to_owned()].into();
            let runs = cluster.plugin.runs();
            let call = async {
                match read {
                    "the Secrets" => agent
                        .list(list("kind-p", "secrets", &["a"]))
                        .await
                        .map(drop),
                    "a Secret" => agent.get(on_p("secrets", "s")).await.map(drop),
                    "the releases" => agent
                        .list(list("kind-p", "releases", &["a"]))
                        .await
                        .map(drop),
                    _ => agent.get(on_p("releases", "web")).await.map(drop),
                }
            };
            let what = format!("{read} with the focus {focused}");
            let answered = tokio::time::timeout(WAIT, call).await;
            let unsigned = answered
                .unwrap_or_else(|_| panic!("{what} waited"))
                .unwrap_err();
            assert_eq!(unsigned.code, ErrorCode::CredentialsSignInNeeded, "{what}");
            assert_eq!(unsigned.message, "sign in to kind-p in Twigo", "{what}");
            assert_eq!(cluster.plugin.runs(), runs, "no plugin ran for {what}");
            cluster.fake.state().unauthorized.clear();
        }
    }
}

#[tokio::test]
async fn a_describe_says_what_the_object_page_says_and_the_revisions_its_history_shows() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    cluster.deployment();
    cluster.event("a", ("Deployment", "web"), "ScalingReplicaSet", 1);
    cluster.event("a", ("Pod", "other"), "Pulled", 2);

    let described = agent(&core, mine, 1)
        .describe(describe("deployment", Some("a"), "web"))
        .await
        .unwrap();
    let mut said = Value::Object(described.overview);
    let text = said.to_string();
    assert!(
        text.contains("web-1") && text.contains("ScalingReplicaSet") && !text.contains("Pulled"),
        "{text}"
    );
    let revisions = said["sections"].as_array_mut().unwrap().pop().unwrap();
    assert_eq!(revisions["title"], "Revisions", "{text}");

    let space = core.space_open("kind-a").await.unwrap();
    let window = windows.open("main");
    let (sender, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let object = ObjectQuery {
        space: space.id,
        gvr: Gvr {
            group: "apps".to_owned(),
            version: "v1".to_owned(),
            resource: "deployments".to_owned(),
        },
        namespaced: true,
        namespace: Some("a".to_owned()),
        name: "web".to_owned(),
    };
    let parts = ObjectParts {
        overview: true,
        ..Default::default()
    };
    let id = core
        .object_open(&window, OpenObject { object, parts }, move |batch| {
            sender.send(batch).is_ok()
        })
        .await
        .unwrap();
    let mut shown = Value::Null;
    let _ = tokio::time::timeout(WAIT, async {
        while let Some(batch) = batches.recv().await {
            window.object_ack(Ack { id, seq: batch.seq }).unwrap();
            if let Some(overview) = batch.overview {
                shown = serde_json::to_value(overview).unwrap();
                if shown == said {
                    break;
                }
            }
        }
    })
    .await;
    assert_eq!(shown, said);
}

#[tokio::test]
async fn a_describe_of_a_deployment_lists_no_back_off_events_for_pods_it_does_not_read() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    cluster.deployment();
    cluster.sent();

    agent(&core, mine, 1)
        .describe(describe("deployment", Some("a"), "web"))
        .await
        .unwrap();
    let sent = cluster.sent();
    assert!(
        sent.iter().any(|request| request.contains("/replicasets")),
        "{sent:?}"
    );
    assert!(
        sent.iter().all(|request| !request.contains("BackOff")),
        "{sent:?}"
    );
}

#[tokio::test]
async fn events_come_newest_first_from_where_the_grant_reads() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, only(&["a"]), false)
        .unwrap();
    cluster.deployment();
    cluster.event("a", ("Deployment", "web"), "ScalingReplicaSet", 1);
    cluster.event("a", ("Deployment", "web"), "Scaled", 5);
    cluster.event("a", ("Pod", "other"), "Pulled", 3);
    cluster.event("b", ("Pod", "q"), "Pulled", 4);
    let agent = agent(&core, mine, 1);

    let web = agent
        .events(events(Some(("deployment", "web")), Some("a"), None))
        .await
        .unwrap();
    assert_eq!(reasons(&web), ["Scaled", "ScalingReplicaSet"]);
    assert_eq!(
        web.events[0].regarding,
        Regarding {
            kind: "Deployment".to_owned(),
            namespace: Some("a".to_owned()),
            name: "web".to_owned(),
        }
    );
    assert_eq!(web.truncated, None);
    let namespace = agent
        .events(events(None, Some("a"), Some(2)))
        .await
        .unwrap();
    assert_eq!(reasons(&namespace), ["Scaled", "Pulled"]);
    assert_eq!(
        namespace.truncated,
        Some(Truncated {
            returned: 2,
            narrow_with: vec!["kind".to_owned(), "name".to_owned()],
            cap: None,
        })
    );
    cluster.sent();

    let refused = agent
        .events(events(None, Some("b"), None))
        .await
        .unwrap_err();
    assert_eq!(refused_by_policy(&refused), BlockReason::NoGrant);
    for unclear in [
        events(Some(("pods", "other")), None, None),
        events(None, None, None),
        EventsArgs {
            name: None,
            ..events(Some(("pods", "other")), Some("a"), None)
        },
    ] {
        let refused = agent.events(unclear).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::McpInvalidArgument);
    }
    let sent = cluster.sent();
    assert!(
        sent.iter().all(|request| !request.contains("/events")),
        "{sent:?}"
    );
}

#[tokio::test]
async fn a_node_s_events_are_found_by_its_kind_and_name_from_its_metadata_alone() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    cluster.fake.add("nodes", None, "n1");
    cluster.event("default", ("Node", "n1"), "NodeReady", 1);
    cluster.sent();

    let read = agent(&core, mine, 1)
        .events(events(Some(("nodes", "n1")), None, None))
        .await
        .unwrap();

    assert_eq!(reasons(&read), ["NodeReady"]);
    let sent = cluster.sent();
    assert!(
        sent.iter()
            .any(|request| request.starts_with("/api/v1/nodes?fieldSelector=")),
        "{sent:?}"
    );
}

#[tokio::test]
async fn an_agent_keeps_the_discovery_a_server_answers_and_revalidates_it_from_memory() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    let agent = agent(&core, mine, 1);
    let cached = data.path().join("cache").join("discovery");
    let not_modified = || cluster.fake.state().not_modified;

    agent.list(list("kind-a", "pods", &[])).await.unwrap();
    let stored: Vec<_> = std::fs::read_dir(&cached).unwrap().collect();
    assert_eq!(stored.len(), 1, "the answered discovery is stored");
    std::fs::remove_dir_all(&cached).unwrap();
    let before = not_modified();
    agent.list(list("kind-a", "pods", &[])).await.unwrap();

    assert_eq!(not_modified() - before, 2, "both roots revalidated");
    assert!(!cached.exists(), "nothing answered anew to store");
}

#[tokio::test]
async fn a_schema_comes_from_the_cluster_s_openapi() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    let agent = agent(&core, mine, 1);

    let at = |path: &str| SchemaArgs {
        path: Some(path.to_owned()),
        ..schema("deployments")
    };
    let fields = |node: &SchemaResult| -> Vec<(String, String, Option<String>, bool, bool)> {
        node.fields
            .iter()
            .map(|field| {
                let definition = field.definition.clone();
                (
                    field.name.clone(),
                    field.r#type.clone(),
                    definition,
                    field.required,
                    field.nested,
                )
            })
            .collect()
    };
    let field = |name: &str, kind: &str, definition: Option<&str>, required: bool, nested: bool| {
        (
            name.to_owned(),
            kind.to_owned(),
            definition.map(str::to_owned),
            required,
            nested,
        )
    };

    let root = agent.schema(schema("Deployment")).await.unwrap();
    assert_eq!(
        (
            root.kind.as_str(),
            root.api_version.as_str(),
            root.path.as_str(),
            root.r#type.as_str()
        ),
        ("deployments.apps", "apps/v1", "", "object")
    );
    assert_eq!(
        root.description.as_deref(),
        Some("Deployment enables declarative updates for Pods and ReplicaSets.")
    );
    assert_eq!(
        fields(&root),
        [
            field("apiVersion", "string", None, false, false),
            field("kind", "string", None, false, false),
            field("metadata", "object", Some("ObjectMeta"), false, true),
            field("spec", "object", Some("DeploymentSpec"), true, true),
            field("status", "object", Some("DeploymentStatus"), false, true),
        ]
    );
    let containers = agent
        .schema(at("spec.template.spec.containers"))
        .await
        .unwrap();
    assert_eq!(
        (
            containers.path.as_str(),
            containers.r#type.as_str(),
            containers.definition.as_deref()
        ),
        (
            "spec.template.spec.containers",
            "array of object",
            Some("Container")
        )
    );
    assert!(
        containers
            .description
            .as_deref()
            .unwrap()
            .starts_with("List of containers belonging to the pod.")
    );
    let shown = fields(&containers);
    for expected in [
        field("name", "string", None, true, false),
        field(
            "ports",
            "array of object",
            Some("ContainerPort"),
            false,
            true,
        ),
        field("env", "array of object", Some("EnvVar"), false, true),
        field("args", "array of string", None, false, false),
    ] {
        assert!(shown.contains(&expected), "{expected:?} in {shown:?}");
    }
    assert!(
        containers
            .fields
            .iter()
            .all(|field| field.description.is_some())
    );
    let replicas = agent.schema(at("spec.replicas")).await.unwrap();
    assert_eq!(
        (replicas.r#type.as_str(), replicas.fields.len()),
        ("integer (int32)", 0)
    );
    let surge = agent
        .schema(at("spec.strategy.rollingUpdate.maxSurge"))
        .await
        .unwrap();
    assert_eq!(surge.r#type, "integer or string");
    for wrong in ["spec.nothing", "spec.replicas.more", "spec..template", ""] {
        assert_eq!(
            agent.schema(at(wrong)).await.unwrap_err().code,
            ErrorCode::McpInvalidArgument,
            "{wrong}"
        );
    }

    let stages = agent.schema(schema("stage")).await.unwrap();
    assert_eq!(
        (stages.kind.as_str(), stages.api_version.as_str()),
        ("stages.kwok.x-k8s.io", "kwok.x-k8s.io/v1alpha1")
    );
    assert!(fields(&stages).contains(&field("spec", "object", None, true, true)));
}

#[tokio::test]
async fn access_is_asked_only_where_the_grant_reads_and_never_allowed_unanswered() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, only(&["a", "c"]), false)
        .unwrap();
    cluster.fake.allow(Some("a"), "list", "pods");
    cluster.fake.allow(Some("c"), "get", "pods");
    cluster
        .fake
        .state()
        .reviews_fail
        .insert(Some("c".to_owned()), StatusCode::SERVICE_UNAVAILABLE);
    let agent = agent(&core, mine, 1);
    cluster.sent();

    let answered = agent
        .access(access(&[
            ("list", "pods", Some("a"), None),
            ("delete", "pods", Some("a"), None),
            ("get", "pods", Some("c"), None),
            ("get", "namespaces", None, Some("a")),
        ]))
        .await
        .unwrap();
    let answers: Vec<Answer> = answered.checks.iter().map(|check| check.answer).collect();
    assert_eq!(
        answers,
        [
            Answer::Allowed,
            Answer::Denied,
            Answer::Unknown,
            Answer::Denied
        ]
    );
    assert_eq!(answered.checks[3].check.name.as_deref(), Some("a"));
    let reviews = cluster
        .sent()
        .into_iter()
        .filter(|request| request.contains("selfsubjectaccessreviews"))
        .count();
    assert_eq!(reviews, 4);

    for outside in [
        access(&[
            ("get", "pods", Some("a"), None),
            ("get", "pods", Some("b"), None),
        ]),
        access(&[("list", "pods", None, None)]),
        access(&[("list", "nodes", None, None)]),
        access(&[("get", "namespaces", None, Some("b"))]),
    ] {
        let refused = agent.access(outside).await.unwrap_err();
        assert_eq!(refused_by_policy(&refused), BlockReason::NoGrant);
    }
    let sent = cluster.sent();
    assert!(
        sent.iter()
            .all(|request| !request.contains("selfsubjectaccessreviews")),
        "{sent:?}"
    );

    let mut logs = access(&[
        ("get", "pods", Some("a"), Some("p")),
        ("list", "pods", Some("c"), None),
    ]);
    logs.checks[0].subresource = Some("log".to_owned());
    agent.access(logs).await.unwrap();
    let last = audited(data.path(), "mcp")
        .into_iter()
        .rfind(|line| line["tool"] == "access")
        .unwrap();
    assert_eq!(
        last["targets"],
        json!([
            {"verb": "get", "kind": "pods", "subresource": "log", "namespace": "a", "name": "p"},
            {"verb": "list", "kind": "pods", "namespace": "c"},
        ])
    );
}

#[tokio::test]
async fn a_list_names_and_an_access_asks_at_most_their_bound_and_past_it_sends_nothing() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    let agent = agent(&core, mine, 1);
    let names: Vec<String> = (0..=NAMESPACES).map(|index| format!("n{index}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let checks = |count: usize| access(&vec![("get", "pods", Some("a"), None); count]);
    cluster.sent();

    let over = agent
        .list(list("kind-a", "pods", &names))
        .await
        .unwrap_err();
    assert_eq!(over.code, ErrorCode::McpInvalidArgument);
    let over = agent.access(checks(CHECKS + 1)).await.unwrap_err();
    assert_eq!(over.code, ErrorCode::McpInvalidArgument);
    assert_eq!(cluster.sent(), Vec::<String>::new());

    agent
        .list(list("kind-a", "pods", &names[..NAMESPACES]))
        .await
        .unwrap();
    let asked = agent.access(checks(CHECKS)).await.unwrap();
    assert_eq!(asked.checks.len(), CHECKS);

    let lines: Vec<(Value, usize, Value)> = audited_by(data.path(), "mcp", mine)
        .into_iter()
        .map(|line| {
            let targets = line["targets"].as_array().unwrap().len();
            (line["tool"].clone(), targets, line["code"].clone())
        })
        .collect();
    assert_eq!(
        lines,
        [
            (json!("list"), NAMESPACES, json!("mcp.invalid-argument")),
            (json!("access"), CHECKS, json!("mcp.invalid-argument")),
            (json!("list"), NAMESPACES, Value::Null),
            (json!("access"), CHECKS, Value::Null),
        ]
    );
}

#[tokio::test]
async fn a_kind_a_namespace_or_a_name_past_its_bound_answers_an_invalid_argument_and_sends_nothing()
{
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    cluster.pod("a", "p");
    let agent = agent(&core, mine, 1);
    let (kind, namespace, name) = (
        "k".repeat(NAME + 1),
        "n".repeat(NAMESPACE + 1),
        "p".repeat(NAME + 1),
    );
    cluster.sent();

    for args in [
        get(&kind, Some("a"), "p", &[]),
        get("pods", Some(&namespace), "p", &[]),
        get("pods", Some("a"), &name, &[]),
    ] {
        let refused = agent.get(args).await.unwrap_err();

        assert_eq!(refused.code, ErrorCode::McpInvalidArgument);
        assert!(refused.message.chars().count() <= NAMESPACE, "{refused:?}");
        assert_eq!(cluster.sent(), Vec::<String>::new());
    }
    let table = OpenArgs {
        view: OpenView::List,
        namespace: None,
        name: None,
        namespaces: [namespace.clone()].into(),
        ..open_pod()
    };
    let refused = agent.open(table).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::McpInvalidArgument);
    assert!(refused.message.chars().count() <= NAMESPACE, "{refused:?}");
    assert_eq!(cluster.sent(), Vec::<String>::new());
    for args in [
        get(&kind[..NAME], Some("a"), "p", &[]),
        get("pods", Some(&namespace[..NAMESPACE]), "p", &[]),
        get("pods", Some("a"), &name[..NAME], &[]),
    ] {
        let answered = agent.get(args).await.unwrap_err();

        assert_ne!(answered.code, ErrorCode::McpInvalidArgument, "{answered:?}");
    }
}

#[tokio::test]
async fn a_text_twigo_parses_past_its_bound_answers_an_invalid_argument_and_sends_nothing() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, true)
        .unwrap();
    cluster.fake.put(
        "",
        "pods",
        Some("a"),
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {"name": "p", "namespace": "a", "uid": "p-uid"},
            "spec": {"containers": [{"name": "app"}]},
            "status": {"containerStatuses": [{"name": "app", "state": {"running": {}}}]},
        }),
    );
    let agent = agent(&core, mine, 1);
    let nested = format!("$[?{}@.kind{}]", "(".repeat(1_000), ")".repeat(1_000));
    let kinds = |count: usize| vec!["$.kind"; count];
    let filtered = |filter: String| LogsArgs {
        filter: Some(filter),
        ..logs("pods", "p", None)
    };
    let table = |text: String, namespaces: &[String]| OpenArgs {
        view: OpenView::List,
        namespace: None,
        name: None,
        namespaces: namespaces.iter().cloned().collect(),
        text: Some(text),
        ..open_pod()
    };
    let names: Vec<String> = (0..=NAMESPACES).map(|index| format!("n{index}")).collect();
    let labelled = |selector: String| OpenArgs {
        label_selector: Some(selector),
        ..table("x".to_owned(), &[])
    };
    let requirements = |count: usize| vec!["!x"; count].join(",");
    let long = |length: usize| format!("app in ({})", "a,".repeat((length - 9) / 2));
    let since = |time: String| LogsArgs {
        since_time: Some(time),
        ..logs("pods", "p", None)
    };
    let at = |path: String| SchemaArgs {
        path: Some(path),
        ..schema("deployments")
    };
    cluster.sent();

    let answers = [
        agent
            .get(get("pods", Some("a"), "p", &[&nested]))
            .await
            .err(),
        agent
            .get(get("pods", Some("a"), "p", &kinds(FIELDS + 1)))
            .await
            .err(),
        agent.logs(filtered("x".repeat(FILTER + 1))).await.err(),
        agent.open(table("x".repeat(FILTER + 1), &[])).await.err(),
        agent.open(table("x".to_owned(), &names)).await.err(),
        agent.open(labelled(long(SELECTOR + 2))).await.err(),
        agent
            .open(labelled(requirements(REQUIREMENTS + 1)))
            .await
            .err(),
        agent
            .logs(since(format!(
                "2026-12-04T10:00:00Z[x={}]",
                "a".repeat(TIME)
            )))
            .await
            .err(),
        agent.schema(at("x".repeat(FIELD + 1))).await.err(),
    ];
    let codes: Vec<Option<ErrorCode>> = answers
        .iter()
        .map(|answer| answer.as_ref().map(|error| error.code))
        .collect();
    assert_eq!(codes, [Some(ErrorCode::McpInvalidArgument); 9]);
    assert_eq!(cluster.sent(), Vec::<String>::new());
    for (answer, most) in answers[7..].iter().zip([TIME, FIELD]) {
        let said = &answer.as_ref().unwrap().message;
        assert!(said.chars().count() <= most, "{said}");
    }
    for (refused, most) in [
        (agent.logs(since("x".repeat(TIME))).await.unwrap_err(), TIME),
        (
            agent.schema(at("x".repeat(FIELD))).await.unwrap_err(),
            FIELD,
        ),
    ] {
        assert_eq!(refused.code, ErrorCode::McpInvalidArgument);
        assert!(refused.message.chars().count() <= most, "{refused:?}");
    }

    agent
        .get(get("pods", Some("a"), "p", &kinds(FIELDS)))
        .await
        .unwrap();
    agent.logs(filtered("x".repeat(FILTER))).await.unwrap();
    agent
        .open(table("x".repeat(FILTER), &names[..NAMESPACES]))
        .await
        .unwrap();
    assert!(long(SELECTOR).chars().count() <= SELECTOR);
    agent.open(labelled(long(SELECTOR))).await.unwrap();
    agent
        .open(labelled(requirements(REQUIREMENTS)))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_table_s_text_from_an_agent_is_a_substring_and_a_regex_opens_nothing() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    let window = windows.open("main");
    let (send, mut heard) = tokio::sync::mpsc::unbounded_channel();
    core.follow_agents(&window, move |event| send.send(event).is_ok());
    let mut opens = || {
        std::iter::from_fn(|| heard.try_recv().ok())
            .filter(|event| matches!(event, AgentEvent::Open { .. }))
            .count()
    };
    let agent = agent(&core, mine, 1);
    let table = |text: &str| OpenArgs {
        view: OpenView::List,
        namespace: None,
        name: None,
        text: Some(text.to_owned()),
        ..open_pod()
    };
    cluster.sent();

    for text in ["/web-\\d/", "!/web/", " /web/ "] {
        let refused = agent.open(table(text)).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::McpInvalidArgument, "{text}");
    }
    assert_eq!(cluster.sent(), Vec::<String>::new());
    assert_eq!(opens(), 0);

    for text in ["/web", "web/", "!web"] {
        assert!(agent.open(table(text)).await.unwrap().opened, "{text}");
    }
    assert_eq!(opens(), 3);
}

#[tokio::test]
async fn a_check_of_helm_releases_asks_about_the_secrets_they_are_read_from() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, only(&["a", "c", "d"]), false)
        .unwrap();
    cluster.fake.allow(Some("a"), "list", "secrets");
    cluster.fake.allow(Some("a"), "get", "secrets");
    cluster.fake.allow(Some("c"), "list", "secrets");
    cluster.fake.allow(Some("d"), "list", "secrets");
    cluster
        .fake
        .state()
        .reviews_fail
        .insert(Some("d".to_owned()), StatusCode::SERVICE_UNAVAILABLE);
    let agent = agent(&core, mine, 1);
    cluster.sent();

    let answered = agent
        .access(access(&[
            ("get", "releases", Some("a"), None),
            ("list", "releases.helm.sh", Some("a"), None),
            ("list", "release", Some("c"), None),
            ("get", "releases", Some("d"), None),
        ]))
        .await
        .unwrap();
    let answers: Vec<Answer> = answered.checks.iter().map(|check| check.answer).collect();
    assert_eq!(
        answers,
        [
            Answer::Allowed,
            Answer::Allowed,
            Answer::Denied,
            Answer::Unknown
        ]
    );
    let reviews = cluster
        .sent()
        .into_iter()
        .filter(|request| request.contains("selfsubjectaccessreviews"))
        .count();
    assert_eq!(reviews, 8);

    let refused = agent
        .access(access(&[("list", "releases", Some("b"), None)]))
        .await
        .unwrap_err();
    assert_eq!(refused_by_policy(&refused), BlockReason::NoGrant);
    for invalid in [
        access(&[("watch", "releases", Some("a"), None)]),
        access(&[("get", "releases", Some("a"), Some("web"))]),
    ] {
        let refused = agent.access(invalid).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::McpInvalidArgument);
    }
    let sent = cluster.sent();
    assert!(
        sent.iter()
            .all(|request| !request.contains("selfsubjectaccessreviews")),
        "{sent:?}"
    );
}

#[tokio::test]
async fn the_audit_log_has_a_line_for_each_call_and_each_refused_request_and_no_filter() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, only(&["a"]), false)
        .unwrap();
    cluster.pod("a", "p");
    cluster.fake.put(
        "",
        "configmaps",
        Some("a"),
        json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {"name": "sh.helm.release.v1.web.v1", "namespace": "a", "labels": {"owner": "helm"}},
            "data": {"release": "H4sIAAAA"},
        }),
    );
    let agent = agent(&core, mine, 7);

    agent
        .list(ListArgs {
            label_selector: Some("app=the-label".to_owned()),
            field_selector: Some("metadata.name=p".to_owned()),
            ..list("kind-a", "pods", &["a"])
        })
        .await
        .unwrap();
    agent
        .get(get("pods", Some("a"), "p", &["$.spec.theField"]))
        .await
        .unwrap();
    agent
        .get(get(
            "configmaps",
            Some("a"),
            "sh.helm.release.v1.web.v1",
            &[],
        ))
        .await
        .unwrap();
    agent
        .list(list("kind-a", "pods", &["b"]))
        .await
        .unwrap_err();
    agent.list(list("kind-b", "pods", &[])).await.unwrap_err();
    agent
        .get(get("pods", Some("a"), "gone", &[]))
        .await
        .unwrap_err();
    agent.contexts(ContextsArgs {}).await.unwrap();
    agent.open(open_pod()).await.unwrap();

    let audit = std::fs::read_to_string(data.path().join("audit.jsonl")).unwrap();
    for withheld in ["the-label", "metadata.name=p", "theField", "H4sIAAAA"] {
        assert!(!audit.contains(withheld), "{withheld}: {audit}");
    }
    let lines: Vec<Value> = audit
        .lines()
        .map(|line| {
            let mut line: Value = serde_json::from_str(line).unwrap();
            line.as_object_mut().unwrap().remove("at");
            line
        })
        .filter(|line| line["client"] == json!(mine))
        .filter(|line| line["event"] == "mcp" || line["event"] == "request")
        .collect();
    let mode = json!(core.policy().access("kind-a").mode);
    let on = |tool: &str, targets: Value, outcome: Value| {
        let mut line = json!({
            "event": "mcp", "client": mine, "label": "mine", "session": 7, "tool": tool,
            "context": "kind-a", "cluster": digest, "mode": mode, "targets": targets,
        });
        line.as_object_mut()
            .unwrap()
            .extend(outcome.as_object().unwrap().clone());
        line
    };
    let pod = json!([{"kind": "pods", "namespace": "a", "name": "p"}]);
    assert_eq!(
        lines,
        [
            on(
                "list",
                json!([{"kind": "pods", "namespace": "a"}]),
                json!({"outcome": "answered", "items": 0, "masked": 0}),
            ),
            on(
                "get",
                pod.clone(),
                json!({"outcome": "answered", "items": 1, "masked": 0}),
            ),
            on(
                "get",
                json!([{"kind": "configmaps", "namespace": "a", "name": "sh.helm.release.v1.web.v1"}]),
                json!({"outcome": "answered", "items": 1, "masked": 1}),
            ),
            on(
                "list",
                json!([{"kind": "pods", "namespace": "b"}]),
                json!({"outcome": "refused", "reason": "noGrant"}),
            ),
            json!({
                "event": "mcp", "client": mine, "label": "mine", "session": 7, "tool": "list",
                "context": "kind-b", "mode": json!(core.policy().access("kind-b").mode),
                "targets": [{"kind": "pods"}], "outcome": "refused", "reason": "noGrant",
            }),
            on(
                "get",
                json!([{"kind": "pods", "namespace": "a", "name": "gone"}]),
                json!({"outcome": "failed", "code": "server.not-found"}),
            ),
            json!({
                "event": "mcp", "client": mine, "label": "mine", "session": 7,
                "tool": "contexts", "outcome": "answered", "items": 3, "masked": 0,
            }),
            on(
                "open_in_twigo",
                pod.clone(),
                json!({"outcome": "answered", "items": 0, "masked": 0}),
            ),
        ]
    );
}

#[tokio::test]
async fn a_result_comes_within_the_cap_and_its_audit_line_counts_what_came() {
    const CAP: usize = 40_000;
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    let long = |index: usize| format!("s{index:0>6}{}", "x".repeat(230));
    for index in 0..400 {
        cluster.fake.put(
            "",
            "secrets",
            Some("a"),
            json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": {"name": long(index), "namespace": "a"},
                "data": {"password": "aHVudGVyMjI=", "user": "YWRtaW4="},
            }),
        );
    }
    cluster.fake.put(
        "",
        "configmaps",
        Some("a"),
        json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {"name": "fat", "namespace": "a"},
            "data": {"note": "y".repeat(50_000)},
        }),
    );
    let agent = agent(&core, mine, 1);
    cluster.sent();

    let listed = agent
        .list(ListArgs {
            limit: Some(500),
            ..list("kind-a", "secrets", &[])
        })
        .await
        .unwrap();
    let size = serde_json::to_string(&listed).unwrap().chars().count();
    let kept = listed.rows.len();
    assert!(size <= CAP && 0 < kept && kept < 400, "{size} {kept}");
    assert_eq!(listed.rows[0].name, long(0));
    let narrow_with = ["namespaces", "labelSelector", "fieldSelector", "limit"].map(str::to_owned);
    assert_eq!(
        listed.truncated,
        Some(Truncated {
            returned: kept as u32,
            narrow_with: narrow_with.to_vec(),
            cap: Some(CAP as u32),
        })
    );
    let asked: usize = cluster
        .sent()
        .iter()
        .filter(|request| request.starts_with("/api/v1/secrets?"))
        .map(|request| {
            let limit = request.split("limit=").nth(1).unwrap();
            limit.split('&').next().unwrap().parse::<usize>().unwrap()
        })
        .sum();
    assert!(
        kept < asked && asked <= kept + 50,
        "{asked} asked for {kept} kept"
    );
    let few = agent
        .list(ListArgs {
            limit: Some(3),
            ..list("kind-a", "secrets", &[])
        })
        .await
        .unwrap();
    assert_eq!(few.rows.len(), 3);
    assert_eq!(
        few.truncated,
        Some(Truncated {
            returned: 3,
            narrow_with: narrow_with[..3].to_vec(),
            cap: None,
        })
    );
    let fat = agent
        .get(get("configmaps", Some("a"), "fat", &[]))
        .await
        .unwrap_err();
    assert_eq!(fat.code, ErrorCode::McpTooLarge);

    let outcomes: Vec<Value> = audited_by(data.path(), "mcp", mine)
        .into_iter()
        .map(|line| {
            json!([
                line["tool"],
                line["outcome"],
                line["items"],
                line["masked"],
                line["code"]
            ])
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            json!(["list", "answered", kept, 2 * kept, null]),
            json!(["list", "answered", 3, 6, null]),
            json!(["get", "failed", null, null, "mcp.too-large"]),
        ]
    );
}

#[tokio::test]
async fn text_past_a_uri_s_limit_answers_an_invalid_argument_and_sends_nothing() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, true)
        .unwrap();
    cluster.pod("a", "p");
    let agent = agent(&core, mine, 1);
    let long = "a".repeat(70_000);
    cluster.sent();

    let answers = [
        agent.get(get("pods", Some("a"), &long, &[])).await.err(),
        agent.get(get("pods", Some(&long), "p", &[])).await.err(),
        agent.get(get("secrets", Some("a"), &long, &[])).await.err(),
        agent.list(list("kind-a", "pods", &[&long])).await.err(),
        agent
            .list(ListArgs {
                label_selector: Some(long.clone()),
                ..list("kind-a", "pods", &["a"])
            })
            .await
            .err(),
        agent
            .list(ListArgs {
                field_selector: Some(long.clone()),
                ..list("kind-a", "pods", &["a"])
            })
            .await
            .err(),
        agent
            .describe(describe("pods", Some("a"), &long))
            .await
            .err(),
        agent
            .events(events(Some(("pods", &long)), Some("a"), None))
            .await
            .err(),
        agent.logs(logs("pods", &long, None)).await.err(),
        agent
            .open(OpenArgs {
                name: Some(long.clone()),
                ..open_pod()
            })
            .await
            .err(),
        agent
            .open(OpenArgs {
                view: OpenView::List,
                namespace: None,
                name: None,
                namespaces: [long.clone()].into(),
                ..open_pod()
            })
            .await
            .err(),
    ];
    let codes: Vec<Option<ErrorCode>> = answers
        .iter()
        .map(|answer| answer.as_ref().map(|error| error.code))
        .collect();
    assert_eq!(codes, [Some(ErrorCode::McpInvalidArgument); 11]);
    let sent = cluster.sent();
    assert!(
        sent.iter().all(|request| !request.contains(&long)),
        "{} requests",
        sent.len()
    );
    agent.get(get("pods", Some("a"), "p", &[])).await.unwrap();

    let codes: Vec<Value> = audited_by(data.path(), "mcp", mine)
        .into_iter()
        .map(|line| line["code"].clone())
        .collect();
    let mut expected = vec![json!("mcp.invalid-argument"); 11];
    expected.push(Value::Null);
    assert_eq!(codes, expected);
}

#[tokio::test]
async fn a_list_forms_the_request_of_each_namespace_before_it_sends_any() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    cluster.pod("a", "p");
    let agent = agent(&core, mine, 1);
    let long = "a".repeat(70_000);
    cluster.sent();

    for (kind, second) in [
        ("pods", long.as_str()),
        ("secrets", &long),
        ("releases.helm.sh", &long),
        ("pods", "x/y"),
        ("releases.helm.sh", ".."),
    ] {
        let refused = agent
            .list(list("kind-a", kind, &["a", second]))
            .await
            .unwrap_err();
        assert_eq!(refused.code, ErrorCode::McpInvalidArgument, "{kind}");
        let sent = cluster.sent();
        assert!(
            sent.iter().all(|request| !request.contains("/namespaces/")),
            "{kind}: {sent:?}"
        );
    }
    let listed = agent.list(list("kind-a", "pods", &["a"])).await.unwrap();
    assert_eq!(names(&listed), [(Some("a"), "p")]);
}

#[tokio::test]
async fn a_list_weighs_each_namespace_against_the_grant_before_it_sends_any() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, only(&["a"]), false)
        .unwrap();
    cluster.pod("a", "p");
    cluster.pod("b", "q");
    let agent = agent(&core, mine, 1);
    cluster.sent();

    for kind in ["pods", "secrets", "releases.helm.sh"] {
        let refused = agent
            .list(list("kind-a", kind, &["a", "b"]))
            .await
            .unwrap_err();
        assert_eq!(refused_by_policy(&refused), BlockReason::NoGrant, "{kind}");
        assert!(refused.blocked.unwrap().target.ends_with(" in b"), "{kind}");
        let sent = cluster.sent();
        assert!(
            sent.iter().all(|request| !request.contains("/namespaces/")),
            "{kind}: {sent:?}"
        );
    }
    let listed = agent.list(list("kind-a", "pods", &["a"])).await.unwrap();
    assert_eq!(names(&listed), [(Some("a"), "p")]);
}

#[tokio::test]
async fn a_call_dropped_before_it_ends_is_audited_as_cancelled() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    cluster.fake.state().discovery_hangs = true;
    let agent = agent(&core, mine, 5);

    let cut = tokio::time::timeout(
        Duration::from_millis(200),
        agent.list(list("kind-a", "pods", &[])),
    )
    .await;
    assert!(cut.is_err(), "the call waits on discovery");

    let lines: Vec<Value> = audited_by(data.path(), "mcp", mine)
        .into_iter()
        .map(|mut line| {
            line.as_object_mut().unwrap().remove("at");
            line
        })
        .collect();
    assert_eq!(
        lines,
        [json!({
            "event": "mcp", "client": mine, "label": "mine", "session": 5, "tool": "list",
            "context": "kind-a", "cluster": digest, "mode": core.policy().access("kind-a").mode,
            "targets": [{"kind": "pods"}], "outcome": "cancelled",
        })]
    );
}

#[tokio::test]
async fn a_call_that_panics_answers_an_internal_panic_and_is_audited() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    cluster.pod("a", "p");
    let agent = agent(&core, mine, 3);

    twigo_panic::inject::arm("agent call", 1);
    let panicked = agent.list(list("kind-a", "pods", &[])).await.unwrap_err();
    assert_eq!(panicked.code, ErrorCode::InternalPanic);
    let listed = agent.list(list("kind-a", "pods", &[])).await.unwrap();
    assert_eq!(names(&listed), [(Some("a"), "p")]);

    let outcomes: Vec<Value> = audited_by(data.path(), "mcp", mine)
        .into_iter()
        .map(|line| json!([line["tool"], line["context"], line["outcome"], line["code"]]))
        .collect();
    assert_eq!(
        outcomes,
        [
            json!(["list", "kind-a", "failed", "internal.panic"]),
            json!(["list", "kind-a", "answered", null]),
        ]
    );
}

#[tokio::test]
async fn an_agent_s_slow_work_leaves_another_client_s_call_and_the_window_answering() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let slow = steward.make_client("slow").unwrap();
    let other = steward.make_client("other").unwrap();
    for client in [slow, other] {
        steward
            .give(client, "kind-a", digest, Namespaces::All, false)
            .unwrap();
    }
    cluster.deployment();
    let (began, ended) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    core.before_agent_work({
        let (began, ended) = (Arc::clone(&began), Arc::clone(&ended));
        move |client| {
            if client == slow {
                began.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_secs(3));
                ended.store(true, Ordering::SeqCst);
            }
        }
    });
    let held = agent(&core, slow, 1);
    let slowly =
        tokio::spawn(async move { held.get(get("deployments", Some("a"), "web", &[])).await });
    while !began.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let answered = agent(&core, other, 2)
        .get(get("deployments", Some("a"), "web", &[]))
        .await
        .unwrap();
    let space = core.space_open("kind-a").await.unwrap();
    let window = windows.open("main");
    let (sender, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let object = ObjectQuery {
        space: space.id,
        gvr: Gvr {
            group: "apps".to_owned(),
            version: "v1".to_owned(),
            resource: "deployments".to_owned(),
        },
        namespaced: true,
        namespace: Some("a".to_owned()),
        name: "web".to_owned(),
    };
    let parts = ObjectParts {
        overview: true,
        ..Default::default()
    };
    core.object_open(&window, OpenObject { object, parts }, move |batch| {
        sender.send(batch).is_ok()
    })
    .await
    .unwrap();
    let shown = tokio::time::timeout(WAIT, async {
        while let Some(batch) = batches.recv().await {
            if batch.overview.is_some() {
                return;
            }
        }
    })
    .await;
    assert!(shown.is_ok(), "the window shows the object's overview");
    assert!(
        !ended.load(Ordering::SeqCst),
        "the other client's call and the window answered while the slow job ran"
    );
    assert_eq!(slowly.await.unwrap().unwrap().object, answered.object);
}

#[tokio::test]
async fn a_call_decodes_each_page_it_reads_as_its_client_s_job_before_it_reads_on() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    cluster.pod("a", "p");
    cluster.pod("b", "q");
    let release = release("a", "web", 1, "deployed");
    cluster
        .fake
        .put("", "secrets", Some("a"), release_secret(&release, None));
    let sent_by_job = Arc::new(Mutex::new(Vec::new()));
    core.before_agent_work({
        let (sent_by_job, fake) = (Arc::clone(&sent_by_job), cluster.fake.clone());
        move |_| {
            let sent: Vec<String> = fake
                .state()
                .requests
                .iter()
                .map(|(_, sent)| sent.clone())
                .collect();
            sent_by_job.lock().unwrap().push(sent);
        }
    });
    let agent = agent(&core, mine, 1);
    let jobs = || std::mem::take(&mut *sent_by_job.lock().unwrap());
    let asked =
        |sent: &[String], path: &str| sent.iter().filter(|sent| sent.starts_with(path)).count();

    let listed = agent
        .list(ListArgs {
            limit: Some(1),
            ..list("kind-a", "pods", &["a", "b"])
        })
        .await
        .unwrap();
    assert!(listed.truncated.is_some(), "b holds a pod past the limit");
    let probes: Vec<usize> = jobs()
        .iter()
        .map(|sent| asked(sent, "/api/v1/namespaces/b/pods"))
        .collect();
    assert_eq!(probes, [0, 1, 1], "a's page, b's probe, then the rows");

    agent
        .get(get("releases.helm.sh", Some("a"), "web", &[]))
        .await
        .unwrap();
    let revision = "/api/v1/namespaces/a/secrets/sh.helm.release.v1.web.v1";
    let revisions: Vec<usize> = jobs().iter().map(|sent| asked(sent, revision)).collect();
    assert_eq!(
        revisions,
        [0, 0, 1, 1],
        "the fields, the release's revisions, the newest, then the answer"
    );
}

#[tokio::test]
async fn a_diff_makes_what_it_reads_into_its_answer_as_its_client_s_jobs() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    cluster.deployment();
    let sent_by_job = Arc::new(Mutex::new(Vec::new()));
    core.before_agent_work({
        let (sent_by_job, fake) = (Arc::clone(&sent_by_job), cluster.fake.clone());
        move |_| {
            let path = "/apis/apps/v1/namespaces/a/deployments/web";
            let state = fake.state();
            let sent = state.requests.iter().map(|(_, sent)| sent);
            let reads = sent.clone().filter(|sent| *sent == path).count();
            let dry_runs = sent.filter(|sent| sent.starts_with("PATCH ")).count();
            sent_by_job.lock().unwrap().push((reads, dry_runs));
        }
    });
    let agent = agent(&core, mine, 1);
    let replicas = |count: u32| {
        let patch = json!([{"op": "replace", "path": "/spec/replicas", "value": count}]);
        testing::update("kind-a", "deployments", Some("a"), "web", patch)
    };

    let changed = agent.diff(replicas(3)).await.unwrap();

    assert_eq!(changed["outcome"]["type"], "changed");
    assert_eq!(
        std::mem::take(&mut *sent_by_job.lock().unwrap()),
        [(1, 0), (1, 0), (1, 0), (1, 0), (1, 1), (1, 1), (1, 1)],
        "the patch and both views of the object read, the schema's kind, the build, the \
         request, the decode of the dry run's answer, both sides of it, then the diff"
    );
    cluster.refuse_writes(json!({
        "kind": "Status",
        "apiVersion": "v1",
        "status": "Failure",
        "message": "Deployment.apps \"web\" is invalid",
        "reason": "Invalid",
        "details": {"causes": [{"reason": "FieldValueInvalid", "message": "Invalid value", "field": "spec.replicas"}]},
        "code": 422,
    }));
    cluster.sent();

    let invalid = agent.diff(replicas(4)).await.unwrap();

    assert_eq!(invalid["outcome"]["type"], "invalid");
    assert_eq!(
        *sent_by_job.lock().unwrap(),
        [(1, 0), (1, 0), (1, 0), (1, 0), (1, 1), (1, 1), (1, 1)],
        "the patch and both views of the object read, the schema's kind, the build, the \
         request, the decode of the dry run's refusal, its scrubbed message and its causes, \
         then the fields it names"
    );
}

#[tokio::test]
async fn an_agent_s_work_runs_one_job_of_a_client_and_two_of_all_at_once_a_cancel_included() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let clients = ["a", "b", "c"].map(|label| steward.make_client(label).unwrap());
    for client in clients {
        steward
            .give(client, "kind-a", digest, Namespaces::All, false)
            .unwrap();
    }
    cluster.deployment();
    let running = Arc::new(Mutex::new(Vec::new()));
    let peaks = Arc::new(Mutex::new((0, 0)));
    let began = Arc::new(AtomicBool::new(false));
    core.before_agent_work({
        let (running, peaks, began) =
            (Arc::clone(&running), Arc::clone(&peaks), Arc::clone(&began));
        move |client| {
            began.store(true, Ordering::SeqCst);
            {
                let mut running = running.lock().unwrap();
                running.push(client);
                let mine = running.iter().filter(|&&each| each == client).count();
                let mut peaks = peaks.lock().unwrap();
                *peaks = (peaks.0.max(mine), peaks.1.max(running.len()));
            }
            std::thread::sleep(Duration::from_millis(300));
            let mut running = running.lock().unwrap();
            let at = running.iter().position(|&each| each == client).unwrap();
            running.remove(at);
        }
    });
    let read = || get("deployments", Some("a"), "web", &[]);
    let first = agent(&core, clients[0], 1);
    let cancelled = tokio::spawn(async move { first.get(read()).await });
    while !began.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    cancelled.abort();
    agent(&core, clients[0], 2).get(read()).await.unwrap();
    assert_eq!(
        peaks.lock().unwrap().0,
        1,
        "a cancelled call's job keeps its client's turn"
    );

    let [a, b, c] =
        [(0, 3), (1, 4), (2, 5)].map(|(at, session)| agent(&core, clients[at], session));
    let (a, b, c) = tokio::join!(a.get(read()), b.get(read()), c.get(read()));
    assert!(a.is_ok() && b.is_ok() && c.is_ok());
    assert_eq!(
        *peaks.lock().unwrap(),
        (1, 2),
        "one job of a client, two of all"
    );
}

#[tokio::test]
async fn a_describe_says_the_release_that_helm_keeps_in_a_config_map_masked_at_its_size() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = testing::digest(&core, "kind-a").await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    let release = STANDARD.encode("a release, gzipped as Helm keeps it");
    let tiller = json!({"NAME": "web", "OWNER": "TILLER", "STATUS": "DEPLOYED", "VERSION": "1"});
    let helm = json!({"name": "web", "owner": "helm", "status": "deployed", "version": "1"});
    for (name, labels) in [("tiller", tiller), ("helm", helm)] {
        cluster.fake.put(
            "",
            "configmaps",
            Some("a"),
            json!({
                "apiVersion": "v1",
                "kind": "ConfigMap",
                "metadata": {
                    "name": name,
                    "namespace": "a",
                    "uid": format!("{name}-uid"),
                    "labels": labels,
                },
                "data": {"release": release},
            }),
        );

        let described = agent(&core, mine, 1)
            .describe(describe("configmaps", Some("a"), name))
            .await
            .unwrap();
        let blocks: Vec<&Value> = described.overview["sections"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|section| section["blocks"].as_array().unwrap())
            .filter(|block| block["type"] == "data")
            .collect();
        assert_eq!(
            blocks,
            [&json!({
                "type": "data",
                "entries": [{"key": "release", "bytes": release.len(), "binary": false}],
                "readable": false,
            })],
            "{name}"
        );
    }
    let masked: Vec<Value> = audited_by(data.path(), "mcp", mine)
        .into_iter()
        .map(|line| line["masked"].clone())
        .collect();
    assert_eq!(masked, [json!(1), json!(1)]);
}
