//! The approval broker (ARCHITECTURE 6.4): a process that reaches a cluster
//! through the policy proxy asks before a write or an exec in a `guarded`
//! context, and the person answers in the window the process belongs to.
//! Nothing passes while an ask waits, and a window that cannot ask denies.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Environment, IpcError, RequestClass};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ApprovalId(pub u32);

/// What a process asks to do, for the person to allow or deny.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ApprovalAsk {
    pub id: ApprovalId,
    pub context: String,
    /// The process, as Twigo named it when it gave the process its token:
    /// `Terminal 2`.
    pub process: String,
    /// What the client says it runs, `kubectl apply`, from its own
    /// `Kubectl-Command` header: a label, never checked.
    pub command: Option<String>,
    /// The word a person reads in `"Allow Terminal 2 to <verb> <target>"`:
    /// `exec` for `pods/exec` and `attach` for `pods/attach`, which RBAC
    /// calls `create` or `get`, `evict` for `pods/eviction`, which RBAC calls
    /// `create`, and RBAC's verb otherwise: `create`, `patch`, `delete`.
    pub verb: String,
    /// `write` or `exec`.
    pub class: RequestClass,
    /// As people and `kubectl` name it: `deployments/web in default`; a
    /// create by the name its dry run stores, or its `generateName` and `…`
    /// where the server generated that name, and by its path alone where no
    /// dry run could say: `configmaps in default`; an exec, an attach or an
    /// eviction by its pod alone, as `verb` says the rest:
    /// `pods/web-1 in default`.
    pub target: String,
    /// Whom the request acts as, from `kubectl --as`, `--as-group` and
    /// `--as-uid`: the user and, when the request names them, the groups,
    /// the uid and the extras, in one line: `x, groups system:masters`.
    pub impersonate: Option<String>,
    pub detail: ApprovalDetail,
    /// Whether the context's name must be typed before it is allowed: a
    /// delete's, a pod's eviction's among them.
    pub typed: bool,
    /// How long an answer of `lasting` holds, offered for a terminal's asks
    /// but a delete's: every write and exec of this process on this context
    /// for that long, deletes excepted. Any other process is allowed once.
    pub lasting_minutes: Option<u32>,
    /// Nobody has said what the context is: the person answers `mark` with
    /// its type, or `deny`, and the request then meets the mode that type
    /// gives, which may ask again.
    pub unmarked: bool,
}

/// What Twigo could show of what the request would do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ApprovalDetail {
    /// The object as it is and as a dry run of the same request would store
    /// it, both masked for a Secret and for a ConfigMap that holds a Helm
    /// release.
    Diff {
        /// Null for a create.
        #[cfg_attr(feature = "ts", ts(type = "unknown"))]
        live: Value,
        #[cfg_attr(feature = "ts", ts(type = "unknown"))]
        result: Value,
        /// The server's `Warning` headers on the dry run; for a Secret or a
        /// ConfigMap that holds a Helm release, one line of Twigo's in their
        /// place, as they may quote its values or the release.
        warnings: Vec<String>,
    },
    /// What an exec runs or an attach joins; `command` is empty for an
    /// attach.
    Session {
        container: Option<String>,
        command: Vec<String>,
        tty: bool,
        stdin: bool,
    },
    /// A delete or a pod's eviction, with the propagation its options ask
    /// for.
    Delete { propagation: Option<String> },
    /// No dry run could say what it does, and why; the request's body as
    /// sent where it can be shown, never a Secret's or one of a ConfigMap
    /// that holds a Helm release.
    Unknown {
        reason: NoDiff,
        body: Option<String>,
    },
}

/// Why a write has no diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "reason",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum NoDiff {
    /// A subresource, such as `scale`, which no dry run covers.
    Subresource,
    /// An aggregated API server serves it, which may not honour a dry run.
    Aggregated,
    /// Whether an aggregated API server serves it could not be read.
    Unverified,
    /// The server refused the dry run, in its words, or for a Secret or a
    /// ConfigMap that holds a Helm release in Twigo's, as the server's may
    /// quote its values or the release, while the write itself may pass: a
    /// webhook that does not support dry runs.
    Refused { error: IpcError },
    /// Not a resource Twigo can read: a path outside the API's resources, or
    /// a write that no dry run covers, as a review of authorization.k8s.io
    /// answers whatever `dryRun` says.
    NotAResource,
}

/// What the broker tells a window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "event",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ApprovalEvent {
    Asked {
        ask: Box<ApprovalAsk>,
    },
    /// The ask needs no answer any more: the process gave up, ended, or the
    /// context's mode changed.
    Withdrawn {
        id: ApprovalId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ApprovalAnswer {
    Deny,
    Once,
    /// For the ask's `lasting_minutes`.
    Lasting,
    /// For an `unmarked` ask: what the context is.
    Mark {
        environment: Environment,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AnswerApproval {
    pub id: ApprovalId,
    pub answer: ApprovalAnswer,
    /// What the person typed, for an ask with `typed`.
    pub typed: Option<String>,
}
