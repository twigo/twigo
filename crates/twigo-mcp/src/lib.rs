//! The transport of Twigo's MCP server (ARCHITECTURE 6.6): an agent starts
//! `twigo mcp`, a mode of the app's own binary, which pipes the agent's stdio
//! to a socket of the running app, where the server lives, and answers on its
//! own while there is none.

#![cfg_attr(test, allow(clippy::disallowed_methods))]

#[cfg(unix)]
mod answer;
#[cfg(unix)]
mod away;
mod binary;
mod client;
#[cfg(unix)]
mod directory;
mod endpoint;
#[cfg(unix)]
mod limit;
#[cfg(unix)]
mod listen;
mod mode;
#[cfg(unix)]
mod preamble;
#[cfg(unix)]
mod said;
#[cfg(unix)]
mod server;
#[cfg(unix)]
mod shim;
#[cfg(unix)]
mod slim;
mod snippets;
#[cfg(unix)]
mod tools;

pub use binary::{BinaryMoves, launch_binary};
pub use client::{ClientText, InvalidClient, MODE, client_argument};
#[cfg(unix)]
pub use directory::DirectoryError;
pub use endpoint::{EndpointError, endpoint};
#[cfg(unix)]
pub use listen::{Connection, ListenError, Listener, listen};
pub use mode::run_shim;
#[cfg(unix)]
pub use server::{Server, server_for};
#[cfg(unix)]
pub use shim::{ShimError, run};
pub use snippets::snippets;
