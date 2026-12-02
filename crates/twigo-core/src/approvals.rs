//! The approval broker (ARCHITECTURE 6.4): a process's write or exec through
//! the policy proxy in a `guarded` context waits while the page its token
//! names asks the person, and goes on with the approval they gave, which the
//! gate in the actor's clients reads. A terminal gets "once" and "for 15
//! minutes", which the policy offers and mints; every delete asks, with the
//! context's name typed. A page that follows no asks or has ended, or a
//! process with none, is denied at once.
//!
//! On a context nobody marked the ask is what the context is: the type the
//! person answers marks it, and the request meets the gate anew.

pub(crate) mod detail;

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use jiff::{SignedDuration, Timestamp};
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;
use twigo_ipc::{
    AnswerApproval, ApprovalAnswer, ApprovalAsk, ApprovalDetail, ApprovalEvent, ApprovalId,
    BlockReason, Blocked, Environment, ErrorCode, IpcError, Mode, ModeSource,
};
use twigo_policy::{Actor, Approval, Asked, Attributes, Connection, LASTING, Policy, Steward};

use crate::catalog::Contexts;
use crate::errors;
use crate::proxy::{Changes, Digest, Holder};
use crate::windows::{Followers, Unfollow, WindowId};

/// How long one answer covers a request's repeats: kubectl repeats a refused
/// upgrade over SPDY after WebSocket, and a write after each `429`, for up
/// to about 10 s ([`checkWait`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/client-go/rest/with_retry.go#L309-L318)).
const REPEATS: SignedDuration = SignedDuration::from_secs(15);
/// The longest `generateName` the server keeps whole in a name it generates.
const GENERATED_BASE: usize = 58;

pub(crate) struct Approvals {
    policy: Arc<Policy>,
    /// What marks a context and mints an approval.
    steward: Arc<Steward>,
    catalog: watch::Receiver<Option<Arc<Contexts>>>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    followers: Followers<ApprovalEvent>,
    asks: BTreeMap<u32, Pending>,
    /// By process and context.
    grants: HashMap<(u64, String), Grant>,
    repeats: HashMap<Digest, Repeat>,
    next: u32,
    /// Numbers each "once", so that a request gives back or uses up only
    /// its own.
    onces: u64,
}

impl State {
    /// What covers `repeat` at `now`. The wall clock, as the gate's for an
    /// unlock, runs on while the machine sleeps, which `Instant` on macOS
    /// does not.
    fn cover(&mut self, repeat: &Digest, now: Timestamp) -> Option<&mut Cover> {
        self.repeats.retain(|_, held| held.until > now);
        self.repeats.get_mut(repeat).map(|held| &mut held.cover)
    }

    /// `cover` for the repeats of `repeat` from `now` on.
    fn cover_repeats(&mut self, repeat: Digest, cover: Cover, now: Timestamp) {
        let until = now.saturating_add(REPEATS).unwrap_or(Timestamp::MAX);
        self.repeats.insert(repeat, Repeat { until, cover });
    }
}

type Follower = Box<dyn FnMut(ApprovalEvent) -> bool + Send>;

struct Pending {
    window: WindowId,
    process: u64,
    /// Its token's connection.
    connection: Connection,
    /// Its process's end, which refuses an answer that comes after it.
    ended: CancellationToken,
    delete: bool,
    ask: ApprovalAsk,
    audited: Audited,
    resolve: oneshot::Sender<Resolution>,
}

/// What the audit log names of an ask's request: never a value or a token.
struct Audited {
    context: String,
    actor: Actor,
    process: Arc<str>,
    verb: String,
    target: String,
}

enum Resolution {
    Denied,
    Once,
    /// A grant "for 15 minutes" covers it with this approval: the person's
    /// answer to it, or to another ask of its process on its context.
    Granted(Approval),
    /// The page that would answer ended.
    Nobody,
    /// The person said what the context is: its request meets the gate
    /// anew.
    Marked,
}

/// "For 15 minutes", which holds only while the context's mode, where it
/// comes from and its connection stay what they were: a change that went
/// back again ends it too.
struct Grant {
    approval: Approval,
    mode: Mode,
    source: ModeSource,
    connection: Connection,
    /// [`Policy::changes_of`] the context when it was given.
    changes: u64,
    /// [`Policy::revision`] of the context when it was given.
    revision: Option<u64>,
}

struct Repeat {
    until: Timestamp,
    cover: Cover,
}

enum Cover {
    /// Every repeat, in these words.
    Denied(String),
    /// The approval the person gave, for the repeats it covers, one at a
    /// time: a request takes it as it is sent and gives it back only when it
    /// did not reach the server, after the proxy's own `429` or a pod's
    /// stream answered other than `101`.
    Once {
        approval: Approval,
        id: u64,
        taken: bool,
    },
}

/// A request the gate would stop for want of an approval, or because nobody
/// has said what its context is.
pub(crate) struct Asking<'a> {
    pub holder: &'a Holder,
    pub attributes: &'a Attributes,
    /// The gate's words for it, should no page ask.
    pub blocked: Box<Blocked>,
    pub repeat: Digest,
    /// The client's `Kubectl-Command`: a label, never checked.
    pub command: Option<String>,
    pub impersonate: Option<String>,
}

