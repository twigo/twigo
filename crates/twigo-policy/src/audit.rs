//! The audit log (ARCHITECTURE 6.4): a JSONL file in the app-data directory,
//! mode 0600, of the requests the gate sent or stopped, or the policy proxy
//! stopped itself, every class but a read of an actor other than the UI, an
//! MCP client's reads that were stopped, and the UI's writes, of every
//! command a person confirmed and how it ended, of every answer to a
//! process's ask but a type that marks its context, and of every call of an
//! MCP client's and how it ended. It names what was asked and where, never
//! a value or a token. Past
//! `LIMITS.size` it moves to `audit.1.jsonl`, the older ones up by one, and
//! `LIMITS.kept` of them stay.
//!
//! It also records each change of a context's protection, a command's, the
//! type an unmarked ask's answer gave, or the catalog's, each unlock's end,
//! each start over from the person's protection file that could not be read,
//! each credential plugin a person trusted, each command of a person's
//! that the policy refused before anything was sent, and each MCP client
//! the person made or forgot and each grant they gave it or withdrew.

use std::borrow::Cow;
use std::path::Path;

use jiff::Timestamp;
use serde::{Serialize, Serializer};
use twigo_ipc::{
    BlockReason, Blocked, ContextAccess, DraftId, ErrorCode, Friction, IpcError, Mode, ModeSource,
    Namespaces, RequestClass,
};
use twigo_log::{Failure, Limits, Rotating, problems};

use crate::grants::Grant;
use crate::{Actor, Attributes, Change, ClientId, ClusterDigest, Refused};

/// The size past which the log moves aside, and how many logs that moved
/// aside stay.
const LIMITS: Limits = Limits {
    size: 8 << 20,
    kept: 5,
};

/// Where entries go; nowhere for the tools and tests that own their clusters.
/// A clone writes to the same log.
#[derive(Clone)]
pub struct Audit {
    log: Option<Rotating>,
}

/// One line of the log, which [`Audit::record`] stamps with its time.
#[derive(Debug, Serialize)]
#[serde(
    tag = "event",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Entry<'a> {
    /// A request the gate let out to the server, or it or the policy proxy
    /// stopped.
    Request {
        context: &'a str,
        actor: &'a str,
        /// The MCP client whose agent asked, none for another actor.
        #[serde(skip_serializing_if = "Option::is_none")]
        client: Option<ClientId>,
        verb: &'a str,
        target: &'a str,
        class: RequestClass,
        mode: Mode,
        /// None when the gate let it on to the connection, just above the
        /// socket; a retry below the gate is noted again, as sent again.
        blocked: Option<BlockReason>,
    },
    /// A person confirmed a command, through `friction`.
    Confirmed {
        context: &'a str,
        command: &'a str,
        target: &'a str,
        mode: Mode,
        friction: &'a Friction,
        /// The agent's draft it applies, none for the person's own edit.
        #[serde(skip_serializing_if = "Option::is_none")]
        proposed: Option<&'a Proposal>,
    },
    /// What became of a process's ask through the policy proxy: `once`,
    /// `lasting`, `denied`, `nobody` when no window could ask, or `withdrawn`.
    Approval {
        context: &'a str,
        actor: &'a str,
        /// As Twigo named the process: `Terminal 2`.
        process: &'a str,
        verb: &'a str,
        target: &'a str,
        mode: Mode,
        answer: &'a str,
    },
    /// A confirmed command ended: `done`, `stopped` or `failed`, as it says.
    Ended {
        context: &'a str,
        command: &'a str,
        target: &'a str,
        outcome: &'a str,
        /// What a command that finished says, in Twigo's words.
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<&'a str>,
        /// What a command that failed, or a stopped one with requests that
        /// failed, says in place of their messages, which may quote a value
        /// the server refused.
        #[serde(skip_serializing_if = "<[_]>::is_empty")]
        codes: &'a [ErrorCode],
    },
    /// A change of a context's protection: what the context was before and
    /// is after, a lock that a person's mode sets aside named in its source.
    Protection {
        context: &'a str,
        change: &'a Change,
        before: &'a ContextAccess,
        after: &'a ContextAccess,
        by: By<'a>,
    },
    /// An unlock ended before a person changed the context: by a relock
    /// (`command`), by its time (`time`), as the context named another
    /// cluster (`moved`) or none (`unlisted`), or as Twigo met an error it
    /// cannot go on from (`fatal`).
    Relocked { context: &'a str, by: &'a str },
    /// What the catalog says of a context changed its mode, its source or
    /// its type, with no command: its kubeconfig was edited, or a source
    /// listed it or stopped listing it.
    Catalog {
        context: &'a str,
        before: &'a ContextAccess,
        after: &'a ContextAccess,
    },
    /// A person trusted a credential plugin: its digest and the program it
    /// runs, none where no context lists it now; never its arguments or
    /// environment, which may hold tokens.
    Trusted {
        digest: &'a str,
        program: Option<&'a str>,
    },
    /// The policy refused a command of a person's before anything was sent,
    /// named as `confirmed` names one, with the context it acts on as the
    /// policy read it, none for what acts on no context.
    Refused {
        #[serde(flatten)]
        on: Option<On<'a>>,
        command: &'a str,
        target: &'a str,
        why: Why<'a>,
    },
    /// The person started over from their protection file that could not
    /// be read for `reason`, through `friction`: `file` moved to `aside`,
    /// none where it was gone, so nothing moved.
    StartedOver {
        file: &'a str,
        reason: &'a str,
        aside: Option<&'a str>,
        friction: &'a Friction,
    },
    /// A call of an MCP client's.
    Mcp(&'a McpCall<'a>),
    /// A change of what an MCP client reads: the person made or forgot it,
    /// or gave or withdrew one of its grants.
    Grant {
        client: ClientId,
        /// What the person named it.
        label: &'a str,
        #[serde(flatten)]
        change: GrantChange<'a>,
    },
}

