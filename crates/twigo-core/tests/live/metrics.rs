//! The Metrics API against a kind cluster with metrics-server and kwok
//! (`bench/cluster.sh`): a pod list gets the CPU and memory of its running
//! pods, sorted by memory it holds its values in order, in its first rows too
//! once the resources came, and an open pod and node answer what they use.
//!
//! TWIGO_TEST_KUBECONFIG=… cargo test -p twigo-core --features live --test live metrics:: -- --ignored

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use twigo_core::testing::TestCore;
use twigo_core::{Core, Started, Window, Windows};
use twigo_env::{ShellEnv, Status};
use twigo_ipc::{
    Ack, Cell, Column, Discovered, Gvr, Item, ListBatch, ListQuery, MetricsState, ObjectBatch,
    ObjectParts, ObjectQuery, OpenObject, SetWindow, Sort, SubscriptionId, Usage,
};

const WAIT: Duration = Duration::from_secs(180);

async fn cluster() -> (PathBuf, String) {
    let twigo_kube::testing::Cluster { path, context, .. } = twigo_kube::testing::cluster().await;
    (path, context)
}

fn core(dir: &Path, kubeconfig: &Path, context: &str) -> (Started, Windows, Arc<Window>, String) {
    let (core, windows) = TestCore::new(dir).core();
    let space = core.state().open_space(context).id;
    let (_status, followed) = watch::channel(Status::Resolved(Arc::new(ShellEnv::from_iter(
        std::iter::empty::<(OsString, OsString)>(),
    ))));
    let kubeconfig = kubeconfig.to_owned();
    let core = core.start_for_tests(followed, Some(kubeconfig));
    let window = windows.open("main");
    (core, windows, window, space)
}

struct List {
    window: Arc<Window>,
    id: SubscriptionId,
    batches: mpsc::UnboundedReceiver<ListBatch>,
    columns: Vec<Column>,
    ids: Vec<String>,
    cells: HashMap<String, Vec<Cell>>,
    metrics: Option<MetricsState>,
}

