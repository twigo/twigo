//! What goes with deleted objects (ARCHITECTURE 6.5). The garbage collector
//! deletes an object once every owner it names is gone, so what goes is
//! each object whose owners are all among those deleted, and in turn what
//! those own. Twigo reads the objects of the kinds their owners may own, as
//! metadata only: those the core's controllers make, and those an extension
//! says (5.3). No write leaves before the person confirms.

use std::collections::HashSet;

use futures::future::join_all;
use http::header::ACCEPT;
use serde::Deserialize;
use serde_json::Value;
use twigo_ipc::{IpcError, ObjectRef};
use twigo_kinds::{Kind, Resource, Scope};
use twigo_kube::client::Clients;

use super::{Target, kind_words, plural};
use crate::Core;
use crate::owned::{OwnedKind, owned_kinds};
use crate::served;

/// An object that is deleted.
pub(crate) struct Deleted<'a> {
    pub group: &'a str,
    pub kind: &'a str,
    /// None for a cluster-scoped object.
    pub namespace: Option<&'a str>,
    pub uid: &'a str,
}

/// What follows the deleted objects, in the order found, and what Twigo
/// could not read to say: `Twigo cannot list replica sets in web, so it
/// cannot say which go with it.`
pub(crate) struct Dependents {
    pub objects: Vec<ObjectRef>,
    pub unknown: Vec<String>,
}

