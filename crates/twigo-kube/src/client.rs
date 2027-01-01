//! The clients of a context (ARCHITECTURE 3.2, 6.2, 6.3): two shared
//! hyper-util clients and the watch connections, and the kube clients built
//! over them.

mod auth;
mod connections;
mod counter;
pub(crate) mod dial;
pub mod https;
mod identity;
pub(crate) mod idp;
#[cfg(any(test, feature = "test-util"))]
mod pipe;
mod proxy;
mod retry;
mod served;
mod user_agent;
mod watches;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use hyper::rt::{Read, Write};
use hyper_rustls::{FixedServerNameResolver, HttpsConnectorBuilder};
use hyper_timeout::TimeoutConnector;
use hyper_util::client::legacy::connect::{Connect, Connection};
use hyper_util::rt::{TokioExecutor, TokioTimer};
use kube::client::{Body, ConfigExt, middleware};
use kube::{Client, Config};
use rustls::client::Resumption;
use rustls::pki_types::InvalidDnsNameError;
use rustls::pki_types::ServerName;
use secrecy::ExposeSecret;
use tokio::sync::watch;
use tower::ServiceBuilder;
use tower::timeout::TimeoutLayer;
use twigo_policy::{Attributes, ClusterDigest, Steward};

pub use connections::Connections;
pub use counter::{
    Budgets, Class, InitialEvents, InitialSlot, OverBudget, Party, Permit, Proxied, Slots, Usage,
    Waiting,
};
#[cfg(any(test, feature = "test-util"))]
pub use pipe::{Ending, Over, Pipe, Piped};
pub use proxy::{Proxy, ProxyEnv, ProxyError, proxy_for};
pub use twigo_policy::{Actor, Gate, Server};
pub use watches::WatchConnection;

use auth::AuthLayer;
use connections::{ConnectionsLayer, Kind, Tracked};
use counter::{Counter, CounterLayer};
use dial::Dialer;
use identity::Identity;
use retry::RetryLayer;
use user_agent::UserAgentLayer;
use watches::Routed;

use crate::credentials::{Getting, Provider, Status, token_or_basic};

/// client-go's: its dialer's keepalive (`transport/cache.go`) and its
/// HTTP/2 health check (`ReadIdleTimeout` and `PingTimeout` in
/// apimachinery's `util/net/http.go`), which hyper's keep-alive matches:
/// a ping once the connection has read nothing for the interval.
const TCP_KEEPALIVE: Duration = Duration::from_secs(30);
const PING_INTERVAL: Duration = Duration::from_secs(30);
const PING_TIMEOUT: Duration = Duration::from_secs(15);

const REQUEST_TIMEOUT: Duration = Duration::from_secs(70);

/// hyper 1.12's default, set so that [`connection_window`] depends on no
/// default.
const STREAM_WINDOW: u32 = 2 * 1024 * 1024;

/// The most a window can be (RFC 9113 6.9.1); h2 asserts it.
const MAX_WINDOW: u32 = i32::MAX as u32;

/// A stream whose body nobody reads keeps its whole window of the
/// connection's, so a connection window of every stream the counter admits on
/// the api connection at the stream window leaves one stalled body nothing to
/// take from the rest; a watch connection's is [`watches::window`].
fn connection_window(budgets: &Budgets) -> u32 {
    let window = budgets.api_streams().saturating_mul(STREAM_WINDOW as usize);
    window.min(MAX_WINDOW as usize) as u32
}

/// An actor's clients of a context (ARCHITECTURE 6.4): its gate, its
/// User-Agent and its share of the budget over the context's shared
/// connections and stream counter.
#[derive(Clone)]
pub struct Clients {
    /// The actor's requests and followed logs, on one HTTP/2 connection
    /// when the server negotiates it, and its watches, on connections sized
    /// to what their server allows.
    pub api: Client,
    /// The actor's exec, attach and port-forward: their WebSocket upgrade
    /// needs HTTP/1.1.
    pub sessions: Client,
    build: Build,
    cluster: Cluster,
    counter: Counter,
    connections: Connections,
    gate: Gate,
    getting: Getting,
    provider: Option<Provider>,
    /// The UI's `api` client of [`Clients::reader`], once built.
    reader: OnceLock<Client>,
    stack: Stack,
}

