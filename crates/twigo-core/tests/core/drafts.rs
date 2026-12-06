//! An agent's `diff` over the cache's fake API server, which answers a dry
//! run of a patch and notes every request it sees: what a refusal sends is
//! proven by what the server saw.
//!
//! cargo test -p twigo-core --test core drafts::

use std::sync::{Arc, Mutex};
use std::time::Duration;

use http::StatusCode;
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use twigo_core::testing::{self, audited, typed};
use twigo_core::{Started, Window, Windows};
use twigo_ipc::mcp::{
    DiffAction, DiffArgs, DiffOutcome, DiffResult, FIELD, InvalidField, NAME, NAMESPACE, NESTING,
    OPERATIONS, OpenArgs, OpenResult, OpenView, VALUE,
};
use twigo_ipc::{
    AgentEvent, ApplyConflict, ApplyPreviewed, ApplyRequest, ApplyStrategy, BlockReason, Draft,
    DraftId, DraftOpened, Environment, ErrorCode, Execute, Gvr, IpcError, McpClientContext,
    Namespaces, OpenDraft, Opening, OperationEvent, Plan, PlanRequest, PreviewId,
};
use twigo_policy::{ClientId, Steward};

const WAIT: Duration = Duration::from_secs(5);
const READ: &str = "/api/v1/namespaces/a/configmaps/settings";
const APPLY: &str = "PATCH /api/v1/namespaces/a/configmaps/settings?&dryRun=All&fieldManager=twigo&fieldValidation=Strict";
const CREATE: &str =
    "POST /api/v1/namespaces/a/configmaps?dryRun=All&fieldManager=twigo&fieldValidation=Strict";

struct World {
    cluster: testing::Cluster,
    data: tempfile::TempDir,
    core: Started,
    windows: Windows,
    window: Arc<Window>,
    heard: UnboundedReceiver<AgentEvent>,
    mine: ClientId,
}

impl World {
    async fn new(namespaces: Namespaces) -> Self {
        let cluster = testing::Cluster::default();
        cluster.deployment();
        let data = tempfile::tempdir().unwrap();
        let (core, windows) = cluster
            .core(&testing::kubeconfig(&[], None), data.path())
            .await;
        let mine = Self::client(&core, "mine", namespaces).await;
        let window = windows.open("main");
        let (send, heard) = unbounded_channel();
        core.follow_agents(&window, move |event| send.send(event).is_ok());
        cluster.sent();
        Self {
            cluster,
            data,
            core,
            windows,
            window,
            heard,
            mine,
        }
    }

    async fn client(core: &Started, label: &str, namespaces: Namespaces) -> ClientId {
        let steward = Steward::of(core.policy());
        let digest = testing::digest(core, "kind-a").await;
        let client = steward.make_client(label).unwrap();
        steward
            .give(client, "kind-a", digest, namespaces, false)
            .unwrap();
        client
    }

    async fn diff(&self, args: DiffArgs) -> Result<DiffResult, IpcError> {
        self.diff_as(self.mine, args).await
    }

    async fn diff_as(&self, client: ClientId, args: DiffArgs) -> Result<DiffResult, IpcError> {
        typed(self.core.agent(client, 1).diff(args).await)
    }

    async fn draft(&self, args: DiffArgs) -> DraftId {
        match self.diff(args).await.unwrap().outcome {
            DiffOutcome::Changed { draft, .. } => draft,
            outcome => panic!("{outcome:?}"),
        }
    }

    fn told(&mut self) -> Vec<AgentEvent> {
        let mut told = Vec::new();
        while let Ok(event) = self.heard.try_recv() {
            if matches!(
                event,
                AgentEvent::Drafted { .. } | AgentEvent::DraftEnded { .. }
            ) {
                told.push(event);
            }
        }
        told
    }

    async fn ended(&mut self) -> DraftId {
        let ended = async {
            loop {
                if let AgentEvent::DraftEnded { id } = self.heard.recv().await.unwrap() {
                    return id;
                }
            }
        };
        tokio::time::timeout(WAIT, ended).await.unwrap()
    }

    fn sent(&self) -> Vec<String> {
        self.cluster.sent()
    }

    fn writable(&self) {
        self.core
            .policy()
            .set_environment("kind-a", Some(Environment::Local))
            .unwrap();
    }

    async fn opened(&self, id: DraftId) -> DraftOpened {
        self.core.draft_open(OpenDraft { id }).await.unwrap()
    }

    async fn preview(&self, request: ApplyRequest) -> Result<ApplyPreviewed, IpcError> {
        self.core.apply_preview(&self.window, request).await
    }

    async fn plan(&self, preview: PreviewId) -> Plan {
        let request = PlanRequest::Apply {
            space: "kind-a".to_owned(),
            preview,
        };
        self.core.command_plan(&self.window, request).await.unwrap()
    }

    async fn run(&self, plan: &Plan) -> OperationEvent {
        let (send, mut events) = unbounded_channel();
        let execute = Execute {
            plan: plan.id,
            typed: None,
        };
        self.core
            .command_execute(&self.window, execute, move |event| send.send(event).is_ok())
            .await
            .unwrap();
        let ended = async {
            loop {
                match events.recv().await.unwrap() {
                    OperationEvent::Running { .. } => {}
                    ended => return ended,
                }
            }
        };
        tokio::time::timeout(WAIT, ended).await.unwrap()
    }
}

fn applying(opened: &DraftOpened, edited: Value, draft: DraftId) -> ApplyRequest {
    ApplyRequest {
        space: opened.space.clone(),
        opened: opened.opened.clone(),
        edited,
        force: false,
        drop: Vec::new(),
        draft: Some(draft),
    }
}

fn ready(answer: Result<ApplyPreviewed, IpcError>) -> PreviewId {
    match answer {
        Ok(ApplyPreviewed::Ready { id, .. }) => id,
        answer => panic!("{answer:?}"),
    }
}

fn proposed(world: &World) -> Vec<Value> {
    audited(world.data.path(), "confirmed")
        .into_iter()
        .map(|line| line["proposed"].clone())
        .collect()
}

fn update(kind: &str, name: &str, patch: Value) -> DiffArgs {
    DiffArgs {
        context: "kind-a".to_owned(),
        action: DiffAction::Update,
        manifest: None,
        kind: Some(kind.to_owned()),
        namespace: Some("a".to_owned()),
        name: Some(name.to_owned()),
        patch: serde_json::from_value(patch).unwrap(),
    }
}

fn create(manifest: Value) -> DiffArgs {
    let Value::Object(manifest) = manifest else {
        unreachable!()
    };
    DiffArgs {
        context: "kind-a".to_owned(),
        action: DiffAction::Create,
        manifest: Some(manifest),
        kind: None,
        namespace: None,
        name: None,
        patch: Vec::new(),
    }
}

fn config_map(namespace: &str, name: &str) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {"name": name, "namespace": namespace},
        "data": {"k": "v"},
    })
}

fn stage(world: &World, spec: Value) {
    world.cluster.fake.put(
        "apiregistration.k8s.io",
        "apiservices",
        None,
        json!({
            "apiVersion": "apiregistration.k8s.io/v1",
            "kind": "APIService",
            "metadata": {"name": "v1alpha1.kwok.x-k8s.io"},
            "spec": {"group": "kwok.x-k8s.io", "version": "v1alpha1", "groupPriorityMinimum": 1000, "versionPriority": 15},
        }),
    );
    world.cluster.fake.put(
        "kwok.x-k8s.io",
        "stages",
        None,
        json!({
            "apiVersion": "kwok.x-k8s.io/v1alpha1",
            "kind": "Stage",
            "metadata": {"name": "db"},
            "spec": spec,
        }),
    );
}

