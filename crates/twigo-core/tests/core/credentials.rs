//! What a failed sign-in stops, and what brings it back, over the cache's
//! fake and a credential plugin that notes its runs.
//!
//! cargo test -p twigo-core --test core credentials::

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use http::StatusCode;
use serde_json::json;
use tokio::sync::mpsc;
use twigo_cache::fake::Fake;
use twigo_core::testing::{self, Cluster};
use twigo_core::{Core, Started, Window, Windows};
use twigo_ipc::{
    Access, AccessQuery, Ack, Attention, Cell, Changes, CompareRevisions, CompareWorkloadRevisions,
    ComparedPart, Containers, ContextAuth, Discovered, Environment, ErrorCode, ForwardTarget, Gvr,
    LevelFilter, ListBatch, ListQuery, LogSource, LogTarget, LogView, LogWindow, MetricsState,
    ObjectParts, ObjectQuery, OpenLogs, OpenObject, OpenRelease, PlanRequest, PluginStatus,
    ReleaseListQuery, ReleaseParts, ReleaseRef, ResourceRef, SchemaQuery, SetLogWindow, SetParts,
    SetWindow, ShellPod, Since, Sort, SpaceScope, StreamState, SubscriptionId, ViewState,
    WorkloadRef,
};

use crate::Plugin;

const RESOURCES: &str = "/apis";
const REVIEWS: &str = "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews";
const SECRETS: &str = "/api/v1/namespaces/a/secrets";
const USAGE: &str = "/apis/metrics.k8s.io/v1beta1/namespaces/a/pods";

/// A list of a page, which acknowledges each batch as it comes, with what those read said last.
struct List {
    window: Arc<Window>,
    id: SubscriptionId,
    batches: mpsc::UnboundedReceiver<ListBatch>,
    status: Option<ViewState>,
    metrics: Option<MetricsState>,
    total: u32,
    /// The last row to change.
    last_row: Vec<Cell>,
}

impl List {
    async fn open(core: &Core, window: &Arc<Window>, resource: &str, namespaces: &[&str]) -> Self {
        Self::sorted(core, window, resource, namespaces, None).await
    }

    async fn sorted(
        core: &Core,
        window: &Arc<Window>,
        resource: &str,
        namespaces: &[&str],
        sort: Option<Sort>,
    ) -> Self {
        Self::of_resource(core, window, core_resource(resource), namespaces, sort).await
    }

    async fn of_resource(
        core: &Core,
        window: &Arc<Window>,
        gvr: Gvr,
        namespaces: &[&str],
        sort: Option<Sort>,
    ) -> Self {
        let query = ListQuery {
            space: "kind-p".to_owned(),
            gvr,
            namespaced: true,
            namespaces: namespaces.iter().map(|name| (*name).to_owned()).collect(),
            label_selector: None,
            field_selector: None,
            owners: None,
            text: None,
            name_only: false,
            columns: None,
            sort,
            count_by: None,
            group_by: None,
            values: None,
            annotated: false,
        };
        let (sender, batches) = mpsc::unbounded_channel();
        let id = core
            .list_subscribe(window, query, move |batch| sender.send(batch).is_ok())
            .await
            .unwrap();
        Self::of(window, id, batches)
    }

    async fn releases(core: &Core, window: &Arc<Window>, namespaces: &[&str]) -> Self {
        let query = ReleaseListQuery {
            space: "kind-p".to_owned(),
            namespaces: namespaces.iter().map(|name| (*name).to_owned()).collect(),
            text: None,
            columns: None,
            sort: None,
            count_by: None,
            group_by: None,
            values: None,
        };
        let (sender, batches) = mpsc::unbounded_channel();
        let id = core
            .helm_list_subscribe(window, query, move |batch| sender.send(batch).is_ok())
            .await
            .unwrap();
        Self::of(window, id, batches)
    }

    fn of(
        window: &Arc<Window>,
        id: SubscriptionId,
        mut sent: mpsc::UnboundedReceiver<ListBatch>,
    ) -> Self {
        let (read, batches) = mpsc::unbounded_channel();
        let page = Arc::clone(window);
        tokio::spawn(async move {
            while let Some(batch) = sent.recv().await {
                let ack = Ack { id, seq: batch.seq };
                page.list_ack(ack).unwrap();
                if read.send(batch).is_err() {
                    return;
                }
            }
        });
        let list = Self {
            window: Arc::clone(window),
            id,
            batches,
            status: None,
            metrics: None,
            total: 0,
            last_row: Vec::new(),
        };
        list.shows(0..40, false);
        list
    }

    /// Shows `rows`, and reads their usage if `metrics`.
    fn shows(&self, rows: Range<u32>, metrics: bool) {
        let window = SetWindow {
            id: self.id,
            start: rows.start,
            end: rows.end,
            metrics,
            seen: true,
        };
        self.window.list_set_window(window).unwrap();
    }

    async fn until(&mut self, status: ViewState, metrics: Option<MetricsState>) {
        self.says(|list| list.status.as_ref() == Some(&status) && list.metrics == metrics)
            .await;
    }

    async fn says(&mut self, wanted: impl Fn(&Self) -> bool) {
        let reached = async {
            while !wanted(self) {
                let batch = self.batches.recv().await.expect("the list is open");
                self.status = Some(batch.status);
                self.metrics = batch.metrics.or(self.metrics);
                self.total = batch.total;
                if let Some(row) = batch.upserts.last() {
                    self.last_row.clone_from(&row.cells);
                }
            }
        };
        let within = tokio::time::timeout(Duration::from_secs(10), reached).await;
        assert!(
            within.is_ok(),
            "after 10 s it says {:?} with {:?} and {:?}",
            self.status,
            self.metrics,
            self.last_row
        );
    }

    async fn says_nothing_more(&mut self) {
        let more = tokio::time::timeout(Duration::from_millis(500), self.batches.recv()).await;
        assert!(more.is_err(), "{more:?}");
    }
}

fn rejected() -> ViewState {
    ViewState::Stale {
        cause: ViewState::Unauthorized.refusal(),
    }
}

fn core_resource(resource: &str) -> Gvr {
    Gvr {
        group: String::new(),
        version: "v1".to_owned(),
        resource: resource.to_owned(),
    }
}

fn deployments() -> Gvr {
    Gvr {
        group: "apps".to_owned(),
        ..core_resource("deployments")
    }
}

/// A core whose context `kind-p` signs in with `plugin`, which the person trusts, and its window,
/// in front.
async fn trusting(
    plugin: &Plugin,
    cluster: &Cluster,
    data: &Path,
) -> (Started, Windows, Arc<Window>) {
    let kubeconfig = testing::kubeconfig(&[], Some(&plugin.path()));
    let (core, windows) = cluster.core(&kubeconfig, data).await;
    core.space_open("kind-p").await.unwrap();
    let review = core.review().await;
    core.trust_plugins(vec![review.plugins[0].plugin.digest.clone()])
        .unwrap();
    windows.focus("main", true);
    let main = windows.open("main");
    (core, windows, main)
}

/// Has the kubeconfig name `plugin` in place of the last.
fn writes(data: &Path, plugin: &Plugin) {
    let kubeconfig = testing::kubeconfig(&[], Some(&plugin.path()));
    std::fs::write(data.join("config"), kubeconfig).unwrap();
}

