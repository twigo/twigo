//! Each context's mode and where it comes from (ARCHITECTURE 6.4), read
//! anew for every request, so a change reaches clients already built.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
use tokio::sync::watch;
use tokio::time::Instant;
use twigo_ipc::{
    Blocked, ContextAccess, Environment, Friction, Lock, LockSource, Mode, ModeSource, Namespaces,
};

use crate::audit::{By, Entry, GrantChange, Granted};
use crate::friction::{self, Risk, Unmet};
use crate::grants::{self, Client, GrantRefused, Grants, Uses};
use crate::protection::{Kept, Unreadable};
use crate::{
    Actor, Approval, Attributes, Audit, Choices, ClientId, ClusterDigest, Connection, Gate,
    PolicyFile, Protection, Served,
};

/// How long an unlock lasts.
pub const UNLOCK: SignedDuration = SignedDuration::from_mins(15);

/// How long a lasting approval lets a terminal's writes and exec through.
pub const LASTING: SignedDuration = SignedDuration::from_mins(15);

/// How long a relock may lag behind its time while the machine sleeps, as
/// timers stop with it. The gate reads the clock, so this delays only what
/// the UI hears.
const RELOCK_CHECK: Duration = Duration::from_secs(30);

/// What a kubeconfig's `twigo.environment` can lock a context to: a type
/// there only tightens, so Development and Local say nothing (D16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeLock {
    Production,
    Staging,
}

impl TypeLock {
    /// The lock a kubeconfig's `environment` gives, none for a type that
    /// would lower the context's mode.
    pub fn of(environment: Environment) -> Option<Self> {
        match environment {
            Environment::Production => Some(TypeLock::Production),
            Environment::Staging => Some(TypeLock::Staging),
            Environment::Development | Environment::Local => None,
        }
    }

    fn environment(self) -> Environment {
        match self {
            TypeLock::Production => Environment::Production,
            TypeLock::Staging => Environment::Staging,
        }
    }
}

/// What the catalog says of a context it lists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Metadata {
    /// `twigo.readOnly` in its kubeconfig, a lock to `read-only`.
    pub read_only: bool,
    /// The type its kubeconfig locks it to.
    pub environment: Option<TypeLock>,
    /// Changes when what it connects to does, or what its kubeconfig says of
    /// it: an unlock holds only for what it was given on.
    pub connection: Connection,
    /// Changes with each change of the rest, and when the context is listed
    /// again, and never comes back to a value it had, so that what holds to
    /// it ends with a change that went back.
    pub revision: u64,
}

/// A change of a context's protection that a person asks for (ARCHITECTURE
/// 6.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Change {
    /// The person's mode, none for what its locks say.
    Mode { mode: Option<Mode> },
    /// The person's type, none for no type whatever its kubeconfig says.
    Type { environment: Option<Environment> },
    /// `read-only` through as `guarded` for [`UNLOCK`].
    Unlock,
}

/// A change as a plan shows it: what the context is before and after, the
/// same beneath its locks, and what [`Steward::change`] holds it to. Its
/// context, what it changes and the friction it asks are read through its
/// methods, so no one changes them once it is planned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedChange {
    context: String,
    change: Change,
    pub before: ContextAccess,
    pub after: ContextAccess,
    /// Under each nonempty set of the locks that hold the context, the
    /// smallest sets first.
    pub beneath: Vec<Beneath>,
    /// What the person goes through before it is made, named from what it
    /// risks in what the context was as it was planned.
    friction: Friction,
    /// When it was planned, which a countdown counts from.
    since: Instant,
    /// [`Policy::changes_of`] the context when it was planned.
    changes: u64,
    /// [`Metadata::revision`] of the context when it was planned.
    revision: u64,
}

/// A context's access before and after a change as it would have them with
/// the locks `gone` taken away, the person's choices kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Beneath {
    pub gone: Vec<Outlived>,
    pub before: ContextAccess,
    pub after: ContextAccess,
}

/// A lock that can go while the person's mode and type stay: an edit of the
/// admin's file or of a kubeconfig takes it away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outlived {
    /// The admin's policy file sets the context's mode.
    PolicyFile { file: String },
    /// Its kubeconfig's `twigo.readOnly`.
    Kubeconfig,
    /// Its kubeconfig's `twigo.environment`, where that locks.
    Type,
}

impl PlannedChange {
    pub fn context(&self) -> &str {
        &self.context
    }

    pub fn change(&self) -> Change {
        self.change
    }

    pub fn friction(&self) -> &Friction {
        &self.friction
    }

    pub fn risk(&self) -> Risk {
        risk(self.change, &self.before, &self.after, &self.beneath)
    }
}

/// What `change` risks: an unlock, or a lasting change weighed from the
/// context's access before to after, now and beneath its locks.
fn risk(
    change: Change,
    before: &ContextAccess,
    after: &ContextAccess,
    beneath: &[Beneath],
) -> Risk {
    match change {
        Change::Unlock => Risk::Unlock,
        Change::Mode { .. } | Change::Type { .. } => {
            let now = (before.clone(), after.clone());
            let beneath = beneath
                .iter()
                .map(|view| (view.before.clone(), view.after.clone()));
            Risk::Protection(std::iter::once(now).chain(beneath).collect())
        }
    }
}

