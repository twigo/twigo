//! The command bus (ARCHITECTURE 5.1, 6.4). A command that changes a cluster
//! or shows secret-grade data is planned first: what it will do, in words and
//! as kubectl, and the friction that what it risks asks for in the context's
//! mode, or for a start over, which acts on no context, the protection file's
//! name typed. The webview draws the friction and runs the plan by its id,
//! with what proves the friction was met: the typed name, the countdown
//! passed. A plan runs once, from the page it was made for, on the cluster
//! it was planned on; the policy decides again as it starts, and the gate
//! below every client as each request goes out.

use std::borrow::Cow;
use std::collections::HashMap;
use std::future::Future;
use std::iter;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use futures::future::BoxFuture;
use tokio::sync::watch;
use tokio::time::Instant;
use twigo_ipc::{
    Affected, ContextAccess, DebugSession, DryRun, ErrorCode, Execute, Friction, IpcError,
    Namespaces, OperationEvent, Plan, PlanContext, PlanId, PreviewId, ResourceRef, SubscriptionId,
};
use twigo_kube::client::Clients;
use twigo_policy::friction::{self, Risk, covers};
use twigo_policy::{
    Actor, Attributes, ClientId, ClusterDigest, Connection, NotMade, PlannedChange, Policy,
    Proposal, StartOver, Steward,
};

use crate::actions::undo::{Revert, Undos};
use crate::actions::{self, Prepared, rollback};
use crate::agents::Agents;
use crate::{Window, errors, grants};

mod cx;

pub(crate) use cx::{PlanCx, RunCx};

/// How the bus gets a context's clients.
pub(crate) type ContextClients =
    Arc<dyn Fn(&str) -> BoxFuture<'static, Result<Arc<Clients>, IpcError>> + Send + Sync>;

/// The object previews are of, by what a request names, as a manifest's
/// resource is known only once discovery answers, and that may fail.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Previewed {
    pub context: String,
    pub group: String,
    pub kind: String,
    pub namespace: Option<String>,
    pub name: String,
}

/// What a preview prepared for the plan that takes it.
pub(crate) enum Kept {
    Apply(Prepared),
    Rollback(rollback::Prepared),
}

impl Kept {
    pub(crate) fn context(&self) -> &str {
        match self {
            Kept::Apply(prepared) => &prepared.context,
            Kept::Rollback(prepared) => &prepared.context,
        }
    }

    pub(crate) fn writes(&self) -> &[Attributes] {
        match self {
            Kept::Apply(prepared) => &prepared.writes,
            Kept::Rollback(prepared) => &prepared.writes,
        }
    }

    /// That of the clients the preview read with, which its plan runs on.
    pub(crate) fn connection(&self) -> Option<Connection> {
        match self {
            Kept::Apply(prepared) => prepared.connection,
            Kept::Rollback(prepared) => prepared.connection,
        }
    }

    /// As the audit log names the command that sends it, and its object.
    pub(crate) fn audited(&self) -> (&'static str, String) {
        match self {
            Kept::Apply(prepared) => prepared.audited(),
            Kept::Rollback(prepared) => prepared.audited(),
        }
    }
}

impl From<Prepared> for Kept {
    fn from(prepared: Prepared) -> Self {
        Kept::Apply(prepared)
    }
}

impl From<rollback::Prepared> for Kept {
    fn from(prepared: rollback::Prepared) -> Self {
        Kept::Rollback(prepared)
    }
}

/// What a command will do, as its action planned it.
pub(crate) struct Planned {
    /// What it acts on, and how it runs there.
    pub acts: Acts,
    /// As the audit log names the command and its object.
    pub command: Cow<'static, str>,
    pub target: String,
    pub question: String,
    pub confirm: String,
    /// Whether it takes something away for good.
    pub destructive: bool,
    pub consequences: Vec<String>,
    pub affected: Vec<Affected>,
    /// As [`Plan::command_line`].
    pub command_line: Option<String>,
    pub doing: String,
    pub dry_run: Option<DryRun>,
}

impl Planned {
    /// [`OnContext::previewed`], none for what acts on no context.
    fn previewed(&self) -> Option<&FromPreview> {
        match &self.acts {
            Acts::OnContext(on) => on.previewed.as_ref(),
            Acts::StartsOver { .. } => None,
        }
    }
}

