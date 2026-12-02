//! The command bus (ARCHITECTURE 5.1, 6.4). A command that changes a cluster
//! or shows secret-grade data is planned first: what it will do, in words and
//! as kubectl, and the friction that what it risks asks for in the context's
//! mode, or for a start over, which acts on no context, the protection file's
//! name typed. The webview draws the friction and runs the plan by its id,
//! with what proves the friction was met: the typed name, the countdown
//! passed. A plan runs once, from the window it was made for, on the cluster
//! it was planned on; the policy decides again as it starts, and the gate
//! below every client as each request goes out.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::future::BoxFuture;
use tokio::sync::watch;
use tokio::time::Instant;
use twigo_ipc::{
    Affected, ContextAccess, ErrorCode, Execute, Friction, IpcError, OperationEvent, Plan,
    PlanContext, PlanId, PreviewId, SubscriptionId,
};
use twigo_kube::client::Clients;
use twigo_policy::friction::{self, Risk, covers};
use twigo_policy::{Actor, Attributes, Connection, Entry as Line, On, PlannedChange, Policy, Why};

use crate::actions::undo::{Revert, Undos};
use crate::actions::{self, Prepared};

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

/// What a command will do, as its action planned it.
pub(crate) struct Planned {
    /// What it acts on, and how it runs there.
    pub acts: Acts,
    /// As the audit log names the command and its object.
    pub command: &'static str,
    pub target: String,
    pub question: String,
    pub confirm: String,
    /// Whether it takes something away for good.
    pub destructive: bool,
    pub consequences: Vec<String>,
    pub affected: Vec<Affected>,
    /// None for what only Twigo does, such as a change of a context's mode.
    pub command_line: Option<String>,
    pub doing: String,
}

impl Planned {
    /// [`OnContext::previewed`], none for what acts on no context.
    fn previewed(&self) -> Option<&(Previewed, u64)> {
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
    /// Starts over from the person's protection file, by its `name`, at
    /// once, and says `done`: it acts on no context, and sends nothing to a
    /// cluster.
    StartsOver { name: String, done: String },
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
    /// The object of the preview it was made from, with what `start_preview`
    /// answered that preview: a newer preview of it drops the plan, or
    /// keeps it from being kept at all while it is still being built.
    pub previewed: Option<(Previewed, u64)>,
    pub run: Run,
}

pub(crate) type Sends = Box<
    dyn FnOnce(RunCx) -> Pin<Box<dyn Future<Output = Result<Finished, IpcError>> + Send>> + Send,
>;

pub(crate) enum Run {
    /// Sends its requests in a task of its own, telling how it goes.
    Sends(Sends),
    /// Changes the context's protection at once, while the context stands
    /// as planned, and says `done`.
    Protects {
        change: Box<PlannedChange>,
        done: String,
    },
}

/// How a run ended.
pub(crate) enum Finished {
    Done(String),
    /// Done, and `revert` puts it back while its undo lasts.
    Undoable {
        text: String,
        revert: Box<Revert>,
    },
    /// Stopped by the person. `failed` holds the requests that failed
    /// before: their messages quote the server, so the window is told them
    /// after `text` and the audit log records their codes alone.
    Stopped {
        text: String,
        failed: Vec<IpcError>,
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
    },
}

impl Finished {
    pub(crate) fn stopped(text: String) -> Self {
        Self::Stopped {
            text,
            failed: Vec::new(),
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
            Finished::Stopped { text, failed } => {
                let mut codes = Vec::new();
                for error in &failed {
                    if !codes.contains(&error.code) {
                        codes.push(error.code);
                    }
                }
                let told = failed.iter().fold(text.clone(), |told, error| {
                    format!("{told}; {}", error.message)
                });
                (
                    OperationEvent::Stopped { text: told },
                    "stopped",
                    text,
                    codes,
                )
            }
            Finished::Revealed { value, binary } => (
                OperationEvent::Revealed { value, binary },
                "done",
                "revealed".to_owned(),
                Vec::new(),
            ),
            Finished::Session { id, tty, stdin } => (
                OperationEvent::Session { id, tty, stdin },
                "done",
                "opened".to_owned(),
                Vec::new(),
            ),
        }
    }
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

