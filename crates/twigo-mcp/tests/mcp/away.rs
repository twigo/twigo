use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rmcp::model::{ErrorCode, ProtocolVersion};
use rmcp::{ClientLifecycleMode, ClientServiceExt, ServiceError, ServiceExt};
use serde_json::{Value, json};
use tokio::io::{
    AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf, duplex, split,
};
use tokio::task::JoinHandle;
use twigo_ipc::Namespaces;
use twigo_mcp::{ClientText, ShimError, listen, run};

use crate::pipe::{bounded, socket};
use crate::world::{Agent, World, call, data, invalid, refusal};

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
        let diff = json!({"context": "kind-a", "action": "create", "manifest": {}});
        assert_eq!(
            refusal(&call(&agent, "diff", diff).await),
            ("mcp.not-running".to_owned(), NOT_RUNNING.to_owned())
        );
    }
}

#[tokio::test]
async fn without_an_app_an_unknown_tool_and_bad_arguments_are_answered_as_the_app_answers_them() {
    let world = World::new().await;
    let client = world.client("mine", Namespaces::All);
    let (_home, path) = socket();
    let served = world.connect(&client.to_string()).await;

    for discovering in [false, true] {
        let agent = bounded(attach(&path, &client.to_string(), discovering)).await;
        let unknown = invalid(&agent, "delete", json!({})).await;
        let ServiceError::McpError(error) = unknown else {
            panic!("a protocol error");
        };
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS, "{discovering}");

        for (tool, arguments) in [
            ("list", json!({"kind": "pods"})),
            ("contexts", json!({"context": "kind-a"})),
        ] {
            let told = call(&agent, tool, arguments.clone()).await;
            let (code, reason) = refusal(&told);
            assert_eq!(code, "mcp.invalid-argument", "{tool} {discovering}");
            let (served_code, served_reason) = refusal(&call(&served, tool, arguments).await);
            assert_eq!((code, reason), (served_code, served_reason), "{tool}");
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
    assert_eq!(agent.list_all_tools().await.unwrap().len(), 10);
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

async fn app(world: &World, path: &Path) -> JoinHandle<()> {
    let mut listener = listen(path).await.unwrap();
    let server = world.server.clone();
    tokio::spawn(async move {
        let connection = listener.accept().await.unwrap();
        server
            .serve(
                connection.client.as_str(),
                connection.session,
                connection.stream,
            )
            .await;
    })
}

#[tokio::test]
async fn an_app_that_closes_mid_session_leaves_the_shim_answering_and_the_one_that_returns_takes_the_next_call()
 {
    let world = World::new().await;
    let client = world.client("mine", Namespaces::All).to_string();
    for discovering in [false, true] {
        let (_home, path) = socket();
        let first = app(&world, &path).await;
        let agent = bounded(attach(&path, &client, discovering)).await;
        let contexts = data(&call(&agent, "contexts", json!({})).await);
        assert_eq!(contexts["contexts"][0]["grant"]["namespaces"], "all");

        first.abort();
        let _ = first.await;
        for _ in 0..2 {
            let told = call(&agent, "contexts", json!({})).await;
            assert_eq!(
                refusal(&told),
                ("mcp.not-running".to_owned(), NOT_RUNNING.to_owned()),
                "{discovering}"
            );
        }

        let _second = app(&world, &path).await;
        let contexts = data(&call(&agent, "contexts", json!({})).await);
        assert_eq!(
            contexts["contexts"][0]["grant"]["namespaces"], "all",
            "{discovering}"
        );
    }
}

#[tokio::test]
async fn every_connection_of_one_shim_carries_its_session_and_another_shim_has_its_own() {
    let (_home, path) = socket();
    let mut listener = listen(&path).await.unwrap();
    let mut agent = shim(&path);
    let first = bounded(listener.accept()).await.unwrap();
    let (from_agent, mut to_agent) = split(first.stream);
    let mut from_agent = BufReader::new(from_agent);
    agent.write.write_all(INITIALIZE.as_bytes()).await.unwrap();
    assert_eq!(heard(&mut from_agent, 1).await, [INITIALIZE]);
    to_agent
        .write_all(answer(1, "app").as_bytes())
        .await
        .unwrap();
    assert_eq!(line(&mut agent.read).await["id"], 1);
    agent.write.write_all(CALL.as_bytes()).await.unwrap();
    assert_eq!(heard(&mut from_agent, 1).await, [CALL]);
    drop((from_agent, to_agent, listener));
    assert_eq!(line(&mut agent.read).await["id"], 3);

    let mut listener = listen(&path).await.unwrap();
    agent.write.write_all(LATER_PING.as_bytes()).await.unwrap();
    let second = bounded(listener.accept()).await.unwrap();
    assert_eq!(second.session, first.session);

    let (_other_home, other_path) = socket();
    let mut other_listener = listen(&other_path).await.unwrap();
    let _other = shim(&other_path);
    let other = bounded(other_listener.accept()).await.unwrap();
    assert_ne!(other.session, first.session);
}

#[tokio::test]
async fn requests_sent_as_the_app_closes_are_answered_once_each_and_the_next_app_takes_the_one_after()
 {
    for round in 0..24 {
        let (_home, path) = socket();
        let mut listener = listen(&path).await.unwrap();
        let mut agent = shim(&path);
        let connection = listener.accept().await.unwrap();
        let (from_agent, mut to_agent) = split(connection.stream);
        let mut from_agent = BufReader::new(from_agent);
        agent.write.write_all(INITIALIZE.as_bytes()).await.unwrap();
        assert_eq!(heard(&mut from_agent, 1).await, [INITIALIZE]);
        to_agent
            .write_all(answer(1, "app").as_bytes())
            .await
            .unwrap();
        assert_eq!(line(&mut agent.read).await["id"], 1);
        agent.write.write_all(INITIALIZED.as_bytes()).await.unwrap();
        assert_eq!(heard(&mut from_agent, 1).await, [INITIALIZED]);

        drop((from_agent, to_agent, listener));
        agent.write.write_all(PING.as_bytes()).await.unwrap();
        assert_eq!(
            line(&mut agent.read).await,
            json!({"jsonrpc": "2.0", "id": 2, "result": {}}),
            "{round}"
        );

        let mut listener = listen(&path).await.unwrap();
        agent.write.write_all(LATER_CALL.as_bytes()).await.unwrap();
        let connection = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap_or_else(|_| panic!("the call that follows finds the app again: {round}"))
            .unwrap();
        let (from_agent, mut to_agent) = split(connection.stream);
        let mut from_agent = BufReader::new(from_agent);
        assert_eq!(heard(&mut from_agent, 1).await, [INITIALIZE]);
        to_agent
            .write_all(answer(1, "replayed").as_bytes())
            .await
            .unwrap();
        assert_eq!(
            heard(&mut from_agent, 2).await,
            [INITIALIZED, LATER_CALL],
            "{round}"
        );
        to_agent
            .write_all(answer(6, "answered").as_bytes())
            .await
            .unwrap();
        let told = line(&mut agent.read).await;
        assert_eq!(told["id"], 6, "{round}");
        assert_eq!(told["result"]["marker"], "answered", "{round}");

        agent.write.shutdown().await.unwrap();
        drop((from_agent, to_agent, listener));
        let mut rest = String::new();
        bounded(agent.read.read_line(&mut rest)).await.unwrap();
        assert_eq!(rest, "", "{round}");
        bounded(agent.ended).await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn an_answer_the_app_wrote_before_it_closed_reaches_the_agent_when_its_next_line_finds_the_app_gone()
 {
    for round in 0..12 {
        let (_home, path) = socket();
        let mut listener = listen(&path).await.unwrap();
        let mut agent = shim(&path);
        let connection = listener.accept().await.unwrap();
        let (from_agent, mut to_agent) = split(connection.stream);
        let mut from_agent = BufReader::new(from_agent);
        agent.write.write_all(INITIALIZE.as_bytes()).await.unwrap();
        assert_eq!(heard(&mut from_agent, 1).await, [INITIALIZE]);
        to_agent
            .write_all(answer(1, "app").as_bytes())
            .await
            .unwrap();
        assert_eq!(line(&mut agent.read).await["id"], 1);
        agent.write.write_all(INITIALIZED.as_bytes()).await.unwrap();
        agent.write.write_all(CALL.as_bytes()).await.unwrap();
        assert_eq!(heard(&mut from_agent, 2).await, [INITIALIZED, CALL]);

        to_agent
            .write_all(answer(3, "app").as_bytes())
            .await
            .unwrap();
        drop((from_agent, to_agent, listener));
        agent.write.write_all(PING.as_bytes()).await.unwrap();

        let told = line(&mut agent.read).await;
        assert_eq!(told["id"], 3, "{round}");
        assert_eq!(told["result"]["marker"], "app", "{round}");
        assert_eq!(
            line(&mut agent.read).await,
            json!({"jsonrpc": "2.0", "id": 2, "result": {}}),
            "{round}"
        );
        agent.write.shutdown().await.unwrap();
        let mut rest = String::new();
        bounded(agent.read.read_line(&mut rest)).await.unwrap();
        assert_eq!(rest, "", "{round}");
        bounded(agent.ended).await.unwrap().unwrap();
    }
}

const PING: &str = "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n";
const LATER_PING: &str = "{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"ping\"}\n";
const LATER_CALL: &str = "{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tools/call\",\"params\":{\"name\":\"contexts\",\"arguments\":{}}}\n";

struct Shim {
    read: BufReader<ReadHalf<DuplexStream>>,
    write: WriteHalf<DuplexStream>,
    ended: JoinHandle<Result<(), ShimError>>,
}

fn shim(path: &Path) -> Shim {
    let client: ClientText = "k3j9x".parse().unwrap();
    let (agent_end, shim_end) = duplex(1 << 16);
    let (input, output) = split(shim_end);
    let path = path.to_owned();
    let (read, write) = split(agent_end);
    Shim {
        read: BufReader::new(read),
        write,
        ended: tokio::spawn(async move { run(&path, &client, input, output).await }),
    }
}

async fn heard(app: &mut (impl AsyncBufReadExt + Unpin), lines: usize) -> Vec<String> {
    let mut heard = Vec::new();
    for _ in 0..lines {
        let mut next = String::new();
        bounded(app.read_line(&mut next)).await.unwrap();
        heard.push(next);
    }
    heard
}

fn answer(id: u32, marker: &str) -> String {
    format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"marker\":\"{marker}\"}}}}\n")
}

#[tokio::test]
async fn a_request_in_flight_when_the_app_closes_is_answered_once_and_the_app_that_returns_hears_the_handshake_again()
 {
    let (_home, path) = socket();
    let mut listener = listen(&path).await.unwrap();
    let mut agent = shim(&path);
    let connection = listener.accept().await.unwrap();
    let (from_agent, mut to_agent) = split(connection.stream);
    let mut from_agent = BufReader::new(from_agent);

    agent.write.write_all(INITIALIZE.as_bytes()).await.unwrap();
    assert_eq!(heard(&mut from_agent, 1).await, [INITIALIZE]);
    to_agent
        .write_all(answer(1, "app").as_bytes())
        .await
        .unwrap();
    assert_eq!(line(&mut agent.read).await["result"]["marker"], "app");
    agent.write.write_all(INITIALIZED.as_bytes()).await.unwrap();
    agent.write.write_all(PING.as_bytes()).await.unwrap();
    assert_eq!(heard(&mut from_agent, 2).await, [INITIALIZED, PING]);
    to_agent
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}\n")
        .await
        .unwrap();
    assert_eq!(line(&mut agent.read).await["id"], 2);

    agent.write.write_all(CALL.as_bytes()).await.unwrap();
    assert_eq!(heard(&mut from_agent, 1).await, [CALL]);
    drop((from_agent, to_agent, listener));

    let told = line(&mut agent.read).await;
    assert_eq!(told["id"], 3);
    assert_eq!(told["result"]["isError"], true);
    assert!(
        told["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("mcp.not-running"),
        "{told}"
    );
    agent.write.write_all(LATER_PING.as_bytes()).await.unwrap();
    assert_eq!(
        line(&mut agent.read).await,
        json!({"jsonrpc": "2.0", "id": 5, "result": {}})
    );

    let mut listener = listen(&path).await.unwrap();
    let app = async {
        let connection = listener.accept().await.unwrap();
        assert_eq!(connection.client.as_str(), "k3j9x");
        let (from_agent, mut to_agent) = split(connection.stream);
        let mut from_agent = BufReader::new(from_agent);
        let mut heard_again = heard(&mut from_agent, 1).await;
        to_agent
            .write_all(answer(1, "replayed").as_bytes())
            .await
            .unwrap();
        heard_again.extend(heard(&mut from_agent, 2).await);
        to_agent
            .write_all(answer(6, "answered").as_bytes())
            .await
            .unwrap();
        heard_again
    };
    let agent_side = async {
        agent.write.write_all(LATER_CALL.as_bytes()).await.unwrap();
        let said = line(&mut agent.read).await;
        agent.write.shutdown().await.unwrap();
        said
    };
    let (heard_again, said) = bounded(async { tokio::join!(app, agent_side) }).await;
    assert_eq!(heard_again, [INITIALIZE, INITIALIZED, LATER_CALL]);
    assert_eq!(said["id"], 6);
    assert_eq!(said["result"]["marker"], "answered");
    bounded(agent.ended).await.unwrap().unwrap();
}

#[tokio::test]
async fn an_app_that_closes_after_the_input_did_leaves_the_shim_ending_without_another_word() {
    let (_home, path) = socket();
    for (sent, answered) in [
        (vec![INITIALIZE], false),
        (vec![INITIALIZE, INITIALIZED, CALL], true),
    ] {
        let mut listener = listen(&path).await.unwrap();
        let mut agent = shim(&path);
        let connection = listener.accept().await.unwrap();
        let (from_agent, mut to_agent) = split(connection.stream);
        let mut from_agent = BufReader::new(from_agent);
        for line in &sent {
            agent.write.write_all(line.as_bytes()).await.unwrap();
        }
        agent.write.shutdown().await.unwrap();
        assert_eq!(heard(&mut from_agent, sent.len()).await, sent);
        if answered {
            to_agent
                .write_all(answer(1, "app").as_bytes())
                .await
                .unwrap();
        }
        drop((from_agent, to_agent, listener));

        if answered {
            assert_eq!(line(&mut agent.read).await["result"]["marker"], "app");
        }
        let mut rest = String::new();
        bounded(agent.read.read_line(&mut rest)).await.unwrap();
        assert_eq!(rest, "", "{sent:?}");
        bounded(agent.ended).await.unwrap().unwrap();
        std::fs::remove_file(&path).unwrap();
    }
}

const ESCAPED_CALL: &str = "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools\\/call\",\"params\":{\"name\":\"contexts\",\"arguments\":{}}}\n";

#[tokio::test]
async fn a_request_whose_method_is_written_with_escapes_finds_the_app_as_any_request_does() {
    let (_home, path) = socket();
    let mut agent = shim(&path);
    agent.write.write_all(INITIALIZE.as_bytes()).await.unwrap();
    assert_eq!(line(&mut agent.read).await["id"], 1);

    let mut listener = listen(&path).await.unwrap();
    agent
        .write
        .write_all(ESCAPED_CALL.as_bytes())
        .await
        .unwrap();
    let connection = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .expect("the call finds the app")
        .unwrap();
    let (from_agent, mut to_agent) = split(connection.stream);
    let mut from_agent = BufReader::new(from_agent);
    assert_eq!(heard(&mut from_agent, 1).await, [INITIALIZE]);
    to_agent
        .write_all(answer(1, "replayed").as_bytes())
        .await
        .unwrap();
    assert_eq!(heard(&mut from_agent, 1).await, [ESCAPED_CALL]);
    to_agent
        .write_all(answer(3, "answered").as_bytes())
        .await
        .unwrap();
    assert_eq!(line(&mut agent.read).await["result"]["marker"], "answered");
    agent.write.shutdown().await.unwrap();
    bounded(agent.ended).await.unwrap().unwrap();
}

const CANCEL: &str = "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\",\"params\":{\"requestId\":3,\"reason\":\"x\"}}\n";

#[tokio::test]
async fn a_request_the_agent_cancelled_is_not_answered_when_the_app_closes() {
    let (_home, path) = socket();
    let mut listener = listen(&path).await.unwrap();
    let mut agent = shim(&path);
    let connection = listener.accept().await.unwrap();
    let (from_agent, mut to_agent) = split(connection.stream);
    let mut from_agent = BufReader::new(from_agent);

    agent.write.write_all(INITIALIZE.as_bytes()).await.unwrap();
    assert_eq!(heard(&mut from_agent, 1).await, [INITIALIZE]);
    to_agent
        .write_all(answer(1, "app").as_bytes())
        .await
        .unwrap();
    assert_eq!(line(&mut agent.read).await["id"], 1);
    for sent in [INITIALIZED, CALL, CANCEL] {
        agent.write.write_all(sent.as_bytes()).await.unwrap();
    }
    assert_eq!(heard(&mut from_agent, 3).await, [INITIALIZED, CALL, CANCEL]);
    drop((from_agent, to_agent, listener));

    agent.write.write_all(LATER_PING.as_bytes()).await.unwrap();
    assert_eq!(
        line(&mut agent.read).await,
        json!({"jsonrpc": "2.0", "id": 5, "result": {}})
    );
    agent.write.shutdown().await.unwrap();
    bounded(agent.ended).await.unwrap().unwrap();
}

#[tokio::test]
async fn an_app_that_closes_while_it_hears_the_handshake_again_leaves_the_call_that_found_it_an_answer()
 {
    let (_home, path) = socket();
    let mut agent = shim(&path);
    agent.write.write_all(INITIALIZE.as_bytes()).await.unwrap();
    assert_eq!(line(&mut agent.read).await["id"], 1);
    agent.write.write_all(INITIALIZED.as_bytes()).await.unwrap();

    let mut listener = listen(&path).await.unwrap();
    agent.write.write_all(CALL.as_bytes()).await.unwrap();
    let connection = bounded(listener.accept()).await.unwrap();
    let mut from_agent = BufReader::new(connection.stream);
    assert_eq!(heard(&mut from_agent, 1).await, [INITIALIZE]);
    drop((from_agent, listener));

    let told = line(&mut agent.read).await;
    assert_eq!(told["id"], 3);
    assert!(told.to_string().contains("mcp.not-running"), "{told}");
    agent.write.shutdown().await.unwrap();
    bounded(agent.ended).await.unwrap().unwrap();
}

#[tokio::test]
async fn a_listener_that_accepts_and_closes_at_once_leaves_the_shim_answering_each_round() {
    let (_home, path) = socket();
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let closing = std::thread::spawn({
        let stop = Arc::clone(&stop);
        move || {
            for connection in listener.incoming() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                drop(connection);
            }
        }
    });

    for round in 0..100 {
        let mut agent = shim(&path);
        agent.write.write_all(INITIALIZE.as_bytes()).await.unwrap();
        assert_eq!(line(&mut agent.read).await["id"], 1, "{round}");
        agent.write.shutdown().await.unwrap();
        bounded(agent.ended).await.unwrap().unwrap();
    }
    stop.store(true, Ordering::Relaxed);
    let _ = std::os::unix::net::UnixStream::connect(&path);
    closing.join().unwrap();
}
