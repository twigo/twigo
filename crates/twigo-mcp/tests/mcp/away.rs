use std::path::Path;
use std::time::Duration;

use rmcp::model::ProtocolVersion;
use rmcp::{ClientLifecycleMode, ClientServiceExt, ServiceExt};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex, split};
use twigo_ipc::Namespaces;
use twigo_mcp::{ClientText, listen, run};

use crate::pipe::{bounded, socket};
use crate::world::{Agent, World, call, data, refusal};

const NOT_RUNNING: &str = "Twigo is not running; open Twigo and call again";

async fn attach(path: &Path, client: &str, discovering: bool) -> Agent {
    let client: ClientText = client.parse().unwrap();
    let (agent, shim) = duplex(1 << 16);
    let (input, output) = split(shim);
    let path = path.to_owned();
    tokio::spawn(async move { run(&path, &client, input, output).await });
    if discovering {
        ().serve_with_lifecycle(
            agent,
            ClientLifecycleMode::Discover {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            },
        )
        .await
        .unwrap()
    } else {
        ().serve(agent).await.unwrap()
    }
}

#[tokio::test]
async fn without_an_app_the_handshake_the_list_and_every_call_are_answered_in_both_eras() {
    let world = World::new().await;
    let client = world.client("mine", Namespaces::All);
    let (_home, path) = socket();
    let served = world.connect(&client.to_string()).await;
    let served = serde_json::to_value(served.list_all_tools().await.unwrap()).unwrap();

    for discovering in [false, true] {
        let agent = bounded(attach(&path, &client.to_string(), discovering)).await;
        let info = agent.peer_info().expect("the shim's own answer");
        assert_eq!(info.server_info.as_ref().unwrap().name, "twigo");
        assert_eq!(
            info.protocol_version == ProtocolVersion::V_2026_07_28,
            discovering
        );
        let listed = serde_json::to_value(agent.list_all_tools().await.unwrap()).unwrap();
        assert_eq!(listed, served, "the list the app serves");
        for _ in 0..2 {
            let refused = call(&agent, "contexts", json!({})).await;
            assert_eq!(
                refusal(&refused),
                ("mcp.not-running".to_owned(), NOT_RUNNING.to_owned())
            );
        }
    }
}

async fn line(output: &mut (impl AsyncBufReadExt + Unpin)) -> Value {
    let mut line = String::new();
    bounded(output.read_line(&mut line)).await.unwrap();
    serde_json::from_str(&line).unwrap_or_else(|_| panic!("a JSON line, not {line:?}"))
}

const INITIALIZE: &str = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-11-25\",\"capabilities\":{},\"clientInfo\":{\"name\":\"t\",\"version\":\"1\"}}}\n";
const INITIALIZED: &str = "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n";
const CALL: &str = "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"contexts\",\"arguments\":{}}}\n";

#[tokio::test]
async fn the_app_that_comes_up_hears_the_handshake_again_and_its_answer_to_it_never_reaches_the_agent()
 {
    let (_home, path) = socket();
    let client: ClientText = "k3j9x".parse().unwrap();
    let (agent_end, shim) = duplex(1 << 16);
    let (input, output) = split(shim);
    let shim = {
        let (path, client) = (path.clone(), client.clone());
        tokio::spawn(async move { run(&path, &client, input, output).await })
    };
    let (read, mut write) = split(agent_end);
    let mut read = BufReader::new(read);

    write.write_all(b"not a message\n").await.unwrap();
    write.write_all(INITIALIZE.as_bytes()).await.unwrap();
    let said = line(&mut read).await;
    assert_eq!(said["id"], 1);
    assert_eq!(said["result"]["serverInfo"]["name"], "twigo");
    write.write_all(INITIALIZED.as_bytes()).await.unwrap();
    write
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n")
        .await
        .unwrap();
    assert_eq!(
        line(&mut read).await,
        json!({"jsonrpc": "2.0", "id": 2, "result": {}})
    );

    let mut listener = listen(&path).await.unwrap();
    let app = async {
        let connection = listener.accept().await.unwrap();
        assert_eq!(connection.client, client);
        let (from_agent, mut to_agent) = split(connection.stream);
        let mut from_agent = BufReader::new(from_agent);
        let mut heard = Vec::new();
        let mut next = String::new();
        from_agent.read_line(&mut next).await.unwrap();
        heard.push(std::mem::take(&mut next));
        to_agent
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"marker\":\"replayed\"}}\n")
            .await
            .unwrap();
        for _ in 0..2 {
            from_agent.read_line(&mut next).await.unwrap();
            heard.push(std::mem::take(&mut next));
        }
        to_agent
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":3,\"result\":{\"marker\":\"answered\"}}\n")
            .await
            .unwrap();
        assert_eq!(from_agent.read_line(&mut next).await.unwrap(), 0);
        heard
    };
    let agent = async {
        write.write_all(CALL.as_bytes()).await.unwrap();
        let answer = line(&mut read).await;
        write.shutdown().await.unwrap();
        answer
    };
    let (heard, answer) = bounded(async { tokio::join!(app, agent) }).await;
    assert_eq!(heard, [INITIALIZE, INITIALIZED, CALL]);
    assert_eq!(answer["id"], 3);
    assert_eq!(answer["result"]["marker"], "answered");
    bounded(shim).await.unwrap().unwrap();
}

#[tokio::test]
async fn an_app_that_comes_up_mid_session_takes_the_next_call_of_a_client_that_had_shaken_hands() {
    let world = World::new().await;
    let client = world.client("mine", Namespaces::All);
    let (_home, path) = socket();
    let agent = bounded(attach(&path, &client.to_string(), false)).await;
    let told = call(&agent, "contexts", json!({})).await;
    assert_eq!(refusal(&told).0, "mcp.not-running");

    tokio::spawn(world.server.clone().run(path.clone()));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !path.exists() {
        assert!(tokio::time::Instant::now() < deadline, "the app serves");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let contexts = data(&call(&agent, "contexts", json!({})).await);
    assert_eq!(contexts["contexts"][0]["grant"]["namespaces"], "all");
    assert_eq!(agent.list_all_tools().await.unwrap().len(), 9);
}

#[tokio::test]
async fn an_agent_that_closes_its_input_without_an_app_ends_the_shim_quietly_after_the_answers() {
    let (_home, path) = socket();
    let client: ClientText = "k3j9x".parse().unwrap();
    let (agent_end, shim) = duplex(1 << 16);
    let (input, output) = split(shim);
    let shim = tokio::spawn(async move { run(&path, &client, input, output).await });
    let (read, mut write) = split(agent_end);
    let mut read = BufReader::new(read);

    write.write_all(INITIALIZE.as_bytes()).await.unwrap();
    write.shutdown().await.unwrap();
    assert_eq!(line(&mut read).await["id"], 1);
    bounded(shim).await.unwrap().unwrap();
}
