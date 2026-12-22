//! How many objects of each kind a scope holds, for the numbers of the side
//! bar (ARCHITECTURE 4.1): a list of one object for each kind and namespace,
//! whose answer says how many remain, read as metadata, so that no object's
//! content is, and keeping no row.

use std::convert::Infallible;
use std::pin::pin;
use std::time::Duration;

use futures::{StreamExt, stream};
use jiff::Timestamp;
use serde::Deserialize;
use serde::de::IgnoredAny;
use tokio::time::timeout;
use twigo_ipc::{CountedKind, IpcError, KindCount};
use twigo_kinds::{Resource, Scope, segment};
use twigo_kube::client::Clients;
use twigo_kube::errors::{Class, class};

use crate::decode::{Decode, DecodeError, Event, ListMeta, Page, nullable};
use crate::once::{self, Jobs};
use crate::request::{Collection, Format, Selectors};

/// How many requests a count has under way at once.
const AT_ONCE: usize = 8;

/// How long a list has to answer, so that a server that holds one, as an aggregated API whose
/// backend is gone may, costs the count its own number and no other's.
const WITHIN: Duration = Duration::from_secs(5);

/// How many objects of each of `kinds`, in their order, `namespaces` hold, or
/// every namespace where there are none, each list read once with `clients`
/// and its answer decoded as a job of `jobs`. A kind with a name in its paths
/// that can be no path segment is unknown, and nothing is sent for it.
pub async fn count(
    clients: &Clients,
    kinds: &[CountedKind],
    namespaces: &[String],
    jobs: &impl Jobs,
) -> Vec<KindCount> {
    let mut counts = vec![KindCount::Refused; kinds.len()];
    let mut lists = Vec::new();
    for (at, kind) in kinds.iter().enumerate() {
        match paths(kind, namespaces) {
            Ok(paths) => lists.extend(paths.into_iter().map(|path| (at, path))),
            Err(_) => counts[at] = KindCount::Unknown,
        }
    }
    let answers = stream::iter(lists)
        .map(|(at, path)| async move { (at, read(clients, &path, jobs).await) })
        .buffer_unordered(AT_ONCE);
    let mut answers = pin!(answers);
    while let Some((at, answer)) = answers.next().await {
        counts[at] = together(counts[at], answer);
    }
    counts
}

/// The collections a count of `kind` lists: one in each of `namespaces`, else
/// the cluster's.
fn paths(kind: &CountedKind, namespaces: &[String]) -> Result<Vec<String>, IpcError> {
    let resource = Resource::new(kind.gvr.clone(), kind.namespaced);
    resource.check()?;
    if !kind.namespaced || namespaces.is_empty() {
        return Ok(vec![resource.path(&Scope::Cluster)]);
    }
    namespaces
        .iter()
        .map(|namespace| {
            segment(namespace)?;
            Ok(resource.path(&Scope::Namespace(namespace.clone())))
        })
        .collect()
}

async fn read(clients: &Clients, path: &str, jobs: &impl Jobs) -> KindCount {
    let collection = Collection {
        path,
        format: Format::Metadata,
        selectors: Selectors::NONE,
    };
    let mut total = Total::default();
    let page = once::page_in(clients, &collection, &mut total, 1, None, jobs);
    match timeout(WITHIN, page).await {
        Ok(Ok(_)) => KindCount::Counted {
            count: total.count,
            whole: total.whole,
        },
        Ok(Err(error)) if class(error.code) == Class::Forbidden => KindCount::Refused,
        Ok(Err(_)) | Err(_) => KindCount::Unknown,
    }
}

/// What two parts of a scope hold: a refused one adds nothing to the other,
/// and one that is unknown leaves both so.
fn together(one: KindCount, other: KindCount) -> KindCount {
    match (one, other) {
        (KindCount::Unknown, _) | (_, KindCount::Unknown) => KindCount::Unknown,
        (KindCount::Refused, answered) | (answered, KindCount::Refused) => answered,
        (
            KindCount::Counted { count, whole },
            KindCount::Counted {
                count: more,
                whole: also,
            },
        ) => KindCount::Counted {
            count: count.saturating_add(more),
            whole: whole || also,
        },
    }
}

/// Counts the objects of a list of one: those its answer holds and those it
/// says remain.
#[derive(Debug, Default)]
struct Total {
    count: u32,
    whole: bool,
}

#[derive(Deserialize)]
struct List {
    #[serde(default)]
    metadata: ListMeta,
    #[serde(deserialize_with = "nullable")]
    items: Vec<IgnoredAny>,
}

impl Decode for Total {
    type Item = Infallible;

