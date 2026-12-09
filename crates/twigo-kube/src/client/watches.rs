//! The watch connections of a context (ARCHITECTURE 3.2): connections of
//! Twigo's own, dialled through the api client's connector, each carrying as
//! many watches as its server allows over HTTP/2, less one stream kept for
//! the probe of a quiet watch, and one watch over HTTP/1.1. Another is dialled
//! once every open one is full, one dial at a time.
//!
//! hyper-util's pool would hide what a connection's server allows. A watch
//! connection learns it from the server's first SETTINGS: it opens no stream
//! before them, so the first watch's stream waits for them, and the task that
//! drives the connection, which h2 wakes when that stream opens, reads it.

use std::collections::HashMap;
use std::fmt;
use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http::header::HOST;
use http::uri::{PathAndQuery, Scheme};
use http::{HeaderValue, Request, Response, Uri};
use http_body::{Body as HttpBody, Frame, SizeHint};
use hyper::body::Incoming;
use hyper::client::conn::{http1, http2};
use hyper::rt::{Read, Write};
use hyper_util::client::legacy::connect::Connection;
use hyper_util::rt::{TokioExecutor, TokioTimer};
use kube::client::Body;
use tokio::sync::{Notify, watch};
use tokio::time::Instant;
use tower::{BoxError, Service, ServiceExt};

use super::connections::{Connections, Tracked};
use super::counter::Counter;
use super::{MAX_WINDOW, PING_INTERVAL, PING_TIMEOUT, STREAM_WINDOW};
use crate::errors::{find, innermost};

/// The most watch connections a context keeps in use (D2), and so over
/// HTTP/1.1 the most watches.
pub(super) const CONNECTIONS: usize = 24;

/// The most streams whose windows one connection's window covers.
const MOST_STREAMS: usize = (MAX_WINDOW / STREAM_WINDOW) as usize;

/// How long a failed dial, or a connection whose own error failed a watch
/// before it answered one, is the answer of every watch that would dial:
/// the upstreams' shortest backoff.
const REDIAL: Duration = Duration::from_millis(500);

/// The window of a watch connection, set before its server tells how many
/// streams it allows: one for every stream it may carry.
pub(super) fn window(bound: usize) -> u32 {
    bound.min(MOST_STREAMS) as u32 * STREAM_WINDOW
}

/// The watches an HTTP/2 connection takes: what its server allows, but a
/// stream kept for the probe.
fn room(limit: usize) -> usize {
    limit.min(MOST_STREAMS).saturating_sub(1).max(1)
}

/// A request's extension: a watch the counter admitted for the watch
/// connections.
#[derive(Debug, Clone, Copy)]
pub(super) struct ForWatches;

/// Whether a request goes over a watch connection, which the api client's
/// layers leave alone.
pub(super) fn watched<B>(request: &Request<B>) -> bool {
    let extensions = request.extensions();
    extensions.get::<ForWatches>().is_some()
        || extensions
            .get::<WatchConnection>()
            .is_some_and(|connection| connection.0.h2)
}

/// A watch's response's extension: the connection it came over, which says
/// when it is retired, carries the probe of its quiet watches over HTTP/2,
/// and is retired when a probe gets no answer (ARCHITECTURE 3.2). It keeps
/// the connection's stream counted until the response and every copy of it
/// are dropped.
#[derive(Clone)]
pub struct WatchConnection(Arc<Held>);

impl WatchConnection {
    /// Waits until the connection is retired; forever once it closed, since
    /// its watches then end with it.
    pub async fn retired(&self) {
        let mut retired = self.0.retired.clone();
        if retired.wait_for(|retired| *retired).await.is_err() {
            std::future::pending::<()>().await;
        }
    }

    /// Retires this connection and no other over HTTP/2. Over HTTP/1.1,
    /// where its probe went over the api client, retires every connection of
    /// the context, unless a retirement came since its watch was sent.
    pub fn retire(&self) {
        let connections = &self.0.pool.connections;
        if self.0.h2 {
            connections.retire_watch(self.0.id);
        } else {
            connections.retire_after(self.0.seen);
        }
    }
}

/// A stream counted on a connection until dropped.
struct Held {
    pool: Arc<Pool>,
    id: u64,
    retired: watch::Receiver<bool>,
    h2: bool,
    /// The context's retirements when it was sent, a value of
    /// [`Connections::retired`].
    seen: u64,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.pool.release(self.id);
    }
}

/// A response's body, which holds the stream it came over until it ends or
/// is dropped.
pub struct Carried {
    body: Incoming,
    held: Option<Arc<Held>>,
}

