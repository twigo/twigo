//! A shell in a pod's container, or an attach to its main process
//! (ARCHITECTURE 4.6). A plan of the command bus says what it may do, and its
//! run answers with a session that starts once the tab has opened it with the
//! terminal's size. Over the session's channel come the bytes of its output,
//! each frame an `ArrayBuffer`, and its [`ShellEvent`]s in the same order.

use std::fmt;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{Frame, IpcError, Message, SubscriptionId};

/// A pod a shell may be opened in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ShellPod {
    pub space: String,
    pub namespace: String,
    pub pod: String,
}

/// The containers of a pod a shell can reach, those that run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ShellContainers {
    pub containers: Vec<String>,
    /// The one its `kubectl.kubernetes.io/default-container` annotation
    /// names, when that one runs, else the first of `containers`.
    pub default: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ShellTarget {
    pub space: String,
    pub namespace: String,
    pub pod: String,
    pub container: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ShellKind {
    /// Runs a new shell in the container.
    Shell,
    /// Joins the container's main process.
    Attach,
}

/// The containers of a pod that a debug container may look into, its init
/// containers after its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DebugContainers {
    pub containers: Vec<DebugContainer>,
    /// The one its `kubectl.kubernetes.io/default-container` annotation
    /// names, else the first of `containers`.
    pub default: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DebugContainer {
    pub name: String,
    /// Whether it runs, and not since a restart of the last ten minutes: a
    /// debug container sees the processes and the files of one that does,
    /// and gets the variables and the volumes of one that does not.
    pub steady: bool,
    /// Whether the cluster says which user it runs as. A debug container
    /// with its rights runs as the user of its own image where it does not.
    pub user_known: bool,
}

/// What a debug container may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum DebugRights {
    /// What the container it looks into may: its security context and its
    /// user.
    Same,
    /// Root, with the capability to trace processes.
    Root,
}

/// The debug container a session's shell runs in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DebugSession {
    pub container: String,
    /// Where it finds the files of the container it looks into; none for one
    /// that does not run, or whose first process is not the pod's own.
    pub files: Option<String>,
}

/// Starts the session a plan's run answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct OpenShell {
    pub id: SubscriptionId,
    pub cols: u16,
    pub rows: u16,
}

/// What the person typed or pasted, in the order the webview sends it, one
/// call at a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ShellInput {
    pub id: SubscriptionId,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ShellResize {
    pub id: SubscriptionId,
    pub cols: u16,
    pub rows: u16,
}

/// How many bytes of output the terminal has parsed since the last ack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ShellAck {
    pub id: SubscriptionId,
    pub bytes: u32,
}

/// How a session goes; `ended` comes last, after all the output of a process
/// that ended. A session cut short by `relocked`, or by a `connectionLost`
/// from a wake, a moved route or replaced clients, sends only the output it
/// had gathered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ShellEvent {
    /// Waits for a place among the cluster's sessions (ARCHITECTURE 3.2).
    Queued,
    /// Waits for the kubelet to start its debug container, for `reason`, in
    /// the kubelet's words; it says no reason at first.
    Starting {
        reason: Option<String>,
        message: Option<String>,
    },
    Connecting,
    Running,
    Ended {
        end: ShellEnd,
    },
}

/// Why a session ended; none can resume, as an exec cannot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "reason",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ShellEnd {
    Exited {
        code: i32,
    },
    /// A terminal's shell was ended by a signal, named as `kill -l` names
    /// it: `KILL`.
    Signaled {
        signal: String,
    },
    /// An attach ended with no exit code: the kubelet answers `Success` to
    /// any attach that did not fail, whatever the process did.
    Detached,
    /// The container has no shell to run, in the words of its runtime.
    NoShell {
        message: String,
    },
    /// It could not start: the pod has gone, or the cluster refused.
    Failed {
        error: IpcError,
    },
    /// The connection broke before the process said how it ended: a wake, a
    /// moved route, a socket that closed with no status, or a failure of the
    /// stream after output.
    ConnectionLost,
    /// The context became read-only before the session ended, whether it
    /// was parked, queued, connecting or running.
    Relocked,
}

/// What a session's channel carries: its output as bytes, and its events.
#[derive(Clone, PartialEq, TS)]
#[ts(type = "ArrayBuffer | ShellEvent")]
pub enum ShellMessage {
    Output(Vec<u8>),
    Event(ShellEvent),
}

/// Prints the output's size, never the output.
impl fmt::Debug for ShellMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Output(bytes) => write!(f, "Output({} bytes)", bytes.len()),
            Self::Event(event) => f.debug_tuple("Event").field(event).finish(),
        }
    }
}

impl Message for ShellMessage {
    fn frame(self) -> serde_json::Result<Frame> {
        match self {
            Self::Output(bytes) => Ok(Frame::Raw(bytes)),
            Self::Event(event) => serde_json::to_string(&event).map(Frame::Json),
        }
    }
}
