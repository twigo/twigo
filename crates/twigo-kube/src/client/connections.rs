//! The connections of a context's clients (ARCHITECTURE 3.2), of two kinds:
//! the api client's, in hyper-util's pool, and the watch connections. All
//! are counted and retired together on wake, on a network change, on a new
//! certificate or after a failed probe over HTTP/1.1; a watch connection
//! also alone, after a failed probe over HTTP/2.
//! The api client's are warmed by one request whenever none is usable. A
//! wake and a moved route also count as a change of the network, for the
//! sockets that retiring does not reach.
//!
//! Retiring poisons an api connection, so the pool hands it out no more,
//! while the streams on it run until their owners drop them. hyper-util
//! keeps the poison flag in the `Connected` of each connection and lets it
//! out only through `capture_connection`, so every request captures its
//! connection, which the connector tagged with an id. A watch connection
//! tells its watches instead.
//!
//! A network change retires the connections whose route moved: the kernel
//! would now send to their server from another address, or not at all. So
//! containers and VPNs that leave the route alone leave the connections
//! alone, as kind's own bridge does.
//!
//! A client with no usable connection opens one TCP and TLS connection per
//! concurrent first request and keeps only the first that negotiates `h2`
//! ([HTTP/2 spike](../../../../docs/spikes/http2.md)), so while none is
//! usable, one request dials and the others wait until it is connected or
//! has failed.

use std::collections::HashMap;
use std::future::{Future, pending};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use http::{Extensions, Request, Response, Uri};
use hyper::rt::{Read, ReadBufCursor, Write};
use hyper_util::client::legacy::connect::{
    CaptureConnection, Connected, Connection, HttpInfo, capture_connection,
};
use tokio::sync::{OwnedMutexGuard, watch};
use tokio::time::Instant;
use tower::{BoxError, Layer, Service, ServiceExt};
use twigo_policy::{Stopped, Stopping};

use super::watches::watched;
use crate::errors::find;

#[derive(Clone)]
pub struct Connections(Arc<Inner>);

struct Inner {
    state: Mutex<State>,
    warming: Arc<tokio::sync::Mutex<()>>,
    retired: watch::Sender<u64>,
    network: watch::Sender<u64>,
    abandoned: watch::Sender<bool>,
}

#[derive(Default)]
struct State {
    /// The id of the next connection to be dialled, which is also how many
    /// have been.
    next: u64,
    /// Connections dialled before this id are retired.
    floor: u64,
    open: HashMap<u64, Open>,
    /// When [`Connections::asked`] was last called.
    asked: Option<Instant>,
}

/// Which client a connection is dialled for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Api,
    Watch,
}

struct Open {
    retired: bool,
    route: Option<Route>,
    of: Of,
}

enum Of {
    Api(InPool),
    /// Tells the connection's watches that it is retired.
    Watch(watch::Sender<bool>),
}

/// What hyper-util's pool does with an api connection.
struct InPool {
    capture: Option<CaptureConnection>,
    /// The server is going away, or the pool dialled past it: poisoned at
    /// its next use, so the pool hands it out no more before it learns why,
    /// but not retired, so a route that moves still retires the streams
    /// left on it.
    passed: bool,
    /// Negotiated HTTP/2, so the pool shares it rather than dial anew.
    h2: bool,
    /// Has carried a request, which only a pooled connection does: before
    /// that, a request that skipped the gate would find the pool empty and
    /// dial.
    served: bool,
}

impl Open {
    fn retire(&mut self) {
        self.retired = true;
        match &self.of {
            Of::Api(InPool {
                capture: Some(capture),
                ..
            }) => poison(capture),
            Of::Api(_) => {}
            Of::Watch(retired) => {
                retired.send_replace(true);
            }
        }
    }
}

/// The ends of a connection's TCP leg: to the server, or to its proxy.
#[derive(Debug, Clone, Copy)]
struct Route {
    local: IpAddr,
    remote: SocketAddr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Id(u64);

impl Default for Connections {
    fn default() -> Self {
        Self(Arc::new(Inner {
            state: Mutex::default(),
            warming: Arc::default(),
            retired: watch::Sender::new(0),
            network: watch::Sender::new(0),
            abandoned: watch::Sender::new(false),
        }))
    }
}

impl Connections {
    /// How many connections have been dialled.
    pub fn dialled(&self) -> u64 {
        self.state().next
    }

