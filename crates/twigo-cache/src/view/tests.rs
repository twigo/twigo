use std::collections::{BTreeMap, HashMap, HashSet};

use twigo_ipc::{
    self as ipc, ColumnValues, Grouping, Gvr, Item, ItemKind, ListBatch, ListQuery, MetricsState,
    Part, PartState, Parts, RowGroup, RowHealth, RowId, Run, SetView, Sort, ValueCount, ViewState,
};
use twigo_kinds::REVISION;

use super::layout::Joins;
use super::sort::natural;
use super::*;
use crate::meta::Meta;
use crate::metrics::{self, Api, Scope};
use crate::store::{Drained, Feed, Store};
use crate::table::{Cell, Column, ColumnKind};

fn column(name: &str, kind: ColumnKind, priority: i32) -> Column {
    Column {
        name: name.into(),
        kind,
        format: "".into(),
        priority,
        prints_duration: false,
    }
}

fn printing(name: &str) -> Column {
    Column {
        prints_duration: true,
        ..column(name, ColumnKind::String, 0)
    }
}

fn pod_columns() -> Arc<[Column]> {
    Arc::new([
        column("Name", ColumnKind::String, 0),
        column("Ready", ColumnKind::String, 0),
        column("Status", ColumnKind::String, 0),
        printing("Restarts"),
        column("Age", ColumnKind::Age, 0),
        column("IP", ColumnKind::String, 1),
    ])
}

fn pod(namespace: &str, name: &str, status: &str, restarts: &str) -> Row {
    Row {
        meta: Meta {
            name: name.into(),
            namespace: Some(namespace.into()),
            uid: Some(format!("{namespace}/{name}").into()),
            resource_version: "1".into(),
            labels: Box::new([("app".into(), name.split('-').next().unwrap_or(name).into())]),
            owners: Box::default(),
            created: Some(0),
            received: 0,
            generated: None,
        },
        cells: Box::new([
            Cell::Text(name.into()),
            Cell::Text("1/1".into()),
            Cell::Text(status.into()),
            Cell::Text(restarts.into()),
            Cell::Age,
            Cell::Text("10.0.0.1".into()),
        ]),
    }
}

fn query() -> ListQuery {
    ListQuery {
        space: "kind-test".to_owned(),
        gvr: Gvr {
            group: String::new(),
            version: "v1".to_owned(),
            resource: "pods".to_owned(),
        },
        namespaced: true,
        namespaces: Vec::new(),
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

/// A store, its feed, and a view of it, as a one-part subscription reads
/// them.
struct Rig {
    store: Store<Row>,
    feed: Feed,
    view: QueryView,
}

impl Rig {
    fn new(query: &ListQuery) -> Self {
        let mut rig = Self::unread(query);
        rig.view.set_window(0, 100);
        rig
    }

    /// Of a view that no window reads yet.
    fn unread(query: &ListQuery) -> Self {
        let store = Store::default();
        store.set_columns(Some(&pod_columns()));
        let feed = store.feed();
        let view = QueryView::new(Spec::new("kind-test", query, None).unwrap());
        Self { store, feed, view }
    }

    fn flush(&mut self) -> Option<ListBatch> {
        self.flush_with(|_, _| None)
    }

    fn flush_with(
        &mut self,
        held: impl Fn(&str, &str) -> Option<Arc<Sample>>,
    ) -> Option<ListBatch> {
        self.flush_from(false, held)
    }

    fn reshape(&mut self, view: u32, query: &ListQuery) -> Option<ListBatch> {
        self.reshape_with(view, query, |_, _| None)
    }

    fn reshape_with(
        &mut self,
        view: u32,
        query: &ListQuery,
        held: impl Fn(&str, &str) -> Option<Arc<Sample>>,
    ) -> Option<ListBatch> {
        let all = self.view.reshape(view, shape_of(view, query));
        self.flush_from(all, held)
    }

    fn flush_from(
        &mut self,
        all: bool,
        held: impl Fn(&str, &str) -> Option<Arc<Sample>>,
    ) -> Option<ListBatch> {
        let drained = self.store.drain(&self.feed);
        let drained = if all {
            self.store.reread(&self.feed)
        } else {
            drained
        };
        let delta = match drained {
            Drained::Reset { items, columns } => Delta::Reset {
                rows: items,
                columns,
            },
            Drained::Changed(changes) => {
                let (mut upserted, mut removed) = (Vec::new(), Vec::new());
                for (key, item) in changes {
                    match item {
                        Some(item) => upserted.push(item),
                        None => removed.push(key),
                    }
                }
                Delta::Changed { upserted, removed }
            }
        };
        self.view.apply(delta);
        self.view.sample_entered(held);
        self.view.batch(1, ViewState::Ready, ready())
    }
}

fn shape_of(view: u32, query: &ListQuery) -> Shape {
    Shape::new(&SetView {
        id: ipc::SubscriptionId(0),
        view,
        text: query.text.clone(),
        columns: query.columns.clone(),
        sort: query.sort.clone(),
        count_by: query.count_by.clone(),
        group_by: query.group_by.clone(),
        values: query.values.clone(),
    })
    .unwrap()
}

fn ready() -> Parts {
    Parts {
        count: 1,
        omitted: 0,
        unready: Vec::new(),
    }
}

fn ids(batch: &ListBatch) -> Vec<&str> {
    window_rows(batch.window.as_ref().expect("a window"))
}

fn upserts(batch: &ListBatch) -> Vec<(&str, &ipc::Cell)> {
    batch
        .upserts
        .iter()
        .map(|row| (row.id.0.as_str(), &row.cells[4]))
        .collect()
}

#[test]
fn the_latest_version_wins() {
    let mut rig = Rig::new(&query());
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    rig.flush().unwrap();
    rig.store.upsert(pod("a", "web-1", "Running", "1"));
    rig.store.upsert(pod("a", "web-1", "Running", "2"));
    let batch = rig.flush().unwrap();
    assert!(batch.window.is_none(), "the window kept its rows");
    assert_eq!(
        upserts(&batch),
        [("kind-test/a/web-1", &ipc::Cell::Text("2".to_owned()))]
    );
}

#[test]
fn a_delete_wins() {
    let mut rig = Rig::new(&query());
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    rig.flush().unwrap();
    rig.store.upsert(pod("a", "web-1", "Running", "1"));
    rig.store.delete(&pod("a", "web-1", "Running", "1"));
    let batch = rig.flush().unwrap();
    assert_eq!(ids(&batch), Vec::<&str>::new());
    assert!(batch.upserts.is_empty());
    assert_eq!(batch.total, 0);
}

#[test]
fn an_add_followed_by_a_delete_sends_nothing() {
    let mut rig = Rig::new(&query());
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    rig.flush().unwrap();
    rig.store.upsert(pod("a", "web-2", "Running", "0"));
    rig.store.delete(&pod("a", "web-2", "Running", "0"));
    assert_eq!(rig.flush(), None);
}

#[test]
fn an_add_followed_by_a_modify_is_sent_as_an_add() {
    let mut rig = Rig::new(&query());
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    rig.flush().unwrap();
    rig.store.upsert(pod("a", "web-2", "Pending", "0"));
    rig.store.upsert(pod("a", "web-2", "Running", "1"));
    let batch = rig.flush().unwrap();
    assert_eq!(ids(&batch), ["kind-test/a/web-1", "kind-test/a/web-2"]);
    assert_eq!(
        upserts(&batch),
        [("kind-test/a/web-2", &ipc::Cell::Text("1".to_owned()))],
        "once, as it is now"
    );
}

#[test]
fn a_change_that_shows_nothing_new_sends_nothing() {
    let mut rig = Rig::new(&query());
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    rig.flush().unwrap();
    let mut same = pod("a", "web-1", "Running", "0");
    same.meta.resource_version = "2".into();
    rig.store.upsert(same);
    assert_eq!(rig.flush(), None);
}

fn received(mut row: Row, seconds: i64) -> Row {
    row.meta.received = seconds * 1000;
    row
}

#[test]
fn the_same_moment_printed_again_sends_nothing() {
    let mut rig = Rig::new(&query());
    rig.store
        .upsert(received(pod("a", "web-1", "Running", "3 (11d ago)"), 100));
    rig.store
        .upsert(received(pod("a", "web-2", "Running", "1 (5m ago)"), 100));
    let first = rig.flush().unwrap();
    assert_eq!(first.upserts[0].received, "1970-01-01T00:01:40.000Z");

    rig.store
        .upsert(received(pod("a", "web-1", "Running", "3 (11d ago)"), 400));
    rig.store
        .upsert(received(pod("a", "web-2", "Running", "1 (5m ago)"), 101));
    assert_eq!(rig.flush(), None);
}

fn cronjob(name: &str, last_schedule: &str, seconds: i64) -> Row {
    let mut row = received(pod("a", name, "", ""), seconds);
    row.cells = Box::new([
        Cell::Text(name.into()),
        Cell::Text("0 * * * *".into()),
        Cell::Text(last_schedule.into()),
        Cell::Age,
    ]);
    row
}

#[test]
fn a_moved_moment_under_the_same_text_sends_the_row() {
    let mut sorted = query();
    sorted.sort = Some(Sort {
        column: "Last Schedule".to_owned(),
        descending: false,
    });
    let mut rig = Rig::new(&sorted);
    rig.store.set_columns(Some(&Arc::from([
        column("Name", ColumnKind::String, 0),
        column("Schedule", ColumnKind::String, 0),
        printing("Last Schedule"),
        column("Age", ColumnKind::Age, 0),
    ])));
    rig.store.upsert(cronjob("hourly", "25m", 1500));
    rig.store.upsert(cronjob("other", "20m", 1500));
    let first = rig.flush().unwrap();
    assert_eq!(ids(&first), ["kind-test/a/other", "kind-test/a/hourly"]);

    rig.store.upsert(cronjob("hourly", "0s", 3600));
    rig.store.upsert(cronjob("hourly", "25m", 5100));
    let batch = rig.flush().expect("the row, whose moment moved");
    assert_eq!(ids(&batch), ["kind-test/a/hourly", "kind-test/a/other"]);
    assert_eq!(batch.upserts.len(), 1);
    assert_eq!(batch.upserts[0].id.0, "kind-test/a/hourly");
    assert_eq!(batch.upserts[0].received, "1970-01-01T01:25:00.000Z");
}

#[test]
fn a_row_that_changes_and_changes_back_between_flushes_returns_with_the_stamp_it_was_sent_with() {
    let mut rig = Rig::new(&query());
    rig.view.set_window(0, 1);
    rig.store
        .upsert(received(pod("a", "web-1", "Running", "3 (11d ago)"), 100));
    rig.store
        .upsert(received(pod("a", "web-2", "Running", "0"), 100));
    rig.flush().unwrap();

    rig.store
        .upsert(received(pod("a", "web-1", "NotReady", "3 (11d ago)"), 400));
    rig.store
        .upsert(received(pod("a", "web-1", "Running", "3 (11d ago)"), 700));
    assert_eq!(rig.flush(), None, "it reads as it did, so nothing is sent");

    rig.view.set_window(1, 2);
    rig.flush().unwrap();
    rig.view.set_window(0, 1);
    let batch = rig.flush().unwrap();
    assert_eq!(batch.upserts[0].received, "1970-01-01T00:01:40.000Z");

    rig.store
        .upsert(received(pod("a", "web-1", "Running", "4 (10s ago)"), 700));
    let batch = rig.flush().unwrap();
    assert_eq!(batch.upserts[0].received, "1970-01-01T00:11:40.000Z");
}

#[test]
fn the_columns_say_which_print_a_duration() {
    let mut rig = Rig::new(&query());
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    let columns = rig.flush().unwrap().columns.unwrap();
    let printing: Vec<&str> = columns
        .iter()
        .filter(|column| column.prints_duration)
        .map(|column| column.name.as_str())
        .collect();
    assert_eq!(printing, ["Restarts"]);
}

#[test]
fn the_first_batch_has_the_columns_and_namespace_comes_after_name() {
    let mut rig = Rig::new(&query());
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    let batch = rig.flush().unwrap();
    let names: Vec<_> = batch
        .columns
        .as_ref()
        .unwrap()
        .iter()
        .map(|column| column.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "Name",
            "Namespace",
            "Ready",
            "Status",
            "Restarts",
            "Age",
            "IP",
            "Workload",
            "Health"
        ]
    );
    let row = &batch.upserts[0];
    assert_eq!(row.cells[1], ipc::Cell::Text("a".to_owned()));
    assert_eq!(row.cells[5], ipc::Cell::Null, "Age is the webview's");
    assert_eq!(row.created.as_deref(), Some("1970-01-01T00:00:00Z"));
    assert_eq!(rig.flush(), None);

    let mut one = query();
    one.namespaces = vec!["a".to_owned()];
    let mut rig = Rig::new(&one);
    let batch = rig.flush().unwrap();
    assert_eq!(
        batch.columns.unwrap()[1].name,
        "Ready",
        "none under one namespace"
    );
}

#[test]
fn a_column_the_decoder_keeps_for_itself_is_no_column_of_the_list() {
    let mut rig = Rig::new(&query());
    let mut columns = pod_columns().to_vec();
    columns.push(column(REVISION, ColumnKind::Annotation, 0));
    rig.store.set_columns(Some(&columns.into()));
    let mut numbered = pod("a", "web-1", "Running", "0");
    numbered.cells = numbered
        .cells
        .iter()
        .cloned()
        .chain([Cell::Text("4".into())])
        .collect();
    rig.store.upsert(numbered);
    let batch = rig.flush().unwrap();
    let names: Vec<_> = batch
        .columns
        .as_ref()
        .unwrap()
        .iter()
        .map(|column| column.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "Name",
            "Namespace",
            "Ready",
            "Status",
            "Restarts",
            "Age",
            "IP",
            "Workload",
            "Health"
        ]
    );
    assert_eq!(batch.upserts[0].cells.len(), names.len());
}

