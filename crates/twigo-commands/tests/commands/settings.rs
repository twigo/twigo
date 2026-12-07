use serde_json::{Map, Value, json};
use twigo_commands::Table;
use twigo_core::testing::TestCore;

use super::{TestCaller, TestHost, gone, log, now};

fn schema() -> Value {
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows) = TestCore::new(dir.path()).core();
    let table = Table::new(core, log(dir.path()), TestHost::new(None));
    let mut caller = TestCaller::new(Err(gone()), Value::Null);
    let answered = now(table.call("settings_schema", "main", &mut caller)).unwrap();
    serde_json::from_str(answered.as_str().expect("the schema comes as JSON text")).unwrap()
}

#[test]
fn the_settings_schema_names_every_key_with_its_default_and_its_description() {
    let schema = schema();

    assert!(jsonschema::draft202012::meta::is_valid(&schema));
    assert_eq!(schema["allowComments"], true);
    assert_eq!(schema["allowTrailingCommas"], true);
    let properties = schema["properties"].as_object().unwrap();
    let defaults: Map<String, Value> = properties
        .iter()
        .map(|(key, property)| (key.clone(), property["default"].clone()))
        .collect();
    assert_eq!(
        Value::Object(defaults),
        json!({
            "terminal.usePolicyProxy": false,
            "forwards.onStart": "restore",
            "workbench.colorTheme": "system",
            "list.flash": true,
        })
    );
    for (key, property) in properties {
        let description = property["description"].as_str().unwrap_or_default();
        assert!(
            !description.is_empty() && !description.contains('\n'),
            "{key}: {description:?}"
        );
    }
}

#[test]
fn the_settings_schema_takes_a_context_section_of_the_keys_a_context_may_set_and_no_other() {
    let validator = jsonschema::draft202012::new(&schema()).unwrap();

    for taken in [
        json!({}),
        json!({
            "terminal.usePolicyProxy": true,
            "forwards.onStart": "stopped",
            "workbench.colorTheme": "dark",
            "list.flash": false,
        }),
        json!({
            "forwards.onStart": "none",
            "[context:prod-*]": {"terminal.usePolicyProxy": true, "forwards.onStart": "restore"},
            "[context:arn:aws:eks:*:cluster/prod]": {},
        }),
    ] {
        assert!(validator.is_valid(&taken), "{taken}");
    }
    for refused in [
        json!({"[context:prod-*]": {"list.flash": false}}),
        json!({"[context:prod-*]": {"terminal.usePolicyProxy": "yes"}}),
        json!({"[context:prod-*]": true}),
        json!({"[context:]": {}}),
        json!({"list.flashes": false}),
        json!({"list.flash": "no"}),
        json!({"forwards.onStart": "paused"}),
        json!([]),
    ] {
        assert!(!validator.is_valid(&refused), "{refused}");
    }
}
