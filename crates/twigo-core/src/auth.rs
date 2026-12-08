//! How each context gets its credentials, for the webview: its exec plugin,
//! whether the person trusts it and how its runs go, followed as they change.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use twigo_env::ShellEnv;
use twigo_ipc::{
    ContextAuth, DeniedPlugin, EnvVar, ErrorCode, ExecPlugin, ExecReview, IpcError, PluginStatus,
    ReviewedPlugin,
};
use twigo_kube::credentials::{Exec, Plugin, RunError, Source, Status};
use twigo_kube::kuberc::Policy;

use crate::Core;
use crate::catalog::Contexts;
use crate::trust::Trusted;
use crate::windows::{Follows, Unfollow, Window};

/// How often a context whose plugin's command is not on the login shell's
/// `PATH`, or that kuberc's policy denies, looks again: nothing tells Twigo
/// when a program is installed, which the allowlist resolves too.
const RECHECK: Duration = Duration::from_secs(2);

impl Core {
    /// How the context gets its credentials; then `send` gets each change,
    /// until it says the page is gone. The page keeps the follow that took
    /// its turn last: the watch it asked for last, as the webview sends the
    /// next only after the answer.
    pub async fn follow_auth(
        self: &Arc<Self>,
        window: &Window,
        context: String,
        mut send: impl FnMut(ContextAuth) -> bool + Send + 'static,
    ) -> ContextAuth {
        let turn = window.id().turn();
        let mut auth = AuthFollower {
            contexts: self.catalog.subscribe(),
            shell: self.shell_env.subscribe(),
            policy: self.kuberc.subscribe(),
            trust: self.trust.subscribe(),
            core: Arc::clone(self),
            context,
            status: None,
            plugin: None,
            last: None,
        };
        let current = auth.next().await;
        let follower = async move {
            loop {
                let next = auth.next().await;
                if !send(next) {
                    return;
                }
            }
        };
        window.follow(Follows::Auth, Unfollow::spawn(turn, follower));
        current
    }

    /// The plugins the person has not trusted, with the contexts that use
    /// each, and apart those that kuberc's policy denies, once the catalog
    /// and the policy have been read; a plugin whose command is not on the
    /// login shell's `PATH` asks nothing.
    pub async fn review(&self) -> ExecReview {
        let contexts = self.catalog.contexts().await;
        let shell = self.shell().await;
        let policy = self.kuberc.policy().await;
        let trusted = self.trust.current();
        let mut plugins: Vec<ReviewedPlugin> = Vec::new();
        let mut denied: Vec<DeniedPlugin> = Vec::new();
        for context in contexts.iter() {
            let Ok(Some(exec)) = context.entries.exec() else {
                continue;
            };
            let resolved = match exec.check(&policy, &shell) {
                Ok(resolved) => resolved,
                Err(error @ RunError::Denied(_)) => {
                    let error = twigo_kube::errors::plugin(&error);
                    let same = |p: &&mut DeniedPlugin| {
                        p.command == exec.command() && p.args == exec.args() && p.error == error
                    };
                    match denied.iter_mut().find(same) {
                        Some(listed) => listed.contexts.push(context.name.clone()),
                        None => denied.push(DeniedPlugin {
                            command: exec.command().to_owned(),
                            args: exec.args().to_vec(),
                            contexts: vec![context.name.clone()],
                            error,
                        }),
                    }
                    continue;
                }
                Err(_) => continue,
            };
            let digest = resolved.trust_digest();
            if trusted.trusts(&digest) {
                continue;
            }
            match plugins.iter_mut().find(|p| p.plugin.digest == digest) {
                Some(reviewed) => reviewed.contexts.push(context.name.clone()),
                None => plugins.push(ReviewedPlugin {
                    plugin: plugin(&resolved),
                    contexts: vec![context.name.clone()],
                }),
            }
        }
        ExecReview {
            reviewed: trusted.reviewed,
            plugins,
            denied,
        }
    }

    /// Trusts the plugins of `digests`, each new one recorded in the audit
    /// log with the program that the catalog's contexts run for it, as the
    /// login shell's `PATH` finds it; none if kuberc's policy denies one.
    pub fn trust_plugins(&self, digests: Vec<String>) -> Result<(), IpcError> {
        let listed = self.catalog.current();
        let shell = self.shell_env.borrow().clone();
        let policy = self.kuberc.current();
        let resolved: Vec<Plugin> = listed
            .iter()
            .flat_map(|contexts| contexts.iter())
            .filter_map(|context| context.entries.exec().ok().flatten())
            .filter_map(|exec| exec.resolve(shell.as_deref()?).ok())
            .collect();
        let denied = resolved
            .iter()
            .filter(|plugin| digests.contains(&plugin.trust_digest()))
            .find_map(|plugin| plugin.allowed(policy.as_deref()?, shell.as_deref()?).err());
        if let Some(denied) = denied {
            return Err(twigo_kube::errors::plugin(&denied));
        }
        let trusted = self.trust.current();
        let new: BTreeSet<String> = digests
            .iter()
            .filter(|digest| !trusted.trusts(digest))
            .cloned()
            .collect();
        self.trust.trust(digests).map_err(|error| {
            IpcError::new(
                twigo_ipc::ErrorCode::TrustUnsaved,
                format!("could not save the trusted plugins: {error}"),
            )
        })?;
        let programs: HashMap<String, String> = resolved
            .iter()
            .map(|plugin| {
                let program = plugin.program().display().to_string();
                (plugin.trust_digest(), program)
            })
            .collect();
        for digest in &new {
            let program = programs.get(digest).map(String::as_str);
            self.policy.audit().trusted(digest, program);
        }
        Ok(())
    }
}