/// What a plan acts on.
pub(crate) enum Acts {
    /// A context, as every command but starting over does.
    OnContext(Box<OnContext>),
    /// Starts over from the person's protection file, as the policy planned
    /// it, at once, and says `done`: it acts on no context, and sends nothing
    /// to a cluster.
    StartsOver {
        start_over: Box<StartOver>,
        done: String,
    },
}

/// What a plan does on its context.
pub(crate) struct OnContext {
    pub context: String,
    /// The space whose last action it is once it starts, which holds its
    /// undo; none for a Reveal, which changes nothing, and for an undo,
    /// which takes its own.
    pub space: Option<String>,
    pub risk: Risk,
    /// The requests it sends that change the cluster, as they go out, for
    /// the policy to decide on before anything is asked.
    pub writes: Vec<Attributes>,
    /// The preview it was made from.
    pub previewed: Option<FromPreview>,
    pub run: Run,
}

/// The preview a plan was made from.
pub(crate) struct FromPreview {
    /// Its object: a newer preview of it drops the plan, or keeps it from
    /// being kept at all while it is still being built.
    pub object: Previewed,
    /// What `start_preview` answered it.
    pub started: u64,
    /// The agent's draft its edit applies, which ends once the plan is
    /// done; none for the person's own edit.
    pub proposed: Option<Proposal>,
}

pub(crate) type Sends = Box<
    dyn FnOnce(RunCx) -> Pin<Box<dyn Future<Output = Result<Finished, IpcError>> + Send>> + Send,
>;

pub(crate) enum Run {
    /// Sends its requests in a task of its own, telling how it goes.
    Sends(Sends),
    /// Changes the context's protection at once, while the context stands
    /// as planned, and says `done`: the policy named its friction and checks
    /// it.
    Protects {
        change: Box<PlannedChange>,
        done: String,
    },
    /// Gives an MCP client the grant it planned, at once, while the context
    /// stands on the connection it was planned on, and says `done`.
    Grants { grant: Box<Granted>, done: String },
}

/// A grant as its plan shows it, on the cluster the context's clients
/// reached as it was planned.
pub(crate) struct Granted {
    pub client: ClientId,
    pub cluster: ClusterDigest,
    pub namespaces: Namespaces,
    pub logs: bool,
}

/// How a run ended.
pub(crate) enum Finished {
    Done(String),
    /// Done, and `revert` puts it back while its undo lasts.
    Undoable {
        text: String,
        revert: Box<Revert>,
    },
    /// Stopped by the person, with the requests that failed before and the
    /// targets that nothing is left to do for.
    Stopped {
        text: String,
        failed: Vec<IpcError>,
        done: Vec<ResourceRef>,
    },
    /// Came to its end with at least one request that failed, as
    /// [`Finished::ended`] makes it. One that failed whole is an [`IpcError`].
    Failed {
        text: String,
        first: IpcError,
        rest: Vec<IpcError>,
        done: Vec<ResourceRef>,
    },
    Revealed {
        value: String,
        binary: bool,
    },
    /// A shell's session, parked until `shell_open` names it.
    Session {
        id: SubscriptionId,
        tty: bool,
        stdin: bool,
        debug: Option<DebugSession>,
    },
}

impl Finished {
    pub(crate) fn stopped(text: String) -> Self {
        Self::Stopped {
            text,
            failed: Vec::new(),
            done: Vec::new(),
        }
    }

    /// The end of a run that nobody stopped: `Done` where nothing `failed`,
    /// else `Failed`, with the targets that nothing is left to do for.
    pub(crate) fn ended(text: String, failed: Vec<IpcError>, done: Vec<ResourceRef>) -> Self {
        let mut failed = failed.into_iter();
        match failed.next() {
            None => Self::Done(text),
            Some(first) => Self::Failed {
                text,
                first,
                rest: failed.collect(),
                done,
            },
        }
    }

    /// What puts it back, if it can be undone.
    pub(crate) fn revert(&self) -> Option<Revert> {
        match self {
            Finished::Undoable { revert, .. } => Some(Revert::clone(revert)),
            _ => None,
        }
    }

