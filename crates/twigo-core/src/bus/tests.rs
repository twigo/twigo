use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use twigo_ipc::{
    BlockReason, DebugRights, DraftId, Environment, ErrorCode, ErrorKind, Execute, Friction,
    IpcError, Mode, ModeSource, Namespaces, OperationEvent, PlanId, PlanRequest, RequestClass,
    ShellEnd, ShellEvent, ShellKind, ShellMessage, ShellTarget,
};
use twigo_kinds::NODES;
use twigo_kube::client::{Clients, Options};
use twigo_log::problems;
use twigo_policy::friction::Risk;
use twigo_policy::{
    Actor, Attributes, Audit, ClusterDigest, Connection, Grants, Metadata, Policy, PolicyFile,
    Proposal, Protection,
};

use super::{
    Acts, Bus, ContextClients, Finished, FromPreview, OnContext, Planned, Previewed, Progress, Run,
    RunCx,
};
use crate::actions::undo::{Asks, Revert, Unchanged, Undos};
use crate::actions::{Prepared, STRATEGIC_MERGE_PATCH, Target};
use crate::agents::Agents;
use crate::drafts::{self, Kept};
use crate::testing::{Script, TestCore};
use crate::windows::Pages;
use crate::{Core, Started, Window, Windows};

const KUBECONFIG: &str = "
clusters: [{ name: c, cluster: { server: 'http://127.0.0.1:1' } }]
users: [{ name: u, user: {} }]
contexts:
- name: kind-a
  context: { cluster: c, user: u }
";

async fn running(dir: &Path) -> (Started, Windows) {
    marked(TestCore::new(dir).kubeconfig(KUBECONFIG)).await
}

async fn marked(core: TestCore) -> (Started, Windows) {
    core.mark("kind-a", Environment::Local).started().await
}

fn running_with(dir: &Path, text: &str) -> (Started, Windows) {
    TestCore::new(dir).kubeconfig(text).start()
}

/// How many times the plan's run ran.
type Runs = Arc<Mutex<u32>>;

fn planned(risk: Risk, runs: &Runs) -> Planned {
    let runs = Arc::clone(runs);
    Planned {
        acts: Acts::OnContext(Box::new(OnContext {
            context: "kind-a".to_owned(),
            space: Some("kind-a".to_owned()),
            risk,
            writes: vec![Attributes::action(
                "delete",
                "configmaps",
                None,
                Some("a"),
                Some("m"),
            )],
            previewed: None,
            run: Run::Sends(Box::new(move |cx: RunCx| {
                Box::pin(async move {
                    *runs.lock().unwrap() += 1;
                    cx.progress.running("Waiting for config map m to go");
                    cx.progress.stopped().await;
                    Ok(Finished::stopped("stopped".to_owned()))
                })
            })),
        })),
        command: "delete".into(),
        dry_run: None,
        target: "configmaps/m in a".to_owned(),
        question: "Delete config map m in a from kind-a?".to_owned(),
        confirm: "Delete config map".to_owned(),
        destructive: true,
        consequences: Vec::new(),
        affected: Vec::new(),
        command_line: Some("kubectl --context kind-a delete configmaps m -n a".to_owned()),
        doing: "Deleting config map m".to_owned(),
    }
}

fn on_context(planned: &mut Planned) -> &mut OnContext {
    let Acts::OnContext(on) = &mut planned.acts else {
        panic!("a plan on no context");
    };
    on
}

/// The events a run sends.
fn events() -> (
    Arc<Mutex<Vec<OperationEvent>>>,
    impl FnMut(OperationEvent) -> bool + Send + 'static,
) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sent = Arc::clone(&events);
    (events, move |event| {
        sent.lock().unwrap().push(event);
        true
    })
}

async fn execute(
    core: &Core,
    window: &Window,
    plan: PlanId,
    typed: Option<&str>,
) -> Result<(), ErrorCode> {
    let (_, send) = events();
    let request = Execute {
        plan,
        typed: typed.map(str::to_owned),
    };
    core.command_execute(window, request, send)
        .await
        .map_err(|error| error.code)
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let waited = tokio::time::timeout(Duration::from_secs(5), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    assert!(waited.await.is_ok(), "{what}");
}

/// A bus over a policy of its own and no core, whose one context, `kind-a`,
/// is marked Local and listed as reaching the cluster `listed` says, and
/// whose clients reach `serving` over `script`, with pages of its own.
struct Kit {
    dir: tempfile::TempDir,
    bus: Arc<Bus>,
    pages: Pages,
    policy: Arc<Policy>,
    undos: Arc<Undos>,
    listed: Arc<Mutex<Metadata>>,
    serving: Arc<Mutex<Connection>>,
}

impl Kit {
    fn new() -> Self {
        Self::serving(Script::new(|_, _| (404, String::new())))
    }

    fn serving(script: Script) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let listed = Arc::new(Mutex::new(Metadata {
            connection: Connection::new(1),
            ..Metadata::default()
        }));
        let (policy, steward) = Policy::new(
            PolicyFile::default(),
            {
                let listed = Arc::clone(&listed);
                move |context| (context == "kind-a").then(|| *listed.lock().unwrap())
            },
            Protection::read(&dir.path().join("protection.json")),
            Grants::default(),
            Audit::open(&dir.path().join("audit.jsonl")),
        );
        policy
            .set_environment("kind-a", Some(Environment::Local))
            .unwrap();
        let serving = Arc::new(Mutex::new(Connection::new(1)));
        let clients: ContextClients = {
            let (policy, serving) = (Arc::clone(&policy), Arc::clone(&serving));
            Arc::new(move |context| {
                let gate = policy.gate_for(context, Actor::Ui, *serving.lock().unwrap());
                let config = kube::Config::new(http::Uri::from_static("https://fake.invalid"));
                let clients = Clients::piped(&config, gate, Options::default(), script.pipe())
                    .expect("a config with no credential builds");
                Box::pin(async move { Ok(Arc::new(clients)) })
            })
        };
        let undos = Arc::<Undos>::default();
        let bus = Arc::new(Bus::new(
            Arc::new(steward),
            clients,
            Arc::clone(&undos),
            Arc::new(Agents::new(Arc::clone(&policy))),
        ));
        Self {
            dir,
            bus,
            pages: Pages::default(),
            policy,
            undos,
            listed,
            serving,
        }
    }

    fn moved(&self) {
        let mut listed = self.listed.lock().unwrap();
        let before = *listed;
        *listed = Metadata {
            connection: Connection::new(2),
            revision: before.revision + 1,
            ..before
        };
        let after = *listed;
        drop(listed);
        *self.serving.lock().unwrap() = after.connection;
        self.policy
            .catalog_changed("kind-a", Some(before), Some(after));
    }

    fn page(&self) -> Arc<Window> {
        self.pages.page()
    }

    fn execute(&self, window: &Window, plan: PlanId, typed: Option<&str>) -> Result<(), IpcError> {
        let request = Execute {
            plan,
            typed: typed.map(str::to_owned),
        };
        self.bus.execute(window, request, events().1)
    }

    fn audit(&self) -> Vec<Value> {
        audit(self.dir.path())
    }
}

fn new_plan(bus: &Bus, window: &Window, risk: Risk, runs: &Runs) -> twigo_ipc::Plan {
    bus.keep(bus.plan(window), planned(risk, runs)).unwrap()
}

fn code(executed: Result<(), IpcError>) -> Result<(), ErrorCode> {
    executed.map_err(|error| error.code)
}

#[tokio::test]
async fn a_plan_runs_once_and_only_from_its_own_window() {
    let kit = Kit::new();
    let window = kit.page();
    let other = kit.page();
    let runs = Runs::default();
    let plan = new_plan(&kit.bus, &window, Risk::Lasting, &runs);
    assert_eq!(plan.friction, Friction::Confirm);

    assert_eq!(
        code(kit.execute(&other, plan.id, None)),
        Err(ErrorCode::BusNotWaiting)
    );
    kit.execute(&window, plan.id, None).unwrap();
    assert_eq!(
        code(kit.execute(&window, plan.id, None)),
        Err(ErrorCode::BusNotWaiting)
    );
    until("the run starts", || *runs.lock().unwrap() == 1).await;
    kit.bus.cancel(&window, plan.id);
}

#[tokio::test]
async fn a_typed_friction_runs_only_with_its_name_typed() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    let wide = || Risk::Wide {
        name: "payments".to_owned(),
    };
    let plan = new_plan(&kit.bus, &window, wide(), &runs);
    assert_eq!(
        plan.friction,
        Friction::Typed {
            text: "payments".to_owned()
        }
    );
    assert_eq!(
        code(kit.execute(&window, plan.id, None)),
        Err(ErrorCode::ConfirmNameMismatch)
    );
    assert_eq!(
        code(kit.execute(&window, plan.id, Some("payments"))),
        Err(ErrorCode::BusNotWaiting),
        "a refused plan is spent"
    );
    let plan = new_plan(&kit.bus, &window, wide(), &runs);
    assert_eq!(
        code(kit.execute(&window, plan.id, Some("Payments"))),
        Err(ErrorCode::ConfirmNameMismatch)
    );
    let plan = new_plan(&kit.bus, &window, wide(), &runs);
    kit.execute(&window, plan.id, Some("payments")).unwrap();
    until("the run starts", || *runs.lock().unwrap() == 1).await;
    kit.bus.cancel(&window, plan.id);
}

#[tokio::test]
async fn a_countdown_runs_only_once_it_has_ended_and_a_cancel_drops_it() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    tokio::time::pause();
    let plan = new_plan(&kit.bus, &window, Risk::Replaced, &runs);
    assert_eq!(plan.friction, Friction::Countdown { seconds: 5 });
    tokio::time::advance(Duration::from_millis(4_900)).await;
    assert_eq!(
        code(kit.execute(&window, plan.id, None)),
        Err(ErrorCode::ConfirmCountdown)
    );

    let cancelled = new_plan(&kit.bus, &window, Risk::Replaced, &runs);
    tokio::time::advance(Duration::from_secs(5)).await;
    kit.bus.cancel(&window, cancelled.id);
    assert_eq!(
        code(kit.execute(&window, cancelled.id, None)),
        Err(ErrorCode::BusNotWaiting)
    );

    let ended = new_plan(&kit.bus, &window, Risk::Replaced, &runs);
    tokio::time::advance(Duration::from_secs(5)).await;
    kit.execute(&window, ended.id, None).unwrap();
    tokio::time::resume();
    until("the run starts", || *runs.lock().unwrap() == 1).await;
    kit.bus.cancel(&window, ended.id);
}

#[tokio::test]
async fn a_mode_that_asks_for_more_than_the_plan_did_refuses_it() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    let plan = new_plan(&kit.bus, &window, Risk::Lasting, &runs);
    kit.policy.set_mode("kind-a", Some(Mode::Guarded)).unwrap();
    assert_eq!(
        code(kit.execute(&window, plan.id, None)),
        Err(ErrorCode::ActionModeChanged)
    );
    assert_eq!(
        kit.audit(),
        [json!({
            "event": "refused",
            "context": "kind-a",
            "command": "delete",
            "target": "configmaps/m in a",
            "mode": "guarded",
            "source": { "kind": "user", "overrides": null },
            "why": {
                "kind": "friction",
                "planned": { "kind": "confirm" },
                "now": { "kind": "typed", "text": "kind-a" },
            },
        })]
    );
    assert_eq!(
        audit_bytes(kit.dir.path()),
        [
            r#"{"event":"refused","context":"kind-a","mode":"guarded","source":{"kind":"user","overrides":null},"command":"delete","target":"configmaps/m in a","why":{"kind":"friction","planned":{"kind":"confirm"},"now":{"kind":"typed","text":"kind-a"}}}"#
        ]
    );

    let typed = new_plan(&kit.bus, &window, Risk::Lasting, &runs);
    assert_eq!(
        typed.friction,
        Friction::Typed {
            text: "kind-a".to_owned()
        }
    );
    kit.policy.set_mode("kind-a", Some(Mode::ReadOnly)).unwrap();
    let blocked = kit.execute(&window, typed.id, Some("kind-a")).unwrap_err();
    assert_eq!(blocked.code, ErrorCode::PolicyBlocked);
    assert_eq!(blocked.blocked.unwrap().mode, Mode::ReadOnly);
    assert_eq!(*runs.lock().unwrap(), 0);
}

#[tokio::test]
async fn a_plan_whose_writes_the_mode_refuses_is_not_kept_and_leaves_one_line() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    kit.policy.set_mode("kind-a", Some(Mode::ReadOnly)).unwrap();
    let refused = kit
        .bus
        .keep(kit.bus.plan(&window), planned(Risk::Lasting, &runs))
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::PolicyBlocked);
    assert_eq!(
        audit_bytes(kit.dir.path()),
        [
            r#"{"event":"refused","context":"kind-a","mode":"read-only","source":{"kind":"user","overrides":null},"command":"delete","target":"configmaps/m in a","why":{"kind":"gate","reason":"mode"}}"#
        ]
    );
}

#[tokio::test]
async fn a_plan_stands_on_the_first_cluster_it_read_from() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    let mut cx = kit.bus.plan(&window);
    cx.clients("kind-a").await.unwrap();
    *kit.serving.lock().unwrap() = Connection::new(2);
    cx.clients("kind-a").await.unwrap();
    let plan = kit.bus.keep(cx, planned(Risk::Lasting, &runs)).unwrap();
    kit.execute(&window, plan.id, None).unwrap();
    until("the run starts", || *runs.lock().unwrap() == 1).await;
    kit.bus.cancel(&window, plan.id);
}

#[tokio::test]
async fn a_plan_never_runs_on_another_cluster_its_context_names_now() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    let plan = new_plan(&kit.bus, &window, Risk::Lasting, &runs);
    kit.moved();
    assert_eq!(
        code(kit.execute(&window, plan.id, None)),
        Err(ErrorCode::ActionClusterChanged)
    );
    assert_eq!(*runs.lock().unwrap(), 0);
}

#[tokio::test]
async fn a_run_whose_context_reaches_another_cluster_than_its_plan_asks_nothing() {
    let server = Script::new(|_, _| (200, CONFIG_MAP.to_owned()));
    let kit = Kit::serving(server.clone());
    let window = kit.page();
    let mut planned = planned(Risk::Lasting, &Runs::default());
    on_context(&mut planned).run = Run::Sends(Box::new(|cx: RunCx| {
        Box::pin(async move {
            let clients = cx.clients("deleted nothing").await?;
            crate::actions::get(&clients, "/api/v1/namespaces/a/configmaps/m").await?;
            Ok(Finished::Done("Deleted config map m".to_owned()))
        })
    }));
    let plan = kit.bus.keep(kit.bus.plan(&window), planned).unwrap();
    *kit.serving.lock().unwrap() = Connection::new(2);
    let (told, send) = events();
    let request = Execute {
        plan: plan.id,
        typed: None,
    };
    kit.bus.execute(&window, request, send).unwrap();

    until("the run ends", || !told.lock().unwrap().is_empty()).await;
    let told = told.lock().unwrap();
    let [OperationEvent::Failed { error, .. }] = told.as_slice() else {
        panic!("the run failed: {told:?}");
    };
    assert_eq!(error.code, ErrorCode::ActionClusterChanged);
    assert_eq!(server.lines(), Vec::<String>::new());
}