impl HttpBody for Carried {
    type Data = Bytes;
    type Error = hyper::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, hyper::Error>>> {
        let polled = Pin::new(&mut self.body).poll_frame(cx);
        if matches!(polled, Poll::Ready(None | Some(Err(_)))) {
            self.held.take();
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

/// The innermost service of the api client: a watch goes over the watch
/// connections, a probe over its watch's, the rest over hyper-util's pool.
#[derive(Clone)]
pub(super) struct Routed<A> {
    api: hyper_util::client::legacy::Client<Tracked<A>, Body>,
    pool: Arc<Pool>,
    tracked: Tracked<A>,
}

impl<A> Routed<A> {
    pub(super) fn new(
        api: hyper_util::client::legacy::Client<Tracked<A>, Body>,
        tracked: Tracked<A>,
        connections: Connections,
        counter: Counter,
        bound: usize,
        url: String,
    ) -> Self {
        let pool = Arc::new(Pool {
            connections,
            counter,
            window: window(bound),
            url,
            lines: Mutex::default(),
            changed: Notify::new(),
            dialling: tokio::sync::Mutex::new(()),
        });
        Self { api, pool, tracked }
    }
}

impl<A> Service<Request<Body>> for Routed<A>
where
    A: Service<Uri> + Clone + Send + Sync + 'static,
    A::Response: Connection + Read + Write + Unpin + Send + 'static,
    A::Future: Send + 'static,
    A::Error: Into<BoxError>,
{
    type Response = Response<Carried>;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<Response<Carried>, BoxError>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        // hyper-util's client is always ready, and the pool waits per watch.
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: Request<Body>) -> Self::Future {
        if request.extensions().get::<ForWatches>().is_some() {
            let pool = Arc::clone(&self.pool);
            let tracked = self.tracked.clone();
            return Box::pin(async move { pool.watch(tracked, request).await });
        }
        if let Some(connection) = request.extensions().get::<WatchConnection>()
            && connection.0.h2
        {
            let held = Arc::clone(&connection.0);
            return Box::pin(async move { held.pool.probe(held.id, request).await });
        }
        let api = self.api.clone();
        Box::pin(async move {
            let response = api.oneshot(request).await?;
            Ok(response.map(|body| Carried { body, held: None }))
        })
    }
}

/// The watch connections of a context, shared by every actor's clients.
struct Pool {
    connections: Connections,
    counter: Counter,
    window: u32,
    /// The cluster's URL, for the log.
    url: String,
    lines: Mutex<Lines>,
    /// A connection opened, read its server's limit, freed a stream, or
    /// went out of use.
    changed: Notify,
    dialling: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Lines {
    open: HashMap<u64, Line>,
    /// The watches each connection takes, by the latest limit read.
    room: Option<usize>,
    /// The latest connection opened speaks HTTP/1.1.
    http1: bool,
    failed: Option<Failed>,
}

/// A dial that failed, or a connection whose own error failed a watch, or
/// that handed one back unsent, or that ended after a watch's reset, before
/// it answered any.
struct Failed {
    at: Instant,
    cause: Arc<BoxError>,
    /// The connection, whose answer to a later watch ends the window.
    by: Option<u64>,
}

struct Line {
    sender: Sender,
    streams: usize,
    retired: watch::Receiver<bool>,
    /// Its connection closed, or a request found it closed: hyper hands back
    /// unsent what a GOAWAY left it.
    ended: bool,
    /// A watch sent on it was answered, or, before any was, failed with the
    /// connection's error or came back unsent, or the connection ended with
    /// a watch reset, which made it a failed dial; the watches' own tasks
    /// record it, and the end where a reset came first.
    decided: bool,
    /// A watch sent on it was reset, which makes it a failed dial if it
    /// ends before it answers.
    reset: bool,
}

enum Sender {
    /// `limit` is the server's, once its SETTINGS came.
    H2 {
        send: http2::SendRequest<Body>,
        limit: Option<usize>,
    },
    /// Taken by its one watch.
    H1(Option<http1::SendRequest<Body>>),
}

enum Taken {
    H2(http2::SendRequest<Body>),
    H1(http1::SendRequest<Body>),
}

impl Line {
    fn usable(&self) -> bool {
        !self.ended && !*self.retired.borrow()
    }

    /// It ended before it answered, and a watch it carries has yet to say
    /// what came back, which decides whether a dial now is a failed dial;
    /// with its connection closed, that comes at once.
    fn undecided(&self) -> bool {
        self.ended && !self.decided && self.streams > 0
    }

    /// The watches it takes besides those it carries: until its server's
    /// limit is read, only its first.
    fn free(&self) -> usize {
        match &self.sender {
            Sender::H2 {
                limit: Some(limit), ..
            } => room(*limit).saturating_sub(self.streams),
            Sender::H2 { limit: None, .. } => usize::from(self.streams == 0),
            Sender::H1(send) => usize::from(send.is_some()),
        }
    }

    fn take(&mut self) -> Taken {
        self.streams += 1;
        match &mut self.sender {
            Sender::H2 { send, .. } => Taken::H2(send.clone()),
            Sender::H1(send) => Taken::H1(send.take().expect("a free HTTP/1.1 connection")),
        }
    }
}

enum Choice {
    On(u64),
    Wait,
    Dial,
}

impl Lines {
    /// The usable connection with the most streams that has room for one
    /// more, so that the others empty and close; else a wait for one whose
    /// server's limit is still unread, for an undecided one, or for a stream
    /// of the most there may be, else a dial.
    fn choose(&self) -> Choice {
        let usable = || self.open.iter().filter(|(_, line)| line.usable());
        if let Some((id, _)) = usable()
            .filter(|(_, line)| line.free() > 0)
            .max_by_key(|(_, line)| line.streams)
        {
            return Choice::On(*id);
        }
        let unread =
            usable().any(|(_, line)| matches!(line.sender, Sender::H2 { limit: None, .. }));
        if unread || self.open.values().any(Line::undecided) || usable().count() >= CONNECTIONS {
            Choice::Wait
        } else {
            Choice::Dial
        }
    }

    /// Closes a connection that carries nothing and is out of use, or is
    /// one of several usable ones: the last usable HTTP/2 one stays for the
    /// next watch.
    fn settle(&mut self, id: u64) {
        let Some(line) = self.open.get(&id) else {
            return;
        };
        if line.streams > 0 {
            return;
        }
        let stays = |line: &Line| line.usable() && matches!(line.sender, Sender::H2 { .. });
        let last = stays(line)
            && !self
                .open
                .iter()
                .any(|(other, line)| *other != id && stays(line));
        if !last {
            self.open.remove(&id);
        }
    }

    /// Connection `id`, unless decided, was a failed dial, for `cause`.
    fn fail(&mut self, id: u64, cause: impl FnOnce() -> BoxError) {
        if let Some(line) = self.open.get_mut(&id)
            && !line.decided
        {
            line.decided = true;
            self.failed = Some(Failed {
                at: Instant::now(),
                cause: Arc::new(cause()),
                by: Some(id),
            });
        }
    }
}

/// What a request sent on a connection came back as.
enum Sent {
    Answered(Response<Incoming>),
    /// It never left: the connection had closed.
    Unsent(Request<Body>, hyper::Error),
    Failed(hyper::Error),
}

impl Taken {
    async fn send(self, mut request: Request<Body>) -> Sent {
        let sent = match self {
            Taken::H2(mut send) => send.try_send_request(request).await,
            Taken::H1(mut send) => {
                if let Err(error) = send.ready().await {
                    return Sent::Unsent(request, error);
                }
                origin_form(&mut request);
                send.try_send_request(request).await
            }
        };
        match sent {
            Ok(response) => Sent::Answered(response),
            Err(mut error) => match error.take_message() {
                Some(request) => Sent::Unsent(request, error.into_error()),
                None => Sent::Failed(error.into_error()),
            },
        }
    }
}

/// A stream's reset, by its server or by h2 on an answer it cannot read,
/// which alone says nothing of its connection.
fn reset(error: &hyper::Error) -> bool {
    find::<h2::Error>(error).is_some_and(h2::Error::is_reset)
}

/// What hyper-util makes of a request to an HTTP/1.1 connection that is no
/// proxy's: its path and a `Host` of the URI's host and any port other than
/// the scheme's.
fn origin_form(request: &mut Request<Body>) {
    let uri = request.uri().clone();
    if let Some(host) = uri.host() {
        let host = match uri.port_u16() {
            Some(port) if Some(port) != default_port(uri.scheme()) => format!("{host}:{port}"),
            _ => host.to_owned(),
        };
        if let Ok(host) = HeaderValue::from_str(&host) {
            request.headers_mut().entry(HOST).or_insert(host);
        }
    }
    let path = uri
        .path_and_query()
        .cloned()
        .unwrap_or_else(|| PathAndQuery::from_static("/"));
    *request.uri_mut() = Uri::from(path);
}

fn default_port(scheme: Option<&Scheme>) -> Option<u16> {
    match scheme {
        Some(scheme) if *scheme == Scheme::HTTPS => Some(443),
        Some(scheme) if *scheme == Scheme::HTTP => Some(80),
        _ => None,
    }
}

/// A dial that failed, for every watch that waited on it.
#[derive(Debug)]
struct DialFailed(Arc<BoxError>);

impl fmt::Display for DialFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("could not open a watch connection")
    }
}

impl std::error::Error for DialFailed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&**self.0)
    }
}

