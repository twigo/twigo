//! Aggregated discovery (ARCHITECTURE 3.6): what a cluster serves, from
//! `/api` and `/apis` in one request each, revalidated with their ETags.

mod cache;

use http::header::{ACCEPT, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use http::{HeaderValue, Request, StatusCode};
use http_body_util::BodyExt;
use kube::Client;
use kube::client::{APIGroupDiscoveryList, Body};
use serde::{Deserialize, Serialize};
use twigo_ipc::{ErrorCode, Gvr, IpcError, Resource};

use crate::errors;

pub use cache::Cache;

/// client-go's (`discovery_client.go`, `acceptDiscoveryFormats`): a server
/// without aggregated discovery answers with its legacy form instead of
/// 406, so one check of the answer's type catches it, as it does an
/// answer from a proxy that dropped the header.
const ACCEPT_AGGREGATED: &str =
    "application/json;g=apidiscovery.k8s.io;v=v2;as=APIGroupDiscoveryList,application/json";

#[derive(Debug, Clone, Copy)]
enum Root {
    Core,
    Groups,
}

impl Root {
    fn path(self) -> &'static str {
        match self {
            Root::Core => "/api",
            Root::Groups => "/apis",
        }
    }
}

/// A root's answer, with the ETag that revalidates it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Document {
    /// Quoted, as the server sent it.
    etag: Option<String>,
    list: APIGroupDiscoveryList,
}

impl Document {
    /// Gives each stale version that lists no resources those that `cached`
    /// has of it: an API server asks an aggregated server each minute and,
    /// once it is down, lists its version with none
    /// ([`syncAPIService`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/kube-aggregator/pkg/apiserver/handler_discovery.go#L390-L427)).
    fn fill_stale(&mut self, cached: &Self) {
        for group in &mut self.list.items {
            let name = group.metadata.as_ref().and_then(|meta| meta.name.as_ref());
            let before = cached.list.items.iter().find(|before| {
                name.is_some()
                    && before.metadata.as_ref().and_then(|meta| meta.name.as_ref()) == name
            });
            let Some(before) = before else { continue };
            for version in &mut group.versions {
                if version.freshness.as_deref() == Some("Stale")
                    && version.resources.is_empty()
                    && let Some(before) = before
                        .versions
                        .iter()
                        .find(|before| before.version == version.version)
                {
                    version.resources.clone_from(&before.resources);
                }
            }
        }
    }
}

/// The cluster's discovery: the core group from `/api`, the others from
/// `/apis`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Discovery {
    core: Document,
    groups: Document,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupVersion {
    pub version: String,
    /// The aggregated server behind it is down, so its resources are those it last served, or none where Twigo never saw them.
    pub stale: bool,
    pub resources: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Request(#[from] kube::Error),
    #[error(
        "the server did not answer aggregated discovery, which Twigo needs: {path} came as {content_type:?}"
    )]
    NotAggregated {
        path: &'static str,
        content_type: String,
    },
    #[error("{path} answered with discovery Twigo cannot read: {source}")]
    Decode {
        path: &'static str,
        #[source]
        source: serde_json::Error,
    },
}

impl From<&Error> for IpcError {
    fn from(error: &Error) -> Self {
        match error {
            Error::Request(error) => crate::errors::request(error),
            Error::NotAggregated { .. } => {
                IpcError::new(ErrorCode::DiscoveryNotAggregated, error.to_string())
            }
            Error::Decode { .. } => IpcError::new(ErrorCode::AnswerUndecodable, error.to_string()),
        }
    }
}

impl Discovery {
    /// Discovery from the server, or `None` when it still answers as
    /// `cached`, whose ETags it is asked with.
    pub async fn refresh(client: &Client, cached: Option<&Self>) -> Result<Option<Self>, Error> {
        let core_cached = cached.map(|cached| &cached.core);
        let groups_cached = cached.map(|cached| &cached.groups);
        let (core, groups) = tokio::try_join!(
            fetch(client, Root::Core, core_cached),
            fetch(client, Root::Groups, groups_cached),
        )?;
        if core.is_none() && groups.is_none() {
            return Ok(None);
        }
        let kept = |fetched: Option<Document>, cached: Option<&Document>| match (fetched, cached) {
            (Some(mut fetched), Some(cached)) => {
                fetched.fill_stale(cached);
                fetched
            }
            (Some(fetched), None) => fetched,
            (None, cached) => cached
                .cloned()
                .expect("only a root asked with a cached ETag answers 304"),
        };
        Ok(Some(Self {
            core: kept(core, core_cached),
            groups: kept(groups, groups_cached),
        }))
    }

