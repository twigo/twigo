use std::collections::HashMap;
use std::future::{Future, ready};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use futures::FutureExt;
use futures::channel::oneshot;
use futures::future::BoxFuture;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use twigo_cache::hub::{Hub, LINGER, Subscription};
use twigo_cache::object::Object;
use twigo_cache::request::Selectors;
use twigo_ipc::{BusyWhy, ErrorCode, ErrorKind, ForwardState, Gvr, IpcError, ViewState};
use twigo_kinds::{DAEMON_SETS, DEPLOYMENTS, PODS, REPLICA_SETS, Reach, SERVICES, STATEFUL_SETS};
use twigo_kube::client::{Budgets, Class};
use twigo_kube::credentials::{CredentialError, RunError};

use super::connect::{Connect, Connected};
use super::fake::{Fake, NAMESPACE, Renew};
use super::listen::Socket;
use super::pick::{Chosen, Known, Pick};
use super::watching::{Candidate, Watching, unanswered_yet};
use super::{
    Begin, BindError, Config, Forward, Kind, Listeners, OPEN, PLACE_WAIT, Status, Target,
    free_port, listen,
};

async fn within<T>(what: &str, future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(600), future)
        .await
        .unwrap_or_else(|_| panic!("{what} within ten virtual minutes"))
}

async fn stays<T>(time: Duration, future: impl Future<Output = T>) -> bool {
    tokio::time::timeout(time, future).await.is_err()
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(1)).await;
}

fn pod_json(name: &str, ready: bool, ports: &[(&str, u16)]) -> Value {
    let ports: Vec<Value> = ports
        .iter()
        .map(|(name, port)| json!({ "name": name, "containerPort": port }))
        .collect();
    json!({
        "kind": "Pod",
        "apiVersion": "v1",
        "metadata": { "name": name, "uid": format!("uid-{name}") },
        "spec": { "containers": [{ "name": "app", "ports": ports }] },
        "status": {
            "phase": "Running",
            "conditions": [{ "type": "Ready", "status": if ready { "True" } else { "False" } }],
        },
    })
}

fn endpoint(pod: &str, serving: Option<bool>, terminating: Option<bool>) -> Value {
    let mut conditions = json!({});
    if let Some(serving) = serving {
        conditions["serving"] = json!(serving);
    }
    if let Some(terminating) = terminating {
        conditions["terminating"] = json!(terminating);
    }
    json!({
        "addresses": ["10.0.0.1"],
        "conditions": conditions,
        "targetRef": { "kind": "Pod", "name": pod, "uid": format!("uid-{pod}"), "namespace": NAMESPACE },
    })
}

fn slice(name: &str, service: &str, endpoints: &[Value], ports: &[(&str, u16)]) -> Value {
    let ports: Vec<Value> = ports
        .iter()
        .map(|(name, port)| json!({ "name": name, "port": port, "protocol": "TCP" }))
        .collect();
    json!({
        "kind": "EndpointSlice",
        "apiVersion": "discovery.k8s.io/v1",
        "metadata": { "name": name, "labels": { "kubernetes.io/service-name": service } },
        "addressType": "IPv4",
        "endpoints": endpoints,
        "ports": ports,
    })
}

fn service_json(name: &str, spec: &Value) -> Value {
    json!({
        "kind": "Service",
        "apiVersion": "v1",
        "metadata": { "name": name, "uid": format!("uid-{name}") },
        "spec": spec,
    })
}

fn gvr_resource(resource: &str) -> twigo_kinds::Resource {
    twigo_kinds::Resource {
        group: super::fake::group(resource).to_owned(),
        version: "v1".to_owned(),
        resource: resource.to_owned(),
        namespaced: true,
    }
}

fn gvr(group: &str, resource: &str) -> Gvr {
    Gvr {
        group: group.to_owned(),
        version: "v1".to_owned(),
        resource: resource.to_owned(),
    }
}

fn config(group: &str, resource: &str, name: &str, port: u16, port_name: Option<&str>) -> Config {
    Config {
        context: "kind-test".to_owned(),
        target: Target::new(&gvr(group, resource), NAMESPACE.to_owned(), name.to_owned()).unwrap(),
        port,
        port_name: port_name.map(str::to_owned),
    }
}

struct Served {
    pod: String,
    port: u16,
    io: DuplexStream,
    error: oneshot::Sender<String>,
}

#[derive(Clone)]
struct Pods(Arc<Mutex<PodsState>>);

struct PodsState {
    refused: HashMap<String, u16>,
    without_credential: HashMap<String, RunError>,
    refusal_delay: Duration,
    blocked: Option<String>,
    connects: Vec<(String, u16)>,
    served: mpsc::UnboundedSender<Served>,
}

impl Pods {
    fn new() -> (Self, mpsc::UnboundedReceiver<Served>) {
        let (served, receiver) = mpsc::unbounded_channel();
        let pods = Self(Arc::new(Mutex::new(PodsState {
            refused: HashMap::new(),
            without_credential: HashMap::new(),
            refusal_delay: Duration::ZERO,
            blocked: None,
            connects: Vec::new(),
            served,
        })));
        (pods, receiver)
    }

    fn refuse(&self, pod: &str, code: u16) {
        self.0.lock().unwrap().refused.insert(pod.to_owned(), code);
    }

    fn allow(&self, pod: &str) {
        let mut state = self.0.lock().unwrap();
        state.refused.remove(pod);
        state.without_credential.remove(pod);
    }

    fn fail_the_plugin(&self, pod: &str, run: RunError) {
        let mut state = self.0.lock().unwrap();
        state.without_credential.insert(pod.to_owned(), run);
    }

    fn answer_refusals_after(&self, delay: Duration) {
        self.0.lock().unwrap().refusal_delay = delay;
    }

    fn block(&self, pod: &str) {
        self.0.lock().unwrap().blocked = Some(pod.to_owned());
    }

    fn connects(&self) -> Vec<String> {
        let state = self.0.lock().unwrap();
        state.connects.iter().map(|(pod, _)| pod.clone()).collect()
    }
}

impl Connect for Pods {
    fn connect(
        &self,
        _client: &kube::Client,
        _namespace: &str,
        pod: &str,
        port: u16,
    ) -> BoxFuture<'static, Result<Connected, kube::Error>> {
        let mut state = self.0.lock().unwrap();
        state.connects.push((pod.to_owned(), port));
        if state.blocked.as_deref() == Some(pod) {
            let blocked = twigo_ipc::Blocked {
                context: "kind-test".to_owned(),
                mode: twigo_ipc::Mode::ReadOnly,
                source: twigo_ipc::ModeSource::User { overrides: None },
                class: twigo_ipc::RequestClass::Forward,
                reason: twigo_ipc::BlockReason::Mode,
                verb: "get".to_owned(),
                target: format!("pods/{pod}/portforward in {NAMESPACE}"),
            };
            return ready(Err(kube::Error::Service(Box::new(blocked)))).boxed();
        }
        if let Some(run) = state.without_credential.get(pod) {
            let failed = CredentialError::Run(run.clone());
            return ready(Err(kube::Error::Service(Box::new(failed)))).boxed();
        }
        if let Some(code) = state.refused.get(pod) {
            let status = kube::core::Status::failure(
                &format!("the upgrade to {pod} was refused with {code}"),
                "Refused",
            )
            .with_code(*code);
            let refusal = Err(kube::Error::Api(status.boxed()));
            if state.refusal_delay.is_zero() {
                return ready(refusal).boxed();
            }
            return tokio::time::sleep(state.refusal_delay)
                .map(move |()| refusal)
                .boxed();
        }
        let (stream, io) = tokio::io::duplex(64 * 1024);
        let (error, told) = oneshot::channel();
        let _ = state.served.send(Served {
            pod: pod.to_owned(),
            port,
            io,
            error,
        });
        ready(Ok(Connected {
            stream: Box::new(stream),
            error: told.map(Result::ok).boxed(),
            held: Box::new(()),
        }))
        .boxed()
    }
}

/// Sixteen ports that no other test of this process takes, below those the
/// system gives a socket that names none, from 32768 on Linux.
fn region() -> u16 {
    static BASE: OnceLock<u16> = OnceLock::new();
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let base = *BASE.get_or_init(|| 20_000 + (std::process::id() % 10_000) as u16);
    let region = base + 16 * NEXT.fetch_add(1, Ordering::Relaxed);
    assert!(region < 32_752, "the tests' ports are used up");
    region
}

async fn listeners() -> Listeners {
    loop {
        let port = region();
        match listen(port).await {
            Ok(listeners) => return listeners,
            Err(BindError::Busy(_)) => {}
            Err(BindError::Failed(error)) => panic!("could not bind {port}: {error}"),
        }
    }
}

fn port_of(listeners: &Listeners) -> u16 {
    listeners.v4.local_addr().unwrap().port()
}

struct Harness {
    pods: Pods,
    served: mpsc::UnboundedReceiver<Served>,
    forward: Forward,
    hub: Hub,
    renew: Renew,
    sockets: mpsc::Sender<Socket>,
    status: watch::Receiver<Status>,
}

fn start(fake: &Fake, config: Config, restored: bool, budgets: Budgets) -> Harness {
    start_on(fake.renewing(budgets), Pods::new(), config, restored)
}

fn start_on(
    (hub, renew): (Hub, Renew),
    (pods, served): (Pods, mpsc::UnboundedReceiver<Served>),
    config: Config,
    restored: bool,
) -> Harness {
    let (sockets, accepted) = mpsc::channel(256);
    let forward = Forward::spawn_with(
        hub.clone(),
        config,
        (sockets.clone(), accepted),
        None,
        if restored {
            Begin::Restored
        } else {
            Begin::Started
        },
        Arc::new(pods.clone()),
    );
    let status = forward.status();
    Harness {
        pods,
        served,
        forward,
        hub,
        renew,
        sockets,
        status,
    }
}

impl Harness {
    async fn state(&mut self, what: &str, wanted: impl Fn(&ForwardState) -> bool) -> Status {
        within(what, self.status.wait_for(|status| wanted(&status.state)))
            .await
            .unwrap()
            .clone()
    }

    async fn ready(&mut self) -> Status {
        let status = self
            .state("the forward is ready", |state| {
                *state == ForwardState::Ready
            })
            .await;
        while self.served.try_recv().is_ok() {}
        status
    }

    fn client(&self) -> DuplexStream {
        let (client, accepted) = tokio::io::duplex(64 * 1024);
        self.sockets.try_send(Box::new(accepted)).unwrap();
        client
    }

    async fn next(&mut self) -> Served {
        within("a stream to a pod", self.served.recv())
            .await
            .expect("the harness lives")
    }

    async fn until(&mut self, what: &str, wanted: impl Fn(&Status) -> bool) -> Status {
        within(what, self.status.wait_for(wanted))
            .await
            .unwrap()
            .clone()
    }
}

async fn read_exactly(from: &mut (impl AsyncReadExt + Unpin), len: usize) -> Vec<u8> {
    let mut read = vec![0; len];
    within("the bytes", from.read_exact(&mut read))
        .await
        .unwrap();
    read
}

fn pod_target(name: &str) -> Config {
    config("", "pods", name, 8080, None)
}

#[test]
fn a_forward_reaches_a_pod_a_service_or_a_workload_s_pods() {
    for (kind, reached, label) in [
        (PODS, Kind::Pod, "Pod"),
        (SERVICES, Kind::Service, "Service"),
        (
            DEPLOYMENTS,
            Kind::Workload(Reach::Through(&REPLICA_SETS)),
            "Deployment",
        ),
        (REPLICA_SETS, Kind::Workload(Reach::Owns), "ReplicaSet"),
        (STATEFUL_SETS, Kind::Workload(Reach::Owns), "StatefulSet"),
        (DAEMON_SETS, Kind::Workload(Reach::Owns), "DaemonSet"),
    ] {
        let target = Target::new(
            &gvr(kind.group, kind.plural),
            NAMESPACE.to_owned(),
            "api".to_owned(),
        )
        .unwrap();
        assert_eq!((target.kind, target.label()), (reached, label));
    }
    for (group, resource) in [
        ("batch", "jobs"),
        ("batch", "cronjobs"),
        ("", "configmaps"),
        ("apps", "pods"),
        ("example.io", "deployments"),
    ] {
        let refused = Target::new(
            &gvr(group, resource),
            NAMESPACE.to_owned(),
            "api".to_owned(),
        )
        .unwrap_err();
        assert_eq!(
            refused.code,
            ErrorCode::ForwardUnsupportedTarget,
            "{resource}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn bytes_pass_both_ways_and_are_counted_and_a_refused_port_closes_its_connection_alone() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    let status = forward.ready().await;
    assert_eq!(status.pod.as_deref(), Some("web-1"));
    assert_eq!(status.pod_port, Some(8080));

    let mut first = forward.client();
    first.write_all(b"hello").await.unwrap();
    let mut pod = forward.next().await;
    assert_eq!((pod.pod.as_str(), pod.port), ("web-1", 8080));
    assert_eq!(read_exactly(&mut pod.io, 5).await, b"hello");
    pod.io.write_all(b"world!").await.unwrap();
    assert_eq!(read_exactly(&mut first, 6).await, b"world!");
    assert_eq!(forward.forward.bytes(), (5, 6));
    let status = forward
        .until("the bytes are counted", |status| {
            status.sent == 5 && status.received == 6
        })
        .await;
    assert_eq!(status.connections, 1);

    let mut second = forward.client();
    let refused = forward.next().await;
    let text = "error forwarding port 8080 to pod web-1: connection refused";
    refused.error.send(text.to_owned()).unwrap();
    drop(refused.io);
    let mut left = Vec::new();
    within(
        "the refused connection closes",
        second.read_to_end(&mut left),
    )
    .await
    .unwrap();
    assert!(left.is_empty());
    let status = forward
        .until("the refusal is the failure", |status| {
            status.failure.is_some() && status.connections == 1
        })
        .await;
    assert_eq!(said(&status), Some(text));
    assert_eq!(failed_as(&status), Some(ErrorCode::ForwardPortRefused));
    assert_eq!(status.state, ForwardState::Ready);

    first.write_all(b"again").await.unwrap();
    assert_eq!(read_exactly(&mut pod.io, 5).await, b"again");
}

#[tokio::test(start_paused = true)]
async fn the_clients_fin_leaves_the_pods_answer_and_a_silent_pods_connection_ends_after_a_second() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;

    let mut client = forward.client();
    client.write_all(b"request").await.unwrap();
    client.shutdown().await.unwrap();
    let mut pod = forward.next().await;
    assert_eq!(read_exactly(&mut pod.io, 7).await, b"request");
    let mut more = [0; 1];
    assert!(
        stays(Duration::from_millis(100), pod.io.read(&mut more)).await,
        "the pod is not told that the client's side is done"
    );
    assert_eq!(forward.renew.clients().usage().borrow().sessions.held, 1);

    tokio::time::sleep(Duration::from_millis(500)).await;
    pod.io.write_all(b"answer").await.unwrap();
    assert_eq!(read_exactly(&mut client, 6).await, b"answer");
    let answered = Instant::now();
    let mut left = Vec::new();
    within("the connection ends", client.read_to_end(&mut left))
        .await
        .unwrap();
    assert!(left.is_empty());
    let silent = answered.elapsed();
    assert!(
        silent >= Duration::from_secs(1) && silent < Duration::from_millis(1_300),
        "it ended after {silent:?} of silence"
    );
    forward
        .until("its place is released", |status| status.connections == 0)
        .await;
    assert_eq!(forward.renew.clients().usage().borrow().sessions.held, 0);
    drop(pod);

    let mut silent = forward.client();
    silent.shutdown().await.unwrap();
    let _quiet = forward.next().await;
    let closed = Instant::now();
    let mut left = Vec::new();
    within("the silent connection ends", silent.read_to_end(&mut left))
        .await
        .unwrap();
    let waited = closed.elapsed();
    assert!(
        waited >= Duration::from_secs(1) && waited < Duration::from_millis(1_300),
        "it ended after {waited:?}"
    );
    forward
        .until("its place is released", |status| status.connections == 0)
        .await;
    assert_eq!(forward.renew.clients().usage().borrow().sessions.held, 0);
}

fn behind_web(fake: &Fake, pods: &[(&str, bool)]) {
    for (name, _) in pods {
        fake.put("pods", pod_json(name, true, &[("http", 8080)]));
    }
    fake.put(
        "services",
        service_json(
            "web",
            &json!({ "ports": [{ "name": "http", "port": 80, "targetPort": "http" }] }),
        ),
    );
    let endpoints: Vec<Value> = pods
        .iter()
        .map(|(name, ready)| endpoint(name, Some(*ready), None))
        .collect();
    fake.put(
        "endpointslices",
        slice("web-1", "web", &endpoints, &[("http", 8080)]),
    );
}

fn two_pods(fake: &Fake) {
    behind_web(fake, &[("web-a", true), ("web-b", true)]);
}

fn service_target() -> Config {
    config("", "services", "web", 80, Some("http"))
}

#[tokio::test(start_paused = true)]
async fn every_connection_goes_to_one_pod_until_it_stops_being_ready() {
    let fake = Fake::default();
    two_pods(&fake);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;

    let mut open = Vec::new();
    for _ in 0..3 {
        let mut client = forward.client();
        client.write_all(b"x").await.unwrap();
        let served = forward.next().await;
        assert_eq!(served.pod, "web-a");
        open.push((client, served));
    }

    behind_web(&fake, &[("web-a", false), ("web-b", true)]);
    forward
        .until("web-b is the pod", |status| {
            status.pod.as_deref() == Some("web-b")
        })
        .await;
    let mut moved = forward.client();
    moved.write_all(b"x").await.unwrap();
    assert_eq!(forward.next().await.pod, "web-b");

    two_pods(&fake);
    assert!(
        stays(
            Duration::from_secs(5),
            forward
                .status
                .wait_for(|status| status.pod.as_deref() == Some("web-a"))
        )
        .await,
        "web-a is ready again, and web-b keeps the connections"
    );
    let mut later = forward.client();
    later.write_all(b"x").await.unwrap();
    assert_eq!(forward.next().await.pod, "web-b");

    for (client, served) in &mut open {
        served.io.write_all(b"still").await.unwrap();
        assert_eq!(read_exactly(client, 5).await, b"still");
    }
}

#[tokio::test(start_paused = true)]
async fn a_pod_that_fails_is_avoided_and_comes_back_after_its_backoff() {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true), ("web-b", true), ("web-c", true)]);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    let mut open = forward.client();
    open.write_all(b"x").await.unwrap();
    let held = forward.next().await;
    assert_eq!(held.pod, "web-a");

    forward.pods.refuse("web-a", 500);
    let mut failed = forward.client();
    let mut left = Vec::new();
    within("the connection fails", failed.read_to_end(&mut left))
        .await
        .unwrap();
    forward
        .until("web-b is the pod", |status| {
            status.pod.as_deref() == Some("web-b") && status.state == ForwardState::Ready
        })
        .await;

    behind_web(&fake, &[("web-a", true), ("web-b", false), ("web-c", true)]);
    forward
        .until("web-c is the pod, web-a being avoided", |status| {
            status.pod.as_deref() == Some("web-c")
        })
        .await;

    forward.pods.allow("web-a");
    tokio::time::sleep(Duration::from_secs(3)).await;
    behind_web(&fake, &[("web-a", true), ("web-b", true), ("web-c", false)]);
    forward
        .until("web-a is the pod again", |status| {
            status.pod.as_deref() == Some("web-a")
        })
        .await;
    while forward.served.try_recv().is_ok() {}
    let mut back = forward.client();
    back.write_all(b"x").await.unwrap();
    assert_eq!(forward.next().await.pod, "web-a");
}

