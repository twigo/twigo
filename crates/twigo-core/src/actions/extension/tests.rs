//! The actions of an extension over a core and an API server that keeps what
//! it is sent.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::watch;
use twigo_cache::fake::{Fake, Group};
use twigo_ipc::{
    ActionForm, ActionRef, ActionRequest, Environment, ErrorCode, Execute, FormField, Friction,
    Gvr, IpcError, OperationEvent, Plan, PlanChange, PlanRequest, ResourceRef,
};
use twigo_kube::client::Pipe;

use super::AT_ONCE;
use super::run::{LOOKS, is_since};
use crate::Started;
use crate::testing::{self, TestCore, next, until};
use crate::windows::{Window, Windows};

const KINDS: &str = r#"- group: example.com
  kind: Widget
  resource: widgets
  versions: [v1]
  reads:
    gadgets: { group: example.com, version: v1, resource: gadgets }
  actions:
    - name: sync
      title: Sync
      many: true
      when: "${!has(object.operation)}"
      note: "${inputs.prune ? 'What it does not hold goes.' : ''}"
      inputs:
        - { name: revision, title: Revision, text: "${object.spec.revision}", required: true }
        - { name: prune, title: Prune, flag: false }
      destructive: "${inputs.prune}"
      patch:
        operation:
          by: "${user.username}"
          revision: "${inputs.revision}"
          gadgets: "${lists.gadgets.size()}"
      follow:
        running: "${object.?status.message.orValue('Waiting for the controller')}"
        done: "${!has(object.operation) && object.?status.phase.orValue('') == 'Synced'}"
        failed: "${object.?status.phase.orValue('') == 'Failed' ? object.status.message : ''}"
    - name: grow
      title: Grow
      patch: { spec: { size: "${object.spec.size + 1}" } }
    - name: pause
      title: Pause
      many: true
      when: "${object.spec.size > 0}"
      patch: { spec: { paused: true } }
    - name: stop
      title: Stop Sync
      patch: { status: { phase: Terminating } }
    - name: backup
      title: Back Up
      create:
        apiVersion: example.com/v1
        kind: WidgetBackup
        metadata: { generateName: "${object.metadata.name}-" }
        spec: { widget: "${object.metadata.name}" }
      follow:
        running: "${created.?status.phase.orValue('Pending')}"
        done: "${created.?status.phase.orValue('') == 'Done'}"
        failed: "${created.?status.phase.orValue('') == 'Failed' ? 'the disk is full' : ''}"
- group: ""
  kind: ConfigMap
  resource: configmaps
  versions: [v1]
  actions:
    - name: mark
      title: Mark
      patch: { data: { marked: "yes" } }
- group: example.com
  kind: Fleet
  resource: fleets
  versions: [v1]
  actions:
    - name: backup
      title: Back Up
      create:
        apiVersion: example.com/v1
        kind: WidgetBackup
        metadata: { name: fleet }"#;

/// A write as the server got it.
#[derive(Debug, Clone, PartialEq)]
struct Taken {
    /// `PATCH /apis/example.com/v1/namespaces/shop/widgets/web?…`.
    line: String,
    body: Value,
}

impl Taken {
    fn dry(&self) -> bool {
        self.line.contains("?dryRun=All&")
    }
}

type Hook = Box<dyn FnOnce(&Fake) + Send>;

/// The cache's fake with the writes an API server takes: a merge patch, held
/// to the version it names, and a create, each kept unless it is a dry run.
/// Like the API server's, a `/status` patch changes the status alone, and one
/// of an object that has the subresource leaves its status. `spec.colour` is a
/// field it does not know, and `name-of-refused` in a path is not allowed.
#[derive(Clone, Default)]
struct Server {
    fake: Fake,
    taken: Arc<Mutex<Vec<Taken>>>,
    /// What happens as the next write that is no dry run arrives.
    before: Arc<Mutex<Option<Hook>>>,
    /// The writes under way, and the most there were.
    under_way: Arc<(AtomicUsize, AtomicUsize)>,
    /// The requests that wait for their answer, by method and object:
    /// `PATCH web`.
    held: Arc<watch::Sender<HashSet<String>>>,
}

