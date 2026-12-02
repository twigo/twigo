//! The policy proxy and its approval broker against a fake API server that
//! notes every request it sees: each refusal is proven by what it did not
//! see, and each request's headers by what it did.
//!
//! cargo test -p twigo-core --test core proxy::

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use http::header::{HOST, UPGRADE};
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::client::conn::http1::SendRequest;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_util::task::AbortOnDropHandle;
use twigo_core::testing::TestCore;
use twigo_core::{Core, ProxyProcess, Started, Window, Windows};
use twigo_ipc::{
    AnswerApproval, ApprovalAnswer, ApprovalAsk, ApprovalDetail, ApprovalEvent, Environment,
    ErrorCode, ErrorKind, Execute, Mode, ModeSource, NoDiff, PlanRequest, RequestClass,
};
use twigo_kube::client::Pipe;
use twigo_kube::kubeconfig::Fingerprint;
use twigo_policy::Actor;

const WAIT: Duration = Duration::from_secs(10);
/// How long the fake holds a request with `slow=1` after it has seen it.
const SLOW: Duration = Duration::from_secs(2);

/// What the fake server saw of one request.
#[derive(Debug, Clone)]
struct Seen {
    method: Method,
    uri: String,
    headers: HeaderMap,
}

type FakeBody = UnsyncBoxBody<Bytes, Infallible>;

/// An API server that answers every request at once, holds watches open,
/// and echoes what an upgraded connection sends; it refuses the upgrades of
/// the pod `refuses`, holds open its refusal of anything of `holds`, and
/// answers what has `slow=1` in its query, but a dry run, only after `SLOW`.
/// A dry-run patch of a Secret it refuses quoting the patched Secret, as
/// kube-apiserver refuses one that no longer decodes, and any other dry-run
/// write of one it answers with a warning that quotes a value. It keeps the
/// ConfigMap `RELEASE`, which holds a Helm release, refuses a dry-run patch
/// of it quoting the patched ConfigMap and a dry-run create of it as one
/// that exists, and answers any other dry-run write of it with a warning
/// that quotes the release. A watch with
/// `flood=1` in its query it answers with data as fast as it is read. A
/// write's body it reads as kube-apiserver does, and names a create by its
/// `generateName` as kube-apiserver would. The APIService of
/// `metrics.k8s.io` names a service, that of `example.com` it refuses to
/// show, and any other names none.
#[derive(Clone)]
struct Fake {
    address: SocketAddr,
    seen: Arc<Mutex<Vec<Seen>>>,
    floods: Arc<Floods>,
}

/// The fake's watches that flood: the bytes they gave, and how many run.
#[derive(Default)]
struct Floods {
    given: AtomicUsize,
    running: AtomicUsize,
}

/// One flood running, until it drops with its stream.
struct Flooding(Arc<Floods>);

impl Drop for Flooding {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Fake {
    async fn start() -> Self {
        Self {
            address: SocketAddr::from(([127, 0, 0, 1], 2)),
            seen: Arc::default(),
            floods: Arc::default(),
        }
    }

    fn pipe(
        &self,
    ) -> Pipe<
        impl tower::Service<
            Request<kube::client::Body>,
            Response = Response<FakeBody>,
            Error = Infallible,
            Future: Send + 'static,
        > + Clone
        + Send
        + Sync
        + 'static,
    > {
        let fake = self.clone();
        Pipe::new(tower::service_fn(move |request| {
            answer(fake.clone(), request)
        }))
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    /// The requests it saw with `method`, but dry runs.
    fn writes(&self, method: Method) -> usize {
        self.seen()
            .iter()
            .filter(|seen| seen.method == method && !seen.uri.contains("dryRun"))
            .count()
    }
}

fn body(bytes: impl Into<Bytes>) -> FakeBody {
    Full::new(bytes.into()).boxed_unsync()
}

async fn answer(
    fake: Fake,
    mut request: Request<kube::client::Body>,
) -> Result<Response<FakeBody>, Infallible> {
    fake.seen.lock().unwrap().push(Seen {
        method: request.method().clone(),
        uri: request.uri().to_string(),
        headers: request.headers().clone(),
    });
    if let Some(name) = request
        .uri()
        .path()
        .strip_prefix("/apis/apiregistration.k8s.io/v1/apiservices/")
    {
        return Ok(api_service(name));
    }
    let query = request.uri().query().unwrap_or_default();
    if query.contains("slow=1") && !query.contains("dryRun") {
        tokio::time::sleep(SLOW).await;
    }
    let refuses = request.uri().path().contains("/pods/refuses/");
    if request.uri().path().contains("/pods/holds/") {
        let held = futures::stream::pending::<Result<Frame<Bytes>, Infallible>>();
        let mut response = Response::new(StreamBody::new(held).boxed_unsync());
        *response.status_mut() = StatusCode::BAD_REQUEST;
        return Ok(response);
    }
    if let Some(protocol) = request.headers().get(UPGRADE).cloned()
        && !refuses
    {
        let upgraded = hyper::upgrade::on(&mut request);
        tokio::spawn(async move {
            let mut upgraded = TokioIo::new(upgraded.await.unwrap());
            let mut buffer = [0; 1024];
            while let Ok(read) = upgraded.read(&mut buffer).await {
                if read == 0 || upgraded.write_all(&buffer[..read]).await.is_err() {
                    return;
                }
            }
        });
        let mut response = Response::new(body(Bytes::new()));
        *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
        let headers = response.headers_mut();
        headers.insert(UPGRADE, protocol);
        headers.insert("connection", "Upgrade".parse().unwrap());
        headers.insert("sec-websocket-accept", "accepted".parse().unwrap());
        return Ok(response);
    }
    if refuses {
        let status =
            json!({ "kind": "Status", "apiVersion": "v1", "status": "Failure", "code": 400 });
        let mut response = Response::new(body(status.to_string()));
        *response.status_mut() = StatusCode::BAD_REQUEST;
        return Ok(response);
    }
    let watch = request
        .uri()
        .query()
        .is_some_and(|query| query.contains("watch=true"));
    if watch && query.contains("flood=1") {
        fake.floods.running.fetch_add(1, Ordering::SeqCst);
        let flooding = Flooding(Arc::clone(&fake.floods));
        let chunk = Bytes::from(vec![b' '; 64 << 10]);
        let flood = futures::stream::repeat_with(move || {
            let floods = &flooding.0;
            floods.given.fetch_add(chunk.len(), Ordering::SeqCst);
            Ok(Frame::data(chunk.clone()))
        });
        return Ok(Response::new(StreamBody::new(flood).boxed_unsync()));
    }
    if watch {
        let held = futures::stream::pending::<Result<Frame<Bytes>, Infallible>>();
        return Ok(Response::new(StreamBody::new(held).boxed_unsync()));
    }
    if request.uri().path().ends_with("/configmaps/vetoed") && query.contains("dryRun") {
        let status = json!({ "kind": "Status", "apiVersion": "v1", "status": "Failure", "code": 400, "reason": "BadRequest", "message": "admission webhook \"x\" does not support dry run" });
        let mut response = Response::new(body(status.to_string()));
        *response.status_mut() = StatusCode::BAD_REQUEST;
        return Ok(response);
    }
    let dry_run = query.contains("dryRun");
    let secret = request.uri().path().contains("/secrets/") && dry_run;
    let release = request.uri().path() == format!("{CONFIGMAPS}/{RELEASE}");
    if (secret || (release && dry_run)) && request.method() == Method::PATCH {
        let (patched, error) = if secret {
            let patched = json!({ "apiVersion": "v1", "kind": "Secret", "metadata": { "name": "s", "namespace": "a" }, "data": { "password": SECRET_VALUE } });
            (patched, "illegal base64 data at input byte 0")
        } else {
            let mut patched = release_config_map();
            patched["data"]["x"] = json!(1);
            (
                patched,
                "json: cannot unmarshal number into Go struct field ConfigMap.data of type string",
            )
        };
        let message = format!(
            " \"\" is invalid: patch: Invalid value: {:?}: {error}",
            patched.to_string()
        );
        let status = json!({ "kind": "Status", "apiVersion": "v1", "status": "Failure", "code": 422, "reason": "Invalid", "message": message });
        let mut response = Response::new(body(status.to_string()));
        *response.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
        return Ok(response);
    }
    let method = request.method().clone();
    let sent = request.into_body().collect().await.unwrap().to_bytes();
    if method == Method::POST
        && dry_run
        && serde_json::from_slice::<Value>(&sent)
            .is_ok_and(|sent| sent["metadata"]["name"] == RELEASE)
    {
        let status = json!({ "kind": "Status", "apiVersion": "v1", "status": "Failure", "code": 409, "reason": "AlreadyExists", "message": format!("configmaps \"{RELEASE}\" already exists") });
        let mut response = Response::new(body(status.to_string()));
        *response.status_mut() = StatusCode::CONFLICT;
        return Ok(response);
    }
    let object = match serde_json::from_slice::<AsGoReads>(&sent) {
        Ok(AsGoReads(mut object)) if method != Method::DELETE => {
            let metadata = &mut object["metadata"];
            if method == Method::POST
                && metadata["name"].is_null()
                && let Some(base) = metadata["generateName"].as_str()
            {
                metadata["name"] = json!(format!("{base}x7k2p"));
            }
            object
        }
        _ if release => release_config_map(),
        _ => json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": { "name": "c", "namespace": "a", "resourceVersion": "1" },
            "data": { "a": "1" },
        }),
    };
    let mut response = Response::new(body(object.to_string()));
    if method == Method::POST {
        *response.status_mut() = StatusCode::CREATED;
    }
    let headers = response.headers_mut();
    headers.insert("content-type", "application/json".parse().unwrap());
    if secret {
        let warning = format!("299 - \"the live password {SECRET_VALUE} is weak\"");
        headers.insert("warning", warning.parse().unwrap());
    }
    if release && dry_run {
        let warning = format!("299 - \"data.release {RELEASE_VALUE} is large\"");
        headers.insert("warning", warning.parse().unwrap());
    }
    Ok(response)
}

fn api_service(name: &str) -> Response<FakeBody> {
    let (version, group) = name.split_once('.').unwrap();
    if group == "example.com" {
        let status = json!({ "kind": "Status", "apiVersion": "v1", "status": "Failure", "code": 403, "reason": "Forbidden" });
        let mut response = Response::new(body(status.to_string()));
        *response.status_mut() = StatusCode::FORBIDDEN;
        return response;
    }
    let mut service = json!({
        "apiVersion": "apiregistration.k8s.io/v1",
        "kind": "APIService",
        "metadata": { "name": name },
        "spec": { "group": group, "version": version, "groupPriorityMinimum": 100, "versionPriority": 100 },
    });
    if group == "metrics.k8s.io" {
        service["spec"]["service"] =
            json!({ "namespace": "kube-system", "name": "metrics-server", "port": 443 });
    }
    let mut response = Response::new(body(service.to_string()));
    response
        .headers_mut()
        .insert("content-type", "application/json".parse().unwrap());
    response
}

/// A value of the Secret `s` as the fake stores it: `secret-value` in
/// base64.
const SECRET_VALUE: &str = "c2VjcmV0LXZhbHVl";

/// The ConfigMap Helm's ConfigMap driver keeps the first revision of the
/// release `r` in.
const RELEASE: &str = "sh.helm.release.v1.r.v1";
/// Its `release`, as the fake stores it.
const RELEASE_VALUE: &str = "H4sIAAAAAAAAcmVsZWFzZQ";

fn release_config_map() -> Value {
    let applied = format!(r#"{{"data":{{"release":"{RELEASE_VALUE}"}}}}"#);
    json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {
            "name": RELEASE,
            "namespace": "a",
            "resourceVersion": "1",
            "labels": { "owner": "helm", "name": "r", "version": "1" },
            "annotations": { "kubectl.kubernetes.io/last-applied-configuration": applied },
        },
        "data": { "release": RELEASE_VALUE },
    })
}

/// JSON as Go's decoder reads it into Kubernetes' types, where an object's
/// key given twice merges the two objects, while serde_json keeps the last.
struct AsGoReads(Value);

impl<'de> serde::Deserialize<'de> for AsGoReads {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(GoReads).map(AsGoReads)
    }
}

struct GoReads;

