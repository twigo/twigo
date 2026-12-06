//! The gate in the stack of real clients, over a local HTTP server that says
//! what reached it.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use http::Request;
use kube::Config;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use twigo_ipc::{ErrorKind, Mode, Namespaces};
use twigo_kube::client::{Actor, Budgets, Clients, Options};
use twigo_kube::errors;
use twigo_kube::testing::planned;
use twigo_policy::{ClusterDigest, Policy, Steward};

#[derive(Clone)]
struct Server {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
    agents: Arc<Mutex<Vec<Vec<String>>>>,
    /// Requests whose path ends in `/hold` wait for it.
    release: Arc<Notify>,
}

impl Server {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Self {
            port: listener.local_addr().unwrap().port(),
            seen: Arc::default(),
            agents: Arc::default(),
            release: Arc::new(Notify::new()),
        };
        let serving = server.clone();
        tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                tokio::spawn(serving.clone().serve(socket));
            }
        });
        server
    }

    async fn serve(self, mut socket: tokio::net::TcpStream) {
        let mut request = Vec::new();
        let mut buffer = [0; 4096];
        loop {
            match socket.read(&mut buffer).await {
                Ok(0) | Err(_) => return,
                Ok(read) => request.extend_from_slice(&buffer[..read]),
            }
            while let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&request[..end]).into_owned();
                request.drain(..end + 4);
                let line = head.lines().next().unwrap_or_default();
                let line = line.trim_end_matches(" HTTP/1.1").to_owned();
                let hold = line.ends_with("/hold");
                let agents = head
                    .lines()
                    .filter_map(|header| header.split_once(": "))
                    .filter(|(name, _)| name.eq_ignore_ascii_case("user-agent"))
                    .map(|(_, value)| value.to_owned())
                    .collect();
                self.agents.lock().unwrap().push(agents);
                self.seen.lock().unwrap().push(line);
                if hold {
                    self.release.notified().await;
                }
                let answer = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}";
                if socket.write_all(answer.as_bytes()).await.is_err() {
                    return;
                }
            }
        }
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }

    fn clients(&self, path: &str, policy: &Arc<Policy>, budgets: Budgets) -> Clients {
        let url = format!("http://127.0.0.1:{}{path}", self.port);
        Clients::new(
            &Config::new(url.parse().unwrap()),
            policy.gate("c", Actor::Ui),
            Options {
                budgets,
                ..Options::default()
            },
        )
        .unwrap()
    }
}

fn in_mode(mode: Mode) -> Arc<Policy> {
    let policy = Policy::open();
    policy.set_mode("c", Some(mode)).unwrap();
    policy
}

async fn send(client: &kube::Client, method: &str, uri: &str) -> Result<String, kube::Error> {
    let request = Request::builder().method(method).uri(uri);
    client.request_text(request.body(Vec::new()).unwrap()).await
}

const EXEC: &str = "/api/v1/namespaces/a/pods/p/exec";
const CONFIGMAPS: &str = "/api/v1/namespaces/a/configmaps";

#[tokio::test]
async fn both_clients_are_gated_and_read_the_path_from_the_api_server_s_root() {
    let server = Server::start().await;
    let policy = in_mode(Mode::ReadOnly);
    let clients = server.clients("/k8s/clusters/c1", &policy, Budgets::default());

    for (client, method, uri) in [
        (&clients.api, "POST", CONFIGMAPS),
        (&clients.api, "POST", EXEC),
        (&clients.sessions, "POST", EXEC),
        (&clients.sessions, "POST", CONFIGMAPS),
    ] {
        let refused = send(client, method, uri).await.unwrap_err();
        assert_eq!(
            errors::request(&refused).kind,
            ErrorKind::Permissions,
            "{uri}"
        );
    }
    assert_eq!(server.seen(), Vec::<String>::new());

    send(&clients.api, "GET", "/api/v1/pods").await.unwrap();
    send(&clients.sessions, "GET", "/api/v1/pods")
        .await
        .unwrap();
    assert_eq!(
        server.seen(),
        [
            "GET /k8s/clusters/c1/api/v1/pods",
            "GET /k8s/clusters/c1/api/v1/pods"
        ]
    );
}

#[tokio::test]
async fn a_relock_reaches_a_request_waiting_in_the_counter_of_real_clients() {
    let server = Server::start().await;
    let policy = in_mode(Mode::ReadOnly);
    policy.unlock("c").unwrap();
    let budgets = Budgets {
        requests: 1,
        ..Budgets::default()
    };
    let clients = server.clients("", &policy, budgets);

    let holder = {
        let api = clients.api.clone();
        tokio::spawn(async move { send(&api, "GET", "/hold").await })
    };
    let mut usage = clients.usage();
    usage
        .wait_for(|usage| usage.requests.held == 1)
        .await
        .unwrap();
    let write = {
        let api = planned(&clients, &policy, &[("POST", CONFIGMAPS)]).api;
        tokio::spawn(async move { send(&api, "POST", CONFIGMAPS).await })
    };
    let queued = usage.wait_for(|usage| usage.requests.queued == 1);
    tokio::time::timeout(Duration::from_secs(5), queued)
        .await
        .expect("the write waits for the stream")
        .unwrap();

    policy.relock("c");
    while server.seen().is_empty() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    server.release.notify_one();
    holder.await.unwrap().unwrap();
    let refused = write.await.unwrap().unwrap_err();
    assert_eq!(errors::request(&refused).kind, ErrorKind::Permissions);
    assert_eq!(server.seen(), ["GET /hold"]);
}

