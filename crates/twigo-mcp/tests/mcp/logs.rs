use rmcp::model::CallToolRequestParams;
use serde_json::{Value, json};
use twigo_ipc::Namespaces;

use crate::pipe::bounded;
use crate::world::{World, call, data, refusal, text, until};

const CAP: usize = 40_000;
const CASES: &str = include_str!("../../../twigo-sessions/tests/cases/log-cases.json");

fn recorded(count: usize) -> Vec<String> {
    let cases: Value = serde_json::from_str(CASES).unwrap();
    let texts: Vec<&str> = cases["lines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|line| line["raw"].as_str())
        .filter_map(|raw| raw.strip_prefix("2026-11-03T")?.split_once(' '))
        .map(|(_, text)| text)
        .collect();
    (0..count)
        .map(|index| {
            format!(
                "2026-12-04T10:{:02}:{:02}.000000000Z {}\n",
                index / 60,
                index % 60,
                texts[index % texts.len()]
            )
        })
        .collect()
}

const POD: &str = "web-6d8f9c7b5-x2k4p";

fn arguments() -> Value {
    json!({"context": "kind-a", "kind": "pods", "namespace": "a", "name": POD})
}

#[tokio::test]
async fn logs_are_read_once_where_the_grant_reads_logs_and_the_cap_drops_the_oldest_entries() {
    let world = World::new().await;
    world.pod();
    let lines = recorded(1000);
    world.logs_of(&lines);
    let silent = world.client("silent", Namespaces::All);
    let reader = world.client_reading("reader", Namespaces::All, true);
    let silent = world.connect(&silent.to_string()).await;
    let agent = world.connect(&reader.to_string()).await;
    world.sent();

    let refused = call(&silent, "logs", arguments()).await;
    assert_eq!(refusal(&refused).0, "policy.blocked");
    let sent = world.sent();
    assert!(
        sent.iter().all(|request| !request.contains("/log")),
        "{sent:?}"
    );

    let newest = |lines: &Vec<String>| {
        lines
            .last()
            .unwrap()
            .split_once(' ')
            .unwrap()
            .1
            .trim_end()
            .to_owned()
    };
    let default = call(&agent, "logs", arguments()).await;
    let default_size = text(&default).chars().count();
    let default = data(&default);
    let entries = default["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 100);
    assert_eq!(default["truncated"], json!(["lines", "limit"]));
    assert_eq!(entries[99]["text"], newest(&lines));
    assert!(default_size <= CAP, "{default_size}");

    let mut most = arguments();
    most["limit"] = json!(1000);
    let most = call(&agent, "logs", most).await;
    assert!(text(&most).chars().count() <= CAP);
    let most = data(&most);
    let entries = most["entries"].as_array().unwrap();
    assert!(
        !entries.is_empty() && entries.len() < 1000,
        "{}",
        entries.len()
    );
    assert_eq!(most["truncated"], json!(["lines", "cap"]));
    assert_eq!(entries.last().unwrap()["text"], newest(&lines));
    assert!(entries[0]["at"].as_str() > Some("2026-12-04T10:00:01Z"));
    let times: Vec<&str> = entries
        .iter()
        .map(|entry| entry["at"].as_str().unwrap())
        .collect();
    assert!(times.is_sorted());
}

#[tokio::test]
async fn a_call_the_agent_cancels_stops_reading_the_cluster() {
    let world = World::new().await;
    world.pod();
    let reader = world.client_reading("reader", Namespaces::All, true);
    let agent = world.connect(&reader.to_string()).await;
    world.stall.hold();

    let Value::Object(arguments) = arguments() else {
        panic!("arguments are an object");
    };
    let peer = agent.peer().clone();
    let asked = tokio::spawn(async move {
        peer.call_tool(CallToolRequestParams::new("logs").with_arguments(arguments))
            .await
    });
    until("the read began", || world.stall.began() == 1).await;
    assert_eq!(world.stall.dropped(), 0);

    asked.abort();
    until("the read was dropped", || world.stall.dropped() == 1).await;
    until("the call's audit line", || {
        !world.audited(reader).is_empty()
    })
    .await;
    let lines = world.audited(reader);
    assert_eq!(
        (lines.len(), &lines[0]["tool"], &lines[0]["outcome"]),
        (1, &json!("logs"), &json!("cancelled"))
    );
}

#[tokio::test]
async fn ending_the_server_writes_the_audit_line_of_a_call_under_way_before_it_returns() {
    let world = World::new().await;
    world.pod();
    let reader = world.client_reading("reader", Namespaces::All, true);
    let agent = world.connect(&reader.to_string()).await;
    world.stall.hold();

    let Value::Object(arguments) = arguments() else {
        panic!("arguments are an object");
    };
    let peer = agent.peer().clone();
    let asked = tokio::spawn(async move {
        peer.call_tool(CallToolRequestParams::new("logs").with_arguments(arguments))
            .await
    });
    until("the read began", || world.stall.began() == 1).await;

    bounded(world.server.end()).await;

    let lines = world.audited(reader);
    assert_eq!(
        (lines.len(), &lines[0]["tool"], &lines[0]["outcome"]),
        (1, &json!("logs"), &json!("cancelled"))
    );
    assert_eq!(world.stall.dropped(), 1);
    let answered = bounded(asked).await.unwrap().unwrap();
    assert_eq!(refusal(&answered).0, "mcp.not-running");
}