/// Why a command could not change a context's mode.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("{0} in {1} sets this context's mode, which Twigo cannot change")]
    PolicyFile(String, String),
    #[error("{0} cannot be read, so Twigo keeps every context read-only")]
    PolicyFileUnreadable(String),
    #[error(
        "{0} cannot be read, so Twigo keeps read-only every context the policy file sets no mode for, and changes none"
    )]
    ProtectionUnreadable(String),
    #[error("Twigo could not save {0} ({1}), so it changed nothing")]
    Unsaved(String, io::ErrorKind),
    #[error("{0} can be read, or is not there, so there is nothing to start over from")]
    ProtectionReadable(String),
    #[error("{0} can be read now, which Twigo takes from its next start, so it did not start over")]
    Restored(String),
    #[error("Twigo could not move {0} aside ({1}), so it changed nothing")]
    Unmoved(String, io::ErrorKind),
    #[error("{0} is {1}, so there is nothing to unlock")]
    NotLocked(String, &'static str),
    #[error("no source lists {0}, so Twigo changed nothing of it")]
    Unlisted(String),
    #[error("what {0} lets through changed since Twigo asked, so Twigo changed nothing")]
    Changed(String),
}

/// Why a change of protection or a start over that a person confirmed was
/// not made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotMade {
    /// The person did not go through the friction it asked, which the audit
    /// log does not record.
    #[error(transparent)]
    Unmet(#[from] Unmet),
    #[error(transparent)]
    Refused(#[from] Refused),
}

/// Starting over from the person's protection file that cannot be read, as
/// a plan shows it and the audit log records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartOver {
    pub file: String,
    /// Why Twigo could not read it as it started, in words that quote
    /// nothing of it.
    pub reason: String,
    /// Where it moves, none where it is gone, so nothing moves.
    pub aside: Option<String>,
    /// What the person goes through before it runs: the file's name typed.
    pub(crate) friction: Friction,
    /// When it was planned, which a countdown counts from.
    pub(crate) since: Instant,
}

impl StartOver {
    pub fn friction(&self) -> &Friction {
        &self.friction
    }
}

/// None for a context no source lists now.
type ReadMetadata = Box<dyn Fn(&str) -> Option<Metadata> + Send + Sync>;

/// Why [`Policy::ends`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The context names another connection than the stream's, or none.
    Moved,
    /// Its mode stops the stream's request whatever any approval says.
    Refused,
}

pub struct Policy {
    file: PolicyFile,
    /// Where the person's choices are kept.
    kept: Kept,
    metadata: ReadMetadata,
    /// The type of a context the person has not marked: Local in
    /// [`Policy::open`], none in the app's, where such a context asks.
    assumed: Option<Environment>,
    held: Mutex<Held>,
    changes: watch::Sender<u64>,
    audit: Audit,
    served: Served,
    /// What the person granted each MCP client, under a lock of its own, so
    /// that an agent's checks keep off everyone else's.
    grants: Mutex<grants::Held>,
}

#[derive(Clone)]
struct Held {
    choices: Choices,
    /// The person's protection file that could not be read as the app
    /// started, until the person starts over.
    unreadable: Option<Unreadable>,
    /// By context. Never stored: a restart relocks.
    unlocks: HashMap<String, Unlock>,
    /// By context: how many times a choice, an unlock or its end changed
    /// what it lets through.
    changed: HashMap<String, u64>,
}

impl Held {
    fn changed(&mut self, context: &str) {
        *self.changed.entry(context.to_owned()).or_default() += 1;
    }

    fn changes_of(&self, context: &str) -> u64 {
        self.changed.get(context).copied().unwrap_or_default()
    }

    fn end_unlock(&mut self, context: &str) -> bool {
        let ended = self.unlocks.remove(context).is_some();
        if ended {
            self.changed(context);
        }
        ended
    }

    /// Ends for good an unlock given on another connection than the
    /// context's now: a kubeconfig edited back gives the same fingerprint
    /// again. Says why, as the audit log names it.
    fn end_moved(&mut self, context: &str, metadata: Option<Metadata>) -> Option<&'static str> {
        let unlock = self.unlocks.get(context)?;
        let by = match metadata {
            None => "unlisted",
            Some(metadata) if metadata.connection != unlock.connection => "moved",
            Some(_) => return None,
        };
        self.end_unlock(context);
        Some(by)
    }

    /// Makes `change`. A choice ends an unlock, since it is what the person
    /// means now, and marking a context Production again must not bring an
    /// unlock back.
    fn make(&mut self, context: &str, change: Change, metadata: &Metadata, until: Timestamp) {
        match change {
            Change::Mode { mode } => {
                self.unlocks.remove(context);
                match mode {
                    Some(mode) => self.choices.modes.insert(context.to_owned(), mode),
                    None => self.choices.modes.remove(context),
                };
            }
            Change::Type { environment } => {
                self.unlocks.remove(context);
                self.choices
                    .environments
                    .insert(context.to_owned(), environment);
            }
            Change::Unlock => {
                let unlock = Unlock {
                    until,
                    connection: metadata.connection,
                };
                self.unlocks.insert(context.to_owned(), unlock);
            }
        }
        self.changed(context);
    }
}

#[derive(Clone, Copy)]
struct Unlock {
    until: Timestamp,
    /// [`Metadata::connection`] as it was given.
    connection: Connection,
}

impl Policy {
    /// The policy, and the [`Steward`] that alone changes it as a person
    /// would.
    pub fn new(
        file: PolicyFile,
        metadata: impl Fn(&str) -> Option<Metadata> + Send + Sync + 'static,
        protection: Protection,
        grants: Grants,
        audit: Audit,
    ) -> (Arc<Self>, Steward) {
        let policy = Self::assuming(file, metadata, protection, grants, audit, None);
        let steward = Steward {
            policy: Arc::clone(&policy),
        };
        (policy, steward)
    }

