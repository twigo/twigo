//! A fake API server for the hub's tests on paused time: objects by group,
//! resource, namespace and name, as metadata unless a test puts whole ones,
//! picked by label and field selectors, list pages, watches resumed from a
//! `resourceVersion` or streaming their initial events as each group answers
//! them, gzip for what asks for it, `410` below a compacted version, to a
//! watch and to a list's `continue`, refusals, probes, access reviews
//! answered by what they ask, aggregated discovery with its ETags, the
//! Metrics API, which lists whole and cannot be watched, and a `GET` of one
//! object as it is put.

#![allow(clippy::disallowed_methods)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::convert::Infallible;
use std::io::Write;
use std::sync::{Arc, Mutex, MutexGuard};

use bytes::Bytes;
use flate2::Compression;
use flate2::write::GzEncoder;
use futures::channel::mpsc;
use http::{Request, Response, StatusCode};
use http_body::Frame;
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full, StreamBody};
use jiff::Timestamp;
use serde_json::{Value, json};
use tokio::time::Instant;
use tower::BoxError;
use twigo_kube::client::{Budgets, Clients, Over, Pipe};
use twigo_kube::credentials::{CredentialError, RunError};

use crate::hub::{Connect, ConnectError, Hub};
use crate::meta::Labels;
use crate::upstream::Clock;
use crate::view::labels::Selector;

pub type Body = UnsyncBoxBody<Bytes, Infallible>;

/// What an access review asks, and a rule that answers it yes. They match on
/// the namespace, the verb, the resource and its subresource exactly, so a
/// rule with no namespace answers only a review asked with none, where an
/// RBAC cluster-wide grant answers a namespaced one too, and a resource's rule
/// never covers its subresources; a rule with no name covers every name.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Rule {
    namespace: Option<String>,
    verb: String,
    resource: String,
    subresource: Option<String>,
    name: Option<String>,
}

/// What the aggregator answers a list of an API whose server is down, recorded by `record_metrics`.
pub const NO_ENDPOINTS: (&str, &str) = ("text/plain; charset=utf-8", "service unavailable\n");

#[derive(Clone, Default)]
pub struct Fake(Arc<Mutex<State>>);

#[derive(Default)]
pub struct State {
    version: u64,
    /// By group, resource, then namespace and name.
    objects: BTreeMap<(String, String, Option<String>, String), Value>,
    /// Changes in order, for watches that resume.
    log: Vec<Change>,
    watches: Vec<Watch>,
    /// Watches from below this version get `410 Gone`.
    pub compacted: u64,
    /// Streaming lists send their initial events only once released.
    pub hold_initial: bool,
    /// The paths whose streaming lists are held as `hold_initial` holds all.
    pub hold_paths: HashSet<String>,
    /// How each group answers a streaming list, the core group as `""`.
    streams: HashMap<String, Streams>,
    /// The responses that sent their headers and nothing more, which stay open.
    silent: Vec<mpsc::UnboundedSender<Result<Frame<Bytes>, Infallible>>>,
    /// Requests get `503` while this many remain.
    pub unavailable: usize,
    /// Paths whose lists do not say how many objects remain.
    pub remaining_unsaid: HashSet<String>,
    /// Requests for a list's next page, which carry `continue`, get `503`.
    pub continue_unavailable: bool,
    /// A watch from a version answers one `ERROR` event of 500, then ends.
    pub watch_fails: bool,
    /// Paths that answer `403`.
    pub forbidden: HashSet<String>,
    /// Field selectors whose lists answer `403`, as an authorizer that weighs them would.
    pub forbidden_field_selectors: HashSet<String>,
    /// Paths that answer `401`.
    pub unauthorized: HashSet<String>,
    /// Every watch answers `401`, a streaming list among them.
    pub unauthorized_watches: bool,
    /// Each `401` waits this long before it is answered.
    pub unauthorized_takes: std::time::Duration,
    /// Paths that answer `503` with a plain-text body, as the aggregator does for a server that is down.
    pub no_endpoints: HashSet<String>,
    /// Resources the server cannot watch, as ComponentStatus.
    pub unwatchable: HashSet<String>,
    logs: Bytes,
    /// How the server prints the resources a test gave a printer, by group and resource.
    printers: HashMap<(String, String), Printer>,
    /// What access reviews are answered yes to; any other is answered no.
    allowed: HashSet<Rule>,
    /// The namespaces, none for every namespace, whose access reviews get
    /// this status instead of an answer.
    pub reviews_fail: HashMap<Option<String>, StatusCode>,
    /// Each access review waits this long before it is answered.
    pub reviews_take: std::time::Duration,
    /// The most access reviews that waited at once.
    pub reviews_overlap: usize,
    reviews_waiting: usize,
    /// The `gitVersion` `/version` answers, `v1.37.0` where none.
    pub git_version: Option<String>,
    /// The release `/version` says the server emulates, as `emulationMajor`
    /// and `emulationMinor`, none where it says none.
    pub emulating: Option<(u32, u32)>,
    /// `/version` fails as over a dead connection.
    pub dead: bool,
    /// `/version` fails over this pipe connection alone.
    pub dead_over: Option<usize>,
    /// How many streams the server allows on a connection, hyper's default
    /// where none; read as the clients are made.
    pub allows: Option<u32>,
    /// The server speaks HTTP/1.1 alone; read as the clients are made.
    pub http1: bool,
    /// Every connection the clients dial is refused.
    pub refused: bool,
    /// `/version` sends its headers and never its body, as over a connection
    /// whose window is full.
    pub version_body_hangs: bool,
    /// Every connection the clients dial fails as when the credential plugin
    /// timed out, so every request does while none is open.
    pub plugin_timed_out: bool,
    /// Every connection the clients dial fails as when the provider keeps no
    /// credential.
    pub credential_not_kept: bool,
    /// Discovery requests never answer.
    pub discovery_hangs: bool,
    /// When each request came, with its path and query.
    pub requests: Vec<(Instant, String)>,
    /// The path and query of each request and the pipe connection it came
    /// over.
    over: Vec<(String, usize)>,
    /// The path and query of each list and watch it answered gzipped.
    gzipped: Vec<String>,
    /// What discovery serves, by group, the core group as `""`.
    pub served: BTreeMap<String, Group>,
    /// The resources that discovery says have a `status` subresource.
    pub statuses: HashSet<String>,
    /// How many discovery requests got 304.
    pub not_modified: usize,
    /// Each Metrics API request waits this long before it is answered.
    pub metrics_takes: std::time::Duration,
    /// The Metrics API answers `200` with a body that is no list of samples.
    pub metrics_garbled: bool,
    /// A list's body arrives this long after its status and headers.
    pub body_takes: std::time::Duration,
    /// The most Metrics API requests that waited at once.
    pub metrics_overlap: usize,
    metrics_waiting: usize,
    /// Each `GET` of one object waits this long before it is answered.
    pub gets_take: std::time::Duration,
    /// The most `GET`s of one object that waited at once.
    pub gets_overlap: usize,
    gets_waiting: usize,
}

