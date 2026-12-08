//! Sessions with a cluster's pods, their logs, exec and attach, port-forwards,
//! and the terminal on this machine (ARCHITECTURE 2.2).

#![cfg_attr(test, allow(clippy::disallowed_methods))]

mod console;
mod flow;
pub mod forward;
pub mod logs;
mod pods;
mod refused;
pub mod shell;
#[cfg(unix)]
pub mod terminal;