async fn seen(fake: &Fake, config: &Config) -> Known {
    seen_with(fake, config, Budgets::default()).await
}

async fn seen_with(fake: &Fake, config: &Config, budgets: Budgets) -> Known {
    let (hub, _clients) = fake.hub(budgets);
    let mut watching = Watching::new(&hub, config).await.unwrap();
    within("the objects are listed", async {
        loop {
            let seen = watching.look(config);
            if !matches!(seen, Known::Unknown(_)) {
                return seen;
            }
            watching.changed().await;
        }
    })
    .await
}

fn candidates(seen: Known) -> Vec<(String, u16)> {
    match seen {
        Known::Listed { candidates, .. } => candidates
            .into_iter()
            .map(|Candidate { name, port, .. }| (name.to_string(), port))
            .collect(),
        Known::Fault(error) => panic!("a fault: {error:?}"),
        Known::Unknown(_) | Known::Refused(_) => panic!("unlisted or refused"),
    }
}

fn why(seen: Known) -> String {
    match seen {
        Known::Listed { candidates, why } => {
            assert!(candidates.is_empty(), "{candidates:?}");
            why
        }
        Known::Fault(error) => panic!("a fault: {error:?}"),
        Known::Unknown(_) | Known::Refused(_) => panic!("unlisted or refused"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_service_s_named_target_port_is_each_pods_own() {
    let fake = Fake::default();
    fake.put(
        "services",
        service_json(
            "web",
            &json!({ "ports": [{ "name": "http", "port": 80, "targetPort": "web" }] }),
        ),
    );
    fake.put(
        "endpointslices",
        slice(
            "web-1",
            "web",
            &[endpoint("web-a", None, None)],
            &[("http", 8080)],
        ),
    );
    fake.put(
        "endpointslices",
        slice(
            "web-2",
            "web",
            &[endpoint("web-b", None, None)],
            &[("http", 9090)],
        ),
    );
    fake.put(
        "endpointslices",
        slice(
            "other-1",
            "other",
            &[endpoint("other-a", None, None)],
            &[("http", 1234)],
        ),
    );
    assert_eq!(
        candidates(seen(&fake, &service_target()).await),
        [("web-a".to_owned(), 8080), ("web-b".to_owned(), 9090)]
    );
}

fn selectors(fake: &Fake, resource: &str) -> Vec<String> {
    fake.label_selectors(resource).into_iter().collect()
}

#[tokio::test(start_paused = true)]
async fn a_service_asks_the_server_for_its_own_slices_only() {
    let fake = Fake::default();
    two_pods(&fake);
    seen(&fake, &service_target()).await;
    assert_eq!(
        selectors(&fake, "endpointslices"),
        ["kubernetes.io/service-name=web"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_workload_asks_the_server_for_the_pods_its_selector_picks() {
    let fake = Fake::default();
    deployment(&fake);
    fake.put(
        "deployments",
        json!({
            "kind": "Deployment",
            "apiVersion": "apps/v1",
            "metadata": { "name": "api", "uid": "uid-api" },
            "spec": { "selector": {
                "matchLabels": { "app": "api" },
                "matchExpressions": [{ "key": "tier", "operator": "In", "values": ["web", "edge"] }],
            } },
        }),
    );
    seen(&fake, &config("apps", "deployments", "api", 8080, None)).await;
    assert_eq!(selectors(&fake, "pods"), ["app=api,tier in (edge,web)"]);
}

#[tokio::test(start_paused = true)]
async fn a_workload_the_hub_still_holds_listed_has_its_pods_asked_for_at_once() {
    let fake = Fake::default();
    deployment(&fake);
    let (hub, _clients) = fake.hub(Budgets::default());
    let target = || {
        crate::pods::Target::new(
            twigo_kinds::Reach::Through(&twigo_kinds::REPLICA_SETS),
            gvr_resource("deployments"),
            NAMESPACE.to_owned(),
            "api".to_owned(),
        )
    };
    let mut first = crate::pods::Subscriptions::new(&hub, "kind-test", target())
        .await
        .unwrap();
    within("the pods are listed", async {
        while first.pods().is_none() {
            first.changed().await;
        }
    })
    .await;
    drop(first);
    fake.put(
        "deployments",
        json!({
            "kind": "Deployment",
            "apiVersion": "apps/v1",
            "metadata": { "name": "api", "uid": "uid-api" },
            "spec": { "selector": { "matchLabels": { "app": "api-v2" } } },
        }),
    );
    tokio::time::sleep(Duration::from_secs(1)).await;

    let _second = crate::pods::Subscriptions::new(&hub, "kind-test", target())
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(selectors(&fake, "pods"), ["app=api", "app=api-v2"]);
}

fn cronjob(fake: &Fake) {
    fake.put(
        "cronjobs",
        json!({
            "kind": "CronJob",
            "apiVersion": "batch/v1",
            "metadata": { "name": "nightly", "uid": "uid-nightly" },
            "spec": { "jobTemplate": { "spec": {} } },
        }),
    );
    for (name, owner) in [
        ("nightly-1", "nightly"),
        ("nightly-2", "nightly"),
        ("other-1", "other"),
    ] {
        let mut job = owned(
            json!({
                "kind": "Job",
                "apiVersion": "batch/v1",
                "metadata": { "name": name, "uid": format!("uid-{name}") },
            }),
            owner,
        );
        job["metadata"]["ownerReferences"][0]["kind"] = json!("CronJob");
        fake.put("jobs", job);
    }
    for (pod, job) in [("nightly-1-x", "nightly-1"), ("other-1-x", "other-1")] {
        let pod = owned(pod_json(pod, true, &[("http", 8080)]), job);
        fake.put("pods", labelled(pod, JOB_UID, "uid-nightly-1"));
    }
}

async fn listed_cronjob(fake: &Fake) -> (Hub, crate::pods::Subscriptions) {
    let (hub, _clients) = fake.hub(Budgets::default());
    let target = crate::pods::Target::new(
        twigo_kinds::Reach::Through(&twigo_kinds::JOBS),
        gvr_resource("cronjobs"),
        NAMESPACE.to_owned(),
        "nightly".to_owned(),
    );
    let mut subscriptions = crate::pods::Subscriptions::new(&hub, "kind-test", target)
        .await
        .unwrap();
    within("the pods are listed", async {
        while subscriptions.pods().is_none() {
            subscriptions.changed().await;
        }
    })
    .await;
    (hub, subscriptions)
}

async fn cronjob_pods(fake: &Fake) -> Vec<String> {
    let (_hub, subscriptions) = listed_cronjob(fake).await;
    subscriptions
        .pods()
        .unwrap()
        .iter()
        .map(|pod| pod.meta.name.to_string())
        .collect()
}

fn a_third_job(fake: &Fake) {
    let mut job = owned(
        json!({
            "kind": "Job",
            "apiVersion": "batch/v1",
            "metadata": { "name": "nightly-3", "uid": "uid-nightly-3" },
        }),
        "nightly",
    );
    job["metadata"]["ownerReferences"][0]["kind"] = json!("CronJob");
    fake.put("jobs", job);
    let pod = owned(
        pod_json("nightly-3-x", true, &[("http", 8080)]),
        "nightly-3",
    );
    fake.put("pods", labelled(pod, JOB_UID, "uid-nightly-3"));
}

#[tokio::test(start_paused = true)]
async fn a_cronjob_asks_the_server_for_the_pods_of_its_jobs_by_their_generated_selector() {
    let fake = Fake::default();
    cronjob(&fake);
    assert_eq!(cronjob_pods(&fake).await, ["nightly-1-x"]);
    assert_eq!(
        selectors(&fake, "pods"),
        ["batch.kubernetes.io/controller-uid in (uid-nightly-1,uid-nightly-2)"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_job_whose_manual_selector_is_empty_has_the_pods_it_controls_among_the_namespace_s() {
    let fake = Fake::default();
    fake.put(
        "jobs",
        json!({
            "kind": "Job",
            "apiVersion": "batch/v1",
            "metadata": { "name": "report", "uid": "uid-report" },
            "spec": { "manualSelector": true, "selector": {} },
        }),
    );
    fake.put(
        "pods",
        owned(pod_json("report-x", true, &[("http", 8080)]), "report"),
    );
    fake.put(
        "pods",
        owned(pod_json("other-x", true, &[("http", 8080)]), "other"),
    );
    let (hub, _clients) = fake.hub(Budgets::default());
    let target = crate::pods::Target::new(
        twigo_kinds::Reach::Owns,
        gvr_resource("jobs"),
        NAMESPACE.to_owned(),
        "report".to_owned(),
    );
    let mut subscriptions = crate::pods::Subscriptions::new(&hub, "kind-test", target)
        .await
        .unwrap();
    let pods: Vec<String> = within("the pods are listed", async {
        loop {
            if let Some(pods) = subscriptions.pods() {
                return pods.iter().map(|pod| pod.meta.name.to_string()).collect();
            }
            subscriptions.changed().await;
        }
    })
    .await;
    assert_eq!(pods, ["report-x"]);
    assert!(selectors(&fake, "pods").is_empty());
}

const BOTH_SELECTORS: [&str; 2] = [
    "batch.kubernetes.io/controller-uid in (uid-nightly-1,uid-nightly-2)",
    "batch.kubernetes.io/controller-uid in (uid-nightly-1,uid-nightly-2,uid-nightly-3)",
];

#[tokio::test(start_paused = true)]
async fn a_cronjob_that_makes_a_job_keeps_its_pods_and_its_state_until_the_new_selector_has_listed()
{
    let fake = Fake::default();
    cronjob(&fake);
    let (hub, mut subscriptions) = listed_cronjob(&fake).await;
    assert_eq!(hub.subscribers("pods"), 1);

    a_third_job(&fake);
    within("the new selector is asked and the old one let go", async {
        loop {
            subscriptions.changed().await;
            assert!(
                subscriptions.pods().is_some(),
                "the old pods answer until the new selector has listed"
            );
            assert_eq!(subscriptions.state(), ViewState::Ready);
            if selectors(&fake, "pods").len() == 2 && hub.subscribers("pods") == 1 {
                return;
            }
        }
    })
    .await;
    assert_eq!(selectors(&fake, "pods"), BOTH_SELECTORS);
}

#[tokio::test(start_paused = true)]
async fn a_cronjob_that_makes_a_job_keeps_its_pods_for_a_reader_that_drains_as_well() {
    let fake = Fake::default();
    cronjob(&fake);
    let (hub, mut subscriptions) = listed_cronjob(&fake).await;

    a_third_job(&fake);
    within("the new selector is asked and the old one let go", async {
        loop {
            tokio::time::sleep(Duration::from_millis(50)).await;
            subscriptions.drain();
            assert!(
                subscriptions.pods().is_some(),
                "the old pods answer until the new selector has listed"
            );
            assert_eq!(subscriptions.state(), ViewState::Ready);
            if selectors(&fake, "pods").len() == 2 && hub.subscribers("pods") == 1 {
                return;
            }
        }
    })
    .await;
    assert_eq!(selectors(&fake, "pods"), BOTH_SELECTORS);
    let mut pods: Vec<String> = subscriptions
        .pods()
        .unwrap()
        .iter()
        .map(|pod| pod.meta.name.to_string())
        .collect();
    pods.sort();
    assert_eq!(pods, ["nightly-1-x", "nightly-3-x"]);
}

#[tokio::test(start_paused = true)]
async fn a_cronjob_that_makes_a_job_with_every_watch_taken_lets_its_old_pods_go_for_the_new_ones() {
    let fake = Fake::default();
    cronjob(&fake);
    let (hub, clients) = fake.hub(Budgets {
        watches: 3,
        ..Budgets::default()
    });
    let target = crate::pods::Target::new(
        twigo_kinds::Reach::Through(&twigo_kinds::JOBS),
        gvr_resource("cronjobs"),
        NAMESPACE.to_owned(),
        "nightly".to_owned(),
    );
    let mut subscriptions = crate::pods::Subscriptions::new(&hub, "kind-test", target)
        .await
        .unwrap();
    within("the pods are listed", async {
        while subscriptions.pods().is_none() {
            subscriptions.changed().await;
        }
    })
    .await;
    let usage = *clients.usage().borrow();
    assert_eq!((usage.watches.held, usage.watches.queued), (3, 0));

    a_third_job(&fake);
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            subscriptions.changed().await;
            if selectors(&fake, "pods").len() == 2
                && hub.subscribers("pods") == 1
                && subscriptions.pods().is_some()
            {
                return;
            }
        }
    })
    .await
    .expect("the new selector is asked, and the old one let go, within a second");
    assert_eq!(selectors(&fake, "pods"), BOTH_SELECTORS);
    assert_eq!(subscriptions.state(), ViewState::Ready);
}

#[tokio::test(start_paused = true)]
async fn a_cronjob_with_no_job_has_no_pods_to_ask_for() {
    let fake = Fake::default();
    cronjob(&fake);
    for name in ["nightly-1", "nightly-2"] {
        fake.remove("jobs", name);
    }
    assert!(cronjob_pods(&fake).await.is_empty());
    assert!(selectors(&fake, "pods").is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_dual_stack_pod_counts_once_and_what_cannot_serve_is_left_out() {
    let fake = Fake::default();
    fake.put(
        "services",
        service_json("web", &json!({ "ports": [{ "port": 80 }] })),
    );
    let ready = endpoint("web-a", Some(true), Some(false));
    fake.put(
        "endpointslices",
        slice("web-v4", "web", std::slice::from_ref(&ready), &[("", 8080)]),
    );
    let mut v6 = slice("web-v6", "web", &[ready], &[("", 8080)]);
    v6["addressType"] = json!("IPv6");
    fake.put("endpointslices", v6);
    fake.put(
        "endpointslices",
        slice(
            "web-more",
            "web",
            &[
                endpoint("web-b", Some(true), Some(true)),
                endpoint("web-c", Some(false), None),
                endpoint("web-d", None, None),
            ],
            &[("", 8080)],
        ),
    );
    let config = config("", "services", "web", 80, None);
    assert_eq!(
        candidates(seen(&fake, &config).await),
        [("web-a".to_owned(), 8080), ("web-d".to_owned(), 8080)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_service_with_nothing_to_forward_to_says_why() {
    let fake = Fake::default();
    let config = config("", "services", "web", 80, None);
    fake.put(
        "services",
        service_json(
            "web",
            &json!({ "type": "ExternalName", "externalName": "db.example" }),
        ),
    );
    assert_eq!(
        why(seen(&fake, &config).await),
        "Service web is of type ExternalName: it names a DNS record and has no pod"
    );

    fake.put(
        "services",
        service_json("web", &json!({ "ports": [{ "port": 80 }] })),
    );
    assert_eq!(
        why(seen(&fake, &config).await),
        "no pod behind Service web is ready"
    );

    let mut address = endpoint("web-a", None, None);
    address["targetRef"] = json!({ "kind": "Node", "name": "node-1" });
    let bare = json!({ "addresses": ["192.0.2.7"] });
    fake.put(
        "endpointslices",
        slice("web-1", "web", &[address, bare], &[("", 8080)]),
    );
    assert_eq!(
        why(seen(&fake, &config).await),
        "the endpoints of Service web are not pods, and only a pod can be forwarded to"
    );

    fake.put(
        "endpointslices",
        slice(
            "web-1",
            "web",
            &[endpoint("web-a", Some(false), None)],
            &[("", 8080)],
        ),
    );
    assert_eq!(
        why(seen(&fake, &config).await),
        "no pod behind Service web is ready"
    );

    fake.put(
        "endpointslices",
        slice(
            "web-1",
            "web",
            &[endpoint("web-a", None, None)],
            &[("other", 8080)],
        ),
    );
    assert_eq!(
        why(seen(&fake, &config).await),
        "no ready pod behind Service web has its unnamed port"
    );
}

const JOB_UID: &str = "batch.kubernetes.io/controller-uid";

fn labelled(mut pod: Value, key: &str, value: &str) -> Value {
    pod["metadata"]["labels"][key] = json!(value);
    pod
}

fn owned(mut pod: Value, owner: &str) -> Value {
    pod["metadata"]["ownerReferences"] = json!([{
        "apiVersion": "apps/v1",
        "kind": "ReplicaSet",
        "name": owner,
        "uid": format!("uid-{owner}"),
        "controller": true,
    }]);
    pod
}

fn deployment(fake: &Fake) {
    fake.put(
        "deployments",
        json!({
            "kind": "Deployment",
            "apiVersion": "apps/v1",
            "metadata": { "name": "api", "uid": "uid-api" },
            "spec": { "selector": { "matchLabels": { "app": "api" } } },
        }),
    );
    for (name, owner) in [("api-1", "api"), ("other-1", "other")] {
        fake.put(
            "replicasets",
            json!({
                "kind": "ReplicaSet",
                "apiVersion": "apps/v1",
                "metadata": {
                    "name": name,
                    "uid": format!("uid-{name}"),
                    "ownerReferences": [{
                        "apiVersion": "apps/v1",
                        "kind": "Deployment",
                        "name": owner,
                        "uid": format!("uid-{owner}"),
                        "controller": true,
                    }],
                },
            }),
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_workload_s_ready_pods_come_through_its_replica_sets_with_their_own_named_ports() {
    let fake = Fake::default();
    deployment(&fake);
    fake.put(
        "pods",
        labelled(
            owned(pod_json("api-1-x", true, &[("metrics", 9100)]), "api-1"),
            "app",
            "api",
        ),
    );
    fake.put(
        "pods",
        labelled(
            owned(pod_json("api-1-y", true, &[("metrics", 9101)]), "api-1"),
            "app",
            "api",
        ),
    );
    fake.put(
        "pods",
        labelled(
            owned(pod_json("api-1-z", false, &[("metrics", 9100)]), "api-1"),
            "app",
            "api",
        ),
    );
    let mut going = labelled(
        owned(pod_json("api-1-w", true, &[("metrics", 9100)]), "api-1"),
        "app",
        "api",
    );
    going["metadata"]["deletionTimestamp"] = json!("2026-11-11T10:00:00Z");
    fake.put("pods", going);
    fake.put(
        "pods",
        labelled(
            owned(pod_json("api-1-v", true, &[("http", 8080)]), "api-1"),
            "app",
            "api",
        ),
    );
    fake.put(
        "pods",
        labelled(
            owned(pod_json("other-1-x", true, &[("metrics", 9100)]), "other-1"),
            "app",
            "api",
        ),
    );
    fake.put(
        "pods",
        labelled(pod_json("loose", true, &[("metrics", 9100)]), "app", "api"),
    );

    let named = config("apps", "deployments", "api", 9100, Some("metrics"));
    assert_eq!(
        candidates(seen(&fake, &named).await),
        [("api-1-x".to_owned(), 9100), ("api-1-y".to_owned(), 9101)]
    );
    let numbered = config("apps", "deployments", "api", 8080, None);
    assert_eq!(
        candidates(seen(&fake, &numbered).await),
        [
            ("api-1-v".to_owned(), 8080),
            ("api-1-x".to_owned(), 8080),
            ("api-1-y".to_owned(), 8080)
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn with_a_budget_of_two_a_third_connection_waits_and_goes_when_one_closes() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let budgets = Budgets {
        sessions: 2,
        ..Budgets::default()
    };
    let mut forward = start(&fake, pod_target("web-1"), false, budgets);
    forward.ready().await;

    let mut clients = Vec::new();
    let mut pods = Vec::new();
    for _ in 0..2 {
        let mut client = forward.client();
        client.write_all(b"x").await.unwrap();
        pods.push(forward.next().await);
        clients.push(client);
    }
    let mut third = forward.client();
    third.write_all(b"third").await.unwrap();
    let status = forward
        .until("the third waits", |status| status.queued == 1)
        .await;
    assert_eq!(status.connections, 3);
    assert!(
        stays(Duration::from_secs(5), forward.served.recv()).await,
        "it opens no stream while it waits"
    );

    drop(pods.remove(0));
    let mut served = forward.next().await;
    assert_eq!(read_exactly(&mut served.io, 5).await, b"third");
    let status = forward
        .until("the third is placed", |status| status.queued == 0)
        .await;
    assert_eq!(status.connections, 2);
}

#[tokio::test(start_paused = true)]
async fn a_person_s_start_fails_at_once_and_the_forward_closes_what_it_accepts() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.pods.refuse("web-1", 500);
    let mut first = forward.client();
    let failed = forward
        .state("the forward fails", |state| {
            matches!(state, ForwardState::Failed { .. })
        })
        .await;
    let ForwardState::Failed { error } = failed.state else {
        unreachable!("waited for");
    };
    assert_eq!(error.kind, ErrorKind::Unavailable);
    assert_eq!(error.code, ErrorCode::ServerUnavailable);
    let mut left = Vec::new();
    within("its connection closes", first.read_to_end(&mut left))
        .await
        .unwrap();

    let before = forward.pods.connects().len();
    let mut second = forward.client();
    left.clear();
    let began = Instant::now();
    within("a second closes at once", second.read_to_end(&mut left))
        .await
        .unwrap();
    assert_eq!(began.elapsed(), Duration::ZERO, "it closed at once");
    assert_eq!(forward.pods.connects().len(), before, "it reached no pod");

    forward.pods.allow("web-1");
    forward.forward.restart();
    forward.ready().await;
}

#[tokio::test(start_paused = true)]
async fn a_port_nobody_listens_on_fails_a_forward_that_never_worked() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    let probe = forward.next().await;
    let text = "error forwarding port 8080 to pod web-1: connection refused";
    probe.error.send(text.to_owned()).unwrap();
    drop(probe.io);
    let status = forward
        .state("the forward fails", |state| {
            matches!(state, ForwardState::Failed { .. })
        })
        .await;
    assert_eq!(
        status.state,
        ForwardState::Failed {
            error: IpcError::new(ErrorCode::ForwardPortRefused, text)
        }
    );
    assert_eq!(said(&status), Some(text));
}

#[tokio::test(start_paused = true)]
async fn a_404_for_the_pod_that_is_the_target_fails_a_forward_as_gone_and_a_403_passes() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;

    forward.pods.refuse("web-1", 404);
    let mut client = forward.client();
    let status = forward.state("the forward fails", is_failed).await;
    assert_eq!(
        status.state,
        ForwardState::Failed {
            error: IpcError::new(ErrorCode::TargetGone, "Pod web-1 is gone")
        }
    );
    let mut left = Vec::new();
    within("its connection closes", client.read_to_end(&mut left))
        .await
        .unwrap();

    forward.pods.allow("web-1");
    wakes_and_serves(&mut forward, b"again").await;

    fake.allow("get", "portforward", "web-1");
    fake.allow("create", "portforward", "web-1");
    forward.pods.refuse("web-1", 403);
    let mut client = forward.client();
    let status = forward.state("the forward waits", is_reconnecting).await;
    assert_eq!(reason(&status.state), ErrorCode::ServerForbidden);
    left.clear();
    within("its connection closes", client.read_to_end(&mut left))
        .await
        .unwrap();
    forward.pods.allow("web-1");
    wakes_and_serves(&mut forward, b"after").await;
}

#[tokio::test(start_paused = true)]
async fn a_403_on_the_upgrade_makes_a_forward_reconnect_saying_which_verb_the_person_lacks() {
    let get = ("get", "portforward", "web-1");
    let create = ("create", "portforward", "web-1");
    for (release, emulating, allowed, code) in [
        ("v1.37.0", None, &[][..], ErrorCode::StreamGetRefused),
        ("v1.37.0", None, &[create], ErrorCode::StreamGetRefused),
        ("v1.37.0", None, &[get], ErrorCode::StreamCreateRefused),
        ("v1.34.11", None, &[get], ErrorCode::ServerForbidden),
        ("v1.35.0", Some((1, 34)), &[get], ErrorCode::ServerForbidden),
        (
            "v1.37.0",
            Some((1, 35)),
            &[get],
            ErrorCode::StreamCreateRefused,
        ),
        (
            "v1.35.0",
            Some((1, 34)),
            &[create],
            ErrorCode::StreamGetRefused,
        ),
        ("v1.37.0", None, &[get, create], ErrorCode::ServerForbidden),
        (
            "v1.37.0",
            None,
            &[("get", "exec", "web-1"), ("create", "exec", "web-1")],
            ErrorCode::StreamGetRefused,
        ),
        (
            "v1.37.0",
            None,
            &[
                ("get", "portforward", "web-2"),
                ("create", "portforward", "web-2"),
            ],
            ErrorCode::StreamGetRefused,
        ),
    ] {
        let fake = Fake::default();
        fake.release(release);
        if let Some((major, minor)) = emulating {
            fake.emulate(major, minor);
        }
        fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
        for (verb, subresource, pod) in allowed {
            fake.allow(verb, subresource, pod);
        }
        let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
        forward.ready().await;
        forward.pods.refuse("web-1", 403);
        let _client = forward.client();
        let status = forward.state("the forward waits", is_reconnecting).await;
        assert_eq!(
            reason(&status.state),
            code,
            "{release} {emulating:?} {allowed:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_forward_that_never_worked_fails_after_the_wait_in_the_words_of_what_kept_it_from_a_pod()
{
    struct Case {
        what: &'static str,
        setup: fn(&Fake),
        config: Config,
        budgets: Budgets,
        takes_the_only_watch: bool,
        code: ErrorCode,
    }
    let cases = [
        Case {
            what: "a Service with no pod ready",
            setup: |fake| {
                fake.put(
                    "services",
                    service_json("web", &json!({ "ports": [{ "port": 80 }] })),
                );
            },
            config: config("", "services", "web", 80, None),
            budgets: Budgets::default(),
            takes_the_only_watch: false,
            code: ErrorCode::ForwardNoReadyPod,
        },
        Case {
            what: "a cluster that does not answer",
            setup: |fake| {
                fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
                fake.set_offline(true);
            },
            config: pod_target("web-1"),
            budgets: Budgets::default(),
            takes_the_only_watch: false,
            code: ErrorCode::ForwardClusterUnanswered,
        },
        Case {
            what: "a cluster that is still connecting",
            setup: |fake| {
                fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
                fake.set_stalled(true);
            },
            config: pod_target("web-1"),
            budgets: Budgets::default(),
            takes_the_only_watch: false,
            code: ErrorCode::ForwardClusterUnanswered,
        },
        Case {
            what: "no stream slot to give",
            setup: |fake| fake.put("pods", pod_json("web-1", true, &[("http", 8080)])),
            config: pod_target("web-1"),
            budgets: Budgets {
                watches: 1,
                ..Budgets::default()
            },
            takes_the_only_watch: true,
            code: ErrorCode::ForwardWaitingForSlot,
        },
    ];
    for case in cases {
        let fake = Fake::default();
        (case.setup)(&fake);
        let mut forward = start(&fake, case.config, false, case.budgets);
        let _taken = case.takes_the_only_watch.then(|| {
            forward
                .hub
                .object(
                    "kind-test",
                    gvr_resource("configmaps"),
                    Some(NAMESPACE.to_owned()),
                    "settings",
                )
                .unwrap()
        });
        let began = Instant::now();
        let status = forward.state("the forward fails", is_failed).await;
        assert!(
            matches!(&status.state, ForwardState::Failed { error } if error.code == case.code),
            "{}: {:?}",
            case.what,
            status.state
        );
        assert_eq!(began.elapsed(), Duration::from_secs(20), "{}", case.what);
    }
}

#[tokio::test(start_paused = true)]
async fn a_forward_that_worked_waits_for_a_pod_that_is_ready_again() {
    let fake = Fake::default();
    two_pods(&fake);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    let mut open = forward.client();
    open.write_all(b"x").await.unwrap();
    let _pod = forward.next().await;

    fake.put(
        "endpointslices",
        slice("web-1", "web", &[], &[("http", 8080)]),
    );
    let status = forward
        .state("the forward waits", |state| {
            matches!(state, ForwardState::Reconnecting { .. })
        })
        .await;
    assert_eq!(reason(&status.state), ErrorCode::ForwardNoReadyPod);

    let mut waiting = forward.client();
    waiting.write_all(b"waiting").await.unwrap();
    assert!(
        stays(Duration::from_secs(5), forward.served.recv()).await,
        "it waits for a pod"
    );

    two_pods(&fake);
    forward
        .state("the forward is ready", |state| {
            *state == ForwardState::Ready
        })
        .await;
    loop {
        let mut served = forward.next().await;
        assert_eq!(served.pod, "web-a");
        let mut sent = [0; 7];
        let read = served.io.read_exact(&mut sent);
        if tokio::time::timeout(Duration::from_millis(100), read)
            .await
            .is_ok_and(|read| read.is_ok())
        {
            assert_eq!(&sent, b"waiting");
            break;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_forward_names_no_pod_while_none_is_left_and_the_next_one_that_comes() {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true)]);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    let mut open = forward.client();
    open.write_all(b"x").await.unwrap();
    let _pod = forward.next().await;
    let status = forward.status.borrow().clone();
    assert_eq!(
        (status.pod.as_deref(), status.pod_port),
        (Some("web-a"), Some(8080))
    );

    fake.put(
        "endpointslices",
        slice("web-1", "web", &[], &[("http", 8080)]),
    );
    let status = forward
        .until("it waits and names no pod", |status| {
            is_reconnecting(&status.state) && status.pod.is_none()
        })
        .await;
    assert_eq!(status.pod_port, None);

    behind_web(&fake, &[("web-b", true)]);
    let status = forward
        .until("web-b is the pod", |status| {
            status.pod.as_deref() == Some("web-b")
        })
        .await;
    assert_eq!(status.pod_port, Some(8080));
}

#[tokio::test(start_paused = true)]
async fn a_forward_that_waits_after_a_failed_stream_keeps_naming_a_pod_that_is_still_a_candidate() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    forward.pods.refuse("web-1", 500);

    let mut client = forward.client();
    let status = forward.state("the forward waits", is_reconnecting).await;
    assert_eq!(
        (status.pod.as_deref(), status.pod_port),
        (Some("web-1"), Some(8080))
    );
    let mut left = Vec::new();
    within("its connection closes", client.read_to_end(&mut left))
        .await
        .unwrap();
}

async fn ends_the_connection_and_recovers(end: impl FnOnce(&Harness)) {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    let mut client = forward.client();
    client.write_all(b"x").await.unwrap();
    let _pod = forward.next().await;

    end(&forward);
    let mut left = Vec::new();
    within("the connection ends", client.read_to_end(&mut left))
        .await
        .unwrap();
    let status = forward
        .state("the forward reconnects", |state| {
            matches!(state, ForwardState::Reconnecting { .. })
        })
        .await;
    assert_eq!(reason(&status.state), ErrorCode::ConnectLost);
    wakes_and_serves(&mut forward, b"again").await;
}

#[tokio::test(start_paused = true)]
async fn clients_that_are_replaced_end_the_connections_and_the_forward_reconnects() {
    ends_the_connection_and_recovers(|forward| forward.renew.replace()).await;
}

#[tokio::test(start_paused = true)]
async fn a_wake_ends_the_connections_and_the_forward_reconnects() {
    ends_the_connection_and_recovers(|forward| forward.renew.clients().connections().wake()).await;
}

#[tokio::test(start_paused = true)]
async fn the_subscriptions_last_only_as_long_as_the_forward_needs_them() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), true, Budgets::default());
    assert_eq!(forward.hub.subscribers("pods"), 0);

    forward.forward.connected();
    forward.ready().await;
    assert_eq!(
        forward.hub.subscribers("pods"),
        0,
        "ready with no connections watches nothing"
    );

    let mut client = forward.client();
    client.write_all(b"x").await.unwrap();
    let _pod = forward.next().await;
    assert_eq!(forward.hub.subscribers("pods"), 1);
    drop(client);
    drop(_pod);
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    tokio::task::yield_now().await;
    assert_eq!(forward.hub.subscribers("pods"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_target_that_is_gone_fails_the_forward_with_its_name() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    let mut client = forward.client();
    client.write_all(b"x").await.unwrap();
    let _pod = forward.next().await;

    fake.remove("pods", "web-1");
    let status = forward
        .state("the forward fails", |state| {
            matches!(state, ForwardState::Failed { .. })
        })
        .await;
    assert_eq!(
        status.state,
        ForwardState::Failed {
            error: IpcError::new(ErrorCode::TargetGone, "Pod web-1 is gone")
        }
    );
    let mut left = Vec::new();
    within("the open connection ends", client.read_to_end(&mut left))
        .await
        .unwrap();
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_forward_restored_under_a_refusal_leaves_one_event_with_its_code() {
    let logged = twigo_log::capture();
    let fake = Fake::default();
    let (hub, _renew) = fake.renewing(Budgets::default());
    let (pods, _served) = Pods::new();
    let (sockets, accepted) = mpsc::channel::<Socket>(256);
    let refusal = IpcError::new(ErrorCode::PolicyBlocked, "the context is read-only");
    let _forward = Forward::spawn_with(
        hub,
        pod_target("web-1"),
        (sockets, accepted),
        None,
        Begin::Refused(refusal),
        Arc::new(pods),
    );

    let lines = logged.lines();
    let [event] = &lines[..] else {
        panic!("one event for the forward: {lines:?}");
    };
    assert_eq!(event["fields"]["message"], "a forward failed");
    assert_eq!(event["fields"]["code"], "policy.blocked");
}

#[tokio::test(start_paused = true)]
async fn a_lifted_refusal_returns_any_forward_to_waiting_and_asks_nothing() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut restored = start(&fake, pod_target("web-1"), true, Budgets::default());
    let refusal = IpcError::new(ErrorCode::PolicyBlocked, "the context is read-only");
    for round in 0..20 {
        restored.forward.refuse(refusal.clone());
        restored.state("the forward fails", is_failed).await;
        let _arrived = restored.client();
        restored.forward.allow();
        restored
            .state("the forward waits", |state| {
                *state == ForwardState::Restored
            })
            .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            restored.status.borrow().state,
            ForwardState::Restored,
            "round {round}: a connection that came while it failed does not start it"
        );
    }
    assert_eq!(fake.watching(), 0, "it asked nothing");

    let mut started = start(&fake, pod_target("web-1"), false, Budgets::default());
    started.ready().await;
    tokio::time::sleep(LINGER + Duration::from_secs(1)).await;
    let tries = started.pods.connects().len();
    started.forward.refuse(refusal);
    started.state("the forward fails", is_failed).await;
    fake.set_stalled(true);
    started.forward.allow();
    tokio::time::sleep(Duration::from_secs(25)).await;
    assert_eq!(
        started.status.borrow().state,
        ForwardState::Restored,
        "a forward that worked waits too, and the cluster that does not answer fails nothing"
    );
    assert_eq!(started.pods.connects().len(), tries, "it opened no stream");
    assert_eq!(started.hub.subscribers("pods"), 0, "and watches nothing");

    fake.set_stalled(false);
    wakes_and_serves(&mut started, b"again").await;
}

fn states(forward: &Harness) -> Arc<Mutex<Vec<ForwardState>>> {
    let mut status = forward.status.clone();
    let seen = Arc::new(Mutex::new(vec![status.borrow_and_update().state.clone()]));
    tokio::spawn({
        let seen = Arc::clone(&seen);
        async move {
            while status.changed().await.is_ok() {
                let state = status.borrow().state.clone();
                let mut seen = seen.lock().unwrap();
                if seen.last() != Some(&state) {
                    seen.push(state);
                }
            }
        }
    });
    seen
}

#[tokio::test(start_paused = true)]
async fn the_space_connecting_proves_a_forward_that_waits_without_saying_starting_and_no_other() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut restored = start(&fake, pod_target("web-1"), true, Budgets::default());
    let seen = states(&restored);
    restored.forward.connected();
    restored.ready().await;
    assert_eq!(
        *seen.lock().unwrap(),
        [ForwardState::Restored, ForwardState::Ready]
    );
    tokio::task::yield_now().await;
    assert_eq!(
        restored.hub.subscribers("pods"),
        0,
        "it watches nothing after"
    );

    let tries = restored.pods.connects().len();
    restored.forward.connected();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(restored.pods.connects().len(), tries, "a ready forward");

    restored.forward.refuse(IpcError::new(
        ErrorCode::PolicyBlocked,
        "the context is read-only",
    ));
    restored.state("the forward fails", is_failed).await;
    restored.forward.connected();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(is_failed(&restored.status.borrow().state));
    assert_eq!(restored.pods.connects().len(), tries, "a refused forward");
}

#[tokio::test(start_paused = true)]
async fn the_space_connecting_to_a_cluster_that_does_not_answer_ends_reconnecting_and_rests() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    fake.set_stalled(true);
    let mut forward = start(&fake, pod_target("web-1"), true, Budgets::default());
    let seen = states(&forward);
    let began = Instant::now();
    forward.forward.connected();
    let status = forward.state("the forward says why", is_reconnecting).await;
    assert_eq!(began.elapsed(), Duration::from_secs(20));
    assert_eq!(reason(&status.state), ErrorCode::ForwardClusterUnanswered);
    rests(&forward).await;
    assert_eq!(
        *seen.lock().unwrap(),
        [ForwardState::Restored, status.state]
    );
}

#[tokio::test(start_paused = true)]
async fn a_refusal_ends_the_connections_and_a_restart_starts_over() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    let mut client = forward.client();
    client.write_all(b"x").await.unwrap();
    let _pod = forward.next().await;

    let refusal = IpcError::new(ErrorCode::PolicyBlocked, "the context is read-only");
    forward.forward.refuse(refusal.clone());
    let mut left = Vec::new();
    within("the connection ends", client.read_to_end(&mut left))
        .await
        .unwrap();
    let status = forward
        .state("the forward fails", |state| {
            matches!(state, ForwardState::Failed { .. })
        })
        .await;
    assert_eq!(status.state, ForwardState::Failed { error: refusal });
    let mut closed = forward.client();
    left.clear();
    let began = Instant::now();
    within("a new one closes at once", closed.read_to_end(&mut left))
        .await
        .unwrap();
    assert_eq!(began.elapsed(), Duration::ZERO, "it closed at once");

    forward.forward.restart();
    forward.ready().await;
}

const UNANSWERED: &str = "the cluster does not answer";

fn failed_as(status: &Status) -> Option<ErrorCode> {
    status.failure.as_ref().map(|failure| failure.code)
}

fn said(status: &Status) -> Option<&str> {
    status
        .failure
        .as_ref()
        .map(|failure| failure.message.as_str())
}

fn is_failed(state: &ForwardState) -> bool {
    matches!(state, ForwardState::Failed { .. })
}

fn is_reconnecting(state: &ForwardState) -> bool {
    matches!(state, ForwardState::Reconnecting { .. })
}

fn reason(state: &ForwardState) -> ErrorCode {
    match state {
        ForwardState::Reconnecting { reason } => reason.code,
        other => panic!("not reconnecting: {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_waits_for_a_place_ends_when_its_client_leaves_and_keeps_what_it_was_sent()
 {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let budgets = Budgets {
        sessions: 1,
        ..Budgets::default()
    };
    let mut forward = start(&fake, pod_target("web-1"), false, budgets);
    forward.ready().await;
    let mut first = forward.client();
    first.write_all(b"x").await.unwrap();
    let held = forward.next().await;

    let gone = forward.client();
    forward
        .until("the second waits", |status| status.queued == 1)
        .await;
    drop(gone);
    let status = forward
        .until("it waits no more", |status| status.queued == 0)
        .await;
    assert_eq!(status.connections, 1);

    let mut asked = forward.client();
    asked.write_all(b"asked").await.unwrap();
    asked.shutdown().await.unwrap();
    forward
        .until("the next waits", |status| status.queued == 1)
        .await;
    first.shutdown().await.unwrap();
    drop(first);
    drop(held);
    let mut served = forward.next().await;
    assert_eq!(read_exactly(&mut served.io, 5).await, b"asked");
    assert!(
        stays(Duration::from_secs(5), forward.served.recv()).await,
        "no stream was opened for the client that left"
    );
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_waits_for_a_pod_ends_when_its_client_leaves() {
    let fake = Fake::default();
    two_pods(&fake);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    let mut open = forward.client();
    open.write_all(b"x").await.unwrap();
    let _pod = forward.next().await;
    fake.put(
        "endpointslices",
        slice("web-1", "web", &[], &[("http", 8080)]),
    );
    forward.state("the forward waits", is_reconnecting).await;

    let began = Instant::now();
    let waiting = forward.client();
    forward
        .until("it waits for a pod", |status| status.connections == 2)
        .await;
    drop(waiting);
    forward
        .until("it ends", |status| status.connections == 1)
        .await;
    assert!(
        began.elapsed() < Duration::from_secs(5),
        "{:?}",
        began.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn a_cluster_that_stops_answering_is_the_reason_of_a_forward_that_worked_and_of_its_connection()
 {
    let events = twigo_log::capture();
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    tokio::task::yield_now().await;
    assert_eq!(forward.hub.subscribers("pods"), 0);
    tokio::time::sleep(LINGER + Duration::from_secs(1)).await;

    fake.set_offline(true);
    let _client = forward.client();
    let status = forward
        .until("the connection gave up", |status| status.failure.is_some())
        .await;
    assert_eq!(said(&status), Some(UNANSWERED));
    assert_eq!(
        failed_as(&status),
        Some(ErrorCode::ForwardClusterUnanswered)
    );
    assert_eq!(reason(&status.state), ErrorCode::ForwardClusterUnanswered);
    let said: Vec<_> = events
        .lines()
        .into_iter()
        .filter(|line| line["fields"]["message"] == "a forward is reconnecting")
        .collect();
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0]["fields"]["code"], "forward.cluster-unanswered");

    fake.set_offline(false);
    let mut again = forward.client();
    again.write_all(b"back").await.unwrap();
    forward
        .state("the forward is ready", |state| {
            *state == ForwardState::Ready
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_forward_keeps_saying_the_cluster_does_not_answer_while_its_pods_list_waits_for_a_request_slot()
 {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let budgets = Budgets {
        requests: 1,
        ..Budgets::default()
    };
    let mut forward = start(&fake, pod_target("web-1"), false, budgets);
    forward.ready().await;
    tokio::task::yield_now().await;
    tokio::time::sleep(LINGER + Duration::from_secs(1)).await;
    assert_eq!(forward.hub.subscribers("pods"), 0);

    fake.set_offline(true);
    let began = Instant::now();
    let _client = forward.client();
    let unanswered = ForwardState::Reconnecting {
        reason: IpcError::new(ErrorCode::ForwardClusterUnanswered, UNANSWERED),
    };
    let status = forward
        .until("reconnecting", |status| is_reconnecting(&status.state))
        .await;
    assert_eq!(status.state, unanswered);

    let clients = forward.renew.clients();
    let slot = clients
        .try_admit(Class::Request)
        .expect("free while the list backs off");
    fake.set_offline(false);
    within(
        "the retry waits for the request slot",
        clients.usage().wait_for(|usage| usage.requests.queued == 1),
    )
    .await
    .unwrap();
    let until_the_connection_gives_up = Duration::from_secs(19) - began.elapsed();
    assert!(
        stays(
            until_the_connection_gives_up,
            forward.status.wait_for(|status| status.state != unanswered)
        )
        .await,
        "{:?}",
        forward.status.borrow().state
    );

    let status = forward
        .until("the connection gave up", |status| status.failure.is_some())
        .await;
    assert!(began.elapsed() >= Duration::from_secs(20));
    assert_eq!(status.failure, Some(unanswered_yet()));
    assert_eq!(
        status.state,
        ForwardState::Reconnecting {
            reason: unanswered_yet()
        }
    );

    drop(slot);
    let mut again = forward.client();
    again.write_all(b"back").await.unwrap();
    forward
        .state("the forward is ready", |state| {
            *state == ForwardState::Ready
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_serves_proves_a_forward_whose_own_connections_fill_the_budget() {
    let fake = Fake::default();
    two_pods(&fake);
    let budgets = Budgets {
        sessions: 2,
        ..Budgets::default()
    };
    let mut forward = start(&fake, service_target(), false, budgets);
    forward.ready().await;
    let mut clients = Vec::new();
    let mut pods = Vec::new();
    for _ in 0..2 {
        let mut client = forward.client();
        client.write_all(b"x").await.unwrap();
        let mut pod = forward.next().await;
        pod.io.write_all(b"y").await.unwrap();
        assert_eq!(read_exactly(&mut client, 1).await, b"y");
        clients.push(client);
        pods.push(pod);
    }
    fake.put(
        "endpointslices",
        slice("web-1", "web", &[], &[("http", 8080)]),
    );
    forward.state("the forward waits", is_reconnecting).await;
    two_pods(&fake);
    forward
        .until("the forward looks again", |status| {
            is_reconnecting(&status.state) && status.pod.is_some()
        })
        .await;

    tokio::time::sleep(Duration::from_secs(1)).await;
    pods[0].io.write_all(b"more").await.unwrap();
    assert_eq!(read_exactly(&mut clients[0], 4).await, b"more");
    forward
        .state("the bytes prove the forward", |state| {
            *state == ForwardState::Ready
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_forward_whose_probe_finds_every_session_taken_says_so_after_a_while() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let budgets = Budgets {
        sessions: 1,
        ..Budgets::default()
    };
    let (hub, renew) = fake.renewing(budgets);
    let _taken = renew.clients().admit_session(None).await;
    let (pods, _served) = Pods::new();
    let forward = Forward::spawn_with(
        hub,
        pod_target("web-1"),
        mpsc::channel(256),
        None,
        Begin::Started,
        Arc::new(pods),
    );
    let mut status = forward.status();
    let began = Instant::now();
    let failed = within(
        "the forward fails",
        status.wait_for(|status| is_failed(&status.state)),
    )
    .await
    .unwrap()
    .clone();
    assert_eq!(
        failed.state,
        ForwardState::Failed {
            error: IpcError::new(
                ErrorCode::SessionBusy,
                "every session of this context stayed in use"
            )
        }
    );
    assert_eq!(began.elapsed(), Duration::from_secs(15));
}

#[tokio::test(start_paused = true)]
async fn a_socket_that_waits_for_a_place_longer_than_the_wait_is_closed_and_says_why() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let budgets = Budgets {
        sessions: 1,
        ..Budgets::default()
    };
    let mut forward = start(&fake, pod_target("web-1"), true, budgets);
    let _taken = forward.renew.clients().admit_session(None).await;
    let mut client = forward.client();
    let began = Instant::now();
    let mut left = Vec::new();
    within("the client is closed", client.read_to_end(&mut left))
        .await
        .unwrap();
    assert_eq!(began.elapsed(), PLACE_WAIT);
    let status = forward
        .until("it says why", |status| status.failure.is_some())
        .await;
    assert_eq!(status.failure.unwrap().code, ErrorCode::SessionBusy);
    assert_eq!(status.connections, 0);
}

#[tokio::test(start_paused = true)]
async fn a_socket_that_finds_every_session_taken_leaves_a_forward_that_works_ready() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let budgets = Budgets {
        sessions: 1,
        ..Budgets::default()
    };
    let mut forward = start(&fake, pod_target("web-1"), false, budgets);
    forward.ready().await;
    let mut first = forward.client();
    let mut pod = forward.next().await;

    let mut second = forward.client();
    let mut left = Vec::new();
    within(
        "the waiting client is closed",
        second.read_to_end(&mut left),
    )
    .await
    .unwrap();
    let status = forward
        .until("it says why", |status| status.failure.is_some())
        .await;
    assert_eq!(status.failure.unwrap().code, ErrorCode::SessionBusy);

    tokio::time::sleep(PLACE_WAIT * 4).await;
    assert_eq!(forward.status.borrow().state, ForwardState::Ready);
    pod.io.write_all(b"alive").await.unwrap();
    assert_eq!(read_exactly(&mut first, 5).await, b"alive");
}

#[tokio::test(start_paused = true)]
async fn a_forward_takes_no_more_sockets_than_its_bound_until_one_leaves() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let budgets = Budgets {
        sessions: 1,
        ..Budgets::default()
    };
    let mut forward = start(&fake, pod_target("web-1"), true, budgets);
    let _taken = forward.renew.clients().admit_session(None).await;
    let room = forward.sockets.capacity();
    let mut clients: Vec<DuplexStream> = (0..OPEN + 8).map(|_| forward.client()).collect();
    forward
        .until("the bound's worth of sockets wait", |status| {
            status.connections == OPEN as u32
        })
        .await;
    tokio::time::sleep(PLACE_WAIT / 3).await;
    assert_eq!(forward.status.borrow().connections, OPEN as u32);
    assert_eq!(forward.sockets.capacity(), room - 8);

    drop(clients.remove(0));
    tokio::time::sleep(PLACE_WAIT / 3).await;
    assert_eq!(forward.status.borrow().connections, OPEN as u32);
    assert_eq!(forward.sockets.capacity(), room - 7);
}

#[tokio::test(start_paused = true)]
async fn a_hub_error_that_passes_a_403_among_them_makes_a_forward_that_worked_reconnect() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    let mut client = forward.client();
    client.write_all(b"x").await.unwrap();
    let pod = forward.next().await;

    fake.set_clients_fail(true);
    fake.end_watches();
    let status = forward
        .state("the forward reconnects", is_reconnecting)
        .await;
    assert_eq!(reason(&status.state), ErrorCode::ConnectOther);
    fake.set_clients_fail(false);
    forward
        .state("the forward is ready again", |state| {
            *state == ForwardState::Ready
        })
        .await;

    fake.forbid("pods", true);
    fake.end_watches();
    let status = forward
        .state("the forward reconnects", is_reconnecting)
        .await;
    assert_eq!(reason(&status.state), ErrorCode::ServerForbidden);
    fake.forbid("pods", false);
    forward
        .state("the forward is ready again", |state| {
            *state == ForwardState::Ready
        })
        .await;
    drop((client, pod));
}

async fn refuse_a_port(forward: &mut Harness) -> String {
    let _client = forward.client();
    let refused = forward.next().await;
    let text = "error forwarding port 8080: connection refused";
    refused.error.send(text.to_owned()).unwrap();
    forward
        .until("the refusal is the failure", |status| {
            said(status) == Some(text)
        })
        .await;
    text.to_owned()
}

#[tokio::test(start_paused = true)]
async fn a_failure_goes_when_a_connection_opened_after_it_carries_bytes_and_not_before() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    let mut before = forward.client();
    before.write_all(b"x").await.unwrap();
    let mut before_pod = forward.next().await;

    let text = refuse_a_port(&mut forward).await;

    before_pod.io.write_all(b"late").await.unwrap();
    assert_eq!(read_exactly(&mut before, 4).await, b"late");
    let mut quiet = forward.client();
    quiet.write_all(b"y").await.unwrap();
    let mut quiet_pod = forward.next().await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let status = forward.status.borrow().clone();
    assert_eq!(status.state, ForwardState::Ready);
    assert_eq!(
        said(&status),
        Some(text.as_str()),
        "a connection opened before it, or one that carried nothing, leaves it"
    );

    quiet_pod.io.write_all(b"fine").await.unwrap();
    assert_eq!(read_exactly(&mut quiet, 4).await, b"fine");
    let status = forward
        .until("the failure goes", |status| status.failure.is_none())
        .await;
    assert_eq!(status.state, ForwardState::Ready);
}

#[tokio::test(start_paused = true)]
async fn a_failure_goes_when_the_forward_is_ready_again_after_not_being_so() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    refuse_a_port(&mut forward).await;

    forward.pods.refuse("web-1", 500);
    let _fails = forward.client();
    forward
        .state("the forward reconnects", is_reconnecting)
        .await;
    forward.pods.allow("web-1");
    let _again = forward.client();
    let status = forward.ready().await;
    assert_eq!(status.failure, None);
}

#[tokio::test(start_paused = true)]
async fn the_error_channel_s_text_ends_the_connection_after_what_the_pod_sent_is_written() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    let mut client = forward.client();
    client.write_all(b"x").await.unwrap();
    let mut pod = forward.next().await;

    let sent = vec![7u8; 40_000];
    pod.io.write_all(&sent).await.unwrap();
    let text = "error forwarding port 8080 to pod web-1: connection reset";
    pod.error.send(text.to_owned()).unwrap();
    let mut got = Vec::new();
    within("the connection ends", client.read_to_end(&mut got))
        .await
        .unwrap();
    assert_eq!(got.len(), sent.len(), "what the pod sent first arrived");
    let status = forward
        .until("the text is the failure", |status| status.failure.is_some())
        .await;
    assert_eq!(said(&status), Some(text));
    drop(pod.io);
}

#[tokio::test(start_paused = true)]
async fn a_person_s_start_is_not_ready_when_the_last_pod_left_while_its_first_stream_was_open() {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true)]);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    let began = Instant::now();
    let _probe = forward.next().await;
    behind_web(&fake, &[("web-a", false)]);
    let status = forward
        .state("the start ends", |state| *state != ForwardState::Starting)
        .await;
    assert_eq!(
        status.state,
        ForwardState::Failed {
            error: IpcError::new(
                ErrorCode::ForwardNoReadyPod,
                "no pod behind Service web is ready"
            )
        },
    );
    assert!(
        began.elapsed() >= Duration::from_secs(20),
        "{:?}",
        began.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn a_forward_that_waits_for_a_pod_with_no_connection_lets_its_subscriptions_go() {
    let fake = Fake::default();
    two_pods(&fake);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    let mut client = forward.client();
    client.write_all(b"x").await.unwrap();
    let pod = forward.next().await;
    fake.put(
        "endpointslices",
        slice("web-1", "web", &[], &[("http", 8080)]),
    );
    forward.state("the forward waits", is_reconnecting).await;
    assert_eq!(forward.hub.subscribers("endpointslices"), 1);

    drop(client);
    drop(pod);
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    tokio::task::yield_now().await;
    assert_eq!(forward.hub.subscribers("endpointslices"), 0);
    assert_eq!(forward.hub.subscribers("services"), 0);
    assert_eq!(
        reason(&forward.status.borrow().state),
        ErrorCode::ForwardNoReadyPod,
        "it still says why it waits"
    );

    two_pods(&fake);
    let mut back = forward.client();
    back.write_all(b"again").await.unwrap();
    forward
        .state("the forward is ready", |state| {
            *state == ForwardState::Ready
        })
        .await;
}

fn not_running(name: &str) -> Value {
    let mut pod = pod_json(name, false, &[("http", 8080)]);
    pod["status"] = json!({ "phase": "Pending" });
    pod
}

async fn gone_and_idle(forward: &mut Harness, fake: &Fake) {
    let mut client = forward.client();
    client.write_all(b"x").await.unwrap();
    let served = forward.next().await;
    fake.remove("pods", "web-1");
    forward.state("the forward fails", is_failed).await;
    drop((client, served));
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    tokio::task::yield_now().await;
}

async fn reaches_the_pod(forward: &mut Harness, sent: &[u8]) {
    loop {
        let mut served = forward.next().await;
        let mut got = vec![0; sent.len()];
        let read = served.io.read_exact(&mut got);
        if tokio::time::timeout(Duration::from_millis(100), read)
            .await
            .is_ok_and(|read| read.is_ok())
        {
            assert_eq!(got, sent);
            return;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_pod_made_again_and_not_running_yet_makes_a_forward_wait_and_the_connection_goes_on() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    gone_and_idle(&mut forward, &fake).await;
    fake.put("pods", not_running("web-1"));
    settle().await;

    let mut client = forward.client();
    client.write_all(b"hello").await.unwrap();
    let status = forward.state("the forward waits", is_reconnecting).await;
    assert_eq!(reason(&status.state), ErrorCode::ForwardNoReadyPod);

    tokio::time::sleep(Duration::from_secs(5)).await;
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    forward
        .state("the forward is ready", |state| {
            *state == ForwardState::Ready
        })
        .await;
    reaches_the_pod(&mut forward, b"hello").await;
}

#[tokio::test(start_paused = true)]
async fn a_pod_made_again_that_refuses_makes_a_forward_wait_and_not_fail_for_good() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    gone_and_idle(&mut forward, &fake).await;
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    forward.pods.refuse("web-1", 500);
    settle().await;

    let mut client = forward.client();
    forward.state("the forward waits", is_reconnecting).await;
    let mut left = Vec::new();
    within("its connection closes", client.read_to_end(&mut left))
        .await
        .unwrap();

    forward.pods.allow("web-1");
    let mut again = forward.client();
    again.write_all(b"hello").await.unwrap();
    forward
        .state("the forward is ready", |state| {
            *state == ForwardState::Ready
        })
        .await;
    reaches_the_pod(&mut forward, b"hello").await;
}

#[tokio::test(start_paused = true)]
async fn a_context_the_clients_cannot_find_fails_a_forward_for_good() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    let mut open = forward.client();
    open.write_all(b"x").await.unwrap();
    let held = forward.next().await;

    fake.set_no_context(true);
    let _lost = forward.client();
    let failed = forward.state("the forward fails", is_failed).await;
    fake.set_no_context(false);
    drop((open, held));
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    tokio::task::yield_now().await;

    let before = forward.pods.connects().len();
    let mut next = forward.client();
    let mut left = Vec::new();
    let began = Instant::now();
    within(
        "the next connection closes at once",
        next.read_to_end(&mut left),
    )
    .await
    .unwrap();
    assert_eq!(began.elapsed(), Duration::ZERO, "it closed at once");
    assert_eq!(forward.pods.connects().len(), before, "it reached no pod");
    assert_eq!(forward.status.borrow().state, failed.state);
}

#[tokio::test(start_paused = true)]
async fn a_forward_that_worked_tries_again_only_while_it_has_a_connection() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    let mut held = forward.client();
    held.write_all(b"x").await.unwrap();
    let held_pod = forward.next().await;

    forward.pods.refuse("web-1", 500);
    let mut client = forward.client();
    let waiting = forward.state("the forward waits", is_reconnecting).await;
    let mut left = Vec::new();
    within("its connection closes", client.read_to_end(&mut left))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    let tries = forward.pods.connects().len();
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(
        forward.pods.connects().len() > tries,
        "it tries again while a connection is open"
    );

    drop((held, held_pod));
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    let tries = forward.pods.connects().len();
    tokio::time::sleep(Duration::from_secs(300)).await;
    assert_eq!(forward.pods.connects().len(), tries, "it tried for nobody");
    assert_eq!(forward.hub.subscribers("pods"), 0, "and watched for nobody");
    assert_eq!(forward.status.borrow().state, waiting.state);

    forward.pods.allow("web-1");
    let mut again = forward.client();
    again.write_all(b"hello").await.unwrap();
    forward.ready().await;
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_finds_no_stream_slot_for_the_hub_says_so() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let budgets = Budgets {
        watches: 1,
        ..Budgets::default()
    };
    let mut forward = start(&fake, pod_target("web-1"), false, budgets);
    forward.ready().await;
    tokio::task::yield_now().await;
    tokio::time::sleep(LINGER + Duration::from_secs(1)).await;
    let _taken = forward
        .hub
        .object(
            "kind-test",
            gvr_resource("configmaps"),
            Some(NAMESPACE.to_owned()),
            "settings",
        )
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;

    let _client = forward.client();
    let status = forward
        .until("the connection gave up", |status| status.failure.is_some())
        .await;
    assert_eq!(
        said(&status),
        Some("waiting for a stream slot of this context")
    );
    assert_eq!(reason(&status.state), ErrorCode::ForwardWaitingForSlot);
}

async fn rests(forward: &Harness) {
    let tries = forward.pods.connects().len();
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(
        forward.pods.connects().len(),
        tries,
        "it opened a stream for nobody"
    );
    assert_eq!(forward.hub.subscribers("pods"), 0, "it watched for nobody");
}

async fn comes_and_leaves(forward: &mut Harness) {
    let mut client = forward.client();
    client.write_all(b"x").await.unwrap();
    let mut left = Vec::new();
    within("its connection closes", client.read_to_end(&mut left))
        .await
        .unwrap();
    drop(client);
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
}

async fn wakes_and_serves(forward: &mut Harness, sent: &[u8]) {
    let mut client = forward.client();
    client.write_all(sent).await.unwrap();
    forward
        .state("the forward is ready", |state| {
            *state == ForwardState::Ready
        })
        .await;
    reaches_the_pod(forward, sent).await;
}

#[tokio::test(start_paused = true)]
async fn a_forward_restarted_for_a_gone_target_rests_when_the_cluster_does_not_answer_or_fails_its_request()
 {
    let modes = [
        ("does not answer", Fake::set_stalled as fn(&Fake, bool)),
        ("fails its request", Fake::set_times_out),
    ];
    for (mode, set) in modes {
        let fake = Fake::default();
        fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
        let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
        forward.ready().await;
        gone_and_idle(&mut forward, &fake).await;
        tokio::time::sleep(LINGER + Duration::from_secs(1)).await;

        set(&fake, true);
        comes_and_leaves(&mut forward).await;
        rests(&forward).await;
        tokio::time::sleep(Duration::from_secs(3600)).await;
        assert_eq!(
            reason(&forward.status.borrow().state),
            ErrorCode::ForwardClusterUnanswered,
            "a cluster that {mode}: it rests saying why it could not reach the pod"
        );

        set(&fake, false);
        fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
        wakes_and_serves(&mut forward, b"again").await;
    }
}

async fn probing_with_a_connection_open(forward: &mut Harness) -> (DuplexStream, Served, Served) {
    forward.ready().await;
    let mut held = forward.client();
    held.write_all(b"x").await.unwrap();
    let held_pod = forward.next().await;
    forward.pods.refuse("web-1", 500);
    let mut failing = forward.client();
    forward.state("the forward waits", is_reconnecting).await;
    let mut left = Vec::new();
    within("its connection closes", failing.read_to_end(&mut left))
        .await
        .unwrap();
    forward.pods.allow("web-1");
    let probe = forward.next().await;
    (held, held_pod, probe)
}

#[tokio::test(start_paused = true)]
async fn a_probe_that_fails_after_the_last_connection_closed_is_not_followed_by_another() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    let (held, held_pod, probe) = probing_with_a_connection_open(&mut forward).await;

    drop((held, held_pod));
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    forward.pods.refuse("web-1", 500);
    probe
        .error
        .send("error forwarding port 8080: connection refused".to_owned())
        .unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    rests(&forward).await;
    assert!(is_reconnecting(&forward.status.borrow().state));

    forward.pods.allow("web-1");
    wakes_and_serves(&mut forward, b"hello").await;
}

#[tokio::test(start_paused = true)]
async fn a_probe_that_is_lost_after_the_last_connection_closed_is_not_followed_by_another() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    let (held, held_pod, _probe) = probing_with_a_connection_open(&mut forward).await;

    drop((held, held_pod));
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    forward.renew.clients().connections().wake();
    tokio::task::yield_now().await;
    rests(&forward).await;
    assert!(is_reconnecting(&forward.status.borrow().state));

    wakes_and_serves(&mut forward, b"hello").await;
}

async fn stays_failed(forward: &mut Harness) {
    let failed = forward.status.borrow().state.clone();
    assert!(is_failed(&failed));
    let seen = Arc::new(Mutex::new(vec![failed.clone()]));
    let watcher = tokio::spawn({
        let (mut status, seen) = (forward.status.clone(), Arc::clone(&seen));
        async move {
            while status.changed().await.is_ok() {
                let state = status.borrow().state.clone();
                seen.lock().unwrap().push(state);
            }
        }
    });
    let tries = forward.pods.connects().len();
    let mut client = forward.client();
    let mut left = Vec::new();
    let began = Instant::now();
    within(
        "the client is closed at once",
        client.read_to_end(&mut left),
    )
    .await
    .unwrap();
    assert_eq!(began.elapsed(), Duration::ZERO, "it closed at once");
    tokio::time::sleep(Duration::from_secs(5)).await;
    watcher.abort();
    assert_eq!(forward.pods.connects().len(), tries, "it reached a pod");
    for resource in ["pods", "services", "endpointslices"] {
        assert_eq!(
            forward.hub.subscribers(resource),
            0,
            "it watches {resource}"
        );
    }
    let seen = seen.lock().unwrap();
    assert!(
        seen.iter().all(|state| *state == failed),
        "it looked again: {seen:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_refusal_for_a_missing_context_is_not_a_gone_target() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    forward.forward.refuse(IpcError::new(
        ErrorCode::ContextNotListed,
        "no source lists the context \"kind-test\"",
    ));
    forward.state("the forward fails", is_failed).await;
    stays_failed(&mut forward).await;
}

#[tokio::test(start_paused = true)]
async fn a_probe_that_finds_no_context_fails_the_forward_without_calling_its_target_gone() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    let mut held = forward.client();
    held.write_all(b"x").await.unwrap();
    let held_pod = forward.next().await;
    fake.put("pods", not_running("web-1"));
    forward.state("the forward waits", is_reconnecting).await;

    fake.set_no_context(true);
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let failed = forward.state("the probe fails it", is_failed).await;
    let ForwardState::Failed { error } = failed.state else {
        unreachable!("waited for");
    };
    assert_eq!(error.kind, ErrorKind::NotFound);
    fake.set_no_context(false);
    drop((held, held_pod));
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    stays_failed(&mut forward).await;
}

#[tokio::test(start_paused = true)]
async fn a_404_on_the_upgrade_fails_a_person_s_start_and_the_next_connection_looks_again() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.pods.refuse("web-1", 404);
    let failed = forward.state("the forward fails", is_failed).await;
    let ForwardState::Failed { error } = failed.state else {
        unreachable!("waited for");
    };
    assert_eq!(error.kind, ErrorKind::NotFound);

    forward.pods.allow("web-1");
    wakes_and_serves(&mut forward, b"again").await;
}

#[tokio::test(start_paused = true)]
async fn a_client_that_reads_slowly_after_its_fin_still_gets_what_the_pod_sends_after_the_read() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;

    let mut client = forward.client();
    client.write_all(b"request").await.unwrap();
    client.shutdown().await.unwrap();
    let mut pod = forward.next().await;
    assert_eq!(read_exactly(&mut pod.io, 7).await, b"request");
    let answer: Vec<u8> = (0..80 * 1024u32).map(|i| (i % 251) as u8).collect();
    pod.io.write_all(&answer).await.unwrap();

    tokio::time::sleep(Duration::from_secs(3)).await;
    let first = read_exactly(&mut client, 64 * 1024).await;
    assert!(first == answer[..64 * 1024], "the first 64 KiB, in order");
    tokio::time::sleep(Duration::from_millis(500)).await;
    pod.io.write_all(b"tail").await.unwrap();

    let mut rest = Vec::new();
    within("the connection ends", client.read_to_end(&mut rest))
        .await
        .unwrap();
    let mut wanted = answer[64 * 1024..].to_vec();
    wanted.extend_from_slice(b"tail");
    assert_eq!(rest.len(), wanted.len());
    assert!(rest == wanted, "the rest arrived, and the pod's last bytes");
}

#[tokio::test]
async fn a_taken_port_answers_in_use_with_the_next_free_one_which_then_binds() {
    let port = region();
    let _taken = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    let Err(BindError::Busy(why)) = listen(port).await else {
        panic!("a port another listener holds is busy");
    };
    assert_eq!(why, BusyWhy::InUse);

    let free = free_port(port).await.unwrap();
    assert_eq!(free, port + 1);
    let bound = listen(free).await.unwrap();
    assert_eq!(port_of(&bound), free);
}

#[tokio::test]
async fn both_loopbacks_bind_one_port_and_a_port_held_on_either_is_busy() {
    let v6_here = std::net::TcpListener::bind(("::1", 0)).is_ok();
    let listeners = listeners().await;
    let port = port_of(&listeners);
    assert_eq!(listeners.v6.is_some(), v6_here);
    if let Some(v6) = &listeners.v6 {
        assert_eq!(v6.local_addr().unwrap().port(), port);
        assert_eq!(listeners.addresses(), ["127.0.0.1", "::1"]);
        assert!(
            TcpStream::connect((Ipv6Addr::LOCALHOST, port))
                .await
                .is_ok()
        );
    }
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_ok());

    if v6_here {
        let held = std::net::TcpListener::bind(("::1", 0)).unwrap();
        let on_v6 = held.local_addr().unwrap().port();
        assert!(
            matches!(listen(on_v6).await, Err(BindError::Busy(BusyWhy::InUse))),
            "a port held on ::1 alone is busy"
        );
        assert!(free_port(on_v6 - 1).await.unwrap() > on_v6, "and not free");
    }
}

fn held_on_wildcards() -> Vec<(u16, std::net::TcpListener)> {
    let mut held = Vec::new();
    for wildcard in ["0.0.0.0", "::"] {
        let port = region();
        if let Ok(listener) = std::net::TcpListener::bind((wildcard, port)) {
            assert!(
                std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok(),
                "the listener on {wildcard} answers on 127.0.0.1"
            );
            held.push((port, listener));
        }
    }
    assert!(!held.is_empty(), "this machine has an IPv4 wildcard");
    held
}

#[tokio::test]
async fn a_port_held_on_a_wildcard_address_is_busy_and_not_offered_as_free() {
    let held = held_on_wildcards();
    for (port, _listener) in &held {
        assert!(
            matches!(listen(*port).await, Err(BindError::Busy(BusyWhy::InUse))),
            "port {port} is held on a wildcard"
        );
        let free = free_port(port - 1).await.unwrap();
        assert_ne!(free, *port);
        assert!(free > *port);
    }
}

#[tokio::test]
async fn a_port_binds_again_straight_after_a_forward_that_served_connections_closed_it() {
    let mut loopbacks = vec![std::net::IpAddr::from(Ipv4Addr::LOCALHOST)];
    if std::net::TcpListener::bind(("::1", 0)).is_ok() {
        loopbacks.push(Ipv6Addr::LOCALHOST.into());
    }
    let listeners = listeners().await;
    let port = port_of(&listeners);
    let (sender, mut sockets) = mpsc::channel(256);
    let accepting = listeners.accept(&sender);
    let mut open = Vec::new();
    for (round, address) in loopbacks.iter().enumerate() {
        let mut client = TcpStream::connect((*address, port)).await.unwrap();
        let mut served = within("an accepted socket", sockets.recv()).await.unwrap();
        served.write_all(b"done").await.unwrap();
        served.shutdown().await.unwrap();
        drop(served);
        let mut answer = Vec::new();
        client.read_to_end(&mut answer).await.unwrap();
        assert_eq!(answer, b"done", "round {round}");
        drop(client);
        let held = TcpStream::connect((*address, port)).await.unwrap();
        open.push((
            held,
            within("an accepted socket", sockets.recv()).await.unwrap(),
        ));
    }

    drop(accepting);
    let again = listen(port)
        .await
        .unwrap_or_else(|error| panic!("port {port} binds again at once: {error:?}"));
    assert_eq!(port_of(&again), port);
    assert_eq!(again.addresses().len(), loopbacks.len());
}

#[tokio::test]
async fn a_listener_accepts_no_more_than_its_channel_holds_until_the_forward_takes_one() {
    let listeners = listeners().await;
    let port = port_of(&listeners);
    let (sender, mut sockets) = mpsc::channel(1);
    let _accepting = listeners.accept(&sender);
    let mut clients = Vec::new();
    for _ in 0..4 {
        clients.push(
            TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .unwrap(),
        );
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(sockets.len(), 1);

    for _ in 0..4 {
        within("an accepted socket", sockets.recv()).await.unwrap();
    }
}

#[tokio::test]
async fn a_dropped_forward_has_closed_its_port_when_the_drop_returns() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let (hub, _clients) = fake.hub(Budgets::default());
    let (pods, _served) = Pods::new();
    let listeners = listeners().await;
    let port = port_of(&listeners);
    let (sender, sockets) = mpsc::channel(256);
    let accepting = listeners.accept(&sender);
    let forward = Forward::spawn_with(
        hub,
        pod_target("web-1"),
        (sender, sockets),
        Some(accepting),
        Begin::Started,
        Arc::new(pods),
    );
    tokio::task::yield_now().await;

    drop(forward);
    assert!(
        std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok(),
        "the port is free as the forward is dropped"
    );
}

#[tokio::test]
async fn a_client_of_either_loopback_is_served_by_the_pod() {
    let v6_here = std::net::TcpListener::bind(("::1", 0)).is_ok();
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let (hub, _clients) = fake.hub(Budgets::default());
    let (pods, mut served) = Pods::new();
    let listeners = listeners().await;
    let port = port_of(&listeners);
    let (sender, sockets) = mpsc::channel(256);
    let accepting = listeners.accept(&sender);
    let forward = Forward::spawn_with(
        hub,
        pod_target("web-1"),
        (sender, sockets),
        Some(accepting),
        Begin::Started,
        Arc::new(pods),
    );
    let mut status = forward.status();
    within(
        "the forward is ready",
        status.wait_for(|status| status.state == ForwardState::Ready),
    )
    .await
    .unwrap();
    while served.try_recv().is_ok() {}

    let mut addresses = vec![std::net::IpAddr::from(Ipv4Addr::LOCALHOST)];
    if v6_here {
        addresses.push(Ipv6Addr::LOCALHOST.into());
    }
    for address in addresses {
        let mut client = TcpStream::connect((address, port)).await.unwrap();
        client.write_all(b"ping").await.unwrap();
        let mut pod = within("a stream to the pod", served.recv()).await.unwrap();
        assert_eq!(read_exactly(&mut pod.io, 4).await, b"ping");
        pod.io.write_all(b"pong").await.unwrap();
        assert_eq!(read_exactly(&mut client, 4).await, b"pong");
    }
}

#[tokio::test]
async fn a_privileged_port_is_not_permitted() {
    if is_root() {
        return;
    }
    let Err(BindError::Busy(why)) = listen(1).await else {
        panic!("port 1 is not for this process");
    };
    assert_eq!(why, BusyWhy::NotPermitted);
    assert!(free_port(1).await.unwrap() >= 1024);
}

fn is_root() -> bool {
    // SAFETY: `geteuid` reads the process's own identity.
    unsafe { libc::geteuid() == 0 }
}

#[tokio::test(start_paused = true)]
async fn a_probe_in_its_window_when_the_last_connection_closes_still_proves_the_forward() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    let (held, held_pod, _probe) = probing_with_a_connection_open(&mut forward).await;

    drop((held, held_pod));
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    tokio::task::yield_now().await;
    assert_eq!(forward.hub.subscribers("pods"), 0, "nobody uses it");
    let status = forward
        .state("the probe proves it", |state| *state == ForwardState::Ready)
        .await;
    assert_eq!(status.state, ForwardState::Ready);
    rests(&forward).await;
}

#[tokio::test(start_paused = true)]
async fn a_restored_forward_s_first_connection_proves_it_without_saying_starting_and_waits_on_what_passes()
 {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), true, Budgets::default());
    forward.pods.refuse("web-1", 500);
    let seen = states(&forward);
    let mut client = forward.client();
    client.write_all(b"hello").await.unwrap();
    let status = forward.state("the forward says why", is_reconnecting).await;
    assert_eq!(reason(&status.state), ErrorCode::ServerUnavailable);
    forward.pods.allow("web-1");
    wakes_and_serves(&mut forward, b"again").await;
    let seen = seen.lock().unwrap();
    assert!(!seen.contains(&ForwardState::Starting), "{seen:?}");
    assert!(!seen.iter().any(is_failed), "{seen:?}");
}

#[tokio::test(start_paused = true)]
async fn a_404_for_one_pod_behind_a_service_moves_the_forward_to_another_and_ends_no_connection() {
    let fake = Fake::default();
    two_pods(&fake);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    let mut held = forward.client();
    held.write_all(b"x").await.unwrap();
    let mut held_pod = forward.next().await;
    assert_eq!(held_pod.pod, "web-a");

    forward.pods.refuse("web-a", 404);
    let _refused = forward.client();
    forward
        .until("the forward moves to web-b", |status| {
            status.state == ForwardState::Ready && status.pod.as_deref() == Some("web-b")
        })
        .await;
    held_pod.io.write_all(b"still").await.unwrap();
    assert_eq!(read_exactly(&mut held, 5).await, b"still");
}

async fn proven_when_its_space_connects(forward: &mut Harness) {
    stays_failed(forward).await;
    let seen = states(forward);
    let tries = forward.pods.connects().len();
    forward.forward.connected();
    forward.ready().await;
    assert_eq!(forward.pods.connects().len(), tries + 1, "its own stream");
    let seen = seen.lock().unwrap();
    assert!(!seen.contains(&ForwardState::Starting), "{seen:?}");
}

#[tokio::test(start_paused = true)]
async fn a_rejected_credential_fails_a_forward_until_its_space_connects() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    let mut held = forward.client();
    held.write_all(b"x").await.unwrap();
    let held_pod = forward.next().await;
    fake.set_unauthorized(true);
    fake.end_watches();
    let failed = forward.state("the watch fails it", is_failed).await;
    let ForwardState::Failed { error } = failed.state else {
        unreachable!("waited for");
    };
    assert_eq!(error.kind, ErrorKind::Unauthorized);
    fake.set_unauthorized(false);
    drop((held, held_pod));
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    tokio::task::yield_now().await;
    proven_when_its_space_connects(&mut forward).await;

    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    forward.pods.refuse("web-1", 401);
    let mut client = forward.client();
    let failed = forward.state("the upgrade fails it", is_failed).await;
    let ForwardState::Failed { error } = failed.state else {
        unreachable!("waited for");
    };
    assert_eq!(error.kind, ErrorKind::Unauthorized);
    let mut left = Vec::new();
    within("its connection closes", client.read_to_end(&mut left))
        .await
        .unwrap();
    forward.pods.allow("web-1");
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    tokio::task::yield_now().await;
    proven_when_its_space_connects(&mut forward).await;
}

#[tokio::test(start_paused = true)]
async fn a_plugin_that_timed_out_or_panicked_on_the_upgrade_passes_and_one_that_failed_fails_a_forward()
 {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;

    let ran_out = [
        RunError::Timeout {
            command: "aws".to_owned(),
            after: Duration::from_secs(120),
        },
        RunError::Panicked("aws".to_owned()),
    ];
    for run in ran_out {
        forward.pods.fail_the_plugin("web-1", run);
        let mut client = forward.client();
        forward.state("the forward waits", is_reconnecting).await;
        let mut left = Vec::new();
        within("its connection closes", client.read_to_end(&mut left))
            .await
            .unwrap();
        forward.pods.allow("web-1");
        wakes_and_serves(&mut forward, b"again").await;
    }

    let exit = RunError::Exit {
        command: "aws".to_owned(),
        status: "exit status: 1".to_owned(),
    };
    forward.pods.fail_the_plugin("web-1", exit);
    let mut client = forward.client();
    let failed = forward
        .state("the plugin's failure fails it", is_failed)
        .await;
    let ForwardState::Failed { error } = failed.state else {
        unreachable!("waited for");
    };
    assert_eq!(error.code, ErrorCode::CredentialsPluginFailed);
    let mut left = Vec::new();
    within("its connection closes", client.read_to_end(&mut left))
        .await
        .unwrap();
    forward.pods.allow("web-1");
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    tokio::task::yield_now().await;
    proven_when_its_space_connects(&mut forward).await;
}

#[tokio::test(start_paused = true)]
async fn a_plugin_not_trusted_yet_fails_a_forward_until_its_space_connects() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    fake.set_untrusted(true);
    let mut forward = start(&fake, pod_target("web-1"), true, Budgets::default());
    forward.forward.connected();
    let failed = forward.state("its space's proof fails it", is_failed).await;
    let ForwardState::Failed { error } = failed.state else {
        unreachable!("waited for");
    };
    assert_eq!(error.code, ErrorCode::CredentialsUntrusted);
    fake.set_untrusted(false);
    proven_when_its_space_connects(&mut forward).await;
}

#[tokio::test(start_paused = true)]
async fn a_forward_failed_for_a_plugin_not_trusted_proves_at_once_when_it_is_trusted() {
    for lift in [Forward::connected, Forward::signed_in] {
        let fake = Fake::default();
        fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
        fake.set_untrusted(true);
        let mut forward = start(&fake, pod_target("web-1"), true, Budgets::default());
        forward.forward.connected();
        forward.state("its space's proof fails it", is_failed).await;

        fake.set_untrusted(false);
        lift(&forward.forward);
        forward.ready().await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_forward_whose_target_s_page_is_open_is_proven_as_any_other() {
    let opened = async |fake: &Fake, restored: bool| {
        two_pods(fake);
        fake.set_delay(Duration::from_millis(50));
        let forward = start(fake, service_target(), restored, Budgets::default());
        let namespace = Some(NAMESPACE.to_owned());
        let mut page = forward
            .hub
            .object("kind-test", SERVICES.resource(), namespace, "web")
            .unwrap();
        shows(&mut page, |state| *state == ViewState::Ready).await;
        (forward, page)
    };
    for lift in [Forward::connected, Forward::signed_in] {
        let fake = Fake::default();
        let (mut forward, mut page) = opened(&fake, false).await;
        forward.ready().await;
        tokio::time::sleep(LINGER + Duration::from_secs(1)).await;
        fake.set_unauthorized(true);
        fake.end_watches();
        shows(&mut page, |state| state.refusal().is_some()).await;
        let client = forward.client();
        forward.state("the forward fails", is_failed).await;
        drop(client);
        forward
            .until("it has no connections", |status| status.connections == 0)
            .await;
        tokio::time::sleep(LINGER + Duration::from_secs(1)).await;

        fake.set_unauthorized(false);
        lift(&forward.forward);
        forward.ready().await;
    }

    let fake = Fake::default();
    let (mut forward, _page) = opened(&fake, true).await;
    forward.renew.replace();
    forward.forward.connected();
    forward.ready().await;
}

async fn shows(page: &mut Subscription<Object>, wanted: impl Fn(&ViewState) -> bool) {
    within("the page", async {
        while !wanted(&page.state()) {
            page.changed().await;
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_gate_s_refusal_of_the_upgrade_fails_a_forward_that_worked() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    let mut held = forward.client();
    held.write_all(b"x").await.unwrap();
    let held_pod = forward.next().await;

    forward.pods.block("web-1");
    let _refused = forward.client();
    let failed = forward.state("the gate fails it", is_failed).await;
    let ForwardState::Failed { error } = failed.state else {
        unreachable!("waited for");
    };
    assert_eq!(error.kind, ErrorKind::Permissions);
    assert!(error.blocked.is_some());
    drop((held, held_pod));
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    tokio::task::yield_now().await;
    stays_failed(&mut forward).await;
}

#[tokio::test(start_paused = true)]
async fn a_person_s_start_fails_on_a_hub_error_that_passes() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    fake.set_clients_fail(true);
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    let status = forward.state("the start fails", is_failed).await;
    assert_eq!(
        status.state,
        ForwardState::Failed {
            error: IpcError::new(
                ErrorCode::ConnectOther,
                "the context's clients could not be made"
            )
        }
    );

    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    fake.forbid("pods", true);
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    let status = forward.state("the start fails", is_failed).await;
    let ForwardState::Failed { error } = status.state else {
        unreachable!("waited for");
    };
    assert_eq!(error.kind, ErrorKind::Forbidden);
}

#[tokio::test(start_paused = true)]
async fn a_service_that_is_gone_is_gone_whatever_its_endpoint_slices_say() {
    let fake = Fake::default();
    fake.forbid("endpointslices", true);
    let (hub, renew) = fake.renewing(Budgets::default());
    let mut slices = hub
        .selected(
            "kind-test",
            twigo_kinds::Resource {
                group: "discovery.k8s.io".to_owned(),
                version: "v1".to_owned(),
                resource: "endpointslices".to_owned(),
                namespaced: true,
            },
            Some(NAMESPACE.to_owned()),
            Selectors::default(),
        )
        .unwrap();
    within("the slices are refused", async {
        while !matches!(slices.state(), twigo_ipc::ViewState::Forbidden { .. }) {
            slices.changed().await;
        }
    })
    .await;

    let mut forward = start_on((hub, renew), Pods::new(), service_target(), false);
    let status = forward.state("the start fails", is_failed).await;
    assert_eq!(
        status.state,
        ForwardState::Failed {
            error: IpcError::new(ErrorCode::TargetGone, "Service web is gone")
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_person_s_start_goes_to_another_pod_when_the_one_behind_a_service_answers_404_and_avoids_it_for_the_backoff_s_longest_time()
 {
    let fake = Fake::default();
    two_pods(&fake);
    let pods = Pods::new();
    pods.0.refuse("web-a", 404);
    let began = Instant::now();
    let mut forward = start_on(
        fake.renewing(Budgets::default()),
        pods,
        service_target(),
        false,
    );
    let seen = states(&forward);
    let status = forward.ready().await;
    assert_eq!(status.pod.as_deref(), Some("web-b"));
    assert_eq!(forward.pods.connects(), ["web-a", "web-b"]);
    assert!(!seen.lock().unwrap().iter().any(is_failed));
    forward.pods.allow("web-a");

    let mut held = forward.client();
    held.write_all(b"x").await.unwrap();
    assert_eq!(forward.next().await.pod, "web-b");
    forward.pods.refuse("web-b", 500);
    while began.elapsed() < Duration::from_secs(28) {
        let _client = forward.client();
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    let connects = forward.pods.connects();
    assert!(!connects[2..].contains(&"web-a".to_owned()), "{connects:?}");
    tokio::time::sleep_until(began + Duration::from_secs(30)).await;
    let _client = forward.client();
    let served = forward.next().await;
    assert_eq!(served.pod, "web-a");
}

#[tokio::test(start_paused = true)]
async fn the_space_s_proof_goes_to_another_pod_when_the_one_behind_a_service_answers_404() {
    let fake = Fake::default();
    two_pods(&fake);
    let mut forward = start(&fake, service_target(), true, Budgets::default());
    forward.pods.refuse("web-a", 404);
    forward.forward.connected();
    let status = forward.ready().await;
    assert_eq!(status.pod.as_deref(), Some("web-b"));
}

#[tokio::test(start_paused = true)]
async fn a_person_s_start_whose_only_pod_behind_a_service_answers_404_fails_after_the_wait() {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true)]);
    let pods = Pods::new();
    pods.0.refuse("web-a", 404);
    let mut forward = start_on(
        fake.renewing(Budgets::default()),
        pods,
        service_target(),
        false,
    );
    let began = Instant::now();
    let status = forward.state("the start fails", is_failed).await;
    assert_eq!(began.elapsed(), Duration::from_secs(20));
    assert!(
        matches!(&status.state, ForwardState::Failed { error } if error.code == ErrorCode::ServerNotFound),
        "{:?}",
        status.state
    );
    assert_eq!(
        said(&status),
        Some("the upgrade to web-a was refused with 404")
    );
    assert_eq!(
        forward.pods.connects(),
        ["web-a"],
        "it never went back to it"
    );
}

#[tokio::test(start_paused = true)]
async fn the_space_connecting_during_a_restored_forward_s_first_proof_makes_that_proof_its_own() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    fake.set_delay(Duration::from_secs(5));
    let mut forward = start(&fake, pod_target("web-1"), true, Budgets::default());
    let seen = states(&forward);
    let client = forward.client();
    forward
        .until("it has a connection", |status| status.connections == 1)
        .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    forward.forward.connected();
    drop(client);
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    assert_eq!(forward.status.borrow().state, ForwardState::Restored);

    forward.ready().await;
    assert_eq!(
        *seen.lock().unwrap(),
        [ForwardState::Restored, ForwardState::Ready]
    );
}

#[tokio::test(start_paused = true)]
async fn a_failed_forward_takes_no_state_from_a_connection_that_reported_as_it_failed() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let budgets = Budgets {
        sessions: 1,
        ..Budgets::default()
    };
    let mut forward = start(&fake, pod_target("web-1"), false, budgets);
    forward.ready().await;
    let mut first = forward.client();
    first.write_all(b"x").await.unwrap();
    let held = forward.next().await;
    let _second = forward.client();
    forward
        .until("the second waits for a place", |status| status.queued == 1)
        .await;
    forward.pods.refuse("web-1", 404);
    let refusal = IpcError::new(ErrorCode::PolicyBlocked, "the context is read-only");
    let refuses = tokio::spawn({
        let (mut status, control) = (forward.status.clone(), forward.forward.control.clone());
        let refusal = refusal.clone();
        async move {
            status
                .wait_for(|status| status.connections < 2)
                .await
                .unwrap();
            control.send(super::Control::Refuse(refusal)).unwrap();
        }
    });
    tokio::task::yield_now().await;
    drop(held);
    refuses.await.unwrap();
    forward
        .until("it has no connections", |status| status.connections == 0)
        .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let status = forward.status.borrow().clone();
    assert_eq!(status.state, ForwardState::Failed { error: refusal });
    assert_eq!(
        status.failure,
        Some(IpcError::new(ErrorCode::TargetGone, "Pod web-1 is gone")),
        "the failure follows its own rule"
    );
}

#[tokio::test(start_paused = true)]
async fn a_connection_s_bytes_prove_a_forward_whose_proof_ended_with_its_last_connection_when_its_space_connecting_is_read_before_the_report()
 {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    let mut held = forward.client();
    held.write_all(b"x").await.unwrap();
    let mut held_pod = forward.next().await;
    forward.pods.refuse("web-1", 500);
    let mut failing = forward.client();
    forward.state("the forward waits", is_reconnecting).await;
    let mut left = Vec::new();
    within("its connection closes", failing.read_to_end(&mut left))
        .await
        .unwrap();

    held_pod.io.write_all(b"late").await.unwrap();
    drop(held_pod.io);
    forward.forward.connected();
    let mut got = Vec::new();
    within("the connection ends", held.read_to_end(&mut got))
        .await
        .unwrap();
    assert_eq!(got, b"late");
    forward
        .state("the bytes prove it", |state| *state == ForwardState::Ready)
        .await;
}

const LEFT_A: &str = "the upgrade to web-a was refused with 404";

#[tokio::test(start_paused = true)]
async fn a_404_for_the_only_pod_behind_a_service_avoids_it_for_the_backoff_s_longest_time_and_a_connection_waits_for_it()
 {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true)]);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    forward.pods.refuse("web-a", 404);
    let refused = Instant::now();
    comes_and_leaves(&mut forward).await;
    let status = forward.status.borrow().clone();
    assert_eq!(reason(&status.state), ErrorCode::ServerNotFound);
    assert_eq!(said(&status), Some(LEFT_A));

    forward.pods.allow("web-a");
    tokio::time::sleep_until(refused + Duration::from_secs(15)).await;
    let tries = forward.pods.connects().len();
    let mut client = forward.client();
    client.write_all(b"hello").await.unwrap();
    reaches_the_pod(&mut forward, b"hello").await;
    assert_eq!(
        refused.elapsed(),
        Duration::from_secs(30),
        "it waited for the pod, not for the end of its own wait"
    );
    let connects = forward.pods.connects();
    assert!(
        connects[tries..].iter().all(|pod| pod == "web-a"),
        "{connects:?}"
    );
    forward
        .state("the forward is ready", |state| {
            *state == ForwardState::Ready
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_forward_whose_only_pod_keeps_answering_404_tries_it_once_per_avoidance_while_a_connection_is_open()
 {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true)]);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    let mut held = forward.client();
    held.write_all(b"x").await.unwrap();
    let _held_pod = forward.next().await;
    forward.pods.refuse("web-a", 404);
    let tries = forward.pods.connects().len();
    let _refused = forward.client();
    forward.state("the forward waits", is_reconnecting).await;
    tokio::time::sleep(Duration::from_secs(301)).await;
    let tried = forward.pods.connects().len() - tries;
    assert!(
        (10..=12).contains(&tried),
        "the connection's try, then one each 30 s: {tried}"
    );
    assert_eq!(
        reason(&forward.status.borrow().state),
        ErrorCode::ServerNotFound
    );
}

#[tokio::test(start_paused = true)]
async fn a_person_s_resume_forgets_the_pods_a_failed_forward_avoided() {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true)]);
    let pods = Pods::new();
    pods.0.refuse("web-a", 404);
    let mut forward = start_on(
        fake.renewing(Budgets::default()),
        pods,
        service_target(),
        false,
    );
    forward.state("the start fails", is_failed).await;
    forward.pods.allow("web-a");
    let resumed = Instant::now();
    forward.forward.restart();
    forward.ready().await;
    assert!(
        resumed.elapsed() < Duration::from_secs(1),
        "it went to the pod at once: {:?}",
        resumed.elapsed()
    );
    assert_eq!(forward.pods.connects(), ["web-a", "web-a"]);
}

