//! What a test starts a core with: [`TestCore`], [`Script`], a server for the
//! requests the cache's fake does not answer, and [`Cluster`], the fake as a
//! cluster an agent reads, with [`audited`], which reads the audit log,
//! [`typed`], which reads what an agent's call answered as its type, and the
//! arguments of an agent's `diff` and the apply of its draft, [`update`],
//! [`create`] and [`applying`], with [`proposed`], which reads the drafts the
//! audit log says a person applied, [`drawn`], which writes the lines of a
//! diff, and [`until`] and [`next`], which wait for what a test follows.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, watch};
use twigo_cache::fake::{Fake, Group};
use twigo_env::{ShellEnv, Status};
use twigo_ipc::mcp::{DiffAction, DiffArgs};
use twigo_ipc::{ApplyRequest, ChangedLine, DraftId, DraftOpened, Environment, IpcError, LineMark};
use twigo_keyboard::LayoutWatch;
use twigo_kube::client::{Clients, Pipe};
use twigo_policy::ClusterDigest;

use crate::{Core, Started, Windows};

/// A core whose data, cache and admin's policy live in one directory.
pub struct TestCore {
    dir: PathBuf,
    kubeconfig: Option<String>,
    policy: Option<String>,
    settings: Option<String>,
    marks: Vec<(String, Environment)>,
    serving: Option<crate::connections::Serving>,
    keyboard: Result<LayoutWatch, twigo_keyboard::Error>,
}

impl TestCore {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
            kubeconfig: None,
            policy: None,
            settings: None,
            marks: Vec::new(),
            serving: None,
            keyboard: no_keyboard(),
        }
    }

    /// The one kubeconfig it reads, written to the file `config`.
    pub fn kubeconfig(mut self, text: &str) -> Self {
        self.kubeconfig = Some(text.to_owned());
        self
    }

    /// The admin's policy file.
    pub fn policy(mut self, text: &str) -> Self {
        self.policy = Some(text.to_owned());
        self
    }

    pub fn settings(mut self, text: &str) -> Self {
        self.settings = Some(text.to_owned());
        self
    }

    /// Where the core reads the person's settings files.
    pub fn config_dir(&self) -> PathBuf {
        self.dir.join("settings")
    }

    /// Marks `context` once the catalog lists it, as a person would.
    pub fn mark(mut self, context: &str, environment: Environment) -> Self {
        self.marks.push((context.to_owned(), environment));
        self
    }

    /// The keyboard layout's watch its pages follow, where it has one.
    pub fn keyboard(mut self, watch: LayoutWatch) -> Self {
        self.keyboard = Ok(watch);
        self
    }

    /// Its contexts' clients over `pipe`, in place of the sockets to their
    /// clusters, under every layer of the app's.
    pub fn serving<S, B>(mut self, pipe: Pipe<S>) -> Self
    where
        S: tower::Service<Request<kube::client::Body>, Response = Response<B>>
            + Clone
            + Send
            + Sync
            + 'static,
        S::Future: Send + 'static,
        S::Error: Into<tower::BoxError>,
        B: http_body::Body<Data = Bytes> + Send + 'static,
        B::Error: Into<tower::BoxError>,
    {
        self.serving = Some(Arc::new(move |config, gate, options| {
            Clients::piped(config, gate, options, pipe.clone())
        }));
        self
    }

    /// The core, not started, with what opens its pages.
    pub fn core(&self) -> (Arc<Core>, Windows) {
        if let Some(text) = &self.kubeconfig {
            std::fs::write(self.dir.join("config"), text).expect("the kubeconfig is written");
        }
        if let Some(text) = &self.policy {
            std::fs::write(self.dir.join("policy.json"), text).expect("the policy is written");
        }
        if let Some(text) = &self.settings {
            std::fs::create_dir_all(self.config_dir()).expect("the settings' directory is made");
            std::fs::write(self.config_dir().join("settings.json"), text)
                .expect("the settings are written");
        }
        let (core, windows) = Core::new(
            &self.dir,
            &self.config_dir(),
            &self.dir.join("cache"),
            &self.dir.join("policy.json"),
            self.keyboard.clone(),
        );
        if let Some(serving) = &self.serving {
            core.connections.serve(Arc::clone(serving));
        }
        (core, windows)
    }

    /// The core started with the login shell's environment resolved, its
    /// kubeconfig the only source; marks need [`TestCore::started`].
    pub fn start(self) -> (Started, Windows) {
        assert!(self.marks.is_empty(), "marks wait for the catalog: started");
        let ((core, windows), kubeconfig) = (self.core(), self.kubeconfig_path());
        let (_status, followed) = watch::channel(Status::Resolved(Arc::new(ShellEnv::from_iter(
            std::iter::empty::<(std::ffi::OsString, std::ffi::OsString)>(),
        ))));
        (core.start_for_tests(followed, kubeconfig), windows)
    }

    /// [`TestCore::start`], with its marks set once the catalog lists their
    /// contexts.
    pub async fn started(mut self) -> (Started, Windows) {
        let marks = std::mem::take(&mut self.marks);
        let (core, windows) = self.start();
        if !marks.is_empty() {
            core.catalog.contexts().await;
        }
        for (context, environment) in marks {
            core.policy
                .set_environment(&context, Some(environment))
                .expect("the mark is kept");
        }
        (core, windows)
    }

    fn kubeconfig_path(&self) -> Option<PathBuf> {
        self.kubeconfig.as_ref().map(|_| self.dir.join("config"))
    }
}

