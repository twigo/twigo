//! The batcher (ARCHITECTURE 3.5): a list's item on the flush kernel ([`crate::flush`]), which
//! flushes the list's query view. It sends nothing before the webview's first window, which
//! comes once the webview has the subscription's id: a first batch over rows already listed
//! would show a list with none of them. While a batch waits, the changes coalesce in the row
//! stores' feeds, so a hidden window, which acknowledges nothing since the webview acks on an
//! animation frame, costs no more memory than its rows and no wake-ups, and the next batch
//! carries everything.
//!
//! The rows come from a [`Source`]: a hub subscription, or rows made from
//! one, such as a release list's.
//!
//! The view part of the query, the text, the sort, the counts, the groups and
//! the values, changes in place ([`Batcher::set_view`]): the view reorders,
//! counts and groups the rows it holds, and asks its source for every row
//! again only when the text changes, since it holds just the rows that the
//! text keeps. The batch that reflects a change carries its number.
//!
//! A list of a kind that owns pods also reads their pods through a [`Join`], drained at each
//! flush after its rows (ARCHITECTURE 3.4), and says which of its rows have pods that fail or
//! wait as the Health column; a list of pods reads the ReplicaSets that own them through one,
//! while it is grouped by workload. After them, since a change that lands between the two reads is
//! then in what the join read: a ReplicaSet's row never takes its health from a readiness older
//! than its own.
//!
//! A list of pods or nodes whose context serves metrics also joins them
//! (ARCHITECTURE 3.6): it asks the poller for the namespaces of its window at
//! each flush, and for nothing before its first window, while its metric
//! columns are not read, or once a batch has gone unacknowledged for a poll's
//! interval, as a hidden window leaves it. One sorted by a metric holds the
//! first batch that shows its rows until its scopes have answered once, for
//! at most [`FIRST_ANSWER`], so that the first order is the true one.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use futures::FutureExt;
use tokio::sync::watch;
use tokio::time::{Instant, sleep_until};
use twigo_extension::{Extensions, Kind};
use twigo_ipc::{Gvr, IpcError, ListBatch, ViewState};

use crate::flush::{Batches, Running};
use crate::hub::{Join, Shown, Subscription};
use crate::metrics::{FIRST_ANSWER, INTERVAL, Opening, Reader};
use crate::reasons::Reasons;
use crate::table::Row;
use crate::view::{QueryView, Shape, Spec};

/// What a list reads of the rows it shows.
pub trait Source: Send + 'static {
    /// What changed in the rows that show since the last call, and the state
    /// and the parts that say which these are ([`Subscription::drain_shown`]);
    /// with `all`, every row that shows as a [`crate::hub::Delta::Reset`] does.
    fn drain_shown(&mut self, all: bool) -> Shown<Row>;

    /// The rows are those of the namespaces the person may list, which all
    /// namespaces came to ([`Subscription::resolved`]).
    fn resolved(&self) -> bool;
}

impl Source for Subscription<Row> {
    fn drain_shown(&mut self, all: bool) -> Shown<Row> {
        Subscription::drain_shown(self, all)
    }

    fn resolved(&self) -> bool {
        Subscription::resolved(self)
    }
}

/// The extensions whose rule may tell the health of a list's rows, and whose rows.
pub struct Extended {
    pub set: watch::Receiver<Arc<Extensions>>,
    pub gvr: Gvr,
}

impl Extended {
    /// The kind of the set in use that tells the health of the rows, if any.
    pub fn rule(&mut self) -> Option<Arc<Kind>> {
        let set = self.set.borrow_and_update();
        set.health(&self.gvr.group, &self.gvr.resource, &self.gvr.version)
    }
}

/// A running list: dropping it ends its task and its subscription.
pub struct Batcher {
    running: Running<Pending>,
    /// The number of the newest view change kept, whether it waits or the task took it.
    newest_view: Mutex<u32>,
}

/// What the webview asked for since the task last looked.
#[derive(Default)]
struct Pending {
    window: Option<Window>,
    seen: Option<bool>,
    view: Option<(u32, Shape)>,
    extended: Option<Extended>,
}

#[derive(Clone, Copy)]
struct Window {
    start: u32,
    end: u32,
    metrics: bool,
}

impl Batcher {
    /// Sends each batch through `send` until it says the webview is gone.
    /// `item` names the list for a panic's end and for `TWIGO_PANIC`.
    pub fn spawn(
        item: &'static str,
        source: impl Source,
        spec: Spec,
        metrics: Option<Opening>,
        join: Option<Join>,
        reasons: Option<Box<dyn Reasons>>,
        send: impl FnMut(ListBatch) -> bool + Send + 'static,
    ) -> Self {
        let run = Run::new(source, spec, metrics, join, reasons);
        Self {
            running: Running::spawn(item, run, send),
            newest_view: Mutex::new(0),
        }
    }

