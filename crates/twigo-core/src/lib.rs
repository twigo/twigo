//! App services: the catalog, spaces, the state store, each context's
//! clients, and the policy proxy with its approval broker, which the Tauri
//! app turns into commands.

#![cfg_attr(test, allow(clippy::disallowed_methods))]

mod actions;
mod agent;
mod agents;
mod approvals;
mod attention;
mod auth;
mod bus;
#[cfg(feature = "test-util")]
pub mod catalog;
#[cfg(not(feature = "test-util"))]
mod catalog;
mod connections;
mod delete;
mod drafts;
mod errors;
mod extensions;
mod follow;
mod forward;
mod grants;
mod helm;
mod kept;
mod kuberc;
mod last_line;
pub mod objects;
mod opening;
mod owned;
mod proxy;
pub mod report;
mod served;
mod settings;
mod shell_environment;
mod state;
mod terminal;
#[cfg(feature = "test-util")]
pub mod testing;
mod trouble;
mod trust;
mod usage;
mod windows;

use std::collections::HashSet;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use jiff::Timestamp;
use tokio::sync::watch;
use twigo_cache::batcher::{Batcher, Extended, Lent};
use twigo_cache::discovery::{Followed, Followers};
use twigo_cache::hub::{Connect, ConnectError, Hub, Query, RowFormat, Through};
use twigo_cache::metrics::{Kind, Opening, Poller};
use twigo_cache::once;
use twigo_cache::request::Selectors;
use twigo_cache::totals;
use twigo_cache::view::Spec;
use twigo_env::{Environment, ShellEnv, Status};
use twigo_ipc::{
    AccessQuery, ActionForm, ActionRequest, AgentEvent, AnswerApproval, ApplyPreviewed,
    ApplyRequest, ApprovalEvent, Attention, AttentionBatch, ClusterVersion, CompareRevisions,
    CompareWorkloadRevisions, ComparedRevisions, ComparedTemplates, CountKinds, DebugContainers,
    ErrorCode, Execute, FirstRows, Gvr, History, IpcError, KindCount, ListBatch, ListQuery,
    ListedRows, LogBatch, ObjectBatch, OpenLogs, OpenObject, OpenRelease, OperationEvent, Plan,
    PlanId, PlanRequest, ReleaseBatch, ReleaseListQuery, RollbackPreviewed, RollbackRequest,
    SchemaQuery, ShellContainers, ShellPod, SpaceScope, SubscriptionId, ViewState, WorkloadRef,
};
use twigo_keyboard::LayoutWatch;
use twigo_kinds::Resource;
use twigo_kube::client::{Actor, Clients, ProxyEnv};
use twigo_kube::credentials::{
    Exec, ExecError, OidcError, Provider, Registry, RunError, Source, Timeouts,
};
use twigo_kube::discovery::Cache;
use twigo_kube::errors::Class;
use twigo_kube::kubeconfig;
use twigo_kube::openapi;
use twigo_netmon::Event;
use twigo_panic::{Fatal, Reporter, Reports, Supervisor};
use twigo_policy::{Audit, Change, Grants, Policy, Protection};
use twigo_sessions::logs::Session;

use actions::undo::Undos;
pub use agent::Agent;
use agents::Agents;
use approvals::Approvals;
use bus::{Bus, ContextClients};
use catalog::Catalog;
use connections::Connections;
pub use drafts::Kept;
use extensions::UserExtensions;
use forward::Forwards;
use objects::{Opened, Target};
use proxy::Proxy;
#[cfg(feature = "test-util")]
pub use proxy::ProxyProcess;
use settings::UserFiles;
pub use settings::config_dir;
use state::{Registered, State};
use trouble::Pool;
use trust::Trust;
pub use twigo_policy::{ClientId, PolicyFile};
use windows::{Follows, Pages};
pub use windows::{Window, Windows};

/// The features that keep state in `state.json`, whose keys `state_set` refuses.
const SECTIONS: &[Registered] = &[
    Registered::of::<forward::SavedForwards>(),
    Registered::of::<forward::LastForward>(),
];

