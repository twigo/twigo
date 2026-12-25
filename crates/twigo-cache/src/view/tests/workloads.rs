use std::collections::HashMap;
use std::sync::Arc;

use twigo_ipc::{
    self as ipc, ColumnValues, Grouping, ListBatch, ListQuery, PodsJoin, RowGroup, RowHealth, Sort,
    ViewState,
};

use super::*;
use crate::hub::{Delta, JoinRead};
use crate::meta::Owner;

fn by_workload(closed: bool, toggled: &[&str]) -> ListQuery {
    let mut query = query();
    query.annotated = true;
    query.group_by = Some(Grouping {
        column: "Workload".to_owned(),
        closed,
        toggled: toggled.iter().map(|id| (*id).to_owned()).collect(),
    });
    query
}

pub(super) fn owned(mut row: Row, api_version: &str, kind: &str, name: &str, uid: &str) -> Row {
    row.meta.owners = Box::new([Owner::new(
        api_version.into(),
        kind.into(),
        name.into(),
        uid.into(),
        true,
    )]);
    row
}

pub(super) fn of_stateful_set(namespace: &str, name: &str, status: &str) -> Row {
    let set = name.rsplit_once('-').unwrap().0;
    owned(
        pod(namespace, name, status, "0"),
        "apps/v1",
        "StatefulSet",
        set,
        set,
    )
}

pub(super) fn of_replica_set(name: &str, replica_set: &str, status: &str) -> Row {
    let mut row = pod("a", name, status, "0");
    let hash = replica_set.rsplit_once('-').unwrap().1;
    row.meta.labels = Box::new([("pod-template-hash".into(), hash.into())]);
    owned(row, "apps/v1", "ReplicaSet", replica_set, replica_set)
}
pub(super) fn replica_set(name: &str, of: Option<&str>, desired: i64, ready: i64) -> Arc<Row> {
    let mut row = pod("a", name, "", "");
    row.meta.uid = Some(name.into());
    row.meta.labels = Box::default();
    row.cells = Box::new([
        Cell::Text(name.into()),
        Cell::Int(desired),
        Cell::Int(ready),
    ]);
    let row = match of {
        Some(of) => owned(row, "apps/v1", "Deployment", of, of),
        None => row,
    };
    Arc::new(row)
}

fn read(replica_sets: Delta<Row>) -> JoinRead {
    JoinRead {
        pods: None,
        replica_sets: Some(replica_sets),
        state: PodsJoin::Read,
        status: ViewState::Ready,
        settled: true,
    }
}

fn every_replica_set(rows: Vec<Arc<Row>>) -> JoinRead {
    let columns: Arc<[Column]> = Arc::new([
        column("Name", ColumnKind::String, 0),
        column("Desired", ColumnKind::Integer, 0),
        column("Ready", ColumnKind::Integer, 0),
    ]);
    read(Delta::Reset {
        rows,
        columns: Some(columns),
    })
}

#[test]
fn a_row_is_sent_again_as_the_pods_it_wants_change_though_its_health_stays() {
    let mut deployments = query();
    deployments.gvr.group = "apps".to_owned();
    deployments.gvr.resource = "deployments".to_owned();
    let mut view = QueryView::new(Spec::new("kind-test", &deployments).unwrap());
    view.joining();
    let pods = |statuses: &[&str]| -> Vec<Arc<Row>> {
        let named = statuses.iter().enumerate();
        named
            .map(|(at, status)| {
                Arc::new(of_replica_set(&format!("api-7f9-{at}"), "api-7f9", status))
            })
            .collect()
    };
    let mut joined = every_replica_set(vec![replica_set("api-7f9", Some("api"), 3, 1)]);
    joined.pods = Some(Delta::Reset {
        rows: pods(&["Running", "Error", "Error"]),
        columns: Some(pod_columns()),
    });
    view.join(joined);
    let mut deployment = pod("a", "api", "", "");
    deployment.meta.uid = Some("api".into());
    deployment.cells = Box::new([Cell::Text("api".into()), Cell::Text("1/3".into())]);
    view.apply(Delta::Reset {
        rows: vec![Arc::new(deployment)],
        columns: Some(Arc::new([
            column("Name", ColumnKind::String, 0),
            column("Ready", ColumnKind::String, 0),
        ])),
    });
    view.set_window(0, 10);
    let counts = |batch: ListBatch| batch.upserts[0].pods.unwrap();
    let said = |failing, pending| ipc::PodCounts {
        failing,
        pending,
        healthy: 1,
        finished: 0,
    };
    let batch = view.batch(1, ViewState::Ready, ready()).unwrap();
    assert_eq!(counts(batch), said(2, 0));

    view.join(read_pods(pods(&["Running", "Error", "Pending"])));
    let batch = view.batch(2, ViewState::Ready, ready()).unwrap();
    assert_eq!(counts(batch), said(1, 1));
}

