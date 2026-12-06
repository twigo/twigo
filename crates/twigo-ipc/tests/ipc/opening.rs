use std::collections::BTreeSet;

use serde_json::{Value, json};
use twigo_ipc::Opening;

const OPENED: [&str; 6] = ["object", "list", "logs", "helm", "helm-list", "draft"];

#[test]
fn an_opening_is_the_kind_and_the_fields_of_the_shared_cases() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../../packages/protocol/src/address-cases.json"
    ))
    .unwrap();
    let mut opened = BTreeSet::new();
    for case in cases["cases"].as_array().unwrap() {
        let (name, kind) = (&case["name"], case["kind"].as_str().unwrap());
        if case["space"].is_null() || case.get("shared").is_some() || !OPENED.contains(&kind) {
            continue;
        }
        let mut wire = case["fields"].clone();
        wire["kind"] = json!(kind);
        let opening: Opening = serde_json::from_value(wire.clone()).unwrap_or_else(|error| {
            panic!("{name}: {error}");
        });
        if matches!(kind, "list" | "helm-list") {
            wire.as_object_mut()
                .unwrap()
                .entry("namespaces")
                .or_insert(json!([]));
        }
        assert_eq!(serde_json::to_value(&opening).unwrap(), wire, "{name}");
        opened.insert(kind);
    }
    assert_eq!(opened, BTreeSet::from(OPENED));
}
