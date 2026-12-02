//! The gate in the clients' stack, over a server that counts what reaches it.

use std::convert::Infallible;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use http::{Request, Response};
use http_body_util::Full;
use jiff::SignedDuration;
use tokio::sync::Notify;
use twigo_ipc::{BlockReason, ErrorCode, ErrorKind, Mode, ModeSource, RequestClass};
use twigo_policy::{Audit, Metadata, Policy, PolicyFile, Protection};

use super::*;
use crate::errors;
use crate::testing::planned;

#[derive(Clone, Default)]
struct Server {
    requests: Arc<Mutex<Vec<String>>>,
    /// Requests to `/hold` wait for it.
    release: Arc<Notify>,
}

impl Server {
    fn clients(&self, budgets: Budgets, gate: Gate) -> Clients {
        let server = self.clone();
        let service = tower::service_fn(move |request: Request<Body>| {
            let server = server.clone();
            async move {
                let line = format!("{} {}", request.method(), request.uri());
                server.requests.lock().unwrap().push(line);
                if request.uri().path() == "/hold" {
                    server.release.notified().await;
                }
                Ok::<_, Infallible>(Response::new(Full::new(Bytes::from_static(b"{}"))))
            }
        });
        let config = Config::new(http::Uri::from_static("https://fake.invalid"));
        let options = Options {
            budgets,
            ..Options::default()
        };
        Clients::piped(&config, gate, options, Pipe::new(service)).unwrap()
    }

    fn seen(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }

