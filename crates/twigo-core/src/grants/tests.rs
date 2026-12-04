use std::path::Path;
use std::time::Duration;

use twigo_ipc::{BlockReason, ErrorCode, ErrorKind, GrantHolds, IpcError, Namespaces};
use twigo_kube::client::Actor;
use twigo_log::problems;

use super::*;
use crate::Started;
use crate::testing::TestCore;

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

/// What the agent's clients of `context` make of a read of pods in `a`.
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
