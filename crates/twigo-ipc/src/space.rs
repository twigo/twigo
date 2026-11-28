use serde::{Deserialize, Serialize};

use crate::{ContextAccess, IpcError};

/// A workbench space: one context or a group of them (ARCHITECTURE 4.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Space {
    pub id: String,
    pub name: String,
    /// The names of its contexts; the catalog's `Context` says the rest,
    /// as long as a source lists it.
    pub contexts: Vec<String>,
}

/// What the catalog's sources list, and what they could not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Catalog {
    pub contexts: Vec<Context>,
    /// Files that exist but could not be read or merged, whose contexts are
    /// missing, and files whose changes go unseen.
    pub failures: Vec<CatalogFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CatalogFailure {
    /// The file, as a person names it: `~/.kube/config`.
    pub source: String,
    pub error: IpcError,
}

/// A context the catalog lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Context {
    pub name: String,
    /// From the `twigo` extension of the kubeconfig context; none by default.
    pub color: Option<ContextColor>,
    /// The kubeconfig file that defines it, as a person names it:
    /// `~/.kube/config`.
    pub source: String,
    /// The URL of the cluster it reaches, only its scheme, host and port:
    /// `https://10.0.0.1:6443`. None when the kubeconfig names no server
    /// that parses.
    pub server: Option<String>,
    /// Its mode, where the mode comes from and what it is marked as.
    pub access: ContextAccess,
    /// The namespace the kubeconfig context names, which a new space of it
    /// starts on; none when it names none.
    pub namespace: Option<String>,
    /// Why no connection can be made, when the kubeconfig already says:
    /// `context.empty`, `context.missing-cluster` or `context.missing-user`.
    pub problem: Option<IpcError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum ContextColor {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
}