#[test]
fn a_window_change_sends_the_rows_that_entered_it() {
    let mut rig = Rig::new(&query());
    for n in 1..=5 {
        rig.store
            .upsert(pod("a", &format!("web-{n}"), "Running", "0"));
    }
    rig.view.set_window(0, 2);
    let batch = rig.flush().unwrap();
    assert_eq!(ids(&batch), ["kind-test/a/web-1", "kind-test/a/web-2"]);
    rig.view.set_window(1, 3);
    let batch = rig.flush().unwrap();
    assert_eq!(ids(&batch), ["kind-test/a/web-2", "kind-test/a/web-3"]);
    assert_eq!(batch.window.as_ref().unwrap().start, 1);
    assert_eq!(upserts(&batch).len(), 1, "only web-3 is new to it");
    assert_eq!(batch.total, 5);
}

#[test]
fn a_window_that_moves_as_rows_enter_above_it_is_sent() {
    let mut rig = Rig::new(&query());
    for name in ["web-b", "web-c", "web-d"] {
        rig.store.upsert(pod("a", name, "Running", "0"));
    }
    rig.view.set_window(0, 2);
    rig.flush().unwrap();
    rig.store.upsert(pod("a", "web-a", "Running", "0"));
    rig.view.set_window(1, 3);
    let batch = rig.flush().unwrap();
    let window = batch.window.expect("the window's start moved");
    assert_eq!(window.start, 1);
    assert_eq!(
        window_rows(&window),
        ["kind-test/a/web-b", "kind-test/a/web-c"]
    );
}

#[test]
fn columns_the_list_lacks_do_nothing() {
    let mut odd = query();
    odd.sort = Some(Sort {
        column: "Nominated".to_owned(),
        descending: true,
    });
    odd.count_by = Some("Phase".to_owned());
    odd.group_by = grouping("Phase", &[""]);
    odd.values = Some(ColumnValues {
        column: "Phase".to_owned(),
        values: vec!["Failed".to_owned()],
    });
    let mut rig = Rig::new(&odd);
    rig.store.upsert(pod("a", "web-2", "Running", "0"));
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    let batch = rig.flush().unwrap();
    assert_eq!(
        ids(&batch),
        ["kind-test/a/web-1", "kind-test/a/web-2"],
        "by Name, and no empty group to close"
    );
    assert_eq!(batch.counts, Some(Vec::new()));
    assert!(batch.groups.is_empty());
}

#[test]
fn the_filter_reads_the_shown_columns_and_name() {
    let mut text = query();
    text.text = Some("10.0".to_owned());
    let mut rig = Rig::new(&text);
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    assert_eq!(rig.flush().unwrap().total, 0, "IP has priority 1");

    text.columns = Some(BTreeMap::from([
        ("IP".to_owned(), true),
        ("Name".to_owned(), false),
    ]));
    let mut rig = Rig::new(&text);
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    assert_eq!(rig.flush().unwrap().total, 1, "chosen");

    text.text = Some("WEB".to_owned());
    let mut rig = Rig::new(&text);
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    assert_eq!(rig.flush().unwrap().total, 1, "Name always counts");
}