    fn reached(&self, line: &str) -> impl Future<Output = ()> + use<> {
        let requests = Arc::clone(&self.requests);
        let line = line.to_owned();
        async move {
            while !requests.lock().unwrap().contains(&line) {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
    }
}

fn in_mode(mode: Mode) -> Arc<Policy> {
    audited(mode, Audit::off())
}

fn audited(mode: Mode, audit: Audit) -> Arc<Policy> {
    let (policy, _) = Policy::new(
        PolicyFile::default(),
        |_| Some(Metadata::default()),
        Protection::default(),
        audit,
    );
    policy.set_mode("c", Some(mode)).unwrap();
    policy
}

async fn send(client: &Client, method: &str, uri: &str) -> Result<String, kube::Error> {
    let request = Request::builder().method(method).uri(uri);
    client.request_text(request.body(Vec::new()).unwrap()).await
}

const CONFIGMAPS: &str = "/api/v1/namespaces/a/configmaps";
const EXEC: &str = "/api/v1/namespaces/a/pods/p/exec";

#[tokio::test]
async fn a_write_in_a_read_only_context_never_reaches_the_server() {
    let server = Server::default();
    let policy = in_mode(Mode::ReadOnly);
    let clients = server.clients(Budgets::default(), policy.gate("c", Actor::Ui));
    let clients = planned(&clients, &policy, &[("POST", CONFIGMAPS), ("POST", EXEC)]);
    let usage = clients.usage();

    let refused = send(&clients.api, "POST", CONFIGMAPS).await.unwrap_err();
    assert_eq!(server.seen(), Vec::<String>::new());
    assert_eq!(*usage.borrow(), Usage::default(), "it took no stream");

    let error = errors::request(&refused);
    assert_eq!(error.kind, ErrorKind::Permissions);
    let blocked = error.blocked.unwrap();
    assert_eq!(blocked.mode, Mode::ReadOnly);
    assert_eq!(blocked.source, ModeSource::User { overrides: None });
    assert_eq!(blocked.class, RequestClass::Write);
    assert_eq!(blocked.reason, BlockReason::Mode);
    assert_eq!(blocked.verb, "create");
    assert_eq!(blocked.target, "configmaps in a");

    let refused = send(&clients.sessions, "POST", EXEC).await.unwrap_err();
    assert_eq!(errors::request(&refused).kind, ErrorKind::Permissions);
    assert_eq!(server.seen(), Vec::<String>::new());
}

#[tokio::test]
async fn the_ui_s_own_clients_send_no_write_or_exec_and_the_log_notes_the_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("audit.jsonl");
    let policy = audited(Mode::ReadWrite, Audit::open(&path));
    let server = Server::default();
    let clients = server.clients(Budgets::default(), policy.gate("c", Actor::Ui));
    let usage = clients.usage();

    for (client, uri) in [(&clients.api, CONFIGMAPS), (&clients.sessions, EXEC)] {
        let refused = send(client, "POST", uri).await.unwrap_err();
        let error = errors::request(&refused);
        assert_eq!(error.code, ErrorCode::PolicyBlocked, "{uri}");
        assert_eq!(
            error.blocked.unwrap().reason,
            BlockReason::Unplanned,
            "{uri}"
        );
    }
    assert_eq!(server.seen(), Vec::<String>::new());
    assert_eq!(*usage.borrow(), Usage::default(), "they took no stream");

    let logged = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<serde_json::Value> = logged
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let [line] = lines.as_slice() else {
        panic!("{logged}");
    };
    let mut line = line.clone();
    line.as_object_mut().unwrap().remove("at");
    assert_eq!(
        line,
        serde_json::json!({
            "event": "request", "context": "c", "actor": "ui", "verb": "create",
            "target": "configmaps in a", "class": "write", "mode": "read-write",
            "blocked": "unplanned",
        })
    );
}

#[tokio::test]
async fn reads_and_dry_runs_pass_in_every_mode() {
    for mode in [Mode::ReadWrite, Mode::Guarded, Mode::ReadOnly] {
        let server = Server::default();
        let clients = server.clients(Budgets::default(), in_mode(mode).gate("c", Actor::Ui));
        let dry_run = format!("{CONFIGMAPS}?dryRun=All");
        let review = "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews";
        send(&clients.api, "GET", "/api/v1/pods").await.unwrap();
        send(&clients.api, "POST", &dry_run).await.unwrap();
        send(&clients.api, "POST", review).await.unwrap();
        send(&clients.sessions, "GET", "/api/v1/pods")
            .await
            .unwrap();
        assert_eq!(server.seen().len(), 4, "{mode:?}");
    }
}

/// The write waits for the only request stream while the first holds it,
/// and what happens to the mode meanwhile decides its fate.
async fn wait_for_a_stream(
    audit: Audit,
    change: impl FnOnce(&Policy),
) -> (Server, Result<String, kube::Error>) {
    let server = Server::default();
    let policy = audited(Mode::ReadOnly, audit);
    policy.unlock("c").unwrap();
    let budgets = Budgets {
        requests: 1,
        ..Budgets::default()
    };
    let clients = server.clients(budgets, policy.gate("c", Actor::Ui));
    let holder = {
        let api = clients.api.clone();
        tokio::spawn(async move { send(&api, "GET", "/hold").await })
    };
    server.reached("GET /hold").await;
    let write = {
        let api = planned(&clients, &policy, &[("POST", CONFIGMAPS)]).api;
        tokio::spawn(async move { send(&api, "POST", CONFIGMAPS).await })
    };
    let mut usage = clients.usage();
    let queued = usage.wait_for(|usage| usage.requests.queued == 1);
    tokio::time::timeout(Duration::from_secs(5), queued)
        .await
        .expect("the write waits for the stream")
        .unwrap();

    change(&policy);
    server.release.notify_one();
    holder.await.unwrap().unwrap();
    let answer = tokio::time::timeout(Duration::from_secs(5), write)
        .await
        .expect("the write gets its answer")
        .unwrap();
    (server, answer)
}

#[tokio::test]
async fn a_relock_reaches_a_request_already_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("audit.jsonl");
    let (server, answer) = wait_for_a_stream(Audit::open(&path), |policy| policy.relock("c")).await;
    let error = errors::request(&answer.unwrap_err());
    assert_eq!(error.kind, ErrorKind::Permissions);
    assert_eq!(error.blocked.unwrap().mode, Mode::ReadOnly);
    assert_eq!(server.seen(), ["GET /hold"]);
    let logged = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<serde_json::Value> = logged
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|line: &serde_json::Value| line["event"] == "request")
        .collect();
    assert_eq!(lines.len(), 1, "logged once, where it stopped: {logged}");
    assert_eq!(lines[0]["blocked"], "mode");
}

#[tokio::test]
async fn an_unlock_that_lasts_lets_the_waiting_request_through() {
    let (server, answer) = wait_for_a_stream(Audit::off(), |_| {}).await;
    answer.unwrap();
    assert_eq!(
        server.seen(),
        ["GET /hold".to_owned(), format!("POST {CONFIGMAPS}")]
    );
}

