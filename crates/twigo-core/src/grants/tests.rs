use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use serde_json::json;
use tokio::sync::mpsc;
use twigo_ipc::mcp::{ContextsArgs, Health, OpenArgs, OpenResult, OpenView};
use twigo_ipc::{
    AgentEvent, BlockReason, Environment, ErrorCode, ErrorKind, Execute, Friction, GrantHolds, Gvr,
    IpcError, ListFilters, McpClientContext, Namespaces, Opening, PlanRequest,
};
use twigo_kube::client::Actor;
use twigo_log::problems;
use twigo_policy::ClusterDigest;

use super::*;
use crate::testing::{Script, TestCore, typed};
use crate::{Started, Window, Windows};

const TWO: &str = "
clusters:
- { name: a, cluster: { server: 'http://127.0.0.1:1' } }
- { name: b, cluster: { server: 'http://127.0.0.2:1' } }
users: [{ name: u, user: {} }]
contexts:
- { name: kind-a, context: { cluster: a, user: u } }
- { name: kind-b, context: { cluster: b, user: u } }
";

const PODS: &str = "/api/v1/namespaces/a/pods";

async fn started(dir: &Path, kubeconfig: &str) -> Started {
    let (core, _windows) = TestCore::new(dir).kubeconfig(kubeconfig).start();
    core.catalog.contexts().await;
    core
}

async fn cluster(core: &Core, context: &str) -> ClusterDigest {
    core.clients(context).await.unwrap().cluster().digest()
}

async fn give(core: &Core, client: ClientId, context: &str, namespaces: Namespaces) {
    let cluster = cluster(core, context).await;
    core.bus
        .steward()
        .give(client, context, cluster, namespaces, false)
        .unwrap();
}

fn holds(listed: &[McpClient]) -> Vec<(String, GrantHolds)> {
    listed
        .iter()
        .flat_map(|client| &client.grants)
        .map(|grant| (grant.context.clone(), grant.holds))
        .collect()
}

async fn edit(core: &Core, dir: &Path, kubeconfig: &str) {
    let mut contexts = core.catalog.subscribe();
    contexts.borrow_and_update();
    std::fs::write(dir.join("config"), kubeconfig).unwrap();
    tokio::time::timeout(Duration::from_secs(5), contexts.changed())
        .await
        .expect("the catalog reads the edit")
        .unwrap();
}

async fn read(core: &Core, client: ClientId, context: &str, path: &str) -> IpcError {
    let clients = core.clients(context).await.unwrap();
    let agent = clients.actor(Actor::Mcp(client));
    let request = http::Request::get(path).body(Vec::new()).unwrap();
    let error = agent.api.request_text(request).await.unwrap_err();
    twigo_kube::errors::request(&error)
}

fn no_grant(error: &IpcError) -> bool {
    error
        .blocked
        .as_ref()
        .is_some_and(|blocked| blocked.reason == BlockReason::NoGrant)
}

#[tokio::test]
async fn the_list_says_whether_each_grant_holds_as_the_kubeconfig_moves_its_context() {
    let dir = tempfile::tempdir().unwrap();
    let core = started(dir.path(), TWO).await;
    let id = core.mcp_client_make("an agent").unwrap();
    let client = client_id(&id).unwrap();
    give(
        &core,
        client,
        "kind-a",
        Namespaces::Only(["a".to_owned()].into()),
    )
    .await;
    give(&core, client, "kind-b", Namespaces::All).await;

    let listed = core.mcp_clients().await.unwrap();
    let [made] = listed.as_slice() else {
        panic!("one client: {listed:?}");
    };
    assert_eq!(
        (made.id.as_str(), made.label.as_str()),
        (id.as_str(), "an agent")
    );
    let first = &made.grants[0];
    assert_eq!(first.namespaces, Namespaces::Only(["a".to_owned()].into()));
    assert_eq!((first.logs, first.used), (false, None));
    let holding = [
        ("kind-a".to_owned(), GrantHolds::Holds),
        ("kind-b".to_owned(), GrantHolds::Holds),
    ];
    assert_eq!(holds(&listed), holding);

    let moved = TWO
        .replace("http://127.0.0.1:1", "http://127.0.0.3:1")
        .replace("- { name: kind-b, context: { cluster: b, user: u } }\n", "");
    edit(&core, dir.path(), &moved).await;
    let listed = core.mcp_clients().await.unwrap();
    let after = [
        ("kind-a".to_owned(), GrantHolds::Moved),
        ("kind-b".to_owned(), GrantHolds::Gone),
    ];
    assert_eq!(holds(&listed), after);
}