/// Has the kubeconfig name `plugin` in place of the last, which the person trusts too.
async fn names(core: &Started, data: &Path, plugin: &Plugin) {
    writes(data, plugin);
    let review = async {
        loop {
            if let [found] = &core.review().await.plugins[..] {
                return found.plugin.digest.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let digest = tokio::time::timeout(Duration::from_secs(10), review)
        .await
        .expect("the kubeconfig is read again within ten seconds");
    core.trust_plugins(vec![digest]).unwrap();
}

/// A cluster that takes no credential for `path` alone.
fn refusing(path: &str) -> Cluster {
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    fake.serve_metrics("v1beta1");
    fake.state().serve("", "pods", "Pod");
    fake.add("pods", Some("a"), "p1");
    answer(fake, &[path], Some(StatusCode::UNAUTHORIZED));
    cluster
}

/// Opens what asks for `path`, and waits until it says that it is refused.
async fn opens(
    path: &str,
    core: &Started,
    main: &Arc<Window>,
) -> (mpsc::UnboundedReceiver<Discovered>, Option<List>) {
    let mut resources = follow(core, main).await;
    if path == RESOURCES {
        assert_eq!(failed(&mut resources).await, ErrorCode::ServerUnauthorized);
        return (resources, None);
    }
    let (resource, namespaces) = match path {
        USAGE => ("pods", &["a"][..]),
        SECRETS => ("secrets", &["a"][..]),
        _ => ("secrets", &[][..]),
    };
    let mut list = List::open(core, main, resource, namespaces).await;
    if path == USAGE {
        list.until(ViewState::Ready, None).await;
        list.shows(0..40, true);
        list.until(ViewState::Ready, Some(MetricsState::Unavailable))
            .await;
    } else {
        list.until(ViewState::Unauthorized, None).await;
    }
    (resources, Some(list))
}

fn overview(usage: bool) -> ObjectParts {
    ObjectParts {
        overview: true,
        usage,
        ..ObjectParts::default()
    }
}

/// Opens the pod `p` of `namespace`, with its usage.
async fn opens_pod(core: &Started, main: &Arc<Window>, namespace: &str) -> SubscriptionId {
    let object = ObjectQuery {
        space: "kind-p".to_owned(),
        gvr: core_resource("pods"),
        namespaced: true,
        namespace: Some(namespace.to_owned()),
        name: "p".to_owned(),
    };
    let parts = overview(true);
    let request = OpenObject { object, parts };
    let (sender, mut sent) = mpsc::unbounded_channel();
    let id = core
        .object_open(main, request, move |batch| sender.send(batch.seq).is_ok())
        .await
        .unwrap();
    let page = Arc::clone(main);
    tokio::spawn(async move {
        while let Some(seq) = sent.recv().await {
            let _closed = page.object_ack(Ack { id, seq });
        }
    });
    id
}

/// Opens the home of all namespaces, which says what needs attention.
async fn opens_home(core: &Started, main: &Arc<Window>) -> mpsc::UnboundedReceiver<Attention> {
    let scope = SpaceScope {
        space: "kind-p".to_owned(),
        namespaces: Vec::new(),
    };
    let (sender, mut sent) = mpsc::unbounded_channel();
    let id = core
        .attention_open(main, scope, move |batch| sender.send(batch).is_ok())
        .await
        .unwrap();
    let (says, said) = mpsc::unbounded_channel();
    let page = Arc::clone(main);
    tokio::spawn(async move {
        while let Some(batch) = sent.recv().await {
            let _closed = page.attention_ack(Ack { id, seq: batch.seq });
            let _unheard = says.send(batch.attention);
        }
    });
    said
}

async fn opens_log(core: &Started, main: &Arc<Window>) -> mpsc::UnboundedReceiver<StreamState> {
    let target = LogTarget {
        space: "kind-p".to_owned(),
        gvr: core_resource("pods"),
        namespace: "a".to_owned(),
        name: "p".to_owned(),
    };
    let source = LogSource {
        containers: Containers::Default,
        pods: None,
        since: Since::Start,
        previous: false,
    };
    let view = LogView {
        level: LevelFilter::All,
        filter: None,
        search: None,
        range: None,
    };
    let request = OpenLogs {
        target,
        source,
        view,
    };
    let (sender, mut sent) = mpsc::unbounded_channel();
    let id = core
        .logs_open(main, request, move |batch| sender.send(batch).is_ok())
        .await
        .unwrap();
    let window = LogWindow::Tail { count: 10 };
    main.logs_set_window(SetLogWindow { id, window }).unwrap();
    let (says, said) = mpsc::unbounded_channel();
    let page = Arc::clone(main);
    tokio::spawn(async move {
        while let Some(batch) = sent.recv().await {
            let _closed = page.logs_ack(Ack { id, seq: batch.seq });
            let pods = batch.pods.into_iter().flatten();
            for container in pods.flat_map(|pod| pod.containers) {
                let _unheard = says.send(container.stream);
            }
        }
    });
    said
}

/// Pods in `count` namespaces, whose usage the cluster takes no credential for, and where it is
/// read.
fn refused_usage(fake: &Fake, count: usize) -> Vec<String> {
    fake.serve_metrics("v1beta1");
    fake.state().serve("", "pods", "Pod");
    fake.allow(None, "list", "pods");
    let namespaces = (0..count).map(|at| format!("n{at:02}"));
    let read = namespaces.map(|namespace| {
        fake.add("pods", Some(&namespace), "p");
        fake.pod_usage(&namespace, "p", &[("main", "1m", "1Mi")]);
        USAGE.replace("/a/", &format!("/{namespace}/"))
    });
    let paths: Vec<String> = read.collect();
    fake.state().unauthorized.extend(paths.iter().cloned());
    paths
}

/// Waits until the resources `sent` last say the cluster serves `resource`.
async fn serves(sent: &mut mpsc::UnboundedReceiver<Discovered>, resource: &str) {
    loop {
        if let Discovered::Ready { resources, .. } = testing::next(sent).await
            && resources.iter().any(|found| found.gvr.resource == resource)
        {
            return;
        }
    }
}

/// Why the resources `sent` last could not be read.
async fn failed(sent: &mut mpsc::UnboundedReceiver<Discovered>) -> ErrorCode {
    loop {
        if let Discovered::Failed { error } = testing::next(sent).await {
            return error.code;
        }
    }
}

async fn follow(core: &Started, window: &Window) -> mpsc::UnboundedReceiver<Discovered> {
    let (sender, sent) = mpsc::unbounded_channel();
    core.follow_resources(window, "kind-p", move |next| sender.send(next).is_ok())
        .await;
    sent
}

/// Answers each request for `paths`, the reviews of all namespaces among them, with `status`, or
/// as ever.
fn answer(fake: &Fake, paths: &[&str], status: Option<StatusCode>) {
    let mut state = fake.state();
    state.unauthorized.clear();
    state.forbidden.clear();
    state.no_endpoints.clear();
    state.reviews_fail.clear();
    let Some(status) = status else { return };
    let paths = paths.iter().map(|path| (*path).to_owned());
    match status {
        StatusCode::UNAUTHORIZED => state.unauthorized.extend(paths),
        StatusCode::FORBIDDEN => state.forbidden.extend(paths),
        _ => state.no_endpoints.extend(paths),
    }
    state.reviews_fail.insert(None, status);
}

/// How long the cluster takes to refuse a credential.
fn answers_in(fake: &Fake, takes: Duration) {
    let mut state = fake.state();
    state.unauthorized_takes = takes;
    state.reviews_take = takes;
}

/// Whether each of `paths` was asked for once more since this call.
fn asked_again<'a>(fake: &'a Fake, paths: &'a [&str]) -> impl Fn() -> bool + 'a {
    let asked = move || -> Vec<usize> {
        let requests = &fake.state().requests;
        let to = |path: &&str| {
            let asks = requests
                .iter()
                .filter(|(_, uri)| uri.split('?').next() == Some(*path));
            asks.count()
        };
        paths.iter().map(to).collect()
    };
    let before = asked();
    move || std::iter::zip(asked(), &before).all(|(now, before)| now > *before)
}

/// Has `by` done, and waits until each of `paths` was asked for once more since.
async fn tried(fake: &Fake, paths: &[&str], by: impl Future<Output = ()>) {
    let again = asked_again(fake, paths);
    by.await;
    testing::until(&format!("{paths:?} are asked for again"), again).await;
}

/// Lets minutes pass until each of `paths` was asked for once more with nobody asking: a try that
/// is under way as one passes is followed by the next only in another.
async fn tried_unasked(fake: &Fake, paths: &[&str]) {
    let again = asked_again(fake, paths);
    for _ in 0..100 {
        a_minute_of_watches(fake).await;
        if again() {
            return;
        }
    }
    panic!("{paths:?} are not asked for again");
}

/// Lets a minute pass in which the server sends each watch its bookmark, so that none goes quiet.
async fn a_minute_of_watches(fake: &Fake) {
    a_minute_passes().await;
    fake.bookmark();
    tokio::time::sleep(Duration::from_millis(50)).await;
}

/// Ends each pause before a try that nobody asks for, and every timeout of whatever else runs in
/// the test.
async fn a_minute_passes() {
    passes(Duration::from_mins(1)).await;
}

async fn passes(time: Duration) {
    tokio::time::pause();
    tokio::time::advance(time).await;
    tokio::time::resume();
}

/// Keeps a revision of the release `web` in the namespace `a`, and says where it is read.
fn release(fake: &Fake, revision: u32) -> String {
    release_in(fake, "a", revision)
}

fn release_in(fake: &Fake, namespace: &str, revision: u32) -> String {
    let name = format!("sh.helm.release.v1.web.v{revision}");
    let version = revision.to_string();
    let labels =
        json!({ "owner": "helm", "name": "web", "version": version, "status": "deployed" });
    let secret = json!({
        "kind": "Secret",
        "apiVersion": "v1",
        "type": "helm.sh/release.v1",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "uid": format!("{namespace}/{name}"),
            "labels": labels,
        },
    });
    fake.put("", "secrets", Some(namespace), secret);
    format!("/api/v1/namespaces/{namespace}/secrets/{name}")
}

/// Waits until the plugin is as `wanted`.
async fn plugin_is(
    core: &Started,
    window: &Window,
    wanted: impl Fn(&PluginStatus) -> bool,
) -> PluginStatus {
    let (sender, mut sent) = mpsc::unbounded_channel();
    let context = "kind-p".to_owned();
    let mut auth = core
        .follow_auth(window, context, move |next| sender.send(next).is_ok())
        .await;
    loop {
        if let ContextAuth::Plugin { status, .. } = auth
            && wanted(&status)
        {
            return status;
        }
        auth = testing::next(&mut sent).await;
    }
}

/// Signs in, and waits until the plugin has given its credential, or failed.
async fn sign_in(core: &Started, window: &Window) -> PluginStatus {
    core.sign_in("kind-p").await.unwrap();
    plugin_is(core, window, |status| {
        matches!(
            status,
            PluginStatus::Ready { .. } | PluginStatus::Failed { .. }
        )
    })
    .await
}

async fn signs_in(core: &Started, window: &Window) {
    let ended = sign_in(core, window).await;
    assert!(matches!(ended, PluginStatus::Ready { .. }), "{ended:?}");
}

#[tokio::test]
async fn what_a_failed_sign_in_stopped_goes_on_by_itself_and_runs_no_plugin() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    fake.serve_metrics("v1beta1");
    fake.state().serve("", "pods", "Pod");
    fake.add("pods", Some("a"), "p1");
    fake.pod_usage("a", "p1", &[("main", "1m", "1Mi")]);
    fake.add("secrets", Some("a"), "s1");
    fake.add("configmaps", Some("a"), "c1");
    fake.allow(Some("a"), "list", "configmaps");
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut pods = List::open(&core, &main, "pods", &["a"]).await;
    pods.until(ViewState::Ready, None).await;
    let mut resources = follow(&core, &main).await;
    serves(&mut resources, "pods").await;

    let refused = [RESOURCES, USAGE, SECRETS];
    let waiting = [RESOURCES, USAGE, SECRETS, REVIEWS];
    plugin.fail(true);
    answer(fake, &refused, Some(StatusCode::UNAUTHORIZED));
    fake.state().serve("example.com", "gadgets", "Gadget");
    tried(fake, &[RESOURCES], async {
        fake.add_to(
            "apiextensions.k8s.io",
            "customresourcedefinitions",
            None,
            "gadgets.example.com",
        );
    })
    .await;
    pods.shows(0..40, true);
    pods.until(ViewState::Ready, Some(MetricsState::Unavailable))
        .await;
    let mut secrets = List::open(&core, &main, "secrets", &["a"]).await;
    secrets.until(ViewState::Unauthorized, None).await;
    let mut everywhere = List::open(&core, &main, "configmaps", &[]).await;
    everywhere.until(ViewState::Unauthorized, None).await;
    assert_eq!(plugin.runs(), 2, "the first, and one after the 401");

    plugin.fail(false);
    tried(fake, &waiting, signs_in(&core, &main)).await;
    tried_unasked(fake, &waiting).await;
    answer(fake, &refused, None);
    tried_unasked(fake, &waiting).await;
    pods.until(ViewState::Ready, Some(MetricsState::Ready))
        .await;
    secrets.until(ViewState::Ready, None).await;
    everywhere.until(ViewState::Ready, None).await;
    serves(&mut resources, "gadgets").await;
    assert_eq!(plugin.runs(), 3, "the person's, and none beside it");
}

#[tokio::test]
async fn the_home_reads_the_writes_a_failed_sign_in_left_out_by_itself_and_runs_no_plugin() {
    let lists = [
        "/apis/apps/v1/deployments",
        "/apis/apps/v1/statefulsets",
        "/apis/apps/v1/daemonsets",
    ];
    let writes = lists[1];
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    fake.print_replica_sets();
    fake.state().unauthorized.insert(writes.to_owned());
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut deployments = List::of_resource(&core, &main, deployments(), &[], None).await;
    deployments.until(ViewState::Ready, None).await;

    plugin.fail(true);
    let mut home = opens_home(&core, &main).await;
    let mut left_out = async || loop {
        if let Changes::Read { refused, .. } = testing::next(&mut home).await.changes {
            return refused.map(|error| error.code);
        }
    };
    assert_eq!(left_out().await, Some(ErrorCode::CredentialsPluginFailed));
    a_minute_of_watches(fake).await;
    assert_eq!(plugin.runs(), 2, "the first, and one after the 401");

    plugin.fail(false);
    signs_in(&core, &main).await;
    tried_unasked(fake, &[writes]).await;
    {
        let mut state = fake.state();
        state.unauthorized.clear();
        state.no_endpoints.extend(lists.map(str::to_owned));
    }
    tried_unasked(fake, &[writes]).await;
    tried_unasked(fake, &[writes]).await;
    {
        let mut state = fake.state();
        state.no_endpoints.clear();
        state.unauthorized.insert(writes.to_owned());
    }
    tried_unasked(fake, &[writes]).await;
    tried_unasked(fake, &[writes]).await;
    fake.state().unauthorized.clear();
    tried_unasked(fake, &[writes]).await;
    while let Some(code) = left_out().await {
        assert_ne!(code, ErrorCode::CredentialsNotKept);
    }
    assert_eq!(plugin.runs(), 3, "the person's, and none beside it");

    fake.state().unauthorized.insert(writes.to_owned());
    tried_unasked(fake, &[writes]).await;
    while left_out().await.is_none() {}
    assert_eq!(plugin.runs(), 4, "a home that shows asks for one again");
}

#[tokio::test]
async fn a_log_a_failed_sign_in_stopped_is_read_on_by_itself_and_runs_no_plugin() {
    let log = "/api/v1/namespaces/a/pods/p/log";
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let running = json!({ "name": "web", "containerID": "web-a", "state": { "running": {} } });
    fake.put(
        "",
        "pods",
        Some("a"),
        json!({
            "metadata": { "name": "p", "namespace": "a", "uid": "uid-p" },
            "spec": { "containers": [{ "name": "web" }] },
            "status": { "phase": "Running", "containerStatuses": [running] },
        }),
    );
    answer(fake, &[log], Some(StatusCode::UNAUTHORIZED));
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut pods = List::open(&core, &main, "pods", &["a"]).await;
    pods.until(ViewState::Ready, None).await;

    plugin.fail(true);
    let mut stream = opens_log(&core, &main).await;
    let mut failures = Vec::new();
    while failures.is_empty() {
        if let StreamState::Error { error } = testing::next(&mut stream).await {
            failures.push(error.code);
        }
    }
    a_minute_of_watches(fake).await;
    assert_eq!(plugin.runs(), 2, "the first, and one after the 401");

    plugin.fail(false);
    tried(fake, &[log], signs_in(&core, &main)).await;
    tried_unasked(fake, &[log]).await;
    answer(fake, &[log], None);
    tried_unasked(fake, &[log]).await;
    loop {
        match testing::next(&mut stream).await {
            StreamState::Error { error } => failures.push(error.code),
            StreamState::Following => break,
            _ => {}
        }
    }
    failures.dedup();
    assert_eq!(
        failures,
        [
            ErrorCode::CredentialsPluginFailed,
            ErrorCode::ServerUnauthorized
        ]
    );
    assert_eq!(plugin.runs(), 3, "the person's, and none beside it");

    answer(fake, &[log], Some(StatusCode::UNAUTHORIZED));
    tried_unasked(fake, &[log]).await;
    let runs = || plugin.runs() == 4;
    testing::until("a refusal after an answer runs the plugin", runs).await;
}

#[tokio::test]
async fn a_server_that_refuses_again_once_it_answers_runs_the_plugin_only_for_who_asked_meanwhile()
{
    let paths = [RESOURCES, SECRETS];
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let refuses = || answer(fake, &paths, Some(StatusCode::UNAUTHORIZED));
    let is_down = || answer(fake, &paths, Some(StatusCode::SERVICE_UNAVAILABLE));
    let waits = |list: &List| matches!(list.status, Some(ViewState::Connecting { cause: Some(_) }));

    refuses();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut resources = follow(&core, &main).await;
    assert_eq!(failed(&mut resources).await, ErrorCode::ServerUnauthorized);
    let mut secrets = List::open(&core, &main, "secrets", &["a"]).await;
    secrets.until(ViewState::Unauthorized, None).await;
    let mut everywhere = List::open(&core, &main, "configmaps", &[]).await;
    everywhere.until(ViewState::Unauthorized, None).await;
    let mut last = None;
    while let Ok(next) = tokio::time::timeout(Duration::from_secs(1), resources.recv()).await {
        last = next;
    }
    assert!(
        !matches!(last, Some(Discovered::Pending { .. })),
        "{last:?}"
    );
    let runs = plugin.runs();

    for the_outage_came_first in [false, true] {
        is_down();
        if the_outage_came_first {
            for a_sign_in_failed in [false, true] {
                if a_sign_in_failed {
                    plugin.fail(true);
                    let ended = sign_in(&core, &main).await;
                    assert!(matches!(ended, PluginStatus::Failed { .. }), "{ended:?}");
                    plugin.fail(false);
                }
                tried_unasked(fake, &[RESOURCES, SECRETS, REVIEWS]).await;
                secrets.says_nothing_more().await;
                everywhere.says_nothing_more().await;
                assert!(resources.is_empty(), "each says that it was refused");
            }
        }
        signs_in(&core, &main).await;
        assert_eq!(failed(&mut resources).await, ErrorCode::ServerUnavailable);
        secrets.says(waits).await;
        everywhere.says(waits).await;
        refuses();
        a_minute_passes().await;
        assert_eq!(failed(&mut resources).await, ErrorCode::ServerUnauthorized);
        secrets.until(ViewState::Unauthorized, None).await;
        everywhere.until(ViewState::Unauthorized, None).await;
    }
    assert_eq!(plugin.runs(), runs + 3, "the person's three");

    is_down();
    signs_in(&core, &main).await;
    secrets.says(waits).await;
    let mut asked = List::open(&core, &main, "secrets", &["a"]).await;
    refuses();
    asked.until(ViewState::Unauthorized, None).await;
    assert_eq!(plugin.runs(), runs + 5, "the person's four, and one more");
}

#[tokio::test]
async fn another_plugin_in_the_kubeconfig_is_run_for_what_the_cluster_refused() {
    join_all([RESOURCES, SECRETS, REVIEWS, USAGE].map(|path| async move {
        let [plugin, other] = [r#"{"token":"t"}"#, r#"{"token":"u"}"#].map(Plugin::new);
        let cluster = refusing(path);
        let data = tempfile::tempdir().unwrap();
        let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
        let _waits = opens(path, &core, &main).await;

        names(&core, data.path(), &other).await;
        testing::until(
            &format!("it runs, and once more as its credential is refused for {path}"),
            || other.runs() >= 2,
        )
        .await;
    }))
    .await;
}

#[tokio::test]
async fn a_list_of_all_namespaces_waits_for_no_plugin_the_kubeconfig_names_no_more() {
    let [plugin, other] = [r#"{"token":"t"}"#, r#"{"token":"u"}"#].map(Plugin::new);
    let cluster = Cluster::default();
    let data = tempfile::tempdir().unwrap();
    plugin.hold(true);
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut secrets = List::open(&core, &main, "secrets", &[]).await;
    testing::until("it runs", || plugin.runs() == 1).await;

    names(&core, data.path(), &other).await;
    secrets.until(ViewState::Ready, None).await;
}

#[tokio::test]
async fn a_list_of_many_namespaces_waits_for_no_plugin_the_kubeconfig_names_no_more() {
    let [plugin, other] = [r#"{"token":"t"}"#, r#"{"token":"u"}"#].map(Plugin::new);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    fake.allow(None, "list", "secrets");
    let data = tempfile::tempdir().unwrap();
    plugin.hold(true);
    let (core, _windows, main) = trusting(&other, &cluster, data.path()).await;
    names(&core, data.path(), &plugin).await;
    let more_than_its_share: Vec<String> = (0..300).map(|at| format!("n{at:03}")).collect();
    let more_than_its_share: Vec<&str> = more_than_its_share.iter().map(String::as_str).collect();
    let mut secrets = List::open(&core, &main, "secrets", &more_than_its_share).await;
    testing::until("it runs", || plugin.runs() == 1).await;

    writes(data.path(), &other);
    secrets.until(ViewState::Ready, None).await;
    assert!(fake.count("/api/v1/secrets?") > 0, "they may list them all");
    assert_eq!(fake.count("/api/v1/namespaces/"), 0);
}

#[tokio::test]
async fn the_pods_a_list_joins_wait_for_no_plugin_the_kubeconfig_names_no_more() {
    let [plugin, other] = [r#"{"token":"t"}"#, r#"{"token":"u"}"#].map(Plugin::new);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    fake.print_replica_sets();
    cluster.deployment();
    let data = tempfile::tempdir().unwrap();
    plugin.hold(true);
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let _deployments = List::of_resource(&core, &main, deployments(), &[], None).await;
    testing::until("it runs", || plugin.runs() == 1).await;

    names(&core, data.path(), &other).await;
    testing::until("the pods are read", || fake.count("/api/v1/pods?") > 0).await;
}

#[tokio::test]
async fn the_home_waits_for_no_plugin_the_kubeconfig_names_no_more() {
    let [plugin, other] = [r#"{"token":"t"}"#, r#"{"token":"u"}"#].map(Plugin::new);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    fake.print_replica_sets();
    let data = tempfile::tempdir().unwrap();
    plugin.hold(true);
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut home = opens_home(&core, &main).await;
    testing::until("it runs", || plugin.runs() == 1).await;

    names(&core, data.path(), &other).await;
    let mut said = None;
    let told = async {
        loop {
            let home = testing::next(&mut home).await;
            let read = matches!(home.changes, Changes::Read { refused: None, .. });
            let done = home.status == ViewState::Ready && read;
            said = Some(home);
            if done {
                return;
            }
        }
    };
    let told = tokio::time::timeout(Duration::from_secs(10), told).await;
    assert!(told.is_ok(), "after 10 s it says {said:?}");
}

#[tokio::test]
async fn what_is_read_once_waits_for_no_plugin_the_kubeconfig_names_no_more() {
    let [plugin, other] = [r#"{"token":"t"}"#, r#"{"token":"u"}"#].map(Plugin::new);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    cluster.deployment();
    release(fake, 1);
    let pod = json!({
        "kind": "Pod",
        "apiVersion": "v1",
        "metadata": { "name": "p", "namespace": "a", "uid": "p" },
        "spec": { "containers": [{ "name": "app", "ports": [{ "containerPort": 8080 }] }] },
        "status": { "containerStatuses": [{ "name": "app", "state": { "running": {} } }] },
    });
    fake.put("", "pods", Some("a"), pod);
    fake.add("namespaces", None, "a");
    fake.allow(None, "list", "pods");
    let data = tempfile::tempdir().unwrap();
    plugin.hold(true);
    let (core, _windows, _main) = trusting(&other, &cluster, data.path()).await;
    names(&core, data.path(), &plugin).await;
    let [space, namespace] = ["kind-p", "a"].map(|name| || name.to_owned());
    let web = || ResourceRef {
        gvr: deployments(),
        namespaced: true,
        namespace: Some(namespace()),
        name: "web".to_owned(),
    };
    let history = WorkloadRef {
        space: space(),
        target: web(),
    };
    let templates = CompareWorkloadRevisions {
        space: space(),
        target: web(),
        from: "web-1".to_owned(),
        to: "web-1".to_owned(),
    };
    let values = CompareRevisions {
        release: ReleaseRef {
            space: space(),
            namespace: namespace(),
            name: "web".to_owned(),
        },
        from: 1,
        to: 1,
        part: ComparedPart::Values,
    };
    let ports = ForwardTarget {
        space: space(),
        gvr: core_resource("pods"),
        namespace: namespace(),
        name: "p".to_owned(),
    };
    let shell = ShellPod {
        space: space(),
        namespace: namespace(),
        pod: "p".to_owned(),
    };
    let schema = SchemaQuery {
        space: space(),
        group: "apps".to_owned(),
        version: "v1".to_owned(),
        kind: "Deployment".to_owned(),
    };
    let lists = |resource: &str| Access {
        verb: "list".to_owned(),
        group: String::new(),
        resource: resource.to_owned(),
        subresource: None,
        name: None,
    };
    let may = AccessQuery {
        space: space(),
        namespace: None,
        checks: vec![lists("pods"), lists("secrets")],
    };
    let reads = async {
        tokio::join!(
            core.cluster_version("kind-p"),
            core.namespaces("kind-p"),
            core.schema(schema),
            core.access_review(may),
            core.revisions_get(history),
            core.revisions_compare(templates),
            core.helm_compare(values),
            core.forward_ports(ports),
            core.shell_containers(shell),
        )
    };
    let edits = async {
        testing::until("it runs", || plugin.runs() == 1).await;
        writes(data.path(), &other);
    };
    let (read, ()) = tokio::join!(tokio::time::timeout(Duration::from_secs(10), reads), edits);
    let (version, namespaces, schema, may, history, templates, values, ports, shell) =
        read.expect("read within 10 s");
    assert_eq!(version.unwrap().git_version, "v1.37.0");
    assert_eq!(namespaces.unwrap(), ["a"]);
    assert!(schema.unwrap().contains("replicas"));
    assert_eq!(may.unwrap(), [true, false], "as the cluster says");
    assert_eq!(history.unwrap().revisions.len(), 1);
    assert_eq!(
        templates.unwrap().to["spec"]["containers"][0]["image"],
        "app:1"
    );
    let unread = values.unwrap_err().code;
    assert_eq!(unread, ErrorCode::HelmNotARelease, "it was fetched");
    assert_eq!(ports.unwrap().default, 8080);
    assert_eq!(shell.unwrap().containers, ["app"]);
}

#[tokio::test]
async fn a_command_waits_for_no_plugin_the_kubeconfig_names_no_more_and_says_so() {
    let [plugin, other] = [r#"{"token":"t"}"#, r#"{"token":"u"}"#].map(Plugin::new);
    let cluster = Cluster::default();
    cluster.fake.add("nodes", None, "n1");
    let data = tempfile::tempdir().unwrap();
    plugin.hold(true);
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    core.policy()
        .set_environment("kind-p", Some(Environment::Local))
        .unwrap();
    let cordon = || PlanRequest::Cordon {
        space: "kind-p".to_owned(),
        node: "n1".to_owned(),
        unschedulable: true,
    };
    let edits = async {
        testing::until("it runs", || plugin.runs() == 1).await;
        names(&core, data.path(), &other).await;
    };
    let waits = core.command_plan(&main, cordon());
    let (planned, ()) = tokio::join!(tokio::time::timeout(Duration::from_secs(10), waits), edits);
    let refused = planned.expect("it ends within 10 s").unwrap_err();
    assert_eq!(refused.code, ErrorCode::CredentialsReplaced);

    core.command_plan(&main, cordon()).await.unwrap();
}

#[tokio::test]
async fn nothing_runs_a_plugin_the_kubeconfig_names_no_more_as_the_window_comes_back() {
    let [plugin, other] = [r#"{"token":"t"}"#, r#"{"token":"u"}"#].map(Plugin::new);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    fake.print_replica_sets();
    let data = tempfile::tempdir().unwrap();
    let (core, windows, main) = trusting(&plugin, &cluster, data.path()).await;
    windows.focus("main", false);
    let mut lists = Vec::new();
    for namespaces in [&[][..], &["a"]] {
        lists.push(List::open(&core, &main, "secrets", namespaces).await);
    }
    let _home = opens_home(&core, &main).await;
    let waits = |status: &PluginStatus| matches!(status, PluginStatus::Waiting);
    plugin_is(&core, &main, waits).await;

    names(&core, data.path(), &other).await;
    plugin_is(&core, &main, waits).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    windows.focus("main", true);
    for list in &mut lists {
        list.until(ViewState::Ready, None).await;
    }
    assert_eq!((plugin.runs(), other.runs()), (0, 1));
}

#[tokio::test]
async fn a_list_rbac_refused_since_has_the_plugin_run_for_the_next_refusal_of_its_credential() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    answer(fake, &[SECRETS], Some(StatusCode::UNAUTHORIZED));
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut secrets = List::open(&core, &main, "secrets", &["a"]).await;
    secrets.until(ViewState::Unauthorized, None).await;
    answer(fake, &[SECRETS], Some(StatusCode::FORBIDDEN));
    signs_in(&core, &main).await;
    let refused = |list: &List| matches!(list.status, Some(ViewState::Forbidden { .. }));
    secrets.says(refused).await;
    let runs = plugin.runs();

    answer(fake, &[SECRETS], Some(StatusCode::UNAUTHORIZED));
    tried_unasked(fake, &[SECRETS]).await;
    secrets.until(ViewState::Unauthorized, None).await;
    assert_eq!(plugin.runs(), runs + 1);
}

#[tokio::test]
async fn a_new_watch_of_the_resources_has_the_plugin_run_again() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    answer(&cluster.fake, &[RESOURCES], Some(StatusCode::UNAUTHORIZED));
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    for runs in [2, 3] {
        let mut resources = follow(&core, &main).await;
        assert_eq!(failed(&mut resources).await, ErrorCode::ServerUnauthorized);
        testing::until("the plugin runs", || plugin.runs() == runs).await;
    }
}

#[tokio::test]
async fn usage_refused_for_the_credential_runs_the_plugin_once_for_each_who_asks() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let more_than_asked_at_once = 8;
    let paths = refused_usage(fake, 2 * more_than_asked_at_once);
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let (shown, scrolled) = paths.split_at(more_than_asked_at_once);
    let everywhere = "/apis/metrics.k8s.io/v1beta1/pods";
    fake.state().unauthorized.insert(everywhere.to_owned());
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut pods = List::open(&core, &main, "pods", &[]).await;
    pods.until(ViewState::Ready, None).await;
    tried(fake, shown, async { pods.shows(0..8, true) }).await;
    pods.until(ViewState::Ready, Some(MetricsState::Unavailable))
        .await;
    tried(fake, scrolled, async { pods.shows(8..16, true) }).await;
    tried_unasked(fake, scrolled).await;
    assert_eq!(plugin.runs(), 2, "the first, and one after the 401");

    let mut another = List::open(&core, &main, "pods", &[]).await;
    another.until(ViewState::Ready, None).await;
    answers_in(fake, Duration::from_millis(500));
    tried(fake, &shown[..1], async { another.shows(0..1, true) }).await;
    tried(fake, &shown[1..2], async { another.shows(1..2, true) }).await;
    answers_in(fake, Duration::ZERO);
    testing::until("it runs though the list has scrolled on", || {
        plugin.runs() == 3
    })
    .await;
    tried_unasked(fake, scrolled).await;
    assert_eq!(plugin.runs(), 3, "and one for who opened another list");

    answer(fake, &paths, Some(StatusCode::SERVICE_UNAVAILABLE));
    let mut while_it_is_down = List::open(&core, &main, "pods", &["n02"]).await;
    while_it_is_down.until(ViewState::Ready, None).await;
    tried(fake, &shown[2..3], async {
        while_it_is_down.shows(0..1, true);
    })
    .await;
    answer(fake, &paths, Some(StatusCode::UNAUTHORIZED));
    fake.state().unauthorized.insert(everywhere.to_owned());
    tried_unasked(fake, scrolled).await;
    assert_eq!(plugin.runs(), 4, "and one for who opened one meanwhile");

    let by_cpu = Sort {
        column: "CPU".to_owned(),
        descending: true,
    };
    let sorted = List::sorted(&core, &main, "pods", &[], Some(by_cpu)).await;
    sorted.shows(0..8, true);
    testing::until("so is that of every namespace at once", || {
        fake.count(everywhere) > 1
    })
    .await;
    tried_unasked(fake, shown).await;
    assert_eq!(
        plugin.runs(),
        5,
        "and one for who opened a list sorted by it"
    );

    fake.state().unauthorized.remove(everywhere);
    tried_unasked(fake, &[everywhere]).await;
    fake.state().unauthorized.insert(everywhere.to_owned());
    tried_unasked(fake, &[everywhere]).await;
    testing::until("and one for the next refusal", || plugin.runs() == 6).await;
}

#[tokio::test]
async fn one_run_of_the_plugin_does_for_all_usage_that_is_wanted_while_it_is_under_way() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let paths = refused_usage(fake, 10);
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let a_flush = Duration::from_millis(200);
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut pods = List::open(&core, &main, "pods", &[]).await;
    pods.until(ViewState::Ready, None).await;
    let mut another = List::open(&core, &main, "pods", &["n09"]).await;
    another.until(ViewState::Ready, None).await;

    plugin.hold(true);
    pods.shows(0..1, true);
    testing::until("it runs after the 401", || plugin.runs() == 2).await;
    another.shows(0..1, true);
    for rows in [0..2, 2..4, 4..8] {
        pods.shows(rows, true);
        tokio::time::sleep(a_flush).await;
    }
    let wanted = [&paths[4..8], &paths[9..]].concat();
    tried(fake, &wanted, async { plugin.hold(false) }).await;
    tried_unasked(fake, &wanted).await;
    assert_eq!(plugin.runs(), 2, "the first, and one after the 401");

    plugin.hold(true);
    let mut asks = List::open(&core, &main, "pods", &["n08"]).await;
    asks.until(ViewState::Ready, None).await;
    asks.shows(0..1, true);
    testing::until("it runs for who asks", || plugin.runs() == 3).await;
    let lists = [&pods, &another, &asks];
    for list in lists {
        list.shows(0..8, false);
    }
    tokio::time::sleep(a_flush).await;
    tried(fake, &paths[8..9], async { plugin.hold(false) }).await;
    tried(fake, &paths, async {
        for list in lists {
            list.shows(0..8, true);
        }
    })
    .await;
    tried_unasked(fake, &paths).await;
    assert_eq!(plugin.runs(), 3, "and none for the rows that come back");
}

#[tokio::test]
async fn usage_waits_for_no_try_with_the_kept_credential() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let paths = refused_usage(fake, 2);
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut pods = List::open(&core, &main, "pods", &[]).await;
    pods.until(ViewState::Ready, None).await;
    pods.shows(0..1, true);
    pods.until(ViewState::Ready, Some(MetricsState::Unavailable))
        .await;

    answers_in(fake, Duration::from_secs(60));
    tried(fake, &[&paths[0]], signs_in(&core, &main)).await;
    signs_in(&core, &main).await;
    tried(fake, &[&paths[1]], async { pods.shows(0..2, true) }).await;
}

#[tokio::test]
async fn the_details_of_one_row_after_another_run_no_plugin_for_usage_the_cluster_refused() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let paths = refused_usage(fake, 3);
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut pods = List::open(&core, &main, "pods", &[]).await;
    pods.until(ViewState::Ready, None).await;
    pods.shows(0..3, true);
    pods.until(ViewState::Ready, Some(MetricsState::Unavailable))
        .await;
    assert_eq!(plugin.runs(), 2, "the first, and one after the 401");

    for at in 0..paths.len() {
        let again = asked_again(fake, &paths[at..=at]);
        let id = opens_pod(&core, &main, &format!("n{at:02}")).await;
        testing::until("its usage is asked for at once", again).await;
        main.object_close(id).unwrap();
    }
    tried_unasked(fake, &paths).await;
    assert_eq!(plugin.runs(), 2);
}

#[tokio::test]
async fn a_page_hidden_by_the_browser_signs_in_no_more_as_it_comes_back() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let path = &*refused_usage(fake, 1)[0];
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut pods = List::open(&core, &main, "pods", &[]).await;
    pods.until(ViewState::Ready, None).await;

    plugin.hold(true);
    let id = opens_pod(&core, &main, "n00").await;
    let shows = |usage| {
        let parts = overview(usage);
        main.object_set_parts(SetParts { id, parts }).unwrap();
    };
    testing::until("it runs after the 401", || plugin.runs() == 2).await;
    shows(false);
    tokio::time::sleep(Duration::from_millis(200)).await;
    tried(fake, &[path], async { plugin.hold(false) }).await;
    tried(fake, &[path], async { shows(true) }).await;
    tried_unasked(fake, &[path]).await;
    assert_eq!(plugin.runs(), 2);
}

#[tokio::test]
async fn usage_waits_for_no_plugin_the_kubeconfig_names_no_more() {
    let [plugin, other] = [r#"{"token":"t"}"#, r#"{"token":"u"}"#].map(Plugin::new);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let paths = refused_usage(fake, 5);
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut pods = List::open(&core, &main, "pods", &[]).await;
    pods.until(ViewState::Ready, None).await;
    plugin.hold(true);
    pods.shows(0..4, true);
    testing::until("it runs after the 401", || plugin.runs() == 2).await;

    answer(fake, &[], None);
    names(&core, data.path(), &other).await;
    tried(fake, &[&paths[4]], async { pods.shows(4..5, true) }).await;
    assert_eq!(plugin.runs(), 2, "it runs still");
}

#[tokio::test]
async fn usage_runs_no_plugin_the_kubeconfig_names_no_more_as_the_window_comes_back() {
    let a_flush = Duration::from_millis(200);
    for in_view in [true, false] {
        let [plugin, other] = [r#"{"token":"t"}"#, r#"{"token":"u"}"#].map(Plugin::new);
        let cluster = Cluster::default();
        let fake = &cluster.fake;
        let path = &*refused_usage(fake, 1)[0];
        answer(fake, &[], None);
        let data = tempfile::tempdir().unwrap();
        let (core, windows, main) = trusting(&plugin, &cluster, data.path()).await;
        let mut pods = List::open(&core, &main, "pods", &[]).await;
        pods.until(ViewState::Ready, None).await;
        pods.shows(0..1, true);
        pods.until(ViewState::Ready, Some(MetricsState::Ready))
            .await;

        windows.focus("main", false);
        answer(fake, &[path], Some(StatusCode::UNAUTHORIZED));
        tried_unasked(fake, &[path]).await;
        let waits = |status: &PluginStatus| matches!(status, PluginStatus::Waiting);
        plugin_is(&core, &main, waits).await;
        pods.shows(0..1, in_view);
        tokio::time::sleep(a_flush).await;
        let asked = fake.count(path);
        names(&core, data.path(), &other).await;
        tokio::time::sleep(a_flush).await;
        windows.focus("main", true);
        testing::until("the next one runs", || {
            other.runs() > 0 && (fake.count(path) > asked) == in_view
        })
        .await;
        tokio::time::sleep(a_flush * 2).await;
        a_minute_passes().await;
        tokio::time::sleep(a_flush).await;
        assert_eq!(plugin.runs(), 1);
        assert_eq!(fake.count(path) > asked, in_view);
    }
}

#[tokio::test]
async fn usage_the_plugin_runs_for_is_asked_for_again_though_its_rows_went() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let paths = refused_usage(fake, 2);
    let [first, next] = [&*paths[0], &*paths[1]];
    let refuses = |path: &str| answer(fake, &[path], Some(StatusCode::UNAUTHORIZED));
    let takes_it = || answer(fake, &[], None);
    let a_flush = Duration::from_millis(200);
    let waits = |status: &PluginStatus| matches!(status, PluginStatus::Waiting);
    takes_it();
    let data = tempfile::tempdir().unwrap();
    let (core, windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut reads_none = List::open(&core, &main, "pods", &[]).await;
    reads_none.until(ViewState::Ready, None).await;
    let mut pods = List::open(&core, &main, "pods", &[]).await;
    pods.until(ViewState::Ready, None).await;
    pods.shows(0..1, true);
    pods.until(ViewState::Ready, Some(MetricsState::Ready))
        .await;
    assert_eq!(plugin.runs(), 1);

    windows.focus("main", false);
    refuses(first);
    tried_unasked(fake, &[first]).await;
    plugin_is(&core, &main, waits).await;
    takes_it();
    pods.shows(1..2, true);
    tokio::time::sleep(a_flush).await;
    tried(fake, &[first, next], async {
        windows.focus("main", true);
    })
    .await;
    assert_eq!(plugin.runs(), 2);
    let asked = fake.count(first);
    tried_unasked(fake, &[next]).await;
    assert_eq!(fake.count(first), asked, "nobody wants it any more");

    plugin.hold(true);
    refuses(next);
    tried_unasked(fake, &[next]).await;
    testing::until("it runs after the 401", || plugin.runs() == 3).await;
    takes_it();
    pods.shows(1..2, false);
    tokio::time::sleep(a_flush).await;
    tried(fake, &[next], async { plugin.hold(false) }).await;
    refuses(next);
    pods.shows(1..2, true);
    testing::until("it runs for the next refusal", || plugin.runs() == 4).await;

    windows.focus("main", false);
    takes_it();
    tried_unasked(fake, &[next]).await;
    refuses(next);
    tried_unasked(fake, &[next]).await;
    plugin_is(&core, &main, waits).await;
    main.list_unsubscribe(pods.id).unwrap();
    tokio::time::sleep(a_flush).await;
    windows.focus("main", true);
    tokio::time::sleep(a_flush).await;
    assert_eq!(plugin.runs(), 4, "nobody waits for it any more");
}

#[tokio::test]
async fn usage_runs_the_plugin_for_the_next_refusal_only_once_the_cluster_took_its_credential() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let paths = refused_usage(fake, 2);
    let paths = [&*paths[0], &*paths[1]];
    let [shown, scrolled] = paths;
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut pods = List::open(&core, &main, "pods", &[]).await;
    pods.until(ViewState::Ready, None).await;
    pods.shows(0..1, true);
    pods.until(ViewState::Ready, Some(MetricsState::Unavailable))
        .await;

    for status in [StatusCode::SERVICE_UNAVAILABLE, StatusCode::UNAUTHORIZED] {
        answer(fake, &paths, Some(status));
        tried_unasked(fake, &[shown]).await;
    }
    tried_unasked(fake, &[shown]).await;
    tried(fake, &[scrolled], async { pods.shows(1..2, true) }).await;
    fake.delete("pods", Some("n01"), "p");
    pods.says(|pods| pods.total == 1).await;
    tried(fake, &[scrolled], async {
        fake.add("pods", Some("n01"), "p");
    })
    .await;
    tried_unasked(fake, &[scrolled]).await;
    assert_eq!(plugin.runs(), 2, "the first, and one after the 401");

    for (answers, says, runs) in [
        (None, MetricsState::Ready, 3),
        (Some(StatusCode::FORBIDDEN), MetricsState::Forbidden, 4),
    ] {
        answer(fake, &paths, answers);
        tried_unasked(fake, &[scrolled]).await;
        pods.until(ViewState::Ready, Some(says)).await;
        answer(fake, &paths, Some(StatusCode::UNAUTHORIZED));
        tried_unasked(fake, &[scrolled]).await;
        testing::until("it runs for the next refusal", || plugin.runs() == runs).await;
        pods.until(ViewState::Ready, Some(MetricsState::Unavailable))
            .await;
    }
}

#[tokio::test]
async fn usage_refused_for_one_namespace_runs_no_plugin_as_the_cluster_answers_for_another() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let paths = refused_usage(fake, 2);
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut pods = List::open(&core, &main, "pods", &[]).await;
    pods.until(ViewState::Ready, None).await;
    pods.shows(0..2, true);
    pods.until(ViewState::Ready, Some(MetricsState::Unavailable))
        .await;

    answer(fake, &[&paths[1]], Some(StatusCode::UNAUTHORIZED));
    for _ in 0..12 {
        passes(Duration::from_secs(16)).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(plugin.runs(), 2, "the first, and one after the 401");
}

#[tokio::test]
async fn a_release_refused_for_the_credential_runs_no_plugin_by_itself_and_says_why_it_was_last() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let path = release(fake, 1);
    answer(fake, &[&path], Some(StatusCode::UNAUTHORIZED));
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut pods = List::open(&core, &main, "pods", &["a"]).await;
    pods.until(ViewState::Ready, None).await;
    let has_problem = |revision: i64, code: ErrorCode| {
        let (revision, code) = (Cell::Int(revision), Cell::Text(code.wire().to_owned()));
        move |list: &List| list.last_row.contains(&revision) && list.last_row.contains(&code)
    };

    plugin.fail(true);
    let mut releases = List::releases(&core, &main, &["a"]).await;
    releases
        .says(has_problem(1, ErrorCode::CredentialsPluginFailed))
        .await;
    a_minute_passes().await;
    releases.says_nothing_more().await;
    let path = release(fake, 2);
    releases
        .says(has_problem(2, ErrorCode::CredentialsPluginFailed))
        .await;
    releases.says_nothing_more().await;
    assert_eq!(plugin.runs(), 2, "the first, and one after the 401");

    plugin.fail(false);
    answer(fake, &[&path], Some(StatusCode::UNAUTHORIZED));
    signs_in(&core, &main).await;
    tried_unasked(fake, &[&path]).await;
    releases
        .says(has_problem(2, ErrorCode::ServerUnauthorized))
        .await;

    let path = format!("{SECRETS}/sh.helm.release.v1.web.v3");
    answer(fake, &[&path], Some(StatusCode::SERVICE_UNAVAILABLE));
    release(fake, 3);
    releases
        .says(has_problem(3, ErrorCode::ServerUnavailable))
        .await;
    answer(fake, &[&path], Some(StatusCode::UNAUTHORIZED));
    tried_unasked(fake, &[&path]).await;
    tried_unasked(fake, &[&path]).await;
    assert_eq!(plugin.runs(), 3, "the person's");
}

#[tokio::test]
async fn an_open_release_the_cluster_refused_runs_no_plugin_by_itself_nor_after_an_outage() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let paths = [1, 2].map(|revision| release(fake, revision));
    let paths = paths.each_ref().map(String::as_str);
    answer(fake, &paths, Some(StatusCode::UNAUTHORIZED));
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;

    let shown = OpenRelease {
        release: ReleaseRef {
            space: "kind-p".to_owned(),
            namespace: "a".to_owned(),
            name: "web".to_owned(),
        },
        revision: Some(1),
        parts: ReleaseParts {
            overview: true,
            history: true,
            ..ReleaseParts::default()
        },
    };
    let (sender, mut sent) = mpsc::unbounded_channel();
    let id = core
        .helm_release_open(&main, shown, move |batch| sender.send(batch.seq).is_ok())
        .await
        .unwrap();
    let page = Arc::clone(&main);
    tokio::spawn(async move {
        while let Some(seq) = sent.recv().await {
            page.helm_release_ack(Ack { id, seq }).unwrap();
        }
    });
    testing::until("each revision is read whole and for its line", || {
        let twice_each = 4;
        paths.iter().all(|path| fake.count(path) == twice_each)
    })
    .await;
    let runs = plugin.runs();
    for status in [StatusCode::SERVICE_UNAVAILABLE, StatusCode::UNAUTHORIZED] {
        answer(fake, &paths, Some(status));
        for _ in 0..3 {
            tried_unasked(fake, &paths).await;
        }
    }
    assert_eq!(plugin.runs(), runs);

    answer(fake, &paths, Some(StatusCode::FORBIDDEN));
    for _ in 0..3 {
        tried_unasked(fake, &paths).await;
    }
    answer(fake, &paths, Some(StatusCode::UNAUTHORIZED));
    tried_unasked(fake, &paths).await;
    testing::until("it runs for the next refusal", || plugin.runs() > runs).await;
}

#[tokio::test]
async fn who_asks_while_the_kept_credential_is_tried_has_the_plugin_run() {
    join_all([RESOURCES, SECRETS, REVIEWS, USAGE].map(|path| async move {
        let plugin = Plugin::new(r#"{"token":"t"}"#);
        let cluster = refusing(path);
        let data = tempfile::tempdir().unwrap();
        let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
        let _waits = opens(path, &core, &main).await;
        let runs = plugin.runs();

        answers_in(&cluster.fake, Duration::from_millis(500));
        tried(&cluster.fake, &[path], signs_in(&core, &main)).await;
        answers_in(&cluster.fake, Duration::ZERO);
        let _asks = opens(path, &core, &main).await;
        testing::until(&format!("the plugin runs for who asks for {path}"), || {
            plugin.runs() == runs + 2
        })
        .await;
    }))
    .await;
}

#[tokio::test]
async fn a_sign_in_that_ends_while_a_try_is_under_way_is_heard() {
    join_all([RESOURCES, SECRETS, REVIEWS, USAGE].map(|path| async move {
        let plugin = Plugin::new(r#"{"token":"t"}"#);
        let cluster = refusing(path);
        let data = tempfile::tempdir().unwrap();
        let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
        let _waits = opens(path, &core, &main).await;

        answers_in(&cluster.fake, Duration::from_millis(500));
        tried(&cluster.fake, &[path], signs_in(&core, &main)).await;
        let once_more = signs_in(&core, &main);
        tried(&cluster.fake, &[path], once_more).await;
    }))
    .await;
}

#[tokio::test]
async fn a_wake_runs_no_plugin_for_what_the_cluster_refused_and_the_next_refusal_does() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let path = SECRETS.to_owned();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut secrets = List::open(&core, &main, "secrets", &["a"]).await;
    secrets.until(ViewState::Ready, None).await;
    fake.state().unauthorized.insert(path.clone());
    fake.end_watches();
    secrets.until(rejected(), None).await;
    let runs = plugin.runs();

    let asked = fake.count(&path);
    fake.state().unauthorized_takes = Duration::from_secs(60);
    signs_in(&core, &main).await;
    testing::until("a try is under way", || fake.count(&path) > asked).await;
    {
        let mut state = fake.state();
        state.unauthorized_takes = Duration::ZERO;
        state.unauthorized.clear();
        state.no_endpoints.insert(path.clone());
    }
    testing::wake(&core);
    let breaks = |list: &List| {
        matches!(&list.status, Some(ViewState::Stale { cause: Some(cause) })
            if cause.code == ErrorCode::ServerUnavailable)
    };
    secrets.says(breaks).await;
    {
        let mut state = fake.state();
        state.no_endpoints.clear();
        state.unauthorized.insert(path.clone());
    }
    secrets.until(rejected(), None).await;
    assert_eq!(plugin.runs(), runs + 1, "the person's");

    fake.state().unauthorized.clear();
    signs_in(&core, &main).await;
    secrets.until(ViewState::Ready, None).await;
    fake.state().unauthorized.insert(path);
    fake.end_watches();
    secrets.until(rejected(), None).await;
    assert_eq!(plugin.runs(), runs + 3, "the person's two, and one more");
}

#[tokio::test]
async fn resources_say_why_the_sign_in_failed_until_one_succeeds() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    plugin.fail(true);
    let cluster = Cluster::default();
    cluster.fake.state().serve("", "pods", "Pod");
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut resources = follow(&core, &main).await;
    assert_eq!(
        failed(&mut resources).await,
        ErrorCode::CredentialsPluginFailed
    );
    a_minute_passes().await;
    let more = tokio::time::timeout(Duration::from_secs(1), resources.recv()).await;
    assert!(more.is_err(), "{more:?}");

    plugin.fail(false);
    answer(&cluster.fake, &[RESOURCES], Some(StatusCode::UNAUTHORIZED));
    signs_in(&core, &main).await;
    assert_eq!(failed(&mut resources).await, ErrorCode::ServerUnauthorized);

    cluster.fake.state().unauthorized.clear();
    signs_in(&core, &main).await;
    serves(&mut resources, "pods").await;
}

#[tokio::test]
async fn a_cluster_asked_again_answers_whatever_waited_and_says_whether_it_takes_requests() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    fake.state().serve("", "pods", "Pod");
    fake.add("pods", Some("a"), "p1");
    let paths = [RESOURCES, SECRETS, "/api/v1/namespaces/a/pods", "/version"];
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut listed = List::open(&core, &main, "secrets", &["a"]).await;
    listed.until(ViewState::Ready, None).await;
    answer(fake, &paths, Some(StatusCode::UNAUTHORIZED));
    fake.end_watches();
    listed.until(rejected(), None).await;
    let mut resources = follow(&core, &main).await;
    assert_eq!(failed(&mut resources).await, ErrorCode::ServerUnauthorized);
    let mut unlisted = List::open(&core, &main, "pods", &["a"]).await;
    unlisted.until(ViewState::Unauthorized, None).await;

    let refused = core.retry("kind-p").await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::ServerUnauthorized);
    unlisted.until(ViewState::Unauthorized, None).await;

    answer(fake, &paths, None);
    core.retry("kind-p").await.unwrap();
    listed.until(ViewState::Ready, None).await;
    unlisted.until(ViewState::Ready, None).await;
    serves(&mut resources, "pods").await;
}

