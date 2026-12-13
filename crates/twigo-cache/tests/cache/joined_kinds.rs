//! The kinds a list joins the pods of its rows to (`packages/protocol/src/joined-kinds-cases.json`),
//! which the webview reads as well.

use std::collections::BTreeSet;

use serde::Deserialize;
use twigo_cache::hub::Through;
use twigo_kinds::KINDS;

#[derive(Deserialize)]
struct Cases {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    group: String,
    resource: String,
    joins: bool,
}

#[test]
fn the_kinds_twigo_kinds_names_that_a_list_joins_are_exactly_the_cases_that_say_so() {
    let cases: Cases = serde_json::from_str(include_str!(
        "../../../../packages/protocol/src/joined-kinds-cases.json"
    ))
    .unwrap();
    let said: BTreeSet<(&str, &str)> = cases
        .cases
        .iter()
        .filter(|case| case.joins)
        .map(|case| (case.group.as_str(), case.resource.as_str()))
        .collect();
    let joined: BTreeSet<(&str, &str)> = KINDS
        .iter()
        .filter(|kind| Through::of(kind.group, kind.plural).is_some())
        .map(|kind| (kind.group, kind.plural))
        .collect();
    assert_eq!(joined, said);
}
