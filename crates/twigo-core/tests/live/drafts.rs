//! An agent's `diff` against a kind cluster with kwok: what the server's dry
//! run answers, as the agent reads it, and what a refusal sends, by the API
//! server's own count of the requests it served.
//!
//! TWIGO_TEST_KUBECONFIG=… cargo test -p twigo-core --features live --test live drafts:: -- --ignored

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};
use twigo_core::testing::{self, typed};
use twigo_core::{Started, Windows};
use twigo_ipc::mcp::{DiffAction, DiffArgs, DiffOutcome, DiffResult, InvalidField};
use twigo_ipc::{ApplyConflict, BlockReason, ErrorCode, IpcError, Namespaces};
use twigo_policy::{ClientId, Steward};

use crate::bus::apply::{deployment, deployments, post, settled};
use crate::bus::{Cluster, core, eventually};

struct Agent {
    core: Started,
    _windows: Windows,
    _dir: tempfile::TempDir,
    client: ClientId,
    context: String,
}

impl Agent {
    async fn new(cluster: &Cluster, namespaces: Namespaces) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (core, windows, _) = core(dir.path(), cluster).await;
        let steward = Steward::of(core.policy());
        let digest = testing::digest(&core, &cluster.context).await;
        let client = steward.make_client("agent").unwrap();
        steward
            .give(client, &cluster.context, digest, namespaces, false)
            .unwrap();
        Self {
            core,
            _windows: windows,
            _dir: dir,
            client,
            context: cluster.context.clone(),
        }
    }

    async fn diff(&self, args: DiffArgs) -> Result<DiffOutcome, IpcError> {
        typed::<DiffResult>(self.core.agent(self.client, 1).diff(args).await)
            .map(|result| result.outcome)
    }

    fn create(&self, manifest: Value) -> DiffArgs {
        let Value::Object(manifest) = manifest else {
            unreachable!()
        };
        DiffArgs {
            context: self.context.clone(),
            action: DiffAction::Create,
            manifest: Some(manifest),
            kind: None,
            namespace: None,
            name: None,
            patch: Vec::new(),
        }
    }

    fn update(&self, kind: &str, namespace: &str, name: &str, patch: Value) -> DiffArgs {
        DiffArgs {
            context: self.context.clone(),
            action: DiffAction::Update,
            manifest: None,
            kind: Some(kind.to_owned()),
            namespace: Some(namespace.to_owned()),
            name: Some(name.to_owned()),
            patch: serde_json::from_value(patch).unwrap(),
        }
    }
}

fn changed(outcome: Result<DiffOutcome, IpcError>, agent: &Agent) -> Value {
    let DiffOutcome::Changed { changes, draft, .. } = outcome.unwrap() else {
        panic!("a change the server takes");
    };
    assert!(agent.core.draft(draft).is_some());
    serde_json::to_value(changes).unwrap()
}

fn made(changes: &Value) -> Value {
    let mut made = json!({});
    let changes: json_patch::Patch = serde_json::from_value(changes.clone()).unwrap();
    json_patch::patch(&mut made, &changes).unwrap();
    made
}

fn config_map(namespace: &str, name: &str, data: Value) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "ConfigMap",
        "metadata": {"name": name, "namespace": namespace},
        "data": data,
    })
}

fn pod_template(namespace: &str, name: &str) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "PodTemplate",
        "metadata": {"name": name, "namespace": namespace},
        "template": {"spec": {"containers": [{"name": "app", "image": "fake:1"}]}},
    })
}

