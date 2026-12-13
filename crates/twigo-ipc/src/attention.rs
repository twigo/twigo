//! What needs attention in a space (ARCHITECTURE 3.6, 4.1): the workloads whose pods fail, folded by
//! cause in Rust and delivered with flow control, as an open object is (3.5), or once.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{Finding, ObjectRef, PodsJoin, ViewState};

/// The scope of a space's attention: the namespaces its home counts, none for every namespace the
/// person may list, as a list's `namespaces` say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AttentionQuery {
    pub space: String,
    pub namespaces: Vec<String>,
}

/// What needs attention now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Attention {
    /// The least ready of what it reads: a state other than `ready` says that the causes are not
    /// all known yet or why they cannot be.
    pub status: ViewState,
    /// Whether it reads the pods, as a list of a kind that owns them says; without them it has
    /// no cause of failing pods and says why here.
    pub joined: PodsJoin,
    /// How many causes there are, those left out of `causes` included.
    pub total: u32,
    /// The first 20, the worst first: the workloads whose pods fail, the most failing pods
    /// first, then the Deployments short of ready that have no pod that fails.
    pub causes: Vec<Cause>,
}

/// A workload that needs attention, and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Cause {
    /// What Show opens: the workload whose pods fail, the pod itself where it has no controller
    /// the core knows, or a Deployment short of ready.
    pub workload: ObjectRef,
    /// Danger while pods of the workload fail, Warning for a Deployment short of ready that has
    /// none. Its detail says since when, and its logs the container whose last line the finding
    /// carries, once the core has read it.
    pub finding: Finding,
    /// How many of its pods fail; none for a Deployment short of ready.
    pub failing: u32,
    /// Up to three of them, the oldest first; none where the workload is a pod.
    pub pods: Vec<ObjectRef>,
}

/// One flush of the open attention. Rust sends the next only after the webview acknowledged this
/// one's `seq`, and coalesces changes meanwhile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AttentionBatch {
    pub seq: u32,
    pub attention: Attention,
}
