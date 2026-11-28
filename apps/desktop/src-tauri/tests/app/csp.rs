use std::collections::HashMap;

use tauri::utils::config::{Csp, CspDirectiveSources};

#[test]
fn the_page_may_set_no_base_submit_no_form_and_be_framed_by_nobody() {
    let config: serde_json::Value =
        serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
    let policy = config["app"]["security"]["csp"].as_str().unwrap();
    let directives: HashMap<String, CspDirectiveSources> = Csp::Policy(policy.to_owned()).into();
    for directive in ["base-uri", "form-action", "frame-ancestors"] {
        assert_eq!(
            directives.get(directive),
            Some(&CspDirectiveSources::List(vec!["'none'".to_owned()])),
            "{directive}"
        );
    }
}
