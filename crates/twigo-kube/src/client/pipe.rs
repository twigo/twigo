//! A connector that opens no socket: each connection is an in-memory pipe
//! to a server of the test's own, which hyper serves over it, HTTP/2 to the
//! api client, as ALPN settles it with the API server, and HTTP/1.1 with
//! upgrades to the sessions client.

#![allow(clippy::disallowed_methods)]

use std::future::{Ready, ready};
use std::io;
use std::ops::RangeInclusive;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http::header::HOST;
use http::{HeaderValue, Request, Response, Uri};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::rt::{Read, ReadBufCursor, Write};
use hyper::server::conn::{http1, http2};
use hyper_util::client::legacy::connect::{Connected, Connection};
use hyper_util::rt::{TokioExecutor, TokioIo};
use kube::client::Body;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::Notify;
use tower::{BoxError, Service, ServiceExt};

const BUFFER: usize = 64 * 1024;

type Dial = Arc<dyn Fn() -> Result<(), BoxError> + Send + Sync>;

/// A served request's extension: which of the pipe's connections it came
/// over, numbered from 0 as they were dialled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Over(pub usize);

/// Serves `service` on every connection the clients dial. The server reads
/// a request's whole body before it calls `service`, and gives it the
/// path and query alone, with an HTTP/2 request's authority as its `Host`,
/// as the API server reads them.
#[derive(Clone)]
pub struct Pipe<S> {
    service: S,
    dial: Dial,
    h2: bool,
    streams: Option<u32>,
    ending: Option<Ending>,
    /// The connections `ending` is for, by their numbers.
    ending_on: RangeInclusive<usize>,
    dialled: Arc<AtomicUsize>,
}

