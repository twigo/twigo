//! An MCP client's reads over the cache's fake API server, which notes
//! every request it sees: what a grant does not cover is proven refused by
//! what the server did not see.
//!
//! cargo test -p twigo-core --test core agent::

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use http::Request;
use serde_json::{Value, json};
use twigo_cache::fake::{Fake, Group};
use twigo_core::testing::TestCore;
use twigo_core::{Started, Windows};
use twigo_ipc::mcp::{ContextsArgs, GetArgs, GrantedNamespaces, ListArgs, ListResult};
use twigo_ipc::{BlockReason, ErrorCode, IpcError, Namespaces};
use twigo_kube::client::Pipe;
use twigo_policy::{ClusterDigest, Steward};

const WAIT: Duration = Duration::from_secs(5);

struct Cluster {
    fake: Fake,
    dir: tempfile::TempDir,
}

impl Cluster {
    fn new() -> Self {
        let fake = Fake::default();
        {
            let mut state = fake.state();
            for (group, resources) in [
                (
                    "",
                    vec![
                        ("pods", "Pod", true),
                        ("nodes", "Node", false),
                        ("secrets", "Secret", true),
                        ("namespaces", "Namespace", false),
                    ],
                ),
                ("apps", vec![("deployments", "Deployment", true)]),
                ("events.k8s.io", vec![("events", "Event", true)]),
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
        }
        let dir = tempfile::tempdir().unwrap();
        let plugin = dir.path().join("plugin");
        std::fs::write(
            &plugin,
            format!(
                "#!/bin/sh\necho run >> '{}'\nprintf '{{\"apiVersion\":\"client.authentication.k8s.io/v1\",\"kind\":\"ExecCredential\",\"status\":{{\"token\":\"t\"}}}}'\n",
                dir.path().join("runs").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&plugin, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self { fake, dir }
    }

    fn kubeconfig(&self) -> String {
        format!(
            "
clusters:
- name: fake
  cluster: {{ server: 'https://fake.invalid' }}
users:
- name: nobody
  user: {{}}
- name: plugin
  user:
    exec:
      apiVersion: client.authentication.k8s.io/v1
      interactiveMode: Never
      command: '{}'
contexts:
- name: kind-a
  context: {{ cluster: fake, user: nobody }}
- name: kind-b
  context: {{ cluster: fake, user: nobody }}
- name: kind-p
  context: {{ cluster: fake, user: plugin }}
",
            self.dir.path().join("plugin").display()
        )
    }

    fn runs(&self) -> usize {
        std::fs::read_to_string(self.dir.path().join("runs"))
            .map(|runs| runs.lines().count())
            .unwrap_or(0)
    }

    async fn core(&self, data: &Path) -> (Started, Windows) {
        let fake = self.fake.clone();
        let pipe = Pipe::new(tower::service_fn(
            move |request: Request<kube::client::Body>| {
                let fake = fake.clone();
                async move { fake.answer(request).await }
            },
        ));
        let (core, windows) = TestCore::new(data)
            .kubeconfig(&self.kubeconfig())
            .serving(pipe)
            .start();
        core.catalog().contexts().await;
        (core, windows)
    }

    fn sent(&self) -> Vec<String> {
        let mut state = self.fake.state();
        state
            .requests
            .drain(..)
            .map(|(_, request)| request)
            .collect()
    }

    fn pod(&self, namespace: &str, name: &str) {
        self.fake.add("pods", Some(namespace), name);
    }
}

async fn digest(core: &Started, steward: &Steward) -> ClusterDigest {
    core.cluster_version("kind-a").await.unwrap();
    let probe = steward.make_client("probe").unwrap();
    let listed = core.agent(probe).contexts(ContextsArgs {}).await.unwrap();
    steward.forget_client(probe).unwrap();
    let kind_a = listed.contexts.iter().find(|c| c.name == "kind-a");
    kind_a
        .and_then(|c| c.cluster.clone())
        .unwrap()
        .parse()
        .unwrap()
}

fn steward(core: &Started) -> Steward {
    Steward::of(core.policy())
}

fn only(namespaces: &[&str]) -> Namespaces {
    Namespaces::Only(namespaces.iter().map(|&n| n.to_owned()).collect())
}

fn list(context: &str, kind: &str, namespaces: &[&str]) -> ListArgs {
    ListArgs {
        context: context.to_owned(),
        kind: kind.to_owned(),
        namespaces: namespaces.iter().map(|&n| n.to_owned()).collect(),
        label_selector: None,
        field_selector: None,
        limit: None,
    }
}

fn get(kind: &str, namespace: Option<&str>, name: &str, fields: &[&str]) -> GetArgs {
    GetArgs {
        context: "kind-a".to_owned(),
        kind: kind.to_owned(),
        namespace: namespace.map(str::to_owned),
        name: name.to_owned(),
        fields: fields.iter().map(|&f| f.to_owned()).collect(),
    }
}

fn names(listed: &ListResult) -> Vec<(Option<&str>, &str)> {
    listed
        .rows
        .iter()
        .map(|row| (row.namespace.as_deref(), row.name.as_str()))
        .collect()
}

fn refused_by_policy(error: &IpcError) -> BlockReason {
    assert_eq!(error.code, ErrorCode::PolicyBlocked, "{error:?}");
    error.blocked.as_ref().expect("the refusal says why").reason
}

#[tokio::test]
async fn contexts_list_this_client_s_grants_and_connect_nowhere() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let mine = steward.make_client("mine").unwrap();
    let digest = ClusterDigest::of("anywhere");
    steward
        .give(mine, "kind-a", digest, only(&["a"]), true)
        .unwrap();

    let listed = core.agent(mine).contexts(ContextsArgs {}).await.unwrap();
    assert!(cluster.sent().is_empty(), "nothing connects to answer");
    let names: Vec<&str> = listed.contexts.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["kind-a", "kind-b", "kind-p"]);
    let kind_a = &listed.contexts[0];
    let grant = kind_a.grant.as_ref().expect("a grant on kind-a");
    assert_eq!(
        grant.namespaces,
        GrantedNamespaces::Only(vec!["a".to_owned()])
    );
    assert!(grant.logs);
    assert_eq!(kind_a.cluster, None, "no clients built yet");
    assert!(listed.contexts[1..].iter().all(|c| c.grant.is_none()));

    core.cluster_version("kind-a").await.unwrap();
    let listed = core.agent(mine).contexts(ContextsArgs {}).await.unwrap();
    assert!(
        listed.contexts[0].cluster.is_some(),
        "once its clients are built"
    );
    assert_eq!(listed.contexts[1].cluster, None);
    let text = serde_json::to_string(&listed).unwrap();
    assert!(!text.contains("fake.invalid"), "no server: {text}");
}

#[tokio::test]
async fn a_client_the_grants_do_not_hold_is_refused_by_every_read() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let forgotten = steward.make_client("forgotten").unwrap();
    let digest = digest(&core, &steward).await;
    steward
        .give(forgotten, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    steward.forget_client(forgotten).unwrap();
    cluster.sent();

    let agent = core.agent(forgotten);
    let refusals = [
        agent.contexts(ContextsArgs {}).await.map(drop).unwrap_err(),
        agent
            .list(list("kind-a", "pods", &[]))
            .await
            .map(drop)
            .unwrap_err(),
        agent
            .get(get("pods", Some("a"), "p", &[]))
            .await
            .map(drop)
            .unwrap_err(),
    ];
    for refused in refusals {
        assert_eq!(refused.code, ErrorCode::McpNotConnected);
        assert_eq!(
            refused.message,
            "this agent is not connected to Twigo; connect it in Twigo's settings"
        );
    }
    assert!(cluster.sent().is_empty());
}

#[tokio::test]
async fn a_read_answers_only_what_the_grant_of_this_client_on_this_context_and_cluster_covers() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = digest(&core, &steward).await;
    let mine = steward.make_client("mine").unwrap();
    let stranger = steward.make_client("a stranger").unwrap();
    let moved = steward.make_client("moved").unwrap();
    steward
        .give(mine, "kind-a", digest, only(&["a"]), false)
        .unwrap();
    steward
        .give(
            moved,
            "kind-a",
            ClusterDigest::of("another"),
            Namespaces::All,
            false,
        )
        .unwrap();
    cluster.pod("a", "p");
    cluster.pod("b", "q");
    cluster.fake.add("nodes", None, "n");
    cluster.sent();