fn replicas(count: u32) -> DiffArgs {
    update(
        "deployments",
        "web",
        json!([{"op": "replace", "path": "/spec/replicas", "value": count}]),
    )
}

fn status(code: u16, reason: &str, causes: Value) -> Value {
    json!({
        "kind": "Status",
        "apiVersion": "v1",
        "status": "Failure",
        "message": "the server's own words",
        "reason": reason,
        "details": {"causes": causes},
        "code": code,
    })
}

fn dry_runs(sent: &[String]) -> usize {
    sent.iter()
        .filter(|line| !line.starts_with('/') && line.contains("dryRun=All"))
        .count()
}

fn config_maps(sent: &[String]) -> Vec<&String> {
    sent.iter()
        .filter(|line| line.contains("/namespaces/a/configmaps"))
        .collect()
}

fn writes(sent: &[String]) -> Vec<&String> {
    sent.iter()
        .filter(|line| !line.starts_with('/') && !line.contains("dryRun=All"))
        .collect()
}

fn ids(told: &[AgentEvent]) -> Vec<(&str, DraftId)> {
    told.iter()
        .map(|event| match event {
            AgentEvent::Drafted { draft } => ("drafted", draft.id),
            AgentEvent::DraftEnded { id } => ("ended", *id),
            _ => unreachable!(),
        })
        .collect()
}