impl List {
    async fn pods(core: &Core, window: &Arc<Window>, space: &str, sort: Option<Sort>) -> Self {
        let (sender, batches) = mpsc::unbounded_channel();
        let query = ListQuery {
            space: space.to_owned(),
            gvr: Gvr {
                group: String::new(),
                version: "v1".to_owned(),
                resource: "pods".to_owned(),
            },
            namespaced: true,
            namespaces: vec!["kube-system".to_owned()],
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
        let id = core
            .list_subscribe(window, query, move |batch| sender.send(batch).is_ok())
            .await
            .unwrap();
        window
            .list_set_window(SetWindow {
                id,
                start: 0,
                end: 200,
                metrics: true,
                seen: true,
            })
            .unwrap();
        List {
            window: Arc::clone(window),
            id,
            batches,
            columns: Vec::new(),
            ids: Vec::new(),
            cells: HashMap::new(),
            metrics: None,
        }
    }

    async fn until(&mut self, wanted: impl Fn(&List) -> bool) {
        let reached = async {
            while !wanted(self) {
                let batch = self.batches.recv().await.expect("the list is open");
                self.window
                    .list_ack(Ack {
                        id: self.id,
                        seq: batch.seq,
                    })
                    .unwrap();
                if let Some(columns) = batch.columns {
                    self.columns = columns;
                }
                if let Some(window) = batch.window {
                    self.ids = window
                        .items
                        .into_iter()
                        .filter_map(|item| match item {
                            Item::Row(id) => Some(id.0),
                            Item::Group { .. } | Item::Caption { .. } => None,
                        })
                        .collect();
                }
                for row in batch.upserts {
                    self.cells.insert(row.id.0, row.cells);
                }
                if batch.metrics.is_some() {
                    self.metrics = batch.metrics;
                }
            }
        };
        tokio::time::timeout(WAIT, reached)
            .await
            .expect("what the list waits for within 180 s");
    }

    fn column(&self, name: &str) -> Vec<&Cell> {
        let at = self
            .columns
            .iter()
            .position(|column| column.name == name)
            .unwrap_or_else(|| panic!("a {name} column in {:?}", self.columns));
        self.ids
            .iter()
            .filter_map(|id| self.cells.get(id))
            .map(|cells| &cells[at])
            .collect()
    }
}

fn used(cell: &Cell) -> Option<i64> {
    match cell {
        Cell::Int(value) => Some(*value),
        _ => None,
    }
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_pod_list_gets_the_cpu_and_memory_of_a_running_pod() {
    let (path, context) = cluster().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows, window, space) = core(dir.path(), &path, &context);
    let mut list = List::pods(&core, &window, &space, None).await;
    list.until(|list| {
        list.columns.iter().any(|column| column.name == "CPU") && {
            let (cpu, memory) = (list.column("CPU"), list.column("Memory"));
            cpu.iter()
                .zip(&memory)
                .any(|(cpu, memory)| used(cpu).is_some() && used(memory).is_some_and(|m| m > 0))
        }
    })
    .await;
    assert_eq!(list.metrics, Some(MetricsState::Ready));
    let names: Vec<&str> = list.columns.iter().map(|c| c.name.as_str()).collect();
    let at = |name: &str| names.iter().position(|found| *found == name).unwrap();
    assert_eq!(
        at("Memory"),
        at("CPU") + 1,
        "the metric columns, side by side"
    );
    assert!(at("CPU") < at("Age"), "before Age: {names:?}");
    window.list_unsubscribe(list.id).unwrap();
}

async fn opened_by_the_webview(
    core: &Core,
    window: &Arc<Window>,
    space: &str,
    sort: Option<Sort>,
) -> Vec<ListBatch> {
    let mut list = List::pods(core, window, space, sort).await;
    let mut seen = Vec::new();
    let reached = async {
        let mut rows = false;
        let mut after = None;
        loop {
            let waited = async {
                match after {
                    Some(end) => tokio::time::timeout_at(end, list.batches.recv())
                        .await
                        .ok()
                        .flatten(),
                    None => list.batches.recv().await,
                }
            };
            let Some(batch) = waited.await else { break };
            window
                .list_ack(Ack {
                    id: list.id,
                    seq: batch.seq,
                })
                .unwrap();
            if !rows && !batch.upserts.is_empty() {
                rows = true;
                after = Some(tokio::time::Instant::now() + Duration::from_secs(2));
            }
            seen.push(batch);
        }
    };
    tokio::time::timeout(WAIT, reached)
        .await
        .expect("a batch with rows within 180 s");
    window.list_unsubscribe(list.id).unwrap();
    seen
}

fn has_metric_columns(batch: &ListBatch) -> bool {
    batch.columns.as_ref().is_some_and(|columns| {
        ["CPU", "Memory"]
            .iter()
            .all(|name| columns.iter().any(|column| column.name == *name))
    })
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_list_opened_after_the_resources_came_has_its_columns_in_its_first_batch_even_after_nothing_follows_the_space()
 {
    let (path, context) = cluster().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows, window, space) = core(dir.path(), &path, &context);
    let (sent, mut resources) = mpsc::unbounded_channel();
    core.follow_resources(&windows.open("other"), &space, move |resources| {
        sent.send(resources).is_ok()
    })
    .await;
    while !matches!(
        tokio::time::timeout(WAIT, resources.recv())
            .await
            .expect("discovery within 180 s"),
        Some(Discovered::Ready { .. })
    ) {}

    for round in 0..3 {
        if round == 2 {
            windows.end("other");
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let batches = opened_by_the_webview(&core, &window, &space, None).await;
        let first = batches
            .iter()
            .find(|batch| !batch.upserts.is_empty())
            .expect("a batch with rows");
        assert!(
            has_metric_columns(first),
            "round {round}: {:?}",
            first.columns
        );
        let changed = batches
            .iter()
            .skip_while(|batch| batch.upserts.is_empty())
            .skip(1)
            .filter(|batch| batch.columns.is_some())
            .count();
        assert_eq!(
            changed, 0,
            "round {round}: the columns changed after the rows came"
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_list_sorted_by_memory_descending_holds_its_values_in_order() {
    let (path, context) = cluster().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows, window, space) = core(dir.path(), &path, &context);
    let sort = Sort {
        column: "Memory".to_owned(),
        descending: true,
    };
    let mut list = List::pods(&core, &window, &space, Some(sort)).await;
    list.until(|list| {
        list.columns.iter().any(|column| column.name == "Memory")
            && list
                .column("Memory")
                .iter()
                .filter(|cell| used(cell).is_some())
                .count()
                >= 3
    })
    .await;
    let memory: Vec<Option<i64>> = list.column("Memory").into_iter().map(used).collect();
    let valued: Vec<i64> = memory.iter().map_while(|value| *value).collect();
    assert!(valued.len() >= 3, "{memory:?}");
    assert!(
        valued.windows(2).all(|pair| pair[0] >= pair[1]),
        "largest first: {valued:?}"
    );
    assert!(
        memory[valued.len()..].iter().all(Option::is_none),
        "rows without a value last: {memory:?}"
    );
    assert!(
        valued[0] > 10 * 1024 * 1024,
        "a real container's working set leads kwok's 1Mi: {valued:?}"
    );
    window.list_unsubscribe(list.id).unwrap();
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_list_sorted_by_memory_opened_after_the_resources_came_has_its_order_in_its_first_rows() {
    let (path, context) = cluster().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows, window, space) = core(dir.path(), &path, &context);
    let (sent, mut resources) = mpsc::unbounded_channel();
    core.follow_resources(&window, &space, move |resources| {
        sent.send(resources).is_ok()
    })
    .await;
    while !matches!(
        tokio::time::timeout(WAIT, resources.recv())
            .await
            .expect("discovery within 180 s"),
        Some(Discovered::Ready { .. })
    ) {}
    let sort = Sort {
        column: "Memory".to_owned(),
        descending: true,
    };

    let batches = opened_by_the_webview(&core, &window, &space, Some(sort)).await;
    let first = batches
        .iter()
        .find(|batch| !batch.upserts.is_empty())
        .expect("a batch with rows");
    let columns = first.columns.as_ref().expect("the columns come first");
    let memory = columns.iter().position(|c| c.name == "Memory").unwrap();
    let order: Vec<_> = first
        .window
        .as_ref()
        .expect("a window")
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Row(id) => Some(id),
            Item::Group { .. } | Item::Caption { .. } => None,
        })
        .collect();
    let values: HashMap<_, _> = first
        .upserts
        .iter()
        .map(|row| (&row.id, used(&row.cells[memory])))
        .collect();
    let in_order: Vec<Option<i64>> = order.iter().map(|id| values[*id]).collect();
    let valued: Vec<i64> = in_order.iter().map_while(|value| *value).collect();
    assert!(valued.len() >= 3, "values in the first rows: {in_order:?}");
    assert!(
        valued.windows(2).all(|pair| pair[0] >= pair[1]),
        "largest first: {valued:?}"
    );
    assert!(
        in_order[valued.len()..].iter().all(Option::is_none),
        "rows without a value last: {in_order:?}"
    );
}

async fn usage_of(
    core: &Core,
    window: &Window,
    space: &str,
    resource: &str,
    namespace: Option<&str>,
    name: &str,
) -> Usage {
    let (sender, mut batches) = mpsc::unbounded_channel();
    let object = ObjectQuery {
        space: space.to_owned(),
        gvr: Gvr {
            group: String::new(),
            version: "v1".to_owned(),
            resource: resource.to_owned(),
        },
        namespaced: namespace.is_some(),
        namespace: namespace.map(str::to_owned),
        name: name.to_owned(),
    };
    let parts = ObjectParts {
        usage: true,
        ..ObjectParts::default()
    };
    let id = core
        .object_open(window, OpenObject { object, parts }, move |batch| {
            sender.send(batch).is_ok()
        })
        .await
        .unwrap();
    let found = async {
        loop {
            let batch: ObjectBatch = batches.recv().await.expect("the object is open");
            window.object_ack(Ack { id, seq: batch.seq }).unwrap();
            if let Some(usage) = batch.usage.filter(|usage| usage.cpu.used.is_some()) {
                return usage;
            }
        }
    };
    let usage = tokio::time::timeout(WAIT, found)
        .await
        .expect("a usage within 180 s");
    window.object_close(id).unwrap();
    usage
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn an_open_pod_and_node_answer_what_they_use() {
    let (path, context) = cluster().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows, window, space) = core(dir.path(), &path, &context);
    let node = format!(
        "{}-control-plane",
        context.strip_prefix("kind-").unwrap_or(&context)
    );

    let mut list = List::pods(&core, &window, &space, None).await;
    list.until(|list| list.ids.iter().any(|id| id.contains("/etcd-")))
        .await;
    let etcd = list
        .ids
        .iter()
        .find(|id| id.contains("/etcd-"))
        .and_then(|id| id.rsplit('/').next())
        .unwrap()
        .to_owned();
    window.list_unsubscribe(list.id).unwrap();

    let pod = usage_of(&core, &window, &space, "pods", Some("kube-system"), &etcd).await;
    assert_eq!(pod.state, MetricsState::Ready);
    assert!(pod.cpu.used.is_some_and(|used| used > 0), "{pod:?}");
    assert!(
        pod.memory.used.is_some_and(|used| used > 1024 * 1024),
        "{pod:?}"
    );
    assert_eq!(pod.containers.len(), 1, "etcd has one container");
    assert_eq!(pod.containers[0].name, "etcd");
    assert!(pod.containers[0].cpu.request.is_some(), "its request");
    assert!(pod.sampled.is_some());

    let node = usage_of(&core, &window, &space, "nodes", None, &node).await;
    assert!(node.cpu.allocatable.is_some_and(|total| total > 0));
    assert!(node.memory.allocatable.is_some_and(|total| total > 0));
    assert!(node.memory.used.is_some_and(|used| used > 0), "{node:?}");
    assert!(node.containers.is_empty());
}
