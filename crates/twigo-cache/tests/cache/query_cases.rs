//! The query cases (`tests/cases/query-cases.json`), through Rust's query
//! view. A list's CPU and Memory columns are the poller's samples joined to
//! the rows, not cells of the rows' own, and so is a Health column, where a list has pods.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;
use twigo_cache::hub::{Delta, JoinRead};
use twigo_cache::meta::{Meta, Owner};
use twigo_cache::metrics::{Api, Change, Sample, Update};
use twigo_cache::table::{Cell, Column, ColumnKind, Row};
use twigo_cache::view::{QueryView, Spec};
use twigo_ipc::{
    ColumnValues, ErrorCode, ErrorKind, Grouping, Gvr, IpcError, Item, Largest, ListQuery, Parts,
    PodsJoin, RowGroup, Run, Sort, ValueCount, ViewState,
};

const CASES: &str = include_str!("../cases/query-cases.json");

#[derive(Deserialize)]
struct Cases {
    context: String,
    lists: Vec<List>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    name: String,
    #[serde(default)]
    group: String,
    namespaced: bool,
    columns: Vec<twigo_ipc::Column>,
    rows: Vec<CaseRow>,
    #[serde(default)]
    pods: Vec<CasePod>,
    /// The ReplicaSets a list grouped by workload reads, after its rows.
    #[serde(default)]
    replica_sets: Vec<CaseReplicaSet>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct CaseReplicaSet {
    uid: String,
    deployment: String,
    desired: i64,
    ready: i64,
}

#[derive(Deserialize)]
struct CasePod {
    of: String,
    status: String,
}

#[derive(Deserialize)]
struct CaseRow {
    namespace: Option<String>,
    name: String,
    created: Option<jiff::Timestamp>,
    #[serde(default)]
    received: jiff::Timestamp,
    labels: BTreeMap<String, String>,
    #[serde(default)]
    owners: Vec<CaseOwner>,
    cells: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CaseOwner {
    uid: String,
    controller: bool,
    api_version: Option<String>,
    kind: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    query: CaseQuery,
    #[serde(default)]
    refused_in: Vec<String>,
    window: (u32, u32),
    expect: Expect,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct CaseQuery {
    namespaces: Vec<String>,
    label_selector: Option<String>,
    owners: Option<Vec<String>>,
    text: Option<String>,
    name_only: bool,
    columns: Option<BTreeMap<String, bool>>,
    sort: Option<Sort>,
    count_by: Option<String>,
    group_by: Option<Grouping>,
    values: Option<ColumnValues>,
    annotated: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Expect {
    refused: Option<ErrorKind>,
    code: Option<ErrorCode>,
    columns: Option<Vec<String>>,
    total: u32,
    ids: Vec<String>,
    counts: Option<Vec<ValueCount>>,
    groups: Option<Vec<RowGroup>>,
    items: Option<Vec<Item>>,
    runs: Option<Vec<Run>>,
    largest: Option<Largest>,
}

fn is_metric(column: &twigo_ipc::Column) -> bool {
    use twigo_ipc::ColumnKind as Wire;
    matches!(column.kind, Wire::Cpu | Wire::Memory)
}

fn column(column: &twigo_ipc::Column) -> Option<Column> {
    use twigo_ipc::ColumnKind as Wire;
    Some(Column {
        name: column.name.as_str().into(),
        kind: match column.kind {
            Wire::String => ColumnKind::String,
            Wire::Integer => ColumnKind::Integer,
            Wire::Number => ColumnKind::Number,
            Wire::Boolean => ColumnKind::Boolean,
            Wire::Date => ColumnKind::Date,
            Wire::Age => ColumnKind::Age,
            Wire::Other => ColumnKind::Other,
            Wire::Cpu | Wire::Memory | Wire::Health | Wire::Workload => return None,
        },
        format: "".into(),
        priority: column.priority,
        prints_duration: column.prints_duration,
    })
}

/// A row as the Table decoder makes it: Age cells, and JSON's types.
fn row(row: &CaseRow, cells: Vec<&Value>, columns: &[Column], at: usize) -> Row {
    let cells = cells
        .into_iter()
        .zip(columns)
        .map(|(cell, column)| match (column.kind, cell) {
            (ColumnKind::Age, _) => Cell::Age,
            (_, Value::Null) => Cell::Null,
            (_, Value::Bool(value)) => Cell::Bool(*value),
            (ColumnKind::Number, Value::Number(n)) => Cell::Number(n.as_f64().unwrap()),
            (_, Value::Number(n)) => match n.as_i64() {
                Some(value) => Cell::Int(value),
                None => Cell::Number(n.as_f64().unwrap()),
            },
            (_, Value::String(text)) => Cell::Text(text.as_str().into()),
            (_, other) => panic!("no cell is {other}"),
        })
        .collect();
    Row {
        meta: Meta {
            name: row.name.as_str().into(),
            namespace: row.namespace.as_deref().map(Into::into),
            uid: Some(format!("uid-{at}").into()),
            resource_version: "1".into(),
            labels: row
                .labels
                .iter()
                .map(|(key, value)| (key.as_str().into(), value.as_str().into()))
                .collect(),
            owners: row
                .owners
                .iter()
                .map(|owner| {
                    let api_version = owner.api_version.as_deref().unwrap_or("apps/v1");
                    let kind = owner.kind.as_deref().unwrap_or("ReplicaSet");
                    Owner::new(
                        api_version.into(),
                        kind.into(),
                        owner.name.as_deref().unwrap_or(&owner.uid).into(),
                        owner.uid.as_str().into(),
                        owner.controller,
                    )
                })
                .collect(),
            created: row.created.map(|created| created.as_millisecond()),
            received: row.received.as_millisecond(),
            generated: None,
        },
        cells,
    }
}

fn pods(list: &List, refused: &[String]) -> Delta<Row> {
    let columns: Arc<[Column]> = ["Name", "Ready", "Status"]
        .into_iter()
        .map(|name| Column {
            name: name.into(),
            kind: ColumnKind::String,
            format: "".into(),
            priority: 0,
            prints_duration: false,
        })
        .collect();
    let rows = list
        .pods
        .iter()
        .enumerate()
        .filter_map(|(at, pod)| {
            let controller = list
                .rows
                .iter()
                .position(|row| row.name == pod.of)
                .unwrap_or_else(|| panic!("a row named {}", pod.of));
            if list.rows[controller]
                .namespace
                .as_ref()
                .is_some_and(|namespace| refused.contains(namespace))
            {
                return None;
            }
            let mut meta = row(&list.rows[controller], Vec::new(), &[], controller).meta;
            meta.name = format!("pod-{at}").into();
            meta.uid = Some(format!("pod-{at}").into());
            meta.labels = Box::default();
            meta.owners = Box::new([Owner::new(
                "apps/v1".into(),
                "StatefulSet".into(),
                pod.of.as_str().into(),
                format!("uid-{controller}").into(),
                true,
            )]);
            Some(Arc::new(Row {
                meta,
                cells: Box::new([
                    Cell::Text(format!("pod-{at}").into()),
                    Cell::Text(
                        if pod.status == "Running" {
                            "1/1"
                        } else {
                            "0/1"
                        }
                        .into(),
                    ),
                    Cell::Text(pod.status.as_str().into()),
                ]),
            }))
        })
        .collect();
    Delta::Reset {
        rows,
        columns: Some(columns),
    }
}

fn replica_sets(list: &List) -> Delta<Row> {
    let columns: Arc<[Column]> = [
        ("Name", ColumnKind::String),
        ("Desired", ColumnKind::Integer),
        ("Ready", ColumnKind::Integer),
    ]
    .into_iter()
    .map(|(name, kind)| Column {
        name: name.into(),
        kind,
        format: "".into(),
        priority: 0,
        prints_duration: false,
    })
    .collect();
    let rows = list
        .replica_sets
        .iter()
        .map(|replica_set| {
            Arc::new(Row {
                meta: Meta {
                    name: replica_set.uid.as_str().into(),
                    namespace: None,
                    uid: Some(replica_set.uid.as_str().into()),
                    resource_version: "1".into(),
                    labels: Box::default(),
                    owners: Box::new([Owner::new(
                        "apps/v1".into(),
                        "Deployment".into(),
                        replica_set.deployment.as_str().into(),
                        replica_set.deployment.as_str().into(),
                        true,
                    )]),
                    created: None,
                    received: 0,
                    generated: None,
                },
                cells: Box::new([
                    Cell::Text(replica_set.uid.as_str().into()),
                    Cell::Int(replica_set.desired),
                    Cell::Int(replica_set.ready),
                ]),
            })
        })
        .collect();
    Delta::Reset {
        rows,
        columns: Some(columns),
    }
}

#[test]
fn the_query_cases_pass() {
    let cases: Cases = serde_json::from_str(CASES).unwrap();
    let mut failed = Vec::new();
    for list in &cases.lists {
        let columns: Arc<[Column]> = list.columns.iter().filter_map(column).collect();
        let metric_at = |kind: twigo_ipc::ColumnKind| {
            list.columns.iter().position(|column| column.kind == kind)
        };
        let metrics =
            metric_at(twigo_ipc::ColumnKind::Cpu).zip(metric_at(twigo_ipc::ColumnKind::Memory));
        for case in &list.cases {
            let query = ListQuery {
                space: cases.context.clone(),
                gvr: Gvr {
                    group: list.group.clone(),
                    version: "v1".to_owned(),
                    resource: list.name.clone(),
                },
                namespaced: list.namespaced,
                namespaces: case.query.namespaces.clone(),
                label_selector: case.query.label_selector.clone(),
                field_selector: None,
                owners: case.query.owners.clone(),
                text: case.query.text.clone(),
                name_only: case.query.name_only,
                columns: case.query.columns.clone(),
                sort: case.query.sort.clone(),
                count_by: case.query.count_by.clone(),
                group_by: case.query.group_by.clone(),
                values: case.query.values.clone(),
                annotated: case.query.annotated,
            };
            // The hub's upstreams serve only the query's namespaces.
            let rows = list
                .rows
                .iter()
                .enumerate()
                .filter(|(_, row)| {
                    !list.namespaced
                        || query.namespaces.is_empty()
                        || row
                            .namespace
                            .as_ref()
                            .is_some_and(|namespace| query.namespaces.contains(namespace))
                })
                .collect::<Vec<_>>();
            let samples: Vec<Change> = rows
                .iter()
                .filter_map(|(_, case_row)| {
                    let (cpu, memory) = metrics?;
                    Some(Change {
                        namespace: case_row.namespace.as_deref().unwrap_or_default().into(),
                        name: case_row.name.as_str().into(),
                        sample: Some(Arc::new(Sample {
                            sampled: None,
                            cpu: case_row.cells[cpu].as_i64()?,
                            memory: case_row.cells[memory].as_i64()?,
                            containers: Box::default(),
                        })),
                    })
                })
                .collect();
            let rows = rows
                .into_iter()
                .map(|(at, case_row)| {
                    let cells = case_row
                        .cells
                        .iter()
                        .zip(&list.columns)
                        .filter(|(_, column)| !is_metric(column))
                        .map(|(cell, _)| cell)
                        .collect();
                    Arc::new(row(case_row, cells, &columns, at))
                })
                .collect();
            let spec = Spec::new(&cases.context, &query);
            if let Some(kind) = case.expect.refused {
                let error = spec.as_ref().err();
                if error.map(|error| error.kind) != Some(kind)
                    || case
                        .expect
                        .code
                        .is_some_and(|code| error.map(|error| error.code) != Some(code))
                {
                    failed.push(format!(
                        "{}: {}: not refused as {kind:?} {:?}",
                        list.name, case.name, case.expect.code
                    ));
                }
                continue;
            }
            let Ok(spec) = spec else {
                failed.push(format!("{}: {}: refused", list.name, case.name));
                continue;
            };
            let mut view = QueryView::new(spec);
            view.set_api(Api::Served {
                version: "v1beta1",
                pods: true,
                nodes: true,
            });
            view.set_window(case.window.0, case.window.1);
            if !list.pods.is_empty() {
                view.joining();
                view.join(JoinRead {
                    pods: Some(pods(list, &[])),
                    replica_sets: None,
                    state: PodsJoin::Read,
                    status: ViewState::Ready,
                    settled: true,
                });
            }
            view.apply(Delta::Reset {
                rows,
                columns: Some(Arc::clone(&columns)),
            });
            if !list.replica_sets.is_empty() && view.reads_join() {
                view.join(JoinRead {
                    pods: None,
                    replica_sets: Some(replica_sets(list)),
                    state: PodsJoin::Read,
                    status: ViewState::Ready,
                    settled: true,
                });
            }
            if !case.refused_in.is_empty() {
                view.join(JoinRead {
                    pods: Some(pods(list, &case.refused_in)),
                    replica_sets: None,
                    state: PodsJoin::RefusedIn {
                        namespaces: case.refused_in.clone(),
                        error: IpcError::new(ErrorCode::ServerForbidden, "pods is forbidden"),
                    },
                    status: ViewState::Ready,
                    settled: true,
                });
            }
            view.samples(Update {
                changes: samples,
                ..Update::default()
            });
            let whole = Parts {
                count: 1,
                omitted: 0,
                unready: Vec::new(),
            };
            let batch = view.batch(1, ViewState::Ready, whole).unwrap();
            let items = &batch.window.as_ref().unwrap().items;
            let ids: Vec<&str> = items
                .iter()
                .filter_map(|item| match item {
                    Item::Row(id) => Some(id.0.as_str()),
                    Item::Group { .. } | Item::Caption { .. } => None,
                })
                .collect();
            let names: Vec<&str> = batch
                .columns
                .as_ref()
                .unwrap()
                .iter()
                .map(|column| column.name.as_str())
                .collect();
            let expect = &case.expect;
            let wrong = ids != expect.ids
                || batch.total != expect.total
                || expect
                    .columns
                    .as_ref()
                    .is_some_and(|columns| *columns != names)
                || expect.counts.is_some() && batch.counts != expect.counts
                || expect
                    .groups
                    .as_ref()
                    .is_some_and(|groups| *groups != batch.groups)
                || expect.items.as_ref().is_some_and(|wanted| wanted != items)
                || expect.runs.is_some() && batch.runs != expect.runs
                || expect.largest.is_some() && batch.largest != expect.largest;
            if wrong {
                failed.push(format!(
                    "{}: {}: total {}, ids {ids:?}, columns {names:?}, counts {:?}, groups {:?}, items {items:?}, runs {:?}",
                    list.name, case.name, batch.total, batch.counts, batch.groups, batch.runs
                ));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
