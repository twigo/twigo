//! What a test starts a core with: [`TestCore`], and [`Script`], a server
//! for the requests the cache's fake does not answer.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http::{Request, Response};
use http_body_util::{BodyExt, Full};
use tokio::sync::{Notify, watch};
use twigo_env::{ShellEnv, Status};
use twigo_ipc::Environment;
use twigo_keyboard::LayoutWatch;
use twigo_kube::client::{Clients, Pipe};

use crate::{Core, Started, Windows};

/// A core whose data, cache and admin's policy live in one directory.
pub struct TestCore {
    dir: PathBuf,
    kubeconfig: Option<String>,
    policy: Option<String>,
    marks: Vec<(String, Environment)>,
    serving: Option<crate::connections::Serving>,
    keyboard: Result<LayoutWatch, twigo_keyboard::Error>,
}

impl TestCore {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
            kubeconfig: None,
            policy: None,
            marks: Vec::new(),
            serving: None,
            keyboard: no_keyboard(),
        }
    }

    /// The one kubeconfig it reads, written to the file `config`.
    pub fn kubeconfig(mut self, text: &str) -> Self {
        self.kubeconfig = Some(text.to_owned());
        self
    }

    /// The admin's policy file.
    pub fn policy(mut self, text: &str) -> Self {
        self.policy = Some(text.to_owned());
        self
    }

    /// Marks `context` once the catalog lists it, as a person would.
    pub fn mark(mut self, context: &str, environment: Environment) -> Self {
        self.marks.push((context.to_owned(), environment));
        self
    }

    /// The keyboard layout's watch its pages follow, where it has one.
    pub fn keyboard(mut self, watch: LayoutWatch) -> Self {
        self.keyboard = Ok(watch);
        self
    }

    /// Its contexts' clients over `pipe`, in place of the sockets to their
    /// clusters, under every layer of the app's.
    pub fn serving<S, B>(mut self, pipe: Pipe<S>) -> Self
    where
        S: tower::Service<Request<kube::client::Body>, Response = Response<B>>
            + Clone
            + Send
            + Sync
            + 'static,
        S::Future: Send + 'static,
        S::Error: Into<tower::BoxError>,
        B: http_body::Body<Data = Bytes> + Send + 'static,
        B::Error: Into<tower::BoxError>,
    {
        self.serving = Some(Arc::new(move |config, gate, options| {
            Clients::piped(config, gate, options, pipe.clone())
        }));
        self
    }

    /// The core, not started, with what opens its pages.
    pub fn core(&self) -> (Arc<Core>, Windows) {
        if let Some(text) = &self.kubeconfig {
            std::fs::write(self.dir.join("config"), text).expect("the kubeconfig is written");
        }
        if let Some(text) = &self.policy {
            std::fs::write(self.dir.join("policy.json"), text).expect("the policy is written");
        }
        let (core, windows) = Core::new(
            &self.dir,
            &self.dir.join("cache"),
            &self.dir.join("policy.json"),
            self.keyboard.clone(),
        );
        if let Some(serving) = &self.serving {
            core.connections.serve(Arc::clone(serving));
        }
        (core, windows)
    }

    /// The core started with the login shell's environment resolved, its
    /// kubeconfig the only source; marks need [`TestCore::started`].
    pub fn start(self) -> (Started, Windows) {
        assert!(self.marks.is_empty(), "marks wait for the catalog: started");
        let ((core, windows), kubeconfig) = (self.core(), self.kubeconfig_path());
        let (_status, followed) = watch::channel(Status::Resolved(Arc::new(ShellEnv::from_iter(
            std::iter::empty::<(std::ffi::OsString, std::ffi::OsString)>(),
        ))));
        (core.start_for_tests(followed, kubeconfig), windows)
    }

    /// [`TestCore::start`], with its marks set once the catalog lists their
    /// contexts.
    pub async fn started(mut self) -> (Started, Windows) {
        let marks = std::mem::take(&mut self.marks);
        let (core, windows) = self.start();
        if !marks.is_empty() {
            core.catalog.contexts().await;
        }
        for (context, environment) in marks {
            core.policy
                .set_environment(&context, Some(environment))
                .expect("the mark is kept");
        }
        (core, windows)
    }

    fn kubeconfig_path(&self) -> Option<PathBuf> {
        self.kubeconfig.as_ref().map(|_| self.dir.join("config"))
    }
}