struct AuthFollower {
    core: Arc<Core>,
    context: String,
    contexts: watch::Receiver<Option<Arc<Contexts>>>,
    shell: watch::Receiver<Option<Arc<ShellEnv>>>,
    policy: watch::Receiver<Option<Arc<Policy>>>,
    trust: watch::Receiver<Trusted>,
    /// The trusted plugin's, which the follower keeps alive with it.
    status: Option<watch::Receiver<Status>>,
    plugin: Option<Arc<Source>>,
    last: Option<ContextAuth>,
}

impl AuthFollower {
    /// The context's credentials at first, then each time they change.
    async fn next(&mut self) -> ContextAuth {
        loop {
            if self.last.is_some() {
                self.changed().await;
            }
            let auth = self.read().await;
            if self.last.as_ref() != Some(&auth) {
                self.last = Some(auth.clone());
                return auth;
            }
        }
    }

    async fn changed(&mut self) {
        let status = async {
            match self.status.as_mut() {
                Some(status) => status.changed().await,
                None => std::future::pending().await,
            }
        };
        let looks = matches!(
            self.last,
            Some(ContextAuth::Missing { .. } | ContextAuth::Denied { .. })
        );
        let recheck = async {
            if looks {
                tokio::time::sleep(RECHECK).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        let ended = tokio::select! {
            changed = self.contexts.changed() => changed.is_err(),
            changed = self.shell.changed() => changed.is_err(),
            changed = self.policy.changed() => changed.is_err(),
            changed = self.trust.changed() => changed.is_err(),
            changed = status => changed.is_err(),
            () = recheck => false,
        };
        if ended {
            std::future::pending::<()>().await;
        }
    }

    async fn read(&mut self) -> ContextAuth {
        let contexts = self
            .contexts
            .wait_for(Option::is_some)
            .await
            .expect("the catalog outlives its followers")
            .clone()
            .expect("waited for");
        let trusted = self.trust.borrow_and_update().clone();
        // The source stays held until its successor is, so the registry
        // hands out the same one with its credential and its held failure.
        let held = self.plugin.take();
        self.status = None;
        let Some(context) = contexts.find(&self.context) else {
            return ContextAuth::Invalid {
                error: crate::errors::unlisted(&self.context),
            };
        };
        let exec = match context.entries.exec() {
            Ok(Some(exec)) => exec,
            Ok(None) => return ContextAuth::None,
            Err(error) => {
                return ContextAuth::Invalid {
                    error: IpcError::new(ErrorCode::ContextInvalid, error.to_string()),
                };
            }
        };
        let shell = self
            .shell
            .wait_for(Option::is_some)
            .await
            .expect("the core outlives its followers")
            .clone()
            .expect("waited for");
        let policy = self
            .policy
            .wait_for(Option::is_some)
            .await
            .expect("the core outlives its followers")
            .clone()
            .expect("waited for");
        let resolved = match exec.check(&policy, &shell) {
            Ok(resolved) => resolved,
            Err(error @ RunError::Denied(_)) => {
                return ContextAuth::Denied {
                    command: exec.command().to_owned(),
                    error: twigo_kube::errors::plugin(&error),
                };
            }
            Err(error) => {
                return ContextAuth::Missing {
                    command: exec.command().to_owned(),
                    error: twigo_kube::errors::plugin(&error),
                    install_hint: exec.install_hint().map(str::to_owned),
                };
            }
        };
        if !trusted.trusts(&resolved.trust_digest()) {
            return ContextAuth::Untrusted {
                plugin: plugin(&resolved),
            };
        }
        let mut described = plugin(&resolved);
        let source = self.core.credentials.source(resolved);
        drop(held);
        let mut status = source.status();
        let current = status.borrow_and_update().clone();
        described.signs_in = source.signs_in();
        self.status = Some(status);
        self.plugin = Some(source);
        ContextAuth::Plugin {
            plugin: described,
            status: plugin_status(&current, &exec),
        }
    }
}

fn plugin(resolved: &Plugin) -> ExecPlugin {
    let exec = resolved.exec();
    ExecPlugin {
        command: exec.command().to_owned(),
        program: resolved.program().display().to_string(),
        args: exec.args().to_vec(),
        env: exec
            .env()
            .iter()
            .map(|(name, value)| EnvVar {
                name: name.clone(),
                value: value.clone(),
            })
            .collect(),
        digest: resolved.trust_digest(),
        signs_in: exec.sign_in(),
    }
}

fn plugin_status(status: &Status, exec: &Exec) -> PluginStatus {
    match status {
        Status::Idle => PluginStatus::Idle,
        Status::Waiting => PluginStatus::Waiting,
        Status::Running { since, output } => PluginStatus::Running {
            since: since.to_string(),
            output: output.clone(),
        },
        Status::Ready { expires } => PluginStatus::Ready {
            expires: expires.map(|at| at.to_string()),
        },
        Status::Failed { error, output } => PluginStatus::Failed {
            error: twigo_kube::errors::plugin(error),
            output: output.clone(),
            install_hint: matches!(error, RunError::NotFound(_))
                .then(|| exec.install_hint().filter(|_| exec.on_path()))
                .flatten()
                .map(str::to_owned),
        },
    }
}
