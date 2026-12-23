//! A plugin's credential: cached until shortly before it expires, fetched by
//! one run however many ask at once, and its status for the UI.
//!
//! A plugin that may ask the person to sign in runs only while Twigo's
//! window has the focus, so that a browser it opens or a code it prints
//! finds them, and after a run that failed or was cancelled only when they
//! ask again: retrying by itself would open browser after browser.
//!
//! An unattended plugin that failed runs again for the next request, as in
//! client-go, but its status keeps the failure until that run ends, so the
//! fix stays on screen while requests retry.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::sync::{oneshot, watch};
use twigo_env::ShellEnv;

use std::path::PathBuf;

use super::exec::{Mode, Plugin};
use super::oidc::{Oidc, OidcEntry, Unsaved};
use super::output::Credential;
use super::run::{self, RunError};
use crate::kuberc::Policy;

/// A credential counts as expired this long before it does, so that a
/// request never carries one that expires on its way (ARCHITECTURE 6.2).
const MARGIN: SignedDuration = SignedDuration::from_secs(60);

/// How much of a plugin's stderr its status keeps, from its start and from
/// its end: device codes and URLs come first, errors last.
const OUTPUT_HEAD: usize = 8 << 10;
const OUTPUT_TAIL: usize = 8 << 10;

/// The seam of a plugin's run, as `TWIGO_PANIC` names it.
const ITEM: &str = "credential run";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeouts {
    /// A plugin that never asks anyone (ARCHITECTURE 6.2).
    pub unattended: Duration,
    /// One the person signs in with, which they can cancel: past the
    /// plugins' own limits, such as int128/kubelogin's and tsh's 180 s, so
    /// that they end their own logins, since a tsh killed mid-login leaves
    /// a lock that breaks the cluster until `tsh login`.
    pub sign_in: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            unattended: Duration::from_secs(120),
            sign_in: Duration::from_secs(10 * 60),
        }
    }
}

/// The sources of every context, so that contexts whose entries name the
/// same plugin share it.
pub struct Registry {
    sources: Mutex<HashMap<String, Weak<Source>>>,
    oidc: Mutex<HashMap<String, Weak<Oidc>>>,
    unsaved: Unsaved,
    shared: Shared,
}

#[derive(Clone)]
struct Shared {
    /// The login shell's environment, None until it is known; a run waits
    /// for it.
    env: watch::Receiver<Option<Arc<ShellEnv>>>,
    /// kuberc's policy, None until it has been read; a run waits for it.
    policy: watch::Receiver<Option<Arc<Policy>>>,
    /// Whether a Twigo window has the focus.
    focused: watch::Receiver<bool>,
    timeouts: Timeouts,
}

impl Registry {
    pub fn new(
        env: watch::Receiver<Option<Arc<ShellEnv>>>,
        policy: watch::Receiver<Option<Arc<Policy>>>,
        focused: watch::Receiver<bool>,
        timeouts: Timeouts,
    ) -> Self {
        Self {
            sources: Mutex::default(),
            oidc: Mutex::default(),
            unsaved: Unsaved::default(),
            shared: Shared {
                env,
                policy,
                focused,
                timeouts,
            },
        }
    }

    /// Drops the credential of each plugin that kuberc's policy denies now,
    /// as soon as it does (ARCHITECTURE 6.2).
    pub fn enforce(&self) {
        let sources: Vec<_> = self
            .sources
            .lock()
            .expect("registry lock")
            .values()
            .filter_map(Weak::upgrade)
            .collect();
        for source in sources {
            source.denied(&mut source.state());
        }
    }

    /// Kills every plugin under way, as the app quits: one waiting for a
    /// browser would keep its port, and the next run could not listen.
    pub fn shutdown(&self) {
        let sources = self.sources.lock().expect("registry lock");
        for source in sources.values().filter_map(Weak::upgrade) {
            source.kill();
        }
    }

    pub fn source(&self, plugin: Plugin) -> Arc<Source> {
        let key = plugin.key();
        let mut sources = self.sources.lock().expect("registry lock");
        if let Some(source) = sources.get(&key).and_then(Weak::upgrade) {
            return source;
        }
        sources.retain(|_, source| source.strong_count() > 0);
        let source = Arc::new(Source::new(plugin, self.shared.clone()));
        sources.insert(key, Arc::downgrade(&source));
        source
    }