impl Server {
    fn new() -> Self {
        let server = Self::default();
        let mut state = server.fake.state();
        for (group, resources) in [
            (
                "example.com",
                vec![
                    ("widgets", "Widget", true),
                    ("gadgets", "Gadget", true),
                    ("widgetbackups", "WidgetBackup", true),
                    ("fleets", "Fleet", false),
                ],
            ),
            ("", vec![("configmaps", "ConfigMap", true)]),
            (
                "rbac.authorization.k8s.io",
                vec![("rolebindings", "RoleBinding", true)],
            ),
            (
                "admissionregistration.k8s.io",
                vec![(
                    "validatingwebhookconfigurations",
                    "ValidatingWebhookConfiguration",
                    false,
                )],
            ),
            (
                "apiextensions.k8s.io",
                vec![(
                    "customresourcedefinitions",
                    "CustomResourceDefinition",
                    false,
                )],
            ),
            (
                "apiregistration.k8s.io",
                vec![("apiservices", "APIService", false)],
            ),
        ] {
            state.served.insert(
                group.to_owned(),
                Group {
                    version: "v1".to_owned(),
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
        drop(state);
        server.widget("web", json!({}));
        server
    }

    /// Puts the widget `name`, which `more` is merged into.
    fn widget(&self, name: &str, more: Value) {
        let mut widget = json!({
            "apiVersion": "example.com/v1",
            "kind": "Widget",
            "metadata": { "name": name, "namespace": "shop", "uid": format!("uid-{name}") },
            "spec": { "revision": "v1", "size": 1 },
        });
        json_patch::merge(&mut widget, &more);
        self.fake
            .put("example.com", "widgets", Some("shop"), widget);
    }

    fn held(&self, path: &str) -> Value {
        self.fake.object(path).expect("an object it holds")
    }

    fn web(&self) -> Value {
        self.held(&format!("{WIDGETS}/web"))
    }

    fn taken(&self) -> Vec<Taken> {
        std::mem::take(&mut self.taken.lock().unwrap())
    }

    /// The writes that were no dry runs.
    fn sent(&self) -> Vec<Taken> {
        let mut taken = self.taken();
        taken.retain(|taken| !taken.dry());
        taken
    }

    /// The most writes under way at once since this was asked last.
    fn most_at_once(&self) -> usize {
        self.under_way.1.swap(0, SeqCst)
    }

    fn before(&self, hook: impl FnOnce(&Fake) + Send + 'static) {
        *self.before.lock().unwrap() = Some(Box::new(hook));
    }

    /// Has a `method` of each of `names`, and of no other, wait from now on.
    fn hold(&self, method: &str, names: &[String]) {
        let held = names.iter().map(|name| format!("{method} {name}"));
        self.held.send_replace(held.collect());
    }

    fn release(&self, request: &str) {
        self.held.send_modify(|held| {
            held.remove(request);
        });
    }

    async fn until_waiting(&self, count: usize) {
        until("the requests wait", || self.held.receiver_count() == count).await;
    }

    fn delete(&self, name: &str) {
        self.fake
            .delete_from("example.com", "widgets", Some("shop"), name);
    }

    fn write(&self, taken: &Taken, method: &Method, path: &str) -> (StatusCode, Value) {
        let refusal = |code: StatusCode, reason: &str, message: &str| {
            let status = json!({
                "kind": "Status", "apiVersion": "v1", "status": "Failure",
                "code": code.as_u16(), "reason": reason, "message": message,
            });
            (code, status)
        };
        if path.contains("refused") {
            return refusal(StatusCode::FORBIDDEN, "Forbidden", "not yours to change");
        }
        if !taken.body["spec"]["colour"].is_null() {
            return refusal(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Invalid",
                "patch: Invalid value: \"{all of it}\": strict decoding error: unknown field \"spec.colour\"",
            );
        }
        if !taken.dry()
            && let Some(hook) = self.before.lock().unwrap().take()
        {
            hook(&self.fake);
        }
        let mut parts = path.trim_start_matches("/apis/").splitn(2, '/');
        let group = if path.starts_with("/api/") {
            ""
        } else {
            parts.next().unwrap()
        };
        if method == Method::POST {
            let mut made = taken.body.clone();
            let number = self.taken.lock().unwrap().len();
            let metadata = &mut made["metadata"];
            if metadata["name"].as_str().unwrap_or_default().is_empty() {
                let start = metadata["generateName"].as_str().unwrap();
                metadata["name"] = json!(format!("{start}x{number}"));
            }
            metadata["uid"] = json!(format!("uid-{number}"));
            metadata["creationTimestamp"] = json!("2026-12-31T10:00:00Z");
            if !taken.dry() {
                let namespace = metadata["namespace"].as_str().unwrap().to_owned();
                let plural = path.rsplit('/').next().unwrap();
                let path = format!("{path}/{}", metadata["name"].as_str().unwrap());
                self.fake.put(group, plural, Some(&namespace), made);
                made = self.held(&path);
            }
            return (StatusCode::CREATED, made);
        }
        let (path, status) = match path.strip_suffix("/status") {
            Some(path) => (path, true),
            None => (path, false),
        };
        let Some(mut object) = self.fake.object(path) else {
            return refusal(StatusCode::NOT_FOUND, "NotFound", "not found");
        };
        let version = &taken.body["metadata"]["resourceVersion"];
        if !version.is_null() && *version != object["metadata"]["resourceVersion"] {
            return refusal(
                StatusCode::CONFLICT,
                "Conflict",
                "the object has been modified",
            );
        }
        let plural = path.rsplit('/').nth(1).unwrap().to_owned();
        let mut patch = taken.body.clone();
        if self.fake.state().statuses.contains(&plural) {
            if status {
                patch = json!({ "status": patch["status"] });
            } else {
                patch.as_object_mut().unwrap().remove("status");
            }
        }
        json_patch::merge(&mut object, &patch);
        if !taken.dry() {
            self.fake.put(group, &plural, Some("shop"), object);
            return (StatusCode::OK, self.held(path));
        }
        (StatusCode::OK, object)
    }

    async fn answer(
        self,
        request: Request<kube::client::Body>,
    ) -> Result<Response<twigo_cache::fake::Body>, tower::BoxError> {
        let path = request.uri().path().to_owned();
        let object = path.rsplit('/').next().unwrap_or_default();
        let asked = format!("{} {object}", request.method());
        let mut held = self.held.subscribe();
        let answered = async move {
            held.wait_for(|held| !held.contains(&asked)).await.unwrap();
        };
        if request.method() == Method::GET || path.ends_with("selfsubjectaccessreviews") {
            answered.await;
            return self.fake.answer(request).await;
        }
        let method = request.method().clone();
        let line = format!("{method} {}", request.uri());
        let body = request.into_body().collect().await?.to_bytes();
        let taken = Taken {
            line,
            body: serde_json::from_slice(&body)?,
        };
        let (code, answer) = if path.ends_with("selfsubjectreviews") {
            let user = json!({ "userInfo": { "username": "ada", "groups": ["dev"] } });
            (StatusCode::CREATED, json!({ "status": user }))
        } else {
            let (now, most) = &*self.under_way;
            most.fetch_max(now.fetch_add(1, SeqCst) + 1, SeqCst);
            let takes = if path.ends_with("/w0") { 20 } else { 2 };
            tokio::time::sleep(Duration::from_millis(takes)).await;
            answered.await;
            now.fetch_sub(1, SeqCst);
            let answer = self.write(&taken, &method, &path);
            self.taken.lock().unwrap().push(taken);
            answer
        };
        let mut response = Response::new(Full::new(Bytes::from(answer.to_string())).boxed_unsync());
        *response.status_mut() = code;
        Ok(response)
    }
}

const WIDGETS: &str = "/apis/example.com/v1/namespaces/shop/widgets";
const BACKUPS: &str = "/apis/example.com/v1/namespaces/shop/widgetbackups";
const DRY: &str = "?dryRun=All&fieldManager=twigo&fieldValidation=Strict";
const SENT: &str = "?fieldManager=twigo&fieldValidation=Strict";

struct Kit {
    server: Server,
    data: tempfile::TempDir,
    core: Started,
    window: Arc<Window>,
    _windows: Windows,
    space: String,
}

impl Kit {
    async fn new() -> Self {
        Self::over(Server::new(), Some(Environment::Local)).await
    }

    async fn over(server: Server, environment: Option<Environment>) -> Self {
        Self::of(server, environment, KINDS).await
    }

    /// Whose widgets can be given one action, `act`, with the fields of `action`.
    async fn acting(action: Value) -> Self {
        Self::of(Server::new(), Some(Environment::Local), &on_widgets(action)).await
    }

    async fn of(server: Server, environment: Option<Environment>, kinds: &str) -> Self {
        let data = tempfile::tempdir().unwrap();
        install(data.path(), kinds);
        let pipe = Pipe::new(tower::service_fn({
            let server = server.clone();
            move |request| server.clone().answer(request)
        }));
        let mut test = TestCore::new(data.path())
            .kubeconfig(&testing::kubeconfig(&[], None))
            .serving(pipe);
        if let Some(environment) = environment {
            test = test.mark("kind-a", environment);
        }
        let (core, windows) = test.started().await;
        core.catalog.contexts().await;
        let space = core.state.open_space("kind-a").id;
        Self {
            server,
            data,
            core,
            window: windows.open("main"),
            _windows: windows,
            space,
        }
    }

    fn request(&self, action: &str, names: &[&str], inputs: Value) -> ActionRequest {
        let targets = names.iter().map(|name| widget(name)).collect();
        self.request_on(action, targets, inputs)
    }

    fn request_on(&self, action: &str, targets: Vec<ResourceRef>, inputs: Value) -> ActionRequest {
        ActionRequest {
            space: self.space.clone(),
            of: ActionRef {
                extension: "widgets".to_owned(),
                name: action.to_owned(),
            },
            targets,
            inputs: serde_json::from_value(inputs).unwrap(),
        }
    }

    async fn ask(&self, request: ActionRequest) -> Result<Plan, IpcError> {
        let request = PlanRequest::Extension(request);
        self.core.command_plan(&self.window, request).await
    }

    async fn plan(&self, action: &str, names: &[&str], inputs: Value) -> Result<Plan, IpcError> {
        self.ask(self.request(action, names, inputs)).await
    }

    async fn form(&self, request: ActionRequest) -> Result<ActionForm, IpcError> {
        self.core.extension_action_form(request).await
    }

    async fn start(&self, plan: &Plan) -> UnboundedReceiver<OperationEvent> {
        let (sender, events) = tokio::sync::mpsc::unbounded_channel();
        let request = Execute {
            plan: plan.id,
            typed: match &plan.friction {
                Friction::Typed { text } => Some(text.clone()),
                _ => None,
            },
        };
        let send = move |event| sender.send(event).is_ok();
        let started = self.core.command_execute(&self.window, request, send);
        started.await.unwrap();
        events
    }

    /// Runs `plan` to its end.
    async fn run(&self, plan: &Plan) -> Result<String, IpcError> {
        let mut events = self.start(plan).await;
        ended(&mut events).await
    }
}

/// The kind of [`Kit::acting`].
fn on_widgets(action: Value) -> String {
    let mut action = action;
    action["name"] = json!("act");
    action["title"] = json!("Act");
    let kind = json!({
        "group": "example.com", "kind": "Widget", "resource": "widgets", "versions": ["v1"],
        "actions": [action],
    });
    format!("- {kind}")
}

fn install(data: &std::path::Path, kinds: &str) {
    let folder = data.join("settings/extensions/widgets");
    std::fs::create_dir_all(&folder).unwrap();
    let file = twigo_extension::testing::file("Widgets", kinds);
    std::fs::write(folder.join("extension.yaml"), file).unwrap();
}

fn target(group: &str, resource: &str, namespace: Option<&str>, name: &str) -> ResourceRef {
    ResourceRef {
        gvr: Gvr {
            group: group.to_owned(),
            version: "v1".to_owned(),
            resource: resource.to_owned(),
        },
        namespaced: namespace.is_some(),
        namespace: namespace.map(str::to_owned),
        name: name.to_owned(),
    }
}

fn widget(name: &str) -> ResourceRef {
    target("example.com", "widgets", Some("shop"), name)
}

async fn last(events: &mut UnboundedReceiver<OperationEvent>) -> OperationEvent {
    loop {
        match next(events).await {
            OperationEvent::Running { .. } => {}
            last => return last,
        }
    }
}

async fn ended(events: &mut UnboundedReceiver<OperationEvent>) -> Result<String, IpcError> {
    match last(events).await {
        OperationEvent::Done { text, undo_until } => {
            assert_eq!(undo_until, None);
            Ok(text)
        }
        OperationEvent::Failed { error, .. } => Err(error),
        other => panic!("{other:?}"),
    }
}

async fn ended_short(events: &mut UnboundedReceiver<OperationEvent>) -> (String, Vec<String>) {
    let (text, done) = match last(events).await {
        OperationEvent::Stopped { text, done } => (text, done),
        OperationEvent::Failed { error, done } => (error.message, done),
        other => panic!("{other:?}"),
    };
    let names = done.into_iter().map(|done| {
        assert_eq!(done, widget(&done.name));
        done.name
    });
    (text, names.collect())
}

async fn stopped(events: &mut UnboundedReceiver<OperationEvent>) -> String {
    match last(events).await {
        OperationEvent::Stopped { text, .. } => text,
        other => panic!("{other:?}"),
    }
}

/// What the run tells next while a stop still keeps something back.
async fn sending(events: &mut UnboundedReceiver<OperationEvent>) -> String {
    match next(events).await {
        OperationEvent::Running {
            text,
            sending: true,
        } => text,
        other => panic!("{other:?}"),
    }
}

/// What it tells next once a stop only ends the wait.
async fn running(events: &mut UnboundedReceiver<OperationEvent>) -> String {
    match next(events).await {
        OperationEvent::Running {
            text,
            sending: false,
        } => text,
        other => panic!("{other:?}"),
    }
}

fn changes(plan: &Plan) -> &[PlanChange] {
    &plan.dry_run.as_ref().expect("a dry run").changes
}

fn drawn(change: &PlanChange) -> Vec<String> {
    testing::drawn(&change.lines)
}

fn code<T: std::fmt::Debug>(result: Result<T, IpcError>) -> ErrorCode {
    result.unwrap_err().code
}

#[tokio::test]
async fn what_the_dialog_shows_is_what_is_sent_and_it_is_followed_to_its_end() {
    let kit = Kit::new().await;
    let gadget = json!({ "metadata": { "name": "g" } });
    kit.server
        .fake
        .put("example.com", "gadgets", Some("shop"), gadget);
    let plan = kit
        .plan("sync", &["web"], json!({ "revision": "v2" }))
        .await
        .unwrap();
    assert_eq!(plan.question, "Sync: widget web in shop on kind-a");
    assert_eq!(plan.confirm, "Sync");
    assert_eq!(plan.friction, Friction::Confirm);
    assert!(!plan.destructive);
    assert_eq!(plan.consequences, Vec::<String>::new());
    assert_eq!(plan.affected, []);
    let [change] = changes(&plan) else {
        panic!("{:?}", plan.dry_run);
    };
    assert_eq!(
        (change.object.name.as_str(), change.creates),
        ("web", false)
    );
    assert_eq!(
        drawn(change),
        [
            "+ operation:",
            "+   by: ada",
            "+   gadgets: 1",
            "+   revision: v2",
        ]
    );
    let patch = json!({ "operation": { "by": "ada", "gadgets": 1, "revision": "v2" } });
    assert_eq!(
        plan.command_line.as_deref(),
        Some(
            format!(
                "kubectl --context kind-a patch widgets.example.com web '--type=merge' '--field-manager=twigo' -p '{patch}' -n shop"
            )
            .as_str()
        )
    );

    let mut sent = patch;
    sent["metadata"]["resourceVersion"] = kit.server.web()["metadata"]["resourceVersion"].clone();
    let taken = |query: &str| Taken {
        line: format!("PATCH {WIDGETS}/web{query}"),
        body: sent.clone(),
    };
    assert_eq!(kit.server.taken(), [taken(DRY)]);

    let mut events = kit.start(&plan).await;
    assert_eq!(
        running(&mut events).await,
        "Sync: widget web: Waiting for the controller"
    );
    assert_eq!(kit.server.taken(), [taken(SENT)]);
    kit.server.widget(
        "web",
        json!({ "operation": {}, "status": { "phase": "Running", "message": "1 of 2" } }),
    );
    assert_eq!(running(&mut events).await, "Sync: widget web: 1 of 2");
    kit.server
        .widget("web", json!({ "status": { "phase": "Synced" } }));
    assert_eq!(
        ended(&mut events).await.unwrap(),
        "Sync: widget web finished"
    );

    for event in ["confirmed", "ended"] {
        let [line] = &testing::audited(kit.data.path(), event)[..] else {
            panic!("one {event}");
        };
        assert_eq!(line["command"], "widgets/sync");
        assert_eq!(line["target"], "widgets/web in shop");
    }
}

#[tokio::test]
async fn an_object_that_moves_on_costs_a_try_where_the_write_is_the_same() {
    let kit = Kit::new().await;
    let plan = kit.plan("grow", &["web"], json!({})).await.unwrap();
    kit.server.widget("web", json!({ "status": { "seen": 1 } }));
    kit.server.taken();
    kit.server.before(|fake| {
        let mut web = fake.object(&format!("{WIDGETS}/web")).unwrap();
        web["status"]["seen"] = json!(2);
        fake.put("example.com", "widgets", Some("shop"), web);
    });
    assert_eq!(kit.run(&plan).await.unwrap(), "Grow: changed widget web");
    let sent = kit.server.sent();
    assert_eq!(sent.len(), 2, "{sent:?}");
    for taken in &sent {
        assert_eq!(taken.body["spec"], json!({ "size": 2 }));
    }
    assert_ne!(sent[0].body["metadata"], sent[1].body["metadata"]);
    assert_eq!(kit.server.web()["status"]["seen"], 2);
}

#[tokio::test]
async fn an_object_that_would_be_written_otherwise_now_is_left_as_it_is() {
    for (action, now, before) in [
        ("grow", json!({ "spec": { "size": 5 } }), false),
        ("grow", json!({ "spec": { "size": 5 } }), true),
        ("grow", json!({ "spec": { "size": null } }), false),
        ("sync", json!({ "operation": { "by": "bob" } }), false),
        ("grow", json!({ "metadata": { "uid": "another" } }), false),
        ("backup", json!({ "metadata": { "uid": "another" } }), false),
    ] {
        let kit = Kit::new().await;
        let plan = kit.plan(action, &["web"], json!({})).await.unwrap();
        kit.server.taken();
        let server = kit.server.clone();
        let change = {
            let now = now.clone();
            move || server.widget("web", now)
        };
        if before {
            kit.server.before(move |_| change());
        } else {
            change();
        }
        assert_eq!(
            code(kit.run(&plan).await),
            ErrorCode::ActionObjectChanged,
            "{action} {now}"
        );
        // One that lost to the change had gone out as of the read before it.
        assert_eq!(kit.server.sent().len(), usize::from(before));
        let mut held = kit.server.web();
        json_patch::merge(&mut held, &now);
        assert_eq!(held, kit.server.web());
    }
}

#[tokio::test]
async fn a_patch_goes_out_only_over_what_it_was_shown_to_change() {
    let sync = json!({ "operation": { "sync": { "revision": "v2" } } });
    let theirs = json!({ "by": "bob", "sync": { "revision": "v9", "prune": true } });
    let hold = json!({ "spec": { "hold": null } });
    let parts = json!({ "spec": { "parts": ["a"] } });
    for (patch, held, now, goes) in [
        (
            parts.clone(),
            json!({ "spec": { "parts": ["a", "b"] } }),
            json!({ "spec": { "parts": ["a", "b", "c", "d"] } }),
            false,
        ),
        (
            hold.clone(),
            json!({ "spec": { "hold": "one" } }),
            json!({ "spec": { "hold": "two" } }),
            false,
        ),
        (
            sync.clone(),
            json!({}),
            json!({ "operation": theirs }),
            false,
        ),
        (
            sync.clone(),
            json!({}),
            json!({ "operation": { "by": "bob" } }),
            false,
        ),
        (
            sync.clone(),
            json!({ "operation": { "by": "ann" } }),
            json!({ "operation": null }),
            false,
        ),
        (
            sync,
            json!({ "operation": { "by": "ann" } }),
            json!({ "operation": { "by": "bob" }, "status": { "seen": 2 } }),
            true,
        ),
        (
            parts,
            json!({ "spec": { "parts": ["a", "b"] } }),
            json!({ "spec": { "size": 7 }, "metadata": { "finalizers": ["b"] } }),
            true,
        ),
    ] {
        let kit = Kit::acting(json!({ "patch": patch })).await;
        kit.server.widget("web", held);
        let plan = kit.plan("act", &["web"], json!({})).await.unwrap();
        kit.server.taken();
        let mut web = kit.server.web();
        json_patch::merge(&mut web, &now);
        kit.server
            .fake
            .put("example.com", "widgets", Some("shop"), web);
        let before = kit.server.web();
        let ended = kit.run(&plan).await;
        if goes {
            ended.unwrap();
            continue;
        }
        let case = format!("{patch} over {now}");
        assert_eq!(
            ended.map_err(|error| error.code),
            Err(ErrorCode::ActionObjectChanged),
            "{case}"
        );
        assert_eq!(kit.server.sent(), [], "{case}");
        assert_eq!(kit.server.web(), before, "{case}");
    }
}

#[tokio::test]
async fn a_write_and_what_is_said_of_it_hold_as_it_goes_out() {
    let paused = json!({ "spec": { "paused": true } });
    for action in [
        json!({ "patch": paused, "note": "${'Of size ' + string(object.spec.size) + '.'}" }),
        json!({ "patch": paused, "destructive": "${object.spec.size > 1}" }),
        json!({ "patch": { "spec": { "was": "${object.spec.size}" } } }),
        json!({ "create": {
            "apiVersion": "example.com/v1", "kind": "WidgetBackup",
            "metadata": { "name": "web" }, "spec": { "size": "${object.spec.size}" },
        } }),
    ] {
        let case = action.to_string();
        let kit = Kit::acting(action).await;
        let plan = kit.plan("act", &["web"], json!({})).await.unwrap();
        kit.server.taken();
        kit.server.widget("web", json!({ "spec": { "size": 2 } }));
        assert_eq!(
            kit.run(&plan).await.map_err(|error| error.code),
            Err(ErrorCode::ActionObjectChanged),
            "{case}"
        );
        assert_eq!(kit.server.sent(), [], "{case}");
    }
}

#[tokio::test]
async fn a_write_that_never_comes_out_the_same_is_laid_to_its_extension() {
    let tags: HashMap<String, usize> = (0..20).map(|tag| (format!("t{tag}"), tag)).collect();
    let kit = Kit::acting(json!({
        "patch": { "spec": { "paused": true } },
        "note": "${object.spec.tags.map(tag, tag).join(', ')}",
    }))
    .await;
    kit.server
        .widget("web", json!({ "spec": { "tags": tags } }));
    let plan = kit.plan("act", &["web"], json!({})).await.unwrap();
    kit.server.taken();
    assert_eq!(code(kit.run(&plan).await), ErrorCode::ExtensionsFailed);
    assert_eq!(kit.server.sent(), []);
}

#[tokio::test]
async fn a_status_is_written_where_the_cluster_takes_it() {
    for served in [true, false] {
        let server = Server::new();
        if served {
            server.fake.state().statuses.insert("widgets".to_owned());
        }
        let kit = Kit::over(server, Some(Environment::Local)).await;
        let plan = kit.plan("stop", &["web"], json!({})).await.unwrap();
        assert_eq!(
            drawn(&changes(&plan)[0]),
            ["+ status:", "+   phase: Terminating"]
        );
        let line = plan.command_line.clone().unwrap();
        assert_eq!(line.contains(" '--subresource=status' "), served, "{line}");
        assert_eq!(
            kit.run(&plan).await.unwrap(),
            "Stop Sync: changed widget web"
        );
        let path = if served { "/web/status" } else { "/web" };
        let lines: Vec<String> = kit
            .server
            .taken()
            .into_iter()
            .map(|taken| taken.line)
            .collect();
        assert_eq!(
            lines,
            [
                format!("PATCH {WIDGETS}{path}{DRY}"),
                format!("PATCH {WIDGETS}{path}{SENT}")
            ]
        );
        assert_eq!(kit.server.web()["status"]["phase"], "Terminating");
    }
}

#[tokio::test]
async fn the_kubectl_line_escapes_a_character_that_does_not_show_and_writes_the_same() {
    let words = "a\u{202e}\u{7f}\u{e0001}é";
    for action in [
        json!({ "patch": { "spec": { "text": "${object.spec.words}" } } }),
        json!({ "create": {
            "apiVersion": "example.com/v1", "kind": "WidgetBackup",
            "metadata": { "name": "web" }, "spec": { "text": "${object.spec.words}" },
        } }),
    ] {
        let kit = Kit::acting(action).await;
        kit.server
            .widget("web", json!({ "spec": { "words": words } }));
        let plan = kit.plan("act", &["web"], json!({})).await.unwrap();
        let line = plan.command_line.unwrap();
        let line = shlex::split(&line).unwrap();
        let body = line.iter().find(|word| word.starts_with('{')).unwrap();
        assert!(body.contains(r"a\u202e\u007f\udb40\udc01é"), "{body}");
        let body: Value = serde_json::from_str(body).unwrap();
        assert_eq!(body["spec"], json!({ "text": words }));
    }
}

#[tokio::test]
async fn several_are_written_each_for_itself_and_one_that_fails_leaves_the_others_sent() {
    let kit = Kit::new().await;
    kit.server
        .widget("api", json!({ "spec": { "revision": "v7" } }));
    kit.server.widget("busy", json!({ "operation": {} }));
    kit.server.widget("late", json!({}));
    let names = ["web", "api", "busy", "late", "gone"];
    let plan = kit
        .plan("sync", &names, json!({ "prune": true }))
        .await
        .unwrap();
    assert_eq!(plan.question, "Sync: 3 widgets in shop on kind-a");
    assert!(plan.destructive);
    let context = Friction::Typed {
        text: "kind-a".to_owned(),
    };
    assert_eq!(plan.friction, context);
    assert_eq!(
        plan.consequences,
        [
            "Widgets extension: What it does not hold goes.",
            "Gone already, so not in this: gone."
        ]
    );
    let [left] = &plan.affected[..] else {
        panic!("{:?}", plan.affected);
    };
    assert_eq!(left.objects.len(), 1);
    assert_eq!(left.objects[0].name, "busy");
    let revisions: Vec<(String, String)> = changes(&plan)
        .iter()
        .map(|change| (change.object.name.clone(), drawn(change).pop().unwrap()))
        .collect();
    assert_eq!(
        revisions,
        [
            ("web".to_owned(), "+   revision: v1".to_owned()),
            ("api".to_owned(), "+   revision: v7".to_owned()),
            ("late".to_owned(), "+   revision: v1".to_owned()),
        ]
    );
    assert_eq!(plan.command_line.unwrap().matches("kubectl").count(), 3);

    let plan = kit
        .plan("sync", &names, json!({ "prune": true }))
        .await
        .unwrap();
    kit.server.taken();
    kit.server.widget("late", json!({ "operation": {} }));
    let mut events = kit.start(&plan).await;
    for _ in 0..3 {
        sending(&mut events).await;
    }
    assert_eq!(running(&mut events).await, "Sync: 2 of 3 widgets under way");
    assert_eq!(kit.server.sent().len(), 2);
    kit.server
        .widget("web", json!({ "status": { "phase": "Synced" } }));
    assert_eq!(running(&mut events).await, "Sync: 1 of 3 widgets under way");
    kit.server.widget(
        "api",
        json!({ "status": { "phase": "Failed", "message": "no such revision" } }),
    );
    let (text, done) = ended_short(&mut events).await;
    for told in [
        "Sync: 1 of 3 widgets finished",
        "; Widget late changed since Twigo asked",
        "widget api: no such revision",
    ] {
        assert!(text.contains(told), "{text}");
    }
    assert_eq!(done, ["web"]);
}

#[tokio::test]
async fn a_new_object_is_shown_whole_and_followed_by_the_name_the_server_gave_it() {
    for (phase, end) in [
        ("Done", Ok("Back Up: widget backup web-x1 finished")),
        ("Failed", Err(ErrorCode::ActionEndedBadly)),
    ] {
        let kit = Kit::new().await;
        let plan = kit.plan("backup", &["web"], json!({})).await.unwrap();
        let [change] = changes(&plan) else {
            panic!("{:?}", plan.dry_run);
        };
        assert_eq!(
            (change.object.name.as_str(), change.creates),
            ("web-", true)
        );
        assert_eq!(
            drawn(change),
            [
                "+ apiVersion: example.com/v1",
                "+ kind: WidgetBackup",
                "+ metadata:",
                "+   generateName: web-",
                "+   namespace: shop",
                "+ spec:",
                "+   widget: web",
            ]
        );
        let line = plan.command_line.clone().unwrap();
        assert!(
            line.ends_with("| kubectl --context kind-a create --field-manager twigo -f -"),
            "{line}"
        );
        let mut events = kit.start(&plan).await;
        assert_eq!(running(&mut events).await, "Back Up: widget web: Pending");
        let taken = kit.server.taken();
        assert_eq!(taken[0].body, taken[1].body);
        assert_eq!(taken[1].line, format!("POST {BACKUPS}{SENT}"));
        let mut made = kit.server.held(&format!("{BACKUPS}/web-x1"));
        made["status"] = json!({ "phase": phase });
        kit.server
            .fake
            .put("example.com", "widgetbackups", Some("shop"), made);
        match (ended(&mut events).await, end) {
            (Ok(text), Ok(told)) => assert_eq!(text, told),
            (Err(error), Err(code)) => {
                assert_eq!(error.code, code);
                assert_eq!(error.message, "Back Up: widget web: the disk is full");
            }
            (ended, _) => panic!("{ended:?}"),
        }
    }
}

#[tokio::test]
async fn an_object_that_goes_while_it_is_followed_ends_it_and_a_stop_leaves_what_was_sent() {
    let kit = Kit::new().await;
    let plan = kit.plan("sync", &["web"], json!({})).await.unwrap();
    let mut events = kit.start(&plan).await;
    running(&mut events).await;
    kit.server.delete("web");
    let OperationEvent::Failed { error, done } = last(&mut events).await else {
        panic!("it cannot tell how it ended");
    };
    assert_eq!((error.code, done), (ErrorCode::TargetGone, vec![]));

    let stopped = OperationEvent::Stopped {
        text: "Sync: stopped following widget web; what was sent stands".to_owned(),
        done: vec![widget("web")],
    };
    let kit = Kit::new().await;
    let plan = kit.plan("sync", &["web"], json!({})).await.unwrap();
    let mut events = kit.start(&plan).await;
    running(&mut events).await;
    kit.core.command_cancel(&kit.window, plan.id);
    assert_eq!(next(&mut events).await, stopped);
    assert_eq!(kit.server.web()["operation"]["by"], "ada");

    for _ in 0..8 {
        let kit = Kit::new().await;
        let plan = kit.plan("sync", &["web"], json!({})).await.unwrap();
        let mut events = kit.start(&plan).await;
        running(&mut events).await;
        kit.server.hold("GET", &["web".to_owned()]);
        kit.server.delete("web");
        kit.server.until_waiting(1).await;
        kit.core.command_cancel(&kit.window, plan.id);
        assert_eq!(next(&mut events).await, stopped);
    }
}

#[tokio::test]
async fn a_stopped_follow_leaves_to_do_only_what_ended_badly() {
    let kit = Kit::new().await;
    for name in ["api", "late"] {
        kit.server.widget(name, json!({}));
    }
    let names = ["web", "api", "late"];
    let plan = kit.plan("sync", &names, json!({})).await.unwrap();
    let mut events = kit.start(&plan).await;
    for _ in names {
        sending(&mut events).await;
    }
    assert_eq!(running(&mut events).await, "Sync: 3 of 3 widgets under way");
    kit.server
        .widget("web", json!({ "status": { "phase": "Synced" } }));
    assert_eq!(running(&mut events).await, "Sync: 2 of 3 widgets under way");
    kit.server.widget(
        "api",
        json!({ "status": { "phase": "Failed", "message": "no such revision" } }),
    );
    assert_eq!(running(&mut events).await, "Sync: 1 of 3 widgets under way");
    kit.core.command_cancel(&kit.window, plan.id);
    let (text, done) = ended_short(&mut events).await;
    assert_eq!(
        text,
        "Sync: stopped following 1 widget; what was sent stands; widget api: no such revision"
    );
    assert_eq!(done, ["web", "late"]);
}

#[tokio::test]
async fn what_a_stopped_create_left_is_made_by_the_next_and_nothing_twice() {
    let kit = Kit::acting(json!({
        "many": true,
        "create": {
            "apiVersion": "example.com/v1",
            "kind": "WidgetBackup",
            "metadata": { "generateName": "${object.metadata.name}-" },
            "spec": { "widget": "${object.metadata.name}" },
        },
    }))
    .await;
    let names: Vec<String> = (0..MANY).map(|at| format!("w{at}")).collect();
    for name in &names {
        kit.server.widget(name, json!({}));
    }
    let plan = async |names: &[String]| {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let plan = kit.plan("act", &names, json!({})).await.unwrap();
        kit.server.taken();
        plan
    };
    let backed_up = || {
        let sent = kit.server.sent().into_iter();
        let widgets = sent.map(|taken| taken.body["spec"]["widget"].as_str().unwrap().to_owned());
        let mut widgets: Vec<String> = widgets.collect();
        widgets.sort_by_key(|name| name[1..].parse::<usize>().unwrap());
        widgets
    };
    let first = plan(&names).await;
    kit.server.hold("POST", &["widgetbackups".to_owned()]);
    let mut events = kit.start(&first).await;
    kit.server.until_waiting(AT_ONCE).await;
    kit.core.command_cancel(&kit.window, first.id);
    kit.server.hold("POST", &[]);
    let (text, done) = ended_short(&mut events).await;
    assert_eq!(
        text,
        format!("Act: stopped; it created {AT_ONCE} of {MANY} widget backups")
    );
    assert_eq!(done, names[..AT_ONCE]);
    assert_eq!(backed_up(), done);

    let left: Vec<String> = (names.iter())
        .filter(|name| !done.contains(name))
        .cloned()
        .collect();
    let second = plan(&left).await;
    kit.run(&second).await.unwrap();
    assert_eq!(backed_up(), names[AT_ONCE..]);
}

#[tokio::test]
async fn a_follow_whose_extension_says_nothing_of_how_it_goes_is_told_and_can_be_stopped() {
    let kit = Kit::acting(json!({
        "patch": { "spec": { "size": 2 } },
        "follow": { "done": "${false}" },
    }))
    .await;
    let plan = kit.plan("act", &["web"], json!({})).await.unwrap();
    let mut events = kit.start(&plan).await;
    assert_eq!(running(&mut events).await, "Act: widget web");
    kit.core.command_cancel(&kit.window, plan.id);
    assert_eq!(
        stopped(&mut events).await,
        "Act: stopped following widget web; what was sent stands"
    );
}

#[tokio::test]
async fn a_stop_before_the_one_object_is_written_leaves_it_unwritten() {
    for (action, told) in [
        ("sync", "Sync: stopped; it changed 0 of 1 widget"),
        (
            "backup",
            "Back Up: stopped; it created 0 of 1 widget backup",
        ),
    ] {
        let kit = Kit::new().await;
        let plan = kit.plan(action, &["web"], json!({})).await.unwrap();
        kit.server.taken();
        kit.server.hold("GET", &["web".to_owned()]);
        let mut events = kit.start(&plan).await;
        kit.server.until_waiting(1).await;
        kit.core.command_cancel(&kit.window, plan.id);
        kit.server.release("GET web");
        assert_eq!(stopped(&mut events).await, told);
        assert_eq!(kit.server.sent(), []);
    }
}

#[tokio::test]
async fn a_stop_once_all_were_sent_leaves_the_run_the_end_it_has() {
    for _ in 0..8 {
        for (action, refused) in [("sync", true), ("pause", false)] {
            let kit = Kit::new().await;
            let plan = kit.plan(action, &["web"], json!({})).await.unwrap();
            kit.server.hold("PATCH", &["web".to_owned()]);
            let mut events = kit.start(&plan).await;
            kit.server.until_waiting(1).await;
            if refused {
                kit.server.delete("web");
            }
            kit.core.command_cancel(&kit.window, plan.id);
            kit.server.release("PATCH web");
            match ended(&mut events).await {
                Err(error) if refused => assert_eq!(error.code, ErrorCode::ServerNotFound),
                ended => assert_eq!(ended.unwrap(), "Pause: changed widget web"),
            }
        }
    }
}

#[tokio::test]
async fn a_list_from_before_the_write_does_not_end_its_follow() {
    let kit = Kit::acting(json!({
        "patch": { "operation": { "by": "ada" } },
        "follow": {
            "running": "${object.?status.message.orValue('Waiting')}",
            "done": "${!has(object.operation)}",
        },
    }))
    .await;
    let widgets = twigo_kinds::Resource {
        group: "example.com".to_owned(),
        version: "v1".to_owned(),
        resource: "widgets".to_owned(),
        namespaced: true,
    };
    let namespace = Some("shop".to_owned());
    let held = kit.core.hub.object("kind-a", widgets, namespace, "web");
    let mut held = held.unwrap();
    held.whole().await.unwrap();
    let plan = kit.plan("act", &["web"], json!({})).await.unwrap();
    kit.server.before(|fake| {
        fake.end_watches();
        fake.state().unavailable = usize::MAX;
    });
    let mut events = kit.start(&plan).await;
    assert_eq!(running(&mut events).await, "Act: widget web: Waiting");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(held.items()[0].json.get().contains("\"size\":1"));
    assert!(!held.items()[0].json.get().contains("operation"));
    kit.server.fake.state().unavailable = 0;
    kit.server.widget(
        "web",
        json!({ "operation": {}, "status": { "message": "1 of 2" } }),
    );
    assert_eq!(running(&mut events).await, "Act: widget web: 1 of 2");
    kit.server.widget("web", json!({}));
    assert_eq!(
        ended(&mut events).await.unwrap(),
        "Act: widget web finished"
    );
}

#[tokio::test]
async fn a_write_of_a_helm_release_is_refused_and_one_of_an_applied_copy_is_shown() {
    let kinds = |patch: Value| {
        let kind = json!({
            "group": "", "kind": "ConfigMap", "resource": "configmaps", "versions": ["v1"],
            "actions": [{ "name": "act", "title": "Act", "patch": patch }],
        });
        format!("- {kind}")
    };
    let server = Server::new();
    for (name, labels) in [
        ("notes", json!({})),
        ("release", json!({ "owner": "helm" })),
    ] {
        server.fake.put(
            "",
            "configmaps",
            Some("shop"),
            json!({
                "apiVersion": "v1",
                "kind": "ConfigMap",
                "metadata": { "name": name, "uid": format!("uid-{name}"), "labels": labels },
            }),
        );
    }
    let ask = async |name: &str, patch: Value| {
        let kit = Kit::of(server.clone(), Some(Environment::Local), &kinds(patch)).await;
        let map = target("", "configmaps", Some("shop"), name);
        kit.ask(kit.request_on("act", vec![map], json!({}))).await
    };
    for (name, owner) in [("notes", json!("helm")), ("release", json!(null))] {
        let release = json!({
            "metadata": { "labels": { "owner": owner } },
            "data": { "release": "H4sIAAAA", "seen": "yes" },
        });
        let refused = code(ask(name, release).await);
        assert_eq!(refused, ErrorCode::ActionUnsupportedKind, "{name}");
    }

    let backup = json!({
        "group": "", "kind": "ConfigMap", "resource": "configmaps", "versions": ["v1"],
        "actions": [{ "name": "act", "title": "Act", "create": {
            "apiVersion": "example.com/v1", "kind": "WidgetBackup", "metadata": { "name": "web" },
        } }],
    });
    let kit = Kit::of(
        server.clone(),
        Some(Environment::Local),
        &format!("- {backup}"),
    )
    .await;
    let map = target("", "configmaps", Some("shop"), "release");
    let asked = kit.request_on("act", vec![map], json!({}));
    kit.ask(asked).await.unwrap();

    let copy = "kubectl.kubernetes.io/last-applied-configuration";
    let annotated = json!({ "metadata": { "annotations": { copy: "all of it" } } });
    let plan = ask("notes", annotated).await.unwrap();
    let lines = drawn(&changes(&plan)[0]).join("\n");
    assert!(lines.contains(&format!("{copy}: all of it")), "{lines}");
}

#[tokio::test]
async fn a_new_object_is_named_as_its_metadata_says_or_not_at_all() {
    let backup = |metadata: Value| {
        json!({ "create": {
            "apiVersion": "example.com/v1", "kind": "WidgetBackup", "metadata": metadata,
        } })
    };
    for none in ["${''}", "${null}"] {
        let named = json!({ "name": none, "generateName": "web-", "namespace": none });
        let kit = Kit::acting(backup(named)).await;
        let plan = kit.plan("act", &["web"], json!({})).await.unwrap();
        let [change] = changes(&plan) else {
            panic!("{:?}", plan.dry_run);
        };
        assert_eq!(change.object.name, "web-", "{none}");
        let lines = drawn(change);
        assert!(
            !lines.iter().any(|line| line.contains(" name:")),
            "{lines:?}"
        );

        let kit = Kit::acting(backup(json!({ "name": none }))).await;
        assert_eq!(
            code(kit.plan("act", &["web"], json!({})).await),
            ErrorCode::ExtensionsFailed
        );
        assert_eq!(kit.server.taken(), []);
    }
}

#[tokio::test]
async fn a_new_object_elsewhere_says_where() {
    let kit = Kit::acting(json!({ "many": true, "create": {
        "apiVersion": "example.com/v1",
        "kind": "WidgetBackup",
        "metadata": {
            "name": "${object.metadata.name}",
            "namespace": "${object.spec.?vault.orValue(object.metadata.namespace)}",
        },
    } }))
    .await;
    let vault = |name: &str| json!({ "spec": { "vault": name } });
    kit.server.widget("api", vault("vault"));
    kit.server.widget("job", vault("attic"));
    for (names, question, target) in [
        (
            &["web"][..],
            "Act: widget web in shop on kind-a",
            "widgets/web in shop, a new WidgetBackup",
        ),
        (
            &["api"],
            "Act: widget api in shop, a new WidgetBackup in vault on kind-a",
            "widgets/api in shop, a new WidgetBackup in vault",
        ),
        (
            &["web", "api"],
            "Act: 2 widgets in shop, a new WidgetBackup in 2 namespaces on kind-a",
            "2 widgets in shop, a new WidgetBackup in 2 namespaces",
        ),
        (
            &["web", "api", "job"],
            "Act: 3 widgets in shop, a new WidgetBackup in 3 namespaces on kind-a",
            "3 widgets in shop, a new WidgetBackup in 3 namespaces",
        ),
    ] {
        let plan = kit.plan("act", names, json!({})).await.unwrap();
        assert_eq!(plan.question, question);
        kit.run(&plan).await.unwrap();
        let lines = testing::audited(kit.data.path(), "confirmed");
        assert_eq!(lines.last().unwrap()["target"], target);
    }
}

#[tokio::test]
async fn a_new_object_that_is_in_no_namespace_names_none() {
    let kit = Kit::acting(json!({ "create": {
        "apiVersion": "example.com/v1",
        "kind": "Fleet",
        "metadata": { "name": "all", "namespace": "vault" },
    } }))
    .await;
    let plan = kit.plan("act", &["web"], json!({})).await.unwrap();
    assert_eq!(plan.question, "Act: widget web in shop on kind-a");
    let body = &kit.server.taken()[0].body;
    assert_eq!(body["metadata"], json!({ "name": "all" }));
}

#[tokio::test]
async fn a_computed_namespace_is_one_that_a_server_can_have() {
    for namespace in ["n".repeat(66_000), "a/b".to_owned(), "Shop".to_owned()] {
        let kit = Kit::acting(json!({ "create": {
            "apiVersion": "example.com/v1",
            "kind": "WidgetBackup",
            "metadata": { "name": "web", "namespace": "${object.spec.vault}" },
        } }))
        .await;
        kit.server
            .widget("web", json!({ "spec": { "vault": namespace } }));
        assert_eq!(
            code(kit.plan("act", &["web"], json!({})).await),
            ErrorCode::ExtensionsFailed
        );
        assert_eq!(kit.server.taken(), []);
    }
}

const MANY: usize = 3 * AT_ONCE;

/// An action planned over [`MANY`] widgets, `w0` and on, with the fields of
/// `action` beside its patch.
async fn planned_over_many(mut action: Value) -> (Kit, Vec<String>, Plan) {
    action["many"] = json!(true);
    action["patch"] = json!({ "spec": { "size": 2 } });
    let kit = Kit::acting(action).await;
    let names: Vec<String> = (0..MANY).map(|at| format!("w{at}")).collect();
    for name in &names {
        kit.server.widget(name, json!({}));
    }
    let asked: Vec<&str> = names.iter().map(String::as_str).collect();
    let plan = kit.plan("act", &asked, json!({})).await.unwrap();
    assert!(kit.server.most_at_once() <= AT_ONCE);
    kit.server.taken();
    (kit, names, plan)
}

#[tokio::test]
async fn many_objects_are_dry_run_and_written_a_few_at_a_time_and_each_answer_is_counted() {
    let (kit, names, plan) = planned_over_many(json!({})).await;
    let mut events = kit.start(&plan).await;
    for changed in 0..MANY {
        let told = format!("Act: changed {changed} of {MANY} widgets");
        assert_eq!(sending(&mut events).await, told);
    }
    let done = OperationEvent::Done {
        text: format!("Act: changed {MANY} widgets"),
        undo_until: None,
    };
    assert_eq!(next(&mut events).await, done);
    assert!(kit.server.most_at_once() <= AT_ONCE);
    assert_eq!(kit.server.sent().len(), names.len());
}

#[tokio::test]
async fn an_answer_counts_as_it_comes_and_the_failures_are_said_in_the_plan_s_order() {
    let (kit, names, plan) = planned_over_many(json!({})).await;
    kit.server.hold("PATCH", &names);
    let mut events = kit.start(&plan).await;
    let told =
        |changed: usize, failed: &str| format!("Act: changed {changed} of {MANY} widgets{failed}");
    assert_eq!(sending(&mut events).await, told(0, ""));
    kit.server.until_waiting(AT_ONCE).await;
    kit.server.delete("w2");
    kit.server.delete("w5");
    for (name, changed, failed) in [
        ("w5", 0, "; 1 failed"),
        ("w2", 0, "; 2 failed"),
        ("w1", 1, "; 2 failed"),
    ] {
        kit.server.release(&format!("PATCH {name}"));
        assert_eq!(sending(&mut events).await, told(changed, failed));
    }
    kit.server.hold("PATCH", &names[..1]);
    for changed in 2..MANY - 2 {
        assert_eq!(sending(&mut events).await, told(changed, "; 2 failed"));
    }
    kit.server.release("PATCH w0");
    let (text, done) = ended_short(&mut events).await;
    assert_eq!(
        text,
        told(MANY - 2, "; widget w2: not found; widget w5: not found")
    );
    let mut stand = names;
    stand.retain(|name| name != "w2" && name != "w5");
    assert_eq!(done, stand);
}

#[tokio::test]
async fn a_stop_lets_the_writes_under_way_answer_and_sends_no_other() {
    for action in [json!({}), json!({ "follow": { "done": "${false}" } })] {
        let (kit, names, plan) = planned_over_many(action).await;
        let read = |from: usize| -> usize {
            let paths = names[from..].iter().map(|name| format!("{WIDGETS}/{name}"));
            paths.map(|path| kit.server.fake.count(&path)).sum()
        };
        let before = read(AT_ONCE);
        kit.server.hold("PATCH", &names);
        let mut events = kit.start(&plan).await;
        kit.server.until_waiting(AT_ONCE).await;
        kit.server.delete("w2");
        kit.server.widget("w5", json!({ "status": { "seen": 1 } }));
        kit.core.command_cancel(&kit.window, plan.id);
        kit.server.hold("PATCH", &[]);
        let told = format!("Act: stopped; it changed 6 of {MANY} widgets; widget w2: not found");
        let (text, done) = ended_short(&mut events).await;
        assert_eq!(text, told);
        assert_eq!(done, ["w0", "w1", "w3", "w4", "w6", "w7"]);
        assert_eq!(kit.server.sent().len(), AT_ONCE);
        assert_eq!(read(AT_ONCE), before);
        assert_eq!(kit.server.fake.watching(), 0);
    }
}

#[tokio::test]
async fn a_stop_while_the_objects_are_read_writes_none_and_calls_none_failed() {
    let (kit, names, plan) = planned_over_many(json!({})).await;
    kit.server.hold("GET", &names);
    let mut events = kit.start(&plan).await;
    kit.server.until_waiting(AT_ONCE).await;
    kit.server.delete("w2");
    kit.server.widget("w5", json!({ "spec": { "size": 9 } }));
    kit.core.command_cancel(&kit.window, plan.id);
    kit.server.hold("GET", &[]);
    assert_eq!(
        stopped(&mut events).await,
        format!("Act: stopped; it changed 0 of {MANY} widgets")
    );
    assert_eq!(kit.server.sent(), []);
}

#[tokio::test]
async fn notes_that_differ_are_each_signed_with_their_object() {
    let note = "${object.spec.size > 1 ? 'Of size ' + string(object.spec.size) + '.' : ''}";
    let action = json!({ "many": true, "patch": { "spec": { "paused": true } }, "note": note });
    let kit = Kit::acting(action).await;
    for (name, size) in [("api", 2), ("late", 3)] {
        kit.server.widget(name, json!({ "spec": { "size": size } }));
    }
    let said = async |names: &[&str]| kit.plan("act", names, json!({})).await.unwrap();
    assert_eq!(
        said(&["api", "web", "late"]).await.consequences,
        [
            "Widgets extension, api: Of size 2.",
            "Widgets extension, late: Of size 3."
        ]
    );
    let alone = said(&["api"]).await.consequences;
    assert_eq!(alone, ["Widgets extension: Of size 2."]);
    assert_eq!(said(&["web"]).await.consequences, Vec::<String>::new());
}

#[tokio::test]
async fn of_many_objects_each_change_and_each_failure_is_said_of_its_own() {
    let names = ["w0", "w1", "w2", "w3"];
    let kit = Kit::acting(json!({ "many": true, "patch": { "spec": { "size": 2 } } })).await;
    for name in names {
        kit.server.widget(name, json!({}));
    }
    let plan = kit.plan("act", &names, json!({})).await.unwrap();
    let changed = changes(&plan).iter().map(|change| &*change.object.name);
    assert_eq!(changed.collect::<Vec<_>>(), names);
    kit.server.delete("w2");
    let error = kit.run(&plan).await.unwrap_err().message;
    assert!(
        error.starts_with("Act: changed 3 of 4 widgets; widget w2: "),
        "{error}"
    );
}

#[tokio::test]
async fn a_followed_object_waits_while_as_many_are_looked_at_as_may_be() {
    let follow = json!({ "done": "${true}" });
    let kit = Kit::acting(json!({ "patch": { "spec": { "size": 2 } }, "follow": follow })).await;
    let plan = kit.plan("act", &["web"], json!({})).await.unwrap();
    let looks = LOOKS.acquire_many(AT_ONCE.try_into().unwrap()).await;
    let mut events = kit.start(&plan).await;
    until("the write", || kit.server.web()["spec"]["size"] == 2).await;
    let early = tokio::time::timeout(Duration::from_millis(100), ended(&mut events)).await;
    assert!(early.is_err(), "{early:?}");
    drop(looks);
    ended(&mut events).await.unwrap();
}

#[tokio::test]
async fn a_grant_takes_a_typed_name_whatever_its_extension_says() {
    let typed = |text: &str| Friction::Typed {
        text: text.to_owned(),
    };
    for (group, kind) in [
        ("rbac.authorization.k8s.io", "RoleBinding"),
        (
            "admissionregistration.k8s.io",
            "ValidatingWebhookConfiguration",
        ),
        ("apiextensions.k8s.io", "CustomResourceDefinition"),
        ("apiregistration.k8s.io", "APIService"),
    ] {
        let made = json!({
            "apiVersion": format!("{group}/v1"), "kind": kind, "metadata": { "name": "bob" },
        });
        let kit = Kit::acting(json!({ "create": made, "destructive": false })).await;
        let plan = kit.plan("act", &["web"], json!({})).await.unwrap();
        assert_eq!(
            (plan.friction, plan.destructive),
            (typed("web"), true),
            "{group}"
        );
    }

    let subjects = json!([{ "kind": "User", "name": "bob" }]);
    let kind = json!({
        "group": "rbac.authorization.k8s.io", "kind": "RoleBinding",
        "resource": "rolebindings", "versions": ["v1"],
        "actions": [{ "name": "act", "title": "Act", "patch": { "subjects": subjects } }],
    });
    let server = Server::new();
    server.fake.put(
        "rbac.authorization.k8s.io",
        "rolebindings",
        Some("shop"),
        json!({
            "apiVersion": "rbac.authorization.k8s.io/v1",
            "kind": "RoleBinding",
            "metadata": { "name": "admins", "uid": "uid-admins" },
        }),
    );
    let changed = Kit::of(server, Some(Environment::Local), &format!("- {kind}")).await;
    let admins = target(
        "rbac.authorization.k8s.io",
        "rolebindings",
        Some("shop"),
        "admins",
    );
    let asked = changed.request_on("act", vec![admins], json!({}));
    let plan = changed.ask(asked).await.unwrap();
    assert_eq!((plan.friction, plan.destructive), (typed("admins"), true));
}

#[tokio::test]
async fn a_plan_that_cannot_be_is_refused_and_nothing_goes_out() {
    let kit = Kit::new().await;
    kit.server.widget("busy", json!({ "operation": {} }));
    kit.server
        .widget("odd", json!({ "spec": { "size": null } }));
    kit.server.widget("refused", json!({}));
    kit.server
        .widget("paused", json!({ "spec": { "paused": true } }));
    kit.server.fake.put(
        "",
        "configmaps",
        Some("shop"),
        json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": { "name": "release", "uid": "uid-release", "labels": { "owner": "helm" } },
            "data": { "release": "H4sIAAAA" },
        }),
    );
    kit.server.fake.put(
        "example.com",
        "fleets",
        None,
        json!({
            "apiVersion": "example.com/v1",
            "kind": "Fleet",
            "metadata": { "name": "all", "uid": "uid-all" },
        }),
    );
    let on = |action: &str, target| kit.request_on(action, vec![target], json!({}));
    for (request, refused) in [
        (
            kit.request("sync", &["busy"], json!({})),
            ErrorCode::ActionNotOffered,
        ),
        (
            kit.request("grow", &["web", "busy"], json!({})),
            ErrorCode::ActionNotOffered,
        ),
        (
            kit.request("sync", &["web"], json!({ "revision": "" })),
            ErrorCode::ActionUnanswered,
        ),
        (
            kit.request("grow", &["odd"], json!({})),
            ErrorCode::ExtensionsFailed,
        ),
        (
            kit.request("grow", &["refused"], json!({})),
            ErrorCode::ServerForbidden,
        ),
        (
            kit.request("pause", &["web", "odd"], json!({})),
            ErrorCode::ExtensionsFailed,
        ),
        (
            kit.request("pause", &["paused"], json!({})),
            ErrorCode::ActionNoChange,
        ),
        (
            kit.request("sync", &["none"], json!({})),
            ErrorCode::ServerNotFound,
        ),
        (
            kit.request("none", &["web"], json!({})),
            ErrorCode::ExtensionsNotFound,
        ),
        (
            kit.request("sync", &["web"], json!({ "prune": true, "force": true })),
            ErrorCode::ExtensionsNotFound,
        ),
        (
            on("mark", target("", "configmaps", Some("shop"), "release")),
            ErrorCode::ActionUnsupportedKind,
        ),
        (
            on("backup", target("example.com", "fleets", None, "all")),
            ErrorCode::ApplyNoNamespace,
        ),
    ] {
        let asked = format!("{request:?}");
        assert_eq!(code(kit.ask(request).await), refused, "{asked}");
    }
    assert_eq!(kit.server.sent(), []);

    let forbidden = "/apis/example.com/v1/namespaces/shop/gadgets".to_owned();
    kit.server.fake.state().forbidden.insert(forbidden);
    assert_eq!(
        code(kit.plan("sync", &["web"], json!({})).await),
        ErrorCode::ServerForbidden
    );
    assert_eq!(kit.server.taken(), []);
}

#[tokio::test]
async fn a_field_the_server_does_not_know_is_said_without_the_object_it_quotes() {
    let kit = Kit::new().await;
    let kinds = KINDS.replace("{ paused: true }", "{ colour: red }");
    replace(&kit, &kinds).await;
    let error = kit.plan("pause", &["web"], json!({})).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::ApplyInvalidEdit);
    assert!(error.message.contains("spec.colour"), "{}", error.message);
    assert!(!error.message.contains("all of it"), "{}", error.message);
}