pub(crate) enum Outcome<'a> {
    /// Send it with `approval`, holding the "once" it took, if any.
    Approved {
        approval: Approval,
        once: Option<Once<'a>>,
    },
    /// Not sent, in these words.
    Denied(String),
    /// The context's access changed while it waited, so that the ask no
    /// longer fits it, or the person said what the context is: the request
    /// meets the gate anew.
    Again,
    /// The context names another cluster now.
    Moved,
    /// The process's handle dropped.
    Ended,
}

impl Approvals {
    pub(crate) fn new(
        steward: Arc<Steward>,
        catalog: watch::Receiver<Option<Arc<Contexts>>>,
    ) -> Self {
        Self {
            policy: Arc::clone(steward.policy()),
            steward,
            catalog,
            state: Mutex::default(),
        }
    }

    /// Asks the person, unless an answer or a grant covers the request
    /// already; `detail` is awaited only when an ask goes out.
    pub(crate) async fn decide(
        &self,
        asking: Asking<'_>,
        detail: impl Future<Output = ApprovalDetail>,
    ) -> Outcome<'_> {
        let Asking {
            holder, attributes, ..
        } = &asking;
        let context = holder.context.as_str();
        let delete = attributes.deletes;
        // Before the detail's dry run, which a change may outlast.
        let changes = Changes::new(&self.policy, &self.catalog);
        {
            let mut state = self.state();
            match state.cover(&asking.repeat, Timestamp::now()) {
                Some(Cover::Denied(message)) => return Outcome::Denied(message.clone()),
                Some(Cover::Once {
                    approval,
                    id,
                    taken,
                }) if !*taken
                    && approval.covers(context, holder.actor, attributes, Timestamp::now()) =>
                {
                    *taken = true;
                    return Outcome::Approved {
                        approval: approval.clone(),
                        once: Some(Once::taken(self, asking.repeat, *id)),
                    };
                }
                Some(Cover::Once { .. }) | None => {}
            }
            if let Some(approval) = self.lasting(&state, holder, attributes) {
                return Outcome::Approved {
                    approval,
                    once: None,
                };
            }
        }
        let unmarked = asking.blocked.reason == BlockReason::Unmarked;
        let Some(window) = holder.window.clone() else {
            return self.nobody(&asking);
        };
        if !self.state().followers.has(&window) {
            return self.nobody(&asking);
        }
        // Its reads race the process's end like every other send.
        let detail = tokio::select! {
            biased;
            () = holder.ended.cancelled() => return Outcome::Ended,
            detail = detail => detail,
        };
        let (resolve, resolved) = oneshot::channel();
        let id = {
            let mut state = self.state();
            if holder.ended.is_cancelled() {
                return Outcome::Ended;
            }
            // A grant given while the detail was read found no ask of this
            // request to spare.
            if let Some(approval) = self.lasting(&state, holder, attributes) {
                return Outcome::Approved {
                    approval,
                    once: None,
                };
            }
            let id = state.next;
            state.next = state.next.wrapping_add(1);
            let ask = ApprovalAsk {
                id: ApprovalId(id),
                context: context.to_owned(),
                process: holder.label.to_string(),
                command: asking.command.clone(),
                verb: verb(attributes),
                class: attributes.class,
                target: target(attributes, &detail),
                impersonate: asking.impersonate.clone(),
                detail,
                typed: delete && !unmarked,
                lasting_minutes: self
                    .steward
                    .lasting(context, holder.actor, delete, unmarked, Timestamp::now())
                    .map(|_| LASTING.as_mins() as u32),
                unmarked,
            };
            let asked = ApprovalEvent::Asked {
                ask: Box::new(ask.clone()),
            };
            if !state.followers.tell(&window, asked) {
                drop(state);
                return self.nobody(&asking);
            }
            state.asks.insert(
                id,
                Pending {
                    window,
                    process: holder.process,
                    connection: holder.connection,
                    ended: holder.ended.clone(),
                    delete,
                    ask,
                    audited: asking.audited(),
                    resolve,
                },
            );
            id
        };
        let _withdraw = Withdraw {
            approvals: self,
            id,
        };
        self.wait(&asking, resolved, changes).await
    }

    /// The person's answer, or what ended the wait first.
    async fn wait(
        &self,
        asking: &Asking<'_>,
        mut resolved: oneshot::Receiver<Resolution>,
        mut changes: Changes,
    ) -> Outcome<'_> {
        let holder = asking.holder;
        loop {
            tokio::select! {
                // An answer that comes as the process ends lets nothing go.
                biased;
                () = holder.ended.cancelled() => return Outcome::Ended,
                resolution = &mut resolved => return match resolution {
                    Ok(resolution) => self.answered(asking, resolution),
                    Err(_) => self.nobody(asking),
                },
                () = changes.next() => {
                    if self.policy.connection(&holder.context) != Some(holder.connection) {
                        return Outcome::Moved;
                    }
                    match self.policy.authorize(&holder.context, asking.attributes, holder.actor) {
                        Err(blocked) if blocked.reason == asking.blocked.reason => {}
                        _ => return Outcome::Again,
                    }
                }
            }
        }
    }

    /// What ended an ask, audited where it ended.
    fn answered(&self, asking: &Asking<'_>, resolution: Resolution) -> Outcome<'_> {
        let Asking {
            holder, attributes, ..
        } = asking;
        let context = holder.context.as_str();
        let mut state = self.state();
        match resolution {
            Resolution::Denied => {
                let message = format!(
                    "{} {} on {context} was denied in Twigo, so Twigo did not send it",
                    attributes.verb,
                    attributes.target()
                );
                let cover = Cover::Denied(message.clone());
                state.cover_repeats(asking.repeat, cover, Timestamp::now());
                Outcome::Denied(message)
            }
            Resolution::Once => {
                let approval = self.steward.once(context, holder.actor, attributes);
                let id = state.onces;
                state.onces += 1;
                let cover = Cover::Once {
                    approval: approval.clone(),
                    id,
                    taken: true,
                };
                state.cover_repeats(asking.repeat, cover, Timestamp::now());
                Outcome::Approved {
                    approval,
                    once: Some(Once::taken(self, asking.repeat, id)),
                }
            }
            Resolution::Granted(approval) => Outcome::Approved {
                approval,
                once: None,
            },
            Resolution::Nobody => {
                drop(state);
                self.unasked(asking)
            }
            Resolution::Marked => Outcome::Again,
        }
    }

    /// Denied, as no page could ask; its repeats too.
    fn nobody(&self, asking: &Asking<'_>) -> Outcome<'_> {
        self.audit(&asking.audited(), "nobody");
        self.unasked(asking)
    }

    /// [`Approvals::nobody`], but not audited.
    fn unasked(&self, asking: &Asking<'_>) -> Outcome<'_> {
        let message = asking.blocked.to_string();
        let cover = Cover::Denied(message.clone());
        self.state()
            .cover_repeats(asking.repeat, cover, Timestamp::now());
        Outcome::Denied(message)
    }

    /// What a grant "for 15 minutes" of the request's process on its context
    /// lets through now: what its approval covers.
    fn lasting(&self, state: &State, holder: &Holder, attributes: &Attributes) -> Option<Approval> {
        let context = holder.context.as_str();
        let grant = state.grants.get(&(holder.process, context.to_owned()))?;
        let covers = grant
            .approval
            .covers(context, holder.actor, attributes, Timestamp::now());
        (covers && self.holds(context, grant)).then(|| grant.approval.clone())
    }

    fn holds(&self, context: &str, grant: &Grant) -> bool {
        let access = self.policy.access(context);
        self.policy.changes_of(context) == grant.changes
            && self.policy.revision(context) == grant.revision
            && access.mode == grant.mode
            && access.source == grant.source
            && self.policy.connection(context) == Some(grant.connection)
    }

    /// `send` gets each ask still waiting for `window`, then each new one and
    /// each one withdrawn, until it says the page is gone or the page drops
    /// what this returns; none for a page that ended. It must not call back
    /// into the broker.
    pub(crate) fn follow(
        self: &Arc<Self>,
        window: &WindowId,
        send: impl FnMut(ApprovalEvent) -> bool + Send + 'static,
    ) -> Option<Unfollow> {
        let mut follower: Follower = Box::new(send);
        let mut state = self.state();
        if window.ended() {
            return None;
        }
        for pending in state.asks.values() {
            if pending.window == *window
                && !follower(ApprovalEvent::Asked {
                    ask: Box::new(pending.ask.clone()),
                })
            {
                return None;
            }
        }
        let serial = state.followers.insert(window, follower);
        let (approvals, window) = (Arc::downgrade(self), window.clone());
        Some(Unfollow::new(move || {
            if let Some(approvals) = approvals.upgrade() {
                approvals.state().followers.remove(&window, serial);
            }
        }))
    }

    /// The person's answer.
    pub(crate) fn answer(&self, window: &WindowId, answer: AnswerApproval) -> Result<(), IpcError> {
        let mut state = self.state();
        let Some(pending) = state.asks.get(&answer.id.0) else {
            return Err(IpcError::new(
                ErrorCode::ApprovalGone,
                "the process no longer waits for this answer",
            ));
        };
        if pending.window != *window {
            return Err(IpcError::new(
                ErrorCode::ApprovalOtherWindow,
                "another window asks this",
            ));
        }
        if pending.ended.is_cancelled() {
            let pending = state.asks.remove(&answer.id.0).expect("found above");
            return Err(self.gone(state, answer.id, &pending.window, &pending.audited));
        }
        let ask = &pending.ask;
        let lasting = match answer.answer {
            ApprovalAnswer::Lasting => {
                let (actor, now) = (pending.audited.actor, Timestamp::now());
                let (deletes, unmarked) = (pending.delete, ask.unmarked);
                self.steward
                    .lasting(&ask.context, actor, deletes, unmarked, now)
            }
            _ => None,
        };
        if answer.answer != ApprovalAnswer::Deny
            && ask.typed
            && answer.typed.as_deref() != Some(ask.context.as_str())
        {
            return Err(IpcError::new(
                ErrorCode::ConfirmNameMismatch,
                format!("type {} to confirm", ask.context),
            ));
        }
        match answer.answer {
            ApprovalAnswer::Once | ApprovalAnswer::Lasting if ask.unmarked => {
                return Err(IpcError::new(
                    ErrorCode::ApprovalUnmarked,
                    format!(
                        "nobody has said what {} is yet: answer with its type, or deny",
                        ask.context
                    ),
                ));
            }
            ApprovalAnswer::Mark { .. } if !ask.unmarked => {
                return Err(IpcError::new(
                    ErrorCode::ApprovalMarked,
                    format!("{} is marked already: allow or deny", ask.context),
                ));
            }
            ApprovalAnswer::Lasting if lasting.is_none() => {
                return Err(IpcError::new(
                    ErrorCode::ApprovalOnceOnly,
                    "this can be allowed only once: only a terminal's writes and exec can be allowed for a while, and never a delete",
                ));
            }
            ApprovalAnswer::Mark { environment } => {
                return self.mark(state, answer.id, environment);
            }
            ApprovalAnswer::Deny | ApprovalAnswer::Once | ApprovalAnswer::Lasting => {}
        }
        let pending = state.asks.remove(&answer.id.0).expect("found above");
        let (resolution, audited) = match (answer.answer, lasting) {
            (ApprovalAnswer::Deny, _) => (Resolution::Denied, "denied"),
            (ApprovalAnswer::Once, _) => (Resolution::Once, "once"),
            (ApprovalAnswer::Lasting, Some(approval)) => (Resolution::Granted(approval), "lasting"),
            (ApprovalAnswer::Lasting, None) | (ApprovalAnswer::Mark { .. }, _) => {
                unreachable!("answered above")
            }
        };
        let granted = match &resolution {
            Resolution::Granted(approval) => Some(approval.clone()),
            _ => None,
        };
        if pending.resolve.send(resolution).is_err() {
            // Its request went and has not withdrawn the ask yet.
            return Err(self.gone(state, answer.id, &pending.window, &pending.audited));
        }
        let mut ended = Vec::new();
        if let Some(approval) = granted {
            let context = pending.ask.context.as_str();
            let grant = self.grant(context, pending.connection, approval.clone());
            state
                .grants
                .insert((pending.process, context.to_owned()), grant);
            ended = Self::granted(&mut state, pending.process, context, &approval);
        }
        drop(state);
        self.audit(&pending.audited, audited);
        for (audited, answer) in ended {
            self.audit(&audited, answer);
        }
        Ok(())
    }

    /// Marks the context of an unmarked ask as `environment`, while its
    /// request still waits and nothing has marked the context meanwhile; the
    /// policy keeps it and records it, naming the process. The request, and
    /// every other ask on the context, then meets the gate anew.
    fn mark(
        &self,
        mut state: MutexGuard<'_, State>,
        id: ApprovalId,
        environment: Environment,
    ) -> Result<(), IpcError> {
        let pending = state.asks.get(&id.0).expect("found by the caller");
        if pending.resolve.is_closed() {
            let pending = state.asks.remove(&id.0).expect("found above");
            return Err(self.gone(state, id, &pending.window, &pending.audited));
        }
        self.steward
            .mark(
                &pending.ask.context,
                pending.connection,
                environment,
                pending.audited.actor,
                &pending.audited.process,
            )
            .map_err(|error| errors::refused(&error))?;
        let pending = state.asks.remove(&id.0).expect("found above");
        // A request that went meanwhile has nothing left to decide: the
        // context is marked all the same, as the person said.
        let _ = pending.resolve.send(Resolution::Marked);
        Ok(())
    }

    /// Refuses an answer that no request waits for: the page that asked
    /// gets the withdrawal, and the audit log `withdrawn`.
    fn gone(
        &self,
        mut state: MutexGuard<'_, State>,
        id: ApprovalId,
        window: &WindowId,
        audited: &Audited,
    ) -> IpcError {
        state
            .followers
            .tell(window, ApprovalEvent::Withdrawn { id });
        drop(state);
        self.audit(audited, "withdrawn");
        IpcError::new(
            ErrorCode::ApprovalGone,
            "the process no longer waits for this answer",
        )
    }

    /// "For 15 minutes" on `context` as `approval` says, held to what decides
    /// it now.
    fn grant(&self, context: &str, connection: Connection, approval: Approval) -> Grant {
        let access = self.policy.access(context);
        Grant {
            approval,
            mode: access.mode,
            source: access.source,
            connection,
            changes: self.policy.changes_of(context),
            revision: self.policy.revision(context),
        }
    }

    /// The other asks of `process` on `context` that its new grant covers go
    /// on under it, withdrawn from their page: every one but a delete's.
    /// Says how each ended, for the audit log.
    fn granted(
        state: &mut State,
        process: u64,
        context: &str,
        approval: &Approval,
    ) -> Vec<(Audited, &'static str)> {
        let covered: Vec<u32> = state
            .asks
            .iter()
            .filter(|(_, other)| {
                other.process == process
                    && other.ask.context == context
                    && !other.delete
                    && !other.ask.unmarked
            })
            .map(|(id, _)| *id)
            .collect();
        let mut ended = Vec::new();
        for id in covered {
            let other = state.asks.remove(&id).expect("listed above");
            let withdrawn = ApprovalEvent::Withdrawn { id: ApprovalId(id) };
            state.followers.tell(&other.window, withdrawn);
            let granted = Resolution::Granted(approval.clone());
            let taken = other.resolve.send(granted).is_ok();
            ended.push((other.audited, if taken { "lasting" } else { "withdrawn" }));
        }
        ended
    }

    /// The page ended, and its follower with it: its asks are denied, as
    /// nobody can answer them.
    pub(crate) fn end(&self, window: &WindowId) {
        let mut state = self.state();
        let gone: Vec<u32> = state
            .asks
            .iter()
            .filter(|(_, pending)| pending.window == *window)
            .map(|(id, _)| *id)
            .collect();
        let mut ended = Vec::new();
        for id in gone {
            let pending = state.asks.remove(&id).expect("listed above");
            // Its request may have gone and not withdrawn the ask yet.
            let taken = pending.resolve.send(Resolution::Nobody).is_ok();
            ended.push((pending.audited, if taken { "nobody" } else { "withdrawn" }));
        }
        drop(state);
        for (audited, answer) in ended {
            self.audit(&audited, answer);
        }
    }

    /// The process's handle dropped: its grants end.
    pub(crate) fn end_process(&self, process: u64) {
        self.state()
            .grants
            .retain(|(granted, _), _| *granted != process);
    }

    fn audit(&self, audited: &Audited, answer: &str) {
        let asked = Asked {
            context: &audited.context,
            actor: audited.actor,
            process: &audited.process,
            verb: &audited.verb,
            target: &audited.target,
        };
        let mode = self.policy.access(&audited.context).mode;
        self.policy.audit().approval(&asked, mode, answer);
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("approvals lock")
    }
}

impl Asking<'_> {
    fn audited(&self) -> Audited {
        Audited {
            context: self.holder.context.clone(),
            actor: self.holder.actor,
            process: Arc::clone(&self.holder.label),
            verb: self.attributes.verb.clone(),
            target: self.attributes.target(),
        }
    }
}

/// The word a person reads in "Allow Terminal 2 to <verb> <target>": RBAC
/// calls an exec and an attach `create` or `get`, and an eviction `create`.
fn verb(attributes: &Attributes) -> String {
    match (
        attributes.resource.as_deref(),
        attributes.subresource.as_deref(),
    ) {
        (Some("pods"), Some(session @ ("exec" | "attach"))) => session.to_owned(),
        (Some("pods"), Some("eviction")) => "evict".to_owned(),
        _ => attributes.verb.clone(),
    }
}

/// What a person reads after the verb, unlike [`Attributes::target`], which
/// the gate and the audit log name: a create by the name its dry run
/// stores, and by its path alone with no dry run, as its body may read
/// otherwise to the server, whose decoder fills a field given twice into
/// what the first gave
/// ([`object`](https://github.com/kubernetes-sigs/json/blob/2d320260d730/internal/golang/encoding/json/decode.go#L778-L817))
/// where serde_json keeps the last; a pod's exec, attach, port-forward or
/// eviction by the pod, as the verb says the rest.
fn target(attributes: &Attributes, detail: &ApprovalDetail) -> String {
    let mut named = attributes.clone();
    if attributes.verb == "create"
        && attributes.name.is_none()
        && attributes.subresource.is_none()
        && let ApprovalDetail::Diff { result, .. } = detail
    {
        named.name = stored(&result["metadata"]);
    }
    if attributes.opens_a_pod_stream() || verb(attributes) == "evict" {
        named.subresource = None;
    }
    named.target()
}

/// The name a create's dry run stored: its `generateName` and `…` where the
/// server generated it, as the create would generate another, from the
/// `generateName` cut to 58 bytes and five random characters
/// ([`GenerateName`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/storage/names/generate.go#L42-L54));
/// a name given beside a `generateName` stays
/// ([`create`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/registry/generic/registry/store.go#L548-L556)).
fn stored(metadata: &serde_json::Value) -> Option<String> {
    let name = metadata["name"].as_str()?;
    let base = metadata["generateName"].as_str().unwrap_or_default();
    let base = base.get(..GENERATED_BASE).unwrap_or(base);
    let generated = !base.is_empty() && name.strip_prefix(base).is_some_and(|rest| rest.len() == 5);
    Some(if generated {
        format!("{base}…")
    } else {
        name.to_owned()
    })
}

/// A "once" its request took as it was sent. Dropped, it is gone, as the
/// request may have reached the server, its client gone or not; given back,
/// the next repeat may take it.
pub(crate) struct Once<'a> {
    approvals: &'a Approvals,
    repeat: Digest,
    id: u64,
    given_back: bool,
}

