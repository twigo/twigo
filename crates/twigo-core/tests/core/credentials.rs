//! What a failed sign-in stops, and what brings it back, over the cache's
//! fake and a credential plugin that notes its runs.
//!
//! cargo test -p twigo-core --test core credentials::

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use http::StatusCode;
use tokio::sync::mpsc;
use twigo_cache::fake::Fake;
use twigo_core::testing::{self, Cluster};
use twigo_core::{Core, Started, Window, Windows};
use twigo_ipc::{
    Ack, Discovered, ErrorCode, Gvr, ListBatch, ListQuery, MetricsState, SetWindow, SubscriptionId,
    ViewState,
};

use crate::Plugin;

/// A list of a page, with what its batches said last.
struct List {
    window: Arc<Window>,
    id: SubscriptionId,
    batches: mpsc::UnboundedReceiver<ListBatch>,
    status: Option<ViewState>,
    metrics: Option<MetricsState>,
}

impl List {
    async fn open(core: &Core, window: &Arc<Window>, resource: &str, namespaces: &[&str]) -> Self {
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
            sort: None,
            count_by: None,
            group_by: None,
            values: None,
        };
        let (sender, batches) = mpsc::unbounded_channel();
        let id = core
            .list_subscribe(window, query, move |batch| sender.send(batch).is_ok())
            .await
            .unwrap();
        let list = Self {
            window: Arc::clone(window),
            id,
            batches,
            status: None,
            metrics: None,
        };
        list.shows(false);
        list
    }

    /// Shows its first rows, and reads their usage if `metrics`.
    fn shows(&self, metrics: bool) {
        let window = SetWindow {
            id: self.id,
            start: 0,
            end: 40,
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
                let ack = Ack {
                    id: self.id,
                    seq: batch.seq,
                };
                self.window.list_ack(ack).unwrap();
                self.status = Some(batch.status);
                self.metrics = batch.metrics.or(self.metrics);
            }
        };
        let within = tokio::time::timeout(Duration::from_secs(10), reached).await;
        assert!(
            within.is_ok(),
            "after 10 s it says {:?} with {:?}",
            self.status,
            self.metrics
        );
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
    let (sender, mut resources) = mpsc::unbounded_channel();
    core.follow_resources(&main, "kind-p", move |next| sender.send(next).is_ok())
        .await;
    serves(&mut resources, "pods").await;

    let refuse = |refuses: bool| {
        let mut state = fake.state();
        state.unauthorized.clear();
        state.reviews_fail.clear();
        if refuses {
            state.unauthorized.extend(
                [
                    "/apis",
                    "/apis/metrics.k8s.io/v1beta1/namespaces/a/pods",
                    "/api/v1/namespaces/a/secrets",
                ]
                .map(str::to_owned),
            );
            state.reviews_fail.insert(None, StatusCode::UNAUTHORIZED);
        }
    };
    let tries = || {
        let asked = &fake.state().requests;
        [
            "/apis",
            "/apis/metrics.k8s.io/v1beta1/namespaces/a/pods",
            "/api/v1/namespaces/a/secrets",
            "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews",
        ]
        .map(|path| {
            let to = |(_, uri): &&(_, String)| uri.split('?').next() == Some(path);
            asked.iter().filter(to).count()
        })
    };
    let [discoveries, ..] = tries();
    plugin.fail(true);
    refuse(true);
    fake.state().serve("example.com", "gadgets", "Gadget");
    fake.add_to(
        "apiextensions.k8s.io",
        "customresourcedefinitions",
        None,
        "gadgets.example.com",
    );
    testing::until("discovery is refused", || tries()[0] > discoveries).await;
    pods.shows(true);
    pods.until(ViewState::Ready, Some(MetricsState::Unavailable))
        .await;
    let mut secrets = List::open(&core, &main, "secrets", &["a"]).await;
    secrets.until(ViewState::Unauthorized, None).await;
    let mut everywhere = List::open(&core, &main, "configmaps", &[]).await;
    everywhere.until(ViewState::Unauthorized, None).await;
    assert_eq!(plugin.runs(), 2, "the first, and one after the 401");

    plugin.fail(false);
    let before = tries();
    core.sign_in("kind-p").await.unwrap();
    testing::until("each tries the credential the sign-in got", || {
        std::iter::zip(tries(), before).all(|(tries, before)| tries > before)
    })
    .await;

    refuse(false);
    core.sign_in("kind-p").await.unwrap();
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
    let paths = ["/apis", "/api/v1/namespaces/a/secrets"].map(str::to_owned);
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let refuses = || {
        let mut state = fake.state();
        state.no_endpoints.clear();
        state.unauthorized.extend(paths.clone());
        state.reviews_fail.insert(None, StatusCode::UNAUTHORIZED);
    };
    let is_down = || {
        let mut state = fake.state();
        state.unauthorized.clear();
        state.no_endpoints.extend(paths.clone());
        let down = StatusCode::SERVICE_UNAVAILABLE;
        state.reviews_fail.insert(None, down);
    };
    let waits = |list: &List| matches!(list.status, Some(ViewState::Connecting { cause: Some(_) }));

    refuses();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let (sender, mut resources) = mpsc::unbounded_channel();
    core.follow_resources(&main, "kind-p", move |next| sender.send(next).is_ok())
        .await;
    assert_eq!(failed(&mut resources).await, ErrorCode::ServerUnauthorized);
    let mut secrets = List::open(&core, &main, "secrets", &["a"]).await;
    secrets.until(ViewState::Unauthorized, None).await;
    let mut everywhere = List::open(&core, &main, "configmaps", &[]).await;
    everywhere.until(ViewState::Unauthorized, None).await;
    let runs = plugin.runs();

    is_down();
    core.sign_in("kind-p").await.unwrap();
    assert_eq!(failed(&mut resources).await, ErrorCode::ServerUnavailable);
    secrets.says(waits).await;
    everywhere.says(waits).await;
    refuses();
    assert_eq!(failed(&mut resources).await, ErrorCode::ServerUnauthorized);
    secrets.until(ViewState::Unauthorized, None).await;
    everywhere.until(ViewState::Unauthorized, None).await;
    assert_eq!(plugin.runs(), runs + 1, "the person's");

    is_down();
    core.sign_in("kind-p").await.unwrap();
    secrets.says(waits).await;
    let mut asked = List::open(&core, &main, "secrets", &["a"]).await;
    refuses();
    asked.until(ViewState::Unauthorized, None).await;
    assert_eq!(plugin.runs(), runs + 3, "the person's two, and one more");
}

