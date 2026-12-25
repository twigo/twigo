use std::sync::Arc;

use futures::FutureExt;
use twigo_ipc::{
    ErrorCode, Grouping, IpcError, ItemKind, ListBatch, ListQuery, PodsJoin, ViewState, Why,
};
use twigo_kinds::REVISION;

use super::workloads::{of_replica_set, of_stateful_set, owned, replica_set};
use super::*;
use crate::hub::{Delta, JoinRead};
use crate::reasons::At;
use crate::reasons::testing::{Told, Wanted};

fn annotated() -> ListQuery {
    ListQuery {
        annotated: true,
        ..query()
    }
}

fn failing() -> At {
    At::Failing {
        resource_version: "1".into(),
    }
}

fn waiting() -> At {
    At::Waiting {
        resource_version: "1".into(),
    }
}

fn asked(told: &Told, wanted: &[(&str, At)]) {
    let wanted: Vec<Wanted> = wanted
        .iter()
        .map(|(name, at)| ((*name).to_owned(), Some(at.clone())))
        .collect();
    assert_eq!(told.wanted(), wanted);
}

fn why(status: Option<&str>, said: Option<&str>) -> Option<Why> {
    Some(Why {
        status: status.map(str::to_owned),
        said: said.map(str::to_owned),
    })
}

fn read_by(rig: &mut Rig) -> Told {
    let told = Told::default();
    rig.view.reasons_from(Box::new(told.clone()));
    told
}

fn told_now(rig: &mut Rig) -> ListBatch {
    rig.view.answered().now_or_never().expect("an answer");
    rig.view.batch(1, ViewState::Ready, ready()).unwrap()
}

#[test]
fn the_window_asks_about_its_pods_top_first_and_says_what_is_read_as_it_comes() {
    let mut rig = Rig::new(&annotated());
    let told = read_by(&mut rig);
    rig.store.upsert(pod("a", "fine", "Running", "0"));
    rig.store.upsert(pod("a", "crash", "Error", "2 (5m ago)"));
    rig.store.upsert(pod("a", "late", "Pending", "0"));
    let batch = rig.flush().unwrap();
    let unread: Vec<Option<Why>> = batch.upserts.iter().map(|row| row.why.clone()).collect();
    assert_eq!(unread, [why(None, None), why(None, None), None]);
    asked(&told, &[("crash", failing()), ("late", waiting())]);

    told.say("crash", "panic: boom");
    let batch = told_now(&mut rig);
    assert_eq!(batch.upserts.len(), 1);
    assert_eq!(batch.upserts[0].why, why(None, Some("panic: boom")));
    assert!(batch.window.is_none());

    rig.view.set_window(3, 10);
    rig.view.batch(1, ViewState::Ready, ready());
    asked(&told, &[("late", waiting())]);

    rig.view.unread();
    asked(&told, &[]);
}

#[test]
fn an_event_that_warns_is_lined_and_asks_about_no_pod() {
    let mut events = annotated();
    events.gvr.resource = "events".to_owned();
    let mut view = QueryView::new(Spec::new("kind-test", &events).unwrap());
    let told = Told::default();
    view.reasons_from(Box::new(told.clone()));
    let mut warning = pod("a", "api.1", "", "");
    warning.cells = Box::new([Cell::Text("Warning".into())]);
    view.apply(Delta::Reset {
        rows: vec![Arc::new(warning)],
        columns: Some(Arc::new([column("Type", ColumnKind::String, 0)])),
    });
    view.set_window(0, 10);
    let batch = view.batch(1, ViewState::Ready, ready()).unwrap();
    assert!(batch.runs.unwrap().iter().all(|run| run.lined));
    assert_eq!(batch.upserts[0].why, None);
    asked(&told, &[]);
}

