use futures::future::join_all;
use rmcp::model::{CallToolRequest, CallToolRequestParams, ClientRequest};
use rmcp::service::PeerRequestOptions;
use serde_json::{Value, json};
use twigo_ipc::Namespaces;

use crate::world::{World, call, invalid, refusal, until};

fn outcomes(lines: &[Value]) -> Vec<Value> {
    lines
        .iter()
        .map(|line| {
            json!([
                line["client"],
                line["label"],
                line["tool"],
                line["outcome"],
                line["code"]
            ])
        })
        .collect()
}

#[tokio::test]
async fn each_call_the_server_refuses_before_the_core_is_a_line_of_the_audit_log() {
    let world = World::new().await;
    let client = world.client("looping", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;
    let stranger = world.connect("not-a-client-id").await;

    let wrong = call(&agent, "list", json!({"kind": "pods"})).await;
    assert_eq!(refusal(&wrong).0, "mcp.invalid-argument");
    let unknown = call(&stranger, "contexts", json!({})).await;
    assert_eq!(refusal(&unknown).0, "mcp.not-connected");
    invalid(&agent, "delete", json!({})).await;
    let results = join_all((0..40).map(|_| call(&agent, "contexts", json!({})))).await;
    let limited = results
        .iter()
        .filter(|result| result.is_error == Some(true))
        .count();
    assert!(limited > 0, "the burst went over the limit");

    let lines: Vec<Value> = world
        .mcp_lines()
        .into_iter()
        .filter(|line| line["client"] == json!(client) || line.get("client").is_none())
        .collect();
    let refused = |tool: &str, code: &str| json!([client, "looping", tool, "failed", code]);
    let mut expected = vec![
        refused("list", "mcp.invalid-argument"),
        json!([null, null, "contexts", "failed", "mcp.not-connected"]),
        refused("delete", "mcp.invalid-argument"),
    ];
    expected.extend(std::iter::repeat_n(
        refused("contexts", "mcp.rate-limited"),
        limited,
    ));
    let mut audited = outcomes(&lines);
    audited.retain(|line| line[3] != "answered");
    assert_eq!(audited, expected);
    assert_eq!(lines.len(), 3 + 40, "one line a call");
    assert!(
        lines.iter().all(|line| line["session"].is_u64()),
        "{lines:?}"
    );
}

#[tokio::test]
async fn a_call_cancelled_before_it_is_polled_is_a_line_of_the_audit_log_as_any_other() {
    const PAIRS: usize = 24;
    let world = World::new().await;
    let client = world.client("quick", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;

    for _ in 0..PAIRS {
        let request = ClientRequest::CallToolRequest(CallToolRequest::new(
            CallToolRequestParams::new("contexts"),
        ));
        let sent = agent
            .peer()
            .send_cancellable_request(request, PeerRequestOptions::no_options())
            .await
            .unwrap();
        sent.cancel(None).await.unwrap();
    }

    until("a line for each call", || {
        world.audited(client).len() == PAIRS
    })
    .await;
}