    /// The event that tells it, with when its undo ends, and what the
    /// audit log says of it: its outcome, Twigo's sentence, which never holds
    /// a value, and the codes of the requests that failed.
    pub(crate) fn told(
        self,
        undo_until: Option<i64>,
    ) -> (OperationEvent, &'static str, String, Vec<ErrorCode>) {
        match self {
            Finished::Done(text) | Finished::Undoable { text, .. } => (
                OperationEvent::Done {
                    text: text.clone(),
                    undo_until,
                },
                "done",
                text,
                Vec::new(),
            ),
            Finished::Stopped { text, failed, done } => {
                let (event, codes) = match failed.split_first() {
                    None => {
                        let text = text.clone();
                        (OperationEvent::Stopped { text, done }, Vec::new())
                    }
                    Some((first, rest)) => failure(&text, first, rest, done),
                };
                (event, "stopped", text, codes)
            }
            Finished::Failed {
                text,
                first,
                rest,
                done,
            } => {
                let (event, codes) = failure(&text, &first, &rest, done);
                (event, "failed", text, codes)
            }
            Finished::Revealed { value, binary } => (
                OperationEvent::Revealed { value, binary },
                "done",
                "revealed".to_owned(),
                Vec::new(),
            ),
            Finished::Session {
                id,
                tty,
                stdin,
                debug,
            } => (
                OperationEvent::Session {
                    id,
                    tty,
                    stdin,
                    debug,
                },
                "done",
                "opened".to_owned(),
                Vec::new(),
            ),
        }
    }
}

/// The end of a run some of whose requests failed, told as a failure, which
/// waits to be read, and their codes. Their messages quote the server, so they
/// stand after `text` for the window alone.
fn failure(
    text: &str,
    first: &IpcError,
    rest: &[IpcError],
    done: Vec<ResourceRef>,
) -> (OperationEvent, Vec<ErrorCode>) {
    let (mut told, mut codes) = (text.to_owned(), Vec::new());
    for error in iter::once(first).chain(rest) {
        told = format!("{told}; {}", error.message);
        if !codes.contains(&error.code) {
            codes.push(error.code);
        }
    }
    let error = IpcError::new(first.code, told);
    (OperationEvent::Failed { error, done }, codes)
}

type Sender = Box<dyn FnMut(OperationEvent) -> bool + Send>;

/// What a run tells the webview while it goes, and how it hears to stop.
#[derive(Clone)]
pub(crate) struct Progress {
    send: Arc<Mutex<Sender>>,
    stop: watch::Receiver<bool>,
}

impl Progress {
    pub(crate) fn new(send: impl FnMut(OperationEvent) -> bool + Send + 'static) -> (Self, Stop) {
        let (stop, heard) = watch::channel(false);
        let progress = Self {
            send: Arc::new(Mutex::new(Box::new(send))),
            stop: heard,
        };
        (progress, Stop(stop))
    }

    /// Tells how a run goes where a stop keeps nothing from being sent: at
    /// most it ends the wait for what was sent.
    pub(crate) fn running(&self, text: impl Into<String>) {
        self.tell(OperationEvent::Running {
            text: text.into(),
            sending: false,
        });
    }

    /// Tells how a run goes where a stop keeps something from being sent.
    pub(crate) fn sending(&self, text: impl Into<String>) {
        self.tell(OperationEvent::Running {
            text: text.into(),
            sending: true,
        });
    }

    pub(crate) fn tell(&self, event: OperationEvent) {
        // A panic in the webview's closure, the only code that runs under
        // this lock, leaves nothing the next event cannot be sent through.
        (self.send.lock().unwrap_or_else(PoisonError::into_inner))(event);
    }

    /// These `clients` for requests that a stop keeps from going out, wherever
    /// they wait: each ends with `action.stopped` ([`Clients::until`]).
    pub(crate) fn until_stopped(&self, clients: &Clients) -> Clients {
        clients.until(self.stop.clone())
    }

    /// Whether it was asked to stop.
    pub(crate) fn stopping(&self) -> bool {
        *self.stop.borrow()
    }