#[tokio::test]
async fn a_create_and_an_update_answer_changed_and_keep_a_draft_a_following_page_hears() {
    let mut world = World::new(Namespaces::All).await;
    let operations = json!([{"op": "replace", "path": "/spec/replicas", "value": 3}]);

    let updated = world.diff(replicas(3)).await.unwrap();

    let DiffOutcome::Changed {
        action,
        changes,
        ignored,
        strategy,
        warnings,
        draft,
    } = updated.outcome
    else {
        panic!("{:?}", updated.outcome);
    };
    assert_eq!(action, DiffAction::Update);
    assert_eq!(serde_json::to_value(&changes).unwrap(), operations);
    assert_eq!(
        (ignored, strategy, warnings),
        (Vec::new(), ApplyStrategy::ServerSideApply, 0)
    );
    let sent = world.sent();
    assert_eq!(dry_runs(&sent), 1, "{sent:?}");
    let reads = sent
        .iter()
        .filter(|line| *line == "/apis/apps/v1/namespaces/a/deployments/web")
        .count();
    assert_eq!(reads, 1, "{sent:?}");
    assert_eq!(writes(&sent), Vec::<&String>::new());
    let told = world.told();
    let [AgentEvent::Drafted { draft: heard }] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(
        *heard,
        Draft {
            id: draft,
            client: world.mine.to_string(),
            label: "mine".to_owned(),
            context: "kind-a".to_owned(),
            action: DiffAction::Update,
            gvr: Gvr {
                group: "apps".to_owned(),
                version: "v1".to_owned(),
                resource: "deployments".to_owned(),
            },
            namespace: Some("a".to_owned()),
            name: "web".to_owned(),
            at: heard.at,
        }
    );
    let kept = world.core.draft(draft).unwrap();
    let opened = kept.opened.unwrap();
    assert_eq!(opened.base["spec"]["replicas"], 2);
    assert_eq!(opened.lock, opened.base["metadata"]["resourceVersion"]);
    assert_eq!(kept.edited["spec"]["replicas"], 3);
    assert_eq!(kept.session, 1);

    let manifest = config_map("a", "settings");
    let created = world.diff(create(manifest.clone())).await.unwrap();

    let DiffOutcome::Changed {
        action,
        changes,
        draft: made,
        ..
    } = created.outcome
    else {
        panic!("{:?}", created.outcome);
    };
    assert_eq!(action, DiffAction::Create);
    let mut applied = json!({});
    json_patch::patch(
        &mut applied,
        &serde_json::from_value::<json_patch::Patch>(serde_json::to_value(&changes).unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(applied, manifest);
    let sent = world.sent();
    assert_eq!(config_maps(&sent), [READ, APPLY, CREATE]);
    assert_eq!(writes(&sent), Vec::<&String>::new());
    let told = world.told();
    let [AgentEvent::Drafted { draft: heard }] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(
        (
            heard.id,
            heard.action,
            &*heard.gvr.resource,
            heard.namespace.as_deref(),
            &*heard.name
        ),
        (
            made,
            DiffAction::Create,
            "configmaps",
            Some("a"),
            "settings"
        )
    );
    let kept = world.core.draft(made).unwrap();
    assert_eq!(kept.opened, None);
    assert_eq!(kept.edited, manifest);
    let lines = audited(world.data.path(), "mcp");
    let lines: Vec<(&Value, &Value, &Value)> = lines
        .iter()
        .map(|line| (&line["tool"], &line["diff"], &line["draft"]))
        .collect();
    assert_eq!(
        lines,
        [
            (&json!("diff"), &json!("changed"), &json!(draft.to_string())),
            (&json!("diff"), &json!("changed"), &json!(made.to_string())),
        ]
    );
}

#[tokio::test]
async fn an_unchanged_diff_sends_no_dry_run_and_keeps_no_draft() {
    let mut world = World::new(Namespaces::All).await;

    let answered = world.diff(replicas(2)).await.unwrap();

    assert_eq!(
        answered.outcome,
        DiffOutcome::Unchanged {
            ignored: Vec::new()
        }
    );
    assert_eq!(dry_runs(&world.sent()), 0);
    assert_eq!(world.told(), []);
    let line = audited(world.data.path(), "mcp").pop().unwrap();
    assert_eq!(
        (&line["diff"], &line["draft"]),
        (&json!("unchanged"), &Value::Null)
    );
}

#[tokio::test]
async fn a_second_diff_of_one_object_ends_the_first_draft() {
    let mut world = World::new(Namespaces::All).await;
    let first = world.draft(replicas(3)).await;
    let other = world.draft(create(config_map("a", "settings"))).await;
    world.told();

    let second = world.draft(replicas(4)).await;

    assert_eq!(ids(&world.told()), [("ended", first), ("drafted", second)]);
    assert_eq!(world.core.draft(first), None);
    assert!(world.core.draft(other).is_some());
}

#[tokio::test]
async fn a_client_s_draft_past_the_twentieth_ends_its_oldest() {
    let mut world = World::new(Namespaces::All).await;
    let theirs = World::client(&world.core, "theirs", Namespaces::All).await;
    let kept = world
        .diff_as(theirs, create(config_map("a", "theirs")))
        .await
        .unwrap();
    let mut drafts = Vec::new();
    for index in 0..20 {
        drafts.push(
            world
                .draft(create(config_map("a", &format!("c{index}"))))
                .await,
        );
    }
    world.told();

    let last = world.draft(create(config_map("a", "c20"))).await;

    assert_eq!(
        ids(&world.told()),
        [("ended", drafts[0]), ("drafted", last)]
    );
    let DiffOutcome::Changed { draft: theirs, .. } = kept.outcome else {
        panic!("{:?}", kept.outcome);
    };
    assert!(world.core.draft(theirs).is_some());
    assert!(drafts[1..].iter().all(|id| world.core.draft(*id).is_some()));
}

#[tokio::test]
async fn ending_a_draft_tells_every_page_once() {
    let mut world = World::new(Namespaces::All).await;
    let ended = world.draft(replicas(3)).await;
    let kept = world.draft(create(config_map("a", "settings"))).await;
    world.told();

    world.core.end_draft(ended);
    world.core.end_draft(ended);

    assert_eq!(ids(&world.told()), [("ended", ended)]);
    assert_eq!(world.core.draft(ended), None);
    assert!(world.core.draft(kept).is_some());
}

#[tokio::test]
async fn forgetting_the_client_withdrawing_its_grant_and_moving_the_context_end_its_drafts() {
    let mut world = World::new(Namespaces::All).await;
    let forgotten = world.draft(replicas(3)).await;
    world.told();

    world
        .core
        .mcp_client_forget(&world.mine.to_string())
        .unwrap();

    assert_eq!(ids(&world.told()), [("ended", forgotten)]);
    let withdrawn = World::client(&world.core, "withdrawn", Namespaces::All).await;
    let draft = match world.diff_as(withdrawn, replicas(3)).await.unwrap().outcome {
        DiffOutcome::Changed { draft, .. } => draft,
        outcome => panic!("{outcome:?}"),
    };
    world.told();
    world
        .core
        .mcp_grant_withdraw(McpClientContext {
            client: withdrawn.to_string(),
            context: "kind-a".to_owned(),
        })
        .unwrap();
    assert_eq!(ids(&world.told()), [("ended", draft)]);
    let moving = World::client(&world.core, "moving", Namespaces::All).await;
    let draft = match world.diff_as(moving, replicas(3)).await.unwrap().outcome {
        DiffOutcome::Changed { draft, .. } => draft,
        outcome => panic!("{outcome:?}"),
    };
    let elsewhere = testing::kubeconfig(&[], None).replace("fake.invalid", "elsewhere.invalid");
    std::fs::write(world.data.path().join("config"), elsewhere).unwrap();

    assert_eq!(world.ended().await, draft);
    assert_eq!(world.core.draft(draft), None);
}

#[tokio::test]
async fn a_context_that_comes_to_reach_another_cluster_during_the_dry_run_keeps_no_draft() {
    let mut world = World::new(Namespaces::All).await;
    let before = testing::digest(&world.core, "kind-a").await;
    let (entered, entering) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (entered, released) = (Mutex::new(Some(entered)), Mutex::new(released));
    let fake = world.cluster.fake.clone();
    world.core.before_agent_work(move |_| {
        let dry_run = fake
            .state()
            .requests
            .iter()
            .any(|(_, sent)| sent.starts_with("PATCH "));
        if dry_run && let Some(entered) = entered.lock().unwrap().take() {
            entered.send(()).unwrap();
            released.lock().unwrap().recv().unwrap();
        }
    });
    let moving = async {
        entering.await.unwrap();
        let elsewhere = testing::kubeconfig(&[], None).replace("fake.invalid", "elsewhere.invalid");
        std::fs::write(world.data.path().join("config"), elsewhere).unwrap();
        let moved = async {
            while testing::digest(&world.core, "kind-a").await == before {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(WAIT, moved).await.unwrap();
        release.send(()).unwrap();
    };

    let (diffed, ()) = tokio::join!(world.diff(replicas(3)), moving);

    assert_eq!(diffed.unwrap_err().code, ErrorCode::DraftGone);
    assert_eq!(world.told(), []);
    let line = audited(world.data.path(), "mcp").pop().unwrap();
    assert!(line["draft"].is_null(), "{line}");
}

#[tokio::test]
async fn a_context_the_kubeconfig_no_longer_names_ends_its_drafts() {
    let mut world = World::new(Namespaces::All).await;
    let draft = world.draft(replicas(3)).await;
    let gone = testing::kubeconfig(&[], None).replace(
        "- name: kind-a\n  context: { cluster: fake, user: nobody }\n",
        "",
    );
    std::fs::write(world.data.path().join("config"), gone).unwrap();

    assert_eq!(world.ended().await, draft);
    assert_eq!(world.core.draft(draft), None);
}

#[tokio::test]
async fn a_page_that_starts_following_hears_the_kept_drafts_oldest_first() {
    let world = World::new(Namespaces::All).await;
    let first = world.draft(create(config_map("a", "first"))).await;
    let second = world.draft(replicas(3)).await;

    let later = world.windows.open("later");
    let (send, mut heard) = unbounded_channel();
    world
        .core
        .follow_agents(&later, move |event| send.send(event).is_ok());

    let mut told = Vec::new();
    while let Ok(event) = heard.try_recv() {
        told.push(event);
    }
    assert_eq!(ids(&told), [("drafted", first), ("drafted", second)]);
}

#[tokio::test]
async fn a_refused_diff_sends_no_dry_run_and_keeps_no_draft() {
    let mut world = World::new(Namespaces::Only(["a".to_owned()].into())).await;
    let copy = "kapp.k14s.io/original";
    let mut web = world
        .cluster
        .fake
        .object("/apis/apps/v1/namespaces/a/deployments/web")
        .unwrap();
    web["metadata"]["annotations"] = json!({copy: "{\"spec\":{\"replicas\":1}}", "team": "x"});
    world
        .cluster
        .fake
        .put("apps", "deployments", Some("a"), web);
    world.cluster.fake.put(
        "",
        "secrets",
        Some("a"),
        json!({"apiVersion": "v1", "kind": "Secret", "metadata": {"name": "s", "namespace": "a"}, "data": {"k": "dg=="}}),
    );
    let mut release = config_map("a", "web.v1");
    release["metadata"]["labels"] = json!({"owner": "helm", "name": "web"});
    world
        .cluster
        .fake
        .put("", "configmaps", Some("a"), release.clone());
    let mut tiller = config_map("a", "db.v1");
    tiller["metadata"]["labels"] = json!({"OWNER": "TILLER", "NAME": "db"});
    tiller["data"] = json!({"release": "H4sIAAAAAAAA"});
    world
        .cluster
        .fake
        .put("", "configmaps", Some("a"), tiller.clone());
    tiller["metadata"]["name"] = json!("db.v2");
    let mut labelled = config_map("a", "labelled");
    labelled["metadata"]["labels"] = json!({"tier": "db"});
    world
        .cluster
        .fake
        .put("", "configmaps", Some("a"), labelled);
    let secret =
        json!({"apiVersion": "v1", "kind": "Secret", "metadata": {"name": "t", "namespace": "a"}});
    let mut spelled = secret.clone();
    spelled["apiVersion"] = json!("/v1");
    let mut nameless = config_map("a", "c");
    nameless["metadata"]
        .as_object_mut()
        .unwrap()
        .remove("namespace");
    let masked = format!("/metadata/annotations/{}", copy.replace('/', "~1"));
    let deployment = |patch: Value| update("deployments", "web", patch);
    let mut elsewhere = update(
        "deployments",
        "web",
        json!([{"op": "remove", "path": "/spec/replicas"}]),
    );
    elsewhere.context = "kind-b".to_owned();
    let existing = json!({"apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": "web", "namespace": "a"}});
    world.cluster.refuse_writes(
        StatusCode::CONFLICT,
        status(
            409,
            "Conflict",
            json!([{"reason": "FieldManagerConflict", "message": "conflict with \"helm\"", "field": ".data.release"}]),
        ),
    );
    world.sent();

    for (args, code) in [
        (
            update("secrets", "s", json!([{"op": "remove", "path": "/data/k"}])),
            ErrorCode::DraftSecret,
        ),
        (create(secret), ErrorCode::DraftSecret),
        (create(spelled), ErrorCode::DraftSecret),
        (create(release.clone()), ErrorCode::DraftSecret),
        (create(tiller), ErrorCode::DraftSecret),
        (
            update(
                "configmaps",
                "db.v1",
                json!([{"op": "add", "path": "/data/x", "value": "y"}]),
            ),
            ErrorCode::DraftSecret,
        ),
        (
            update(
                "configmaps",
                "labelled",
                json!([
                    {"op": "add", "path": "/metadata/labels/owner", "value": "helm"},
                    {"op": "replace", "path": "/data/k", "value": "w"},
                ]),
            ),
            ErrorCode::DraftSecret,
        ),
        (create(config_map("a", "web.v1")), ErrorCode::DraftExists),
        (create(existing), ErrorCode::DraftExists),
        (
            update(
                "configmaps",
                "web.v1",
                json!([{"op": "add", "path": "/data/x", "value": "y"}]),
            ),
            ErrorCode::DraftSecret,
        ),
        (
            deployment(json!([{"op": "test", "path": masked, "value": "{}"}])),
            ErrorCode::DraftMasked,
        ),
        (
            deployment(json!([{"op": "copy", "from": masked, "path": "/metadata/labels"}])),
            ErrorCode::DraftMasked,
        ),
        (
            deployment(json!([{"op": "move", "from": masked, "path": "/metadata/labels"}])),
            ErrorCode::DraftMasked,
        ),
        (
            deployment(json!([{"op": "add", "path": format!("{masked}/x"), "value": "y"}])),
            ErrorCode::DraftMasked,
        ),
        (
            deployment(json!([{"op": "replace", "path": "/metadata/annotations", "value": {}}])),
            ErrorCode::DraftMasked,
        ),
        (
            deployment(json!([{"op": "remove", "path": "/metadata"}])),
            ErrorCode::DraftMasked,
        ),
        (
            deployment(json!([{"op": "test", "path": "/metadata/annotations/team", "value": "y"}])),
            ErrorCode::DraftTestFailed,
        ),
        (
            deployment(json!([{"op": "remove", "path": "/spec/paused"}])),
            ErrorCode::DraftInvalidPatch,
        ),
        (
            deployment(json!([{"op": "replace", "path": "/metadata/name", "value": "api"}])),
            ErrorCode::ApplyWrongTarget,
        ),
        (create(nameless), ErrorCode::ApplyNoNamespace),
        (create(config_map("b", "c")), ErrorCode::PolicyBlocked),
        (elsewhere, ErrorCode::PolicyBlocked),
    ] {
        let what = format!("{args:?}");

        let refused = world.diff(args).await.unwrap_err();

        assert_eq!(refused.code, code, "{what}: {refused:?}");
        if let Some(blocked) = refused.blocked {
            assert_eq!(blocked.reason, BlockReason::NoGrant, "{what}");
        }
        let sent = world.sent();
        assert_eq!(dry_runs(&sent), 0, "{what}: {sent:?}");
        assert_eq!(writes(&sent), Vec::<&String>::new(), "{what}");
        assert!(
            !sent.iter().any(|line| line.contains("/namespaces/b/")
                || line.contains("/secrets")
                || line.contains("/configmaps/c")),
            "{what}: {sent:?}"
        );
    }
    assert_eq!(world.told(), []);
    let lines = audited(world.data.path(), "mcp");
    assert!(
        lines
            .iter()
            .all(|line| line["draft"].is_null() && line["diff"].is_null())
    );
    let blocked: Vec<_> = lines
        .iter()
        .filter(|line| line["outcome"] == "refused")
        .map(|line| &line["reason"])
        .collect();
    assert_eq!(blocked, [&json!("noGrant"), &json!("noGrant")], "{lines:?}");
}

#[tokio::test]
async fn an_insert_or_a_removal_in_a_list_that_holds_a_hidden_value_is_refused() {
    const HIDDEN: &str = "c4n4ry-shifted-9d2e";
    let mut world = World::new(Namespaces::All).await;
    let mut web = world
        .cluster
        .fake
        .object("/apis/apps/v1/namespaces/a/deployments/web")
        .unwrap();
    web["spec"]["template"]["spec"]["containers"] = json!([
        {"name": "app", "image": "app:1"},
        {"name": "sidecar", "image": "sidecar:1", "livenessProbe": {"httpGet": {"port": 80, "httpHeaders": [{"name": "Authorization", "value": HIDDEN}]}}},
    ]);
    world
        .cluster
        .fake
        .put("apps", "deployments", Some("a"), web);
    stage(
        &world,
        json!({"objects": [
            {"apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": "c"}, "data": {"k": "v"}},
            {"apiVersion": "v1", "kind": "Secret", "metadata": {"name": "s"}, "data": {"password": HIDDEN}},
        ]}),
    );
    let containers = "/spec/template/spec/containers";
    let header = |at: usize| format!("{containers}/{at}/livenessProbe/httpGet/httpHeaders/0");
    let first = json!({"op": "add", "path": format!("{containers}/0"), "value": {"name": "first", "image": "first:1"}});
    let deployment = |patch: Value| update("deployments", "web", patch);
    world.sent();

    for args in [
        deployment(
            json!([first, {"op": "replace", "path": format!("{}/name", header(2)), "value": "X-Visible"}]),
        ),
        deployment(
            json!([first, {"op": "test", "path": format!("{}/value", header(2)), "value": HIDDEN}]),
        ),
        deployment(json!([
            {"op": "remove", "path": format!("{containers}/0")},
            {"op": "test", "path": format!("{}/value", header(0)), "value": HIDDEN},
        ])),
        deployment(json!([
            {"op": "move", "from": format!("{containers}/0"), "path": "/metadata/labels"},
            {"op": "test", "path": format!("{}/value", header(0)), "value": HIDDEN},
        ])),
        deployment(json!([
            {"op": "copy", "from": "/spec/selector", "path": format!("{containers}/0")},
            {"op": "test", "path": format!("{}/value", header(2)), "value": HIDDEN},
        ])),
        DiffArgs {
            namespace: None,
            ..update(
                "stages",
                "db",
                json!([
                    {"op": "add", "path": "/spec/objects/0", "value": {}},
                    {"op": "test", "path": "/spec/objects/2/data/password", "value": HIDDEN},
                ]),
            )
        },
    ] {
        let what = format!("{:?}", args.patch);

        let refused = world.diff(args).await.unwrap_err();

        assert_eq!(refused.code, ErrorCode::DraftMasked, "{what}: {refused:?}");
        assert!(!refused.message.contains(HIDDEN), "{what}");
        assert_eq!(dry_runs(&world.sent()), 0, "{what}");
    }
    assert_eq!(world.told(), []);

    let appended = world
        .diff(deployment(json!([
            {"op": "add", "path": format!("{containers}/-"), "value": {"name": "last", "image": "last:1"}},
            {"op": "replace", "path": format!("{containers}/0/image"), "value": "app:2"},
        ])))
        .await
        .unwrap();
    let DiffOutcome::Changed { changes, .. } = appended.outcome else {
        panic!("{:?}", appended.outcome);
    };
    let changes = serde_json::to_string(&changes).unwrap();
    assert!(!changes.contains(HIDDEN), "{changes}");
}

#[tokio::test]
async fn a_diff_answers_the_changes_between_the_objects_as_get_shows_them() {
    let mut world = World::new(Namespaces::All).await;
    let mut web = world
        .cluster
        .fake
        .object("/apis/apps/v1/namespaces/a/deployments/web")
        .unwrap();
    web["spec"]["template"]["spec"]["containers"][0]["livenessProbe"] = json!({"httpGet": {"port": 80, "httpHeaders": [{"name": "X-Plain", "value": "plain-value"}]}});
    world
        .cluster
        .fake
        .put("apps", "deployments", Some("a"), web);
    let header = "/spec/template/spec/containers/0/livenessProbe/httpGet/httpHeaders/0";

    let answer = world
        .diff(update(
            "deployments",
            "web",
            json!([{"op": "replace", "path": format!("{header}/name"), "value": "Authorization"}]),
        ))
        .await
        .unwrap();

    let DiffOutcome::Changed { changes, .. } = answer.outcome else {
        panic!("{:?}", answer.outcome);
    };
    let changes = serde_json::to_value(changes).unwrap();
    let of_header: Vec<&Value> = changes
        .as_array()
        .unwrap()
        .iter()
        .filter(|change| change["path"].as_str().unwrap().starts_with(header))
        .collect();
    assert_eq!(
        of_header,
        [
            &json!({"op": "replace", "path": format!("{header}/name"), "value": "Authorization"}),
            &json!({"op": "replace", "path": format!("{header}/value"), "value": "<11 bytes>"}),
        ]
    );
    let line = audited(world.data.path(), "mcp").pop().unwrap();
    assert_eq!(line["masked"], json!(1));
    world.told();
}

#[tokio::test]
async fn a_change_that_would_show_a_masked_value_is_refused() {
    let world = World::new(Namespaces::All).await;
    stage(
        &world,
        json!({"objects": [{"apiVersion": "v1", "kind": "Secret", "metadata": {"name": "s"}, "data": {"password": "c2VjcmV0"}}]}),
    );
    world.sent();

    let refused = world
        .diff(DiffArgs {
            namespace: None,
            ..update(
                "stages",
                "db",
                json!([{"op": "replace", "path": "/spec/objects/0/kind", "value": "ConfigMap"}]),
            )
        })
        .await
        .unwrap_err();

    assert_eq!(refused.code, ErrorCode::DraftMasked);
    assert_eq!(dry_runs(&world.sent()), 0);
}

#[tokio::test]
async fn a_path_the_server_names_in_what_the_agent_reads_masked_answers_as_the_masked_path_once() {
    let world = World::new(Namespaces::All).await;
    stage(
        &world,
        json!({
            "values": {"auth": {"password": "hunter22"}, "hosts": ["hunter22.example"]},
            "manifest": {"apiVersion": "v1", "kind": "Secret", "metadata": {"name": "s"}, "extra": {"copy": "hunter22", "other": "hunter22"}},
        }),
    );
    let labelled = || DiffArgs {
        namespace: None,
        ..update(
            "stages",
            "db",
            json!([{"op": "add", "path": "/metadata/labels", "value": {"tier": "db"}}]),
        )
    };
    let conflict = |field: &str, manager: &str| json!({"reason": "FieldManagerConflict", "message": format!("conflict with \"{manager}\" using kwok.x-k8s.io/v1alpha1"), "field": field});
    let invalid = |field: &str, message: &str| json!({"reason": "FieldValueInvalid", "message": message, "field": field});
    world.cluster.refuse_writes(
        StatusCode::CONFLICT,
        status(
            409,
            "Conflict",
            json!([
                conflict(".spec.values.auth.password", "flux"),
                conflict(r#".spec.values.hosts[="hunter22.example"]"#, "flux"),
                conflict(".spec.manifest.extra.copy", "flux"),
                conflict(".spec.manifest.extra.other", "flux"),
                conflict(".metadata.labels.tier", "other"),
            ]),
        ),
    );

    let conflicts = world.diff(labelled()).await.unwrap().outcome;
    world.cluster.refuse_writes(
        StatusCode::UNPROCESSABLE_ENTITY,
        status(
            422,
            "Invalid",
            json!([
                invalid("spec.manifest.extra.copy", "Invalid value"),
                invalid("spec.manifest.extra[other]", "Invalid value"),
                invalid("metadata.labels.tier", "Invalid value"),
            ]),
        ),
    );
    let refused = world.diff(labelled()).await.unwrap().outcome;
    world.cluster.refuse_writes(
        StatusCode::UNPROCESSABLE_ENTITY,
        status(
            422,
            "Invalid",
            json!([
                invalid("spec.manifest.extra.copy", "field is immutable"),
                invalid("spec.values.hosts[0]", "field is immutable"),
            ]),
        ),
    );
    let immutable = world.diff(labelled()).await.unwrap().outcome;

    let DiffOutcome::Conflicts { conflicts, .. } = conflicts else {
        panic!("{conflicts:?}");
    };
    let named: Vec<(&str, &str)> = conflicts
        .iter()
        .map(|conflict| (conflict.path.as_str(), conflict.manager.as_str()))
        .collect();
    assert_eq!(
        named,
        [
            (".spec.values.auth.password", "flux"),
            (".spec.values.hosts[0]", "flux"),
            (".spec.manifest.extra", "flux"),
            (".metadata.labels.tier", "other"),
        ]
    );
    let field = |path: &str| InvalidField {
        path: path.to_owned(),
        cause: "FieldValueInvalid".to_owned(),
    };
    assert_eq!(
        refused,
        DiffOutcome::Invalid {
            causes: vec![field("spec.manifest.extra"), field("metadata.labels.tier")]
        }
    );
    assert_eq!(
        immutable,
        DiffOutcome::Immutable {
            paths: vec![
                "spec.manifest.extra".to_owned(),
                "spec.values.hosts[0]".to_owned()
            ]
        }
    );
}

#[tokio::test]
async fn a_dry_run_the_server_refuses_answers_in_twigo_s_words() {
    let mut world = World::new(Namespaces::All).await;

    world.cluster.refuse_writes(
        StatusCode::CONFLICT,
        status(
            409,
            "Conflict",
            json!([{"reason": "FieldManagerConflict", "message": "conflict with \"kube\u{1b}[31m-controller\" using apps/v1", "field": ".spec.replicas"}]),
        ),
    );
    let conflicts = world.diff(replicas(3)).await.unwrap();
    let DiffOutcome::Conflicts { conflicts, draft } = conflicts.outcome else {
        panic!("{:?}", conflicts.outcome);
    };
    assert_eq!(
        conflicts,
        [ApplyConflict {
            path: ".spec.replicas".to_owned(),
            manager: "kube[31m-controller".to_owned(),
        }]
    );
    assert!(world.core.draft(draft).is_some());
    assert_eq!(ids(&world.told()), [("drafted", draft)]);

    world.cluster.refuse_writes(
        StatusCode::UNPROCESSABLE_ENTITY,
        status(
            422,
            "Invalid",
            json!([{"reason": "FieldValueNotSupported", "message": "Unsupported value: \"Sometimes\"", "field": "spec.template.spec.containers[0].imagePullPolicy"}]),
        ),
    );
    assert_eq!(
        world.diff(replicas(4)).await.unwrap().outcome,
        DiffOutcome::Invalid {
            causes: vec![InvalidField {
                path: "spec.template.spec.containers[0].imagePullPolicy".to_owned(),
                cause: "FieldValueNotSupported".to_owned(),
            }]
        }
    );

    world.cluster.refuse_writes(
        StatusCode::UNPROCESSABLE_ENTITY,
        status(
            422,
            "Invalid",
            json!([{"reason": "FieldValueInvalid", "message": "field is immutable", "field": "spec.selector"}]),
        ),
    );
    assert_eq!(
        world.diff(replicas(4)).await.unwrap().outcome,
        DiffOutcome::Immutable {
            paths: vec!["spec.selector".to_owned()]
        }
    );

    world
        .cluster
        .refuse_writes(StatusCode::CONFLICT, status(409, "Conflict", json!([])));
    let stale = world.diff(replicas(4)).await.unwrap_err();
    assert_eq!(stale.code, ErrorCode::ActionObjectChanged);
    assert!(!stale.message.contains("the server's own words"));

    world
        .cluster
        .refuse_writes(StatusCode::FORBIDDEN, status(403, "Forbidden", json!([])));
    let forbidden = world.diff(replicas(4)).await.unwrap_err();
    assert_eq!(forbidden.code, ErrorCode::DraftForbidden);
    assert!(!forbidden.message.contains("the server's own words"));

    assert_eq!(writes(&world.sent()), Vec::<&String>::new());
    assert_eq!(world.told(), []);
    let found: Vec<Value> = audited(world.data.path(), "mcp")
        .iter()
        .map(|line| line["diff"].clone())
        .collect();
    assert_eq!(
        found,
        [
            json!("conflicts"),
            json!("invalid"),
            json!("immutable"),
            Value::Null,
            Value::Null
        ]
    );
}

fn refusals() -> Vec<(StatusCode, Value, Result<DiffOutcome, ErrorCode>)> {
    let mut duplicated = status(500, "InternalError", json!([]));
    duplicated["message"] = json!(
        "failed to create typed patch object (/v1, Kind=ConfigMap) a/settings: .metadata.ownerReferences: duplicate entries for key [uid=\"1\"]"
    );
    let cause = |reason: &str, message: &str| json!([{"reason": reason, "message": message, "field": "data.k"}]);
    vec![
        (
            StatusCode::CONFLICT,
            status(409, "Conflict", json!([])),
            Err(ErrorCode::ActionObjectChanged),
        ),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            status(
                422,
                "Invalid",
                cause("FieldValueInvalid", "field is immutable"),
            ),
            Ok(DiffOutcome::Immutable {
                paths: vec!["data.k".to_owned()],
            }),
        ),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            status(
                422,
                "Invalid",
                cause("FieldValueNotSupported", "Unsupported value"),
            ),
            Ok(DiffOutcome::Invalid {
                causes: vec![InvalidField {
                    path: "data.k".to_owned(),
                    cause: "FieldValueNotSupported".to_owned(),
                }],
            }),
        ),
        (
            StatusCode::FORBIDDEN,
            status(403, "Forbidden", json!([])),
            Err(ErrorCode::DraftForbidden),
        ),
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            duplicated,
            Err(ErrorCode::ApplyInvalidEdit),
        ),
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            status(500, "InternalError", json!([])),
            Err(ErrorCode::ServerUnavailable),
        ),
    ]
}

