//! The command bus against a kind cluster with kwok: each friction a plan
//! names, each action seen in its object afterwards, and the kubectl or helm
//! line of each plan, run here, doing what the plan does.
//!
//! TWIGO_TEST_KUBECONFIG=… cargo test -p twigo-core --features live --test live bus:: -- --ignored

mod actions;
pub(crate) mod apply;
mod debug;
mod deletes;
mod extension;
mod helm;
mod rollback;
mod shell;
mod streams;

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use k8s_openapi::api::authorization::v1::{
    ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
};
use k8s_openapi::api::core::v1::{ConfigMap, Namespace, ServiceAccount};
use k8s_openapi::api::rbac::v1::{ClusterRole, PolicyRule, Role, RoleBinding};
use kube::api::{DeleteParams, PostParams};
use kube::config::{AuthInfo, KubeConfigOptions, Kubeconfig, NamedAuthInfo};
use kube::{Api, Config};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use twigo_core::testing::TestCore;
use twigo_core::{Core, Started, Window, Windows};
use twigo_env::{ShellEnv, Status};
use twigo_ipc::{
    Environment, Execute, Friction, Gvr, IpcError, OperationEvent, Plan, PlanRequest, ResourceRef,
};
use twigo_kube::testing::unique;

pub const WAIT: Duration = Duration::from_secs(60);

/// The test cluster: its context and an admin client.
pub struct Cluster {
    pub path: PathBuf,
    pub context: String,
    pub admin: kube::Client,
}

impl Cluster {
    pub async fn connect() -> Self {
        let twigo_kube::testing::Cluster {
            path,
            context,
            config,
            ..
        } = twigo_kube::testing::cluster().await;
        Cluster {
            path,
            context,
            admin: kube::Client::try_from(config).unwrap(),
        }
    }

    pub async fn namespace(&self, prefix: &str) -> String {
        let namespace = format!("core-bus-{prefix}-{}", unique());
        Api::<Namespace>::all(self.admin.clone())
            .create(
                &PostParams::default(),
                &serde_json::from_value(json!({ "metadata": { "name": namespace } })).unwrap(),
            )
            .await
            .unwrap();
        namespace
    }

    pub async fn delete(&self, namespace: &str) {
        let deleted = Api::<Namespace>::all(self.admin.clone())
            .delete(namespace, &DeleteParams::default())
            .await;
        if let Err(kube::Error::Api(status)) = &deleted
            && status.code == 404
        {
            return;
        }
        deleted.unwrap();
    }

    pub async fn config_map(&self, namespace: &str, name: &str) -> String {
        Api::<ConfigMap>::namespaced(self.admin.clone(), namespace)
            .create(
                &PostParams::default(),
                &serde_json::from_value(json!({ "metadata": { "name": name } })).unwrap(),
            )
            .await
            .unwrap()
            .metadata
            .uid
            .unwrap()
    }

    /// The uid of the object `name` of `api`, none once it is gone.
    pub async fn uid<K>(api: &Api<K>, name: &str) -> Option<String>
    where
        K: kube::Resource + Clone + serde::de::DeserializeOwned + std::fmt::Debug,
    {
        api.get_opt(name)
            .await
            .unwrap()
            .and_then(|object| object.meta().uid.clone())
    }
}

/// A core that reads only a copy of the test's kubeconfig, which a test may
/// rewrite, with a space for its context.
pub async fn core(dir: &Path, cluster: &Cluster) -> (Started, Windows, PathBuf) {
    let kubeconfig = dir.join("config");
    std::fs::copy(&cluster.path, &kubeconfig).unwrap();
    let (core, windows) = core_over(dir, &kubeconfig, &cluster.context).await;
    (core, windows, kubeconfig)
}

pub async fn core_over(dir: &Path, kubeconfig: &Path, context: &str) -> (Started, Windows) {
    let (core, windows) = TestCore::new(dir).core();
    core.state().open_space(context);
    let (_status, followed) = watch::channel(Status::Resolved(Arc::new(ShellEnv::from_iter(
        std::iter::empty::<(OsString, OsString)>(),
    ))));
    let kubeconfig = kubeconfig.to_owned();
    let core = core.start_for_tests(followed, Some(kubeconfig));
    core.catalog().contexts().await;
    core.policy()
        .set_environment(context, Some(Environment::Local))
        .unwrap();
    (core, windows)
}