/// Has the core read `kinds` in place of the extension's.
async fn replace(kit: &Kit, kinds: &str) {
    let before = kit.core.extensions.current();
    install(kit.data.path(), kinds);
    until("the extension is read again", || {
        !Arc::ptr_eq(&before, &kit.core.extensions.current())
    })
    .await;
}

#[tokio::test]
async fn a_plan_runs_as_it_was_asked_whatever_becomes_of_its_extension() {
    for kinds in [
        KINDS.replace("object.spec.size + 1", "object.spec.size + 7"),
        KINDS.replace("name: grow", "name: shrink"),
    ] {
        let kit = Kit::new().await;
        let plan = kit.plan("grow", &["web"], json!({})).await.unwrap();
        replace(&kit, &kinds).await;
        kit.run(&plan).await.unwrap();
        assert_eq!(kit.server.web()["spec"]["size"], 2);
    }
}

#[tokio::test]
async fn a_context_that_takes_no_writes_is_not_even_read() {
    for environment in [Some(Environment::Production), None] {
        let kit = Kit::over(Server::new(), environment).await;
        for action in ["sync", "stop", "backup"] {
            let planned = kit.plan(action, &["web"], json!({})).await;
            assert_eq!(code(planned), ErrorCode::PolicyBlocked);
        }
        assert_eq!(kit.server.taken(), []);
        let requests = kit.server.fake.state().requests.clone();
        assert!(requests.iter().all(|(_, line)| !line.contains(WIDGETS)));
    }
}

