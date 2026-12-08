use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{Gvr, IpcError};

/// A resource the space's clusters serve, from discovery: what the explorer
/// lists and what `:` in quick access resolves names against (ARCHITECTURE 4.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    pub gvr: Gvr,
    pub kind: String,
    pub singular: String,
    pub short_names: Vec<String>,
    pub namespaced: bool,
    /// Its subresources as discovery names them: `status`, `scale`.
    pub subresources: Vec<String>,
}

/// A context's resources as discovery last answered, or why it did not.
/// `cluster` names the cluster the context reaches: its URL, its
/// `tls-server-name` and the CAs it is trusted with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Discovered {
    /// Sent first, and again whenever an edit moves the context to another
    /// cluster, once its clients are built and before discovery is asked:
    /// a space keeps its resources only while they are of this cluster.
    Pending {
        cluster: String,
    },
    Ready {
        cluster: String,
        resources: Vec<Resource>,
    },
    Failed {
        error: IpcError,
    },
}

/// What the API server says about itself, from `/version`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClusterVersion {
    /// Such as `v1.33.4`.
    pub git_version: String,
    /// Whether kube-apiserver authorizes the WebSocket upgrade of an exec, an
    /// attach and a port-forward as `create` as well as `get`, which it does
    /// from 1.35 by the release whose features it runs, not its binary's
    /// (ARCHITECTURE 6.3); absent where false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stream_needs_create: bool,
}
