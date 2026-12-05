use std::borrow::Cow;
use std::ops::Deref;
use std::sync::Arc;
use std::time::Duration;

use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock, ProtocolVersion};
use rmcp::service::RunningService;
use rmcp::{ClientLifecycleMode, ClientServiceExt, RoleClient, ServiceError, ServiceExt};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{DuplexStream, duplex};
use twigo_core::testing::{self, Cluster};
use twigo_core::{Started, Windows};
use twigo_ipc::Namespaces;
use twigo_mcp::Server;
use twigo_policy::{ClientId, ClusterDigest, Steward};

pub type Agent = RunningService<RoleClient, ()>;

pub struct World {
    cluster: Cluster,
    _core: Started,
    pub steward: Steward,
    pub server: Arc<Server>,
    pub digest: ClusterDigest,
    _windows: Windows,
    data: TempDir,
}

impl Deref for World {
    type Target = Cluster;

    fn deref(&self) -> &Cluster {
        &self.cluster
    }
}

impl World {
    pub async fn new() -> Self {
        Self::with_contexts(&[]).await
    }

    pub async fn with_contexts(more: &[String]) -> Self {
        twigo_log::capture_at("trace");
        let cluster = Cluster::default();
        let data = tempfile::tempdir().unwrap();
        let (core, windows) = cluster
            .core(&testing::kubeconfig(more, None), data.path())
            .await;
        Self {
            server: Server::new(Arc::clone(&core)),
            steward: Steward::of(core.policy()),
            digest: testing::digest(&core, "kind-a").await,
            cluster,
            _core: core,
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
        self.logs(lines.concat());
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