#[tokio::test]
async fn another_actor_s_clients_share_the_counter_and_keep_their_own_rules() {
    let server = Server::start().await;
    let policy = in_mode(Mode::Guarded);
    let clients = server.clients("", &policy, Budgets::default());
    let terminal = clients.actor(Actor::Terminal);

    assert!(send(&terminal.api, "POST", CONFIGMAPS).await.is_err());
    assert!(send(&terminal.sessions, "POST", EXEC).await.is_err());
    assert_eq!(server.seen(), Vec::<String>::new());
    send(&terminal.api, "GET", "/api/v1/pods").await.unwrap();
    let run = planned(&clients, &policy, &[("POST", CONFIGMAPS)]);
    send(&run.api, "POST", CONFIGMAPS).await.unwrap();
    assert_eq!(server.seen().len(), 2);
    assert_eq!(clients.usage().borrow().requests.held, 0);
}

#[tokio::test]
async fn an_agent_reads_only_the_cluster_its_clients_reach_where_its_grant_names_it() {
    let server = Server::start().await;
    let policy = in_mode(Mode::ReadWrite);
    let clients = server.clients("", &policy, Budgets::default());
    let steward = Steward::of(&policy);
    let client = steward.make_client("an agent").unwrap();
    let agent = clients.actor(Actor::Mcp(client));
    let give = |cluster| {
        steward
            .give(client, "c", cluster, Namespaces::All, false)
            .unwrap();
    };

    give(ClusterDigest::of(
        "https://127.0.0.1:1 trusting any certificate",
    ));
    for client in [&agent.api, &agent.sessions] {
        let refused = send(client, "GET", "/api/v1/pods").await.unwrap_err();
        assert_eq!(errors::request(&refused).kind, ErrorKind::Permissions);
    }
    assert_eq!(server.seen(), Vec::<String>::new());

    give(clients.cluster().digest());
    for client in [&agent.api, &agent.sessions] {
        send(client, "GET", "/api/v1/pods").await.unwrap();
    }
    assert_eq!(server.seen(), ["GET /api/v1/pods", "GET /api/v1/pods"]);
    let mcp = vec![format!("twigo/{} (mcp)", env!("CARGO_PKG_VERSION"))];
    assert_eq!(*server.agents.lock().unwrap(), [mcp.clone(), mcp]);
}

#[tokio::test]
async fn every_actor_s_clients_read_who_serves_a_group_version_as_the_ui() {
    let server = Server::start().await;
    let policy = in_mode(Mode::ReadOnly);
    let clients = server.clients("", &policy, Budgets::default());
    let steward = Steward::of(&policy);
    let client = steward.make_client("an agent").unwrap();
    let a = Namespaces::Only(["a".to_owned()].into());
    let digest = clients.cluster().digest();
    steward.give(client, "c", digest, a, false).unwrap();
    let agent = clients.actor(Actor::Mcp(client));
    let terminal = clients.actor(Actor::Terminal);

    for (actor, version) in [(&clients, "v1"), (&agent, "v2"), (&terminal, "v3")] {
        actor.server("example.com", version).await;
    }

    let read =
        |version| format!("GET /apis/apiregistration.k8s.io/v1/apiservices/{version}.example.com");
    assert_eq!(server.seen(), [read("v1"), read("v2"), read("v3")]);
    let ui = vec![format!("twigo/{} (ui)", env!("CARGO_PKG_VERSION"))];
    assert_eq!(*server.agents.lock().unwrap(), [ui.clone(), ui.clone(), ui]);
    let made = policy.client(client).unwrap().unwrap();
    assert_eq!(made.contexts()["c"].used(), None);
}

#[tokio::test]
async fn every_request_says_it_is_twigo_s_and_whose_after_what_it_came_with() {
    let server = Server::start().await;
    let policy = in_mode(Mode::ReadWrite);
    let clients = server.clients("", &policy, Budgets::default());
    let terminal = clients.actor(Actor::Terminal);
    for client in [
        &clients.api,
        &clients.sessions,
        &terminal.api,
        &terminal.sessions,
    ] {
        send(client, "GET", "/api/v1/pods").await.unwrap();
    }
    let came = "kubectl/v1.34.1 (darwin/arm64) kubernetes/0000000";
    let request = Request::get("/api/v1/pods")
        .header("user-agent", came)
        .body(Vec::new())
        .unwrap();
    terminal.api.request_text(request).await.unwrap();

    let version = env!("CARGO_PKG_VERSION");
    let ui = vec![format!("twigo/{version} (ui)")];
    let theirs = vec![format!("twigo/{version} (terminal)")];
    let appended = vec![format!("{came} twigo/{version} (terminal)")];
    assert_eq!(
        *server.agents.lock().unwrap(),
        [ui.clone(), ui, theirs.clone(), theirs, appended]
    );
}