#[tokio::test]
async fn withdrawing_a_grant_or_forgetting_its_client_ends_its_reads_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let core = started(dir.path(), TWO).await;
    let id = core.mcp_client_make("an agent").unwrap();
    let client = client_id(&id).unwrap();

    give(&core, client, "kind-a", Namespaces::All).await;
    assert_eq!(
        read(&core, client, "kind-a", PODS).await.kind,
        ErrorKind::Unavailable
    );
    let withdrawn = McpClientContext {
        client: id.clone(),
        context: "kind-a".to_owned(),
    };
    core.mcp_grant_withdraw(withdrawn).unwrap();
    assert!(no_grant(&read(&core, client, "kind-a", PODS).await));
    assert!(core.mcp_clients().await.unwrap()[0].grants.is_empty());

    give(&core, client, "kind-a", Namespaces::All).await;
    assert_eq!(
        read(&core, client, "kind-a", PODS).await.kind,
        ErrorKind::Unavailable
    );
    core.mcp_client_forget(&id).unwrap();
    assert!(no_grant(&read(&core, client, "kind-a", PODS).await));
    assert!(core.mcp_clients().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_grants_file_that_cannot_be_read_is_a_problem_and_answers_its_code() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("grants.json"), "{ not json").unwrap();
    let core = started(dir.path(), TWO).await;

    let listed = problems::watch()
        .borrow()
        .iter()
        .any(|problem| problem.code == ErrorCode::GrantsUnreadable);
    assert!(listed);
    let refused = core.mcp_clients().await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::GrantsUnreadable);
    let refused = core.mcp_client_make("an agent").unwrap_err();
    assert_eq!(refused.code, ErrorCode::GrantsUnreadable);
    let agent = core.agent(client_id("0123456789abcdef0123456789abcdef").unwrap(), 1);
    let refused = agent.contexts(ContextsArgs {}).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::GrantsUnreadable);
    let refused = open(
        &core,
        client_id("0123456789abcdef0123456789abcdef").unwrap(),
        pod("a"),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, ErrorCode::GrantsUnreadable);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("grants.json")).unwrap(),
        "{ not json"
    );
}

fn only(namespaces: &[&str]) -> Namespaces {
    Namespaces::Only(namespaces.iter().map(|name| (*name).to_owned()).collect())
}

fn grant(id: &str, context: &str, namespaces: Namespaces, logs: bool) -> PlanRequest {
    PlanRequest::McpGrant {
        client: id.to_owned(),
        context: context.to_owned(),
        namespaces,
        logs,
    }
}

async fn run(core: &Core, window: &Window, request: PlanRequest) -> Result<(), IpcError> {
    let plan = core.command_plan(window, request).await?;
    let execute = Execute {
        plan: plan.id,
        typed: None,
    };
    core.command_execute(window, execute, |_| true).await
}