#[test]
fn a_workload_speaks_of_a_failing_pod_of_its_newest_revision_else_of_its_oldest_waiting() {
    let mut grouped = annotated();
    grouped.group_by = Some(Grouping {
        column: "Workload".to_owned(),
        closed: true,
        toggled: Vec::new(),
    });
    let mut rig = Rig::new(&grouped);
    let told = read_by(&mut rig);
    let at = |mut row: Row, created| {
        row.meta.created = Some(created);
        row
    };
    rig.view
        .join(revisions(&[("api-old", "1"), ("api-new", "2")]));
    for row in [
        at(of_replica_set("api-old-a", "api-old", "Error"), 1_000),
        at(of_replica_set("api-new-b", "api-new", "OOMKilled"), 3_000),
        at(of_replica_set("api-new-a", "api-new", "Error"), 2_000),
        at(of_replica_set("api-new-0", "api-new", "Pending"), 500),
        at(of_stateful_set("a", "db-1", "Pending"), 2_000),
        at(of_stateful_set("a", "db-0", "Pending"), 1_000),
        owned(
            pod("a", "etcd-cp1", "Error", "0"),
            "v1",
            "Node",
            "cp1",
            "cp1",
        ),
    ] {
        rig.store.upsert(row);
    }
    let batch = rig.flush().unwrap();
    let said: HashMap<&str, Option<Why>> = batch
        .groups
        .iter()
        .map(|group| {
            let workload = group.workload.as_ref().unwrap();
            (group.id.as_str(), workload.row.why.clone())
        })
        .collect();
    assert_eq!(said["Deployment.apps/a/api"], why(Some("Error"), None));
    assert_eq!(said["StatefulSet.apps/a/db"], why(Some("Pending"), None));
    assert_eq!(said["Pod./a/etcd"], why(None, None), "the row is the pod");
    asked(
        &told,
        &[
            ("api-new-a", failing()),
            ("etcd-cp1", failing()),
            ("db-0", waiting()),
        ],
    );
}

#[test]
fn an_open_workload_says_why_once_and_its_pods_nothing_under_their_own_status() {
    let mut open = annotated();
    open.group_by = Some(Grouping {
        column: "Workload".to_owned(),
        closed: false,
        toggled: Vec::new(),
    });
    let mut rig = Rig::new(&open);
    let told = read_by(&mut rig);
    for name in ["api-new-a", "api-new-b"] {
        rig.store.upsert(of_replica_set(name, "api-new", "Error"));
    }
    let batch = rig.flush().unwrap();
    let lined: Vec<_> = batch
        .runs
        .unwrap()
        .iter()
        .map(|run| (run.of, run.lined, run.count))
        .collect();
    assert_eq!(
        lined,
        [(ItemKind::Group, true, 1), (ItemKind::Row, false, 2)]
    );
    assert!(batch.upserts.iter().all(|row| row.why.is_none()));
    asked(&told, &[("api-new-a", failing())]);
}

#[test]
fn a_replica_set_that_only_gets_a_newer_revision_has_its_pod_speak() {
    let mut grouped = annotated();
    grouped.group_by = Some(Grouping {
        column: "Workload".to_owned(),
        closed: true,
        toggled: Vec::new(),
    });
    let mut rig = Rig::new(&grouped);
    let told = read_by(&mut rig);
    rig.view.join(revisions(&[("api-x", "1"), ("api-y", "2")]));
    rig.store
        .upsert(of_replica_set("api-x-a", "api-x", "OOMKilled"));
    rig.store
        .upsert(of_replica_set("api-y-a", "api-y", "Error"));
    rig.flush().unwrap();
    asked(&told, &[("api-y-a", failing())]);
    rig.view.join(revisions(&[("api-x", "3"), ("api-y", "2")]));
    let batch = rig.view.batch(1, ViewState::Ready, ready()).unwrap();
    let workload = batch.groups[0].workload.as_ref().unwrap();
    assert_eq!(workload.row.why, why(Some("OOMKilled"), None));
    asked(&told, &[("api-x-a", failing())]);
}