fn read_pods(rows: Vec<Arc<Row>>) -> JoinRead {
    JoinRead {
        pods: Some(Delta::Changed {
            upserted: rows,
            removed: Vec::new(),
        }),
        replica_sets: None,
        state: PodsJoin::Read,
        status: ViewState::Ready,
        settled: true,
    }
}

fn changed_replica_sets(upserted: Vec<Arc<Row>>, removed: &[&str]) -> JoinRead {
    read(Delta::Changed {
        upserted,
        removed: removed
            .iter()
            .map(|uid| RowKey::Uid((*uid).into()))
            .collect(),
    })
}

fn flushed(rig: &mut Rig) -> Option<ListBatch> {
    rig.view.batch(1, ViewState::Ready, ready())
}

fn health_of(group: &RowGroup) -> &ipc::Cell {
    group.workload.as_ref().unwrap().row.cells.last().unwrap()
}

fn text(text: &str) -> ipc::Cell {
    ipc::Cell::Text(text.to_owned())
}

#[test]
fn a_group_moves_as_a_pod_of_its_starts_failing_and_no_other_row_is_placed_again() {
    let mut rig = Rig::new(&by_workload(false, &[]));
    for name in ["db-0", "db-1", "queue-0"] {
        rig.store.upsert(of_stateful_set("a", name, "Running"));
    }
    let batch = rig.flush().unwrap();
    let (db, queue) = ("StatefulSet.apps/a/db", "StatefulSet.apps/a/queue");
    assert_eq!(
        batch.window.unwrap().items,
        [
            open(db),
            row("a/db-0"),
            row("a/db-1"),
            open(queue),
            row("a/queue-0")
        ]
    );
    take_inserts();

    rig.store.upsert(of_stateful_set("a", "queue-0", "Error"));
    let batch = rig.flush().unwrap();
    assert_eq!(
        batch.window.as_ref().unwrap().items,
        [
            caption(RowHealth::Failing),
            open(queue),
            row("a/queue-0"),
            caption(RowHealth::Healthy),
            open(db),
            row("a/db-0"),
            row("a/db-1"),
        ]
    );
    assert_eq!(groups(&batch), [(queue, 1)]);
    assert_eq!(health_of(&batch.groups[0]), &text("failing"));
    assert_eq!(batch.upserts.len(), 1);
    assert_eq!(take_inserts(), 1);
}

#[test]
fn workloads_turn_around_with_the_direction_of_the_sort() {
    let sorted = |descending| ListQuery {
        sort: Some(Sort {
            column: "Name".to_owned(),
            descending,
        }),
        ..by_workload(true, &[])
    };
    let mut rig = Rig::new(&sorted(false));
    for name in ["a-0", "b-0", "c-0"] {
        rig.store.upsert(of_stateful_set("a", name, "Running"));
    }
    let [a, b, c] = ["a", "b", "c"].map(|name| format!("StatefulSet.apps/a/{name}"));
    let shown = |batch: ListBatch| batch.window.unwrap().items;
    assert_eq!(
        shown(rig.flush().unwrap()),
        [closed(&a), closed(&b), closed(&c)]
    );
    assert_eq!(
        shown(rig.reshape(1, &sorted(true)).unwrap()),
        [closed(&c), closed(&b), closed(&a)]
    );
}

#[test]
fn a_pod_that_a_controller_adopts_is_sent_again_with_its_workload() {
    let mut rig = Rig::new(&query());
    let mut adopted = of_stateful_set("a", "db-0", "Running");
    let owners = std::mem::take(&mut adopted.meta.owners);
    rig.store.upsert(adopted.clone());
    let workload = |batch: ListBatch| batch.upserts[0].cells[7].clone();
    assert_eq!(workload(rig.flush().unwrap()), text("Pod./a/db-0"));

    adopted.meta.owners = owners;
    rig.store.upsert(adopted);
    assert_eq!(
        workload(rig.flush().unwrap()),
        text("StatefulSet.apps/a/db")
    );
}