    /// How many are open, retired ones included.
    pub fn open(&self) -> usize {
        self.state().open.len()
    }

    /// Retires every connection open or being dialled. The streams on them
    /// keep running: their owners re-open them after the returned
    /// generation, which [`Connections::retired`] also tells. It is no
    /// change of the network, which [`Connections::network`] counts.
    pub fn retire(&self) {
        self.retire_locked(self.state());
    }

    /// Retires every connection, as on wake from sleep, which also counts as
    /// a change of the network.
    pub fn wake(&self) {
        self.network_changed();
    }

    fn network_changed(&self) {
        self.retire();
        self.0.network.send_modify(|changes| *changes += 1);
    }

    /// Retires every connection unless a retirement came after `seen`, a
    /// value of [`Connections::retired`]: several probes that fail at once
    /// retire them once.
    pub(super) fn retire_after(&self, seen: u64) {
        let state = self.state();
        if *self.0.retired.borrow() == seen {
            self.retire_locked(state);
        }
    }

    fn retire_locked(&self, mut state: std::sync::MutexGuard<'_, State>) {
        state.floor = state.next;
        for open in state.open.values_mut() {
            open.retire();
        }
        // Under the lock, so that a concurrent `retire_after` sees it.
        self.0.retired.send_modify(|generation| *generation += 1);
    }

    /// Retires one watch connection and no other: no retirement of the
    /// context's, which [`Connections::retired`] counts.
    pub(super) fn retire_watch(&self, id: u64) {
        if let Some(open) = self.state().open.get_mut(&id) {
            open.retire();
        }
    }

    /// Retires every connection if one's route moved, as after a network
    /// change, and says whether it did.
    pub fn retire_moved(&self) -> bool {
        self.retire_if_moved(source_for)
    }

    fn retire_if_moved(&self, source: impl Fn(SocketAddr) -> Option<IpAddr>) -> bool {
        let moved = self
            .state()
            .open
            .values()
            .filter(|open| !open.retired)
            .filter_map(|open| open.route)
            .any(|route| source(route.remote) != Some(route.local));
        if moved {
            self.network_changed();
        }
        moved
    }

    /// Counts the retirements.
    pub fn retired(&self) -> watch::Receiver<u64> {
        self.0.retired.subscribe()
    }

    /// Counts the changes of the network under these connections: a wake, or
    /// a route that moved. A session's socket, which no retirement reaches,
    /// ends on it.
    pub fn network(&self) -> watch::Receiver<u64> {
        self.0.network.subscribe()
    }

    /// Retires every connection and says, as a state, that other clients
    /// replace these: whoever holds them moves to those, however late they
    /// look, which a count of retirements would not tell them. A
    /// connection these clients dial later is not refused.
    pub fn abandon(&self) {
        self.0.abandoned.send_replace(true);
        self.retire();
    }

    /// A person asks again: a watch connection that could not be dialled
    /// before is dialled again at once, and not said to have failed.
    pub fn asked(&self) {
        self.state().asked = Some(Instant::now());
    }

    pub(super) fn last_asked(&self) -> Option<Instant> {
        self.state().asked
    }

    /// Whether the clients were abandoned.
    pub fn are_abandoned(&self) -> bool {
        *self.0.abandoned.borrow()
    }

    /// Waits until the clients are abandoned, for whoever waits for more than
    /// they may give by then.
    pub async fn abandoned(&self) {
        self.0
            .abandoned
            .subscribe()
            .wait_for(|abandoned| *abandoned)
            .await
            .expect("these connections hold its sender");
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.state.lock().expect("connections lock")
    }

    /// hyper-util dials only when its pool holds no HTTP/2 connection that
    /// can take a stream, and a connection that has carried a request is in
    /// it: such connections are going away, as after a GOAWAY that came
    /// between requests, which no request's error tells. One pooled in the
    /// moment between a request's checkout and its dial is passed wrongly,
    /// which costs a dial or two. A watch connection is in no such pool, and
    /// its dial passes nothing.
    fn dial(&self, kind: Kind) -> u64 {
        let mut state = self.state();
        if kind == Kind::Api {
            for in_pool in state
                .open
                .values_mut()
                .filter_map(|open| match &mut open.of {
                    Of::Api(in_pool) if in_pool.h2 && in_pool.served => Some(in_pool),
                    _ => None,
                })
            {
                in_pool.passed = true;
            }
        }
        state.next += 1;
        state.next - 1
    }