    let listed = core
        .agent(mine)
        .list(list("kind-a", "pods", &["a"]))
        .await
        .unwrap();
    assert_eq!(names(&listed), [(Some("a"), "p")]);
    assert_eq!(listed.header.context, "kind-a");
    assert_eq!(listed.header.cluster, digest.to_string());
    assert_eq!(listed.kind, "pods");
    let got = core
        .agent(mine)
        .get(get("Pod", Some("a"), "p", &[]))
        .await
        .unwrap();
    assert_eq!(got.object["metadata"]["name"], "p");
    cluster.sent();

    let outside = [
        core.agent(mine)
            .list(list("kind-a", "pods", &["b"]))
            .await
            .map(drop),
        core.agent(mine)
            .list(list("kind-a", "nodes", &[]))
            .await
            .map(drop),
        core.agent(mine)
            .get(get("pods", Some("b"), "q", &[]))
            .await
            .map(drop),
        core.agent(mine)
            .get(get("nodes", None, "n", &[]))
            .await
            .map(drop),
    ];
    for refused in outside {
        assert_eq!(
            refused_by_policy(&refused.unwrap_err()),
            BlockReason::NoGrant
        );
    }
    let sent = cluster.sent();
    assert!(
        sent.iter()
            .all(|request| request == "/api" || request == "/apis"),
        "only discovery went out: {sent:?}"
    );

