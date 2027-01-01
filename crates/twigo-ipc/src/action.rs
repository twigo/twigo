//! Commands that change a cluster or show secret-grade data, as the command
//! bus plans and runs them (ARCHITECTURE 5.1, 6.4): the webview asks for a
//! plan by resource references, draws the friction the plan names, and runs
//! the plan by its id with what proves the friction was met.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    ActionRequest, DebugRights, DebugSession, Environment, Gvr, HelmPart, IpcError, Mode,
    Namespaces, ObjectRef, PreviewId, ShellKind, ShellTarget, SubscriptionId,
};

/// An object of a space, by its resource as discovery names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ResourceRef {
    pub gvr: Gvr,
    pub namespaced: bool,
    /// None for a cluster-scoped object.
    pub namespace: Option<String>,
    pub name: String,
}

/// What a person asks a command to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PlanRequest {
    /// Deletes objects of one resource as `kubectl delete` does: their
    /// dependents in the background, then waits until they are gone.
    Delete {
        space: String,
        targets: Vec<ResourceRef>,
    },
    /// Sets the replicas of an object with a `scale` subresource, as
    /// `kubectl scale` does.
    Scale {
        space: String,
        target: ResourceRef,
        replicas: u32,
    },
    /// Replaces a Deployment's, StatefulSet's or DaemonSet's pods, as
    /// `kubectl rollout restart` does.
    Restart { space: String, target: ResourceRef },
    /// Marks a node unschedulable, or schedulable again, as `kubectl cordon`
    /// and `kubectl uncordon` do.
    Cordon {
        space: String,
        node: String,
        unschedulable: bool,
    },
    /// Cordons a node and evicts its pods as `kubectl drain
    /// --ignore-daemonsets` does; a plan that finds pods kubectl would
    /// refuse evicts them too, as `--force` and `--delete-emptydir-data` do,
    /// and asks for more.
    Drain { space: String, node: String },
    /// Creates a Job from a CronJob's template now, as `kubectl create job
    /// --from=cronjob/…` does.
    Trigger {
        space: String,
        namespace: String,
        name: String,
    },
    /// Suspends a Job or a CronJob, or resumes it.
    Suspend {
        space: String,
        target: ResourceRef,
        suspend: bool,
    },
    /// Puts back what the space's last action did, while its undo lasts.
    Undo { space: String },
    /// Shows a value of an open Secret.
    Reveal { object: SubscriptionId, key: String },
    /// Shows a part of the revision an open release shows, refused once it
    /// shows another.
    RevealHelm {
        release: SubscriptionId,
        revision: u32,
        part: HelmPart,
    },
    /// Applies what a preview prepared, or for a Pod or a Job whose edit
    /// the server refused as immutable deletes it and creates it anew.
    Apply { space: String, preview: PreviewId },
    /// Rolls a Deployment, a StatefulSet or a DaemonSet back to the revision
    /// a preview dry-ran, as `kubectl rollout undo --to-revision` does.
    Rollback { space: String, preview: PreviewId },
    /// Does with objects of one kind what an extension says can be done with
    /// them (ARCHITECTURE 5.3).
    Extension(ActionRequest),
    /// Opens a shell in a container or attaches to its main process, as
    /// `kubectl exec -it` and `kubectl attach -it` do.
    Shell {
        target: ShellTarget,
        kind: ShellKind,
    },
    /// Adds a debug container of `image` to a pod and opens a shell in it,
    /// as `kubectl debug` does. `target` names the container it looks into.
    Debug {
        target: ShellTarget,
        image: String,
        rights: DebugRights,
    },
    /// Sets the person's mode for a context, none for what its locks say
    /// (ARCHITECTURE 6.4). Refused under the admin's policy file.
    SetMode { context: String, mode: Option<Mode> },
    /// Marks a context as a type, none for no type whatever its kubeconfig
    /// says. A type outlives the admin's policy file and the other locks, so
    /// it is weighed by what it gives once they go. Answers the question of
    /// an unmarked context too.
    SetEnvironment {
        context: String,
        environment: Option<Environment>,
    },
    /// Lets a `read-only` context through as `guarded` for 15 minutes.
    /// Refused under the admin's policy file.
    Unlock { context: String },
    /// Lets an MCP client read a context: `namespaces`, and their pods' logs
    /// where `logs` says, on the cluster the context reaches as it is
    /// planned, in place of what it read there.
    McpGrant {
        client: String,
        context: String,
        namespaces: Namespaces,
        logs: bool,
    },
    /// Moves the person's protection file that cannot be read aside, where
    /// it is still there, and starts with no mode or type they set, so
    /// every context is what its locks say, or unmarked. Refused while the
    /// file can be read.
    StartOver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