    /// Takes the rule the set of `extended` gives the list's rows from now on, as it changes.
    pub fn follow(&self, extended: Extended) {
        self.running
            .ask(|pending| pending.extended = Some(extended));
    }

    /// The rows from `start` up to `end`, exclusive, flushed without
    /// waiting for the interval once nothing is unacknowledged.
    pub fn set_window(&self, start: u32, end: u32, metrics: bool) {
        self.running.ask(|pending| {
            pending.window = Some(Window {
                start,
                end,
                metrics,
            });
        });
    }

    /// Whether somebody looks at the list, which reads why its items fail or wait only then.
    pub fn set_seen(&self, seen: bool) {
        self.running.ask(|pending| pending.seen = Some(seen));
    }

    /// Changes the view part of the query to `shape`, which batches reflect from the next one
    /// on, each saying `view`. Changes that come while a batch waits for its ack go out
    /// together with the last of them. A change numbered no higher than one already kept came
    /// late, since commands reach the core in no set order, and is dropped.
    pub fn set_view(&self, view: u32, shape: Shape) {
        let mut newest = self.newest_view.lock().expect("batcher lock");
        if view <= *newest {
            return;
        }
        *newest = view;
        self.running
            .ask(|pending| pending.view = Some((view, shape)));
    }

    pub fn ack(&self, seq: u32) {
        self.running.ack(seq);
    }
}

/// A list sorted by a metric, whose window reads metrics, has the order of its rows wrong until
/// the answers come, so the first batch with rows waits for them.
#[derive(Default)]
struct FirstOrder {
    waiting_since: Option<Instant>,
    shown: bool,
}

impl FirstOrder {
    fn holds(&mut self, view: &QueryView, settled: bool) -> bool {
        if self.shown || settled || !view.sorts_by_metric() {
            return false;
        }
        let since = *self.waiting_since.get_or_insert_with(Instant::now);
        since.elapsed() < FIRST_ANSWER
    }
}

struct Run<S> {
    source: S,
    view: QueryView,
    opening: Option<Opening>,
    metrics: Option<Reader>,
    join: Option<Join>,
    extended: Option<Extended>,
    range: Option<(u32, u32)>,
    reading: bool,
    reshaped: Option<(u32, Shape)>,
    unanswered: Option<Instant>,
    first_order: FirstOrder,
}

impl<S: Source> Run<S> {
    fn new(
        source: S,
        spec: Spec,
        opening: Option<Opening>,
        join: Option<Join>,
        reasons: Option<Box<dyn Reasons>>,
    ) -> Self {
        let mut view = QueryView::new(spec);
        if join.is_some() {
            view.joining();
        }
        if let Some(reader) = reasons {
            view.reasons_from(reader);
        }
        Self {
            source,
            view,
            opening,
            metrics: None,
            join,
            extended: None,
            range: None,
            reading: false,
            reshaped: None,
            unanswered: None,
            first_order: FirstOrder::default(),
        }
    }
}

impl<S: Source> Batches for Run<S> {
    type Asked = Pending;
    type Batch = ListBatch;

    fn take(&mut self, asked: Pending) -> bool {
        let Pending {
            window,
            seen,
            view,
            extended,
        } = asked;
        if let Some(mut extended) = extended {
            self.view.told_by(extended.rule());
            self.extended = Some(extended);
        }
        if let Some(seen) = seen {
            self.view.set_seen(seen);
        }
        let mut moved = false;
        if view.is_some() {
            self.reshaped = view;
            moved = true;
        }
        if let Some(Window {
            start,
            end,
            metrics: read,
        }) = window
        {
            self.view.set_window(start, end);
            self.reading = read;
            moved |= self.range != Some((start, end));
            self.range = Some((start, end));
        }
        moved
    }

    fn ready(&self) -> bool {
        self.range.is_some()
    }

    fn acked(&mut self) {
        self.unanswered = None;
    }