    /// Notes a connection that opened; a watch connection's watches follow
    /// what it returns, which says whether it is retired.
    fn opened(
        &self,
        id: u64,
        route: Option<Route>,
        h2: bool,
        kind: Kind,
    ) -> Option<watch::Receiver<bool>> {
        let mut state = self.state();
        let retired = id < state.floor;
        let (of, followed) = match kind {
            Kind::Api => {
                let in_pool = InPool {
                    capture: None,
                    passed: false,
                    h2,
                    served: false,
                };
                (Of::Api(in_pool), None)
            }
            Kind::Watch => {
                let (sender, receiver) = watch::channel(retired);
                (Of::Watch(sender), Some(receiver))
            }
        };
        state.open.insert(id, Open { retired, route, of });
        followed
    }

    fn closed(&self, id: u64) {
        self.state().open.remove(&id);
    }

    fn usable(&self) -> bool {
        self.state().open.values().any(|open| {
            matches!(&open.of, Of::Api(in_pool) if in_pool.served && !open.retired && !in_pool.passed)
        })
    }

    /// While no connection is usable, one request dials and the others wait
    /// until it is connected or has failed, then go together: after a
    /// failure, one at a time would make each wait out the last one's
    /// timeout.
    async fn gate(&self) -> Option<OwnedMutexGuard<()>> {
        if self.usable() {
            return None;
        }
        if let Ok(dialling) = Arc::clone(&self.0.warming).try_lock_owned() {
            return Some(dialling);
        }
        drop(self.0.warming.lock().await);
        None
    }

    /// Notes the connection a request went over, and poisons it if it is
    /// retired or passed.
    fn used(&self, capture: CaptureConnection, going_away: bool) {
        let Some(id) = id(&capture) else {
            return;
        };
        let mut state = self.state();
        let Some(Open {
            retired,
            of: Of::Api(in_pool),
            ..
        }) = state.open.get_mut(&id)
        else {
            return;
        };
        in_pool.served = true;
        in_pool.passed |= going_away;
        if *retired || in_pool.passed {
            poison(&capture);
        }
        in_pool.capture.get_or_insert(capture);
    }
}

fn id(capture: &CaptureConnection) -> Option<u64> {
    let connected = capture.connection_metadata();
    let mut extensions = Extensions::new();
    connected.as_ref()?.get_extras(&mut extensions);
    extensions.get::<Id>().map(|id| id.0)
}

/// The address the kernel would send from to `remote` now. Connecting a UDP
/// socket picks a route and binds its source without sending anything; no
/// man page promises the source, but macOS and Linux both bind it.
fn source_for(remote: SocketAddr) -> Option<IpAddr> {
    let any: IpAddr = if remote.is_ipv4() {
        Ipv4Addr::UNSPECIFIED.into()
    } else {
        Ipv6Addr::UNSPECIFIED.into()
    };
    let socket = UdpSocket::bind((any, 0)).ok()?;
    socket.connect(remote).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

fn route(connected: &Connected) -> Option<Route> {
    let mut extensions = Extensions::new();
    connected.get_extras(&mut extensions);
    let info = extensions.get::<HttpInfo>()?;
    Some(Route {
        local: info.local_addr().ip(),
        remote: info.remote_addr(),
    })
}

fn poison(capture: &CaptureConnection) {
    if let Some(connected) = capture.connection_metadata().as_ref() {
        connected.poison();
    }
}

/// Whether the server said it is going away, so the connection takes no new
/// streams.
fn going_away(error: &(dyn std::error::Error + 'static)) -> bool {
    find::<h2::Error>(error).is_some_and(|h2| h2.is_go_away() && h2.is_remote())
}

/// The connector of a kind of connection, tagging each with its id.
#[derive(Clone)]
pub struct Tracked<C> {
    inner: C,
    connections: Connections,
    kind: Kind,
}

impl<C> Tracked<C> {
    pub fn new(inner: C, connections: Connections, kind: Kind) -> Self {
        Self {
            inner,
            connections,
            kind,
        }
    }
}

impl<C> Service<Uri> for Tracked<C>
where
    C: Service<Uri>,
    C::Response: Connection,
    C::Future: Send + 'static,
    C::Error: Into<BoxError>,
{
    type Response = TrackedIo<C::Response>;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, BoxError>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        self.inner.poll_ready(cx).map_err(Into::into)
    }

    fn call(&mut self, uri: Uri) -> Self::Future {
        let kind = self.kind;
        let id = self.connections.dial(kind);
        let dialling = self.inner.call(uri);
        let connections = self.connections.clone();
        Box::pin(async move {
            let io = dialling.await.map_err(Into::into)?;
            let connected = io.connected();
            let h2 = connected.is_negotiated_h2();
            let retired = connections.opened(id, route(&connected), h2, kind);
            Ok(TrackedIo {
                io,
                id,
                connections,
                retired,
            })
        })
    }
}

pub struct TrackedIo<T> {
    io: T,
    id: u64,
    connections: Connections,
    retired: Option<watch::Receiver<bool>>,
}

impl<T> TrackedIo<T> {
    pub(super) fn id(&self) -> u64 {
        self.id
    }

    /// Whether a watch connection is retired, which it says until it
    /// closes; none for an api connection.
    pub(super) fn retired(&self) -> Option<watch::Receiver<bool>> {
        self.retired.clone()
    }
}

impl<T> Drop for TrackedIo<T> {
    fn drop(&mut self) {
        self.connections.closed(self.id);
    }
}

impl<T: Connection> Connection for TrackedIo<T> {
    fn connected(&self) -> Connected {
        self.io.connected().extra(Id(self.id))
    }
}

impl<T: Read + Unpin> Read for TrackedIo<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl<T: Write + Unpin> Write for TrackedIo<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write_vectored(cx, bufs)
    }
}