#[test]
fn a_row_of_a_kind_with_pods_speaks_of_its_pod_as_its_workload_does() {
    let mut deployments = annotated();
    deployments.gvr.group = "apps".to_owned();
    deployments.gvr.resource = "deployments".to_owned();
    let mut view = QueryView::new(Spec::new("kind-test", &deployments).unwrap());
    view.joining();
    let told = Told::default();
    view.reasons_from(Box::new(told.clone()));
    let mut joined = revisions(&[("api-old", "1"), ("api-new", "2")]);
    let pods = [
        ("api-old-a", "api-old", "Error"),
        ("api-new-a", "api-new", "CrashLoopBackOff"),
        ("api-new-0", "api-new", "Pending"),
    ];
    joined.pods = Some(Delta::Reset {
        rows: pods
            .map(|(name, of, status)| Arc::new(of_replica_set(name, of, status)))
            .to_vec(),
        columns: Some(pod_columns()),
    });
    view.join(joined);
    let mut deployment = pod("a", "api", "", "");
    deployment.meta.uid = Some("api".into());
    deployment.cells = Box::new([Cell::Text("api".into()), Cell::Text("0/2".into())]);
    view.apply(Delta::Reset {
        rows: vec![Arc::new(deployment)],
        columns: Some(Arc::new([
            column("Name", ColumnKind::String, 0),
            column("Ready", ColumnKind::String, 0),
        ])),
    });
    view.set_window(0, 10);
    let batch = view.batch(1, ViewState::Ready, ready()).unwrap();
    assert_eq!(batch.upserts[0].why, why(Some("CrashLoopBackOff"), None));
    asked(&told, &[("api-new-a", failing())]);
    told.say("api-new-a", "panic: boom");
    view.answered().now_or_never().expect("an answer");
    let batch = view.batch(2, ViewState::Ready, ready()).unwrap();
    assert_eq!(
        batch.upserts[0].why,
        why(Some("CrashLoopBackOff"), Some("panic: boom"))
    );
}

fn revisions(numbered: &[(&str, &str)]) -> JoinRead {
    let rows = numbered
        .iter()
        .map(|(name, revision)| {
            let mut row = (*replica_set(name, Some("api"), 2, 0)).clone();
            row.cells = Box::new([
                Cell::Text((*name).into()),
                Cell::Int(2),
                Cell::Int(0),
                Cell::Text((*revision).into()),
            ]);
            Arc::new(row)
        })
        .collect();
    JoinRead {
        pods: None,
        replica_sets: Some(Delta::Reset {
            rows,
            columns: Some(Arc::new([
                column("Name", ColumnKind::String, 0),
                column("Desired", ColumnKind::Integer, 0),
                column("Ready", ColumnKind::Integer, 0),
                column(REVISION, ColumnKind::String, 0),
            ])),
        }),
        state: PodsJoin::Read,
        status: ViewState::Ready,
        settled: true,
    }
}

fn owning(resource: &str) -> QueryView {
    let mut query = annotated();
    query.gvr.group = "apps".to_owned();
    query.gvr.resource = resource.to_owned();
    query.namespaces = vec!["a".to_owned()];
    let mut view = QueryView::new(Spec::new("kind-test", &query).unwrap());
    view.joining();
    view.set_window(0, 10);
    view
}

fn joined(view: &mut QueryView, sets: &[(&str, &str)], pods: Vec<Row>) {
    let mut read = revisions(sets);
    read.pods = Some(Delta::Reset {
        rows: pods.into_iter().map(Arc::new).collect(),
        columns: Some(pod_columns()),
    });
    view.join(read);
}

