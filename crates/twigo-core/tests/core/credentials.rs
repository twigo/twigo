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
    Ack, Cell, ContextAuth, Discovered, ErrorCode, Gvr, ListBatch, ListQuery, MetricsState,
    PluginStatus, ReleaseListQuery, SetWindow, Sort, SubscriptionId, ViewState,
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
    /// Of the last row to change.
    last_cell: Option<Cell>,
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
        let query = ListQuery {
            space: "kind-p".to_owned(),
            gvr: Gvr {
                group: String::new(),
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
            sort,
            count_by: None,
            group_by: None,
            values: None,
        };
        let (sender, batches) = mpsc::unbounded_channel();
        let id = core
            .list_subscribe(window, query, move |batch| sender.send(batch).is_ok())
            .await
            .unwrap();
        Self::of(window, id, batches)
    }

    async fn releases(core: &Core, window: &Arc<Window>, namespace: &str) -> Self {
        let query = ReleaseListQuery {
            space: "kind-p".to_owned(),
            namespaces: vec![namespace.to_owned()],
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
            last_cell: None,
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
                if let Some(row) = batch.upserts.last() {
                    self.last_cell = row.cells.last().cloned();
                }
            }
        };
        let within = tokio::time::timeout(Duration::from_secs(10), reached).await;
        assert!(
            within.is_ok(),
            "after 10 s it says {:?} with {:?} and {:?}",
            self.status,
            self.metrics,
            self.last_cell
        );
    }

    async fn says_nothing_more(&mut self) {
        let more = tokio::time::timeout(Duration::from_millis(500), self.batches.recv()).await;
        assert!(more.is_err(), "{more:?}");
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
        a_minute_passes().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        if again() {
            return;
        }
    }
    panic!("{paths:?} are not asked for again");
}

/// Ends each pause before a try that nobody asks for, and every timeout of whatever else runs in
/// the test.
async fn a_minute_passes() {
    tokio::time::pause();
    tokio::time::advance(Duration::from_mins(1)).await;
    tokio::time::resume();
}