/// What a test's core has of the keyboard unless the test gives it a watch.
pub(crate) fn no_keyboard() -> Result<LayoutWatch, twigo_keyboard::Error> {
    Err(twigo_keyboard::Error::Unavailable(
        "a test's core follows no keyboard".to_owned(),
    ))
}

type Answer = dyn Fn(&str, usize) -> (u16, String) + Send + Sync;

/// A server that answers each request by `answer`, given its method, path
/// and query, as `GET /api/v1/pods?limit=500`, and how many times that line
/// came before, discovery's roots as aggregated discovery, and notes each
/// line with its body. A request it holds waits until it is released.
#[derive(Clone)]
pub struct Script(Arc<Inner>);

struct Inner {
    answer: Box<Answer>,
    holds: Box<dyn Fn(&str) -> bool + Send + Sync>,
    release: Notify,
    seen: Mutex<Vec<(String, String)>>,
}

impl Script {
    pub fn new(answer: impl Fn(&str, usize) -> (u16, String) + Send + Sync + 'static) -> Self {
        Self::holding(answer, |_| false)
    }

    /// A script that holds the requests `holds` picks.
    pub fn holding(
        answer: impl Fn(&str, usize) -> (u16, String) + Send + Sync + 'static,
        holds: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Inner {
            answer: Box::new(answer),
            holds: Box::new(holds),
            release: Notify::new(),
            seen: Mutex::default(),
        }))
    }

    /// Lets one held request be answered.
    pub fn release(&self) {
        self.0.release.notify_one();
    }

    /// The lines it got, with their bodies, in order.
    pub fn seen(&self) -> Vec<(String, String)> {
        self.0.seen.lock().expect("seen lock").clone()
    }

    pub fn lines(&self) -> Vec<String> {
        self.seen().into_iter().map(|(line, _)| line).collect()
    }

    /// It in place of a cluster, for [`TestCore::serving`].
    pub fn pipe(
        &self,
    ) -> Pipe<
        impl tower::Service<
            Request<kube::client::Body>,
            Response = Response<Full<Bytes>>,
            Error = tower::BoxError,
            Future: Send + 'static,
        > + Clone
        + Send
        + Sync
        + 'static,
    > {
        let script = self.clone();
        Pipe::new(tower::service_fn(
            move |request: Request<kube::client::Body>| {
                let script = script.clone();
                async move { script.answer(request).await }
            },
        ))
    }

    async fn answer(
        &self,
        request: Request<kube::client::Body>,
    ) -> Result<Response<Full<Bytes>>, tower::BoxError> {
        let (parts, body) = request.into_parts();
        let line = format!(
            "{} {}",
            parts.method,
            parts
                .uri
                .path_and_query()
                .map_or(parts.uri.path(), |path| path.as_str())
        );
        let body = body.collect().await?.to_bytes();
        let before = {
            let mut seen = self.0.seen.lock().expect("seen lock");
            let before = seen.iter().filter(|(other, _)| *other == line).count();
            seen.push((line.clone(), String::from_utf8_lossy(&body).into_owned()));
            before
        };
        if (self.0.holds)(&line) {
            self.0.release.notified().await;
        }
        let (status, body) = (self.0.answer)(&line, before);
        let content_type = if matches!(parts.uri.path(), "/api" | "/apis") {
            "application/json;g=apidiscovery.k8s.io;v=v2;as=APIGroupDiscoveryList"
        } else {
            "application/json"
        };
        Ok(Response::builder()
            .status(status)
            .header(http::header::CONTENT_TYPE, content_type)
            .body(Full::new(Bytes::from(body)))?)
    }
}

