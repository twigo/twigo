use twigo_cache::decode::{Decode, DecodeError, Event};
use twigo_cache::table::{Cell, Column, ColumnKind, Row, TableDecoder};
use twigo_kinds::REVISION;

const RECEIVED: jiff::Timestamp = jiff::Timestamp::UNIX_EPOCH;

fn lines(fixture: &str) -> impl Iterator<Item = &[u8]> {
    fixture.lines().map(str::as_bytes)
}

fn names(columns: &[Column]) -> Vec<&str> {
    columns.iter().map(|column| &*column.name).collect()
}

fn upsert(event: Event) -> Row {
    match event {
        Event::Upsert(row) => row,
        other => panic!("expected an upsert, got {other:?}"),
    }
}

#[test]
fn pod_list_keeps_typed_columns_and_metadata() {
    let mut decoder = TableDecoder::new("pods");
    let page = decoder
        .decode_list(include_bytes!("../fixtures/pods-list.json"), RECEIVED)
        .unwrap();

    let columns = decoder.columns().unwrap();
    assert_eq!(
        names(columns),
        [
            "Name",
            "Ready",
            "Status",
            "Restarts",
            "Age",
            "IP",
            "Node",
            "Nominated Node",
            "Readiness Gates"
        ]
    );
    assert_eq!(columns[0].format.as_ref(), "name");
    assert_eq!(columns[4].kind, ColumnKind::Age);
    let priorities: Vec<i32> = columns.iter().map(|column| column.priority).collect();
    assert_eq!(priorities, [0, 0, 0, 0, 0, 1, 1, 1, 1]);

    assert_eq!(page.resource_version.as_ref(), "946");
    assert_eq!(page.continue_token, None);
    assert_eq!(page.items.len(), 2);
    let row = &page.items[0];
    assert_eq!(row.meta.name.as_ref(), "p1");
    assert_eq!(row.meta.namespace.as_deref(), Some("probe"));
    assert_eq!(row.meta.uid.as_deref().map(str::len), Some(36));
    assert_eq!(
        row.meta.labels.as_ref(),
        [("app".into(), "probe".into())] as [(Box<str>, Box<str>); 1]
    );
    assert!(row.meta.created.is_some());
    assert_eq!(row.cells[0], Cell::Text("p1".into()));
    assert_eq!(row.cells[3], Cell::Text("0".into()));
    assert_eq!(row.cells[4], Cell::Age);
}

fn layout(columns: &[Column]) -> Vec<(&str, ColumnKind, i32)> {
    columns
        .iter()
        .map(|column| (&*column.name, column.kind, column.priority))
        .collect()
}

#[test]
fn node_list_keeps_its_status_and_age() {
    use ColumnKind::{Age, String};
    let mut decoder = TableDecoder::new("nodes");
    let page = decoder
        .decode_list(include_bytes!("../fixtures/nodes-list.json"), RECEIVED)
        .unwrap();
    assert_eq!(
        layout(decoder.columns().unwrap()),
        [
            ("Name", String, 0),
            ("Status", String, 0),
            ("Roles", String, 0),
            ("Age", Age, 0),
            ("Version", String, 0),
            ("Internal-IP", String, 1),
            ("External-IP", String, 1),
            ("OS-Image", String, 1),
            ("Kernel-Version", String, 1),
            ("Container-Runtime", String, 1),
        ]
    );
    let statuses: Vec<(&str, &Cell)> = page
        .items
        .iter()
        .map(|row| (&*row.meta.name, &row.cells[1]))
        .collect();
    assert_eq!(
        statuses,
        [
            ("ghost", &Cell::Text("NotReady".into())),
            ("kwok-node-0", &Cell::Text("Ready".into())),
            (
                "kwok-node-1",
                &Cell::Text("Ready,SchedulingDisabled".into())
            ),
            ("twigo-home-control-plane", &Cell::Text("Ready".into())),
        ]
    );
    assert!(page.items.iter().all(|row| row.meta.namespace.is_none()));
}