    /// Where every context is a Local one, so `read-write`: for the tools
    /// and tests that own the clusters they reach.
    #[cfg(any(test, feature = "test-util"))]
    pub fn open() -> Arc<Self> {
        Self::assuming(
            PolicyFile::default(),
            |_| Some(Metadata::default()),
            Protection::nowhere(),
            Grants::nowhere(),
            Audit::off(),
            Some(Environment::Local),
        )
    }

    fn assuming(
        file: PolicyFile,
        metadata: impl Fn(&str) -> Option<Metadata> + Send + Sync + 'static,
        protection: Protection,
        grants: Grants,
        audit: Audit,
        assumed: Option<Environment>,
    ) -> Arc<Self> {
        let (kept, read) = protection.open();
        let (choices, unreadable) = match read {
            Ok(choices) => (choices, None),
            Err(reason) => (Choices::default(), Some(reason)),
        };
        Arc::new(Self {
            file,
            kept,
            metadata: Box::new(metadata),
            assumed,
            held: Mutex::new(Held {
                choices,
                unreadable,
                unlocks: HashMap::new(),
                changed: HashMap::new(),
            }),
            changes: watch::Sender::new(0),
            audit,
            served: Served::default(),
            grants: Mutex::new(grants.open()),
        })
    }

    /// Where the gate and the policy proxy log the requests they send or
    /// stop, the command bus what a person confirmed, and the approval broker
    /// how each ask ended.
    pub fn audit(&self) -> &Audit {
        &self.audit
    }

    /// Who serves each group-version that a sender has read, which decides
    /// whether a dry run to it is one.
    pub fn served(&self) -> &Served {
        &self.served
    }

    /// The gate of `actor` on `context`, for clients built from what the
    /// catalog says of it now.
    pub fn gate(self: &Arc<Self>, context: &str, actor: Actor) -> Gate {
        let connection = self.connection(context);
        Gate::new(Arc::clone(self), context, actor, connection)
    }

    /// The gate of clients built for `connection`, a [`Metadata::connection`]
    /// read with what they are built from.
    pub fn gate_for(self: &Arc<Self>, context: &str, actor: Actor, connection: Connection) -> Gate {
        Gate::new(Arc::clone(self), context, actor, Some(connection))
    }

