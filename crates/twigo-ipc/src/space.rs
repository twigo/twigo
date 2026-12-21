use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ContextAccess, IpcError};

/// A workbench space: one context or a group of them (ARCHITECTURE 4.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Space {
    pub id: String,
    pub name: String,
    /// The names of its contexts; the catalog's `Context` says the rest,
    /// as long as a source lists it.
    pub contexts: Vec<String>,
}

/// What the catalog's sources list, and what they could not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Catalog {
    pub contexts: Vec<Context>,
    /// Files that exist but could not be read or merged, whose contexts are
    /// missing, and files whose changes go unseen.
    pub failures: Vec<CatalogFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct CatalogFailure {
    /// The file, as a person names it: `~/.kube/config`.
    pub source: String,
    pub error: IpcError,
}

/// A context the catalog lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ContextColor {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
}

/// Whose failing pods the side bar counts (ARCHITECTURE 4.2): the spaces it
/// shows, each with its scope, and the space the person has active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct TroubleQuery {
    /// Read each minute where a failed credential or a `401` stops the
    /// count of the others.
    pub active: Option<String>,
    pub spaces: Vec<SpaceScope>,
}

/// A space and the namespaces of its scope that its home counts, as a list's `namespaces` say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SpaceScope {
    pub space: String,
    /// The namespaces of its scope; every namespace where none.
    pub namespaces: Vec<String>,
}

/// A connected space's count, or why it has none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SpaceTrouble {
    pub space: String,
    pub trouble: Trouble,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Trouble {
    /// The pods of its scope whose Status the pod list calls Danger, in the
    /// namespaces whose pods the cluster let it list; `refused` names the
    /// others, empty where it refused none.
    Counted { failing: u32, refused: Vec<String> },
    /// Why it is not counted, and what the count waits for before it is read again.
    Failed {
        error: IpcError,
        until: TroubleUntil,
    },
    /// Not read, since its scope has more than `limit` namespaces to read in turn: the
    /// `namespaces` it names, or with `allowed` the namespaces the cluster lets the person list
    /// pods in, which a scope of every namespace came to.
    TooManyNamespaces {
        namespaces: u32,
        limit: u32,
        allowed: bool,
    },
}

/// What a failed count waits for, as the core decided it from the failure's class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum TroubleUntil {
    /// The person opens the space: a failed credential, a `401`, a credential plugin that timed
    /// out or panicked would only fail again while the space is not the active one.
    Opened,
    /// The context has other clients, as when its kubeconfig changes, or the hub keeps other
    /// namespaces: a `403` in every namespace of its scope.
    NewClients,
    /// The next read, a minute after the last one started.
    NextRead,
}