pub struct Core {
    /// For the runs the bus spawns, which outlive a call.
    this: Weak<Core>,
    state: State,
    /// The person's settings files.
    user_files: Arc<UserFiles>,
    /// The extensions of the person's folder.
    extensions: Arc<UserExtensions>,
    catalog: Catalog,
    connections: Connections,
    trust: Trust,
    hub: Hub,
    followers: Followers,
    metrics: Poller,
    policy: Arc<Policy>,
    proxy: Arc<Proxy>,
    approvals: Arc<Approvals>,
    /// What the pages hear of the agents.
    agents: Arc<Agents>,
    /// The CPU work of the agents' calls.
    agent_work: agent::Work,
    /// The pages of the webview windows, which own what each opened.
    pages: Pages,
    /// The side bar's counts of each space's failing pods.
    trouble: trouble::Counts,
    attention: Arc<attention::Kept>,
    /// The lines of the containers' ended instances, which the open pods and the attention read
    /// once between them.
    last_lines: Arc<last_line::Cache>,
    forwards: Forwards,
    terminals: terminal::Terminals,
    bus: Arc<Bus>,
    undos: Arc<Undos>,
    openapi: openapi::Cache,
    /// The clusters' discovery as last read, which the discovery followers
    /// and the agents' reads keep.
    discovery: Arc<Cache>,
    credentials: Registry,
    /// The policy of kubectl's kuberc for exec plugins.
    kuberc: kuberc::Kuberc,
    /// Whether a Twigo window has the focus, which a plugin that may ask
    /// the person to sign in waits for.
    focused: watch::Sender<bool>,
    /// The login shell's environment, which [`Core::start`] resolves.
    environment: Environment,
    /// The keyboard layout's watch the app started on its main thread.
    keyboard: Result<LayoutWatch, twigo_keyboard::Error>,
    /// Both None until the login shell's environment is known.
    proxy_env: watch::Sender<Option<ProxyEnv>>,
    shell_env: watch::Sender<Option<Arc<ShellEnv>>>,
    /// What the threads and loops that outlive a call tell the supervisor
    /// [`Core::start`] runs, whose reads wait here until it starts.
    reporter: Reporter,
    reports: Mutex<Option<Reports>>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ClientsError {
    #[error("no source lists the context {0:?}")]
    NoContext(String),
    #[error("the context {0:?}: {1}")]
    Invalid(String, #[source] ExecError),
    #[error("the context {0:?}: {1}")]
    Oidc(String, #[source] OidcError),
    /// Its plugin's command is not on the login shell's `PATH`.
    #[error("the context {0:?}: {1}")]
    Missing(String, #[source] RunError),
    /// kuberc's policy does not let its plugin run.
    #[error("the context {0:?}: {1}")]
    Denied(String, #[source] RunError),
    #[error("Twigo runs {1} for the context {0:?} only once you trust it")]
    Untrusted(String, String),
    #[error("the context {0:?} has no credential plugin")]
    NoPlugin(String),
    #[error("the context {0:?}: {1}")]
    Connect(String, #[source] Box<connections::Error>),
}

impl Core {
    /// The core whose state, trusted plugins, the person's protection, audit
    /// log, processes' kubeconfigs and terminals' directories live in
    /// `data`, the app's data directory, the person's settings files in
    /// `config`, [`config_dir`] in the app, its clusters' discovery in
    /// `cache`, its cache directory, whose admin's policy is the file at
    /// `policy_file`, and whose pages follow the keyboard layout through
    /// `keyboard`; with the only [`Windows`] that opens its pages.
    pub fn new(
        data: &Path,
        config: &Path,
        cache: &Path,
        policy_file: &Path,
        keyboard: Result<LayoutWatch, twigo_keyboard::Error>,
    ) -> (Arc<Self>, Windows) {
        Self::with_hub(
            data,
            config,
            cache,
            policy_file,
            Environment::default(),
            keyboard,
            |core| Hub::new(connect(core)),
        )
    }

    /// A core over the fake's hub, whose context needs no catalog.
    #[cfg(test)]
    pub(crate) fn over(data: &Path, hub: Hub) -> (Arc<Self>, Windows) {
        Self::with_hub(
            data,
            &data.join("settings"),
            &data.join("cache"),
            &data.join("policy.json"),
            Environment::default(),
            testing::no_keyboard(),
            |_| hub,
        )
    }

    /// A core whose login shell's environment is `environment`.
    #[cfg(test)]
    pub(crate) fn with_environment(data: &Path, environment: Environment) -> (Arc<Self>, Windows) {
        Self::with_hub(
            data,
            &data.join("settings"),
            &data.join("cache"),
            &data.join("policy.json"),
            environment,
            testing::no_keyboard(),
            |core| Hub::new(connect(core)),
        )
    }

    fn with_hub(
        data: &Path,
        config: &Path,
        cache: &Path,
        policy_file: &Path,
        environment: Environment,
        keyboard: Result<LayoutWatch, twigo_keyboard::Error>,
        hub: impl FnOnce(Weak<Core>) -> Hub,
    ) -> (Arc<Self>, Windows) {
        let shell_env = watch::Sender::new(None);
        let focused = watch::Sender::new(false);
        let (reporter, reports) = twigo_panic::reports();
        let kuberc = kuberc::Kuberc::new(reporter.clone());
        let state = State::open(data.join("state.json"), SECTIONS);
        state.report_to(reporter.clone());
        let user_files = UserFiles::open(config.to_owned());
        let extensions =
            UserExtensions::open(config.join("extensions"), data.join("extensions.json"));
        let catalog = Catalog::default();
        let (policy, steward) = Policy::new(
            PolicyFile::read(policy_file),
            catalog.metadata(),
            Protection::read(&data.join("protection.json")),
            Grants::read(&data.join("grants.json")),
            Audit::open(&data.join("audit.jsonl")),
        );
        let steward = Arc::new(steward);
        let catalog = catalog
            .audited_by(Arc::clone(&policy))
            .supervised_by(reporter.clone());
        let approvals = Arc::new(Approvals::new(Arc::clone(&steward), catalog.subscribe()));
        let undos = Arc::<Undos>::default();
        let agents = Arc::new(Agents::new(Arc::clone(&policy)));
        let discovery = Arc::new(Cache::new(cache.join("discovery")));
        let last_lines = Arc::<last_line::Cache>::default();
        let core = Arc::new_cyclic(|core| {
            let hub = hub(core.clone());
            let bus = Arc::new(Bus::new(
                steward,
                context_clients(core.clone()),
                Arc::clone(&undos),
                Arc::clone(&agents),
            ));
            Self {
                this: core.clone(),
                forwards: Forwards::new(Arc::clone(&policy), catalog.subscribe(), hub.clone()),
                followers: Followers::new(hub.clone(), Arc::clone(&discovery)),
                metrics: Poller::new(hub.clone()),
                hub,
                policy,
                proxy: Arc::new(Proxy::new(data.join("proxy"))),
                approvals,
                agents,
                agent_work: agent::Work::default(),
                pages: Pages::default(),
                trouble: trouble::Counts::default(),
                attention: Arc::new(attention::Kept::new(Arc::clone(&last_lines))),
                last_lines,
                terminals: terminal::Terminals::new(data.join("terminals")),
                bus,
                undos,
                openapi: openapi::Cache::new(cache.join("openapi")),
                discovery,
                state,
                user_files,
                extensions,
                catalog,
                connections: Connections::default(),
                trust: Trust::open(data.join("trust.json")),
                credentials: Registry::new(
                    shell_env.subscribe(),
                    kuberc.subscribe(),
                    focused.subscribe(),
                    Timeouts::default(),
                ),
                kuberc,
                focused,
                environment,
                keyboard,
                proxy_env: watch::Sender::new(None),
                shell_env,
                reporter,
                reports: Mutex::new(Some(reports)),
            }
        });
        let windows = Windows::new(Arc::clone(&core));
        (core, windows)
    }

    pub(crate) fn set_focused(&self, focused: bool) {
        self.focused.send_replace(focused);
    }

    /// Whether a page has the focus, for the tests of a transport's pages.
    #[cfg(feature = "test-util")]
    pub fn focused(&self) -> bool {
        *self.focused.borrow()
    }

    /// Kills the plugins under way, hangs up every terminal and closes every
    /// forward's port and connections at once, as the app quits: nothing
    /// drops them then. What the state says ran stays.
    pub fn shutdown(&self) {
        self.credentials.shutdown();
        for shell in self.pages.shells() {
            shell.quit();
        }
        self.forwards.shutdown();
    }

    /// What the fatal path does before it asks, since the duty that would
    /// may be the one that died: ends every unlock, then fails each forward
    /// whose mode now refuses it, and where that recheck panics closes every
    /// forward as a quit does. A panic of one step is logged, and the next
    /// goes on.
    pub fn fail_closed(&self) {
        if catch_unwind(AssertUnwindSafe(|| self.policy.end_unlocks())).is_err() {
            tracing::error!("could not end the unlocks, which panicked");
        }
        if catch_unwind(AssertUnwindSafe(|| self.forwards.recheck())).is_ok() {
            return;
        }
        tracing::error!("could not recheck the forwards, which panicked, so every forward stops");
        if catch_unwind(AssertUnwindSafe(|| self.forwards.shutdown())).is_err() {
            tracing::error!("could not stop the forwards, which panicked");
        }
    }

    /// The login shell's proxy variables, once its environment is read.
    async fn login_proxy(&self) -> ProxyEnv {
        self.proxy_env
            .subscribe()
            .wait_for(Option::is_some)
            .await
            .expect("the core outlives its subscribers")
            .clone()
            .expect("waited for")
    }

    /// The context's clients, once the catalog and the login shell's
    /// environment are known. When this call builds them, the context's
    /// forwards are told that their space connected.
    async fn clients(&self, context: &str) -> Result<Arc<Clients>, ClientsError> {
        let contexts = self.catalog.contexts().await;
        let Some(found) = contexts.find(context) else {
            return Err(ClientsError::NoContext(context.to_owned()));
        };
        let provider = self.provider(found).await?;
        let env = self.login_proxy().await;
        let (clients, built) = self
            .connections
            .clients(
                found,
                &env,
                provider,
                // Of what the clients are built from, not of the catalog as
                // it may be by now.
                self.policy
                    .gate_for(context, Actor::Ui, found.fingerprint.into()),
            )
            .await
            .map_err(|error| ClientsError::Connect(context.to_owned(), Box::new(error)))?;
        if built {
            self.forwards.connected(context);
        }
        Ok(clients)
    }

    /// The login shell's environment, once it is known.
    async fn shell(&self) -> Arc<ShellEnv> {
        self.shell_env
            .subscribe()
            .wait_for(Option::is_some)
            .await
            .expect("the core outlives its subscribers")
            .clone()
            .expect("waited for")
    }

    /// Where the context's credential comes from when Twigo gets it: its
    /// exec plugin, once the person trusts it, or its oidc provider.
    async fn provider(
        &self,
        context: &kubeconfig::Context,
    ) -> Result<Option<Provider>, ClientsError> {
        if let Some(oidc) = context.entries.oidc() {
            let oidc = oidc.map_err(|error| ClientsError::Oidc(context.name.clone(), error))?;
            return Ok(Some(Provider::Oidc(self.credentials.oidc(
                oidc.origin,
                &oidc.user,
                oidc.entry,
            ))));
        }
        Ok(self.plugin(context).await?.map(Provider::Exec))
    }

    /// The context's exec plugin, once kuberc's policy lets it run, its
    /// command is found on the login shell's `PATH` and the person trusts
    /// it.
    async fn plugin(
        &self,
        context: &kubeconfig::Context,
    ) -> Result<Option<Arc<Source>>, ClientsError> {
        let exec = context
            .entries
            .exec()
            .map_err(|error| ClientsError::Invalid(context.name.clone(), error))?;
        let Some(exec) = exec else {
            return Ok(None);
        };
        let shell = self.shell().await;
        let plugin =
            exec.check(&*self.kuberc.policy().await, &shell)
                .map_err(|error| match error {
                    RunError::Denied(_) => ClientsError::Denied(context.name.clone(), error),
                    _ => ClientsError::Missing(context.name.clone(), error),
                })?;
        if !self.trust.current().trusts(&plugin.trust_digest()) {
            return Err(ClientsError::Untrusted(
                context.name.clone(),
                exec.command().to_owned(),
            ));
        }
        Ok(Some(self.credentials.source(plugin)))
    }

    async fn trusted_plugin(&self, context: &str) -> Result<Arc<Source>, ClientsError> {
        let contexts = self.catalog.contexts().await;
        let found = contexts
            .find(context)
            .ok_or_else(|| ClientsError::NoContext(context.to_owned()))?;
        self.plugin(found)
            .await?
            .ok_or_else(|| ClientsError::NoPlugin(context.to_owned()))
    }

    /// Runs the context's plugin now: how the person signs in. Once the run
    /// this starts gets a credential, the forwards of each context whose
    /// plugin it is that failed for their credential prove once; a run that
    /// a request started, which follows a 401, does not.
    pub async fn sign_in(&self, context: &str) -> Result<(), IpcError> {
        let plugin = self
            .trusted_plugin(context)
            .await
            .map_err(|e| IpcError::from(&e))?;
        if let Some(run) = plugin.sign_in() {
            let core = self.this.clone();
            #[expect(
                clippy::disallowed_methods,
                reason = "left to tokio (ARCHITECTURE 2.1): a panic leaves the forwards that failed for their credential unproven after this sign-in; only the log shows it"
            )]
            tokio::spawn(async move {
                if run.await.is_ok()
                    && let Some(core) = core.upgrade()
                {
                    core.signed_in(plugin.plugin().exec()).await;
                }
            });
        }
        Ok(())
    }

    /// Tells the forwards of every context whose plugin is `exec` that a
    /// sign-in got a credential.
    async fn signed_in(&self, exec: &Exec) {
        let contexts: Vec<String> = self
            .catalog
            .contexts()
            .await
            .iter()
            .filter(|context| {
                context
                    .entries
                    .exec()
                    .is_ok_and(|found| found.as_ref() == Some(exec))
            })
            .map(|context| context.name.clone())
            .collect();
        self.forwards.signed_in(&contexts).await;
    }

    /// Ends the run of the context's plugin.
    pub async fn cancel_sign_in(&self, context: &str) -> Result<(), IpcError> {
        let plugin = self
            .trusted_plugin(context)
            .await
            .map_err(|e| IpcError::from(&e))?;
        plugin.cancel();
        Ok(())
    }

    /// Ends the person's unlock of `context` now.
    pub fn relock(&self, context: &str) {
        self.policy.relock(context);
    }

    async fn listed(&self, context: &str) -> Result<(), IpcError> {
        match self.catalog.contexts().await.find(context) {
            Some(_) => Ok(()),
            None => Err(errors::unlisted(context)),
        }
    }

    /// The space of a context the catalog lists, opened if the person has none open: one that
    /// [`Core::space_close`] closed comes back with all it remembers.
    pub async fn space_open(&self, context: &str) -> Result<twigo_ipc::Space, IpcError> {
        self.listed(context).await?;
        Ok(self.opening_spaces(|| self.state.open_space(context)).await)
    }

    /// The spaces the person has open.
    pub fn spaces_list(&self) -> Vec<twigo_ipc::Space> {
        self.state.spaces()
    }

    /// What the webview kept of its state.
    pub fn state_load(&self) -> twigo_ipc::StateSnapshot {
        self.state.snapshot()
    }

    /// Keeps what the webview sets of its state.
    pub fn state_set(&self, entries: Vec<twigo_ipc::StateEntry>) -> Result<(), IpcError> {
        self.state
            .set(entries)
            .map_err(|error| IpcError::from(&error))
    }

    /// Writes the state now, as the app exits or restarts.
    pub fn state_flush(&self) -> std::io::Result<()> {
        self.state.flush()
    }

    /// What a command will do and the friction it asks for (ARCHITECTURE
    /// 5.1, 6.4), refused by the policy before anything is asked.
    pub async fn command_plan(
        &self,
        window: &Window,
        request: PlanRequest,
    ) -> Result<Plan, IpcError> {
        let mut cx = self.bus.plan(window);
        let planned = match request {
            PlanRequest::Delete { space, targets } => {
                actions::delete(self, &mut cx, &space, targets).await?
            }
            PlanRequest::Scale {
                space,
                target,
                replicas,
            } => actions::scale(self, &mut cx, &space, target, replicas).await?,
            PlanRequest::Restart { space, target } => {
                actions::restart(self, &mut cx, &space, target).await?
            }
            PlanRequest::Cordon {
                space,
                node,
                unschedulable,
            } => actions::cordon(self, &mut cx, &space, node, unschedulable).await?,
            PlanRequest::Drain { space, node } => {
                actions::drain(self, &mut cx, &space, node).await?
            }
            PlanRequest::Trigger {
                space,
                namespace,
                name,
            } => actions::trigger(self, &mut cx, &space, namespace, name).await?,
            PlanRequest::Suspend {
                space,
                target,
                suspend,
            } => actions::suspend(self, &mut cx, &space, target, suspend).await?,
            PlanRequest::Undo { space } => actions::undo(self, &mut cx, &space).await?,
            PlanRequest::Reveal { object, key } => actions::reveal(window, object, key)?,
            PlanRequest::RevealHelm {
                release,
                revision,
                part,
            } => actions::reveal_helm(window, release, revision, part)?,
            PlanRequest::Apply { space, preview } => {
                actions::apply(self, &mut cx, space, preview).await?
            }
            PlanRequest::Rollback { space, preview } => {
                actions::rollback::plan(&mut cx, space, preview).await?
            }
            PlanRequest::Extension(request) => actions::extension(self, &mut cx, request).await?,
            PlanRequest::Shell { target, kind } => {
                actions::shell(self, &mut cx, target, kind).await?
            }
            PlanRequest::Debug {
                target,
                image,
                rights,
            } => actions::debug(self, &mut cx, target, image, rights).await?,
            PlanRequest::SetMode { context, mode } => {
                actions::protection(self, context, Change::Mode { mode }).await?
            }
            PlanRequest::SetEnvironment {
                context,
                environment,
            } => actions::protection(self, context, Change::Type { environment }).await?,
            PlanRequest::Unlock { context } => {
                actions::protection(self, context, Change::Unlock).await?
            }
            PlanRequest::McpGrant {
                client,
                context,
                namespaces,
                logs,
            } => actions::grant(self, &mut cx, &client, context, namespaces, logs).await?,
            PlanRequest::StartOver => actions::start_over(self)?,
        };
        self.bus.keep(cx, planned)
    }

    /// Runs a plan once its friction is met, whose events go through `send`.
    /// Async, as the run it spawns needs the runtime: Tauri runs a plain
    /// command on the main thread, outside it.
    pub async fn command_execute(
        &self,
        window: &Window,
        request: Execute,
        send: impl FnMut(OperationEvent) -> bool + Send + 'static,
    ) -> Result<(), IpcError> {
        self.bus.execute(window, request, send)
    }

    /// Builds an edit's apply configuration and dry-runs it (ARCHITECTURE
    /// 6.5), keeping what it prepared for this page; it writes nothing.
    pub async fn apply_preview(
        &self,
        window: &Window,
        request: ApplyRequest,
    ) -> Result<ApplyPreviewed, IpcError> {
        actions::preview(self, window, request).await
    }

    /// Dry-runs the rollback of a workload to one of its revisions, keeping
    /// what it prepared for this page; it writes nothing.
    pub async fn rollback_preview(
        &self,
        window: &Window,
        request: RollbackRequest,
    ) -> Result<RollbackPreviewed, IpcError> {
        actions::rollback::preview(self, window, request).await
    }

    /// What an extension's action asks before it is planned, for the values
    /// given so far.
    pub async fn extension_action_form(
        &self,
        request: ActionRequest,
    ) -> Result<ActionForm, IpcError> {
        actions::form(self, request).await
    }

    /// A workload's revisions, read once, newest first.
    pub async fn revisions_get(&self, request: WorkloadRef) -> Result<History, IpcError> {
        actions::rollback::revisions(self, request).await
    }

    /// Two revisions of a workload, their pod templates as a rollback would
    /// write them.
    pub async fn revisions_compare(
        &self,
        request: CompareWorkloadRevisions,
    ) -> Result<ComparedTemplates, IpcError> {
        actions::rollback::compare(self, request).await
    }

    /// Whether the person may do each check in a space's context, a check
    /// the cluster cannot answer counting as allowed (ARCHITECTURE 5.1).
    pub async fn access_review(&self, query: AccessQuery) -> Result<Vec<bool>, IpcError> {
        let context = self.context(&query.space)?;
        let namespace = query.namespace.as_deref();
        let answers = query
            .checks
            .iter()
            .map(|access| self.hub.may(&context, namespace, access));
        Ok(futures::future::join_all(answers)
            .await
            .into_iter()
            .map(|may| may.unwrap_or(true))
            .collect())
    }

    /// Drops a plan that has not run, or stops one that runs.
    pub fn command_cancel(&self, window: &Window, id: PlanId) {
        self.bus.cancel(window, id);
    }

    /// Asks the context's cluster again at once, for a person who does not wait: whatever waits
    /// out a failure tries now, and how a request of its own ends says whether the cluster takes
    /// them again.
    pub async fn retry(&self, context: &str) -> Result<(), IpcError> {
        self.hub.retry_now(context);
        self.followers.retry_now(context);
        self.cluster_version(context).await.map(drop)
    }

    pub async fn cluster_version(&self, context: &str) -> Result<ClusterVersion, IpcError> {
        let read = |clients: Arc<Clients>| async move {
            let info = clients
                .api
                .apiserver_version()
                .await
                .map_err(|e| twigo_kube::errors::request(&e))?;
            let version = twigo_kube::release::cluster_version(info);
            self.connections
                .note_version(context, &clients, &version.git_version);
            Ok(version)
        };
        self.hub.over(context, read).await?
    }

    /// The JSON Schema of a kind in a space's cluster, from the OpenAPI
    /// document of its group/version (ARCHITECTURE 3.6), which is dropped
    /// once the schema is made.
    pub async fn schema(&self, query: SchemaQuery) -> Result<String, IpcError> {
        let SchemaQuery {
            space,
            group,
            version,
            kind,
        } = query;
        let context = self.context(&space)?;
        let read = |clients: Arc<Clients>| {
            let (group, version, kind) = (group.clone(), version.clone(), kind.clone());
            async move { self.schema_with(&clients, group, version, kind).await }
        };
        self.hub.over(&context, read).await?
    }

    /// The JSON Schema of a kind, read with `clients`, as [`Core::schema`]
    /// makes it.
    async fn schema_with(
        &self,
        clients: &Clients,
        group: String,
        version: String,
        kind: String,
    ) -> Result<String, IpcError> {
        let document = openapi::load(&clients.api, &self.openapi, &group, &version)
            .await
            .map_err(|e| IpcError::from(&e))?;
        let no_kind = format!("the cluster's OpenAPI for {group}/{version} has no kind {kind}");
        let schema =
            twigo_panic::blocking(move || document.json_schema(&group, &version, &kind)).await;
        schema.ok_or_else(|| IpcError::new(ErrorCode::OpenapiNoKind, no_kind))
    }

    /// The context of a space: M1 serves one-context spaces (ARCHITECTURE 4.2).
    fn context(&self, space: &str) -> Result<String, IpcError> {
        self.state
            .spaces()
            .into_iter()
            .find(|candidate| candidate.id == space)
            .and_then(|space| space.contexts.into_iter().next())
            .ok_or_else(|| IpcError::from(&state::Error::NoSpace(space.to_owned())))
    }

    /// The context's discovery, followed once for the webview's watches and for the lists and
    /// objects that read what the context serves, for as long as any of them holds the follower.
    async fn followed(&self, context: &str) -> Arc<Followed> {
        self.followers
            .get(context, self.catalog.fingerprint(context))
            .await
    }

    /// The namespaces of a space's context, as the cluster lists them each
    /// time (ARCHITECTURE 3.2).
    pub async fn namespaces(&self, space: &str) -> Result<Vec<String>, IpcError> {
        let context = self.context(space)?;
        self.hub
            .namespaces(&context)
            .await
            .map_err(namespaces_unavailable)
    }

    /// A list of a space's resource for a page, filtered, sorted and
    /// windowed in Rust (ARCHITECTURE 3.4), whose batches go through `send`
    /// until it says the page is gone.
    pub async fn list_subscribe(
        &self,
        window: &Window,
        query: ListQuery,
        send: impl FnMut(ListBatch) -> bool + Send + 'static,
    ) -> Result<SubscriptionId, IpcError> {
        let context = self.context(&query.space)?;
        let spec = Spec::new(&context, &query)?;
        let extended = self.extended(&query.gvr);
        let metrics = spec
            .metrics()
            .map(|kind| self.metrics_opening(&context, kind));
        let through = Through::of(&query.gvr.group, &query.gvr.resource)
            .or_else(|| spec.is_pods().then_some(Through::Owners));
        let reasons = query.annotated.then(|| {
            attention::reasons(
                self.hub.clone(),
                context.clone(),
                Arc::clone(&self.attention),
            )
        });
        let query = rows_of(context, query);
        let rows = self.hub.rows(query.clone()).await?;
        let lent = Lent {
            metrics,
            join: through.map(|through| self.hub.join(&query, through)),
            reasons,
            extended: Some(extended),
        };
        window.keep(Batcher::spawn("list", rows, spec, lent, send))
    }

    fn extended(&self, gvr: &Gvr) -> Extended {
        Extended {
            set: self.extensions.subscribe(),
            gvr: gvr.clone(),
        }
    }

    /// The first rows of a list, read once ([`once::read`], ARCHITECTURE 3.4).
    pub async fn list_query(&self, request: FirstRows) -> Result<ListedRows, IpcError> {
        let FirstRows { query, rows } = request;
        let context = self.context(&query.space)?;
        let spec = Spec::new(&context, &query)?;
        let told = self.extended(&query.gvr).rule();
        once::read(&self.hub, rows_of(context, query), spec, told, rows).await
    }

    /// How many objects of each kind a scope holds ([`totals::count`]), read
    /// through the context's clients as they take only the credential kept,
    /// since nobody asked for a count that would run a plugin or a sign-in.
    pub async fn kinds_count(&self, query: CountKinds) -> Result<Vec<KindCount>, IpcError> {
        let context = self.context(&query.space)?;
        let clients = self
            .clients(&context)
            .await
            .map_err(|e| IpcError::from(&e))?;
        let CountKinds {
            namespaces, kinds, ..
        } = query;
        Ok(totals::count(&clients.kept(), &kinds, &namespaces, &Pool).await)
    }

    /// The Helm releases of a space's namespaces as a list, whose batches go through `send` until
    /// it says the page is gone, and which `list_set_window`, `list_ack` and `list_unsubscribe`
    /// serve as any list (ARCHITECTURE 3.6).
    pub async fn helm_list_subscribe(
        &self,
        window: &Window,
        query: ReleaseListQuery,
        send: impl FnMut(ListBatch) -> bool + Send + 'static,
    ) -> Result<SubscriptionId, IpcError> {
        let context = self.context(&query.space)?;
        let list = helm::list(&self.hub, context, query, send).await?;
        window.keep(list)
    }

    /// A Helm release of a space for a page (ARCHITECTURE 3.6): the revisions
    /// its namespace's release Secrets hold, the shown one decoded, whose
    /// batches go through `send` until it says the page is gone.
    pub async fn helm_release_open(
        &self,
        window: &Window,
        request: OpenRelease,
        send: impl FnMut(ReleaseBatch) -> bool + Send + 'static,
    ) -> Result<SubscriptionId, IpcError> {
        let context = self.context(&request.release.space)?;
        let discovery = self.discovery(&context);
        let opened = helm::open(&self.hub, context, request, discovery, send).await?;
        window.keep(opened)
    }

    /// Two revisions of a release, masked so that a value that differs
    /// says so on both sides (ARCHITECTURE 3.6).
    pub async fn helm_compare(
        &self,
        request: CompareRevisions,
    ) -> Result<ComparedRevisions, IpcError> {
        let context = self.context(&request.release.space)?;
        helm::compare(&self.hub, &context, request).await
    }

    /// The context's discovery as an open release follows it, which does not wait for the
    /// catalog to list the context.
    fn discovery(&self, context: &str) -> served::Following {
        let (core, context) = (self.this.clone(), context.to_owned());
        Box::pin(async move {
            let Some(core) = core.upgrade() else {
                return std::future::pending().await;
            };
            core.followed(&context).await.follow()
        })
    }

    /// A list or an object does not wait for the catalog to list the context, and has the
    /// reader at its first flush when the context's follower already exists.
    fn metrics_opening(&self, context: &str, kind: Kind) -> Opening {
        let (core, context) = (self.this.clone(), context.to_owned());
        Box::pin(async move {
            let Some(core) = core.upgrade() else {
                return std::future::pending().await;
            };
            let followed = core.followed(&context).await;
            core.metrics.context(&context, &followed).reader(kind)
        })
    }

    /// An object of a space for a page: its Object upstream, and its
    /// events and owned objects while the parts that show them do, whose
    /// batches go through `send` until it says the page is gone.
    pub async fn object_open(
        &self,
        window: &Window,
        request: OpenObject,
        send: impl FnMut(ObjectBatch) -> bool + Send + 'static,
    ) -> Result<SubscriptionId, IpcError> {
        let query = request.object;
        let context = self.context(&query.space)?;
        let kind = Kind::of(&query.gvr.group, &query.gvr.version, &query.gvr.resource);
        let resource = Resource::new(query.gvr, query.namespaced);
        if query.namespaced && query.namespace.is_none() {
            return Err(IpcError::new(
                ErrorCode::InternalRequest,
                format!("{} names no namespace", query.name),
            ));
        }
        let namespace = query.namespace.filter(|_| query.namespaced);
        let object = self
            .hub
            .object(&context, resource, namespace.clone(), &query.name)?;
        let metrics = kind.map(|kind| self.metrics_opening(&context, kind));
        let discovery = {
            let (core, context) = (self.this.clone(), context.clone());
            Box::new(move || match core.upgrade() {
                Some(core) => core.discovery(&context),
                None => Box::pin(std::future::pending()),
            })
        };
        let target = Target { context, namespace };
        window.keep(Opened::spawn(
            self.hub.clone(),
            target,
            object,
            request.parts,
            metrics,
            objects::Lent {
                last_lines: Arc::clone(&self.last_lines),
                extensions: self.extensions.subscribe(),
                discovery,
            },
            send,
        ))
    }

    /// What needs attention in a space for a page (ARCHITECTURE 4.1): the workloads whose pods
    /// fail, folded by cause, whose batches go through `send` until it says the page is gone.
    pub async fn attention_open(
        &self,
        window: &Window,
        query: SpaceScope,
        send: impl FnMut(AttentionBatch) -> bool + Send + 'static,
    ) -> Result<SubscriptionId, IpcError> {
        let context = self.context(&query.space)?;
        let reading = attention::Reading::open(
            &self.hub,
            context,
            query.namespaces,
            Some(Arc::clone(&self.attention)),
        )
        .await?;
        window.keep(attention::Opened::spawn(reading, send))
    }

    /// What needs attention in a space, read once ([`attention::read_once`], ARCHITECTURE 3.4).
    pub async fn attention_query(&self, query: SpaceScope) -> Result<Attention, IpcError> {
        let context = self.context(&query.space)?;
        attention::read_once(&self.hub, context, query.namespaces).await
    }

    /// A logs tab's session for a page (ARCHITECTURE 4.6): a pod, or a
    /// workload's pods, followed through the hub, whose batches go through
    /// `send` until it says the page is gone.
    pub async fn logs_open(
        &self,
        window: &Window,
        request: OpenLogs,
        send: impl FnMut(LogBatch) -> bool + Send + 'static,
    ) -> Result<SubscriptionId, IpcError> {
        let context = self.context(&request.target.space)?;
        let session = Session::open(self.hub.clone(), context, request, send).await?;
        window.keep(session)
    }

    /// The containers of a pod a shell can reach (ARCHITECTURE 4.6), refused
    /// in words for a pod that runs none.
    pub async fn shell_containers(&self, request: ShellPod) -> Result<ShellContainers, IpcError> {
        actions::containers(self, request).await
    }

    /// The containers of a pod a debug container may look into (ARCHITECTURE
    /// 4.6), refused in words for a pod that can take none.
    pub async fn debug_containers(&self, request: ShellPod) -> Result<DebugContainers, IpcError> {
        actions::debug_containers(self, request).await
    }

    /// The asks of the processes whose page is `window` (ARCHITECTURE
    /// 6.4): `send` gets each one waiting, then each new one and each one
    /// withdrawn, until it says the page is gone or the page ends, and in
    /// place of what the page followed before. It must not call back into the
    /// core.
    pub fn follow_approvals(
        &self,
        window: &Window,
        send: impl FnMut(ApprovalEvent) -> bool + Send + 'static,
    ) {
        if let Some(unfollow) = self.approvals.follow(window.id(), send) {
            window.follow(Follows::Approvals, unfollow);
        }
    }

    /// What `window` hears of the agents from now on, in place of an earlier
    /// follower of the page.
    pub fn follow_agents(
        &self,
        window: &Window,
        send: impl FnMut(AgentEvent) -> bool + Send + 'static,
    ) {
        if let Some(unfollow) = self.agents.follow(window.id(), send) {
            window.follow(Follows::Agents, unfollow);
        }
    }

    /// The person's answer to an ask of `window`'s, refused for one that is
    /// gone or another page's, for a delete's without the context's name
    /// typed, and for one that does not fit the ask; a type given to an
    /// unmarked context's ask is kept with the person's choices.
    pub fn answer_approval(&self, window: &Window, answer: AnswerApproval) -> Result<(), IpcError> {
        self.approvals.answer(window.id(), answer)
    }

    /// Writes the grants' last uses on the blocking pool as `changes` ticks,
    /// one write at a time, so that the uses noted meanwhile go in the next.
    async fn write_grant_uses(&self, mut changes: watch::Receiver<u64>) {
        while changes.changed().await.is_ok() {
            if let Some(uses) = self.policy.uses() {
                twigo_panic::blocking(move || uses.write()).await;
            }
        }
    }

    /// Retires every connection on wake, and those whose route moved on a
    /// network change, which also tells the sessions of those (ARCHITECTURE
    /// 3.2, 4.6), for as long as the watch lasts.
    async fn follow_network(&self, mut watch: twigo_netmon::Watch) {
        while let Some(event) = watch.next().await {
            self.network_event(event);
        }
    }

    fn network_event(&self, event: Event) {
        match event {
            Event::Woke => self.connections.wake(),
            Event::NetworkChanged => self.connections.retire_moved(),
        }
    }

    /// Resolves the login shell's environment, and meanwhile restores the
    /// forwards, then runs the app-wide duties, each as a task of its own
    /// under a supervisor (ARCHITECTURE 2.1). The caller spawns what this
    /// returns, and keeps its handle.
    ///
    /// The duties follow the catalog's sources and the login shell's proxy
    /// variables, tell the state store and the connections which contexts the
    /// sources list, make the terminals' offers anew as the files change, end
    /// the unlocks that run out, tell the pages each change of the agents'
    /// grants and write their last uses, recheck the forwards when a mode or the catalog changes, and, where `network` is given, retire connections on
    /// wake and on a network change. A duty that panics starts again, at most
    /// three times in five minutes; past that, for a thread of the core's
    /// that cannot go on, and for a panic of the supervisor's own task,
    /// `fatal` is called, and the other duties go on. In the explicit mode
    /// (ARCHITECTURE 5.5) `explicit` is the only source; otherwise the
    /// sources come from the login shell's environment, read again whenever
    /// it is resolved. A resolution that panics leaves Twigo's own
    /// environment, as one that fails does.
    pub fn start(
        self: &Arc<Self>,
        explicit: Option<PathBuf>,
        network: Option<fn() -> twigo_netmon::Watch>,
        fatal: impl Fn(Fatal) + Send + Sync + 'static,
    ) -> impl Future<Output = ()> + Send + 'static {
        let duties =
            self.supervise(self.supervisor(self.environment.subscribe(), explicit, network, fatal));
        let core = Arc::clone(self);
        async move {
            tokio::join!(core.resolve_environment(), duties);
        }
    }

    /// [`Core::start`] for a test that sees the fatal path itself: the
    /// duties follow `status` in place of the login shell's environment,
    /// which nothing resolves, and without the network.
    #[cfg(feature = "test-util")]
    pub fn start_following(
        self: &Arc<Self>,
        status: watch::Receiver<Status>,
        explicit: Option<PathBuf>,
        fatal: impl Fn(Fatal) + Send + Sync + 'static,
    ) -> impl Future<Output = ()> + Send + 'static {
        self.supervise(self.supervisor(status, explicit, None, fatal))
    }

    /// The policy, for the tests that set what a context lets through.
    #[cfg(feature = "test-util")]
    pub fn policy(&self) -> &Arc<Policy> {
        &self.policy
    }

    /// The catalog, for the tests that wait for its read or follow it.
    #[cfg(feature = "test-util")]
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    /// The person's spaces, for the tests that open one without the catalog.
    #[cfg(feature = "test-util")]
    pub fn state(&self) -> &State {
        &self.state
    }

    /// The hub, for the tests that count its watches or watch through it.
    #[cfg(feature = "test-util")]
    pub fn hub(&self) -> &Hub {
        &self.hub
    }

    /// The contexts' connections, for the tests that ask whether clients
    /// were built.
    #[cfg(feature = "test-util")]
    pub fn connections(&self) -> &Connections {
        &self.connections
    }

    /// Runs `before` with its client at the start of each job of an agent's
    /// call from now on, on the job's thread, for the tests that make that
    /// work slow.
    #[cfg(feature = "test-util")]
    pub fn before_agent_work(&self, before: impl Fn(ClientId) + Send + Sync + 'static) {
        self.agent_work.before(Arc::new(before));
    }

    /// [`Core::start_following`] on the runtime, whose duties fail the test
    /// on the fatal path and on a panic nobody armed.
    #[cfg(feature = "test-util")]
    pub fn start_for_tests(
        self: &Arc<Self>,
        status: watch::Receiver<Status>,
        explicit: Option<PathBuf>,
    ) -> Started {
        let failures = Failures::default();
        let mut supervisor = self.supervisor(status, explicit, None, {
            let failures = failures.clone();
            move |fatal| failures.push(fatal.to_string())
        });
        supervisor.unarmed({
            let failures = failures.clone();
            move |duty| failures.push(format!("{duty} panicked, and nothing armed it"))
        });
        Started {
            core: Arc::clone(self),
            #[expect(
                clippy::disallowed_methods,
                reason = "test support: the supervisor's task of a test's core, which `Started` ends and checks"
            )]
            duties: tokio::spawn(self.supervise(supervisor)),
            failures,
        }
    }