    /// Ticks at every change of what [`Policy::access`] or
    /// [`Policy::connection`] answers.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub fn access(&self, context: &str) -> ContextAccess {
        self.access_at(context, (self.metadata)(context), Timestamp::now())
    }

    fn access_at(
        &self,
        context: &str,
        metadata: Option<Metadata>,
        now: Timestamp,
    ) -> ContextAccess {
        let mut held = self.held();
        let ended = held.end_moved(context, metadata);
        let access = self.resolved(&held, context, metadata, now);
        drop(held);
        self.relocked(context, ended);
        access
    }

    fn resolved(
        &self,
        held: &Held,
        context: &str,
        metadata: Option<Metadata>,
        now: Timestamp,
    ) -> ContextAccess {
        let file = self.file.mode(context);
        self.resolved_as(held, context, metadata, now, file)
    }

    /// [`Policy::resolved`] with the locks `gone` taken away.
    fn resolved_without(
        &self,
        held: &Held,
        context: &str,
        mut metadata: Metadata,
        now: Timestamp,
        gone: &[Outlived],
    ) -> ContextAccess {
        let mut file = self.file.mode(context);
        for lock in gone {
            match lock {
                Outlived::PolicyFile { .. } => file = None,
                Outlived::Kubeconfig => metadata.read_only = false,
                Outlived::Type => metadata.environment = None,
            }
        }
        self.resolved_as(held, context, Some(metadata), now, file)
    }

    /// [`Policy::resolved`] where `file` is what the admin's policy file
    /// sets, none for what the context would be without it.
    fn resolved_as(
        &self,
        held: &Held,
        context: &str,
        metadata: Option<Metadata>,
        now: Timestamp,
        file: Option<(Mode, ModeSource)>,
    ) -> ContextAccess {
        let environment = match held.choices.environments.get(context) {
            Some(marked) => *marked,
            None => self.assumed.or_else(|| {
                metadata
                    .and_then(|metadata| metadata.environment)
                    .map(TypeLock::environment)
            }),
        };
        let (mode, source) = match metadata {
            // Clients built before it went may still run, and nothing says what
            // it lets through: what its kubeconfig said of it is no longer
            // known, and the policy file speaks of a name that names nothing now.
            None => (Mode::ReadOnly, ModeSource::Unlisted),
            Some(metadata) => file
                .or_else(|| held.unreadable.as_ref().map(Unreadable::access))
                .unwrap_or_else(|| self.resolve(context, held, &metadata, environment)),
        };
        let unlocked = held
            .unlocks
            .get(context)
            .filter(|unlock| unlock.until > now);
        match unlocked {
            Some(unlock)
                if mode == Mode::ReadOnly && !matches!(source, ModeSource::PolicyFile { .. }) =>
            {
                ContextAccess {
                    mode: Mode::Guarded,
                    source,
                    environment,
                    unlocked_until: Some(unlock.until.as_millisecond()),
                }
            }
            _ => ContextAccess {
                mode,
                source,
                environment,
                unlocked_until: None,
            },
        }
    }

    fn resolve(
        &self,
        context: &str,
        held: &Held,
        metadata: &Metadata,
        environment: Option<Environment>,
    ) -> (Mode, ModeSource) {
        let lock = strictest(metadata, environment);
        if let Some(mode) = held.choices.modes.get(context) {
            let overrides = lock.filter(|lock| lock.mode > *mode);
            return (*mode, ModeSource::User { overrides });
        }
        match lock {
            Some(Lock { mode, source }) => (mode, mode_source(source)),
            None => (Mode::Guarded, ModeSource::Unmarked),
        }
    }

    /// Whether `attributes` may leave the process, with no approval. It
    /// knows no cluster, so it passes no read of an MCP client, which only
    /// a grant on the cluster its clients reach lets through.
    pub fn authorize(
        &self,
        context: &str,
        attributes: &Attributes,
        actor: Actor,
    ) -> Result<(), Box<Blocked>> {
        let access = self.access(context);
        self.decide(context, access, attributes, actor, None, || false)
            .map(|_| ())
    }

    /// What stops `actor` from sending `attributes` on `context` whatever any
    /// approval or plan says: a mode that refuses its class, or a context
    /// nobody marked. A request that only waits for an approval or a plan is
    /// not stopped.
    pub fn blocked(
        &self,
        context: &str,
        attributes: &Attributes,
        actor: Actor,
    ) -> Option<Box<Blocked>> {
        let access = self.access(context);
        let decided = self.decide(context, access, attributes, actor, None, || true);
        decided.err()
    }

    /// Returns once `context` names a connection other than `connection`,
    /// the one an open stream's clients were built for, or none, or once
    /// [`Policy::blocked`] stops the stream's request: what ends an exec or
    /// a forward under way, so a relock to `read-only` ends it, while
    /// `guarded` ends none. Says which of the two it was.
    pub async fn ends(
        &self,
        context: &str,
        connection: Option<Connection>,
        attributes: &Attributes,
        actor: Actor,
    ) -> Ended {
        let mut changes = self.changes();
        loop {
            changes.borrow_and_update();
            let moved = self
                .connection(context)
                .is_none_or(|now| Some(now) != connection);
            if moved {
                return Ended::Moved;
            }
            if self.blocked(context, attributes, actor).is_some() {
                return Ended::Refused;
            }
            // The policy this borrows keeps its sender.
            let _ = changes.changed().await;
        }
    }

    /// [`Policy::authorize`], for clients built for `connection` that reach
    /// `cluster`, of a request that `approvals` cover: once the context's
    /// name means something else, they still reach the old cluster until
    /// their owner re-opens, and neither the new one's mode nor the policy
    /// file's holds for it. Says the mode it let the request through in.
    pub(crate) fn authorize_built<'a>(
        &self,
        context: &str,
        connection: Option<Connection>,
        cluster: Option<ClusterDigest>,
        attributes: &Attributes,
        actor: Actor,
        approvals: impl Iterator<Item = &'a Approval> + Clone,
    ) -> Result<Mode, Box<Blocked>> {
        let listed = (self.metadata)(context);
        let mut access = self.access_at(context, listed, Timestamp::now());
        if listed.is_some_and(|listed| Some(listed.connection) != connection) {
            access.mode = Mode::ReadOnly;
            access.source = ModeSource::Moved;
        }
        let approved = || {
            let now = Timestamp::now();
            approvals
                .clone()
                .any(|approval| approval.covers(context, attributes, now))
        };
        self.decide(context, access, attributes, actor, cluster, approved)
    }

    /// Every MCP client and its grants; [`GrantRefused::Unreadable`] where
    /// the grants' file could not be read as the app started, which holds
    /// none.
    pub fn clients(&self) -> Result<BTreeMap<ClientId, Client>, GrantRefused> {
        self.grants().clients()
    }

    /// Ticks at every change of what [`Policy::clients`] answers: a client
    /// made or forgotten, a grant given or withdrawn, or a grant's last use.
    pub fn grant_changes(&self) -> watch::Receiver<u64> {
        self.grants().changes()
    }

    /// The MCP client `client` and its grants, none where Twigo made no such
    /// client; [`GrantRefused::Unreadable`] as [`Policy::clients`] says.
    pub fn client(&self, client: ClientId) -> Result<Option<Client>, GrantRefused> {
        self.grants().client(client)
    }

    /// Notes that `client`'s grant on `context` let a request out now,
    /// which [`Policy::uses`] writes.
    pub(crate) fn used(&self, client: ClientId, context: &str) {
        self.grants().used(client, context, Timestamp::now());
    }

    /// The grants' last uses that the file does not hold yet, which the core
    /// writes on the blocking pool as [`Policy::grant_changes`] ticks, so that
    /// no decision waits for the write: none where there are none.
    pub fn uses(&self) -> Option<Uses> {
        self.grants().uses()
    }

    /// Whether the admin's policy file has `context`'s terminals go through
    /// the policy proxy, whatever its mode (ARCHITECTURE 4.6).
    pub fn uses_policy_proxy(&self, context: &str) -> bool {
        self.file.uses_policy_proxy(context)
    }

    /// What the context connects to now, as [`Metadata::connection`] says;
    /// none while no source lists it.
    pub fn connection(&self, context: &str) -> Option<Connection> {
        (self.metadata)(context).map(|metadata| metadata.connection)
    }

    /// [`Metadata::revision`] of what the catalog says of the context now;
    /// none while no source lists it.
    pub fn revision(&self, context: &str) -> Option<u64> {
        (self.metadata)(context).map(|metadata| metadata.revision)
    }

    /// What `actor` may send on `context`, of clients that reach `cluster`,
    /// none where that is not known.
    fn decide(
        &self,
        context: &str,
        access: ContextAccess,
        attributes: &Attributes,
        actor: Actor,
        cluster: Option<ClusterDigest>,
        approved: impl Fn() -> bool,
    ) -> Result<Mode, Box<Blocked>> {
        let decided = actor.decide(
            attributes.class,
            access.mode,
            access.source == ModeSource::Unmarked,
            self.file.allow_port_forward(),
            approved,
            |client| self.grants().covers(client, context, cluster, attributes),
        );
        decided.map(|()| access.mode).map_err(|reason| {
            Box::new(Blocked {
                context: context.to_owned(),
                mode: access.mode,
                source: access.source,
                class: attributes.class,
                reason,
                verb: attributes.verb.clone(),
                target: attributes.target(),
            })
        })
    }

    /// What `change` would leave `context` with now: refused where no source
    /// lists it, a mode or an unlock where the admin's policy file sets its
    /// mode, any change while the person's protection file cannot be read,
    /// and an unlock where it is not `read-only`.
    pub fn plan(&self, context: &str, change: Change) -> Result<PlannedChange, Refused> {
        let now = Timestamp::now();
        let metadata =
            (self.metadata)(context).ok_or_else(|| Refused::Unlisted(context.to_owned()))?;
        self.refuse_policy_file(context, change)?;
        let mut held = self.held();
        self.refuse_unreadable(&held)?;
        let ended = held.end_moved(context, Some(metadata));
        let before = self.resolved(&held, context, Some(metadata), now);
        let mut changed = held.clone();
        changed.make(context, change, &metadata, unlocked_until(now, UNLOCK));
        let beneath: Vec<Beneath> = sets(self.locks(context, &metadata))
            .into_iter()
            .filter(|gone| !gone.is_empty())
            .map(|gone| Beneath {
                before: self.resolved_without(&held, context, metadata, now, &gone),
                after: self.resolved_without(&changed, context, metadata, now, &gone),
                gone,
            })
            .collect();
        let after = self.resolved(&changed, context, Some(metadata), now);
        let friction =
            friction::friction(&risk(change, &before, &after, &beneath), context, &before);
        let planned = PlannedChange {
            context: context.to_owned(),
            change,
            after,
            beneath,
            friction,
            since: Instant::now(),
            changes: held.changes_of(context),
            revision: metadata.revision,
            before,
        };
        drop(held);
        self.relocked(context, ended);
        refuse_unlock(context, change, &planned.before)?;
        Ok(planned)
    }

    /// The locks that can go that hold `context`.
    fn locks(&self, context: &str, metadata: &Metadata) -> Vec<Outlived> {
        let file = match self.file.mode(context) {
            Some((_, ModeSource::PolicyFile { file, .. })) => Some(Outlived::PolicyFile { file }),
            _ => None,
        };
        let kubeconfig = metadata.read_only.then_some(Outlived::Kubeconfig);
        let environment = metadata.environment.map(|_| Outlived::Type);
        [file, kubeconfig, environment]
            .into_iter()
            .flatten()
            .collect()
    }

    /// Makes `change` once `check` lets it, given what the context is now,
    /// under the lock every decision reads, and once the person's
    /// protection file holds the choices it leaves, so none holds that the
    /// file does not: says what the context was and what it is.
    fn make(
        &self,
        context: &str,
        change: Change,
        unlock: SignedDuration,
        check: impl FnOnce(&Held, &ContextAccess, &Metadata) -> Result<(), Refused>,
    ) -> Result<(ContextAccess, ContextAccess), Refused> {
        let now = Timestamp::now();
        let metadata =
            (self.metadata)(context).ok_or_else(|| Refused::Unlisted(context.to_owned()))?;
        self.refuse_policy_file(context, change)?;
        let mut held = self.held();
        self.refuse_unreadable(&held)?;
        let ended = held.end_moved(context, Some(metadata));
        let before = self.resolved(&held, context, Some(metadata), now);
        let made = check(&held, &before, &metadata).and_then(|()| {
            let mut changed = held.clone();
            changed.make(context, change, &metadata, unlocked_until(now, unlock));
            if changed.choices != held.choices {
                self.kept.keep(&changed.choices)?;
            }
            *held = changed;
            Ok(())
        });
        let after = self.resolved(&held, context, Some(metadata), now);
        drop(held);
        self.relocked(context, ended);
        made?;
        self.changed();
        Ok((before, after))
    }

    /// Ends an unlock now, which the audit log records.
    pub fn relock(&self, context: &str) {
        let ended = self.held().end_unlock(context);
        if ended {
            self.changed();
        }
        self.relocked(context, ended.then_some("command"));
    }

    /// Ends every unlock now, as the fatal path does before it asks, so
    /// that nothing outlives one while Twigo waits for the person: the
    /// windows, the sessions and the audit log hear each end as at its time.
    /// It takes the lock back from a panic, since ending an unlock only takes
    /// access away.
    pub fn end_unlocks(&self) {
        let ended: Vec<String> = {
            let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
            let ended: Vec<String> = held.unlocks.keys().cloned().collect();
            for context in &ended {
                held.end_unlock(context);
            }
            ended
        };
        if !ended.is_empty() {
            self.changed();
        }
        for context in &ended {
            self.relocked(context, Some("fatal"));
        }
    }

    /// Records what a change of the catalog did to `context`, which no
    /// command made: `before` and `after` are what the catalog said of it,
    /// none where no source listed it. An unlock that the change moved ends
    /// first, on a line of its own; then the context's access before and
    /// after, where its mode, its source or its type changed. It tells
    /// [`Policy::changes`] where the context's access or connection changed.
    /// The catalog calls it as it publishes the change, before anything reads
    /// it and under the lock that reads wait for, so it reads nothing of the
    /// catalog itself, and whatever the tick wakes reads the change.
    pub fn catalog_changed(
        &self,
        context: &str,
        before: Option<Metadata>,
        after: Option<Metadata>,
    ) {
        let now = Timestamp::now();
        let mut held = self.held();
        let ended = held.end_moved(context, after);
        let was = self.resolved(&held, context, before, now);
        let is = self.resolved(&held, context, after, now);
        drop(held);
        self.relocked(context, ended);
        if was != is {
            self.audit.record(&Entry::Catalog {
                context,
                before: &was,
                after: &is,
            });
        }
        let connection = |metadata: Option<Metadata>| metadata.map(|metadata| metadata.connection);
        if was != is || connection(before) != connection(after) {
            self.changed();
        }
    }

    /// Records an unlock that ended `by` a relock, its time, or the context
    /// naming another cluster or none.
    fn relocked(&self, context: &str, by: Option<&str>) {
        if let Some(by) = by {
            self.audit.record(&Entry::Relocked { context, by });
        }
    }

    /// How many times a choice, an unlock or its end changed what `context`
    /// lets through: what someone holds to it lasts only while this stays,
    /// and [`Policy::revision`] too.
    pub fn changes_of(&self, context: &str) -> u64 {
        self.held().changes_of(context)
    }

    /// Tells [`Policy::changes`] as each unlock ends, while the policy lives.
    pub async fn follow_unlocks(&self) {
        let mut changes = self.changes();
        loop {
            let wait = self.expire(Timestamp::now());
            match wait {
                Some(wait) => {
                    tokio::select! {
                        () = tokio::time::sleep(wait) => {}
                        changed = changes.changed() => if changed.is_err() { return },
                    }
                }
                None => {
                    if changes.changed().await.is_err() {
                        return;
                    }
                }
            }
        }
    }

    /// Drops the unlocks that have ended, and says how long to wait before
    /// looking again, while any runs.
    fn expire(&self, now: Timestamp) -> Option<Duration> {
        let mut held = self.held();
        let ended: Vec<String> = held
            .unlocks
            .iter()
            .filter(|(_, unlock)| unlock.until <= now)
            .map(|(context, _)| context.clone())
            .collect();
        for context in &ended {
            held.end_unlock(context);
        }
        let next = held.unlocks.values().map(|unlock| unlock.until).min();
        drop(held);
        if !ended.is_empty() {
            self.changed();
        }
        for context in &ended {
            self.relocked(context, Some("time"));
        }
        next.map(|next| {
            let left = now.duration_until(next).unsigned_abs();
            left.min(RELOCK_CHECK)
        })
    }

    /// Refuses a mode or an unlock where the admin's policy file sets the
    /// context's mode; a type plans there, weighed by what it gives once the
    /// file's entry goes, as it outlives the entry.
    fn refuse_policy_file(&self, context: &str, change: Change) -> Result<(), Refused> {
        if matches!(change, Change::Type { .. }) {
            return Ok(());
        }
        match self.file.mode(context) {
            Some((_, ModeSource::PolicyFile { file, pattern, .. })) => Err(match pattern {
                Some(pattern) => Refused::PolicyFile(pattern, file),
                None => Refused::PolicyFileUnreadable(file),
            }),
            _ => Ok(()),
        }
    }

    /// Where the person's protection file is kept, as a start over names it.
    pub fn protection_file(&self) -> String {
        self.kept.file()
    }

    /// What starting over from the person's protection file would do now,
    /// as it is looked at again: refused unless it could not be read as the
    /// app started, and where it reads now.
    pub fn plan_start_over(&self) -> Result<StartOver, Refused> {
        self.unreadable(&self.held())?.start_over()
    }

    /// The person's protection file that could not be read, which a start
    /// over starts from: refused while it reads, or was not there.
    fn unreadable<'a>(&self, held: &'a Held) -> Result<&'a Unreadable, Refused> {
        held.unreadable.as_ref().ok_or_else(|| self.kept.readable())
    }

    /// Refuses every change while the person's protection file cannot be
    /// read, so nothing writes over it.
    fn refuse_unreadable(&self, held: &Held) -> Result<(), Refused> {
        held.unreadable
            .as_ref()
            .map_or(Ok(()), |unreadable| Err(unreadable.refused()))
    }

    fn changed(&self) {
        self.changes.send_modify(|count| *count += 1);
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().expect("policy lock")
    }

    fn grants(&self) -> MutexGuard<'_, grants::Held> {
        self.grants.lock().expect("grants lock")
    }
}