#[tokio::test]
async fn a_create_whose_apply_the_server_refuses_answers_that_refusal_where_its_create_finds_no_object()
 {
    let mut world = World::new(Namespaces::All).await;

    for (code, refusal, answer) in refusals() {
        world.cluster.refuse_writes(code, refusal);
        world
            .cluster
            .refuse_creates(StatusCode::NOT_FOUND, status(404, "NotFound", json!([])));

        let answered = world.diff(create(config_map("a", "settings"))).await;

        assert_eq!(
            answered
                .map(|answered| answered.outcome)
                .map_err(|error| error.code),
            answer
        );
        assert_eq!(
            config_maps(&world.sent()),
            [READ, APPLY, CREATE],
            "{answer:?}"
        );
    }
    assert_eq!(world.told(), []);
    let lines = audited(world.data.path(), "mcp");
    assert!(
        lines.iter().all(|line| line["draft"].is_null()),
        "{lines:?}"
    );
}

#[tokio::test]
async fn a_create_whose_apply_would_keep_a_draft_answers_a_refusal_of_its_create() {
    let mut world = World::new(Namespaces::All).await;
    let conflict = status(
        409,
        "Conflict",
        json!([{"reason": "FieldManagerConflict", "message": "conflict with \"other\"", "field": ".data.k"}]),
    );

    for applied in [None, Some(conflict)] {
        if let Some(conflict) = applied {
            world.cluster.refuse_writes(StatusCode::CONFLICT, conflict);
        }
        world
            .cluster
            .refuse_creates(StatusCode::FORBIDDEN, status(403, "Forbidden", json!([])));

        let refused = world
            .diff(create(config_map("a", "settings")))
            .await
            .unwrap_err();

        assert_eq!(refused.code, ErrorCode::DraftForbidden);
        assert_eq!(config_maps(&world.sent()), [READ, APPLY, CREATE]);
    }
    assert_eq!(world.told(), []);
}

