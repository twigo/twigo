//! A workload's revisions and a rollback to one of them (ARCHITECTURE 3.6,
//! 5.1): the History view of a Deployment, a StatefulSet or a DaemonSet, a
//! comparison of two of its revisions, and the dry-run of a rollback, whose
//! plan sends what the dry-run prepared.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::{IpcError, PreviewId, ResourceRef};

/// One revision of a workload: a ReplicaSet of a Deployment, or a
/// ControllerRevision of a StatefulSet or a DaemonSet. A rollback gives the
/// revision it returns to the next number, so a revision is named by its
/// object, never by its number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Revision {
    /// Its object's name, which names it in requests and addresses.
    pub name: String,
    pub uid: String,
    /// A ReplicaSet's `deployment.kubernetes.io/revision`, 0 where it has
    /// none, or a ControllerRevision's `revision`.
    pub number: u64,
    /// The numbers rollbacks took it from, oldest first: a ReplicaSet's
    /// `deployment.kubernetes.io/revision-history`; empty otherwise.
    pub earlier: Vec<u64>,
    /// RFC 3339, its object's creation.
    pub created: String,
    /// Its template's images, init containers first, in the template's order.
    pub images: Vec<String>,
    /// It differs from the next older revision only by the template's
    /// `kubectl.kubernetes.io/restartedAt`.
    pub restart: bool,
    /// Its object's `kubernetes.io/change-cause`.
    pub cause: Option<String>,
    /// The workload's template is this revision's: a rollback to it changes
    /// nothing.
    pub current: bool,
    /// Its pods where a status says them: a ReplicaSet's ready and desired
    /// replicas, and a StatefulSet's ready and desired replicas for the
    /// revision that is both its current and its update revision, which only
    /// then are all that revision's; none while a StatefulSet rolls out
    /// between two revisions, and none for a DaemonSet's.
    pub pods: Option<RevisionPods>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct RevisionPods {
    pub ready: u32,
    pub desired: u32,
}

/// The revisions of a workload, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct History {
    pub revisions: Vec<Revision>,
    /// Why they cannot be read, such as a list the cluster refuses; the
    /// revisions are empty then.
    pub problem: Option<IpcError>,
}

/// A workload of a space, whose revisions are read once, as the quick pick
/// of Roll Back… does from a list's row, which opens no object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct WorkloadRef {
    pub space: String,
    pub target: ResourceRef,
}

/// A rollback to preview: the server dry-runs the exact request, and Twigo
/// keeps what it prepared for the page, which a plan takes by its id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct RollbackRequest {
    pub space: String,
    pub target: ResourceRef,
    /// The revision's object's name.
    pub revision: String,
}

/// What the dry-run of a rollback found; a closed set, so the webview
/// cannot miss a case.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RollbackPreviewed {
    /// The rollback changes nothing, and nothing was written: the
    /// workload's template is the revision's already, found before anything
    /// was sent, or the rollback's dry run left the template, and a
    /// Deployment's annotations, as they are.
    Unchanged { number: u64 },
    /// Both sides of the diff, as the views show objects, and the id its
    /// plan is asked for by.
    Ready {
        id: PreviewId,
        /// The revision's number as the preview read it, which the plan's
        /// kubectl line names.
        number: u64,
        #[ts(type = "unknown")]
        live: Value,
        #[ts(type = "unknown")]
        result: Value,
        /// The server's warnings for the dry run.
        warnings: Vec<String>,
    },
}

/// Two revisions of one workload, by their objects' names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct CompareWorkloadRevisions {
    pub space: String,
    pub target: ResourceRef,
    pub from: String,
    pub to: String,
}

/// The two revisions' pod templates, as a rollback would write them: a
/// ReplicaSet's without its `pod-template-hash` label, a ControllerRevision's
/// without the `$patch` directive; and without null fields, as a
/// ControllerRevision written before Kubernetes 1.34 holds
/// `creationTimestamp: null`, since its pods would be the same. A
/// StatefulSet's or a DaemonSet's controller, which finds a revision by its
/// bytes, still writes another revision for such a one, but for a
/// StatefulSet's latest revision, which its controller reuses from
/// Kubernetes 1.34.2 where it matches semantically
/// (`StatefulSetSemanticRevisionComparison`), while a rollback's plan lists
/// its pods all the same.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ComparedTemplates {
    #[ts(type = "unknown")]
    pub from: Value,
    #[ts(type = "unknown")]
    pub to: Value,
}