/// What changed of an MCP client's grants.
#[derive(Debug, Serialize)]
#[serde(
    tag = "change",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum GrantChange<'a> {
    ClientMade,
    Given(Granted<'a>),
    Withdrawn(Granted<'a>),
    /// With the grants that went with it.
    ClientForgotten {
        grants: Vec<Granted<'a>>,
    },
}

/// A grant as the audit log names it.
#[derive(Debug, Serialize)]
pub(crate) struct Granted<'a> {
    context: &'a str,
    cluster: ClusterDigest,
    namespaces: &'a Namespaces,
    logs: bool,
}

impl<'a> Granted<'a> {
    pub(crate) fn of(context: &'a str, grant: &'a Grant) -> Self {
        Self {
            context,
            cluster: grant.cluster,
            namespaces: &grant.namespaces,
            logs: grant.logs,
        }
    }
}

/// The context a refused command acts on, with the mode and source the
/// policy read of it.
#[derive(Debug, Serialize)]
pub(crate) struct On<'a> {
    context: &'a str,
    mode: Mode,
    source: &'a ModeSource,
}

impl<'a> On<'a> {
    fn of(context: &'a str, access: &'a ContextAccess) -> Self {
        Self {
            context,
            mode: access.mode,
            source: &access.source,
        }
    }
}

/// Why the policy refused a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Why<'a> {
    /// The gate stopped one of the command's writes.
    Gate { reason: BlockReason },
    /// The admin's policy file sets the context's mode.
    PolicyFile,
    /// The person's protection file cannot be read.
    ProtectionUnreadable,
    /// The person's protection file could not be written.
    Unsaved,
    /// The person's protection file can be read, so there is nothing to
    /// start over from.
    ProtectionReadable,
    /// The person's protection file that could not be read reads now.
    Restored,
    /// The person's protection file could not be moved aside.
    Unmoved,
    /// An unlock of a context that is not locked.
    NotLocked,
    /// No source lists the context.
    Unlisted,
    /// What the context lets through changed since the plan.
    Changed,
    /// The context now asks for more friction than the plan went through.
    Friction {
        planned: &'a Friction,
        now: &'a Friction,
    },
}

impl From<&Refused> for Why<'_> {
    fn from(refused: &Refused) -> Self {
        match refused {
            Refused::PolicyFile(..) | Refused::PolicyFileUnreadable(_) => Self::PolicyFile,
            Refused::ProtectionUnreadable(_) => Self::ProtectionUnreadable,
            Refused::Unsaved(..) => Self::Unsaved,
            Refused::ProtectionReadable(_) => Self::ProtectionReadable,
            Refused::Restored(_) => Self::Restored,
            Refused::Unmoved(..) => Self::Unmoved,
            Refused::NotLocked(..) => Self::NotLocked,
            Refused::Unlisted(_) => Self::Unlisted,
            Refused::Changed(_) => Self::Changed,
        }
    }
}