#[test]
fn counts_come_before_values_drop_rows() {
    let mut health = query();
    health.count_by = Some("Status".to_owned());
    health.values = Some(ColumnValues {
        column: "Status".to_owned(),
        values: vec!["Error".to_owned()],
    });
    health.label_selector = Some("app=web".to_owned());
    let mut rig = Rig::new(&health);
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    rig.store.upsert(pod("a", "web-2", "Error", "0"));
    rig.store.upsert(pod("a", "web-3", "Running", "0"));
    rig.store.upsert(pod("a", "db-1", "Error", "0"));
    let batch = rig.flush().unwrap();
    assert_eq!(ids(&batch), ["kind-test/a/web-2"]);
    let counts = |batch: &ListBatch| {
        batch
            .counts
            .clone()
            .unwrap()
            .into_iter()
            .map(|count| (count.value, count.count))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        counts(&batch),
        [("Running".to_owned(), 2), ("Error".to_owned(), 1)]
    );

    rig.store.upsert(pod("a", "web-1", "Error", "1"));
    let batch = rig.flush().unwrap();
    assert_eq!(
        counts(&batch),
        [("Error".to_owned(), 2), ("Running".to_owned(), 1)]
    );
    rig.store.upsert(pod("a", "web-3", "Running", "1"));
    assert_eq!(
        rig.flush(),
        None,
        "web-3 is outside the values, its count stays"
    );
}

#[test]
fn a_row_says_where_its_name_was_generated() {
    let mut rig = Rig::new(&query());
    let mut row = pod("a", "web-1", "Running", "0");
    rig.store.upsert(row.clone());
    assert_eq!(rig.flush().unwrap().upserts[0].generated, None);
    row.meta.generated = Some(4);
    row.meta.resource_version = "2".into();
    rig.store.upsert(row);
    let batch = rig.flush().expect("the generated part changed");
    assert_eq!(batch.upserts[0].generated, Some(4));
}

#[test]
fn a_status_change_alone_is_a_batch() {
    let mut rig = Rig::new(&query());
    rig.flush().unwrap();
    assert_eq!(rig.view.batch(1, ViewState::Ready, ready()), None);
    let batch = rig
        .view
        .batch(1, ViewState::Stale { cause: None }, ready())
        .unwrap();
    assert_eq!(batch.status, ViewState::Stale { cause: None });
}

#[test]
fn a_view_nothing_changed_computes_no_batch_and_each_change_alone_computes_one() {
    let mut rig = Rig::new(&query());
    rig.view.set_api(served());
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    rig.store.upsert(pod("a", "web-2", "Running", "0"));
    rig.flush().unwrap();
    take_computes();

    assert!(rig.flush().is_none());
    rig.view.set_window(0, 100);
    rig.view.set_api(served());
    rig.view.samples(metrics::Update::default());
    assert!(rig.view.batch(1, ViewState::Ready, ready()).is_none());
    assert_eq!(take_computes(), 0);

    rig.view.set_window(0, 1);
    let moved = rig.view.batch(1, ViewState::Ready, ready()).unwrap();
    assert_eq!(ids(&moved), ["kind-test/a/web-1"]);

    let stale = ViewState::Stale { cause: None };
    let status = rig.view.batch(1, stale.clone(), ready()).unwrap();
    assert_eq!(status.status, stale);

    let waiting = Parts {
        count: 2,
        omitted: 0,
        unready: vec![unready("b", ViewState::Queued, true)],
    };
    let parts = rig
        .view
        .batch(1, stale.clone(), waiting.clone())
        .unwrap()
        .parts;
    assert!(parts.is_some_and(|parts| parts.count == 2));

    rig.view.samples(samples("a", "web-1", used(50, 7)));
    let sampled = rig.view.batch(1, stale.clone(), waiting.clone()).unwrap();
    assert_eq!(sampled.upserts[0].cells[5], ipc::Cell::Int(50));

    rig.view.set_api(Api::Stale { version: "v1beta1" });
    let unavailable = rig.view.batch(1, stale.clone(), waiting.clone()).unwrap();
    assert_eq!(unavailable.metrics, Some(MetricsState::Unavailable));

    rig.view.samples(metrics::Update {
        state: Some(MetricsState::Forbidden),
        ..metrics::Update::default()
    });
    let said = rig.view.batch(1, stale, waiting).unwrap();
    assert_eq!(said.metrics, Some(MetricsState::Forbidden));
    assert_eq!(take_computes(), 6);
}

fn unready(namespace: &str, state: ViewState, shown: bool) -> PartState {
    PartState {
        part: Part::Namespace {
            name: namespace.to_owned(),
        },
        state,
        shown,
    }
}

#[test]
fn the_parts_come_in_the_first_batch_and_when_they_change() {
    let mut rig = Rig::new(&query());
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    assert_eq!(rig.flush().unwrap().parts, Some(ready()));
    assert_eq!(rig.view.batch(1, ViewState::Ready, ready()), None);

    let waiting = Parts {
        count: 3,
        omitted: 0,
        unready: vec![unready("c", ViewState::Queued, true)],
    };
    let batch = rig
        .view
        .batch(1, ViewState::Stale { cause: None }, waiting.clone())
        .expect("a change of the parts alone is a batch");
    assert_eq!(batch.parts, Some(waiting.clone()));
    assert_eq!((batch.window, batch.upserts), (None, Vec::new()));
    assert_eq!(
        rig.view.batch(1, ViewState::Stale { cause: None }, waiting),
        None
    );

    let back = rig.view.batch(1, ViewState::Ready, ready()).unwrap();
    assert_eq!(back.parts, Some(ready()));
}

fn grouping(column: &str, toggled: &[&str]) -> Option<Grouping> {
    Some(Grouping {
        column: column.to_owned(),
        closed: false,
        toggled: toggled.iter().map(|value| (*value).to_owned()).collect(),
    })
}

fn groups(batch: &ListBatch) -> Vec<(&str, u32)> {
    batch
        .groups
        .iter()
        .map(|group| (group.id.as_str(), group.rows))
        .collect()
}

fn open(group: &str) -> Item {
    Item::Group {
        group: group.to_owned(),
        open: true,
    }
}

fn closed(group: &str) -> Item {
    Item::Group {
        group: group.to_owned(),
        open: false,
    }
}

fn row(key: &str) -> Item {
    Item::Row(RowId(format!("kind-test/{key}")))
}

fn caption(caption: RowHealth) -> Item {
    Item::Caption { caption }
}

fn run(of: ItemKind, lined: bool, count: u32) -> Run {
    Run { of, lined, count }
}

fn counts(counts: &[ValueCount]) -> Vec<(&str, u32)> {
    counts
        .iter()
        .map(|count| (count.value.as_str(), count.count))
        .collect()
}

#[test]
fn groups_follow_their_values_in_natural_order_with_the_empty_value_last() {
    let mut grouped = query();
    grouped.group_by = grouping("Status", &[]);
    grouped.sort = Some(Sort {
        column: "Restarts".to_owned(),
        descending: true,
    });
    let mut rig = Rig::new(&grouped);
    for (name, status, restarts) in [
        ("web-1", "node-10", "0"),
        ("web-2", "", "1"),
        ("web-3", "node-9", "2"),
        ("web-4", "Node-2", "3"),
        ("web-5", "node-10", "4"),
        ("web-6", "node-9", "5"),
    ] {
        rig.store.upsert(pod("a", name, status, restarts));
    }
    let batch = rig.flush().unwrap();
    assert_eq!(
        groups(&batch),
        [("Node-2", 1), ("node-9", 2), ("node-10", 2), ("", 1)]
    );
    assert_eq!(
        ids(&batch),
        [
            "kind-test/a/web-4",
            "kind-test/a/web-6",
            "kind-test/a/web-3",
            "kind-test/a/web-5",
            "kind-test/a/web-1",
            "kind-test/a/web-2",
        ],
        "the query's sort within each group"
    );
}