#[tokio::test]
async fn a_list_over_rejected_credentials_reads_no_usage_until_the_cluster_takes_them() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    fake.serve_metrics("v1beta1");
    fake.state().serve("", "pods", "Pod");
    fake.add("pods", Some("a"), "p1");
    fake.pod_usage("a", "p1", &[("main", "1m", "1Mi")]);
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut pods = List::open(&core, &main, "pods", &["a"]).await;
    pods.shows(0..40, true);
    pods.until(ViewState::Ready, Some(MetricsState::Ready))
        .await;
    let memory = Cell::Int(1 << 20);
    pods.says(|list| list.last_row.contains(&memory)).await;

    let paths = ["/api/v1/namespaces/a/pods", USAGE];
    answer(fake, &paths, Some(StatusCode::UNAUTHORIZED));
    fake.end_watches();
    pods.says(|list| list.status == Some(rejected())).await;
    pods.says(|list| !list.last_row.contains(&memory)).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let before = (plugin.runs(), fake.count(USAGE));
    for _ in 0..3 {
        a_minute_of_watches(fake).await;
    }
    assert_eq!((plugin.runs(), fake.count(USAGE)), before);

    answers_in(fake, Duration::from_secs(1));
    core.retry("kind-p").await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(fake.count(USAGE), before.1, "nor while it is asked again");

    answer(fake, &paths, None);
    tried(fake, &[USAGE], async {
        core.retry("kind-p").await.unwrap();
        pods.says(|list| list.status == Some(ViewState::Ready))
            .await;
    })
    .await;
    pods.says(|list| list.last_row.contains(&memory)).await;
}