impl<'de> serde::de::Visitor<'de> for GoReads {
    type Value = Value;

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("JSON")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut object = Value::Object(serde_json::Map::new());
        while let Some((key, AsGoReads(value))) = map.next_entry::<String, AsGoReads>()? {
            merge(&mut object[key], value);
        }
        Ok(object)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(AsGoReads(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }

    fn visit_str<E>(self, text: &str) -> Result<Value, E> {
        Ok(json!(text))
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(json!(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(json!(value))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(json!(value))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(json!(value))
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
}

fn merge(into: &mut Value, value: Value) {
    match (into, value) {
        (Value::Object(into), Value::Object(value)) => {
            for (key, value) in value {
                merge(into.entry(key).or_insert(Value::Null), value);
            }
        }
        (into, value) => *into = value,
    }
}

/// `kind-a` as the test kubeconfig lists it at first.
const KIND_A: &str = "
- name: kind-a
  context: { cluster: fake, user: nobody, namespace: a }";

/// A kubeconfig of `kind_a`, none if empty, and `kind-b` on `server`, whose
/// user has no credential, so no `Authorization` of its own reaches it.
fn kubeconfig(server: &str, kind_a: &str) -> String {
    format!(
        "
clusters:
- name: fake
  cluster: {{ server: '{server}' }}
users:
- name: nobody
  user: {{}}
contexts:{kind_a}
- name: kind-b
  context: {{ cluster: fake, user: nobody }}
"
    )
}

/// A core over the kubeconfig `config` in `dir`, of two contexts on the
/// fake server, which the person marked Local.
async fn core(dir: &Path, fake: &Fake) -> (Started, Windows) {
    let (core, windows) = unmarked(dir, fake).await;
    for context in ["kind-a", "kind-b"] {
        core.policy()
            .set_environment(context, Some(Environment::Local))
            .unwrap();
    }
    (core, windows)
}

/// [`core`], with its contexts marked by nobody.
async fn unmarked(dir: &Path, fake: &Fake) -> (Started, Windows) {
    let server = format!("http://{}", fake.address);
    let (core, windows) = TestCore::new(dir)
        .kubeconfig(&kubeconfig(&server, KIND_A))
        .serving(fake.pipe())
        .start();
    core.catalog.contexts().await;
    (core, windows)
}

/// Where the proxy listens, trusted by the CA its kubeconfig names.
#[derive(Clone)]
struct At {
    address: SocketAddr,
    tls: TlsConnector,
}

/// A process's way through the proxy to each context: its URL and token.
struct Process {
    handle: ProxyProcess,
    at: At,
    kubeconfig: Value,
}

impl Process {
    async fn start(core: &Core, window: Option<&Window>) -> Self {
        Self::start_as(core, Actor::Terminal, window).await
    }

    async fn start_as(core: &Core, actor: Actor, window: Option<&Window>) -> Self {
        let handle = core
            .proxy_process(actor, "Terminal 1", window, "kind-a")
            .await
            .unwrap();
        let kubeconfig: Value =
            serde_json::from_slice(&std::fs::read(handle.kubeconfig()).unwrap()).unwrap();
        let cluster = &Self::entry(&kubeconfig, "clusters", "kind-a")["cluster"];
        let address = cluster["server"]
            .as_str()
            .unwrap()
            .strip_prefix("https://")
            .unwrap()
            .split('/')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let pem = STANDARD
            .decode(cluster["certificate-authority-data"].as_str().unwrap())
            .unwrap();
        let pem = String::from_utf8(pem).unwrap();
        let der: String = pem
            .lines()
            .filter(|line| !line.starts_with("-----"))
            .collect();
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(STANDARD.decode(der).unwrap()))
            .unwrap();
        let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let at = At {
            address,
            tls: TlsConnector::from(Arc::new(config)),
        };
        Self {
            handle,
            at,
            kubeconfig,
        }
    }

    fn at(&self) -> At {
        self.at.clone()
    }

    fn entry<'a>(kubeconfig: &'a Value, list: &str, name: &str) -> &'a Value {
        kubeconfig[list]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap()
    }

    fn token(&self, context: &str) -> String {
        Self::entry(&self.kubeconfig, "users", context)["user"]["token"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// The context's path prefix, as its server's path.
    fn prefix(&self, context: &str) -> String {
        let server = Self::entry(&self.kubeconfig, "clusters", context)["cluster"]["server"]
            .as_str()
            .unwrap();
        format!("/{}", server.rsplit('/').next().unwrap())
    }

    /// A request on `context`'s prefix, as kubectl sends it.
    fn request(&self, method: &str, context: &str, path: &str) -> http::request::Builder {
        Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.prefix(context)))
            .header(HOST, self.at.address.to_string())
            .header("authorization", format!("Bearer {}", self.token(context)))
            .header(
                "user-agent",
                "kubectl/v1.34.1 (darwin/arm64) kubernetes/0000000",
            )
    }
}

/// A connection to the proxy, closed when this drops.
struct Connection {
    _task: AbortOnDropHandle<()>,
    sender: SendRequest<Full<Bytes>>,
}

async fn connect(at: At) -> Connection {
    let stream = TcpStream::connect(at.address).await.unwrap();
    let stream = at
        .tls
        .connect(ServerName::IpAddress(at.address.ip().into()), stream)
        .await
        .unwrap();
    let (sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    let task = tokio::spawn(async move {
        let _ = connection.with_upgrades().await;
    });
    Connection {
        _task: AbortOnDropHandle::new(task),
        sender,
    }
}

async fn send(at: At, request: Request<Full<Bytes>>) -> (Response<Incoming>, Connection) {
    let mut connection = connect(at).await;
    let response = tokio::time::timeout(WAIT, connection.sender.send_request(request))
        .await
        .expect("the proxy answers")
        .unwrap();
    (response, connection)
}

/// The status and the `Status` body's message of a refusal.
async fn refused(at: At, request: Request<Full<Bytes>>) -> (StatusCode, String) {
    let (response, _connection) = send(at, request).await;
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let refusal: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(refusal["kind"], "Status", "{refusal}");
    assert_eq!(refusal["code"], status.as_u16(), "{refusal}");
    let message = refusal["message"].as_str().unwrap().to_owned();
    assert!(message.starts_with("Twigo: "), "{message}");
    (status, message)
}

fn empty() -> Full<Bytes> {
    Full::new(Bytes::new())
}

fn json_body(value: &Value) -> Full<Bytes> {
    Full::new(Bytes::from(value.to_string()))
}

fn follow(core: &Core, window: &Window) -> mpsc::UnboundedReceiver<ApprovalEvent> {
    let (sender, events) = mpsc::unbounded_channel();
    core.follow_approvals(window, move |event| sender.send(event).is_ok());
    events
}

async fn asked(events: &mut mpsc::UnboundedReceiver<ApprovalEvent>) -> ApprovalAsk {
    match tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("an ask")
    {
        Some(ApprovalEvent::Asked { ask }) => *ask,
        other => panic!("not an ask: {other:?}"),
    }
}

fn answer_with(
    core: &Core,
    window: &Window,
    ask: &ApprovalAsk,
    answer: ApprovalAnswer,
    typed: Option<&str>,
) {
    core.answer_approval(
        window,
        AnswerApproval {
            id: ask.id,
            answer,
            typed: typed.map(str::to_owned),
        },
    )
    .unwrap();
}

fn configmap(name: &str) -> Value {
    json!({ "apiVersion": "v1", "kind": "ConfigMap", "metadata": { "name": name }, "data": { "k": "v" } })
}

const CONFIGMAPS: &str = "/api/v1/namespaces/a/configmaps";

fn create(process: &Process, name: &str) -> Request<Full<Bytes>> {
    process
        .request("POST", "kind-a", CONFIGMAPS)
        .header("content-type", "application/json")
        .header("kubectl-command", "kubectl create")
        .body(json_body(&configmap(name)))
        .unwrap()
}

#[tokio::test]
async fn a_process_s_kubeconfig_names_every_context_and_goes_with_its_handle() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let process = Process::start(&core, None).await;
    let path = process.handle.kubeconfig().to_owned();
    let config = &process.kubeconfig;
    assert_eq!(config["current-context"], "kind-a");
    let names: Vec<&str> = config["contexts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|context| context["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["kind-a", "kind-b"]);
    assert_eq!(
        Process::entry(config, "contexts", "kind-a")["context"],
        json!({ "cluster": "kind-a", "user": "kind-a", "namespace": "a" })
    );
    for context in ["kind-a", "kind-b"] {
        let cluster = &Process::entry(config, "clusters", context)["cluster"];
        let keys: Vec<&String> = cluster.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            ["certificate-authority-data", "server"],
            "a server and the proxy's CA only, no proxy-url"
        );
        assert!(
            cluster["server"]
                .as_str()
                .unwrap()
                .starts_with("https://127.0.0.1:")
        );
        let prefix = process.prefix(context);
        assert!(
            prefix[1..]
                .chars()
                .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase()),
            "{prefix}"
        );
        let user = &Process::entry(config, "users", context)["user"];
        assert_eq!(user.as_object().unwrap().len(), 1, "a token only");
    }
    assert_ne!(process.prefix("kind-a"), process.prefix("kind-b"));
    assert_ne!(process.token("kind-a"), process.token("kind-b"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }

    let address = process.at();
    let get = process
        .request("GET", "kind-a", CONFIGMAPS)
        .body(empty())
        .unwrap();
    let (response, _connection) = send(address.clone(), get).await;
    assert_eq!(response.status(), StatusCode::OK);
    let again = process
        .request("GET", "kind-a", CONFIGMAPS)
        .body(empty())
        .unwrap();
    drop(process.handle);
    assert!(!path.exists(), "deleted with its handle");
    let (status, _) = refused(address.clone(), again).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "its tokens revoked");
    assert_eq!(fake.seen().len(), 1);

    let left = dir.path().join("proxy/process-9.kubeconfig");
    std::fs::write(&left, "{}").unwrap();
    let _restarted = TestCore::new(dir.path()).core();
    assert!(!left.exists(), "what a previous run left goes at startup");
}

#[tokio::test]
async fn only_a_terminal_reaches_a_cluster_through_the_proxy() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    let refused = core
        .proxy_process(Actor::Ui, "Terminal 1", Some(&window), "kind-a")
        .await;
    let Err(error) = refused else {
        panic!("the UI got a kubeconfig");
    };
    assert_eq!(error.kind, ErrorKind::InvalidInput, "{}", error.message);
    assert!(!dir.path().join("proxy").exists());
    let process = core
        .proxy_process(Actor::Terminal, "Terminal 1", Some(&window), "kind-a")
        .await
        .unwrap();
    assert!(process.kubeconfig().exists());
}

#[tokio::test]
async fn a_request_without_its_own_token_or_from_a_page_reaches_no_server() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let process = Process::start(&core, None).await;
    let address = process.at();
    let path = format!("{}{CONFIGMAPS}", process.prefix("kind-a"));
    let bare = || Request::get(path.as_str()).header(HOST, address.address.to_string());

    let (status, _) = refused(address.clone(), bare().body(empty()).unwrap()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no token");
    let unknown = bare()
        .header("authorization", "Bearer bm90LWEtdG9rZW4")
        .body(empty())
        .unwrap();
    assert_eq!(
        refused(address.clone(), unknown).await.0,
        StatusCode::UNAUTHORIZED
    );
    let other_context = bare()
        .header(
            "authorization",
            format!("Bearer {}", process.token("kind-b")),
        )
        .body(empty())
        .unwrap();
    let (status, message) = refused(address.clone(), other_context).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{message}");

    let mut foreign = process
        .request("GET", "kind-a", CONFIGMAPS)
        .body(empty())
        .unwrap();
    let attacker = http::HeaderValue::from_static("attacker.example:80");
    foreign.headers_mut().insert(HOST, attacker.clone());
    assert_eq!(foreign.headers().get_all(HOST).iter().count(), 1);
    assert_eq!(
        refused(address.clone(), foreign).await.0,
        StatusCode::FORBIDDEN,
        "a foreign Host alone"
    );
    let mut both = process
        .request("GET", "kind-a", CONFIGMAPS)
        .body(empty())
        .unwrap();
    both.headers_mut().append(HOST, attacker);
    assert_eq!(both.headers().get_all(HOST).iter().count(), 2);
    assert_eq!(
        refused(address.clone(), both).await.0,
        StatusCode::FORBIDDEN,
        "its own and a foreign one"
    );
    let from_a_page = process
        .request("GET", "kind-a", CONFIGMAPS)
        .header("origin", "https://attacker.example")
        .body(empty())
        .unwrap();
    assert_eq!(
        refused(address.clone(), from_a_page).await.0,
        StatusCode::FORBIDDEN
    );
    for unclear in [
        "/api/v1/namespaces/a/pods/p/log/../exec",
        "/api/v1/namespaces/a/pods/p/log/%2e%2e/exec",
        "/api/v1/namespaces/a//pods",
        "/api/v1/namespaces/a/./pods",
    ] {
        let request = process
            .request("GET", "kind-a", unclear)
            .body(empty())
            .unwrap();
        assert_eq!(
            refused(address.clone(), request).await.0,
            StatusCode::BAD_REQUEST,
            "{unclear}"
        );
    }
    let seen = fake.seen();
    assert!(seen.is_empty(), "{seen:?}");
}

#[tokio::test]
async fn the_server_sees_the_request_as_kubectl_sent_it_without_the_proxy_s_own_headers() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let process = Process::start(&core, None).await;
    let get = process
        .request("GET", "kind-a", "/api/v1/namespaces/a/configmaps?limit=500")
        .header(
            "accept",
            "application/json;as=Table;v=v1;g=meta.k8s.io,application/json",
        )
        .header("kubectl-command", "kubectl get")
        .header("kubectl-session", "5f0c")
        .body(empty())
        .unwrap();
    let (response, _connection) = send(process.at(), get).await;
    assert_eq!(response.status(), StatusCode::OK);
    let answered: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(answered["kind"], "ConfigMap");

    let seen = fake.seen();
    assert_eq!(seen.len(), 1, "{seen:?}");
    let seen = &seen[0];
    assert_eq!(seen.uri, "/api/v1/namespaces/a/configmaps?limit=500");
    assert!(
        seen.headers.get("authorization").is_none(),
        "{:?}",
        seen.headers
    );
    assert_eq!(
        seen.headers.get(HOST).unwrap(),
        fake.address.to_string().as_str(),
        "the server's own, not the proxy's"
    );
    assert_eq!(seen.headers.get("kubectl-command").unwrap(), "kubectl get");
    assert_eq!(seen.headers.get("kubectl-session").unwrap(), "5f0c");
    let version = env!("CARGO_PKG_VERSION");
    let agents: Vec<_> = seen.headers.get_all("user-agent").iter().collect();
    assert_eq!(
        agents,
        [
            format!("kubectl/v1.34.1 (darwin/arm64) kubernetes/0000000 twigo/{version} (terminal)")
                .as_str()
        ]
    );
    assert_eq!(
        seen.headers.get("accept").unwrap(),
        "application/json;as=Table;v=v1;g=meta.k8s.io,application/json"
    );
    assert!(
        seen.headers
            .keys()
            .all(|name| !name.as_str().starts_with("x-forwarded"))
    );

    let mut bare = process
        .request("GET", "kind-a", "/api/v1/namespaces/a/configmaps")
        .body(empty())
        .unwrap();
    bare.headers_mut().remove("user-agent");
    let (response, _connection) = send(process.at(), bare).await;
    assert_eq!(response.status(), StatusCode::OK);
    let seen = fake.seen();
    let agents: Vec<_> = seen[1].headers.get_all("user-agent").iter().collect();
    assert_eq!(agents, [format!("twigo/{version} (terminal)").as_str()]);
}