#[test]
fn a_closed_group_counts_everywhere_but_in_the_window() {
    let mut grouped = query();
    grouped.group_by = grouping("Namespace", &["b", "nowhere"]);
    grouped.count_by = Some("Status".to_owned());
    let mut rig = Rig::new(&grouped);
    for (namespace, name, status) in [
        ("a", "web-1", "Running"),
        ("a", "web-2", "Error"),
        ("b", "web-1", "Error"),
        ("b", "web-2", "Error"),
        ("c", "web-1", "Running"),
        ("c", "web-2", "Running"),
    ] {
        rig.store.upsert(pod(namespace, name, status, "0"));
    }
    let batch = rig.flush().unwrap();
    assert_eq!(batch.total, 6);
    assert_eq!(
        ids(&batch),
        [
            "kind-test/a/web-2",
            "kind-test/a/web-1",
            "kind-test/c/web-1",
            "kind-test/c/web-2",
        ]
    );
    assert_eq!(
        counts(batch.counts.as_deref().unwrap()),
        [("Error", 3), ("Running", 3)]
    );
    let shown: Vec<_> = batch
        .groups
        .iter()
        .map(|group| (group.id.as_str(), group.rows, counts(&group.counts)))
        .collect();
    assert_eq!(
        shown,
        [
            ("a", 2, vec![("Error", 1), ("Running", 1)]),
            ("b", 2, vec![("Error", 2)]),
            ("c", 2, vec![("Running", 2)]),
        ]
    );

    rig.view.set_window(2, 6);
    let batch = rig.flush().unwrap();
    let window = batch.window.as_ref().unwrap();
    assert_eq!(window.start, 2);
    assert_eq!(
        window.items,
        [row("a/web-1"), closed("b"), open("c"), row("c/web-1")],
        "across the closed group"
    );
    assert!(batch.groups.is_empty(), "the webview has them");
}

#[test]
fn a_toggled_value_no_group_has_does_nothing() {
    let mut grouped = query();
    grouped.group_by = grouping("Status", &["Error", ""]);
    let mut rig = Rig::new(&grouped);
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    rig.store.upsert(pod("a", "web-2", "Running", "0"));
    let batch = rig.flush().unwrap();
    assert_eq!(ids(&batch), ["kind-test/a/web-1", "kind-test/a/web-2"]);
    assert_eq!(groups(&batch), [("Running", 2)]);
}

#[test]
fn a_list_that_only_counted_orders_its_rows_and_takes_their_samples_once_a_window_reads_them() {
    let mut by_cpu = query();
    by_cpu.sort = Some(Sort {
        column: "CPU".to_owned(),
        descending: true,
    });
    by_cpu.count_by = Some("Status".to_owned());
    let mut rig = Rig::unread(&by_cpu);
    rig.view.set_api(served());
    rig.view.set_window(0, 0);
    let held = |_: &str, name: &str| used(if name == "web-2" { 90 } else { 10 }, 1);
    for (name, status) in [
        ("web-1", "Running"),
        ("web-2", "Error"),
        ("web-3", "Running"),
    ] {
        rig.store.upsert(pod("a", name, status, "0"));
    }
    let counted = rig.flush_with(held).unwrap();
    assert_eq!(counted.total, 3);
    assert_eq!(
        counts(counted.counts.as_ref().unwrap()),
        [("Running", 2), ("Error", 1)]
    );
    assert!(rig.view.index.is_none());

    rig.view.set_window(0, 2);
    let read = rig.flush_with(held).unwrap();
    assert_eq!(ids(&read), ["kind-test/a/web-2", "kind-test/a/web-1"]);
    assert_eq!(read.upserts[0].cells[5], ipc::Cell::Int(90));
    assert_eq!((read.total, read.counts), (3, None));
}

#[test]
fn a_change_to_the_groups_alone_is_a_batch() {
    let mut grouped = query();
    grouped.group_by = Some(Grouping {
        column: "Restarts".to_owned(),
        closed: true,
        toggled: Vec::new(),
    });
    grouped.count_by = Some("Status".to_owned());
    let mut rig = Rig::new(&grouped);
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    rig.store.upsert(pod("a", "web-2", "Error", "1"));
    rig.flush().unwrap();

    rig.store.upsert(pod("a", "web-1", "Running", "1"));
    rig.store.upsert(pod("a", "web-2", "Error", "0"));
    let batch = rig.flush().expect("the counts within the groups changed");
    assert_eq!(
        (
            &batch.window,
            &batch.counts,
            &batch.runs,
            batch.upserts.len()
        ),
        (&None, &None, &None, 0)
    );
    let shown: Vec<_> = batch
        .groups
        .iter()
        .map(|group| (group.id.as_str(), group.rows, counts(&group.counts)))
        .collect();
    assert_eq!(
        shown,
        [("0", 1, vec![("Error", 1)]), ("1", 1, vec![("Running", 1)])]
    );

    rig.store.upsert(pod("a", "web-1", "Running", "3"));
    let batch = rig.flush().expect("a group went, another came");
    assert_eq!(
        batch.window.as_ref().unwrap().items,
        [closed("0"), closed("3")]
    );
    assert_eq!(groups(&batch), [("3", 1)]);

    let mut same = pod("a", "web-2", "Error", "0");
    same.meta.resource_version = "2".into();
    rig.store.upsert(same);
    assert_eq!(rig.flush(), None, "the same groups");
}

#[test]
fn a_group_is_sent_as_the_window_comes_to_it_and_as_it_changes_there() {
    let mut grouped = query();
    grouped.group_by = grouping("Namespace", &[]);
    let mut rig = Rig::new(&grouped);
    rig.view.set_window(0, 3);
    for (namespace, name) in [("a", "web-1"), ("a", "web-2"), ("b", "web-1")] {
        rig.store.upsert(pod(namespace, name, "Running", "0"));
    }
    let batch = rig.flush().unwrap();
    assert_eq!(groups(&batch), [("a", 2)]);

    rig.store.upsert(pod("b", "web-2", "Running", "0"));
    let batch = rig.flush().expect("the sequence grew below the window");
    assert_eq!(batch.window, None);
    assert_eq!(groups(&batch), []);
    assert_eq!(
        batch.runs,
        Some(vec![
            run(ItemKind::Group, false, 1),
            run(ItemKind::Row, false, 2),
            run(ItemKind::Group, false, 1),
            run(ItemKind::Row, false, 2),
        ])
    );

    rig.view.set_window(3, 6);
    let batch = rig.flush().unwrap();
    assert_eq!(
        batch.window.as_ref().unwrap().items,
        [open("b"), row("b/web-1"), row("b/web-2")]
    );
    assert_eq!(groups(&batch), [("b", 2)]);
    assert_eq!(batch.runs, None);

    rig.view.set_window(0, 3);
    let batch = rig.flush().unwrap();
    assert_eq!(
        groups(&batch),
        [("a", 2)],
        "it left the window and came back"
    );
}

#[test]
fn captions_and_runs_follow_the_healths_as_rows_start_to_fail_and_stop() {
    let mut annotated = query();
    annotated.annotated = true;
    let mut rig = Rig::new(&annotated);
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    rig.store.upsert(pod("a", "web-2", "Running", "0"));
    let batch = rig.flush().unwrap();
    assert_eq!(batch.runs, Some(vec![run(ItemKind::Row, false, 2)]));

    rig.store.upsert(pod("a", "web-2", "Error", "0"));
    let batch = rig.flush().unwrap();
    assert_eq!(
        batch.window.as_ref().unwrap().items,
        [
            caption(RowHealth::Failing),
            row("a/web-2"),
            caption(RowHealth::Healthy),
            row("a/web-1"),
        ]
    );
    assert_eq!(
        batch.runs,
        Some(vec![
            run(ItemKind::Caption, false, 1),
            run(ItemKind::Row, true, 1),
            run(ItemKind::Caption, false, 1),
            run(ItemKind::Row, false, 1),
        ])
    );

    rig.store.upsert(pod("a", "web-2", "Running", "0"));
    let batch = rig.flush().unwrap();
    assert_eq!(batch.runs, Some(vec![run(ItemKind::Row, false, 2)]));
}

#[test]
fn a_lined_row_is_said_where_a_new_sample_moves_it() {
    let mut by_cpu = sorted_by("CPU", true);
    by_cpu.annotated = true;
    let mut rig = Rig::new(&by_cpu);
    rig.view.set_api(served());
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    rig.store.upsert(pod("a", "web-2", "Error", "0"));
    rig.flush().unwrap();
    rig.view.samples(samples("a", "web-1", used(90, 1)));
    rig.view.samples(samples("a", "web-2", used(10, 1)));
    let batch = rig.view.batch(1, ViewState::Ready, ready()).unwrap();
    assert_eq!(
        batch.runs, None,
        "the lined row stays second, by name and then by CPU"
    );

    rig.view.samples(samples("a", "web-2", used(100, 1)));
    let batch = rig.view.batch(1, ViewState::Ready, ready()).unwrap();
    assert_eq!(
        batch.runs,
        Some(vec![
            run(ItemKind::Row, true, 1),
            run(ItemKind::Row, false, 1),
        ])
    );
}