#[test]
fn deployment_counts_are_sent_as_integers_under_string_columns() {
    use ColumnKind::{Age, String};
    let mut decoder = TableDecoder::new("deployments.apps");
    let page = decoder
        .decode_list(
            include_bytes!("../fixtures/deployments-list.json"),
            RECEIVED,
        )
        .unwrap();
    assert_eq!(
        layout(decoder.columns().unwrap()),
        [
            ("Name", String, 0),
            ("Ready", String, 0),
            ("Up-to-date", String, 0),
            ("Available", String, 0),
            ("Age", Age, 0),
            ("Containers", String, 1),
            ("Images", String, 1),
            ("Selector", String, 1),
        ]
    );
    let web = page
        .items
        .iter()
        .find(|row| &*row.meta.name == "web")
        .unwrap();
    assert_eq!(
        web.cells[..4],
        [
            Cell::Text("web".into()),
            Cell::Text("2/2".into()),
            Cell::Int(2),
            Cell::Int(2),
        ]
    );
}

#[test]
fn event_list_has_no_age_and_its_name_last() {
    use ColumnKind::String;
    let mut decoder = TableDecoder::new("events");
    let page = decoder
        .decode_list(include_bytes!("../fixtures/events-list.json"), RECEIVED)
        .unwrap();
    assert_eq!(
        layout(decoder.columns().unwrap()),
        [
            ("Last Seen", String, 0),
            ("Type", String, 0),
            ("Reason", String, 0),
            ("Object", String, 0),
            ("Subobject", String, 1),
            ("Source", String, 1),
            ("Message", String, 0),
            ("First Seen", String, 1),
            ("Count", String, 1),
            ("Name", String, 1),
        ]
    );
    let warnings: Vec<&Cell> = page
        .items
        .iter()
        .filter(|row| row.cells[1] == Cell::Text("Warning".into()))
        .map(|row| &row.cells[2])
        .collect();
    assert!(warnings.contains(&&Cell::Text("BackOff".into())));
    assert!(warnings.contains(&&Cell::Text("FailedScheduling".into())));
    assert!(
        page.items
            .iter()
            .all(|row| matches!(row.cells[8], Cell::Int(_)))
    );
}

#[test]
fn watch_columns_come_once_per_connection() {
    let fixture = include_str!("../fixtures/pods-watch.jsonl");
    assert!(
        fixture
            .lines()
            .next()
            .unwrap()
            .contains("\"columnDefinitions\":[{")
    );
    assert!(
        fixture
            .lines()
            .skip(1)
            .all(|line| line.contains("\"columnDefinitions\":null"))
    );

    let mut decoder = TableDecoder::new("pods");
    let events: Vec<Event> = lines(fixture)
        .map(|line| decoder.decode_event(line, RECEIVED).unwrap())
        .collect();
    assert_eq!(decoder.columns().unwrap().len(), 9);

    let summary: Vec<(&str, &str)> = events
        .iter()
        .map(|event| match event {
            Event::Upsert(row) => ("upsert", &*row.meta.name),
            Event::Delete(row) => ("delete", &*row.meta.name),
            Event::Bookmark {
                resource_version, ..
            } => ("bookmark", &**resource_version),
            Event::Error(_) => ("error", ""),
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("upsert", "p1"),
            ("upsert", "p3"),
            ("upsert", "p3"),
            ("upsert", "p2"),
            ("upsert", "p2"),
            ("delete", "p2"),
            ("bookmark", "976"),
        ]
    );
}

fn at(seconds: i64) -> jiff::Timestamp {
    jiff::Timestamp::from_second(seconds).unwrap()
}

fn received(events: &[Event]) -> Vec<i64> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Upsert(row) | Event::Delete(row) => Some(row.meta.received),
            Event::Bookmark { .. } | Event::Error(_) => None,
        })
        .collect()
}