#[tokio::test]
async fn an_object_made_after_a_create_s_read_answers_draft_exists_whatever_its_apply_answered() {
    let mut world = World::new(Namespaces::All).await;
    let exists = status(409, "AlreadyExists", json!([]));
    let conflict = status(
        409,
        "Conflict",
        json!([{"reason": "FieldManagerConflict", "message": "conflict with \"other\"", "field": ".data.k"}]),
    );
    let applied = [None, Some((StatusCode::CONFLICT, conflict))]
        .into_iter()
        .chain(
            refusals()
                .into_iter()
                .map(|(code, refusal, _)| Some((code, refusal))),
        );

    for refused in applied {
        if let Some((code, refusal)) = refused {
            world.cluster.refuse_writes(code, refusal);
        }
        world
            .cluster
            .refuse_creates(StatusCode::CONFLICT, exists.clone());

        let refused = world
            .diff(create(config_map("a", "settings")))
            .await
            .unwrap_err();

        assert_eq!(refused.code, ErrorCode::DraftExists);
        assert_eq!(config_maps(&world.sent()), [READ, APPLY, CREATE]);
    }
    assert_eq!(world.told(), []);
    let lines = audited(world.data.path(), "mcp");
    assert!(
        lines.iter().all(|line| line["draft"].is_null()),
        "{lines:?}"
    );
}