#[tokio::test]
async fn a_run_s_clients_send_what_its_plan_listed_as_the_mode_lets_them_and_nothing_else() {
    const LISTED: &str = "/api/v1/namespaces/a/configmaps/m";
    const UNLISTED: &str = "/api/v1/namespaces/a/configmaps/other";
    let server = Script::new(|_, _| (200, CONFIG_MAP.to_owned()));
    let kit = Kit::serving(server.clone());
    let window = kit.page();
    let answers = Arc::new(Mutex::new(Vec::new()));
    let mut planned = planned(Risk::Lasting, &Runs::default());
    let on = on_context(&mut planned);
    on.writes = vec![Attributes::request(http::Method::DELETE, LISTED)];
    on.run = Run::Sends(Box::new({
        let (policy, answers) = (Arc::clone(&kit.policy), Arc::clone(&answers));
        move |cx: RunCx| {
            Box::pin(async move {
                let clients = cx.clients("deleted nothing").await?;
                for (sent, path) in [LISTED, UNLISTED, LISTED].into_iter().enumerate() {
                    if sent == 2 {
                        policy.set_mode("kind-a", Some(Mode::ReadOnly)).unwrap();
                    }
                    let request = http::Request::delete(path).body(Vec::new()).unwrap();
                    let answer =
                        clients.api.request_text(request).await.err().map(|error| {
                            twigo_kube::errors::request(&error).blocked.unwrap().reason
                        });
                    answers.lock().unwrap().push(answer);
                }
                Ok(Finished::Done("Deleted".to_owned()))
            })
        }
    }));
    let plan = kit.bus.keep(kit.bus.plan(&window), planned).unwrap();
    kit.execute(&window, plan.id, None).unwrap();

    until("the run ends", || answers.lock().unwrap().len() == 3).await;
    assert_eq!(
        *answers.lock().unwrap(),
        [None, Some(BlockReason::Unplanned), Some(BlockReason::Mode)]
    );
    assert_eq!(server.lines(), [format!("DELETE {LISTED}")]);
}

#[tokio::test]
async fn a_plan_stands_on_the_cluster_of_the_preview_or_the_undo_it_was_made_from() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    let elsewhere = Some(Connection::new(7));
    let object = previewed("m");
    let started = kit.bus.start_preview(&window, &object);
    let mut prepared = Prepared::of(&object);
    prepared.connection = elsewhere;
    let preview = kit
        .bus
        .keep_preview(&window, preview_of(&object, started), prepared)
        .unwrap();
    let mut cx = kit.bus.plan(&window);
    let (_, from) = cx.take_preview(preview).unwrap();
    let mut planned_from = planned(Risk::Reviewed, &runs);
    on_context(&mut planned_from).previewed = Some(from);
    let from_preview = kit.bus.keep(cx, planned_from).unwrap();

    let action = kit.undos.started("kind-a");
    kit.undos
        .ended("kind-a", action, Some((revert(), elsewhere)));
    let mut cx = kit.bus.plan(&window);
    assert_eq!(cx.undo("kind-a").map(|(_, on, _)| on), Some(elsewhere));
    let from_undo = kit.bus.keep(cx, planned(Risk::Lasting, &runs)).unwrap();

    for plan in [from_preview, from_undo] {
        assert_eq!(
            code(kit.execute(&window, plan.id, None)),
            Err(ErrorCode::ActionClusterChanged)
        );
    }
    assert_eq!(*runs.lock().unwrap(), 0);
}

#[tokio::test]
async fn a_preview_the_policy_refuses_leaves_one_line_and_stays_for_its_window() {
    let kit = Kit::new();
    let window = kit.page();
    let object = previewed("m");
    let started = kit.bus.start_preview(&window, &object);
    let mut prepared = Prepared::of(&object);
    prepared.writes = vec![Attributes::action(
        "patch",
        "configmaps",
        None,
        Some("a"),
        Some("m"),
    )];
    let preview = kit
        .bus
        .keep_preview(&window, preview_of(&object, started), prepared)
        .unwrap();
    kit.policy.set_mode("kind-a", Some(Mode::ReadOnly)).unwrap();

    let refused = kit.bus.plan(&window).take_preview(preview).err();
    assert_eq!(
        refused.map(|error| error.code),
        Some(ErrorCode::PolicyBlocked)
    );
    assert_eq!(
        kit.audit(),
        [json!({
            "event": "refused",
            "context": "kind-a",
            "command": "apply",
            "target": "configmaps/m in a",
            "mode": "read-only",
            "source": { "kind": "user", "overrides": null },
            "why": { "kind": "gate", "reason": "mode" },
        })]
    );
    kit.policy.set_mode("kind-a", None).unwrap();
    assert!(kit.bus.plan(&window).take_preview(preview).is_ok());
}

#[tokio::test]
async fn a_preview_is_taken_only_by_the_plan_of_its_command() {
    let kit = Kit::new();
    let window = kit.page();
    let object = previewed("m");
    let started = kit.bus.start_preview(&window, &object);
    let preview = kit
        .bus
        .keep_preview(&window, preview_of(&object, started), Prepared::of(&object))
        .unwrap();

    let other = kit.bus.plan(&window).take_rollback(preview).err();
    assert_eq!(
        other.map(|error| error.code),
        Some(ErrorCode::BusNotWaiting)
    );
    assert!(kit.audit().is_empty());
    assert!(kit.bus.plan(&window).take_preview(preview).is_ok());
}

#[tokio::test]
async fn a_reload_drops_the_window_s_plans_and_stops_its_runs() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    let waiting = new_plan(&kit.bus, &window, Risk::Lasting, &runs);
    let started = new_plan(&kit.bus, &window, Risk::Lasting, &runs);
    let (events, send) = events();
    let request = Execute {
        plan: started.id,
        typed: None,
    };
    kit.bus.execute(&window, request, send).unwrap();
    until("the run starts", || *runs.lock().unwrap() == 1).await;

    window.end();
    until("the run stops", || {
        events
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, OperationEvent::Stopped { .. }))
    })
    .await;
    assert_eq!(
        *events.lock().unwrap(),
        [
            OperationEvent::Running {
                text: "Waiting for config map m to go".to_owned(),
                sending: false,
            },
            OperationEvent::Stopped {
                text: "stopped".to_owned(),
                done: Vec::new(),
            },
        ]
    );
    assert_eq!(
        code(kit.execute(&window, waiting.id, None)),
        Err(ErrorCode::BusNotWaiting)
    );
}

#[tokio::test]
async fn the_audit_log_has_what_a_person_confirmed_and_how_it_ended() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    let plan = new_plan(&kit.bus, &window, Risk::Lasting, &runs);
    kit.execute(&window, plan.id, None).unwrap();
    until("the run starts", || *runs.lock().unwrap() == 1).await;
    kit.bus.cancel(&window, plan.id);

    until("the run's end is logged", || kit.audit().len() == 2).await;
    let lines = kit.audit();
    assert_eq!(lines[0]["event"], "confirmed");
    assert_eq!(lines[0]["command"], "delete");
    assert_eq!(lines[0]["target"], "configmaps/m in a");
    assert_eq!(lines[0]["friction"], json!({ "kind": "confirm" }));
    assert_eq!(lines[1]["event"], "ended");
    assert_eq!(lines[1]["outcome"], "stopped");
    assert_eq!(lines[1]["message"], "stopped");
    assert!(lines[1].get("codes").is_none());
}

#[tokio::test]
async fn the_lines_of_what_a_person_confirmed_and_how_it_ended_keep_their_bytes() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    let endings: [fn() -> Result<Finished, IpcError>; 4] = [
        || Ok(Finished::Done("Deleted config map m".to_owned())),
        || {
            Ok(Finished::Stopped {
                text: "Stopped waiting for config map m".to_owned(),
                failed: vec![IpcError::new(ErrorCode::ServerForbidden, "forbidden")],
                done: vec![configmap("m")],
            })
        },
        || {
            let failed = [
                ErrorCode::ServerForbidden,
                ErrorCode::ServerInvalid,
                ErrorCode::ServerForbidden,
            ];
            Ok(Finished::ended(
                "Deleted 1 of 4 config maps".to_owned(),
                failed.map(|code| IpcError::new(code, "refused")).to_vec(),
                vec![configmap("m")],
            ))
        },
        || Err(IpcError::new(ErrorCode::ServerInvalid, "invalid")),
    ];
    for (ran, ending) in endings.into_iter().enumerate() {
        let mut planned = planned(Risk::Lasting, &runs);
        on_context(&mut planned).run =
            Run::Sends(Box::new(move |_: RunCx| Box::pin(async move { ending() })));
        let plan = kit.bus.keep(kit.bus.plan(&window), planned).unwrap();
        kit.execute(&window, plan.id, None).unwrap();
        until("the run's end is logged", || {
            kit.audit().len() == 2 * (ran + 1)
        })
        .await;
    }

    let confirmed = r#"{"event":"confirmed","context":"kind-a","command":"delete","target":"configmaps/m in a","mode":"read-write","friction":{"kind":"confirm"}}"#;
    let ended = |how: &str| {
        format!(
            r#"{{"event":"ended","context":"kind-a","command":"delete","target":"configmaps/m in a",{how}}}"#
        )
    };
    assert_eq!(
        audit_bytes(kit.dir.path()),
        [
            confirmed.to_owned(),
            ended(r#""outcome":"done","message":"Deleted config map m""#),
            confirmed.to_owned(),
            ended(
                r#""outcome":"stopped","message":"Stopped waiting for config map m","codes":["server.forbidden"]"#
            ),
            confirmed.to_owned(),
            ended(
                r#""outcome":"failed","message":"Deleted 1 of 4 config maps","codes":["server.forbidden","server.invalid"]"#
            ),
            confirmed.to_owned(),
            ended(r#""outcome":"failed","codes":["server.invalid"]"#),
        ]
    );
}

#[tokio::test]
async fn a_draft_s_plan_names_it_in_its_confirmed_line_and_ends_it_only_once_done() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    let cluster = ClusterDigest::of("https://fake.invalid");
    let steward = kit.bus.steward();
    let client = steward.make_client("mine").unwrap();
    steward
        .give(client, "kind-a", cluster, Namespaces::All, false)
        .unwrap();
    let id = DraftId::new([7; 16]);
    let kept = Kept {
        client,
        cluster,
        ..drafts::kept(0, 7, "m")
    };
    assert!(kit.bus.agents.drafted(kept, Some(cluster)));
    let endings: [fn() -> Result<Finished, IpcError>; 3] = [
        || Err(IpcError::new(ErrorCode::ServerInvalid, "invalid")),
        || {
            Ok(Finished::stopped(
                "Stopped waiting for config map m".to_owned(),
            ))
        },
        || Ok(Finished::Done("Patched config map m".to_owned())),
    ];
    let mut kept_after = Vec::new();

    for (ran, ending) in endings.into_iter().enumerate() {
        let object = previewed("m");
        let started = kit.bus.start_preview(&window, &object);
        let mut planned = planned(Risk::Lasting, &runs);
        let on = on_context(&mut planned);
        on.previewed = Some(FromPreview {
            object,
            started,
            proposed: Some(Proposal {
                client,
                label: "mine".to_owned(),
                draft: id,
                changed: ran == 1,
            }),
        });
        on.run = Run::Sends(Box::new(move |_: RunCx| Box::pin(async move { ending() })));
        let plan = kit.bus.keep(kit.bus.plan(&window), planned).unwrap();
        kit.execute(&window, plan.id, None).unwrap();
        until("the run's end is logged", || {
            kit.audit()
                .iter()
                .filter(|line| line["event"] == "ended")
                .count()
                == ran + 1
        })
        .await;
        kept_after.push(kit.bus.agents.draft(id).is_some());
    }

    assert_eq!(kept_after, [true, true, false]);
    let confirmed = |changed: bool| {
        format!(
            r#"{{"event":"confirmed","context":"kind-a","command":"delete","target":"configmaps/m in a","mode":"read-write","friction":{{"kind":"confirm"}},"proposed":{{"client":"{client}","label":"mine","draft":"{id}","changed":{changed}}}}}"#
        )
    };
    let lines: Vec<String> = audit_bytes(kit.dir.path())
        .into_iter()
        .filter(|line| line.starts_with(r#"{"event":"confirmed""#))
        .collect();
    assert_eq!(lines, [confirmed(false), confirmed(true), confirmed(false)]);
}

#[test]
fn a_run_dropped_before_it_ended_leaves_its_line_failed() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (kit, _window) = runtime.block_on(async {
        let kit = Kit::new();
        let window = kit.page();
        let runs = Runs::default();
        let plan = new_plan(&kit.bus, &window, Risk::Lasting, &runs);
        kit.execute(&window, plan.id, None).unwrap();
        until("the run starts", || *runs.lock().unwrap() == 1).await;
        (kit, window)
    });
    assert_eq!(kit.audit().len(), 1);
    drop(runtime);

    let lines = kit.audit();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[1]["event"], "ended");
    assert_eq!(lines[1]["outcome"], "failed");
    assert!(lines[1].get("codes").is_none());
}

#[tokio::test]
async fn a_plan_asked_for_by_a_page_that_reloaded_is_not_kept() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    let cx = kit.bus.plan(&window);
    window.end();
    let refused = kit.bus.keep(cx, planned(Risk::Lasting, &runs)).unwrap_err();
    assert_eq!(refused.code, ErrorCode::WindowGone);
}

#[tokio::test]
async fn a_preview_asked_for_by_a_page_that_reloaded_is_not_kept() {
    let kit = Kit::new();
    let window = kit.page();
    let object = previewed("m");
    let started = kit.bus.start_preview(&window, &object);
    window.end();
    let refused = kit
        .bus
        .keep_preview(&window, preview_of(&object, started), Prepared::of(&object))
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::WindowGone);
}

#[tokio::test]
async fn a_plan_taken_before_its_page_reloaded_does_not_run() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    let plan = new_plan(&kit.bus, &window, Risk::Lasting, &runs);
    kit.bus.take(&window, plan.id).unwrap();
    window.end();
    let (_, stop) = Progress::new(|_| true);
    let refused = kit.bus.run(&window, plan.id, stop).unwrap_err();
    assert_eq!(refused.code, ErrorCode::WindowGone);
}

#[tokio::test]
async fn a_plan_whose_read_waited_across_an_edit_of_its_context_never_runs() {
    let server = Script::holding(
        |_, _| (200, CONFIG_MAP.to_owned()),
        |line| line.starts_with("GET "),
    );
    let kit = Kit::serving(server.clone());
    let window = kit.page();
    let runs = Runs::default();
    let planning = tokio::spawn({
        let (bus, runs, window) = (Arc::clone(&kit.bus), Arc::clone(&runs), Arc::clone(&window));
        async move {
            let mut cx = bus.plan(&window);
            let clients = cx.clients("kind-a").await?;
            crate::actions::get(&clients, "/api/v1/namespaces/a/configmaps/m").await?;
            bus.keep(cx, planned(Risk::Lasting, &runs))
        }
    });
    until("the plan's read reaches the server", || {
        !server.seen().is_empty()
    })
    .await;

    kit.moved();
    server.release();
    let plan = planning.await.unwrap().unwrap();

    assert_eq!(
        code(kit.execute(&window, plan.id, None)),
        Err(ErrorCode::ActionClusterChanged)
    );
    assert_eq!(*runs.lock().unwrap(), 0);
    assert_eq!(server.lines(), ["GET /api/v1/namespaces/a/configmaps/m"]);
}

#[tokio::test]
async fn a_newer_preview_stops_a_plan_still_being_built_from_an_older_one() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    let object = previewed("m");
    let older = kit.bus.start_preview(&window, &object);
    let newer = kit.bus.start_preview(&window, &object);

    let refused = plan_started(&kit.bus, &window, &object, older, &runs).unwrap_err();
    assert_eq!(refused.code, ErrorCode::BusPreviewReplaced);

    let kept = plan_started(&kit.bus, &window, &object, newer, &runs).unwrap();
    kit.bus.cancel(&window, kept.id);
}

#[tokio::test]
async fn a_newer_preview_drops_a_plan_made_from_an_older_one_and_no_other() {
    let kit = Kit::new();
    let window = kit.page();
    let second = kit.page();
    let runs = Runs::default();
    let object = previewed("m");
    let started = kit.bus.start_preview(&window, &object);
    let older = plan_started(&kit.bus, &window, &object, started, &runs).unwrap();
    let other = plan_of(&kit.bus, &window, &previewed("n"), &runs);
    let unrelated = new_plan(&kit.bus, &window, Risk::Reviewed, &runs);
    let elsewhere = plan_of(&kit.bus, &second, &object, &runs);

    kit.bus.start_preview(&window, &object);

    assert_eq!(
        code(kit.execute(&window, older.id, None)),
        Err(ErrorCode::BusNotWaiting)
    );
    assert_eq!(*runs.lock().unwrap(), 0, "the older plan never ran");
    for (window, plan) in [
        (&window, &other),
        (&window, &unrelated),
        (&second, &elsewhere),
    ] {
        kit.bus.cancel(window, plan.id);
    }
}