#[tokio::test(start_paused = true)]
async fn a_person_s_resume_forgets_the_pods_a_reconnecting_forward_avoided_and_leaves_its_state() {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true)]);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    forward.pods.refuse("web-a", 404);
    comes_and_leaves(&mut forward).await;
    forward.pods.allow("web-a");
    let seen = states(&forward);

    forward.forward.restart();
    forward.forward.handled().await;
    assert!(is_reconnecting(&forward.status.borrow().state));
    let resumed = Instant::now();
    wakes_and_serves(&mut forward, b"again").await;
    assert!(
        resumed.elapsed() < Duration::from_secs(1),
        "the next connection went to the pod at once: {:?}",
        resumed.elapsed()
    );
    let seen = seen.lock().unwrap();
    assert!(!seen.contains(&ForwardState::Starting), "{seen:?}");
}

#[tokio::test(start_paused = true)]
async fn a_connection_s_404_for_one_pod_behind_a_service_leaves_the_forward_ready_on_another() {
    let fake = Fake::default();
    two_pods(&fake);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    let status = forward.ready().await;
    assert_eq!(status.pod.as_deref(), Some("web-a"));
    let seen = states(&forward);
    forward.pods.refuse("web-a", 404);
    let mut client = forward.client();
    client.write_all(b"x").await.unwrap();
    assert_eq!(forward.next().await.pod, "web-b", "the connection goes on");
    let status = forward.status.borrow().clone();
    assert_eq!(said(&status), Some(LEFT_A));
    assert_eq!(status.pod.as_deref(), Some("web-b"));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(forward.status.borrow().state, ForwardState::Ready);
    assert_eq!(*seen.lock().unwrap(), [ForwardState::Ready]);

    let mut next = forward.client();
    next.write_all(b"x").await.unwrap();
    assert_eq!(forward.next().await.pod, "web-b");
}