/// Builds the two kube clients of a gate over the context's shared ones,
/// whose requests get their credential as told to.
type Stack = Arc<dyn Fn(&Gate, Getting) -> (Client, Client) + Send + Sync>;

/// Which clients these are: every [`Clients`] built takes one of its own, so
/// what was learnt over clients a rebuild replaced, which may reach another
/// server, is not read as theirs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Build(u64);

impl Build {
    fn next() -> Self {
        static BUILT: AtomicU64 = AtomicU64::new(0);
        Self(BUILT.fetch_add(1, Ordering::Relaxed))
    }
}

/// The cluster clients reach: its URL, the name they check its certificate
/// against, and the certificates they trust it with, since a cluster
/// recreated at the same address may get a CA of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cluster(String);

impl Cluster {
    /// The cluster's URL, its `tls-server-name`, and a digest of the CAs it
    /// is trusted with, or a word for the system's roots or any certificate.
    pub fn of(config: &Config) -> Self {
        let trust = match &config.root_cert {
            _ if config.accept_invalid_certs => "any certificate".to_owned(),
            None => "the system's roots".to_owned(),
            Some(certificates) => {
                let mut context = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
                for certificate in certificates {
                    context.update(&(certificate.len() as u64).to_be_bytes());
                    context.update(certificate);
                }
                context.finish().as_ref()[..16]
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect()
            }
        };
        Self(match &config.tls_server_name {
            Some(name) => format!("{} as {name} trusting {trust}", config.cluster_url),
            None => format!("{} trusting {trust}", config.cluster_url),
        })
    }