#[test]
fn groups_end_empty_once_the_list_loses_their_column() {
    let mut grouped = query();
    grouped.group_by = grouping("Status", &["Running"]);
    let mut rig = Rig::new(&grouped);
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    let batch = rig.flush().unwrap();
    assert_eq!(groups(&batch), [("Running", 1)]);
    assert_eq!(ids(&batch), Vec::<&str>::new(), "closed");

    rig.store.set_columns(Some(&Arc::from([
        column("Name", ColumnKind::String, 0),
        column("Ready", ColumnKind::String, 0),
    ])));
    let batch = rig.flush().unwrap();
    assert!(batch.groups.is_empty());
    assert_eq!(ids(&batch), ["kind-test/a/web-1"], "nothing to close");
    assert_eq!(rig.flush(), None);
}

/// What the view must show, worked out from scratch: every row the query
/// keeps in the index's order, the sequence of items and its rows, its runs,
/// and the counts and the groups.
struct Expected {
    every: Vec<String>,
    items: Vec<Item>,
    rows: Vec<String>,
    runs: Vec<Run>,
    counts: Vec<ValueCount>,
    groups: HashMap<String, RowGroup>,
}

fn pods_rig(query: &ListQuery) -> Rig {
    let mut rig = Rig::new(query);
    for (namespace, name, status) in [
        ("a", "web-1", "Running"),
        ("a", "web-2", "Error"),
        ("b", "web-3", "Running"),
        ("b", "web-4", "Running"),
    ] {
        rig.store.upsert(pod(namespace, name, status, "0"));
    }
    rig.flush().unwrap();
    rig
}

#[test]
fn a_sort_or_a_closed_group_in_place_places_no_row_again() {
    let mut rig = pods_rig(&query());
    take_inserts();

    let mut sorted = query();
    sorted.sort = Some(Sort {
        column: "Name".to_owned(),
        descending: true,
    });
    let batch = rig.reshape(1, &sorted).unwrap();
    assert_eq!(
        ids(&batch),
        [
            "kind-test/b/web-4",
            "kind-test/b/web-3",
            "kind-test/a/web-2",
            "kind-test/a/web-1"
        ]
    );
    assert_eq!(batch.view, 1);
    assert!(batch.upserts.is_empty(), "the webview has these rows");
    assert_eq!(take_inserts(), 0, "the index is ordered anew");

    sorted.group_by = grouping("Status", &[]);
    rig.reshape(2, &sorted).unwrap();
    take_inserts();
    sorted.group_by = grouping("Status", &["Running"]);
    let batch = rig.reshape(3, &sorted).unwrap();
    assert_eq!(ids(&batch), ["kind-test/a/web-2"]);
    assert_eq!(batch.total, 4, "the closed group's rows still count");
    assert_eq!(take_inserts(), 0, "closing a group only changes the window");
}

#[test]
fn a_count_a_group_or_values_in_place_place_each_row_once() {
    let mut rig = pods_rig(&query());
    take_inserts();
    let mut counted = query();
    counted.count_by = Some("Status".to_owned());
    let batch = rig.reshape(1, &counted).unwrap();
    assert_eq!(
        counts(&batch.counts.unwrap()),
        [("Running", 3), ("Error", 1)]
    );
    assert_eq!(take_inserts(), 4);

    counted.values = Some(ColumnValues {
        column: "Status".to_owned(),
        values: vec!["Error".to_owned()],
    });
    let batch = rig.reshape(2, &counted).unwrap();
    assert_eq!(ids(&batch), ["kind-test/a/web-2"]);
    assert_eq!(batch.total, 1);
    assert_eq!(take_inserts(), 4);
}

#[test]
fn only_a_change_of_the_text_asks_for_the_rows_again() {
    let mut rig = pods_rig(&query());
    for (what, change, again) in [
        (
            "a sort",
            (|view| {
                view.sort = Some(ipc::Sort {
                    column: "Name".to_owned(),
                    descending: false,
                })
            }) as fn(&mut SetView),
            false,
        ),
        (
            "a count",
            |view| view.count_by = Some("Status".to_owned()),
            false,
        ),
        ("a text", |view| view.text = Some("web".to_owned()), true),
        ("no text", |_| (), true),
    ] {
        assert_eq!(rig.view.reshape(1, Shape::of(change)), again, "{what}");
    }
}

#[test]
fn a_change_that_comes_while_every_row_is_awaited_is_in_the_reset_that_follows() {
    let mut rig = pods_rig(&query());
    let asked = Shape::of(|view| {
        view.text = Some("web".to_owned());
        view.sort = Some(Sort {
            column: "Name".to_owned(),
            descending: true,
        });
    });
    assert!(rig.view.reshape(1, asked), "the text asks for every row");

    for (namespace, name) in [
        ("a", "web-1"),
        ("a", "web-2"),
        ("b", "web-3"),
        ("b", "web-4"),
    ] {
        rig.store.upsert(pod(namespace, name, "Running", "1"));
    }
    rig.flush_from(false, |_, _| None);
    rig.store.delete(&pod("a", "web-2", "Running", "1"));
    rig.store.delete(&pod("b", "web-3", "Running", "1"));
    rig.flush_from(false, |_, _| None);

    let batch = rig.flush_from(true, |_, _| None).unwrap();
    assert_eq!(ids(&batch), ["kind-test/b/web-4", "kind-test/a/web-1"]);
    assert_eq!(batch.total, 2);
    assert_eq!(
        upserts(&batch),
        [
            ("kind-test/b/web-4", &ipc::Cell::Text("1".to_owned())),
            ("kind-test/a/web-1", &ipc::Cell::Text("1".to_owned()))
        ]
    );
}

fn naive(rows: &HashMap<String, Row>, query: &ListQuery) -> Expected {
    fn sorted(counts: HashMap<String, u32>) -> Vec<ValueCount> {
        let mut counts: Vec<ValueCount> = counts
            .into_iter()
            .map(|(value, count)| ValueCount { value, count })
            .collect();
        counts.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
        counts
    }
    let spec = Spec::new("kind-test", query, None).unwrap();
    let layout = Layout::new(&spec, pod_columns(), false, None);
    let mut kept = Vec::new();
    let mut counts: HashMap<String, u32> = HashMap::new();
    let mut groups: HashMap<String, (u32, HashMap<String, u32>)> = HashMap::new();
    for row in rows.values() {
        if spec
            .labels
            .as_ref()
            .is_some_and(|l| !l.matches(&row.meta.labels))
        {
            continue;
        }
        let health = layout.health.as_ref().and_then(|from| from.own(row));
        let joins = Joins {
            health,
            ..Joins::default()
        };
        let texts = layout.text.iter().map(|&at| layout.text(row, joins, at));
        if spec.shape.text.as_ref().is_some_and(|t| !t.keeps(texts)) {
            continue;
        }
        let count = layout
            .count
            .map(|at| layout.text(row, joins, at).into_owned());
        let group = layout
            .group
            .as_ref()
            .map(|(at, ..)| layout.text(row, joins, *at).into_owned());
        if let Some(count) = &count {
            *counts.entry(count.clone()).or_default() += 1;
        }
        if let Some(group) = &group {
            let (_, within) = groups.entry(group.clone()).or_default();
            if let Some(count) = &count {
                *within.entry(count.clone()).or_default() += 1;
            }
        }
        if let Some((at, values)) = &layout.values
            && !values.contains(&*layout.text(row, joins, *at))
        {
            continue;
        }
        if let Some(group) = &group {
            groups.get_mut(group).unwrap().0 += 1;
        }
        let id = format!(
            "kind-test/{}/{}",
            row.meta.namespace.as_deref().unwrap(),
            row.meta.name
        );
        kept.push((group, layout.sort_key(row, joins), id, health));
    }
    kept.sort_by(|(g, a, x, _), (h, b, y, _)| {
        let order = a.cmp(b);
        let order = if layout.descending {
            order.reverse()
        } else {
            order
        };
        g.cmp(h).then(order).then_with(|| natural(x, y))
    });
    let lined = |health: Option<RowHealth>| {
        query.annotated && matches!(health, Some(RowHealth::Failing | RowHealth::Pending))
    };
    let mut sequence: Vec<(Item, ItemKind, bool)> = Vec::new();
    let row = |id: &String, health| (Item::Row(RowId(id.clone())), ItemKind::Row, lined(health));
    if let Some((_, closed, toggled)) = &layout.group {
        let mut shown: Vec<&String> = groups
            .iter()
            .filter(|(_, (rows, _))| *rows > 0)
            .map(|(id, _)| id)
            .collect();
        shown.sort_by(|a, b| a.is_empty().cmp(&b.is_empty()).then_with(|| natural(a, b)));
        for group in shown {
            let open = toggled.contains(group) == *closed;
            sequence.push((
                Item::Group {
                    group: group.clone(),
                    open,
                },
                ItemKind::Group,
                false,
            ));
            sequence.extend(
                kept.iter()
                    .filter(|(of, ..)| open && of.as_ref() == Some(group))
                    .map(|(.., id, health)| row(id, *health)),
            );
        }
    } else {
        let healths: HashSet<Option<RowHealth>> = kept.iter().map(|(.., health)| *health).collect();
        let captions = layout.captions && healths.len() > 1 && !healths.contains(&None);
        let mut last = None;
        for (.., id, health) in &kept {
            if captions && last != *health {
                last = *health;
                let caption = health.unwrap();
                sequence.push((Item::Caption { caption }, ItemKind::Caption, false));
            }
            sequence.push(row(id, *health));
        }
    }
    let mut runs: Vec<Run> = Vec::new();
    for (_, of, lined) in &sequence {
        match runs.last_mut() {
            Some(last) if last.of == *of && last.lined == *lined => last.count += 1,
            _ => runs.push(Run {
                of: *of,
                lined: *lined,
                count: 1,
            }),
        }
    }
    let items: Vec<Item> = sequence.into_iter().map(|(item, ..)| item).collect();
    let rows = items
        .iter()
        .filter_map(|item| match item {
            Item::Row(id) => Some(id.0.clone()),
            _ => None,
        })
        .collect();
    let groups = groups
        .into_iter()
        .filter(|(_, (rows, _))| *rows > 0)
        .map(|(id, (rows, within))| {
            let group = RowGroup {
                id: id.clone(),
                rows,
                counts: sorted(within),
                workload: None,
            };
            (id, group)
        })
        .collect();
    Expected {
        every: kept.into_iter().map(|(_, _, id, _)| id).collect(),
        items,
        rows,
        runs,
        counts: sorted(counts),
        groups,
    }
}