#[tokio::test]
async fn a_plan_the_gate_refuses_as_it_starts_leaves_a_line_and_a_wrong_name_leaves_none() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    kit.policy.set_mode("kind-a", Some(Mode::Guarded)).unwrap();

    let wrong = new_plan(&kit.bus, &window, Risk::Lasting, &runs);
    assert_eq!(
        code(kit.execute(&window, wrong.id, Some("kind-b"))),
        Err(ErrorCode::ConfirmNameMismatch)
    );
    assert_eq!(kit.audit(), Vec::<Value>::new());

    let locked = new_plan(&kit.bus, &window, Risk::Lasting, &runs);
    kit.policy.set_mode("kind-a", Some(Mode::ReadOnly)).unwrap();
    assert_eq!(
        code(kit.execute(&window, locked.id, Some("kind-a"))),
        Err(ErrorCode::PolicyBlocked)
    );
    assert_eq!(*runs.lock().unwrap(), 0);
    assert_eq!(
        kit.audit(),
        [json!({
            "event": "refused",
            "context": "kind-a",
            "command": "delete",
            "target": "configmaps/m in a",
            "mode": "read-only",
            "source": { "kind": "user", "overrides": null },
            "why": { "kind": "gate", "reason": "mode" },
        })]
    );
}

#[tokio::test]
async fn a_plan_whose_run_panics_ends_failed_with_its_line_and_is_not_kept() {
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    let mut planned = planned(Risk::Lasting, &runs);
    on_context(&mut planned).run = Run::Sends(Box::new(|cx: RunCx| {
        Box::pin(async move {
            cx.progress.running("Deleting config map m");
            panic!("a run's bug");
        })
    }));
    let plan = kit.bus.keep(kit.bus.plan(&window), planned).unwrap();
    let (told, send) = events();
    let request = Execute {
        plan: plan.id,
        typed: None,
    };
    kit.bus.execute(&window, request, send).unwrap();

    until("the run's end is logged", || kit.audit().len() == 2).await;
    {
        let told = told.lock().unwrap();
        let Some(OperationEvent::Failed { error, .. }) = told.last() else {
            panic!("the run failed: {told:?}");
        };
        assert_eq!(error.code, ErrorCode::InternalPanic);
    }
    let lines = kit.audit();
    assert_eq!(lines[1]["event"], "ended");
    assert_eq!(lines[1]["outcome"], "failed");
    assert_eq!(lines[1]["codes"], json!(["internal.panic"]));
    until("the bus lets the plan go", || {
        window.page().plans.entries.is_empty()
    })
    .await;
}

#[tokio::test]
async fn a_failed_command_leaves_its_code_and_none_of_the_server_s_words_in_the_audit_line_and_the_log()
 {
    let logged = twigo_log::capture();
    let kit = Kit::new();
    let window = kit.page();
    let runs = Runs::default();
    let mut planned = planned(Risk::Lasting, &runs);
    on_context(&mut planned).run = Run::Sends(Box::new(|_: RunCx| {
        Box::pin(async {
            Err(IpcError::new(
                ErrorCode::ServerInvalid,
                r#"Invalid value: "hunter2": must be a number"#,
            ))
        })
    }));
    let plan = kit.bus.keep(kit.bus.plan(&window), planned).unwrap();
    kit.execute(&window, plan.id, None).unwrap();
    until("the run's end is logged", || kit.audit().len() == 2).await;

    let lines: Vec<_> = logged
        .lines()
        .into_iter()
        .filter(|line| line["fields"]["message"] == "a command ended in error")
        .collect();
    let [event] = &lines[..] else {
        panic!("one event for the end: {lines:?}");
    };
    assert_eq!(event["fields"]["code"], "server.invalid");
    assert_eq!(event["fields"]["command"], "delete");
    assert_eq!(event["fields"]["outcome"], "failed");
    assert!(!event.to_string().contains("hunter2"), "{event}");

    let text = std::fs::read_to_string(kit.dir.path().join("audit.jsonl")).unwrap();
    let lines = kit.audit();
    assert_eq!(lines[1]["outcome"], "failed");
    assert_eq!(lines[1]["codes"], json!(["server.invalid"]));
    assert!(lines[1].get("message").is_none());
    assert!(!text.contains("hunter2"), "{text}");
}

const CONFIG_MAP: &str =
    r#"{"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"m","namespace":"a","uid":"u-1"}}"#;

#[tokio::test]
async fn a_namespace_that_makes_no_uri_is_escaped_into_its_segment() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = running(dir.path()).await;
    let window = windows.open("main");
    let space = core.state.open_space("kind-a").id;
    let request = PlanRequest::Trigger {
        space,
        namespace: "a b".to_owned(),
        name: "backup".to_owned(),
    };
    let refused = core.command_plan(&window, request).await.unwrap_err();
    assert_eq!(
        refused.code,
        ErrorCode::ConnectRefused,
        "{}",
        refused.message
    );
}

#[tokio::test]
async fn a_delete_whose_read_waited_across_an_edit_of_its_context_never_runs() {
    let dir = tempfile::tempdir().unwrap();
    let server = Script::holding(
        |_, _| (200, CONFIG_MAP.to_owned()),
        |line| line.starts_with("GET "),
    );
    let kubeconfig = KUBECONFIG;
    let (core, windows) = marked(
        TestCore::new(dir.path())
            .kubeconfig(kubeconfig)
            .serving(server.pipe()),
    )
    .await;
    let window = windows.open("main");
    let mut contexts = core.catalog.subscribe();
    let space = core.state.open_space("kind-a").id;
    let planning = tokio::spawn({
        let core = Arc::clone(&core);
        let window = Arc::clone(&window);
        async move {
            let target = twigo_ipc::ResourceRef {
                gvr: twigo_ipc::Gvr {
                    group: String::new(),
                    version: "v1".to_owned(),
                    resource: "configmaps".to_owned(),
                },
                namespaced: true,
                namespace: Some("a".to_owned()),
                name: "m".to_owned(),
            };
            let request = twigo_ipc::PlanRequest::Delete {
                space,
                targets: vec![target],
            };
            core.command_plan(&window, request).await
        }
    });
    until("the plan's read reaches the server", || {
        !server.seen().is_empty()
    })
    .await;

    // The same server, but what the kubeconfig says of the context changed,
    // as when it is pointed elsewhere: its clients are rebuilt.
    contexts.borrow_and_update();
    std::fs::write(
        dir.path().join("config"),
        kubeconfig.replace(
            "context: { cluster: c, user: u }",
            "context: { cluster: c, user: u, extensions: [{ name: twigo, extension: { readOnly: false } }] }",
        ),
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), contexts.changed())
        .await
        .expect("the catalog reads the edit")
        .unwrap();
    server.release();
    let plan = planning.await.unwrap().unwrap();

    assert_eq!(
        execute(&core, &window, plan.id, None).await,
        Err(ErrorCode::ActionClusterChanged)
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(server.lines(), ["GET /api/v1/namespaces/a/configmaps/m"]);
}

