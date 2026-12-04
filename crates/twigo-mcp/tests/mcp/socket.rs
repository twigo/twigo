use std::path::Path;
use std::time::Duration;

use rmcp::ServiceExt;
use serde_json::json;
use tokio::io::{duplex, split};
use twigo_ipc::Namespaces;
use twigo_mcp::{ClientText, run};
use twigo_panic::inject;

use crate::pipe::{bounded, socket};
use crate::world::{Agent, World, call, data};

async fn through_the_shim(path: &Path, client: &str) -> Agent {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !path.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the socket is served"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let client: ClientText = client.parse().unwrap();
    let (agent, shim) = duplex(1 << 16);
    let (input, output) = split(shim);
    let path = path.to_owned();
    tokio::spawn(async move { run(&path, &client, input, output).await });
    ().serve(agent).await.unwrap()
}

#[tokio::test]
async fn an_agent_reads_through_the_shim_and_the_socket_with_the_grant_of_its_client() {
    let world = World::new().await;
    let client = world.client("mine", Namespaces::All);
    let (_home, path) = socket();
    tokio::spawn(world.server.clone().run(path.clone()));

    let agent = bounded(through_the_shim(&path, &client.to_string())).await;
    let contexts = data(&call(&agent, "contexts", json!({})).await);
    assert_eq!(contexts["contexts"][0]["grant"]["namespaces"], "all");
}

#[tokio::test]
async fn a_panic_of_the_socket_s_loop_starts_it_again() {
    let world = World::new().await;
    let client = world.client("mine", Namespaces::All);
    let (_home, path) = socket();
    inject::arm("mcp socket", 1);
    tokio::spawn(world.server.clone().run(path.clone()));

    let agent = bounded(through_the_shim(&path, &client.to_string())).await;
    data(&call(&agent, "contexts", json!({})).await);
    assert_eq!(inject::armed("mcp socket"), 0, "it panicked");
}

#[tokio::test]
async fn a_socket_that_cannot_be_served_is_logged_and_ends_only_its_duty() {
    let world = World::new().await;
    let captured = twigo_log::capture_at("trace");
    let (_home, path) = socket();
    std::fs::write(&path, "no socket").unwrap();

    bounded(world.server.clone().run(path)).await;
    let said: Vec<_> = captured
        .lines()
        .into_iter()
        .filter(|line| line["level"] == "WARN")
        .map(|line| line["fields"]["message"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(said, ["no MCP server: its socket cannot be served"]);
}