#[tokio::test]
async fn an_unlock_that_ends_by_itself_reaches_a_request_already_waiting() {
    let wait_it_out = |policy: &Policy| {
        policy
            .unlock_for("c", SignedDuration::from_millis(1))
            .unwrap();
        std::thread::sleep(Duration::from_millis(5));
    };
    let (server, answer) = wait_for_a_stream(Audit::off(), wait_it_out).await;
    assert_eq!(
        errors::request(&answer.unwrap_err()).kind,
        ErrorKind::Permissions
    );
    assert_eq!(server.seen(), ["GET /hold"]);
}

#[tokio::test]
async fn a_mode_set_after_the_clients_were_built_holds_for_them() {
    let server = Server::default();
    let policy = Policy::open();
    let clients = server.clients(Budgets::default(), policy.gate("c", Actor::Ui));
    let clients = planned(&clients, &policy, &[("POST", CONFIGMAPS)]);
    send(&clients.api, "POST", CONFIGMAPS).await.unwrap();
    policy.set_mode("c", Some(Mode::ReadOnly)).unwrap();
    assert!(send(&clients.api, "POST", CONFIGMAPS).await.is_err());
    assert_eq!(server.seen().len(), 1);
}

#[tokio::test]
async fn a_context_s_mode_stays_with_that_context() {
    let server = Server::default();
    let policy = Policy::open();
    policy.set_mode("other", Some(Mode::ReadOnly)).unwrap();
    let clients = server.clients(Budgets::default(), policy.gate("c", Actor::Ui));
    let clients = planned(&clients, &policy, &[("POST", CONFIGMAPS)]);
    send(&clients.api, "POST", CONFIGMAPS).await.unwrap();
}

#[tokio::test]
async fn each_actor_has_its_own_clients_with_its_own_answers_over_the_same_budgets() {
    let server = Server::default();
    let policy = in_mode(Mode::Guarded);
    let budgets = Budgets {
        requests: 2,
        others: 1,
        ..Budgets::default()
    };
    let clients = server.clients(budgets, policy.gate("c", Actor::Ui));
    let terminal = clients.actor(Actor::Terminal).unwrap();

    let refused = send(&terminal.api, "POST", CONFIGMAPS).await.unwrap_err();
    let blocked = errors::request(&refused).blocked.unwrap();
    assert_eq!(blocked.reason, BlockReason::NoApproval);
    assert!(send(&terminal.sessions, "POST", EXEC).await.is_err());
    assert_eq!(server.seen(), Vec::<String>::new());
    let run = planned(&clients, &policy, &[("POST", CONFIGMAPS)]);
    send(&run.api, "POST", CONFIGMAPS).await.unwrap();

    let holder = {
        let api = terminal.api.clone();
        tokio::spawn(async move { send(&api, "GET", "/hold").await })
    };
    server.reached("GET /hold").await;
    let mut usage = clients.usage();
    assert_eq!(
        usage.borrow().requests.held,
        1,
        "the shared counter sees it"
    );
    let second = {
        let api = terminal.api.clone();
        tokio::spawn(async move { send(&api, "GET", "/api/v1/nodes").await })
    };
    let queued = usage.wait_for(|usage| usage.requests.queued == 1);
    tokio::time::timeout(Duration::from_secs(5), queued)
        .await
        .expect("the actor's share is full")
        .unwrap();
    let ui = send(&clients.api, "GET", "/api/v1/pods");
    tokio::time::timeout(Duration::from_secs(5), ui)
        .await
        .expect("the UI still gets a stream")
        .unwrap();

    server.release.notify_one();
    holder.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
}

#[tokio::test]
async fn another_actor_s_clients_made_from_a_run_s_pass_none_of_its_plan_s_writes() {
    let server = Server::default();
    let policy = in_mode(Mode::Guarded);
    let clients = server.clients(Budgets::default(), policy.gate("c", Actor::Ui));
    let run = planned(&clients, &policy, &[("POST", CONFIGMAPS)]);
    let terminal = run.actor(Actor::Terminal).unwrap();

    let refused = send(&terminal.api, "POST", CONFIGMAPS).await.unwrap_err();
    let blocked = errors::request(&refused).blocked.unwrap();
    assert_eq!(blocked.reason, BlockReason::NoApproval);
    assert_eq!(server.seen(), Vec::<String>::new());
    send(&run.api, "POST", CONFIGMAPS).await.unwrap();
    assert_eq!(server.seen(), [format!("POST {CONFIGMAPS}")]);
}