fn row_of(view: &mut QueryView, name: &str, cells: Vec<(&str, Cell)>) {
    let columns: Vec<Column> = cells
        .iter()
        .map(|(column_name, cell)| {
            let kind = match cell {
                Cell::Int(_) => ColumnKind::Integer,
                _ => ColumnKind::String,
            };
            column(column_name, kind, 0)
        })
        .collect();
    let mut row = pod("a", name, "", "");
    row.meta.uid = Some(name.into());
    row.cells = cells.into_iter().map(|(_, cell)| cell).collect();
    view.apply(Delta::Reset {
        rows: vec![Arc::new(row)],
        columns: Some(columns.into()),
    });
}

fn ratio_row(view: &mut QueryView, name: &str, ready: &str) {
    row_of(
        view,
        name,
        vec![
            ("Name", Cell::Text(name.into())),
            ("Ready", Cell::Text(ready.into())),
        ],
    );
}

fn number_row(view: &mut QueryView, name: &str, desired: i64, ready: i64) {
    row_of(
        view,
        name,
        vec![
            ("Name", Cell::Text(name.into())),
            ("Desired", Cell::Int(desired)),
            ("Ready", Cell::Int(ready)),
        ],
    );
}

fn standing(view: &mut QueryView) -> (String, Option<ipc::PodCounts>) {
    let batch = view.batch(1, ViewState::Ready, ready()).unwrap();
    let row = &batch.upserts[0];
    let Some(ipc::Cell::Text(health)) = row.cells.last() else {
        panic!("a health: {row:?}")
    };
    (health.clone(), row.pods)
}

const OWNING: [(&str, &str); 4] = [
    ("deployments", "Deployment"),
    ("statefulsets", "StatefulSet"),
    ("replicasets", "ReplicaSet"),
    ("daemonsets", "DaemonSet"),
];

fn row_wanting(view: &mut QueryView, resource: &str, wanted: u32, ready: u32) {
    match resource {
        "deployments" | "statefulsets" => ratio_row(view, "api", &format!("{ready}/{wanted}")),
        _ => number_row(view, "api", wanted.into(), ready.into()),
    }
}

#[test]
fn the_health_and_the_pods_of_an_owning_row_say_the_same() {
    for (resource, kind) in OWNING {
        for [wanted, ready, failing, waiting] in
            (0..4u32.pow(4)).map(|case| [0, 1, 2, 3].map(|digit| case / 4u32.pow(digit) % 4))
        {
            let mut view = owning(resource);
            let pods = (0..failing)
                .map(|at| (at, "Error"))
                .chain((0..waiting).map(|at| (failing + at, "Pending")))
                .map(|(at, status)| {
                    let pod = pod("a", &format!("api-{at}"), status, "0");
                    owned(pod, "apps/v1", kind, "api", "api")
                })
                .collect();
            joined(&mut view, &[], pods);
            row_wanting(&mut view, resource, wanted, ready);
            let (health, counts) = standing(&mut view);
            let case = format!(
                "{resource}: {ready} of {wanted} ready, {failing} failing, {waiting} waiting"
            );

            let pending = waiting.max(wanted.saturating_sub(ready).saturating_sub(failing));
            let expected = ipc::PodCounts {
                failing,
                pending,
                healthy: ready,
                finished: 0,
            };
            assert_eq!(
                counts,
                (ready + failing + pending > 0).then_some(expected),
                "{case}"
            );
            let word = match (failing, waiting, ready < wanted) {
                (1.., ..) => "failing",
                (0, 1.., _) | (0, 0, true) => "pending",
                (0, 0, false) => "healthy",
            };
            assert_eq!(health, word, "{case}");
            let counts = counts.unwrap_or_default();
            assert_eq!(health == "failing", counts.failing > 0, "{case}");
            assert_eq!(
                health == "healthy",
                counts.failing == 0 && counts.pending == 0,
                "{case}"
            );
        }
    }
}