fn scripted(answer: fn(&str, usize) -> (u16, &'static str)) -> Script {
    Script::new(move |line, before| {
        let (status, body) = answer(line, before);
        (status, body.to_owned())
    })
}

#[tokio::test]
async fn a_scale_that_lost_to_another_write_reads_again_and_its_undo_holds_to_its_own() {
    const OBJECT: &str = "GET /apis/apps/v1/namespaces/a/deployments/d";
    const SCALE: &str = "GET /apis/apps/v1/namespaces/a/deployments/d/scale";
    const PATCH: &str = "PATCH /apis/apps/v1/namespaces/a/deployments/d/scale";
    let server = scripted(|line, before| match (line, before) {
        (OBJECT, 0 | 1) => (
            200,
            r#"{"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"d","namespace":"a","uid":"u-1","generation":1,"resourceVersion":"1"}}"#,
        ),
        (OBJECT, 2) => (
            200,
            r#"{"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"d","namespace":"a","uid":"u-1","generation":1,"resourceVersion":"2"}}"#,
        ),
        (OBJECT, _) => (
            200,
            r#"{"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"d","namespace":"a","uid":"u-1","generation":2,"resourceVersion":"3"}}"#,
        ),
        (SCALE, _) => (
            200,
            r#"{"apiVersion":"autoscaling/v1","kind":"Scale","metadata":{"name":"d","namespace":"a"},"spec":{"replicas":1}}"#,
        ),
        (PATCH, 0) => (
            409,
            r#"{"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Conflict","code":409}"#,
        ),
        (PATCH, _) => (
            200,
            r#"{"apiVersion":"autoscaling/v1","kind":"Scale","metadata":{"name":"d","namespace":"a"},"spec":{"replicas":3}}"#,
        ),
        _ => (404, r#"{"kind":"Status","apiVersion":"v1","code":404}"#),
    });
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = marked(
        TestCore::new(dir.path())
            .kubeconfig(KUBECONFIG)
            .serving(server.pipe()),
    )
    .await;
    let window = windows.open("main");
    let space = core.state.open_space("kind-a").id;
    let target = twigo_ipc::ResourceRef {
        gvr: twigo_ipc::Gvr {
            group: "apps".to_owned(),
            version: "v1".to_owned(),
            resource: "deployments".to_owned(),
        },
        namespaced: true,
        namespace: Some("a".to_owned()),
        name: "d".to_owned(),
    };
    let request = twigo_ipc::PlanRequest::Scale {
        space: space.clone(),
        target,
        replicas: 3,
    };
    let plan = core.command_plan(&window, request).await.unwrap();
    assert_eq!(plan.friction, Friction::AtOnce);
    let (told, send) = events();
    core.command_execute(
        &window,
        Execute {
            plan: plan.id,
            typed: None,
        },
        send,
    )
    .await
    .unwrap();
    until("the scale ends", || !told.lock().unwrap().is_empty()).await;
    assert!(
        matches!(
            told.lock().unwrap().as_slice(),
            [OperationEvent::Done { text, undo_until: Some(_) }] if text == "Scaled deployment d to 3"
        ),
        "{:?}",
        told.lock().unwrap()
    );
    let patches: Vec<Value> = server
        .seen()
        .iter()
        .filter(|(line, _)| line == PATCH)
        .map(|(_, body)| serde_json::from_str(body).unwrap())
        .collect();
    assert_eq!(
        patches,
        [
            json!({ "metadata": { "resourceVersion": "1" }, "spec": { "replicas": 3 } }),
            json!({ "metadata": { "resourceVersion": "2" }, "spec": { "replicas": 3 } }),
        ]
    );

    let undo = twigo_ipc::PlanRequest::Undo { space };
    let plan = core.command_plan(&window, undo).await.unwrap();
    let (told, send) = events();
    core.command_execute(
        &window,
        Execute {
            plan: plan.id,
            typed: None,
        },
        send,
    )
    .await
    .unwrap();
    until("the undo ends", || !told.lock().unwrap().is_empty()).await;
    assert_eq!(
        told.lock().unwrap().as_slice(),
        [OperationEvent::Done {
            text: "Scaled deployment d back to 1".to_owned(),
            undo_until: None,
        }]
    );
}

async fn scripted_core(server: &Script, dir: &Path) -> (Started, Arc<Window>, String) {
    let (core, windows) = marked(
        TestCore::new(dir)
            .kubeconfig(KUBECONFIG)
            .serving(server.pipe()),
    )
    .await;
    let space = core.state.open_space("kind-a").id;
    (core, windows.open("main"), space)
}

fn object(group: &str, resource: &str, name: &str) -> twigo_ipc::ResourceRef {
    twigo_ipc::ResourceRef {
        gvr: twigo_ipc::Gvr {
            group: group.to_owned(),
            version: "v1".to_owned(),
            resource: resource.to_owned(),
        },
        namespaced: true,
        namespace: Some("a".to_owned()),
        name: name.to_owned(),
    }
}

fn run_end(told: &Mutex<Vec<OperationEvent>>) -> Option<OperationEvent> {
    let told = told.lock().unwrap();
    told.iter()
        .find(|event| !matches!(event, OperationEvent::Running { .. }))
        .cloned()
}

async fn ran(core: &Core, window: &Window, plan: PlanId) -> Vec<OperationEvent> {
    let (told, send) = events();
    core.command_execute(window, Execute { plan, typed: None }, send)
        .await
        .unwrap();
    until("the run ends", || run_end(&told).is_some()).await;
    told.lock().unwrap().clone()
}

fn drained_pod(name: &str, owner: &str, phase: &str) -> String {
    format!(
        r#"{{"metadata":{{"name":"{name}","namespace":"a","uid":"u-{name}","ownerReferences":[{{"apiVersion":"apps/v1","kind":"{owner}","name":"o","uid":"o","controller":true}}]}},"spec":{{"nodeName":"n","containers":[{{"name":"app","image":"x"}}]}},"status":{{"phase":"{phase}"}}}}"#
    )
}

const NODE_READ: &str = "GET /api/v1/nodes/n";
const CORDON: &str = "PATCH /api/v1/nodes/n";
const NODE: &str =
    r#"{"apiVersion":"v1","kind":"Node","metadata":{"name":"n","uid":"u-n"},"spec":{}}"#;

#[tokio::test]
async fn a_drain_evicts_no_pod_that_came_on_its_node_after_the_plan() {
    let pod = |name| drained_pod(name, "ReplicaSet", "Running");
    let server = Script::new(move |line, before| match line {
        NODE_READ | CORDON => (200, NODE.to_owned()),
        _ if line.starts_with("GET /api/v1/pods?") => {
            let pods = match before {
                0 => pod("web-1"),
                _ => [pod("web-1"), pod("web-2")].join(","),
            };
            (
                200,
                format!(r#"{{"kind":"PodList","metadata":{{}},"items":[{pods}]}}"#),
            )
        }
        _ => (404, NOT_FOUND.to_owned()),
    });
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = scripted_core(&server, dir.path()).await;
    let request = PlanRequest::Drain {
        space,
        node: "n".to_owned(),
    };
    let plan = core.command_plan(&window, request).await.unwrap();
    let told = ran(&core, &window, plan.id).await;

    let [OperationEvent::Failed { error, .. }] = told.as_slice() else {
        panic!("the run failed: {told:?}");
    };
    assert_eq!(error.code, ErrorCode::ActionDrainRefused);
    assert_eq!(
        error.message,
        "Node n stays cordoned: 1 pod came that the plan did not take: a/web-2; drain the node again to take it"
    );
    let changed: Vec<String> = server
        .lines()
        .into_iter()
        .filter(|line| !line.starts_with("GET "))
        .collect();
    assert_eq!(changed, [CORDON]);
}

#[tokio::test]
async fn a_drain_leaves_a_pod_that_came_on_its_node_after_the_plan_and_finished_and_names_it() {
    const EVICTION: &str = "POST /api/v1/namespaces/a/pods/web-1/eviction";
    let server = Script::holding(
        |line, before| match line {
            NODE_READ | CORDON => (200, NODE.to_owned()),
            EVICTION => (201, r#"{"kind":"Status","apiVersion":"v1"}"#.to_owned()),
            _ if line.contains("sendInitialEvents=true") => (
                400,
                r#"{"kind":"Status","apiVersion":"v1","code":400}"#.to_owned(),
            ),
            _ if line.starts_with("GET /api/v1/pods?") => {
                let web = drained_pod("web-1", "ReplicaSet", "Running");
                let job = drained_pod("job-1", "Job", "Succeeded");
                let pods = match before {
                    0 => web,
                    1 => [web, job].join(","),
                    _ => job,
                };
                (
                    200,
                    format!(
                        r#"{{"kind":"PodList","metadata":{{"resourceVersion":"1"}},"items":[{pods}]}}"#
                    ),
                )
            }
            _ => (404, NOT_FOUND.to_owned()),
        },
        |line| line.contains("watch=true") && !line.contains("sendInitialEvents=true"),
    );
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = scripted_core(&server, dir.path()).await;
    let request = PlanRequest::Drain {
        space,
        node: "n".to_owned(),
    };
    let plan = core.command_plan(&window, request).await.unwrap();
    let ended = ran(&core, &window, plan.id).await.pop().unwrap();

    let OperationEvent::Done { text, .. } = ended else {
        panic!("the run ended otherwise: {ended:?}");
    };
    assert_eq!(
        text,
        "Drained node n; 1 pod came after the plan and finished, so Twigo left it: a/job-1"
    );
    let changed: Vec<String> = server
        .lines()
        .into_iter()
        .filter(|line| !line.starts_with("GET ") && !line.contains("selfsubjectaccessreviews"))
        .collect();
    assert_eq!(changed, [CORDON, EVICTION]);
}

#[tokio::test]
async fn a_drain_that_a_budget_holds_back_can_be_stopped_and_says_what_was_refused_before() {
    let server = Script::new(|line, _| match line {
        NODE_READ | CORDON => (200, NODE.to_owned()),
        _ if line.starts_with("GET /api/v1/pods?") => {
            let pods =
                ["web-1", "web-2", "web-3"].map(|name| drained_pod(name, "ReplicaSet", "Running"));
            (
                200,
                format!(
                    r#"{{"kind":"PodList","metadata":{{}},"items":[{}]}}"#,
                    pods.join(",")
                ),
            )
        }
        _ if line.ends_with("/pods/web-1/eviction") => (201, r#"{"kind":"Status"}"#.to_owned()),
        _ if line.ends_with("/pods/web-2/eviction") => (
            429,
            r#"{"kind":"Status","apiVersion":"v1","code":429}"#.to_owned(),
        ),
        _ if line.ends_with("/pods/web-3/eviction") => (
            403,
            r#"{"kind":"Status","apiVersion":"v1","code":403,"message":"no"}"#.to_owned(),
        ),
        _ if line.ends_with("/pods/web-2") => (200, drained_pod("web-2", "ReplicaSet", "Running")),
        _ => (404, NOT_FOUND.to_owned()),
    });
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = scripted_core(&server, dir.path()).await;
    let request = PlanRequest::Drain {
        space,
        node: "n".to_owned(),
    };
    let plan = core.command_plan(&window, request).await.unwrap();
    let (told, send) = events();
    let execute = Execute {
        plan: plan.id,
        typed: None,
    };
    core.command_execute(&window, execute, send).await.unwrap();
    until("one is refused and the budget holds one back", || {
        told.lock().unwrap().len() == 2
            && server
                .lines()
                .iter()
                .any(|line| line.ends_with("/web-3/eviction"))
    })
    .await;
    core.command_cancel(&window, plan.id);
    until("the run ends", || run_end(&told).is_some()).await;
    let sending = |text: &str| OperationEvent::Running {
        text: text.to_owned(),
        sending: true,
    };
    assert_eq!(
        *told.lock().unwrap(),
        [
            sending("Evicting 3 pods from node n"),
            sending("A disruption budget holds pod a/web-2 back; asking again in 5 s"),
            OperationEvent::Failed {
                error: IpcError::new(
                    ErrorCode::ServerForbidden,
                    "Stopped draining node n, which stays cordoned; it evicted 1 of 3 pods; evicting pod a/web-3 failed: no",
                ),
                done: Vec::new(),
            },
        ]
    );
}

#[tokio::test]
async fn a_drain_that_is_stopped_sends_no_eviction_that_waits_for_a_stream() {
    const PODS: usize = 60;
    const STREAMS: usize = 28;
    let server = Script::holding(
        |line, _| match line {
            NODE_READ | CORDON => (200, NODE.to_owned()),
            _ if line.ends_with("/eviction") => (201, r#"{"kind":"Status"}"#.to_owned()),
            _ if line.starts_with("GET /api/v1/pods?") => {
                let pods: Vec<String> = (0..PODS)
                    .map(|n| drained_pod(&format!("web-{n}"), "ReplicaSet", "Running"))
                    .collect();
                (
                    200,
                    format!(
                        r#"{{"kind":"PodList","metadata":{{}},"items":[{}]}}"#,
                        pods.join(",")
                    ),
                )
            }
            _ => (404, NOT_FOUND.to_owned()),
        },
        |line| line.ends_with("/eviction"),
    );
    let evictions = || {
        let lines = server.lines();
        lines
            .iter()
            .filter(|line| line.ends_with("/eviction"))
            .count()
    };
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = scripted_core(&server, dir.path()).await;
    let request = PlanRequest::Drain {
        space,
        node: "n".to_owned(),
    };
    let plan = core.command_plan(&window, request).await.unwrap();
    let (told, send) = events();
    let execute = Execute {
        plan: plan.id,
        typed: None,
    };
    core.command_execute(&window, execute, send).await.unwrap();
    let usage = core.clients("kind-a").await.unwrap().usage();
    until("the evictions take every stream", || {
        let requests = usage.borrow().requests;
        evictions() == STREAMS && requests.queued >= PODS - STREAMS
    })
    .await;
    core.command_cancel(&window, plan.id);
    until("nothing but the pods' list waits", || {
        usage.borrow().requests.queued <= 1
    })
    .await;
    assert_eq!(run_end(&told), None);
    until("the run ends", || {
        server.release();
        run_end(&told).is_some()
    })
    .await;
    assert_eq!(evictions(), STREAMS);
    assert_eq!(
        run_end(&told),
        Some(OperationEvent::Stopped {
            text: "Stopped draining node n, which stays cordoned; it evicted 28 of 60 pods"
                .to_owned(),
            done: Vec::new(),
        })
    );
}

#[tokio::test]
async fn a_drain_with_nothing_to_wait_for_tells_of_no_wait() {
    const FORBIDDEN: &str = r#"{"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Forbidden","code":403,"message":"no"}"#;
    let evicting = OperationEvent::Running {
        text: "Evicting 1 pod from node n".to_owned(),
        sending: true,
    };
    for (pods, tells) in [
        (String::new(), vec![]),
        (
            drained_pod("web-1", "ReplicaSet", "Running"),
            vec![evicting],
        ),
    ] {
        let refused = !pods.is_empty();
        let server = Script::holding(
            move |line, _| match line {
                NODE_READ | CORDON => (200, NODE.to_owned()),
                _ if line.ends_with("/eviction") => (403, FORBIDDEN.to_owned()),
                _ if line.contains("sendInitialEvents=true") => (
                    400,
                    r#"{"kind":"Status","apiVersion":"v1","code":400}"#.to_owned(),
                ),
                _ if line.starts_with("GET /api/v1/pods?") => (
                    200,
                    format!(
                        r#"{{"kind":"PodList","metadata":{{"resourceVersion":"1"}},"items":[{pods}]}}"#
                    ),
                ),
                _ => (404, NOT_FOUND.to_owned()),
            },
            |line| line.contains("watch=true") && !line.contains("sendInitialEvents=true"),
        );
        let dir = tempfile::tempdir().unwrap();
        let (core, window, space) = scripted_core(&server, dir.path()).await;
        let request = PlanRequest::Drain {
            space,
            node: "n".to_owned(),
        };
        let plan = core.command_plan(&window, request).await.unwrap();
        let mut told = ran(&core, &window, plan.id).await;
        match told.pop().unwrap() {
            OperationEvent::Failed { error, .. } if refused => {
                assert_eq!(error.code, ErrorCode::ServerForbidden);
            }
            OperationEvent::Done { text, .. } if !refused => assert_eq!(text, "Drained node n"),
            other => panic!("the run ended otherwise: {other:?}"),
        }
        assert_eq!(told, tells);
    }
}

#[tokio::test]
async fn a_drain_whose_every_eviction_was_answered_says_that_it_only_waits() {
    let server = Script::holding(
        |line, _| match line {
            NODE_READ | CORDON => (200, NODE.to_owned()),
            _ if line.ends_with("/eviction") => (201, r#"{"kind":"Status"}"#.to_owned()),
            _ if line.starts_with("GET /api/v1/pods?") => {
                let pod = drained_pod("web-1", "ReplicaSet", "Running");
                (
                    200,
                    format!(r#"{{"kind":"PodList","metadata":{{}},"items":[{pod}]}}"#),
                )
            }
            _ => (404, NOT_FOUND.to_owned()),
        },
        |line| line.contains("watch=true"),
    );
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = scripted_core(&server, dir.path()).await;
    let request = PlanRequest::Drain {
        space,
        node: "n".to_owned(),
    };
    let plan = core.command_plan(&window, request).await.unwrap();
    let (told, send) = events();
    let execute = Execute {
        plan: plan.id,
        typed: None,
    };
    core.command_execute(&window, execute, send).await.unwrap();
    let waiting = OperationEvent::Running {
        text: "Waiting for 1 of 1 pod to leave node n".to_owned(),
        sending: false,
    };
    until("it waits, with the pods' list still to come", || {
        told.lock().unwrap().contains(&waiting)
    })
    .await;
    core.command_cancel(&window, plan.id);
    until("the run ends", || run_end(&told).is_some()).await;
    assert!(matches!(
        run_end(&told),
        Some(OperationEvent::Stopped { .. })
    ));
}

#[tokio::test]
async fn a_wait_for_objects_to_go_says_it_cannot_watch_them_once_the_context_names_another_cluster()
{
    const PODS: [&str; 2] = ["web-1", "web-2"];
    const DRAINED: &str = "Evicted 2 pods from node n; Twigo cannot watch them go";
    const DELETED: &str = "Deleted 2 pods; Twigo cannot watch them go";
    fn writes(line: &str) -> bool {
        line.ends_with("/eviction") || line.starts_with("DELETE ")
    }
    fn watches(line: &str) -> bool {
        line.contains("watch=true") && !line.contains("sendInitialEvents=true")
    }
    let pod = |name: &str| drained_pod(name, "ReplicaSet", "Running");
    for (drains, writing, said) in [
        (true, false, DRAINED),
        (true, true, DRAINED),
        (false, false, DELETED),
        (false, true, DELETED),
    ] {
        let moved = Arc::new(AtomicBool::new(false));
        let status = |code: u16| {
            (
                code,
                format!(r#"{{"kind":"Status","apiVersion":"v1","code":{code}}}"#),
            )
        };
        let server = Script::holding(
            {
                let moved = Arc::clone(&moved);
                move |line, _| match line {
                    NODE_READ | CORDON => (200, NODE.to_owned()),
                    _ if watches(line) => (200, String::new()),
                    _ if line.contains("sendInitialEvents=true") => status(400),
                    _ if line.contains("/pods?") => {
                        let pods = if moved.load(Ordering::SeqCst) {
                            String::new()
                        } else {
                            PODS.map(pod).join(",")
                        };
                        (
                            200,
                            format!(
                                r#"{{"kind":"PodList","metadata":{{"resourceVersion":"1"}},"items":[{pods}]}}"#
                            ),
                        )
                    }
                    _ if line.ends_with("/eviction") => status(201),
                    _ => PODS
                        .into_iter()
                        .find(|name| line.ends_with(&format!("/pods/{name}")))
                        .map_or((404, NOT_FOUND.to_owned()), |name| (200, pod(name))),
                }
            },
            move |line| writing && writes(line),
        );
        let dir = tempfile::tempdir().unwrap();
        let (core, window, space) = scripted_core(&server, dir.path()).await;
        let request = if drains {
            PlanRequest::Drain {
                space,
                node: "n".to_owned(),
            }
        } else {
            PlanRequest::Delete {
                space,
                targets: PODS.map(|name| object("", "pods", name)).to_vec(),
            }
        };
        let plan = core.command_plan(&window, request).await.unwrap();
        let typed = match plan.friction {
            Friction::Typed { text } => Some(text),
            _ => None,
        };
        let execute = Execute {
            plan: plan.id,
            typed,
        };
        let (told, send) = events();
        core.command_execute(&window, execute, send).await.unwrap();
        until("the run has come so far", || {
            let lines = server.lines();
            let listed = !drains || lines.iter().any(|line| watches(line));
            if writing {
                lines.iter().filter(|line| writes(line)).count() == PODS.len() && listed
            } else {
                let waits = |event: &OperationEvent| {
                    matches!(
                        event,
                        OperationEvent::Running { text, sending: false }
                            if text.starts_with("Waiting for 2 of 2 pods")
                    )
                };
                told.lock().unwrap().iter().any(waits) && listed
            }
        })
        .await;

        let mut fingerprint = core.catalog().fingerprint("kind-a").await;
        moved.store(true, Ordering::SeqCst);
        std::fs::write(
            dir.path().join("config"),
            KUBECONFIG.replace("127.0.0.1:1", "127.0.0.1:2"),
        )
        .unwrap();
        fingerprint.changed().await.unwrap();
        PODS.iter().for_each(|_| server.release());
        until("the run ends", || run_end(&told).is_some()).await;
        let Some(OperationEvent::Done { text, .. }) = run_end(&told) else {
            panic!("the run ended otherwise: {told:?}");
        };
        assert_eq!(text, said, "writing: {writing}");
    }
}

#[tokio::test]
async fn a_custom_resource_that_left_its_replicas_unset_is_scaled_without_an_undo() {
    const OBJECT: &str = "GET /apis/example.com/v1/namespaces/a/widgets/w";
    const SCALE: &str = "GET /apis/example.com/v1/namespaces/a/widgets/w/scale";
    const PATCH: &str = "PATCH /apis/example.com/v1/namespaces/a/widgets/w/scale";
    let server = scripted(|line, _| match line {
        OBJECT => (
            200,
            r#"{"apiVersion":"example.com/v1","kind":"Widget","metadata":{"name":"w","namespace":"a","uid":"u-1","generation":1,"resourceVersion":"1"},"spec":{}}"#,
        ),
        SCALE => (
            200,
            r#"{"apiVersion":"autoscaling/v1","kind":"Scale","metadata":{"name":"w","namespace":"a","resourceVersion":"1"},"spec":{}}"#,
        ),
        PATCH => (
            200,
            r#"{"apiVersion":"autoscaling/v1","kind":"Scale","metadata":{"name":"w","namespace":"a","resourceVersion":"2"},"spec":{"replicas":3}}"#,
        ),
        _ => (404, r#"{"kind":"Status","apiVersion":"v1","code":404}"#),
    });
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = scripted_core(&server, dir.path()).await;
    let request = twigo_ipc::PlanRequest::Scale {
        space: space.clone(),
        target: object("example.com", "widgets", "w"),
        replicas: 3,
    };
    let plan = core.command_plan(&window, request).await.unwrap();
    assert_eq!(plan.friction, Friction::Confirm);
    assert!(!plan.destructive);
    assert_eq!(
        plan.consequences,
        ["Twigo cannot tell its replicas at 0 from replicas left unset, so it offers no undo."]
    );
    assert_eq!(
        ran(&core, &window, plan.id).await,
        [OperationEvent::Done {
            text: "Scaled widget w to 3".to_owned(),
            undo_until: None,
        }]
    );
    let request = twigo_ipc::PlanRequest::Scale {
        space,
        target: object("example.com", "widgets", "w"),
        replicas: 0,
    };
    let plan = core.command_plan(&window, request).await.unwrap();
    assert_eq!(plan.friction, Friction::Confirm);
    assert_eq!(
        ran(&core, &window, plan.id).await,
        [OperationEvent::Done {
            text: "Scaled widget w to 0".to_owned(),
            undo_until: None,
        }]
    );
}

#[tokio::test]
async fn a_job_that_ended_since_its_plan_is_neither_suspended_nor_put_back() {
    const SUSPENDED: &str = "GET /apis/batch/v1/namespaces/a/jobs/j";
    const RESUMED: &str = "GET /apis/batch/v1/namespaces/a/jobs/r";
    const RESUME: &str = "PATCH /apis/batch/v1/namespaces/a/jobs/r";
    let server = scripted(|line, before| match (line, before) {
        (SUSPENDED, 0) => (
            200,
            r#"{"apiVersion":"batch/v1","kind":"Job","metadata":{"name":"j","namespace":"a","uid":"u-j","generation":1,"resourceVersion":"1"},"spec":{},"status":{}}"#,
        ),
        (SUSPENDED, _) => (
            200,
            r#"{"apiVersion":"batch/v1","kind":"Job","metadata":{"name":"j","namespace":"a","uid":"u-j","generation":1,"resourceVersion":"2"},"spec":{},"status":{"conditions":[{"type":"Complete","status":"True"}]}}"#,
        ),
        (RESUMED, 0 | 1) => (
            200,
            r#"{"apiVersion":"batch/v1","kind":"Job","metadata":{"name":"r","namespace":"a","uid":"u-r","generation":1,"resourceVersion":"1"},"spec":{"suspend":true},"status":{}}"#,
        ),
        (RESUMED, _) => (
            200,
            r#"{"apiVersion":"batch/v1","kind":"Job","metadata":{"name":"r","namespace":"a","uid":"u-r","generation":2,"resourceVersion":"3"},"spec":{"suspend":false},"status":{"conditions":[{"type":"Complete","status":"True"}]}}"#,
        ),
        (RESUME, _) => (
            200,
            r#"{"apiVersion":"batch/v1","kind":"Job","metadata":{"name":"r","namespace":"a","uid":"u-r","generation":2,"resourceVersion":"2"},"spec":{"suspend":false},"status":{}}"#,
        ),
        _ => (404, r#"{"kind":"Status","apiVersion":"v1","code":404}"#),
    });
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = scripted_core(&server, dir.path()).await;
    let suspend = |name: &str, suspend| twigo_ipc::PlanRequest::Suspend {
        space: space.clone(),
        target: object("batch", "jobs", name),
        suspend,
    };

    let plan = core
        .command_plan(&window, suspend("j", true))
        .await
        .unwrap();
    let told = ran(&core, &window, plan.id).await;
    let [OperationEvent::Failed { error, .. }] = told.as_slice() else {
        panic!("{told:?}");
    };
    assert_eq!(error.code, ErrorCode::ActionNoChange);
    assert!(
        !server
            .lines()
            .iter()
            .any(|line| line.split('?').next() == Some("PATCH /apis/batch/v1/namespaces/a/jobs/j")),
        "nothing was written to j"
    );

    let plan = core
        .command_plan(&window, suspend("r", false))
        .await
        .unwrap();
    let told = ran(&core, &window, plan.id).await;
    assert!(
        matches!(
            told.as_slice(),
            [OperationEvent::Done {
                undo_until: Some(_),
                ..
            }]
        ),
        "{told:?}"
    );
    let undo = twigo_ipc::PlanRequest::Undo {
        space: space.clone(),
    };
    let refused = core.command_plan(&window, undo).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::ActionObjectChanged);
}

fn previewed(name: &str) -> Previewed {
    Previewed {
        context: "kind-a".to_owned(),
        group: String::new(),
        kind: "ConfigMap".to_owned(),
        namespace: Some("a".to_owned()),
        name: name.to_owned(),
    }
}

fn plan_of(bus: &Bus, window: &Window, object: &Previewed, runs: &Runs) -> twigo_ipc::Plan {
    let started = bus.start_preview(window, object);
    plan_started(bus, window, object, started, runs).unwrap()
}

fn plan_started(
    bus: &Bus,
    window: &Window,
    object: &Previewed,
    started: u64,
    runs: &Runs,
) -> Result<twigo_ipc::Plan, IpcError> {
    let mut planned = planned(Risk::Reviewed, runs);
    on_context(&mut planned).previewed = Some(preview_of(object, started));
    bus.keep(bus.plan(window), planned)
}

fn preview_of(object: &Previewed, started: u64) -> FromPreview {
    FromPreview {
        object: object.clone(),
        started,
        proposed: None,
    }
}

fn revert() -> Revert {
    Revert {
        target: Target::in_context("kind-a".to_owned(), NODES.resource(), None, "n1".to_owned())
            .unwrap(),
        subresource: None,
        content_type: STRATEGIC_MERGE_PATCH,
        patch: json!({ "spec": { "unschedulable": null } }),
        uid: "u-1".to_owned(),
        unchanged: Unchanged::Flag {
            pointer: "/spec/unschedulable",
            set: true,
        },
        asks: Asks::Nothing,
        said: Vec::new(),
        what: "node n1".to_owned(),
        past: "cordoned",
        question: String::new(),
        doing: String::new(),
        done: String::new(),
        kubectl: None,
    }
}

#[tokio::test]
async fn a_manifest_whose_preview_fails_at_discovery_still_ends_the_older_preview_and_its_plan() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = running(dir.path()).await;
    let window = windows.open("main");
    core.catalog.contexts().await;
    core.state.open_space("kind-a");
    let object = previewed("m");
    let runs = Runs::default();
    let waiting = plan_of(&core.bus, &window, &object, &runs);
    let started = core.bus.start_preview(&window, &object);
    let kept = core
        .bus
        .keep_preview(&window, preview_of(&object, started), Prepared::of(&object))
        .unwrap();
    let waiting_after = plan_started(&core.bus, &window, &object, started, &runs).unwrap();

    let refused = core
        .apply_preview(
            &window,
            twigo_ipc::ApplyRequest {
                space: "kind-a".to_owned(),
                opened: None,
                edited: json!({
                    "apiVersion": "v1",
                    "kind": "ConfigMap",
                    "metadata": { "name": "m", "namespace": "a" },
                }),
                force: false,
                drop: Vec::new(),
                draft: None,
            },
        )
        .await;
    assert!(refused.is_err(), "{refused:?}");

    assert!(
        core.bus.take_preview(&window, kept, |_| Ok(())).is_err(),
        "the older preview is gone"
    );
    assert_eq!(
        execute(&core, &window, waiting_after.id, None).await,
        Err(ErrorCode::BusNotWaiting)
    );
    assert_eq!(
        execute(&core, &window, waiting.id, None).await,
        Err(ErrorCode::BusNotWaiting)
    );
}

const CORE: &str = "GET /api";
const GROUPS: &str = "GET /apis";
const SERVES_CONFIG_MAPS: &str = r#"{"kind":"APIGroupDiscoveryList","apiVersion":"apidiscovery.k8s.io/v2","metadata":{},"items":[{"metadata":{"name":""},"versions":[{"version":"v1","freshness":"Current","resources":[{"resource":"configmaps","responseKind":{"group":"","version":"v1","kind":"ConfigMap"},"scope":"Namespaced","verbs":["get","list","patch"]}]}]}]}"#;
const SERVES_NO_GROUP: &str = r#"{"kind":"APIGroupDiscoveryList","apiVersion":"apidiscovery.k8s.io/v2","metadata":{},"items":[]}"#;
const SERVES_GADGETS: &str = r#"{"kind":"APIGroupDiscoveryList","apiVersion":"apidiscovery.k8s.io/v2","metadata":{},"items":[{"metadata":{"name":"example.com"},"versions":[{"version":"v1","freshness":"Current","resources":[{"resource":"gadgets","responseKind":{"group":"example.com","version":"v1","kind":"Gadget"},"scope":"Namespaced","verbs":["get","list","patch"]}]}]}]}"#;
const NOT_FOUND: &str = r#"{"kind":"Status","apiVersion":"v1","code":404}"#;

fn manifest(space: &str, api_version: &str, kind: &str) -> twigo_ipc::ApplyRequest {
    twigo_ipc::ApplyRequest {
        space: space.to_owned(),
        opened: None,
        edited: json!({
            "apiVersion": api_version,
            "kind": kind,
            "metadata": { "name": "m", "namespace": "a" },
        }),
        force: false,
        drop: Vec::new(),
        draft: None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stops {
    AsItStarts,
    AsItAsksWhetherTheNewOneCanBeMade,
    AsItFirstReadsTheOldOne,
    AsItReadsTheOldOneAgain,
    AsItCreates,
    Never,
}

#[tokio::test]
async fn a_replace_that_is_stopped_sends_nothing_more_and_says_how_far_it_came() {
    const READ: &str = "GET /api/v1/namespaces/a/pods/m";
    const DELETE: &str = "DELETE /api/v1/namespaces/a/pods/m";
    const CREATE: &str = "POST /api/v1/namespaces/a/pods";
    const REFUSED: &str = r#"{"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Invalid","code":422,"message":"spec: Forbidden","details":{"causes":[{"reason":"FieldValueForbidden","field":"spec","message":"field is immutable"}]}}"#;
    let pod = |image: &str| {
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": { "name": "m", "namespace": "a", "uid": "u-m", "resourceVersion": "1" },
            "spec": { "containers": [{ "name": "app", "image": image }] },
        })
    };
    let sending = |text: &str| OperationEvent::Running {
        text: text.to_owned(),
        sending: true,
    };
    let stopped = |text: &str| OperationEvent::Stopped {
        text: text.to_owned(),
        done: Vec::new(),
    };
    let waiting = sending("Waiting for pod m to go");
    let creating = sending("Creating pod m");
    let done = OperationEvent::Done {
        text: "Recreated pod m".to_owned(),
        undo_until: None,
    };
    let table = [
        (
            Stops::AsItStarts,
            vec![stopped("Stopped recreating pod m, and deleted nothing")],
            vec![],
        ),
        (
            Stops::AsItAsksWhetherTheNewOneCanBeMade,
            vec![stopped("Stopped recreating pod m, and deleted nothing")],
            vec![],
        ),
        (
            Stops::AsItFirstReadsTheOldOne,
            vec![
                waiting.clone(),
                stopped("Stopped once pod m was deleted, and created nothing"),
            ],
            vec![DELETE],
        ),
        (
            Stops::AsItReadsTheOldOneAgain,
            vec![
                waiting.clone(),
                stopped(
                    "Stopped waiting for pod m, which is still being deleted, and created nothing",
                ),
            ],
            vec![DELETE],
        ),
        (
            Stops::AsItCreates,
            vec![
                waiting.clone(),
                creating.clone(),
                stopped("Stopped once pod m was gone, and created nothing"),
            ],
            vec![DELETE],
        ),
        (
            Stops::Never,
            vec![waiting, creating.clone(), done],
            vec![DELETE, CREATE],
        ),
    ];
    for (stops, ended, writes) in table {
        let ran = Arc::new(AtomicBool::new(false));
        let deleted = Arc::new(AtomicBool::new(false));
        let reads = AtomicUsize::new(0);
        let held = Arc::new(AtomicBool::new(false));
        let live = pod("one").to_string();
        let server = Script::holding(
            {
                let deleted = Arc::clone(&deleted);
                let lingers = stops == Stops::AsItReadsTheOldOneAgain;
                move |line, _| match line {
                    CORE => (
                        200,
                        SERVES_CONFIG_MAPS
                            .replace("configmaps", "pods")
                            .replace("ConfigMap", "Pod"),
                    ),
                    GROUPS => (200, SERVES_NO_GROUP.to_owned()),
                    READ if !lingers && deleted.load(Ordering::SeqCst) => {
                        (404, NOT_FOUND.to_owned())
                    }
                    READ => (200, live.clone()),
                    DELETE => {
                        deleted.store(true, Ordering::SeqCst);
                        (200, live.clone())
                    }
                    _ if line.starts_with("PATCH ") => (422, REFUSED.to_owned()),
                    _ if line.starts_with(CREATE) => (201, live.clone()),
                    _ => (404, NOT_FOUND.to_owned()),
                }
            },
            {
                let (ran, held) = (Arc::clone(&ran), Arc::clone(&held));
                move |line| {
                    let again = line == READ && deleted.load(Ordering::SeqCst);
                    let read = again.then(|| reads.fetch_add(1, Ordering::SeqCst));
                    let holds = match stops {
                        Stops::AsItAsksWhetherTheNewOneCanBeMade => {
                            ran.load(Ordering::SeqCst) && line.starts_with(CREATE)
                        }
                        Stops::AsItFirstReadsTheOldOne => read == Some(0),
                        Stops::AsItReadsTheOldOneAgain => read == Some(1),
                        Stops::AsItStarts | Stops::AsItCreates | Stops::Never => false,
                    };
                    held.fetch_or(holds, Ordering::SeqCst);
                    holds
                }
            },
        );
        let dir = tempfile::tempdir().unwrap();
        let (core, window, space) = scripted_core(&server, dir.path()).await;
        let request = twigo_ipc::ApplyRequest {
            edited: pod("two"),
            ..manifest(&space, "v1", "Pod")
        };
        let previewed = core.apply_preview(&window, request).await.unwrap();
        let twigo_ipc::ApplyPreviewed::Immutable {
            recreate: Some(preview),
            ..
        } = previewed
        else {
            panic!("{previewed:?}");
        };
        let request = PlanRequest::Apply { space, preview };
        let plan = core.command_plan(&window, request).await.unwrap();
        let typed = match plan.friction {
            Friction::Typed { text } => Some(text),
            _ => None,
        };
        let (told, mut tell) = events();
        let send = {
            let (core, window) = (Arc::clone(&core), Arc::clone(&window));
            let creating = (stops == Stops::AsItCreates).then(|| creating.clone());
            move |event| {
                if creating.as_ref() == Some(&event) {
                    core.command_cancel(&window, plan.id);
                }
                tell(event)
            }
        };
        let execute = Execute {
            plan: plan.id,
            typed,
        };
        let before = server.lines().len();
        ran.store(true, Ordering::SeqCst);
        core.command_execute(&window, execute, send).await.unwrap();
        match stops {
            Stops::AsItStarts => core.command_cancel(&window, plan.id),
            Stops::AsItCreates | Stops::Never => {}
            _ => {
                until("the server holds a request", || held.load(Ordering::SeqCst)).await;
                core.command_cancel(&window, plan.id);
            }
        }
        if stops == Stops::AsItAsksWhetherTheNewOneCanBeMade {
            server.release();
        }
        until("the run ends", || run_end(&told).is_some()).await;
        assert_eq!(*told.lock().unwrap(), ended, "{stops:?}");
        let mut wrote = server.lines().split_off(before);
        wrote.retain(|line| !line.starts_with("GET ") && !line.contains("dryRun=All"));
        assert_eq!(wrote.len(), writes.len(), "{stops:?}: {wrote:?}");
        for (wrote, write) in wrote.iter().zip(writes) {
            assert!(wrote.starts_with(write), "{stops:?}: {wrote}");
        }
    }
}

#[tokio::test]
async fn a_preview_s_dry_run_goes_in_guarded_when_its_group_s_server_turns_aggregated_before_it_does()
 {
    const API_SERVICE: &str = "GET /apis/apiregistration.k8s.io/v1/apiservices/v1.example.com";
    const LIVE: &str = "GET /apis/example.com/v1/namespaces/a/gadgets/m";
    const ITSELF: &str = r#"{"apiVersion":"apiregistration.k8s.io/v1","kind":"APIService","metadata":{"name":"v1.example.com"},"spec":{"group":"example.com","version":"v1","groupPriorityMinimum":100,"versionPriority":100}}"#;
    let policy = Arc::new(std::sync::OnceLock::<Arc<Policy>>::new());
    let started = Arc::clone(&policy);
    let server = Script::new(move |line, _| {
        let (status, body) = match line {
            CORE => (200, SERVES_CONFIG_MAPS),
            GROUPS => (200, SERVES_GADGETS),
            API_SERVICE => (200, ITSELF),
            LIVE => {
                let policy = started.get().expect("the core started");
                let connection = policy.connection("kind-a");
                let aggregated = twigo_policy::Server::Aggregated;
                let served = policy.served();
                served.keep("kind-a", connection, "example.com", "v1", aggregated);
                (404, NOT_FOUND)
            }
            _ => (404, NOT_FOUND),
        };
        (status, body.to_owned())
    });
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = scripted_core(&server, dir.path()).await;
    assert!(policy.set(Arc::clone(&core.policy)).is_ok());
    core.policy.set_mode("kind-a", Some(Mode::Guarded)).unwrap();

    let answer = core
        .apply_preview(&window, manifest(&space, "example.com/v1", "Gadget"))
        .await;
    let lines = server.lines();
    let at = |line: &str| lines.iter().position(|seen| seen == line);
    assert!(
        matches!((at(API_SERVICE), at(LIVE)), (Some(asked), Some(live)) if asked < live),
        "{lines:?}"
    );
    let sent: Vec<&String> = lines
        .iter()
        .filter(|line| !line.starts_with("GET "))
        .collect();
    assert_eq!(
        sent,
        [
            "PATCH /apis/example.com/v1/namespaces/a/gadgets/m?&dryRun=All&fieldManager=twigo&fieldValidation=Strict"
        ],
        "{answer:?}"
    );
}

#[tokio::test]
async fn a_preview_finds_a_kind_that_the_cluster_did_not_serve_at_the_last_one() {
    let server = scripted(|line, before| match (line, before) {
        (CORE, _) => (200, SERVES_CONFIG_MAPS),
        (GROUPS, 0) => (200, SERVES_NO_GROUP),
        (GROUPS, _) => (200, SERVES_GADGETS),
        _ => (404, NOT_FOUND),
    });
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = scripted_core(&server, dir.path()).await;

    let gadget = || manifest(&space, "example.com/v1", "Gadget");
    let refused = core.apply_preview(&window, gadget()).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::ApplyKindNotServed);

    let answer = core.apply_preview(&window, gadget()).await;
    let read = "GET /apis/example.com/v1/namespaces/a/gadgets/m".to_owned();
    assert!(server.lines().contains(&read), "{answer:?}");
}

#[tokio::test]
async fn a_preview_s_clients_send_the_dry_run_they_were_made_for_and_not_the_same_request_without_it()
 {
    const GADGET: &str = "/apis/example.com/v1/namespaces/a/gadgets/m";
    let server = Script::new(|_, _| (200, "{}".to_owned()));
    let kit = Kit::serving(server.clone());
    let ui = (kit.bus.clients)("kind-a").await.unwrap();
    let patch = |uri: &str| http::Request::patch(uri).body(b"{}".to_vec()).unwrap();
    let dry = format!("{GADGET}?dryRun=All");
    let write = Attributes::of(&patch(&dry));
    assert_eq!(write.class, RequestClass::Write);
    let previewing = kit.bus.previewing(&ui, &write);

    previewing.api.request_text(patch(&dry)).await.unwrap();
    let refused = previewing
        .api
        .request_text(patch(GADGET))
        .await
        .unwrap_err();
    let error = twigo_kube::errors::request(&refused);
    assert_eq!(error.blocked.unwrap().reason, BlockReason::Unplanned);
    assert_eq!(server.lines(), [format!("PATCH {dry}")]);
}

const POD: &str = r#"{"kind":"Pod","apiVersion":"v1","metadata":{"name":"web-1"},"spec":{"containers":[{"name":"app","stdin":true,"tty":true}]}}"#;

fn pod_server(pod: &'static str, hang: bool) -> Script {
    let session = |line: &str| line.contains("/exec") || line.contains("/attach");
    Script::holding(
        move |line, _| {
            if session(line) {
                (
                    403,
                    r#"{"kind":"Status","apiVersion":"v1","metadata":{},"status":"Failure","message":"forbidden by the server","reason":"Forbidden","code":403}"#.to_owned(),
                )
            } else {
                (200, pod.to_owned())
            }
        },
        move |line| hang && session(line),
    )
}

fn sessions(server: &Script) -> Vec<String> {
    server
        .lines()
        .into_iter()
        .filter(|line| line.contains("/exec") || line.contains("/attach"))
        .collect()
}

fn over_server(dir: &Path, server: &Script) -> (Started, Windows) {
    TestCore::new(dir)
        .kubeconfig(
            "
clusters: [{ name: c, cluster: { server: 'http://127.0.0.1:1' } }]
users: [{ name: u, user: {} }]
contexts:
- name: kind-a
  context: { cluster: c, user: u }
",
        )
        .serving(server.pipe())
        .start()
}

async fn in_mode(core: &Core, mode: Mode) {
    core.catalog.contexts().await;
    core.state.open_space("kind-a");
    core.policy.set_mode("kind-a", Some(mode)).unwrap();
}

fn shell_of(kind: ShellKind) -> PlanRequest {
    PlanRequest::Shell {
        target: ShellTarget {
            space: "kind-a".to_owned(),
            namespace: "shop".to_owned(),
            pod: "web-1".to_owned(),
            container: "app".to_owned(),
        },
        kind,
    }
}

async fn plan_shell(
    core: &Core,
    window: &Window,
    kind: ShellKind,
) -> Result<twigo_ipc::Plan, ErrorKind> {
    core.command_plan(window, shell_of(kind))
        .await
        .map_err(|error| error.kind)
}

async fn parked(core: &Core, window: &Window, plan: PlanId) -> twigo_ipc::SubscriptionId {
    answered(core, window, plan).await.0
}

async fn answered(
    core: &Core,
    window: &Window,
    plan: PlanId,
) -> (twigo_ipc::SubscriptionId, bool, bool) {
    let (told, send) = events();
    let request = Execute { plan, typed: None };
    core.command_execute(window, request, send).await.unwrap();
    let mut session = None;
    until("the run answers a session", || {
        session = told.lock().unwrap().iter().find_map(|event| match event {
            OperationEvent::Session { id, tty, stdin, .. } => Some((*id, *tty, *stdin)),
            _ => None,
        });
        session.is_some()
    })
    .await;
    session.unwrap()
}

async fn opened(window: &Window, id: twigo_ipc::SubscriptionId) -> Arc<Mutex<Vec<ShellEvent>>> {
    let told = Arc::new(Mutex::new(Vec::new()));
    let sent = Arc::clone(&told);
    window
        .shell_open(
            twigo_ipc::OpenShell {
                id,
                cols: 80,
                rows: 24,
            },
            move |frame| {
                if let ShellMessage::Event(event) = frame {
                    sent.lock().unwrap().push(event);
                }
                true
            },
        )
        .await
        .unwrap();
    told
}

fn ended(told: &Mutex<Vec<ShellEvent>>) -> Option<ShellEnd> {
    told.lock().unwrap().iter().find_map(|event| match event {
        ShellEvent::Ended { end } => Some(end.clone()),
        _ => None,
    })
}

const PRODUCTION: &str = "
clusters: [{ name: c, cluster: { server: 'http://127.0.0.1:1' } }]
users: [{ name: u, user: {} }]
contexts:
- name: kind-prod
  context:
    cluster: c
    user: u
    extensions: [{ name: twigo, extension: { environment: production } }]
";

fn set_mode(mode: Mode) -> PlanRequest {
    PlanRequest::SetMode {
        context: "kind-prod".to_owned(),
        mode: Some(mode),
    }
}

#[tokio::test]
async fn lowering_protection_asks_for_the_name_and_the_log_records_the_change_once() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = running_with(dir.path(), PRODUCTION);
    let window = windows.open("main");
    let plan = core
        .command_plan(&window, set_mode(Mode::ReadWrite))
        .await
        .unwrap();
    let typed = Friction::Typed {
        text: "kind-prod".to_owned(),
    };
    assert_eq!(plan.friction, typed);
    assert_eq!(
        plan.context.as_ref().map(|context| context.mode),
        Some(Mode::ReadOnly)
    );
    assert_eq!(plan.confirm, "Make read-write");
    assert_eq!(plan.command_line, None);
    assert!(plan.affected.is_empty());

    assert_eq!(
        execute(&core, &window, plan.id, None).await,
        Err(ErrorCode::ConfirmNameMismatch)
    );
    assert_eq!(core.policy.access("kind-prod").mode, Mode::ReadOnly);
    let plan = core
        .command_plan(&window, set_mode(Mode::ReadWrite))
        .await
        .unwrap();
    let (events, send) = events();
    let request = Execute {
        plan: plan.id,
        typed: Some("kind-prod".to_owned()),
    };
    core.command_execute(&window, request, send).await.unwrap();
    assert_eq!(
        *events.lock().unwrap(),
        [OperationEvent::Done {
            text: "Made kind-prod read-write".to_owned(),
            undo_until: None,
        }]
    );
    assert_eq!(core.policy.access("kind-prod").mode, Mode::ReadWrite);
    assert_eq!(kept(dir.path())["modes"]["kind-prod"], "read-write");
    let text = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["event"], "protection");
    assert_eq!(
        lines[0]["by"],
        json!({ "kind": "plan", "friction": { "kind": "typed", "text": "kind-prod" } })
    );

    let tighten = core
        .command_plan(&window, set_mode(Mode::ReadOnly))
        .await
        .unwrap();
    assert_eq!(tighten.friction, Friction::AtOnce);
    execute(&core, &window, tighten.id, None).await.unwrap();
    let unlock = PlanRequest::Unlock {
        context: "kind-prod".to_owned(),
    };
    let unlock = core.command_plan(&window, unlock).await.unwrap();
    assert_eq!(unlock.friction, Friction::Confirm);
    assert_eq!(unlock.confirm, "Unlock for 15 minutes");
}

#[tokio::test]
async fn clearing_a_mark_asks_for_the_name_so_two_steps_lower_no_more_than_one() {
    let dir = tempfile::tempdir().unwrap();
    let staging = PRODUCTION.replace("environment: production", "environment: staging");
    let (core, windows) = running_with(dir.path(), &staging);
    let window = windows.open("main");
    core.catalog.contexts().await;
    let clear = || PlanRequest::SetEnvironment {
        context: "kind-prod".to_owned(),
        environment: None,
    };
    let plan = core.command_plan(&window, clear()).await.unwrap();
    assert_eq!(
        plan.context.as_ref().map(|context| context.mode),
        Some(Mode::Guarded)
    );
    assert_eq!(
        plan.friction,
        Friction::Typed {
            text: "kind-prod".to_owned()
        }
    );
    assert_eq!(
        execute(&core, &window, plan.id, None).await,
        Err(ErrorCode::ConfirmNameMismatch)
    );
    assert_eq!(
        core.policy.access("kind-prod").source,
        ModeSource::Environment {
            environment: Environment::Staging
        }
    );

    let plan = core.command_plan(&window, clear()).await.unwrap();
    execute(&core, &window, plan.id, Some("kind-prod"))
        .await
        .unwrap();
    assert_eq!(core.policy.access("kind-prod").source, ModeSource::Unmarked);
    let open = core
        .command_plan(&window, set_mode(Mode::ReadWrite))
        .await
        .unwrap();
    assert_eq!(open.friction, Friction::AtOnce);
}

#[tokio::test]
async fn the_line_of_a_change_of_protection_keeps_its_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = running_with(dir.path(), PRODUCTION);
    let window = windows.open("main");
    let plan = core
        .command_plan(&window, set_mode(Mode::ReadWrite))
        .await
        .unwrap();
    execute(&core, &window, plan.id, Some("kind-prod"))
        .await
        .unwrap();
    let production = r#"{"kind":"environment","environment":"production"}"#;
    assert_eq!(
        audit_bytes(dir.path()),
        [format!(
            r#"{{"event":"protection","context":"kind-prod","change":{{"kind":"mode","mode":"read-write"}},"before":{{"mode":"read-only","source":{production},"environment":"production","unlockedUntil":null}},"after":{{"mode":"read-write","source":{{"kind":"user","overrides":{{"mode":"read-only","source":{production}}}}},"environment":"production","unlockedUntil":null}},"by":{{"kind":"plan","friction":{{"kind":"typed","text":"kind-prod"}}}}}}"#
        )]
    );
}

#[tokio::test]
async fn a_protection_plan_runs_only_while_the_context_stands_as_it_was_planned() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = running_with(dir.path(), PRODUCTION);
    let window = windows.open("main");
    let plan = core
        .command_plan(&window, set_mode(Mode::ReadWrite))
        .await
        .unwrap();
    core.policy.unlock("kind-prod").unwrap();
    let unlocked = core.policy.access("kind-prod");
    assert_eq!(
        execute(&core, &window, plan.id, Some("kind-prod")).await,
        Err(ErrorCode::PolicyChanged)
    );
    assert_eq!(core.policy.access("kind-prod"), unlocked);
    assert_eq!(kept(dir.path()), Value::Null);
    assert_eq!(
        audit(dir.path()),
        [json!({
            "event": "refused",
            "context": "kind-prod",
            "command": "mode",
            "target": "kind-prod",
            "mode": "guarded",
            "source": { "kind": "environment", "environment": "production" },
            "why": { "kind": "changed" },
        })]
    );
}

fn kept(dir: &Path) -> Value {
    std::fs::read(dir.join("protection.json"))
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
        .unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_choice_is_kept_in_the_protection_file_through_a_restart_and_a_state_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = running_with(dir.path(), PRODUCTION);
    let window = windows.open("main");
    let plan = core
        .command_plan(&window, set_mode(Mode::ReadWrite))
        .await
        .unwrap();
    execute(&core, &window, plan.id, Some("kind-prod"))
        .await
        .unwrap();
    core.state.open_space("kind-prod");
    core.state.flush().unwrap();
    drop(core);
    assert_eq!(
        kept(dir.path())["modes"],
        json!({"kind-prod": "read-write"})
    );
    let state = std::fs::read_to_string(dir.path().join("state.json")).unwrap();
    assert!(state.contains("kind-prod"), "{state}");
    assert!(!state.contains("read-write"), "{state}");

    let chosen = |core: &Core| {
        let access = core.policy.access("kind-prod");
        (access.mode, access.source)
    };
    let (restarted, _) = running_with(dir.path(), PRODUCTION);
    restarted.catalog.contexts().await;
    let held = chosen(&restarted);
    assert_eq!(held.0, Mode::ReadWrite);
    assert!(matches!(held.1, ModeSource::User { .. }), "{held:?}");
    drop(restarted);

    std::fs::write(dir.path().join("state.json"), "{ not json").unwrap();
    let (set_aside, _) = running_with(dir.path(), PRODUCTION);
    set_aside.catalog.contexts().await;
    assert!(set_aside.state.spaces().is_empty());
    assert!(dir.path().join("state.json.unreadable").exists());
    assert_eq!(chosen(&set_aside), held);
}

static UNREADABLE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn listed() -> bool {
    problems::watch()
        .borrow()
        .iter()
        .any(|problem| problem.code == ErrorCode::ProtectionUnreadable)
}

#[tokio::test]
async fn a_protection_file_that_cannot_be_read_refuses_a_plan_with_its_code_and_the_log_says_why() {
    let _unreadable = UNREADABLE.lock().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("protection.json"), "{ not json").unwrap();
    let (core, windows) = running_with(dir.path(), PRODUCTION);
    let window = windows.open("main");
    core.catalog.contexts().await;
    let access = core.policy.access("kind-prod");
    assert_eq!(access.mode, Mode::ReadOnly);
    assert!(
        matches!(access.source, ModeSource::ProtectionUnreadable { .. }),
        "{access:?}"
    );
    let refused = core
        .command_plan(&window, set_mode(Mode::ReadOnly))
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::ProtectionUnreadable);
    let lines = audit(dir.path());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["event"], "refused");
    assert_eq!(lines[0]["why"], json!({ "kind": "protectionUnreadable" }));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("protection.json")).unwrap(),
        "{ not json"
    );
}