impl Pool {
    async fn watch<A>(
        self: Arc<Self>,
        tracked: Tracked<A>,
        mut request: Request<Body>,
    ) -> Result<Response<Carried>, BoxError>
    where
        A: Service<Uri> + Clone + Send + Sync + 'static,
        A::Response: Connection + Read + Write + Unpin + Send + 'static,
        A::Future: Send + 'static,
        A::Error: Into<BoxError>,
    {
        loop {
            let mut changed = pin!(self.changed.notified());
            changed.as_mut().enable();
            let placed = {
                let mut lines = self.lines();
                match lines.choose() {
                    Choice::On(id) => {
                        let line = lines.open.get_mut(&id).expect("a chosen connection");
                        let taken = line.take();
                        let held = Held {
                            pool: Arc::clone(&self),
                            id,
                            retired: line.retired.clone(),
                            h2: matches!(taken, Taken::H2(_)),
                            seen: *self.connections.retired().borrow(),
                        };
                        Ok((held, taken))
                    }
                    Choice::Wait => Err(false),
                    Choice::Dial => Err(true),
                }
            };
            let (held, taken) = match placed {
                Ok(placed) => placed,
                Err(false) => {
                    changed.await;
                    continue;
                }
                Err(true) => {
                    self.dial(&tracked, request.uri()).await?;
                    continue;
                }
            };
            let id = held.id;
            match taken.send(request).await {
                Sent::Answered(response) => {
                    self.answered(id);
                    let held = Arc::new(held);
                    let (mut parts, body) = response.into_parts();
                    parts.extensions.insert(WatchConnection(Arc::clone(&held)));
                    let held = Some(held);
                    return Ok(Response::from_parts(parts, Carried { body, held }));
                }
                Sent::Unsent(unsent, error) => {
                    self.failed(id, true, || error.into());
                    request = unsent;
                }
                Sent::Failed(error) => {
                    if reset(&error) {
                        self.stream_reset(id, || innermost(&error).into());
                    } else {
                        self.failed(id, false, || innermost(&error).into());
                    }
                    return Err(error.into());
                }
            }
        }
    }

    /// A probe over the connection of a quiet watch, on the stream kept for
    /// it, or the one its watch left.
    async fn probe(
        self: &Arc<Self>,
        id: u64,
        request: Request<Body>,
    ) -> Result<Response<Carried>, BoxError> {
        let send = match &self.lines().open.get(&id).map(|line| &line.sender) {
            Some(Sender::H2 { send, .. }) => send.clone(),
            _ => return Err("the watch connection is closed".into()),
        };
        match Taken::H2(send).send(request).await {
            Sent::Answered(response) => Ok(response.map(|body| Carried { body, held: None })),
            Sent::Unsent(..) => Err("the watch connection is closed".into()),
            Sent::Failed(error) => Err(error.into()),
        }
    }