#[tokio::test(start_paused = true)]
async fn a_pod_avoided_for_a_404_is_forgotten_once_it_is_no_candidate() {
    let fake = Fake::default();
    two_pods(&fake);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    forward.pods.refuse("web-a", 404);
    let _refused = forward.client();
    forward
        .until("web-b is the pod", |status| {
            status.pod.as_deref() == Some("web-b")
        })
        .await;
    let mut held = forward.client();
    held.write_all(b"x").await.unwrap();
    let held_pod = forward.next().await;
    assert_eq!(held_pod.pod, "web-b");
    forward.pods.allow("web-a");
    let seen = states(&forward);

    behind_web(&fake, &[("web-b", true)]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    behind_web(&fake, &[("web-a", true)]);
    forward
        .until("web-a is the pod", |status| {
            status.pod.as_deref() == Some("web-a")
        })
        .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(*seen.lock().unwrap(), [ForwardState::Ready]);
}

#[tokio::test(start_paused = true)]
async fn the_space_connecting_and_a_sign_in_do_not_look_at_a_gone_target_again() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    gone_and_idle(&mut forward, &fake).await;
    let failed = forward.status.borrow().state.clone();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let tries = forward.pods.connects().len();

    forward.forward.connected();
    forward.forward.signed_in();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(forward.status.borrow().state, failed);
    assert_eq!(forward.pods.connects().len(), tries);
    assert_eq!(forward.hub.subscribers("pods"), 0);

    wakes_and_serves(&mut forward, b"again").await;
}