/// What follows `deleted`, of the kinds Twigo's table and the extensions in
/// use say they may own.
pub(crate) async fn dependents(
    core: &Core,
    clients: &Clients,
    deleted: &[Deleted<'_>],
) -> Dependents {
    walk(Some(core), clients, deleted).await
}

/// The pods that go with `object` as the core's controllers make them,
/// whatever an extension says its kind owns: those a scale to zero stops and
/// a rollout replaces.
pub(crate) async fn pods(clients: &Clients, target: &Target, object: &Value) -> Dependents {
    let deleted = Deleted {
        group: &target.resource.group,
        kind: object["kind"].as_str().unwrap_or_default(),
        namespace: target.namespace.as_deref(),
        uid: object["metadata"]["uid"].as_str().unwrap_or_default(),
    };
    let mut following = walk(None, clients, &[deleted]).await;
    following
        .objects
        .retain(|object| object.group.is_empty() && object.kind == "Pod");
    following
}

/// The objects of one kind, in one namespace or, with none, in all the cluster.
struct Read {
    kind: OwnedKind,
    namespace: Option<String>,
    items: Vec<Item>,
}

/// [`dependents`], with what extensions say where a `core` is at hand.
async fn walk(core: Option<&Core>, clients: &Clients, deleted: &[Deleted<'_>]) -> Dependents {
    let set = core
        .map(|core| core.extensions.current())
        .unwrap_or_default();
    let mut served: Option<Result<Vec<twigo_ipc::Resource>, IpcError>> = None;
    let mut going: HashSet<String> = deleted.iter().map(|object| object.uid.to_owned()).collect();
    // The group, kind and namespace of each object that goes whose own are still to be read.
    let mut reached: Vec<(String, String, Option<String>)> = deleted
        .iter()
        .map(|object| {
            let namespace = object.namespace.map(str::to_owned);
            (object.group.to_owned(), object.kind.to_owned(), namespace)
        })
        .collect();
    let mut reads: Vec<Read> = Vec::new();
    let mut found = Vec::new();
    let mut unknown = Vec::new();
    // The kinds that discovery, unread, leaves unknown.
    let mut unserved: Vec<String> = Vec::new();
    loop {
        let mut wanted: Vec<(OwnedKind, Option<String>)> = Vec::new();
        for (group, kind, namespace) in std::mem::take(&mut reached) {
            let said = set.owns(&group, &kind);
            if let Some(core) = core
                && !said.is_empty()
                && served.is_none()
            {
                served = Some(served::read(core, clients).await);
            }
            let resources = served
                .as_ref()
                .and_then(|read| read.as_deref().ok())
                .unwrap_or_default();
            let made = twigo_kinds::by_kind(&group, &kind)
                .into_iter()
                .flat_map(Kind::deleted_with);
            let owned = owned_kinds(made, &said, resources, namespace.is_some());
            if let Some(Err(_)) = &served {
                for said in &said {
                    let words = plural(&kind_words(&said.kind));
                    if !owned.iter().any(|owned| owned.is(&said.group, &said.kind))
                        && !unserved.contains(&words)
                    {
                        unserved.push(words);
                    }
                }
            }
            for owned in owned {
                let within = namespace.clone().filter(|_| owned.resource.namespaced);
                let known = wanted
                    .iter()
                    .any(|(kind, namespace)| *kind == owned && *namespace == within)
                    || reads
                        .iter()
                        .any(|read| read.kind == owned && read.namespace == within);
                if !known {
                    wanted.push((owned, within));
                }
            }
        }
        let lists = join_all(
            wanted
                .iter()
                .map(|(kind, namespace)| list(clients, &kind.resource, namespace.as_deref())),
        );
        for ((kind, namespace), items) in wanted.iter().zip(lists.await) {
            let items = items.unwrap_or_else(|_| {
                unknown.push(unlisted(kind, namespace.as_deref()));
                Vec::new()
            });
            reads.push(Read {
                kind: kind.clone(),
                namespace: namespace.clone(),
                items,
            });
        }
        let mut added = false;
        for Read { kind, items, .. } in &reads {
            for item in items {
                let owned = !item.owners.is_empty()
                    && item.owners.iter().all(|owner| going.contains(&owner.uid));
                if owned && going.insert(item.uid.clone()) {
                    found.push(ObjectRef {
                        group: kind.resource.group.clone(),
                        version: kind.resource.version.clone(),
                        kind: kind.kind.clone(),
                        namespace: item.namespace.clone(),
                        name: item.name.clone(),
                    });
                    reached.push((
                        kind.resource.group.clone(),
                        kind.kind.clone(),
                        item.namespace.clone(),
                    ));
                    added = true;
                }
            }
        }
        if !added {
            break;
        }
    }
    if let Some((last, rest)) = unserved.split_last() {
        let kinds = if rest.is_empty() {
            last.clone()
        } else {
            format!("{} and {last}", rest.join(", "))
        };
        unknown.push(format!(
            "Twigo cannot read what the cluster serves, so it cannot say which {kinds} go with it."
        ));
    }
    Dependents {
        objects: found,
        unknown,
    }
}

fn unlisted(kind: &OwnedKind, namespace: Option<&str>) -> String {
    let kinds = plural(&kind_words(&kind.kind));
    let within = match namespace {
        Some(namespace) => format!(" in {namespace}"),
        None if kind.resource.namespaced => " across all namespaces".to_owned(),
        None => String::new(),
    };
    format!("Twigo cannot list {kinds}{within}, so it cannot say which go with it.")
}

struct Item {
    name: String,
    namespace: Option<String>,
    uid: String,
    owners: Vec<Owner>,
}

#[derive(Deserialize)]
struct Owner {
    uid: String,
}

#[derive(Deserialize)]
struct List {
    /// `null` when empty: kube-apiserver v1.37.1 lists no objects as metadata
    /// with a nil slice, which Go encodes so.
    items: Option<Vec<Listed>>,
    metadata: ListMeta,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListMeta {
    #[serde(rename = "continue", default)]
    next: Option<String>,
}

#[derive(Deserialize)]
struct Listed {
    metadata: Meta,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    name: String,
    namespace: Option<String>,
    uid: String,
    #[serde(default)]
    owner_references: Vec<Owner>,
}

/// The objects of a resource in a namespace or, with none, in all the
/// cluster, as metadata, a page at a time.
async fn list(
    clients: &Clients,
    resource: &Resource,
    namespace: Option<&str>,
) -> Result<Vec<Item>, IpcError> {
    let scope = namespace.map_or(Scope::Cluster, |namespace| {
        Scope::Namespace(namespace.to_owned())
    });
    let collection = resource.path(&scope);
    let mut items = Vec::new();
    let mut next: Option<String> = None;
    loop {
        let query = {
            let mut query = form_urlencoded::Serializer::new(String::new());
            query.append_pair("limit", "500");
            if let Some(token) = &next {
                query.append_pair("continue", token);
            }
            query.finish()
        };
        let request = http::Request::get(format!("{collection}?{query}"))
            .header(
                ACCEPT,
                "application/json;as=PartialObjectMetadataList;g=meta.k8s.io;v=v1",
            )
            .body(Vec::new())
            .expect("a collection's path makes a request");
        let page: List = clients
            .api
            .request(request)
            .await
            .map_err(|error| twigo_kube::errors::request(&error))?;
        items.extend(page.items.into_iter().flatten().map(|listed| Item {
            name: listed.metadata.name,
            namespace: listed.metadata.namespace,
            uid: listed.metadata.uid,
            owners: listed.metadata.owner_references,
        }));
        match page.metadata.next.filter(|token| !token.is_empty()) {
            Some(token) => next = Some(token),
            None => return Ok(items),
        }
    }
}

#[cfg(test)]
mod planned;

#[cfg(test)]
mod tests {
    use super::List;

    #[test]
    fn a_list_of_no_objects_as_metadata_has_none() {
        let list: List = serde_json::from_str(
            r#"{"kind":"PartialObjectMetadataList","apiVersion":"meta.k8s.io/v1","metadata":{"resourceVersion":"49774"},"items":null}"#,
        )
        .unwrap();
        assert!(list.items.into_iter().flatten().next().is_none());
    }
}
