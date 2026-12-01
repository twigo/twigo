//! App services: the catalog, spaces, the state store, each context's
//! clients, and the policy proxy with its approval broker, which the Tauri
//! app turns into commands.

mod actions;
mod approvals;
mod auth;
mod bus;
pub mod catalog;
pub mod connections;
mod delete;
mod errors;
mod forward;
mod helm;
mod kept;
pub mod objects;
mod proxy;
pub mod report;
mod shell_environment;
pub mod state;
pub mod subscriptions;
mod terminal;
#[cfg(feature = "test-util")]
pub mod testing;
pub mod trust;
mod usage;

use std::collections::HashSet;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use jiff::Timestamp;
use tokio::sync::watch;
use tokio::time::Instant;
use twigo_cache::batcher::Batcher;
use twigo_cache::discovery::{Followed, Followers, Resources};
use twigo_cache::hub::{Connect, Hub, Query, Resource, RowFormat};
use twigo_cache::metrics::{Kind, Opening, Poller};
use twigo_cache::request::Selectors;
use twigo_cache::view::{Shape, Spec};
use twigo_env::{Environment, ShellEnv, Status};
use twigo_ipc::{
    AccessQuery, Ack, AnswerApproval, ApplyPreviewed, ApplyRequest, ApprovalEvent, ClusterVersion,
    CompareRevisions, ComparedRevisions, DownloadLogs, ErrorCode, Execute, Friction, GetValues,
    IpcError, ListBatch, ListQuery, LogBatch, ObjectBatch, OpenLogs, OpenObject, OpenRelease,
    OpenShell, OperationEvent, Plan, PlanId, PlanRequest, ReleaseBatch, ReleaseListQuery,
    SchemaQuery, SetLogSource, SetLogView, SetLogWindow, SetParts, SetReleaseView, SetView,
    SetWindow, ShellAck, ShellContainers, ShellInput, ShellPod, ShellResize, SubscriptionId,
    ViewState,
};
use twigo_kube::client::{Actor, Clients, ProxyEnv};
use twigo_kube::credentials::{Exec, ExecError, OidcError, Provider, Registry, Source, Timeouts};
use twigo_kube::discovery::Cache;
use twigo_kube::kubeconfig;
use twigo_kube::openapi;
use twigo_netmon::Event;
use twigo_panic::{Fatal, Reporter, Reports, Supervisor};
use twigo_policy::friction::{covers, friction};
use twigo_policy::{Audit, Change, Entry, On, PlannedChange, Policy, Protection, Why};
use twigo_sessions::logs::Session;
pub use twigo_sessions::shell::Frame as ShellFrame;

use actions::undo::Undos;
use approvals::Approvals;
pub use auth::AuthFollower;
use bus::{Acts, Bus, Finished, OnContext, Progress, Run, Waiting};
use catalog::Catalog;
use connections::Connections;
use forward::Forwards;
use objects::{Opened, Target};
use proxy::Proxy;
pub use proxy::ProxyProcess;
pub use shell_environment::ShellFollower;
use state::State;
use subscriptions::Subscriptions;
use trust::Trust;
pub use twigo_policy::PolicyFile;

pub struct Core {
    /// For the runs the bus spawns, which outlive a call.
    this: Weak<Core>,
    pub state: State,
    pub catalog: Catalog,
    pub connections: Connections,
    pub trust: Trust,
    pub hub: Hub,
    followers: Followers,
    metrics: Poller,
    pub policy: Arc<Policy>,
    proxy: Arc<Proxy>,
    approvals: Arc<Approvals>,
    lists: Subscriptions<Batcher>,
    objects: Subscriptions<Opened>,
    releases: Subscriptions<helm::Opened>,
    logs: Subscriptions<Session>,
    /// By `Arc`, so a shell opens, and a terminal forks, outside the lock
    /// every window's shell calls take.
    shells: Subscriptions<Arc<terminal::Shell>>,
    forwards: Forwards,
    terminals: terminal::Terminals,
    bus: Arc<Bus>,
    undos: Arc<Undos>,
    openapi: openapi::Cache,
    credentials: Registry,
    /// Whether a Twigo window has the focus, which a plugin that may ask
    /// the person to sign in waits for.
    focused: watch::Sender<bool>,
    /// The login shell's environment, which [`Core::start`] resolves.
    environment: Environment,
    /// Both None until the login shell's environment is known.
    proxy_env: watch::Sender<Option<ProxyEnv>>,
    shell_env: watch::Sender<Option<Arc<ShellEnv>>>,
    /// What the threads and loops that outlive a call tell the supervisor
    /// [`Core::start`] runs, whose reads wait here until it starts.
    reporter: Reporter,
    reports: Mutex<Option<Reports>>,
}

