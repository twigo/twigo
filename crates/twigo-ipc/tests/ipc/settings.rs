use std::collections::BTreeSet;

use serde_json::{Map, Value};
use twigo_ipc::{ContextSettings, Settings};

struct Pinned {
    key: &'static str,
    values: &'static [&'static str],
    context: bool,
}

const PINNED: &[Pinned] = &[
    Pinned {
        key: "terminal.usePolicyProxy",
        values: &["false", "true"],
        context: true,
    },
    Pinned {
        key: "forwards.onStart",
        values: &[r#""restore""#, r#""stopped""#, r#""none""#],
        context: true,
    },
    Pinned {
        key: "workbench.colorTheme",
        values: &[r#""system""#, r#""light""#, r#""dark""#],
        context: false,
    },
    Pinned {
        key: "list.flash",
        values: &["true", "false"],
        context: false,
    },
];

const PROBES: &[&str] = &[
    "null",
    "true",
    "0",
    r#""""#,
    r#""restore""#,
    r#""system""#,
    "[]",
    "{}",
];

fn alone(key: &str, value: &str) -> Value {
    let value: Value = serde_json::from_str(value).unwrap();
    Value::Object(Map::from_iter([(key.to_owned(), value)]))
}

fn keys(value: impl serde::Serialize) -> BTreeSet<String> {
    let Value::Object(keys) = serde_json::to_value(value).unwrap() else {
        panic!("settings are an object");
    };
    keys.into_iter().map(|(key, _)| key).collect()
}

#[test]
fn every_setting_is_pinned() {
    let pinned: BTreeSet<String> = PINNED.iter().map(|pinned| pinned.key.to_owned()).collect();
    assert_eq!(keys(Settings::default()), pinned);
}

#[test]
fn a_key_reads_each_value_pinned_back_as_it_was_written_and_refuses_any_other() {
    for &Pinned { key, values, .. } in PINNED {
        for &value in values {
            let read: Settings = serde_json::from_value(alone(key, value))
                .unwrap_or_else(|error| panic!("{key}: {value}: {error}"));
            assert_eq!(
                serde_json::to_value(read).unwrap()[key],
                serde_json::from_str::<Value>(value).unwrap(),
                "{key}: {value}"
            );
        }
        for probe in PROBES.iter().filter(|probe| !values.contains(probe)) {
            assert!(
                serde_json::from_value::<Settings>(alone(key, probe)).is_err(),
                "{key} takes {probe}"
            );
        }
    }
}

#[test]
fn a_context_section_may_set_the_keys_pinned_for_it_and_no_other() {
    let pinned: BTreeSet<String> = PINNED
        .iter()
        .filter(|pinned| pinned.context)
        .map(|pinned| pinned.key.to_owned())
        .collect();
    assert_eq!(keys(ContextSettings::default()), pinned);
}
