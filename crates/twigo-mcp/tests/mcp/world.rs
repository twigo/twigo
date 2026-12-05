use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use http::{Request, Response};
use http_body_util::{BodyExt, Full};
use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock, ProtocolVersion};
use rmcp::service::RunningService;
use rmcp::{ClientLifecycleMode, ClientServiceExt, RoleClient, ServiceError, ServiceExt};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{DuplexStream, duplex};
use twigo_cache::fake::{Fake, Group};
use twigo_core::testing::TestCore;
use twigo_core::{Started, Windows};
use twigo_ipc::Namespaces;
use twigo_ipc::mcp::{ContextsArgs, ContextsResult};
use twigo_kube::client::Pipe;
use twigo_mcp::Server;
use twigo_policy::{ClientId, ClusterDigest, Steward};

const INDEX: &[u8] = include_bytes!("../../../twigo-apply/tests/fixtures/openapi/index.json");
const APPS: &[u8] = include_bytes!("../../../twigo-apply/tests/fixtures/openapi/apis-apps-v1.json");
const KWOK: &[u8] =
    include_bytes!("../../../twigo-apply/tests/fixtures/openapi/apis-kwok.x-k8s.io-v1alpha1.json");

pub type Agent = RunningService<RoleClient, ()>;

#[derive(Default)]
pub struct Stall {
    on: AtomicBool,
    began: AtomicUsize,
    dropped: AtomicUsize,
}

pub struct Held<'a>(&'a Stall);

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

impl Stall {
    pub fn hold(&self) {
        self.on.store(true, Ordering::SeqCst);
    }

    pub fn began(&self) -> usize {
        self.began.load(Ordering::SeqCst)
    }

    pub fn dropped(&self) -> usize {
        self.dropped.load(Ordering::SeqCst)
    }

    fn enter(&self) -> Option<Held<'_>> {
        self.on.load(Ordering::SeqCst).then(|| {
            self.began.fetch_add(1, Ordering::SeqCst);
            Held(self)
        })
    }
}

pub struct World {
    pub fake: Fake,
    pub log: Arc<Mutex<Vec<u8>>>,
    pub stall: Arc<Stall>,
    _core: Started,
    pub steward: Steward,
    pub server: Arc<Server>,
    pub digest: ClusterDigest,
    _windows: Windows,
    data: TempDir,
}

impl World {
    pub async fn new() -> Self {
        Self::with_contexts(&[]).await
    }