#[derive(Debug, thiserror::Error)]
pub enum ClientsError {
    #[error("no source lists the context {0:?}")]
    NoContext(String),
    #[error("the context {0:?}: {1}")]
    Invalid(String, #[source] ExecError),
    #[error("the context {0:?}: {1}")]
    Oidc(String, #[source] OidcError),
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
    /// `data`, the app's data directory, its clusters' discovery in `cache`,
    /// its cache directory, and whose admin's policy is the file at
    /// `policy_file`.
    pub fn new(data: &Path, cache: &Path, policy_file: &Path) -> Arc<Self> {
        Self::with_hub(data, cache, policy_file, Environment::default(), |core| {
            Hub::new(connect(core))
        })
    }

    /// A core over the fake's hub, whose context needs no catalog.
    #[cfg(test)]
    pub(crate) fn over(data: &Path, hub: Hub) -> Arc<Self> {
        Self::with_hub(
            data,
            &data.join("cache"),
            &data.join("policy.json"),
            Environment::default(),
            |_| hub,
        )
    }

    /// A core whose login shell's environment is `environment`.
    #[cfg(test)]
    pub(crate) fn with_environment(data: &Path, environment: Environment) -> Arc<Self> {
        Self::with_hub(
            data,
            &data.join("cache"),
            &data.join("policy.json"),
            environment,
            |core| Hub::new(connect(core)),
        )
    }

    fn with_hub(
        data: &Path,
        cache: &Path,
        policy_file: &Path,
        environment: Environment,
        hub: impl FnOnce(Weak<Core>) -> Hub,
    ) -> Arc<Self> {
        let shell_env = watch::Sender::new(None);
        let focused = watch::Sender::new(false);
        let (reporter, reports) = twigo_panic::reports();
        let state = State::open(data.join("state.json"));
        state.report_to(reporter.clone());
        let catalog = Catalog::default();
        let policy = Policy::new(
            PolicyFile::read(policy_file),
            catalog.metadata(),
            Protection::read(&data.join("protection.json")),
            Audit::open(&data.join("audit.jsonl")),
        );
        let catalog = catalog
            .audited_by(Arc::clone(&policy))
            .supervised_by(reporter.clone());
        let approvals = Arc::new(Approvals::new(Arc::clone(&policy), catalog.subscribe()));
        let discovery = Arc::new(Cache::new(cache.join("discovery")));
        Arc::new_cyclic(|core| {
            let hub = hub(core.clone());
            Self {
                this: core.clone(),
                forwards: Forwards::new(Arc::clone(&policy), catalog.subscribe(), hub.clone()),
                followers: Followers::new(hub.clone(), Arc::clone(&discovery)),
                metrics: Poller::new(hub.clone()),
                hub,
                policy,
                proxy: Arc::new(Proxy::new(data.join("proxy"))),
                approvals,
                lists: Subscriptions::new("list"),
                objects: Subscriptions::new("object"),
                releases: Subscriptions::new("release"),
                logs: Subscriptions::new("logs"),
                shells: Subscriptions::new("shell"),
                terminals: terminal::Terminals::new(data.join("terminals")),
                bus: Arc::default(),
                undos: Arc::default(),
                openapi: openapi::Cache::new(cache.join("openapi")),
                state,
                catalog,
                connections: Connections::default(),
                trust: Trust::open(data.join("trust.json")),
                credentials: Registry::new(
                    shell_env.subscribe(),
                    focused.subscribe(),
                    Timeouts::default(),
                ),
                focused,
                environment,
                proxy_env: watch::Sender::new(None),
                shell_env,
                reporter,
                reports: Mutex::new(Some(reports)),
            }
        })
    }

    pub fn set_focused(&self, focused: bool) {
        self.focused.send_replace(focused);
    }

    /// Kills the plugins under way, hangs up every terminal and closes every
    /// forward's port and connections at once, as the app quits: nothing
    /// drops them then. What the state says ran stays.
    pub fn shutdown(&self) {
        self.credentials.shutdown();
        self.shells.each(|shell| shell.quit());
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

    /// The context's clients, once the catalog and the login shell's
    /// environment are known. When this call builds them, the context's
    /// forwards are told that their space connected.
    pub async fn clients(&self, context: &str) -> Result<Arc<Clients>, ClientsError> {
        let contexts = self.catalog.contexts().await;
        let Some(found) = contexts.find(context) else {
            return Err(ClientsError::NoContext(context.to_owned()));
        };
        let provider = self.provider(found)?;
        let env = self
            .proxy_env
            .subscribe()
            .wait_for(Option::is_some)
            .await
            .expect("the core outlives its subscribers")
            .clone()
            .expect("waited for");
        let (clients, built) = self
            .connections
            .clients(
                found,
                &env,
                provider,
                // Of what the clients are built from, not of the catalog as
                // it may be by now.
                self.policy
                    .gate_for(context, Actor::Ui, found.fingerprint.value()),
            )
            .await
            .map_err(|error| ClientsError::Connect(context.to_owned(), Box::new(error)))?;
        if built {
            self.forwards.connected(context);
        }
        Ok(clients)
    }

    /// Where the context's credential comes from when Twigo gets it: its
    /// exec plugin, once the person trusts it, or its oidc provider.
    fn provider(&self, context: &kubeconfig::Context) -> Result<Option<Provider>, ClientsError> {
        if let Some(oidc) = context.entries.oidc() {
            let oidc = oidc.map_err(|error| ClientsError::Oidc(context.name.clone(), error))?;
            return Ok(Some(Provider::Oidc(self.credentials.oidc(
                oidc.origin,
                &oidc.user,
                oidc.entry,
            ))));
        }
        Ok(self.plugin(context)?.map(Provider::Exec))
    }

    /// The context's exec plugin, once the person trusts it.
    fn plugin(&self, context: &kubeconfig::Context) -> Result<Option<Arc<Source>>, ClientsError> {
        let exec = context
            .entries
            .exec()
            .map_err(|error| ClientsError::Invalid(context.name.clone(), error))?;
        let Some(exec) = exec else {
            return Ok(None);
        };
        if !self.trust.current().trusts(&exec.trust_digest()) {
            return Err(ClientsError::Untrusted(
                context.name.clone(),
                exec.command().to_owned(),
            ));
        }
        Ok(Some(self.credentials.source(exec)))
    }

    async fn trusted_plugin(&self, context: &str) -> Result<Arc<Source>, ClientsError> {
        let contexts = self.catalog.contexts().await;
        let found = contexts
            .find(context)
            .ok_or_else(|| ClientsError::NoContext(context.to_owned()))?;
        self.plugin(found)?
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
            tokio::spawn(async move {
                if run.await.is_ok()
                    && let Some(core) = core.upgrade()
                {
                    core.signed_in(plugin.exec()).await;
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

    /// The contexts the catalog lists, with what each lets through now.
    pub fn contexts(&self) -> Option<twigo_ipc::Catalog> {
        self.catalog
            .current()
            .map(|listed| listed.ipc(&self.policy))
    }

    async fn listed(&self, context: &str) -> Result<(), IpcError> {
        match self.catalog.contexts().await.find(context) {
            Some(_) => Ok(()),
            None => Err(errors::unlisted(context)),
        }
    }

    /// The space of a context the catalog lists, opened if the person has none yet.
    pub async fn space_open(&self, context: &str) -> Result<twigo_ipc::Space, IpcError> {
        self.listed(context).await?;
        Ok(self.state.open_space(context))
    }

    /// What a command will do and the friction it asks for (ARCHITECTURE
    /// 5.1, 6.4), refused by the policy before anything is asked.
    pub async fn command_plan(&self, window: &str, request: PlanRequest) -> Result<Plan, IpcError> {
        let ticket = self.bus.ticket(window);
        let planned = match request {
            PlanRequest::Delete { space, targets } => {
                actions::delete(self, &space, targets).await?
            }
            PlanRequest::Scale {
                space,
                target,
                replicas,
            } => actions::scale(self, &space, target, replicas).await?,
            PlanRequest::Restart { space, target } => {
                actions::restart(self, &space, target).await?
            }
            PlanRequest::Cordon {
                space,
                node,
                unschedulable,
            } => actions::cordon(self, &space, node, unschedulable).await?,
            PlanRequest::Drain { space, node } => actions::drain(self, &space, node).await?,
            PlanRequest::Trigger {
                space,
                namespace,
                name,
            } => actions::trigger(self, &space, namespace, name).await?,
            PlanRequest::Suspend {
                space,
                target,
                suspend,
            } => actions::suspend(self, &space, target, suspend).await?,
            PlanRequest::Undo { space } => actions::undo(self, &space).await?,
            PlanRequest::Reveal { object, key } => actions::reveal(self, window, object, key)?,
            PlanRequest::RevealHelm {
                release,
                revision,
                part,
            } => actions::reveal_helm(self, window, release, revision, part)?,
            PlanRequest::Apply { space, preview } => {
                actions::apply(self, window, space, preview).await?
            }
            PlanRequest::Shell { target, kind } => {
                actions::shell(self, window, target, kind).await?
            }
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
            PlanRequest::StartOver => actions::start_over(self)?,
        };
        if let Acts::OnContext(on) = &planned.acts {
            self.authorize(&on.context, planned.command, &planned.target, &on.writes)?;
        }
        self.bus
            .keep(ticket, planned, |context| self.policy.access(context))
    }

    /// Runs a plan once its friction is met, whose events go through `send`.
    /// Async, as the run it spawns needs the runtime: Tauri runs a plain
    /// command on the main thread, outside it.
    pub async fn command_execute(
        &self,
        window: &str,
        request: Execute,
        send: impl FnMut(OperationEvent) -> bool + Send + 'static,
    ) -> Result<(), IpcError> {
        let (waiting, ticket) = self.bus.take(window, request.plan)?;
        let Waiting {
            planned,
            friction: planned_friction,
            since,
        } = *waiting;
        let on = match planned.acts {
            Acts::OnContext(on) => *on,
            Acts::StartsOver { done, .. } => {
                met(&planned_friction, since, request.typed.as_deref())?;
                self.start_over(&planned_friction)?;
                done_at_once(send, done);
                return Ok(());
            }
        };
        let access = self.stands(&on, planned.command, &planned.target, &planned_friction)?;
        met(&planned_friction, since, request.typed.as_deref())?;
        self.authorize(&on.context, planned.command, &planned.target, &on.writes)?;
        let OnContext {
            context,
            connection,
            space,
            run,
            ..
        } = on;
        let run = match run {
            Run::Sends(run) => run,
            Run::Protects { change, done } => {
                self.protect(&context, &change, &planned_friction)?;
                done_at_once(send, done);
                return Ok(());
            }
        };

        let (progress, stop) = Progress::new(send);
        self.bus.run(ticket, request.plan, stop)?;
        let audit = |entry: &Entry<'_>| self.policy.audit().record(entry);
        audit(&Entry::Confirmed {
            context: &context,
            command: planned.command,
            target: &planned.target,
            mode: access.mode,
            friction: &planned_friction,
        });
        let (bus, undos, policy, window) = (
            Arc::clone(&self.bus),
            Arc::clone(&self.undos),
            Arc::clone(&self.policy),
            window.to_owned(),
        );
        let (command, target) = (planned.command, planned.target);
        let ticket = space.as_deref().map(|space| undos.started(space));
        tokio::spawn(async move {
            // A panic ends the plan as failed here, with the undo and the bus
            // entry freed. A plan is never retried: a write must not go out
            // twice.
            let ended = twigo_panic::contain("plan run", run(progress.clone()))
                .await
                .unwrap_or_else(|_| Err(IpcError::panicked("this run")));
            let undo_until = space.zip(ticket).and_then(|(space, ticket)| {
                let revert = ended.as_ref().ok().and_then(Finished::revert);
                undos.ended(&space, ticket, revert.map(|revert| (revert, connection)))
            });
            let (event, outcome, message, codes) = match ended {
                Ok(finished) => {
                    let (event, outcome, message, codes) = finished.told(undo_until);
                    (event, outcome, Some(message), codes)
                }
                Err(error) => {
                    let code = error.code;
                    (OperationEvent::Failed { error }, "failed", None, vec![code])
                }
            };
            if let Some(code) = codes.first() {
                tracing::info!(%context, command, outcome, %code, "a command ended in error");
            }
            policy.audit().record(&Entry::Ended {
                context: &context,
                command,
                target: &target,
                outcome,
                message: message.as_deref(),
                codes: &codes,
            });
            progress.tell(event);
            bus.ended(&window, request.plan);
        });
        Ok(())
    }

    /// What a plan's context lets through now, as `on` runs there: refused
    /// where it names another cluster than when the plan was made, or asks
    /// for more than `planned_friction` now, which the audit log records.
    fn stands(
        &self,
        on: &OnContext,
        command: &str,
        target: &str,
        planned_friction: &Friction,
    ) -> Result<twigo_ipc::ContextAccess, IpcError> {
        let context = &on.context;
        if self.policy.connection(context) != on.connection {
            return Err(IpcError::new(
                ErrorCode::ActionClusterChanged,
                format!(
                    "{context} names another cluster now than when Twigo asked, so it sent nothing"
                ),
            ));
        }
        let access = self.policy.access(context);
        let asked = friction(&on.risk, context, &access);
        if !covers(planned_friction, &asked) {
            self.policy.audit().record(&Entry::Refused {
                on: Some(On {
                    context,
                    mode: access.mode,
                    source: &access.source,
                }),
                command,
                target,
                why: Why::Friction {
                    planned: planned_friction,
                    now: &asked,
                },
            });
            return Err(IpcError::new(
                ErrorCode::ActionModeChanged,
                format!(
                    "{context} is {} now, which asks for more than you confirmed, so Twigo sent nothing",
                    access.mode.name()
                ),
            ));
        }
        Ok(access)
    }

    /// Starts over from the person's protection file as a person confirmed
    /// through `friction`; the policy records it in the audit log, in place
    /// of the bus's lines.
    fn start_over(&self, friction: &Friction) -> Result<(), IpcError> {
        self.policy
            .start_over(friction)
            .map_err(|error| actions::start_over_refused(self, &error))
    }

    /// Makes a change of protection a person confirmed through `friction`,
    /// while the context stands as it was planned; the policy keeps it and
    /// records it in the audit log, in place of the bus's lines.
    fn protect(
        &self,
        context: &str,
        change: &PlannedChange,
        friction: &Friction,
    ) -> Result<(), IpcError> {
        self.policy
            .change(context, change, friction)
            .map_err(|error| actions::refused(self, context, change.change, &error))
    }

    /// Builds an edit's apply configuration and dry-runs it (ARCHITECTURE
    /// 6.5), keeping what it prepared for this window; it writes nothing.
    pub async fn apply_preview(
        &self,
        window: &str,
        request: ApplyRequest,
    ) -> Result<ApplyPreviewed, IpcError> {
        actions::preview(self, window, request).await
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
    pub fn command_cancel(&self, window: &str, id: PlanId) {
        self.bus.cancel(window, id);
    }

    /// Whether the UI may send `writes` on `context` now. A command the gate
    /// refuses leaves one `refused` line in the audit log, not one per write.
    pub(crate) fn authorize(
        &self,
        context: &str,
        command: &str,
        target: &str,
        writes: &[twigo_policy::Attributes],
    ) -> Result<(), IpcError> {
        for write in writes {
            if let Err(blocked) =
                self.policy
                    .authorize(context, write, twigo_kube::client::Actor::Ui)
            {
                self.policy
                    .audit()
                    .gate_refused(context, command, target, &blocked);
                return Err(IpcError::from(*blocked));
            }
        }
        Ok(())
    }

    pub async fn cluster_version(&self, context: &str) -> Result<ClusterVersion, IpcError> {
        let clients = self
            .clients(context)
            .await
            .map_err(|e| IpcError::from(&e))?;
        let info = clients
            .api
            .apiserver_version()
            .await
            .map_err(|e| twigo_kube::errors::request(&e))?;
        self.connections
            .note_version(context, &clients, &info.git_version);
        Ok(ClusterVersion {
            git_version: info.git_version,
        })
    }

    /// The JSON Schema of a kind in a space's cluster, from the OpenAPI
    /// document of its group/version (ARCHITECTURE 3.6), which is dropped
    /// once the schema is made.
    pub async fn schema(&self, query: SchemaQuery) -> Result<String, IpcError> {
        let context = self.context(&query.space)?;
        let clients = self
            .clients(&context)
            .await
            .map_err(|e| IpcError::from(&e))?;
        let document = openapi::load(&clients.api, &self.openapi, &query.group, &query.version)
            .await
            .map_err(|e| IpcError::from(&e))?;
        let (group, version, kind) = (
            query.group.clone(),
            query.version.clone(),
            query.kind.clone(),
        );
        let schema =
            twigo_panic::blocking(move || document.json_schema(&group, &version, &kind)).await;
        schema.ok_or_else(|| {
            IpcError::new(
                ErrorCode::OpenapiNoKind,
                format!(
                    "the cluster's OpenAPI for {}/{} has no kind {}",
                    query.group, query.version, query.kind
                ),
            )
        })
    }

    /// The context of a space: M1 serves one-context spaces (ARCHITECTURE 4.2).
    fn context(&self, space: &str) -> Result<String, IpcError> {
        self.state
            .spaces()
            .into_iter()
            .find(|candidate| candidate.id == space)
            .and_then(|space| space.contexts.into_iter().next())
            .ok_or_else(|| IpcError::new(ErrorCode::SpaceNotFound, format!("no space {space:?}")))
    }

    /// The resources a space's context serves, followed as they change.
    pub async fn follow_resources(&self, space: &str) -> Result<Resources, IpcError> {
        let context = self.context(space)?;
        Ok(self.followed(&context).await.follow())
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

    /// A list of a space's resource for a window, filtered, sorted and
    /// windowed in Rust (ARCHITECTURE 3.4), whose batches go through `send`
    /// until it says the window is gone.
    pub async fn list_subscribe(
        &self,
        window: &str,
        query: ListQuery,
        send: impl FnMut(ListBatch) -> bool + Send + 'static,
    ) -> Result<SubscriptionId, IpcError> {
        let ticket = self.lists.ticket(window);
        let context = self.context(&query.space)?;
        let spec = Spec::new(&context, &query)?;
        let metrics = spec
            .metrics()
            .map(|kind| self.metrics_opening(&context, kind));
        let rows = self
            .hub
            .rows(Query {
                context,
                resource: Resource {
                    group: query.gvr.group,
                    version: query.gvr.version,
                    resource: query.gvr.resource,
                    namespaced: query.namespaced,
                },
                format: RowFormat::Table,
                namespaces: query.namespaces,
                selectors: Selectors {
                    field: query.field_selector,
                    label: None,
                },
            })
            .await?;
        self.lists
            .keep(ticket, Batcher::spawn("list", rows, spec, metrics, send))
    }

    /// The Helm releases of a space's namespaces as a list, whose batches go through `send` until
    /// it says the window is gone, and which `list_set_window`, `list_ack` and `list_unsubscribe`
    /// serve as any list (ARCHITECTURE 3.6).
    pub async fn helm_list_subscribe(
        &self,
        window: &str,
        query: ReleaseListQuery,
        send: impl FnMut(ListBatch) -> bool + Send + 'static,
    ) -> Result<SubscriptionId, IpcError> {
        let ticket = self.lists.ticket(window);
        let context = self.context(&query.space)?;
        let list = helm::list(&self.hub, context, query, send).await?;
        self.lists.keep(ticket, list)
    }

    /// A Helm release of a space for a window (ARCHITECTURE 3.6): the revisions
    /// its namespace's release Secrets hold, the shown one decoded, whose
    /// batches go through `send` until it says the window is gone.
    pub async fn helm_release_open(
        &self,
        window: &str,
        request: OpenRelease,
        send: impl FnMut(ReleaseBatch) -> bool + Send + 'static,
    ) -> Result<SubscriptionId, IpcError> {
        let ticket = self.releases.ticket(window);
        let context = self.context(&request.release.space)?;
        let discovery = self.discovery(&context);
        let opened = helm::open(&self.hub, context, request, discovery, send).await?;
        self.releases.keep(ticket, opened)
    }

    pub fn helm_release_set_view(
        &self,
        window: &str,
        request: SetReleaseView,
    ) -> Result<(), IpcError> {
        self.releases.with(window, request.id, |release| {
            release.set_view(request.revision, request.parts);
        })
    }

    pub fn helm_release_ack(&self, window: &str, request: Ack) -> Result<(), IpcError> {
        self.releases
            .with(window, request.id, |release| release.ack(request.seq))
    }

    pub fn helm_release_close(&self, window: &str, id: SubscriptionId) -> Result<(), IpcError> {
        self.releases.remove(window, id)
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
    fn discovery(&self, context: &str) -> helm::Discovery {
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

    pub fn list_set_window(&self, window: &str, request: SetWindow) -> Result<(), IpcError> {
        self.lists.with(window, request.id, |list| {
            list.set_window(request.start, request.end, request.metrics);
        })
    }

    /// Serves a list of Helm releases as well (ARCHITECTURE 3.4).
    pub fn list_set_view(&self, window: &str, request: SetView) -> Result<(), IpcError> {
        let shape = Shape::new(&request)?;
        self.lists.with(window, request.id, |list| {
            list.set_view(request.view, shape);
        })
    }

    pub fn list_ack(&self, window: &str, request: Ack) -> Result<(), IpcError> {
        self.lists
            .with(window, request.id, |list| list.ack(request.seq))
    }

    pub fn list_unsubscribe(&self, window: &str, id: SubscriptionId) -> Result<(), IpcError> {
        self.lists.remove(window, id)
    }

    /// An object of a space for a window: its Object upstream, and its
    /// events and owned objects while the parts that show them do, whose
    /// batches go through `send` until it says the window is gone.
    pub async fn object_open(
        &self,
        window: &str,
        request: OpenObject,
        send: impl FnMut(ObjectBatch) -> bool + Send + 'static,
    ) -> Result<SubscriptionId, IpcError> {
        let ticket = self.objects.ticket(window);
        let query = request.object;
        let context = self.context(&query.space)?;
        let kind = Kind::of(&query.gvr.group, &query.gvr.version, &query.gvr.resource);
        let resource = Resource {
            group: query.gvr.group,
            version: query.gvr.version,
            resource: query.gvr.resource,
            namespaced: query.namespaced,
        };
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
        let target = Target { context, namespace };
        self.objects.keep(
            ticket,
            Opened::spawn(
                self.hub.clone(),
                target,
                object,
                request.parts,
                metrics,
                send,
            ),
        )
    }

    pub fn object_set_parts(&self, window: &str, request: SetParts) -> Result<(), IpcError> {
        self.objects
            .with(window, request.id, |object| object.set_parts(request.parts))
    }

    pub fn object_ack(&self, window: &str, request: Ack) -> Result<(), IpcError> {
        self.objects
            .with(window, request.id, |object| object.ack(request.seq))
    }

    pub fn object_values(
        &self,
        window: &str,
        request: GetValues,
    ) -> Result<Vec<Option<String>>, IpcError> {
        self.objects
            .with(window, request.id, |object| object.values(&request.keys))?
    }

    pub fn object_close(&self, window: &str, id: SubscriptionId) -> Result<(), IpcError> {
        self.objects.remove(window, id)
    }

    /// A logs tab's session for a window (ARCHITECTURE 4.6): a pod, or a
    /// workload's pods, followed through the hub, whose batches go through
    /// `send` until it says the window is gone.
    pub async fn logs_open(
        &self,
        window: &str,
        request: OpenLogs,
        send: impl FnMut(LogBatch) -> bool + Send + 'static,
    ) -> Result<SubscriptionId, IpcError> {
        let ticket = self.logs.ticket(window);
        let context = self.context(&request.target.space)?;
        let session = Session::open(self.hub.clone(), context, request, send).await?;
        self.logs.keep(ticket, session)
    }

    pub fn logs_set_source(&self, window: &str, request: SetLogSource) -> Result<(), IpcError> {
        self.logs.with(window, request.id, |session| {
            session.set_source(request.source)
        })
    }

    /// Refuses a view whose filter, search or range does not parse.
    pub fn logs_set_view(&self, window: &str, request: SetLogView) -> Result<(), IpcError> {
        self.logs.with(window, request.id, |session| {
            session.set_view(&request.view)
        })?
    }

    pub fn logs_set_window(&self, window: &str, request: SetLogWindow) -> Result<(), IpcError> {
        self.logs.with(window, request.id, |session| {
            session.set_window(request.window)
        })
    }

    pub fn logs_ack(&self, window: &str, request: Ack) -> Result<(), IpcError> {
        self.logs
            .with(window, request.id, |session| session.ack(request.seq))
    }

    pub fn logs_close(&self, window: &str, id: SubscriptionId) -> Result<(), IpcError> {
        self.logs.remove(window, id)
    }

    /// The file name a session's lines are offered under: its target's.
    pub fn logs_file_name(&self, window: &str, id: SubscriptionId) -> Result<String, IpcError> {
        self.logs
            .with(window, id, |session| format!("{}.log", session.name()))
    }

    /// Writes a session's lines to `path`, as `<pod> <container> <time>
    /// <text>` each: those its view keeps, or every one it holds.
    pub async fn logs_write(
        &self,
        window: &str,
        request: DownloadLogs,
        path: &Path,
    ) -> Result<(), IpcError> {
        let lines = self.logs.with(window, request.id, |session| {
            session.lines(request.filtered)
        })?;
        let lines = lines
            .await
            .map_err(|_| IpcError::new(ErrorCode::WindowGone, "the logs tab closed"))??;
        report::write(&lines, path).await
    }

    /// The containers of a pod a shell can reach (ARCHITECTURE 4.6), refused
    /// in words for a pod that runs none.
    pub async fn shell_containers(&self, request: ShellPod) -> Result<ShellContainers, IpcError> {
        actions::containers(self, request).await
    }

    /// Starts a session a plan's run answered with, whose output and events
    /// go through `send` until it ends. Async, as it spawns: Tauri runs a
    /// plain command on the main thread, outside the runtime.
    pub async fn shell_open(
        &self,
        window: &str,
        request: OpenShell,
        send: impl FnMut(ShellFrame) -> bool + Send + 'static,
    ) -> Result<(), IpcError> {
        let session = self.shells.with(window, request.id, Arc::clone)?;
        session.open(request.cols, request.rows, send)
    }

    /// Queues what the person typed, waiting while the session's queue is
    /// full.
    pub async fn shell_input(&self, window: &str, request: ShellInput) -> Result<(), IpcError> {
        let queued = self
            .shells
            .with(window, request.id, |session| session.input(request.data))?;
        queued.await;
        Ok(())
    }

    pub fn shell_resize(&self, window: &str, request: ShellResize) -> Result<(), IpcError> {
        self.shells.with(window, request.id, |session| {
            session.resize(request.cols, request.rows);
        })
    }

    pub fn shell_ack(&self, window: &str, request: ShellAck) -> Result<(), IpcError> {
        self.shells
            .with(window, request.id, |session| session.ack(request.bytes))
    }

    pub fn shell_close(&self, window: &str, id: SubscriptionId) -> Result<(), IpcError> {
        self.shells.remove(window, id)
    }

    /// The asks of the processes whose window is `window` (ARCHITECTURE
    /// 6.4): `send` gets each one waiting, then each new one and each one
    /// withdrawn, until it says the window is gone, and in place of what the
    /// window followed before. It must not call back into the core.
    pub fn follow_approvals(
        &self,
        window: &str,
        send: impl FnMut(ApprovalEvent) -> bool + Send + 'static,
    ) {
        self.approvals.follow_window(window, send);
    }

    /// The person's answer to an ask of `window`'s, refused for one that is
    /// gone or another window's, for a delete's without the context's name
    /// typed, and for one that does not fit the ask; a type given to an
    /// unmarked context's ask is kept with the person's choices.
    pub fn answer_approval(&self, window: &str, answer: AnswerApproval) -> Result<(), IpcError> {
        self.approvals.answer(window, answer)
    }

    /// Ends the lists, open objects and releases, logs sessions, shells and
    /// terminals, plans, asks and offers of a window that reloads or closes:
    /// its asks are denied. The forwards stay, and the window stops following
    /// them.
    pub fn drop_window(&self, window: &str) {
        self.lists.drop_window(window);
        self.objects.drop_window(window);
        self.releases.drop_window(window);
        self.logs.drop_window(window);
        self.shells.drop_window(window);
        self.bus.drop_window(window);
        self.approvals.drop_window(window);
        self.terminals.drop_window(window);
        self.forwards.unfollow(window);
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
    /// the unlocks that run out, recheck the forwards when a mode or the
    /// catalog changes, and, where `network` is given, retire connections on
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
            duties: tokio::spawn(self.supervise(supervisor)),
            failures,
        }
    }

    /// The supervisor of the core's duties, which have not started yet.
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
        self.duty(&mut supervisor, "forward modes", |core| async move {
            core.follow_forward_modes().await;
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
        supervisor.thread("state writer", move || core.state.can_write());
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
                self.connections.follow_env(&proxy);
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

/// Whether the person went through `friction`, which a plan kept `since`:
/// its countdown ended, or `typed` is its text.
fn met(friction: &Friction, since: Instant, typed: Option<&str>) -> Result<(), IpcError> {
    match friction {
        Friction::Countdown { seconds }
            if since.elapsed() < Duration::from_secs((*seconds).into()) =>
        {
            Err(IpcError::new(
                ErrorCode::ConfirmCountdown,
                "the countdown has not ended",
            ))
        }
        Friction::Typed { text } if typed != Some(text.as_str()) => Err(IpcError::new(
            ErrorCode::ConfirmNameMismatch,
            format!("type {text} to confirm"),
        )),
        _ => Ok(()),
    }
}

/// Tells a plan that ran at once, as a change of protection does, that it is
/// done, as `text` says.
fn done_at_once(mut send: impl FnMut(OperationEvent) -> bool, text: String) {
    send(OperationEvent::Done {
        text,
        undo_until: None,
    });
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

/// How the hub gets a context's clients: through the core, while it lives.
fn connect(core: Weak<Core>) -> Connect {
    Arc::new(move |context| {
        let core = core.clone();
        Box::pin(async move {
            let Some(core) = core.upgrade() else {
                return Err(IpcError::new(
                    ErrorCode::AppQuitting,
                    "Twigo is quitting".to_owned(),
                ));
            };
            core.clients(&context)
                .await
                .map_err(|error| IpcError::from(&error))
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
