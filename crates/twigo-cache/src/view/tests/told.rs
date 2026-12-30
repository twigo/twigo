//! The health that an extension's rule tells, of a kind the core has no rule for.

use std::sync::Arc;

use twigo_extension::{HealthRule, testing};
use twigo_ipc::{Gvr, HealthUnread, ListBatch, ListQuery, ViewState};

use super::*;
use crate::owners::Owners;
use crate::store::RowKey;
use crate::view::Judge;

const BY_PHASE: &str = "cells.Ready == 'True' ? 'healthy' : cells.Phase";

fn rule_of(rule: &str) -> Arc<HealthRule> {
    let kinds = format!(
        "- group: example.com\n  kind: Widget\n  resource: widgets\n  versions: [v1]\n  health: >-\n    ${{{rule}}}"
    );
    let extension = testing::extension("widgets", "Widgets", &kinds);
    extension.kinds[0].health.clone().expect("a rule")
}

fn widgets() -> ListQuery {
    ListQuery {
        gvr: Gvr {
            group: "example.com".to_owned(),
            version: "v1".to_owned(),
            resource: "widgets".to_owned(),
        },
        ..query()
    }
}

fn widget(name: &str, ready: &str, phase: &str) -> Row {
    let mut row = pod("a", name, "", "");
    row.cells = Box::new([
        Cell::Text(name.into()),
        Cell::Text(ready.into()),
        Cell::Text(phase.into()),
        Cell::Int(2),
        Cell::Text("5m".into()),
        Cell::Age,
    ]);
    row
}

fn listed(rule: Option<Arc<HealthRule>>, rows: &[Row]) -> QueryView {
    let mut view = QueryView::new(Spec::new("kind-test", &widgets()).unwrap());
    view.told_by(rule);
    reset(&mut view, rows);
    view.set_window(0, 100);
    view
}

fn columns() -> Arc<[Column]> {
    Arc::new([
        column("Name", ColumnKind::String, 0),
        column("Ready", ColumnKind::String, 0),
        column("Phase", ColumnKind::String, 1),
        column("Replicas", ColumnKind::Integer, 0),
        printing("Seen"),
        column("Age", ColumnKind::Age, 0),
    ])
}

fn reset(view: &mut QueryView, rows: &[Row]) {
    view.apply(Delta::Reset {
        rows: rows.iter().cloned().map(Arc::new).collect(),
        columns: Some(columns()),
    });
}

fn batch(view: &mut QueryView) -> Option<ListBatch> {
    view.batch(1, ViewState::Ready, ready())
}

fn healths(view: &mut QueryView) -> Option<Vec<(String, String)>> {
    let listed = view.listed(ViewState::Ready, ready());
    let at = |wanted: &str| {
        listed
            .columns
            .iter()
            .position(|column| column.name == wanted)
    };
    let (name, health) = (at("Name")?, at("Health")?);
    let text = |cell: &ipc::Cell| match cell {
        ipc::Cell::Text(text) => text.clone(),
        _ => String::new(),
    };
    Some(
        listed
            .rows
            .iter()
            .map(|row| (text(&row.cells[name]), text(&row.cells[health])))
            .collect(),
    )
}

fn said(healths: &[(&str, &str)]) -> Option<Vec<(String, String)>> {
    Some(
        healths
            .iter()
            .map(|&(name, health)| (name.to_owned(), health.to_owned()))
            .collect(),
    )
}

fn unread(rows: u32, message: &str) -> Option<HealthUnread> {
    Some(HealthUnread {
        rows,
        extension: "Widgets".to_owned(),
        message: message.to_owned(),
    })
}

#[test]
fn a_list_counts_and_keeps_rows_by_the_rule_and_sorts_by_the_server_s_column_named_health() {
    let listed = |keep: Option<&str>, sort: Option<ipc::Sort>| {
        let query = ListQuery {
            count_by: Some("Health".to_owned()),
            values: keep.map(|health| ColumnValues {
                column: "Health".to_owned(),
                values: vec![health.to_owned()],
            }),
            sort,
            ..widgets()
        };
        let mut view = QueryView::new(Spec::new("kind-test", &query).unwrap());
        view.told_by(Some(rule_of(
            "cells.Health == 'A' ? 'healthy' : cells.Health == 'B' ? 'failing' : 'pending'",
        )));
        let rows = [("a", "A"), ("b", "B"), ("c", "C")].map(|(name, health)| {
            let mut row = pod("a", name, "", "");
            row.cells = Box::new([Cell::Text(name.into()), Cell::Text(health.into())]);
            Arc::new(row)
        });
        view.apply(Delta::Reset {
            rows: rows.into(),
            columns: Some(Arc::new([
                column("Name", ColumnKind::String, 0),
                column("Health", ColumnKind::String, 0),
            ])),
        });
        view.set_window(0, 100);
        let batch = batch(&mut view).unwrap();
        let counts: Vec<_> = batch
            .counts
            .iter()
            .flatten()
            .map(|count| (count.value.clone(), count.count))
            .collect();
        (ids(&batch).join(" "), counts)
    };
    let counts = ["failing", "healthy", "pending"].map(|health| (health.to_owned(), 1));
    let sort = |descending| {
        Some(ipc::Sort {
            column: "Health".to_owned(),
            descending,
        })
    };
    for (keep, sort, rows) in [
        (None, None, "kind-test/a/b kind-test/a/c kind-test/a/a"),
        (Some("failing"), None, "kind-test/a/b"),
        (
            None,
            sort(false),
            "kind-test/a/a kind-test/a/b kind-test/a/c",
        ),
        (
            None,
            sort(true),
            "kind-test/a/c kind-test/a/b kind-test/a/a",
        ),
    ] {
        assert_eq!(listed(keep, sort), (rows.to_owned(), counts.to_vec()));
    }
}