#[tokio::test]
async fn a_grant_gives_what_its_plan_said_and_only_on_the_cluster_it_was_planned_on() {
    let dir = tempfile::tempdir().unwrap();
    let marked = TWO.replace(
        "{ cluster: a, user: u }",
        "{ cluster: a, user: u, extensions: [{ name: twigo, extension: { environment: production } }] }",
    );
    let (core, windows) = TestCore::new(dir.path()).kubeconfig(&marked).start();
    let window = windows.open("main");
    core.catalog.contexts().await;
    let id = core.mcp_client_make("an agent").unwrap();
    let client = client_id(&id).unwrap();

    let request = grant(&id, "kind-a", only(&["b", "a"]), false);
    let plan = core.command_plan(&window, request.clone()).await.unwrap();
    assert_eq!(plan.friction, Friction::Confirm);
    let context = plan.context.unwrap();
    assert_eq!(context.environment, Some(Environment::Production));
    assert_eq!(
        plan.consequences,
        [
            "an agent reads kind-a: the namespaces a and b, without logs; it never changes anything, though it may dry-run a change it proposes, which only you apply, and gets Secrets and Helm values masked but everything else as it is."
        ]
    );
    assert_eq!(plan.command_line, None);
    assert!(plan.affected.is_empty());
    assert!(no_grant(&read(&core, client, "kind-a", PODS).await));

    run(&core, &window, request).await.unwrap();
    let listed = core.mcp_clients().await.unwrap();
    let given = McpGrant {
        context: "kind-a".to_owned(),
        namespaces: only(&["a", "b"]),
        logs: false,
        used: None,
        holds: GrantHolds::Holds,
    };
    assert_eq!(listed[0].grants, [given]);
    assert_eq!(
        read(&core, client, "kind-a", PODS).await.kind,
        ErrorKind::Unavailable
    );

    let plan = core
        .command_plan(&window, grant(&id, "kind-b", Namespaces::All, true))
        .await
        .unwrap();
    edit(
        &core,
        dir.path(),
        &marked.replace("http://127.0.0.2:1", "http://127.0.0.4:1"),
    )
    .await;
    let execute = Execute {
        plan: plan.id,
        typed: None,
    };
    let refused = core.command_execute(&window, execute, |_| true).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::ActionClusterChanged);
    assert_eq!(core.mcp_clients().await.unwrap()[0].grants.len(), 1);

    let unknown = grant(
        "0123456789abcdef0123456789abcdef",
        "kind-a",
        Namespaces::All,
        false,
    );
    let refused = core.command_plan(&window, unknown).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::GrantsNoClient);
    let unlisted = grant(&id, "kind-gone", Namespaces::All, false);
    let refused = core.command_plan(&window, unlisted).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::ContextNotListed);
    let none = grant(&id, "kind-a", only(&[]), false);
    let refused = core.command_plan(&window, none).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::InternalRequest);
}

fn heard(events: &mut mpsc::UnboundedReceiver<AgentEvent>) -> Vec<AgentEvent> {
    std::iter::from_fn(|| events.try_recv().ok()).collect()
}

async fn next(events: &mut mpsc::UnboundedReceiver<AgentEvent>) -> AgentEvent {
    tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("the page hears what changed")
        .expect("the page follows")
}

fn asked(id: &str, context: &str, at: i64) -> AgentEvent {
    AgentEvent::Asked {
        client: id.to_owned(),
        label: "an agent".to_owned(),
        context: context.to_owned(),
        at,
    }
}

