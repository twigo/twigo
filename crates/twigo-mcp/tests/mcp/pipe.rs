use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
use tokio::time::Instant;
use twigo_mcp::{ClientText, listen, run};

pub(crate) fn socket() -> (TempDir, PathBuf) {
    let home = tempfile::Builder::new().prefix("tw").tempdir().unwrap();
    fs::set_permissions(home.path(), Permissions::from_mode(0o700)).unwrap();
    let path = home.path().join("mcp.sock");
    (home, path)
}

fn known() -> ClientText {
    "k3j9x".parse().unwrap()
}

pub(crate) async fn bounded<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(60), work)
        .await
        .unwrap()
}

fn bytes(seed: u8, len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| seed.wrapping_add(i as u8).wrapping_mul(31))
        .collect()
}

#[tokio::test]
async fn the_app_gets_the_client_and_bytes_go_both_ways_unchanged() {
    let (_home, path) = socket();
    let client = known();
    let mut listener = listen(&path).await.unwrap();
    let (mut agent_out, shim_in) = duplex(4096);
    let (shim_out, mut agent_in) = duplex(4096);
    let request = [bytes(1, 300_000), b"\n".to_vec()].concat();
    let answer = [bytes(7, 300_000), b"\n".to_vec()].concat();

    let shim = run(&path, &client, shim_in, shim_out);
    let agent_writes = async {
        agent_out.write_all(&request).await.unwrap();
        agent_out.shutdown().await.unwrap();
    };
    let agent_reads = async {
        let mut got = vec![0; answer.len()];
        agent_in.read_exact(&mut got).await.unwrap();
        got
    };
    let app = async {
        let mut connection = listener.accept().await.unwrap();
        assert_eq!(connection.client, client);
        let (mut read, mut write) = connection.stream.split();
        let reads = async {
            let mut got = Vec::new();
            read.read_to_end(&mut got).await.unwrap();
            got
        };
        let writes = async {
            write.write_all(&answer).await.unwrap();
        };
        let (got, ()) = tokio::join!(reads, writes);
        write.shutdown().await.unwrap();
        got
    };

    let (shim, (), got_by_agent, got_by_app) =
        bounded(async { tokio::join!(shim, agent_writes, agent_reads, app) }).await;
    shim.unwrap();
    assert!(
        got_by_app == request,
        "the app's bytes differ from the agent's"
    );
    assert!(
        got_by_agent == answer,
        "the agent's bytes differ from the app's"
    );
}

#[tokio::test]
async fn the_answer_in_flight_when_the_input_closes_still_reaches_the_agent() {
    let (_home, path) = socket();
    let client = known();
    let mut listener = listen(&path).await.unwrap();
    let (mut agent_out, shim_in) = duplex(4096);
    let (shim_out, mut agent_in) = duplex(4096);

    let shim = run(&path, &client, shim_in, shim_out);
    let agent = async {
        agent_out.write_all(b"request\n").await.unwrap();
        agent_out.shutdown().await.unwrap();
        let mut got = Vec::new();
        agent_in.read_to_end(&mut got).await.unwrap();
        got
    };
    let app = async {
        let mut connection = listener.accept().await.unwrap();
        let mut request = Vec::new();
        connection.stream.read_to_end(&mut request).await.unwrap();
        assert_eq!(request, b"request\n");
        connection.stream.write_all(b"answer\n").await.unwrap();
    };

    let (shim, got, ()) = bounded(async { tokio::join!(shim, agent, app) }).await;
    shim.unwrap();
    assert_eq!(got, b"answer\n");
}

#[tokio::test(start_paused = true)]
async fn the_shim_stops_a_second_after_its_input_closed_on_an_app_that_stays_silent() {
    let (_home, path) = socket();
    let client = known();
    let mut listener = listen(&path).await.unwrap();
    let (mut agent_out, shim_in) = duplex(4096);
    let (shim_out, _agent_in) = duplex(4096);

    let shim = async {
        let started = Instant::now();
        let ended = run(&path, &client, shim_in, shim_out).await;
        (ended, started.elapsed())
    };
    let agent = async { agent_out.shutdown().await.unwrap() };
    let app = async {
        let connection = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(10)).await;
        drop(connection);
    };

    let ((ended, waited), (), ()) = bounded(async { tokio::join!(shim, agent, app) }).await;
    ended.unwrap();
    assert!(
        waited >= Duration::from_secs(1) && waited < Duration::from_secs(2),
        "{waited:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn an_app_that_stays_silent_after_the_input_closed_is_not_answered_for() {
    let (_home, path) = socket();
    let client = known();
    let mut listener = listen(&path).await.unwrap();
    let (mut agent_out, shim_in) = duplex(4096);
    let (shim_out, mut agent_in) = duplex(4096);

    let shim = run(&path, &client, shim_in, shim_out);
    let agent = async {
        agent_out
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\"}\n")
            .await
            .unwrap();
        agent_out.shutdown().await.unwrap();
    };
    let app = async {
        let connection = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(10)).await;
        drop(connection);
    };

    let (shim, (), ()) = bounded(async { tokio::join!(shim, agent, app) }).await;
    shim.unwrap();
    let mut got = Vec::new();
    agent_in.read_to_end(&mut got).await.unwrap();
    assert_eq!(got, b"");
}