const INDEX: &[u8] = include_bytes!("../../twigo-apply/tests/fixtures/openapi/index.json");
const APPS: &[u8] = include_bytes!("../../twigo-apply/tests/fixtures/openapi/apis-apps-v1.json");
const KWOK: &[u8] =
    include_bytes!("../../twigo-apply/tests/fixtures/openapi/apis-kwok.x-k8s.io-v1alpha1.json");
const LOG: &[u8] =
    b"2026-12-04T10:00:00.000000000Z started\n2026-12-04T10:00:01.000000000Z level=warn slow\n";

/// The cache's fake as a cluster an agent reads: it serves the groups the
/// agent's tests ask for, the OpenAPI documents of `apps` and `kwok.x-k8s.io`
/// where the fake forbids none of their paths,
/// one log for every container, as the kubelet writes it with timestamps,
/// a patch, dry run or not, as a merge patch of what it holds, which it
/// keeps as it was, and a create with its body, which it does not keep, or
/// each as [`Cluster::refuse_writes`] and [`Cluster::refuse_creates`] say.
/// It answers no other write.
pub struct Cluster {
    pub fake: Fake,
    pub stall: Arc<Stall>,
    log: Arc<Mutex<Bytes>>,
    refused: Arc<Mutex<HashMap<Method, Value>>>,
}

impl Default for Cluster {
    fn default() -> Self {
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
                        ("secrets", "Secret", true),
                        ("configmaps", "ConfigMap", true),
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
                    "helm.toolkit.fluxcd.io",
                    "v2",
                    vec![("helmreleases", "HelmRelease", true)],
                ),
                (
                    "argoproj.io",
                    "v1alpha1",
                    vec![("applications", "Application", true)],
                ),
                (
                    "helm.cattle.io",
                    "v1",
                    vec![
                        ("helmcharts", "HelmChart", true),
                        ("helmchartconfigs", "HelmChartConfig", true),
                    ],
                ),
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
        Self {
            fake,
            stall: Arc::default(),
            log: Arc::new(Mutex::new(Bytes::from_static(LOG))),
            refused: Arc::default(),
        }
    }
}

impl Cluster {
    /// What every container's log holds from now on.
    pub fn logs(&self, log: impl Into<Bytes>) {
        *self.log.lock().expect("log lock") = log.into();
    }

    /// Has every patch and create from now on answer the Status `status`,
    /// with its code.
    pub fn refuse_writes(&self, status: Value) {
        let mut refused = self.refused.lock().expect("refused lock");
        refused.insert(Method::PATCH, status.clone());
        refused.insert(Method::POST, status);
    }

    /// Has every create from now on answer the Status `status`, with its
    /// code, a patch as before.
    pub fn refuse_creates(&self, status: Value) {
        self.refused
            .lock()
            .expect("refused lock")
            .insert(Method::POST, status);
    }