#[test]
fn a_row_takes_the_time_its_response_arrived() {
    let mut decoder = TableDecoder::new("pods");
    let page = decoder
        .decode_list(include_bytes!("../fixtures/pods-list.json"), at(10))
        .unwrap();
    assert!(!page.items.is_empty());
    assert!(
        page.items
            .iter()
            .all(|row| row.meta.received == at(10).as_millisecond())
    );

    let fixture = include_str!("../fixtures/pods-watch.jsonl");
    let events: Vec<Event> = lines(fixture)
        .map(|line| decoder.decode_event(line, at(20)).unwrap())
        .collect();
    let times = received(&events);
    assert_eq!(times.len(), 6, "a bookmark brings no row");
    assert!(times.iter().all(|time| *time == at(20).as_millisecond()));

    let raw = include_str!("../fixtures/raw-watch.jsonl");
    let events: Vec<Event> = lines(raw)
        .map(|line| {
            TableDecoder::new("things.example.com")
                .decode_event(line, at(30))
                .unwrap()
        })
        .collect();
    assert!(
        received(&events)
            .iter()
            .all(|time| *time == at(30).as_millisecond())
    );
}

#[test]
fn headless_rows_use_the_columns_already_kept() {
    let fixture = include_str!("../fixtures/pods-watch.jsonl");
    let mut decoder = TableDecoder::new("pods");
    decoder
        .decode_event(lines(fixture).next().unwrap(), RECEIVED)
        .unwrap();
    let columns = decoder.columns().unwrap().clone();

    let headless = lines(fixture).nth(1).unwrap();
    let row = upsert(decoder.decode_event(headless, RECEIVED).unwrap());
    assert_eq!(row.cells.len(), columns.len());

    assert!(matches!(
        TableDecoder::new("pods").decode_event(headless, RECEIVED),
        Err(DecodeError::NoColumns)
    ));
}

#[test]
fn identical_columns_keep_the_same_allocation() {
    let mut decoder = TableDecoder::new("pods");
    decoder
        .decode_list(include_bytes!("../fixtures/pods-list.json"), RECEIVED)
        .unwrap();
    let before = decoder.columns().unwrap().clone();
    let first_event = include_str!("../fixtures/pods-watch.jsonl")
        .lines()
        .next()
        .unwrap();
    decoder
        .decode_event(first_event.as_bytes(), RECEIVED)
        .unwrap();
    assert!(std::sync::Arc::ptr_eq(&before, decoder.columns().unwrap()));
}

#[test]
fn a_bookmark_can_be_the_event_that_carries_the_columns() {
    let mut decoder = TableDecoder::new("pods");
    let event = decoder
        .decode_event(
            include_bytes!("../fixtures/pods-watch-bookmark-first.jsonl").trim_ascii(),
            RECEIVED,
        )
        .unwrap();
    assert_eq!(
        event,
        Event::Bookmark {
            resource_version: "1117".into(),
            initial_events_end: false
        }
    );
    assert_eq!(decoder.columns().unwrap().len(), 9);
}

#[test]
fn a_streaming_list_ends_with_an_annotated_bookmark() {
    let mut decoder = TableDecoder::new("pods");
    let events: Vec<Event> = lines(include_str!("../fixtures/pods-watch-initial-events.jsonl"))
        .map(|line| decoder.decode_event(line, RECEIVED).unwrap())
        .collect();
    assert_eq!(events.len(), 3);
    assert!(matches!(&events[0], Event::Upsert(row) if &*row.meta.name == "p1"));
    assert!(matches!(&events[1], Event::Upsert(row) if &*row.meta.name == "p3"));
    assert_eq!(
        events[2],
        Event::Bookmark {
            resource_version: "1019".into(),
            initial_events_end: true
        }
    );
}