    pub async fn with_contexts(more: &[String]) -> Self {
        twigo_log::capture_at("trace");
        let fake = Fake::default();
        {
            let mut state = fake.state();
            for (group, version, resources) in [
                (
                    "",
                    "v1",
                    vec![
                        ("pods", "Pod", true),
                        ("nodes", "Node", false),
                        ("namespaces", "Namespace", false),
                    ],
                ),
                (
                    "apps",
                    "v1",
                    vec![
                        ("deployments", "Deployment", true),
                        ("replicasets", "ReplicaSet", true),
                    ],
                ),
                ("events.k8s.io", "v1", vec![("events", "Event", true)]),
                (
                    "kwok.x-k8s.io",
                    "v1alpha1",
                    vec![("stages", "Stage", false)],
                ),
            ] {
                state.served.insert(
                    group.to_owned(),
                    Group {
                        version: version.to_owned(),
                        stale: false,
                        resources: resources
                            .into_iter()
                            .map(|(plural, kind, namespaced)| {
                                (plural.to_owned(), kind.to_owned(), namespaced)
                            })
                            .collect(),
                        verbs: vec!["get", "list", "watch"],
                    },
                );
            }
        }
        let served = fake.clone();
        let log = Arc::new(Mutex::new(Vec::new()));
        let logged = Arc::clone(&log);
        let stall = Arc::new(Stall::default());
        let stalled = Arc::clone(&stall);
        let pipe = Pipe::new(tower::service_fn(
            move |request: Request<kube::client::Body>| {
                let fake = served.clone();
                let log = Arc::clone(&logged);
                let stall = Arc::clone(&stalled);
                async move {
                    let document = match request.uri().path() {
                        "/openapi/v3" => Bytes::from_static(INDEX),
                        "/openapi/v3/apis/apps/v1" => Bytes::from_static(APPS),
                        "/openapi/v3/apis/kwok.x-k8s.io/v1alpha1" => Bytes::from_static(KWOK),
                        path if path.ends_with("/log") => {
                            let sent = (tokio::time::Instant::now(), request.uri().to_string());
                            fake.state().requests.push(sent);
                            let held = stall.enter();
                            if held.is_some() {
                                std::future::pending::<()>().await;
                            }
                            Bytes::from(log.lock().unwrap().clone())
                        }
                        _ => return fake.answer(request).await,
                    };
                    Ok(Response::new(Full::new(document).boxed_unsync()))
                }
            },
        ));
        let data = tempfile::tempdir().unwrap();
        let (core, windows) = TestCore::new(data.path())
            .kubeconfig(&kubeconfig(more))
            .serving(pipe)
            .start();
        core.catalog().contexts().await;
        core.cluster_version("kind-a").await.unwrap();
        let steward = Steward::of(core.policy());
        let probe = steward.make_client("probe").unwrap();
        let listed = core
            .agent(probe, 1)
            .contexts(ContextsArgs {})
            .await
            .unwrap();
        steward.forget_client(probe).unwrap();
        let listed: ContextsResult = serde_json::from_value(listed).unwrap();
        let digest = listed
            .contexts
            .iter()
            .find(|context| context.name == "kind-a")
            .and_then(|context| context.cluster.clone())
            .unwrap()
            .parse()
            .unwrap();
        Self {
            fake,
            log,
            stall,
            server: Server::new(Arc::clone(&core)),
            _core: core,
            steward,
            digest,
            _windows: windows,
            data,
        }
    }

    pub fn client(&self, label: &str, namespaces: Namespaces) -> ClientId {
        self.client_reading(label, namespaces, false)
    }

    pub fn client_reading(&self, label: &str, namespaces: Namespaces, logs: bool) -> ClientId {
        let client = self.steward.make_client(label).unwrap();
        self.steward
            .give(client, "kind-a", self.digest, namespaces, logs)
            .unwrap();
        client
    }

    pub fn logs_of(&self, lines: &[String]) {
        *self.log.lock().unwrap() = lines.concat().into_bytes();
    }

    pub fn pod(&self) {
        self.fake.put(
            "",
            "pods",
            Some("a"),
            json!({
                "apiVersion": "v1",
                "kind": "Pod",
                "metadata": {"name": "web-6d8f9c7b5-x2k4p", "namespace": "a", "uid": "web-uid", "creationTimestamp": "2026-12-04T09:00:00Z"},
                "spec": {"containers": [{"name": "app"}]},
                "status": {"containerStatuses": [{"name": "app", "state": {"running": {}}}]},
            }),
        );
    }

    pub fn sent(&self) -> Vec<String> {
        self.fake
            .state()
            .requests
            .drain(..)
            .map(|(_, request)| request)
            .collect()
    }

    pub fn deployment(&self) {
        let template = json!({
            "metadata": {"labels": {"app": "web"}},
            "spec": {"containers": [{"name": "app", "image": "app:1"}]},
        });
        self.fake.put(
            "apps",
            "deployments",
            Some("a"),
            json!({
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "metadata": {
                    "name": "web",
                    "namespace": "a",
                    "uid": "web-uid",
                    "creationTimestamp": "2026-12-01T10:00:00Z",
                },
                "spec": {"replicas": 2, "selector": {"matchLabels": {"app": "web"}}, "template": template},
                "status": {"replicas": 2, "updatedReplicas": 2, "readyReplicas": 1, "availableReplicas": 1},
            }),
        );
    }