#[test]
fn a_replica_set_s_row_places_again_the_pods_it_gives_another_workload_and_no_others() {
    let mut rig = Rig::new(&by_workload(false, &[]));
    rig.store
        .upsert(of_replica_set("api-7f9-a", "api-7f9", "Running"));
    rig.store
        .upsert(of_replica_set("api-7f9-b", "api-7f9", "Error"));
    rig.store.upsert(of_stateful_set("a", "db-0", "Running"));
    let api = "Deployment.apps/a/api";
    let batch = rig.flush().unwrap();
    assert_eq!(batch.groups[0].id, api);
    assert_eq!(health_of(&batch.groups[0]), &text("failing"));
    take_inserts();

    rig.view.join(every_replica_set(vec![replica_set(
        "api-7f9",
        Some("api"),
        1,
        1,
    )]));
    let batch = flushed(&mut rig).unwrap();
    assert_eq!(take_inserts(), 0, "their hash named it");
    let replaced = batch.groups.iter().find(|group| group.id == api).unwrap();
    assert_eq!(health_of(replaced), &text("healthy"));
    assert_eq!(
        replaced.workload.as_ref().unwrap().row.pods,
        Some(ipc::PodCounts {
            healthy: 1,
            finished: 1,
            ..Default::default()
        })
    );

    let same = replica_set("api-7f9", Some("api"), 2, 2);
    rig.view.join(changed_replica_sets(vec![same], &[]));
    assert_eq!(flushed(&mut rig), None);
    assert_eq!(take_inserts(), 0, "it replaces as it did");

    let moved = replica_set("api-7f9", Some("web"), 2, 2);
    rig.view.join(changed_replica_sets(vec![moved], &[]));
    let batch = flushed(&mut rig).unwrap();
    assert_eq!(take_inserts(), 2);
    assert_eq!(groups(&batch), [("Deployment.apps/a/web", 2)]);

    rig.view
        .join(changed_replica_sets(Vec::new(), &["api-7f9"]));
    let batch = flushed(&mut rig).unwrap();
    assert_eq!(take_inserts(), 2);
    assert_eq!(groups(&batch), [(api, 2)]);
    assert_eq!(health_of(&batch.groups[0]), &text("failing"));
}

#[test]
fn a_list_no_longer_grouped_by_workload_forgets_what_its_replica_sets_said() {
    let mut grouped = by_workload(false, &[]);
    let mut rig = Rig::new(&grouped);
    rig.store
        .upsert(of_replica_set("api-7f9-a", "api-7f9", "Running"));
    rig.flush().unwrap();
    rig.view.join(every_replica_set(vec![replica_set(
        "api-7f9",
        Some("web"),
        1,
        1,
    )]));
    let workload = |batch: &ListBatch| batch.upserts[0].cells[7].clone();
    assert_eq!(
        workload(&flushed(&mut rig).unwrap()),
        text("Deployment.apps/a/web")
    );
    assert!(rig.view.reads_join());

    grouped.group_by = None;
    let batch = rig.reshape(1, &grouped).unwrap();
    assert!(!rig.view.reads_join());
    assert_eq!(workload(&batch), text("Deployment.apps/a/api"));
}

#[test]
fn the_text_filter_reads_no_workload_though_the_column_is_chosen() {
    let mut query = by_workload(false, &[]);
    query.columns = Some(BTreeMap::from([("Workload".to_owned(), true)]));
    query.text = Some("deployment".to_owned());
    let mut rig = Rig::new(&query);
    rig.store
        .upsert(of_replica_set("api-x-a", "api-x", "Running"));
    assert_eq!(rig.flush().unwrap().total, 0);
}

#[test]
fn a_closed_workload_asks_for_its_namespace_s_samples_and_sums_them() {
    let mut rig = Rig::new(&by_workload(true, &[]));
    rig.view.set_api(served());
    rig.view.set_window(0, 1);
    for (namespace, name) in [("a", "db-0"), ("a", "db-1"), ("b", "db-0")] {
        rig.store
            .upsert(of_stateful_set(namespace, name, "Running"));
    }
    rig.flush().unwrap();
    assert_eq!(
        rig.view.wants(true),
        HashSet::from([Scope::Namespace("a".into())])
    );

    rig.view.samples(samples("a", "db-0", used(10, 100)));
    rig.view.samples(samples("a", "db-1", used(5, 50)));
    let batch = flushed(&mut rig).unwrap();
    assert_eq!(
        batch.largest,
        Some(ipc::Largest {
            cpu: 15,
            memory: 150
        })
    );
    let cells = &batch.groups[0].workload.as_ref().unwrap().row.cells;
    assert_eq!(cells[5..7], [ipc::Cell::Int(15), ipc::Cell::Int(150)]);

    rig.view.samples(samples("b", "db-0", used(40, 40)));
    let batch = flushed(&mut rig).unwrap();
    assert_eq!(
        batch.largest,
        Some(ipc::Largest {
            cpu: 40,
            memory: 150
        }),
        "the largest of every workload, shown or not"
    );
    assert!(batch.groups.is_empty() && batch.window.is_none());
}