#[test]
fn a_row_whose_pods_are_not_read_says_its_health_from_how_many_it_wants_and_has() {
    for (resource, _) in OWNING {
        let mut view = owning(resource);
        view.join(JoinRead {
            pods: None,
            replica_sets: None,
            state: PodsJoin::PastShare,
            status: ViewState::Ready,
            settled: true,
        });
        row_wanting(&mut view, resource, 3, 1);
        let (health, counts) = standing(&mut view);
        assert_eq!(
            (health.as_str(), counts.map(|counts| counts.pending)),
            ("pending", Some(2)),
            "{resource}"
        );
    }
}

#[test]
fn a_rollout_counts_the_pod_that_fails_beside_its_ready_ones() {
    let mut view = owning("deployments");
    joined(
        &mut view,
        &[("api-old", "1"), ("api-new", "2")],
        vec![
            of_replica_set("api-old-a", "api-old", "Running"),
            of_replica_set("api-old-b", "api-old", "Running"),
            of_replica_set("api-old-c", "api-old", "Running"),
            of_replica_set("api-new-a", "api-new", "ImagePullBackOff"),
        ],
    );
    ratio_row(&mut view, "api", "3/3");
    let (health, counts) = standing(&mut view);
    let counts = counts.unwrap();
    assert_eq!(
        (health.as_str(), counts.failing, counts.healthy),
        ("failing", 1, 3)
    );
}

#[test]
fn a_pod_whose_readiness_gate_is_shut_is_pending_in_its_list_and_in_its_workload_s() {
    let mut columns = pod_columns().to_vec();
    columns.push(column("Readiness Gates", ColumnKind::String, 1));
    let columns: Arc<[Column]> = columns.into();
    let gated = |mut row: Row, gates: &str| {
        let mut cells = row.cells.to_vec();
        cells.push(Cell::Text(gates.into()));
        row.cells = cells.into();
        row
    };

    let mut rig = Rig::new(&annotated());
    rig.store.set_columns(Some(&columns));
    rig.store
        .upsert(gated(pod("a", "api", "Running", "0"), "0/1"));
    rig.store
        .upsert(gated(pod("a", "web", "Running", "0"), "<none>"));
    let batch = rig.flush().unwrap();
    let health: Vec<_> = batch.upserts.iter().map(|row| row.cells.last()).collect();
    assert_eq!(
        health,
        ["pending", "healthy"]
            .map(|word| Some(ipc::Cell::Text(word.to_owned())))
            .each_ref()
            .map(Option::as_ref)
    );

    let mut view = owning("deployments");
    let mut read = revisions(&[("api-new", "1")]);
    read.pods = Some(Delta::Reset {
        rows: vec![Arc::new(gated(
            of_replica_set("api-new-a", "api-new", "Running"),
            "0/1",
        ))],
        columns: Some(columns),
    });
    view.join(read);
    ratio_row(&mut view, "api", "1/1");
    let (health, counts) = standing(&mut view);
    assert_eq!(
        (health.as_str(), counts.map(|counts| counts.pending)),
        ("pending", Some(1))
    );
}

#[test]
fn a_waiting_pod_that_changes_in_its_version_alone_is_asked_about_again() {
    let mut view = owning("deployments");
    let told = Told::default();
    view.reasons_from(Box::new(told.clone()));
    let pending = |version: &str| {
        let mut row = of_replica_set("api-new-a", "api-new", "Pending");
        row.meta.resource_version = version.into();
        row
    };
    joined(&mut view, &[("api-new", "1")], vec![pending("1")]);
    ratio_row(&mut view, "api", "0/1");
    view.batch(1, ViewState::Ready, ready()).unwrap();
    asked(&told, &[("api-new-a", waiting())]);

    view.join(JoinRead {
        pods: Some(Delta::Changed {
            upserted: vec![Arc::new(pending("2"))],
            removed: Vec::new(),
        }),
        replica_sets: None,
        state: PodsJoin::Read,
        status: ViewState::Ready,
        settled: true,
    });
    view.batch(2, ViewState::Ready, ready());
    let resource_version = "2".into();
    asked(&told, &[("api-new-a", At::Waiting { resource_version })]);
}