/// How a server ends each HTTP/2 connection after its preface, the SETTINGS
/// frame that starts its side.
#[derive(Debug, Clone, Copy)]
pub enum Ending {
    /// Right after its preface, a GOAWAY that names no stream, with the
    /// connection left open.
    GoAway,
    /// Right after its preface.
    Close,
    /// Once it has read the first request's HEADERS, a GOAWAY that names no
    /// stream, with the connection left open.
    GoAwayOnHeaders,
    /// It answers the first request whole, sends a GOAWAY that names its
    /// stream, and closes.
    Answered,
    /// Once it has read the first request's HEADERS, a GOAWAY that names its
    /// stream, which it answers this much later and holds open.
    GoAwayNamingFirst(Duration),
    /// Once it has read the second request's HEADERS, a GOAWAY that names
    /// its stream, with neither request answered and the connection left
    /// open.
    GoAwayNamingSecond,
    /// Once it has read the first request's HEADERS, it resets its stream
    /// and closes at once.
    ResetFirst,
    /// Once it has read the first request's HEADERS, it resets its stream,
    /// and closes this much later.
    ResetFirstThenClose(Duration),
    /// Once it has read the first request's HEADERS, it answers them with a
    /// body it holds open, closes, and then notifies its `Notify`.
    AnsweredThenClosed(&'static Notify),
}

impl<S> Pipe<S> {
    pub fn new(service: S) -> Self {
        Self {
            service,
            dial: Arc::new(|| Ok(())),
            h2: true,
            streams: None,
            ending: None,
            ending_on: 0..=usize::MAX,
            dialled: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// The streams the server allows each HTTP/2 connection it serves,
    /// which are hyper's 200 unless set. A connection an [`Ending`] is for
    /// gets an empty SETTINGS frame instead, which allows any number.
    pub fn streams(mut self, streams: u32) -> Self {
        self.streams = Some(streams);
        self
    }

    /// Each dial asks `dial` first, and fails with its error, as a socket's
    /// connect fails.
    pub fn dialling(
        mut self,
        dial: impl Fn() -> Result<(), BoxError> + Send + Sync + 'static,
    ) -> Self {
        self.dial = Arc::new(dial);
        self
    }

    /// The server speaks HTTP/1.1 alone, as some proxies do.
    pub fn http1(mut self) -> Self {
        self.h2 = false;
        self
    }

    /// The server ends each connection as `ending` says, and answers
    /// nothing else.
    pub fn ending(mut self, ending: Ending) -> Self {
        self.ending = Some(ending);
        self
    }

    /// The server ends the connection numbered `connection` as `ending`
    /// says, counting from 0 as they are dialled, and serves the others.
    pub fn ending_on(mut self, connection: usize, ending: Ending) -> Self {
        self.ending_on = connection..=connection;
        self.ending(ending)
    }

    /// The server serves the connections dialled before the one numbered
    /// `connection`, and ends that one and every later one as `ending` says.
    pub fn ending_from(mut self, connection: usize, ending: Ending) -> Self {
        self.ending_on = connection..=usize::MAX;
        self.ending(ending)
    }
}

impl<S, B> Service<Uri> for Pipe<S>
where
    S: Service<Request<Body>, Response = Response<B>> + Clone + Send + Sync + 'static,
    S::Future: Send + 'static,
    S::Error: Into<BoxError>,
    B: http_body::Body<Data = Bytes> + Send + 'static,
    B::Error: Into<BoxError>,
{
    type Response = Piped;
    type Error = BoxError;
    type Future = Ready<Result<Piped, BoxError>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, _: Uri) -> Self::Future {
        ready((self.dial)().map(|()| self.open()))
    }
}

impl<S, B> Pipe<S>
where
    S: Service<Request<Body>, Response = Response<B>> + Clone + Send + Sync + 'static,
    S::Future: Send + 'static,
    S::Error: Into<BoxError>,
    B: http_body::Body<Data = Bytes> + Send + 'static,
    B::Error: Into<BoxError>,
{
    fn open(&self) -> Piped {
        let (client, server) = tokio::io::duplex(BUFFER);
        let service = self.service.clone();
        let over = Over(self.dialled.fetch_add(1, Ordering::SeqCst));
        let serve = hyper::service::service_fn(move |request: Request<Incoming>| {
            let service = service.clone();
            async move {
                let (mut parts, body) = request.into_parts();
                parts.extensions.insert(over);
                let body = body.collect().await?.to_bytes();
                if let Some(authority) = parts.uri.authority()
                    && !parts.headers.contains_key(HOST)
                {
                    parts
                        .headers
                        .insert(HOST, HeaderValue::from_str(authority.as_str())?);
                }
                parts.uri = parts
                    .uri
                    .path_and_query()
                    .map_or_else(|| Uri::from_static("/"), |path| Uri::from(path.clone()));
                service
                    .oneshot(Request::from_parts(parts, Body::from(body)))
                    .await
                    .map_err(Into::into)
            }
        });
        let ending = self.ending.filter(|_| self.ending_on.contains(&over.0));
        if let Some(ending) = ending {
            tokio::spawn(end(server, ending));
        } else if self.h2 {
            let mut builder = http2::Builder::new(TokioExecutor::new());
            if let Some(streams) = self.streams {
                builder.max_concurrent_streams(streams);
            }
            tokio::spawn(builder.serve_connection(TokioIo::new(server), serve));
        } else {
            tokio::spawn(
                http1::Builder::new()
                    .serve_connection(TokioIo::new(server), serve)
                    .with_upgrades(),
            );
        }
        Piped {
            io: TokioIo::new(client),
            h2: self.h2,
        }
    }
}

const DATA: u8 = 0x0;
const HEADERS: u8 = 0x1;
const RST_STREAM: u8 = 0x3;
const SETTINGS: u8 = 0x4;
const GOAWAY: u8 = 0x7;
const END_STREAM: u8 = 0x1;
const END_HEADERS: u8 = 0x4;

async fn end(mut io: DuplexStream, ending: Ending) -> io::Result<()> {
    let go_away = |last: u32| [last.to_be_bytes(), [0; 4]].concat();
    let mut preface = [0; 24];
    io.read_exact(&mut preface).await?;
    write(&mut io, SETTINGS, 0, 0, &[]).await?;
    match ending {
        Ending::GoAway => write(&mut io, GOAWAY, 0, 0, &go_away(0)).await?,
        Ending::Close => return Ok(()),
        Ending::GoAwayOnHeaders => {
            headers(&mut io).await?;
            write(&mut io, GOAWAY, 0, 0, &go_away(0)).await?;
        }
        Ending::Answered => {
            let stream = headers(&mut io).await?;
            // `:status: 200`, entry 8 of HPACK's static table.
            write(&mut io, HEADERS, END_HEADERS, stream, &[0x88]).await?;
            write(&mut io, DATA, END_STREAM, stream, b"{}").await?;
            return write(&mut io, GOAWAY, 0, 0, &go_away(stream)).await;
        }
        Ending::GoAwayNamingFirst(after) => {
            let stream = headers(&mut io).await?;
            write(&mut io, GOAWAY, 0, 0, &go_away(stream)).await?;
            tokio::time::sleep(after).await;
            write(&mut io, HEADERS, END_HEADERS, stream, &[0x88]).await?;
            write(&mut io, DATA, 0, stream, b"{}").await?;
        }
        Ending::GoAwayNamingSecond => {
            headers(&mut io).await?;
            let second = headers(&mut io).await?;
            write(&mut io, GOAWAY, 0, 0, &go_away(second)).await?;
        }
        Ending::ResetFirst | Ending::ResetFirstThenClose(_) => {
            let stream = headers(&mut io).await?;
            let internal_error = 0x2_u32.to_be_bytes();
            write(&mut io, RST_STREAM, 0, stream, &internal_error).await?;
            if let Ending::ResetFirstThenClose(after) = ending {
                tokio::time::sleep(after).await;
            }
            return Ok(());
        }
        Ending::AnsweredThenClosed(closed) => {
            let stream = headers(&mut io).await?;
            write(&mut io, HEADERS, END_HEADERS, stream, &[0x88]).await?;
            write(&mut io, DATA, 0, stream, b"{}").await?;
            drop(io);
            closed.notify_one();
            return Ok(());
        }
    }
    io.read_to_end(&mut Vec::new()).await?;
    Ok(())
}

/// Reads up to the first request's HEADERS, and gives its stream.
async fn headers(io: &mut DuplexStream) -> io::Result<u32> {
    loop {
        let mut header = [0; 9];
        io.read_exact(&mut header).await?;
        let length = u32::from_be_bytes([0, header[0], header[1], header[2]]);
        io.read_exact(&mut vec![0; length as usize]).await?;
        if header[3] == HEADERS {
            return Ok(
                u32::from_be_bytes([header[5], header[6], header[7], header[8]]) & 0x7fff_ffff,
            );
        }
    }
}

async fn write(
    io: &mut DuplexStream,
    kind: u8,
    flags: u8,
    stream: u32,
    payload: &[u8],
) -> io::Result<()> {
    let mut frame = (payload.len() as u32).to_be_bytes()[1..].to_vec();
    frame.extend([kind, flags]);
    frame.extend(stream.to_be_bytes());
    frame.extend(payload);
    io.write_all(&frame).await
}

/// The clients' end of a pipe.
pub struct Piped {
    io: TokioIo<DuplexStream>,
    h2: bool,
}

impl Connection for Piped {
    fn connected(&self) -> Connected {
        let connected = Connected::new();
        if self.h2 {
            connected.negotiated_h2()
        } else {
            connected
        }
    }
}

impl Read for Piped {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl Write for Piped {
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
}