    /// The supervisor of the core's duties, which have not started yet, and
    /// of its threads, which tell it of a panic: the settings watch starts
    /// here, the kubeconfig and the kuberc watch with their duties, and the
    /// state writer before.
    fn supervisor(
        self: &Arc<Self>,
        status: watch::Receiver<Status>,
        explicit: Option<PathBuf>,
        network: Option<fn() -> twigo_netmon::Watch>,
        fatal: impl Fn(Fatal) + Send + Sync + 'static,
    ) -> Supervisor {
        let reports = self
            .reports
            .lock()
            .expect("reports lock")
            .take()
            .expect("a core starts once");
        let mut supervisor = Supervisor::new(reports, fatal);
        self.duty(&mut supervisor, "catalog sources", move |core| {
            let (status, explicit) = (status.clone(), explicit.clone());
            async move { core.follow_sources(status, explicit).await }
        });
        self.duty(&mut supervisor, "seen contexts", |core| async move {
            core.follow_seen().await;
        });
        self.duty(&mut supervisor, "terminal offers", |core| async move {
            core.follow_offers().await;
        });
        self.duty(&mut supervisor, "unlock expiry", |core| async move {
            core.policy.follow_unlocks().await;
        });
        // Taken now, so a change made before a duty first runs is followed
        // too.
        let grants = self.policy.grant_changes();
        let uses = grants.clone();
        let contexts = self.catalog.subscribe();
        self.duty(&mut supervisor, "agent grants", move |core| {
            let (grants, contexts) = (grants.clone(), contexts.clone());
            async move {
                let (agents, env) = (&core.agents, &core.proxy_env);
                agents
                    .follow_changes(grants, contexts, &core.connections, env)
                    .await
            }
        });
        self.duty(&mut supervisor, "grant uses", move |core| {
            let uses = uses.clone();
            async move { core.write_grant_uses(uses).await }
        });
        self.duty(&mut supervisor, "forward modes", |core| async move {
            core.follow_forward_modes().await;
        });
        self.duty(&mut supervisor, "kuberc", |core| async move {
            let shell = core.shell_env.subscribe();
            core.kuberc
                .follow_shell(shell, || core.credentials.enforce())
                .await;
        });
        if let Some(watch) = network {
            self.duty(&mut supervisor, "network", move |core| async move {
                core.follow_network(watch()).await;
            });
        }
        let core = Arc::clone(self);
        supervisor.thread("kubeconfig watch", move || {
            core.catalog
                .sources()
                .map(|sources| core.catalog.follow(sources))
                .is_some()
        });
        let core = Arc::clone(self);
        supervisor.thread("kuberc watch", move || {
            core.kuberc.restart();
            true
        });
        let core = Arc::clone(self);
        supervisor.thread("state writer", move || core.state.can_write());
        self.user_files.watch(&self.reporter);
        let core = Arc::clone(self);
        supervisor.thread("settings watch", move || {
            core.user_files.watch(&core.reporter);
            true
        });
        self.extensions.watch(&self.reporter);
        let core = Arc::clone(self);
        supervisor.thread("extensions watch", move || {
            core.extensions.watch(&core.reporter);
            true
        });
        supervisor
    }