#[tokio::test(start_paused = true)]
async fn a_connection_s_first_bytes_in_flight_across_a_refusal_and_its_lifting_leave_the_forward_restored()
 {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = start(&fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    let mut client = forward.client();
    client.write_all(b"x").await.unwrap();
    let mut pod = forward.next().await;
    pod.io.write_all(b"y").await.unwrap();
    forward.forward.refuse(IpcError::new(
        ErrorCode::PolicyBlocked,
        "the context is read-only",
    ));
    forward.forward.allow();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(forward.status.borrow().state, ForwardState::Restored);
}

fn workload_pods_refused(fake: &Fake) -> (Hub, Renew) {
    fake.forbid("pods", true);
    let (hub, renew) = fake.renewing(Budgets::default());
    (hub, renew)
}

#[tokio::test(start_paused = true)]
async fn a_deleted_deployment_whose_pods_are_refused_is_gone() {
    let fake = Fake::default();
    let (hub, renew) = workload_pods_refused(&fake);
    let mut pods = hub
        .selected(
            "kind-test",
            gvr_resource("pods"),
            Some(NAMESPACE.to_owned()),
            Selectors::default(),
        )
        .unwrap();
    within("the pods are refused", async {
        while !matches!(pods.state(), twigo_ipc::ViewState::Forbidden { .. }) {
            pods.changed().await;
        }
    })
    .await;

    let target = config("apps", "deployments", "api", 8080, None);
    let mut forward = start_on((hub, renew), Pods::new(), target, false);
    let status = forward.state("the start fails", is_failed).await;
    assert_eq!(
        status.state,
        ForwardState::Failed {
            error: IpcError::new(ErrorCode::TargetGone, "Deployment api is gone")
        }
    );
}

#[tokio::test(start_paused = true)]
async fn an_existing_deployment_whose_pods_are_refused_says_so() {
    let fake = Fake::default();
    deployment(&fake);
    workload_pods_refused(&fake);
    let Known::Refused(error) =
        seen(&fake, &config("apps", "deployments", "api", 8080, None)).await
    else {
        panic!("its pods are refused");
    };
    assert_eq!(error.code, ErrorCode::ServerForbidden);
}

async fn failed_for_its_credential(fake: &Fake) -> Harness {
    let mut forward = start(fake, pod_target("web-1"), false, Budgets::default());
    forward.ready().await;
    forward.pods.refuse("web-1", 401);
    comes_and_leaves(&mut forward).await;
    let failed = forward.state("the upgrade fails it", is_failed).await;
    let ForwardState::Failed { error } = failed.state else {
        unreachable!("waited for");
    };
    assert_eq!(error.kind, ErrorKind::Unauthorized);
    tokio::task::yield_now().await;
    forward
}

#[tokio::test(start_paused = true)]
async fn a_sign_in_proves_a_forward_failed_for_its_credential_once_and_touches_no_other() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = failed_for_its_credential(&fake).await;
    let tries = forward.pods.connects().len();
    forward.forward.signed_in();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        forward.pods.connects().len(),
        tries + 1,
        "one proof, which the 401 fails again"
    );
    assert!(is_failed(&forward.status.borrow().state));
    rests(&forward).await;

    forward.pods.allow("web-1");
    let seen = states(&forward);
    forward.forward.signed_in();
    forward.ready().await;
    assert!(!seen.lock().unwrap().contains(&ForwardState::Starting));

    let restored = start(&fake, pod_target("web-1"), true, Budgets::default());
    restored.forward.signed_in();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(restored.status.borrow().state, ForwardState::Restored);
    assert!(restored.pods.connects().is_empty());
    assert_eq!(restored.hub.subscribers("pods"), 0);

    let mut refused = start(&fake, pod_target("web-1"), true, Budgets::default());
    refused.forward.refuse(IpcError::new(
        ErrorCode::PolicyBlocked,
        "the context is read-only",
    ));
    refused.state("the forward fails", is_failed).await;
    refused.forward.signed_in();
    stays_failed(&mut refused).await;
}