#[tokio::test]
async fn starting_over_asks_for_the_file_s_name_on_no_context_and_its_run_records_its_line_and_clears_the_problem()
 {
    let _unreadable = UNREADABLE.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("protection.json");
    std::fs::write(&path, "{ not json").unwrap();
    let (core, windows) = running_with(dir.path(), PRODUCTION);
    let window = windows.open("main");
    core.catalog.contexts().await;
    let ModeSource::ProtectionUnreadable { reason, .. } = core.policy.access("kind-prod").source
    else {
        panic!("{:?}", core.policy.access("kind-prod"));
    };
    assert!(listed());

    let plan = core
        .command_plan(&window, PlanRequest::StartOver)
        .await
        .unwrap();
    let typed = Friction::Typed {
        text: "protection.json".to_owned(),
    };
    assert_eq!(plan.friction, typed);
    assert_eq!((plan.context, plan.command_line), (None, None));
    let (told, send) = events();
    let request = Execute {
        plan: plan.id,
        typed: Some("kind-prod".to_owned()),
    };
    let refused = core
        .command_execute(&window, request, send)
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::ConfirmNameMismatch);
    assert!(told.lock().unwrap().is_empty());
    assert!(path.exists());
    let plan = core
        .command_plan(&window, PlanRequest::StartOver)
        .await
        .unwrap();
    let file = path.display().to_string();
    let aside = dir
        .path()
        .join("protection.json.unreadable")
        .display()
        .to_string();
    assert!(
        plan.consequences
            .iter()
            .any(|said| said.contains(&file) && said.contains(&aside) && said.contains(&reason)),
        "{:?}",
        plan.consequences
    );
    let (told, send) = events();
    let request = Execute {
        plan: plan.id,
        typed: Some("protection.json".to_owned()),
    };
    core.command_execute(&window, request, send).await.unwrap();
    assert!(matches!(
        told.lock().unwrap().as_slice(),
        [OperationEvent::Done { .. }]
    ));

    let access = core.policy.access("kind-prod");
    assert_eq!(
        (access.mode, access.source),
        (
            Mode::ReadOnly,
            ModeSource::Environment {
                environment: Environment::Production
            }
        )
    );
    assert!(!listed());
    assert_eq!(std::fs::read_to_string(&aside).unwrap(), "{ not json");
    assert_eq!(
        audit(dir.path()),
        [json!({
            "event": "startedOver",
            "file": file,
            "aside": aside,
            "reason": reason,
            "friction": { "kind": "typed", "text": "protection.json" },
        })]
    );
    assert_eq!(
        audit_bytes(dir.path()),
        [format!(
            r#"{{"event":"startedOver","file":{},"reason":{},"aside":{},"friction":{{"kind":"typed","text":"protection.json"}}}}"#,
            json!(file),
            json!(reason),
            json!(aside)
        )]
    );

    let refused = core
        .command_plan(&window, PlanRequest::StartOver)
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::ProtectionReadable);
    assert_eq!(
        audit(dir.path())[1],
        json!({
            "event": "refused",
            "command": "startOver",
            "target": file,
            "why": { "kind": "protectionReadable" },
        })
    );
}