#[tokio::test]
async fn a_read_the_server_forbids_answers_draft_forbidden_before_any_dry_run() {
    let mut world = World::new(Namespaces::All).await;
    for path in [
        "/apis/apps/v1/namespaces/a/deployments/web",
        "/api/v1/namespaces/a/configmaps/settings",
    ] {
        world.cluster.fake.state().forbidden.insert(path.to_owned());
    }
    world.sent();

    let updated = world.diff(replicas(3)).await.unwrap_err();
    let created = world
        .diff(create(config_map("a", "settings")))
        .await
        .unwrap_err();

    assert_eq!(
        (updated.code, created.code),
        (ErrorCode::DraftForbidden, ErrorCode::DraftForbidden)
    );
    assert_eq!(dry_runs(&world.sent()), 0);
    assert_eq!(world.told(), []);
}

#[tokio::test]
async fn a_read_of_the_openapi_document_the_server_forbids_answers_before_any_dry_run() {
    let mut world = World::new(Namespaces::All).await;
    world
        .cluster
        .refuse_writes(StatusCode::FORBIDDEN, status(403, "Forbidden", json!([])));
    let dry_run = world.diff(replicas(3)).await.unwrap_err();
    world
        .cluster
        .fake
        .state()
        .forbidden
        .insert("/openapi/v3".to_owned());
    world.sent();

    let document = world.diff(replicas(4)).await.unwrap_err();

    assert_eq!(
        (document.code, dry_run.code),
        (ErrorCode::DraftForbidden, ErrorCode::DraftForbidden)
    );
    let sent = world.sent();
    assert!(sent.contains(&"/openapi/v3".to_owned()), "{sent:?}");
    assert_eq!(dry_runs(&sent), 0, "{sent:?}");
    assert_eq!(world.told(), []);
}