#[tokio::test]
async fn the_sessions_budget_is_shared_by_every_actor() {
    let server = Server::default();
    let budgets = Budgets {
        sessions: 1,
        ..Budgets::default()
    };
    let clients = server.clients(budgets, Policy::open().gate("c", Actor::Ui));
    let terminal = clients.actor(Actor::Terminal).unwrap();
    let held = clients.admit_session(None).await;
    assert!(terminal.try_admit(Class::Session).is_none());
    assert_eq!(clients.usage().borrow().sessions.held, 1);
    drop(held);
    assert!(terminal.try_admit(Class::Session).is_some());
}

#[tokio::test]
async fn the_audit_log_has_what_the_gate_sent_or_stopped_but_reads_and_the_ui_s_other_classes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("audit.jsonl");
    let policy = audited(Mode::ReadWrite, Audit::open(&path));
    let server = Server::default();
    let ui = server.clients(Budgets::default(), policy.gate("c", Actor::Ui));
    let terminal = ui.actor(Actor::Terminal).unwrap();
    let ui = planned(
        &ui,
        &policy,
        &[
            ("POST", CONFIGMAPS),
            ("POST", EXEC),
            ("DELETE", "/api/v1/namespaces/a/configmaps/m"),
        ],
    );
    let each_class = [
        ("GET", CONFIGMAPS),
        ("POST", "/api/v1/namespaces/a/configmaps?dryRun=All"),
        ("GET", "/api/v1/namespaces/a/secrets"),
        ("POST", "/api/v1/namespaces/a/pods/p/portforward"),
        ("POST", "/api/v1/namespaces/a/pods/p/exec"),
    ];
    for (api, sessions) in [(&ui.api, &ui.sessions), (&terminal.api, &terminal.sessions)] {
        for (method, uri) in each_class {
            let client = if uri.ends_with("/portforward") || uri.ends_with("/exec") {
                sessions
            } else {
                api
            };
            send(client, method, uri).await.unwrap();
        }
        let body = Request::post(CONFIGMAPS)
            .body(br#"{"data":{"password":"hunter2"}}"#.to_vec())
            .unwrap();
        api.request_text(body).await.unwrap();
    }
    policy.set_mode("c", Some(Mode::ReadOnly)).unwrap();
    for (api, sessions) in [(&ui.api, &ui.sessions), (&terminal.api, &terminal.sessions)] {
        send(api, "DELETE", "/api/v1/namespaces/a/configmaps/m")
            .await
            .unwrap_err();
        send(sessions, "POST", "/api/v1/namespaces/a/pods/p/exec")
            .await
            .unwrap_err();
    }

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("hunter2"), "{text}");
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let without_time = |line: &serde_json::Value| {
        assert!(line["at"].is_string(), "{line}");
        let mut line = line.clone();
        line.as_object_mut().unwrap().remove("at");
        line
    };
    let line = |actor: &str, verb: &str, target: &str, class: &str, mode: &str, blocked| {
        serde_json::json!({
            "event": "request", "context": "c", "actor": actor, "verb": verb,
            "target": target, "class": class, "mode": mode, "blocked": blocked,
        })
    };
    let null = serde_json::Value::Null;
    assert_eq!(
        lines.iter().map(without_time).collect::<Vec<_>>(),
        [
            line(
                "ui",
                "create",
                "configmaps in a",
                "write",
                "read-write",
                null.clone()
            ),
            line(
                "terminal",
                "create",
                "configmaps in a",
                "dryRun",
                "read-write",
                null.clone()
            ),
            line(
                "terminal",
                "list",
                "secrets in a",
                "secretRead",
                "read-write",
                null.clone()
            ),
            line(
                "terminal",
                "create",
                "pods/p/portforward in a",
                "forward",
                "read-write",
                null.clone()
            ),
            line(
                "terminal",
                "create",
                "pods/p/exec in a",
                "exec",
                "read-write",
                null.clone()
            ),
            line(
                "terminal",
                "create",
                "configmaps in a",
                "write",
                "read-write",
                null
            ),
            line(
                "ui",
                "delete",
                "configmaps/m in a",
                "write",
                "read-only",
                "mode".into()
            ),
            line(
                "terminal",
                "delete",
                "configmaps/m in a",
                "write",
                "read-only",
                "mode".into()
            ),
            line(
                "terminal",
                "create",
                "pods/p/exec in a",
                "exec",
                "read-only",
                "mode".into()
            ),
        ]
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
