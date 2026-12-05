use std::sync::Arc;

use serde_json::{Value, json};
use twigo_commands::Table;
use twigo_core::testing::TestCore;
use twigo_ipc::ErrorCode;

use super::{KUBECONFIG, TestCaller, TestHost, gone, later, log, now};

#[tokio::test]
async fn a_client_made_answers_its_snippets_and_is_listed_until_it_is_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows) = TestCore::new(dir.path()).kubeconfig(KUBECONFIG).start();
    let table = Table::new(Arc::clone(&core), log(dir.path()), TestHost::new(None));
    let call = |name: &str, request: Value| {
        let mut caller = TestCaller::new(Err(gone()), request);
        table.call(name, "main", &mut caller)
    };

    let made = now(call("mcp_client_make", json!({"label": "Claude Code"}))).unwrap();
    let id = made["id"].as_str().unwrap().to_owned();
    let binary = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
    let binary = binary.to_str().unwrap();
    assert!(
        binary.starts_with('/') && !binary.contains([' ', '\'', '"']),
        "{binary}"
    );
    let snippets = made["snippets"].as_array().unwrap();
    assert_eq!(snippets.len(), 6);
    assert_eq!(
        snippets[0],
        json!({
            "agent": "Claude Code",
            "place": {"kind": "terminal"},
            "text": format!("claude mcp add --scope user --transport stdio twigo -- {binary} mcp --client {id}"),
        })
    );
    for snippet in snippets {
        let text = snippet["text"].as_str().unwrap();
        assert!(text.contains(binary) && text.contains(&id), "{text}");
    }
    let listed = later(call("mcp_clients", Value::Null)).await.unwrap();
    let [client] = listed.as_array().unwrap().as_slice() else {
        panic!("one client: {listed}");
    };
    assert_eq!(client["id"], json!(id));
    assert_eq!(client["label"], "Claude Code");
    assert_eq!(client["grants"], json!([]));

    let withdrawn = json!({"client": id, "context": "kind-a"});
    assert_eq!(now(call("mcp_grant_withdraw", withdrawn)), Ok(Value::Null));
    assert_eq!(now(call("mcp_client_forget", json!(id))), Ok(Value::Null));
    let listed = later(call("mcp_clients", Value::Null)).await.unwrap();
    assert_eq!(listed, json!([]));
    assert_eq!(
        now(call("mcp_client_forget", json!("not a client"))),
        Err(ErrorCode::GrantsNoClient)
    );
}