    /// Ends once it is asked to stop: a run awaits it only where stopping
    /// leaves what it sent standing.
    pub(crate) async fn stopped(&self) {
        let mut stop = self.stop.clone();
        // The sender lives in the bus until the run ends.
        let _ = stop.wait_for(|stop| *stop).await;
    }
}

/// Asks a run to stop.
pub(crate) struct Stop(watch::Sender<bool>);

impl Stop {
    fn stop(&self) {
        self.0.send_replace(true);
    }
}

/// A plan as it waits to run.
struct Waiting {
    pub planned: Planned,
    pub friction: Friction,
    pub since: Instant,
    /// The connection of its context it was planned for, so it runs there
    /// only: that of the clients it read with, of the preview it was made
    /// from or of the action its undo puts back; the context's as it planned
    /// where it read nothing.
    pub connection: Option<Connection>,
}

enum Entry {
    Waiting(Box<Waiting>),
    Running(Stop),
}

/// A page's plans, its previews and the newest preview of each object, which
/// end with the page (`Window::end`), so a page runs only its own.
#[derive(Default)]
pub(crate) struct Plans {
    entries: HashMap<PlanId, Entry>,
    /// What each preview prepared, with the preview it came from, until a
    /// plan takes it or a newer preview of the same object starts.
    previews: HashMap<PreviewId, (Kept, FromPreview)>,
    /// The newest preview started of each object, so an older one that
    /// finishes later keeps nothing.
    started: HashMap<Previewed, u64>,
    next_started: u64,
}

impl Plans {
    /// Stops the runs of a page that ended; what waits drops with them.
    pub(crate) fn stop(self) {
        for entry in self.entries.into_values() {
            if let Entry::Running(stop) = entry {
                stop.stop();
            }
        }
    }
}

/// What keeps the plans of each page and runs them: the policy, which
/// decides on each and records them in the audit log, the clients of each
/// context, and each space's undo.
pub(crate) struct Bus {
    next_plan: AtomicU32,
    next_preview: AtomicU32,
    policy: Arc<Policy>,
    /// What makes a change of protection and starts over.
    steward: Arc<Steward>,
    clients: ContextClients,
    undos: Arc<Undos>,
    /// What hears that a grant was given.
    agents: Arc<Agents>,
}

impl Bus {
    pub(crate) fn new(
        steward: Arc<Steward>,
        clients: ContextClients,
        undos: Arc<Undos>,
        agents: Arc<Agents>,
    ) -> Self {
        Self {
            next_plan: AtomicU32::new(0),
            next_preview: AtomicU32::new(0),
            policy: Arc::clone(steward.policy()),
            steward,
            clients,
            undos,
            agents,
        }
    }

    /// What makes an MCP client and changes its grants, as the window asks.
    pub(crate) fn steward(&self) -> &Steward {
        &self.steward
    }

    /// What a plan `window` asks for is made with, since planning may wait
    /// on the network.
    pub(crate) fn plan<'a>(&'a self, window: &'a Window) -> PlanCx<'a> {
        PlanCx {
            bus: self,
            window,
            connection: None,
        }
    }