    /// The `auth-provider: oidc` of `user`, from its file of origin
    /// `origin`, which its refreshed tokens go back to.
    pub fn oidc(&self, origin: Option<PathBuf>, user: &str, entry: OidcEntry) -> Arc<Oidc> {
        let key = entry.key(origin.as_deref(), user);
        let mut sources = self.oidc.lock().expect("registry lock");
        if let Some(source) = sources.get(&key).and_then(Weak::upgrade) {
            return source;
        }
        sources.retain(|_, source| source.strong_count() > 0);
        let source = Arc::new(Oidc::new(
            origin,
            user.to_owned(),
            key.clone(),
            entry,
            self.shared.env.clone(),
            self.unsaved.clone(),
        ));
        sources.insert(key, Arc::downgrade(&source));
        source
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// No credential, and none asked for since Twigo started or since the
    /// server rejected the last one.
    Idle,
    /// A plugin that may ask the person to sign in waits for Twigo's window
    /// to have the focus.
    Waiting,
    /// What it printed on stderr so far.
    Running {
        since: Timestamp,
        output: String,
    },
    Ready {
        expires: Option<Timestamp>,
    },
    /// For a plugin that may ask the person to sign in, it stays so until
    /// they sign in again; for an unattended one, until a run the next
    /// request starts ends, or they ask to run it now.
    Failed {
        error: RunError,
        output: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CredentialError {
    /// A sign-in failed or was cancelled, so the plugin waits for the
    /// person to sign in again.
    #[error("sign in again: {0}")]
    SignInFailed(RunError),
    /// The plugin keeps no credential and may ask the person to sign in,
    /// which a request that never waits for a person does not start.
    #[error("sign in first: an agent's request never waits for the person to sign in")]
    SignInNeeded,
    /// The provider keeps no credential that lasts, and the request takes
    /// only a kept one.
    #[error("no credential kept: a read in the background never gets one")]
    NotKept,
    /// Other clients replaced the request's before it got its credential,
    /// and the provider kept none that lasts.
    #[error("try again: the context changed before the request got its credential")]
    Replaced,
    #[error(transparent)]
    Run(#[from] RunError),
}

pub struct Source {
    plugin: Plugin,
    shared: Shared,
    state: Mutex<State>,
    status: watch::Sender<Status>,
}

#[derive(Default)]
struct State {
    credential: Option<Arc<Credential>>,
    /// When the cache gives `credential` up: `MARGIN` before it expires, or
    /// when it expires if it came inside the margin, as a plugin's own
    /// cached token does near its end, which another run would only return
    /// again. Without an expiry, it lasts until the server rejects it.
    kept_until: Option<Timestamp>,
    run: Option<Run>,
    /// Why the last sign-in failed, until the person signs in again.
    held: Option<RunError>,
}

type Outcome = Option<Result<Arc<Credential>, RunError>>;

struct Run {
    done: watch::Receiver<Outcome>,
    cancel: Option<oneshot::Sender<()>>,
    /// The plugin's process group, once it started.
    group: Option<Pid>,
    since: Timestamp,
    /// What it printed on stderr so far, in the status while it is shown.
    output: String,
    /// The status says it runs: false for an unattended plugin's run after
    /// a failure, until the person asks to run it.
    shown: bool,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Source")
            .field("command", &self.plugin.exec().command())
            .finish_non_exhaustive()
    }
}

impl Source {
    fn new(plugin: Plugin, shared: Shared) -> Self {
        Self {
            plugin,
            shared,
            state: Mutex::default(),
            status: watch::Sender::new(Status::Idle),
        }
    }

    pub fn plugin(&self) -> &Plugin {
        &self.plugin
    }

    pub fn status(&self) -> watch::Receiver<Status> {
        self.status.subscribe()
    }

    /// The cached credential, else the one the run under way or a new run
    /// gets.
    pub async fn credential(self: &Arc<Self>) -> Result<Arc<Credential>, CredentialError> {
        let mut focused = self.shared.focused.clone();
        loop {
            let done = {
                let mut state = self.state();
                if let Some(denied) = self.denied(&mut state) {
                    return Err(denied.into());
                }
                let kept = state
                    .kept_until
                    .is_none_or(|until| Timestamp::now() < until);
                if let Some(credential) = state.credential.as_ref().filter(|_| kept) {
                    return Ok(Arc::clone(credential));
                }
                match &state.run {
                    Some(run) => Some(run.done.clone()),
                    None if self.signs_in() => {
                        if let Some(error) = &state.held {
                            return Err(CredentialError::SignInFailed(error.clone()));
                        }
                        if *focused.borrow_and_update() {
                            Some(self.start(&mut state, true))
                        } else {
                            self.status.send_replace(Status::Waiting);
                            None
                        }
                    }
                    None => {
                        let failed = matches!(*self.status.borrow(), Status::Failed { .. });
                        Some(self.start(&mut state, !failed))
                    }
                }
            };
            match done {
                Some(done) => return Ok(outcome(done, self.plugin.exec().command()).await?),
                None => {
                    if focused.changed().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                }
            }
        }
    }

    /// [`Source::credential`] for a request that never waits for a person:
    /// of a plugin that may ask them to sign in only the credential it keeps,
    /// else [`CredentialError::SignInNeeded`] at once, with no run started,
    /// as [`Source::kept`] reads it.
    pub async fn credential_now(self: &Arc<Self>) -> Result<Arc<Credential>, CredentialError> {
        if !self.signs_in() {
            return self.credential().await;
        }
        self.kept().map_err(|error| match error {
            CredentialError::NotKept => CredentialError::SignInNeeded,
            error => error,
        })
    }

    /// The credential it keeps, else [`CredentialError::NotKept`], with no
    /// run started, whatever the plugin; a plugin kuberc's policy denies
    /// loses the credential it kept and shows idle, as for any request.
    pub fn kept(&self) -> Result<Arc<Credential>, CredentialError> {
        let mut state = self.state();
        if let Some(denied) = self.denied(&mut state) {
            return Err(denied.into());
        }
        let kept = state
            .kept_until
            .is_none_or(|until| Timestamp::now() < until);
        match state.credential.as_ref().filter(|_| kept) {
            Some(credential) => Ok(Arc::clone(credential)),
            None => Err(CredentialError::NotKept),
        }
    }

    /// Runs the plugin now, unless a run is under way: how the person signs
    /// in, again after a failure too. When this starts the run, the run's
    /// outcome.
    pub fn sign_in(
        self: &Arc<Self>,
    ) -> Option<impl Future<Output = Result<Arc<Credential>, RunError>> + Send + 'static> {
        let mut state = self.state();
        state.held = None;
        match state.run.as_mut() {
            None => {
                let done = self.start(&mut state, true);
                let command = self.plugin.exec().command().to_owned();
                Some(async move { outcome(done, &command).await })
            }
            Some(run) if !run.shown => {
                run.shown = true;
                self.status.send_replace(Status::Running {
                    since: run.since,
                    output: run.output.clone(),
                });
                None
            }
            Some(_) => None,
        }
    }

    /// Whether the plugin may ask the person to sign in, with the login
    /// shell's environment, which Azure/kubelogin reads its login method
    /// from too; as the entry alone says until that environment is known.
    pub fn signs_in(&self) -> bool {
        let exec = self.plugin.exec();
        match &*self.shared.env.borrow() {
            Some(env) => exec.signs_in_with(env),
            None => exec.sign_in(),
        }
    }

    /// Why kuberc's policy, as last read, denies the plugin, dropping the
    /// credential it keeps; none while it allows or is not known yet.
    fn denied(&self, state: &mut State) -> Option<RunError> {
        let policy = self.shared.policy.borrow().clone()?;
        let env = self.shared.env.borrow().clone()?;
        let denied = self.plugin.allowed(&policy, &env).err()?;
        state.kept_until = None;
        if state.credential.take().is_some() && state.run.is_none() {
            self.status.send_replace(Status::Idle);
        }
        Some(denied)
    }

    fn kill(&self) {
        let group = self.state().run.as_ref().and_then(|run| run.group);
        if let Some(group) = group {
            // It may have just ended.
            let _ = killpg(group, Signal::SIGKILL);
        }
    }

    /// Ends the run under way.
    pub fn cancel(&self) {
        let cancel = self.state().run.as_mut().and_then(|run| run.cancel.take());
        if let Some(cancel) = cancel {
            // The run may have just ended.
            let _ = cancel.send(());
        }
    }

    /// Drops `used`, which the server rejected, unless another credential
    /// already replaced it.
    pub(crate) fn reject(&self, used: &Arc<Credential>) {
        let mut state = self.state();
        if state
            .credential
            .as_ref()
            .is_some_and(|cached| Arc::ptr_eq(cached, used))
        {
            state.credential = None;
            // A run under way keeps its status: its code may be on screen.
            if state.run.is_none() {
                self.status.send_replace(Status::Idle);
            }
        }
    }

    /// Taken back after a panic under it: every section under it leaves the
    /// state whole wherever a panic could start, so the run's own end still
    /// clears it.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a run, which the status shows if `shown`.
    fn start(self: &Arc<Self>, state: &mut State, shown: bool) -> watch::Receiver<Outcome> {
        let (done, outcome) = watch::channel(None);
        let (cancel, cancelled) = oneshot::channel();
        let since = Timestamp::now();
        state.run = Some(Run {
            done: outcome.clone(),
            cancel: Some(cancel),
            group: None,
            since,
            output: String::new(),
            shown,
        });
        if shown {
            self.status.send_replace(Status::Running {
                since,
                output: String::new(),
            });
        }
        let source = Arc::clone(self);
        #[expect(
            clippy::disallowed_methods,
            reason = "an item: the run is under contain; a panic ends it as `RunError::Panicked` in its outcome"
        )]
        tokio::spawn(async move {
            let result = twigo_panic::contain(ITEM, source.run(cancelled))
                .await
                .unwrap_or_else(|_| {
                    Err(RunError::Panicked(
                        source.plugin.exec().command().to_owned(),
                    ))
                })
                .map(Arc::new);
            let mut state = source.state();
            let output = state.run.take().map(|run| run.output).unwrap_or_default();
            match &result {
                Ok(credential) => {
                    state.credential = Some(Arc::clone(credential));
                    state.kept_until = credential.expires().map(|expires| {
                        if Timestamp::now() + MARGIN < expires {
                            expires - MARGIN
                        } else {
                            expires
                        }
                    });
                    source.status.send_replace(Status::Ready {
                        expires: credential.expires(),
                    });
                }
                Err(error) => {
                    if source.signs_in() && !matches!(error, RunError::Denied(_)) {
                        state.held = Some(error.clone());
                    }
                    source.status.send_replace(Status::Failed {
                        error: error.clone(),
                        output,
                    });
                }
            }
            drop(state);
            done.send_replace(Some(result));
        });
        outcome
    }

