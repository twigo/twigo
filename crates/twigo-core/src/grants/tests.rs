use std::path::Path;
use std::time::Duration;

use tokio::sync::mpsc;
use twigo_ipc::{
    AgentEvent, BlockReason, Environment, ErrorCode, ErrorKind, Execute, Friction, GrantHolds,
    IpcError, Namespaces, PlanRequest,
};
use twigo_kube::client::Actor;
use twigo_log::problems;

use super::*;
use crate::testing::TestCore;
use crate::{Started, Window};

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

async fn read(core: &Core, client: ClientId, context: &str) -> IpcError {
    let clients = core.clients(context).await.unwrap();
    let agent = clients.actor(Actor::Mcp(client));
    let request = http::Request::get(PODS).body(Vec::new()).unwrap();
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
        read(&core, client, "kind-a").await.kind,
        ErrorKind::Unavailable
    );
    let withdrawn = WithdrawMcpGrant {
        client: id.clone(),
        context: "kind-a".to_owned(),
    };
    core.mcp_grant_withdraw(withdrawn).unwrap();
    assert!(no_grant(&read(&core, client, "kind-a").await));
    assert!(core.mcp_clients().await.unwrap()[0].grants.is_empty());

    give(&core, client, "kind-a", Namespaces::All).await;
    assert_eq!(
        read(&core, client, "kind-a").await.kind,
        ErrorKind::Unavailable
    );
    core.mcp_client_forget(&id).unwrap();
    assert!(no_grant(&read(&core, client, "kind-a").await));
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
            "an agent reads kind-a: the namespaces a and b, without logs; it never changes anything, and never reads a Secret's values."
        ]
    );
    assert_eq!(plan.command_line, None);
    assert!(plan.affected.is_empty());
    assert!(no_grant(&read(&core, client, "kind-a").await));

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
        read(&core, client, "kind-a").await.kind,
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
            AgentEvent::Changed => None,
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
    assert_eq!(heard(&mut events), [AgentEvent::Changed]);

    let before = jiff::Timestamp::now().as_millisecond();
    tokio::time::pause();
    core.agent_asked(client, "kind-a");
    core.agent_asked(client, "kind-a");
    core.agent_asked(client, "kind-b");
    tokio::time::advance(Duration::from_secs(59)).await;
    core.agent_asked(client, "kind-a");
    tokio::time::advance(Duration::from_secs(1)).await;
    core.agent_asked(client, "kind-a");
    core.agent_asked(
        client_id("0123456789abcdef0123456789abcdef").unwrap(),
        "kind-a",
    );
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
    assert_eq!(heard(&mut events), [AgentEvent::Changed]);
    let withdraw = WithdrawMcpGrant {
        client: id.clone(),
        context: "kind-a".to_owned(),
    };
    core.mcp_grant_withdraw(withdraw).unwrap();
    assert_eq!(heard(&mut events), [AgentEvent::Changed]);
    core.mcp_client_forget(&id).unwrap();
    assert_eq!(heard(&mut events), [AgentEvent::Changed]);
}