    /// A core started over it with `kubeconfig` and its data in `data`, once
    /// its catalog lists the contexts.
    pub async fn core(&self, kubeconfig: &str, data: &Path) -> (Started, Windows) {
        let (fake, log, stall, refused) = (
            self.fake.clone(),
            Arc::clone(&self.log),
            Arc::clone(&self.stall),
            Arc::clone(&self.refused),
        );
        let pipe = Pipe::new(tower::service_fn(
            move |request: Request<kube::client::Body>| {
                let (fake, log, stall, refused) = (
                    fake.clone(),
                    Arc::clone(&log),
                    Arc::clone(&stall),
                    Arc::clone(&refused),
                );
                async move {
                    let document = match request.uri().path() {
                        path if fake.state().forbidden.contains(path) => {
                            return fake.answer(request).await;
                        }
                        "/openapi/v3" => Bytes::from_static(INDEX),
                        "/openapi/v3/apis/apps/v1" => Bytes::from_static(APPS),
                        "/openapi/v3/apis/kwok.x-k8s.io/v1alpha1" => Bytes::from_static(KWOK),
                        path if path.ends_with("/log")
                            && !fake.state().unauthorized.contains(path) =>
                        {
                            let sent = (tokio::time::Instant::now(), request.uri().to_string());
                            fake.state().requests.push(sent);
                            let held = stall.enter();
                            if held.is_some() {
                                std::future::pending::<()>().await;
                            }
                            log.lock().expect("log lock").clone()
                        }
                        path if request.method() != Method::GET
                            && !path.ends_with("selfsubjectaccessreviews") =>
                        {
                            let sent = format!("{} {}", request.method(), request.uri());
                            fake.state()
                                .requests
                                .push((tokio::time::Instant::now(), sent));
                            let refusal = refused
                                .lock()
                                .expect("refused lock")
                                .get(request.method())
                                .cloned();
                            let (code, body) = match refusal {
                                _ if ![Method::PATCH, Method::POST].contains(request.method()) => {
                                    (StatusCode::METHOD_NOT_ALLOWED, json!({}))
                                }
                                Some(status) => {
                                    let code = status["code"].as_u64().unwrap_or_default();
                                    (StatusCode::from_u16(u16::try_from(code)?)?, status)
                                }
                                None if request.method() == Method::POST => {
                                    let body = request.into_body().collect().await?.to_bytes();
                                    (StatusCode::CREATED, serde_json::from_slice(&body)?)
                                }
                                None => {
                                    let held = fake.object(path);
                                    let body = request.into_body().collect().await?.to_bytes();
                                    let patch: Value = serde_json::from_slice(&body)?;
                                    let mut result = held.unwrap_or_else(|| json!({}));
                                    json_patch::merge(&mut result, &patch);
                                    (StatusCode::OK, result)
                                }
                            };
                            let body = Bytes::from(serde_json::to_vec(&body)?);
                            let mut response = Response::new(Full::new(body).boxed_unsync());
                            *response.status_mut() = code;
                            return Ok(response);
                        }
                        _ => return fake.answer(request).await,
                    };
                    Ok(Response::new(Full::new(document).boxed_unsync()))
                }
            },
        ));
        let (core, windows) = TestCore::new(data)
            .kubeconfig(kubeconfig)
            .serving(pipe)
            .start();
        core.catalog.contexts().await;
        (core, windows)
    }

    /// The requests it got since the last call, in order: each its URI,
    /// with its method before it where it may write.
    pub fn sent(&self) -> Vec<String> {
        self.fake
            .state()
            .requests
            .drain(..)
            .map(|(_, request)| request)
            .collect()
    }

    /// The Deployment `web` and its ReplicaSet, in `a`.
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
        self.fake.put(
            "apps",
            "replicasets",
            Some("a"),
            json!({
                "apiVersion": "apps/v1",
                "kind": "ReplicaSet",
                "metadata": {
                    "name": "web-1",
                    "namespace": "a",
                    "uid": "web-1-uid",
                    "annotations": {"deployment.kubernetes.io/revision": "1"},
                    "ownerReferences": [{
                        "apiVersion": "apps/v1",
                        "kind": "Deployment",
                        "name": "web",
                        "uid": "web-uid",
                        "controller": true,
                    }],
                },
                "spec": {"replicas": 2, "selector": {"matchLabels": {"app": "web"}}, "template": template},
                "status": {"replicas": 2, "readyReplicas": 1},
            }),
        );
    }

    /// An Event of `reason` about `regarding`, a kind and a name, at minute
    /// `minute` of an hour.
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
                "eventTime": format!("2026-12-01T10:{minute:02}:00.000000Z"),
            }),
        );
    }
}

/// Holds the reads of a log from [`Stall::hold`] on, so that a test sees a
/// call under way and what ends it.
#[derive(Default)]
pub struct Stall {
    on: AtomicBool,
    began: AtomicUsize,
    dropped: AtomicUsize,
}

struct Held<'a>(&'a Stall);

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

impl Stall {
    /// Every read of a log that comes now never answers.
    pub fn hold(&self) {
        self.on.store(true, Ordering::SeqCst);
    }

    /// The reads that were held.
    pub fn began(&self) -> usize {
        self.began.load(Ordering::SeqCst)
    }