impl<'a> Once<'a> {
    fn taken(approvals: &'a Approvals, repeat: Digest, id: u64) -> Self {
        Self {
            approvals,
            repeat,
            id,
            given_back: false,
        }
    }

    /// Its request reached no server.
    pub(crate) fn give_back(mut self) {
        self.given_back = true;
        let mut state = self.approvals.state();
        if let Some(Cover::Once { id, taken, .. }) = state
            .repeats
            .get_mut(&self.repeat)
            .map(|repeat| &mut repeat.cover)
            && *id == self.id
        {
            *taken = false;
        }
    }
}

impl Drop for Once<'_> {
    fn drop(&mut self) {
        if self.given_back {
            return;
        }
        let mut state = self.approvals.state();
        let ours = matches!(
            state.repeats.get(&self.repeat).map(|repeat| &repeat.cover),
            Some(Cover::Once { id, .. }) if *id == self.id
        );
        if ours {
            state.repeats.remove(&self.repeat);
        }
    }
}

/// Withdraws an ask that is still waiting when its request stops waiting:
/// dropped as kubectl went, its process ended, or its decision changed.
struct Withdraw<'a> {
    approvals: &'a Approvals,
    id: u32,
}

impl Drop for Withdraw<'_> {
    fn drop(&mut self) {
        let mut state = self.approvals.state();
        let Some(pending) = state.asks.remove(&self.id) else {
            return;
        };
        let withdrawn = ApprovalEvent::Withdrawn {
            id: ApprovalId(self.id),
        };
        state.followers.tell(&pending.window, withdrawn);
        drop(state);
        self.approvals.audit(&pending.audited, "withdrawn");
    }
}