/// What changes the policy as a person would and approves a process's
/// request: [`Policy::new`] hands out one with the policy, which the core
/// keeps, so nothing else changes a context's protection, starts over, marks
/// a context, mints an approval, or makes an MCP client or changes its
/// grants.
pub struct Steward {
    policy: Arc<Policy>,
}

impl Steward {
    pub fn policy(&self) -> &Arc<Policy> {
        &self.policy
    }

    /// The steward of `policy`, for the tests that change it as a person
    /// would.
    #[cfg(any(test, feature = "test-util"))]
    pub fn of(policy: &Arc<Policy>) -> Self {
        Self {
            policy: Arc::clone(policy),
        }
    }

    /// The person's approval of exactly a terminal's request of `attributes`
    /// on `context`: "once".
    pub fn once(&self, context: &str, attributes: &Attributes) -> Approval {
        Approval::once(context, attributes)
    }

    /// `gate` for the clients of a plan the person confirmed: what lets
    /// through the writes the plan lists, `writes`, each as "once" covers a
    /// request, and no other, still under the context's mode; or for the
    /// clients of an apply preview, whose one write is the dry run that the
    /// gate takes for one.
    pub fn planned(&self, gate: &Gate, writes: &[Attributes]) -> Gate {
        let context = gate.context();
        let approvals = writes
            .iter()
            .map(|write| Approval::once(context, write))
            .collect();
        gate.approving(approvals)
    }