    pub fn versions(&self, group: &str) -> Vec<GroupVersion> {
        self.core
            .list
            .items
            .iter()
            .chain(&self.groups.list.items)
            .filter(|found| {
                found
                    .metadata
                    .as_ref()
                    .and_then(|meta| meta.name.as_deref())
                    .unwrap_or_default()
                    == group
            })
            .flat_map(|found| &found.versions)
            .filter_map(|version| {
                Some(GroupVersion {
                    version: version.version.clone()?,
                    stale: version.freshness.as_deref() == Some("Stale"),
                    resources: version
                        .resources
                        .iter()
                        .filter(|resource| resource.verbs.iter().any(|verb| verb == "list"))
                        .filter_map(|resource| resource.resource.clone())
                        .collect(),
                })
            })
            .collect()
    }

    /// The resources a client may list, those it cannot watch included,
    /// which the hub lists again instead (ARCHITECTURE 3.2), each at its
    /// group's most preferred version that serves it, as client-go's
    /// `ServerPreferredResources` picks them; subresources aside. A version
    /// an aggregated server left stale comes after the others, which
    /// client-go drops, so its kinds stay, and their lists say why they
    /// fail.
    pub fn resources(&self) -> Vec<Resource> {
        let mut seen = std::collections::HashSet::new();
        let mut resources = Vec::new();
        let groups = self.core.list.items.iter().chain(&self.groups.list.items);
        for group in groups {
            let name = group
                .metadata
                .as_ref()
                .and_then(|meta| meta.name.as_deref())
                .unwrap_or_default();
            let mut versions: Vec<_> = group.versions.iter().collect();
            versions.sort_by_key(|version| version.freshness.as_deref() == Some("Stale"));
            for version in versions {
                let Some(version_name) = version.version.as_deref() else {
                    continue;
                };
                for resource in &version.resources {
                    let (Some(plural), Some(kind)) = (
                        resource.resource.as_deref(),
                        resource
                            .response_kind
                            .as_ref()
                            .and_then(|kind| kind.kind.as_deref()),
                    ) else {
                        continue;
                    };
                    if !resource.verbs.iter().any(|verb| verb == "list") {
                        continue;
                    }
                    if !seen.insert((name, plural)) {
                        continue;
                    }
                    resources.push(Resource {
                        gvr: Gvr {
                            group: name.to_owned(),
                            version: version_name.to_owned(),
                            resource: plural.to_owned(),
                        },
                        kind: kind.to_owned(),
                        singular: resource
                            .singular_resource
                            .clone()
                            .filter(|singular| !singular.is_empty())
                            .unwrap_or_else(|| kind.to_lowercase()),
                        short_names: resource.short_names.clone(),
                        namespaced: resource.scope.as_deref() == Some("Namespaced"),
                        subresources: resource
                            .subresources
                            .iter()
                            .filter_map(|subresource| subresource.subresource.clone())
                            .collect(),
                    });
                }
            }
        }
        resources
    }
}

/// A root's discovery, or `None` when the server answers `cached`'s ETag
/// with 304.
async fn fetch(
    client: &Client,
    root: Root,
    cached: Option<&Document>,
) -> Result<Option<Document>, Error> {
    let path = root.path();
    let mut request = Request::get(path)
        .header(ACCEPT, ACCEPT_AGGREGATED)
        .body(Body::from(Vec::new()))
        .expect("a constant path and headers form a valid request");
    if let Some(etag) = cached.and_then(|cached| cached.etag.as_deref())
        && let Ok(etag) = HeaderValue::from_str(etag)
    {
        request.headers_mut().insert(IF_NONE_MATCH, etag);
    }
    let response = client.send(request).await?;
    let status = response.status();
    if status == StatusCode::NOT_MODIFIED && cached.is_some() {
        return Ok(None);
    }
    // A block, so the closure's borrow of the response, whose body is not
    // `Sync`, ends before the body is read.
    let (content_type, etag) = {
        let header = |name| {
            response
                .headers()
                .get(name)
                .and_then(|value: &HeaderValue| value.to_str().ok())
                .map(str::to_owned)
        };
        (header(CONTENT_TYPE).unwrap_or_default(), header(ETAG))
    };
    let body = response.into_body().collect().await?.to_bytes();
    if status.is_client_error() || status.is_server_error() {
        return Err(Error::Request(errors::refused(status, &body)));
    }
    if !aggregated(&content_type) {
        return Err(Error::NotAggregated { path, content_type });
    }
    let list = serde_json::from_slice(&body).map_err(|source| Error::Decode { path, source })?;
    Ok(Some(Document { etag, list }))
}