/// A call of an MCP client's, as an `mcp` line names it: what it asked of
/// what and where, never a filter, a selector, a field or anything it
/// answered. Each text its agent sent is cut to its bound, as an agent may
/// send any text.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpCall<'a> {
    /// None for an agent whose launch named no client Twigo could make.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<ClientId>,
    /// What the person named the client; none for a client the grants'
    /// file does not hold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<&'a str>,
    /// The agent's connection to Twigo's MCP server, which its calls share.
    pub session: u64,
    #[serde(serialize_with = "cut::<WORD, _>")]
    pub tool: &'a str,
    /// None for a call on no context.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "cut_some::<NAME, _>"
    )]
    pub context: Option<&'a str>,
    /// The cluster the context reached; none where the call reached none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cluster: Option<ClusterDigest>,
    /// The context's mode as the call read it; none where it read none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
    /// What the call names, in the order it names them.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub targets: &'a [McpTarget<'a>],
    #[serde(flatten)]
    pub outcome: McpOutcome,
    /// What the dry run of a `diff` that answered found, in Twigo's word:
    /// `changed`, `conflicts`, `unchanged`, `invalid` or `immutable`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<&'static str>,
    /// The draft a `diff` kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<DraftId>,
}

/// The draft of an MCP client's that a command a person confirmed applies,
/// as a `confirmed` line names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Proposal {
    pub client: ClientId,
    /// What the person named the client.
    #[serde(serialize_with = "cut::<NAME, _>")]
    pub label: String,
    pub draft: DraftId,
    /// Whether the person changed the draft's object before applying it.
    pub changed: bool,
}

/// A kind, a namespace or an object an MCP client's call names, and what
/// its `access` check asks of it.
#[derive(Debug, Serialize)]
pub struct McpTarget<'a> {
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "cut_some::<WORD, _>"
    )]
    pub verb: Option<&'a str>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "cut_some::<NAME, _>"
    )]
    pub kind: Option<&'a str>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "cut_some::<WORD, _>"
    )]
    pub subresource: Option<&'a str>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "cut_some::<NAMESPACE, _>"
    )]
    pub namespace: Option<&'a str>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "cut_some::<NAME, _>"
    )]
    pub name: Option<&'a str>,
}

/// The most characters an `mcp` line keeps of a word an agent sends: a
/// tool's name, a verb or a subresource.
const WORD: usize = 64;

/// The most characters an `mcp` line keeps of a name an agent sends: an
/// object's, as Kubernetes bounds most names, a DNS subdomain
/// ([validation.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apimachinery/pkg/util/validation/validation.go#L190-L191)),
/// a kind's, whose plural and group a custom resource's definition joins in
/// such a name
/// ([validation.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiextensions-apiserver/pkg/apis/apiextensions/validation/validation.go#L78-L81)),
/// and a context's, which nothing bounds; and of an MCP client's label in a
/// `confirmed` line, which nothing bounds where the person names it.
const NAME: usize = 253;

/// The most characters an `mcp` line keeps of a namespace an agent sends,
/// as Kubernetes bounds a namespace's name, a DNS label
/// ([generic.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apimachinery/pkg/api/validation/generic.go#L66-L69)).
const NAMESPACE: usize = 63;

/// `text` where it holds at most `MOST` characters, else its first ones and
/// `…`, as many as that.
fn bounded<const MOST: usize>(text: &str) -> Cow<'_, str> {
    if text.chars().nth(MOST).is_none() {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.chars().take(MOST - 1).chain(['…']).collect())
}

fn cut<const MOST: usize, S: Serializer>(
    text: &impl AsRef<str>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&bounded::<MOST>(text.as_ref()))
}

fn cut_some<const MOST: usize, S: Serializer>(
    text: &Option<&str>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match text {
        Some(text) => serializer.serialize_some(&*bounded::<MOST>(text)),
        None => serializer.serialize_none(),
    }
}

/// How an MCP client's call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum McpOutcome {
    /// With how many things, and how many values in them were masked.
    Answered {
        items: u32,
        masked: u32,
    },
    /// The policy refused it, or a request it sent.
    Refused {
        reason: BlockReason,
    },
    Failed {
        code: ErrorCode,
    },
    /// Its agent left before it ended, as when it cancels the request.
    Cancelled,
}

/// A terminal's request that the policy proxy asked the person about, as an
/// `approval` line names it.
pub struct Asked<'a> {
    pub context: &'a str,
    /// As Twigo named the process: `Terminal 2`.
    pub process: &'a str,
    pub verb: &'a str,
    pub target: &'a str,
}