#[tokio::test]
async fn a_body_over_the_api_server_s_limit_is_refused_and_not_sent() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let process = Process::start(&core, None).await;
    let post = |size: usize| {
        process
            .request("POST", "kind-a", CONFIGMAPS)
            .body(Full::new(Bytes::from(vec![b' '; size])))
            .unwrap()
    };
    let (status, _) = refused(process.at(), post((3 << 20) + 1)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(fake.writes(Method::POST), 0);
    let (response, _connection) = send(process.at(), post(3 << 20)).await;
    assert_eq!(
        response.status(),
        StatusCode::CREATED,
        "3 MiB itself passes"
    );
    assert_eq!(fake.writes(Method::POST), 1);
}

#[tokio::test]
async fn the_seventeenth_proxied_stream_gets_a_429_while_the_ui_s_requests_pass() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let process = Process::start(&core, None).await;
    let watch = || {
        process
            .request("GET", "kind-a", "/api/v1/namespaces/a/pods?watch=true")
            .body(empty())
            .unwrap()
    };
    let mut open = Vec::new();
    for _ in 0..16 {
        let (response, connection) = send(process.at(), watch()).await;
        assert_eq!(response.status(), StatusCode::OK);
        open.push((response, connection));
    }
    let (response, _connection) = send(process.at(), watch()).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(response.headers().get("retry-after").unwrap(), "1");
    let refusal: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(refusal["reason"], "TooManyRequests");
    let watches = fake
        .seen()
        .iter()
        .filter(|seen| seen.uri.contains("watch=true"))
        .count();
    assert_eq!(watches, 16, "the 17th reached no server");

    let clients = core.clients("kind-a").await.unwrap();
    let usage = *clients.usage().borrow();
    assert_eq!(usage.proxied.held, 16);
    assert_eq!(usage.watches.held, 0, "none of the hub's");
    let ui = Request::get(CONFIGMAPS).body(Vec::new()).unwrap();
    let listed = tokio::time::timeout(WAIT, clients.api.request_text(ui))
        .await
        .expect("the UI waits for none of the proxy's streams");
    listed.unwrap();

    open.pop();
    let freed = tokio::time::timeout(WAIT, async {
        loop {
            if clients.usage().borrow().proxied.held == 15 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    freed
        .await
        .expect("a watch ended by its client frees its stream");
    let (response, _connection) = send(process.at(), watch()).await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn in_guarded_a_write_with_no_window_to_ask_is_denied_and_not_sent() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    for window in [None, Some(&*window)] {
        let process = Process::start(&core, window).await;
        let (status, message) = refused(process.at(), create(&process, "c")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(
            message.contains("asks for an approval, and nothing can ask"),
            "{message}"
        );
    }
    let seen = fake.seen();
    assert!(seen.is_empty(), "not even a dry run: {seen:?}");
    let get = |process: &Process| {
        process
            .request("GET", "kind-a", CONFIGMAPS)
            .body(empty())
            .unwrap()
    };
    let process = Process::start(&core, None).await;
    let (response, _connection) = send(process.at(), get(&process)).await;
    assert_eq!(response.status(), StatusCode::OK, "reads need no approval");
}

#[tokio::test]
async fn a_dry_run_kube_apiserver_may_not_serve_itself_is_a_write_and_no_ask_dry_runs_it() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    let dry_run = |path: &str| {
        process
            .request("PATCH", "kind-a", &format!("{path}?dryRun=All"))
            .header("content-type", "application/merge-patch+json")
            .body(json_body(&json!({})))
            .unwrap()
    };
    let aggregated = "/apis/metrics.k8s.io/v1beta1/namespaces/a/pods/p";
    let unread = "/apis/example.com/v1/namespaces/a/widgets/w";
    for (path, reason) in [
        (aggregated, NoDiff::Aggregated),
        (unread, NoDiff::Unverified),
    ] {
        core.policy()
            .set_mode("kind-a", Some(Mode::ReadOnly))
            .unwrap();
        let (status, _) = refused(process.at(), dry_run(path)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");

        core.policy()
            .set_mode("kind-a", Some(Mode::Guarded))
            .unwrap();
        let sending = tokio::spawn(send(process.at(), dry_run(path)));
        let ask = asked(&mut events).await;
        assert_eq!(ask.class, RequestClass::Write, "{path}");
        assert_eq!(
            ask.detail,
            ApprovalDetail::Unknown {
                reason,
                body: Some("{}".to_owned()),
            },
            "{path}"
        );
        answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
        assert_eq!(sending.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    }
    let seen: Vec<String> = fake
        .seen()
        .iter()
        .map(|seen| format!("{} {}", seen.method, seen.uri))
        .collect();
    let read = |name: &str| format!("GET /apis/apiregistration.k8s.io/v1/apiservices/{name}");
    let unreadable = read("v1.example.com");
    assert_eq!(
        seen,
        [
            read("v1beta1.metrics.k8s.io"),
            unreadable.clone(),
            unreadable.clone(),
            unreadable
        ],
        "an answer read is kept, a refusal is not, and no dry run is sent"
    );
}

#[tokio::test]
async fn a_dry_run_to_a_group_whose_name_cuts_the_apiservice_url_short_stays_a_write() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    core.policy()
        .set_mode("kind-a", Some(Mode::ReadOnly))
        .unwrap();
    let process = Process::start(&core, None).await;
    let dry_run = process
        .request(
            "PATCH",
            "kind-a",
            "/apis/x%3Fy/v1/namespaces/a/widgets/w?dryRun=All",
        )
        .header("content-type", "application/merge-patch+json")
        .body(json_body(&json!({})))
        .unwrap();
    let (status, _) = refused(process.at(), dry_run).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let seen: Vec<String> = fake
        .seen()
        .iter()
        .map(|seen| format!("{} {}", seen.method, seen.uri))
        .collect();
    assert_eq!(
        seen,
        ["GET /apis/apiregistration.k8s.io/v1/apiservices/v1.x?y"],
        "the read was of another APIService, whose answer is not the group's"
    );
}

#[tokio::test]
async fn once_sends_the_write_once_and_its_repeat_asks_again_after_it_reached_the_server() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let first = tokio::spawn(send(process.at(), create(&process, "c")));
    let ask = asked(&mut events).await;
    assert_eq!(ask.context, "kind-a");
    assert_eq!(ask.process, "Terminal 1");
    assert_eq!(ask.command.as_deref(), Some("kubectl create"));
    assert_eq!(
        (ask.verb.as_str(), ask.class),
        ("create", RequestClass::Write)
    );
    assert_eq!(
        ask.target, "configmaps/c in a",
        "by the name its dry run stores"
    );
    assert_eq!((ask.typed, ask.lasting_minutes), (false, Some(15)));
    let ApprovalDetail::Diff { live, result, .. } = &ask.detail else {
        panic!("a create in the core group dry-runs: {:?}", ask.detail);
    };
    assert_eq!(*live, Value::Null, "nothing lives before a create");
    assert_eq!(result["metadata"]["name"], "c");
    assert_eq!(fake.writes(Method::POST), 0, "nothing sent while it asks");
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    let (response, _connection) = first.await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(fake.writes(Method::POST), 1);

    let second = tokio::spawn(send(process.at(), create(&process, "c")));
    let again = asked(&mut events).await;
    assert_ne!(again.id, ask.id);
    answer_with(&core, &window, &again, ApprovalAnswer::Deny, None);
    let (response, _connection) = second.await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        fake.writes(Method::POST),
        1,
        "the denied repeat was not sent"
    );
}

#[tokio::test]
async fn a_create_is_named_as_its_dry_run_stores_it_or_by_its_path_alone() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    let reviews = "/apis/authorization.k8s.io/v1/subjectaccessreviews";
    for (path, sent, named) in [
        (
            CONFIGMAPS,
            r#"{"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"prod-db"},"metadata":{"generateName":"x-"}}"#,
            "configmaps/prod-db in a",
        ),
        (
            CONFIGMAPS,
            r#"{"apiVersion":"v1","kind":"ConfigMap","metadata":{"generateName":"feature-"}}"#,
            "configmaps/feature-… in a",
        ),
        (
            reviews,
            r#"{"apiVersion":"authorization.k8s.io/v1","kind":"SubjectAccessReview","metadata":{"name":"sar"},"spec":{"user":"x"}}"#,
            "subjectaccessreviews",
        ),
    ] {
        let creating = process
            .request("POST", "kind-a", path)
            .header("content-type", "application/json")
            .body(Full::new(Bytes::from(sent)))
            .unwrap();
        let sending = tokio::spawn(send(process.at(), creating));
        let ask = asked(&mut events).await;
        assert_eq!(ask.target, named, "{sent}: {:?}", ask.detail);
        answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
        sending.await.unwrap();
    }
}

#[tokio::test]
async fn lasting_lets_later_writes_through_but_deletes_until_the_mode_changes() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let first = tokio::spawn(send(process.at(), create(&process, "one")));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Lasting, None);
    assert_eq!(first.await.unwrap().0.status(), StatusCode::CREATED);

    let patch = process
        .request("PATCH", "kind-a", &format!("{CONFIGMAPS}/one"))
        .header("content-type", "application/merge-patch+json")
        .body(json_body(&json!({ "data": { "k": "w" } })))
        .unwrap();
    let (response, _connection) = send(process.at(), patch).await;
    assert_eq!(response.status(), StatusCode::OK, "sent without an ask");
    assert!(events.try_recv().is_err(), "nothing asked");
    assert_eq!(fake.writes(Method::PATCH), 1);

    let delete = process
        .request("DELETE", "kind-a", &format!("{CONFIGMAPS}/one"))
        .header("content-type", "application/json")
        .body(json_body(&json!({ "kind": "DeleteOptions", "apiVersion": "v1", "propagationPolicy": "Background" })))
        .unwrap();
    let deleting = tokio::spawn(send(process.at(), delete));
    let ask = asked(&mut events).await;
    assert_eq!((ask.typed, ask.lasting_minutes), (true, None));
    assert_eq!(
        ask.detail,
        ApprovalDetail::Delete {
            propagation: Some("Background".to_owned())
        }
    );
    let untyped = core.answer_approval(
        &window,
        AnswerApproval {
            id: ask.id,
            answer: ApprovalAnswer::Once,
            typed: Some("kind-b".to_owned()),
        },
    );
    assert_eq!(untyped.unwrap_err().kind, ErrorKind::InvalidInput);
    let lasting = core.answer_approval(
        &window,
        AnswerApproval {
            id: ask.id,
            answer: ApprovalAnswer::Lasting,
            typed: Some("kind-a".to_owned()),
        },
    );
    assert_eq!(lasting.unwrap_err().kind, ErrorKind::InvalidInput);
    let another = windows.open("another");
    let elsewhere = core.answer_approval(
        &another,
        AnswerApproval {
            id: ask.id,
            answer: ApprovalAnswer::Once,
            typed: Some("kind-a".to_owned()),
        },
    );
    assert_eq!(elsewhere.unwrap_err().kind, ErrorKind::Forbidden);
    assert_eq!(fake.writes(Method::DELETE), 0);
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, Some("kind-a"));
    assert_eq!(deleting.await.unwrap().0.status(), StatusCode::OK);
    assert_eq!(fake.writes(Method::DELETE), 1);
    let gone = core.answer_approval(
        &window,
        AnswerApproval {
            id: ask.id,
            answer: ApprovalAnswer::Once,
            typed: Some("kind-a".to_owned()),
        },
    );
    assert_eq!(gone.unwrap_err().kind, ErrorKind::NotFound);

    core.policy()
        .set_mode("kind-a", Some(Mode::ReadWrite))
        .unwrap();
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let after = tokio::spawn(send(process.at(), create(&process, "two")));
    let ask = asked(&mut events).await;
    assert_eq!(ask.verb, "create", "the grant ended with the mode's change");
    answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
    assert_eq!(after.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    assert_eq!(fake.writes(Method::POST), 1);
}