    pub fn event(&self, namespace: &str, regarding: (&str, &str), reason: &str, minute: u32) {
        let (kind, name) = regarding;
        self.fake.put(
            "events.k8s.io",
            "events",
            Some(namespace),
            json!({
                "apiVersion": "events.k8s.io/v1",
                "kind": "Event",
                "metadata": {"name": format!("{name}.{minute}"), "namespace": namespace},
                "regarding": {"kind": kind, "namespace": namespace, "name": name, "uid": format!("{name}-uid")},
                "reason": reason,
                "note": format!("{reason} {name}"),
                "type": "Normal",
                "reportingController": "test",
                "eventTime": format!("2026-12-01T10:{:02}:{:02}.000000Z", minute / 60, minute % 60),
            }),
        );
    }

    fn wire(&self, client: &str, session: u64) -> DuplexStream {
        let (near, far) = duplex(1 << 20);
        let server = Arc::clone(&self.server);
        let text = client.to_owned();
        tokio::spawn(async move { server.serve(&text, session, far).await });
        near
    }

    pub async fn connect(&self, client: &str) -> Agent {
        self.connect_in(client, 1).await
    }

    pub async fn connect_in(&self, client: &str, session: u64) -> Agent {
        ().serve(self.wire(client, session)).await.unwrap()
    }

    pub async fn try_connect(&self, client: &str) -> Option<Agent> {
        ().serve(self.wire(client, 1)).await.ok()
    }

    pub fn audited(&self, client: ClientId) -> Vec<Value> {
        self.mcp_lines()
            .into_iter()
            .filter(|line| line["client"] == json!(client))
            .collect()
    }

    /// The `mcp` lines of the audit log, of every client.
    pub fn mcp_lines(&self) -> Vec<Value> {
        self.lines("mcp")
    }

    /// The lines of the audit log whose `event` is `event`.
    pub fn lines(&self, event: &str) -> Vec<Value> {
        std::fs::read_to_string(self.data.path().join("audit.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|line| line["event"] == event)
            .collect()
    }

    pub async fn connect_discovering(&self, client: &str) -> Agent {
        ().serve_with_lifecycle(
            self.wire(client, 1),
            ClientLifecycleMode::Discover {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            },
        )
        .await
        .unwrap()
    }
}

fn kubeconfig(more: &[String]) -> String {
    let mut text = String::from(
        "
clusters:
- name: fake
  cluster: { server: 'https://fake.invalid' }
users:
- name: nobody
  user: {}
contexts:
- name: kind-a
  context: { cluster: fake, user: nobody }
- name: kind-b
  context: { cluster: fake, user: nobody }
",
    );
    for name in more {
        text.push_str(&format!(
            "- name: {name}\n  context: {{ cluster: fake, user: nobody }}\n"
        ));
    }
    text
}

pub async fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub async fn call(agent: &Agent, tool: &'static str, arguments: Value) -> CallToolResult {
    let Value::Object(arguments) = arguments else {
        panic!("arguments are an object");
    };
    agent
        .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
        .await
        .unwrap()
}

pub async fn invalid(
    agent: &Agent,
    tool: impl Into<Cow<'static, str>>,
    arguments: Value,
) -> ServiceError {
    let Value::Object(arguments) = arguments else {
        panic!("arguments are an object");
    };
    agent
        .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
        .await
        .unwrap_err()
}

pub fn text(result: &CallToolResult) -> &str {
    let [ContentBlock::Text(text)] = &result.content[..] else {
        panic!("one text block: {:?}", result.content);
    };
    &text.text
}

pub fn data(result: &CallToolResult) -> Value {
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let structured = result.structured_content.clone().expect("structured");
    let written: Value = serde_json::from_str(text(result)).unwrap();
    assert_eq!(structured, written, "the text says what the data does");
    structured
}

pub fn refusal(result: &CallToolResult) -> (String, String) {
    assert_eq!(result.is_error, Some(true), "{result:?}");
    assert_eq!(result.structured_content, None);
    let said: Value = serde_json::from_str(text(result)).unwrap();
    (
        said["code"].as_str().unwrap().to_owned(),
        said["message"].as_str().unwrap().to_owned(),
    )
}