    /// Keeps a plan made with `cx` to run once the policy lets its whole
    /// list, which may hold writes its reads added, with the friction it asks
    /// for: on its context, what its risk asks for in what the context lets
    /// through now, and for a change of protection or a start over what the
    /// policy planned.
    pub(crate) fn keep(&self, cx: PlanCx<'_>, planned: Planned) -> Result<Plan, IpcError> {
        let PlanCx {
            window, connection, ..
        } = cx;
        if let Acts::OnContext(on) = &planned.acts {
            self.authorize(&on.context, &planned.command, &planned.target, &on.writes)?;
        }
        let (context, friction, connection) = match &planned.acts {
            Acts::OnContext(on) => {
                let connection = connection.unwrap_or_else(|| self.policy.connection(&on.context));
                let access = self.policy.access(&on.context);
                let friction = match &on.run {
                    Run::Protects { change, .. } => change.friction().clone(),
                    Run::Sends(_) | Run::Grants { .. } => {
                        friction::friction(&on.risk, &on.context, &access)
                    }
                };
                let context = PlanContext {
                    name: on.context.clone(),
                    environment: access.environment,
                    mode: access.mode,
                };
                (Some(context), friction, connection)
            }
            Acts::StartsOver { start_over, .. } => (None, start_over.friction().clone(), None),
        };
        let id = PlanId(self.next_plan.fetch_add(1, Ordering::Relaxed) + 1);
        let mut page = window.page();
        if window.ended() {
            return Err(IpcError::new(
                ErrorCode::WindowGone,
                "the page that asked for the plan is gone",
            ));
        }
        let plans = &mut page.plans;
        if let Some(from) = planned.previewed()
            && plans.started.get(&from.object) != Some(&from.started)
        {
            return Err(IpcError::new(
                ErrorCode::BusPreviewReplaced,
                "a newer preview of this object replaced this one",
            ));
        }
        let plan = Plan {
            id,
            context,
            friction: friction.clone(),
            question: planned.question.clone(),
            confirm: planned.confirm.clone(),
            destructive: planned.destructive,
            consequences: planned.consequences.clone(),
            affected: planned.affected.clone(),
            command_line: planned.command_line.clone(),
            doing: planned.doing.clone(),
            dry_run: planned.dry_run.clone(),
        };
        plans.entries.insert(
            id,
            Entry::Waiting(Box::new(Waiting {
                planned,
                friction,
                since: Instant::now(),
                connection,
            })),
        );
        Ok(plan)
    }

    /// Starts a preview of an object: an older one is good only for the
    /// diff it answered, so it stops being runnable now, whether it is kept
    /// or a plan made from it waits, whatever this one answers. Returns the
    /// `started` of the [`FromPreview`] that `keep_preview` asks for.
    pub(crate) fn start_preview(&self, window: &Window, object: &Previewed) -> u64 {
        let mut page = window.page();
        let plans = &mut page.plans;
        plans.next_started += 1;
        let started = plans.next_started;
        plans.previews.retain(|_, (_, from)| from.object != *object);
        plans.entries.retain(|_, entry| {
            !matches!(entry, Entry::Waiting(waiting) if waiting.planned.previewed().is_some_and(|from| from.object == *object))
        });
        plans.started.insert(object.clone(), started);
        started
    }

    /// The clients a preview dry-runs with where the gate may take its dry
    /// run for `write` by the time it goes, as to a subresource or a group
    /// outside kube-apiserver's own: they let that dry run through, as a
    /// plan's let what it lists, and not the same request without `dryRun`.
    pub(crate) fn previewing(&self, clients: &Clients, write: &Attributes) -> Clients {
        clients.planned(&self.steward, std::slice::from_ref(write))
    }

    /// Keeps what the preview `from` prepared, unless a newer preview of its
    /// object has started since.
    pub(crate) fn keep_preview(
        &self,
        window: &Window,
        from: FromPreview,
        prepared: impl Into<Kept>,
    ) -> Result<PreviewId, IpcError> {
        let id = PreviewId(self.next_preview.fetch_add(1, Ordering::Relaxed) + 1);
        let mut page = window.page();
        if window.ended() {
            return Err(IpcError::new(
                ErrorCode::WindowGone,
                "the page that asked for the preview is gone",
            ));
        }
        let plans = &mut page.plans;
        if plans.started.get(&from.object) != Some(&from.started) {
            return Err(IpcError::new(
                ErrorCode::BusPreviewReplaced,
                "a newer preview of this object replaced this one",
            ));
        }
        plans.previews.insert(id, (prepared.into(), from));
        Ok(id)
    }

    /// Takes what a preview prepared, so none is applied twice, with the
    /// preview it came from, once `allowed` lets it; refused previews stay
    /// for their page.
    fn take_preview(
        &self,
        window: &Window,
        id: PreviewId,
        allowed: impl FnOnce(&Kept) -> Result<(), IpcError>,
    ) -> Result<(Kept, FromPreview), IpcError> {
        let mut page = window.page();
        let previews = &mut page.plans.previews;
        let Some((prepared, _)) = previews.get(&id) else {
            return Err(IpcError::new(
                ErrorCode::BusNotWaiting,
                format!("no preview {} waits for its plan", id.0),
            ));
        };
        allowed(prepared)?;
        Ok(previews.remove(&id).expect("found in it"))
    }