#[tokio::test]
async fn a_list_says_no_more_that_a_credential_was_rejected_once_the_plugin_gave_another() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut secrets = List::open(&core, &main, "secrets", &["a"]).await;
    secrets.until(ViewState::Ready, None).await;
    answer(fake, &[SECRETS], Some(StatusCode::UNAUTHORIZED));
    fake.end_watches();
    secrets.until(rejected(), None).await;

    answer(fake, &[SECRETS], Some(StatusCode::SERVICE_UNAVAILABLE));
    tried(fake, &[SECRETS], async {
        core.retry("kind-p").await.unwrap();
    })
    .await;
    signs_in(&core, &main).await;
    let unavailable = |list: &List| {
        matches!(&list.status, Some(ViewState::Stale { cause: Some(cause) })
            if cause.code == ErrorCode::ServerUnavailable)
    };
    secrets.says(unavailable).await;

    plugin.fail(true);
    let ended = sign_in(&core, &main).await;
    assert!(matches!(ended, PluginStatus::Failed { .. }), "{ended:?}");
    tried(fake, &[SECRETS], async {}).await;
    secrets.says_nothing_more().await;
    assert!(unavailable(&secrets), "{:?}", secrets.status);
}

#[tokio::test]
async fn releases_over_rejected_credentials_are_read_once_the_cluster_takes_them() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let failed = release(fake, 1);
    answer(fake, &[&failed], Some(StatusCode::SERVICE_UNAVAILABLE));
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut releases = List::releases(&core, &main, &["a", "b"]).await;
    releases
        .says(|list| list.status == Some(ViewState::Ready) && list.total == 1)
        .await;

    answer(fake, &[SECRETS, &failed], Some(StatusCode::UNAUTHORIZED));
    fake.end_watches();
    releases.says(|list| list.status == Some(rejected())).await;
    let new = release_in(fake, "b", 1);
    releases.says(|list| list.total == 2).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let asked = || (plugin.runs(), fake.count(&failed), fake.count(&new));
    let before = asked();
    for _ in 0..3 {
        a_minute_of_watches(fake).await;
    }
    assert_eq!(asked(), before);

    answer(fake, &[], None);
    tried(fake, &[&failed, &new], signs_in(&core, &main)).await;
}

