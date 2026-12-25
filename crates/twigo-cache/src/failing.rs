//! The pods of a scope whose Status the pod list calls Danger, counted from
//! Tables without their rows' objects (ARCHITECTURE 3.2) for a space's row
//! in the side bar (4.2): no row is kept. The rows a pods Table upstream holds
//! are counted by the same rule ([`held`]).

use std::borrow::Cow;
use std::convert::Infallible;

use jiff::Timestamp;
use serde::Deserialize;
use serde_json::value::RawValue;
use twigo_ipc::{IpcError, Tone};
use twigo_kinds::pod::status_tone;
use twigo_kinds::{PODS, Scope};
use twigo_kube::client::Clients;

use crate::decode::{Decode, DecodeError, Event, ListMeta, Page, nullable};
use crate::once::{self, Jobs};
use crate::owners::STATUS;
use crate::request::{Collection, Format, Selectors};
use crate::table::{Cell, Column, Row};

/// How many pods of `namespace`, else of every namespace, have a Status that
/// [`status_tone`] calls Danger, read once in pages with `clients`, each page
/// counted as a job of `jobs`; a namespace that can be no path segment is
/// refused before any request.
pub async fn count(
    clients: &Clients,
    namespace: Option<&str>,
    jobs: &impl Jobs,
) -> Result<u32, IpcError> {
    let scope = match namespace {
        Some(namespace) => {
            twigo_kinds::segment(namespace)?;
            Scope::Namespace(namespace.to_owned())
        }
        None => Scope::Cluster,
    };
    let path = PODS.resource().path(&scope);
    let collection = Collection {
        path: &path,
        format: Format::Cells,
        selectors: Selectors::NONE,
    };
    let mut counted = FailingPods::default();
    once::paged_in(clients, &collection, &mut counted, usize::MAX, jobs).await?;
    Ok(counted.failing)
}

/// How many of `rows`, held under a pods Table's `columns`, a read of their
/// pages would count; none where the columns have no Status.
pub(crate) fn held<'a>(columns: &[Column], rows: impl Iterator<Item = &'a Row>) -> Option<u32> {
    let status = status_at(columns.iter().map(|column| &*column.name))?;
    let failing = rows
        .filter(|row| matches!(row.cells.get(status), Some(Cell::Text(text)) if fails(text)))
        .count();
    Some(u32::try_from(failing).unwrap_or(u32::MAX))
}

/// Where a pods Table whose columns have these names keeps the Status.
fn status_at<'a>(mut names: impl Iterator<Item = &'a str>) -> Option<usize> {
    names.position(|name| name == STATUS)
}

fn fails(status: &str) -> bool {
    status_tone(status) == Tone::Danger
}

/// Counts the rows of a pod Table whose Status cell is Danger, keeping the
/// column's place across pages, since a page may come without the columns.
#[derive(Debug, Default)]
struct FailingPods {
    status: Option<usize>,
    failing: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cells<'a> {
    #[serde(borrow)]
    kind: Option<Cow<'a, str>>,
    #[serde(default)]
    metadata: ListMeta,
    #[serde(default, borrow)]
    column_definitions: Option<Vec<Named<'a>>>,
    #[serde(default, borrow, deserialize_with = "nullable")]
    rows: Vec<CellsOnly<'a>>,
}

#[derive(Deserialize)]
struct Named<'a> {
    #[serde(borrow)]
    name: Cow<'a, str>,
}

#[derive(Deserialize)]
struct CellsOnly<'a> {
    #[serde(borrow)]
    cells: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
struct Text<'a>(#[serde(borrow)] Cow<'a, str>);

fn danger(cell: &RawValue) -> bool {
    serde_json::from_str::<Text<'_>>(cell.get()).is_ok_and(|Text(status)| fails(&status))
}

impl Decode for FailingPods {
    type Item = Infallible;

    fn decode_list(&mut self, body: &[u8], _: Timestamp) -> Result<Page<Infallible>, DecodeError> {
        let table: Cells<'_> = serde_json::from_slice(body)?;
        match table.kind.as_deref() {
            Some("Table") => {}
            Some(kind) => return Err(DecodeError::UnexpectedKind(kind.into())),
            None => return Err(DecodeError::Missing("kind")),
        }
        if let Some(columns) = table
            .column_definitions
            .filter(|columns| !columns.is_empty())
        {
            self.status = status_at(columns.iter().map(|column| &*column.name));
        }
        let status = self.status.ok_or(DecodeError::Missing("column Status"))?;
        for row in &table.rows {
            if row.cells.get(status).is_some_and(|cell| danger(cell)) {
                self.failing += 1;
            }
        }
        Ok(table.metadata.into_page(Vec::new()))
    }

