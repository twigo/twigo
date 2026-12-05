use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::mpsc::unbounded_channel;
use twigo_commands::Table;
use twigo_core::testing::{self, Cluster, typed};
use twigo_ipc::mcp::{DiffAction, DiffArgs, DiffOutcome, DiffResult};
use twigo_ipc::{AgentEvent, ErrorCode, Namespaces};
use twigo_policy::Steward;

use super::{TestCaller, TestHost, gone, later, log, now};

#[tokio::test]
async fn a_page_opens_an_agent_s_draft_by_its_id_until_the_person_dismisses_it() {
    let dir = tempfile::tempdir().unwrap();
    let cluster = Cluster::default();
    cluster.deployment();
    let (core, windows) = cluster
        .core(&testing::kubeconfig(&[], None), dir.path())
        .await;
    let steward = Steward::of(core.policy());
    let client = steward.make_client("mine").unwrap();
    let digest = testing::digest(&core, "kind-a").await;
    steward
        .give(client, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    let diffed = core
        .agent(client, 1)
        .diff(DiffArgs {
            context: "kind-a".to_owned(),
            action: DiffAction::Update,
            manifest: None,
            kind: Some("deployments".to_owned()),
            namespace: Some("a".to_owned()),
            name: Some("web".to_owned()),
            patch: serde_json::from_value(
                json!([{"op": "replace", "path": "/spec/replicas", "value": 3}]),
            )
            .unwrap(),
        })
        .await;
    let Ok(DiffResult {
        outcome: DiffOutcome::Changed { draft: id, .. },
        ..
    }) = typed(diffed)
    else {
        panic!("a draft");
    };
    let table = Table::new(Arc::clone(&core), log(dir.path()), TestHost::new(None));
    let window = windows.open("main");
    let (send, mut heard) = unbounded_channel();
    core.follow_agents(&window, move |event| send.send(event).is_ok());
    while heard.try_recv().is_ok() {}
    let draft = json!({"id": id});
    let call = |name: &str, page: bool, request: &Value| {
        let page = if page {
            Ok(Arc::clone(&window))
        } else {
            Err(gone())
        };
        let mut caller = TestCaller::new(page, request.clone());
        table.call(name, "main", &mut caller)
    };

    let opened = later(call("draft_open", true, &draft)).await.unwrap();
    let unknown = json!({"id": "0".repeat(32)});
    let dismissed = now(call("draft_dismiss", false, &draft));
    let again = now(call("draft_dismiss", false, &draft));

    assert_eq!(
        (&opened["space"], &opened["label"]),
        (&json!("kind-a"), &json!("mine"))
    );
    assert_eq!(opened["edited"]["spec"]["replicas"], 3);
    assert_eq!(
        now(call("draft_open", false, &draft)),
        Err(ErrorCode::WindowGone)
    );
    assert_eq!(
        later(call("draft_open", true, &unknown))
            .await
            .unwrap_err()
            .code,
        ErrorCode::DraftGone
    );
    assert_eq!((dismissed, again), (Ok(Value::Null), Ok(Value::Null)));
    assert_eq!(heard.try_recv().ok(), Some(AgentEvent::DraftEnded { id }));
    assert!(heard.try_recv().is_err());
    assert_eq!(
        later(call("draft_open", true, &draft))
            .await
            .unwrap_err()
            .code,
        ErrorCode::DraftGone
    );
}