    /// Dials a connection, unless another dial made one meanwhile; a dial
    /// that failed within [`REDIAL`] answers for this one.
    async fn dial<A>(self: &Arc<Self>, tracked: &Tracked<A>, uri: &Uri) -> Result<(), BoxError>
    where
        A: Service<Uri> + Clone + Send + Sync + 'static,
        A::Response: Connection + Read + Write + Unpin + Send + 'static,
        A::Future: Send + 'static,
        A::Error: Into<BoxError>,
    {
        let _dialling = self.dialling.lock().await;
        {
            let lines = self.lines();
            if !matches!(lines.choose(), Choice::Dial) {
                return Ok(());
            }
            if let Some(failed) = &lines.failed
                && failed.at.elapsed() < REDIAL
            {
                return Err(DialFailed(Arc::clone(&failed.cause)).into());
            }
        }
        match self.open(tracked.clone(), uri).await {
            Ok(()) => Ok(()),
            Err(error) => {
                let cause = Arc::new(error);
                self.lines().failed = Some(Failed {
                    at: Instant::now(),
                    cause: Arc::clone(&cause),
                    by: None,
                });
                Err(DialFailed(cause).into())
            }
        }
    }

    async fn open<A>(self: &Arc<Self>, mut tracked: Tracked<A>, uri: &Uri) -> Result<(), BoxError>
    where
        A: Service<Uri> + Clone + Send + Sync + 'static,
        A::Response: Connection + Read + Write + Unpin + Send + 'static,
        A::Future: Send + 'static,
        A::Error: Into<BoxError>,
    {
        let mut destination = Uri::builder();
        if let Some(scheme) = uri.scheme() {
            destination = destination.scheme(scheme.clone());
        }
        if let Some(authority) = uri.authority() {
            destination = destination.authority(authority.clone());
        }
        let destination = destination.path_and_query("/").build()?;
        let io = tracked.ready().await?.call(destination).await?;
        let id = io.id();
        let retired = io.retired().expect("a watch connection is followed");
        let pool = Arc::downgrade(self);
        if io.connected().is_negotiated_h2() {
            let (send, connection) = http2::Builder::new(TokioExecutor::new())
                .timer(TokioTimer::new())
                .initial_max_send_streams(0)
                .initial_stream_window_size(STREAM_WINDOW)
                .initial_connection_window_size(self.window)
                .keep_alive_interval(PING_INTERVAL)
                .keep_alive_timeout(PING_TIMEOUT)
                .keep_alive_while_idle(true)
                .handshake::<_, Body>(io)
                .await?;
            self.opened(id, Sender::H2 { send, limit: None }, retired.clone());
            drive(pool, id, connection, retired, |connection| {
                connection.current_max_send_streams()
            });
        } else {
            let (send, connection) = http1::Builder::new().handshake::<_, Body>(io).await?;
            self.opened(id, Sender::H1(Some(send)), retired.clone());
            tracing::trace!(url = self.url, "opened a watch connection over HTTP/1.1");
            drive(pool, id, connection, retired, |_| 0);
        }
        Ok(())
    }

    fn opened(&self, id: u64, sender: Sender, retired: watch::Receiver<bool>) {
        let mut lines = self.lines();
        let http1 = matches!(sender, Sender::H1(_));
        if http1 && !lines.http1 {
            tracing::info!(
                url = self.url,
                "watch connections turned to HTTP/1.1, one watch each"
            );
        }
        lines.http1 = http1;
        if http1 && lines.room != Some(1) {
            lines.room = Some(1);
            self.counter.room(1);
        }
        let line = Line {
            sender,
            streams: 0,
            retired,
            ended: false,
            decided: false,
            reset: false,
        };
        lines.open.insert(id, line);
        self.counter.watch_connections(lines.open.len());
        drop(lines);
        self.changed.notify_waiters();
    }

    /// The server of an HTTP/2 connection allows `limit` streams.
    fn read(&self, id: u64, limit: usize) {
        let mut lines = self.lines();
        let Some(Line {
            sender: Sender::H2 { limit: read, .. },
            ..
        }) = lines.open.get_mut(&id)
        else {
            return;
        };
        let first = read.replace(limit).is_none();
        let room = room(limit);
        let url = &self.url;
        match (first, limit) {
            (true, usize::MAX) => {
                tracing::info!(
                    url,
                    room,
                    "opened a watch connection over HTTP/2, whose server allows any number of streams"
                );
            }
            (true, _) => {
                tracing::info!(url, limit, room, "opened a watch connection over HTTP/2");
            }
            (false, _) => {
                tracing::info!(
                    url,
                    limit,
                    room,
                    "a watch connection's server changed how many streams it allows"
                );
            }
        }
        if lines.room != Some(room) {
            lines.room = Some(room);
            self.counter.room(room);
        }
        drop(lines);
        self.changed.notify_waiters();
    }

    fn release(&self, id: u64) {
        let mut lines = self.lines();
        if let Some(line) = lines.open.get_mut(&id) {
            line.streams -= 1;
        }
        self.settled(lines, id);
    }

    /// A watch on connection `id` was answered: a window that connection
    /// opened ends, and if it has ended, those that wait for it to be
    /// decided look again.
    fn answered(&self, id: u64) {
        let mut lines = self.lines();
        let mut ended = false;
        if let Some(line) = lines.open.get_mut(&id) {
            line.decided = true;
            ended = line.ended;
        }
        if lines
            .failed
            .as_ref()
            .is_some_and(|failed| failed.by == Some(id))
        {
            lines.failed = None;
        }
        drop(lines);
        if ended {
            self.changed.notify_waiters();
        }
    }