    /// `gate`, an MCP client's, for the clients the core makes `read` of
    /// Secrets with for the client, whose values the core masks before the
    /// client sees them: it lets that `get` or `list` through as a read the
    /// client's grant covers, and no other read of Secrets.
    pub fn masked(&self, gate: &Gate, read: &Attributes) -> Gate {
        gate.approving(vec![Approval::masked(gate.context(), read)])
    }

    /// The lasting approval a person may give from `from` on to a terminal's
    /// ask on `context`, where `deletes` says that its request deletes and
    /// `unmarked` that nobody has said what the context is: it lets every
    /// write and exec of the terminal on `context` through for [`LASTING`],
    /// but what deletes, as its token lives as long as its shell. Never for
    /// a request that deletes, which asks each time, and never on a context
    /// nobody marked, which that ask asks about.
    pub fn lasting(
        &self,
        context: &str,
        deletes: bool,
        unmarked: bool,
        from: Timestamp,
    ) -> Option<Approval> {
        let offered = !deletes && !unmarked;
        let until = from.saturating_add(LASTING).unwrap_or(Timestamp::MAX);
        offered.then(|| Approval::until(context, until))
    }

    /// Makes a change a person confirmed on the context it was planned for,
    /// where `typed` meets the friction it was planned with, while the
    /// context stands as it was planned: a choice, an unlock or its end, or
    /// what the catalog says of it meanwhile refuses it. The audit log
    /// records it with that friction.
    pub fn change(&self, planned: &PlannedChange, typed: Option<&str>) -> Result<(), NotMade> {
        friction::met(&planned.friction, planned.since, typed)?;
        let context = planned.context.as_str();
        let change = planned.change;
        let (before, after) =
            self.policy
                .make(context, change, UNLOCK, |held, before, metadata| {
                    let stands = *before == planned.before
                        && held.changes_of(context) == planned.changes
                        && metadata.revision == planned.revision;
                    stands
                        .then_some(())
                        .ok_or_else(|| Refused::Changed(context.to_owned()))
                })?;
        self.policy.audit.record(&Entry::Protection {
            context,
            change: &change,
            before: &before,
            after: &after,
            by: By::Plan {
                friction: &planned.friction,
            },
        });
        Ok(())
    }

