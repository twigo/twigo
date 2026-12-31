use std::fs;
use std::path::PathBuf;

use serde_json::{Value as Json, json};

use crate::folders;

const UPDATE: &str = "TWIGO_UPDATE_SCHEMA";

/// Held as JSON rather than byte for byte, since Prettier lays the committed file out.
#[test]
fn the_committed_schema_is_current() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/extension.schema.json");
    let fresh = twigo_extension::schema();
    if std::env::var_os(UPDATE).is_some() {
        let written = serde_json::to_string_pretty(&fresh).unwrap();
        fs::write(&path, format!("{written}\n")).unwrap();
        return;
    }
    let committed = fs::read_to_string(&path).unwrap_or_default();
    assert!(
        serde_json::from_str::<Json>(&committed).is_ok_and(|committed| committed == fresh),
        "docs/extension.schema.json is stale: run {UPDATE}=1 cargo test -p twigo-extension, then pnpm exec prettier --write on it"
    );
}

#[test]
fn the_schema_takes_the_extensions_of_the_tests() {
    let validator = jsonschema::draft202012::new(&twigo_extension::schema()).unwrap();
    for folder in fs::read_dir(folders()).unwrap() {
        let file = folder.unwrap().path().join("extension.yaml");
        let written: Json = serde_saphyr::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        let errors: Vec<_> = validator
            .iter_errors(&written)
            .map(|error| format!("{}: {error}", error.instance_path()))
            .collect();
        assert!(errors.is_empty(), "{}: {errors:#?}", file.display());
    }
}

#[test]
fn the_schema_refuses_what_the_reader_would() {
    let validator = jsonschema::draft202012::new(&twigo_extension::schema()).unwrap();
    let file = |kind: Json| {
        let mut named = json!({
            "group": "example.com", "kind": "Widget", "resource": "widgets", "versions": ["v1"]
        });
        named
            .as_object_mut()
            .unwrap()
            .extend(kind.as_object().unwrap().clone());
        json!({
            "title": "Widgets", "version": "0.1.0", "twigo": ">=0.1", "summary": "Widgets.",
            "kinds": [named]
        })
    };
    let vital =
        |value: Json| file(json!({"overview": {"vitals": [{"label": "A", "value": value}]}}));
    assert!(validator.is_valid(&file(json!({"health": "${cells.Name}"}))));
    assert!(validator.is_valid(&vital(json!({"link": {"kind": "Pod", "name": "p"}}))));
    let action = |fields: Json| {
        let mut action = json!({"name": "sync", "title": "Sync", "patch": {"a": 1}});
        let fields = fields.as_object().unwrap().clone();
        action.as_object_mut().unwrap().extend(fields);
        file(json!({"actions": [action]}))
    };
    assert!(validator.is_valid(&action(json!({"icon": "sync", "destructive": "${true}"}))));
    for refused in [
        file(json!({"surprise": true})),
        file(json!({"health": "ok"})),
        vital(json!({"text": "a"})),
        action(json!({"icon": "rocket"})),
        action(json!({"destructive": "yes"})),
        action(json!({"inputs": [{"name": "a"}]})),
        vital(json!({"text": "a", "tone": "loud"})),
        vital(json!({"link": {"kind": "Pod", "name": "p", "version": "v1"}})),
    ] {
        assert!(!validator.is_valid(&refused), "{refused:#}");
    }
}
