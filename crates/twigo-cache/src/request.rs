//! The list and watch requests of an upstream's collection, in the form its
//! kind asks for (ARCHITECTURE 3.3).

use http::header::ACCEPT;
use http::{Request, header::HeaderValue};

/// The plain JSON fallback lets a server that does not implement Table
/// answer with raw objects instead of 406.
const ACCEPT_TABLE: &str = "application/json;as=Table;v=v1;g=meta.k8s.io, application/json";
/// kube's own (`kube-core` 5.1, `request.rs`), with the same fallback: a
/// server without metadata answers with the full objects.
const ACCEPT_METADATA_LIST: &str =
    "application/json;as=PartialObjectMetadataList;g=meta.k8s.io;v=v1, application/json";
const ACCEPT_METADATA: &str =
    "application/json;as=PartialObjectMetadata;g=meta.k8s.io;v=v1, application/json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    /// Rows with the server's columns and the object's metadata.
    Table,
    /// The objects' metadata.
    Metadata,
    /// Rows with the server's columns and the whole object.
    Object,
    /// Rows with the server's columns alone: no object, so no metadata
    /// (`IncludeNone`, apimachinery v0.37.3, `pkg/apis/meta/v1/types.go`).
    Cells,
}

/// What a request reads: a list's whole answer, or a watch's events.
#[derive(Clone, Copy)]
enum Answer {
    List,
    Watch,
}

impl Format {
    fn accept(self, answer: Answer) -> &'static str {
        match (self, answer) {
            (Format::Table | Format::Object | Format::Cells, _) => ACCEPT_TABLE,
            (Format::Metadata, Answer::List) => ACCEPT_METADATA_LIST,
            (Format::Metadata, Answer::Watch) => ACCEPT_METADATA,
        }
    }
}

/// What the server filters a collection by: part of an upstream's identity,
/// since each pair of selectors is a different set of objects.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Selectors {
    pub field: Option<String>,
    pub label: Option<String>,
}

impl Selectors {
    pub const NONE: &'static Selectors = &Selectors {
        field: None,
        label: None,
    };
}

/// A collection as an upstream watches it.
#[derive(Debug, Clone, Copy)]
pub struct Collection<'a> {
    /// Such as `/api/v1/namespaces/default/pods`.
    pub path: &'a str,
    pub format: Format,
    pub selectors: &'a Selectors,
}

impl<'a> Collection<'a> {
    pub fn table(path: &'a str) -> Self {
        Collection {
            path,
            format: Format::Table,
            selectors: Selectors::NONE,
        }
    }

    fn query(&self) -> form_urlencoded::Serializer<'static, String> {
        let mut query = form_urlencoded::Serializer::new(String::new());
        match self.format {
            Format::Table => {
                query.append_pair("includeObject", "Metadata");
            }
            Format::Object => {
                query.append_pair("includeObject", "Object");
            }
            Format::Cells => {
                query.append_pair("includeObject", "None");
            }
            Format::Metadata => {}
        }
        if let Some(selector) = &self.selectors.field {
            query.append_pair("fieldSelector", selector);
        }
        if let Some(selector) = &self.selectors.label {
            query.append_pair("labelSelector", selector);
        }
        query
    }
}