#[tokio::test(start_paused = true)]
async fn a_forward_restored_under_a_refusal_is_failed_from_its_first_instant_and_closes_what_it_accepts()
 {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let (hub, _renew) = fake.renewing(Budgets::default());
    let (pods, _served) = Pods::new();
    let refusal = IpcError::new(ErrorCode::PolicyBlocked, "the context is read-only");
    let (sockets, accepted) = mpsc::channel::<Socket>(256);
    let (client, socket) = tokio::io::duplex(64 * 1024);
    sockets.try_send(Box::new(socket)).unwrap();
    let forward = Forward::spawn_with(
        hub.clone(),
        pod_target("web-1"),
        (sockets, accepted),
        None,
        Begin::Refused(refusal.clone()),
        Arc::new(pods.clone()),
    );
    assert_eq!(
        forward.status().borrow().state,
        ForwardState::Failed {
            error: refusal.clone()
        }
    );
    let mut client = client;
    let mut left = Vec::new();
    within("the client is closed", client.read_to_end(&mut left))
        .await
        .unwrap();
    assert!(pods.connects().is_empty());

    forward.connected();
    forward.signed_in();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        forward.status().borrow().state,
        ForwardState::Failed {
            error: refusal.clone()
        }
    );
    assert_eq!(hub.subscribers("pods"), 0);
    assert!(pods.connects().is_empty());

    forward.allow();
    let mut status = forward.status();
    within(
        "the lifted refusal makes it wait",
        status.wait_for(|status| status.state == ForwardState::Restored),
    )
    .await
    .unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_resume_wakes_a_connection_that_waits_for_the_pod_it_avoided() {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true)]);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    forward.pods.refuse("web-a", 404);
    comes_and_leaves(&mut forward).await;
    forward.pods.allow("web-a");
    let mut waiting = forward.client();
    waiting.write_all(b"wait").await.unwrap();
    forward
        .until("it waits", |status| status.connections == 1)
        .await;

    let resumed = Instant::now();
    forward.forward.restart();
    reaches_the_pod(&mut forward, b"wait").await;
    assert!(
        resumed.elapsed() < Duration::from_secs(1),
        "{:?}",
        resumed.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn a_pod_that_serves_wakes_a_connection_that_waits_for_it() {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true)]);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    let mut held = forward.client();
    held.write_all(b"x").await.unwrap();
    let mut held_pod = forward.next().await;
    forward.pods.refuse("web-a", 404);
    let _refused = forward.client();
    forward.state("the forward waits", is_reconnecting).await;
    forward.pods.allow("web-a");
    let mut waiting = forward.client();
    waiting.write_all(b"wait").await.unwrap();
    forward
        .until("both wait", |status| status.connections == 3)
        .await;

    let served = Instant::now();
    held_pod.io.write_all(b"y").await.unwrap();
    assert_eq!(read_exactly(&mut held, 1).await, b"y");
    reaches_the_pod(&mut forward, b"wait").await;
    assert!(
        served.elapsed() < Duration::from_secs(1),
        "{:?}",
        served.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn a_connection_whose_wait_ends_as_the_pod_it_avoided_comes_back_goes_to_it() {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true)]);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    forward.pods.refuse("web-a", 404);
    let refused = Instant::now();
    let _refused = forward.client();
    forward.state("the forward waits", is_reconnecting).await;
    forward.pods.allow("web-a");

    tokio::time::sleep_until(refused + Duration::from_secs(10)).await;
    let mut client = forward.client();
    client.write_all(b"hello").await.unwrap();
    reaches_the_pod(&mut forward, b"hello").await;
    assert!(refused.elapsed() >= Duration::from_secs(30));
}