    /// A count reads a list once, which no watch follows.
    fn decode_event(&mut self, _: &[u8], _: Timestamp) -> Result<Event<Infallible>, DecodeError> {
        Err(DecodeError::UnexpectedKind("WatchEvent".into()))
    }
}

#[cfg(test)]
mod tests {
    use twigo_ipc::ErrorCode;
    use twigo_kube::client::Budgets;

    use super::*;
    use crate::fake::Fake;
    use crate::once::Here;

    const COLUMNS: &str = r#"[
        {"name": "Name", "type": "string", "format": "name"},
        {"name": "Ready", "type": "string"},
        {"name": "Status", "type": "string"},
        {"name": "Restarts", "type": "string"},
        {"name": "Age", "type": "string"}
    ]"#;

    fn page(columns: Option<&str>, statuses: &[&str], continued: Option<&str>) -> Vec<u8> {
        let rows: Vec<String> = statuses
            .iter()
            .enumerate()
            .map(|(at, status)| {
                format!(r#"{{"cells": ["p{at}", "0/1", "{status}", "3 (5m ago)", "1h"], "object": null}}"#)
            })
            .collect();
        let continued =
            continued.map_or(String::new(), |token| format!(r#", "continue": "{token}""#));
        let columns = columns.map_or(String::new(), |columns| {
            format!(r#""columnDefinitions": {columns},"#)
        });
        format!(
            r#"{{"kind": "Table", "apiVersion": "meta.k8s.io/v1", "metadata": {{"resourceVersion": "7"{continued}}}, {columns} "rows": [{}]}}"#,
            rows.join(",")
        )
        .into_bytes()
    }

    #[test]
    fn pages_count_the_rows_whose_status_is_danger_and_keep_none() {
        let mut pods = FailingPods::default();
        let first = page(
            Some(COLUMNS),
            &[
                "Running",
                "CrashLoopBackOff",
                "Error",
                "Pending",
                "Init:CrashLoopBackOff",
                "Completed",
                "ContainerCreating",
                "CreateContainerConfigError",
            ],
            Some("next"),
        );
        let read = pods.decode_list(&first, Timestamp::UNIX_EPOCH).unwrap();
        assert!(read.items.is_empty());
        assert_eq!(read.continue_token.as_deref(), Some("next"));
        assert_eq!(pods.failing, 4);

        let second = page(None, &["ImagePullBackOff", "Running"], None);
        let read = pods.decode_list(&second, Timestamp::UNIX_EPOCH).unwrap();
        assert!(read.items.is_empty());
        assert_eq!(read.continue_token, None);
        assert_eq!(pods.failing, 5);
    }

    #[test]
    fn a_recorded_page_of_running_pods_counts_none() {
        let mut pods = FailingPods::default();
        let body = include_bytes!("../tests/fixtures/pods-list.json");
        let read = pods.decode_list(body, Timestamp::UNIX_EPOCH).unwrap();
        assert_eq!(&*read.resource_version, "946");
        assert_eq!(pods.failing, 0);
    }

    #[test]
    fn a_list_of_objects_in_place_of_a_table_counts_nothing() {
        let mut pods = FailingPods::default();
        let list = br#"{"kind": "PodList", "apiVersion": "v1", "metadata": {}, "items": []}"#;
        assert!(matches!(
            pods.decode_list(list, Timestamp::UNIX_EPOCH),
            Err(DecodeError::UnexpectedKind(kind)) if &*kind == "PodList"
        ));
    }

    #[tokio::test]
    async fn a_count_reads_its_namespace_as_cells_and_sends_nothing_for_a_name_that_is_no_segment()
    {
        let fake = Fake::default();
        let clients = fake.clients(Budgets::default());
        let refused = count(&clients, Some("a/b"), &Here).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::InternalRequest);
        assert!(fake.state().requests.is_empty());

        count(&clients, Some("payments"), &Here).await.unwrap_err();
        let sent: Vec<String> = fake
            .state()
            .requests
            .iter()
            .map(|(_, uri)| uri.clone())
            .collect();
        assert_eq!(
            sent,
            ["/api/v1/namespaces/payments/pods?includeObject=None&limit=500"]
        );
    }
}