#[tokio::test]
async fn a_protection_file_restored_by_hand_refuses_a_start_over_at_plan_and_at_run_with_its_code()
{
    let _unreadable = UNREADABLE.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("protection.json");
    std::fs::write(&path, "{ not json").unwrap();
    let (core, windows) = running_with(dir.path(), PRODUCTION);
    let window = windows.open("main");
    core.catalog.contexts().await;
    let restored = r#"{"version": 1, "modes": {"kind-prod": "guarded"}, "environments": {}}"#;

    std::fs::write(&path, restored).unwrap();
    let refused = core
        .command_plan(&window, PlanRequest::StartOver)
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::ProtectionRestored);
    std::fs::write(&path, "{ not json").unwrap();
    let plan = core
        .command_plan(&window, PlanRequest::StartOver)
        .await
        .unwrap();
    std::fs::write(&path, restored).unwrap();
    let (told, send) = events();
    let request = Execute {
        plan: plan.id,
        typed: Some("protection.json".to_owned()),
    };
    let refused = core
        .command_execute(&window, request, send)
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::ProtectionRestored);

    assert!(told.lock().unwrap().is_empty());
    assert!(listed());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), restored);
    assert!(matches!(
        core.policy.access("kind-prod").source,
        ModeSource::ProtectionUnreadable { .. }
    ));
    let line = json!({
        "event": "refused",
        "command": "startOver",
        "target": path.display().to_string(),
        "why": { "kind": "restored" },
    });
    assert_eq!(audit(dir.path()), [line.clone(), line]);
}