#[tokio::test]
async fn arguments_past_their_bounds_are_refused_before_anything_is_sent() {
    let world = World::new(Namespaces::All).await;
    let replace = json!({"op": "replace", "path": "/spec/replicas", "value": 3});
    let mut nested = json!("x");
    for _ in 0..NESTING {
        nested = json!({"a": nested});
    }
    let mut deep = config_map("a", "deep");
    deep["data"] = nested;
    let mut created = create(config_map("a", "c"));
    created.kind = Some("configmaps".to_owned());
    let mut namespaced = replicas(3);
    namespaced.namespace = Some("n".repeat(NAMESPACE + 1));
    world.sent();

    for args in [
        replicas_with(vec![replace.clone(); OPERATIONS + 1]),
        replicas_with(vec![
            json!({"op": "add", "path": format!("/{}", "x".repeat(FIELD)), "value": 1}),
        ]),
        replicas_with(vec![
            json!({"op": "add", "path": "/metadata/labels", "value": {"x": "y".repeat(VALUE)}}),
        ]),
        create(deep),
        created,
        update(&"k".repeat(NAME + 1), "web", json!([replace.clone()])),
        update(
            "deployments",
            &"w".repeat(NAME + 1),
            json!([replace.clone()]),
        ),
        namespaced,
        create(config_map("a", &"c".repeat(NAME + 1))),
    ] {
        let refused = world.diff(args).await.unwrap_err();

        assert_eq!(refused.code, ErrorCode::McpInvalidArgument, "{refused:?}");
        assert!(refused.message.chars().count() <= NAMESPACE, "{refused:?}");
        assert_eq!(world.sent(), Vec::<String>::new());
    }
}

#[tokio::test]
async fn operations_that_copy_or_grow_past_their_bounds_are_refused_before_their_dry_run() {
    let world = World::new(Namespaces::All).await;
    let mut big = world
        .cluster
        .fake
        .object("/apis/apps/v1/namespaces/a/deployments/web")
        .unwrap();
    big["metadata"]["name"] = json!("big");
    big["metadata"]["annotations"] = json!({"big": "z".repeat(VALUE + 1)});
    world
        .cluster
        .fake
        .put("apps", "deployments", Some("a"), big);
    let doubling: Vec<Value> = (0..OPERATIONS)
        .map(|at| json!({"op": "copy", "from": "/spec", "path": format!("/spec/d{at}")}))
        .collect();
    let growing: Vec<Value> = std::iter::once(json!({"op": "add", "path": "/metadata/annotations", "value": {"big": "y".repeat(VALUE / 2)}}))
        .chain((1..OPERATIONS).map(|at| json!({"op": "copy", "from": "/metadata/annotations/big", "path": format!("/metadata/annotations/c{at}")})))
        .collect();
    world.sent();

    for args in [
        replicas_with(doubling),
        replicas_with(growing),
        update(
            "deployments",
            "big",
            json!([{"op": "copy", "from": "/metadata/annotations/big", "path": "/metadata/annotations/copy"}]),
        ),
    ] {
        let refused = world.diff(args).await.unwrap_err();

        assert_eq!(refused.code, ErrorCode::McpInvalidArgument, "{refused:?}");
        assert_eq!(dry_runs(&world.sent()), 0);
    }
}

fn replicas_with(patch: Vec<Value>) -> DiffArgs {
    update("deployments", "web", Value::Array(patch))
}

#[tokio::test]
async fn a_dry_run_the_gate_takes_for_a_write_is_refused_in_twigo_s_words_and_sends_nothing() {
    let world = World::new(Namespaces::All).await;
    world.cluster.fake.put(
        "apiregistration.k8s.io",
        "apiservices",
        None,
        json!({
            "apiVersion": "apiregistration.k8s.io/v1",
            "kind": "APIService",
            "metadata": {"name": "v1alpha1.argoproj.io"},
            "spec": {
                "group": "argoproj.io", "version": "v1alpha1", "groupPriorityMinimum": 1000,
                "versionPriority": 15, "service": {"namespace": "argocd", "name": "api"},
            },
        }),
    );
    let manifest = |api_version: &str, kind: &str| json!({"apiVersion": api_version, "kind": kind, "metadata": {"name": "db", "namespace": "a"}});
    world.sent();

    for (args, words) in [
        (
            create(manifest("argoproj.io/v1alpha1", "Application")),
            "argoproj.io/v1alpha1 is served by another server than the cluster's API server",
        ),
        (
            create(manifest("helm.toolkit.fluxcd.io/v2", "HelmRelease")),
            "Twigo could not read whether the cluster's API server serves helm.toolkit.fluxcd.io/v2 itself",
        ),
    ] {
        let refused = world.diff(args).await.unwrap_err();

        assert_eq!(refused.code, ErrorCode::PolicyBlocked);
        assert_eq!(refused.blocked.unwrap().reason, BlockReason::Agent);
        assert!(refused.message.starts_with(words), "{}", refused.message);
        let sent = world.sent();
        assert!(
            sent.iter()
                .all(|line| ["/api", "/apis"].contains(&&**line) || line.contains("/apiservices/")),
            "{sent:?}"
        );
    }
}

#[tokio::test]
async fn open_in_twigo_opens_a_draft_this_client_keeps_and_no_other() {
    let mut world = World::new(Namespaces::All).await;
    let theirs = World::client(&world.core, "theirs", Namespaces::All).await;
    let mine = world.draft(replicas(3)).await;
    let other = match world.diff_as(theirs, replicas(4)).await.unwrap().outcome {
        DiffOutcome::Changed { draft, .. } => draft,
        outcome => panic!("{outcome:?}"),
    };
    let open = |draft: DraftId| OpenArgs {
        context: "kind-a".to_owned(),
        view: OpenView::Draft,
        kind: None,
        namespace: None,
        name: None,
        revision: None,
        namespaces: Default::default(),
        text: None,
        label_selector: None,
        health: None,
        draft: Some(draft),
    };
    let agent = world.core.agent(world.mine, 1);
    while world.heard.try_recv().is_ok() {}

    let opened: OpenResult = typed(agent.open(open(mine)).await).unwrap();
    let theirs = agent.open(open(other)).await.unwrap_err();
    world.draft(replicas(5)).await;
    let ended = agent.open(open(mine)).await.unwrap_err();

    assert!(opened.opened);
    let heard: Vec<Opening> = std::iter::from_fn(|| world.heard.try_recv().ok())
        .filter_map(|event| match event {
            AgentEvent::Open { opening, .. } => Some(opening),
            _ => None,
        })
        .collect();
    assert_eq!(heard, [Opening::Draft { id: mine }]);
    assert_eq!(theirs.code, ErrorCode::DraftGone);
    assert_eq!(ended.code, ErrorCode::DraftGone);
    let lines = audited(world.data.path(), "mcp");
    let opens: Vec<&Value> = lines
        .iter()
        .filter(|line| line["tool"] == "open_in_twigo")
        .map(|line| &line["draft"])
        .collect();
    assert_eq!(
        opens,
        [&json!(mine.to_string()), &Value::Null, &Value::Null]
    );
}

