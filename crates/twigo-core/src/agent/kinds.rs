//! A kind as an agent names it, the way kubectl does, among what the
//! context's discovery serves, read with the agent's clients: the one place
//! that decides what a kind's name reads.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use twigo_cache::discovery;
use twigo_ipc::{ErrorCode, IpcError, Resource};
use twigo_kube::client::{Clients, Cluster};
use twigo_kube::discovery::Discovery;

use super::releases;
use crate::Core;

/// How many candidates an unknown name's error lists at most.
const CANDIDATES: usize = 10;

/// A kind the context serves.
pub(super) struct Served {
    pub resource: twigo_kinds::Resource,
    /// As its objects name it: `Deployment`.
    pub kind: String,
}

/// The kind `name` names among what the context serves.
pub(super) async fn resolve(
    core: &Core,
    clients: &Clients,
    name: &str,
) -> Result<Served, IpcError> {
    pick(&served(core, clients).await?, name)
}

/// The kind `name` names in `served`: its plural, singular, kind or a short
/// name, any case, with `.group` to pick a group.
pub(super) fn pick(served: &[Resource], name: &str) -> Result<Served, IpcError> {
    let found = find(served, name)?;
    Ok(Served {
        resource: twigo_kinds::Resource::new(found.gvr.clone(), found.namespaced),
        kind: found.kind.clone(),
    })
}

/// The discovery of each cluster the agents read, as its last answer left
/// it, so that a call loads it from disk only where none read the cluster
/// since Twigo started.
#[derive(Default)]
pub(crate) struct Discoveries(Mutex<HashMap<String, Arc<Discovery>>>);

impl Discoveries {
    fn get(&self, cluster: &Cluster) -> Option<Arc<Discovery>> {
        let kept = self.0.lock().unwrap_or_else(|held| held.into_inner());
        kept.get(cluster.as_str()).cloned()
    }

    fn keep(&self, cluster: &Cluster, discovery: Arc<Discovery>) {
        let mut kept = self.0.lock().unwrap_or_else(|held| held.into_inner());
        kept.insert(cluster.as_str().to_owned(), discovery);
    }
}

/// What the context serves, read as these clients with the ETags of the
/// discovery Twigo keeps of its cluster, and the Helm releases, which Twigo
/// serves itself. What the server answers anew replaces what Twigo keeps,
/// in memory and on disk, as the window's discovery follower stores it.
pub(super) async fn served(core: &Core, clients: &Clients) -> Result<Vec<Resource>, IpcError> {
    let cluster = clients.cluster();
    let kept = match core.agent_discoveries.get(cluster) {
        Some(kept) => Some(kept),
        None => discovery::load(&core.discovery, cluster)
            .await
            .map(Arc::new),
    };
    let refreshed = Discovery::refresh(&clients.api, kept.as_deref())
        .await
        .map_err(|error| IpcError::from(&error))?;
    let discovery = match refreshed {
        Some(answered) => {
            discovery::store(&core.discovery, cluster, &answered).await;
            Arc::new(answered)
        }
        None => kept.expect("only discovery asked with its ETags answers that it holds"),
    };
    core.agent_discoveries.keep(cluster, Arc::clone(&discovery));
    let mut served = discovery.resources();
    served.push(releases::served());
    Ok(served)
}

/// As kubectl's priority mapper picks among the groups that serve a name,
/// the core group wins; any other tie is the agent's to break with a group.
fn find<'a>(served: &'a [Resource], name: &str) -> Result<&'a Resource, IpcError> {
    let (base, group) = match name.split_once('.') {
        Some((base, group)) => (base, Some(group)),
        None => (name, None),
    };
    let found: Vec<&Resource> = served
        .iter()
        .filter(|resource| group.is_none_or(|group| resource.gvr.group == group))
        .filter(|resource| names(resource).any(|named| named.eq_ignore_ascii_case(base)))
        .collect();
    match found.as_slice() {
        [one] => Ok(one),
        [] => Err(unknown(served, name, base)),
        several => match several
            .iter()
            .find(|resource| resource.gvr.group.is_empty())
        {
            Some(core) => Ok(core),
            None => Err(IpcError::new(
                ErrorCode::KindAmbiguous,
                format!(
                    "{name} names {}: give one",
                    several
                        .iter()
                        .map(|resource| qualified(resource))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )),
        },
    }
}

fn names(resource: &Resource) -> impl Iterator<Item = &str> {
    [
        resource.gvr.resource.as_str(),
        resource.singular.as_str(),
        resource.kind.as_str(),
    ]
    .into_iter()
    .chain(resource.short_names.iter().map(String::as_str))
}