/// What the webview holds, applied as `ListView` applies batches.
#[derive(Default)]
struct Mirror {
    start: u32,
    items: Vec<Item>,
    rows: HashMap<String, Vec<ipc::Cell>>,
    groups: HashMap<String, RowGroup>,
    runs: Vec<Run>,
    largest: Option<ipc::Largest>,
}

impl Mirror {
    fn apply(&mut self, batch: ListBatch) {
        if let Some(window) = batch.window {
            self.start = window.start;
            self.items = window.items;
            let rows: HashSet<&str> = window_items(&self.items);
            self.rows.retain(|id, _| rows.contains(id.as_str()));
            let groups: HashSet<&str> = self
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Group { group, .. } => Some(group.as_str()),
                    _ => None,
                })
                .collect();
            self.groups.retain(|id, _| groups.contains(id.as_str()));
        }
        for row in batch.upserts {
            self.rows.insert(row.id.0, row.cells);
        }
        for group in batch.groups {
            self.groups.insert(group.id.clone(), group);
        }
        if let Some(runs) = batch.runs {
            self.runs = runs;
        }
        self.largest = batch.largest.or(self.largest);
    }
}

fn window_items(items: &[Item]) -> HashSet<&str> {
    items
        .iter()
        .filter_map(|item| match item {
            Item::Row(id) => Some(id.0.as_str()),
            _ => None,
        })
        .collect()
}

fn random_shape(random: &mut fastrand::Rng, query: &mut ListQuery) {
    const GROUPS_TOGGLED: [&str; 7] = ["Running", "Error", "", "a", "3", "1/1", "none"];
    const TEXTS: [&str; 5] = ["web", "!db", "/^api-\\d$/", "!/1$/", "RUN"];
    query.sort = random.bool().then(|| Sort {
        column: ["Name", "Namespace", "Status", "Restarts", "Age", "Ready"][random.usize(..6)]
            .to_owned(),
        descending: random.bool(),
    });
    query.text = random
        .bool()
        .then(|| TEXTS[random.usize(..TEXTS.len())].to_owned());
    query.count_by = random.bool().then(|| "Status".to_owned());
    query.group_by = random.bool().then(|| Grouping {
        column: [
            "Status",
            "Namespace",
            "Restarts",
            "Ready",
            "Health",
            "Phase",
        ][random.usize(..6)]
        .to_owned(),
        closed: random.bool(),
        toggled: GROUPS_TOGGLED
            .iter()
            .filter(|_| random.bool())
            .map(|value| (*value).to_owned())
            .collect(),
    });
    query.values = random.bool().then(|| ColumnValues {
        column: "Status".to_owned(),
        values: vec!["Running".to_owned(), "Error".to_owned()],
    });
}

