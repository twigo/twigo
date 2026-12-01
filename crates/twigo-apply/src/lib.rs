//! The apply configuration of an edit (ARCHITECTURE 6.5) and the OpenAPI v3
//! document it reads how the server merges each field from (3.6). Pure, as
//! `twigo-describe` is: no I/O, no tokio and no Kubernetes client, so its
//! semantics are tested without a cluster.
//!
//! [`apply`] works the configuration out of the live object, the object as
//! opened and the edit. [`openapi`] parses the document, which reads as the
//! JSON Schema of a kind for the YAML editor or as the shapes the
//! configuration is merged by. `twigo-kube` fetches a document and checks its
//! bytes before it hands them to [`Document::parse`](openapi::Document::parse).

pub mod apply;
pub mod openapi;