    let elsewhere = [
        core.agent(stranger)
            .list(list("kind-a", "pods", &["a"]))
            .await
            .map(drop),
        core.agent(mine)
            .list(list("kind-b", "pods", &["a"]))
            .await
            .map(drop),
        core.agent(moved)
            .list(list("kind-a", "pods", &["a"]))
            .await
            .map(drop),
        core.agent(stranger)
            .get(get("pods", Some("a"), "p", &[]))
            .await
            .map(drop),
        core.agent(moved)
            .get(get("pods", Some("a"), "p", &[]))
            .await
            .map(drop),
    ];
    for refused in elsewhere {
        let refused = refused.unwrap_err();
        assert_eq!(refused_by_policy(&refused), BlockReason::NoGrant);
        let blocked = refused.blocked.unwrap();
        assert_eq!(
            (blocked.context.as_str(), blocked.target.as_str()),
            (blocked.context.as_str(), "pods"),
            "refused as asked, before the gate saw a request"
        );
    }
    assert!(
        cluster.sent().is_empty(),
        "refused before anything went out"
    );
}

#[tokio::test]
async fn a_list_reads_each_granted_namespace_and_says_where_its_limit_cut_it() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = digest(&core, &steward).await;
    let some = steward.make_client("some").unwrap();
    let all = steward.make_client("all").unwrap();
    steward
        .give(some, "kind-a", digest, only(&["a", "c"]), false)
        .unwrap();
    steward
        .give(all, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    for (namespace, pods) in [("a", 3), ("b", 2), ("c", 2)] {
        for pod in 0..pods {
            cluster.pod(namespace, &format!("{namespace}-{pod}"));
        }
    }
    cluster.sent();

    let listed = core
        .agent(some)
        .list(list("kind-a", "pods", &[]))
        .await
        .unwrap();
    assert_eq!(
        names(&listed),
        [
            (Some("a"), "a-0"),
            (Some("a"), "a-1"),
            (Some("a"), "a-2"),
            (Some("c"), "c-0"),
            (Some("c"), "c-1"),
        ]
    );
    assert_eq!(listed.truncated, None);
    assert_eq!(listed.columns, ["Age"]);
    let lists: Vec<String> = cluster
        .sent()
        .into_iter()
        .filter(|request| request.contains("/pods"))
        .collect();
    assert_eq!(lists.len(), 2, "{lists:?}");
    assert!(
        lists[0].starts_with("/api/v1/namespaces/a/pods?"),
        "{lists:?}"
    );
    assert!(
        lists[1].starts_with("/api/v1/namespaces/c/pods?"),
        "{lists:?}"
    );

    let cut = core
        .agent(some)
        .list(ListArgs {
            limit: Some(4),
            ..list("kind-a", "pods", &[])
        })
        .await
        .unwrap();
    assert_eq!(cut.rows.len(), 4);
    let truncated = cut.truncated.expect("the limit cut it");
    assert_eq!(truncated.returned, 4);
    assert_eq!(
        truncated.narrow_with,
        ["namespaces", "labelSelector", "fieldSelector"]
    );
    let lists: Vec<String> = cluster
        .sent()
        .into_iter()
        .filter(|request| request.contains("/pods"))
        .collect();
    assert_eq!(
        lists,
        [
            "/api/v1/namespaces/a/pods?includeObject=Metadata&limit=4",
            "/api/v1/namespaces/c/pods?includeObject=Metadata&limit=1",
        ]
    );

    let whole = core
        .agent(all)
        .list(list("kind-a", "pods", &[]))
        .await
        .unwrap();
    assert_eq!(whole.rows.len(), 7);
    let cut = core
        .agent(all)
        .list(ListArgs {
            limit: Some(2),
            ..list("kind-a", "pods", &[])
        })
        .await
        .unwrap();
    assert_eq!(cut.rows.len(), 2);
    assert!(cut.truncated.is_some());
    let lists: Vec<String> = cluster
        .sent()
        .into_iter()
        .filter(|request| request.contains("/pods"))
        .collect();
    assert_eq!(lists.len(), 2, "{lists:?}");
    assert!(
        lists.iter().all(|list| list.starts_with("/api/v1/pods?")),
        "{lists:?}"
    );
    assert!(lists[1].contains("limit=2"), "{lists:?}");

    let refused = core
        .agent(all)
        .list(ListArgs {
            limit: Some(501),
            ..list("kind-a", "pods", &[])
        })
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::McpInvalidArgument);
}