    /// A watch on connection `id` failed with the connection's error, or
    /// came back `unsent`, which says the connection ended. Before it has
    /// answered a watch that is a failed dial, for `cause`, unless it
    /// already was one.
    fn failed(&self, id: u64, unsent: bool, cause: impl FnOnce() -> BoxError) {
        let mut lines = self.lines();
        if let Some(line) = lines.open.get_mut(&id) {
            line.ended |= unsent;
        }
        lines.fail(id, cause);
        self.settled(lines, id);
    }

    /// A watch on connection `id` was reset. If the connection has ended
    /// before it answered a watch, that is a failed dial, for `cause`.
    fn stream_reset(&self, id: u64, cause: impl FnOnce() -> BoxError) {
        let mut lines = self.lines();
        if let Some(line) = lines.open.get_mut(&id) {
            line.reset = true;
            if line.ended {
                lines.fail(id, cause);
            }
        }
        self.settled(lines, id);
    }

    /// A connection closed. If a watch on it was reset before it answered
    /// one, that is a failed dial.
    fn ended(&self, id: u64) {
        let mut lines = self.lines();
        if let Some(line) = lines.open.get_mut(&id) {
            line.ended = true;
            if line.reset {
                lines.fail(id, || {
                    "the server reset a watch's stream and ended the connection".into()
                });
            }
        }
        self.settled(lines, id);
    }

    fn settled(&self, mut lines: std::sync::MutexGuard<'_, Lines>, id: u64) {
        lines.settle(id);
        self.counter.watch_connections(lines.open.len());
        drop(lines);
        self.changed.notify_waiters();
    }

    fn lines(&self) -> std::sync::MutexGuard<'_, Lines> {
        self.lines.lock().expect("watch connections lock")
    }
}