/// The per-request side: captures each request's connection and holds the
/// gate while no connection is usable.
#[derive(Clone)]
pub struct ConnectionsLayer(pub Connections);

impl<S> Layer<S> for ConnectionsLayer {
    type Service = Pooled<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Pooled {
            connections: self.0.clone(),
            inner,
        }
    }
}

#[derive(Clone)]
pub struct Pooled<S> {
    connections: Connections,
    inner: S,
}

impl<S, B, R> Service<Request<B>> for Pooled<S>
where
    S: Service<Request<B>, Response = Response<R>> + Clone + Send + 'static,
    S::Future: Send,
    S::Error: Into<BoxError> + Send,
    B: Send + 'static,
    R: Send + 'static,
{
    type Response = Response<R>;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, BoxError>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        // Readiness is the inner service's, awaited past the gate.
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut request: Request<B>) -> Self::Future {
        let connections = self.connections.clone();
        let inner = self.inner.clone();
        if watched(&request) {
            return Box::pin(async move { inner.oneshot(request).await.map_err(Into::into) });
        }
        let stop = request.extensions().get::<Stopping>().cloned();
        Box::pin(async move {
            let capture = capture_connection(&mut request);
            let mut gate = connections.gate().await;
            let response = inner.oneshot(request);
            let stopped = async {
                match stop {
                    Some(stop) => stop.heard().await,
                    None => pending().await,
                }
            };
            tokio::pin!(response, stopped);
            // The connection is noted as soon as the request has one, so
            // that retiring reaches it while its first response is due.
            let mut connected = capture.clone();
            let mut noted = false;
            let result = loop {
                tokio::select! {
                    // hyper sends the request in the poll that gives it its
                    // connection, so the response goes first and a stop last.
                    biased;
                    result = &mut response => break result,
                    () = async { connected.wait_for_connection_metadata().await; }, if !noted => {
                        noted = true;
                        connections.used(capture.clone(), false);
                        gate.take();
                    }
                    () = &mut stopped, if !noted => return Err(Stopped.into()),
                }
            }
            .map_err(Into::into);
            let going = result.as_ref().is_err_and(|error| going_away(&**error));
            connections.used(capture, going);
            result
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use hyper_util::client::legacy::connect::HttpConnector;

    use super::*;
    use crate::client::watches::ForWatches;

    fn served(connections: &Connections, id: u64) {
        match &mut connections.state().open.get_mut(&id).unwrap().of {
            Of::Api(in_pool) => in_pool.served = true,
            Of::Watch(_) => panic!("only an api connection is served by the pool"),
        }
    }

    #[tokio::test]
    async fn a_dialled_connection_keeps_its_route() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let connections = Connections::default();
        let mut tracked = Tracked::new(HttpConnector::new(), connections.clone(), Kind::Api);
        let _io = tracked
            .call(format!("http://{addr}").parse().unwrap())
            .await
            .unwrap();
        let route = connections.state().open[&0].route.unwrap();
        assert_eq!(
            (route.local, route.remote),
            (Ipv4Addr::LOCALHOST.into(), addr)
        );
        assert!(!connections.retire_moved());
    }

    #[test]
    fn a_new_dial_takes_the_open_http2_connections_out_of_use() {
        let connections = Connections::default();
        let h2 = connections.dial(Kind::Api);
        connections.opened(h2, None, true, Kind::Api);
        assert!(!connections.usable(), "not yet in the pool");
        served(&connections, h2);
        assert!(connections.usable());
        connections.dial(Kind::Api);
        assert!(!connections.usable(), "the pool dials only past them");

        let connections = Connections::default();
        let handshaking = connections.dial(Kind::Api);
        connections.opened(handshaking, None, true, Kind::Api);
        connections.dial(Kind::Api);
        served(&connections, handshaking);
        assert!(
            connections.usable(),
            "a dial during its handshake passed nothing"
        );

        let connections = Connections::default();
        let remote = SocketAddr::from((Ipv4Addr::new(10, 0, 0, 5), 6443));
        let route = Route {
            local: Ipv4Addr::new(192, 168, 1, 2).into(),
            remote,
        };
        let watched = connections.dial(Kind::Api);
        connections.opened(watched, Some(route), true, Kind::Api);
        served(&connections, watched);
        connections.dial(Kind::Api);
        let elsewhere = Ipv4Addr::new(10, 8, 0, 2).into();
        assert!(
            connections.retire_if_moved(|_| Some(elsewhere)),
            "the streams left on a passed connection still move"
        );

        let connections = Connections::default();
        let http1 = connections.dial(Kind::Api);
        connections.opened(http1, None, false, Kind::Api);
        served(&connections, http1);
        connections.dial(Kind::Api);
        assert!(
            connections.usable(),
            "an HTTP/1.1 connection may just be busy"
        );
    }

    #[test]
    fn abandoned_clients_say_so_to_whoever_looks_later() {
        let connections = Connections::default();
        connections.abandon();
        assert!(connections.are_abandoned());
        assert_eq!(*connections.retired().borrow(), 1, "retired too");
    }

    #[test]
    fn only_a_wake_and_a_moved_route_count_as_a_change_of_the_network() {
        let connections = Connections::default();
        let remote = SocketAddr::from((Ipv4Addr::new(10, 0, 0, 5), 6443));
        let local = Ipv4Addr::new(192, 168, 1, 2).into();
        let open = |connections: &Connections| {
            let id = connections.dial(Kind::Api);
            connections.opened(id, Some(Route { local, remote }), false, Kind::Api);
            served(connections, id);
        };
        open(&connections);
        let mut network = connections.network();

        connections.retire();
        let (probed, _) = watch_connection(&connections, None);
        connections.retire_watch(probed);
        connections.abandon();
        assert!(
            !network.has_changed().unwrap(),
            "a new certificate, a failed probe and replaced clients are no change of the network"
        );

        open(&connections);
        assert!(!connections.retire_if_moved(|_| Some(local)));
        assert!(!network.has_changed().unwrap(), "the route did not move");

        let elsewhere = Ipv4Addr::new(10, 8, 0, 2).into();
        assert!(connections.retire_if_moved(|_| Some(elsewhere)));
        assert_eq!(*network.borrow_and_update(), 1, "the route moved");

        let retired = *connections.retired().borrow();
        connections.wake();
        assert_eq!(*network.borrow_and_update(), 2, "a wake");
        assert_eq!(*connections.retired().borrow(), retired + 1, "retired too");
    }

    #[test]
    fn loopback_routes_from_loopback() {
        let server = SocketAddr::from((Ipv4Addr::LOCALHOST, 6443));
        assert_eq!(source_for(server), Some(Ipv4Addr::LOCALHOST.into()));
    }

    #[test]
    fn a_moved_route_retires_every_connection() {
        let connections = Connections::default();
        let remote = SocketAddr::from((Ipv4Addr::new(10, 0, 0, 5), 6443));
        let local = Ipv4Addr::new(192, 168, 1, 2).into();
        let open = |connections: &Connections| {
            let id = connections.dial(Kind::Api);
            connections.opened(id, Some(Route { local, remote }), false, Kind::Api);
            served(connections, id);
        };
        open(&connections);
        open(&connections);
        let retired = connections.retired();

        assert!(!connections.retire_if_moved(|_| Some(local)));
        assert!(connections.usable());
        assert!(!retired.has_changed().unwrap());

        let elsewhere = Ipv4Addr::new(10, 8, 0, 2).into();
        assert!(connections.retire_if_moved(|_| Some(elsewhere)));
        assert!(!connections.usable());
        assert!(retired.has_changed().unwrap());

        open(&connections);
        assert!(connections.retire_if_moved(|_| None), "no route at all");
        assert!(!connections.usable());
    }

    fn watch_connection(
        connections: &Connections,
        route: Option<Route>,
    ) -> (u64, watch::Receiver<bool>) {
        let id = connections.dial(Kind::Watch);
        let retired = connections
            .opened(id, route, true, Kind::Watch)
            .expect("a watch connection is followed");
        (id, retired)
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_does_not_wait_for_a_watch_whose_connection_opens() {
        let inner = tower::service_fn(|request: Request<()>| async move {
            if request.extensions().get::<ForWatches>().is_some() {
                std::future::pending::<()>().await;
            }
            Ok::<_, std::convert::Infallible>(Response::new(()))
        });
        let layered = ConnectionsLayer(Connections::default()).layer(inner);
        let mut watch = Request::new(());
        watch.extensions_mut().insert(ForWatches);
        let opening = tokio::spawn(layered.clone().oneshot(watch));
        tokio::time::sleep(Duration::from_millis(1)).await;

        tokio::time::timeout(Duration::from_secs(1), layered.oneshot(Request::new(())))
            .await
            .expect("not held by the watch")
            .unwrap();
        opening.abort();
    }

    #[test]
    fn a_watch_connection_is_never_passed_by_a_dial_of_the_api_client() {
        let connections = Connections::default();
        let api = connections.dial(Kind::Api);
        connections.opened(api, None, true, Kind::Api);
        served(&connections, api);
        let (_, retired) = watch_connection(&connections, None);
        assert!(
            connections.usable(),
            "a watch dial passes no api connection"
        );

        connections.dial(Kind::Api);
        assert!(!connections.usable(), "the api client dialled past its own");
        assert!(!*retired.borrow(), "and left the watch connection alone");

        let connections = Connections::default();
        watch_connection(&connections, None);
        assert!(
            !connections.usable(),
            "a watch connection is none the api client may use"
        );
    }

    #[test]
    fn a_moved_route_of_a_watch_connection_retires_every_connection() {
        let connections = Connections::default();
        let remote = SocketAddr::from((Ipv4Addr::new(10, 0, 0, 5), 6443));
        let local = Ipv4Addr::new(192, 168, 1, 2).into();
        let api = connections.dial(Kind::Api);
        connections.opened(api, None, true, Kind::Api);
        served(&connections, api);
        let (_, mut retired) = watch_connection(&connections, Some(Route { local, remote }));
        let mut network = connections.network();

        assert!(!connections.retire_if_moved(|_| Some(local)));
        assert!(!*retired.borrow_and_update());

        let elsewhere = Ipv4Addr::new(10, 8, 0, 2).into();
        assert!(connections.retire_if_moved(|_| Some(elsewhere)));
        assert!(
            *retired.borrow_and_update(),
            "the watch connection is retired"
        );
        assert!(!connections.usable(), "and so is the api connection");
        assert_eq!(*network.borrow_and_update(), 1);
    }

    #[test]
    fn one_watch_connection_retires_alone_and_a_retirement_of_all_reaches_each() {
        let connections = Connections::default();
        let api = connections.dial(Kind::Api);
        connections.opened(api, None, true, Kind::Api);
        served(&connections, api);
        let (first, first_retired) = watch_connection(&connections, None);
        let (_, second_retired) = watch_connection(&connections, None);
        let generation = connections.retired();

        connections.retire_watch(first);
        assert!(*first_retired.borrow());
        assert!(!*second_retired.borrow(), "the other is left alone");
        assert!(connections.usable(), "and so is the api connection");
        assert!(!generation.has_changed().unwrap(), "no retirement of all");

        let dialling = connections.dial(Kind::Watch);
        connections.retire();
        assert!(*second_retired.borrow());
        let late = connections
            .opened(dialling, None, true, Kind::Watch)
            .unwrap();
        assert!(*late.borrow(), "dialled before the retirement");
        let (_, after) = watch_connection(&connections, None);
        assert!(!*after.borrow());
    }
}
