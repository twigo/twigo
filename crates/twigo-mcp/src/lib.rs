//! The transport of Twigo's MCP server (ARCHITECTURE 6.6): an agent starts
//! `twigo mcp`, a mode of the app's own binary, which pipes the agent's stdio
//! to a socket of the running app, where the server lives.

#![cfg_attr(test, allow(clippy::disallowed_methods))]

#[cfg(target_os = "linux")]
mod directory;
mod endpoint;

pub use endpoint::{EndpointError, endpoint};