    async fn wake(&mut self) {
        let unanswered = self.unanswered;
        let held = async {
            match unanswered {
                Some(at) => sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        let extended = &mut self.extended;
        let changed = async {
            match extended {
                Some(extended) => match extended.set.changed().await {
                    Ok(()) => extended.rule(),
                    Err(_) => std::future::pending().await,
                },
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = held => {
                if let Some(metrics) = &mut self.metrics {
                    metrics.want(HashSet::new());
                }
                self.view.unread();
                self.unanswered = None;
            }
            () = self.view.answered() => {}
            rule = changed => self.view.told_by(rule),
        }
    }

    async fn batch(&mut self, seq: u32) -> Option<ListBatch> {
        if let Some(pending) = &mut self.opening
            && let Some(reader) = pending.now_or_never()
        {
            self.metrics = Some(reader);
            self.opening = None;
        }
        if let Some(metrics) = &self.metrics {
            self.view.set_api(metrics.api());
        }
        let all = match self.reshaped.take() {
            Some((number, shape)) => {
                self.first_order = FirstOrder::default();
                self.view.reshape(number, shape)
            }
            None => false,
        };
        let Shown {
            delta,
            status,
            parts,
            rejected,
        } = self.source.drain_shown(all);
        self.view.set_rejected(rejected);
        self.view.apply(delta);
        if let Some(join) = &mut self.join {
            if self.view.reads_join() {
                self.view.join(join.read());
            } else {
                join.rest();
            }
        }
        let mut settled = true;
        if let Some(metrics) = &mut self.metrics {
            if self.source.resolved() {
                self.view.resolved();
            }
            metrics.want(self.view.wants(self.reading));
            let (answered, update) = metrics.read();
            settled = answered;
            self.view.samples(update);
            self.view
                .sample_entered(|namespace, name| metrics.sample(namespace, name));
        }
        if self.first_order.holds(&self.view, settled) {
            return None;
        }
        let batch = self.view.batch(seq, status, parts)?;
        self.first_order.shown |= batch.total > 0;
        let reads_metrics = self
            .metrics
            .as_ref()
            .is_some_and(|metrics| !metrics.wants().is_empty());
        self.unanswered =
            (reads_metrics || self.view.asks_reasons()).then(|| Instant::now() + INTERVAL);
        Some(batch)
    }

    fn ended(&mut self, seq: u32, _asked: &mut Pending) -> ListBatch {
        self.view.ended(
            seq,
            ViewState::Error {
                error: IpcError::panicked("this list"),
            },
        )
    }
}

#[cfg(test)]
mod joined;
#[cfg(test)]
mod metered;

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use crate::flush::FLUSH;
    use serde_json::json;
    use tokio::sync::{mpsc, watch};
    use tokio::time::{Instant, sleep};
    use twigo_extension::{Extension, Extensions};
    use twigo_ipc::{ErrorCode, Gvr, ListQuery, Part, PartState, Parts, Sort, ViewState};
    use twigo_kube::client::{Budgets, Clients};

    use super::*;
    use crate::fake::Fake;
    use crate::hub::{Hub, Query, RowFormat};
    use crate::reasons::At;
    use crate::reasons::testing::Told;
    use crate::request::Selectors;
    use crate::view::window_rows;
    use twigo_kinds::PODS;

    struct Rig {
        fake: Fake,
        /// The hub's upstreams end with it.
        _hub: (Hub, Arc<Clients>),
        batcher: Batcher,
        batches: mpsc::UnboundedReceiver<(Instant, ListBatch)>,
    }

    async fn rig() -> Rig {
        let rig = unwindowed().await;
        rig.batcher.set_window(0, 100, false);
        rig
    }

    async fn subscribed() -> (Fake, (Hub, Arc<Clients>), Subscription<Row>, Spec) {
        let fake = Fake::default();
        fake.add("pods", Some("a"), "p1");
        subscribed_to(fake, &["a"]).await
    }

    async fn subscribed_to(
        fake: Fake,
        namespaces: &[&str],
    ) -> (Fake, (Hub, Arc<Clients>), Subscription<Row>, Spec) {
        subscribed_as(fake, namespaces, RowFormat::Metadata).await
    }

    async fn subscribed_as(
        fake: Fake,
        namespaces: &[&str],
        format: RowFormat,
    ) -> (Fake, (Hub, Arc<Clients>), Subscription<Row>, Spec) {
        let namespaces: Vec<String> = namespaces.iter().map(|&name| name.to_owned()).collect();
        let (hub, clients) = fake.hub(Budgets::default());
        let subscription = hub
            .rows(Query {
                context: "kind-test".to_owned(),
                resource: PODS.resource(),
                format,
                namespaces: namespaces.clone(),
                selectors: Selectors::default(),
            })
            .await
            .unwrap();
        let spec = Spec::new("kind-test", &pods_query(namespaces), None).unwrap();
        (fake, (hub, clients), subscription, spec)
    }

    fn pods_query(namespaces: Vec<String>) -> ListQuery {
        ListQuery {
            space: "kind-test".to_owned(),
            gvr: Gvr {
                group: String::new(),
                version: "v1".to_owned(),
                resource: "pods".to_owned(),
            },
            namespaced: true,
            namespaces,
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
        }
    }

    async fn annotated() -> (Rig, Told) {
        let fake = Fake::default();
        fake.print_pods();
        fake.put(
            "",
            "pods",
            Some("a"),
            json!({
                "kind": "Pod",
                "apiVersion": "v1",
                "metadata": { "name": "p1", "namespace": "a", "uid": "p1" },
                "status": { "printed": "Error" },
            }),
        );
        let (fake, hub, subscription, _) = subscribed_as(fake, &["a"], RowFormat::Table).await;
        let annotated = ListQuery {
            annotated: true,
            ..pods_query(vec!["a".to_owned()])
        };
        let spec = Spec::new("kind-test", &annotated, None).unwrap();
        let told = Told::default();
        let (sender, batches) = mpsc::unbounded_channel();
        let batcher = Batcher::spawn(
            "list",
            subscription,
            spec,
            None,
            None,
            Some(Box::new(told.clone())),
            move |batch| sender.send((Instant::now(), batch)).is_ok(),
        );
        let rig = Rig {
            fake,
            _hub: hub,
            batcher,
            batches,
        };
        (rig, told)
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_wakes_its_list_and_one_left_unacknowledged_asks_about_no_pod() {
        let (mut rig, told) = annotated().await;
        rig.batcher.set_window(0, 10, false);
        rig.until_total(1).await;
        let at = At::Failing {
            resource_version: "1".into(),
        };
        let asked = [("p1".to_owned(), Some(at))];
        assert_eq!(told.wanted(), asked);

        told.say("p1", "panic: boom");
        let answered = tokio::time::timeout(Duration::from_secs(1), rig.batches.recv());
        let (_, answered) = answered.await.expect("a batch for the answer").unwrap();
        let why = answered.upserts[0].why.as_ref().unwrap();
        assert_eq!(why.said.as_deref(), Some("panic: boom"));

        sleep(INTERVAL - Duration::from_secs(1)).await;
        assert_eq!(told.wanted(), asked, "the batch may still be on its way");
        sleep(Duration::from_secs(2)).await;
        assert_eq!(told.wanted(), [], "a hidden window reads nothing");

        rig.batcher.ack(answered.seq);
        sleep(FLUSH * 2).await;
        assert_eq!(told.wanted(), asked);
    }

    #[tokio::test(start_paused = true)]
    async fn a_list_over_rejected_credentials_keeps_what_it_says_of_a_pod_and_asks_about_none() {
        let (mut rig, told) = annotated().await;
        rig.batcher.set_window(0, 10, false);
        rig.until_total(1).await;
        told.say("p1", "panic: boom");
        let (_, answered) = rig.next().await;
        rig.batcher.ack(answered.seq);
        let asked = told.wanted();
        assert_eq!(asked.len(), 1);

        rig.fake.state().unauthorized_watches = true;
        rig.fake.end_watches();
        loop {
            let (_, batch) = rig.next().await;
            rig.batcher.ack(batch.seq);
            assert_eq!((batch.total, batch.upserts.len()), (1, 0), "{batch:?}");
            if matches!(batch.status, ViewState::Stale { cause: Some(_) }) {
                break;
            }
        }
        assert_eq!(told.wanted(), []);

        rig.fake.state().unauthorized_watches = false;
        rig.until_total(1).await;
        assert_eq!(told.wanted(), asked);
    }

    fn extension(name: &str, resource: &str, health: &str) -> Arc<Extension> {
        let file = format!(
            "title: Widgets\nversion: 0.1.0\ntwigo: \">=0.1\"\nsummary: Widgets.\nkinds:\n  - group: example.com\n    kind: Widget\n    resource: {resource}\n    versions: [v1]\n    health: {health}\n"
        );
        Arc::new(Extension::read(name, &file, &semver::Version::new(0, 1, 0)).unwrap())
    }

    #[tokio::test(start_paused = true)]
    async fn a_list_follows_the_rule_of_the_set_in_use_and_nothing_else_of_it() {
        let fake = Fake::default();
        fake.print("example.com", "widgets", &[("Name", "string")], |object| {
            vec![object["metadata"]["name"].clone()]
        });
        fake.add_to("example.com", "widgets", Some("a"), "w1");
        let (hub, clients) = fake.hub(Budgets::default());
        let resource = twigo_kinds::Resource {
            group: "example.com".to_owned(),
            version: "v1".to_owned(),
            resource: "widgets".to_owned(),
            namespaced: true,
        };
        let subscription = hub
            .rows(Query {
                context: "kind-test".to_owned(),
                resource,
                format: RowFormat::Table,
                namespaces: vec!["a".to_owned()],
                selectors: Selectors::default(),
            })
            .await
            .unwrap();
        let gvr = Gvr {
            group: "example.com".to_owned(),
            version: "v1".to_owned(),
            resource: "widgets".to_owned(),
        };
        let query = ListQuery {
            gvr: gvr.clone(),
            ..pods_query(vec!["a".to_owned()])
        };
        let spec = Spec::new("kind-test", &query, None).unwrap();
        let mut rig = unwindowed_over((fake, (hub, clients), subscription, spec));
        let widgets = extension("widgets", "widgets", "failing");
        let (set, followed) = watch::channel(Arc::new(Extensions::new([Arc::clone(&widgets)])));
        rig.batcher.follow(Extended { set: followed, gvr });
        rig.batcher.set_window(0, 10, false);
        let health = |batch: &ListBatch| {
            let columns = batch.columns.as_ref().expect("the columns");
            let at = columns.iter().position(|column| column.name == "Health")?;
            Some(batch.upserts[0].cells[at].clone())
        };
        let said = |word: &str| twigo_ipc::Cell::Text(word.to_owned());
        let (_, first) = rig.until_total(1).await;
        assert_eq!(
            health(&first),
            Some(said("failing")),
            "read as it starts to follow"
        );

        set.send_replace(Arc::new(Extensions::new([
            widgets,
            extension("gadgets", "gadgets", "healthy"),
        ])));
        sleep(FLUSH * 10).await;
        assert!(
            rig.batches.try_recv().is_err(),
            "another extension's change sends nothing"
        );

        set.send_replace(Arc::new(Extensions::new([extension(
            "widgets", "widgets", "finished",
        )])));
        let (_, changed) = rig.next().await;
        rig.batcher.ack(changed.seq);
        let cells = &changed.upserts[0].cells;
        assert!(cells.contains(&said("finished")), "{cells:?}");

        set.send_replace(Arc::new(Extensions::default()));
        let (_, gone) = rig.next().await;
        assert_eq!(health(&gone), None);
    }

    async fn unwindowed() -> Rig {
        unwindowed_over(subscribed().await)
    }

    fn unwindowed_over(
        (fake, hub, subscription, spec): (Fake, (Hub, Arc<Clients>), Subscription<Row>, Spec),
    ) -> Rig {
        let (sender, batches) = mpsc::unbounded_channel();
        let batcher = Batcher::spawn("list", subscription, spec, None, None, None, move |batch| {
            sender.send((Instant::now(), batch)).is_ok()
        });
        Rig {
            fake,
            _hub: hub,
            batcher,
            batches,
        }
    }

    impl Rig {
        async fn next(&mut self) -> (Instant, ListBatch) {
            tokio::time::timeout(Duration::from_secs(600), self.batches.recv())
                .await
                .expect("a batch within ten minutes")
                .expect("the batcher runs")
        }

        /// Acks every batch until one is ready with `total` rows.
        async fn until_total(&mut self, total: u32) -> (Instant, ListBatch) {
            loop {
                let (at, batch) = self.next().await;
                self.batcher.ack(batch.seq);
                if batch.status == ViewState::Ready && batch.total == total {
                    return (at, batch);
                }
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_list_that_panics_ends_with_a_batch_that_says_so() {
        twigo_panic::inject::arm("list", 1);
        let mut rig = rig().await;
        let (_, last) = rig.next().await;
        assert_eq!(last.seq, 1);
        let ViewState::Error { error } = &last.status else {
            panic!("the list failed: {:?}", last.status);
        };
        assert_eq!(error.code, ErrorCode::InternalPanic);
        assert!(last.window.is_none() && last.upserts.is_empty());
        rig.fake.add("pods", Some("a"), "p2");
        sleep(FLUSH * 10).await;
        assert!(rig.batches.try_recv().is_err(), "it is not started again");
    }

    #[tokio::test(start_paused = true)]
    async fn the_last_batch_of_a_list_that_panics_later_follows_those_it_sent() {
        let (fake, hub, subscription, spec) = subscribed().await;
        let (sender, mut batches) = mpsc::unbounded_channel();
        let opening: Opening = Box::pin(async {
            sleep(Duration::from_secs(5)).await;
            panic!("a metrics bug")
        });
        let batcher = Batcher::spawn(
            "list",
            subscription,
            spec,
            Some(opening),
            None,
            None,
            move |batch| sender.send(batch).is_ok(),
        );
        batcher.set_window(0, 100, false);
        let mut sent = Vec::new();
        let last = loop {
            let batch = batches.recv().await.unwrap();
            if matches!(batch.status, ViewState::Error { .. }) {
                break batch;
            }
            batcher.ack(batch.seq);
            sent.push((batch.seq, batch.total));
        };
        let &(seq, total) = sent.last().expect("it sent batches before it panicked");
        assert_eq!(total, 1, "listed");
        assert_eq!((last.seq, last.total), (seq + 1, total));
        drop((fake, hub));
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_goes_before_the_first_window() {
        let mut rig = unwindowed().await;
        sleep(FLUSH * 10).await;
        assert!(rig.batches.try_recv().is_err());
        rig.batcher.set_window(0, 100, false);
        let (_, first) = rig.next().await;
        assert_eq!(first.seq, 1);
        assert_eq!(first.status, ViewState::Ready, "listed while it waited");
        assert_eq!(first.joined, None, "a list of pods joins none");
        assert_eq!(first.total, 1);
        assert_eq!(first.window.unwrap().items.len(), 1, "with its rows");
    }

    #[tokio::test(start_paused = true)]
    async fn a_list_the_cluster_rejects_the_credentials_of_goes_on_in_one_batch_once_it_takes_them()
    {
        for relists in [false, true] {
            let mut rig = rig().await;
            rig.until_total(1).await;
            rig.fake.state().unauthorized_watches = true;
            rig.fake.end_watches();
            loop {
                let (_, batch) = rig.next().await;
                rig.batcher.ack(batch.seq);
                assert_eq!((batch.total, &batch.window), (1, &None), "{batch:?}");
                if batch.status != (ViewState::Stale { cause: None }) {
                    assert_eq!(
                        batch.status,
                        ViewState::Stale {
                            cause: ViewState::Unauthorized.refusal()
                        }
                    );
                    break;
                }
            }
            sleep(Duration::from_secs(300)).await;
            let more = rig.batches.try_recv();
            assert!(more.is_err(), "its tries say nothing else: {more:?}");

            rig.fake.add("pods", Some("a"), "p2");
            if relists {
                rig.fake.compact();
            }
            rig.fake.state().unauthorized_watches = false;
            let (_, batch) = rig.next().await;
            assert_eq!((&batch.status, batch.total), (&ViewState::Ready, 2));
            assert_eq!(batch.upserts.len(), 1, "only the row that came: {batch:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn sends_nothing_more_until_the_batch_is_acknowledged() {
        let mut rig = rig().await;
        let (_, ready) = rig.until_total(1).await;
        rig.fake.add("pods", Some("a"), "p2");
        let (_, unacked) = rig.next().await;
        assert_eq!(unacked.seq, ready.seq + 1);
        for n in 3..=10 {
            rig.fake.add("pods", Some("a"), &format!("p{n}"));
            sleep(FLUSH).await;
        }
        assert!(rig.batches.try_recv().is_err(), "it waits for the ack");
        rig.batcher.ack(unacked.seq);
        let (_, coalesced) = rig.next().await;
        assert_eq!(coalesced.seq, unacked.seq + 1);
        assert_eq!(coalesced.total, 10, "every change since, in one batch");
        assert_eq!(coalesced.upserts.len(), 8);
    }

    #[tokio::test(start_paused = true)]
    async fn a_window_change_flushes_without_waiting_for_the_interval() {
        let mut rig = rig().await;
        for n in 2..=5 {
            rig.fake.add("pods", Some("a"), &format!("p{n}"));
        }
        let (ticked, _) = rig.until_total(5).await;
        sleep(Duration::from_millis(10)).await;
        rig.batcher.set_window(2, 4, false);
        let (at, batch) = rig.next().await;
        assert!(at - ticked < FLUSH, "{:?}", at - ticked);
        assert_eq!(batch.window.unwrap().start, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_of_the_metrics_alone_waits_for_the_interval() {
        let mut rig = rig().await;
        let (ticked, _) = rig.until_total(1).await;
        rig.fake.add("pods", Some("a"), "p2");
        sleep(Duration::from_millis(10)).await;
        rig.batcher.set_window(0, 100, true);
        let (at, batch) = rig.next().await;
        assert!(at - ticked >= FLUSH, "{:?}", at - ticked);
        assert_eq!(batch.total, 2);
    }

    fn names(batch: &ListBatch) -> Vec<&str> {
        window_rows(batch.window.as_ref().expect("a window"))
            .into_iter()
            .map(|id| id.rsplit('/').next().unwrap())
            .collect()
    }

    fn by_name(descending: bool) -> Shape {
        Shape::of(|view| {
            view.sort = Some(Sort {
                column: "Name".to_owned(),
                descending,
            });
        })
    }

    async fn tabled(pods: &[(&str, &str)]) -> Rig {
        let fake = Fake::default();
        let mut namespaces: Vec<&str> = Vec::new();
        for &(namespace, pod) in pods {
            fake.add("pods", Some(namespace), pod);
            if !namespaces.contains(&namespace) {
                namespaces.push(namespace);
            }
        }
        unwindowed_over(subscribed_as(fake, &namespaces, RowFormat::Table).await)
    }

    async fn of_four() -> (Rig, ListBatch) {
        let mut rig = tabled(&[("a", "p1"), ("a", "p2"), ("a", "p3"), ("a", "p4")]).await;
        rig.batcher.set_window(0, 100, false);
        let (_, mut last) = rig.until_total(4).await;
        loop {
            sleep(FLUSH * 4).await;
            let Ok((_, batch)) = rig.batches.try_recv() else {
                return (rig, last);
            };
            rig.batcher.ack(batch.seq);
            last = batch;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_sort_in_place_reorders_the_window_and_sends_one_batch_naming_its_view() {
        let (mut rig, first) = of_four().await;
        assert_eq!(first.view, 0);

        sleep(Duration::from_millis(10)).await;
        let asked = Instant::now();
        rig.batcher.set_view(1, by_name(true));
        let (at, sorted) = rig.next().await;
        assert_eq!(at, asked, "at once, not on the next tick");
        assert_eq!(sorted.seq, first.seq + 1);
        assert_eq!(sorted.view, 1);
        assert_eq!(names(&sorted), ["p4", "p3", "p2", "p1"]);
        assert!(sorted.upserts.is_empty(), "the webview holds these rows");
        assert!(sorted.columns.is_none());
        rig.batcher.ack(sorted.seq);
        sleep(FLUSH * 5).await;
        assert!(rig.batches.try_recv().is_err(), "one batch answers it");
    }

    #[tokio::test(start_paused = true)]
    async fn a_view_that_changes_nothing_still_answers_with_its_number() {
        let (mut rig, first) = of_four().await;
        sleep(Duration::from_millis(10)).await;
        let asked = Instant::now();
        rig.batcher.set_view(1, by_name(false));
        let (at, same) = rig.next().await;
        assert_eq!(at, asked, "at once, though nothing it holds changed");
        assert_eq!((same.view, same.seq), (1, first.seq + 1));
        assert!(same.window.is_none() && same.upserts.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_text_that_changes_in_place_finds_the_rows_the_old_one_dropped() {
        let (mut rig, _) = of_four().await;
        rig.batcher
            .set_view(1, Shape::of(|view| view.text = Some("p1".to_owned())));
        let (_, filtered) = rig.next().await;
        assert_eq!((filtered.view, filtered.total), (1, 1));
        assert_eq!(names(&filtered), ["p1"]);
        rig.batcher.ack(filtered.seq);

        rig.fake.add("pods", Some("a"), "p5");
        rig.fake.delete("pods", Some("a"), "p3");
        rig.until_total(1).await;
        rig.batcher
            .set_view(2, Shape::of(|view| view.text = Some("p".to_owned())));
        let (_, widened) = rig.next().await;
        assert_eq!((widened.view, widened.total), (2, 4));
        assert_eq!(names(&widened), ["p1", "p2", "p4", "p5"]);
        assert_eq!(
            widened.upserts.len(),
            3,
            "the rows the webview lacks, not p1 again"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_column_choice_in_place_changes_what_the_text_reads() {
        let fake = Fake::default();
        fake.add("pods", Some("a"), "p1");
        fake.add("pods", Some("b"), "p2");
        let mut rig = unwindowed_over(subscribed_as(fake, &["a", "b"], RowFormat::Table).await);
        rig.batcher.set_window(0, 100, false);
        rig.until_total(2).await;
        let text = Some("b".to_owned());
        rig.batcher
            .set_view(1, Shape::of(|view| view.text.clone_from(&text)));
        let (_, read) = rig.next().await;
        rig.batcher.ack(read.seq);
        assert_eq!(
            names(&read),
            ["p2"],
            "Namespace is shown, so the filter reads it"
        );

        rig.batcher.set_view(
            2,
            Shape::of(|view| {
                view.text.clone_from(&text);
                view.columns = Some([("Namespace".to_owned(), false)].into());
            }),
        );
        let (_, hidden) = rig.next().await;
        assert_eq!((hidden.view, hidden.total), (2, 0), "Namespace is hidden");
    }

    #[tokio::test(start_paused = true)]
    async fn view_changes_while_a_batch_is_unacknowledged_go_out_together_with_the_ack() {
        let (mut rig, _) = of_four().await;
        rig.fake.add("pods", Some("a"), "p5");
        let (_, unacked) = rig.next().await;
        rig.batcher
            .set_view(1, Shape::of(|view| view.text = Some("p5".to_owned())));
        rig.batcher.set_view(2, by_name(true));
        sleep(FLUSH * 3).await;
        assert!(rig.batches.try_recv().is_err(), "it waits for the ack");
        let acked = Instant::now();
        rig.batcher.ack(unacked.seq);
        let (at, answer) = rig.next().await;
        assert_eq!(at, acked, "at once, not on the next tick");
        assert_eq!((answer.seq, answer.view), (unacked.seq + 1, 2));
        assert_eq!(names(&answer), ["p5", "p4", "p3", "p2", "p1"]);
        rig.batcher.ack(answer.seq);
        sleep(FLUSH * 5).await;
        assert!(
            rig.batches.try_recv().is_err(),
            "the first change never went out"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_view_change_older_than_the_pending_one_is_dropped() {
        let (mut rig, first) = of_four().await;
        rig.batcher.set_view(2, by_name(true));
        rig.batcher
            .set_view(1, Shape::of(|view| view.text = Some("p1".to_owned())));
        let (_, answer) = rig.next().await;
        assert_eq!((answer.seq, answer.view), (first.seq + 1, 2));
        assert_eq!(names(&answer), ["p4", "p3", "p2", "p1"]);
        rig.batcher.ack(answer.seq);

        rig.fake.add("pods", Some("a"), "p5");
        let (_, later) = rig.next().await;
        assert_eq!(later.view, 2);
        assert_eq!(later.total, 5);
    }

    #[tokio::test(start_paused = true)]
    async fn a_view_change_older_than_the_one_taken_is_dropped() {
        let (mut rig, _) = of_four().await;
        for (view, shape) in [
            (1, Shape::of(|view| view.text = Some("p1".to_owned()))),
            (2, by_name(true)),
        ] {
            rig.batcher.set_view(view, shape);
            let (_, answer) = rig.next().await;
            assert_eq!(answer.view, view);
            rig.batcher.ack(answer.seq);
        }

        rig.batcher
            .set_view(1, Shape::of(|view| view.text = Some("p1".to_owned())));
        sleep(FLUSH * 5).await;
        assert!(rig.batches.try_recv().is_err(), "it answers nothing");

        rig.fake.add("pods", Some("a"), "p5");
        let (_, later) = rig.next().await;
        assert_eq!((later.view, later.total), (2, 5));
        assert_eq!(names(&later), ["p5", "p4", "p3", "p2", "p1"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_view_change_and_a_window_change_in_one_round_are_one_batch() {
        let (mut rig, first) = of_four().await;
        rig.batcher.set_window(1, 3, false);
        rig.batcher.set_view(1, by_name(true));
        let (_, answer) = rig.next().await;
        assert_eq!((answer.seq, answer.view), (first.seq + 1, 1));
        let window = answer.window.as_ref().expect("a window");
        assert_eq!(window.start, 1);
        assert_eq!(names(&answer), ["p3", "p2"], "the middle of the new order");
        rig.batcher.ack(answer.seq);
        sleep(FLUSH * 5).await;
        assert!(rig.batches.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_view_change_before_the_first_window_answers_the_first_batch() {
        let mut rig = tabled(&[("a", "p1")]).await;
        rig.fake.add("pods", Some("a"), "p2");
        rig.batcher.set_view(1, by_name(true));
        sleep(FLUSH * 3).await;
        assert!(rig.batches.try_recv().is_err(), "nothing before a window");
        rig.batcher.set_window(0, 100, false);
        let (_, first) = rig.next().await;
        assert_eq!((first.seq, first.view), (1, 1));
        assert_eq!(names(&first), ["p2", "p1"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_list_over_a_forbidden_namespace_shows_the_others_and_says_which_it_lacks() {
        let fake = Fake::default();
        for namespace in ["a", "b", "c"] {
            fake.add("pods", Some(namespace), &format!("p-{namespace}"));
        }
        fake.state()
            .forbidden
            .insert("/api/v1/namespaces/c/pods".to_owned());
        let mut rig = unwindowed_over(subscribed_to(fake, &["a", "b", "c"]).await);
        rig.batcher.set_window(0, 100, false);

        let (_, first) = rig.until_total(2).await;
        assert_eq!(first.status, ViewState::Ready, "the rows shown are ready");
        assert_eq!(
            first.parts,
            Some(Parts {
                count: 3,
                omitted: 0,
                unready: vec![PartState {
                    part: Part::Namespace { name: "c".into() },
                    state: ViewState::Forbidden {
                        verb: "watch".into(),
                        resource: "pods".into(),
                    },
                    shown: false,
                }],
            })
        );

        rig.fake.add("pods", Some("a"), "p-a2");
        let (_, next) = rig.next().await;
        assert_eq!(next.total, 3);
        assert_eq!(next.parts, None, "the parts are sent when they change");
    }
}
