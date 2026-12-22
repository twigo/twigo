//! What a failed sign-in stops, and what brings it back, over the cache's
//! fake and a credential plugin that notes its runs.
//!
//! cargo test -p twigo-core --test core credentials::

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use twigo_core::testing::{self, Cluster};
use twigo_core::{Core, Window};
use twigo_ipc::{
    Ack, Gvr, ListBatch, ListQuery, MetricsState, SetWindow, SubscriptionId, ViewState,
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
        let reached = async {
            while self.status.as_ref() != Some(&status) || self.metrics != metrics {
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
            "not {status:?} with {metrics:?} within 10 s but {:?} with {:?}",
            self.status,
            self.metrics
        );
    }
}

#[tokio::test]
async fn what_a_failed_sign_in_stopped_goes_on_by_itself_and_runs_no_plugin() {
    let plugin = Plugin::new(r#"{"token":"t"}"#);
    let cluster = Cluster::default();
    let fake = &cluster.fake;
    fake.serve_metrics("v1beta1");
    fake.add("pods", Some("a"), "p1");
    fake.pod_usage("a", "p1", &[("main", "1m", "1Mi")]);
    fake.add("secrets", Some("a"), "s1");
    fake.add("configmaps", Some("a"), "c1");
    fake.allow(Some("a"), "list", "configmaps");
    let data = tempfile::tempdir().unwrap();
    let kubeconfig = testing::kubeconfig(&[], Some(&plugin.path()));
    let (core, windows) = cluster.core(&kubeconfig, data.path()).await;
    core.space_open("kind-p").await.unwrap();
    let review = core.review().await;
    core.trust_plugins(vec![review.plugins[0].plugin.digest.clone()])
        .unwrap();
    windows.focus("main", true);
    let main = windows.open("main");
    let mut pods = List::open(&core, &main, "pods", &["a"]).await;
    pods.until(ViewState::Ready, None).await;

    let refused = [
        "/apis/metrics.k8s.io/v1beta1/namespaces/a/pods",
        "/api/v1/namespaces/a/secrets",
        "/api/v1/configmaps",
    ];
    plugin.fail(true);
    fake.state().unauthorized = refused.map(str::to_owned).into();
    pods.shows(true);
    pods.until(ViewState::Ready, Some(MetricsState::Unavailable))
        .await;
    let mut secrets = List::open(&core, &main, "secrets", &["a"]).await;
    secrets.until(ViewState::Unauthorized, None).await;
    let mut everywhere = List::open(&core, &main, "configmaps", &[]).await;
    everywhere.until(ViewState::Unauthorized, None).await;
    assert_eq!(plugin.runs(), 2, "the first, and one after the 401");

    plugin.fail(false);
    let tries = || refused.map(|path| fake.count(path));
    let before = tries();
    core.sign_in("kind-p").await.unwrap();
    testing::until("each tries the credential the sign-in got", || {
        std::iter::zip(tries(), before).all(|(tries, before)| tries > before)
    })
    .await;

    fake.state().unauthorized.clear();
    core.sign_in("kind-p").await.unwrap();
    pods.until(ViewState::Ready, Some(MetricsState::Ready))
        .await;
    secrets.until(ViewState::Ready, None).await;
    everywhere.until(ViewState::Ready, None).await;
    assert_eq!(plugin.runs(), 4, "the person's two, and none beside them");
}