/// The requests of PodTemplates that the API server served, by verb, which
/// `apiserver_request_total` counts once each one's route function returns
/// ([`InstrumentRouteFunc`]), a server-side apply as `APPLY` ([`CleanVerb`]);
/// no other live test reads or writes one.
///
/// [`InstrumentRouteFunc`]: https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L611-L627
/// [`CleanVerb`]: https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L712-L728
async fn pod_templates(admin: &kube::Client) -> BTreeMap<String, u64> {
    let request = http::Request::get("/metrics").body(Vec::new()).unwrap();
    let metrics = admin.request_text(request).await.unwrap();
    let mut served = BTreeMap::new();
    for line in metrics.lines().filter(|line| {
        line.starts_with("apiserver_request_total{") && line.contains("resource=\"podtemplates\"")
    }) {
        let verb = line
            .split("verb=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        let count = line.rsplit(' ').next().unwrap().parse::<f64>().unwrap() as u64;
        *served.entry(verb.to_owned()).or_default() += count;
    }
    served
}

fn more(after: &BTreeMap<String, u64>, before: &BTreeMap<String, u64>, verb: &str) -> u64 {
    after.get(verb).copied().unwrap_or(0) - before.get(verb).copied().unwrap_or(0)
}

fn dry_runs(after: &BTreeMap<String, u64>, before: &BTreeMap<String, u64>) -> u64 {
    more(after, before, "APPLY") + more(after, before, "PATCH")
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_create_and_an_update_answer_the_server_s_changes_with_its_defaults_and_change_nothing() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("drafts-changed").await;
    let agent = Agent::new(&cluster, Namespaces::All).await;
    post(
        &cluster.admin,
        &format!("/api/v1/namespaces/{namespace}/configmaps"),
        &config_map(&namespace, "kept", json!({"a": "1"})),
    )
    .await;
    post(&cluster.admin, &deployments(&namespace), &deployment("api")).await;
    settled(&cluster.admin, &format!("{}/api", deployments(&namespace))).await;

    let settings = made(&changed(
        agent
            .diff(agent.create(config_map(&namespace, "settings", json!({"k": "v"}))))
            .await,
        &agent,
    ));
    let mut web = deployment("web");
    web["metadata"]["namespace"] = json!(namespace);
    let web = made(&changed(agent.diff(agent.create(web)).await, &agent));
    let kept = changed(
        agent
            .diff(agent.update(
                "configmaps",
                &namespace,
                "kept",
                json!([{"op": "add", "path": "/data/b", "value": "2"}]),
            ))
            .await,
        &agent,
    );
    let api = changed(
        agent
            .diff(agent.update(
                "deployments",
                &namespace,
                "api",
                json!([{"op": "add", "path": "/metadata/labels", "value": {"tier": "api"}}]),
            ))
            .await,
        &agent,
    );

    assert_eq!(settings["data"], json!({"k": "v"}));
    assert!(settings["metadata"]["uid"].is_string(), "{settings}");
    assert_eq!(web["spec"]["progressDeadlineSeconds"], 600);
    assert_eq!(web["spec"]["revisionHistoryLimit"], 10);
    assert_eq!(
        kept,
        json!([{"op": "add", "path": "/data/b", "value": "2"}])
    );
    assert_eq!(
        api,
        json!([{"op": "add", "path": "/metadata/labels", "value": {"tier": "api"}}])
    );
    let missing = cluster
        .admin
        .request_text(
            http::Request::get(format!(
                "/api/v1/namespaces/{namespace}/configmaps/settings"
            ))
            .body(Vec::new())
            .unwrap(),
        )
        .await;
    assert!(matches!(missing, Err(kube::Error::Api(status)) if status.code == 404));
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn the_server_s_refusals_answer_as_the_agent_reads_them() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("drafts-refused").await;
    let agent = Agent::new(&cluster, Namespaces::All).await;
    let config_maps = format!("/api/v1/namespaces/{namespace}/configmaps");
    post(
        &cluster.admin,
        &config_maps,
        &config_map(&namespace, "owned", json!({"a": "1"})),
    )
    .await;
    let mut frozen = config_map(&namespace, "frozen", json!({"a": "1"}));
    frozen["immutable"] = json!(true);
    post(&cluster.admin, &config_maps, &frozen).await;
    post(&cluster.admin, &deployments(&namespace), &deployment("web")).await;
    settled(&cluster.admin, &format!("{}/web", deployments(&namespace))).await;

    let unchanged = agent
        .diff(agent.update(
            "configmaps",
            &namespace,
            "owned",
            json!([{"op": "replace", "path": "/data/a", "value": "1"}]),
        ))
        .await
        .unwrap();
    let conflicts = agent
        .diff(agent.update(
            "configmaps",
            &namespace,
            "owned",
            json!([{"op": "replace", "path": "/data/a", "value": "2"}]),
        ))
        .await
        .unwrap();
    let invalid = agent
        .diff(agent.update(
            "deployments",
            &namespace,
            "web",
            json!([{"op": "add", "path": "/spec/template/spec/containers/-", "value": {"name": "sidecar", "image": "fake:1", "imagePullPolicy": "Sometimes"}}]),
        ))
        .await
        .unwrap();
    let immutable = agent
        .diff(agent.update(
            "configmaps",
            &namespace,
            "frozen",
            json!([{"op": "add", "path": "/data/b", "value": "2"}]),
        ))
        .await
        .unwrap();

    assert_eq!(
        unchanged,
        DiffOutcome::Unchanged {
            ignored: Vec::new()
        }
    );
    let DiffOutcome::Conflicts { conflicts, draft } = conflicts else {
        panic!("{conflicts:?}");
    };
    assert_eq!(
        conflicts,
        [ApplyConflict {
            path: ".data.a".to_owned(),
            manager: "other".to_owned(),
        }]
    );
    assert!(agent.core.draft(draft).is_some());
    assert_eq!(
        invalid,
        DiffOutcome::Invalid {
            causes: vec![InvalidField {
                path: "spec.template.spec.containers[1].imagePullPolicy".to_owned(),
                cause: "FieldValueNotSupported".to_owned(),
            }]
        }
    );
    assert_eq!(
        immutable,
        DiffOutcome::Immutable {
            paths: vec!["data".to_owned()]
        }
    );
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_refused_diff_sends_the_server_no_dry_run_and_outside_the_grant_nothing() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("drafts-sent").await;
    let agent = Agent::new(&cluster, Namespaces::Only([namespace.clone()].into())).await;
    let mut masked = pod_template(&namespace, "masked");
    masked["metadata"]["annotations"] = json!({"kapp.k14s.io/original": "{}"});
    post(
        &cluster.admin,
        &format!("/api/v1/namespaces/{namespace}/podtemplates"),
        &masked,
    )
    .await;
    let before = pod_templates(&cluster.admin).await;
    changed(
        agent
            .diff(agent.create(pod_template(&namespace, "made")))
            .await,
        &agent,
    );
    eventually("the dry run is counted", || async {
        dry_runs(&pod_templates(&cluster.admin).await, &before) == 1
    })
    .await;
    let before = pod_templates(&cluster.admin).await;

    let outside = agent
        .diff(agent.create(pod_template("default", "outside")))
        .await
        .unwrap_err();
    let masked = agent
        .diff(agent.update(
            "podtemplates",
            &namespace,
            "masked",
            json!([{"op": "copy", "from": "/metadata/annotations/kapp.k14s.io~1original", "path": "/metadata/labels"}]),
        ))
        .await
        .unwrap_err();
    let secret = agent
        .diff(agent.create(json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {"name": "s", "namespace": namespace},
        })))
        .await
        .unwrap_err();

    assert_eq!(outside.code, ErrorCode::PolicyBlocked);
    assert_eq!(outside.blocked.unwrap().reason, BlockReason::NoGrant);
    assert_eq!(masked.code, ErrorCode::DraftMasked);
    assert_eq!(secret.code, ErrorCode::DraftSecret);
    eventually("the update's read is counted", || async {
        more(&pod_templates(&cluster.admin).await, &before, "GET") == 1
    })
    .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after = pod_templates(&cluster.admin).await;
    assert_eq!(more(&after, &before, "GET"), 1, "{before:?} {after:?}");
    assert_eq!(dry_runs(&after, &before), 0, "{before:?} {after:?}");
    cluster.delete(&namespace).await;
}
