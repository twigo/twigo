//! Retries of a request the server never processed (ARCHITECTURE 3.2).
//! RFC 9113 8.7 lets a client retry those, whatever their method: streams
//! above the last one a GOAWAY names, and streams refused with
//! REFUSED_STREAM. hyper retries neither.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use h2::Reason;
use http::{Request, Response};
use kube::client::Body;
use tower::{BoxError, Layer, Service, ServiceExt};

use crate::errors::find;

/// How often a request goes again on a new connection after a GOAWAY. The API
/// server closes the connection of each credential it rejects, so requests
/// that go together may meet a few in a row.
const AFTER_GOAWAY: usize = 5;

#[derive(Clone, Copy)]
pub struct RetryLayer;

impl<S> Layer<S> for RetryLayer {
    type Service = Retry<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Retry(inner)
    }
}

#[derive(Clone)]
pub struct Retry<S>(S);

impl<S, R> Service<Request<Body>> for Retry<S>
where
    S: Service<Request<Body>, Response = Response<R>> + Clone + Send + 'static,
    S::Future: Send,
    S::Error: Into<BoxError>,
    R: Send + 'static,
{
    type Response = Response<R>;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, BoxError>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        // Readiness is the inner service's, awaited per attempt.
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: Request<Body>) -> Self::Future {
        let inner = self.0.clone();
        Box::pin(async move {
            let mut request = request;
            let mut tried = 0;
            loop {
                let again = copy(&request);
                let error = match inner.clone().oneshot(request).await.map_err(Into::into) {
                    Err(error) if tried < retries(&*error) => error,
                    done => return done,
                };
                request = again.ok_or(error)?;
                tried += 1;
            }
        })
    }
}

/// None for a streamed body, which cannot be sent twice; kube buffers every
/// body it builds.
pub(super) fn copy(request: &Request<Body>) -> Option<Request<Body>> {
    let mut copy = Request::new(request.body().try_clone()?);
    *copy.method_mut() = request.method().clone();
    *copy.uri_mut() = request.uri().clone();
    *copy.version_mut() = request.version();
    *copy.headers_mut() = request.headers().clone();
    *copy.extensions_mut() = request.extensions().clone();
    Some(copy)
}

/// How often a request that failed so may go again: never, unless the server
/// did not process it. h2 gives the GOAWAY as their error only to the streams
/// above its last stream id, whatever its code, and to those opened after it;
/// the streams below run on until they end or the connection closes under them.
fn retries(error: &(dyn std::error::Error + 'static)) -> usize {
    match find::<h2::Error>(error).filter(|h2| h2.is_remote()) {
        Some(h2) if h2.is_go_away() => AFTER_GOAWAY,
        Some(h2) if h2.is_reset() && h2.reason() == Some(Reason::REFUSED_STREAM) => 1,
        _ => 0,
    }
}