#[test]
fn crd_printer_columns_decode_by_json_type() {
    let mut decoder = TableDecoder::new("widgets.example.com");
    let page = decoder
        .decode_list(include_bytes!("../fixtures/widgets-list.json"), RECEIVED)
        .unwrap();
    let columns = decoder.columns().unwrap();
    let kinds: Vec<ColumnKind> = columns.iter().map(|column| column.kind).collect();
    assert_eq!(
        kinds,
        [
            ColumnKind::String,
            ColumnKind::String,
            ColumnKind::Integer,
            ColumnKind::Number,
            ColumnKind::Boolean,
            ColumnKind::Date,
            ColumnKind::Age,
        ]
    );
    assert_eq!(columns[3].priority, 1);

    let full = page
        .items
        .iter()
        .find(|row| &*row.meta.name == "full")
        .unwrap();
    assert_eq!(
        full.cells.as_ref(),
        [
            Cell::Text("full".into()),
            Cell::Text("large".into()),
            Cell::Int(3),
            Cell::Number(0.5),
            Cell::Bool(true),
            Cell::Text("303d".into()),
            Cell::Age,
        ]
    );
    let empty = page
        .items
        .iter()
        .find(|row| &*row.meta.name == "empty")
        .unwrap();
    assert!(empty.cells[1..6].iter().all(|cell| *cell == Cell::Null));
}

#[test]
fn a_raw_object_falls_back_to_name_and_age() {
    let mut decoder = TableDecoder::new("pods");
    decoder
        .decode_list(include_bytes!("../fixtures/pods-list.json"), RECEIVED)
        .unwrap();
    let row = upsert(
        decoder
            .decode_event(
                include_bytes!("../fixtures/pods-watch-raw-object.jsonl").trim_ascii(),
                RECEIVED,
            )
            .unwrap(),
    );
    assert_eq!(row.meta.name.as_ref(), "p1");
    assert_eq!(row.cells.len(), 9);
    assert_eq!(row.cells[0], Cell::Text("p1".into()));
    assert_eq!(row.cells[4], Cell::Age);
    assert!(row.cells[1..4].iter().all(|cell| *cell == Cell::Null));
}

