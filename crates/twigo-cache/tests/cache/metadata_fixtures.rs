use twigo_cache::decode::{Decode, Event};
use twigo_cache::meta::MetaDecoder;

const RECEIVED: jiff::Timestamp = jiff::Timestamp::UNIX_EPOCH;

fn events(fixture: &str) -> Vec<Event> {
    let mut decoder = MetaDecoder::new("namespaces");
    fixture
        .lines()
        .map(|line| decoder.decode_event(line.as_bytes(), RECEIVED).unwrap())
        .collect()
}

fn summary(events: &[Event]) -> Vec<(&'static str, String)> {
    events
        .iter()
        .map(|event| match event {
            Event::Upsert(row) => ("upsert", row.meta.name.to_string()),
            Event::Delete(row) => ("delete", row.meta.name.to_string()),
            Event::Bookmark {
                resource_version,
                initial_events_end,
            } => (
                if *initial_events_end {
                    "end"
                } else {
                    "bookmark"
                },
                resource_version.to_string(),
            ),
            Event::Error(status) => ("error", status.code.to_string()),
        })
        .collect()
}

#[test]
fn a_metadata_list_keeps_meta_lite_and_no_cells() {
    let page = MetaDecoder::new("namespaces")
        .decode_list(
            include_bytes!("../fixtures/namespaces-metadata-list.json"),
            RECEIVED,
        )
        .unwrap();
    assert_eq!(page.resource_version.as_ref(), "922");
    assert_eq!(page.continue_token, None);
    let names: Vec<&str> = page.items.iter().map(|row| &*row.meta.name).collect();
    assert_eq!(
        names,
        [
            "default",
            "kube-node-lease",
            "kube-public",
            "kube-system",
            "local-path-storage",
            "probe"
        ]
    );
    let probe = &page.items[5];
    assert!(probe.cells.is_empty());
    assert_eq!(probe.meta.namespace, None);
    assert_eq!(probe.meta.uid.as_deref().map(str::len), Some(36));
    assert_eq!(
        probe.meta.labels.as_ref(),
        [("kubernetes.io/metadata.name".into(), "probe".into())] as [(Box<str>, Box<str>); 1]
    );
    assert!(probe.meta.created.is_some());
}

#[test]
fn a_streaming_list_of_metadata_ends_with_its_bookmark() {
    let events = events(include_str!(
        "../fixtures/namespaces-metadata-initial-events.jsonl"
    ));
    assert_eq!(
        summary(&events),
        [
            ("upsert", "default".to_owned()),
            ("upsert", "kube-node-lease".to_owned()),
            ("upsert", "kube-public".to_owned()),
            ("upsert", "kube-system".to_owned()),
            ("upsert", "local-path-storage".to_owned()),
            ("upsert", "probe".to_owned()),
            ("end", "922".to_owned()),
            ("upsert", "probe-gone".to_owned()),
            ("upsert", "probe".to_owned()),
            ("upsert", "probe-gone".to_owned()),
            ("bookmark", "929".to_owned()),
            ("bookmark", "929".to_owned()),
        ]
    );
}

#[test]
fn a_metadata_watch_carries_each_change() {
    let events = events(include_str!("../fixtures/namespaces-metadata-watch.jsonl"));
    assert_eq!(
        summary(&events),
        [
            ("upsert", "probe-gone".to_owned()),
            ("upsert", "probe".to_owned()),
            ("upsert", "probe-gone".to_owned()),
            ("bookmark", "929".to_owned()),
            ("bookmark", "929".to_owned()),
        ]
    );
    let Event::Upsert(labelled) = &events[1] else {
        unreachable!()
    };
    assert_eq!(&*labelled.meta.resource_version, "927");
    assert!(
        labelled
            .meta
            .labels
            .iter()
            .any(|(key, value)| &**key == "touched" && &**value == "yes")
    );
}

#[test]
fn pods_say_where_the_cluster_generated_their_names() {
    let page = MetaDecoder::new("pods")
        .decode_list(
            include_bytes!("../fixtures/pods-metadata-controllers.json"),
            RECEIVED,
        )
        .unwrap();
    let generated: Vec<(&str, Option<u32>)> = page
        .items
        .iter()
        .map(|row| (&*row.meta.name, row.meta.generated))
        .collect();
    assert_eq!(
        generated,
        [
            ("agent-dmqxq", Some(6)),
            ("agent-sdrpn", Some(6)),
            ("api-69ffc99665-v7hhw", Some(4)),
            ("db-0", None),
        ]
    );
}

#[test]
fn a_metadata_row_takes_the_time_its_response_arrived() {
    let at = jiff::Timestamp::from_second(10).unwrap();
    let page = MetaDecoder::new("namespaces")
        .decode_list(
            include_bytes!("../fixtures/namespaces-metadata-list.json"),
            at,
        )
        .unwrap();
    assert!(
        page.items
            .iter()
            .all(|row| row.meta.received == at.as_millisecond())
    );
}

fn revisions_list() -> Vec<u8> {
    let item = |name: &str, annotations: serde_json::Value| {
        serde_json::json!({
            "metadata": { "name": name, "uid": name, "annotations": annotations },
        })
    };
    serde_json::to_vec(&serde_json::json!({
        "kind": "PartialObjectMetadataList",
        "apiVersion": "meta.k8s.io/v1",
        "metadata": { "resourceVersion": "10" },
        "items": [
            item("api-7f9c8d6b5", serde_json::json!({
                "deployment.kubernetes.io/revision": "4",
                "deployment.kubernetes.io/desired-replicas": "5",
            })),
            item("api-bare", serde_json::json!({ "note": "no revision" })),
            item("api-plain", serde_json::Value::Null),
        ],
    }))
    .unwrap()
}

fn cells(page: &twigo_cache::decode::Page) -> Vec<Vec<twigo_cache::table::Cell>> {
    page.items.iter().map(|row| row.cells.to_vec()).collect()
}

#[test]
fn a_replica_set_s_metadata_row_keeps_its_revision_as_its_one_cell() {
    use twigo_cache::table::Cell;
    let page = MetaDecoder::new("replicasets.apps")
        .decode_list(&revisions_list(), RECEIVED)
        .unwrap();
    assert_eq!(cells(&page), [vec![Cell::Text("4".into())], vec![], vec![]]);
    let line = serde_json::json!({
        "type": "MODIFIED",
        "object": {
            "kind": "PartialObjectMetadata",
            "apiVersion": "meta.k8s.io/v1",
            "metadata": {
                "name": "api-7f9c8d6b5",
                "uid": "u",
                "annotations": { "deployment.kubernetes.io/revision": "5" },
            },
        },
    })
    .to_string();
    let Event::Upsert(row) = MetaDecoder::new("replicasets.apps")
        .decode_event(line.as_bytes(), RECEIVED)
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(row.cells.to_vec(), [Cell::Text("5".into())]);
}

#[test]
fn no_other_kind_s_metadata_row_keeps_a_cell() {
    for resource in ["deployments.apps", "pods", "replicasets.extensions"] {
        let page = MetaDecoder::new(resource)
            .decode_list(&revisions_list(), RECEIVED)
            .unwrap();
        assert!(
            cells(&page).iter().all(Vec::is_empty),
            "{resource} keeps a cell"
        );
    }
}