fn at(events: &[AgentEvent]) -> Vec<i64> {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::Asked { at, .. } => Some(*at),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_page_hears_an_agents_ask_once_a_minute_for_a_context_and_each_change_of_the_clients() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).kubeconfig(TWO).start();
    let window = windows.open("main");
    core.catalog.contexts().await;
    let (send, mut events) = mpsc::unbounded_channel();
    core.follow_agents(&window, move |event| send.send(event).is_ok());

    let id = core.mcp_client_make("an agent").unwrap();
    let client = client_id(&id).unwrap();
    assert_eq!(next(&mut events).await, AgentEvent::Changed);

    let before = jiff::Timestamp::now().as_millisecond();
    tokio::time::pause();
    core.agents.asked(client, "an agent", "kind-a", None);
    core.agents.asked(client, "an agent", "kind-a", None);
    core.agents.asked(client, "an agent", "kind-b", None);
    tokio::time::advance(Duration::from_secs(59)).await;
    core.agents.asked(client, "an agent", "kind-a", None);
    tokio::time::advance(Duration::from_secs(1)).await;
    core.agents.asked(client, "an agent", "kind-a", None);
    let after = jiff::Timestamp::now().as_millisecond();
    let told = heard(&mut events);
    let times = at(&told);
    assert_eq!(times.len(), 3);
    assert!(times.iter().all(|time| (before..=after).contains(time)));
    assert_eq!(
        told,
        [
            asked(&id, "kind-a", times[0]),
            asked(&id, "kind-b", times[1]),
            asked(&id, "kind-a", times[2]),
        ]
    );
    tokio::time::resume();

    run(&core, &window, grant(&id, "kind-a", Namespaces::All, false))
        .await
        .unwrap();
    let ended = |context: &str| AgentEvent::Dismissed {
        client: id.clone(),
        context: context.to_owned(),
    };
    assert_eq!(
        next(&mut events).await,
        ended("kind-a"),
        "the grant ends its ask"
    );
    assert_eq!(next(&mut events).await, AgentEvent::Changed);
    let withdraw = McpClientContext {
        client: id.clone(),
        context: "kind-a".to_owned(),
    };
    core.mcp_grant_withdraw(withdraw).unwrap();
    assert_eq!(next(&mut events).await, AgentEvent::Changed);
    core.mcp_client_forget(&id).unwrap();
    assert_eq!(
        next(&mut events).await,
        ended("kind-b"),
        "forgetting ends its asks"
    );
    assert_eq!(next(&mut events).await, AgentEvent::Changed);
}

#[tokio::test]
async fn an_ask_the_grants_answer_by_the_time_it_comes_is_not_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).kubeconfig(TWO).start();
    core.catalog.contexts().await;
    let id = core.mcp_client_make("an agent").unwrap();
    let client = client_id(&id).unwrap();
    give(&core, client, "kind-a", Namespaces::All).await;
    let reached = cluster(&core, "kind-a").await;
    let main = windows.open("main");
    let mut events = follow(&core, &main);

    core.agents.asked(client, "an agent", "kind-a", None);
    core.agents
        .asked(client, "an agent", "kind-a", Some(reached));
    let stranger = client_id("0123456789abcdef0123456789abcdef").unwrap();
    core.agents.asked(stranger, "a stranger", "kind-b", None);
    assert!(asks(&heard(&mut events)).is_empty());
    let elsewhere = ClusterDigest::of("elsewhere");
    core.agents
        .asked(client, "an agent", "kind-a", Some(elsewhere));
    assert_eq!(asks(&heard(&mut events)), pairs(&[(&id, "kind-a")]));
}

#[tokio::test]
async fn an_ask_ends_once_its_grant_holds_on_the_cluster_its_context_reaches() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).kubeconfig(TWO).start();
    core.catalog.contexts().await;
    let id = core.mcp_client_make("an agent").unwrap();
    let client = client_id(&id).unwrap();
    let elsewhere = ClusterDigest::of("elsewhere");
    core.bus
        .steward()
        .give(client, "kind-a", elsewhere, Namespaces::All, false)
        .unwrap();
    let reached = cluster(&core, "kind-a").await;
    let main = windows.open("main");
    let mut events = follow(&core, &main);
    core.agents
        .asked(client, "an agent", "kind-a", Some(reached));
    core.agents.asked(client, "an agent", "kind-b", None);
    let both = pairs(&[(&id, "kind-a"), (&id, "kind-b")]);
    assert_eq!(asks(&heard(&mut events)), both);
    let dismissed = |events: Vec<AgentEvent>| {
        events
            .into_iter()
            .filter(|event| matches!(event, AgentEvent::Dismissed { .. }))
            .collect::<Vec<_>>()
    };

    for reached in [
        HashMap::from([("kind-a".to_owned(), Some(reached))]),
        HashMap::from([("kind-a".to_owned(), None)]),
        HashMap::from([("kind-b".to_owned(), Some(elsewhere))]),
    ] {
        core.agents.answered(&reached);
    }
    assert_eq!(dismissed(heard(&mut events)), []);
    let side = windows.open("side");
    assert_eq!(asks(&heard(&mut follow(&core, &side))), both);
    core.agents.answered(&HashMap::from([
        ("kind-a".to_owned(), Some(elsewhere)),
        ("kind-b".to_owned(), Some(elsewhere)),
    ]));
    assert_eq!(
        dismissed(heard(&mut events)),
        [AgentEvent::Dismissed {
            client: id.clone(),
            context: "kind-a".to_owned(),
        }]
    );
    let later = windows.open("later");
    assert_eq!(
        asks(&heard(&mut follow(&core, &later))),
        pairs(&[(&id, "kind-b")])
    );
}

