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
use twigo_kinds::{Kind, PODS, Reach, Resource, Scope};
use twigo_kube::client::Clients;

use super::{Target, kind_words, plural};
use crate::Core;
use crate::owned::{OwnedKind, is_known, owned_kinds};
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
#[derive(Default)]
pub(crate) struct Dependents {
    pub objects: Vec<ObjectRef>,
    pub unknown: Vec<String>,
}

/// The pods that go with `object` as the core's controllers make them,
/// whatever an extension says its kind owns: those a scale to zero stops and
/// a rollout replaces.
pub(crate) async fn pods(clients: &Clients, target: &Target, object: &Value) -> Dependents {
    let kind = object["kind"].as_str().unwrap_or_default();
    let reach = twigo_kinds::by_kind(&target.resource.group, kind).and_then(Kind::reach);
    let kinds = match reach {
        Some(Reach::Owns) => vec![PODS],
        Some(Reach::Through(made)) => vec![*made, PODS],
        Some(Reach::Pod) | None => Vec::new(),
    };
    let namespace = target.namespace.as_deref();
    let resources: Vec<Resource> = kinds.iter().map(Kind::resource).collect();
    let lists = join_all(
        resources
            .iter()
            .map(|resource| list(clients, resource, namespace)),
    );
    let uid = object["metadata"]["uid"].as_str().unwrap_or_default();
    let mut going = HashSet::from([uid.to_owned()]);
    let mut pods = Dependents::default();
    for ((kind, resource), items) in kinds.iter().zip(&resources).zip(lists.await) {
        let Ok(mut items) = items else {
            pods.unknown.push(unlisted(kind.kind, resource, namespace));
            continue;
        };
        items.retain(|item| item.goes_with(&going));
        going.extend(items.iter().map(|item| item.uid.clone()));
        if *kind == PODS {
            pods.objects = items
                .iter()
                .map(|item| item.named(resource, kind.kind))
                .collect();
        }
    }
    pods
}

/// The objects of one kind, in one namespace or, with none, in all the cluster.
struct Read {
    kind: OwnedKind,
    namespace: Option<String>,
    items: Vec<Item>,
}

/// What follows `deleted`, of the kinds Twigo's table and the extensions in
/// use say they may own.
pub(crate) async fn dependents(
    core: &Core,
    clients: &Clients,
    deleted: &[Deleted<'_>],
) -> Dependents {
    let set = core.extensions.current();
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
    let mut unknown: Vec<String> = Vec::new();
    for Deleted { group, kind, .. } in deleted {
        let kinds = plural(&kind_words(kind));
        let said =
            format!("No extension says what {kinds} own, so Twigo cannot say what goes with it.");
        if !is_known(&set, group, kind) && !unknown.contains(&said) {
            unknown.push(said);
        }
    }
    // The kinds that discovery, unread, leaves unknown.
    let mut unserved: Vec<String> = Vec::new();
    loop {
        let mut wanted: Vec<(OwnedKind, Option<String>)> = Vec::new();
        for (group, kind, namespace) in std::mem::take(&mut reached) {
            let said = set.owns(&group, &kind).unwrap_or_default();
            if !said.is_empty() && served.is_none() {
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
                unknown.push(unlisted(&kind.kind, &kind.resource, namespace.as_deref()));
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
                if item.goes_with(&going) && going.insert(item.uid.clone()) {
                    found.push(item.named(&kind.resource, &kind.kind));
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

fn unlisted(kind: &str, resource: &Resource, namespace: Option<&str>) -> String {
    let kinds = plural(&kind_words(kind));
    let within = match namespace {
        Some(namespace) => format!(" in {namespace}"),
        None if resource.namespaced => " across all namespaces".to_owned(),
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

impl Item {
    /// The garbage collector deletes it once every owner it names is gone.
    fn goes_with(&self, going: &HashSet<String>) -> bool {
        !self.owners.is_empty() && self.owners.iter().all(|owner| going.contains(&owner.uid))
    }

    fn named(&self, resource: &Resource, kind: &str) -> ObjectRef {
        ObjectRef {
            group: resource.group.clone(),
            version: resource.version.clone(),
            kind: kind.to_owned(),
            namespace: self.namespace.clone(),
            name: self.name.clone(),
        }
    }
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