#[tokio::test(start_paused = true)]
async fn the_space_s_or_a_sign_in_s_proof_that_ends_reconnecting_on_a_404_lets_its_subscriptions_go()
 {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true)]);
    let mut forward = start(&fake, service_target(), true, Budgets::default());
    forward.pods.refuse("web-a", 404);
    forward.forward.connected();
    let status = forward.state("the proof ends", is_reconnecting).await;
    assert_eq!(reason(&status.state), ErrorCode::ServerNotFound);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(forward.hub.subscribers("endpointslices"), 0);
    assert_eq!(forward.hub.subscribers("services"), 0);

    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    forward.pods.refuse("web-a", 401);
    comes_and_leaves(&mut forward).await;
    forward.state("the upgrade fails it", is_failed).await;
    forward.pods.refuse("web-a", 404);
    forward.forward.signed_in();
    forward.state("the proof ends", is_reconnecting).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(forward.hub.subscribers("endpointslices"), 0);
    assert_eq!(forward.hub.subscribers("services"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_connection_whose_pod_answers_404_goes_on_to_another_and_gives_up_only_at_the_end_of_its_wait()
 {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true), ("web-b", true), ("web-c", true)]);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    let tries = forward.pods.connects().len();
    let seen = states(&forward);
    forward.pods.refuse("web-a", 404);
    forward.pods.refuse("web-b", 404);
    let mut client = forward.client();
    client.write_all(b"hello").await.unwrap();
    reaches_the_pod(&mut forward, b"hello").await;
    assert_eq!(
        forward.pods.connects()[tries..],
        ["web-a", "web-b", "web-c"]
    );
    assert_eq!(forward.status.borrow().pod.as_deref(), Some("web-c"));
    assert_eq!(*seen.lock().unwrap(), [ForwardState::Ready]);

    forward.pods.refuse("web-c", 404);
    let began = Instant::now();
    let mut last = forward.client();
    last.write_all(b"x").await.unwrap();
    let mut left = Vec::new();
    within("its connection closes", last.read_to_end(&mut left))
        .await
        .unwrap();
    assert_eq!(began.elapsed(), Duration::from_secs(20));
    assert!(is_reconnecting(&forward.status.borrow().state));
}