/// The asks among `events`, by client and context, sorted.
fn asks(events: &[AgentEvent]) -> Vec<(String, String)> {
    let mut asks: Vec<(String, String)> = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::Asked {
                client, context, ..
            } => Some((client.clone(), context.clone())),
            _ => None,
        })
        .collect();
    asks.sort();
    asks
}

fn pairs(asks: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = asks
        .iter()
        .map(|&(client, context)| (client.to_owned(), context.to_owned()))
        .collect();
    pairs.sort();
    pairs
}

#[tokio::test]
async fn an_ask_waits_ten_minutes_for_the_pages_that_follow_later_until_the_person_answers_it() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).kubeconfig(TWO).start();
    core.catalog.contexts().await;
    let id = core.mcp_client_make("an agent").unwrap();
    let other_id = core.mcp_client_make("another").unwrap();
    let (client, other) = (client_id(&id).unwrap(), client_id(&other_id).unwrap());

    tokio::time::pause();
    core.agents.asked(client, "an agent", "kind-a", None);
    core.agents.asked(client, "an agent", "kind-b", None);
    core.agents.asked(other, "another", "kind-a", None);
    let main = windows.open("main");
    let mut on_main = follow(&core, &main);
    assert_eq!(
        asks(&heard(&mut on_main)),
        pairs(&[(&id, "kind-a"), (&id, "kind-b"), (&other_id, "kind-a")])
    );
    core.agents.asked(client, "an agent", "kind-a", None);
    assert!(heard(&mut on_main).is_empty(), "a minute's quiet");

    let not_now = McpClientContext {
        client: id.clone(),
        context: "kind-b".to_owned(),
    };
    core.mcp_ask_dismiss(not_now).unwrap();
    assert_eq!(
        heard(&mut on_main),
        [AgentEvent::Dismissed {
            client: id.clone(),
            context: "kind-b".to_owned(),
        }],
        "every page puts it away"
    );
    let side = windows.open("side");
    assert_eq!(
        asks(&heard(&mut follow(&core, &side))),
        pairs(&[(&id, "kind-a"), (&other_id, "kind-a")])
    );
    core.agents.asked(client, "an agent", "kind-b", None);
    assert!(heard(&mut on_main).is_empty(), "Not now keeps the quiet");
    tokio::time::advance(Duration::from_mins(1)).await;
    core.agents.asked(client, "an agent", "kind-b", None);
    assert_eq!(asks(&heard(&mut on_main)), pairs(&[(&id, "kind-b")]));
    tokio::time::advance(Duration::from_mins(10)).await;
    let late = windows.open("late");
    assert!(asks(&heard(&mut follow(&core, &late))).is_empty());
    tokio::time::resume();

    core.agents.asked(client, "an agent", "kind-a", None);
    core.agents.asked(other, "another", "kind-b", None);
    run(&core, &main, grant(&id, "kind-a", Namespaces::All, false))
        .await
        .unwrap();
    core.mcp_client_forget(&other_id).unwrap();
    let after = windows.open("after");
    assert!(asks(&heard(&mut follow(&core, &after))).is_empty());
}

