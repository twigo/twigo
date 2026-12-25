use std::sync::Arc;

use futures::FutureExt;
use twigo_ipc::{Grouping, ItemKind, ListBatch, ListQuery, PodsJoin, ViewState, Why};
use twigo_kinds::REVISION;

use super::workloads::{of_replica_set, of_stateful_set, owned, replica_set};
use super::*;
use crate::hub::{Delta, JoinRead};
use crate::reasons::At;
use crate::reasons::testing::Told;

fn annotated() -> ListQuery {
    ListQuery {
        annotated: true,
        ..query()
    }
}

fn failing(restarts: u32) -> At {
    At::Failing { restarts }
}

fn waiting() -> At {
    At::Waiting {
        resource_version: "1".into(),
    }
}

fn asked(told: &Told, wanted: &[(&str, At)]) {
    let wanted: Vec<(String, At)> = wanted
        .iter()
        .map(|(name, at)| ((*name).to_owned(), at.clone()))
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
    asked(&told, &[("crash", failing(2)), ("late", waiting())]);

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
            ("api-new-a", failing(0)),
            ("etcd-cp1", failing(0)),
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
    asked(&told, &[("api-new-a", failing(0))]);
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
    asked(&told, &[("api-y-a", failing(0))]);
    rig.view.join(revisions(&[("api-x", "3"), ("api-y", "2")]));
    let batch = rig.view.batch(1, ViewState::Ready, ready()).unwrap();
    let workload = batch.groups[0].workload.as_ref().unwrap();
    assert_eq!(workload.row.why, why(Some("OOMKilled"), None));
    asked(&told, &[("api-x-a", failing(0))]);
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
    asked(&told, &[("api-new-a", failing(0))]);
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