/// Drives a connection until it closes, reading after each poll how many
/// streams its server allows, and settles it once retired or closed.
fn drive<C>(
    pool: Weak<Pool>,
    id: u64,
    connection: C,
    mut retired: watch::Receiver<bool>,
    limit: impl Fn(&C) -> usize + Send + Sync + 'static,
) where
    C: Future<Output = hyper::Result<()>> + Send + 'static,
{
    #[expect(
        clippy::disallowed_methods,
        reason = "left to tokio (ARCHITECTURE 2.1): nothing joins this connection's dispatch; a panic drops it alone, while hyper's own tasks carry the watches open on it until they end, fail the one waiting there for a stream, and hand back unsent the next sent on it, which goes on another; the log shows the panic"
    )]
    tokio::spawn(async move {
        let mut connection = pin!(connection);
        let mut read = 0;
        let mut driven = pin!(poll_fn(|cx| {
            let polled = connection.as_mut().poll(cx);
            let now = limit(connection.as_ref().get_ref());
            if now != read {
                read = now;
                if let Some(pool) = pool.upgrade() {
                    pool.read(id, now);
                }
            }
            polled.map(drop)
        }));
        let retired = async { retired.wait_for(|retired| *retired).await.is_ok() };
        tokio::select! {
            () = &mut driven => {}
            retired = retired => {
                if retired && let Some(pool) = pool.upgrade() {
                    pool.settled(pool.lines(), id);
                }
                driven.await;
            }
        }
        if let Some(pool) = pool.upgrade() {
            pool.ended(id);
        }
    });
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use futures::future::join_all;
    use http::StatusCode;
    use http::header::CONNECTION;
    use http_body_util::{Either, Full, StreamBody};

    use super::*;
    use crate::client::{Budgets, Clients, Ending, Pipe, Slots, Usage};

    type Answer =
        Either<StreamBody<futures::stream::Pending<Result<Frame<Bytes>, Infallible>>>, Full<Bytes>>;

    /// Keeps every watch open, and answers anything else with `{}`.
    fn server() -> impl Service<
        Request<Body>,
        Response = Response<Answer>,
        Error = Infallible,
        Future: Send + 'static,
    > + Clone
    + Send
    + Sync
    + 'static {
        tower::service_fn(|request: Request<Body>| async move {
            let watch = request
                .uri()
                .query()
                .is_some_and(|query| query.contains("watch=true"));
            let body = if watch {
                Either::Left(StreamBody::new(futures::stream::pending()))
            } else {
                Either::Right(Full::new(Bytes::from_static(b"{}")))
            };
            Ok(Response::new(body))
        })
    }

    async fn watch(clients: &Clients) -> Result<Response<Body>, kube::Error> {
        let request = Request::get("/api/v1/configmaps?watch=true")
            .body(Body::from(Vec::new()))
            .unwrap();
        clients.api.send(request).await
    }

    async fn watches(clients: &Clients, count: usize) -> Vec<Response<Body>> {
        join_all((0..count).map(|_| watch(clients)))
            .await
            .into_iter()
            .map(Result::unwrap)
            .collect()
    }

    fn usage(clients: &Clients) -> Usage {
        *clients.counter.usage().borrow()
    }

    async fn until(clients: &Clients, what: &str, done: impl Fn(&Usage) -> bool) {
        let mut usage = clients.counter.usage();
        let reached = tokio::time::timeout(Duration::from_secs(5), usage.wait_for(done)).await;
        assert!(
            reached.is_ok(),
            "{what}: {:?}",
            clients.counter.usage().borrow()
        );
    }

    fn on(watch: &Response<Body>) -> u64 {
        watch.extensions().get::<WatchConnection>().unwrap().0.id
    }

    async fn on_two(clients: &Clients) -> (Vec<Response<Body>>, Vec<Response<Body>>) {
        let held = watches(clients, 15).await;
        let first = on(&held[0]);
        let (full, other): (Vec<_>, Vec<_>) =
            held.into_iter().partition(|watch| on(watch) == first);
        let (full, other) = if full.len() == 9 {
            (full, other)
        } else {
            (other, full)
        };
        assert_eq!((full.len(), other.len()), (9, 6));
        (full, other)
    }

    #[tokio::test]
    async fn a_watch_goes_on_the_fullest_connection_with_room() {
        let clients = Clients::over(Pipe::new(server()).streams(10), Budgets::default());
        let (mut full, other) = on_two(&clients).await;
        full.truncate(4);
        let next = watch(&clients).await.unwrap();
        assert_eq!(on(&next), on(&other[0]), "6 there, 4 on the other");
    }

    #[tokio::test]
    async fn an_empty_connection_closes_but_the_last_usable_one_stays() {
        let clients = Clients::over(Pipe::new(server()).streams(10), Budgets::default());
        let (full, other) = on_two(&clients).await;
        assert_eq!(usage(&clients).watch_connections, 2);
        drop(other);
        assert_eq!(usage(&clients).watch_connections, 1, "the empty one closes");
        drop(full);
        assert_eq!(usage(&clients).watch_connections, 1, "the last one stays");
        let _next = watch(&clients).await.unwrap();
        assert_eq!(clients.connections().dialled(), 2, "and takes the next");
    }

    #[tokio::test]
    async fn a_connection_takes_what_its_server_advertises() {
        for (pipe, connections, room) in [
            (Pipe::new(server()).streams(500), 1, 499),
            (Pipe::new(server()), 2, 199),
        ] {
            let clients = Clients::over(pipe, Budgets::default());
            let _watches = watches(&clients, 300).await;
            let usage = usage(&clients);
            assert_eq!(usage.watches.held, 300);
            assert_eq!((usage.watch_connections, usage.room), (connections, room));
        }
    }

    #[tokio::test]
    async fn a_full_connection_keeps_a_stream_for_its_probe() {
        let clients = Clients::over(Pipe::new(server()).streams(10), Budgets::default());
        let mut watches = vec![watch(&clients).await.unwrap()];
        let room = usage(&clients).room;
        watches.extend(self::watches(&clients, room - 1).await);
        assert_eq!(usage(&clients).watch_connections, 1, "{room} fill one");
        let connection = watches[0]
            .extensions()
            .get::<WatchConnection>()
            .unwrap()
            .clone();
        let mut probe = Request::get("/version").body(Vec::new()).unwrap();
        probe.extensions_mut().insert(connection);
        let answer = tokio::time::timeout(Duration::from_secs(1), clients.api.request_text(probe))
            .await
            .expect("the probe takes the stream kept for it")
            .unwrap();
        assert_eq!(answer, "{}");
        assert_eq!(
            clients.connections().dialled(),
            1,
            "it went over the watches'"
        );
    }

    #[tokio::test]
    async fn over_http1_watches_take_a_connection_each_up_to_24() {
        let clients = Clients::over(Pipe::new(server()).http1(), Budgets::default());
        let _watches = watches(&clients, 24).await;
        let queued = tokio::spawn({
            let clients = clients.clone();
            async move { watch(&clients).await }
        });
        until(&clients, "the 25th waits", |usage| {
            usage.watches.queued == 1
        })
        .await;
        let usage = usage(&clients);
        assert_eq!(
            usage.watches,
            Slots {
                held: 24,
                queued: 1
            }
        );
        assert_eq!((usage.watch_connections, usage.room), (24, 1));
        assert_eq!(clients.connections().dialled(), 24);
        queued.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn watches_waiting_on_a_failed_dial_fail_together() {
        let dials = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&dials);
        let pipe =
            Pipe::new(server()).dialling(move || match counted.fetch_add(1, Ordering::SeqCst) {
                0 => Err("refused".into()),
                _ => Ok(()),
            });
        let clients = Clients::over(pipe, Budgets::default());
        let failed = join_all((0..5).map(|_| watch(&clients))).await;
        assert!(
            failed.iter().all(Result::is_err),
            "every waiting watch fails"
        );
        assert_eq!(dials.load(Ordering::SeqCst), 1, "after one dial");

        tokio::time::sleep(REDIAL).await;
        watch(&clients).await.expect("a later watch dials again");
        assert_eq!(dials.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_ends_before_it_answers_fails_its_watch_after_one_dial() {
        for ending in [Ending::GoAway, Ending::Close] {
            let dials = AtomicUsize::new(0);
            let pipe = Pipe::new(server()).ending(ending).dialling(move || {
                let dial = dials.fetch_add(1, Ordering::SeqCst);
                assert_eq!(dial, 0, "a second dial, {ending:?}");
                Ok(())
            });
            let clients = Clients::over(pipe, Budgets::default());
            watch(&clients).await.expect_err("nothing answers");
            assert_eq!(clients.connections().dialled(), 1);
        }
    }

    fn spaced(what: String) -> impl Fn() -> Result<(), BoxError> + Send + Sync + 'static {
        let last = Mutex::new(None::<Instant>);
        move || {
            let now = Instant::now();
            if let Some(last) = last.lock().unwrap().replace(now) {
                let apart = now - last;
                assert!(apart >= REDIAL, "two dials {apart:?} apart, {what}");
            }
            Ok(())
        }
    }

    async fn watchers_for_3s(clients: &Clients) {
        let until = Instant::now() + Duration::from_secs(3);
        let watcher = || async {
            while Instant::now() < until {
                watch(clients).await.expect_err("nothing answers");
                tokio::time::sleep(REDIAL).await;
            }
        };
        join_all((0..20).map(|_| watcher())).await;
    }

    fn dial_failed(error: &kube::Error) -> bool {
        matches!(error, kube::Error::Service(inner) if find::<DialFailed>(&**inner).is_some())
    }

    #[tokio::test(start_paused = true)]
    async fn watchers_of_a_server_that_ends_every_connection_dial_it_once_a_window() {
        for ending in [Ending::GoAway, Ending::Close, Ending::ResetFirst] {
            let pipe = Pipe::new(server())
                .ending(ending)
                .dialling(spaced(format!("{ending:?}")));
            let clients = Clients::over(pipe, Budgets::default());
            watchers_for_3s(&clients).await;
            assert_eq!(clients.connections().dialled(), 6);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn over_http1_a_server_that_closes_every_connection_is_dialled_once_a_window() {
        let closing = tower::service_fn(|_: Request<Body>| async {
            Err::<Response<Full<Bytes>>, _>("closes the connection unanswered")
        });
        let pipe = Pipe::new(closing)
            .http1()
            .dialling(spaced("HTTP/1.1".into()));
        let clients = Clients::over(pipe, Budgets::default());
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            watch(&clients).await.expect_err("nothing answers");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(clients.connections().dialled(), 6);
    }

    #[tokio::test]
    async fn over_http1_an_answer_that_closes_its_connection_is_no_failed_dial() {
        for status in [StatusCode::GONE, StatusCode::TOO_MANY_REQUESTS] {
            let answer = tower::service_fn(move |_: Request<Body>| async move {
                Response::builder()
                    .status(status)
                    .header(CONNECTION, "close")
                    .body(Full::new(Bytes::from_static(b"{}")))
            });
            let clients = Clients::over(Pipe::new(answer).http1(), Budgets::default());
            for _ in 0..3 {
                match watch(&clients).await {
                    Ok(answered) => assert_eq!(answered.status(), status),
                    Err(error) => {
                        panic!("{status}: {error}, a failed dial: {}", dial_failed(&error))
                    }
                }
            }
            assert_eq!(clients.connections().dialled(), 3);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_goaway_for_a_sent_watch_before_any_answer_is_a_failed_dial() {
        let pipe = Pipe::new(server())
            .ending(Ending::GoAwayOnHeaders)
            .dialling(spaced("GOAWAY on the first HEADERS".into()));
        let clients = Clients::over(pipe, Budgets::default());
        watch(&clients).await.expect_err("nothing answers");
        let error = watch(&clients).await.expect_err("nothing answers");
        assert!(dial_failed(&error), "{error}");
        assert_eq!(clients.connections().dialled(), 1);

        tokio::time::sleep(REDIAL).await;
        watch(&clients).await.expect_err("nothing answers");
        assert_eq!(clients.connections().dialled(), 2);
    }

    #[tokio::test]
    async fn a_stream_its_server_resets_is_no_failed_dial() {
        let calls = Arc::new(AtomicUsize::new(0));
        let first_reset = tower::service_fn(move |_: Request<Body>| {
            let first = calls.fetch_add(1, Ordering::SeqCst) == 0;
            async move {
                if first {
                    return Err("resets the first watch's stream");
                }
                Ok(Response::new(StreamBody::new(futures::stream::pending::<
                    Result<Frame<Bytes>, Infallible>,
                >())))
            }
        });
        let clients = Clients::over(Pipe::new(first_reset).streams(2), Budgets::default());
        watch(&clients).await.expect_err("its stream is reset");
        for watch in join_all((0..2).map(|_| watch(&clients))).await {
            watch.expect("one goes on the connection, the other dials");
        }
        assert_eq!(clients.connections().dialled(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_resets_a_watch_and_ends_before_any_answer_is_a_failed_dial() {
        let closed_after = REDIAL / 5;
        for ending in [
            Ending::ResetFirst,
            Ending::ResetFirstThenClose(closed_after),
        ] {
            let clients = Clients::over(Pipe::new(server()).ending(ending), Budgets::default());
            let reset = watch(&clients).await.expect_err("its stream is reset");
            assert!(!dial_failed(&reset), "{ending:?}: {reset}");
            tokio::time::sleep(closed_after * 2).await;
            let error = watch(&clients).await.expect_err("nothing answers");
            assert!(dial_failed(&error), "{ending:?}: {error}");
            assert_eq!(clients.connections().dialled(), 1, "{ending:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_answers_a_watch_ends_the_window_it_opened() {
        let answered_after = REDIAL / 5;
        let pipe = Pipe::new(server()).ending_on(0, Ending::GoAwayNamingFirst(answered_after));
        let clients = Clients::over(pipe, Budgets::default());
        let first = tokio::spawn({
            let clients = clients.clone();
            async move { watch(&clients).await }
        });
        tokio::time::sleep(answered_after / 2).await;
        let unsent = watch(&clients)
            .await
            .expect_err("handed back unsent, it fails as a failed dial's do");
        assert!(dial_failed(&unsent), "{unsent}");
        let _first = first.await.unwrap().expect("the GOAWAY named its stream");
        watch(&clients)
            .await
            .expect("the third dials, the window ended");
        assert_eq!(clients.connections().dialled(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_ends_only_the_window_its_own_connection_opened() {
        let dials = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&dials);
        let pipe = Pipe::new(server()).streams(2).dialling(move || {
            match counted.fetch_add(1, Ordering::SeqCst) {
                1 => Err("refused".into()),
                _ => Ok(()),
            }
        });
        let clients = Clients::over(pipe, Budgets::default());
        let first = watch(&clients).await.expect("the first connection answers");
        let refused = watch(&clients)
            .await
            .expect_err("the first connection is full and the dial fails");
        assert!(dial_failed(&refused), "{refused}");

        drop(first);
        let _again = watch(&clients)
            .await
            .expect("the first connection answers again");
        let error = watch(&clients)
            .await
            .expect_err("it must dial while the failed dial's window is open");
        assert!(dial_failed(&error), "{error}");
        assert_eq!(dials.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_watch_handed_back_unsent_goes_on_another_connection_with_room() {
        let pipe = Pipe::new(server())
            .streams(3)
            .ending_on(1, Ending::GoAwayNamingSecond);
        let clients = Clients::over(pipe, Budgets::default());
        let mut answered = watches(&clients, 2).await;
        let named: Vec<_> = (0..2)
            .map(|_| {
                let clients = clients.clone();
                tokio::spawn(async move { watch(&clients).await })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(clients.connections().dialled(), 2);
        answered.pop();

        let next = tokio::time::timeout(Duration::from_secs(1), watch(&clients))
            .await
            .expect("it goes round once")
            .expect("the first connection has room");
        assert_eq!(on(&next), on(&answered[0]));
        for watch in named {
            watch.abort();
        }
    }

    #[test]
    fn watches_handed_back_at_once_go_on_another_connection_without_a_spin() {
        let (done, outcome) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .start_paused(true)
                .build()
                .unwrap();
            runtime.block_on(async {
                let pipe = Pipe::new(server()).ending_on(0, Ending::GoAwayNamingFirst(REDIAL / 5));
                let clients = Clients::over(pipe, Budgets::default());
                let first = watch(&clients).await.expect("the GOAWAY named its stream");
                let handed_back: Vec<_> = (0..140)
                    .map(|_| {
                        let clients = clients.clone();
                        tokio::spawn(async move { watch(&clients).await })
                    })
                    .collect();
                let mut answered = Vec::new();
                for watch in handed_back {
                    answered.push(watch.await.unwrap().map(|watch| on(&watch)));
                }
                done.send((on(&first), answered)).unwrap();
            });
        });
        let (first, answered) = outcome
            .recv_timeout(Duration::from_secs(5))
            .expect("the watches handed back go round without a spin");
        for on in answered {
            assert_ne!(on.expect("another connection answers"), first);
        }
    }

    #[tokio::test]
    async fn a_connection_that_answers_and_ends_is_no_failed_dial() {
        let clients = Clients::over(
            Pipe::new(server()).ending(Ending::Answered),
            Budgets::default(),
        );
        let _first = watch(&clients).await.unwrap();
        watch(&clients)
            .await
            .expect("the next goes on a new connection");
        assert_eq!(clients.connections().dialled(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_wakes_a_watch_that_waits_for_its_ended_connection() {
        static CLOSED: Notify = Notify::const_new();
        let budgets = Budgets {
            watches: 2,
            ..Budgets::default()
        };
        let pipe = Pipe::new(server()).ending_on(1, Ending::AnsweredThenClosed(&CLOSED));
        let clients = Clients::over(pipe, budgets);
        let held = watch(&clients).await.unwrap();
        let connection = held.extensions().get::<WatchConnection>().unwrap().clone();
        clients.connections().wake();
        tokio::time::timeout(Duration::from_secs(1), connection.retired())
            .await
            .expect("the first connection is retired");
        drop(connection);
        let freed = tokio::spawn(async move {
            CLOSED.notified().await;
            drop(held);
        });
        let watches: Vec<_> = (0..2)
            .map(|_| {
                let clients = clients.clone();
                tokio::spawn(async move { watch(&clients).await })
            })
            .collect();
        let mut answered = Vec::new();
        for watch in watches {
            let watch = tokio::time::timeout(Duration::from_secs(5), watch)
                .await
                .expect("still waiting")
                .unwrap()
                .expect("answered");
            answered.push(watch);
        }
        freed.await.unwrap();
    }

    #[tokio::test]
    async fn a_wake_moves_new_watches_to_a_new_connection() {
        let clients = Clients::over(Pipe::new(server()), Budgets::default());
        let old = watches(&clients, 2).await;
        let connection = old[0]
            .extensions()
            .get::<WatchConnection>()
            .unwrap()
            .clone();
        clients.connections().wake();
        tokio::time::timeout(Duration::from_secs(1), connection.retired())
            .await
            .expect("the watches hear that their connection is retired");
        drop(connection);
        let _new = watch(&clients).await.unwrap();
        assert_eq!(clients.connections().dialled(), 2);
        assert_eq!(usage(&clients).watch_connections, 2);

        drop(old);
        until(&clients, "the retired connection closes", |usage| {
            usage.watch_connections == 1
        })
        .await;
        let closed = async {
            while clients.connections().open() > 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(1), closed)
            .await
            .expect("its socket closes");
    }

    #[tokio::test(start_paused = true)]
    async fn every_watch_and_wait_is_given_back() {
        let refuse = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let refusing = Arc::clone(&refuse);
        let pipe = Pipe::new(server()).dialling(move || {
            if refusing.load(Ordering::SeqCst) {
                Err("refused".into())
            } else {
                Ok(())
            }
        });
        let budgets = Budgets {
            watches: 30,
            ..Budgets::default()
        };
        let clients = Clients::over(pipe, budgets);
        assert!(
            join_all((0..3).map(|_| watch(&clients)))
                .await
                .iter()
                .all(Result::is_err)
        );

        tokio::time::sleep(REDIAL).await;
        refuse.store(false, Ordering::SeqCst);
        let mut held = watches(&clients, 30).await;
        let waits = |clients: &Clients| {
            let clients = clients.clone();
            tokio::spawn(async move { watch(&clients).await })
        };
        let given_up = waits(&clients);
        let admitted = waits(&clients);
        until(&clients, "two wait", |usage| usage.watches.queued == 2).await;
        given_up.abort();
        until(&clients, "one gave up", |usage| usage.watches.queued == 1).await;

        held.pop();
        let admitted = admitted.await.unwrap().unwrap();

        drop((held, admitted));
        until(&clients, "nothing held or queued", |usage| {
            usage.watches == Slots::default()
        })
        .await;
    }
}
