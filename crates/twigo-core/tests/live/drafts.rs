//! An agent's `diff` against a kind cluster with kwok: what the server's dry
//! run answers, as the agent reads it, and what a refusal sends, by the API
//! server's own count of the requests it served; and the person's open,
//! preview and apply of the draft, as the window sends them.
//!
//! TWIGO_TEST_KUBECONFIG=… cargo test -p twigo-core --features live --test live drafts:: -- --ignored

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};
use twigo_core::testing::{self, typed};
use twigo_core::{Started, Window, Windows};
use twigo_ipc::mcp::{DiffAction, DiffArgs, DiffOutcome, DiffResult, InvalidField};
use twigo_ipc::{
    ApplyConflict, ApplyPreviewed, ApplyRequest, BlockReason, DraftId, DraftOpened, ErrorCode,
    Execute, IpcError, Namespaces, OperationEvent, PlanRequest, PreviewId,
};
use twigo_policy::{ClientId, Steward};

use crate::bus::apply::{deployment, deployments, merge_patch, pod, post, read, rv, settled};
use crate::bus::{Cluster, WAIT, core, eventually, run};

struct Agent {
    core: Started,
    windows: Windows,
    dir: tempfile::TempDir,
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
            windows,
            dir,
            client,
            context: cluster.context.clone(),
        }
    }

    async fn draft(&self, args: DiffArgs) -> DraftId {
        match self.diff(args).await.unwrap() {
            DiffOutcome::Changed { draft, .. } => draft,
            outcome => panic!("{outcome:?}"),
        }
    }

    async fn opened(&self, id: DraftId) -> DraftOpened {
        self.core.draft_open(id).await.unwrap()
    }

    async fn preview(&self, window: &Window, request: ApplyRequest) -> ApplyPreviewed {
        self.core.apply_preview(window, request).await.unwrap()
    }

    async fn planned(&self, window: &Window, preview: PreviewId) -> twigo_ipc::Plan {
        let request = PlanRequest::Apply {
            space: self.context.clone(),
            preview,
        };
        self.core.command_plan(window, request).await.unwrap()
    }

    async fn applied(&self, window: &Window, preview: PreviewId) {
        let plan = self.planned(window, preview).await;
        let events = run(&self.core, window, &plan, None).await.unwrap();
        assert!(
            matches!(events.last(), Some(OperationEvent::Done { .. })),
            "{events:?}"
        );
    }

    fn proposed(&self) -> Vec<Value> {
        testing::audited(self.dir.path(), "confirmed")
            .into_iter()
            .map(|line| line["proposed"].clone())
            .collect()
    }

    fn named(&self, draft: DraftId, changed: bool) -> Value {
        json!({
            "client": self.client.to_string(),
            "label": "agent",
            "draft": draft.to_string(),
            "changed": changed,
        })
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

fn through_yaml(object: &Value) -> Value {
    serde_saphyr::from_str(&serde_saphyr::to_string(object).unwrap()).unwrap()
}

fn ready(answer: ApplyPreviewed) -> PreviewId {
    match answer {
        ApplyPreviewed::Ready { id, .. } => id,
        answer => panic!("{answer:?}"),
    }
}

fn recreate(answer: ApplyPreviewed) -> PreviewId {
    match answer {
        ApplyPreviewed::Immutable {
            recreate: Some(recreate),
            ..
        } => recreate,
        answer => panic!("{answer:?}"),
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

/// The requests of `resource` that the API server served, by verb and the
/// `dryRun` each carried, which `apiserver_request_total` counts once each
/// one's route function returns ([`InstrumentRouteFunc`]), or a custom
/// resource's handler ([`InstrumentHandlerFunc`]), a server-side apply as
/// `APPLY` ([`CleanVerb`]), a create as `POST` ([`CanonicalVerb`]), and a dry
/// run with `dry_run="All"` ([`cleanDryRun`]). A `DELETE` of a namespace's
/// collection ([`CleanScope`]) is left out: the namespace controller sends
/// one for each namespace another test deletes meanwhile.
///
/// [`InstrumentRouteFunc`]: https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L611-L627
/// [`InstrumentHandlerFunc`]: https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiextensions-apiserver/pkg/apiserver/customresource_handler.go#L361
/// [`CleanVerb`]: https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L712-L728
/// [`CanonicalVerb`]: https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L698-L708
/// [`cleanDryRun`]: https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L783-L797
/// [`CleanScope`]: https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/endpoints/metrics/metrics.go#L661-L674
async fn requests(admin: &kube::Client, resource: &str) -> BTreeMap<(String, String), u64> {
    let request = http::Request::get("/metrics").body(Vec::new()).unwrap();
    let metrics = admin.request_text(request).await.unwrap();
    let resource = format!("resource=\"{resource}\"");
    let label = |line: &str, name: &str| {
        let start = format!("{name}=\"");
        line.split(&*start)
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .to_owned()
    };
    let mut served = BTreeMap::new();
    for line in metrics
        .lines()
        .filter(|line| line.starts_with("apiserver_request_total{") && line.contains(&resource))
        .filter(|line| !(label(line, "verb") == "DELETE" && label(line, "scope") == "namespace"))
    {
        let count = line.rsplit(' ').next().unwrap().parse::<f64>().unwrap() as u64;
        let key = (label(line, "verb"), label(line, "dry_run"));
        *served.entry(key).or_default() += count;
    }
    served
}

/// The requests of PodTemplates that the API server served, by verb; no
/// other live test reads or writes one.
async fn pod_templates(admin: &kube::Client) -> BTreeMap<String, u64> {
    let mut served = BTreeMap::new();
    for ((verb, _), count) in requests(admin, "podtemplates").await {
        *served.entry(verb).or_default() += count;
    }
    served
}

fn more(after: &BTreeMap<String, u64>, before: &BTreeMap<String, u64>, verb: &str) -> u64 {
    after.get(verb).copied().unwrap_or(0) - before.get(verb).copied().unwrap_or(0)
}

fn dry_runs(after: &BTreeMap<String, u64>, before: &BTreeMap<String, u64>) -> u64 {
    ["APPLY", "PATCH", "POST"]
        .into_iter()
        .map(|verb| more(after, before, verb))
        .sum()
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
    let released = agent
        .diff(agent.update(
            "configmaps",
            &namespace,
            "owned",
            json!([
                {"op": "add", "path": "/metadata/labels", "value": {"owner": "helm"}},
                {"op": "replace", "path": "/data/a", "value": "2"},
            ]),
        ))
        .await
        .unwrap_err();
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
    let mut unknown = config_map(&namespace, "unknown", json!({"a": "1"}));
    unknown["datum"] = json!({});
    let undecodable = agent.diff(agent.create(unknown)).await.unwrap_err();
    let twice = json!({
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": {"name": "twice", "namespace": namespace},
        "spec": {"containers": [{"name": "app", "image": "fake:1", "env": [{"name": "A", "value": "1"}, {"name": "A", "value": "2"}]}]},
    });
    let duplicated = agent.diff(agent.create(twice)).await.unwrap_err();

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
    assert_eq!(released.code, ErrorCode::DraftSecret);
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
    assert_eq!(undecodable.code, ErrorCode::ApplyInvalidEdit);
    assert_eq!(duplicated.code, ErrorCode::ApplyInvalidEdit);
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
    eventually(
        "the apply's and the create's dry runs are counted",
        || async { dry_runs(&pod_templates(&cluster.admin).await, &before) == 2 },
    )
    .await;
    let made = pod_templates(&cluster.admin).await;
    assert_eq!(more(&made, &before, "GET"), 1, "{before:?} {made:?}");
    assert_eq!(more(&made, &before, "APPLY"), 1, "{before:?} {made:?}");
    assert_eq!(more(&made, &before, "POST"), 1, "{before:?} {made:?}");
    let before = made;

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

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_grant_of_one_namespace_dry_runs_a_custom_resource_in_it_and_writes_nothing() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("drafts-custom").await;
    let agent = Agent::new(&cluster, Namespaces::Only([namespace.clone()].into())).await;
    let usage = json!({
        "apiVersion": "kwok.x-k8s.io/v1alpha1",
        "kind": "ResourceUsage",
        "metadata": {"name": "made", "namespace": namespace},
        "spec": {"usages": [{"containers": ["app"], "usage": {"cpu": {"value": "1m"}}}]},
    });
    let sent = async || {
        let mut sent = requests(&cluster.admin, "resourceusages").await;
        sent.retain(|(verb, _), _| verb != "LIST" && verb != "WATCH");
        sent
    };
    let before = sent().await;

    let made = made(&changed(
        agent.diff(agent.create(usage.clone())).await,
        &agent,
    ));

    assert_eq!(made["spec"], usage["spec"]);
    assert!(made["metadata"]["uid"].is_string(), "{made}");
    let expected: BTreeMap<_, _> = [("GET", ""), ("APPLY", "All"), ("POST", "All")]
        .into_iter()
        .map(|(verb, dry_run)| ((verb.to_owned(), dry_run.to_owned()), 1))
        .collect();
    let more = |after: &BTreeMap<(String, String), u64>| -> BTreeMap<_, _> {
        after
            .iter()
            .map(|(key, count)| (key.clone(), count - before.get(key).copied().unwrap_or(0)))
            .filter(|(_, count)| *count > 0)
            .collect()
    };
    eventually("the read and the two dry runs are counted", || async {
        more(&sent().await) == expected
    })
    .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(more(&sent().await), expected);
    let missing = cluster
        .admin
        .request_text(
            http::Request::get(format!(
                "/apis/kwok.x-k8s.io/v1alpha1/namespaces/{namespace}/resourceusages/made"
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
async fn the_person_applies_an_agent_s_draft_as_the_window_sends_it_and_the_draft_ends() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("drafts-applied").await;
    let agent = Agent::new(&cluster, Namespaces::All).await;
    let window = agent.windows.open("main");
    let path = format!("{}/web", deployments(&namespace));
    post(&cluster.admin, &deployments(&namespace), &deployment("web")).await;
    settled(&cluster.admin, &path).await;
    let draft = agent
        .draft(agent.update(
            "deployments",
            &namespace,
            "web",
            json!([{"op": "add", "path": "/metadata/annotations/mine", "value": "1"}]),
        ))
        .await;

    let opened = agent.opened(draft).await;
    let edited = through_yaml(&opened.edited);
    let preview = ready(
        agent
            .preview(&window, applying(&opened, edited, draft))
            .await,
    );
    agent.applied(&window, preview).await;

    assert_eq!(opened.space, cluster.context);
    assert_eq!(
        read(&cluster.admin, &path).await["metadata"]["annotations"]["mine"],
        "1"
    );
    assert_eq!(agent.core.draft(draft), None);
    assert_eq!(agent.proposed(), [agent.named(draft, false)]);
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_draft_another_writer_overtook_answers_stale_and_keep_mine_applies_it_over_theirs() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("drafts-stale").await;
    let agent = Agent::new(&cluster, Namespaces::All).await;
    let window = agent.windows.open("main");
    let path = format!("{}/web", deployments(&namespace));
    post(&cluster.admin, &deployments(&namespace), &deployment("web")).await;
    settled(&cluster.admin, &path).await;
    let draft = agent
        .draft(agent.update(
            "deployments",
            &namespace,
            "web",
            json!([{"op": "add", "path": "/metadata/annotations/mine", "value": "1"}]),
        ))
        .await;
    merge_patch(
        &cluster.admin,
        &path,
        &json!({"metadata": {"labels": {"other": "writer"}}}),
        "other",
    )
    .await;
    let current = read(&cluster.admin, &path).await;

    let opened = agent.opened(draft).await;
    let mut edited = opened.edited.clone();
    edited["metadata"]["labels"]["by"] = json!("person");
    let stale = agent
        .preview(&window, applying(&opened, edited.clone(), draft))
        .await;
    let mut keep = applying(&opened, edited, draft);
    keep.opened.as_mut().unwrap().lock = rv(&current);
    let preview = ready(agent.preview(&window, keep).await);
    agent.applied(&window, preview).await;

    assert!(
        matches!(stale, ApplyPreviewed::Stale { keepable: true, .. }),
        "{stale:?}"
    );
    let after = read(&cluster.admin, &path).await;
    assert_eq!(after["metadata"]["annotations"]["mine"], "1");
    assert_eq!(after["metadata"]["labels"]["by"], "person");
    assert_eq!(after["metadata"]["labels"]["other"], "writer");
    assert_eq!(agent.core.draft(draft), None);
    assert_eq!(agent.proposed(), [agent.named(draft, true)]);
    cluster.delete(&namespace).await;
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn the_recreate_of_a_draft_names_it_and_ends_it_once_done_and_a_stopped_one_leaves_it() {
    let cluster = Cluster::connect().await;
    let namespace = cluster.namespace("drafts-recreate").await;
    let agent = Agent::new(&cluster, Namespaces::All).await;
    let window = agent.windows.open("main");
    let pods = format!("/api/v1/namespaces/{namespace}/pods");
    let finalizer = "twigo.test/hold";
    post(&cluster.admin, &pods, &pod("solo", None)).await;
    post(&cluster.admin, &pods, &pod("held", Some(finalizer))).await;
    settled(&cluster.admin, &format!("{pods}/solo")).await;
    settled(&cluster.admin, &format!("{pods}/held")).await;
    let label = json!([{"op": "add", "path": "/metadata/labels", "value": {"tier": "web"}}]);
    let solo = agent
        .draft(agent.update("pods", &namespace, "solo", label.clone()))
        .await;
    let held = agent
        .draft(agent.update("pods", &namespace, "held", label))
        .await;
    let commanded = |opened: &DraftOpened| {
        let mut edited = opened.edited.clone();
        edited["spec"]["containers"][0]["command"] = json!(["sh"]);
        edited
    };

    let opened = agent.opened(solo).await;
    let preview = recreate(
        agent
            .preview(&window, applying(&opened, commanded(&opened), solo))
            .await,
    );
    agent.applied(&window, preview).await;
    let opened = agent.opened(held).await;
    let preview = recreate(
        agent
            .preview(&window, applying(&opened, commanded(&opened), held))
            .await,
    );
    let plan = agent.planned(&window, preview).await;
    let (send, mut events) = tokio::sync::mpsc::unbounded_channel();
    let execute = Execute {
        plan: plan.id,
        typed: None,
    };
    agent
        .core
        .command_execute(&window, execute, move |event| send.send(event).is_ok())
        .await
        .unwrap();
    let stopped = tokio::time::timeout(WAIT, async {
        loop {
            match events.recv().await.unwrap() {
                OperationEvent::Running { text } if text.starts_with("Waiting") => {
                    agent.core.command_cancel(&window, plan.id);
                }
                OperationEvent::Running { .. } => {}
                ended => return ended,
            }
        }
    })
    .await
    .unwrap();

    let recreated = read(&cluster.admin, &format!("{pods}/solo")).await;
    assert_eq!(recreated["spec"]["containers"][0]["command"], json!(["sh"]));
    assert_eq!(recreated["metadata"]["labels"]["tier"], "web");
    assert_eq!(agent.core.draft(solo), None);
    assert!(
        matches!(stopped, OperationEvent::Stopped { .. }),
        "{stopped:?}"
    );
    assert!(agent.core.draft(held).is_some());
    assert_eq!(
        agent.proposed(),
        [agent.named(solo, true), agent.named(held, true)]
    );
    merge_patch(
        &cluster.admin,
        &format!("{pods}/held"),
        &json!({"metadata": {"finalizers": null}}),
        "other",
    )
    .await;
    cluster.delete(&namespace).await;
}