#[tokio::test]
async fn an_agent_asks_only_for_a_context_the_catalog_lists() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = serving(dir.path());
    core.catalog.contexts().await;
    let id = core.mcp_client_make("an agent").unwrap();
    let client = client_id(&id).unwrap();
    let main = windows.open("main");
    let mut events = follow(&core, &main);
    assert_eq!(next(&mut events).await, AgentEvent::Changed);

    let unlisted = OpenArgs {
        context: "prod-eu (read-only)".to_owned(),
        ..pod("a")
    };
    let refused = open(&core, client, unlisted).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::ContextNotListed);
    assert!(heard(&mut events).is_empty());
    let refused = open(&core, client, pod("a")).await.unwrap_err();
    assert!(no_grant(&refused));
    assert_eq!(asks(&heard(&mut events)), pairs(&[(&id, "kind-a")]));
}

/// A cluster that serves pods, with their short name, and deployments in
/// two groups, and answers nothing else.
fn serving(dir: &Path) -> (Started, Windows) {
    let resource = |resource: &str, kind: &str, short: &[&str]| {
        json!({
            "resource": resource,
            "responseKind": {"group": "", "version": "", "kind": kind},
            "scope": "Namespaced",
            "singularResource": kind.to_lowercase(),
            "shortNames": short,
            "verbs": ["get", "list", "watch"],
        })
    };
    let group = |name: &str, resources: Vec<serde_json::Value>| {
        json!({
            "metadata": {"name": name},
            "versions": [{"version": "v1", "resources": resources, "freshness": "Current"}],
        })
    };
    let list = |items: Vec<serde_json::Value>| {
        json!({"kind": "APIGroupDiscoveryList", "apiVersion": "apidiscovery.k8s.io/v2", "items": items})
            .to_string()
    };
    let core = list(vec![group("", vec![resource("pods", "Pod", &["po"])])]);
    let groups = list(vec![
        group(
            "apps",
            vec![resource("deployments", "Deployment", &["deploy"])],
        ),
        group(
            "example.com",
            vec![resource("deployments", "Deployment", &[])],
        ),
    ]);
    let script = Script::new(move |line, _| match line {
        "GET /api" => (200, core.clone()),
        "GET /apis" => (200, groups.clone()),
        _ => (404, String::new()),
    });
    TestCore::new(dir)
        .kubeconfig(TWO)
        .serving(script.pipe())
        .start()
}

fn opening(view: OpenView, kind: &str, namespace: Option<&str>, name: Option<&str>) -> OpenArgs {
    OpenArgs {
        context: "kind-a".to_owned(),
        view,
        kind: Some(kind.to_owned()),
        namespace: namespace.map(str::to_owned),
        name: name.map(str::to_owned),
        revision: None,
        namespaces: Default::default(),
        text: None,
        label_selector: None,
        health: None,
        draft: None,
    }
}

fn pod(namespace: &str) -> OpenArgs {
    opening(OpenView::Object, "pods", Some(namespace), Some("p"))
}

fn opened(events: &mut mpsc::UnboundedReceiver<AgentEvent>) -> Vec<(String, Opening, String)> {
    heard(events)
        .into_iter()
        .filter_map(|event| match event {
            AgentEvent::Open {
                space,
                opening,
                label,
            } => Some((space.id, opening, label)),
            _ => None,
        })
        .collect()
}

fn gvr(group: &str, version: &str, resource: &str) -> Gvr {
    Gvr {
        group: group.to_owned(),
        version: version.to_owned(),
        resource: resource.to_owned(),
    }
}

async fn open(core: &Started, client: ClientId, args: OpenArgs) -> Result<OpenResult, IpcError> {
    typed(core.agent(client, 1).open(args).await)
}

fn follow(core: &Core, window: &Window) -> mpsc::UnboundedReceiver<AgentEvent> {
    let (send, events) = mpsc::unbounded_channel();
    core.follow_agents(window, move |event| send.send(event).is_ok());
    events
}