#[test]
fn the_largest_of_a_list_without_workload_groups_is_among_its_rows() {
    let mut rig = Rig::new(&query());
    rig.view.set_api(served());
    for name in ["web-1", "web-2"] {
        rig.store.upsert(pod("a", name, "Running", "0"));
    }
    rig.flush().unwrap();
    rig.view.samples(samples("a", "web-1", used(10, 200)));
    rig.view.samples(samples("a", "web-2", used(30, 20)));
    let batch = flushed(&mut rig).unwrap();
    assert_eq!(
        batch.largest,
        Some(ipc::Largest {
            cpu: 30,
            memory: 200
        })
    );
    rig.store.delete(&pod("a", "web-2", "Running", "0"));
    let batch = rig.flush().unwrap();
    assert_eq!(
        batch.largest,
        Some(ipc::Largest {
            cpu: 10,
            memory: 200
        })
    );
}
fn anew(
    query: &ListQuery,
    window: (u32, u32),
    pods: Vec<Arc<Row>>,
    replica_sets: &HashMap<String, Arc<Row>>,
    usage: &HashMap<String, (i64, i64)>,
) -> Mirror {
    let mut view = QueryView::new(Spec::new("kind-test", query).unwrap());
    view.set_api(served());
    view.set_window(window.0, window.1);
    if view.reads_join() {
        view.join(every_replica_set(replica_sets.values().cloned().collect()));
    }
    view.apply(Delta::Reset {
        rows: pods,
        columns: Some(pod_columns()),
    });
    for (key, (cpu, memory)) in usage {
        let (namespace, name) = key.split_once('/').unwrap();
        view.samples(samples(namespace, name, used(*cpu, *memory)));
    }
    let mut mirror = Mirror::default();
    mirror.apply(view.batch(1, ViewState::Ready, ready()).unwrap());
    mirror
}

fn random_query(random: &mut fastrand::Rng, query: &mut ListQuery) {
    const WORKLOADS: [&str; 6] = [
        "Deployment.apps/a/api",
        "Deployment.apps/b/api",
        "Deployment.apps/a/d1",
        "StatefulSet.apps/a/db",
        "Pod./a/etcd",
        "Pod./b/web-1",
    ];
    query.sort = random.bool().then(|| Sort {
        column: ["Name", "CPU", "Restarts", "Ready"][random.usize(..4)].to_owned(),
        descending: random.bool(),
    });
    query.text = (random.u8(..4) == 0).then(|| "web".to_owned());
    query.group_by = (random.u8(..5) > 0).then(|| Grouping {
        column: "Workload".to_owned(),
        closed: random.bool(),
        toggled: WORKLOADS
            .iter()
            .filter(|_| random.bool())
            .map(|id| (*id).to_owned())
            .collect(),
    });
    query.values = (random.u8(..4) == 0).then(|| ColumnValues {
        column: "Status".to_owned(),
        values: vec!["Running".to_owned(), "Error".to_owned()],
    });
}

fn random_pod(random: &mut fastrand::Rng, namespace: &str, name: &str) -> Row {
    const STATUSES: [&str; 5] = [
        "Running",
        "Pending",
        "Error",
        "Completed",
        "CrashLoopBackOff",
    ];
    const RESTARTS: [&str; 4] = ["0", "3", "3 (5m ago)", "1 (45s ago)"];
    let status = STATUSES[random.usize(..STATUSES.len())];
    let restarts = RESTARTS[random.usize(..RESTARTS.len())];
    let mut row = pod(namespace, name, status, restarts);
    row.meta.created = Some(random.i64(0..20) * 1000);
    row.meta.received = random.i64(0..3) * 1000;
    if random.u8(..3) == 0 {
        row.cells[1] = Cell::Text("0/1".into());
    }
    row.cells[5] = Cell::Text(["10.0.0.1", "10.0.0.2"][random.usize(..2)].into());
    match random.u8(..5) {
        0 => row,
        1 => owned(row, "apps/v1", "StatefulSet", "db", "db"),
        2 => {
            let node = ["cp1", "cp2"][random.usize(..2)];
            row.meta.name = format!("{name}-{node}").into();
            row.cells[0] = Cell::Text(row.meta.name.clone());
            owned(row, "v1", "Node", node, node)
        }
        _ => {
            let hash = ["x", "y", "z"][random.usize(..3)];
            row.meta.labels = Box::new([("pod-template-hash".into(), hash.into())]);
            let set = format!("api-{hash}");
            owned(row, "apps/v1", "ReplicaSet", &set, &set)
        }
    }
}