#[tokio::test]
async fn lasting_lets_through_the_writes_of_its_process_already_waiting_but_a_delete() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    let other = Process::start(&core, Some(&window)).await;

    let first = tokio::spawn(send(process.at(), create(&process, "one")));
    let answered = asked(&mut events).await;
    let second = tokio::spawn(send(process.at(), create(&process, "two")));
    let waiting = asked(&mut events).await;
    let deleting = tokio::spawn(send(process.at(), delete(&process, "three")));
    let delete = asked(&mut events).await;
    let elsewhere = tokio::spawn(send(other.at(), create(&other, "four")));
    let others = asked(&mut events).await;
    answer_with(&core, &window, &answered, ApprovalAnswer::Lasting, None);
    let withdrawn = tokio::time::timeout(WAIT / 2, events.recv()).await;
    assert_eq!(
        withdrawn.ok().flatten(),
        Some(ApprovalEvent::Withdrawn { id: waiting.id }),
        "the waiting write goes on under the grant"
    );
    assert_eq!(first.await.unwrap().0.status(), StatusCode::CREATED);
    assert_eq!(second.await.unwrap().0.status(), StatusCode::CREATED);
    assert!(
        events.try_recv().is_err(),
        "the delete and another process's write wait"
    );
    assert_eq!(fake.writes(Method::POST), 2);
    assert_eq!(fake.writes(Method::DELETE), 0);

    answer_with(
        &core,
        &window,
        &delete,
        ApprovalAnswer::Once,
        Some("kind-a"),
    );
    assert_eq!(deleting.await.unwrap().0.status(), StatusCode::OK);
    answer_with(&core, &window, &others, ApprovalAnswer::Deny, None);
    assert_eq!(elsewhere.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    assert_eq!(fake.writes(Method::POST), 2);
    let audit = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    let answers: Vec<String> = audit
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|line| line["event"] == "approval")
        .map(|line| line["answer"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(answers, ["lasting", "lasting", "once", "denied"]);
}

/// `request`, with `slow=1` added to its query.
fn slow(mut request: Request<Full<Bytes>>) -> Request<Full<Bytes>> {
    let uri = request.uri().to_string();
    let joined = if uri.contains('?') { '&' } else { '?' };
    *request.uri_mut() = format!("{uri}{joined}slow=1").parse().unwrap();
    request
}

/// Until the fake has seen `count` requests that `what` picks.
async fn seen_by(fake: &Fake, count: usize, what: impl Fn(&Seen) -> bool) {
    let waited = tokio::time::timeout(WAIT, async {
        while fake.seen().iter().filter(|seen| what(seen)).count() < count {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    waited.await.expect("the fake sees it");
}

fn post_of_c(seen: &Seen) -> bool {
    seen.method == Method::POST && !seen.uri.contains("dryRun")
}

#[tokio::test]
async fn once_covers_no_repeat_while_its_request_is_under_way() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let first = tokio::spawn(send(process.at(), slow(create(&process, "c"))));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    seen_by(&fake, 1, post_of_c).await;
    let repeat = tokio::spawn(send(process.at(), slow(create(&process, "c"))));
    let again = asked(&mut events).await;
    answer_with(&core, &window, &again, ApprovalAnswer::Deny, None);
    assert_eq!(repeat.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    assert_eq!(first.await.unwrap().0.status(), StatusCode::CREATED);
    assert_eq!(fake.writes(Method::POST), 1);

    let is_exec = |seen: &Seen| seen.uri.contains("/exec");
    let first = tokio::spawn(send(process.at(), slow(exec(&process, "p", "sh", true))));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    seen_by(&fake, 1, is_exec).await;
    let repeat = tokio::spawn(send(process.at(), slow(exec(&process, "p", "sh", false))));
    let again = asked(&mut events).await;
    answer_with(&core, &window, &again, ApprovalAnswer::Deny, None);
    assert_eq!(repeat.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    let (response, _connection) = first.await.unwrap();
    assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
    assert_eq!(execs(&fake), 1);
}

#[tokio::test]
async fn once_covers_no_rerun_once_its_request_reached_the_server_and_its_client_went() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let first = tokio::spawn(send(process.at(), slow(create(&process, "c"))));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    seen_by(&fake, 1, post_of_c).await;
    first.abort();
    tokio::time::sleep(SLOW + Duration::from_millis(500)).await;
    let rerun = tokio::spawn(send(process.at(), slow(create(&process, "c"))));
    let again = asked(&mut events).await;
    answer_with(&core, &window, &again, ApprovalAnswer::Deny, None);
    assert_eq!(rerun.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    assert_eq!(fake.writes(Method::POST), 1);
}

#[tokio::test]
async fn once_covers_a_repeat_after_the_proxy_s_own_429() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    let clients = core.clients("kind-a").await.unwrap();
    let mut open = Vec::new();
    for _ in 0..16 {
        let watch = process
            .request("GET", "kind-a", "/api/v1/namespaces/a/pods?watch=true")
            .body(empty())
            .unwrap();
        open.push(send(process.at(), watch).await);
    }

    let first = tokio::spawn(send(process.at(), create(&process, "c")));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    let (response, _connection) = first.await.unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    open.pop();
    let freed = tokio::time::timeout(WAIT, async {
        while clients.usage().borrow().proxied.held != 15 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    freed
        .await
        .expect("a watch ended by its client frees its stream");
    let (response, _connection) = send(process.at(), create(&process, "c")).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert!(events.try_recv().is_err(), "the 429 reached no server");
    assert_eq!(fake.writes(Method::POST), 1);
}

/// The 16 proxied streams of `kind-a`, held open by watches of `process`.
async fn all_streams(process: &Process) -> Vec<(Response<Incoming>, Connection)> {
    let mut open = Vec::new();
    for _ in 0..16 {
        let watch = process
            .request("GET", "kind-a", "/api/v1/namespaces/a/pods?watch=true")
            .body(empty())
            .unwrap();
        open.push(send(process.at(), watch).await);
    }
    open
}

/// Ends one of `open` and waits until its stream is free.
async fn free_one(core: &Core, open: &mut Vec<(Response<Incoming>, Connection)>) {
    open.pop();
    let clients = core.clients("kind-a").await.unwrap();
    let freed = tokio::time::timeout(WAIT, async {
        while clients.usage().borrow().proxied.held != open.len() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    freed
        .await
        .expect("a watch ended by its client frees its stream");
}

fn as_admin(mut request: Request<Full<Bytes>>) -> Request<Full<Bytes>> {
    let headers = request.headers_mut();
    headers.insert("impersonate-user", "system:admin".parse().unwrap());
    headers.insert("impersonate-group", "system:masters".parse().unwrap());
    request
}

fn as_nobody(mut request: Request<Full<Bytes>>) -> Request<Full<Bytes>> {
    let headers = request.headers_mut();
    headers.insert("impersonate-user", "nobody".parse().unwrap());
    request
}

#[tokio::test]
async fn a_given_back_once_is_taken_by_one_repeat_at_a_time() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let mut open = all_streams(&process).await;
    let first = tokio::spawn(send(process.at(), slow(create(&process, "c"))));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    let (response, _connection) = first.await.unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    free_one(&core, &mut open).await;
    let taking = tokio::spawn(send(process.at(), slow(create(&process, "c"))));
    seen_by(&fake, 1, post_of_c).await;
    let second = tokio::spawn(send(process.at(), slow(create(&process, "c"))));
    let again = asked(&mut events).await;
    answer_with(&core, &window, &again, ApprovalAnswer::Deny, None);
    assert_eq!(second.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    assert_eq!(taking.await.unwrap().0.status(), StatusCode::CREATED);
    assert_eq!(fake.writes(Method::POST), 1);
}

#[tokio::test]
async fn a_given_back_once_covers_no_repeat_that_acts_as_someone_else() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let first = as_nobody(exec(&process, "refuses", "sh", true));
    let websocket = tokio::spawn(send(process.at(), first));
    let ask = asked(&mut events).await;
    assert_eq!(ask.impersonate.as_deref(), Some("nobody"));
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    assert_eq!(websocket.await.unwrap().0.status(), StatusCode::BAD_REQUEST);
    let repeat = as_admin(exec(&process, "refuses", "sh", false));
    let spdy = tokio::spawn(send(process.at(), repeat));
    let again = asked(&mut events).await;
    assert_eq!(
        again.impersonate.as_deref(),
        Some("system:admin, groups system:masters")
    );
    answer_with(&core, &window, &again, ApprovalAnswer::Deny, None);
    assert_eq!(spdy.await.unwrap().0.status(), StatusCode::FORBIDDEN);

    let mut open = all_streams(&process).await;
    let first = tokio::spawn(send(process.at(), as_nobody(create(&process, "c"))));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    let (response, _connection) = first.await.unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    free_one(&core, &mut open).await;
    let repeat = tokio::spawn(send(process.at(), as_admin(create(&process, "c"))));
    let again = asked(&mut events).await;
    assert_eq!(
        again.impersonate.as_deref(),
        Some("system:admin, groups system:masters")
    );
    answer_with(&core, &window, &again, ApprovalAnswer::Deny, None);
    assert_eq!(repeat.await.unwrap().0.status(), StatusCode::FORBIDDEN);

    let as_masters: Vec<String> = fake
        .seen()
        .iter()
        .filter(|seen| seen.headers.get("impersonate-group").is_some())
        .filter(|seen| !seen.uri.contains("dryRun"))
        .map(|seen| format!("{} {}", seen.method, seen.uri))
        .collect();
    assert!(as_masters.is_empty(), "{as_masters:?}");
}

#[tokio::test]
async fn no_word_of_the_server_s_about_a_secret_reaches_its_ask() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    let unsaid = "Twigo does not show its words, which may quote the Secret's values";
    let shown = |ask: &ApprovalAsk| {
        let text = serde_json::to_string(ask).unwrap();
        assert!(
            !text.contains(SECRET_VALUE) && !text.contains("secret-value"),
            "{text}"
        );
    };

    for (kind, patch) in [
        (
            "application/json-patch+json",
            json!([{ "op": "add", "path": "/data/bad", "value": "!!" }]),
        ),
        (
            "application/merge-patch+json",
            json!({ "metadata": { "labels": { "team": "a" } } }),
        ),
    ] {
        let patching = process
            .request("PATCH", "kind-a", "/api/v1/namespaces/a/secrets/s")
            .header("content-type", kind)
            .body(json_body(&patch))
            .unwrap();
        let sending = tokio::spawn(send(process.at(), patching));
        let ask = asked(&mut events).await;
        shown(&ask);
        let ApprovalDetail::Unknown {
            reason: NoDiff::Refused { error },
            body: None,
        } = &ask.detail
        else {
            panic!("{kind}: {:?}", ask.detail);
        };
        assert_eq!(
            (error.message.as_str(), &error.server),
            (unsaid, &None),
            "{kind}"
        );
        answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
        sending.await.unwrap();
    }
    let reads = fake
        .seen()
        .iter()
        .filter(|seen| seen.method == Method::GET)
        .count();
    assert_eq!(reads, 0, "a refused ask reads no Secret");

    let replacing = process
        .request("PUT", "kind-a", "/api/v1/namespaces/a/secrets/s")
        .header("content-type", "application/json")
        .body(json_body(&json!({ "apiVersion": "v1", "kind": "Secret", "metadata": { "name": "s" }, "stringData": { "user": "admin" } })))
        .unwrap();
    let sending = tokio::spawn(send(process.at(), replacing));
    let ask = asked(&mut events).await;
    shown(&ask);
    let ApprovalDetail::Diff { warnings, .. } = &ask.detail else {
        panic!("a dry run the server took: {:?}", ask.detail);
    };
    assert_eq!(*warnings, [unsaid]);
    answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
    sending.await.unwrap();
    assert_eq!(fake.writes(Method::PATCH) + fake.writes(Method::PUT), 0);
}

#[tokio::test]
async fn no_word_of_the_server_s_about_a_helm_release_nor_a_body_of_one_reaches_its_ask() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    let unsaid =
        "Twigo does not show its words, which may quote the Helm release the ConfigMap holds";
    let path = format!("{CONFIGMAPS}/{RELEASE}");
    let mut stored = release_config_map();
    stored["metadata"]
        .as_object_mut()
        .unwrap()
        .remove("resourceVersion");
    let mut superseded = stored.clone();
    superseded["metadata"]["labels"]["status"] = json!("superseded");

    for (method, path, kind, sent) in [
        (
            "PATCH",
            path.as_str(),
            "application/merge-patch+json",
            json!({ "data": { "x": 1 } }),
        ),
        ("POST", CONFIGMAPS, "application/json", stored),
        ("PUT", path.as_str(), "application/json", superseded),
    ] {
        let writing = process
            .request(method, "kind-a", path)
            .header("content-type", kind)
            .body(json_body(&sent))
            .unwrap();
        let sending = tokio::spawn(send(process.at(), writing));
        let ask = asked(&mut events).await;
        let text = serde_json::to_string(&ask).unwrap();
        assert!(!text.contains(RELEASE_VALUE), "{method}: {text}");
        match &ask.detail {
            ApprovalDetail::Unknown {
                reason: NoDiff::Refused { error },
                body: None,
            } if method != "PUT" => {
                assert_eq!(
                    (error.message.as_str(), &error.server),
                    (unsaid, &None),
                    "{method}"
                );
            }
            ApprovalDetail::Diff { warnings, .. } if method == "PUT" => {
                assert_eq!(*warnings, [unsaid]);
            }
            detail => panic!("{method}: {detail:?}"),
        }
        answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
        sending.await.unwrap();
    }
    let writes = [Method::PATCH, Method::POST, Method::PUT].map(|method| fake.writes(method));
    assert_eq!(writes, [0, 0, 0]);
}

#[tokio::test]
async fn a_dry_run_the_server_refuses_is_told_with_its_code_and_its_own_words() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    let patching = process
        .request("PATCH", "kind-a", &format!("{CONFIGMAPS}/vetoed"))
        .header("content-type", "application/merge-patch+json")
        .body(json_body(&json!({ "data": { "k": "w" } })))
        .unwrap();
    let sending = tokio::spawn(send(process.at(), patching));
    let ask = asked(&mut events).await;
    let ApprovalDetail::Unknown {
        reason: NoDiff::Refused { error },
        ..
    } = &ask.detail
    else {
        panic!("{:?}", ask.detail);
    };
    assert_eq!(error.code, ErrorCode::ServerInvalid);
    assert_eq!(
        error.message,
        "admission webhook \"x\" does not support dry run"
    );
    assert_eq!(error.server.as_ref().unwrap().reason, "BadRequest");
    answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
    sending.await.unwrap();
}

#[tokio::test]
async fn a_given_back_once_covers_no_repeat_of_another_content_type() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    let patch = |kind: &str| {
        process
            .request("PATCH", "kind-a", &format!("{CONFIGMAPS}/c"))
            .header("content-type", kind)
            .body(json_body(&json!({ "data": { "k": "w" } })))
            .unwrap()
    };

    let mut open = all_streams(&process).await;
    let first = tokio::spawn(send(process.at(), patch("application/merge-patch+json")));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    let (response, _connection) = first.await.unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    free_one(&core, &mut open).await;
    let repeat = tokio::spawn(send(
        process.at(),
        patch("application/strategic-merge-patch+json"),
    ));
    let again = asked(&mut events).await;
    answer_with(&core, &window, &again, ApprovalAnswer::Deny, None);
    assert_eq!(repeat.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    assert_eq!(fake.writes(Method::PATCH), 0);
}

/// What the catalog says of `kind-a` for its mode, none while it lists none.
async fn said_of_kind_a(core: &Core) -> Option<(bool, Option<Environment>, Fingerprint)> {
    let contexts = core.catalog.contexts().await;
    let found = contexts.find("kind-a")?;
    Some((found.read_only, found.environment, found.fingerprint))
}

/// Writes `text` to the core's kubeconfig and waits until what the catalog
/// says of `kind-a` is `wanted`, or other than it.
async fn rewrite(
    core: &Core,
    dir: &Path,
    text: &str,
    said: Option<(bool, Option<Environment>, Fingerprint)>,
    wanted: bool,
) {
    std::fs::write(dir.join("config"), text).unwrap();
    let waited = tokio::time::timeout(WAIT, async {
        while (said_of_kind_a(core).await == said) != wanted {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    waited
        .await
        .expect("the catalog reads the kubeconfig again");
}

#[tokio::test]
async fn lasting_ends_with_a_change_of_what_the_catalog_says_that_went_back() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let server = format!("http://{}", fake.address);
    let first = kubeconfig(&server, KIND_A);
    let marked = |extension: &str| {
        let kind_a = format!(
            "
- name: kind-a
  context:
    cluster: fake
    user: nobody
    namespace: a
    extensions:
    - name: twigo
      extension: {extension}"
        );
        kubeconfig(&server, &kind_a)
    };
    let said = said_of_kind_a(&core).await;
    let mut outlived = Vec::new();
    for (what, changed) in [
        ("its connection", kubeconfig("http://127.0.0.1:1", KIND_A)),
        ("twigo.readOnly", marked("{ readOnly: true }")),
        ("its environment", marked("{ environment: Staging }")),
        ("its listing", kubeconfig(&server, "")),
    ] {
        let process = Process::start(&core, Some(&window)).await;
        let granted = tokio::spawn(send(process.at(), create(&process, "one")));
        let ask = asked(&mut events).await;
        answer_with(&core, &window, &ask, ApprovalAnswer::Lasting, None);
        assert_eq!(granted.await.unwrap().0.status(), StatusCode::CREATED);
        rewrite(&core, dir.path(), &changed, said, false).await;
        rewrite(&core, dir.path(), &first, said, true).await;
        assert_eq!(core.policy().access("kind-a").mode, Mode::Guarded, "{what}");

        let after = tokio::spawn(send(process.at(), create(&process, "two")));
        match tokio::time::timeout(WAIT, events.recv()).await {
            Ok(Some(ApprovalEvent::Asked { ask })) => {
                answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
                assert_eq!(after.await.unwrap().0.status(), StatusCode::FORBIDDEN);
            }
            _ => outlived.push(what),
        }
    }
    assert!(
        outlived.is_empty(),
        "the grant outlived a change of {outlived:?} that went back"
    );
    assert_eq!(fake.writes(Method::POST), 4, "the grants' first writes");

    let process = Process::start(&core, Some(&window)).await;
    let granted = tokio::spawn(send(process.at(), create(&process, "one")));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Lasting, None);
    assert_eq!(granted.await.unwrap().0.status(), StatusCode::CREATED);
    let kind_b = || async {
        let contexts = core.catalog.contexts().await;
        contexts.find("kind-b").unwrap().fingerprint
    };
    let before = kind_b().await;
    let other = first.replace("user: nobody }", "user: nobody, namespace: b }");
    std::fs::write(dir.path().join("config"), other).unwrap();
    let moved = tokio::time::timeout(WAIT, async {
        while kind_b().await == before {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    moved.await.expect("the catalog reads the kubeconfig again");
    let (response, _connection) = send(process.at(), create(&process, "two")).await;
    assert_eq!(
        response.status(),
        StatusCode::CREATED,
        "another context's change"
    );
    assert!(events.try_recv().is_err(), "the grant holds");
}

#[tokio::test]
async fn a_denial_covers_the_request_s_repeat() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let first = tokio::spawn(send(process.at(), create(&process, "c")));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
    assert_eq!(first.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    let (status, message) = refused(process.at(), create(&process, "c")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(message.contains("was denied"), "{message}");
    assert!(events.try_recv().is_err(), "the repeat asked nothing");
    assert_eq!(fake.writes(Method::POST), 0);
}

#[tokio::test]
async fn an_ask_says_every_identity_the_request_acts_as() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    let mut acting = create(&process, "c");
    for (name, value) in [
        ("impersonate-user", "x"),
        ("impersonate-group", "system:masters"),
        ("impersonate-group", "dev"),
        ("impersonate-uid", "42"),
        ("impersonate-extra-scopes", "view"),
        ("impersonate-extra-scopes", "edit"),
        ("impersonate-extra-acme.com%2fteam", "blue"),
    ] {
        acting.headers_mut().append(name, value.parse().unwrap());
    }
    let sent = tokio::spawn(send(process.at(), acting));
    let ask = asked(&mut events).await;
    assert_eq!(
        ask.impersonate.as_deref(),
        Some(
            "x, groups system:masters, dev, uid 42, extra acme.com/team=blue, scopes=view, scopes=edit"
        )
    );
    answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
    sent.await.unwrap();

    let sent = tokio::spawn(send(process.at(), create(&process, "d")));
    let ask = asked(&mut events).await;
    assert_eq!(ask.impersonate, None, "acting as nobody else");
    answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
    sent.await.unwrap();
}

#[tokio::test]
async fn an_ask_is_withdrawn_when_its_client_goes() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let client = tokio::spawn(send(process.at(), create(&process, "c")));
    let ask = asked(&mut events).await;
    client.abort();
    let withdrawn = tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("withdrawn");
    assert_eq!(withdrawn, Some(ApprovalEvent::Withdrawn { id: ask.id }));
    let late = core.answer_approval(
        &window,
        AnswerApproval {
            id: ask.id,
            answer: ApprovalAnswer::Once,
            typed: None,
        },
    );
    assert_eq!(late.unwrap_err().kind, ErrorKind::NotFound);
    assert_eq!(fake.writes(Method::POST), 0);
}

#[tokio::test]
async fn an_exec_is_spliced_and_ends_when_its_context_turns_read_only() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let process = Process::start(&core, None).await;
    let exec = process
        .request(
            "GET",
            "kind-a",
            "/api/v1/namespaces/a/pods/p/exec?command=sh&stdin=true",
        )
        .header("connection", "Upgrade")
        .header(UPGRADE, "websocket")
        .header("sec-websocket-key", "a2V5")
        .header("sec-websocket-protocol", "v5.channel.k8s.io")
        .body(empty())
        .unwrap();
    let (response, _connection) = send(process.at(), exec).await;
    assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
    assert_eq!(
        response.headers().get("sec-websocket-accept").unwrap(),
        "accepted"
    );
    let seen = fake.seen();
    assert_eq!(seen[0].headers.get("sec-websocket-key").unwrap(), "a2V5");
    assert_eq!(seen[0].headers.get(UPGRADE).unwrap(), "websocket");
    let clients = core.clients("kind-a").await.unwrap();
    assert_eq!(clients.usage().borrow().sessions.held, 1);

    let mut upgraded = TokioIo::new(hyper::upgrade::on(response).await.unwrap());
    upgraded.write_all(b"ping").await.unwrap();
    let mut echoed = [0; 4];
    upgraded.read_exact(&mut echoed).await.unwrap();
    assert_eq!(&echoed, b"ping");

    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    upgraded.write_all(b"more").await.unwrap();
    upgraded.read_exact(&mut echoed).await.unwrap();
    assert_eq!(&echoed, b"more", "guarded ends no session");

    core.policy()
        .set_mode("kind-a", Some(Mode::ReadOnly))
        .unwrap();
    let mut rest = Vec::new();
    let ended = tokio::time::timeout(WAIT, upgraded.read_to_end(&mut rest)).await;
    assert!(
        ended
            .expect("the session ends")
            .is_ok_and(|_| rest.is_empty())
    );
    let freed = tokio::time::timeout(WAIT, async {
        while clients.usage().borrow().sessions.held != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    freed.await.expect("its session freed");
}

/// Until the context's clients hold `proxied` streams and `sessions`.
async fn held(core: &Core, proxied: usize, sessions: usize) {
    let clients = core.clients("kind-a").await.unwrap();
    let waited = tokio::time::timeout(WAIT, async {
        loop {
            let usage = *clients.usage().borrow();
            if (usage.proxied.held, usage.sessions.held) == (proxied, sessions) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    let usage = *clients.usage().borrow();
    waited.await.unwrap_or_else(|_| panic!("{usage:?}"));
}

#[tokio::test]
async fn dropping_a_process_ends_its_watch_and_its_splice_and_frees_their_streams() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let process = Process::start(&core, None).await;
    let watch = process
        .request("GET", "kind-a", "/api/v1/namespaces/a/pods?watch=true")
        .body(empty())
        .unwrap();
    let (watching, _watch) = send(process.at(), watch).await;
    assert_eq!(watching.status(), StatusCode::OK);
    let (switched, _exec) = send(process.at(), exec(&process, "p", "sh", true)).await;
    assert_eq!(switched.status(), StatusCode::SWITCHING_PROTOCOLS);
    let mut upgraded = TokioIo::new(hyper::upgrade::on(switched).await.unwrap());
    held(&core, 1, 1).await;

    drop(process.handle);
    let watched = tokio::time::timeout(WAIT, watching.into_body().collect()).await;
    assert!(watched.is_ok(), "the watch ends");
    let mut rest = Vec::new();
    let spliced = tokio::time::timeout(WAIT, upgraded.read_to_end(&mut rest)).await;
    assert!(spliced.is_ok(), "the splice ends");
    held(&core, 0, 0).await;
}

#[tokio::test]
async fn dropping_a_process_ends_a_watch_whose_client_reads_nothing() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let process = Process::start(&core, None).await;
    let at = process.at();
    let stream = TcpStream::connect(at.address).await.unwrap();
    let mut stream = at
        .tls
        .connect(ServerName::IpAddress(at.address.ip().into()), stream)
        .await
        .unwrap();
    let watch = format!(
        "GET {}/api/v1/namespaces/a/pods?watch=true&flood=1 HTTP/1.1\r\nhost: {}\r\nauthorization: Bearer {}\r\n\r\n",
        process.prefix("kind-a"),
        at.address,
        process.token("kind-a"),
    );
    stream.write_all(watch.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    held(&core, 1, 0).await;
    let stalled = tokio::time::timeout(WAIT, async {
        let mut last = 0;
        loop {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let given = fake.floods.given.load(Ordering::SeqCst);
            if given > 0 && given == last {
                return;
            }
            last = given;
        }
    });
    stalled
        .await
        .expect("the flood stalls on a client that reads nothing");

    drop(process.handle);
    held(&core, 0, 0).await;
    let ended = tokio::time::timeout(WAIT, async {
        while fake.floods.running.load(Ordering::SeqCst) != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    ended.await.expect("the upstream stream ends");
    let mut buffer = vec![0; 1 << 20];
    let cut = tokio::time::timeout(WAIT, async {
        while stream.read(&mut buffer).await.is_ok_and(|read| read > 0) {}
    });
    cut.await.expect("the client's connection ends");
}

#[tokio::test]
async fn a_process_s_end_cuts_no_connection_that_wrote_its_answer_and_serves_another() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let clients = core.clients("kind-a").await.unwrap();
    let other = Process::start(&core, None).await;
    let big = json!({ "apiVersion": "v1", "kind": "ConfigMap", "metadata": { "name": "big" }, "data": { "k": "x".repeat(1 << 20) } });
    let runs = 40;
    let mut cut = Vec::new();
    for run in 0..runs {
        let process = Process::start(&core, None).await;
        let mut connection = connect(process.at()).await;
        let post = process
            .request("POST", "kind-a", CONFIGMAPS)
            .header("content-type", "application/json")
            .body(json_body(&big))
            .unwrap();
        let mut usage = clients.usage();
        usage.borrow_and_update();
        let handle = process.handle;
        let ending = tokio::spawn(async move {
            let mut held = false;
            while usage.changed().await.is_ok() {
                if usage.borrow().proxied.held > 0 {
                    held = true;
                } else if held {
                    break;
                }
            }
            drop(handle);
        });
        let response = connection.sender.send_request(post).await.unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let whole = response.into_body().collect().await;
        tokio::time::timeout(WAIT, ending)
            .await
            .expect("the answer's stream let go")
            .unwrap();
        let next = other
            .request("GET", "kind-a", CONFIGMAPS)
            .body(empty())
            .unwrap();
        let sent = match connection.sender.ready().await {
            Ok(()) => connection
                .sender
                .send_request(next)
                .await
                .map(|response| response.status()),
            Err(error) => Err(error),
        };
        if whole.is_err() || !sent.is_ok_and(|status| status == StatusCode::OK) {
            cut.push(run);
        }
    }
    assert!(cut.is_empty(), "cut in runs {cut:?} of {runs}");
}

/// The answer to a `GET` of `path` on `kind-a`, which the fake holds open.
async fn held_open(process: &Process, path: &str) -> (Incoming, Connection) {
    let request = process
        .request("GET", "kind-a", &format!("{path}?watch=true"))
        .body(empty())
        .unwrap();
    let (response, connection) = send(process.at(), request).await;
    assert_eq!(response.status(), StatusCode::OK, "{path}");
    (response.into_body(), connection)
}

async fn still_open(body: &mut Incoming) -> bool {
    tokio::time::timeout(Duration::from_millis(300), body.frame())
        .await
        .is_err()
}

async fn ends(body: Incoming) -> bool {
    tokio::time::timeout(WAIT, body.collect()).await.is_ok()
}

#[tokio::test]
async fn a_relock_ends_an_exec_class_answer_without_an_upgrade_and_leaves_a_read() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let process = Process::start(&core, None).await;
    let (mut node, _node) = held_open(&process, "/api/v1/nodes/n/proxy/logs").await;
    let (mut service, _service) =
        held_open(&process, "/api/v1/namespaces/a/services/s/proxy/x").await;
    let (mut watch, _watch) = held_open(&process, "/api/v1/namespaces/a/pods").await;
    let (refusal, _refusal) = send(process.at(), exec(&process, "holds", "sh", true)).await;
    assert_eq!(refusal.status(), StatusCode::BAD_REQUEST);
    let mut refusal = refusal.into_body();
    held(&core, 3, 1).await;

    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    assert!(still_open(&mut node).await, "guarded ends none");
    assert!(still_open(&mut refusal).await, "guarded ends none");
    core.policy()
        .set_mode("kind-a", Some(Mode::ReadOnly))
        .unwrap();
    assert!(ends(node).await, "read-only ends the node's proxy");
    assert!(ends(refusal).await, "read-only ends an exec's refusal");
    held(&core, 2, 0).await;
    assert!(
        still_open(&mut service).await,
        "read-only lets a service's proxy through"
    );
    assert!(still_open(&mut watch).await, "a relock leaves a read");
}

#[tokio::test]
async fn an_exec_class_answer_whose_relock_watch_panics_ends() {
    twigo_panic::inject::arm("proxy relock", 1);
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let process = Process::start(&core, None).await;
    let (node, _node) = held_open(&process, "/api/v1/nodes/n/proxy/logs").await;
    assert!(ends(node).await, "a watch that cannot wait fails closed");
}

#[tokio::test]
async fn a_relock_leaves_a_write_s_answer_and_a_forward_s_that_read_only_allows() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    core.policy()
        .set_mode("kind-a", Some(Mode::ReadWrite))
        .unwrap();
    let process = Process::start(&core, None).await;
    let post = |path: &str| {
        process
            .request("POST", "kind-a", path)
            .header("content-type", "application/json")
            .body(json_body(&json!({})))
            .unwrap()
    };
    let (binding, _b) = send(
        process.at(),
        post("/api/v1/namespaces/a/pods/holds/binding"),
    )
    .await;
    let (eviction, _e) = send(
        process.at(),
        post("/api/v1/namespaces/a/pods/holds/eviction"),
    )
    .await;
    let forward = process
        .request("GET", "kind-a", "/api/v1/namespaces/a/pods/holds/proxy/x")
        .body(empty())
        .unwrap();
    let (forward, _f) = send(process.at(), forward).await;
    let exec = process
        .request("POST", "kind-a", "/api/v1/namespaces/a/pods/holds/proxy/x")
        .body(empty())
        .unwrap();
    let (exec, _x) = send(process.at(), exec).await;
    let (mut binding, mut eviction, mut forward, exec) = (
        binding.into_body(),
        eviction.into_body(),
        forward.into_body(),
        exec.into_body(),
    );
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    assert!(still_open(&mut binding).await);
    core.policy()
        .set_mode("kind-a", Some(Mode::ReadOnly))
        .unwrap();
    assert!(
        ends(exec).await,
        "the exec-class POST to a pod's proxy ends"
    );
    assert!(
        still_open(&mut binding).await,
        "a write's held answer stays"
    );
    assert!(
        still_open(&mut eviction).await,
        "an eviction's held answer stays"
    );
    assert!(
        still_open(&mut forward).await,
        "a forward stays while read-only allows it"
    );
}

#[tokio::test]
async fn a_relock_ends_a_forward_class_answer_where_read_only_refuses_port_forwards() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("policy.json"),
        r#"{"readOnly": {"allowPortForward": false}}"#,
    )
    .unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let process = Process::start(&core, None).await;
    let (service, _service) = held_open(&process, "/api/v1/namespaces/a/services/s/proxy/x").await;
    held(&core, 1, 0).await;
    core.policy()
        .set_mode("kind-a", Some(Mode::ReadOnly))
        .unwrap();
    assert!(ends(service).await);
    held(&core, 0, 0).await;
}

#[tokio::test]
async fn a_splice_ends_when_its_context_moves_to_another_cluster() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let process = Process::start(&core, None).await;
    let (switched, _exec) = send(process.at(), exec(&process, "p", "sh", true)).await;
    assert_eq!(switched.status(), StatusCode::SWITCHING_PROTOCOLS);
    let mut upgraded = TokioIo::new(hyper::upgrade::on(switched).await.unwrap());
    upgraded.write_all(b"ping").await.unwrap();
    let mut echoed = [0; 4];
    upgraded.read_exact(&mut echoed).await.unwrap();
    held(&core, 0, 1).await;
    let clients = core.clients("kind-a").await.unwrap();

    let said = said_of_kind_a(&core).await;
    let moved = kubeconfig("http://127.0.0.1:1", KIND_A);
    rewrite(&core, dir.path(), &moved, said, false).await;
    let mut rest = Vec::new();
    let spliced = tokio::time::timeout(WAIT, upgraded.read_to_end(&mut rest)).await;
    assert!(spliced.is_ok(), "the splice ends");
    let freed = tokio::time::timeout(WAIT, async {
        while clients.usage().borrow().sessions.held != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    freed.await.expect("its session freed");
}

#[tokio::test]
async fn no_audit_line_holds_a_token() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    for answer in [
        ApprovalAnswer::Once,
        ApprovalAnswer::Deny,
        ApprovalAnswer::Lasting,
    ] {
        let name = format!("{answer:?}").to_lowercase();
        let sent = tokio::spawn(send(process.at(), create(&process, &name)));
        let ask = asked(&mut events).await;
        answer_with(&core, &window, &ask, answer, None);
        sent.await.unwrap();
    }
    let nobody = Process::start(&core, None).await;
    refused(nobody.at(), create(&nobody, "nobody")).await;

    let audit = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    for process in [&process, &nobody] {
        for context in ["kind-a", "kind-b"] {
            assert!(!audit.contains(&process.token(context)), "{audit}");
        }
    }
    let answers: Vec<String> = audit
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|line| line["event"] == "approval")
        .map(|line| {
            assert_eq!(line["process"], "Terminal 1", "{line}");
            assert_eq!(line["actor"], "terminal", "{line}");
            assert_eq!(line["target"], "configmaps in a", "{line}");
            line["answer"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(answers, ["once", "denied", "lasting", "nobody"]);
}

#[tokio::test]
async fn each_request_the_proxy_stops_or_lets_on_leaves_one_request_line() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    core.policy()
        .set_mode("kind-a", Some(Mode::ReadOnly))
        .unwrap();
    refused(process.at(), create(&process, "c")).await;
    refused(process.at(), exec(&process, "p", "sh", true)).await;

    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let denied = tokio::spawn(send(process.at(), create(&process, "c")));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
    assert_eq!(denied.await.unwrap().0.status(), StatusCode::FORBIDDEN);

    core.policy()
        .set_mode("kind-a", Some(Mode::ReadWrite))
        .unwrap();
    let (created, _connection) = send(process.at(), create(&process, "c")).await;
    assert_eq!(created.status(), StatusCode::CREATED);

    let said = said_of_kind_a(&core).await;
    let moved = kubeconfig("http://127.0.0.1:1", KIND_A);
    rewrite(&core, dir.path(), &moved, said, false).await;
    let (status, message) = refused(process.at(), create(&process, "c")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(message.contains("names another cluster now"), "{message}");

    let audit = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    let lines: Vec<Value> = audit
        .lines()
        .map(|line| {
            let mut line: Value = serde_json::from_str(line).unwrap();
            line.as_object_mut().unwrap().remove("at");
            line
        })
        .collect();
    let request = |actor: &str, verb: &str, target: &str, class: &str, mode: &str, blocked| {
        json!({
            "event": "request", "context": "kind-a", "actor": actor, "verb": verb,
            "target": target, "class": class, "mode": mode, "blocked": blocked,
        })
    };
    let create = |mode, blocked| {
        request(
            "terminal",
            "create",
            "configmaps in a",
            "write",
            mode,
            blocked,
        )
    };
    assert_eq!(
        lines,
        [
            create("read-only", json!("mode")),
            request(
                "terminal",
                "get",
                "pods/p/exec in a",
                "exec",
                "read-only",
                json!("mode")
            ),
            request(
                "terminal",
                "create",
                "configmaps in a",
                "dryRun",
                "guarded",
                Value::Null
            ),
            json!({
                "event": "approval", "context": "kind-a", "actor": "terminal",
                "process": "Terminal 1", "verb": "create", "target": "configmaps in a",
                "mode": "guarded", "answer": "denied",
            }),
            create("guarded", json!("noApproval")),
            create("read-write", Value::Null),
            create("read-only", json!("mode")),
        ]
    );
    let approval = audit
        .lines()
        .find(|line| line.contains(r#""event":"approval""#))
        .unwrap();
    assert_eq!(
        approval.split_once(r#"","#).unwrap().1,
        r#""event":"approval","context":"kind-a","actor":"terminal","process":"Terminal 1","verb":"create","target":"configmaps in a","mode":"guarded","answer":"denied"}"#
    );
}

#[tokio::test]
async fn a_request_whose_context_moves_while_its_ask_waits_is_refused_with_its_request_line() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let refusing = tokio::spawn(refused(process.at(), create(&process, "c")));
    let ask = asked(&mut events).await;
    let said = said_of_kind_a(&core).await;
    let moved = kubeconfig("http://127.0.0.1:1", KIND_A);
    rewrite(&core, dir.path(), &moved, said, false).await;
    withdrawn(&mut events, &ask).await;
    let (status, message) = refusing.await.unwrap();
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(message.contains("names another cluster now"), "{message}");
    assert_eq!(fake.writes(Method::POST), 0);

    let requests: Vec<Value> = audited(dir.path(), "request")
        .iter()
        .map(|line| json!([line["class"], line["mode"], line["blocked"]]))
        .collect();
    assert_eq!(
        requests,
        [
            json!(["dryRun", "guarded", null]),
            json!(["write", "read-only", "mode"]),
        ]
    );
}

fn delete(process: &Process, name: &str) -> Request<Full<Bytes>> {
    process
        .request("DELETE", "kind-a", &format!("{CONFIGMAPS}/{name}"))
        .header("content-type", "application/json")
        .body(json_body(&json!({ "kind": "DeleteOptions", "apiVersion": "v1", "propagationPolicy": "Background" })))
        .unwrap()
}

#[tokio::test]
async fn a_delete_is_allowed_only_with_its_context_s_name_typed() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    let deleting = tokio::spawn(send(process.at(), delete(&process, "c")));
    let ask = asked(&mut events).await;
    assert!(ask.typed);
    for typed in [None, Some("kind-b"), Some("kind-a ")] {
        let allowed = core.answer_approval(
            &window,
            AnswerApproval {
                id: ask.id,
                answer: ApprovalAnswer::Once,
                typed: typed.map(str::to_owned),
            },
        );
        assert_eq!(
            allowed.unwrap_err().kind,
            ErrorKind::InvalidInput,
            "{typed:?}"
        );
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(fake.writes(Method::DELETE), 0, "not sent");
    answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
    assert_eq!(deleting.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    assert_eq!(fake.writes(Method::DELETE), 0);
}

fn exec(process: &Process, pod: &str, command: &str, websocket: bool) -> Request<Full<Bytes>> {
    let path = format!(
        "/api/v1/namespaces/a/pods/{pod}/exec?command={command}&container=app&stdin=true&stdout=true&tty=true"
    );
    let request = if websocket {
        process
            .request("GET", "kind-a", &path)
            .header(UPGRADE, "websocket")
            .header("sec-websocket-key", "a2V5")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-protocol", "v5.channel.k8s.io")
    } else {
        process
            .request("POST", "kind-a", &path)
            .header(UPGRADE, "SPDY/3.1")
            .header("x-stream-protocol-version", "v4.channel.k8s.io")
    };
    request
        .header("connection", "Upgrade")
        .header("kubectl-command", "kubectl exec")
        .body(empty())
        .unwrap()
}

fn execs(fake: &Fake) -> usize {
    fake.seen()
        .iter()
        .filter(|seen| seen.uri.contains("/exec"))
        .count()
}

#[tokio::test]
async fn an_exec_asks_with_what_it_runs_and_one_answer_covers_its_spdy_repeat() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let websocket = tokio::spawn(send(process.at(), exec(&process, "p", "sh", true)));
    let ask = asked(&mut events).await;
    assert_eq!((ask.verb.as_str(), ask.class), ("exec", RequestClass::Exec));
    assert_eq!(ask.target, "pods/p in a", "the verb says exec");
    assert_eq!(
        ask.detail,
        ApprovalDetail::Session {
            container: Some("app".to_owned()),
            command: vec!["sh".to_owned()],
            tty: true,
            stdin: true,
        }
    );
    answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
    assert_eq!(websocket.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    let (status, _) = refused(process.at(), exec(&process, "p", "sh", false)).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "the SPDY repeat is denied too"
    );
    assert!(events.try_recv().is_err(), "and asks nothing");
    assert_eq!(execs(&fake), 0);

    let websocket = tokio::spawn(send(process.at(), exec(&process, "refuses", "sh", true)));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    assert_eq!(websocket.await.unwrap().0.status(), StatusCode::BAD_REQUEST);
    let (response, _connection) = send(process.at(), exec(&process, "refuses", "sh", false)).await;
    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "the server's answer"
    );
    assert!(
        events.try_recv().is_err(),
        "once covers a repeat no server took"
    );
    assert_eq!(execs(&fake), 2);

    let attach = process
        .request(
            "POST",
            "kind-a",
            "/api/v1/namespaces/a/pods/p/attach?stdin=true&stdout=true",
        )
        .header("connection", "Upgrade")
        .header(UPGRADE, "SPDY/3.1")
        .body(empty())
        .unwrap();
    let attaching = tokio::spawn(send(process.at(), attach));
    let ask = asked(&mut events).await;
    assert_eq!(ask.verb, "attach");
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    let (response, _connection) = attaching.await.unwrap();
    assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
}

/// A WebSocket upgrade of `path` with `method`.
fn upgraded(process: &Process, method: &str, path: &str) -> Request<Full<Bytes>> {
    process
        .request(method, "kind-a", path)
        .header("connection", "Upgrade")
        .header(UPGRADE, "websocket")
        .header("sec-websocket-key", "a2V5")
        .header("sec-websocket-version", "13")
        .body(empty())
        .unwrap()
}

#[tokio::test]
async fn an_upgrade_header_goes_only_with_a_pod_s_stream_or_a_proxy() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    for (method, path) in [
        ("GET", "/api/v1/namespaces/a/pods/x"),
        ("DELETE", "/api/v1/namespaces/a/pods/x"),
        ("DELETE", "/api/v1/namespaces/a/pods"),
        ("DELETE", "/api/v1/namespaces/a/pods/x/exec"),
        ("PUT", "/api/v1/namespaces/a/pods/x/proxy/"),
        ("PATCH", "/api/v1/namespaces/a/configmaps/c"),
        ("GET", "/api/v1/namespaces/a/configmaps/c/proxy"),
        ("GET", "/apis/example.com/v1/namespaces/a/pods/x/exec"),
        ("GET", "/api/v1/proxy/namespaces/a/pods/x"),
        ("GET", "/api/v1/watch/namespaces/a/pods/x/exec"),
    ] {
        let (status, message) = refused(process.at(), upgraded(&process, method, path)).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{method} {path}: {message}"
        );
    }
    let head = upgraded(&process, "HEAD", "/api/v1/namespaces/a/pods/x/exec");
    let (response, _connection) = send(process.at(), head).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST, "HEAD");
    assert!(events.try_recv().is_err(), "nothing asked");
    let seen = fake.seen();
    assert!(seen.is_empty(), "{seen:?}");
}

#[tokio::test]
async fn a_delete_asks_for_the_typed_name_whatever_its_class_and_no_grant_covers_it() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    let first = tokio::spawn(send(process.at(), create(&process, "one")));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Lasting, None);
    assert_eq!(first.await.unwrap().0.status(), StatusCode::CREATED);

    let delete = process
        .request("DELETE", "kind-a", "/api/v1/proxy/namespaces/a/pods/p/x")
        .body(empty())
        .unwrap();
    let deleting = tokio::spawn(send(process.at(), delete));
    let ask = asked(&mut events).await;
    assert_eq!(ask.class, RequestClass::Exec);
    assert_eq!((ask.typed, ask.lasting_minutes), (true, None));
    answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
    assert_eq!(deleting.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    assert_eq!(fake.writes(Method::DELETE), 0);
}

fn evict(process: &Process, pod: &str) -> Request<Full<Bytes>> {
    let eviction = json!({
        "apiVersion": "policy/v1",
        "kind": "Eviction",
        "metadata": { "name": pod, "namespace": "a" },
        "deleteOptions": { "propagationPolicy": "Foreground" },
    });
    process
        .request(
            "POST",
            "kind-a",
            &format!("/api/v1/namespaces/a/pods/{pod}/eviction"),
        )
        .header("content-type", "application/json")
        .body(json_body(&eviction))
        .unwrap()
}

fn evictions(fake: &Fake) -> usize {
    fake.seen()
        .iter()
        .filter(|seen| seen.uri.contains("/eviction"))
        .count()
}

#[tokio::test]
async fn an_eviction_asks_as_a_delete_does_and_no_grant_covers_it() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let evicting = tokio::spawn(send(process.at(), evict(&process, "p")));
    let eviction = asked(&mut events).await;
    assert_eq!(
        (eviction.verb.as_str(), eviction.target.as_str()),
        ("evict", "pods/p in a")
    );
    assert_eq!((eviction.typed, eviction.lasting_minutes), (true, None));
    assert_eq!(
        eviction.detail,
        ApprovalDetail::Delete {
            propagation: Some("Foreground".to_owned())
        }
    );
    let first = tokio::spawn(send(process.at(), create(&process, "one")));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Lasting, None);
    assert_eq!(first.await.unwrap().0.status(), StatusCode::CREATED);
    assert!(events.try_recv().is_err(), "the eviction waits on");

    for (answer, typed) in [
        (ApprovalAnswer::Once, None),
        (ApprovalAnswer::Once, Some("kind-b")),
        (ApprovalAnswer::Lasting, Some("kind-a")),
    ] {
        let refused = core.answer_approval(
            &window,
            AnswerApproval {
                id: eviction.id,
                answer,
                typed: typed.map(str::to_owned),
            },
        );
        assert_eq!(
            refused.unwrap_err().kind,
            ErrorKind::InvalidInput,
            "{answer:?} {typed:?}"
        );
    }
    assert_eq!(evictions(&fake), 0, "not sent");
    answer_with(
        &core,
        &window,
        &eviction,
        ApprovalAnswer::Once,
        Some("kind-a"),
    );
    assert_eq!(evicting.await.unwrap().0.status(), StatusCode::CREATED);
    assert_eq!(evictions(&fake), 1);

    let again = tokio::spawn(send(process.at(), evict(&process, "q")));
    let ask = asked(&mut events).await;
    assert_eq!((ask.typed, ask.lasting_minutes), (true, None));
    answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
    assert_eq!(again.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    assert_eq!(evictions(&fake), 1);
}

#[tokio::test]
async fn a_proxy_s_answer_reached_its_backend_so_a_once_covers_no_repeat() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    let path = "/api/v1/namespaces/a/pods/refuses/proxy/";
    let first = tokio::spawn(send(process.at(), upgraded(&process, "GET", path)));
    let ask = asked(&mut events).await;
    assert_eq!(ask.class, RequestClass::Exec);
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    let (response, _connection) = first.await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST, "the backend's");

    let repeat = tokio::spawn(send(process.at(), upgraded(&process, "GET", path)));
    let again = asked(&mut events).await;
    answer_with(&core, &window, &again, ApprovalAnswer::Deny, None);
    assert_eq!(repeat.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    let proxied = fake
        .seen()
        .iter()
        .filter(|seen| seen.uri.contains("/proxy/"))
        .count();
    assert_eq!(proxied, 1);
}

#[tokio::test]
async fn a_proxy_upgrade_keeps_its_method_where_a_pod_s_stream_folds_it() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    let clients = core.clients("kind-a").await.unwrap();
    let mut open = Vec::new();
    while clients.usage().borrow().sessions.held < 64 {
        let (response, connection) = send(process.at(), exec(&process, "p", "sh", true)).await;
        assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
        open.push((response, connection));
    }
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let full = |response: Response<Incoming>| {
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    };

    let path = "/api/v1/namespaces/a/pods/p/proxy/";
    let get = tokio::spawn(send(process.at(), upgraded(&process, "GET", path)));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    full(get.await.unwrap().0);
    let post = tokio::spawn(send(process.at(), upgraded(&process, "POST", path)));
    let ask = asked(&mut events).await;
    assert_eq!(ask.verb, "create", "a POST asks for itself");
    answer_with(&core, &window, &ask, ApprovalAnswer::Deny, None);
    assert_eq!(post.await.unwrap().0.status(), StatusCode::FORBIDDEN);
    full(send(process.at(), upgraded(&process, "GET", path)).await.0);
    assert!(
        events.try_recv().is_err(),
        "the GET's once covers its repeat"
    );

    let websocket = tokio::spawn(send(process.at(), exec(&process, "q", "sh", true)));
    let ask = asked(&mut events).await;
    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    full(websocket.await.unwrap().0);
    full(send(process.at(), exec(&process, "q", "sh", false)).await.0);
    assert!(
        events.try_recv().is_err(),
        "the WebSocket GET's once covers the SPDY POST"
    );
    let reached = fake
        .seen()
        .iter()
        .filter(|seen| seen.uri.contains("/proxy/") || seen.uri.contains("/pods/q/"))
        .count();
    assert_eq!(reached, 0);
}

#[tokio::test]
async fn a_stream_s_refusal_holds_its_session_until_its_body_ends() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let process = Process::start(&core, None).await;
    let clients = core.clients("kind-a").await.unwrap();
    let (response, connection) = send(process.at(), exec(&process, "holds", "sh", true)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        clients.usage().borrow().sessions.held,
        1,
        "while its body runs"
    );
    drop((response, connection));
    let freed = tokio::time::timeout(WAIT, async {
        while clients.usage().borrow().sessions.held != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    freed.await.expect("its session freed with its body");
}

async fn withdrawn(events: &mut mpsc::UnboundedReceiver<ApprovalEvent>, ask: &ApprovalAsk) {
    let event = tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("withdrawn");
    assert_eq!(event, Some(ApprovalEvent::Withdrawn { id: ask.id }));
}

#[tokio::test]
async fn a_write_whose_body_ends_after_its_process_did_is_neither_sent_nor_asked_about() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    let mut events = follow(&core, &window);
    let deployment = "/apis/apps/v1/namespaces/a/deployments/d";
    for (mode, method, path, kind, manifest) in [
        (
            Mode::ReadWrite,
            "POST",
            CONFIGMAPS,
            "application/json",
            configmap("late"),
        ),
        (
            Mode::Guarded,
            "POST",
            CONFIGMAPS,
            "application/json",
            configmap("late"),
        ),
        (
            Mode::Guarded,
            "PATCH",
            deployment,
            "application/merge-patch+json",
            json!({ "spec": { "replicas": 2 } }),
        ),
        (
            Mode::Guarded,
            "PATCH",
            "/apis/stable.example.com/v1/namespaces/a/crontabs/c?dryRun=All",
            "application/merge-patch+json",
            json!({ "spec": { "schedule": "* * * * *" } }),
        ),
    ] {
        core.policy().set_mode("kind-a", Some(mode)).unwrap();
        let process = Process::start(&core, Some(&window)).await;
        let at = process.at();
        let stream = TcpStream::connect(at.address).await.unwrap();
        let stream = at
            .tls
            .connect(ServerName::IpAddress(at.address.ip().into()), stream)
            .await
            .unwrap();
        let (frames, mut sent) = mpsc::channel::<Result<Frame<Bytes>, Infallible>>(4);
        let body = StreamBody::new(futures::stream::poll_fn(move |cx| sent.poll_recv(cx)));
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .unwrap();
        tokio::spawn(connection);
        let manifest = manifest.to_string();
        let request = process
            .request(method, "kind-a", path)
            .header("content-type", kind)
            .header("content-length", manifest.len().to_string())
            .body(body)
            .unwrap();
        let sending = tokio::spawn(async move { sender.send_request(request).await });
        let (first, rest) = manifest.split_at(5);
        let frame = |part: &str| Ok(Frame::data(Bytes::from(part.to_owned())));
        frames.send(frame(first)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        drop(process.handle);
        frames.send(frame(rest)).await.unwrap();
        let response = tokio::time::timeout(WAIT, sending).await.unwrap().unwrap();
        let seen = fake.seen();
        assert!(seen.is_empty(), "{mode:?} {method}: {seen:?}");
        let told = events.try_recv();
        assert!(told.is_err(), "{mode:?} {method}: {told:?}");
        assert_eq!(response.unwrap().status(), StatusCode::FORBIDDEN);
    }
}

#[tokio::test]
async fn a_process_that_ends_while_its_request_is_sent_gets_no_answer_of_the_server_s() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = core(dir.path(), &fake).await;
    let clients = core.clients("kind-a").await.unwrap();
    let process = Process::start(&core, None).await;
    let writing = tokio::spawn(send(process.at(), slow(create(&process, "c"))));
    let execing = tokio::spawn(send(process.at(), slow(exec(&process, "p", "sh", true))));
    seen_by(&fake, 2, |seen| seen.uri.contains("slow=1")).await;
    let ended = std::time::Instant::now();
    drop(process.handle);
    let (wrote, execed) = (writing.await, execing.await);
    assert!(ended.elapsed() < SLOW, "{:?}", ended.elapsed());
    assert_eq!(
        wrote.unwrap().0.status(),
        StatusCode::FORBIDDEN,
        "the write's"
    );
    assert_eq!(
        execed.unwrap().0.status(),
        StatusCode::FORBIDDEN,
        "the exec's"
    );
    let usage = *clients.usage().borrow();
    assert_eq!((usage.proxied.held, usage.sessions.held), (0, 0));
}

#[tokio::test]
async fn an_answer_given_as_the_process_ends_sends_nothing() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    for _ in 0..8 {
        let process = Process::start(&core, Some(&window)).await;
        let execing = tokio::spawn(send(process.at(), exec(&process, "p", "sh", true)));
        let writing = tokio::spawn(send(process.at(), create(&process, "c")));
        let asks = [asked(&mut events).await, asked(&mut events).await];
        for ask in &asks {
            answer_with(&core, &window, ask, ApprovalAnswer::Once, None);
        }
        drop(process.handle);
        let (execed, wrote) = (execing.await, writing.await);
        assert_eq!(execs(&fake), 0);
        assert_eq!(fake.writes(Method::POST), 0);
        assert_eq!(execed.unwrap().0.status(), StatusCode::FORBIDDEN);
        assert_eq!(wrote.unwrap().0.status(), StatusCode::FORBIDDEN);
    }
}

#[tokio::test]
async fn an_ask_its_page_cannot_answer_any_more_is_withdrawn_or_ends_with_the_page() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let relocked = tokio::spawn(send(process.at(), create(&process, "relocked")));
    let ask = asked(&mut events).await;
    core.policy()
        .set_mode("kind-a", Some(Mode::ReadOnly))
        .unwrap();
    withdrawn(&mut events, &ask).await;
    let (response, _connection) = relocked.await.unwrap();
    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "as the new mode says"
    );

    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let opened = tokio::spawn(send(process.at(), create(&process, "opened")));
    let ask = asked(&mut events).await;
    core.policy()
        .set_mode("kind-a", Some(Mode::ReadWrite))
        .unwrap();
    withdrawn(&mut events, &ask).await;
    let (response, _connection) = opened.await.unwrap();
    assert_eq!(
        response.status(),
        StatusCode::CREATED,
        "as the new mode says"
    );
    assert_eq!(fake.writes(Method::POST), 1);

    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let ended = Process::start(&core, Some(&window)).await;
    let revoked = tokio::spawn(send(ended.at(), create(&ended, "revoked")));
    let ask = asked(&mut events).await;
    drop(ended.handle);
    withdrawn(&mut events, &ask).await;
    assert_eq!(revoked.await.unwrap().0.status(), StatusCode::FORBIDDEN);

    let reloaded = tokio::spawn(send(process.at(), create(&process, "reloaded")));
    asked(&mut events).await;
    windows.open("main");
    assert_eq!(events.recv().await, None);
    let (status, message) = {
        let ended = tokio::time::timeout(WAIT, reloaded).await;
        let (response, _connection) = ended.expect("denied as its page ends").unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(body.to_vec()).unwrap())
    };
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(message.contains("nothing can ask"), "{message}");
    assert_eq!(fake.writes(Method::POST), 1);
    let last = audited(dir.path(), "approval").pop().unwrap();
    assert_eq!(last["answer"], "nobody", "{last}");
}