    pub(crate) fn running(&self, text: impl Into<String>) {
        self.tell(OperationEvent::Running { text: text.into() });
    }

    pub(crate) fn tell(&self, event: OperationEvent) {
        // A panic in the webview's closure, the only code that runs under
        // this lock, leaves nothing the next event cannot be sent through.
        (self.send.lock().unwrap_or_else(PoisonError::into_inner))(event);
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
pub(crate) struct Waiting {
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

/// Every window's plans, keyed by the window and the plan, so a window runs
/// only its own and a reload drops its own, and what keeps and runs them:
/// the policy, which decides on each and records them in the audit log, the
/// clients of each context, and each space's undo.
pub(crate) struct Bus {
    inner: Mutex<Inner>,
    policy: Arc<Policy>,
    clients: ContextClients,
    undos: Arc<Undos>,
}

#[derive(Default)]
struct Inner {
    next: u32,
    next_preview: u32,
    next_started: u64,
    windows: HashMap<String, Window>,
}

#[derive(Default)]
struct Window {
    /// Counts the drops, so a plan a dropped page asked for is not kept.
    generation: u64,
    entries: HashMap<PlanId, Entry>,
    /// What each preview prepared, with what `start_preview` answered it,
    /// until a plan takes it or a newer preview of the same object starts.
    previews: HashMap<PreviewId, (Prepared, u64)>,
    /// The newest preview started of each object, so an older one that
    /// finishes later keeps nothing.
    started: HashMap<Previewed, u64>,
}

/// Where a window stood when it asked for a plan, which may wait on the
/// network.
pub(crate) struct Ticket {
    window: String,
    generation: u64,
}

impl Bus {
    pub(crate) fn new(policy: Arc<Policy>, clients: ContextClients, undos: Arc<Undos>) -> Self {
        Self {
            inner: Mutex::default(),
            policy,
            clients,
            undos,
        }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("bus lock")
    }

    pub(crate) fn ticket(&self, window: &str) -> Ticket {
        let generation = self
            .inner()
            .windows
            .get(window)
            .map_or(0, |window| window.generation);
        Ticket {
            window: window.to_owned(),
            generation,
        }
    }

    /// What a plan a window asks for is made with, from where the window
    /// stands now, since planning may wait on the network.
    pub(crate) fn plan(&self, window: &str) -> PlanCx<'_> {
        PlanCx {
            bus: self,
            ticket: self.ticket(window),
            connection: None,
        }
    }

    /// Keeps a plan made with `cx` to run once the policy lets its whole
    /// list, which may hold writes its reads added, with the friction it asks
    /// for: on its context, what its risk asks for in what the context lets
    /// through now.
    pub(crate) fn keep(&self, cx: PlanCx<'_>, planned: Planned) -> Result<Plan, IpcError> {
        let PlanCx {
            ticket, connection, ..
        } = cx;
        if let Acts::OnContext(on) = &planned.acts {
            self.authorize(&on.context, planned.command, &planned.target, &on.writes)?;
        }
        let (context, friction, connection) = match &planned.acts {
            Acts::OnContext(on) => {
                let connection = connection.unwrap_or_else(|| self.policy.connection(&on.context));
                let access = self.policy.access(&on.context);
                let friction = friction::friction(&on.risk, &on.context, &access);
                let context = PlanContext {
                    name: on.context.clone(),
                    environment: access.environment,
                    mode: access.mode,
                };
                (Some(context), friction, connection)
            }
            Acts::StartsOver { name, .. } => (None, friction::start_over(name), None),
        };
        let mut inner = self.inner();
        inner.next += 1;
        let id = PlanId(inner.next);
        let window = inner.windows.entry(ticket.window).or_default();
        if window.generation != ticket.generation {
            return Err(IpcError::new(
                ErrorCode::WindowGone,
                "the page that asked for the plan is gone",
            ));
        }
        if let Some((object, started)) = planned.previewed()
            && window.started.get(object) != Some(started)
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
        };
        window.entries.insert(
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
    /// or a plan made from it waits, whatever this one answers. Returns what
    /// `keep_preview` asks for.
    pub(crate) fn start_preview(&self, window: &str, object: &Previewed) -> u64 {
        let mut inner = self.inner();
        inner.next_started += 1;
        let started = inner.next_started;
        let window = inner.windows.entry(window.to_owned()).or_default();
        window
            .previews
            .retain(|_, (kept, _)| kept.object != *object);
        window.entries.retain(|_, entry| {
            !matches!(entry, Entry::Waiting(waiting) if waiting.planned.previewed().is_some_and(|(previewed, _)| previewed == object))
        });
        window.started.insert(object.clone(), started);
        started
    }

    /// Keeps what a preview prepared, unless a newer preview of the object
    /// has started since.
    pub(crate) fn keep_preview(
        &self,
        ticket: &Ticket,
        started: u64,
        prepared: Prepared,
    ) -> Result<PreviewId, IpcError> {
        let mut inner = self.inner();
        inner.next_preview += 1;
        let id = PreviewId(inner.next_preview);
        let window = inner.windows.entry(ticket.window.clone()).or_default();
        if window.generation != ticket.generation {
            return Err(IpcError::new(
                ErrorCode::WindowGone,
                "the page that asked for the preview is gone",
            ));
        }
        if window.started.get(&prepared.object) != Some(&started) {
            return Err(IpcError::new(
                ErrorCode::BusPreviewReplaced,
                "a newer preview of this object replaced this one",
            ));
        }
        window.previews.insert(id, (prepared, started));
        Ok(id)
    }

    /// Takes what a preview prepared, so none is applied twice, with what
    /// `start_preview` answered it, once `allowed` lets it; refused previews
    /// stay for their window.
    pub(crate) fn take_preview(
        &self,
        window: &str,
        id: PreviewId,
        allowed: impl FnOnce(&Prepared) -> Result<(), IpcError>,
    ) -> Result<(Prepared, u64), IpcError> {
        let mut inner = self.inner();
        let held = inner.windows.get_mut(window);
        let Some((prepared, _)) = held.as_ref().and_then(|held| held.previews.get(&id)) else {
            return Err(IpcError::new(
                ErrorCode::BusNotWaiting,
                format!("no preview {} waits to apply", id.0),
            ));
        };
        allowed(prepared)?;
        Ok(held
            .expect("found in it")
            .previews
            .remove(&id)
            .expect("found in it"))
    }

    /// Takes a plan that waits to run, so none runs twice, and where its
    /// window stood.
    pub(crate) fn take(
        &self,
        window: &str,
        id: PlanId,
    ) -> Result<(Box<Waiting>, Ticket), IpcError> {
        let mut inner = self.inner();
        let held = inner.windows.get_mut(window).and_then(|held| {
            matches!(held.entries.get(&id), Some(Entry::Waiting(_))).then_some(held)
        });
        let Some(held) = held else {
            return Err(IpcError::new(
                ErrorCode::BusNotWaiting,
                format!("no plan {} waits to run", id.0),
            ));
        };
        let Some(Entry::Waiting(waiting)) = held.entries.remove(&id) else {
            unreachable!("looked at under the same lock");
        };
        let ticket = Ticket {
            window: window.to_owned(),
            generation: held.generation,
        };
        Ok((waiting, ticket))
    }

    /// Notes a plan as running, so a cancel or the window's drop stops it;
    /// refused once the window was dropped since it was taken.
    pub(crate) fn run(&self, ticket: Ticket, id: PlanId, stop: Stop) -> Result<(), IpcError> {
        let mut inner = self.inner();
        let window = inner.windows.entry(ticket.window).or_default();
        if window.generation != ticket.generation {
            return Err(IpcError::new(
                ErrorCode::WindowGone,
                "the page that ran the plan is gone",
            ));
        }
        window.entries.insert(id, Entry::Running(stop));
        Ok(())
    }

    pub(crate) fn ended(&self, window: &str, id: PlanId) {
        if let Some(window) = self.inner().windows.get_mut(window) {
            window.entries.remove(&id);
        }
    }

    /// Drops a plan that waits, or stops one that runs.
    pub(crate) fn cancel(&self, window: &str, id: PlanId) {
        let mut inner = self.inner();
        let Some(entries) = inner
            .windows
            .get_mut(window)
            .map(|window| &mut window.entries)
        else {
            return;
        };
        match entries.get(&id) {
            Some(Entry::Waiting(_)) => {
                entries.remove(&id);
            }
            Some(Entry::Running(stop)) => stop.stop(),
            None => {}
        }
    }

    /// Drops a reloading or closing window's plans and stops its runs.
    pub(crate) fn drop_window(&self, window: &str) {
        let dropped = {
            let mut inner = self.inner();
            let window = inner.windows.entry(window.to_owned()).or_default();
            window.generation += 1;
            window.previews.clear();
            window.started.clear();
            std::mem::take(&mut window.entries)
        };
        for entry in dropped.into_values() {
            if let Entry::Running(stop) = entry {
                stop.stop();
            }
        }
    }

    /// Runs a plan once its friction is met, whose events go through `send`;
    /// a run that sends goes in a task of its own, so this needs the runtime.
    pub(crate) fn execute(
        self: &Arc<Self>,
        window: &str,
        request: Execute,
        send: impl FnMut(OperationEvent) -> bool + Send + 'static,
    ) -> Result<(), IpcError> {
        let (waiting, ticket) = self.take(window, request.plan)?;
        let Waiting {
            planned,
            friction: planned_friction,
            since,
            connection,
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
        let access = self.stands(
            &on,
            connection,
            planned.command,
            &planned.target,
            &planned_friction,
        )?;
        met(&planned_friction, since, request.typed.as_deref())?;
        self.authorize(&on.context, planned.command, &planned.target, &on.writes)?;
        let OnContext {
            context,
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
        self.run(ticket, request.plan, stop)?;
        self.policy.audit().record(&Line::Confirmed {
            context: &context,
            command: planned.command,
            target: &planned.target,
            mode: access.mode,
            friction: &planned_friction,
        });
        let (bus, window) = (Arc::clone(self), window.to_owned());
        let (command, target) = (planned.command, planned.target);
        let ticket = space.as_deref().map(|space| self.undos.started(space));
        let cx = RunCx {
            progress: progress.clone(),
            context: context.clone(),
            connection,
            clients: Arc::clone(&self.clients),
        };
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
                    (OperationEvent::Failed { error }, "failed", None, vec![code])
                }
            };
            if let Some(code) = codes.first() {
                tracing::info!(%context, command, outcome, %code, "a command ended in error");
            }
            bus.policy.audit().record(&Line::Ended {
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
            self.policy.audit().record(&Line::Refused {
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
            .map_err(|error| actions::start_over_refused(&self.policy, &error))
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
            .map_err(|error| actions::refused(&self.policy, context, change.change, &error))
    }

    /// Whether the UI may send `writes` on `context` now. A command the gate
    /// refuses leaves one `refused` line in the audit log, not one per write.
    fn authorize(
        &self,
        context: &str,
        command: &str,
        target: &str,
        writes: &[Attributes],
    ) -> Result<(), IpcError> {
        for write in writes {
            if let Err(blocked) = self.policy.authorize(context, write, Actor::Ui) {
                self.policy
                    .audit()
                    .gate_refused(context, command, target, &blocked);
                return Err(IpcError::from(*blocked));
            }
        }
        Ok(())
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

#[cfg(test)]
mod tests;