    async fn run(&self, cancelled: oneshot::Receiver<()>) -> Result<Credential, RunError> {
        if self.plugin.exec().mode() == Mode::Always {
            return Err(RunError::NeedsTerminal);
        }
        let env = Arc::clone(
            self.shared
                .env
                .clone()
                .wait_for(Option::is_some)
                .await
                .expect("the environment outlives its sources")
                .as_ref()
                .expect("waited for"),
        );
        let policy = self
            .shared
            .policy
            .clone()
            .wait_for(Option::is_some)
            .await
            .expect("the policy outlives its sources")
            .clone()
            .expect("waited for");
        self.plugin.allowed(&policy, &env)?;
        let cancel = async {
            // Dropped unsent only when the run is over.
            if cancelled.await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        let timeout = if self.signs_in() {
            self.shared.timeouts.sign_in
        } else {
            self.shared.timeouts.unattended
        };
        let started = |group| {
            if let Some(run) = self.state().run.as_mut() {
                run.group = Some(group);
            }
        };
        // Raw, so a character split between two reads comes out whole.
        let mut head = Vec::new();
        let mut tail = Vec::new();
        let mut cut = false;
        run::run(&self.plugin, &env, timeout, cancel, started, |mut chunk| {
            let taken = OUTPUT_HEAD.saturating_sub(head.len()).min(chunk.len());
            head.extend_from_slice(&chunk[..taken]);
            chunk = &chunk[taken..];
            tail.extend_from_slice(chunk);
            if tail.len() > OUTPUT_TAIL {
                tail.drain(..tail.len() - OUTPUT_TAIL);
                cut = true;
            }
            let mut output = String::from_utf8_lossy(&head).into_owned();
            if cut {
                output.push_str("\n…\n");
            }
            output.push_str(&String::from_utf8_lossy(&tail));
            let mut state = self.state();
            twigo_panic::inject::check("credential output");
            let Some(run) = state.run.as_mut() else {
                return;
            };
            if run.shown {
                self.status.send_modify(|status| {
                    if let Status::Running { output: shown, .. } = status {
                        shown.clone_from(&output);
                    }
                });
            }
            run.output = output;
        })
        .await
    }
}

/// What the run of `command` behind `done` ends in; a panic if it ended
/// without saying.
async fn outcome(
    mut done: watch::Receiver<Outcome>,
    command: &str,
) -> Result<Arc<Credential>, RunError> {
    match done.wait_for(Option::is_some).await {
        Ok(outcome) => outcome.clone().expect("waited for"),
        Err(_) => Err(RunError::Panicked(command.to_owned())),
    }
}