#[test]
fn a_table_may_spell_its_kind_with_an_escape() {
    let escape = |text: &str| {
        let escaped = text
            .replace(r#""kind":"Table""#, r#""kind":"\u0054able""#)
            .replace(r#""kind": "Table""#, r#""kind": "\u0054able""#);
        assert_ne!(escaped, text);
        escaped
    };
    let mut decoder = TableDecoder::new("pods");
    let page = decoder
        .decode_list(
            escape(include_str!("../fixtures/pods-list.json")).as_bytes(),
            RECEIVED,
        )
        .unwrap();
    assert!(!page.items.is_empty());
    let line = include_str!("../fixtures/pods-watch.jsonl")
        .lines()
        .next()
        .unwrap();
    assert!(
        decoder
            .decode_event(escape(line).as_bytes(), RECEIVED)
            .is_ok()
    );
}

#[test]
fn a_raw_object_may_have_a_field_named_as_a_tables() {
    let mut decoder = TableDecoder::new("grids.example.com");
    let line = br#"{"type":"ADDED","object":{"kind":"Grid","rows":5,"columnDefinitions":"none","metadata":{"name":"g","uid":"u","resourceVersion":"7"}}}"#;
    let row = upsert(decoder.decode_event(line, RECEIVED).unwrap());
    assert_eq!(&*row.meta.name, "g");
}

#[test]
fn a_status_in_a_watch_is_an_error_event() {
    let mut decoder = TableDecoder::new("pods");
    let line = br#"{"type":"ERROR","object":{"kind":"Status","status":"Failure","reason":"Expired","code":410,"message":"too old"}}"#;
    assert!(matches!(
        decoder.decode_event(line, RECEIVED).unwrap(),
        Event::Error(_)
    ));
}

#[test]
fn a_table_with_a_row_it_cannot_read_is_an_error() {
    let mut decoder = TableDecoder::new("pods");
    let line = br#"{"type":"MODIFIED","object":{"kind":"Table","rows":[{"cells":5}]}}"#;
    assert!(decoder.decode_event(line, RECEIVED).is_err());
}

#[test]
fn a_server_without_table_gets_metadata_columns() {
    let mut decoder = TableDecoder::new("things.example.com");
    let page = decoder
        .decode_list(include_bytes!("../fixtures/raw-list.json"), RECEIVED)
        .unwrap();
    assert_eq!(names(decoder.columns().unwrap()), ["Name", "Age"]);
    assert_eq!(page.resource_version.as_ref(), "7");
    assert_eq!(page.items.len(), 2);
    assert_eq!(
        page.items[0].cells.as_ref(),
        [Cell::Text("t1".into()), Cell::Age]
    );

    let events: Vec<Event> = lines(include_str!("../fixtures/raw-watch.jsonl"))
        .map(|line| decoder.decode_event(line, RECEIVED).unwrap())
        .collect();
    assert!(matches!(&events[0], Event::Upsert(row) if &*row.meta.resource_version == "8"));
    assert_eq!(
        events[1],
        Event::Bookmark {
            resource_version: "9".into(),
            initial_events_end: false
        }
    );
}

#[test]
fn server_columns_replace_the_metadata_fallback() {
    let mut decoder = TableDecoder::new("things.example.com");
    decoder
        .decode_event(
            lines(include_str!("../fixtures/raw-watch.jsonl"))
                .next()
                .unwrap(),
            RECEIVED,
        )
        .unwrap();
    assert_eq!(decoder.columns().unwrap().len(), 2);
    decoder
        .decode_list(include_bytes!("../fixtures/pods-list.json"), RECEIVED)
        .unwrap();
    assert_eq!(decoder.columns().unwrap().len(), 9);
}

#[test]
fn headless_rows_after_raw_objects_need_a_reconnect() {
    let mut decoder = TableDecoder::new("things.example.com");
    decoder
        .decode_event(
            lines(include_str!("../fixtures/raw-watch.jsonl"))
                .next()
                .unwrap(),
            RECEIVED,
        )
        .unwrap();
    let headless = lines(include_str!("../fixtures/pods-watch.jsonl"))
        .nth(1)
        .unwrap();
    assert!(matches!(
        decoder.decode_event(headless, RECEIVED),
        Err(DecodeError::NoColumns)
    ));
}

#[test]
fn component_statuses_have_no_uid() {
    let page = TableDecoder::new("componentstatuses")
        .decode_list(
            include_bytes!("../fixtures/componentstatuses-list.json"),
            RECEIVED,
        )
        .unwrap();
    assert_eq!(page.items.len(), 3);
    assert!(page.items.iter().all(|row| row.meta.uid.is_none()));
}

#[test]
fn an_empty_table_may_send_null() {
    let mut decoder = TableDecoder::new("pods.metrics.k8s.io");
    let page = decoder
        .decode_list(include_bytes!("../fixtures/metrics-empty.json"), RECEIVED)
        .unwrap();
    assert!(page.items.is_empty());
    assert!(decoder.columns().is_none());
}

fn table(columns: &str, rows: &str) -> String {
    format!(
        r#"{{"kind":"Table","apiVersion":"meta.k8s.io/v1","metadata":{{"resourceVersion":"1"}},"columnDefinitions":{columns},"rows":{rows}}}"#
    )
}

const OBJECT: &str = r#"{"kind":"PartialObjectMetadata","apiVersion":"meta.k8s.io/v1","metadata":{"name":"w","uid":"u","resourceVersion":"1"}}"#;

#[test]
fn an_integral_number_stays_a_number() {
    let body = table(
        r#"[{"name":"Name","type":"string","format":"name"},{"name":"Ratio","type":"number"}]"#,
        &format!(r#"[{{"cells":["w",1],"object":{OBJECT}}}]"#),
    );
    let page = TableDecoder::new("widgets.example.com")
        .decode_list(body.as_bytes(), RECEIVED)
        .unwrap();
    assert_eq!(page.items[0].cells[1], Cell::Number(1.0));
}

#[test]
fn an_age_column_is_found_under_any_capitalisation() {
    let body = table(
        r#"[{"name":"Name","type":"string","format":"name"},{"name":"AGE","type":"date","description":"Provider age"}]"#,
        &format!(r#"[{{"cells":["w","5m"],"object":{OBJECT}}}]"#),
    );
    let mut decoder = TableDecoder::new("widgets.example.com");
    let page = decoder.decode_list(body.as_bytes(), RECEIVED).unwrap();
    assert_eq!(decoder.columns().unwrap()[1].kind, ColumnKind::Age);
    assert_eq!(page.items[0].cells[1], Cell::Age);
}

#[test]
fn cell_and_row_counts_are_checked() {
    let columns =
        r#"[{"name":"Name","type":"string","format":"name"},{"name":"Ready","type":"string"}]"#;
    let short = table(
        columns,
        &format!(r#"[{{"cells":["w"],"object":{OBJECT}}}]"#),
    );
    assert!(matches!(
        TableDecoder::new("widgets.example.com").decode_list(short.as_bytes(), RECEIVED),
        Err(DecodeError::CellCount {
            expected: 2,
            found: 1
        })
    ));

    let rows = format!(
        r#"[{{"cells":["a","1/1"],"object":{OBJECT}}},{{"cells":["b","1/1"],"object":{OBJECT}}}]"#
    );
    let event = format!(r#"{{"type":"ADDED","object":{}}}"#, table(columns, &rows));
    assert!(matches!(
        TableDecoder::new("widgets.example.com").decode_event(event.as_bytes(), RECEIVED),
        Err(DecodeError::RowCount(2))
    ));
}

#[test]
fn a_bookmark_needs_a_resource_version() {
    let event = r#"{"type":"BOOKMARK","object":{"kind":"Thing","apiVersion":"example.com/v1","metadata":{}}}"#;
    assert!(matches!(
        TableDecoder::new("things.example.com").decode_event(event.as_bytes(), RECEIVED),
        Err(DecodeError::Missing("metadata.resourceVersion"))
    ));
}

#[test]
fn an_error_event_carries_the_status() {
    let event = TableDecoder::new("pods")
        .decode_event(
            include_bytes!("../fixtures/watch-gone.jsonl").trim_ascii(),
            RECEIVED,
        )
        .unwrap();
    let Event::Error(status) = event else {
        panic!("expected an error event, got {event:?}");
    };
    assert_eq!(status.code, 410);
    assert_eq!(status.reason.as_ref(), "Expired");
}

fn printing(resource: &str, fixture: &[u8]) -> Vec<String> {
    let mut decoder = TableDecoder::new(resource);
    decoder.decode_list(fixture, RECEIVED).unwrap();
    decoder
        .columns()
        .unwrap()
        .iter()
        .filter(|column| column.prints_duration)
        .map(|column| column.name.to_string())
        .collect()
}

#[test]
fn the_columns_that_print_a_duration_are_known_by_their_resource() {
    let pods = include_bytes!("../fixtures/pods-list.json");
    let events = include_bytes!("../fixtures/events-list.json");
    let cronjobs = include_bytes!("../fixtures/cronjobs-list.json");
    assert_eq!(printing("pods", pods), ["Restarts"]);
    assert_eq!(printing("cronjobs.batch", cronjobs), ["Last Schedule"]);
    assert_eq!(printing("events", events), ["Last Seen", "First Seen"]);
    assert_eq!(
        printing("events.events.k8s.io", events),
        ["Last Seen", "First Seen"]
    );
    assert_eq!(
        printing(
            "widgets.example.com",
            include_bytes!("../fixtures/widgets-list.json")
        ),
        ["Since"],
        "a date column of any resource, but its Age"
    );
    assert_eq!(printing("pods.example.com", pods), Vec::<String>::new());
    assert_eq!(printing("events.example.com", events), Vec::<String>::new());
}

fn replica_sets_table() -> Vec<u8> {
    let row = |name: &str, annotations: serde_json::Value| {
        serde_json::json!({
            "cells": [name, 3, 3, 3, "1h"],
            "object": { "metadata": { "name": name, "uid": name, "annotations": annotations } },
        })
    };
    serde_json::to_vec(&serde_json::json!({
        "kind": "Table",
        "apiVersion": "meta.k8s.io/v1",
        "metadata": { "resourceVersion": "10" },
        "columnDefinitions": [
            { "name": "Name", "type": "string", "format": "name" },
            { "name": "Desired", "type": "integer" },
            { "name": "Current", "type": "integer" },
            { "name": "Ready", "type": "integer" },
            { "name": "Age", "type": "string", "description": "CreationTimestamp is a timestamp" },
        ],
        "rows": [
            row("api-7f9c8d6b5", serde_json::json!({ "deployment.kubernetes.io/revision": "4" })),
            row("api-bare", serde_json::json!({ "note": "no revision" })),
        ],
    }))
    .unwrap()
}

#[test]
fn a_numbered_kind_s_row_has_its_revision_in_the_column_named_for_the_annotation() {
    let mut decoder = TableDecoder::new("replicasets.apps").numbered(true);
    let page = decoder
        .decode_list(&replica_sets_table(), RECEIVED)
        .unwrap();
    let columns = decoder.columns().unwrap();
    let at = columns
        .iter()
        .position(|column| &*column.name == REVISION)
        .unwrap();
    assert_eq!(columns[at].kind, ColumnKind::Annotation);
    assert_eq!(
        page.items
            .iter()
            .map(|row| (row.cells.len(), row.cells.get(at).cloned()))
            .collect::<Vec<_>>(),
        [
            (columns.len(), Some(Cell::Text("4".into()))),
            (columns.len(), Some(Cell::Null)),
        ]
    );
    let line = serde_json::json!({
        "type": "MODIFIED",
        "object": {
            "kind": "Table",
            "apiVersion": "meta.k8s.io/v1",
            "metadata": {},
            "rows": [{
                "cells": ["api-7f9c8d6b5", 3, 3, 2, "1h"],
                "object": {
                    "metadata": {
                        "name": "api-7f9c8d6b5",
                        "uid": "u",
                        "annotations": { "deployment.kubernetes.io/revision": "5" },
                    },
                },
            }],
        },
    })
    .to_string();
    let row = upsert(decoder.decode_event(line.as_bytes(), RECEIVED).unwrap());
    assert_eq!(row.cells.get(at), Some(&Cell::Text("5".into())));
}

#[test]
fn a_numbered_kind_a_server_without_table_sends_has_its_revision_too() {
    let mut decoder = TableDecoder::new("replicasets.apps").numbered(true);
    let list = serde_json::to_vec(&serde_json::json!({
        "kind": "ReplicaSetList",
        "apiVersion": "apps/v1",
        "metadata": { "resourceVersion": "10" },
        "items": [{
            "metadata": {
                "name": "api-7f9c8d6b5",
                "uid": "u",
                "annotations": { "deployment.kubernetes.io/revision": "4" },
            },
        }],
    }))
    .unwrap();
    let page = decoder.decode_list(&list, RECEIVED).unwrap();
    assert_eq!(
        page.items[0].cells.as_ref(),
        [
            Cell::Text("api-7f9c8d6b5".into()),
            Cell::Age,
            Cell::Text("4".into())
        ]
    );
}

#[test]
fn a_decoder_not_told_its_kind_is_numbered_keeps_no_cell_more_than_the_columns() {
    for resource in ["deployments.apps", "pods", "replicasets.apps"] {
        let mut decoder = TableDecoder::new(resource);
        let page = decoder
            .decode_list(&replica_sets_table(), RECEIVED)
            .unwrap();
        let columns = decoder.columns().unwrap().len();
        assert!(
            page.items.iter().all(|row| row.cells.len() == columns),
            "{resource} keeps a cell"
        );
    }
}