pub struct PlanId(pub u32);

/// What a command will do, for the person to confirm. It runs only by its
/// id, once, on the cluster it was planned for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub id: PlanId,
    /// The context it acts on, none for what acts on no context, as
    /// starting over from the person's protection file.
    pub context: Option<PlanContext>,
    pub friction: Friction,
    /// The question a dialog asks, naming the cluster: `Delete pod web-1
    /// from kind-a?`
    pub question: String,
    /// What the confirming button says: `Delete pod`.
    pub confirm: String,
    /// Whether it takes something away for good, grants rights or registers a
    /// server, which its button shows.
    pub destructive: bool,
    /// What follows, a sentence each.
    pub consequences: Vec<String>,
    /// The exact objects it acts on and those that follow, by what happens
    /// to them.
    pub affected: Vec<Affected>,
    /// The kubectl or helm command that does the same; none for what only
    /// Twigo does, such as a change of a context's mode, and for an action of
    /// an extension on more objects than a person would paste lines for.
    pub command_line: Option<String>,
    /// What a toast says while it counts down or runs: `Deleting pod web-1`.
    pub doing: String,
    /// What the server's dry run of its writes answered; none for a command
    /// whose plan makes none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dry_run: Option<DryRun>,
}

/// What the API server says a plan's writes come to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DryRun {
    /// One for each write.
    pub changes: Vec<PlanChange>,
    /// What the server warns of, each once.
    pub warnings: Vec<String>,
}

/// What one write does to its object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PlanChange {
    /// The object it changes or makes, by the name its `generateName` starts
    /// where the server picks the rest.
    pub object: ObjectRef,
    /// It makes the object, and otherwise changes one.
    pub creates: bool,
    /// What changes in it as YAML, each field under those that hold it, and
    /// nothing of what stays; a new object whole.
    pub lines: Vec<ChangedLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ChangedLine {
    pub mark: LineMark,
    /// With its indentation.
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum LineMark {
    /// It holds what changes.
    Kept,
    Removed,
    Added,
}

/// The context a plan acts on, with its type and mode as it was planned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PlanContext {
    pub name: String,
    pub environment: Option<Environment>,
    pub mode: Mode,
}

/// Objects that one thing happens to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Affected {
    /// What happens to them: `With it go`, `Evicts`.
    pub title: String,
    pub objects: Vec<ObjectRef>,
}

/// What a person goes through before a plan runs, by what it risks and the
/// context's mode (ARCHITECTURE 6.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Friction {
    /// It runs as asked.
    AtOnce,
    /// A toast counts down, and the plan runs once it ends unless cancelled.
    Countdown { seconds: u32 },
    /// A dialog asks.
    Confirm,
    /// A dialog asks for `text` typed.
    Typed { text: String },
}

/// Runs a plan, with what its friction asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Execute {
    pub plan: PlanId,
    /// What the person typed, for a `typed` friction.
    pub typed: Option<String>,
}

/// How a running plan goes, over its channel; every kind but `running` is
/// the last.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OperationEvent {
    /// Under way, as it says: `Waiting for pod web-1 to go`.
    Running {
        text: String,
        /// Whether a stop keeps something from being sent, where otherwise it
        /// only ends the wait for what was sent.
        sending: bool,
    },
    /// Done, as it says: `Deleted pod web-1`; `undo_until` is when its undo
    /// ends, in milliseconds since the epoch, for an action that has one.
    Done {
        text: String,
        undo_until: Option<i64>,
    },
    /// Stopped on request, as it says, with what it sent standing and no
    /// request of it failed.
    Stopped {
        text: String,
        /// The targets it was asked for that nothing is left to do for.
        done: Vec<ResourceRef>,
    },
    /// A Secret's value, or a part of a Helm release as its [`HelmPart`]
    /// says, shown until the Reveal ends; base64 when it is not UTF-8.
    Revealed { value: String, binary: bool },
    /// A shell's session, which starts once `shell_open` names it.
    Session {
        id: SubscriptionId,
        /// Whether the process has a terminal: a shell's always does, an
        /// attach's as its container's spec says.
        tty: bool,
        /// Whether what is typed reaches the process, as `tty` goes.
        stdin: bool,
        debug: Option<DebugSession>,
    },
    Failed {
        error: IpcError,
        /// As of `stopped`: some may be done where others failed.
        done: Vec<ResourceRef>,
    },
}
