use std::collections::HashMap;

use tauri::utils::config::{Csp, CspDirectiveSources};

fn sent(config: &str, key: &str) -> (HashMap<String, CspDirectiveSources>, String) {
    let config: serde_json::Value = serde_json::from_str(config).unwrap();
    let policy = config["app"]["security"][key].as_str().expect(key);
    let map: HashMap<String, CspDirectiveSources> = Csp::Policy(policy.to_owned()).into();
    let header = Csp::DirectiveMap(map.clone()).to_string();
    (map, header)
}

#[test]
fn the_page_may_set_no_base_submit_no_form_and_be_framed_by_nobody() {
    let config = include_str!("../tauri.conf.json");
    for key in ["csp", "devCsp"] {
        let (map, header) = sent(config, key);
        for directive in ["base-uri", "form-action", "frame-ancestors"] {
            assert_eq!(
                map.get(directive),
                Some(&CspDirectiveSources::List(vec!["'none'".to_owned()])),
                "{key} has {directive} 'none'"
            );
            assert!(
                header.contains(&format!("{directive} 'none'")),
                "the header of {key} carries {directive}: {header}"
            );
        }
    }
}