    fn decode_list(&mut self, body: &[u8], _: Timestamp) -> Result<Page<Infallible>, DecodeError> {
        let list: List = serde_json::from_slice(body)?;
        let remaining = list.metadata.remaining_item_count;
        let page = list.metadata.into_page(Vec::new());
        if page.continue_token.is_some() && remaining.is_none() {
            return Err(DecodeError::Missing("metadata.remainingItemCount"));
        }
        let remaining = usize::try_from(remaining.unwrap_or(0)).unwrap_or(0);
        let count = list.items.len().saturating_add(remaining);
        self.count = u32::try_from(count).unwrap_or(u32::MAX);
        self.whole = list.items.len() > 1;
        Ok(page)
    }

    /// A count reads a list once, which no watch follows.
    fn decode_event(&mut self, _: &[u8], _: Timestamp) -> Result<Event<Infallible>, DecodeError> {
        Err(DecodeError::UnexpectedKind("WatchEvent".into()))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use http::header::ACCEPT;
    use twigo_ipc::Gvr;
    use twigo_kube::client::{Budgets, Pipe};

    use super::*;
    use crate::fake::Fake;
    use crate::once::Here;

    fn kind(group: &str, resource: &str, namespaced: bool) -> CountedKind {
        CountedKind {
            gvr: Gvr {
                group: group.to_owned(),
                version: "v1".to_owned(),
                resource: resource.to_owned(),
            },
            namespaced,
        }
    }

    fn counted(count: u32) -> KindCount {
        KindCount::Counted {
            count,
            whole: false,
        }
    }

    fn holding(resource: &str, objects: &[(&str, &[&str])]) -> Fake {
        let fake = Fake::default();
        for (namespace, names) in objects {
            for name in *names {
                fake.add(resource, Some(namespace), name);
            }
        }
        fake
    }

    async fn count_in(fake: &Fake, kinds: &[CountedKind], namespaces: &[&str]) -> Vec<KindCount> {
        let namespaces: Vec<String> = namespaces.iter().map(|&name| name.to_owned()).collect();
        count(&fake.clients(Budgets::default()), kinds, &namespaces, &Here).await
    }

    fn sent(fake: &Fake) -> Vec<String> {
        let mut sent: Vec<String> = fake
            .state()
            .requests
            .iter()
            .map(|(_, uri)| uri.clone())
            .collect();
        sent.sort();
        sent
    }

    #[tokio::test]
    async fn a_count_asks_for_the_metadata_of_one_object_and_adds_those_that_remain() {
        let fake = holding("configmaps", &[("a", &["one", "two", "three"])]);
        let accepted = Arc::new(Mutex::new(Vec::new()));
        let (server, seen) = (fake.clone(), Arc::clone(&accepted));
        let clients = Clients::over(
            Pipe::new(tower::service_fn(
                move |request: http::Request<kube::client::Body>| {
                    let accept = request.headers()[ACCEPT].to_str().unwrap().to_owned();
                    seen.lock().unwrap().push(accept);
                    let server = server.clone();
                    async move { server.answer(request).await }
                },
            )),
            Budgets::default(),
        );
        let configmaps = [kind("", "configmaps", true)];
        let counts = count(&clients, &configmaps, &["a".to_owned()], &Here).await;
        assert_eq!(counts, [counted(3)]);
        assert_eq!(sent(&fake), ["/api/v1/namespaces/a/configmaps?limit=1"]);
        assert_eq!(
            *accepted.lock().unwrap(),
            ["application/json;as=PartialObjectMetadataList;g=meta.k8s.io;v=v1, application/json"]
        );
    }

    #[tokio::test]
    async fn a_kind_without_namespaces_is_asked_for_once_whatever_the_scope_names() {
        let fake = holding("services", &[("a", &["one"]), ("b", &["one", "two"])]);
        fake.add("persistentvolumes", None, "disk");
        let kinds = [
            kind("", "persistentvolumes", false),
            kind("", "services", true),
        ];
        assert_eq!(
            count_in(&fake, &kinds, &["a", "b"]).await,
            [counted(1), counted(3)]
        );
        assert_eq!(
            sent(&fake),
            [
                "/api/v1/namespaces/a/services?limit=1",
                "/api/v1/namespaces/b/services?limit=1",
                "/api/v1/persistentvolumes?limit=1",
            ]
        );
    }

    #[tokio::test]
    async fn a_scope_of_every_namespace_is_one_request_a_kind() {
        let fake = holding("services", &[("a", &["one"]), ("b", &["one", "two"])]);
        let counts = count_in(&fake, &[kind("", "services", true)], &[]).await;
        assert_eq!(counts, [counted(3)]);
        assert_eq!(sent(&fake), ["/api/v1/services?limit=1"]);
    }

    #[tokio::test]
    async fn an_answer_that_has_more_and_does_not_say_how_many_is_unknown() {
        let fake = holding("services", &[("a", &["one", "two"]), ("b", &["one"])]);
        for namespace in ["a", "b"] {
            fake.state()
                .remaining_unsaid
                .insert(format!("/api/v1/namespaces/{namespace}/services"));
        }
        let services = [kind("", "services", true)];
        assert_eq!(
            count_in(&fake, &services, &["a"]).await,
            [KindCount::Unknown]
        );
        assert_eq!(count_in(&fake, &services, &["b"]).await, [counted(1)]);
    }

    #[test]
    fn an_answer_with_no_items_is_no_list_and_one_whose_items_are_null_is_empty() {
        let mut total = Total::default();
        let status = br#"{"kind": "Status", "apiVersion": "v1", "metadata": {}}"#;
        assert!(total.decode_list(status, Timestamp::UNIX_EPOCH).is_err());
        let empty = br#"{"kind": "ServiceList", "metadata": {}, "items": null}"#;
        total.decode_list(empty, Timestamp::UNIX_EPOCH).unwrap();
        assert_eq!((total.count, total.whole), (0, false));
    }

    #[tokio::test]
    async fn a_server_that_passes_over_the_limit_is_counted_and_said_to_send_the_whole_list() {
        let fake = Fake::default();
        for (namespace, name) in [("a", "one"), ("a", "two"), ("b", "one")] {
            fake.pod_usage(namespace, name, &[]);
        }
        let usage = [kind("metrics.k8s.io", "pods", true)];
        assert_eq!(
            count_in(&fake, &usage, &["a", "b"]).await,
            [KindCount::Counted {
                count: 3,
                whole: true
            }]
        );
        assert_eq!(count_in(&fake, &usage, &["b"]).await, [counted(1)]);
    }

    #[tokio::test]
    async fn a_refused_namespace_is_left_out_and_a_failed_one_leaves_its_kind_alone_unknown() {
        let fake = holding("configmaps", &[("a", &["one", "two"]), ("b", &["one"])]);
        fake.add("services", Some("a"), "one");
        fake.add("limitranges", Some("a"), "one");
        {
            let mut state = fake.state();
            for path in ["b/configmaps", "a/endpoints", "b/endpoints", "a/services"] {
                state.forbidden.insert(format!("/api/v1/namespaces/{path}"));
            }
            state
                .no_endpoints
                .insert("/api/v1/namespaces/b/services".to_owned());
        }
        let kinds = ["configmaps", "endpoints", "services", "limitranges"]
            .map(|resource| kind("", resource, true));
        assert_eq!(
            count_in(&fake, &kinds, &["a", "b"]).await,
            [
                counted(2),
                KindCount::Refused,
                KindCount::Unknown,
                counted(1)
            ]
        );
    }

    #[tokio::test]
    async fn a_name_that_can_be_no_path_segment_sends_nothing_for_its_kind() {
        let fake = holding("services", &[("a", &["one"])]);
        fake.add("persistentvolumes", None, "disk");
        let kinds = [
            kind("", "services", true),
            kind("", "persistentvolumes", false),
        ];
        assert_eq!(
            count_in(&fake, &kinds, &["a", "a/pods"]).await,
            [KindCount::Unknown, counted(1)]
        );
        assert_eq!(sent(&fake), ["/api/v1/persistentvolumes?limit=1"]);

        fake.state().requests.clear();
        let kinds = [kind("", "a/b", true), kind("..", "services", true)];
        assert_eq!(
            count_in(&fake, &kinds, &["a"]).await,
            [KindCount::Unknown, KindCount::Unknown]
        );
        assert!(sent(&fake).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_list_the_server_holds_costs_its_own_kind_the_number_and_the_count_five_seconds() {
        let fake = holding("services", &[("a", &["one"])]);
        fake.state().metrics_takes = Duration::from_secs(60);
        let kinds = [
            kind("metrics.k8s.io", "pods", true),
            kind("", "services", true),
        ];
        let from = tokio::time::Instant::now();
        assert_eq!(
            count_in(&fake, &kinds, &["a"]).await,
            [KindCount::Unknown, counted(1)]
        );
        assert_eq!(from.elapsed().as_secs(), 5);
    }

    #[tokio::test(start_paused = true)]
    async fn a_count_has_eight_requests_under_way_at_most() {
        let fake = Fake::default();
        fake.state().metrics_takes = Duration::from_secs(1);
        let namespaces: Vec<String> = (0..10).map(|at| format!("ns-{at}")).collect();
        let namespaces: Vec<&str> = namespaces.iter().map(String::as_str).collect();
        let kinds = [
            kind("metrics.k8s.io", "pods", true),
            kind("metrics.k8s.io", "services", true),
        ];
        assert_eq!(
            count_in(&fake, &kinds, &namespaces).await,
            [counted(0), counted(0)]
        );
        assert_eq!(sent(&fake).len(), 20);
        assert_eq!(fake.state().metrics_overlap, 8);
    }
}