/// Whether a media type names `APIGroupDiscoveryList` of
/// `apidiscovery.k8s.io/v2`, whatever the order of its parameters.
fn aggregated(content_type: &str) -> bool {
    let mut parts = content_type.split(';').map(str::trim);
    if !parts
        .next()
        .is_some_and(|essence| essence.eq_ignore_ascii_case("application/json"))
    {
        return false;
    }
    let params: Vec<(&str, &str)> = parts.filter_map(|part| part.split_once('=')).collect();
    ["g=apidiscovery.k8s.io", "v=v2", "as=APIGroupDiscoveryList"]
        .iter()
        .all(|wanted| {
            let (name, value) = wanted.split_once('=').expect("name=value");
            params.contains(&(name, value))
        })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_stale_version_serves_only_what_no_current_one_does() {
        let resource = |plural: &str, kind: &str| {
            json!({
                "resource": plural,
                "responseKind": { "group": "", "version": "", "kind": kind },
                "scope": "Namespaced",
                "verbs": ["list"],
            })
        };
        let groups = json!({
            "items": [{
                "metadata": { "name": "example.com" },
                "versions": [
                    {
                        "version": "v1",
                        "freshness": "Stale",
                        "resources": [resource("widgets", "Widget"), resource("gadgets", "Gadget")],
                    },
                    {
                        "version": "v1beta1",
                        "freshness": "Current",
                        "resources": [resource("widgets", "Widget")],
                    },
                ],
            }],
        });
        let discovery = Discovery {
            core: Document {
                etag: None,
                list: APIGroupDiscoveryList::default(),
            },
            groups: Document {
                etag: None,
                list: serde_json::from_value(groups).unwrap(),
            },
        };
        let versions: Vec<_> = discovery
            .resources()
            .into_iter()
            .map(|r| (r.gvr.resource, r.gvr.version))
            .collect();
        assert_eq!(
            versions,
            [
                ("widgets".to_owned(), "v1beta1".to_owned()),
                ("gadgets".to_owned(), "v1".to_owned())
            ]
        );
    }

    #[test]
    fn a_groups_versions_say_whether_they_are_stale_and_what_they_list() {
        let metrics = |freshness: &str, resources: serde_json::Value| {
            json!({
                "metadata": { "name": "metrics.k8s.io" },
                "versions": [{ "version": "v1beta1", "freshness": freshness, "resources": resources }],
            })
        };
        let resource = |plural: &str, verbs: &[&str]| {
            json!({
                "resource": plural,
                "responseKind": { "group": "", "version": "", "kind": "PodMetrics" },
                "scope": "Namespaced",
                "verbs": verbs,
            })
        };
        let discovery = |group: serde_json::Value| Discovery {
            core: Document {
                etag: None,
                list: APIGroupDiscoveryList::default(),
            },
            groups: Document {
                etag: None,
                list: serde_json::from_value(json!({ "items": [group] })).unwrap(),
            },
        };
        let current = discovery(metrics(
            "Current",
            json!([
                resource("pods", &["get", "list"]),
                resource("watched", &["watch"])
            ]),
        ));
        assert_eq!(
            current.versions("metrics.k8s.io"),
            [GroupVersion {
                version: "v1beta1".to_owned(),
                stale: false,
                resources: vec!["pods".to_owned()],
            }]
        );
        let down = discovery(json!({
            "metadata": { "name": "metrics.k8s.io" },
            "versions": [{ "version": "v1beta1", "freshness": "Stale" }],
        }));
        assert_eq!(
            down.versions("metrics.k8s.io"),
            [GroupVersion {
                version: "v1beta1".to_owned(),
                stale: true,
                resources: Vec::new(),
            }]
        );
        assert!(current.versions("example.com").is_empty());
    }

    #[test]
    fn aggregated_media_types() {
        assert!(aggregated(
            "application/json;g=apidiscovery.k8s.io;v=v2;as=APIGroupDiscoveryList"
        ));
        assert!(aggregated(
            "application/json; as=APIGroupDiscoveryList; v=v2; g=apidiscovery.k8s.io"
        ));
        assert!(!aggregated("application/json"));
        assert!(!aggregated(
            "application/json;g=apidiscovery.k8s.io;v=v2beta1;as=APIGroupDiscoveryList"
        ));
        assert!(!aggregated(""));
    }
}