#[test]
fn a_view_grouped_by_workload_says_what_one_built_anew_says_after_random_changes() {
    for seed in 0..300 {
        let mut random = fastrand::Rng::with_seed(seed);
        let mut query = query();
        query.annotated = random.bool();
        random_query(&mut random, &mut query);
        let mut rig = Rig::unread(&query);
        rig.view.set_api(served());
        let mut mirror = Mirror::default();
        let mut pods: HashMap<String, Row> = HashMap::new();
        let mut replica_sets: HashMap<String, Arc<Row>> = HashMap::new();
        let mut usage: HashMap<String, (i64, i64)> = HashMap::new();
        let mut born = 0;
        let mut view = 0;
        let mut joined = false;
        for round in 0..30 {
            for _ in 0..random.usize(1..8) {
                let namespace = ["a", "b"][random.usize(..2)];
                let name = format!("{}-{}", ["web", "etcd"][random.usize(..2)], random.u8(..4));
                let mut row = random_pod(&mut random, namespace, &name);
                let key = format!("{namespace}/{}", row.meta.name);
                if random.u8(..4) == 0 {
                    if let Some(gone) = pods.remove(&key) {
                        rig.store.delete(&gone);
                        usage.remove(&key);
                        rig.view.samples(samples(namespace, &row.meta.name, None));
                    }
                    continue;
                }
                row.meta.uid = match pods.get(&key) {
                    Some(held) => held.meta.uid.clone(),
                    None => {
                        born += 1;
                        Some(format!("pod-{born}").into())
                    }
                };
                rig.store.upsert(row.clone());
                pods.insert(key, row);
            }
            let poller = usage.clone();
            let held = |namespace: &str, name: &str| {
                let (cpu, memory) = poller.get(&format!("{namespace}/{name}"))?;
                used(*cpu, *memory)
            };
            let mut upserted = Vec::new();
            let mut removed = Vec::new();
            for hash in ["x", "y", "z"] {
                let name = format!("api-{hash}");
                match random.u8(..8) {
                    0 => {
                        if replica_sets.remove(&name).is_some() {
                            removed.push(name);
                        }
                    }
                    1 => {
                        let of = [None, Some("api"), Some("d1")][random.usize(..3)];
                        let row = replica_set(&name, of, 2, random.i64(1..3));
                        replica_sets.insert(name, Arc::clone(&row));
                        upserted.push(row);
                    }
                    _ => {}
                }
            }
            if random.u8(..5) == 0 {
                random_query(&mut random, &mut query);
                view += 1;
                if let Some(batch) = rig.reshape_with(view, &query, held) {
                    mirror.apply(batch);
                }
                joined &= rig.view.reads_join();
            }
            let start = random.u32(..20);
            let window = (start, start + random.u32(1..30));
            rig.view.set_window(window.0, window.1);
            if rig.view.reads_join() {
                let delta = if joined {
                    let removed: Vec<&str> = removed.iter().map(String::as_str).collect();
                    changed_replica_sets(upserted, &removed)
                } else {
                    every_replica_set(replica_sets.values().cloned().collect())
                };
                rig.view.join(delta);
            }
            joined = rig.view.reads_join();
            if let Some(batch) = rig.flush_with(held) {
                mirror.apply(batch);
            }
            for _ in 0..random.usize(..4) {
                let Some(key) = pods.keys().min_by_key(|_| random.u32(..)).cloned() else {
                    break;
                };
                let sample = (random.i64(0..50), random.i64(0..50));
                usage.insert(key.clone(), sample);
                let (namespace, name) = key.split_once('/').unwrap();
                rig.view
                    .samples(samples(namespace, name, used(sample.0, sample.1)));
            }
            if let Some(batch) = flushed(&mut rig) {
                mirror.apply(batch);
            }
            let held = rig.store.items(|_| true);
            let fresh = anew(&query, window, held, &replica_sets, &usage);
            assert_eq!(mirror.items, fresh.items, "seed {seed} {round}: {query:?}");
            assert_eq!(mirror.runs, fresh.runs, "seed {seed} {round}: {query:?}");
            assert_eq!(mirror.rows, fresh.rows, "seed {seed} {round}: {query:?}");
            assert_eq!(
                mirror.groups, fresh.groups,
                "seed {seed} {round}: {query:?}"
            );
            if let Some(largest) = fresh.largest {
                assert_eq!(mirror.largest, Some(largest), "seed {seed} {round}");
            }
        }
    }
}