    /// Marks an unmarked context as `environment`, the answer to the ask of
    /// the terminal's process `process`, while nothing has marked it
    /// meanwhile and it still connects to `connection`, as the ask's request
    /// does. The audit log records it, naming the process.
    pub fn mark(
        &self,
        context: &str,
        connection: Connection,
        environment: Environment,
        process: &str,
    ) -> Result<(), Refused> {
        let change = Change::Type {
            environment: Some(environment),
        };
        let (before, after) =
            self.policy
                .make(context, change, UNLOCK, |_, before, metadata| {
                    let unmarked =
                        before.source == ModeSource::Unmarked && metadata.connection == connection;
                    unmarked
                        .then_some(())
                        .ok_or_else(|| Refused::Changed(context.to_owned()))
                })?;
        self.policy.audit.record(&Entry::Protection {
            context,
            change: &change,
            before: &before,
            after: &after,
            by: By::Ask {
                actor: Actor::Terminal.name(),
                process,
            },
        });
        Ok(())
    }

    /// Starts over from the person's protection file that could not be read,
    /// as a person confirmed it, where `typed` meets the friction `planned`
    /// asked, as it is looked at again: the file moves aside, or is gone
    /// already, and the policy holds no choice and no longer reads closed, so
    /// every context is what its locks say, or unmarked. Refused, with
    /// nothing changed, where the file reads now, or where the move fails, so
    /// the next choice writes a new file only once the old one is aside. The
    /// audit log records it with why the file could not be read and that
    /// friction.
    pub fn start_over(&self, planned: &StartOver, typed: Option<&str>) -> Result<(), NotMade> {
        friction::met(&planned.friction, planned.since, typed)?;
        let mut held = self.policy.held();
        let unreadable = self.policy.unreadable(&held)?;
        let started = unreadable.start_over()?;
        unreadable.start(&started)?;
        held.unreadable = None;
        drop(held);
        self.policy.changed();
        self.policy.audit.record(&Entry::StartedOver {
            file: &started.file,
            reason: &started.reason,
            aside: started.aside.as_deref(),
            friction: &planned.friction,
        });
        Ok(())
    }

    /// Makes an MCP client the person named `label`, with an id of its own
    /// that its launch command carries, once the grants' file holds it. The
    /// audit log records it.
    pub fn make_client(&self, label: &str) -> Result<ClientId, GrantRefused> {
        let client = self.policy.grants().make(label, Timestamp::now())?;
        self.policy.audit.record(&Entry::Grant {
            client,
            label,
            change: GrantChange::ClientMade,
        });
        Ok(client)
    }