/// Who changed a context's protection.
#[derive(Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum By<'a> {
    /// A plan of the command bus the person confirmed through `friction`.
    Plan { friction: &'a Friction },
    /// The person's answer to the ask of a process through the policy
    /// proxy, named as an approval names it.
    Ask { actor: &'a str, process: &'a str },
}

#[derive(Serialize)]
struct Line<'a> {
    at: Timestamp,
    #[serde(flatten)]
    entry: &'a Entry<'a>,
}

/// The diagnostics log holds what the open file could not do, since a
/// launched app's stderr reaches nobody; the window is told only of a line
/// that was lost.
fn unrecorded(failure: &Failure<'_>) {
    tracing::error!(path = %failure.path.display(), error = %failure.error, "the audit log {}", failure.what);
    if failure.lost {
        problems::report(IpcError::new(
            ErrorCode::AuditUnwritten,
            "The audit log could not be written, so some of what Twigo sent to a cluster is not recorded",
        ));
    }
}

impl Audit {
    /// The log at `path`, appended to, its directory made if the app's first
    /// run has not made it yet. A file that cannot be opened is logged and
    /// keeps nothing: the log records, it guards nothing.
    pub fn open(path: &Path) -> Self {
        match Rotating::open(path, LIMITS, unrecorded) {
            Ok(log) => Self { log: Some(log) },
            Err(error) => {
                tracing::error!(path = %path.display(), %error, "the audit log cannot be opened, so nothing is recorded");
                problems::report(IpcError::new(
                    ErrorCode::AuditOff,
                    "The audit log could not be opened, so Twigo records none of what it sends to a cluster",
                ));
                Self::off()
            }
        }
    }

    pub fn off() -> Self {
        Self { log: None }
    }

    pub(crate) fn record(&self, entry: &Entry<'_>) {
        let Some(log) = &self.log else {
            return;
        };
        let mut line = serde_json::to_vec(&Line {
            at: Timestamp::now(),
            entry,
        })
        .expect("an entry serializes");
        line.push(b'\n');
        if log.append(&line) {
            problems::clear(ErrorCode::AuditUnwritten);
        }
    }

    /// A request the gate let out or stopped, or the policy proxy stopped on
    /// the policy's word before it met the gate: of an actor other than the
    /// UI every class but a read, of an MCP client its reads and reads of
    /// Secrets that were stopped, and of the UI its writes, as the command
    /// bus logs its commands. An MCP client's reads that went out, the reads
    /// of Secrets the core masks for it among them, are its calls', which
    /// [`Audit::mcp`] names, each read many times over: by discovery, by
    /// each page of a list, by each need of a describer. An MCP client's
    /// target has the namespace and the name its agent sent cut as its
    /// `mcp` line cuts them.
    pub fn request(
        &self,
        context: &str,
        actor: Actor,
        attributes: &Attributes,
        mode: Mode,
        blocked: Option<BlockReason>,
    ) {
        let logged = match (actor, attributes.class) {
            (Actor::Mcp(_), RequestClass::Read | RequestClass::SecretRead) => blocked.is_some(),
            (_, RequestClass::Read) => false,
            (Actor::Ui, class) => class == RequestClass::Write,
            (Actor::Terminal | Actor::Mcp(_), _) => true,
        };
        if !logged {
            return;
        }
        let (client, target) = match actor {
            Actor::Mcp(client) => {
                let sent = Attributes {
                    namespace: attributes
                        .namespace
                        .as_deref()
                        .map(|namespace| bounded::<NAMESPACE>(namespace).into_owned()),
                    name: attributes
                        .name
                        .as_deref()
                        .map(|name| bounded::<NAME>(name).into_owned()),
                    ..attributes.clone()
                };
                (Some(client), sent.target())
            }
            Actor::Ui | Actor::Terminal => (None, attributes.target()),
        };
        self.record(&Entry::Request {
            context,
            actor: actor.name(),
            client,
            verb: &attributes.verb,
            target: &target,
            class: attributes.class,
            mode,
            blocked,
        });
    }

    /// A call of an MCP client's and how it ended.
    pub fn mcp(&self, call: &McpCall<'_>) {
        self.record(&Entry::Mcp(call));
    }