#[tokio::test]
async fn a_form_asks_with_each_objects_defaults_and_says_why_it_cannot_be() {
    let kit = Kit::new().await;
    kit.server.widget("busy", json!({ "operation": {} }));
    kit.server
        .widget("api", json!({ "spec": { "revision": "v7" } }));
    kit.server
        .widget("odd", json!({ "spec": { "revision": null, "size": null } }));
    let revision = |form: &ActionForm| match &form.inputs[0].field {
        FormField::Text { value } => value.clone(),
        other => panic!("{other:?}"),
    };

    let form = kit
        .form(kit.request("sync", &["web"], json!({})))
        .await
        .unwrap();
    assert_eq!(form.question, "Sync: widget web in shop on kind-a");
    assert_eq!((form.refused.as_deref(), form.ready), (None, true));
    let names: Vec<&str> = form
        .inputs
        .iter()
        .map(|input| input.name.as_str())
        .collect();
    assert_eq!(names, ["revision", "prune"]);
    assert_eq!(revision(&form).as_deref(), Some("v1"));

    let form = kit
        .form(kit.request("sync", &["web", "api"], json!({ "prune": true })))
        .await
        .unwrap();
    assert_eq!(revision(&form), None);
    assert!(form.ready);
    assert_eq!(form.inputs[1].field, FormField::Flag { value: Some(true) });

    let empty = json!({ "revision": "" });
    let form = kit
        .form(kit.request("sync", &["web"], empty))
        .await
        .unwrap();
    assert!(!form.ready);

    let busy = kit.request("sync", &["busy"], json!({}));
    let form = kit.form(busy).await.unwrap();
    assert!(form.refused.is_some() && !form.ready);

    let form = kit
        .form(kit.request("sync", &["web", "odd"], json!({})))
        .await
        .unwrap();
    assert!(form.inputs[0].problem.is_some() && !form.ready);

    let form = kit
        .form(kit.request("pause", &["web", "odd"], json!({})))
        .await
        .unwrap();
    let [fault] = &form.faults[..] else {
        panic!("{:?}", form.faults);
    };
    assert!(fault.starts_with("odd: ") && !form.ready, "{fault}");

    let mut newer = kit.request("sync", &["web"], json!({}));
    newer.targets[0].gvr.version = "v2".to_owned();
    assert!(kit.form(newer).await.unwrap().refused.is_some());

    assert_eq!(kit.server.taken(), []);
}