#[cfg(test)]
mod tests {
    use twigo_ipc::{ErrorKind, RequestClass};

    use super::*;
    use crate::windows::{Follows, Pages};

    fn ask(id: u32) -> ApprovalAsk {
        ApprovalAsk {
            id: ApprovalId(id),
            context: "kind-a".to_owned(),
            process: "Terminal 1".to_owned(),
            command: None,
            verb: "create".to_owned(),
            class: RequestClass::Write,
            target: "configmaps in a".to_owned(),
            impersonate: None,
            detail: ApprovalDetail::Unknown {
                reason: twigo_ipc::NoDiff::NotAResource,
                body: None,
            },
            typed: false,
            lasting_minutes: Some(15),
            unmarked: false,
        }
    }

    fn audited() -> Audited {
        Audited {
            context: "kind-a".to_owned(),
            actor: Actor::Terminal,
            process: "Terminal 1".into(),
            verb: "create".to_owned(),
            target: "configmaps in a".to_owned(),
        }
    }

    /// The answers the audit log holds, in order.
    fn answers(audit: &std::path::Path) -> Vec<String> {
        let text = std::fs::read_to_string(audit).unwrap_or_default();
        text.lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .map(|line| line["answer"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn an_answer_is_taken_only_by_its_waiting_request_and_audited_either_way() {
        let dir = tempfile::tempdir().unwrap();
        let audit = dir.path().join("audit.jsonl");
        let (_, steward) = Policy::new(
            twigo_policy::PolicyFile::default(),
            |_| Some(twigo_policy::Metadata::default()),
            twigo_policy::Protection::default(),
            twigo_policy::Audit::open(&audit),
        );
        let (_catalog, catalog) = watch::channel(None);
        let approvals = Arc::new(Approvals::new(Arc::new(steward), catalog));
        let (events, mut told) = tokio::sync::mpsc::unbounded_channel();
        let window = Pages::default().page();
        let unfollow = approvals.follow(window.id(), move |event| events.send(event).is_ok());
        window.follow(Follows::Approvals, unfollow.unwrap());
        let answer = |id| AnswerApproval {
            id: ApprovalId(id),
            answer: ApprovalAnswer::Once,
            typed: None,
        };

        let (resolve, resolved) = oneshot::channel();
        drop(resolved);
        let pending = Pending {
            window: window.id().clone(),
            process: 0,
            connection: Connection::new(0),
            ended: CancellationToken::new(),
            delete: false,
            ask: ask(7),
            audited: audited(),
            resolve,
        };
        approvals.state().asks.insert(7, pending);
        let refused = approvals.answer(window.id(), answer(7));
        assert_eq!(refused.unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(
            told.try_recv().unwrap(),
            ApprovalEvent::Withdrawn { id: ApprovalId(7) }
        );
        assert_eq!(answers(&audit), ["withdrawn"]);

        let (resolve, _resolved) = oneshot::channel();
        let pending = Pending {
            window: window.id().clone(),
            process: 0,
            connection: Connection::new(0),
            ended: CancellationToken::new(),
            delete: false,
            ask: ask(8),
            audited: audited(),
            resolve,
        };
        approvals.state().asks.insert(8, pending);
        approvals.answer(window.id(), answer(8)).unwrap();
        assert_eq!(answers(&audit), ["withdrawn", "once"]);
    }

    #[test]
    fn a_mark_that_comes_after_its_request_went_marks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let audit = dir.path().join("audit.jsonl");
        let (policy, steward) = Policy::new(
            twigo_policy::PolicyFile::default(),
            |_| Some(twigo_policy::Metadata::default()),
            twigo_policy::Protection::default(),
            twigo_policy::Audit::open(&audit),
        );
        let (_catalog, catalog) = watch::channel(None);
        let approvals = Arc::new(Approvals::new(Arc::new(steward), catalog));
        let (events, mut told) = tokio::sync::mpsc::unbounded_channel();
        let window = Pages::default().page();
        let unfollow = approvals.follow(window.id(), move |event| events.send(event).is_ok());
        window.follow(Follows::Approvals, unfollow.unwrap());
        let (resolve, resolved) = oneshot::channel();
        drop(resolved);
        let pending = Pending {
            window: window.id().clone(),
            process: 0,
            connection: Connection::new(0),
            ended: CancellationToken::new(),
            delete: false,
            ask: ApprovalAsk {
                unmarked: true,
                ..ask(7)
            },
            audited: audited(),
            resolve,
        };
        approvals.state().asks.insert(7, pending);
        let mark = AnswerApproval {
            id: ApprovalId(7),
            answer: ApprovalAnswer::Mark {
                environment: Environment::Development,
            },
            typed: None,
        };
        let refused = approvals.answer(window.id(), mark);
        assert_eq!(refused.unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(
            told.try_recv().unwrap(),
            ApprovalEvent::Withdrawn { id: ApprovalId(7) }
        );
        assert_eq!(answers(&audit), ["withdrawn"]);
        assert_eq!(policy.access("kind-a").source, ModeSource::Unmarked);
    }

    #[test]
    fn a_lasting_answer_covers_the_process_s_other_asks_on_the_context_but_an_unmarked_one() {
        let (_, steward) = Policy::new(
            twigo_policy::PolicyFile::default(),
            |_| Some(twigo_policy::Metadata::default()),
            twigo_policy::Protection::default(),
            twigo_policy::Audit::off(),
        );
        let (_catalog, catalog) = watch::channel(None);
        let approvals = Arc::new(Approvals::new(Arc::new(steward), catalog));
        let (events, mut told) = tokio::sync::mpsc::unbounded_channel();
        let window = Pages::default().page();
        let unfollow = approvals.follow(window.id(), move |event| events.send(event).is_ok());
        window.follow(Follows::Approvals, unfollow.unwrap());
        let waiting = |id, unmarked| {
            let (resolve, resolved) = oneshot::channel();
            let pending = Pending {
                window: window.id().clone(),
                process: 0,
                connection: Connection::new(0),
                ended: CancellationToken::new(),
                delete: false,
                ask: ApprovalAsk {
                    unmarked,
                    ..ask(id)
                },
                audited: audited(),
                resolve,
            };
            approvals.state().asks.insert(id, pending);
            resolved
        };
        let (_answered, _covered, _unmarked) =
            (waiting(1, false), waiting(2, false), waiting(3, true));
        let lasting = AnswerApproval {
            id: ApprovalId(1),
            answer: ApprovalAnswer::Lasting,
            typed: None,
        };
        approvals.answer(window.id(), lasting).unwrap();
        assert_eq!(
            told.try_recv().unwrap(),
            ApprovalEvent::Withdrawn { id: ApprovalId(2) }
        );
        assert!(told.try_recv().is_err(), "the unmarked ask stays");
        assert_eq!(approvals.state().asks.keys().collect::<Vec<_>>(), [&3]);
    }

    #[test]
    fn a_create_is_named_by_its_generate_name_only_where_the_server_generated_its_name() {
        let long = "a".repeat(60);
        let cut = &long[..GENERATED_BASE];
        let cases = [
            (serde_json::json!({ "name": "c" }), Some("c".to_owned())),
            (
                serde_json::json!({ "name": "feature-x7k2p", "generateName": "feature-" }),
                Some("feature-…".to_owned()),
            ),
            (
                serde_json::json!({ "name": "prod-db", "generateName": "x-" }),
                Some("prod-db".to_owned()),
            ),
            (
                serde_json::json!({ "name": "x-db", "generateName": "x-" }),
                Some("x-db".to_owned()),
            ),
            (
                serde_json::json!({ "name": format!("{cut}b2c4d"), "generateName": long }),
                Some(format!("{cut}…")),
            ),
            (serde_json::json!({ "generateName": "x-" }), None),
        ];
        for (metadata, named) in cases {
            assert_eq!(stored(&metadata), named, "{metadata}");
        }
    }

    #[test]
    fn a_cover_lasts_15_seconds_of_the_wall_clock() {
        let mut state = State::default();
        let at = Timestamp::from_second(1_800_000_000).unwrap();
        let later = |millis| at.checked_add(SignedDuration::from_millis(millis)).unwrap();
        state.cover_repeats([1; 32], Cover::Denied("denied".to_owned()), at);
        assert!(state.cover(&[1; 32], later(14_999)).is_some());
        assert!(state.cover(&[1; 32], later(15_000)).is_none());
        assert!(state.repeats.is_empty(), "gone for good");
    }

    fn holder(window: Option<&WindowId>, ended: &CancellationToken) -> Holder {
        Holder {
            process: 0,
            label: "Terminal 1".into(),
            window: window.cloned(),
            actor: Actor::Terminal,
            context: "kind-a".to_owned(),
            connection: Connection::new(0),
            prefix: String::new(),
            digest: [0; 32],
            ended: ended.clone(),
        }
    }

    fn create() -> Attributes {
        let request = http::Request::post("/api/v1/namespaces/a/configmaps")
            .body(())
            .unwrap();
        Attributes::of(&request)
    }

    fn asking<'a>(holder: &'a Holder, attributes: &'a Attributes, repeat: Digest) -> Asking<'a> {
        Asking {
            holder,
            attributes,
            blocked: Box::new(Blocked {
                context: "kind-a".to_owned(),
                mode: Mode::Guarded,
                source: ModeSource::User { overrides: None },
                class: RequestClass::Write,
                reason: BlockReason::NoApproval,
                verb: attributes.verb.clone(),
                target: attributes.target(),
            }),
            repeat,
            command: None,
            impersonate: None,
        }
    }

    #[tokio::test]
    async fn an_answer_that_comes_as_the_process_ends_lets_nothing_go() {
        let policy = Policy::open();
        let (_catalog, catalog) = watch::channel(None);
        let approvals = Approvals::new(Arc::new(Steward::of(&policy)), catalog.clone());
        let ended = CancellationToken::new();
        let holder = holder(None, &ended);
        let attributes = create();
        let asking = asking(&holder, &attributes, [0; 32]);
        ended.cancel();
        for _ in 0..64 {
            let (resolve, resolved) = oneshot::channel();
            assert!(resolve.send(Resolution::Once).is_ok());
            let changes = Changes::new(&policy, &catalog);
            let outcome = approvals.wait(&asking, resolved, changes).await;
            assert!(matches!(outcome, Outcome::Ended), "the answer won");
        }
    }

    #[tokio::test]
    async fn an_answer_after_the_process_ended_is_refused_as_gone_and_grants_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let audit = dir.path().join("audit.jsonl");
        let (_, steward) = Policy::new(
            twigo_policy::PolicyFile::default(),
            |_| Some(twigo_policy::Metadata::default()),
            twigo_policy::Protection::default(),
            twigo_policy::Audit::open(&audit),
        );
        let (_catalog, catalog) = watch::channel(None);
        let approvals = Arc::new(Approvals::new(Arc::new(steward), catalog));
        let (events, mut told) = tokio::sync::mpsc::unbounded_channel();
        let window = Pages::default().page();
        let unfollow = approvals.follow(window.id(), move |event| events.send(event).is_ok());
        window.follow(Follows::Approvals, unfollow.unwrap());
        let ended = CancellationToken::new();
        let holder = holder(Some(window.id()), &ended);
        let attributes = create();
        let detail = ApprovalDetail::Unknown {
            reason: twigo_ipc::NoDiff::NotAResource,
            body: None,
        };
        let deciding = approvals.decide(
            asking(&holder, &attributes, [0; 32]),
            std::future::ready(detail),
        );
        let answering = async {
            let Some(ApprovalEvent::Asked { ask }) = told.recv().await else {
                panic!("not asked");
            };
            ended.cancel();
            let answered = approvals.answer(
                window.id(),
                AnswerApproval {
                    id: ask.id,
                    answer: ApprovalAnswer::Lasting,
                    typed: None,
                },
            );
            assert_eq!(answered.unwrap_err().kind, ErrorKind::NotFound);
            assert_eq!(
                told.try_recv().unwrap(),
                ApprovalEvent::Withdrawn { id: ask.id }
            );
        };
        let (outcome, ()) = tokio::join!(deciding, answering);
        assert!(matches!(outcome, Outcome::Ended));
        assert_eq!(answers(&audit), ["withdrawn"]);
        assert!(approvals.state().grants.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_grant_given_while_an_ask_s_detail_is_read_spares_that_ask() {
        let (_, steward) = Policy::new(
            twigo_policy::PolicyFile::default(),
            |_| Some(twigo_policy::Metadata::default()),
            twigo_policy::Protection::default(),
            twigo_policy::Audit::off(),
        );
        let (_catalog, catalog) = watch::channel(None);
        let approvals = Arc::new(Approvals::new(Arc::new(steward), catalog));
        let (events, mut told) = tokio::sync::mpsc::unbounded_channel();
        let window = Pages::default().page();
        let unfollow = approvals.follow(window.id(), move |event| events.send(event).is_ok());
        window.follow(Follows::Approvals, unfollow.unwrap());
        let ended = CancellationToken::new();
        let holder = holder(Some(window.id()), &ended);
        let attributes = create();
        let detail = || ApprovalDetail::Unknown {
            reason: twigo_ipc::NoDiff::NotAResource,
            body: None,
        };
        let (release, released) = oneshot::channel::<()>();
        let answered = approvals.decide(
            asking(&holder, &attributes, [1; 32]),
            std::future::ready(detail()),
        );
        let spared = approvals.decide(asking(&holder, &attributes, [2; 32]), async {
            let _ = released.await;
            detail()
        });
        let answering = async {
            let Some(ApprovalEvent::Asked { ask }) = told.recv().await else {
                panic!("not asked");
            };
            let lasting = AnswerApproval {
                id: ask.id,
                answer: ApprovalAnswer::Lasting,
                typed: None,
            };
            approvals.answer(window.id(), lasting).unwrap();
            release.send(()).unwrap();
        };
        let all = async { tokio::join!(answered, spared, answering) };
        let (answered, spared, ()) = tokio::time::timeout(std::time::Duration::from_secs(60), all)
            .await
            .expect("the second ask waits for an answer");
        for outcome in [answered, spared] {
            assert!(matches!(outcome, Outcome::Approved { once: None, .. }));
        }
        assert!(told.try_recv().is_err(), "the second was never asked");
    }
}