#[tokio::test]
async fn an_ask_after_its_page_reloaded_is_denied_and_never_shown_in_the_next_page() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let first = windows.open("main");
    let process = Process::start(&core, Some(&first)).await;
    let reloaded = windows.open("main");
    let mut next = follow(&core, &reloaded);
    let mut late = follow(&core, &first);

    let denied = tokio::time::timeout(WAIT, refused(process.at(), create(&process, "c")))
        .await
        .expect("denied without an ask");
    assert_eq!(denied.0, StatusCode::FORBIDDEN);
    assert!(denied.1.contains("nothing can ask"), "{}", denied.1);
    assert!(next.try_recv().is_err());
    assert_eq!(late.recv().await, None);
    let answers: Vec<Value> = audited(dir.path(), "approval")
        .into_iter()
        .map(|line| line["answer"].clone())
        .collect();
    assert_eq!(answers, ["nobody"]);
    assert_eq!(fake.writes(Method::POST), 0);
}

#[tokio::test]
async fn a_later_follower_of_the_window_replaces_the_earlier_and_gets_what_still_waits() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = core(dir.path(), &fake).await;
    let window = windows.open("main");
    core.policy()
        .set_mode("kind-a", Some(Mode::Guarded))
        .unwrap();
    let another = windows.open("another");
    let mut earlier = follow(&core, &window);
    let mut elsewhere = follow(&core, &another);
    let process = Process::start(&core, Some(&window)).await;

    let sent = tokio::spawn(send(process.at(), create(&process, "c")));
    let ask = asked(&mut earlier).await;
    let mut later = follow(&core, &window);
    assert_eq!(asked(&mut later).await, ask, "what still waits");
    let second = tokio::spawn(send(process.at(), create(&process, "d")));
    let next = asked(&mut later).await;
    assert_ne!(next.id, ask.id);
    assert!(earlier.try_recv().is_err(), "replaced");
    assert!(elsewhere.try_recv().is_err(), "another window's");

    answer_with(&core, &window, &ask, ApprovalAnswer::Once, None);
    answer_with(&core, &window, &next, ApprovalAnswer::Once, None);
    assert_eq!(sent.await.unwrap().0.status(), StatusCode::CREATED);
    assert_eq!(second.await.unwrap().0.status(), StatusCode::CREATED);
    assert_eq!(fake.writes(Method::POST), 2);
}