    /// The gate refused a command of a person's before it sent anything.
    pub fn gate_refused(&self, context: &str, command: &str, target: &str, blocked: &Blocked) {
        self.record(&Entry::Refused {
            on: Some(On {
                context,
                mode: blocked.mode,
                source: &blocked.source,
            }),
            command,
            target,
            why: Why::Gate {
                reason: blocked.reason,
            },
        });
    }

    /// The policy refused a command of a person's as it ran, since its
    /// context, which `access` is now, asks for `now` and the person went
    /// through `planned`.
    pub fn friction_refused(
        &self,
        context: &str,
        access: &ContextAccess,
        command: &str,
        target: &str,
        planned: &Friction,
        now: &Friction,
    ) {
        self.record(&Entry::Refused {
            on: Some(On::of(context, access)),
            command,
            target,
            why: Why::Friction { planned, now },
        });
    }

    /// The policy refused a change of `context`'s protection, which `access`
    /// is now, as it was planned or as it ran.
    pub fn change_refused(
        &self,
        context: &str,
        access: &ContextAccess,
        command: &str,
        refused: &Refused,
    ) {
        self.record(&Entry::Refused {
            on: Some(On::of(context, access)),
            command,
            target: context,
            why: Why::from(refused),
        });
    }

    /// The policy refused a start over from the person's protection `file`,
    /// which acts on no context.
    pub fn start_over_refused(&self, command: &str, file: &str, refused: &Refused) {
        self.record(&Entry::Refused {
            on: None,
            command,
            target: file,
            why: Why::from(refused),
        });
    }

    /// A person confirmed `command` on `target` in `context`, whose mode was
    /// `mode`, through `friction`, applying the agent's draft `proposed`
    /// where it names one: what it returns records how it ended.
    pub fn confirmed(
        &self,
        context: &str,
        command: &str,
        target: &str,
        mode: Mode,
        friction: &Friction,
        proposed: Option<&Proposal>,
    ) -> Confirmed {
        self.record(&Entry::Confirmed {
            context,
            command,
            target,
            mode,
            friction,
            proposed,
        });
        Confirmed {
            audit: self.clone(),
            context: context.to_owned(),
            command: command.to_owned(),
            target: target.to_owned(),
            ended: false,
        }
    }

    /// How a process's ask ended, in a context whose mode is `mode` now.
    pub fn approval(&self, asked: &Asked<'_>, mode: Mode, answer: &str) {
        self.record(&Entry::Approval {
            context: asked.context,
            actor: Actor::Terminal.name(),
            process: asked.process,
            verb: asked.verb,
            target: asked.target,
            mode,
            answer,
        });
    }

    /// A person trusted the credential plugin of `digest`, which runs
    /// `program`, none where no context lists it now.
    pub fn trusted(&self, digest: &str, program: Option<&str>) {
        self.record(&Entry::Trusted { digest, program });
    }
}

/// A command a person confirmed, whose `ended` line it writes once: as the
/// run says, or `failed`, with no code, where it is dropped before, as when
/// the run's task is dropped or a panic goes past what contains it.
#[must_use = "dropping it records the command as failed"]
pub struct Confirmed {
    audit: Audit,
    context: String,
    command: String,
    target: String,
    ended: bool,
}

impl Confirmed {
    /// Records how the command ended: `done`, `stopped` or `failed`, with
    /// Twigo's sentence where it finished and the codes of what failed.
    pub fn ended(mut self, outcome: &str, message: Option<&str>, codes: &[ErrorCode]) {
        self.end(outcome, message, codes);
    }

    fn end(&mut self, outcome: &str, message: Option<&str>, codes: &[ErrorCode]) {
        self.ended = true;
        self.audit.record(&Entry::Ended {
            context: &self.context,
            command: &self.command,
            target: &self.target,
            outcome,
            message,
            codes,
        });
    }
}

