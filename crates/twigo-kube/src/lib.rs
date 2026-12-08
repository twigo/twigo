#![cfg_attr(test, allow(clippy::disallowed_methods))]

pub mod client;
pub mod credentials;
pub mod discovery;
mod disk;
pub mod errors;
pub mod files;
pub mod kubeconfig;
pub mod kuberc;
pub mod openapi;
pub mod release;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