    /// Gives `client` a grant on `context`, in place of one it had there,
    /// once the grants' file holds it: it reads `namespaces`, and their
    /// pods' logs where `logs` says, while the context's clients reach
    /// `cluster`, the digest of what they reach now. The audit log records
    /// it.
    pub fn give(
        &self,
        client: ClientId,
        context: &str,
        cluster: ClusterDigest,
        namespaces: Namespaces,
        logs: bool,
    ) -> Result<(), GrantRefused> {
        let given = self
            .policy
            .grants()
            .give(client, context, cluster, namespaces, logs);
        let (label, grant) = given?;
        self.policy.audit.record(&Entry::Grant {
            client,
            label: &label,
            change: GrantChange::Given(Granted::of(context, &grant)),
        });
        Ok(())
    }

    /// Withdraws `client`'s grant on `context` at once, whatever the save of
    /// the grants' file does: [`GrantRefused::Unsaved`] says that the file
    /// still names it, so it may come back when Twigo starts again. The
    /// audit log records it.
    pub fn withdraw(&self, client: ClientId, context: &str) -> Result<(), GrantRefused> {
        let mut grants = self.policy.grants();
        let Some((label, grant)) = grants.withdraw(client, context) else {
            return Ok(());
        };
        let saved = grants.save_held();
        drop(grants);
        self.policy.audit.record(&Entry::Grant {
            client,
            label: &label,
            change: GrantChange::Withdrawn(Granted::of(context, &grant)),
        });
        saved
    }

    /// Forgets `client` at once, its grants with it, whatever the save does,
    /// as [`Steward::withdraw`] withdraws one. The audit log records it with
    /// the grants that went.
    pub fn forget_client(&self, client: ClientId) -> Result<(), GrantRefused> {
        let mut grants = self.policy.grants();
        let Some(forgotten) = grants.forget(client) else {
            return Ok(());
        };
        let saved = grants.save_held();
        drop(grants);
        let went = forgotten
            .contexts
            .iter()
            .map(|(context, grant)| Granted::of(context, grant))
            .collect();
        self.policy.audit.record(&Entry::Grant {
            client,
            label: &forgotten.label,
            change: GrantChange::ClientForgotten { grants: went },
        });
        saved
    }
}

#[cfg(any(test, feature = "test-util"))]
impl Policy {
    /// The person's mode for `context`, or none for what its locks say,
    /// unplanned and unrecorded, for the tests that set a mode.
    pub fn set_mode(&self, context: &str, mode: Option<Mode>) -> Result<(), Refused> {
        let change = Change::Mode { mode };
        self.make(context, change, UNLOCK, |_, _, _| Ok(()))
            .map(|_| ())
    }

    /// The person's type for `context`, none for no type, unplanned and
    /// unrecorded, for the tests that mark one.
    pub fn set_environment(
        &self,
        context: &str,
        environment: Option<Environment>,
    ) -> Result<(), Refused> {
        let change = Change::Type { environment };
        self.make(context, change, UNLOCK, |_, _, _| Ok(()))
            .map(|_| ())
    }

    /// Lets `read-only` through as `guarded` for [`UNLOCK`], unplanned and
    /// unrecorded.
    pub fn unlock(&self, context: &str) -> Result<(), Refused> {
        self.unlock_for(context, UNLOCK)
    }

    /// [`Policy::unlock`], for as long as a test can wait.
    pub fn unlock_for(&self, context: &str, length: SignedDuration) -> Result<(), Refused> {
        let change = Change::Unlock;
        self.make(context, change, length, |_, before, _| {
            refuse_unlock(context, change, before)
        })
        .map(|_| ())
    }
}

/// Refuses an unlock of a context that is not `read-only`: one unlocked
/// already may be unlocked anew.
fn refuse_unlock(context: &str, change: Change, before: &ContextAccess) -> Result<(), Refused> {
    let locked = before.mode == Mode::ReadOnly || before.unlocked_until.is_some();
    if change == Change::Unlock && !locked {
        return Err(Refused::NotLocked(context.to_owned(), before.mode.name()));
    }
    Ok(())
}

/// Every set of `locks`, the smallest first.
fn sets(locks: Vec<Outlived>) -> Vec<Vec<Outlived>> {
    let mut sets = vec![Vec::new()];
    for lock in locks {
        let with: Vec<Vec<Outlived>> = sets
            .iter()
            .map(|set| [set.clone(), vec![lock.clone()]].concat())
            .collect();
        sets.extend(with);
    }
    sets.sort_by_key(Vec::len);
    sets
}

fn unlocked_until(now: Timestamp, length: SignedDuration) -> Timestamp {
    now.saturating_add(length).unwrap_or(Timestamp::MAX)
}

/// The strictest of what the kubeconfig and the type lock the context to; of
/// equal ones the kubeconfig's.
fn strictest(metadata: &Metadata, environment: Option<Environment>) -> Option<Lock> {
    let locks = [
        metadata.read_only.then_some(Lock {
            mode: Mode::ReadOnly,
            source: LockSource::Kubeconfig,
        }),
        environment.map(|environment| Lock {
            mode: default_mode(environment),
            source: LockSource::Environment { environment },
        }),
    ];
    locks
        .into_iter()
        .flatten()
        .reduce(|kept, next| if next.mode > kept.mode { next } else { kept })
}

fn mode_source(source: LockSource) -> ModeSource {
    match source {
        LockSource::Kubeconfig => ModeSource::Kubeconfig,
        LockSource::Environment { environment } => ModeSource::Environment { environment },
    }
}

fn default_mode(environment: Environment) -> Mode {
    match environment {
        Environment::Production => Mode::ReadOnly,
        Environment::Staging => Mode::Guarded,
        Environment::Development | Environment::Local => Mode::ReadWrite,
    }
}