fn audited(dir: &Path, event: &str) -> Vec<Value> {
    std::fs::read_to_string(dir.join("audit.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|line| line["event"] == event)
        .collect()
}

fn answered(
    core: &Core,
    window: &Window,
    ask: &ApprovalAsk,
    answer: ApprovalAnswer,
) -> Result<(), ErrorKind> {
    let answer = AnswerApproval {
        id: ask.id,
        answer,
        typed: None,
    };
    core.answer_approval(window, answer)
        .map_err(|error| error.kind)
}

fn marked(environment: Environment) -> ApprovalAnswer {
    ApprovalAnswer::Mark { environment }
}

#[tokio::test]
async fn a_write_on_a_context_nobody_marked_asks_what_it_is_and_goes_once_it_is_development() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = unmarked(dir.path(), &fake).await;
    let window = windows.open("main");
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let sent = tokio::spawn(send(process.at(), create(&process, "c")));
    let ask = asked(&mut events).await;
    assert!(ask.unmarked);
    assert_eq!((ask.typed, ask.lasting_minutes), (false, None));
    for answer in [ApprovalAnswer::Once, ApprovalAnswer::Lasting] {
        assert_eq!(
            answered(&core, &window, &ask, answer),
            Err(ErrorKind::InvalidInput)
        );
    }
    assert_eq!(core.policy().access("kind-a").source, ModeSource::Unmarked);
    assert_eq!(fake.writes(Method::POST), 0, "nothing sent while it asks");

    answered(&core, &window, &ask, marked(Environment::Development)).unwrap();
    let (response, _connection) = sent.await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(fake.writes(Method::POST), 1);
    let access = core.policy().access("kind-a");
    assert_eq!(access.mode, Mode::ReadWrite);
    assert_eq!(access.environment, Some(Environment::Development));
    let kept: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("protection.json")).unwrap())
            .unwrap();
    assert_eq!(
        kept["environments"]["kind-a"], "development",
        "kept with the person's choices"
    );
    let changes = audited(dir.path(), "protection");
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(
        changes[0]["by"],
        json!({"kind": "ask", "actor": "terminal", "process": "Terminal 1"})
    );
    assert_eq!(changes[0]["before"]["source"]["kind"], "unmarked");
}