    /// Takes a plan that waits to run, so none runs twice.
    fn take(&self, window: &Window, id: PlanId) -> Result<Box<Waiting>, IpcError> {
        let entries = &mut window.page().plans.entries;
        if !matches!(entries.get(&id), Some(Entry::Waiting(_))) {
            return Err(IpcError::new(
                ErrorCode::BusNotWaiting,
                format!("no plan {} waits to run", id.0),
            ));
        }
        let Some(Entry::Waiting(waiting)) = entries.remove(&id) else {
            unreachable!("looked at under the same lock");
        };
        Ok(waiting)
    }

    /// Notes a plan as running, so a cancel or its page's end stops it;
    /// refused once the page ended since it was taken.
    fn run(&self, window: &Window, id: PlanId, stop: Stop) -> Result<(), IpcError> {
        let mut page = window.page();
        if window.ended() {
            return Err(IpcError::new(
                ErrorCode::WindowGone,
                "the page that ran the plan is gone",
            ));
        }
        page.plans.entries.insert(id, Entry::Running(stop));
        Ok(())
    }

    /// Drops a plan that waits, or stops one that runs.
    pub(crate) fn cancel(&self, window: &Window, id: PlanId) {
        let entries = &mut window.page().plans.entries;
        match entries.get(&id) {
            Some(Entry::Waiting(_)) => {
                entries.remove(&id);
            }
            Some(Entry::Running(stop)) => stop.stop(),
            None => {}
        }
    }