pub async fn eventually<F, Done>(what: &str, mut check: F)
where
    F: FnMut() -> Done,
    Done: std::future::Future<Output = bool>,
{
    let waited = tokio::time::timeout(WAIT, async {
        while !check().await {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    });
    assert!(waited.await.is_ok(), "{what} within 60 s");
}

pub fn reference(
    group: &str,
    version: &str,
    resource: &str,
    namespace: Option<&str>,
    name: &str,
) -> ResourceRef {
    ResourceRef {
        gvr: Gvr {
            group: group.to_owned(),
            version: version.to_owned(),
            resource: resource.to_owned(),
        },
        namespaced: namespace.is_some(),
        namespace: namespace.map(str::to_owned),
        name: name.to_owned(),
    }
}

pub async fn plan(core: &Core, window: &Window, request: PlanRequest) -> Result<Plan, IpcError> {
    core.command_plan(window, request).await
}

pub fn target(resource: &str, namespace: Option<&str>, name: &str) -> ResourceRef {
    reference("", "v1", resource, namespace, name)
}

pub async fn plan_delete(
    core: &Core,
    window: &Window,
    cluster: &Cluster,
    target: ResourceRef,
) -> Result<Plan, IpcError> {
    let request = PlanRequest::Delete {
        space: cluster.context.clone(),
        targets: vec![target],
    };
    core.command_plan(window, request).await
}

/// Runs a plan and gathers its events until the last.
pub async fn run(
    core: &Core,
    window: &Window,
    plan: &Plan,
    typed: Option<&str>,
) -> Result<Vec<OperationEvent>, IpcError> {
    let (sender, mut events) = mpsc::unbounded_channel();
    core.command_execute(
        window,
        Execute {
            plan: plan.id,
            typed: typed.map(str::to_owned),
        },
        move |event| sender.send(event).is_ok(),
    )
    .await?;
    let mut told = Vec::new();
    tokio::time::timeout(WAIT, async {
        while let Some(event) = events.recv().await {
            let last = !matches!(event, OperationEvent::Running { .. });
            told.push(event);
            if last {
                return;
            }
        }
    })
    .await
    .expect("the run ends within 60 s");
    Ok(told)
}

pub async fn protect(
    core: &Core,
    window: &Window,
    request: PlanRequest,
) -> Result<Vec<OperationEvent>, IpcError> {
    let plan = plan(core, window, request).await?;
    let typed = match &plan.friction {
        Friction::Typed { text } => Some(text.clone()),
        _ => None,
    };
    run(core, window, &plan, typed.as_deref()).await
}

/// The plan's command line, which every plan of a command to the cluster
/// has.
pub fn line(plan: &Plan) -> &str {
    plan.command_line
        .as_deref()
        .expect("a plan of a command to the cluster has its command line")
}

/// The plan's kubectl line, run by a shell over `kubeconfig` only.
pub fn kubectl(plan: &Plan, kubeconfig: &Path) -> String {
    kubectl_fed(plan, kubeconfig, "")
}

pub fn kubectl_fed(plan: &Plan, kubeconfig: &Path, input: &str) -> String {
    fed_in("sh", plan, kubeconfig, input)
}

/// [`kubectl_fed`] in `shell`.
pub fn fed_in(shell: &str, plan: &Plan, kubeconfig: &Path, input: &str) -> String {
    let mut child = Command::new(shell)
        .arg("-c")
        .arg(line(plan))
        .env("KUBECONFIG", kubeconfig)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("kubectl runs");
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(input.as_bytes())
        .expect("its input is written");
    let output = child.wait_with_output().expect("kubectl ends");
    assert!(
        output.status.success(),
        "{}: {}",
        line(plan),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

pub fn audit(dir: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(dir.join("audit.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

pub async fn create<K>(api: &Api<K>, value: Value) -> K
where
    K: kube::Resource + Clone + serde::Serialize + serde::de::DeserializeOwned + std::fmt::Debug,
{
    api.create(
        &PostParams::default(),
        &serde_json::from_value(value).unwrap(),
    )
    .await
    .unwrap()
}

/// A review of the first resource `role` grants, and a panic where it grants
/// none: the account answers as it does without the binding, so nothing tells
/// that the binding is seen.
async fn granted(cluster: &Cluster, namespace: Option<&str>, role: &Value) -> ResourceAttributes {
    let name = role["name"].as_str().expect("the role's name");
    let rules = match role["kind"].as_str() {
        Some("Role") => {
            Api::<Role>::namespaced(
                cluster.admin.clone(),
                namespace.expect("a Role's namespace"),
            )
            .get(name)
            .await
            .unwrap()
            .rules
        }
        Some("ClusterRole") => {
            Api::<ClusterRole>::all(cluster.admin.clone())
                .get(name)
                .await
                .unwrap()
                .rules
        }
        kind => panic!("a binding to {kind:?} {name}"),
    };
    let rule = rules.into_iter().flatten().find_map(
        |PolicyRule {
             api_groups,
             resources,
             resource_names,
             verbs,
             ..
         }| {
            let resource = resources?.into_iter().next()?;
            let (resource, subresource) = match resource.split_once('/') {
                Some((resource, subresource)) => {
                    (resource.to_owned(), Some(subresource.to_owned()))
                }
                None => (resource, None),
            };
            Some(ResourceAttributes {
                namespace: namespace.map(str::to_owned),
                verb: verbs.into_iter().next(),
                group: api_groups?.into_iter().next(),
                resource: Some(resource),
                subresource,
                name: resource_names.and_then(|names| names.into_iter().next()),
                ..ResourceAttributes::default()
            })
        },
    );
    rule.unwrap_or_else(|| panic!("the role {name} grants no resource a review can ask for"))
}

/// Returns once the API server allows `account` what `role` grants: until its
/// RBAC has seen the binding, the test's first request would be refused.
pub async fn bound(
    cluster: &Cluster,
    namespace: Option<&str>,
    role: &Value,
    account: kube::Client,
) {
    let asked = granted(cluster, namespace, role).await;
    let reviews = Api::<SelfSubjectAccessReview>::all(account);
    eventually("the API server's RBAC has seen the binding", || async {
        let review = SelfSubjectAccessReview {
            spec: SelfSubjectAccessReviewSpec {
                resource_attributes: Some(asked.clone()),
                non_resource_attributes: None,
            },
            ..SelfSubjectAccessReview::default()
        };
        let answered = reviews
            .create(&PostParams::default(), &review)
            .await
            .unwrap();
        answered.status.is_some_and(|status| status.allowed)
    })
    .await;
}

/// A core signed in as a new ServiceAccount bound to `role`, started once
/// `bound` says the binding is seen.
pub async fn as_account(
    cluster: &Cluster,
    namespace: &str,
    name: &str,
    role: Value,
) -> (tempfile::TempDir, Started, Windows, String) {
    let accounts = Api::<ServiceAccount>::namespaced(cluster.admin.clone(), namespace);
    create(&accounts, json!({ "metadata": { "name": name } })).await;
    let mut role_ref = role;
    role_ref["apiGroup"] = json!("rbac.authorization.k8s.io");
    create(
        &Api::<RoleBinding>::namespaced(cluster.admin.clone(), namespace),
        json!({
            "metadata": { "name": name },
            "roleRef": role_ref,
            "subjects": [{ "kind": "ServiceAccount", "name": name, "namespace": namespace }],
        }),
    )
    .await;
    let token = accounts
        .create_token_request(
            name,
            &PostParams::default(),
            &serde_json::from_value(json!({ "spec": { "expirationSeconds": 600 } })).unwrap(),
        )
        .await
        .unwrap()
        .status
        .and_then(|status| status.token)
        .expect("a token for the ServiceAccount");
    let mut kubeconfig = Kubeconfig::read_from(&cluster.path).unwrap();
    let context = format!("{}-{name}", cluster.context);
    let mut named = kubeconfig
        .contexts
        .iter()
        .find(|named| named.name == cluster.context)
        .unwrap()
        .clone();
    named.name = context.clone();
    if let Some(entry) = named.context.as_mut() {
        entry.user = Some(name.to_owned());
    }
    kubeconfig.contexts = vec![named];
    kubeconfig.auth_infos = vec![NamedAuthInfo {
        name: name.to_owned(),
        auth_info: Some(AuthInfo {
            token: Some(token.into()),
            ..AuthInfo::default()
        }),
        ..NamedAuthInfo::default()
    }];
    kubeconfig.current_context = Some(context.clone());
    let config = Config::from_custom_kubeconfig(kubeconfig.clone(), &KubeConfigOptions::default())
        .await
        .unwrap();
    bound(
        cluster,
        Some(namespace),
        &role_ref,
        kube::Client::try_from(config).unwrap(),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config");
    std::fs::write(&path, serde_json::to_string(&kubeconfig).unwrap()).unwrap();
    let (core, windows) = core_over(dir.path(), &path, &context).await;
    (dir, core, windows, context)
}