#[tokio::test]
async fn a_get_keeps_the_identity_of_what_it_cuts_and_a_secret_is_never_read() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = digest(&core, &steward).await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-a", digest, Namespaces::All, false)
        .unwrap();
    cluster.fake.put(
        "apps",
        "deployments",
        Some("a"),
        json!({
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "metadata": {
                "name": "web",
                "namespace": "a",
                "managedFields": [{"manager": "kubectl"}],
            },
            "spec": {"replicas": 2, "paused": false},
        }),
    );
    cluster.fake.put(
        "",
        "secrets",
        Some("a"),
        json!({"apiVersion": "v1", "kind": "Secret", "metadata": {"name": "s", "namespace": "a"}, "data": {"k": "dg=="}}),
    );
    let agent = core.agent(mine);

    let cut = agent
        .get(get("deployment", Some("a"), "web", &["$.spec.replicas"]))
        .await
        .unwrap();
    assert_eq!(
        Value::Object(cut.object),
        json!({
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "metadata": {"name": "web", "namespace": "a"},
            "spec": {"replicas": 2},
        })
    );
    let whole = agent
        .get(get("deployments.apps", Some("a"), "web", &[]))
        .await
        .unwrap();
    assert_eq!(
        whole.object["spec"],
        json!({"replicas": 2, "paused": false})
    );
    assert!(whole.object["metadata"].get("managedFields").is_none());
    cluster.sent();

    let secret = agent
        .get(get("secrets", Some("a"), "s", &[]))
        .await
        .unwrap_err();
    assert_eq!(refused_by_policy(&secret), BlockReason::Agent);
    let unparsed = agent
        .get(get("pods", Some("a"), "p", &["spec"]))
        .await
        .unwrap_err();
    assert_eq!(unparsed.code, ErrorCode::McpInvalidArgument);
    let sent = cluster.sent();
    assert!(
        sent.iter()
            .all(|request| !request.contains("secrets") && !request.contains("pods")),
        "{sent:?}"
    );
}

#[tokio::test]
async fn a_context_that_needs_a_person_to_sign_in_answers_at_once() {
    let cluster = Cluster::new();
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = cluster.core(data.path()).await;
    let steward = steward(&core);
    let digest = digest(&core, &steward).await;
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(mine, "kind-p", digest, Namespaces::All, false)
        .unwrap();
    cluster.sent();

    let untrusted = tokio::time::timeout(WAIT, core.agent(mine).list(list("kind-p", "pods", &[])))
        .await
        .expect("answered at once")
        .unwrap_err();
    assert_eq!(untrusted.code, ErrorCode::CredentialsUntrusted);
    assert_eq!(untrusted.message, "sign in to kind-p in Twigo");

    let review = core.review().await;
    core.trust_plugins(vec![review.plugins[0].plugin.digest.clone()])
        .unwrap();
    for focused in [false, true] {
        windows.focus("main", focused);
        let unsigned =
            tokio::time::timeout(WAIT, core.agent(mine).list(list("kind-p", "pods", &[])))
                .await
                .expect("answered at once")
                .unwrap_err();
        assert_eq!(unsigned.code, ErrorCode::CredentialsSignInNeeded);
        assert_eq!(unsigned.message, "sign in to kind-p in Twigo");
    }
    assert_eq!(cluster.runs(), 0, "no plugin ran");
    assert!(cluster.sent().is_empty());
}
