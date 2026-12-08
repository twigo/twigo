use std::collections::BTreeSet;

use pulldown_cmark::{Event, Parser};
use serde_json::{Map, Value, json};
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

#[test]
fn the_schema_names_every_key_with_its_default_and_its_description() {
    let schema = Settings::schema();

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
        let description = property["markdownDescription"].as_str().unwrap_or_default();
        assert!(!description.is_empty(), "{key}");
    }
}

fn places_of(value: &Value, keyword: &str, at: &str) -> Vec<String> {
    match value {
        Value::Object(object) => object
            .iter()
            .flat_map(|(key, inner)| places_of(inner, keyword, &format!("{at}/{key}")))
            .chain(object.contains_key(keyword).then(|| at.to_owned()))
            .collect(),
        Value::Array(array) => array
            .iter()
            .enumerate()
            .flat_map(|(index, inner)| places_of(inner, keyword, &format!("{at}/{index}")))
            .collect(),
        _ => Vec::new(),
    }
}

#[test]
fn no_setting_gives_its_values_as_a_one_of() {
    assert_eq!(
        places_of(&Settings::schema(), "oneOf", ""),
        Vec::<String>::new()
    );
}

#[test]
fn every_description_in_the_schema_is_markdown() {
    let schema = Settings::schema();
    for plain in ["description", "enumDescriptions"] {
        assert_eq!(
            places_of(&schema, plain, ""),
            Vec::<String>::new(),
            "{plain}"
        );
    }
}

fn markdown_of(value: &Value, at: &str) -> Vec<(String, String)> {
    match value {
        Value::Object(object) => object
            .iter()
            .flat_map(|(key, inner)| match (key.as_str(), inner) {
                ("markdownDescription", Value::String(markdown)) => {
                    vec![(format!("{at}/{key}"), markdown.clone())]
                }
                ("markdownEnumDescriptions", Value::Array(array)) => array
                    .iter()
                    .enumerate()
                    .filter_map(|(index, markdown)| {
                        Some((format!("{at}/{key}/{index}"), markdown.as_str()?.to_owned()))
                    })
                    .collect(),
                _ => markdown_of(inner, &format!("{at}/{key}")),
            })
            .collect(),
        Value::Array(array) => array
            .iter()
            .enumerate()
            .flat_map(|(index, inner)| markdown_of(inner, &format!("{at}/{index}")))
            .collect(),
        _ => Vec::new(),
    }
}

#[test]
fn no_description_in_the_schema_has_raw_html_outside_a_code_span() {
    let described = markdown_of(&Settings::schema(), "");
    assert!(!described.is_empty());
    let raw: Vec<&str> = described
        .iter()
        .filter(|(_, markdown)| {
            Parser::new(markdown)
                .any(|event| matches!(event, Event::Html(_) | Event::InlineHtml(_)))
        })
        .map(|(place, _)| place.as_str())
        .collect();
    assert_eq!(raw, Vec::<&str>::new());
}