#[test]
fn a_row_short_of_pods_with_none_to_speak_of_says_what_the_events_of_its_owner_say() {
    for (resource, _) in OWNING {
        let mut view = owning(resource);
        let told = Told::default();
        view.reasons_from(Box::new(told.clone()));
        let sets: &[(&str, &str)] = match resource {
            "deployments" => &[("api-old", "1"), ("api-new", "2")],
            _ => &[],
        };
        joined(&mut view, sets, Vec::new());
        row_wanting(&mut view, resource, 2, 0);
        let batch = view.batch(1, ViewState::Ready, ready()).unwrap();
        assert_eq!(batch.upserts[0].why, why(None, None), "{resource}");
        let of = match resource {
            "deployments" => "api-new",
            _ => "api",
        };
        assert_eq!(told.wanted(), [(of.to_owned(), None)], "{resource}");

        told.say(of, "Error creating: exceeded quota");
        view.answered().now_or_never().expect("an answer");
        let batch = view.batch(2, ViewState::Ready, ready()).unwrap();
        let said = why(None, Some("Error creating: exceeded quota"));
        assert_eq!(batch.upserts[0].why, said, "{resource}");

        row_wanting(&mut view, resource, 2, 2);
        let batch = view.batch(3, ViewState::Ready, ready()).unwrap();
        assert_eq!(batch.upserts[0].why, None, "{resource}");
        assert_eq!(told.wanted(), [], "{resource}");
    }
}

#[test]
fn a_newer_replica_set_is_the_one_a_short_deployment_speaks_of() {
    let mut view = owning("deployments");
    let told = Told::default();
    view.reasons_from(Box::new(told.clone()));
    joined(&mut view, &[("api-old", "1")], Vec::new());
    ratio_row(&mut view, "api", "0/2");
    view.batch(1, ViewState::Ready, ready()).unwrap();
    assert_eq!(told.wanted(), [("api-old".to_owned(), None)]);

    let mut newer = revisions(&[("api-new", "2")]);
    let Some(Delta::Reset { rows, .. }) = newer.replica_sets.take() else {
        panic!("replica sets")
    };
    view.join(changed_sets(rows));
    view.batch(2, ViewState::Ready, ready());
    assert_eq!(told.wanted(), [("api-new".to_owned(), None)]);
}

fn changed_sets(upserted: Vec<Arc<Row>>) -> JoinRead {
    JoinRead {
        pods: None,
        replica_sets: Some(Delta::Changed {
            upserted,
            removed: Vec::new(),
        }),
        state: PodsJoin::Read,
        status: ViewState::Ready,
        settled: true,
    }
}

#[test]
fn a_short_row_whose_pods_are_not_read_has_no_second_line() {
    let refused = PodsJoin::RefusedIn {
        namespaces: vec!["a".to_owned()],
        error: IpcError::new(ErrorCode::ServerForbidden, "pods is forbidden"),
    };
    for (state, settled) in [
        (PodsJoin::Read, false),
        (PodsJoin::PastShare, true),
        (refused, true),
    ] {
        let mut view = owning("deployments");
        let told = Told::default();
        view.reasons_from(Box::new(told.clone()));
        view.join(JoinRead {
            pods: None,
            replica_sets: None,
            state: state.clone(),
            status: ViewState::Ready,
            settled,
        });
        ratio_row(&mut view, "api", "0/2");
        let batch = view.batch(1, ViewState::Ready, ready()).unwrap();
        assert_eq!(batch.upserts[0].why, None, "{state:?}");
        assert_eq!(told.wanted(), [], "{state:?}");

        view.join(JoinRead {
            pods: None,
            replica_sets: None,
            state: PodsJoin::Read,
            status: ViewState::Ready,
            settled: true,
        });
        let batch = view.batch(2, ViewState::Ready, ready()).unwrap();
        assert_eq!(batch.upserts[0].why, why(None, None), "{state:?}");
    }
}