#[tokio::test(start_paused = true)]
async fn a_failure_after_a_404_leaves_the_pod_avoided_until_the_404_s_avoidance_ends() {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true)]);
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    let mut held = forward.client();
    held.write_all(b"x").await.unwrap();
    let held_pod = forward.next().await;
    forward.pods.refuse("web-a", 404);
    let refused = Instant::now();
    let _refused = forward.client();
    forward.state("the forward waits", is_reconnecting).await;
    let tries = forward.pods.connects().len();
    held_pod
        .error
        .send("error forwarding port 8080: connection refused".to_owned())
        .unwrap();
    drop(held_pod.io);
    forward.pods.allow("web-a");

    tokio::time::sleep_until(refused + Duration::from_secs(10)).await;
    let mut client = forward.client();
    client.write_all(b"hello").await.unwrap();
    tokio::time::sleep_until(refused + Duration::from_secs(29)).await;
    assert_eq!(forward.pods.connects().len(), tries, "web-a was tried");
    reaches_the_pod(&mut forward, b"hello").await;
    assert!(refused.elapsed() >= Duration::from_secs(30));
}

#[tokio::test(start_paused = true)]
async fn a_connection_whose_pods_answer_404_slowly_ends_with_the_first_404_after_its_wait() {
    let fake = Fake::default();
    let pods = ["web-a", "web-b", "web-c", "web-d", "web-e"];
    behind_web(&fake, &pods.map(|pod| (pod, true)));
    let mut forward = start(&fake, service_target(), false, Budgets::default());
    forward.ready().await;
    let tries = forward.pods.connects().len();
    for pod in pods {
        forward.pods.refuse(pod, 404);
    }
    forward.pods.answer_refusals_after(Duration::from_secs(9));
    let began = Instant::now();
    let mut client = forward.client();
    client.write_all(b"x").await.unwrap();
    let mut left = Vec::new();
    within("its connection closes", client.read_to_end(&mut left))
        .await
        .unwrap();
    assert_eq!(began.elapsed(), Duration::from_secs(27));
    assert_eq!(
        forward.pods.connects()[tries..],
        ["web-a", "web-b", "web-c"]
    );
    let status = forward
        .until("it says why", |status| {
            said(status) == Some("the upgrade to web-c was refused with 404")
        })
        .await;
    assert_eq!(status.state, ForwardState::Ready);
}

#[tokio::test(start_paused = true)]
async fn a_connection_s_wait_for_a_pod_counts_from_its_start_whatever_its_tries() {
    let fake = Fake::default();
    behind_web(&fake, &[("web-a", true)]);
    let budgets = Budgets {
        sessions: 1,
        ..Budgets::default()
    };
    let mut forward = start(&fake, service_target(), false, budgets);
    forward.ready().await;
    behind_web(&fake, &[("web-a", false)]);
    settle().await;
    let began = Instant::now();
    let mut client = forward.client();
    client.write_all(b"hello").await.unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    forward.pods.refuse("web-a", 404);
    behind_web(&fake, &[("web-a", true)]);
    let mut left = Vec::new();
    within("its connection closes", client.read_to_end(&mut left))
        .await
        .unwrap();
    assert_eq!(began.elapsed(), Duration::from_secs(20));
}

fn listed_pods(pods: &[&str]) -> Known {
    Known::Listed {
        candidates: pods
            .iter()
            .map(|pod| Candidate {
                key: (*pod).into(),
                name: (*pod).into(),
                port: 8080,
            })
            .collect(),
        why: String::new(),
    }
}

#[tokio::test(start_paused = true)]
async fn a_404_s_avoidance_of_the_only_pod_ends_at_its_own_time_whatever_a_failure_asks_meanwhile()
{
    let mut pick = Pick::new();
    pick.set(listed_pods(&["web-a"]));
    let refused = Instant::now();
    pick.left(
        "web-a",
        IpcError::new(ErrorCode::ServerNotFound, LEFT_A),
        refused,
    );
    let waiting = refused + Duration::from_secs(12);
    assert!(
        matches!(pick.choose(waiting), Chosen::None(error) if error.code == ErrorCode::ServerNotFound)
    );
    assert_eq!(pick.back(waiting), Some(refused + Duration::from_secs(30)));

    pick.failed("web-a", refused + Duration::from_millis(29_900));
    let back = refused + Duration::from_secs(30);
    assert!(matches!(pick.choose(back), Chosen::Pod(pod) if &*pod.name == "web-a"));
    assert_eq!(pick.back(back), None);
}

#[tokio::test(start_paused = true)]
async fn a_404_does_not_shorten_the_avoidance_of_a_pod_that_failed_again_and_again() {
    let mut pick = Pick::new();
    pick.set(listed_pods(&["web-a", "web-b"]));
    let now = Instant::now();
    for _ in 0..7 {
        pick.failed("web-a", now);
    }
    pick.left(
        "web-a",
        IpcError::new(ErrorCode::ServerNotFound, LEFT_A),
        now,
    );
    assert!(
        matches!(pick.choose(now + Duration::from_secs(30)), Chosen::Pod(pod) if &*pod.name == "web-b")
    );
}

#[tokio::test(start_paused = true)]
async fn a_sign_in_s_proof_that_meets_what_passes_says_reconnecting_and_rests() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = failed_for_its_credential(&fake).await;
    forward.pods.refuse("web-1", 500);
    forward.forward.signed_in();
    let status = forward.state("the proof ends", is_reconnecting).await;
    assert_eq!(reason(&status.state), ErrorCode::ServerUnavailable);
    rests(&forward).await;
}

#[tokio::test(start_paused = true)]
async fn a_sign_in_while_a_proof_is_under_way_starts_no_second_one() {
    let fake = Fake::default();
    fake.put("pods", pod_json("web-1", true, &[("http", 8080)]));
    let mut forward = failed_for_its_credential(&fake).await;
    forward.pods.allow("web-1");
    let tries = forward.pods.connects().len();
    forward.forward.signed_in();
    let _probe = forward.next().await;
    forward.forward.signed_in();
    forward.ready().await;
    assert_eq!(forward.pods.connects().len(), tries + 1);
}
