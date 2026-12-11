//! The hub against a kind cluster, on every supported release: the list
//! path, a forced `410 Gone`, a ServiceAccount that may not list
//! cluster-wide, a selection of namespaces that never lists the cluster,
//! and an Object upstream through an edit.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::AsyncBufReadExt;
use k8s_openapi::api::authentication::v1::TokenRequest;
use k8s_openapi::api::core::v1::{ConfigMap, Namespace, Pod, ServiceAccount};
use k8s_openapi::api::rbac::v1::{ClusterRole, ClusterRoleBinding, Role, RoleBinding};
use k8s_openapi::apiextensions_apiserver::pkg::apis::apiextensions::v1::CustomResourceDefinition;
use kube::api::{
    ApiResource, DeleteParams, DynamicObject, ListParams, Patch, PatchParams, PostParams,
};
use kube::config::AuthInfo;
use kube::core::GroupVersionKind;
use kube::{Api, Config};
use serde_json::json;
use twigo_ipc::{Part, PartState, Parts};
use twigo_kube::client::{Budgets, Clients, Gate, Options};

use super::*;
use crate::decode::{Decode, Event};
use crate::request::{self, Collection, Format, WatchFrom};
use crate::store::Item;
use crate::table::TableDecoder;
use crate::upstream::{self, Env, Upstream};

/// Held by a test that needs the cluster's discovery unchanged, and by one
/// that changes it, as a CRD does, until discovery has stopped changing.
pub(crate) static CLUSTER_DISCOVERY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const POD_COLUMNS: [&str; 9] = [
    "Name",
    "Ready",
    "Status",
    "Restarts",
    "Age",
    "IP",
    "Node",
    "Nominated Node",
    "Readiness Gates",
];

pub(crate) struct Live {
    pub(crate) config: Config,
    pub(crate) context: String,
    pub(crate) admin: kube::Client,
}

pub(crate) async fn live() -> Live {
    let twigo_kube::testing::Cluster {
        context, config, ..
    } = twigo_kube::testing::cluster().await;
    let admin = twigo_kube::testing::clients(&config).api;
    Live {
        config,
        context,
        admin,
    }
}