    /// A cluster said by its text: for the tests of what is kept by cluster.
    #[cfg(feature = "test-util")]
    pub fn named(cluster: &str) -> Self {
        Self(cluster.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// What an MCP client's grant names it by.
    pub fn digest(&self) -> ClusterDigest {
        ClusterDigest::of(&self.0)
    }

    /// The URL it starts with, which is how a log names a cluster: what
    /// follows only tells clusters of one address apart.
    pub fn url(&self) -> &str {
        self.0.split_once(' ').map_or(&self.0, |(url, _)| url)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Kube(#[from] kube::Error),
    #[error("invalid tls-server-name: {0}")]
    ServerName(#[from] InvalidDnsNameError),
    #[error("the OS's trust store, for an https proxy: {0}")]
    TrustStore(#[from] rustls::Error),
    #[error(
        "The gcp auth plugin has been removed.\nPlease use the \"gke-gcloud-auth-plugin\" kubectl/client-go credential plugin instead.\nSee https://cloud.google.com/blog/products/containers-kubernetes/kubectl-auth-changes-in-gke for further details"
    )]
    Gcp,
    #[error(
        "The azure auth plugin has been removed.\nPlease use the https://github.com/Azure/kubelogin kubectl/client-go credential plugin instead.\nSee https://kubernetes.io/docs/reference/access-authn-authz/authentication/#client-go-credential-plugins for further details"
    )]
    Azure,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub budgets: Budgets,
    /// From [`proxy_for`]: `config.proxy_url` is not read, since kube fills
    /// it from Twigo's own environment.
    pub proxy: Option<Proxy>,
    /// The user entry's exec plugin or oidc provider, whose credential
    /// Twigo gets instead of kube (ARCHITECTURE 6.2): `config.auth_info`'s
    /// `exec` is never read, nor its `auth-provider` with one.
    pub provider: Option<Provider>,
}

/// What every actor's clients of a context share, kube's token file cache
/// among them.
struct Shared<A, S> {
    config: Config,
    auth: Option<middleware::AuthLayer>,
    headers: middleware::ExtraHeadersLayer,
    provider: Option<Provider>,
    identity: Arc<Identity>,
    api: Routed<A>,
    sessions: hyper_util::client::legacy::Client<S, Body>,
    counter: Counter,
    connections: Connections,
}

impl<A, S> Shared<A, S>
where
    A: tower::Service<http::Uri> + Clone + Send + Sync + 'static,
    A::Response: Connection + Read + Write + Unpin + Send,
    A::Future: Send + 'static,
    A::Error: Into<tower::BoxError>,
    S: Connect + Clone + Send + Sync + 'static,
{
    fn clients(&self, gate: &Gate, getting: Getting) -> (Client, Client) {
        let config = &self.config;
        let outer = ServiceBuilder::new()
            .layer(gate.layer())
            .layer(config.base_uri_layer())
            .option_layer(self.auth.as_ref())
            .option_layer(self.provider.as_ref().map(|provider| {
                let identity = Arc::clone(&self.identity);
                let connections = self.connections.clone();
                AuthLayer::new(provider.clone(), identity, connections, getting)
            }))
            .layer(self.headers.clone())
            .layer(UserAgentLayer::of(gate.actor()));
        let api = outer
            .clone()
            .layer(CounterLayer(self.counter.clone(), party(gate.actor())))
            .layer(TimeoutLayer::new(REQUEST_TIMEOUT))
            .layer(RetryLayer)
            .layer(ConnectionsLayer(self.connections.clone()))
            .layer(gate.recheck())
            .service(self.api.clone());
        let sessions = outer.layer(gate.recheck()).service(self.sessions.clone());
        (
            Client::new(api, config.default_namespace.clone()),
            Client::new(sessions, config.default_namespace.clone()),
        )
    }
}

fn party(actor: Actor) -> Party {
    match actor {
        Actor::Ui => Party::Ui,
        Actor::Terminal | Actor::Mcp(_) => Party::Other,
    }
}

/// How the actor's requests get their credential: an agent's never wait for
/// the person to sign in, so a call of its never waits for a person.
fn getting(actor: Actor) -> Getting {
    match actor {
        Actor::Ui | Actor::Terminal => Getting::Waits,
        Actor::Mcp(_) => Getting::Unattended,
    }
}

impl Clients {
    /// The clients of the context `gate` is for, the UI's first. `gate` is
    /// the UI's: no client of the context goes around it.
    pub fn new(config: &Config, gate: Gate, options: Options) -> Result<Self, Error> {
        let config = without_plugins(config, options.provider.is_some())?;
        let connections = Connections::default();
        let identity = Arc::new(Identity::new(connections.clone()));
        let offered = matches!(options.provider, Some(Provider::Exec(_))).then_some(&identity);
        let proxy = options.proxy.as_ref();
        let api = connector(&config, Alpn::Both, proxy, offered)?;
        let sessions = connector(&config, Alpn::Http1, proxy, offered)?;
        Self::stack(config, gate, options, connections, identity, api, sessions)
    }

    /// [`Clients::new`] over `pipe` in place of the sockets to the cluster
    /// and the TLS on them: for the tests of what runs over the clients.
    #[cfg(any(test, feature = "test-util"))]
    pub fn piped<S, B>(
        config: &Config,
        gate: Gate,
        options: Options,
        pipe: Pipe<S>,
    ) -> Result<Self, Error>
    where
        S: tower::Service<http::Request<Body>, Response = http::Response<B>>
            + Clone
            + Send
            + Sync
            + 'static,
        S::Future: Send + 'static,
        S::Error: Into<tower::BoxError>,
        B: http_body::Body<Data = bytes::Bytes> + Send + 'static,
        B::Error: Into<tower::BoxError>,
    {
        let config = without_plugins(config, options.provider.is_some())?;
        let connections = Connections::default();
        let identity = Arc::new(Identity::new(connections.clone()));
        if matches!(options.provider, Some(Provider::Exec(_))) {
            identity.provider(config.rustls_client_config()?.crypto_provider());
        }
        let sessions = pipe.clone().http1();
        Self::stack(config, gate, options, connections, identity, pipe, sessions)
    }

    /// [`Clients::piped`] for the cluster `https://fake.invalid`, with the
    /// stream counter of `budgets`, through a gate that lets everything
    /// through.
    #[cfg(any(test, feature = "test-util"))]
    pub fn over<S, B>(pipe: Pipe<S>, budgets: Budgets) -> Self
    where
        S: tower::Service<http::Request<Body>, Response = http::Response<B>>
            + Clone
            + Send
            + Sync
            + 'static,
        S::Future: Send + 'static,
        S::Error: Into<tower::BoxError>,
        B: http_body::Body<Data = bytes::Bytes> + Send + 'static,
        B::Error: Into<tower::BoxError>,
    {
        let config = Config::new(http::Uri::from_static("https://fake.invalid"));
        let options = Options {
            budgets,
            ..Options::default()
        };
        Self::piped(&config, Gate::unrestricted(), options, pipe)
            .expect("a config with no credential builds")
    }

    /// The layers over the connectors, which every path that builds clients
    /// takes.
    fn stack<A, S>(
        config: Config,
        gate: Gate,
        options: Options,
        connections: Connections,
        identity: Arc<Identity>,
        api: A,
        sessions: S,
    ) -> Result<Self, Error>
    where
        A: tower::Service<http::Uri> + Clone + Send + Sync + 'static,
        A::Response: Connection + Read + Write + Unpin + Send,
        A::Future: Send + 'static,
        A::Error: Into<tower::BoxError>,
        S: Connect + Clone + Send + Sync + 'static,
    {
        let counter = Counter::new(options.budgets);
        let window = connection_window(&options.budgets);

        let mut builder = hyper_util::client::legacy::Client::builder(TokioExecutor::new());
        builder
            // hyper-util expires a shared HTTP/2 entry that saw no new
            // request for the idle timeout, even while its streams run, and
            // opens another.
            .pool_idle_timeout(None)
            .http2_initial_stream_window_size(STREAM_WINDOW)
            .http2_initial_connection_window_size(window)
            .timer(TokioTimer::new())
            .http2_keep_alive_interval(PING_INTERVAL)
            .http2_keep_alive_timeout(PING_TIMEOUT)
            .http2_keep_alive_while_idle(true);
        let pooled =
            builder.build::<_, Body>(Tracked::new(api.clone(), connections.clone(), Kind::Api));
        let cluster = Cluster::of(&config);
        let api = Routed::new(
            pooled,
            Tracked::new(api, connections.clone(), Kind::Watch),
            connections.clone(),
            counter.clone(),
            options.budgets.watches,
            cluster.url().to_owned(),
        );

        // Each session upgrades its connection, which leaves the pool, so an
        // idle one would only carry a certificate the plugin has replaced.
        let sessions = hyper_util::client::legacy::Client::builder(TokioExecutor::new())
            .pool_max_idle_per_host(0)
            .build::<_, Body>(sessions);

        let shared = Shared {
            auth: config.auth_layer()?,
            headers: config.extra_headers_layer()?,
            config: config.clone(),
            provider: options.provider.clone(),
            identity,
            api,
            sessions,
            counter: counter.clone(),
            connections: connections.clone(),
        };
        let gate = gate.reaching(cluster.digest());
        let getting = getting(gate.actor());
        let (api, sessions) = shared.clients(&gate, getting);
        Ok(Clients {
            api,
            sessions,
            build: Build::next(),
            cluster,
            counter,
            connections,
            gate,
            getting,
            provider: options.provider,
            reader: OnceLock::new(),
            stack: Arc::new(move |gate, getting| shared.clients(gate, getting)),
        })
    }

    /// What the gate reads of `request`, once who serves the group-version
    /// it dry-runs is read with the UI's clients where nothing kept knows it.
    pub async fn attributes<B>(&self, request: &http::Request<B>) -> Attributes {
        served::attributes(self, request).await
    }

    /// Who serves `group/version`, read with the UI's clients where nothing
    /// kept knows it; none when it cannot be read.
    pub async fn server(&self, group: &str, version: &str) -> Option<Server> {
        served::server(self, group, version).await
    }

    /// The `api` client that reads who serves a group-version for these:
    /// theirs where they are the UI's, else the UI's of the same context
    /// over the same connections and stream counter, built at the first read
    /// that nothing kept answers, whose requests wait for the person to sign
    /// in only where these would.
    fn reader(&self) -> &Client {
        match self.gate.actor() {
            Actor::Ui => &self.api,
            actor => self
                .reader
                .get_or_init(|| (self.stack)(&self.gate.of(Actor::Ui), getting(actor)).0),
        }
    }

    /// Another actor's clients of this context, over its shared connections
    /// and stream counter, of the build and cluster of these.
    pub fn actor(&self, actor: Actor) -> Self {
        self.gated(self.gate.of(actor))
    }

    /// These clients for a plan the person confirmed, which let through the
    /// writes it lists, `writes`, and no other ([`Steward::planned`]).
    pub fn planned(&self, steward: &Steward, writes: &[Attributes]) -> Self {
        self.gated(steward.planned(&self.gate, writes))
    }

    /// These clients for what `stop` holds back: once it says so they send
    /// nothing more, and what has not gone out ends at once ([`Gate::until`]).
    pub fn until(&self, stop: watch::Receiver<bool>) -> Self {
        self.stacked(self.gate.until(stop), self.getting)
    }

    /// These clients, an MCP client's, for a read of Secrets the core makes
    /// for it and masks, which let through that `read` and no other read of
    /// Secrets ([`Steward::masked`]).
    pub fn masked(&self, steward: &Steward, read: &Attributes) -> Self {
        self.gated(steward.masked(&self.gate, read))
    }

    /// These clients for reads in the background, whose requests carry only
    /// the credential the context's provider keeps: they run no plugin,
    /// refresh no token and wait for no sign-in, and a `401` leaves the
    /// credential to the requests that may get another.
    pub fn kept(&self) -> Self {
        self.stacked(self.gate.clone(), Getting::Kept)
    }

    /// Whether these are [`Clients::kept`].
    pub fn are_kept(&self) -> bool {
        self.getting == Getting::Kept
    }

    /// How the context's credential plugin stands, as it changes: what
    /// [`Clients::kept`] takes changes only with it. None where its
    /// credentials come from no plugin.
    pub fn plugin_status(&self) -> Option<watch::Receiver<Status>> {
        self.provider.as_ref()?.plugin_status()
    }

    fn gated(&self, gate: Gate) -> Self {
        let getting = getting(gate.actor());
        self.stacked(gate, getting)
    }

    fn stacked(&self, gate: Gate, getting: Getting) -> Self {
        let (api, sessions) = (self.stack)(&gate, getting);
        Self {
            api,
            sessions,
            build: self.build,
            cluster: self.cluster.clone(),
            counter: self.counter.clone(),
            connections: self.connections.clone(),
            gate,
            getting,
            provider: self.provider.clone(),
            reader: OnceLock::new(),
            stack: Arc::clone(&self.stack),
        }
    }

    /// A session's permit, which it holds for its life, since the upgraded
    /// stream outlives the response that would hold it: waits as queued over
    /// the budget, and tells `waiting`.
    pub async fn admit_session(&self, waiting: Option<&Waiting>) -> Permit {
        let party = party(self.gate.actor());
        self.counter.admit(Class::Session, party, waiting).await
    }

    /// A permit of the class for what refuses over its budget: the proxy's
    /// streams and its upgrades.
    pub fn try_admit(&self, class: Class) -> Option<Permit> {
        self.counter.try_admit(class, party(self.gate.actor()))
    }

    pub fn build(&self) -> Build {
        self.build
    }

    pub fn cluster(&self) -> &Cluster {
        &self.cluster
    }

    /// What decides each of their requests.
    pub fn gate(&self) -> &Gate {
        &self.gate
    }

    /// The context's connection they were built for (`Gate::connection`).
    pub fn connection(&self) -> Option<twigo_policy::Connection> {
        self.gate.connection()
    }

    /// The same clients, said to reach `cluster`, their gate too: for the
    /// tests of what tells clusters apart.
    #[cfg(feature = "test-util")]
    pub fn reaching(&self, cluster: &str) -> Self {
        let cluster = Cluster::named(cluster);
        let clients = self.gated(self.gate.reaching(cluster.digest()));
        Self { cluster, ..clients }
    }

    pub fn usage(&self) -> watch::Receiver<Usage> {
        self.counter.usage()
    }

    pub fn connections(&self) -> &Connections {
        &self.connections
    }
}

/// The config without what kube would get credentials from itself: the
/// exec plugin, which Twigo runs, the auth provider when Twigo gets its
/// credential, and the gcp one's `cmd-path`, refused with the azure one as
/// client-go refuses both since they were removed
/// (`plugin/pkg/client/auth/gcp/gcp_stub.go`, `azure/azure_stub.go`).
fn without_plugins(config: &Config, provided: bool) -> Result<Config, Error> {
    match config
        .auth_info
        .auth_provider
        .as_ref()
        .map(|p| p.name.as_str())
    {
        Some("gcp") => return Err(Error::Gcp),
        Some("azure") => return Err(Error::Azure),
        _ => {}
    }
    let mut config = config.clone();
    config.auth_info.exec = None;
    // client-go reads an empty token or username as none; kube would send
    // `Bearer ` and leave a token file unread.
    let user = &mut config.auth_info;
    if user
        .token
        .as_ref()
        .is_some_and(|token| token.expose_secret().is_empty())
    {
        user.token = None;
    }
    if user.username.as_deref() == Some("") {
        user.username = None;
    }
    // client-go's bearer and basic round trippers wrap the provider's, which
    // passes on a request that carries a header already; kube reads the
    // provider first.
    if provided || token_or_basic(&config.auth_info) {
        config.auth_info.auth_provider = None;
    }
    Ok(config)
}

#[derive(Clone, Copy)]
enum Alpn {
    Both,
    Http1,
}

fn connector(
    config: &Config,
    alpn: Alpn,
    proxy: Option<&Proxy>,
    identity: Option<&Arc<Identity>>,
) -> Result<TimeoutConnector<hyper_rustls::HttpsConnector<Dialer>>, Error> {
    let mut http = dial::http();
    http.enforce_http(false);
    http.set_connect_timeout(config.connect_timeout);
    http.set_keepalive(Some(TCP_KEEPALIVE));
    http.set_keepalive_interval(Some(TCP_KEEPALIVE));
    let mut tls = config.rustls_client_config()?;
    if let Some(identity) = identity {
        identity.provider(tls.crypto_provider());
        tls.client_auth_cert_resolver = Arc::clone(identity) as _;
        // A resumed session keeps the certificate of the handshake it
        // resumes, so a new one from the plugin needs a full handshake.
        tls.resumption = Resumption::disabled();
    }
    let mut https = HttpsConnectorBuilder::new()
        .with_tls_config(tls)
        .https_or_http();
    if let Some(name) = &config.tls_server_name {
        https = https.with_server_name_resolver(FixedServerNameResolver::new(
            ServerName::try_from(name.clone())?,
        ));
    }
    let dialer = Dialer::new(http, proxy, config.connect_timeout)?;
    let https = match alpn {
        Alpn::Both => https.enable_all_versions().wrap_connector(dialer),
        Alpn::Http1 => https.enable_http1().wrap_connector(dialer),
    };
    let mut connector = TimeoutConnector::new(https);
    // Through a proxy the connection is two legs, each given the connect
    // timeout: the dialer's hop to the proxy ends first, so a proxy that does
    // not answer is told as the proxy's, and TLS to the cluster keeps its time.
    connector.set_connect_timeout(config.connect_timeout.map(|timeout| match proxy {
        Some(_) => timeout.saturating_mul(2),
        None => timeout,
    }));
    connector.set_write_timeout(config.write_timeout);
    // No read timeout: it would time the whole multiplexed connection, so a
    // quiet cluster would cut every watch.
    Ok(connector)
}

#[cfg(test)]
mod gate_tests;

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Mutex;

    use bytes::Bytes;
    use http::header::USER_AGENT;
    use http_body_util::Full;
    use kube::config::Kubeconfig;
    use tokio::time::Instant;
    use twigo_env::ShellEnv;
    use twigo_ipc::ErrorCode;

    use super::*;
    use crate::credentials::{Exec, Registry, Timeouts};

    #[tokio::test(start_paused = true)]
    async fn clients_over_a_pipe_say_who_they_are_share_a_connection_and_time_a_request_out() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let service = {
            let seen = Arc::clone(&seen);
            tower::service_fn(move |request: http::Request<Body>| {
                let seen = Arc::clone(&seen);
                async move {
                    let agent = request.headers().get(USER_AGENT).cloned();
                    seen.lock()
                        .unwrap()
                        .push((request.uri().to_string(), agent));
                    if request.uri().path() == "/hangs" {
                        std::future::pending::<()>().await;
                    }
                    Ok::<_, Infallible>(http::Response::new(Full::new(Bytes::from_static(b"{}"))))
                }
            })
        };
        let clients = Clients::over(Pipe::new(service), Budgets::default());
        let get = |path: &str| http::Request::get(path).body(Vec::new()).unwrap();

        assert_eq!(
            clients.api.request_text(get("/version")).await.unwrap(),
            "{}"
        );
        let start = Instant::now();
        let error = tokio::time::timeout(
            Duration::from_secs(600),
            clients.api.request_text(get("/hangs")),
        )
        .await
        .expect("the clients end it")
        .unwrap_err();
        assert_eq!(start.elapsed(), REQUEST_TIMEOUT);
        assert_eq!(
            crate::errors::request(&error).code,
            ErrorCode::ConnectTimeout
        );
        assert_eq!(clients.connections().dialled(), 1);
        let agent =
            http::HeaderValue::from_str(&format!("twigo/{} (ui)", env!("CARGO_PKG_VERSION")))
                .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                ("/version".to_owned(), Some(agent.clone())),
                ("/hangs".to_owned(), Some(agent))
            ]
        );
    }

    #[tokio::test]
    async fn every_actor_s_clients_of_a_context_send_the_token_its_clients_read_from_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("token");
        std::fs::write(&file, "first").unwrap();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let service = {
            let sent = Arc::clone(&sent);
            tower::service_fn(move |request: http::Request<Body>| {
                let authorization = request.headers().get(http::header::AUTHORIZATION).cloned();
                sent.lock().unwrap().push(authorization);
                async {
                    Ok::<_, Infallible>(http::Response::new(Full::new(Bytes::from_static(b"{}"))))
                }
            })
        };
        let mut config = Config::new(http::Uri::from_static("https://fake.invalid"));
        config.auth_info.token_file = Some(file.display().to_string());
        let ui = Clients::piped(
            &config,
            Gate::unrestricted(),
            Options::default(),
            Pipe::new(service),
        )
        .unwrap();
        std::fs::write(&file, "second").unwrap();
        let rewritten = ui.actor(Actor::Terminal);
        std::fs::remove_file(&file).unwrap();
        let removed = ui.actor(Actor::Terminal);

        for clients in [&ui, &rewritten, &removed] {
            let request = http::Request::get("/version").body(Vec::new()).unwrap();
            clients.api.request_text(request).await.unwrap();
        }
        let first = http::HeaderValue::from_static("Bearer first");
        assert_eq!(*sent.lock().unwrap(), vec![Some(first); 3]);
    }

    #[tokio::test]
    async fn a_client_certificate_a_plugin_returns_is_loaded_over_a_pipe_as_over_a_socket() {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["twigo".to_owned()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let credential = serde_json::json!({
            "apiVersion": "client.authentication.k8s.io/v1",
            "kind": "ExecCredential",
            "status": {"clientCertificateData": cert.pem(), "clientKeyData": key.serialize_pem()},
        });
        let dir = tempfile::tempdir().unwrap();
        let plugin = dir.path().join("plugin");
        std::fs::write(&plugin, format!("#!/bin/sh\nprintf '%s' '{credential}'\n")).unwrap();
        std::fs::set_permissions(&plugin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let kubeconfig = Kubeconfig::from_yaml(&format!(
            "
users:
- name: u
  user:
    exec:
      apiVersion: client.authentication.k8s.io/v1
      interactiveMode: Never
      command: '{}'
",
            plugin.display()
        ))
        .unwrap();
        let user = kubeconfig.auth_infos[0].auth_info.as_ref().unwrap();
        let exec = Exec::of("u", user, &Default::default()).unwrap().unwrap();
        let env: ShellEnv = std::env::vars_os().collect();
        let plugin = exec.resolve(&env).unwrap();
        let registry = Registry::new(
            watch::channel(Some(Arc::new(env))).1,
            watch::channel(Some(Arc::new(crate::kuberc::Policy::AllowAll))).1,
            watch::channel(true).1,
            Timeouts::default(),
        );
        let service = tower::service_fn(|_: http::Request<Body>| async {
            Ok::<_, Infallible>(http::Response::new(Full::new(Bytes::from_static(b"{}"))))
        });
        let clients = Clients::piped(
            &Config::new(http::Uri::from_static("https://fake.invalid")),
            Gate::unrestricted(),
            Options {
                provider: Some(Provider::Exec(registry.source(plugin))),
                ..Options::default()
            },
            Pipe::new(service),
        )
        .unwrap();

        let request = http::Request::get("/version").body(Vec::new()).unwrap();
        assert_eq!(clients.api.request_text(request).await.unwrap(), "{}");
    }

    #[test]
    fn the_window_of_each_connection_covers_every_stream_it_may_carry() {
        const MIB: u32 = 1024 * 1024;
        let budgets = Budgets::default();
        assert_eq!(connection_window(&budgets), 152 * MIB);
        assert_eq!(watches::window(budgets.watches), 2000 * MIB);
        let raised = Budgets {
            logs: 100,
            sessions: 1,
            ..Budgets::default()
        };
        assert_eq!(connection_window(&raised), 288 * MIB);
        let enormous = Budgets {
            watches: 2000,
            logs: 2000,
            ..Budgets::default()
        };
        assert_eq!(connection_window(&enormous), i32::MAX as u32);
        assert_eq!(watches::window(enormous.watches), 1023 * 2 * MIB);
    }

    #[test]
    fn a_cluster_is_its_url_and_what_it_is_trusted_with() {
        let with = |certificates: Option<Vec<Vec<u8>>>, any: bool| {
            let mut config = Config::new(http::Uri::from_static("https://192.168.49.2:8443"));
            config.root_cert = certificates;
            config.accept_invalid_certs = any;
            Cluster::of(&config)
        };
        let first = with(Some(vec![b"ca-1".to_vec()]), false);
        assert!(
            first
                .as_str()
                .starts_with("https://192.168.49.2:8443/ trusting "),
            "{first:?}"
        );
        assert_eq!(first, with(Some(vec![b"ca-1".to_vec()]), false));
        assert_ne!(first, with(Some(vec![b"ca-2".to_vec()]), false));
        assert_ne!(
            with(Some(vec![b"ab".to_vec(), b"c".to_vec()]), false),
            with(Some(vec![b"a".to_vec(), b"bc".to_vec()]), false)
        );
        assert!(
            with(None, false)
                .as_str()
                .ends_with("trusting the system's roots")
        );
        let mut named = Config::new(http::Uri::from_static("https://192.168.49.2:8443"));
        named.tls_server_name = Some("b.example".to_owned());
        assert_eq!(
            Cluster::of(&named).as_str(),
            "https://192.168.49.2:8443/ as b.example trusting the system's roots"
        );
        assert!(
            with(Some(vec![b"ca-1".to_vec()]), true)
                .as_str()
                .ends_with("trusting any certificate")
        );
        for cluster in [first, Cluster::of(&named)] {
            assert_eq!(cluster.url(), "https://192.168.49.2:8443/");
        }
    }

    #[tokio::test]
    async fn clients_built_from_one_config_are_builds_of_their_own() {
        let pipe = || {
            Pipe::new(tower::service_fn(|_| async {
                Ok::<_, Infallible>(http::Response::new(Full::new(Bytes::new())))
            }))
        };
        let first = Clients::over(pipe(), Budgets::default());
        let second = Clients::over(pipe(), Budgets::default());
        assert_eq!(first.cluster(), second.cluster());
        assert_ne!(first.build(), second.build());
    }
}
