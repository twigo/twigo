//! The kinds a list joins the pods of its rows to (`packages/protocol/src/joined-kinds-cases.json`),
//! which the webview reads as well.

use serde::Deserialize;
use twigo_cache::hub::Through;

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
fn a_list_joins_the_pods_of_the_kinds_the_shared_cases_say() {
    let cases: Cases = serde_json::from_str(include_str!(
        "../../../../packages/protocol/src/joined-kinds-cases.json"
    ))
    .unwrap();
    let wrong: Vec<&str> = cases
        .cases
        .iter()
        .filter(|case| Through::of(&case.group, &case.resource).is_some() != case.joins)
        .map(|case| case.resource.as_str())
        .collect();
    assert_eq!(wrong, Vec::<&str>::new());
}