/// What a test's core has of the keyboard unless the test gives it a watch.
pub(crate) fn no_keyboard() -> Result<LayoutWatch, twigo_keyboard::Error> {
    Err(twigo_keyboard::Error::Unavailable(
        "a test's core follows no keyboard".to_owned(),
    ))
}

type Answer = dyn Fn(&str, usize) -> (u16, String) + Send + Sync;

/// A server that answers each request by `answer`, given its method, path
/// and query, as `GET /api/v1/pods?limit=500`, and how many times that line
/// came before, discovery's roots as aggregated discovery, and notes each
/// line with its body. A request it holds waits until it is released.
#[derive(Clone)]
pub struct Script(Arc<Inner>);

struct Inner {
    answer: Box<Answer>,
    holds: Box<dyn Fn(&str) -> bool + Send + Sync>,
    release: Notify,
    seen: Mutex<Vec<(String, String)>>,
}

impl Script {
    pub fn new(answer: impl Fn(&str, usize) -> (u16, String) + Send + Sync + 'static) -> Self {
        Self::holding(answer, |_| false)
    }

    /// A script that holds the requests `holds` picks.
    pub fn holding(
        answer: impl Fn(&str, usize) -> (u16, String) + Send + Sync + 'static,
        holds: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Inner {
            answer: Box::new(answer),
            holds: Box::new(holds),
            release: Notify::new(),
            seen: Mutex::default(),
        }))
    }

    /// Lets one held request be answered.
    pub fn release(&self) {
        self.0.release.notify_one();
    }

    /// The lines it got, with their bodies, in order.
    pub fn seen(&self) -> Vec<(String, String)> {
        self.0.seen.lock().expect("seen lock").clone()
    }

    pub fn lines(&self) -> Vec<String> {
        self.seen().into_iter().map(|(line, _)| line).collect()
    }

    /// It in place of a cluster, for [`TestCore::serving`].
    pub fn pipe(
        &self,
    ) -> Pipe<
        impl tower::Service<
            Request<kube::client::Body>,
            Response = Response<Full<Bytes>>,
            Error = tower::BoxError,
            Future: Send + 'static,
        > + Clone
        + Send
        + Sync
        + 'static,
    > {
        let script = self.clone();
        Pipe::new(tower::service_fn(
            move |request: Request<kube::client::Body>| {
                let script = script.clone();
                async move { script.answer(request).await }
            },
        ))
    }

    async fn answer(
        &self,
        request: Request<kube::client::Body>,
    ) -> Result<Response<Full<Bytes>>, tower::BoxError> {
        let (parts, body) = request.into_parts();
        let line = format!(
            "{} {}",
            parts.method,
            parts
                .uri
                .path_and_query()
                .map_or(parts.uri.path(), |path| path.as_str())
        );
        let body = body.collect().await?.to_bytes();
        let before = {
            let mut seen = self.0.seen.lock().expect("seen lock");
            let before = seen.iter().filter(|(other, _)| *other == line).count();
            seen.push((line.clone(), String::from_utf8_lossy(&body).into_owned()));
            before
        };
        if (self.0.holds)(&line) {
            self.0.release.notified().await;
        }
        let (status, body) = (self.0.answer)(&line, before);
        let content_type = if matches!(parts.uri.path(), "/api" | "/apis") {
            "application/json;g=apidiscovery.k8s.io;v=v2;as=APIGroupDiscoveryList"
        } else {
            "application/json"
        };
        Ok(Response::builder()
            .status(status)
            .header(http::header::CONTENT_TYPE, content_type)
            .body(Full::new(Bytes::from(body)))?)
    }
}