#[test]
fn a_pod_of_the_newest_revision_that_waits_speaks_before_an_older_one_that_stops() {
    let at = |mut row: Row, created| {
        row.meta.created = Some(created);
        row
    };
    let pods = [
        at(of_replica_set("api-old-a", "api-old", "Terminating"), 1_000),
        at(of_replica_set("api-new-a", "api-new", "Pending"), 9_000),
    ];
    let sets = [("api-old", "1"), ("api-new", "2")];

    let mut view = owning("deployments");
    let told = Told::default();
    view.reasons_from(Box::new(told.clone()));
    joined(&mut view, &sets, pods.to_vec());
    ratio_row(&mut view, "api", "0/1");
    view.batch(1, ViewState::Ready, ready()).unwrap();
    assert_eq!(told.wanted()[0].0, "api-new-a");

    let mut grouped = annotated();
    grouped.group_by = Some(Grouping {
        column: "Workload".to_owned(),
        closed: true,
        toggled: Vec::new(),
    });
    let mut rig = Rig::new(&grouped);
    let told = read_by(&mut rig);
    rig.view.join(revisions(&sets));
    for row in pods {
        rig.store.upsert(row);
    }
    rig.flush().unwrap();
    assert_eq!(told.wanted()[0].0, "api-new-a");
}

#[test]
fn a_pod_that_stops_while_it_is_ready_is_one_pod_of_its_workload() {
    for (resource, kind) in OWNING {
        let of = |name: &str, status| {
            let mut row = pod("a", name, status, "0");
            row.cells[1] = Cell::Text("1/1".into());
            owned(row, "apps/v1", kind, "api", "api")
        };
        let mut view = owning(resource);
        let pods = vec![of("api-0", "Running"), of("api-1", "Terminating")];
        joined(&mut view, &[], pods);
        let ready = match resource {
            "statefulsets" | "daemonsets" => 2,
            _ => 1,
        };
        row_wanting(&mut view, resource, 2, ready);
        let (health, counts) = standing(&mut view);
        let counts = counts.unwrap();
        assert_eq!(health, "pending", "{resource}");
        assert_eq!((counts.healthy, counts.pending), (1, 1), "{resource}");
    }
}

#[test]
fn a_pod_that_stops_on_a_lost_node_takes_no_ready_pod_of_its_workload_with_it() {
    for (resource, kind) in OWNING {
        let of = |name: &str, status| {
            let mut row = pod("a", name, status, "0");
            row.cells[1] = Cell::Text("1/1".into());
            owned(row, "apps/v1", kind, "api", "api")
        };
        let mut view = owning(resource);
        let pods = vec![
            of("api-0", "Running"),
            of("api-1", "Running"),
            of("api-2", "Terminating"),
        ];
        joined(&mut view, &[], pods);
        row_wanting(&mut view, resource, 3, 2);
        let counts = standing(&mut view).1.unwrap();
        assert_eq!((counts.healthy, counts.pending), (2, 1), "{resource}");
    }
}

#[test]
fn a_short_row_gains_its_second_line_as_the_pod_it_waits_for_comes() {
    let mut view = owning("statefulsets");
    let mut read = revisions(&[]);
    read.settled = false;
    view.join(read);
    ratio_row(&mut view, "api", "0/1");
    let lined = |batch: ListBatch| batch.runs.unwrap().iter().any(|run| run.lined);
    assert!(!lined(view.batch(1, ViewState::Ready, ready()).unwrap()));
    let waits = pod("a", "api-0", "Pending", "0");
    let mut read = revisions(&[]);
    read.settled = false;
    read.pods = Some(Delta::Reset {
        rows: vec![Arc::new(owned(
            waits,
            "apps/v1",
            "StatefulSet",
            "api",
            "api",
        ))],
        columns: Some(pod_columns()),
    });
    view.join(read);
    assert!(lined(view.batch(2, ViewState::Ready, ready()).unwrap()));
}
