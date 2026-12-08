//! Which verb a refused stream to a pod lacks (ARCHITECTURE 6.3). Twigo opens
//! an exec, an attach and a port-forward over WebSocket, which the API server
//! authorizes as `get` and, from 1.35, as `create` too; kubectl falls back to
//! SPDY on a refusal, which asks `create` only. The refusal of the second
//! check names no verb, so the person's rights are asked.

use std::time::Duration;

use twigo_cache::hub::allows;
use twigo_ipc::{Access, ErrorCode, IpcError};
use twigo_kube::client::Clients;
use twigo_kube::errors::{Class, classify, request};
use twigo_kube::release::cluster_version;

/// How long the reviews and the read of the release take together, past
/// which the refusal stays the server's.
pub(crate) const LIMIT: Duration = Duration::from_secs(5);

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
    let asked = tokio::time::timeout(LIMIT, missing(clients, namespace, pod, subresource));
    match asked.await {
        Ok(Some(verb)) => lacking(verb, pod, subresource, refused),
        Ok(None) | Err(_) => refused,
    }
}

/// The verb the person lacks: `get` on every release, and `create` where
/// the release asks it too. None where both are allowed or the release is
/// before 1.35, since the refusal then came from elsewhere, and none where a
/// review or the release cannot be read, since its cause is then unknown and
/// stays the server's.
async fn missing(
    clients: &Clients,
    namespace: &str,
    pod: &str,
    subresource: &str,
) -> Option<&'static str> {
    let may = |verb: &str| {
        let access = Access {
            verb: verb.to_owned(),
            group: String::new(),
            resource: "pods".to_owned(),
            subresource: Some(subresource.to_owned()),
            name: Some(pod.to_owned()),
        };
        async move { allows(clients, Some(namespace), &access).await.ok() }
    };
    if !may("get").await? {
        return Some("get");
    }
    let release = clients.api.apiserver_version().await.ok()?;
    if !needs_create(cluster_version(release).release()) {
        return None;
    }
    (!may("create").await?).then_some("create")
}

fn needs_create(release: &str) -> bool {
    let number = |part: Option<&str>| {
        part?
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse::<u32>()
            .ok()
    };
    let mut parts = release.trim_start_matches('v').split('.');
    matches!(
        (number(parts.next()), number(parts.next())),
        (Some(major), Some(minor)) if (major, minor) >= (1, 35)
    )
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

#[cfg(test)]
mod tests {
    use super::needs_create;

    #[test]
    fn a_release_from_1_35_asks_create() {
        for (git_version, asks) in [
            ("v1.34.11", false),
            ("v1.35.0", true),
            ("v1.35.8-eks-1234", true),
            ("v1.37.0+k3s1", true),
            ("", false),
            ("v1.x.0", false),
        ] {
            assert_eq!(needs_create(git_version), asks, "{git_version}");
        }
    }
}