#[tokio::test]
async fn marked_staging_a_write_asks_again_and_marked_production_it_is_refused_in_the_gate_s_words()
{
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = unmarked(dir.path(), &fake).await;
    let window = windows.open("main");
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let sent = tokio::spawn(send(process.at(), create(&process, "c")));
    let ask = asked(&mut events).await;
    answered(&core, &window, &ask, marked(Environment::Staging)).unwrap();
    let again = asked(&mut events).await;
    assert!(!again.unmarked);
    assert_eq!(again.lasting_minutes, Some(15));
    assert_eq!(
        answered(&core, &window, &again, marked(Environment::Development)),
        Err(ErrorKind::InvalidInput),
        "a type answers only a context nobody marked"
    );
    assert_eq!(core.policy().access("kind-a").mode, Mode::Guarded);
    answered(&core, &window, &again, ApprovalAnswer::Deny).unwrap();
    assert_eq!(sent.await.unwrap().0.status(), StatusCode::FORBIDDEN);

    core.policy().set_environment("kind-a", None).unwrap();
    let refusing = tokio::spawn(refused(process.at(), create(&process, "d")));
    let ask = asked(&mut events).await;
    assert!(ask.unmarked);
    answered(&core, &window, &ask, marked(Environment::Production)).unwrap();
    let (status, message) = refusing.await.unwrap();
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        message.contains("kind-a is read-only as Production by default"),
        "{message}"
    );
    assert_eq!(fake.writes(Method::POST), 0);
}