#[tokio::test]
async fn an_agent_opens_only_what_its_grant_reads_in_the_page_that_had_the_focus_last() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = serving(dir.path());
    core.catalog.contexts().await;
    let id = core.mcp_client_make("an agent").unwrap();
    let client = client_id(&id).unwrap();
    give(
        &core,
        client,
        "kind-a",
        Namespaces::Only(["a".to_owned()].into()),
    )
    .await;
    let pod_a = Opening::Object {
        gvr: gvr("", "v1", "pods"),
        namespace: Some("a".to_owned()),
        name: "p".to_owned(),
    };

    let none = open(&core, client, pod("a")).await.unwrap();
    assert!(!none.opened);
    assert_eq!(none.message, "no Twigo window is open");
    windows.open("unheard");
    assert!(!open(&core, client, pod("a")).await.unwrap().opened);
    assert!(core.spaces_list().is_empty(), "no space opened");
    windows.end("unheard");

    let main = windows.open("main");
    let side = windows.open("side");
    let mut on_main = follow(&core, &main);
    let mut on_side = follow(&core, &side);
    for (label, other) in [("side", "main"), ("main", "side")] {
        windows.focus(label, true);
        windows.focus(other, true);
        windows.focus(label, false);
        windows.focus(other, false);
        windows.focus(label, true);
        let answer = open(&core, client, pod("a")).await.unwrap();
        assert!(answer.opened);
        assert_eq!(answer.message, "opened");
        let (to, not) = if label == "side" {
            (&mut on_side, &mut on_main)
        } else {
            (&mut on_main, &mut on_side)
        };
        assert_eq!(
            opened(to),
            [("kind-a".to_owned(), pod_a.clone(), "an agent".to_owned())]
        );
        assert!(heard(not).is_empty());
    }
    windows.end("main");
    let answer = open(&core, client, pod("a")).await.unwrap();
    assert!(answer.opened);
    assert_eq!(
        opened(&mut on_side),
        [("kind-a".to_owned(), pod_a, "an agent".to_owned())]
    );

    let outside = open(&core, client, pod("b")).await.unwrap_err();
    let read_outside = read(&core, client, "kind-a", "/api/v1/namespaces/b/pods/p").await;
    assert!(no_grant(&outside));
    assert_eq!(outside.blocked, read_outside.blocked);
    let logs = opening(OpenView::Logs, "pods", Some("a"), Some("p"));
    let refused = open(&core, client, logs).await.unwrap_err();
    let read_logs = read(&core, client, "kind-a", "/api/v1/namespaces/a/pods/p/log").await;
    assert_eq!(refused.blocked, read_logs.blocked);
    let list = opening(OpenView::List, "deployments.apps", None, None);
    let refused = open(&core, client, list).await.unwrap_err();
    assert!(no_grant(&refused));
    assert!(heard(&mut on_side).is_empty());

    let elsewhere = OpenArgs {
        context: "kind-b".to_owned(),
        ..pod("a")
    };
    let elsewhere = open(&core, client, elsewhere).await.unwrap_err();
    assert!(no_grant(&elsewhere));
    assert_eq!(elsewhere.blocked.unwrap().context, "kind-b");
    assert!(
        matches!(&heard(&mut on_side)[..], [AgentEvent::Asked { context, .. }] if context == "kind-b")
    );

    edit(
        &core,
        dir.path(),
        &TWO.replace("http://127.0.0.1:1", "http://127.0.0.3:1"),
    )
    .await;
    let moved = open(&core, client, pod("a")).await.unwrap_err();
    assert!(no_grant(&moved));
    assert!(opened(&mut on_side).is_empty());
}