    /// Restores the forwards, then runs `supervisor`.
    fn supervise(
        self: &Arc<Self>,
        supervisor: Supervisor,
    ) -> impl Future<Output = ()> + Send + 'static {
        let core = Arc::clone(self);
        async move {
            // Once: a panic here ends the forwards' commands, which wait for
            // it.
            if twigo_panic::contain("forward restore", core.restore_forwards())
                .await
                .is_err()
            {
                core.reporter.fatal("forward restore");
            }
            supervisor.run().await;
        }
    }

    /// Adds a duty that runs `run` on this core, again after each panic.
    fn duty<F>(
        self: &Arc<Self>,
        supervisor: &mut Supervisor,
        name: &'static str,
        run: impl Fn(Arc<Self>) -> F + Send + 'static,
    ) where
        F: Future<Output = ()> + Send + 'static,
    {
        let core = Arc::clone(self);
        supervisor.task(name, move || run(Arc::clone(&core)));
    }

    /// Follows the catalog's sources and the login shell's proxy variables;
    /// ends when the status's sender is gone.
    async fn follow_sources(&self, mut status: watch::Receiver<Status>, explicit: Option<PathBuf>) {
        if let Some(file) = &explicit {
            self.catalog
                .follow(catalog::sources(Some(file.clone()), None, None));
        }
        loop {
            let env = match &*status.borrow_and_update() {
                Status::Resolving => None,
                Status::Resolved(env) | Status::Failed { env, .. } => Some(env.clone()),
            };
            if let Some(env) = env {
                let var = |name: &str| env.get(name)?.to_str().map(str::to_owned);
                let proxy = ProxyEnv::from_vars(var);
                // Published first, so a watch the retire re-opens builds
                // with the new variables.
                self.proxy_env.send_replace(Some(proxy.clone()));
                self.connections.follow_env(&proxy, Arc::clone(&env));
                self.shell_env.send_replace(Some(Arc::clone(&env)));
                if explicit.is_none() {
                    let home = env.get("HOME").map(Path::new);
                    self.catalog
                        .follow(catalog::sources(None, env.get("KUBECONFIG"), home));
                }
            }
            if status.changed().await.is_err() {
                return;
            }
        }
    }

    async fn follow_seen(&self) {
        let mut contexts = self.catalog.subscribe();
        loop {
            let listed = contexts.borrow_and_update().clone();
            if let Some(listed) = listed {
                let names: HashSet<String> = listed.iter().map(|c| c.name.clone()).collect();
                self.state.saw(&names, Timestamp::now());
                self.connections.keep(listed.iter());
            }
            if contexts.changed().await.is_err() {
                return;
            }
        }
    }

    /// Makes the offers anew at its start, so that a start after a panic
    /// redoes the refresh that panicked, and at each write of the files.
    async fn follow_offers(&self) {
        let mut written = self.catalog.written();
        loop {
            self.terminals.refresh_offers().await;
            if written.changed().await.is_err() {
                return;
            }
        }
    }
}

