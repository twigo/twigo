use std::collections::HashMap;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http::header::LOCATION;
use http::{Request, Response, StatusCode};
use http_body_util::Full;
use kube::client::Body;
use twigo_apply::openapi::Document;
use twigo_ipc::{ErrorKind, IpcError};
use twigo_kube::openapi::{self, Cache, Error};

const INDEX: &[u8] = include_bytes!("../../../twigo-apply/tests/fixtures/openapi/index.json");
const APPS: &[u8] = include_bytes!("../../../twigo-apply/tests/fixtures/openapi/apis-apps-v1.json");

#[derive(Clone)]
struct Server {
    state: Arc<Mutex<State>>,
}

struct State {
    documents: HashMap<&'static str, Bytes>,
    broken: Option<(StatusCode, Bytes)>,
    redirects: usize,
    asked: Vec<String>,
}

impl Server {
    fn kind() -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                documents: HashMap::from([("/openapi/v3/apis/apps/v1", Bytes::from_static(APPS))]),
                broken: None,
                redirects: 0,
                asked: Vec::new(),
            })),
        }
    }

    fn break_documents(&self, status: StatusCode, body: &'static [u8]) {
        self.state.lock().unwrap().broken = Some((status, Bytes::from_static(body)));
    }

    fn redirect_documents(&self, times: usize) {
        self.state.lock().unwrap().redirects = times;
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.state.lock().unwrap().asked)
    }

    fn client(&self) -> kube::Client {
        let server = self.clone();
        let service = tower::service_fn(move |request: Request<Body>| {
            let server = server.clone();
            async move { Ok::<_, Infallible>(server.answer(&request)) }
        });
        kube::Client::new(service, "default")
    }

    fn answer(&self, request: &Request<Body>) -> Response<Full<Bytes>> {
        let path = request.uri().path().to_owned();
        let mut state = self.state.lock().unwrap();
        state.asked.push(path.clone());
        let ok = |body: Bytes| {
            Response::builder()
                .status(StatusCode::OK)
                .body(Full::new(body))
                .unwrap()
        };
        if path == "/openapi/v3" {
            return ok(Bytes::from_static(INDEX));
        }
        let Some(document) = state.documents.get(path.as_str()).cloned() else {
            return Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Full::default())
                .unwrap();
        };
        if state.redirects > 0 {
            state.redirects -= 1;
            return Response::builder()
                .status(StatusCode::MOVED_PERMANENTLY)
                .header(LOCATION, format!("{path}?hash=0"))
                .body(Full::default())
                .unwrap();
        }
        if let Some((status, body)) = state.broken.clone() {
            return Response::builder()
                .status(status)
                .body(Full::new(body))
                .unwrap();
        }
        ok(document)
    }
}

async fn load(
    server: &Server,
    cache: &Cache,
    group: &str,
    version: &str,
) -> Result<Document, Error> {
    openapi::load(&server.client(), cache, group, version).await
}

fn files(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
        .unwrap_or_default()
}

#[tokio::test]
async fn a_document_is_fetched_once_and_then_read_from_disk() {
    let server = Server::kind();
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path().join("openapi"));

    load(&server, &cache, "apps", "v1").await.unwrap();
    assert_eq!(server.asked(), ["/openapi/v3", "/openapi/v3/apis/apps/v1"]);

    let again = load(&server, &cache, "apps", "v1").await.unwrap();
    assert_eq!(server.asked(), ["/openapi/v3"]);
    assert!(again.shape("apps", "v1", "Deployment").is_some());

    let restarted = Cache::new(dir.path().join("openapi"));
    load(&server, &restarted, "apps", "v1").await.unwrap();
    assert_eq!(server.asked(), ["/openapi/v3"]);

    let stored = files(&dir.path().join("openapi"));
    assert_eq!(stored.len(), 1);
    assert_eq!(std::fs::read(&stored[0]).unwrap(), APPS);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&stored[0]).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[tokio::test]
async fn a_group_version_the_index_does_not_list_is_not_found() {
    let server = Server::kind();
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path());

    let missing = load(&server, &cache, "apps", "v2").await.unwrap_err();
    assert!(matches!(missing, Error::NotListed(_)), "{missing:?}");
    assert_eq!(IpcError::from(&missing).kind, ErrorKind::NotFound);
    assert_eq!(server.asked(), ["/openapi/v3"]);
    assert!(files(dir.path()).is_empty());
}

#[tokio::test]
async fn a_failed_fetch_keeps_nothing_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path());

    let server = Server::kind();
    server.break_documents(
        StatusCode::INTERNAL_SERVER_ERROR,
        br#"{"kind":"Status","apiVersion":"v1","status":"Failure","message":"etcd is unavailable","reason":"InternalError","code":500}"#,
    );
    let refused = load(&server, &cache, "apps", "v1").await.unwrap_err();
    assert_eq!(IpcError::from(&refused).kind, ErrorKind::Unavailable);

    server.break_documents(
        StatusCode::OK,
        br#"{"components":{"schemas":{"another":{}}}}"#,
    );
    let unverified = load(&server, &cache, "apps", "v1").await.unwrap_err();
    assert!(matches!(unverified, Error::Unverified(_)), "{unverified:?}");
    assert!(files(dir.path()).is_empty());
}

#[tokio::test]
async fn a_damaged_file_is_replaced_by_the_document() {
    let server = Server::kind();
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path());
    load(&server, &cache, "apps", "v1").await.unwrap();
    server.asked();
    let stored = files(dir.path());
    std::fs::write(&stored[0], &APPS[..APPS.len() - 1]).unwrap();

    load(&server, &cache, "apps", "v1").await.unwrap();
    assert_eq!(server.asked(), ["/openapi/v3", "/openapi/v3/apis/apps/v1"]);
    assert_eq!(std::fs::read(&stored[0]).unwrap(), APPS);
}

#[tokio::test]
async fn a_document_that_moved_is_asked_for_again_through_the_index() {
    let server = Server::kind();
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path());

    server.redirect_documents(1);
    load(&server, &cache, "apps", "v1").await.unwrap();
    assert_eq!(
        server.asked(),
        [
            "/openapi/v3",
            "/openapi/v3/apis/apps/v1",
            "/openapi/v3",
            "/openapi/v3/apis/apps/v1"
        ]
    );

    let other = tempfile::tempdir().unwrap();
    server.redirect_documents(2);
    let changing = load(&server, &Cache::new(other.path()), "apps", "v1")
        .await
        .unwrap_err();
    assert!(matches!(changing, Error::Changing(_)), "{changing:?}");
    assert!(files(other.path()).is_empty());
}

#[tokio::test]
async fn the_core_group_is_listed_under_api() {
    let server = Server::kind();
    let dir = tempfile::tempdir().unwrap();
    let missing = load(&server, &Cache::new(dir.path()), "", "v1")
        .await
        .unwrap_err();
    assert!(matches!(&missing, Error::Request(_)), "{missing:?}");
    assert_eq!(server.asked(), ["/openapi/v3", "/openapi/v3/api/v1"]);
}