impl Live {
    /// Changes `pod` until the server answers a watch of `path` from
    /// version 1 with 410. The watch cache keeps every event since it
    /// listed, near the start of a young cluster, until its buffer is full
    /// while its oldest event is older than 75 s (`watch_cache_history.go`
    /// of Kubernetes v1.37.0, `resizeCacheLocked` and `GetIntervalLocked`).
    async fn expire_version_1(&self, namespace: &str, pod: &str, path: &str) {
        let pods = Api::<Pod>::namespaced(self.admin.clone(), namespace);
        let expired = async {
            for round in 0u32.. {
                let watch =
                    request::watch(&Collection::table(path), WatchFrom::ResourceVersion("1"), 5)
                        .unwrap();
                let mut lines = Box::pin(self.admin.request_stream(watch).await.unwrap());
                let mut first = Vec::new();
                lines.read_until(b'\n', &mut first).await.unwrap();
                if let Event::Error(status) = TableDecoder::new("pods")
                    .decode_event(&first, jiff::Timestamp::now())
                    .unwrap()
                {
                    assert_eq!(status.code, 410);
                    return;
                }
                drop(lines);
                for change in 0..100 {
                    let patch = json!({ "metadata": { "labels": { "churn": format!("{round}-{change}") } } });
                    pods.patch(pod, &PatchParams::default(), &Patch::Merge(&patch))
                        .await
                        .unwrap();
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(180), expired)
            .await
            .expect("the watch cache lets version 1 go within three minutes");
    }

    /// The hub over clients of `config`, the admin's unless given.
    pub(crate) fn hub(&self, config: Option<&Config>) -> (Hub, Arc<Clients>) {
        self.hub_with(config, Options::default())
    }

    fn hub_with(&self, config: Option<&Config>, options: Options) -> (Hub, Arc<Clients>) {
        let clients = Arc::new(
            Clients::new(
                config.unwrap_or(&self.config),
                Gate::unrestricted(),
                options,
            )
            .unwrap(),
        );
        let connect: Connect = {
            let clients = Arc::clone(&clients);
            Arc::new(move |_context| {
                let clients = Arc::clone(&clients);
                Box::pin(async move { Ok(clients) })
            })
        };
        (Hub::new(connect), clients)
    }

    /// The config of `live`'s cluster over the token of a new service account.
    async fn as_account(&self, home: &str, name: &str) -> Config {
        let accounts = Api::<ServiceAccount>::namespaced(self.admin.clone(), home);
        let account: ServiceAccount =
            serde_json::from_value(json!({ "metadata": { "name": name } })).unwrap();
        accounts
            .create(&PostParams::default(), &account)
            .await
            .unwrap();
        let request: TokenRequest =
            serde_json::from_value(json!({ "spec": { "audiences": [] } })).unwrap();
        let token = accounts
            .create_token_request(name, &PostParams::default(), &request)
            .await
            .unwrap()
            .status
            .unwrap()
            .token
            .expect("a token");
        let mut config = self.config.clone();
        config.auth_info = AuthInfo {
            token: Some(token.into()),
            ..AuthInfo::default()
        };
        config
    }

    async fn allow_pods_in(&self, namespace: &str, home: &str, account: &str) {
        let role: Role = serde_json::from_value(json!({
            "metadata": { "name": "pods" },
            "rules": [{ "apiGroups": [""], "resources": ["pods"], "verbs": ["list", "watch"] }]
        }))
        .unwrap();
        Api::<Role>::namespaced(self.admin.clone(), namespace)
            .create(&PostParams::default(), &role)
            .await
            .unwrap();
        let binding: RoleBinding = serde_json::from_value(json!({
            "metadata": { "name": format!("{account}-pods") },
            "roleRef": { "apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": "pods" },
            "subjects": [{ "kind": "ServiceAccount", "name": account, "namespace": home }]
        }))
        .unwrap();
        Api::<RoleBinding>::namespaced(self.admin.clone(), namespace)
            .create(&PostParams::default(), &binding)
            .await
            .unwrap();
    }

    async fn allow_everywhere(
        &self,
        name: &str,
        resource: &str,
        verbs: &[&str],
        home: &str,
        account: &str,
    ) {
        let role: ClusterRole = serde_json::from_value(json!({
            "metadata": { "name": name },
            "rules": [{ "apiGroups": [""], "resources": [resource], "verbs": verbs }]
        }))
        .unwrap();
        Api::<ClusterRole>::all(self.admin.clone())
            .create(&PostParams::default(), &role)
            .await
            .unwrap();
        let binding: ClusterRoleBinding = serde_json::from_value(json!({
            "metadata": { "name": name },
            "roleRef": { "apiGroup": "rbac.authorization.k8s.io", "kind": "ClusterRole", "name": name },
            "subjects": [{ "kind": "ServiceAccount", "name": account, "namespace": home }]
        }))
        .unwrap();
        Api::<ClusterRoleBinding>::all(self.admin.clone())
            .create(&PostParams::default(), &binding)
            .await
            .unwrap();
    }

    async fn revoke_everywhere(&self, name: &str) {
        Api::<ClusterRoleBinding>::all(self.admin.clone())
            .delete(name, &DeleteParams::default())
            .await
            .unwrap();
        Api::<ClusterRole>::all(self.admin.clone())
            .delete(name, &DeleteParams::default())
            .await
            .unwrap();
    }

    async fn minor(&self) -> u32 {
        let info = self.admin.apiserver_version().await.unwrap();
        info.minor.trim_end_matches('+').parse().unwrap()
    }

    async fn namespace(&self, prefix: &str) -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .subsec_nanos();
        let name = format!("{prefix}-{nanos}");
        let namespace: Namespace =
            serde_json::from_value(json!({ "metadata": { "name": name } })).unwrap();
        Api::<Namespace>::all(self.admin.clone())
            .create(&PostParams::default(), &namespace)
            .await
            .unwrap();
        name
    }

    async fn delete_namespace(&self, name: &str) {
        Api::<Namespace>::all(self.admin.clone())
            .delete(name, &DeleteParams::default())
            .await
            .unwrap();
    }

    async fn pod(&self, namespace: &str, name: &str) {
        let pod: Pod = serde_json::from_value(json!({
            "metadata": { "name": name },
            "spec": {
                "nodeName": "kwok-node-0",
                "containers": [{ "name": "app", "image": "fake" }]
            }
        }))
        .unwrap();
        Api::<Pod>::namespaced(self.admin.clone(), namespace)
            .create(&PostParams::default(), &pod)
            .await
            .unwrap();
    }

    /// A namespaced custom resource of a group of its own, which no other test touches.
    async fn widgets(&self, group: &str) -> Resource {
        let name = format!("widgets.{group}");
        let crd: CustomResourceDefinition = serde_json::from_value(json!({
            "metadata": { "name": name },
            "spec": {
                "group": group,
                "scope": "Namespaced",
                "names": { "plural": "widgets", "singular": "widget", "kind": "Widget" },
                "versions": [{
                    "name": "v1",
                    "served": true,
                    "storage": true,
                    "schema": { "openAPIV3Schema": { "type": "object" } }
                }]
            }
        }))
        .unwrap();
        let crds = Api::<CustomResourceDefinition>::all(self.admin.clone());
        crds.create(&PostParams::default(), &crd).await.unwrap();
        let established =
            async {
                loop {
                    let crd = crds.get(&name).await.unwrap();
                    let conditions = crd.status.and_then(|status| status.conditions);
                    if conditions.unwrap_or_default().iter().any(|condition| {
                        condition.type_ == "Established" && condition.status == "True"
                    }) {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            };
        tokio::time::timeout(Duration::from_secs(60), established)
            .await
            .expect("the CRD is established within a minute");
        Resource {
            group: group.to_owned(),
            version: "v1".to_owned(),
            resource: "widgets".to_owned(),
            namespaced: true,
        }
    }

    fn widget_api(&self, widgets: &Resource, namespace: Option<&str>) -> Api<DynamicObject> {
        let kind = GroupVersionKind::gvk(&widgets.group, &widgets.version, "Widget");
        let resource = ApiResource::from_gvk_with_plural(&kind, &widgets.resource);
        match namespace {
            Some(namespace) => Api::namespaced_with(self.admin.clone(), namespace, &resource),
            None => Api::all_with(self.admin.clone(), &resource),
        }
    }

    async fn widget(&self, widgets: &Resource, namespace: &str, name: &str) {
        let widget: DynamicObject = serde_json::from_value(json!({
            "apiVersion": format!("{}/{}", widgets.group, widgets.version),
            "kind": "Widget",
            "metadata": { "name": name },
        }))
        .unwrap();
        self.widget_api(widgets, Some(namespace))
            .create(&PostParams::default(), &widget)
            .await
            .unwrap();
    }

    /// The requests the API server counts for the widgets of `group`, which
    /// `apiserver_request_total` counts once they end and
    /// `apiserver_longrunning_requests` while a watch is under way
    /// ([`RecordLongRunning`]).
    ///
    /// [`RecordLongRunning`]: https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L539-L559
    async fn counted(&self, group: &str) -> Counted {
        let request = http::Request::get("/metrics").body(Vec::new()).unwrap();
        let metrics = self.admin.request_text(request).await.unwrap();
        let sum = |name: &str, scope: &str, verb: &str| -> u64 {
            let (group, scope) = (format!("group=\"{group}\""), format!("scope=\"{scope}\""));
            metrics
                .lines()
                .filter(|line| {
                    line.starts_with(name)
                        && line.contains(&group)
                        && line.contains(&scope)
                        && line.contains(verb)
                })
                .map(|line| line.rsplit(' ').next().unwrap().parse::<f64>().unwrap() as u64)
                .sum()
        };
        let ended = "apiserver_request_total{";
        let under_way = "apiserver_longrunning_requests{";
        Counted {
            cluster: sum(ended, "cluster", "") + sum(under_way, "cluster", ""),
            cluster_watches: sum(under_way, "cluster", "verb=\"WATCH\""),
            namespace_watches: sum(under_way, "namespace", "verb=\"WATCH\""),
        }
    }

    fn query(&self, namespaces: &[&str]) -> Query {
        Query {
            context: self.context.clone(),
            resource: Resource {
                group: String::new(),
                version: "v1".to_owned(),
                resource: "pods".to_owned(),
                namespaced: true,
            },
            format: RowFormat::Table,
            namespaces: namespaces.iter().map(|&name| name.to_owned()).collect(),
            selectors: Selectors::default(),
        }
    }
}

struct Counted {
    cluster: u64,
    cluster_watches: u64,
    namespace_watches: u64,
}

async fn until<T: Item>(
    subscription: &mut Subscription<T>,
    wanted: impl Fn(&Subscription<T>) -> bool,
) {
    let reached = async {
        while !wanted(subscription) {
            subscription.changed().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(60), reached)
        .await
        .unwrap_or_else(|_| {
            panic!(
                "not within a minute; the state is {:?}",
                subscription.state()
            )
        });
}

fn ready<T: Item>(subscription: &Subscription<T>) -> bool {
    subscription.state() == ViewState::Ready
}

fn names(subscription: &Subscription<Row>) -> Vec<String> {
    let mut names: Vec<String> = subscription
        .items()
        .iter()
        .map(|row| row.meta.name.to_string())
        .collect();
    names.sort();
    names
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn lists_stream_on_1_37_and_come_in_pages_before() {
    let live = live().await;
    let namespace = live.namespace("hub-list").await;
    for name in ["p1", "p2", "p3"] {
        live.pod(&namespace, name).await;
    }
    let (hub, clients) = live.hub(None);
    let mut pods = hub.rows(live.query(&[&namespace])).await.unwrap();
    until(&mut pods, ready).await;
    assert_eq!(names(&pods), ["p1", "p2", "p3"]);
    let columns: Vec<String> = pods
        .columns()
        .unwrap()
        .iter()
        .map(|column| column.name.to_string())
        .collect();
    assert_eq!(columns, POD_COLUMNS);
    let streams = hub
        .inner
        .cluster(&ContextName::new(&live.context))
        .streams(&clients, "", "v1");
    assert_eq!(streams, live.minor().await >= 37);

    live.pod(&namespace, "p4").await;
    until(&mut pods, |pods| names(pods).len() == 4).await;
    live.delete_namespace(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_watch_resumed_from_a_compacted_version_relists() {
    let live = live().await;
    let namespace = live.namespace("hub-gone").await;
    live.pod(&namespace, "p1").await;
    live.pod(&namespace, "p2").await;
    let (hub, _clients) = live.hub(None);
    let key = Key {
        context: ContextName::new(&live.context),
        resource: live.query(&[]).resource,
        format: Format::Table,
        scope: Scope::Namespace(namespace.clone()),
        selectors: Selectors::default(),
    };
    let env = || Env {
        connect: Arc::clone(&hub.inner.connect),
        clock: Arc::clone(&hub.inner.clock),
        cluster: hub.inner.cluster(&key.context),
        waiting: Arc::new(|_| {}),
    };
    let upstream = Arc::new(Upstream::<Row>::new());
    let mut state = upstream.state();
    let first = tokio::spawn(upstream::run(
        env(),
        key.spec(),
        TableDecoder::new(&key.resource.name()),
        Arc::clone(&upstream),
    ));
    state
        .wait_for(|state| *state == ViewState::Ready)
        .await
        .unwrap();
    first.abort();
    let p1 = |upstream: &Upstream<Row>| {
        let found = upstream.store.items(|row| &*row.meta.name == "p1");
        Arc::clone(&found[0])
    };
    let listed = p1(&upstream);
    let pods = Api::<Pod>::namespaced(live.admin.clone(), &namespace);
    pods.delete("p2", &DeleteParams::default().grace_period(0))
        .await
        .unwrap();
    let gone = async {
        while pods.get_opt("p2").await.unwrap().is_some() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(60), gone)
        .await
        .expect("kwok lets the pod go within a minute");

    // What makes it a forced 410: the server answers a watch from "1" so.
    live.expire_version_1(&namespace, "p1", &key.spec().path)
        .await;

    let resumed = tokio::spawn(upstream::resume(
        env(),
        key.spec(),
        TableDecoder::new(&key.resource.name()),
        Arc::clone(&upstream),
        "1",
    ));
    // The watch from "1" is accepted, then gets 410 in its body.
    let mut version = upstream.store.version();
    let relisted = async {
        while upstream.store.len() != 1 {
            version.changed().await.unwrap();
        }
    };
    tokio::time::timeout(Duration::from_secs(60), relisted)
        .await
        .expect("p2 dropped within a minute");
    assert!(
        !Arc::ptr_eq(&listed, &p1(&upstream)),
        "a relist, not a watch, dropped it"
    );
    assert_eq!(*state.borrow(), ViewState::Ready);
    resumed.abort();
    live.delete_namespace(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_service_account_without_a_cluster_wide_list_keeps_an_upstream_per_namespace() {
    let live = live().await;
    let mut namespaces = Vec::new();
    for _ in 0..5 {
        namespaces.push(live.namespace("hub-sa").await);
    }
    let home = &namespaces[0];
    for namespace in &namespaces {
        live.allow_pods_in(namespace, home, "viewer").await;
        live.pod(namespace, "p").await;
    }
    let config = live.as_account(home, "viewer").await;

    let (hub, _clients) = live.hub(Some(&config));
    let five: Vec<&str> = namespaces.iter().map(String::as_str).collect();
    let mut pods = hub.rows(live.query(&five)).await.unwrap();
    until(&mut pods, ready).await;
    let mut scopes: Vec<Scope> = namespaces
        .iter()
        .map(|namespace| Scope::Namespace(namespace.clone()))
        .collect();
    scopes.sort_by_key(|scope| format!("{scope:?}"));
    assert_eq!(hub.scopes(), scopes, "one upstream per namespace");
    assert_eq!(pods.items().len(), 5);

    let verb = if live.minor().await >= 37 {
        "watch"
    } else {
        "list"
    };
    let forbidden = ViewState::Forbidden {
        verb: verb.to_owned(),
        resource: "pods".to_owned(),
    };

    let refused = live.namespace("hub-sa").await;
    live.pod(&refused, "p").await;
    let mut six = five.clone();
    six.push(&refused);
    let mut partly = hub.rows(live.query(&six)).await.unwrap();
    let named = Parts {
        count: 6,
        omitted: 0,
        unready: vec![PartState {
            part: Part::Namespace {
                name: refused.clone(),
            },
            state: forbidden.clone(),
            shown: false,
        }],
    };
    until(&mut partly, |partly| {
        let shown = partly.drain_shown(false);
        shown.status == ViewState::Ready && shown.parts == named
    })
    .await;
    assert_eq!(partly.items().len(), 5);
    drop(partly);
    live.delete_namespace(&refused).await;

    let mut all = hub.rows(live.query(&[])).await.unwrap();
    until(&mut all, |all| all.state() == forbidden).await;

    // One that may list pods everywhere shares one cluster-wide upstream.
    let everywhere = format!("{home}-pods");
    live.allow_everywhere(&everywhere, "pods", &["list", "watch"], home, "lister")
        .await;
    let config = live.as_account(home, "lister").await;
    let (hub, clients) = live.hub_with(
        Some(&config),
        Options {
            budgets: Budgets {
                watches: 8,
                ..Budgets::default()
            },
            ..Options::default()
        },
    );
    // The authorizer learns of the binding a moment later.
    let allowed = async {
        let all = Api::<Pod>::all(clients.api.clone());
        while all
            .list(&kube::api::ListParams::default().limit(1))
            .await
            .is_err()
        {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), allowed)
        .await
        .expect("the binding counts within half a minute");
    let mut wide = hub.rows(live.query(&five)).await.unwrap();
    until(&mut wide, ready).await;
    assert_eq!(hub.scopes(), [Scope::Cluster], "the review allowed it");
    assert_eq!(wide.items().len(), 5, "filtered to the five");

    live.revoke_everywhere(&everywhere).await;
    for namespace in &namespaces {
        live.delete_namespace(namespace).await;
    }
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_five_namespace_list_of_a_larger_cluster_never_lists_the_cluster() {
    let _changing = CLUSTER_DISCOVERY.lock().await;
    let live = live().await;
    let group = format!("hub-{}.twigo.io", twigo_kube::testing::unique());
    let widgets = live.widgets(&group).await;
    let mut namespaces = Vec::new();
    for _ in 0..6 {
        namespaces.push(live.namespace("hub-wide").await);
    }
    let (five, others) = namespaces.split_at(5);
    for namespace in five {
        for name in ["w1", "w2"] {
            live.widget(&widgets, namespace, name).await;
        }
    }
    for n in 0..20 {
        live.widget(&widgets, &others[0], &format!("w{n}")).await;
    }

    let collected = async {
        while live.counted(&group).await.cluster_watches == 0 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(120), collected)
        .await
        .expect("the garbage collector watches the CRD cluster-wide within two minutes");
    let before = live.counted(&group).await;

    let (hub, _clients) = live.hub(None);
    let five: Vec<&str> = five.iter().map(String::as_str).collect();
    let mut list = hub
        .rows(Query {
            resource: widgets.clone(),
            ..live.query(&five)
        })
        .await
        .unwrap();
    until(&mut list, |list| ready(list) && list.items().len() == 10).await;
    let mut scopes: Vec<Scope> = five
        .iter()
        .map(|namespace| Scope::Namespace((*namespace).to_owned()))
        .collect();
    scopes.sort_by_key(|scope| format!("{scope:?}"));
    assert_eq!(hub.scopes(), scopes, "an upstream per namespace");
    let watching = async {
        while live.counted(&group).await.namespace_watches != 5 {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), watching)
        .await
        .expect("a watch of each of the five is under way");
    let after = live.counted(&group).await;
    assert_eq!(after.cluster, before.cluster, "no request of the cluster");

    live.widget_api(&widgets, None)
        .list(&ListParams::default().limit(1))
        .await
        .unwrap();
    assert!(
        live.counted(&group).await.cluster > after.cluster,
        "a list of the cluster would have been counted"
    );

    drop(list);
    Api::<CustomResourceDefinition>::all(live.admin.clone())
        .delete(&format!("widgets.{group}"), &DeleteParams::default())
        .await
        .unwrap();
    let gone = async {
        while !twigo_kube::discovery::Discovery::refresh(&live.admin, None)
            .await
            .unwrap()
            .expect("discovery asked without an ETag")
            .versions(&group)
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(60), gone)
        .await
        .expect("the CRD leaves discovery within a minute");
    for namespace in &namespaces {
        live.delete_namespace(namespace).await;
    }
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_service_account_that_may_list_namespaces_reads_all_of_those_it_may_list_pods_in() {
    let live = live().await;
    let namespaces = [
        live.namespace("hub-all").await,
        live.namespace("hub-all").await,
        live.namespace("hub-all").await,
    ];
    let (home, others) = (&namespaces[0], &namespaces[1..]);
    for namespace in &namespaces {
        live.pod(namespace, "p").await;
    }
    let read = [home, &others[0]];
    for namespace in read {
        live.allow_pods_in(namespace, home, "namer").await;
    }
    let name = format!("{home}-namespaces");
    live.allow_everywhere(
        &name,
        "namespaces",
        &["get", "list", "watch"],
        home,
        "namer",
    )
    .await;
    let config = live.as_account(home, "namer").await;

    let (hub, clients) = live.hub(Some(&config));
    // The authorizer learns of the bindings a moment later.
    let allowed = async {
        let one = kube::api::ListParams::default().limit(1);
        for namespace in read {
            let pods = Api::<Pod>::namespaced(clients.api.clone(), namespace);
            while pods.list(&one).await.is_err() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        let namespace_api = Api::<Namespace>::all(clients.api.clone());
        while namespace_api.list(&one).await.is_err() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), allowed)
        .await
        .expect("the bindings count within half a minute");
    let namespace_api = Api::<Namespace>::all(clients.api.clone());
    let every = kube::api::ListParams::default();
    let before = namespace_api.list(&every).await.unwrap().items.len();
    let mut all = hub.rows(live.query(&[])).await.unwrap();
    until(&mut all, |all| {
        let shown = all.drain_shown(false);
        shown.status == ViewState::Ready && shown.parts.count == 2 && shown.parts.unready.is_empty()
    })
    .await;
    let after = namespace_api.list(&every).await.unwrap().items.len();
    let scopes = hub.scopes();
    assert!(
        read.iter()
            .all(|namespace| scopes.contains(&Scope::Namespace((*namespace).clone()))),
        "an upstream for each of the two"
    );
    assert_eq!(all.items().len(), 2, "their pods");
    // The other tests of this binary make and delete namespaces meanwhile.
    let left_out = usize::try_from(all.drain_shown(false).parts.omitted).unwrap() + 2;
    assert!(
        (before.min(after)..=before.max(after)).contains(&left_out),
        "the namespaces of the cluster less the two read: {left_out}, counted {before} then {after}"
    );

    live.revoke_everywhere(&name).await;
    for namespace in &namespaces {
        live.delete_namespace(namespace).await;
    }
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn the_server_keeps_a_label_selected_upstream_to_the_objects_with_the_label() {
    let live = live().await;
    let namespace = live.namespace("hub-labels").await;
    let config_maps = Api::<ConfigMap>::namespaced(live.admin.clone(), &namespace);
    for (name, team) in [
        ("a1", Some("a")),
        ("a2", Some("a")),
        ("b1", Some("b")),
        ("c1", None),
    ] {
        let labels = team.map(|team| json!({ "team": team }));
        let config_map: ConfigMap = serde_json::from_value(json!({
            "metadata": { "name": name, "labels": labels }
        }))
        .unwrap();
        config_maps
            .create(&PostParams::default(), &config_map)
            .await
            .unwrap();
    }
    let (hub, _clients) = live.hub(None);
    let mut query = live.query(&[&namespace]);
    query.resource.resource = "configmaps".to_owned();
    query.format = RowFormat::Metadata;
    query.selectors.label = Some("team=a".to_owned());
    let mut selected = hub.rows(query).await.unwrap();
    until(&mut selected, |selected| {
        ready(selected) && names(selected) == ["a1", "a2"]
    })
    .await;

    let relabel = |team: serde_json::Value| json!({ "metadata": { "labels": { "team": team } } });
    config_maps
        .patch(
            "c1",
            &PatchParams::default(),
            &Patch::Merge(&relabel(json!("a"))),
        )
        .await
        .unwrap();
    until(&mut selected, |selected| {
        names(selected) == ["a1", "a2", "c1"]
    })
    .await;
    config_maps
        .patch(
            "a1",
            &PatchParams::default(),
            &Patch::Merge(&relabel(json!("b"))),
        )
        .await
        .unwrap();
    until(&mut selected, |selected| names(selected) == ["a2", "c1"]).await;
    live.delete_namespace(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn an_object_upstream_follows_an_edit() {
    let live = live().await;
    let namespace = live.namespace("hub-object").await;
    live.pod(&namespace, "p1").await;
    let (hub, _clients) = live.hub(None);
    let resource = live.query(&[]).resource;
    let mut pod = hub
        .object(&live.context, resource, Some(namespace.clone()), "p1")
        .unwrap();
    until(&mut pod, |pod| ready(pod) && pod.items().len() == 1).await;

    let patch = json!({ "metadata": { "labels": { "edited": "yes" } } });
    Api::<Pod>::namespaced(live.admin.clone(), &namespace)
        .patch("p1", &PatchParams::default(), &Patch::Merge(&patch))
        .await
        .unwrap();
    until(&mut pod, |pod| {
        pod.items().iter().any(|object| {
            object
                .meta
                .labels
                .iter()
                .any(|(key, value)| &**key == "edited" && &**value == "yes")
        })
    })
    .await;
    let object = &pod.items()[0];
    let json: serde_json::Value = serde_json::from_str(object.json.get()).unwrap();
    assert_eq!(json["spec"]["nodeName"], "kwok-node-0");
    live.delete_namespace(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn an_events_upstream_follows_the_events_of_one_object() {
    let live = live().await;
    let namespace = live.namespace("hub-events").await;
    live.pod(&namespace, "p1").await;
    live.pod(&namespace, "p2").await;
    let pods = Api::<Pod>::namespaced(live.admin.clone(), &namespace);
    let uid = |pod: Pod| pod.metadata.uid.unwrap();
    let (first, second) = (
        uid(pods.get("p1").await.unwrap()),
        uid(pods.get("p2").await.unwrap()),
    );
    let events: Api<kube::api::DynamicObject> = Api::namespaced_with(
        live.admin.clone(),
        &namespace,
        &kube::api::ApiResource {
            group: "events.k8s.io".to_owned(),
            version: "v1".to_owned(),
            api_version: "events.k8s.io/v1".to_owned(),
            kind: "Event".to_owned(),
            plural: "events".to_owned(),
        },
    );
    let report = |name: &str, pod: &str, uid: &str| {
        serde_json::from_value::<kube::api::DynamicObject>(json!({
            "apiVersion": "events.k8s.io/v1",
            "kind": "Event",
            "metadata": { "name": name },
            "eventTime": "2026-11-02T10:00:00.000000Z",
            "reportingController": "twigo.io/test",
            "reportingInstance": "test",
            "action": "Probe",
            "reason": "Probed",
            "type": "Normal",
            "note": format!("about {pod}"),
            "regarding": { "apiVersion": "v1", "kind": "Pod", "namespace": namespace, "name": pod, "uid": uid },
        }))
        .unwrap()
    };
    events
        .create(&PostParams::default(), &report("e1", "p1", &first))
        .await
        .unwrap();
    let (hub, _clients) = live.hub(None);
    let resource = Resource {
        group: "events.k8s.io".to_owned(),
        version: "v1".to_owned(),
        resource: "events".to_owned(),
        namespaced: true,
    };
    let mut selected = hub
        .selected(
            &live.context,
            resource,
            Some(namespace.clone()),
            Selectors {
                field: Some(format!("regarding.uid={first}")),
                label: None,
            },
        )
        .unwrap();
    until(&mut selected, |events| {
        ready(events) && events.items().len() == 1
    })
    .await;

    events
        .create(&PostParams::default(), &report("e2", "p2", &second))
        .await
        .unwrap();
    events
        .create(&PostParams::default(), &report("e3", "p1", &first))
        .await
        .unwrap();
    until(&mut selected, |events| events.items().len() == 2).await;
    let mut names: Vec<String> = selected
        .items()
        .iter()
        .map(|event| event.meta.name.to_string())
        .collect();
    names.sort();
    assert_eq!(names, ["e1", "e3"], "only the first pod's");
    live.delete_namespace(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn an_object_whose_name_a_selector_would_split_opens() {
    let live = live().await;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let name = format!("twigo-probe-{nanos},reader=x");
    let roles = Api::<ClusterRole>::all(live.admin.clone());
    let role: ClusterRole =
        serde_json::from_value(json!({ "metadata": { "name": name }, "rules": [] })).unwrap();
    roles.create(&PostParams::default(), &role).await.unwrap();
    let (hub, _clients) = live.hub(None);
    let resource = Resource {
        group: "rbac.authorization.k8s.io".to_owned(),
        version: "v1".to_owned(),
        resource: "clusterroles".to_owned(),
        namespaced: false,
    };
    let mut opened = hub.object(&live.context, resource, None, &name).unwrap();
    until(&mut opened, |role| ready(role) && role.items().len() == 1).await;
    assert_eq!(&*opened.items()[0].meta.name, name);
    roles.delete(&name, &DeleteParams::default()).await.unwrap();
}