/// Signs in, and waits until the plugin has given its credential.
async fn signs_in(core: &Started, window: &Window) {
    core.sign_in("kind-p").await.unwrap();
    let (sender, mut sent) = mpsc::unbounded_channel();
    let context = "kind-p".to_owned();
    let mut auth = core
        .follow_auth(window, context, move |next| sender.send(next).is_ok())
        .await;
    let ready = |auth: &ContextAuth| {
        let ContextAuth::Plugin { status, .. } = auth else {
            return false;
        };
        matches!(status, PluginStatus::Ready { .. })
    };
    while !ready(&auth) {
        auth = testing::next(&mut sent).await;
    }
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

    {
        let mut state = fake.state();
        state.unauthorized_takes = Duration::from_secs(1);
        state.reviews_take = Duration::from_secs(1);
    }
    tried_unasked(fake, &waiting).await;
    fake.state().unauthorized_takes = Duration::ZERO;
    answer(fake, &refused, None);
    signs_in(&core, &main).await;
    pods.until(ViewState::Ready, Some(MetricsState::Ready))
        .await;
    secrets.until(ViewState::Ready, None).await;
    everywhere.until(ViewState::Ready, None).await;
    serves(&mut resources, "gadgets").await;
    assert_eq!(plugin.runs(), 4, "the person's two, and none beside them");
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
    let runs = plugin.runs();

    for the_outage_came_first in [false, true] {
        is_down();
        if the_outage_came_first {
            tried_unasked(fake, &[RESOURCES, SECRETS, REVIEWS]).await;
            secrets.says_nothing_more().await;
            everywhere.says_nothing_more().await;
            assert!(resources.is_empty(), "each says that it was refused");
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
    assert_eq!(plugin.runs(), runs + 2, "the person's two");

    is_down();
    signs_in(&core, &main).await;
    secrets.says(waits).await;
    let mut asked = List::open(&core, &main, "secrets", &["a"]).await;
    refuses();
    asked.until(ViewState::Unauthorized, None).await;
    assert_eq!(plugin.runs(), runs + 4, "the person's three, and one more");
}

#[tokio::test]
async fn another_plugin_in_the_kubeconfig_is_run_for_what_the_cluster_refused() {
    let waits_for = [None, Some(&["a"][..]), Some(&[])];
    join_all(waits_for.map(|listed| async move {
        let [plugin, other] = [r#"{"token":"t"}"#, r#"{"token":"u"}"#].map(Plugin::new);
        let cluster = Cluster::default();
        let refused = Some(StatusCode::UNAUTHORIZED);
        answer(&cluster.fake, &[RESOURCES, SECRETS], refused);
        let data = tempfile::tempdir().unwrap();
        let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
        let (_secrets, _resources);
        if let Some(namespaces) = listed {
            let mut secrets = List::open(&core, &main, "secrets", namespaces).await;
            secrets.until(ViewState::Unauthorized, None).await;
            _secrets = secrets;
        } else {
            let mut resources = follow(&core, &main).await;
            assert_eq!(failed(&mut resources).await, ErrorCode::ServerUnauthorized);
            _resources = resources;
        }

        let kubeconfig = testing::kubeconfig(&[], Some(&other.path()));
        std::fs::write(data.path().join("config"), kubeconfig).unwrap();
        let digest = loop {
            if let [found] = &core.review().await.plugins[..] {
                break found.plugin.digest.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        core.trust_plugins(vec![digest]).unwrap();
        testing::until(&format!("it runs for {listed:?}"), || other.runs() > 0).await;
    }))
    .await;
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
    a_minute_passes().await;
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
    fake.serve_metrics("v1beta1");
    fake.state().serve("", "pods", "Pod");
    fake.allow(None, "list", "pods");
    let more_than_asked_at_once = 8;
    let namespaces: Vec<String> = (0..2 * more_than_asked_at_once)
        .map(|at| format!("n{at:02}"))
        .collect();
    let usage = |namespace: &String| USAGE.replace("/a/", &format!("/{namespace}/"));
    let paths: Vec<String> = namespaces.iter().map(usage).collect();
    let (shown, scrolled) = paths.split_at(more_than_asked_at_once);
    let [shown, scrolled] =
        [shown, scrolled].map(|paths| paths.iter().map(String::as_str).collect::<Vec<_>>());
    for namespace in &namespaces {
        fake.add("pods", Some(namespace), "p");
    }
    let everywhere = "/apis/metrics.k8s.io/v1beta1/pods";
    {
        let mut state = fake.state();
        state.unauthorized.extend(paths.iter().cloned());
        state.unauthorized.insert(everywhere.to_owned());
    }
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut pods = List::open(&core, &main, "pods", &[]).await;
    pods.until(ViewState::Ready, None).await;
    tried(fake, &shown, async { pods.shows(0..8, true) }).await;
    pods.until(ViewState::Ready, Some(MetricsState::Unavailable))
        .await;
    tried_unasked(fake, &shown).await;
    tried(fake, &scrolled, async { pods.shows(8..16, true) }).await;
    assert_eq!(plugin.runs(), 2, "the first, and one after the 401");

    let by_cpu = Sort {
        column: "CPU".to_owned(),
        descending: true,
    };
    let sorted = List::sorted(&core, &main, "pods", &[], Some(by_cpu)).await;
    sorted.shows(0..8, true);
    testing::until("it is asked for and, as the plugin has run, again", || {
        fake.count(everywhere) > 1
    })
    .await;
    tried_unasked(fake, &shown).await;
    assert_eq!(plugin.runs(), 3, "and one for who opened a list of it");
}

#[tokio::test]
async fn a_release_refused_for_the_credential_runs_no_plugin_by_itself_and_says_why_it_was_last() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let name = "sh.helm.release.v1.web.v1";
    let labels = json!({ "owner": "helm", "name": "web", "version": "1", "status": "deployed" });
    let release = json!({
        "kind": "Secret",
        "apiVersion": "v1",
        "type": "helm.sh/release.v1",
        "metadata": { "name": name, "namespace": "a", "uid": name, "labels": labels },
    });
    fake.put("", "secrets", Some("a"), release);
    let path = format!("{SECRETS}/{name}");
    fake.state().unauthorized.insert(path.clone());
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut pods = List::open(&core, &main, "pods", &["a"]).await;
    pods.until(ViewState::Ready, None).await;
    let has_problem = |code: ErrorCode| {
        let code = Cell::Text(code.wire().to_owned());
        move |list: &List| list.last_cell.as_ref() == Some(&code)
    };

    plugin.fail(true);
    let mut releases = List::releases(&core, &main, "a").await;
    releases
        .says(has_problem(ErrorCode::CredentialsPluginFailed))
        .await;
    a_minute_passes().await;
    releases.says_nothing_more().await;
    assert_eq!(plugin.runs(), 2, "the first, and one after the 401");

    plugin.fail(false);
    signs_in(&core, &main).await;
    tried_unasked(fake, &[&path]).await;
    releases
        .says(has_problem(ErrorCode::ServerUnauthorized))
        .await;
    assert_eq!(plugin.runs(), 3, "the person's");
}

#[tokio::test]
async fn who_asks_while_the_kept_credential_is_tried_has_the_plugin_run() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let path = SECRETS.to_owned();
    fake.state().unauthorized.insert(path.clone());
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut secrets = List::open(&core, &main, "secrets", &["a"]).await;
    secrets.until(ViewState::Unauthorized, None).await;
    let runs = plugin.runs();

    let asked = fake.count(&path);
    fake.state().unauthorized_takes = Duration::from_millis(500);
    signs_in(&core, &main).await;
    testing::until("a try is under way", || fake.count(&path) > asked).await;
    fake.state().unauthorized_takes = Duration::ZERO;
    let _who_asks = List::open(&core, &main, "secrets", &["a"]).await;
    testing::until("the plugin runs for who asks", || plugin.runs() == runs + 2).await;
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
    secrets.until(ViewState::Unauthorized, None).await;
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
    let breaks = |list: &List| matches!(list.status, Some(ViewState::Stale { cause: Some(_) }));
    secrets.says(breaks).await;
    {
        let mut state = fake.state();
        state.no_endpoints.clear();
        state.unauthorized.insert(path.clone());
    }
    secrets.until(ViewState::Unauthorized, None).await;
    assert_eq!(plugin.runs(), runs + 1, "the person's");

    fake.state().unauthorized.clear();
    signs_in(&core, &main).await;
    secrets.until(ViewState::Ready, None).await;
    fake.state().unauthorized.insert(path);
    fake.end_watches();
    secrets.until(ViewState::Unauthorized, None).await;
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
        pods.until(ViewState::Unauthorized, None).await;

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