    /// Runs a plan once its friction is met, whose events go through `send`;
    /// a run that sends goes in a task of its own, so this needs the runtime.
    pub(crate) fn execute(
        self: &Arc<Self>,
        window: &Window,
        request: Execute,
        send: impl FnMut(OperationEvent) -> bool + Send + 'static,
    ) -> Result<(), IpcError> {
        let waiting = self.take(window, request.plan)?;
        let Waiting {
            planned,
            friction: planned_friction,
            since,
            connection,
        } = *waiting;
        let typed = request.typed.as_deref();
        let on = match planned.acts {
            Acts::OnContext(on) => *on,
            Acts::StartsOver { start_over, done } => {
                self.start_over(&start_over, typed)?;
                done_at_once(send, done);
                return Ok(());
            }
        };
        let access = self.stands(
            &on,
            connection,
            &planned.command,
            &planned.target,
            &planned_friction,
        )?;
        let OnContext {
            context,
            space,
            writes,
            previewed,
            run,
            ..
        } = on;
        let run = match run {
            Run::Sends(run) => run,
            Run::Protects { change, done } => {
                self.protect(&change, typed)?;
                done_at_once(send, done);
                return Ok(());
            }
            Run::Grants { grant, done } => {
                friction::met(&planned_friction, since, typed)
                    .map_err(|unmet| errors::unmet(&unmet))?;
                self.steward
                    .give(
                        grant.client,
                        &context,
                        grant.cluster,
                        grant.namespaces,
                        grant.logs,
                    )
                    .map_err(|error| grants::refused(&error))?;
                self.agents.granted(grant.client, &context);
                done_at_once(send, done);
                return Ok(());
            }
        };
        friction::met(&planned_friction, since, typed).map_err(|unmet| errors::unmet(&unmet))?;
        self.authorize(&context, &planned.command, &planned.target, &writes)?;

        let (progress, stop) = Progress::new(send);
        self.run(window, request.plan, stop)?;
        let proposed = previewed.and_then(|from| from.proposed);
        let confirmed = self.policy.audit().confirmed(
            &context,
            &planned.command,
            &planned.target,
            access.mode,
            &planned_friction,
            proposed.as_ref(),
        );
        let (bus, page) = (Arc::clone(self), window.weak());
        let command = planned.command;
        let ticket = space.as_deref().map(|space| self.undos.started(space));
        let cx = RunCx {
            progress: progress.clone(),
            context: context.clone(),
            connection,
            clients: Arc::clone(&self.clients),
            steward: Arc::clone(&self.steward),
            writes,
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "an item: the plan runs under contain; a panic ends it `Failed` with `internal.panic` and an `ended` line in the audit log, and it is never retried"
        )]
        tokio::spawn(async move {
            // A panic ends the plan as failed here, with the undo and the bus
            // entry freed. A plan is never retried: a write must not go out
            // twice.
            let ended = twigo_panic::contain("plan run", run(cx))
                .await
                .unwrap_or_else(|_| Err(IpcError::panicked("this run")));
            let undo_until = space.zip(ticket).and_then(|(space, ticket)| {
                let revert = ended.as_ref().ok().and_then(Finished::revert);
                bus.undos
                    .ended(&space, ticket, revert.map(|revert| (revert, connection)))
            });
            let (event, outcome, message, codes) = match ended {
                Ok(finished) => {
                    let (event, outcome, message, codes) = finished.told(undo_until);
                    (event, outcome, Some(message), codes)
                }
                Err(error) => {
                    let code = error.code;
                    let done = Vec::new();
                    let event = OperationEvent::Failed { error, done };
                    (event, "failed", None, vec![code])
                }
            };
            if let Some(code) = codes.first() {
                tracing::info!(%context, %command, outcome, %code, "a command ended in error");
            }
            confirmed.ended(outcome, message.as_deref(), &codes);
            if let Some(proposed) = proposed.filter(|_| outcome == "done") {
                bus.agents.end_draft(proposed.draft);
            }
            progress.tell(event);
            if let Some(window) = page.upgrade() {
                window.page().plans.entries.remove(&request.plan);
            }
        });
        Ok(())
    }

    /// What a plan's context lets through now, as `on` runs there: refused
    /// where it names another cluster than `connection`, the one the plan was
    /// made for, or asks for more than `planned_friction` now, which the
    /// audit log records.
    fn stands(
        &self,
        on: &OnContext,
        connection: Option<Connection>,
        command: &str,
        target: &str,
        planned_friction: &Friction,
    ) -> Result<ContextAccess, IpcError> {
        let context = &on.context;
        if self.policy.connection(context) != connection {
            return Err(IpcError::new(
                ErrorCode::ActionClusterChanged,
                format!(
                    "{context} names another cluster now than when Twigo asked, so it sent nothing"
                ),
            ));
        }
        let access = self.policy.access(context);
        let asked = friction::friction(&on.risk, context, &access);
        if !covers(planned_friction, &asked) {
            self.policy.audit().friction_refused(
                context,
                &access,
                command,
                target,
                planned_friction,
                &asked,
            );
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
    /// it by typing `typed`; the policy checks that against what it planned
    /// and records it in the audit log, in place of the bus's lines.
    fn start_over(&self, start_over: &StartOver, typed: Option<&str>) -> Result<(), IpcError> {
        self.steward
            .start_over(start_over, typed)
            .map_err(|error| match error {
                NotMade::Unmet(unmet) => errors::unmet(&unmet),
                NotMade::Refused(error) => actions::start_over_refused(&self.policy, &error),
            })
    }

    /// Makes a change of protection a person confirmed by typing `typed`,
    /// while the context stands as it was planned; the policy checks that
    /// against what it planned, keeps it and records it in the audit log, in
    /// place of the bus's lines.
    fn protect(&self, change: &PlannedChange, typed: Option<&str>) -> Result<(), IpcError> {
        self.steward
            .change(change, typed)
            .map_err(|error| match error {
                NotMade::Unmet(unmet) => errors::unmet(&unmet),
                NotMade::Refused(error) => {
                    actions::refused(&self.policy, change.context(), change.change(), &error)
                }
            })
    }

    /// Whether the clients of a plan that lists `writes` may send them on
    /// `context` now. A command the gate refuses leaves one `refused` line in
    /// the audit log, not one per write.
    fn authorize(
        &self,
        context: &str,
        command: &str,
        target: &str,
        writes: &[Attributes],
    ) -> Result<(), IpcError> {
        for write in writes {
            if let Some(blocked) = self.policy.blocked(context, write, Actor::Ui) {
                self.policy
                    .audit()
                    .gate_refused(context, command, target, &blocked);
                return Err(IpcError::from(*blocked));
            }
        }
        Ok(())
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

#[cfg(test)]
mod tests;