#[tokio::test]
async fn a_protection_file_removed_by_hand_is_started_over_from_with_nothing_moved_and_the_problem_cleared()
 {
    let _unreadable = UNREADABLE.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("protection.json");
    std::fs::write(&path, "{ not json").unwrap();
    let (core, windows) = running_with(dir.path(), PRODUCTION);
    let window = windows.open("main");
    core.catalog.contexts().await;
    let ModeSource::ProtectionUnreadable { reason, .. } = core.policy.access("kind-prod").source
    else {
        panic!("{:?}", core.policy.access("kind-prod"));
    };

    std::fs::remove_file(&path).unwrap();
    let plan = core
        .command_plan(&window, PlanRequest::StartOver)
        .await
        .unwrap();
    assert!(
        !plan
            .consequences
            .iter()
            .any(|said| said.contains("protection.json.unreadable")),
        "{:?}",
        plan.consequences
    );
    let (told, send) = events();
    let request = Execute {
        plan: plan.id,
        typed: Some("protection.json".to_owned()),
    };
    core.command_execute(&window, request, send).await.unwrap();

    assert!(matches!(
        told.lock().unwrap().as_slice(),
        [OperationEvent::Done { .. }]
    ));
    assert!(!listed());
    assert!(!dir.path().join("protection.json.unreadable").exists());
    assert_eq!(
        core.policy.access("kind-prod").source,
        ModeSource::Environment {
            environment: Environment::Production
        }
    );
    assert_eq!(
        audit(dir.path()),
        [json!({
            "event": "startedOver",
            "file": path.display().to_string(),
            "reason": reason,
            "aside": null,
            "friction": { "kind": "typed", "text": "protection.json" },
        })]
    );
}

#[tokio::test]
async fn a_choice_that_cannot_be_saved_is_refused_with_its_code_and_the_log_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = running_with(dir.path(), PRODUCTION);
    let window = windows.open("main");
    let plan = core
        .command_plan(&window, set_mode(Mode::ReadOnly))
        .await
        .unwrap();
    std::fs::create_dir(dir.path().join("protection.json")).unwrap();
    let before = core.policy.access("kind-prod");
    let (_, send) = events();
    let request = Execute {
        plan: plan.id,
        typed: None,
    };
    let refused = core
        .command_execute(&window, request, send)
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::ProtectionUnsaved);
    assert_eq!(core.policy.access("kind-prod"), before);
    let lines = audit(dir.path());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["event"], "refused");
    assert_eq!(lines[0]["why"], json!({ "kind": "unsaved" }));
}

fn audit(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("audit.jsonl"))
        .unwrap()
        .lines()
        .map(|line| {
            let mut line: Value = serde_json::from_str(line).unwrap();
            line.as_object_mut().unwrap().remove("at");
            line
        })
        .collect()
}

fn audit_bytes(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("audit.jsonl"))
        .unwrap()
        .lines()
        .map(|line| {
            let (at, rest) = line.split_once(r#"","#).unwrap();
            assert!(at.starts_with(r#"{"at":""#), "{line}");
            format!("{{{rest}")
        })
        .collect()
}

fn configmap(name: &str) -> twigo_ipc::ResourceRef {
    twigo_ipc::ResourceRef {
        gvr: twigo_ipc::Gvr {
            group: String::new(),
            version: "v1".to_owned(),
            resource: "configmaps".to_owned(),
        },
        namespaced: true,
        namespace: Some("a".to_owned()),
        name: name.to_owned(),
    }
}

#[tokio::test]
async fn a_delete_in_read_only_leaves_a_refused_line_and_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let server = pod_server(POD, false);
    let (core, windows) = over_server(dir.path(), &server);
    let window = windows.open("main");
    in_mode(&core, Mode::ReadOnly).await;
    let space = core.state.open_space("kind-a").id;
    let request = PlanRequest::Delete {
        space,
        targets: vec![configmap("m")],
    };
    let refused = core.command_plan(&window, request).await.unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Permissions);
    assert_eq!(server.lines(), Vec::<String>::new());
    assert_eq!(
        audit(dir.path()),
        [json!({
            "event": "refused",
            "context": "kind-a",
            "command": "delete",
            "target": "configmaps/m in a",
            "mode": "read-only",
            "source": { "kind": "user", "overrides": null },
            "why": { "kind": "gate", "reason": "mode" },
        })]
    );
}

#[tokio::test]
async fn a_command_on_a_context_nobody_marked_leaves_one_refused_line() {
    let dir = tempfile::tempdir().unwrap();
    let server = pod_server(POD, false);
    let (core, windows) = over_server(dir.path(), &server);
    let window = windows.open("main");
    core.catalog.contexts().await;
    let space = core.state.open_space("kind-a").id;
    let several = PlanRequest::Delete {
        space: space.clone(),
        targets: vec![configmap("m"), configmap("n")],
    };
    let cordon = PlanRequest::Cordon {
        space,
        node: "n1".to_owned(),
        unschedulable: true,
    };
    for request in [several, cordon] {
        let refused = core.command_plan(&window, request).await.unwrap_err();
        assert_eq!(refused.blocked.unwrap().reason, BlockReason::Unmarked);
    }
    assert_eq!(server.lines(), Vec::<String>::new());
    let (mode, source) = ("guarded", json!({ "kind": "unmarked" }));
    let why = json!({ "kind": "gate", "reason": "unmarked" });
    assert_eq!(
        audit(dir.path()),
        [
            json!({
                "event": "refused", "context": "kind-a", "command": "delete",
                "target": "2 configmaps in a", "mode": mode, "source": source, "why": why,
            }),
            json!({
                "event": "refused", "context": "kind-a", "command": "cordon",
                "target": "nodes/n1", "mode": mode, "source": source, "why": why,
            }),
        ]
    );
}

#[tokio::test]
async fn a_mode_the_policy_file_sets_leaves_a_refused_line() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("policy.json"),
        r#"{"contexts": {"kind-prod": "read-only"}}"#,
    )
    .unwrap();
    let (core, windows) = running_with(dir.path(), PRODUCTION);
    let window = windows.open("main");
    let refused = core
        .command_plan(&window, set_mode(Mode::ReadWrite))
        .await
        .unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Permissions);
    let lines = audit(dir.path());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["event"], "refused");
    assert_eq!(lines[0]["command"], "mode");
    assert_eq!(lines[0]["target"], "kind-prod");
    assert_eq!(lines[0]["mode"], "read-only");
    assert_eq!(lines[0]["source"]["kind"], "policyFile");
    assert_eq!(lines[0]["why"], json!({ "kind": "policyFile" }));
}

#[tokio::test]
async fn a_shell_on_a_context_nobody_marked_is_refused_before_anything_is_asked() {
    let dir = tempfile::tempdir().unwrap();
    let server = pod_server(POD, false);
    let (core, windows) = over_server(dir.path(), &server);
    let window = windows.open("main");
    core.catalog.contexts().await;
    core.state.open_space("kind-a");
    for kind in [ShellKind::Shell, ShellKind::Attach] {
        let refused = core
            .command_plan(&window, shell_of(kind))
            .await
            .unwrap_err();
        assert_eq!(
            refused.blocked.unwrap().reason,
            twigo_ipc::BlockReason::Unmarked,
            "{kind:?}"
        );
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(server.lines(), Vec::<String>::new());
}

#[tokio::test]
async fn read_only_refuses_a_shell_before_anything_is_asked_and_nothing_reaches_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let server = pod_server(POD, false);
    let (core, windows) = over_server(dir.path(), &server);
    let window = windows.open("main");
    in_mode(&core, Mode::ReadOnly).await;
    assert_eq!(
        plan_shell(&core, &window, ShellKind::Shell)
            .await
            .unwrap_err(),
        ErrorKind::Permissions
    );
    assert_eq!(
        plan_shell(&core, &window, ShellKind::Attach)
            .await
            .unwrap_err(),
        ErrorKind::Permissions
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(server.lines(), Vec::<String>::new());
}

#[tokio::test]
async fn guarded_needs_the_confirmation_and_connects_only_once_opened() {
    let events = twigo_log::capture();
    let dir = tempfile::tempdir().unwrap();
    let server = pod_server(POD, false);
    let (core, windows) = over_server(dir.path(), &server);
    let window = windows.open("main");
    in_mode(&core, Mode::Guarded).await;
    let plan = plan_shell(&core, &window, ShellKind::Shell).await.unwrap();
    assert_eq!(plan.friction, Friction::Confirm);
    assert_eq!(
        plan.command_line.as_deref(),
        Some(
            "kubectl --context kind-a exec -it web-1 -n shop -c app -- sh -c 'export TERM=xterm-256color; command -v bash >/dev/null && exec bash || exec sh'"
        ),
    );
    assert_eq!(
        server.lines(),
        Vec::<String>::new(),
        "nothing before the run"
    );

    let id = parked(&core, &window, plan.id).await;
    assert_eq!(
        server.lines(),
        Vec::<String>::new(),
        "parked, not connected"
    );

    let told = opened(&window, id).await;
    until("the upgrade is refused", || ended(&told).is_some()).await;
    let exec = sessions(&server);
    assert_eq!(exec.len(), 1, "{exec:?}");
    assert!(
        exec[0].starts_with("GET /api/v1/namespaces/shop/pods/web-1/exec?"),
        "{exec:?}"
    );
    let Some(ShellEnd::Failed { error }) = ended(&told) else {
        panic!("{:?}", told.lock().unwrap());
    };
    assert_eq!(error.code, ErrorCode::ServerForbidden);
    window.shell_close(id).unwrap();

    let lines = events.lines();
    let [event] = lines
        .iter()
        .filter(|line| line["fields"]["message"] == "a shell ended in error")
        .collect::<Vec<_>>()[..]
    else {
        panic!("one event for the shell's end: {lines:?}");
    };
    assert_eq!(event["fields"]["code"], "server.forbidden");
}

#[tokio::test]
async fn read_write_runs_a_shell_at_once_and_attach_takes_the_containers_stdin_and_tty() {
    let dir = tempfile::tempdir().unwrap();
    let server = pod_server(POD, false);
    let (core, windows) = over_server(dir.path(), &server);
    let window = windows.open("main");
    in_mode(&core, Mode::ReadWrite).await;
    assert_eq!(
        plan_shell(&core, &window, ShellKind::Shell)
            .await
            .unwrap()
            .friction,
        Friction::AtOnce
    );

    let attach = plan_shell(&core, &window, ShellKind::Attach).await.unwrap();
    assert_eq!(attach.friction, Friction::AtOnce);
    assert_eq!(
        attach.command_line.as_deref(),
        Some("kubectl --context kind-a attach -it web-1 -n shop -c app"),
    );
    let id = parked(&core, &window, attach.id).await;
    let told = opened(&window, id).await;
    until("the attach is refused", || ended(&told).is_some()).await;
    let sessions = sessions(&server);
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert!(sessions[0].contains("/attach?"), "{sessions:?}");
    assert!(sessions[0].contains("stdin=true"), "{sessions:?}");
    assert!(sessions[0].contains("tty=true"), "{sessions:?}");
}

const QUIET: &str = r#"{"kind":"Pod","apiVersion":"v1","metadata":{"name":"web-1"},"spec":{"containers":[{"name":"app"}]}}"#;

#[tokio::test]
async fn an_attach_plan_says_whether_what_you_type_reaches_the_process() {
    let consequences = |pod: &'static str| async move {
        let dir = tempfile::tempdir().unwrap();
        let _server = pod_server(pod, false);
        let (core, windows) = over_server(dir.path(), &_server);
        let window = windows.open("main");
        in_mode(&core, Mode::ReadWrite).await;
        plan_shell(&core, &window, ShellKind::Attach)
            .await
            .unwrap()
            .consequences
    };
    assert_eq!(
        consequences(POD).await,
        ["You join its main process: what you type reaches it, Ctrl-C included."]
    );
    assert_eq!(
        consequences(QUIET).await,
        ["It keeps no stdin, so this attach only shows its output."]
    );
}

#[tokio::test]
async fn a_run_answers_whether_its_session_has_a_terminal_and_takes_stdin() {
    let shape = |pod: &'static str, kind: ShellKind| async move {
        let dir = tempfile::tempdir().unwrap();
        let _server = pod_server(pod, false);
        let (core, windows) = over_server(dir.path(), &_server);
        let window = windows.open("main");
        in_mode(&core, Mode::ReadWrite).await;
        let plan = plan_shell(&core, &window, kind).await.unwrap();
        let (_, tty, stdin) = answered(&core, &window, plan.id).await;
        (tty, stdin)
    };
    assert_eq!(shape(POD, ShellKind::Attach).await, (true, true));
    assert_eq!(shape(QUIET, ShellKind::Attach).await, (false, false));
    assert_eq!(shape(QUIET, ShellKind::Shell).await, (true, true));
}

#[tokio::test]
async fn a_shell_never_starts_a_context_turned_read_only_after_its_plan_ran() {
    let dir = tempfile::tempdir().unwrap();
    let server = pod_server(POD, false);
    let (core, windows) = over_server(dir.path(), &server);
    let window = windows.open("main");
    in_mode(&core, Mode::Guarded).await;
    let plan = plan_shell(&core, &window, ShellKind::Shell).await.unwrap();
    let id = parked(&core, &window, plan.id).await;
    core.policy
        .set_mode("kind-a", Some(Mode::ReadOnly))
        .unwrap();

    let told = opened(&window, id).await;
    until("it ends visibly", || ended(&told).is_some()).await;
    assert_eq!(ended(&told), Some(ShellEnd::Relocked));
    assert_eq!(sessions(&server), Vec::<String>::new());
}

