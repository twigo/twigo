//! Read-only modes, authorization, approvals, grants and the audit log
//! (ARCHITECTURE 6.4): modes and the person's protection file that keeps
//! their choices, the gate every client carries, the approval a proxied
//! request carries through it, the friction a command asks for, the grants
//! an MCP client reads under and the audit log.

mod actor;
mod approval;
mod attributes;
mod audit;
mod cluster;
mod connection;
mod context_glob;
mod file;
pub mod friction;
mod gate;
mod grants;
mod policy;
mod private;
mod protection;
mod served;

pub use actor::{Actor, ClientId};
pub use approval::Approval;
pub use attributes::Attributes;
pub use audit::{Asked, Audit, Confirmed, McpCall, McpOutcome, McpTarget, Proposal};
pub use cluster::ClusterDigest;
pub use connection::Connection;
pub use context_glob::{ContextGlob, NotAGlob};
pub use file::PolicyFile;
pub use gate::{Gate, GateLayer, Gated, RecheckLayer, Rechecked, Stopped, Stopping};
pub use grants::{Client, Grant, GrantRefused, Grants, Uses};
pub use policy::{
    Beneath, Change, Ended, LASTING, Metadata, NotMade, Outlived, PlannedChange, Policy, Refused,
    StartOver, Steward, TypeLock, UNLOCK,
};
pub use private::{write_private, write_whole};
pub use protection::{Choices, Protection};
pub use served::{Served, Server, api_service, built_in};
