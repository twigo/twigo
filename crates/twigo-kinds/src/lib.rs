//! What Twigo knows of Kubernetes' resources whatever the cluster: a
//! resource and the paths of its collections and objects, and resource
//! quantities. Pure, as `twigo-describe` is: no I/O, and no tokio.

pub mod quantity;
mod resource;

pub use resource::{Resource, Scope, is_segment, segment};