#[tokio::test]
async fn who_asks_while_the_kept_credential_is_tried_has_the_plugin_run() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    let path = "/api/v1/namespaces/a/secrets".to_owned();
    fake.state().unauthorized.insert(path.clone());
    let data = tempfile::tempdir().unwrap();
    let (core, _windows, main) = trusting(&plugin, &cluster, data.path()).await;
    let mut secrets = List::open(&core, &main, "secrets", &["a"]).await;
    secrets.until(ViewState::Unauthorized, None).await;
    let runs = plugin.runs();

    let asked = fake.count(&path);
    fake.state().unauthorized_takes = Duration::from_millis(500);
    core.sign_in("kind-p").await.unwrap();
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
    let path = "/api/v1/namespaces/a/secrets".to_owned();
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
    core.sign_in("kind-p").await.unwrap();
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
    core.sign_in("kind-p").await.unwrap();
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
    let (sender, mut resources) = mpsc::unbounded_channel();
    core.follow_resources(&main, "kind-p", move |next| sender.send(next).is_ok())
        .await;
    assert_eq!(
        failed(&mut resources).await,
        ErrorCode::CredentialsPluginFailed
    );
    tokio::time::pause();
    tokio::time::advance(Duration::from_mins(1)).await;
    tokio::time::resume();
    let more = tokio::time::timeout(Duration::from_secs(1), resources.recv()).await;
    assert!(more.is_err(), "{more:?}");

    plugin.fail(false);
    let unauthorized = "/apis".to_owned();
    cluster.fake.state().unauthorized.insert(unauthorized);
    core.sign_in("kind-p").await.unwrap();
    assert_eq!(failed(&mut resources).await, ErrorCode::ServerUnauthorized);

    cluster.fake.state().unauthorized.clear();
    core.sign_in("kind-p").await.unwrap();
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