#[tokio::test]
async fn lists_say_no_refusal_of_a_credential_while_the_cluster_is_asked_with_the_next() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let paths = [
        SECRETS,
        "/api/v1/namespaces/a/configmaps",
        "/api/v1/namespaces/b/secrets",
    ];
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut listed = List::open(&core, &main, "secrets", &["a"]).await;
    listed.until(ViewState::Ready, None).await;
    answer(fake, &paths, Some(StatusCode::UNAUTHORIZED));
    fake.end_watches();
    listed.until(rejected(), None).await;
    let mut unlisted = List::open(&core, &main, "configmaps", &["a"]).await;
    unlisted.until(ViewState::Unauthorized, None).await;
    let mut everywhere = List::open(&core, &main, "configmaps", &[]).await;
    everywhere.until(ViewState::Unauthorized, None).await;

    answers_in(fake, Duration::from_millis(500));
    for another_list_asks in [false, true] {
        let _asks = if another_list_asks {
            Some(List::open(&core, &main, "secrets", &["b"]).await)
        } else {
            signs_in(&core, &main).await;
            None
        };
        listed.until(ViewState::Stale { cause: None }, None).await;
        for list in [&mut unlisted, &mut everywhere] {
            list.until(ViewState::Connecting { cause: None }, None)
                .await;
        }
        listed.until(rejected(), None).await;
        for list in [&mut unlisted, &mut everywhere] {
            list.until(ViewState::Unauthorized, None).await;
        }
    }
}