#[test]
fn a_rule_that_comes_changes_and_goes_brings_and_takes_the_health_column() {
    let mut view = listed(
        None,
        &[widget("a", "True", ""), widget("b", "False", "pending")],
    );
    batch(&mut view).unwrap();
    assert_eq!(healths(&mut view), None);

    let by_phase = rule_of(BY_PHASE);
    view.told_by(Some(Arc::clone(&by_phase)));
    assert!(batch(&mut view).unwrap().columns.is_some());
    assert_eq!(
        healths(&mut view),
        said(&[("b", "pending"), ("a", "healthy")]),
        "worst first"
    );
    take_inserts();
    view.told_by(Some(by_phase));
    assert_eq!((take_inserts(), batch(&mut view)), (0, None));

    view.told_by(Some(rule_of("'finished'")));
    assert_eq!(batch(&mut view).unwrap().upserts.len(), 2);
    assert_eq!(
        healths(&mut view),
        said(&[("a", "finished"), ("b", "finished")])
    );

    view.told_by(None);
    assert!(batch(&mut view).unwrap().columns.is_some());
    assert_eq!(healths(&mut view), None);
}

#[test]
fn a_rule_sees_every_cell_the_server_prints_but_the_ages_an_empty_one_as_null() {
    let rule = "cells.size() == 4 && cells.Name == 'a' && cells.Ready == 'True' \
                && cells.Phase == null && cells.Replicas == 2 ? 'healthy' : 'failing'";
    let mut view = listed(Some(rule_of(rule)), &[widget("a", "True", "")]);
    assert_eq!(healths(&mut view), said(&[("a", "healthy")]));
}

#[test]
fn the_rows_a_rule_fails_on_have_no_health_and_the_list_says_how_many_until_it_tells_them() {
    let mut rows = [
        widget("a", "True", ""),
        widget("b", "False", "odd"),
        widget("c", "False", "odder"),
    ];
    let mut view = listed(Some(rule_of(BY_PHASE)), &rows);
    let first = r#""odd" is not failing, pending, healthy or finished"#;
    assert_eq!(batch(&mut view).unwrap().health_unread, unread(2, first));
    assert_eq!(
        healths(&mut view),
        said(&[("a", "healthy"), ("b", ""), ("c", "")])
    );

    let filtered = ListQuery {
        text: Some("c".to_owned()),
        ..widgets()
    };
    assert!(view.reshape(1, shape_of(1, &filtered)));
    reset(&mut view, &rows);
    let second = r#""odder" is not failing, pending, healthy or finished"#;
    assert_eq!(batch(&mut view).unwrap().health_unread, unread(1, second));
    assert!(view.reshape(2, shape_of(2, &widgets())));
    reset(&mut view, &rows);
    assert_eq!(batch(&mut view).unwrap().health_unread, unread(2, first));

    rows[1] = widget("b", "True", "");
    view.apply(Delta::Changed {
        upserted: vec![Arc::new(rows[1].clone())],
        removed: Vec::new(),
    });
    assert_eq!(batch(&mut view).unwrap().health_unread, unread(1, first));

    view.apply(Delta::Changed {
        upserted: Vec::new(),
        removed: vec![RowKey::of(&rows[2].meta)],
    });
    assert_eq!(
        batch(&mut view).unwrap().health_unread,
        Some(HealthUnread::default())
    );
    assert_eq!(batch(&mut view), None);
}