/// A core whose duties run for a test ([`Core::start_for_tests`]): dropping
/// it ends them, and fails the test where a duty panicked with nothing armed
/// or could not be kept.
#[cfg(feature = "test-util")]
#[must_use = "dropping it ends the core's duties"]
pub struct Started {
    core: Arc<Core>,
    duties: tokio::task::JoinHandle<()>,
    failures: Failures,
}

#[cfg(feature = "test-util")]
impl std::ops::Deref for Started {
    type Target = Arc<Core>;

    fn deref(&self) -> &Arc<Core> {
        &self.core
    }
}

#[cfg(feature = "test-util")]
impl Drop for Started {
    fn drop(&mut self) {
        self.duties.abort();
        let failures = self.failures.take();
        if !failures.is_empty() && !std::thread::panicking() {
            panic!("the core's duties failed: {}", failures.join("; "));
        }
    }
}

/// What a test's supervisor saw that fails the test.
#[cfg(feature = "test-util")]
#[derive(Clone, Default)]
struct Failures(Arc<Mutex<Vec<String>>>);

#[cfg(feature = "test-util")]
impl Failures {
    fn push(&self, failure: String) {
        self.lock().push(failure);
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.lock())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// What the hub reads for a list's query: the server picks by field, and Rust by label.
fn rows_of(context: String, query: ListQuery) -> Query {
    Query {
        context,
        resource: Resource::new(query.gvr, query.namespaced),
        format: RowFormat::Table,
        namespaces: query.namespaces,
        selectors: Selectors {
            field: query.field_selector,
            label: None,
        },
    }
}

/// Why a read of the namespaces gave up: the last failure's cause when the
/// hub kept one, else the refusal it ended on.
fn namespaces_unavailable(state: ViewState) -> IpcError {
    match state {
        ViewState::Stale { cause: Some(cause) } => Some(cause),
        state => state.refusal(),
    }
    .unwrap_or_else(|| IpcError::new(ErrorCode::ConnectOther, "the cluster is unavailable"))
}

/// How the bus gets a context's clients: through the core while it lives.
fn context_clients(core: Weak<Core>) -> ContextClients {
    Arc::new(move |context| {
        let (core, context) = (core.clone(), context.to_owned());
        Box::pin(async move {
            let core = core.upgrade().ok_or_else(errors::quitting)?;
            core.clients(&context)
                .await
                .map_err(|error| IpcError::from(&error))
        })
    })
}

/// How the hub gets a context's clients: through the core, while it lives.
fn connect(core: Weak<Core>) -> Connect {
    Arc::new(move |context| {
        let core = core.clone();
        Box::pin(async move {
            let Some(core) = core.upgrade() else {
                return Err(ConnectError::new(errors::quitting(), Class::Transient));
            };
            core.clients(context.as_str())
                .await
                .map_err(|error| ConnectError::from(&error))
        })
    })
}

/// A link the person's browser may open for Twigo: https, or http to this
/// computer, as a credential plugin's own server or a forward's port is, on
/// localhost or 127.0.0.1, without a user part, which would name another
/// host.
pub fn openable_url(url: &str) -> Result<String, IpcError> {
    let refused = || {
        IpcError::new(
            twigo_ipc::ErrorCode::LinkRefused,
            format!("Twigo opens only https links and http links to this computer: {url}"),
        )
    };
    let parsed: http::Uri = url.parse().map_err(|_| refused())?;
    let authority = parsed.authority().ok_or_else(refused)?;
    if authority.as_str().contains('@') {
        return Err(refused());
    }
    let local = matches!(authority.host(), "localhost" | "127.0.0.1");
    match parsed.scheme_str() {
        Some("https") => Ok(url.to_owned()),
        Some("http") if local => Ok(url.to_owned()),
        _ => Err(refused()),
    }
}

#[cfg(test)]
mod tests;