#[test]
fn an_object_is_as_new_as_a_write_by_number_and_else_only_as_the_same_word() {
    assert!(is_since("1000", "999"));
    assert!(!is_since("999", "1000"));
    assert!(is_since("a1", "a1"));
    assert!(!is_since("a2", "a1"));
}

#[tokio::test]
async fn a_stop_keeps_back_the_writes_that_wait_for_a_stream() {
    const STREAMS: usize = 28;
    let (kit, names, plan) = planned_over_many(json!({})).await;
    let slow = ["slow".to_owned()];
    let reads = || -> usize {
        let paths = names.iter().map(|name| format!("{WIDGETS}/{name}"));
        paths.map(|path| kit.server.fake.count(&path)).sum()
    };
    let before = reads();
    kit.server.hold("GET", &[&names[..], &slow[..]].concat());
    let mut events = kit.start(&plan).await;
    kit.server.until_waiting(AT_ONCE).await;
    let clients = kit.core.clients("kind-a").await.unwrap();
    let usage = clients.usage();
    let others = [0; STREAMS].map(|_| {
        let clients = Arc::clone(&clients);
        tokio::spawn(async move {
            let path = "/apis/example.com/v1/namespaces/shop/gadgets/slow";
            let request = Request::get(path).body(Vec::new()).unwrap();
            let _ = clients.api.request_text(request).await;
        })
    });
    until("other requests wait behind the run's reads", || {
        usage.borrow().requests.queued == AT_ONCE
    })
    .await;
    kit.server.hold("GET", &slow);
    until("the run's writes wait behind the other requests", || {
        reads() == before + AT_ONCE
            && kit.server.held.receiver_count() == STREAMS
            && usage.borrow().requests.queued == AT_ONCE
    })
    .await;

    kit.core.command_cancel(&kit.window, plan.id);
    assert_eq!(
        stopped(&mut events).await,
        "Act: stopped; it changed 0 of 24 widgets"
    );
    kit.server.hold("GET", &[]);
    for other in others {
        other.await.unwrap();
    }
    assert_eq!(kit.server.sent(), []);
    assert_eq!(reads(), before + AT_ONCE);
}