    /// The held reads whose futures were dropped.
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

/// A kubeconfig of `kind-a`, `kind-b` and each of `more`, whose contexts
/// reach [`Cluster`]'s one cluster with no credential, and, with `plugin`,
/// of `kind-p`, whose credential is that exec plugin's.
pub fn kubeconfig(more: &[String], plugin: Option<&Path>) -> String {
    let mut text = String::from(
        "
clusters:
- name: fake
  cluster: { server: 'https://fake.invalid' }
users:
- name: nobody
  user: {}
",
    );
    if let Some(command) = plugin {
        text.push_str(&format!(
            "- name: plugin
  user:
    exec:
      apiVersion: client.authentication.k8s.io/v1
      interactiveMode: Never
      command: '{}'
",
            command.display()
        ));
    }
    text.push_str(
        "contexts:
- name: kind-a
  context: { cluster: fake, user: nobody }
- name: kind-b
  context: { cluster: fake, user: nobody }
",
    );
    if plugin.is_some() {
        text.push_str("- name: kind-p\n  context: { cluster: fake, user: plugin }\n");
    }
    for name in more {
        text.push_str(&format!(
            "- name: {name}\n  context: {{ cluster: fake, user: nobody }}\n"
        ));
    }
    text
}

/// The cluster `context` reaches, as the core reads it from the kubeconfig
/// without building the context's clients.
pub async fn digest(core: &Core, context: &str) -> ClusterDigest {
    let catalog = core.catalog.contexts().await;
    let context = catalog
        .iter()
        .find(|found| found.name == context)
        .expect("the catalog lists the context");
    core.connections
        .reached([context], None)
        .await
        .remove(&context.name)
        .flatten()
        .expect("the context's entries are read")
}

/// Tells `core` that the machine woke from sleep.
pub fn wake(core: &Core) {
    core.connections.wake();
}

/// Waits until `reached` holds, for up to ten seconds, and fails the test
/// naming `what` when it does not.
pub async fn until(what: &str, mut reached: impl FnMut() -> bool) {
    let waited = tokio::time::timeout(Duration::from_secs(10), async {
        while !reached() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    waited
        .await
        .unwrap_or_else(|_| panic!("not within ten seconds: {what}"));
}

/// The next message of `sent`, within ten seconds.
pub async fn next<T>(sent: &mut mpsc::UnboundedReceiver<T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), sent.recv())
        .await
        .expect("sent within ten seconds")
        .unwrap()
}

/// The lines of the audit log in `dir` whose `event` is `event`.
pub fn audited(dir: &Path, event: &str) -> Vec<Value> {
    std::fs::read_to_string(dir.join("audit.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("a line of the audit log is JSON"))
        .filter(|line| line["event"] == event)
        .collect()
}

/// Each of `lines` behind its mark: a space, `-` or `+`.
pub fn drawn(lines: &[ChangedLine]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            let mark = match line.mark {
                LineMark::Kept => ' ',
                LineMark::Removed => '-',
                LineMark::Added => '+',
            };
            format!("{mark} {}", line.text)
        })
        .collect()
}

/// What an agent's call answered, read as its type, which must name every
/// key of it: a key it does not name fails the test, so no test reads past
/// what the agent receives.
pub fn typed<T: Serialize + DeserializeOwned>(
    answered: Result<Value, IpcError>,
) -> Result<T, IpcError> {
    answered.map(|read| {
        let typed: T = serde_json::from_value(read.clone()).expect("an answer reads as its type");
        let named = serde_json::to_value(&typed).expect("a result type writes as JSON");
        assert_eq!(named, read, "an answer holds only what its type names");
        typed
    })
}

/// What `diff` takes to change `kind` `name`, in `namespace` unless the kind
/// lives in none, of `context` by `patch`, an array of operations.
pub fn update(
    context: &str,
    kind: &str,
    namespace: Option<&str>,
    name: &str,
    patch: Value,
) -> DiffArgs {
    DiffArgs {
        context: context.to_owned(),
        action: DiffAction::Update,
        manifest: None,
        kind: Some(kind.to_owned()),
        namespace: namespace.map(str::to_owned),
        name: Some(name.to_owned()),
        patch: serde_json::from_value(patch).expect("operations of a patch"),
    }
}

/// What `diff` takes to make the object `manifest` in `context`.
pub fn create(context: &str, manifest: Value) -> DiffArgs {
    let Value::Object(manifest) = manifest else {
        panic!("a manifest is an object");
    };
    DiffArgs {
        context: context.to_owned(),
        action: DiffAction::Create,
        manifest: Some(manifest),
        kind: None,
        namespace: None,
        name: None,
        patch: Vec::new(),
    }
}

/// What a window sends to apply the draft `draft` opened as `opened`, with
/// the person's `edited`.
pub fn applying(opened: &DraftOpened, edited: Value, draft: DraftId) -> ApplyRequest {
    ApplyRequest {
        space: opened.space.clone(),
        opened: opened.opened.clone(),
        edited,
        force: false,
        drop: Vec::new(),
        draft: Some(draft),
    }
}

/// What each `confirmed` line of the audit log in `dir` says it proposed.
pub fn proposed(dir: &Path) -> Vec<Value> {
    audited(dir, "confirmed")
        .into_iter()
        .map(|line| line["proposed"].clone())
        .collect()
}