/// Random changes to `names` pods in two namespaces, `rounds` flushes of
/// up to `burst` changes each, every flush checked against a full sort and
/// against what the webview holds.
fn random_change_sets(
    seeds: std::ops::Range<u64>,
    names: usize,
    rounds: usize,
    burst: usize,
    reshaping: bool,
) {
    const STATUSES: [&str; 5] = ["Running", "Pending", "Error", "CrashLoopBackOff", ""];
    const RESTARTS: [&str; 5] = ["0", "3", "3 (5m ago)", "12 (1h ago)", "1 (45s ago)"];
    for seed in seeds {
        let mut random = fastrand::Rng::with_seed(seed);
        let mut query = query();
        random_shape(&mut random, &mut query);
        query.label_selector = random.bool().then(|| "app notin (db)".to_owned());
        query.annotated = random.bool();
        let mut rig = Rig::unread(&query);
        let mut mirror = Mirror::default();
        let mut rows: HashMap<String, Row> = HashMap::new();
        let mut view = 0;
        let read_from = if random.bool() {
            random.usize(..rounds)
        } else {
            0
        };
        for round in 0..rounds {
            for _ in 0..random.usize(1..burst) {
                let name = format!(
                    "{}-{}",
                    ["web", "db", "api"][random.usize(..3)],
                    random.usize(..names)
                );
                let namespace = ["a", "b"][random.usize(..2)];
                let key = format!("{namespace}/{name}");
                if random.u8(..4) == 0 {
                    if let Some(gone) = rows.remove(&key) {
                        rig.store.delete(&gone);
                    }
                    continue;
                }
                let mut row = pod(
                    namespace,
                    &name,
                    STATUSES[random.usize(..STATUSES.len())],
                    RESTARTS[random.usize(..RESTARTS.len())],
                );
                row.meta.created = Some(random.i64(0..1_000) * 1000);
                rig.store.upsert(row.clone());
                rows.insert(key, row);
            }
            if reshaping && random.u8(..4) == 0 {
                random_shape(&mut random, &mut query);
                view += 1;
                if let Some(batch) = rig.reshape(view, &query) {
                    mirror.apply(batch);
                }
            }
            let start = random.u32(..30);
            let (start, end) = if round < read_from {
                (0, 0)
            } else {
                (start, start + random.u32(..40))
            };
            rig.view.set_window(start, end);
            if let Some(batch) = rig.flush() {
                mirror.apply(batch);
            }
            assert_eq!(rig.view.sent.view, view, "seed {seed}");
            let expected = naive(&rows, &query);
            let windowed =
                |start: u32, end: u32, of: usize| (start as usize).min(of)..(end as usize).min(of);
            let window = &expected.items[windowed(start, end, expected.items.len())];
            assert_eq!(rig.view.sent.items, window, "seed {seed}: {query:?}");
            let ordered = |view: &mut QueryView, from: u32, to: u32| -> Vec<String> {
                view.ordered(from..to)
                    .into_iter()
                    .map(|row| row.id.0)
                    .collect()
            };
            if rig.view.index.is_some() {
                let (from, to) = (start / 2, end / 2 + 1);
                assert_eq!(
                    ordered(&mut rig.view, from, to),
                    expected.rows[windowed(from, to, expected.rows.len())],
                    "seed {seed}: ordered"
                );
                let index = rig.view.index.as_ref().unwrap();
                let every: Vec<&str> = index.iter().map(|entry| &*entry.id).collect();
                assert_eq!(every, expected.every, "seed {seed}: the whole index");
                assert_eq!(mirror.runs, expected.runs, "seed {seed}: {query:?}");
            } else {
                assert_eq!(start, end, "seed {seed}: a window read rows in no order");
            }
            assert_eq!(
                rig.view.sent.total as usize,
                expected.every.len(),
                "seed {seed}"
            );
            if query.count_by.is_some() {
                assert_eq!(
                    rig.view.sent.counts.as_ref(),
                    Some(&expected.counts),
                    "seed {seed}"
                );
            }
            let groups: HashMap<String, RowGroup> = window
                .iter()
                .filter_map(|item| match item {
                    Item::Group { group, .. } => {
                        Some((group.clone(), expected.groups[group].clone()))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(mirror.start, start, "seed {seed}: the webview's start");
            assert_eq!(mirror.items, window, "seed {seed}: the webview's window");
            assert_eq!(mirror.groups, groups, "seed {seed}: the webview's groups");
            for id in window_items(&mirror.items) {
                let key = id.trim_start_matches("kind-test/");
                let row = &rows[key];
                let health = rig
                    .view
                    .layout
                    .health
                    .as_ref()
                    .and_then(|from| from.own(row));
                let workload = rig.view.workload_of(row);
                let joins = Joins {
                    health,
                    workload: workload.as_deref(),
                    ..Joins::default()
                };
                let wire = rig.view.layout.wire_row(row, joins, id);
                assert_eq!(mirror.rows.get(id), Some(&wire.cells), "seed {seed}: {id}");
            }
        }
    }
}

#[test]
fn the_index_matches_a_full_sort_over_random_change_sets() {
    random_change_sets(0..200, 40, 30, 40, false);
}

#[test]
fn a_view_changed_in_place_matches_a_full_sort_over_random_change_sets() {
    random_change_sets(0..300, 40, 30, 40, true);
}

#[test]
fn the_index_holds_across_nodes_of_a_thousand_rows() {
    random_change_sets(0..3, 2_000, 10, 2_500, false);
}

fn served() -> Api {
    Api::Served {
        version: "v1beta1",
        pods: true,
        nodes: true,
    }
}

fn used(cpu: i64, memory: i64) -> Option<Arc<Sample>> {
    Some(Arc::new(Sample {
        sampled: None,
        cpu,
        memory,
        containers: Box::default(),
    }))
}

fn samples(namespace: &str, name: &str, sample: Option<Arc<Sample>>) -> metrics::Update {
    metrics::Update {
        changes: vec![metrics::Change {
            namespace: namespace.into(),
            name: name.into(),
            sample,
        }],
        ..metrics::Update::default()
    }
}

fn sorted_by(column: &str, descending: bool) -> ListQuery {
    ListQuery {
        sort: Some(Sort {
            column: column.to_owned(),
            descending,
        }),
        ..query()
    }
}

fn cpu_of(batch: &ListBatch, id: &str) -> Option<ipc::Cell> {
    batch
        .upserts
        .iter()
        .find(|row| row.id.0 == id)
        .map(|row| row.cells[5].clone())
}

#[test]
fn a_sample_goes_with_its_row_and_a_new_uid_has_none() {
    let mut rig = Rig::new(&query());
    rig.view.set_api(served());
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    let first = rig.flush().unwrap();
    let names: Vec<&str> = first
        .columns
        .as_ref()
        .unwrap()
        .iter()
        .map(|column| column.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "Name",
            "Namespace",
            "Ready",
            "Status",
            "Restarts",
            "CPU",
            "Memory",
            "Age",
            "IP",
            "Workload",
            "Health"
        ],
        "just before Age"
    );
    rig.view.samples(samples("a", "web-1", used(50, 7)));
    let sampled = rig.view.batch(1, ViewState::Ready, ready()).unwrap();
    assert_eq!(sampled.upserts.len(), 1);
    assert_eq!(sampled.upserts[0].cells[5], ipc::Cell::Int(50));
    assert_eq!(sampled.upserts[0].cells[6], ipc::Cell::Int(7));

    rig.store.upsert(pod("a", "web-1", "Running", "1"));
    let changed = rig.flush().unwrap();
    assert_eq!(
        changed.upserts[0].cells[5],
        ipc::Cell::Int(50),
        "a new version of the row keeps its sample"
    );

    let mut recreated = pod("a", "web-1", "Running", "0");
    recreated.meta.uid = Some("new-uid".into());
    rig.store.delete(&pod("a", "web-1", "Running", "1"));
    rig.store.upsert(recreated);
    let again = rig.flush().unwrap();
    assert_eq!(
        again.upserts[0].cells[5],
        ipc::Cell::Null,
        "the pod's sample is not its successor's"
    );
    assert_eq!(
        cpu_of(&again, "kind-test/a/web-1"),
        Some(ipc::Cell::Null),
        "no data, no zero"
    );
}

#[test]
fn rejected_credentials_take_the_samples_along_whatever_comes_with_them() {
    let id = "kind-test/a/web-1";
    let mut asked = query();
    let mut rig = Rig::new(&asked);
    rig.view.set_api(served());
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    rig.flush();
    let sample = |cpu| samples("a", "web-1", used(cpu, 7));
    let read = |rig: &mut Rig| rig.view.batch(1, ViewState::Ready, ready());
    rig.view.samples(sample(50));
    read(&mut rig);
    rig.view.set_rejected(true);
    rig.view.samples(sample(60));
    let batch = read(&mut rig).unwrap();
    assert_eq!(cpu_of(&batch, id), Some(ipc::Cell::Null));

    rig.view.set_rejected(false);
    rig.view.samples(sample(70));
    read(&mut rig);
    asked.text = Some("web".to_owned());
    let all = rig.view.reshape(1, shape_of(1, &asked));
    rig.view.set_rejected(true);
    let batch = rig.flush_from(all, |_, _| None).unwrap();
    assert_eq!(cpu_of(&batch, id), Some(ipc::Cell::Null));
}

#[test]
fn a_row_that_enters_the_filters_takes_the_sample_the_poller_holds_at_once() {
    let mut asked = query();
    asked.text = Some("Crash".to_owned());
    let mut rig = Rig::new(&asked);
    rig.view.set_api(served());
    rig.store.upsert(pod("a", "web-1", "Running", "0"));
    rig.store.upsert(pod("a", "web-2", "Running", "0"));
    rig.flush();
    let held = |namespace: &str, name: &str| match (namespace, name) {
        ("a", "web-1") => used(50, 7),
        _ => None,
    };

    rig.store.upsert(pod("a", "web-1", "CrashLoopBackOff", "0"));
    rig.store.upsert(pod("a", "web-2", "CrashLoopBackOff", "0"));
    let entered = rig.flush_with(held).unwrap();
    assert_eq!(
        cpu_of(&entered, "kind-test/a/web-1"),
        Some(ipc::Cell::Int(50)),
        "the poller's sample, though it holds still and is told no more"
    );
    assert_eq!(
        cpu_of(&entered, "kind-test/a/web-2"),
        Some(ipc::Cell::Null),
        "no sample, no zero"
    );
}

#[test]
fn a_row_does_not_take_a_sample_that_was_taken_before_it_was_created() {
    let at = |text: &str| -> jiff::Timestamp { text.parse().unwrap() };
    let held = |namespace: &str, name: &str| {
        (namespace == "a" && name == "web-1").then(|| {
            Arc::new(Sample {
                sampled: Some(at("2026-11-13T16:00:10Z")),
                cpu: 50,
                memory: 7,
                containers: Box::default(),
            })
        })
    };
    let mut asked = query();
    asked.text = Some("Crash".to_owned());
    for (created, wanted) in [
        ("2026-11-13T16:00:00Z", ipc::Cell::Int(50)),
        ("2026-11-13T16:00:20Z", ipc::Cell::Null),
    ] {
        let mut rig = Rig::new(&asked);
        rig.view.set_api(served());
        let mut entered = pod("a", "web-1", "CrashLoopBackOff", "0");
        entered.meta.created = Some(at(created).as_millisecond());
        rig.store.upsert(entered);
        let batch = rig.flush_with(held).unwrap();
        assert_eq!(
            cpu_of(&batch, "kind-test/a/web-1"),
            Some(wanted),
            "created {created}: a pod made after the sample is another one by the name"
        );
    }
}

#[test]
fn sorted_by_a_metric_rows_without_a_sample_come_last_either_way_and_a_sample_moves_its_row() {
    for descending in [false, true] {
        let mut rig = Rig::new(&sorted_by("CPU", descending));
        rig.view.set_api(served());
        for name in ["a-1", "a-2", "a-3", "a-4"] {
            rig.store.upsert(pod("a", name, "Running", "0"));
        }
        rig.flush();
        for (name, cpu) in [("a-1", 30), ("a-2", 10), ("a-4", 0)] {
            rig.view.samples(samples("a", name, used(cpu, 1)));
        }
        let batch = rig.view.batch(1, ViewState::Ready, ready()).unwrap();
        let expected = if descending {
            ["a-1", "a-2", "a-4", "a-3"]
        } else {
            ["a-4", "a-2", "a-1", "a-3"]
        };
        assert_eq!(
            ids(&batch),
            expected.map(|name| format!("kind-test/a/{name}")),
            "descending: {descending}"
        );
        rig.view.samples(samples("a", "a-3", used(20, 1)));
        let moved = rig.view.batch(1, ViewState::Ready, ready()).unwrap();
        let expected = if descending {
            ["a-1", "a-3", "a-2", "a-4"]
        } else {
            ["a-4", "a-2", "a-3", "a-1"]
        };
        assert_eq!(
            ids(&moved),
            expected.map(|name| format!("kind-test/a/{name}")),
            "a sample moves its row, descending: {descending}"
        );
        assert_eq!(moved.upserts.len(), 1, "and sends only that row");
    }
}

#[test]
fn a_list_reads_the_namespaces_of_its_window_and_all_of_them_when_sorted_by_a_metric() {
    let mut rig = Rig::new(&query());
    rig.view.set_api(served());
    for (namespace, names) in [
        ("a", ["x1", "x2"]),
        ("b", ["x3", "x4"]),
        ("c", ["x5", "x6"]),
    ] {
        for name in names {
            rig.store.upsert(pod(namespace, name, "Running", "0"));
        }
    }
    rig.flush();
    let scopes = |namespaces: &[&str]| -> HashSet<Scope> {
        namespaces
            .iter()
            .map(|name| Scope::Namespace((*name).into()))
            .collect()
    };
    rig.view.set_window(0, 3);
    assert_eq!(rig.view.wants(true), scopes(&["a", "b"]), "a, a, b");
    assert!(rig.view.wants(false).is_empty(), "not read");
    rig.view.set_window(4, 6);
    assert_eq!(rig.view.wants(true), scopes(&["c"]), "as the window moves");
    rig.view.set_window(5, 5);
    assert!(rig.view.wants(true).is_empty(), "no row in view");

    let mut rig = Rig::new(&sorted_by("Memory", false));
    rig.view.set_api(served());
    for namespace in ["a", "b", "c"] {
        rig.store.upsert(pod(namespace, "x", "Running", "0"));
    }
    rig.flush();
    rig.view.set_window(0, 1);
    assert_eq!(
        rig.view.wants(true),
        scopes(&["a", "b", "c"])
            .into_iter()
            .chain([Scope::Cluster])
            .collect(),
        "every namespace, and the cluster for a list of all of them"
    );
}

#[test]
fn only_a_list_of_all_namespaces_sorted_by_a_metric_asks_for_the_cluster_and_never_for_the_count() {
    let namespaces: Vec<String> = (0..30).map(|n| format!("ns-{n:02}")).collect();
    let each = |names: &[String]| -> HashSet<Scope> {
        names
            .iter()
            .map(|name| Scope::Namespace(name.as_str().into()))
            .collect()
    };
    for (chosen, sorted) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut asked = if sorted {
            sorted_by("Memory", true)
        } else {
            query()
        };
        if chosen {
            asked.namespaces = namespaces.clone();
        }
        let mut rig = Rig::new(&asked);
        rig.view.set_api(served());
        for namespace in &namespaces {
            rig.store.upsert(pod(namespace, "x", "Running", "0"));
        }
        rig.flush();
        let mut wants = each(&namespaces);
        if sorted && !chosen {
            wants.insert(Scope::Cluster);
        }
        assert_eq!(
            rig.view.wants(true),
            wants,
            "chosen: {chosen}, sorted by a metric: {sorted}: one request per namespace, \
             and the cluster's, to fall back from, only for all of them sorted"
        );
    }
}

#[test]
fn the_state_of_the_columns_is_the_pollers_or_else_the_apis() {
    let mut rig = Rig::new(&query());
    rig.store.upsert(pod("a", "x", "Running", "0"));
    let plain = rig.flush().unwrap();
    assert_eq!(plain.metrics, None, "no columns, no state");

    rig.view.set_api(Api::Stale { version: "v1beta1" });
    let stale = rig.view.batch(1, ViewState::Ready, ready()).unwrap();
    assert!(stale.columns.is_some(), "the columns come");
    assert_eq!(stale.metrics, Some(MetricsState::Unavailable));
    assert!(
        rig.view.batch(1, ViewState::Ready, ready()).is_none(),
        "once"
    );

    rig.view.samples(metrics::Update {
        state: Some(MetricsState::Forbidden),
        ..metrics::Update::default()
    });
    let forbidden = rig.view.batch(1, ViewState::Ready, ready()).unwrap();
    assert_eq!(forbidden.metrics, Some(MetricsState::Forbidden));
    assert_eq!(forbidden.columns, None);
    rig.view.samples(metrics::Update::default());
    assert!(
        rig.view.batch(1, ViewState::Ready, ready()).is_none(),
        "a list that reads nothing keeps what the poller last said"
    );

    rig.view.set_api(Api::Absent);
    let gone = rig.view.batch(1, ViewState::Ready, ready()).unwrap();
    assert!(gone.columns.is_some(), "the columns go");
    assert_eq!(gone.metrics, None);
}

#[test]
fn a_list_that_has_heard_nothing_says_no_state_and_keeps_what_it_said() {
    let mut rig = Rig::new(&query());
    rig.store.upsert(pod("a", "x", "Running", "0"));
    rig.view.set_api(served());
    let opened = rig.flush().unwrap();
    assert!(opened.columns.is_some());
    assert_eq!(opened.metrics, None, "no scope has answered");

    rig.view.samples(metrics::Update::default());
    assert!(
        rig.view.batch(1, ViewState::Ready, ready()).is_none(),
        "and nothing changes"
    );
    rig.view.samples(metrics::Update {
        state: Some(MetricsState::Forbidden),
        ..metrics::Update::default()
    });
    assert_eq!(
        rig.view
            .batch(1, ViewState::Ready, ready())
            .unwrap()
            .metrics,
        Some(MetricsState::Forbidden)
    );
    rig.view.samples(metrics::Update::default());
    assert!(
        rig.view.batch(1, ViewState::Ready, ready()).is_none(),
        "it keeps the state while its scopes are asked anew"
    );
}

#[test]
fn a_list_has_the_metric_columns_with_the_servers_and_never_before() {
    let names = |batch: &ListBatch| -> Vec<String> {
        batch
            .columns
            .iter()
            .flatten()
            .map(|column| column.name.clone())
            .collect()
    };
    for (api, said) in [
        (served(), None),
        (
            Api::Stale { version: "v1beta1" },
            Some(MetricsState::Unavailable),
        ),
    ] {
        let mut view = QueryView::new(Spec::new("kind-test", &query(), None).unwrap());
        view.set_window(0, 100);
        view.set_api(api);
        let connecting = Parts {
            count: 1,
            omitted: 0,
            unready: vec![unready("a", ViewState::Connecting { cause: None }, false)],
        };
        let before = view
            .batch(1, ViewState::Connecting { cause: None }, connecting)
            .unwrap();
        assert_eq!(names(&before), Vec::<String>::new());
        assert_eq!(before.metrics, None, "no columns, no state");

        view.apply(Delta::Reset {
            rows: vec![Arc::new(pod("a", "web-1", "Running", "0"))],
            columns: Some(pod_columns()),
        });
        let after = view.batch(1, ViewState::Ready, ready()).unwrap();
        assert_eq!(
            names(&after),
            [
                "Name",
                "Namespace",
                "Ready",
                "Status",
                "Restarts",
                "CPU",
                "Memory",
                "Age",
                "IP",
                "Workload",
                "Health"
            ],
            "with the server's, just before Age"
        );
        assert_eq!(after.metrics, said, "and the state with them");
    }
}

#[test]
fn a_node_list_reads_the_one_scope_of_nodes() {
    let mut nodes = query();
    nodes.gvr.resource = "nodes".to_owned();
    nodes.namespaced = false;
    let mut rig = Rig::new(&nodes);
    rig.view.set_api(Api::Served {
        version: "v1beta1",
        pods: true,
        nodes: false,
    });
    rig.store.upsert(pod("", "node-1", "Ready", "0"));
    let without = rig.flush().unwrap();
    assert!(
        without
            .columns
            .unwrap()
            .iter()
            .all(|column| column.name != "CPU"),
        "a Metrics API that serves no nodes gives their list no columns"
    );
    rig.view.set_api(served());
    assert_eq!(rig.view.wants(true), HashSet::from([Scope::Cluster]));
}

mod told;
mod why;
mod workloads;
