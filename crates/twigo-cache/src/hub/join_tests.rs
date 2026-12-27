//! A list's join read beside its rows within one batch.

use std::sync::{Arc, Mutex};

use serde_json::json;
use tokio::sync::mpsc;
use twigo_ipc::{Gvr, ListBatch, ListQuery, ValueCount};
use twigo_kinds::REPLICA_SETS;
use twigo_kube::client::Budgets;

use super::*;
use crate::batcher::{Batcher, Lent, Source};
use crate::fake::Fake;
use crate::table::Cell;
use crate::view::Spec;

const NAMESPACE: &str = "payments";

struct Late {
    rows: Subscription<Row>,
    hub: Hub,
    late: Arc<Mutex<Option<Row>>>,
}

impl Source for Late {
    fn drain_shown(&mut self, all: bool) -> Shown<Row> {
        if let Some(row) = self.late.lock().unwrap().take() {
            replica_sets(&self.hub).store.upsert(row);
        }
        self.rows.drain_shown(all)
    }

    fn resolved(&self) -> bool {
        self.rows.resolved()
    }
}

fn replica_sets(hub: &Hub) -> Arc<crate::upstream::Upstream<Row>> {
    let registry = hub.inner.registry();
    let (_, entry) = registry
        .entries
        .iter()
        .find(|(key, _)| key.resource.resource == REPLICA_SETS.plural)
        .unwrap();
    entry.upstream()
}

fn counted(batch: &ListBatch) -> Option<Vec<(&str, u32)>> {
    batch.counts.as_ref().map(|counts| {
        counts
            .iter()
            .map(|ValueCount { value, count, .. }| (value.as_str(), *count))
            .collect()
    })
}

#[tokio::test(start_paused = true)]
async fn a_replica_set_whose_row_changes_while_a_batch_reads_it_takes_its_health_from_that_row() {
    let fake = Fake::default();
    fake.print_pods();
    fake.print_replica_sets();
    fake.put(
        "apps",
        "replicasets",
        Some(NAMESPACE),
        json!({
            "kind": "PartialObjectMetadata",
            "apiVersion": "meta.k8s.io/v1",
            "metadata": { "name": "web-1", "namespace": NAMESPACE, "uid": "uid-web-1" },
            "spec": { "replicas": 3 },
            "status": { "readyReplicas": 2 },
        }),
    );
    fake.put(
        "",
        "pods",
        Some(NAMESPACE),
        json!({
            "kind": "PartialObjectMetadata",
            "apiVersion": "meta.k8s.io/v1",
            "metadata": {
                "name": "web-1-evicted",
                "namespace": NAMESPACE,
                "uid": "uid-web-1-evicted",
                "ownerReferences": [{
                    "apiVersion": "apps/v1",
                    "kind": "ReplicaSet",
                    "name": "web-1",
                    "uid": "uid-web-1",
                    "controller": true,
                }],
            },
            "status": { "printed": "Evicted" },
        }),
    );
    let (hub, _clients) = fake.hub(Budgets::default());
    let query = ListQuery {
        space: "kind-test".to_owned(),
        gvr: Gvr {
            group: REPLICA_SETS.group.to_owned(),
            version: REPLICA_SETS.version.to_owned(),
            resource: REPLICA_SETS.plural.to_owned(),
        },
        namespaced: true,
        namespaces: vec![NAMESPACE.to_owned()],
        label_selector: None,
        field_selector: None,
        owners: None,
        text: None,
        name_only: false,
        columns: None,
        sort: None,
        count_by: Some("Health".to_owned()),
        group_by: None,
        values: None,
        annotated: false,
    };
    let rows = Query {
        context: "kind-test".to_owned(),
        resource: REPLICA_SETS.resource(),
        format: RowFormat::Table,
        namespaces: vec![NAMESPACE.to_owned()],
        selectors: Selectors::default(),
    };
    let late = Arc::new(Mutex::new(None));
    let (sender, mut batches) = mpsc::unbounded_channel();
    let batcher = Batcher::spawn(
        "list",
        Late {
            rows: hub.rows(rows.clone()).await.unwrap(),
            hub: hub.clone(),
            late: Arc::clone(&late),
        },
        Spec::new("kind-test", &query).unwrap(),
        Lent {
            join: Some(hub.join(&rows, Through::Itself)),
            ..Lent::default()
        },
        move |batch| sender.send(batch).is_ok(),
    );
    batcher.set_window(0, 100, false);
    loop {
        let batch = batches.recv().await.unwrap();
        batcher.ack(batch.seq);
        if counted(&batch) == Some(vec![("failing", 1)]) {
            break;
        }
    }

    let mut ready = (*replica_sets(&hub).store.items(|_| true)[0]).clone();
    ready.cells[3] = Cell::Int(3);
    *late.lock().unwrap() = Some(ready);
    let batch = loop {
        let batch = batches.recv().await.unwrap();
        batcher.ack(batch.seq);
        if !batch.upserts.is_empty() {
            break batch;
        }
    };
    assert_eq!(counted(&batch), Some(vec![("healthy", 1)]));
}
