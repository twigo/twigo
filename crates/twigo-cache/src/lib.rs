//! The watch hub (ARCHITECTURE 3.1–3.3): upstreams that list and watch
//! what views show, and the row stores they keep.

#![cfg_attr(test, allow(clippy::disallowed_methods))]

pub mod batcher;
mod cluster;
pub mod decode;
pub mod discovery;
pub mod encoding;
pub mod failing;
#[cfg(any(test, feature = "test-util"))]
pub mod fake;
pub mod flush;
pub mod hub;
pub mod meta;
pub mod metrics;
pub mod object;
pub mod once;
pub mod owners;
mod printed;
pub mod reasons;
mod rejected;
pub mod request;
pub mod store;
pub mod table;
pub mod totals;
mod upstream;
pub mod view;
pub mod writes;