#[tokio::test]
async fn resources_say_once_that_the_cluster_refuses_what_the_plugin_gave() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = refusing(RESOURCES);
    answers_in(&cluster.fake, Duration::from_millis(200));
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut resources = follow(&core, &main).await;
    let first = testing::next(&mut resources).await;
    assert!(matches!(first, Discovered::Pending { .. }), "{first:?}");
    let then = testing::next(&mut resources).await;
    assert!(matches!(then, Discovered::Failed { .. }), "{then:?}");
    let more = tokio::time::timeout(Duration::from_secs(1), resources.recv()).await;
    assert!(more.is_err(), "{more:?}");
}

#[tokio::test]
async fn resources_say_why_they_were_refused_where_the_next_credential_has_run_out() {
    let plugin = Plugin::new(r#"{"token":"t","expirationTimestamp":"2020-01-01T00:00:00Z"}"#);
    let cluster = refusing(RESOURCES);
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut resources = follow(&core, &main).await;
    assert_eq!(failed(&mut resources).await, ErrorCode::ServerUnauthorized);

    signs_in(&core, &main).await;
    let next = testing::next(&mut resources).await;
    assert!(matches!(next, Discovered::Pending { .. }), "{next:?}");
    assert_eq!(failed(&mut resources).await, ErrorCode::ServerUnauthorized);
    let more = tokio::time::timeout(Duration::from_secs(1), resources.recv()).await;
    assert!(more.is_err(), "{more:?}");
}

#[tokio::test]
async fn what_takes_a_credential_for_one_request_and_not_for_another_runs_the_plugin_once_more() {
    struct Case {
        refused: &'static str,
        refuse: fn(&Fake),
        namespaces: &'static [&'static str],
        listed_first: bool,
    }
    let cases = [
        Case {
            refused: "the watch",
            refuse: |fake| {
                fake.state().unauthorized_watches = true;
                fake.end_watches();
            },
            namespaces: &["a"],
            listed_first: true,
        },
        Case {
            refused: "a first list that streams",
            refuse: |fake| fake.state().unauthorized_watches = true,
            namespaces: &["a"],
            listed_first: false,
        },
        Case {
            refused: "the reviews of all namespaces",
            refuse: |fake| {
                fake.state()
                    .reviews_fail
                    .insert(None, StatusCode::UNAUTHORIZED);
            },
            namespaces: &[],
            listed_first: false,
        },
    ];
    join_all(cases.map(|case| async move {
        let plugin = Plugin::new(r#"{"token":"t"}"#);
        let cluster = Cluster::default();
        cluster.fake.add("pods", Some("a"), "p1");
        let data = tempfile::tempdir().unwrap();
        let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
        if !case.listed_first {
            (case.refuse)(&cluster.fake);
        }
        let mut pods = List::open(&core, &main, "pods", case.namespaces).await;
        if case.listed_first {
            pods.until(ViewState::Ready, None).await;
            (case.refuse)(&cluster.fake);
        }
        let refused = if case.listed_first {
            rejected()
        } else {
            ViewState::Unauthorized
        };
        pods.until(refused, None).await;

        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(
            plugin.runs(),
            2,
            "{}: the first, and one after the 401",
            case.refused
        );
    }))
    .await;
}