/// How a group answers a streaming list. Every answer that streams is gzipped
/// when gzip was asked, except [`Streams::Plain`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Streams {
    /// As 1.37: the initial events as `ADDED`, then the annotated bookmark,
    /// gzipped a member at each flush.
    #[default]
    Compressed,
    /// As 1.34 to 1.36: the same, plain although gzip was asked.
    Plain,
    /// As 1.33: 422 on `sendInitialEvents`.
    NoWatchList,
    /// This status, as `Status`, to the request.
    Status(StatusCode),
    /// As a server that knows neither parameter: every object as `ADDED`, a
    /// bookmark without the annotation, and the changes after.
    PlainWatch,
    /// Every object as `ADDED`, then a bookmark with neither the annotation
    /// nor a `resourceVersion`, which no decoder reads.
    BlankBookmark,
    /// 200, then nothing, ever.
    Silent,
    /// 200, then the end of the response.
    EndsAtOnce,
    /// 200, one `ERROR` event of 500, then the end of the response.
    ErrorThenEnd,
    /// Every object as `ADDED`, then a `DELETED` of the first, and no end.
    Deleted,
    /// One object as `ADDED` each interval, then the annotated bookmark.
    Trickle(std::time::Duration),
}

impl Streams {
    /// The answer of a server that refuses the request.
    fn refusal(self) -> Option<Response<Body>> {
        match self {
            Streams::NoWatchList => Some(full(
                StatusCode::UNPROCESSABLE_ENTITY,
                &json!({
                    "kind": "Status",
                    "apiVersion": "v1",
                    "status": "Failure",
                    "reason": "Invalid",
                    "code": 422,
                    "message": "sendInitialEvents is forbidden for watch unless the WatchList feature gate is enabled",
                    "details": { "causes": [{ "reason": "FieldValueForbidden", "field": "sendInitialEvents" }] }
                }),
                false,
            )),
            Streams::Status(code) => {
                Some(status(code, code.canonical_reason().unwrap_or("Unknown")))
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Group {
    pub version: String,
    /// The version stays with no resources, as an aggregated server that is down leaves it.
    pub stale: bool,
    pub resources: Vec<(String, String, bool)>,
    pub verbs: Vec<&'static str>,
}

impl Group {
    fn new(version: &str) -> Self {
        Self {
            version: version.to_owned(),
            stale: false,
            resources: Vec::new(),
            verbs: vec!["get", "list", "watch"],
        }
    }
}

struct Change {
    version: u64,
    kind: &'static str,
    group: String,
    resource: String,
    namespace: Option<String>,
    object: Value,
    /// The object before a `MODIFIED`, which a selector may have picked.
    before: Option<Value>,
}

struct Watch {
    target: Target,
    sender: mpsc::UnboundedSender<Result<Frame<Bytes>, Infallible>>,
    /// A held streaming list, which has not sent its end yet.
    held: bool,
    /// Its initial events went out, but for the end.
    streamed: bool,
    /// Each frame is a gzip member of its own, as the server flushes at each.
    gzip: bool,
    /// The events are Tables, as the request accepted them.
    printer: Option<Printer>,
}

type Cells = Arc<dyn Fn(&Value) -> Vec<Value> + Send + Sync>;

/// How the server prints a resource as a Table: its columns, and the cells of an object.
#[derive(Clone)]
struct Printer {
    columns: Vec<(String, String)>,
    cells: Cells,
}

impl Printer {
    /// A Table of `objects`, each with its cells and its metadata, as every list and every event
    /// of a watch is, with its columns each time.
    fn table(&self, objects: &[Value], metadata: Value) -> Value {
        json!({
            "kind": "Table",
            "apiVersion": "meta.k8s.io/v1",
            "metadata": metadata,
            "columnDefinitions": self
                .columns
                .iter()
                .map(|(name, kind)| json!({
                    "name": name,
                    "type": kind,
                    "format": "",
                    "description": "",
                    "priority": 0,
                }))
                .collect::<Vec<_>>(),
            "rows": objects
                .iter()
                .map(|object| json!({ "cells": (self.cells)(object), "object": object }))
                .collect::<Vec<_>>(),
        })
    }

    /// An event of the watch with its object printed, which a bookmark and an error stay without.
    fn event(&self, mut event: Value) -> Value {
        if !matches!(event["type"].as_str(), Some("BOOKMARK" | "ERROR")) {
            let object = event["object"].take();
            event["object"] = self.table(&[object], json!({}));
        }
        event
    }
}

impl Watch {
    /// Whether the receiver is still there.
    fn send(&self, line: Bytes) -> bool {
        self.sender
            .unbounded_send(Ok(Frame::data(frame(line, self.gzip))))
            .is_ok()
    }
}

/// What a request's path names, and what its selectors pick of it.
struct Target {
    group: String,
    resource: String,
    namespace: Option<String>,
    /// The object a `GET` of one names.
    name: Option<String>,
    labels: Option<Selector>,
    fields: Vec<Field>,
}

/// A requirement of a field selector: the field's path, whether it must
/// equal the value, and the value.
struct Field {
    path: String,
    equals: bool,
    value: String,
}

fn target(path: &str) -> Target {
    let (group, collection) = match path.strip_prefix("/apis/") {
        Some(rest) => {
            let mut parts = rest.splitn(3, '/');
            let group = parts.next().expect("a group");
            parts.next().expect("a version");
            (group, parts.next().expect("a collection"))
        }
        None => ("", path.trim_start_matches("/api/v1/")),
    };
    let parts: Vec<&str> = collection.split('/').collect();
    let (namespace, resource, name) = match parts[..] {
        ["namespaces", namespace, resource] => (Some(namespace), resource, None),
        ["namespaces", namespace, resource, name] => (Some(namespace), resource, Some(name)),
        [resource] => (None, resource, None),
        [resource, name] => (None, resource, Some(name)),
        _ => panic!("the fake serves no {path}"),
    };
    Target {
        group: group.to_owned(),
        resource: resource.to_owned(),
        namespace: namespace.map(str::to_owned),
        name: name.map(str::to_owned),
        labels: None,
        fields: Vec::new(),
    }
}

/// The requirements of a field selector, as apimachinery v0.37.3 parses
/// them (`fields/selector.go`): split at the commas no backslash escapes,
/// each at the first `!=`, `==` or `=`, and the value unescaped.
fn fields(selector: &str) -> Vec<Field> {
    let mut terms = vec![String::new()];
    let mut escaped = false;
    for c in selector.chars() {
        if c == ',' && !escaped {
            terms.push(String::new());
            continue;
        }
        escaped = c == '\\' && !escaped;
        terms.last_mut().expect("a term").push(c);
    }
    terms
        .iter()
        .filter(|term| !term.is_empty())
        .map(|term| {
            let (at, operator) = (0..term.len())
                .find_map(|at| {
                    ["!=", "==", "="]
                        .into_iter()
                        .find(|operator| term[at..].starts_with(operator))
                        .map(|operator| (at, operator))
                })
                .unwrap_or_else(|| panic!("the fake reads no field selector {selector:?}"));
            let mut value = String::new();
            let mut escaped = false;
            for c in term[at + operator.len()..].chars() {
                if c == '\\' && !escaped {
                    escaped = true;
                    continue;
                }
                escaped = false;
                value.push(c);
            }
            Field {
                path: term[..at].to_owned(),
                equals: operator != "!=",
                value,
            }
        })
        .collect()
}

impl Target {
    fn with_selectors(mut self, labels: Option<&str>, fields: Option<&str>) -> Self {
        self.labels = labels.map(|labels| Selector::parse(labels).expect("a label selector"));
        self.fields = fields.map(self::fields).unwrap_or_default();
        self
    }

    /// Whether its selectors pick `object`: a field it lacks reads as empty.
    fn picks(&self, object: &Value) -> bool {
        let labels: Labels = object["metadata"]["labels"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(key, value)| {
                (
                    key.as_str().into(),
                    value.as_str().unwrap_or_default().into(),
                )
            })
            .collect();
        self.labels
            .as_ref()
            .is_none_or(|selector| selector.matches(&labels))
            && self.fields.iter().all(|field| {
                let found = field
                    .path
                    .split('.')
                    .fold(object, |value, step| &value[step]);
                let found = match found {
                    Value::String(text) => text.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                (found == field.value) == field.equals
            })
    }

    /// What a watch of it is told of a change, as apiserver v0.37.0 tells
    /// it (`cacher/cache_watcher.go`, `convertToWatchEvent`): a `MODIFIED`
    /// that moves an object into its selection is an `ADDED`, and one that
    /// moves it out a `DELETED` of the object before, at the change's
    /// version.
    fn told(&self, kind: &'static str, before: Option<&Value>, object: &Value) -> Option<Value> {
        let now = self.picks(object);
        let event = |kind: &str, object: &Value| json!({ "type": kind, "object": object });
        match (kind, before.filter(|before| self.picks(before))) {
            ("MODIFIED", Some(_)) if now => Some(event("MODIFIED", object)),
            ("MODIFIED", None) if now => Some(event("ADDED", object)),
            ("MODIFIED", Some(before)) => {
                let mut before = before.clone();
                before["metadata"]["resourceVersion"] =
                    object["metadata"]["resourceVersion"].clone();
                Some(event("DELETED", &before))
            }
            ("MODIFIED", None) => None,
            _ => now.then(|| event(kind, object)),
        }
    }
}

/// What a request that waits for its answer is.
#[derive(Clone, Copy)]
enum Wait {
    Metrics,
    Review,
    /// A `GET` of one object.
    Get,
}

/// A request that waits for its answer.
struct Waiting<'a> {
    fake: &'a Fake,
    wait: Wait,
}

impl State {
    fn waiting(&mut self, wait: Wait) -> (&mut usize, &mut usize) {
        match wait {
            Wait::Metrics => (&mut self.metrics_waiting, &mut self.metrics_overlap),
            Wait::Review => (&mut self.reviews_waiting, &mut self.reviews_overlap),
            Wait::Get => (&mut self.gets_waiting, &mut self.gets_overlap),
        }
    }
}

impl<'a> Waiting<'a> {
    fn start(fake: &'a Fake, wait: Wait) -> Self {
        let mut state = fake.state();
        let (waiting, overlap) = state.waiting(wait);
        *waiting += 1;
        *overlap = (*overlap).max(*waiting);
        Self { fake, wait }
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        *self.fake.state().waiting(self.wait).0 -= 1;
    }
}

/// A hub whose context has `first` until the switch, which abandons them, and
/// `second` from then on.
pub fn switching(first: &Arc<Clients>, second: Arc<Clients>) -> (Hub, impl Fn()) {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let first = Arc::clone(first);
    let switched = Arc::new(AtomicBool::new(false));
    let connect: Connect = {
        let (first, switched) = (Arc::clone(&first), Arc::clone(&switched));
        Arc::new(move |_context| {
            let clients = Arc::clone(if switched.load(Relaxed) {
                &second
            } else {
                &first
            });
            Box::pin(async move { Ok(clients) })
        })
    };
    (Hub::new(connect), move || {
        switched.store(true, Relaxed);
        first.connections().abandon();
    })
}

impl Fake {
    pub fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    /// Clients over this server.
    pub fn clients(&self, budgets: Budgets) -> Arc<Clients> {
        Arc::new(self.over(budgets))
    }

    /// Clients over this server, said to reach `cluster`.
    pub fn clients_reaching(&self, budgets: Budgets, cluster: &str) -> Arc<Clients> {
        Arc::new(self.over(budgets).reaching(cluster))
    }

    fn over(&self, budgets: Budgets) -> Clients {
        let fake = self.clone();
        let service = tower::service_fn(move |request: Request<kube::client::Body>| {
            let fake = fake.clone();
            async move { fake.answer(request).await }
        });
        let fake = self.clone();
        let mut pipe = Pipe::new(service).dialling(move || fake.dial());
        if let Some(allows) = self.state().allows {
            pipe = pipe.streams(allows);
        }
        if self.state().http1 {
            pipe = pipe.http1();
        }
        Clients::over(pipe, budgets)
    }

    fn dial(&self) -> Result<(), BoxError> {
        let state = self.state();
        if state.refused {
            return Err(Box::new(std::io::Error::from(
                std::io::ErrorKind::ConnectionRefused,
            )));
        }
        if state.credential_not_kept {
            return Err(Box::new(CredentialError::NotKept));
        }
        if state.plugin_timed_out {
            return Err(Box::new(CredentialError::Run(RunError::Timeout {
                command: "aws".to_owned(),
                after: std::time::Duration::from_secs(120),
            })));
        }
        Ok(())
    }

    /// The hub over this server, every context's clients with `budgets`,
    /// stamping rows by a clock that starts at the epoch and runs with the
    /// test's paused time.
    pub fn hub(&self, budgets: Budgets) -> (Hub, Arc<Clients>) {
        let clients = self.clients(budgets);
        let connect: Connect = {
            let clients = Arc::clone(&clients);
            Arc::new(move |_context| {
                let clients = Arc::clone(&clients);
                Box::pin(async move { Ok::<_, ConnectError>(clients) })
            })
        };
        let start = Instant::now();
        let clock: Clock = Arc::new(move || Timestamp::UNIX_EPOCH + start.elapsed());
        (Hub::with_clock(connect, clock), clients)
    }

    /// From now on the lists and watches of `group`'s `resource` that accept a Table get one:
    /// `columns` by name and type, and for each object `cells` of them, as the server's printer
    /// makes them.
    pub fn print(
        &self,
        group: &str,
        resource: &str,
        columns: &[(&str, &str)],
        cells: impl Fn(&Value) -> Vec<Value> + Send + Sync + 'static,
    ) {
        let printer = Printer {
            columns: columns
                .iter()
                .map(|(name, kind)| ((*name).to_owned(), (*kind).to_owned()))
                .collect(),
            cells: Arc::new(cells),
        };
        self.state()
            .printers
            .insert((group.to_owned(), resource.to_owned()), printer);
    }

    /// `print` for the pods: Name, Ready, Status and Restarts from `metadata.name`, `status.ready`
    /// (`1/1` of a pod that runs, else `0/1`, where it has none), `status.printed` and
    /// `status.restarts` (`0`).
    pub fn print_pods(&self) {
        self.print(
            "",
            "pods",
            &[
                ("Name", "string"),
                ("Ready", "string"),
                ("Status", "string"),
                ("Restarts", "string"),
            ],
            |object| {
                let status = &object["status"];
                let runs = if status["printed"] == "Running" {
                    "1/1"
                } else {
                    "0/1"
                };
                vec![
                    object["metadata"]["name"].clone(),
                    json!(status["ready"].as_str().unwrap_or(runs)),
                    status["printed"].clone(),
                    json!(status["restarts"].as_str().unwrap_or("0")),
                ]
            },
        );
    }

    /// `print` for the ReplicaSets: Name, Desired and Current, both from `spec.replicas`, and Ready
    /// from `status.readyReplicas`.
    pub fn print_replica_sets(&self) {
        self.print(
            "apps",
            "replicasets",
            &[
                ("Name", "string"),
                ("Desired", "integer"),
                ("Current", "integer"),
                ("Ready", "integer"),
            ],
            |object| {
                vec![
                    object["metadata"]["name"].clone(),
                    object["spec"]["replicas"].clone(),
                    object["spec"]["replicas"].clone(),
                    object["status"]["readyReplicas"].clone(),
                ]
            },
        );
    }

    /// From now on every container's log holds `text`, which the log requests answer whole.
    pub fn log(&self, text: impl Into<Bytes>) {
        self.state().logs = text.into();
    }

    pub fn add(&self, resource: &str, namespace: Option<&str>, name: &str) {
        self.add_to("", resource, namespace, name);
    }

    pub fn add_to(&self, group: &str, resource: &str, namespace: Option<&str>, name: &str) {
        let object = json!({
            "kind": "PartialObjectMetadata",
            "apiVersion": "meta.k8s.io/v1",
            "metadata": {
                "name": name,
                "namespace": namespace,
                "uid": format!("{group}-{resource}-{}-{name}", namespace.unwrap_or("")),
            }
        });
        self.put(group, resource, namespace, object);
    }

    /// The object at `path`, as it holds it.
    pub fn object(&self, path: &str) -> Option<Value> {
        let Target {
            group,
            resource,
            namespace,
            name,
            ..
        } = target(path);
        let key = (group, resource, namespace, name?);
        self.state().objects.get(&key).cloned()
    }

    /// A `resourceVersion` is set unless the group has none, as `metrics.k8s.io` has not.
    pub fn put(&self, group: &str, resource: &str, namespace: Option<&str>, mut object: Value) {
        let mut state = self.state();
        state.version += 1;
        if group != crate::metrics::GROUP {
            object["metadata"]["resourceVersion"] = json!(state.version.to_string());
        }
        let name = object["metadata"]["name"]
            .as_str()
            .expect("an object with a name")
            .to_owned();
        let key = (
            group.to_owned(),
            resource.to_owned(),
            namespace.map(str::to_owned),
            name,
        );
        let before = state.objects.insert(key, object.clone());
        let kind = if before.is_some() {
            "MODIFIED"
        } else {
            "ADDED"
        };
        state.change(group, resource, namespace, kind, before, object);
    }

    pub fn delete(&self, resource: &str, namespace: Option<&str>, name: &str) {
        self.delete_from("", resource, namespace, name);
    }

    pub fn delete_from(&self, group: &str, resource: &str, namespace: Option<&str>, name: &str) {
        let mut state = self.state();
        state.version += 1;
        let key = (
            group.to_owned(),
            resource.to_owned(),
            namespace.map(str::to_owned),
            name.to_owned(),
        );
        let mut object = state.objects.remove(&key).expect("an object to delete");
        object["metadata"]["resourceVersion"] = json!(state.version.to_string());
        state.change(group, resource, namespace, "DELETED", None, object);
    }

    /// Answers the reviews of `verb` on `resource` in `namespace` yes, for
    /// every name and no subresource; with no namespace, only the review asked
    /// with none, as a list across every namespace is, never a namespaced one.
    pub fn allow(&self, namespace: Option<&str>, verb: &str, resource: &str) {
        self.state()
            .allowed
            .insert(Self::rule(namespace, verb, resource, None, None));
    }

    /// Answers the reviews of `verb` on a `subresource` of `resource`, and
    /// where `name` is some on that name alone, yes.
    pub fn allow_on(
        &self,
        namespace: Option<&str>,
        verb: &str,
        resource: &str,
        subresource: &str,
        name: Option<&str>,
    ) {
        self.state().allowed.insert(Self::rule(
            namespace,
            verb,
            resource,
            Some(subresource),
            name,
        ));
    }

    /// Answers them no again.
    pub fn deny(&self, namespace: Option<&str>, verb: &str, resource: &str) {
        self.state()
            .allowed
            .remove(&Self::rule(namespace, verb, resource, None, None));
    }

    fn rule(
        namespace: Option<&str>,
        verb: &str,
        resource: &str,
        subresource: Option<&str>,
        name: Option<&str>,
    ) -> Rule {
        Rule {
            namespace: namespace.map(str::to_owned),
            verb: verb.to_owned(),
            resource: resource.to_owned(),
            subresource: subresource.map(str::to_owned),
            name: name.map(str::to_owned),
        }
    }

    pub fn streams(&self, group: &str, answer: Streams) {
        self.state().streams.insert(group.to_owned(), answer);
    }

    /// Sends every watch a bookmark, but a held streaming list, which a real
    /// server sends none before its end.
    pub fn bookmark(&self) {
        let mut state = self.state();
        let version = state.version.to_string();
        state
            .watches
            .retain(|watch| watch.held || watch.send(line(&bookmark(&version, false))));
    }

    /// Sends the held streaming lists their initial events, but not the
    /// bookmark that ends them.
    pub fn stream_initial(&self) {
        let mut state = self.state();
        let mut watches = std::mem::take(&mut state.watches);
        for watch in watches.iter_mut().filter(|watch| watch.held) {
            state.send_initial(watch);
        }
        state.watches = watches;
    }

    /// Sends the held streaming lists their initial events, and ends them.
    pub fn release_initial(&self) {
        let mut state = self.state();
        state.hold_initial = false;
        state.hold_paths.clear();
        let version = state.version.to_string();
        let mut watches = std::mem::take(&mut state.watches);
        for watch in watches.iter_mut().filter(|watch| watch.held) {
            state.send_initial(watch);
            watch.send(line(&bookmark(&version, true)));
            watch.held = false;
        }
        state.watches = watches;
    }

    /// Watches from before now get `410 Gone`, as once the server compacted
    /// its history.
    pub fn compact(&self) {
        let mut state = self.state();
        state.compacted = state.version;
    }

    /// Ends every watch as `timeoutSeconds` does.
    pub fn end_watches(&self) {
        self.state().watches.clear();
    }

    /// How many watches are open.
    pub fn watching(&self) -> usize {
        let mut state = self.state();
        state.watches.retain(|watch| !watch.sender.is_closed());
        state.watches.len()
    }

    pub fn serve_metrics(&self, version: &str) {
        self.state().served.insert(
            crate::metrics::GROUP.to_owned(),
            Group {
                version: version.to_owned(),
                stale: false,
                resources: vec![
                    ("nodes".to_owned(), "NodeMetrics".to_owned(), false),
                    ("pods".to_owned(), "PodMetrics".to_owned(), true),
                ],
                verbs: vec!["get", "list"],
            },
        );
    }

    pub fn stale_metrics(&self, version: &str) {
        self.state().served.insert(
            crate::metrics::GROUP.to_owned(),
            Group {
                stale: true,
                ..Group::new(version)
            },
        );
    }

    pub fn pod_usage(&self, namespace: &str, name: &str, containers: &[(&str, &str, &str)]) {
        let containers: Vec<Value> = containers
            .iter()
            .map(|(container, cpu, memory)| {
                json!({ "name": container, "usage": { "cpu": cpu, "memory": memory } })
            })
            .collect();
        self.put(
            crate::metrics::GROUP,
            "pods",
            Some(namespace),
            json!({
                "kind": "PodMetrics",
                "apiVersion": "metrics.k8s.io/v1beta1",
                "metadata": { "name": name, "namespace": namespace },
                "timestamp": "2026-11-13T16:19:28Z",
                "window": "15s",
                "containers": containers,
            }),
        );
    }

    pub fn node_usage(&self, name: &str, cpu: &str, memory: &str) {
        self.put(
            crate::metrics::GROUP,
            "nodes",
            None,
            json!({
                "kind": "NodeMetrics",
                "apiVersion": "metrics.k8s.io/v1beta1",
                "metadata": { "name": name },
                "timestamp": "2026-11-13T16:19:28Z",
                "window": "15s",
                "usage": { "cpu": cpu, "memory": memory },
            }),
        );
    }

    /// The pipe connections the requests matching `needle` came over.
    pub fn served_over(&self, needle: &str) -> Vec<usize> {
        self.state()
            .over
            .iter()
            .filter(|(request, _)| request.contains(needle))
            .map(|(_, over)| *over)
            .collect()
    }

    pub fn count(&self, needle: &str) -> usize {
        self.state()
            .requests
            .iter()
            .filter(|(_, request)| request.contains(needle))
            .count()
    }

    pub fn count_gzipped(&self, needle: &str) -> usize {
        self.state()
            .gzipped
            .iter()
            .filter(|request| request.contains(needle))
            .count()
    }

    /// What it answers `request`, for a fake that serves more over it.
    pub async fn answer(
        &self,
        request: Request<kube::client::Body>,
    ) -> Result<Response<Body>, BoxError> {
        let over = request.extensions().get::<Over>().map(|Over(over)| *over);
        if let Some(over) = over {
            let uri = request.uri().to_string();
            self.state().over.push((uri, over));
        }
        let path = request.uri().path();
        if (path == "/api" || path == "/apis") && self.state().discovery_hangs {
            self.state()
                .requests
                .push((Instant::now(), request.uri().to_string()));
            return std::future::pending().await;
        }
        if path.starts_with("/apis/metrics.k8s.io/") && !self.state().metrics_takes.is_zero() {
            let _waiting = Waiting::start(self, Wait::Metrics);
            let takes = self.state().metrics_takes;
            tokio::time::sleep(takes).await;
            return Ok(self.respond(request));
        }
        let dead = {
            let state = self.state();
            state.dead || over.is_some_and(|over| state.dead_over == Some(over))
        };
        if path == "/version" && dead {
            self.state()
                .requests
                .push((Instant::now(), request.uri().to_string()));
            return Err("the connection is dead".into());
        }
        if path.ends_with("selfsubjectaccessreviews") {
            return Ok(self.review(request).await);
        }
        let takes = self.state().gets_take;
        if !takes.is_zero() && names_one(path) {
            let _waiting = Waiting::start(self, Wait::Get);
            tokio::time::sleep(takes).await;
        }
        let response = self.respond(request);
        if response.status() == StatusCode::UNAUTHORIZED {
            let takes = self.state().unauthorized_takes;
            tokio::time::sleep(takes).await;
        }
        Ok(response)
    }

    async fn review(&self, request: Request<kube::client::Body>) -> Response<Body> {
        let uri = request.uri().to_string();
        let body = request
            .into_body()
            .collect()
            .await
            .expect("a review's body")
            .to_bytes();
        let review: Value = serde_json::from_slice(&body).expect("a review");
        let attributes = &review["spec"]["resourceAttributes"];
        let asked = |field: &str| attributes[field].as_str().map(str::to_owned);
        let asks = Rule {
            namespace: asked("namespace"),
            verb: asked("verb").expect("a verb"),
            resource: asked("resource").expect("a resource"),
            subresource: asked("subresource"),
            name: asked("name"),
        };
        let takes = {
            let mut state = self.state();
            state.requests.push((Instant::now(), uri));
            state.reviews_take
        };
        if !takes.is_zero() {
            let _waiting = Waiting::start(self, Wait::Review);
            tokio::time::sleep(takes).await;
        }
        let allowed = {
            let state = self.state();
            if let Some(&code) = state.reviews_fail.get(&asks.namespace) {
                return status(code, code.canonical_reason().unwrap_or("Failure"));
            }
            let any_name = Rule {
                name: None,
                ..asks.clone()
            };
            state.allowed.contains(&asks) || state.allowed.contains(&any_name)
        };
        full(
            StatusCode::CREATED,
            &json!({
                "apiVersion": "authorization.k8s.io/v1",
                "kind": "SelfSubjectAccessReview",
                "spec": {},
                "status": { "allowed": allowed }
            }),
            false,
        )
    }

    fn respond(&self, request: Request<kube::client::Body>) -> Response<Body> {
        let if_none_match = request
            .headers()
            .get(http::header::IF_NONE_MATCH)
            .map(|value| value.to_str().unwrap().to_owned());
        let request_headers = request.headers().clone();
        let uri = request.uri().clone();
        let path = uri.path().to_owned();
        let query: Vec<(String, String)> =
            form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
                .into_owned()
                .collect();
        let param = |name: &str| {
            query
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        };
        let mut state = self.state();
        state.requests.push((Instant::now(), uri.to_string()));
        if path == "/version" && !state.unauthorized.contains(&path) {
            if state.version_body_hangs {
                let (sender, receiver) = mpsc::unbounded();
                state.silent.push(sender);
                return stream(receiver, false);
            }
            let git_version = state.git_version.as_deref().unwrap_or("v1.37.0");
            let mut version = json!({ "gitVersion": git_version });
            if let Some((major, minor)) = state.emulating {
                version["emulationMajor"] = json!(major.to_string());
                version["emulationMinor"] = json!(minor.to_string());
            }
            return full(StatusCode::OK, &version, false);
        }
        if state.unavailable > 0 {
            state.unavailable -= 1;
            return status(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable");
        }
        if state.continue_unavailable && param("continue").is_some() {
            return status(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable");
        }
        if state.no_endpoints.contains(&path) {
            return text(StatusCode::SERVICE_UNAVAILABLE);
        }
        if state.forbidden.contains(&path)
            || param("fieldSelector")
                .is_some_and(|selector| state.forbidden_field_selectors.contains(selector))
        {
            return status(StatusCode::FORBIDDEN, "Forbidden");
        }
        if state.unauthorized.contains(&path)
            || (state.unauthorized_watches && param("watch") == Some("true"))
        {
            return status(StatusCode::UNAUTHORIZED, "Unauthorized");
        }
        if path == "/api" || path == "/apis" {
            return state.discovery(path == "/api", if_none_match.as_deref());
        }
        if path.ends_with("/log") {
            return Response::new(Full::new(state.logs.clone()).boxed_unsync());
        }
        let target = target(&path).with_selectors(param("labelSelector"), param("fieldSelector"));
        let gzip = accepts_gzip(&request_headers);
        let printer = accepts_table(&request_headers)
            .then(|| {
                state
                    .printers
                    .get(&(target.group.clone(), target.resource.clone()))
                    .cloned()
            })
            .flatten();
        if let Some(name) = &target.name {
            return state.one(&target, name, gzip);
        }
        if target.group == crate::metrics::GROUP {
            return state.metrics(&target, param("watch") == Some("true"), gzip);
        }
        if param("watch") != Some("true") {
            // A continue token is the list's version and where the next
            // page starts.
            let (version, start) = param("continue")
                .and_then(|token| token.split_once(':'))
                .map(|(version, start)| (version.to_owned(), start.parse::<usize>().unwrap()))
                .unwrap_or((state.version.to_string(), 0));
            if version.parse::<u64>().expect("a list's version") < state.compacted {
                return status(StatusCode::GONE, "Expired");
            }
            let limit: usize = param("limit").map_or(usize::MAX, |limit| limit.parse().unwrap());
            let items = state.items(&target);
            let end = start.saturating_add(limit).min(items.len());
            let mut metadata = json!({ "resourceVersion": version });
            if end < items.len() {
                metadata["continue"] = json!(format!("{version}:{end}"));
                // As apiserver v1.37.1 (`storage/continue.go`,
                // `PrepareContinueToken`): only where every object matches.
                let unselected = target.labels.is_none() && target.fields.is_empty();
                if unselected && !state.remaining_unsaid.contains(&path) {
                    metadata["remainingItemCount"] = json!(items.len() - end);
                }
            }
            let page = match &printer {
                Some(printer) => printer.table(&items[start..end], metadata),
                None => json!({
                    "kind": "PartialObjectMetadataList",
                    "apiVersion": "meta.k8s.io/v1",
                    "metadata": metadata,
                    "items": items[start..end],
                }),
            };
            if gzip {
                state.gzipped.push(uri.to_string());
            }
            if state.body_takes.is_zero() {
                return full(StatusCode::OK, &page, gzip);
            }
            return slow(StatusCode::OK, &page, state.body_takes, gzip);
        }
        if state.unwatchable.contains(&target.resource) {
            return status(StatusCode::METHOD_NOT_ALLOWED, "MethodNotAllowed");
        }
        let streaming = param("sendInitialEvents") == Some("true");
        let answer = state
            .streams
            .get(&target.group)
            .copied()
            .unwrap_or_default();
        if streaming && let Some(refusal) = answer.refusal() {
            return refusal;
        }
        let gzip = streaming && answer != Streams::Plain && gzip;
        if gzip {
            state.gzipped.push(uri.to_string());
        }
        let (sender, receiver) = mpsc::unbounded();
        let send = |value: &Value| {
            let value = match &printer {
                Some(printer) => printer.event(value.clone()),
                None => value.clone(),
            };
            sender
                .unbounded_send(Ok(Frame::data(frame(line(&value), gzip))))
                .expect("the receiver is ours");
        };
        if streaming {
            if state.hold_initial || state.hold_paths.contains(&path) {
                state.watches.push(Watch {
                    target,
                    sender,
                    held: true,
                    streamed: false,
                    gzip,
                    printer,
                });
                return stream(receiver, gzip);
            }
            let items = state.items(&target);
            let version = state.version.to_string();
            let added = |item: &Value| json!({ "type": "ADDED", "object": item });
            match answer {
                Streams::Silent => {
                    state.silent.push(sender);
                    return stream(receiver, gzip);
                }
                Streams::EndsAtOnce => return stream(receiver, gzip),
                Streams::ErrorThenEnd => {
                    send(&internal_error());
                    return stream(receiver, gzip);
                }
                Streams::PlainWatch => {
                    items.iter().for_each(|item| send(&added(item)));
                    send(&bookmark(&version, false));
                }
                Streams::BlankBookmark => {
                    items.iter().for_each(|item| send(&added(item)));
                    send(&json!({
                        "type": "BOOKMARK",
                        "object": { "kind": "Pod", "apiVersion": "v1", "metadata": {} }
                    }));
                }
                Streams::Deleted => {
                    items.iter().for_each(|item| send(&added(item)));
                    send(&json!({ "type": "DELETED", "object": items[0] }));
                }
                Streams::Trickle(every) => {
                    let sender = sender.clone();
                    tokio::spawn(async move {
                        for item in items {
                            tokio::time::sleep(every).await;
                            let event = line(&added(&item));
                            let _ = sender.unbounded_send(Ok(Frame::data(frame(event, gzip))));
                        }
                        tokio::time::sleep(every).await;
                        let end = line(&bookmark(&version, true));
                        let _ = sender.unbounded_send(Ok(Frame::data(frame(end, gzip))));
                    });
                }
                _ => {
                    items.iter().for_each(|item| send(&added(item)));
                    send(&bookmark(&version, true));
                }
            }
        } else {
            let from: u64 = param("resourceVersion")
                .and_then(|version| version.parse().ok())
                .expect("a watch from a version");
            if state.watch_fails {
                send(&internal_error());
                return stream(receiver, gzip);
            }
            if from < state.compacted {
                send(&json!({
                    "type": "ERROR",
                    "object": {
                        "kind": "Status",
                        "apiVersion": "v1",
                        "status": "Failure",
                        "reason": "Expired",
                        "code": 410,
                        "message": format!("too old resource version: {from}"),
                    }
                }));
                drop(sender);
                return stream(receiver, gzip);
            }
            for change in &state.log {
                if change.version > from
                    && target.matches(&change.group, &change.resource, change.namespace.as_deref())
                    && let Some(event) =
                        target.told(change.kind, change.before.as_ref(), &change.object)
                {
                    send(&event);
                }
            }
        }
        state.watches.push(Watch {
            target,
            sender,
            held: false,
            streamed: false,
            gzip,
            printer,
        });
        stream(receiver, gzip)
    }
}

impl Target {
    fn matches(&self, group: &str, resource: &str, namespace: Option<&str>) -> bool {
        self.group == group
            && self.resource == resource
            && (self.namespace.is_none() || self.namespace.as_deref() == namespace)
    }
}

impl State {
    pub fn serve(&mut self, group: &str, resource: &str, kind: &str) {
        self.served
            .entry(group.to_owned())
            .or_insert_with(|| Group::new("v1"))
            .resources
            .push((resource.to_owned(), kind.to_owned(), false));
    }

    fn discovery(&mut self, core: bool, if_none_match: Option<&str>) -> Response<Body> {
        let items: Vec<Value> = self
            .served
            .iter()
            .filter(|(group, _)| group.is_empty() == core)
            .map(|(name, group)| {
                let resources: Vec<Value> = group
                    .resources
                    .iter()
                    .map(|(resource, kind, namespaced)| {
                        let mut served = json!({
                            "resource": resource,
                            "responseKind": { "group": "", "version": "", "kind": kind },
                            "scope": if *namespaced { "Namespaced" } else { "Cluster" },
                            "verbs": group.verbs,
                        });
                        if self.statuses.contains(resource) {
                            served["subresources"] =
                                json!([{ "subresource": "status", "verbs": ["get", "patch"] }]);
                        }
                        served
                    })
                    .collect();
                let version = if group.stale {
                    json!({ "version": group.version, "freshness": "Stale" })
                } else {
                    json!({ "version": group.version, "resources": resources, "freshness": "Current" })
                };
                json!({ "metadata": { "name": name }, "versions": [version] })
            })
            .collect();
        let body = serde_json::to_vec(&json!({
            "kind": "APIGroupDiscoveryList",
            "apiVersion": "apidiscovery.k8s.io/v2",
            "metadata": {},
            "items": items,
        }))
        .unwrap();
        let mut hasher = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(&body, &mut hasher);
        let etag = format!("\"{:X}\"", std::hash::Hasher::finish(&hasher));
        let (code, body) = if if_none_match == Some(etag.as_str()) {
            self.not_modified += 1;
            (StatusCode::NOT_MODIFIED, Bytes::new())
        } else {
            (StatusCode::OK, Bytes::from(body))
        };
        let mut response = Response::new(Full::new(body).boxed_unsync());
        *response.status_mut() = code;
        let headers = response.headers_mut();
        headers.insert(http::header::ETAG, etag.parse().unwrap());
        headers.insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static(
                "application/json;g=apidiscovery.k8s.io;v=v2;as=APIGroupDiscoveryList",
            ),
        );
        response
    }

    /// As metrics-server answers: whole, with the request's time as each `creationTimestamp`
    /// and the containers in an order that changes with every request.
    fn metrics(&self, target: &Target, watch: bool, gzip: bool) -> Response<Body> {
        if watch {
            return status(StatusCode::METHOD_NOT_ALLOWED, "MethodNotAllowed");
        }
        if self.metrics_garbled {
            return full(StatusCode::OK, &json!("not a list"), gzip);
        }
        let at = jiff::Timestamp::from_second(1_800_000_000 + self.requests.len() as i64)
            .expect("a time")
            .to_string();
        let items: Vec<Value> = self
            .items(target)
            .into_iter()
            .map(|mut item| {
                item["metadata"]["creationTimestamp"] = json!(at);
                if self.requests.len() % 2 == 1
                    && let Some(containers) =
                        item.get_mut("containers").and_then(Value::as_array_mut)
                {
                    containers.reverse();
                }
                item
            })
            .collect();
        let kind = if target.resource == "nodes" {
            "NodeMetricsList"
        } else {
            "PodMetricsList"
        };
        let mut response = full(
            StatusCode::OK,
            &json!({
                "kind": kind,
                "apiVersion": "metrics.k8s.io/v1beta1",
                "metadata": {},
                "items": items,
            }),
            gzip,
        );
        response.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
        response
    }

    /// Sends a held streaming list its items, once, printed as a list that is
    /// not held prints them.
    fn send_initial(&self, watch: &mut Watch) {
        if std::mem::replace(&mut watch.streamed, true) {
            return;
        }
        for item in self.items(&watch.target) {
            let added = json!({ "type": "ADDED", "object": item });
            let added = match &watch.printer {
                Some(printer) => printer.event(added),
                None => added,
            };
            watch.send(line(&added));
        }
    }

    /// The object a `GET` names, as it was put.
    fn one(&self, target: &Target, name: &str, gzip: bool) -> Response<Body> {
        let key = (
            target.group.clone(),
            target.resource.clone(),
            target.namespace.clone(),
            name.to_owned(),
        );
        match self.objects.get(&key) {
            Some(object) => full(StatusCode::OK, object, gzip),
            None => status(StatusCode::NOT_FOUND, "NotFound"),
        }
    }

    fn items(&self, target: &Target) -> Vec<Value> {
        self.objects
            .iter()
            .filter(|((group, resource, namespace, _), _)| {
                target.matches(group, resource, namespace.as_deref())
            })
            .map(|(_, object)| object)
            .filter(|object| target.picks(object))
            .cloned()
            .collect()
    }

    fn change(
        &mut self,
        group: &str,
        resource: &str,
        namespace: Option<&str>,
        kind: &'static str,
        before: Option<Value>,
        object: Value,
    ) {
        self.watches.retain(|watch| {
            let target = &watch.target;
            // A held list sends what it holds once released, changes
            // after.
            if watch.held || !target.matches(group, resource, namespace) {
                return true;
            }
            match target.told(kind, before.as_ref(), &object) {
                Some(event) => {
                    let event = match &watch.printer {
                        Some(printer) => printer.event(event),
                        None => event,
                    };
                    watch.send(line(&event))
                }
                None => true,
            }
        });
        self.log.push(Change {
            version: self.version,
            kind,
            group: group.to_owned(),
            resource: resource.to_owned(),
            namespace: namespace.map(str::to_owned),
            object,
            before,
        });
    }
}

/// Whether `path` is that of one object of an API.
fn names_one(path: &str) -> bool {
    (path.starts_with("/api/v1/") || path.starts_with("/apis/")) && target(path).name.is_some()
}

fn internal_error() -> Value {
    json!({
        "type": "ERROR",
        "object": {
            "kind": "Status",
            "apiVersion": "v1",
            "status": "Failure",
            "reason": "InternalError",
            "code": 500,
            "message": "etcd does not support watch progress",
        }
    })
}

fn bookmark(version: &str, initial_events_end: bool) -> Value {
    let annotations = if initial_events_end {
        json!({ "k8s.io/initial-events-end": "true" })
    } else {
        json!({})
    };
    json!({
        "type": "BOOKMARK",
        "object": {
            "kind": "PartialObjectMetadata",
            "apiVersion": "meta.k8s.io/v1",
            "metadata": { "resourceVersion": version, "annotations": annotations }
        }
    })
}

fn line(value: &Value) -> Bytes {
    let mut line = serde_json::to_vec(value).unwrap();
    line.push(b'\n');
    line.into()
}

fn json_body(value: &Value, gzip: bool) -> Bytes {
    frame(Bytes::from(serde_json::to_vec(value).unwrap()), gzip)
}

fn full(code: StatusCode, value: &Value, gzip: bool) -> Response<Body> {
    let body = json_body(value, gzip);
    let mut response = Response::new(Full::new(body).boxed_unsync());
    *response.status_mut() = code;
    encoded(&mut response, gzip);
    response
}

/// A response whose status and headers come at once and whose body comes after `takes`.
fn slow(code: StatusCode, value: &Value, takes: std::time::Duration, gzip: bool) -> Response<Body> {
    let (sender, receiver) = mpsc::unbounded();
    let body = json_body(value, gzip);
    tokio::spawn(async move {
        tokio::time::sleep(takes).await;
        let _ = sender.unbounded_send(Ok(Frame::data(body)));
    });
    let mut response = stream(receiver, gzip);
    *response.status_mut() = code;
    response
}

fn status(code: StatusCode, reason: &str) -> Response<Body> {
    full(
        code,
        &json!({
            "kind": "Status",
            "apiVersion": "v1",
            "status": "Failure",
            "reason": reason,
            "code": code.as_u16(),
            "message": reason,
        }),
        false,
    )
}

fn text(code: StatusCode) -> Response<Body> {
    let (content_type, body) = NO_ENDPOINTS;
    let mut response = Response::new(Full::new(Bytes::from_static(body.as_bytes())).boxed_unsync());
    *response.status_mut() = code;
    response.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static(content_type),
    );
    response
}

fn accepts_table(headers: &http::HeaderMap) -> bool {
    headers
        .get(http::header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("as=Table"))
}

fn accepts_gzip(headers: &http::HeaderMap) -> bool {
    headers
        .get(http::header::ACCEPT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("gzip"))
}

fn stream<E: Send + 'static>(
    receiver: mpsc::UnboundedReceiver<Result<Frame<Bytes>, E>>,
    gzip: bool,
) -> Response<UnsyncBoxBody<Bytes, E>> {
    let mut response = Response::new(StreamBody::new(receiver).boxed_unsync());
    encoded(&mut response, gzip);
    response
}

fn encoded<B>(response: &mut Response<B>, gzip: bool) {
    if gzip {
        response.headers_mut().insert(
            http::header::CONTENT_ENCODING,
            http::HeaderValue::from_static("gzip"),
        );
    }
}

/// A gzip member of its own, or the bytes as they are.
fn frame(bytes: Bytes, gzip: bool) -> Bytes {
    if !gzip {
        return bytes;
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&bytes).unwrap();
    encoder.finish().unwrap().into()
}

/// The fingerprint of a context that reaches `server`, as the catalog makes it.
#[cfg(test)]
pub fn fingerprint(server: &str) -> twigo_kube::kubeconfig::Fingerprint {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("kubeconfig");
    std::fs::write(
        &file,
        format!(
            "clusters: [{{ name: c, cluster: {{ server: '{server}' }} }}]
contexts: [{{ name: kind-test, context: {{ cluster: c }} }}]
"
        ),
    )
    .unwrap();
    twigo_kube::kubeconfig::Sources::explicit(file)
        .load()
        .contexts[0]
        .fingerprint
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_selector_splits_at_unescaped_commas_and_its_first_operator() {
        let fields: Vec<(String, bool, String)> =
            fields(r"metadata.name=a\,b\=c\\,spec.nodeName!=n,status.phase==Running")
                .into_iter()
                .map(|field| (field.path, field.equals, field.value))
                .collect();
        assert_eq!(
            fields,
            [
                ("metadata.name".to_owned(), true, r"a,b=c\".to_owned()),
                ("spec.nodeName".to_owned(), false, "n".to_owned()),
                ("status.phase".to_owned(), true, "Running".to_owned()),
            ]
        );
    }
}