impl Drop for Confirmed {
    fn drop(&mut self) {
        if !self.ended {
            self.end("failed", None, &[]);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use super::*;

    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn listed(code: ErrorCode) -> bool {
        problems::watch()
            .borrow()
            .iter()
            .any(|problem| problem.code == code)
    }

    #[test]
    fn a_confirmed_command_dropped_before_it_ended_is_recorded_failed_and_one_that_ended_once() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("audit.jsonl");
        let audit = Audit::open(&path);
        let confirmed = || {
            audit.confirmed(
                "kind-a",
                "delete",
                "configmaps/m in a",
                Mode::ReadWrite,
                &Friction::Confirm,
                None,
            )
        };
        drop(confirmed());
        confirmed().ended("done", Some("Deleted config map m"), &[]);

        let lines: Vec<String> = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| {
                let (_, rest) = line.split_once(r#"","#).unwrap();
                format!("{{{rest}")
            })
            .collect();
        let line = r#"{"event":"confirmed","context":"kind-a","command":"delete","target":"configmaps/m in a","mode":"read-write","friction":{"kind":"confirm"}}"#;
        let ended = |how: &str| {
            format!(
                r#"{{"event":"ended","context":"kind-a","command":"delete","target":"configmaps/m in a",{how}}}"#
            )
        };
        assert_eq!(
            lines,
            [
                line.to_owned(),
                ended(r#""outcome":"failed""#),
                line.to_owned(),
                ended(r#""outcome":"done","message":"Deleted config map m""#),
            ]
        );
    }

    #[test]
    fn a_confirmed_line_names_the_agent_s_draft_it_applies_with_the_label_bounded() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("audit.jsonl");
        let audit = Audit::open(&path);
        let proposal = Proposal {
            client: ClientId::mint(),
            label: "a".repeat(300),
            draft: DraftId::new([7; 16]),
            changed: true,
        };

        drop(audit.confirmed(
            "kind-a",
            "apply",
            "deployments/web in a",
            Mode::ReadWrite,
            &Friction::AtOnce,
            Some(&proposal),
        ));

        let text = std::fs::read_to_string(&path).unwrap();
        let line: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(
            line["proposed"],
            serde_json::json!({
                "client": proposal.client.to_string(),
                "label": format!("{}…", "a".repeat(NAME - 1)),
                "draft": "07".repeat(16),
                "changed": true,
            })
        );
    }

    #[test]
    fn a_log_that_cannot_open_is_a_problem_the_window_is_told() {
        let home = tempfile::tempdir().unwrap();
        let blocked = home.path().join("blocked");
        std::fs::write(&blocked, "").unwrap();
        problems::clear(ErrorCode::AuditOff);
        Audit::open(&blocked.join("audit.jsonl"));
        assert!(listed(ErrorCode::AuditOff));
    }

    #[test]
    fn a_log_that_cannot_move_aside_says_so_in_the_diagnostics_log_at_error_and_loses_no_line() {
        let _serial = serial();
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("audit.jsonl");
        std::fs::write(&path, vec![b'\n'; LIMITS.size as usize]).unwrap();
        std::fs::write(home.path().join("audit.4.jsonl"), "").unwrap();
        let oldest = home.path().join("audit.5.jsonl");
        std::fs::create_dir(&oldest).unwrap();
        std::fs::write(oldest.join("kept"), "").unwrap();

        let events = twigo_log::capture();
        problems::clear(ErrorCode::AuditUnwritten);
        Audit::open(&path).record(&Entry::Ended {
            context: "kind-a",
            command: "apply",
            target: "deployments/web",
            outcome: "done",
            message: None,
            codes: &[],
        });
        assert!(!listed(ErrorCode::AuditUnwritten));
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains(r#""event":"ended""#)
        );

        let [event] = &events.lines()[..] else {
            panic!("one event: {:?}", events.lines());
        };
        assert_eq!(event["level"], "ERROR");
        assert_eq!(event["target"], "twigo_policy::audit");
        assert_eq!(
            event["fields"]["message"],
            "the audit log could not move aside"
        );
        assert_eq!(event["fields"]["path"], path.to_str().unwrap());
        assert!(
            event["fields"]["error"]
                .as_str()
                .is_some_and(|error| !error.is_empty())
        );
    }

    #[test]
    fn only_a_lost_line_is_a_problem_the_window_is_told_and_until_a_line_lands() {
        let _serial = serial();
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("audit.jsonl");
        let error = std::io::Error::other("no space left");
        problems::clear(ErrorCode::AuditUnwritten);
        unrecorded(&Failure {
            path: &path,
            what: "could not move aside",
            lost: false,
            error: &error,
        });
        assert!(!listed(ErrorCode::AuditUnwritten));
        unrecorded(&Failure {
            path: &path,
            what: "could not be written",
            lost: true,
            error: &error,
        });
        assert!(listed(ErrorCode::AuditUnwritten));

        Audit::open(&path).record(&Entry::Ended {
            context: "kind-a",
            command: "apply",
            target: "deployments/web",
            outcome: "done",
            message: None,
            codes: &[],
        });
        assert!(!listed(ErrorCode::AuditUnwritten));
    }
}