#[tokio::test]
async fn an_agent_opens_a_kind_by_any_name_kubectl_takes_it_by_and_nothing_by_another() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = serving(dir.path());
    core.catalog.contexts().await;
    let id = core.mcp_client_make("an agent").unwrap();
    let client = client_id(&id).unwrap();
    let cluster = cluster(&core, "kind-a").await;
    let steward = core.bus.steward();
    steward
        .give(client, "kind-a", cluster, Namespaces::All, true)
        .unwrap();
    let main = windows.open("main");
    windows.focus("main", true);
    let mut events = follow(&core, &main);

    let release = OpenArgs {
        revision: Some(2),
        ..opening(OpenView::Object, "release", Some("a"), Some("web"))
    };
    let filtered = |kind: &str| OpenArgs {
        namespaces: ["b", "a"].map(str::to_owned).into(),
        text: Some("web".to_owned()),
        label_selector: Some("app=web".to_owned()),
        health: Some(Health::Warn),
        ..opening(OpenView::List, kind, None, None)
    };
    let table = |gvr: Gvr, filters: ListFilters| Opening::List { gvr, filters };
    let full = || ListFilters {
        namespaces: ["a", "b"].map(str::to_owned).into(),
        text: Some("web".to_owned()),
        labels: Some("app=web".to_owned()),
        health: Some(Health::Warn),
    };
    for (args, expected) in [
        (
            opening(OpenView::Object, "po", Some("a"), Some("p")),
            Opening::Object {
                gvr: gvr("", "v1", "pods"),
                namespace: Some("a".to_owned()),
                name: "p".to_owned(),
            },
        ),
        (
            opening(OpenView::List, "deploy", None, None),
            table(gvr("apps", "v1", "deployments"), ListFilters::default()),
        ),
        (
            opening(OpenView::List, "deployments.example.com", None, None),
            table(
                gvr("example.com", "v1", "deployments"),
                ListFilters::default(),
            ),
        ),
        (
            release,
            Opening::Helm {
                namespace: "a".to_owned(),
                name: "web".to_owned(),
                revision: Some(2),
            },
        ),
        (
            opening(OpenView::List, "releases.helm.sh", None, None),
            Opening::HelmList(ListFilters::default()),
        ),
        (filtered("pods"), table(gvr("", "v1", "pods"), full())),
        (filtered("releases"), Opening::HelmList(full())),
        (
            opening(OpenView::Logs, "deploy", Some("a"), Some("web")),
            Opening::Logs {
                gvr: gvr("apps", "v1", "deployments"),
                namespace: "a".to_owned(),
                name: "web".to_owned(),
            },
        ),
    ] {
        let what = format!("{:?} {:?}", args.view, args.kind);
        assert!(open(&core, client, args).await.unwrap().opened, "{what}");
        assert_eq!(
            opened(&mut events),
            [("kind-a".to_owned(), expected, "an agent".to_owned())],
            "{what}"
        );
    }

    for (args, code) in [
        (
            opening(OpenView::List, "widgets", None, None),
            ErrorCode::KindUnknown,
        ),
        (
            opening(OpenView::List, "deployments", None, None),
            ErrorCode::KindAmbiguous,
        ),
        (
            opening(OpenView::Object, "pods", Some("a"), None),
            ErrorCode::McpInvalidArgument,
        ),
        (
            opening(OpenView::Object, "pods", None, Some("p")),
            ErrorCode::McpInvalidArgument,
        ),
        (
            opening(OpenView::Logs, "pods", None, Some("p")),
            ErrorCode::McpInvalidArgument,
        ),
        (
            opening(OpenView::Object, "releases", None, Some("web")),
            ErrorCode::McpInvalidArgument,
        ),
        (
            opening(OpenView::Logs, "releases", Some("a"), Some("web")),
            ErrorCode::McpInvalidArgument,
        ),
    ] {
        let what = format!(
            "{:?} {:?} {:?} {:?}",
            args.view, args.kind, args.namespace, args.name
        );
        let refused = open(&core, client, args).await.unwrap_err();
        assert_eq!(refused.code, code, "{what}");
    }
    assert!(heard(&mut events).is_empty());
}
