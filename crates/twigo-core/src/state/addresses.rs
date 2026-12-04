use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::Value;
use twigo_ipc::Gvr;
use twigo_ipc::mcp::Health;

use super::{compared, list_scope, object_of};
use crate::opening::{Filters, Target};

#[derive(Deserialize)]
struct Cases {
    cases: Vec<Case>,
    refused: Vec<Refused>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    address: String,
    space: Option<String>,
    kind: String,
    fields: Value,
    shared: Option<Value>,
}

#[derive(Deserialize)]
struct Refused {
    name: String,
    address: String,
}

fn cases() -> Cases {
    serde_json::from_str(include_str!(
        "../../../../packages/protocol/src/address-cases.json"
    ))
    .unwrap()
}

fn text(fields: &Value, key: &str) -> Option<String> {
    fields.get(key)?.as_str().map(str::to_owned)
}

#[test]
fn the_names_a_recent_editor_carries_are_read_as_the_shared_cases_say() {
    for case in cases().cases {
        let bound = case.shared.is_none();
        let kind = case.kind.as_str();
        let object = (bound && kind == "object").then(|| {
            (
                text(&case.fields, "namespace"),
                text(&case.fields, "name").unwrap(),
            )
        });
        let editors: Vec<String> = if bound && kind == "diff" {
            ["editor", "left", "right"]
                .into_iter()
                .filter_map(|key| text(&case.fields, key))
                .collect()
        } else {
            Vec::new()
        };
        let namespaces: Vec<String> = if bound && matches!(kind, "list" | "helm-list") {
            case.fields
                .get("namespaces")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|name| name.as_str().map(str::to_owned))
                .collect()
        } else {
            Vec::new()
        };
        assert_eq!(object_of(&case.address), object, "{}", case.name);
        assert_eq!(compared(&case.address), editors, "{}", case.name);
        assert_eq!(list_scope(&case.address), namespaces, "{}", case.name);
    }
}

fn target(kind: &str, fields: &Value) -> Option<Target> {
    let gvr = || serde_json::from_value::<Gvr>(fields["gvr"].clone()).unwrap();
    let filters = || Filters {
        namespaces: fields
            .get("namespaces")
            .map(|names| serde_json::from_value(names.clone()).unwrap())
            .unwrap_or_default(),
        text: text(fields, "text"),
        labels: text(fields, "labels"),
        health: text(fields, "health").map(|health| match health.as_str() {
            "ok" => Health::Ok,
            "warn" => Health::Warn,
            "error" => Health::Error,
            other => panic!("no health {other}"),
        }),
    };
    Some(match kind {
        "object" => Target::Object {
            gvr: gvr(),
            namespace: text(fields, "namespace"),
            name: text(fields, "name").unwrap(),
        },
        "list" => Target::List {
            gvr: gvr(),
            filters: filters(),
        },
        "logs" => Target::Logs {
            gvr: gvr(),
            namespace: text(fields, "namespace").unwrap(),
            name: text(fields, "name").unwrap(),
        },
        "helm" => Target::Helm {
            namespace: text(fields, "namespace").unwrap(),
            name: text(fields, "name").unwrap(),
            revision: fields
                .get("revision")
                .map(|revision| u32::try_from(revision.as_u64().unwrap()).unwrap()),
        },
        "helm-list" => Target::HelmList(filters()),
        _ => return None,
    })
}

#[test]
fn what_an_agent_opens_is_written_as_the_shared_cases_write_its_address() {
    let mut written = BTreeSet::new();
    for case in cases().cases {
        let (Some(space), None) = (&case.space, &case.shared) else {
            continue;
        };
        let Some(target) = target(&case.kind, &case.fields) else {
            continue;
        };
        assert_eq!(target.address(space), case.address, "{}", case.name);
        written.insert(case.kind);
    }
    assert_eq!(
        written,
        BTreeSet::from(["helm", "helm-list", "list", "logs", "object"].map(str::to_owned))
    );
}

#[test]
fn no_name_is_read_from_an_address_the_shared_cases_refuse() {
    for case in cases().refused {
        let name = &case.name;
        assert_eq!(object_of(&case.address), None, "{name}");
        assert!(compared(&case.address).is_empty(), "{name}");
        assert!(list_scope(&case.address).is_empty(), "{name}");
    }
}
