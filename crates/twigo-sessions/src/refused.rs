//! Which verb a refused stream to a pod lacks (ARCHITECTURE 6.3). Twigo opens
//! an exec, an attach and a port-forward over WebSocket, which the API server
//! authorizes as `get` and, from 1.35, as `create` too; kubectl falls back to
//! SPDY on a refusal, which asks `create` only. The refusal of the second
//! check names no verb, so the person's rights are asked.

use twigo_cache::hub::allows;
use twigo_ipc::{Access, ErrorCode, IpcError};
use twigo_kube::client::Clients;
use twigo_kube::errors::{Class, classify, request};

pub(crate) async fn diagnose(
    clients: &Clients,
    namespace: &str,
    pod: &str,
    subresource: &str,
    error: &kube::Error,
) -> IpcError {
    let refused = request(error);
    if classify(error) != Class::Forbidden {
        return refused;
    }
    for verb in ["get", "create"] {
        let access = Access {
            verb: verb.to_owned(),
            group: String::new(),
            resource: "pods".to_owned(),
            subresource: Some(subresource.to_owned()),
            name: Some(pod.to_owned()),
        };
        match allows(clients, Some(namespace), &access).await {
            Ok(true) => {}
            Ok(false) => return lacking(verb, pod, subresource, refused),
            Err(_) => return refused,
        }
    }
    refused
}

fn lacking(verb: &str, pod: &str, subresource: &str, refused: IpcError) -> IpcError {
    let (code, message) = if verb == "get" {
        (
            ErrorCode::StreamGetRefused,
            format!(
                "You may not get pods/{subresource} of {pod}. Twigo opens the stream over WebSocket, which needs get; kubectl falls back to SPDY, which needs only create."
            ),
        )
    } else {
        (
            ErrorCode::StreamCreateRefused,
            format!(
                "You may not create pods/{subresource} of {pod}, which Kubernetes asks of a WebSocket stream from 1.35 as well as get."
            ),
        )
    };
    let error = IpcError::new(code, message);
    match refused.server {
        Some(server) => error.with_server(server),
        None => error,
    }
}