#[tokio::test]
async fn an_unmarked_ask_of_a_delete_asks_for_no_name_and_the_ask_after_its_type_does() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = unmarked(dir.path(), &fake).await;
    let window = windows.open("main");
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;

    let deleting = tokio::spawn(send(process.at(), delete(&process, "c")));
    let ask = asked(&mut events).await;
    assert!(ask.unmarked);
    assert!(!ask.typed, "the type question is its friction");
    answered(&core, &window, &ask, marked(Environment::Staging)).unwrap();
    let again = asked(&mut events).await;
    assert!(!again.unmarked);
    assert_eq!((again.typed, again.lasting_minutes), (true, None));
    assert_eq!(
        answered(&core, &window, &again, ApprovalAnswer::Once),
        Err(ErrorKind::InvalidInput)
    );
    assert_eq!(fake.writes(Method::DELETE), 0);
    answer_with(&core, &window, &again, ApprovalAnswer::Once, Some("kind-a"));
    assert_eq!(deleting.await.unwrap().0.status(), StatusCode::OK);
    assert_eq!(fake.writes(Method::DELETE), 1);
}

#[tokio::test]
async fn each_answer_to_an_unmarked_ask_leaves_its_request_line_and_a_type_no_approval_line() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = unmarked(dir.path(), &fake).await;
    let window = windows.open("main");
    let mut events = follow(&core, &window);
    let process = Process::start(&core, Some(&window)).await;
    let answers = [
        ("c", ApprovalAnswer::Deny, StatusCode::FORBIDDEN),
        ("d", marked(Environment::Production), StatusCode::FORBIDDEN),
        ("e", marked(Environment::Development), StatusCode::CREATED),
    ];
    for (name, answer, status) in answers {
        core.policy().set_environment("kind-a", None).unwrap();
        let sent = tokio::spawn(send(process.at(), create(&process, name)));
        let ask = asked(&mut events).await;
        assert!(ask.unmarked, "{name}");
        answered(&core, &window, &ask, answer).unwrap();
        assert_eq!(sent.await.unwrap().0.status(), status, "{name}");
    }
    assert_eq!(fake.writes(Method::POST), 1);

    let lines: Vec<Value> = std::fs::read_to_string(dir.path().join("audit.jsonl"))
        .unwrap()
        .lines()
        .map(|line| {
            let line: Value = serde_json::from_str(line).unwrap();
            match line["event"].as_str().unwrap() {
                "request" => json!(["request", line["class"], line["mode"], line["blocked"]]),
                "approval" => json!(["approval", line["mode"], line["answer"]]),
                "protection" => json!(["protection", line["change"], line["by"]["kind"]]),
                event => json!([event]),
            }
        })
        .collect();
    let typed = |environment| json!({ "kind": "type", "environment": environment });
    let dry_run = json!(["request", "dryRun", "guarded", null]);
    assert_eq!(
        lines,
        [
            dry_run.clone(),
            json!(["approval", "guarded", "denied"]),
            json!(["request", "write", "guarded", "unmarked"]),
            dry_run.clone(),
            json!(["protection", typed("production"), "ask"]),
            json!(["request", "write", "read-only", "mode"]),
            dry_run,
            json!(["protection", typed("development"), "ask"]),
            json!(["request", "write", "read-write", null]),
        ]
    );
}

#[tokio::test]
async fn a_mark_given_one_ask_or_a_plan_withdraws_the_other_unmarked_asks_and_decides_them_anew() {
    let fake = Fake::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = unmarked(dir.path(), &fake).await;
    let window = windows.open("main");
    let mut events = follow(&core, &window);
    let (one, other) = (
        Process::start(&core, Some(&window)).await,
        Process::start(&core, Some(&window)).await,
    );
    let first = tokio::spawn(send(one.at(), create(&one, "c")));
    let first_ask = asked(&mut events).await;
    let second = tokio::spawn(send(other.at(), create(&other, "d")));
    let second_ask = asked(&mut events).await;
    answered(&core, &window, &first_ask, marked(Environment::Development)).unwrap();
    withdrawn(&mut events, &second_ask).await;
    for sent in [first, second] {
        assert_eq!(sent.await.unwrap().0.status(), StatusCode::CREATED);
    }
    assert_eq!(fake.writes(Method::POST), 2);

    core.policy().set_environment("kind-a", None).unwrap();
    let third = tokio::spawn(send(one.at(), create(&one, "e")));
    let third_ask = asked(&mut events).await;
    assert!(third_ask.unmarked);
    let staging = PlanRequest::SetEnvironment {
        context: "kind-a".to_owned(),
        environment: Some(Environment::Staging),
    };
    let plan = core.command_plan(&window, staging).await.unwrap();
    let execute = Execute {
        plan: plan.id,
        typed: None,
    };
    core.command_execute(&window, execute, |_| true)
        .await
        .unwrap();
    withdrawn(&mut events, &third_ask).await;
    let again = asked(&mut events).await;
    assert!(!again.unmarked, "guarded asks as it does");
    answered(&core, &window, &again, ApprovalAnswer::Once).unwrap();
    assert_eq!(third.await.unwrap().0.status(), StatusCode::CREATED);
    assert_eq!(fake.writes(Method::POST), 3);
}