/// A literal value in a field selector, its `\`, `,` and `=` escaped with
/// a backslash, as apimachinery's `fields.EscapeValue` escapes them
/// (kubernetes v1.37.0, `staging/src/k8s.io/apimachinery/pkg/fields/selector.go`).
pub fn field_value(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for c in value.chars() {
        if matches!(c, '\\' | ',' | '=') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

pub enum WatchFrom<'a> {
    ResourceVersion(&'a str),
    /// A streaming list, ended by a bookmark annotated
    /// `k8s.io/initial-events-end`. 1.33 rejects it: its WatchList gate is off.
    InitialEvents,
}

/// A page of the collection, or the error of a request it cannot form, as
/// when its path and query are longer than a URI holds.
pub fn list(
    collection: &Collection<'_>,
    limit: u32,
    continue_token: Option<&str>,
) -> Result<Request<Vec<u8>>, http::Error> {
    let mut query = collection.query();
    query.append_pair("limit", &limit.to_string());
    if let Some(token) = continue_token {
        query.append_pair("continue", token);
    }
    get(
        collection.path,
        query.finish(),
        collection.format.accept(Answer::List),
    )
}

/// A watch of the collection, or the error of a request it cannot form, as
/// [`list`] says.
pub fn watch(
    collection: &Collection<'_>,
    from: WatchFrom<'_>,
    timeout_seconds: u32,
) -> Result<Request<Vec<u8>>, http::Error> {
    let mut query = collection.query();
    query.append_pair("watch", "true");
    query.append_pair("allowWatchBookmarks", "true");
    query.append_pair("timeoutSeconds", &timeout_seconds.to_string());
    match from {
        WatchFrom::ResourceVersion(version) => {
            query.append_pair("resourceVersion", version);
        }
        WatchFrom::InitialEvents => {
            query.append_pair("sendInitialEvents", "true");
            query.append_pair("resourceVersionMatch", "NotOlderThan");
        }
    }
    get(
        collection.path,
        query.finish(),
        collection.format.accept(Answer::Watch),
    )
}

fn get(path: &str, query: String, accept: &'static str) -> Result<Request<Vec<u8>>, http::Error> {
    Request::get(format!("{path}?{query}"))
        .header(ACCEPT, HeaderValue::from_static(accept))
        .body(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_value_escapes_what_a_selector_would_read() {
        assert_eq!(field_value("web-0"), "web-0");
        assert_eq!(field_value(r"a,b=c\d"), r"a\,b\=c\\d");
    }

    #[test]
    fn list_asks_for_a_table_page() {
        let request = list(&Collection::table("/api/v1/pods"), 500, Some("abc=")).unwrap();
        assert_eq!(
            request.uri(),
            "/api/v1/pods?includeObject=Metadata&limit=500&continue=abc%3D"
        );
        assert_eq!(request.headers()[ACCEPT], ACCEPT_TABLE);
    }

    #[test]
    fn cells_ask_for_a_table_without_its_rows_objects() {
        let pods = Collection {
            path: "/api/v1/namespaces/payments/pods",
            format: Format::Cells,
            selectors: Selectors::NONE,
        };
        let request = list(&pods, 500, Some("abc=")).unwrap();
        assert_eq!(request.method(), http::Method::GET);
        assert_eq!(
            request.uri(),
            "/api/v1/namespaces/payments/pods?includeObject=None&limit=500&continue=abc%3D"
        );
        assert_eq!(request.headers()[ACCEPT], ACCEPT_TABLE);
    }

    #[test]
    fn watch_resumes_or_streams_the_initial_list() {
        assert_eq!(
            watch(
                &Collection::table("/api/v1/pods"),
                WatchFrom::ResourceVersion("42"),
                290
            )
            .unwrap()
            .uri(),
            "/api/v1/pods?includeObject=Metadata&watch=true&allowWatchBookmarks=true&timeoutSeconds=290&resourceVersion=42"
        );
        assert_eq!(
            watch(
                &Collection::table("/api/v1/pods"),
                WatchFrom::InitialEvents,
                290
            )
            .unwrap()
            .uri(),
            "/api/v1/pods?includeObject=Metadata&watch=true&allowWatchBookmarks=true&timeoutSeconds=290&sendInitialEvents=true&resourceVersionMatch=NotOlderThan"
        );
    }

    #[test]
    fn metadata_and_objects_ask_for_their_own_forms() {
        let namespaces = Collection {
            path: "/api/v1/namespaces",
            format: Format::Metadata,
            selectors: Selectors::NONE,
        };
        assert_eq!(
            list(&namespaces, 500, None).unwrap().headers()[ACCEPT],
            ACCEPT_METADATA_LIST
        );
        assert_eq!(
            watch(&namespaces, WatchFrom::ResourceVersion("7"), 290)
                .unwrap()
                .headers()[ACCEPT],
            ACCEPT_METADATA
        );
        let selectors = Selectors {
            field: Some("metadata.name=p".to_owned()),
            label: None,
        };
        let pod = Collection {
            path: "/api/v1/namespaces/a/pods",
            format: Format::Object,
            selectors: &selectors,
        };
        let request = watch(&pod, WatchFrom::ResourceVersion("7"), 290).unwrap();
        assert_eq!(
            request.uri(),
            "/api/v1/namespaces/a/pods?includeObject=Object&fieldSelector=metadata.name%3Dp&watch=true&allowWatchBookmarks=true&timeoutSeconds=290&resourceVersion=7"
        );
        assert_eq!(request.headers()[ACCEPT], ACCEPT_TABLE);
    }

    #[test]
    fn a_label_selector_goes_beside_the_field_selector_in_the_list_and_the_watch() {
        let selectors = Selectors {
            field: Some("metadata.name=p".to_owned()),
            label: Some("owner=helm".to_owned()),
        };
        let secrets = Collection {
            path: "/api/v1/namespaces/a/secrets",
            format: Format::Metadata,
            selectors: &selectors,
        };
        assert_eq!(
            list(&secrets, 500, None).unwrap().uri(),
            "/api/v1/namespaces/a/secrets?fieldSelector=metadata.name%3Dp&labelSelector=owner%3Dhelm&limit=500"
        );
        assert_eq!(
            watch(&secrets, WatchFrom::ResourceVersion("7"), 290)
                .unwrap()
                .uri(),
            "/api/v1/namespaces/a/secrets?fieldSelector=metadata.name%3Dp&labelSelector=owner%3Dhelm&watch=true&allowWatchBookmarks=true&timeoutSeconds=290&resourceVersion=7"
        );
    }

    #[test]
    fn text_past_a_uri_s_limit_forms_no_request() {
        let selectors = Selectors {
            field: None,
            label: Some("a".repeat(70_000)),
        };
        let pods = Collection {
            path: "/api/v1/namespaces/a/pods",
            format: Format::Table,
            selectors: &selectors,
        };
        assert!(list(&pods, 500, None).is_err());
        assert!(watch(&pods, WatchFrom::InitialEvents, 290).is_err());
    }
}