#[tokio::test]
async fn a_relock_ends_a_session_whose_upgrade_is_under_way() {
    let dir = tempfile::tempdir().unwrap();
    let server = pod_server(POD, true);
    let (core, windows) = over_server(dir.path(), &server);
    let window = windows.open("main");
    in_mode(&core, Mode::Guarded).await;
    let plan = plan_shell(&core, &window, ShellKind::Shell).await.unwrap();
    let id = parked(&core, &window, plan.id).await;
    let told = opened(&window, id).await;
    until("it asks for the upgrade", || !sessions(&server).is_empty()).await;
    assert_eq!(ended(&told), None);

    core.policy
        .set_mode("kind-a", Some(Mode::ReadOnly))
        .unwrap();
    until("it ends visibly", || ended(&told).is_some()).await;
    assert_eq!(ended(&told), Some(ShellEnd::Relocked));
}

const SCHEDULED: &str = r#"{"kind":"Pod","apiVersion":"v1","metadata":{"name":"web-1","uid":"u-1","resourceVersion":"7"},"spec":{"nodeName":"node-1","containers":[{"name":"app"}]},"status":{"phase":"Running","containerStatuses":[{"name":"app","state":{"running":{}}}]}}"#;
const REPLACED: &str = r#"{"kind":"Pod","apiVersion":"v1","metadata":{"name":"web-1","uid":"u-2","resourceVersion":"9"},"spec":{"nodeName":"node-1","containers":[{"name":"app"}]},"status":{"phase":"Running"}}"#;

fn debug_of(container: &str) -> PlanRequest {
    let PlanRequest::Shell { mut target, .. } = shell_of(ShellKind::Shell) else {
        unreachable!();
    };
    target.container = container.to_owned();
    PlanRequest::Debug {
        target,
        image: "busybox:1.37".to_owned(),
        rights: DebugRights::Same,
    }
}

const GET_POD: &str = "GET /api/v1/namespaces/shop/pods/web-1";
const ADD: &str = "PATCH /api/v1/namespaces/shop/pods/web-1/ephemeralcontainers";

#[tokio::test]
async fn a_debug_container_is_added_only_as_its_plan_runs_and_its_shell_is_parked() {
    let dir = tempfile::tempdir().unwrap();
    let server = pod_server(SCHEDULED, false);
    let (core, windows) = over_server(dir.path(), &server);
    let window = windows.open("main");
    in_mode(&core, Mode::Guarded).await;
    let plan = core.command_plan(&window, debug_of("app")).await.unwrap();
    assert_eq!(plan.friction, Friction::Confirm);
    assert_eq!(server.lines(), [GET_POD]);

    let (told, send) = events();
    let request = Execute {
        plan: plan.id,
        typed: None,
    };
    core.command_execute(&window, request, send).await.unwrap();
    let mut debug = None;
    until("the run answers a session", || {
        debug = told.lock().unwrap().iter().find_map(|event| match event {
            OperationEvent::Session { debug, .. } => debug.clone(),
            _ => None,
        });
        debug.is_some()
    })
    .await;
    let debug = debug.unwrap();
    assert!(debug.container.starts_with("debugger-"), "{debug:?}");
    assert_eq!(debug.files.as_deref(), Some("/proc/1/root"));
    let sent = server.lines();
    assert_eq!(sent[..3], [GET_POD, GET_POD, ADD]);
    assert_eq!(sessions(&server), Vec::<String>::new());
}

#[tokio::test]
async fn read_only_refuses_a_debug_container_before_anything_is_asked() {
    let dir = tempfile::tempdir().unwrap();
    let server = pod_server(SCHEDULED, false);
    let (core, windows) = over_server(dir.path(), &server);
    let window = windows.open("main");
    in_mode(&core, Mode::ReadOnly).await;
    let refused = core
        .command_plan(&window, debug_of("app"))
        .await
        .unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Permissions);
    assert_eq!(server.lines(), Vec::<String>::new());
}

#[tokio::test]
async fn a_debug_container_for_a_container_the_pod_lacks_is_no_plan() {
    let dir = tempfile::tempdir().unwrap();
    let server = pod_server(SCHEDULED, false);
    let (core, windows) = over_server(dir.path(), &server);
    let window = windows.open("main");
    in_mode(&core, Mode::ReadWrite).await;
    let refused = core
        .command_plan(&window, debug_of("gone"))
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::ShellNoContainer);
}

#[tokio::test]
async fn a_pod_replaced_since_the_plan_gets_no_debug_container() {
    let dir = tempfile::tempdir().unwrap();
    let server = scripted(|line, before| match (line, before) {
        (GET_POD, 0) => (200, SCHEDULED),
        _ => (200, REPLACED),
    });
    let (core, windows) = over_server(dir.path(), &server);
    let window = windows.open("main");
    in_mode(&core, Mode::ReadWrite).await;
    let plan = core.command_plan(&window, debug_of("app")).await.unwrap();
    let (told, send) = events();
    let request = Execute {
        plan: plan.id,
        typed: None,
    };
    core.command_execute(&window, request, send).await.unwrap();
    until("it fails", || {
        told.lock().unwrap().iter().any(|event| {
            matches!(event, OperationEvent::Failed { error, .. } if error.code == ErrorCode::ActionObjectChanged)
        })
    })
    .await;
    assert_eq!(server.lines(), [GET_POD, GET_POD]);
}

#[tokio::test]
async fn a_debug_container_is_added_only_with_a_place_for_its_session_which_goes_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let server = pod_server(SCHEDULED, false);
    let (core, windows) = over_server(dir.path(), &server);
    let window = windows.open("main");
    in_mode(&core, Mode::ReadWrite).await;
    let clients = core.hub.clients("kind-a").await.unwrap();
    let mut others: Vec<_> =
        std::iter::from_fn(|| clients.try_admit(twigo_kube::client::Class::Session)).collect();
    let plan = core.command_plan(&window, debug_of("app")).await.unwrap();
    let (told, send) = events();
    let request = Execute {
        plan: plan.id,
        typed: None,
    };
    core.command_execute(&window, request, send).await.unwrap();
    until("it fails", || {
        told.lock().unwrap().iter().any(|event| {
            matches!(event, OperationEvent::Failed { error, .. } if error.code == ErrorCode::SessionNoPlace)
        })
    })
    .await;
    assert_eq!(server.lines(), [GET_POD]);

    others.pop();
    let held = || clients.usage().borrow().sessions.held;
    let plan = core.command_plan(&window, debug_of("app")).await.unwrap();
    let id = parked(&core, &window, plan.id).await;
    assert_eq!(held(), others.len() + 1);
    window.shell_close(id).unwrap();
    assert_eq!(held(), others.len());
}

#[tokio::test]
async fn a_session_goes_with_its_window_and_with_shell_close() {
    let dir = tempfile::tempdir().unwrap();
    let _server = pod_server(POD, false);
    let (core, windows) = over_server(dir.path(), &_server);
    let window = windows.open("main");
    in_mode(&core, Mode::ReadWrite).await;
    let plan = plan_shell(&core, &window, ShellKind::Shell).await.unwrap();
    let id = parked(&core, &window, plan.id).await;
    window.shell_close(id).unwrap();
    assert_eq!(
        window
            .shell_ack(twigo_ipc::ShellAck { id, bytes: 1 })
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );

    let plan = plan_shell(&core, &window, ShellKind::Shell).await.unwrap();
    let id = parked(&core, &window, plan.id).await;
    windows.open("main");
    assert_eq!(
        window
            .shell_ack(twigo_ipc::ShellAck { id, bytes: 1 })
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
}

#[tokio::test]
async fn a_stopped_delete_s_ended_line_holds_its_sentence_and_the_failed_codes_and_none_of_the_server_s_words()
 {
    let logged = twigo_log::capture();
    let server = scripted(|line, _| match line {
        "GET /api/v1/namespaces/a/configmaps/m1" => (
            200,
            r#"{"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"m1","namespace":"a","uid":"u-1"}}"#,
        ),
        "GET /api/v1/namespaces/a/configmaps/m2" => (
            200,
            r#"{"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"m2","namespace":"a","uid":"u-2"}}"#,
        ),
        "DELETE /api/v1/namespaces/a/configmaps/m1" => (
            403,
            r#"{"kind":"Status","apiVersion":"v1","status":"Failure","message":"admission webhook \"guard\" denied the request: the value \"hunter2\" is protected","reason":"Forbidden","code":403}"#,
        ),
        "DELETE /api/v1/namespaces/a/configmaps/m2" => (
            200,
            r#"{"kind":"Status","apiVersion":"v1","status":"Success"}"#,
        ),
        line if line.starts_with("GET /api/v1/namespaces/a/configmaps?") => (
            200,
            r#"{"apiVersion":"v1","kind":"ConfigMapList","metadata":{"resourceVersion":"5"},"items":[{"metadata":{"name":"m2","namespace":"a","uid":"u-2","resourceVersion":"4"}}]}"#,
        ),
        _ => (404, r#"{"kind":"Status","apiVersion":"v1","code":404}"#),
    });
    let dir = tempfile::tempdir().unwrap();
    let (core, window, space) = scripted_core(&server, dir.path()).await;
    let request = PlanRequest::Delete {
        space,
        targets: vec![configmap("m1"), configmap("m2")],
    };
    let plan = core.command_plan(&window, request).await.unwrap();
    let typed = match &plan.friction {
        Friction::Typed { text } => Some(text.clone()),
        _ => None,
    };
    let (told, send) = events();
    let execute = Execute {
        plan: plan.id,
        typed,
    };
    core.command_execute(&window, execute, send).await.unwrap();
    until("it waits for the second to go", || {
        told.lock().unwrap().iter().any(|event| {
            matches!(event, OperationEvent::Running { text, .. } if text.starts_with("Waiting for 1 of"))
        })
    })
    .await;
    core.command_cancel(&window, plan.id);
    until("the run's end is logged", || {
        dir.path().join("audit.jsonl").exists()
            && audit(dir.path())
                .iter()
                .any(|line| line["event"] == "ended")
    })
    .await;

    let told = told.lock().unwrap();
    let Some(OperationEvent::Failed { error, .. }) = told.last() else {
        panic!("a stop hides no failure: {told:?}");
    };
    assert!(
        error.message.contains("hunter2"),
        "the window keeps what the server said: {error:?}"
    );
    let file = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    let ended = audit(dir.path())
        .into_iter()
        .find(|line| line["event"] == "ended")
        .unwrap();
    assert_eq!(ended["outcome"], "stopped");
    assert_eq!(
        ended["message"],
        "Stopped waiting for 1 config map, which is still being deleted"
    );
    assert_eq!(ended["codes"], json!(["server.forbidden"]));
    assert!(!file.contains("hunter2"), "{file}");
    let lines: Vec<_> = logged
        .lines()
        .into_iter()
        .filter(|line| line["fields"]["message"] == "a command ended in error")
        .collect();
    let [event] = &lines[..] else {
        panic!("one event for the stop: {lines:?}");
    };
    assert_eq!(event["fields"]["code"], "server.forbidden");
    assert_eq!(event["fields"]["outcome"], "stopped");
    assert!(!event.to_string().contains("hunter2"), "{event}");
}

#[tokio::test]
async fn a_delete_that_ends_short_names_the_objects_that_nothing_is_left_to_do_for() {
    const REPLACED: &str = "config map replaced was replaced since you confirmed, so Twigo left it";
    let all = ["taken", "gone", "replaced", "refused", "missing"];
    let table = [
        (
            &all[..],
            true,
            Some(ErrorCode::ServerForbidden),
            format!(
                "Stopped waiting for 1 config map, which is still being deleted; 1 was already gone; {REPLACED}; config map refused: no"
            ),
            &["missing", "taken", "gone", "replaced"][..],
        ),
        (
            &all[..],
            false,
            Some(ErrorCode::ServerForbidden),
            format!(
                "Deleted 1 of 4 config maps; 1 was already gone; {REPLACED}; config map refused: no"
            ),
            &["missing", "taken", "gone", "replaced"][..],
        ),
        (
            &["taken", "gone"][..],
            true,
            None,
            "Stopped waiting for 1 config map, which is still being deleted; 1 was already gone"
                .to_owned(),
            &["taken", "gone"][..],
        ),
        (
            &["taken", "replaced"][..],
            false,
            None,
            format!("Deleted 1 config map; {REPLACED}"),
            &[][..],
        ),
        (
            &["replaced"][..],
            false,
            Some(ErrorCode::ActionObjectChanged),
            format!("Deleted nothing; {REPLACED}"),
            &["replaced"][..],
        ),
        (
            &["replaced", "gone"][..],
            false,
            Some(ErrorCode::ActionObjectChanged),
            format!("Deleted 0 config maps; 1 was already gone; {REPLACED}"),
            &["replaced", "gone"][..],
        ),
        (
            &["refused"][..],
            false,
            Some(ErrorCode::ServerForbidden),
            "no".to_owned(),
            &[][..],
        ),
        (
            &["refused", "missing"][..],
            false,
            Some(ErrorCode::ServerForbidden),
            "Deleted nothing; config map refused: no".to_owned(),
            &["missing"][..],
        ),
    ];
    for (asked, stops, code, text, done) in table {
        let server = Script::new(move |line, _| {
            let status = |code: u16| {
                (
                    code,
                    format!(
                        r#"{{"kind":"Status","apiVersion":"v1","status":"Failure","message":"no","code":{code}}}"#
                    ),
                )
            };
            let object = |name: &str| {
                format!(
                    r#"{{"kind":"ConfigMap","apiVersion":"v1","metadata":{{"name":"{name}","namespace":"a","uid":"u-{name}","resourceVersion":"1"}}}}"#
                )
            };
            if line.contains("/configmaps?") {
                let left = if stops {
                    object("taken")
                } else {
                    String::new()
                };
                let list = format!(
                    r#"{{"kind":"ConfigMapList","apiVersion":"v1","metadata":{{"resourceVersion":"2"}},"items":[{left}]}}"#
                );
                return (200, list);
            }
            match line.rsplit_once('/') {
                Some(("GET /api/v1/namespaces/a/configmaps", "missing")) => status(404),
                Some(("GET /api/v1/namespaces/a/configmaps", name)) => (200, object(name)),
                Some(("DELETE /api/v1/namespaces/a/configmaps", name)) => match name {
                    "taken" => (200, object(name)),
                    "gone" => status(404),
                    "replaced" => status(409),
                    _ => status(403),
                },
                _ => status(404),
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let (core, window, space) = scripted_core(&server, dir.path()).await;
        let request = PlanRequest::Delete {
            space,
            targets: asked.iter().map(|name| configmap(name)).collect(),
        };
        let plan = core.command_plan(&window, request).await.unwrap();
        let typed = match plan.friction {
            Friction::Typed { text } => Some(text),
            _ => None,
        };
        let (told, send) = events();
        let execute = Execute {
            plan: plan.id,
            typed,
        };
        core.command_execute(&window, execute, send).await.unwrap();
        if stops {
            until("it waits", || !told.lock().unwrap().is_empty()).await;
            core.command_cancel(&window, plan.id);
        }
        until("the run ends", || run_end(&told).is_some()).await;
        let ended = match run_end(&told).unwrap() {
            OperationEvent::Failed { error, done } => (Some(error.code), error.message, done),
            OperationEvent::Stopped { text, done } => (None, text, done),
            OperationEvent::Done { text, .. } => (None, text, Vec::new()),
            other => panic!("the run ended otherwise: {other:?}"),
        };
        let done: Vec<_> = done.iter().map(|name| configmap(name)).collect();
        assert_eq!(ended, (code, text, done), "{asked:?}");
    }
}

#[test]
fn a_send_that_panicked_does_not_stop_the_events_after_it() {
    let sent = Arc::new(AtomicUsize::new(0));
    let (progress, _stop) = Progress::new({
        let sent = Arc::clone(&sent);
        move |_| {
            assert!(sent.fetch_add(1, Ordering::SeqCst) > 0, "a sender's bug");
            true
        }
    });
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| progress.running("a")));
    assert!(panicked.is_err());
    progress.running("b");
    assert_eq!(sent.load(Ordering::SeqCst), 2);
}