/// `deployments.apps`, as the agent may name it.
fn qualified(resource: &Resource) -> String {
    twigo_kinds::Resource::new(resource.gvr.clone(), resource.namespaced).name()
}

fn unknown(served: &[Resource], name: &str, base: &str) -> IpcError {
    let base = base.to_ascii_lowercase();
    let near = |named: &str| {
        let named = named.to_ascii_lowercase();
        named.contains(&base) || (named.len() >= 3 && base.contains(&named))
    };
    let near: Vec<String> = served
        .iter()
        .filter(|resource| names(resource).any(near))
        .take(CANDIDATES)
        .map(qualified)
        .collect();
    let message = if near.is_empty() {
        format!("the context serves no kind {name}")
    } else {
        format!(
            "the context serves no kind {name}; it serves {}",
            near.join(", ")
        )
    };
    IpcError::new(ErrorCode::KindUnknown, message)
}

#[cfg(test)]
mod tests {
    use twigo_ipc::Gvr;

    use super::*;

    fn served(group: &str, plural: &str, kind: &str, short: &[&str]) -> Resource {
        Resource {
            gvr: Gvr {
                group: group.to_owned(),
                version: "v1".to_owned(),
                resource: plural.to_owned(),
            },
            kind: kind.to_owned(),
            singular: kind.to_lowercase(),
            short_names: short.iter().map(|&short| short.to_owned()).collect(),
            namespaced: true,
            subresources: Vec::new(),
        }
    }

    fn table() -> Vec<Resource> {
        vec![
            served("", "pods", "Pod", &["po"]),
            served("", "events", "Event", &["ev"]),
            served("apps", "deployments", "Deployment", &["deploy"]),
            served("metrics.k8s.io", "pods", "PodMetrics", &[]),
            served("events.k8s.io", "events", "Event", &["ev"]),
            served("cert-manager.io", "certificates", "Certificate", &["cert"]),
            served("example.com", "certificates", "Certificate", &["cert"]),
        ]
    }

    #[test]
    fn a_kind_is_named_as_kubectl_names_it() {
        let table = table();
        for name in [
            "deployments",
            "deployment",
            "Deployment",
            "deploy",
            "DEPLOY",
            "deployments.apps",
        ] {
            let found = find(&table, name).unwrap();
            assert_eq!(qualified(found), "deployments.apps", "{name}");
        }
        for (name, wanted) in [
            ("pods", "pods"),
            ("po", "pods"),
            ("pods.metrics.k8s.io", "pods.metrics.k8s.io"),
            ("events", "events"),
            ("events.events.k8s.io", "events.events.k8s.io"),
            ("certificates.example.com", "certificates.example.com"),
        ] {
            assert_eq!(qualified(find(&table, name).unwrap()), wanted, "{name}");
        }
    }

    #[test]
    fn helm_releases_are_a_kind_any_other_group_s_releases_make_ambiguous() {
        let mut table = table();
        table.push(releases::served());
        for name in ["releases", "release", "Release", "releases.helm.sh"] {
            assert_eq!(
                qualified(find(&table, name).unwrap()),
                "releases.helm.sh",
                "{name}"
            );
        }
        table.push(served("example.com", "releases", "Release", &[]));
        let ambiguous = find(&table, "releases").unwrap_err();
        assert_eq!(ambiguous.code, ErrorCode::KindAmbiguous);
        assert!(
            ambiguous
                .message
                .contains("releases.helm.sh, releases.example.com"),
            "{}",
            ambiguous.message
        );
        let unknown = find(&table, "helmrelease").unwrap_err();
        assert!(
            unknown.message.contains("releases.helm.sh"),
            "{}",
            unknown.message
        );
    }

    #[test]
    fn an_ambiguous_or_unknown_name_lists_the_candidates() {
        let table = table();
        let ambiguous = find(&table, "cert").unwrap_err();
        assert_eq!(ambiguous.code, ErrorCode::KindAmbiguous);
        assert!(
            ambiguous
                .message
                .contains("certificates.cert-manager.io, certificates.example.com"),
            "{}",
            ambiguous.message
        );
        let unknown = find(&table, "deploys").unwrap_err();
        assert_eq!(unknown.code, ErrorCode::KindUnknown);
        assert!(
            unknown.message.ends_with("it serves deployments.apps"),
            "{}",
            unknown.message
        );
        let elsewhere = find(&table, "deployments.extensions").unwrap_err();
        assert_eq!(elsewhere.code, ErrorCode::KindUnknown);
    }
}