#[test]
fn a_rule_that_runs_out_of_its_budget_is_asked_of_no_further_row_until_it_changes() {
    let rule =
        "cells.Phase == 'slow' && lists.range(1000000).all(i, i >= 0) ? 'failing' : 'healthy'";
    let rows = [
        widget("a", "True", "quick"),
        widget("b", "False", "slow"),
        widget("c", "True", "quick"),
    ];
    let mut view = listed(Some(rule_of(rule)), &rows);
    let said_of = batch(&mut view).unwrap().health_unread.unwrap();
    assert_eq!(said_of.rows, 2, "{said_of:?}");
    assert!(
        said_of
            .message
            .ends_with("Twigo asks no further row until the extension changes"),
        "{}",
        said_of.message
    );
    assert_eq!(
        healths(&mut view),
        said(&[("a", "healthy"), ("b", ""), ("c", "")])
    );

    view.apply(Delta::Changed {
        upserted: vec![Arc::new(widget("c", "True", "quicker"))],
        removed: Vec::new(),
    });
    batch(&mut view);
    assert_eq!(
        healths(&mut view),
        said(&[("a", "healthy"), ("b", ""), ("c", "")])
    );

    view.told_by(Some(rule_of("'healthy'")));
    assert_eq!(
        batch(&mut view).unwrap().health_unread,
        Some(HealthUnread::default())
    );
    assert_eq!(
        healths(&mut view),
        said(&[("a", "healthy"), ("b", "healthy"), ("c", "healthy")])
    );
}

#[test]
fn a_kind_the_core_has_a_rule_for_and_a_list_that_joins_pods_take_no_extensions_rule() {
    let finished = || Some(rule_of("'finished'"));
    let mut pods = Rig::new(&query());
    pods.view.told_by(finished());
    pods.store.upsert(pod("a", "p", "Running", "0"));
    pods.flush();
    assert_eq!(healths(&mut pods.view), said(&[("p", "healthy")]));
    let mut view = QueryView::new(Spec::new("kind-test", &query()).unwrap());
    view.told_by(finished());
    view.apply(Delta::Reset {
        rows: vec![Arc::new(pod("a", "p", "Running", "0"))],
        columns: Some(pod_columns()),
    });
    view.set_window(0, 100);
    assert_eq!(healths(&mut view), said(&[("p", "healthy")]));

    let jobs = ListQuery {
        gvr: Gvr {
            group: "batch".to_owned(),
            version: "v1".to_owned(),
            resource: "jobs".to_owned(),
        },
        ..query()
    };
    let mut view = QueryView::new(Spec::new("kind-test", &jobs).unwrap());
    view.told_by(finished());
    view.joining();
    view.apply(Delta::Reset {
        rows: vec![Arc::new(pod("a", "job", "", ""))],
        columns: Some(pod_columns()),
    });
    view.set_window(0, 100);
    assert_eq!(healths(&mut view), said(&[("job", "healthy")]));
}

#[test]
fn a_judge_asks_an_extension_s_rule_once_of_a_row_until_the_row_or_the_rule_changes() {
    let rule = rule_of(BY_PHASE);
    let mut judge = Judge::new("example.com", "widgets", Some(Arc::clone(&rule))).unwrap();
    let owners = Owners::default();
    let columns = columns();
    let row = Arc::new(widget("a", "True", ""));
    for _ in 0..3 {
        judge.told_by(Some(Arc::clone(&rule)));
        judge.follow(Some(Arc::clone(&columns)), None);
        assert_eq!(judge.of(&row, &owners), (Some(RowHealth::Healthy), None));
    }
    assert_eq!(judge.evaluations(), 1);

    let changed = Arc::new(widget("a", "False", "pending"));
    assert_eq!(judge.of(&changed, &owners).0, Some(RowHealth::Pending));
    assert_eq!(judge.evaluations(), 2);

    judge.retain(|_| false);
    judge.of(&changed, &owners);
    assert_eq!(judge.evaluations(), 3);

    judge.told_by(Some(rule_of("'finished'")));
    assert_eq!(judge.of(&changed, &owners).0, Some(RowHealth::Finished));
    assert_eq!(judge.evaluations(), 1);
}

#[test]
fn a_judge_s_rule_that_runs_out_of_its_budget_is_asked_of_no_further_row() {
    let slow =
        "cells.Phase == 'slow' && lists.range(1000000).all(i, i >= 0) ? 'failing' : 'healthy'";
    let mut judge = Judge::new("example.com", "widgets", Some(rule_of(slow))).unwrap();
    judge.follow(Some(columns()), None);
    let owners = Owners::default();
    let quick = Arc::new(widget("a", "True", "quick"));
    let out = Arc::new(widget("b", "False", "slow"));
    let after = Arc::new(widget("c", "True", "quick"));
    assert_eq!(judge.of(&quick, &owners).0, Some(RowHealth::Healthy));
    assert_eq!(judge.of(&out, &owners).0, None);
    assert_eq!(judge.of(&after, &owners).0, None);
    assert_eq!(judge.evaluations(), 2);
}