#[tokio::test]
async fn a_page_opens_any_client_s_draft_in_its_context_s_space_the_same_until_it_ends() {
    let world = World::new(Namespaces::All).await;
    let theirs = World::client(&world.core, "theirs", Namespaces::All).await;
    let updated = world.draft(replicas(3)).await;
    let manifest = config_map("a", "settings");
    let created = match world.diff_as(theirs, create(manifest.clone())).await {
        Ok(DiffResult {
            outcome: DiffOutcome::Changed { draft, .. },
            ..
        }) => draft,
        answered => panic!("{answered:?}"),
    };
    let open = |id: DraftId| world.core.draft_open(OpenDraft { id });
    assert_eq!(world.core.spaces_list(), []);

    let update = open(updated).await.unwrap();
    let again = open(updated).await.unwrap();
    let new = open(created).await.unwrap();

    let kept = world.core.draft(updated).unwrap();
    assert_eq!(
        update,
        DraftOpened {
            space: "kind-a".to_owned(),
            opened: kept.opened,
            edited: kept.edited,
            label: "mine".to_owned(),
        }
    );
    let opened = update.opened.as_ref().unwrap();
    assert_eq!(opened.target.name, "web");
    assert_eq!(opened.base["spec"]["replicas"], 2);
    assert_eq!(opened.lock, opened.base["metadata"]["resourceVersion"]);
    assert_eq!(update.edited["spec"]["replicas"], 3);
    assert_eq!(again, update);
    assert_eq!(
        new,
        DraftOpened {
            space: "kind-a".to_owned(),
            opened: None,
            edited: manifest,
            label: "theirs".to_owned(),
        }
    );
    let spaces = world.core.spaces_list();
    assert_eq!(
        spaces
            .iter()
            .map(|space| &space.contexts[..])
            .collect::<Vec<_>>(),
        [["kind-a".to_owned()]]
    );
    world.core.end_draft(updated);
    assert_eq!(open(updated).await.unwrap_err().code, ErrorCode::DraftGone);
}

#[tokio::test]
async fn a_draft_applied_as_the_agent_made_it_or_as_the_person_changed_it_names_it_and_ends() {
    let mut world = World::new(Namespaces::All).await;
    world.writable();
    let untouched = world.draft(replicas(3)).await;
    let opened = world.opened(untouched).await;
    let text = serde_saphyr::to_string(&opened.edited).unwrap();
    let through_yaml: Value = serde_saphyr::from_str(&text).unwrap();
    world.told();

    let preview = ready(
        world
            .preview(applying(&opened, through_yaml, untouched))
            .await,
    );
    let ran = world.run(&world.plan(preview).await).await;

    assert!(matches!(ran, OperationEvent::Done { .. }), "{ran:?}");
    assert_eq!(ids(&world.told()), [("ended", untouched)]);
    assert_eq!(world.core.draft(untouched), None);
    let changed = world.draft(replicas(4)).await;
    let opened = world.opened(changed).await;
    let mut edited = opened.edited.clone();
    edited["metadata"]["labels"] = json!({"by": "person"});
    world.told();
    let preview = ready(world.preview(applying(&opened, edited, changed)).await);
    let ran = world.run(&world.plan(preview).await).await;
    assert!(matches!(ran, OperationEvent::Done { .. }), "{ran:?}");
    assert_eq!(ids(&world.told()), [("ended", changed)]);
    let named = |draft: DraftId, changed: bool| {
        json!({
            "client": world.mine.to_string(),
            "label": "mine",
            "draft": draft.to_string(),
            "changed": changed,
        })
    };
    assert_eq!(
        proposed(&world),
        [named(untouched, false), named(changed, true)]
    );
    let sent = world.sent();
    let applies: Vec<&String> = writes(&sent)
        .into_iter()
        .filter(|line| line.starts_with("PATCH "))
        .collect();
    assert_eq!(applies.len(), 2, "{sent:?}");
}

#[tokio::test]
async fn a_draft_stays_when_its_plan_is_cancelled_or_its_run_fails() {
    let mut world = World::new(Namespaces::All).await;
    world.writable();
    let id = world.draft(replicas(3)).await;
    let opened = world.opened(id).await;
    world.told();

    let preview = ready(
        world
            .preview(applying(&opened, opened.edited.clone(), id))
            .await,
    );
    let cancelled = world.plan(preview).await;
    world.core.command_cancel(&world.window, cancelled.id);
    let preview = ready(
        world
            .preview(applying(&opened, opened.edited.clone(), id))
            .await,
    );
    let plan = world.plan(preview).await;
    world.cluster.refuse_writes(
        StatusCode::UNPROCESSABLE_ENTITY,
        status(422, "Invalid", json!([])),
    );
    let ran = world.run(&plan).await;

    assert!(matches!(ran, OperationEvent::Failed { .. }), "{ran:?}");
    assert_eq!(world.told(), []);
    assert!(world.core.draft(id).is_some());
    let ended: Vec<Value> = audited(world.data.path(), "ended")
        .into_iter()
        .map(|line| line["outcome"].clone())
        .collect();
    assert_eq!(ended, [json!("failed")]);
    assert_eq!(proposed(&world)[0]["draft"], json!(id.to_string()));
}

#[tokio::test]
async fn a_refused_preview_of_an_ended_draft_leaves_no_older_plan_of_it_to_run() {
    let world = World::new(Namespaces::All).await;
    world.writable();
    let draft = world.draft(replicas(3)).await;
    let opened = world.opened(draft).await;
    let preview = ready(
        world
            .preview(applying(&opened, opened.edited.clone(), draft))
            .await,
    );
    let plan = world.plan(preview).await;
    world.core.end_draft(draft);

    let gone = world
        .preview(applying(&opened, opened.edited.clone(), draft))
        .await;
    let run = world
        .core
        .command_execute(
            &world.window,
            Execute {
                plan: plan.id,
                typed: None,
            },
            |_| true,
        )
        .await;

    assert_eq!(gone.unwrap_err().code, ErrorCode::DraftGone);
    assert_eq!(run.unwrap_err().code, ErrorCode::BusNotWaiting);
    assert_eq!(writes(&world.sent()), Vec::<&String>::new());
    assert_eq!(proposed(&world), Vec::<Value>::new());
}

#[tokio::test]
async fn a_preview_of_a_draft_that_ended_or_is_of_another_context_or_object_is_refused() {
    let world = World::new(Namespaces::All).await;
    let update = world.draft(replicas(3)).await;
    let create = world.draft(create(config_map("a", "settings"))).await;
    let updated = world.opened(update).await;
    let created = world.opened(create).await;
    world.core.space_open("kind-b").await.unwrap();
    let mut elsewhere = applying(&updated, updated.edited.clone(), update);
    elsewhere.space = "kind-b".to_owned();
    let mut other = applying(&updated, updated.edited.clone(), update);
    other.opened.as_mut().unwrap().target.name = "api".to_owned();
    let mut renamed = created.edited.clone();
    renamed["metadata"]["name"] = json!("other");
    let mut regrouped = created.edited.clone();
    regrouped["apiVersion"] = json!("example.com/v1");
    let as_new = ApplyRequest {
        opened: None,
        ..applying(&updated, updated.edited.clone(), update)
    };
    let mut ended = applying(&created, created.edited.clone(), create);
    ended.edited["data"]["k"] = json!("w");
    world.sent();

    let refused = [
        world.preview(elsewhere).await,
        world.preview(other).await,
        world.preview(applying(&created, renamed, create)).await,
        world.preview(applying(&created, regrouped, create)).await,
        world.preview(as_new).await,
    ];
    world.core.end_draft(create);
    let gone = world.preview(ended).await;

    let codes: Vec<ErrorCode> = refused
        .into_iter()
        .map(|answer| answer.unwrap_err().code)
        .collect();
    assert_eq!(codes, [ErrorCode::DraftWrongTarget; 5]);
    assert_eq!(gone.unwrap_err().code, ErrorCode::DraftGone);
    let sent = world.sent();
    assert_eq!(dry_runs(&sent), 0, "{sent:?}");
}
