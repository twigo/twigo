//! The credential Twigo gets on each request (ARCHITECTURE 6.2): its token
//! as the bearer, a plugin's certificate offered at the next handshake, and
//! on a 401 the provider's rejection and, when that gets another
//! credential, one retry, but for a request that takes only a kept
//! credential, which leaves the 401 to those that may get another.
//! client-go only refreshes for the next request
//! (`plugin/pkg/client/auth/exec/exec.go`, `RoundTrip`).
//!
//! Over clients that others replaced (3.2) a request takes only a kept
//! credential, one that waited for another included: the kubeconfig may name
//! their provider no more, and whoever asked may ask over the next ones.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use http::header::AUTHORIZATION;
use http::{HeaderValue, Request, Response, StatusCode};
use kube::client::Body;
use secrecy::ExposeSecret;
use tower::{BoxError, Layer, Service, ServiceExt};

use super::connections::Connections;
use super::identity::Identity;
use super::retry::copy;
use crate::credentials::{Credential, CredentialError, Getting, Provider};

#[derive(Clone)]
pub struct AuthLayer {
    provider: Provider,
    identity: Arc<Identity>,
    connections: Connections,
    getting: Getting,
}

impl AuthLayer {
    pub fn new(
        provider: Provider,
        identity: Arc<Identity>,
        connections: Connections,
        getting: Getting,
    ) -> Self {
        Self {
            provider,
            identity,
            connections,
            getting,
        }
    }

    fn takes_only_kept(&self) -> bool {
        self.getting == Getting::Kept || self.connections.are_abandoned()
    }

    async fn credential(&self) -> Result<Arc<Credential>, BoxError> {
        if self.getting == Getting::Kept {
            return self.provider.credential(Getting::Kept).await;
        }
        tokio::select! {
            biased;
            () = self.connections.abandoned() => {
                let kept = self.provider.credential(Getting::Kept).await;
                kept.map_err(|_| CredentialError::Replaced.into())
            }
            credential = self.provider.credential(self.getting) => credential,
        }
    }

    async fn authorize<B>(&self, request: &mut Request<B>) -> Result<Arc<Credential>, BoxError> {
        let credential = self.credential().await?;
        if let Some(token) = &credential.token {
            let mut value = HeaderValue::try_from(format!("Bearer {}", token.expose_secret()))?;
            value.set_sensitive(true);
            request.headers_mut().insert(AUTHORIZATION, value);
        }
        self.identity.offer(&credential)?;
        Ok(credential)
    }
}

impl<S> Layer<S> for AuthLayer {
    type Service = Auth<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Auth {
            layer: self.clone(),
            inner,
        }
    }
}

#[derive(Clone)]
pub struct Auth<S> {
    layer: AuthLayer,
    inner: S,
}

impl<S, R> Service<Request<Body>> for Auth<S>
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

    fn call(&mut self, mut request: Request<Body>) -> Self::Future {
        let layer = self.layer.clone();
        let inner = self.inner.clone();
        Box::pin(async move {
            // Before the body is sent, which takes its bytes.
            let again = copy(&request);
            let used = layer.authorize(&mut request).await?;
            let response = inner.clone().oneshot(request).await.map_err(Into::into)?;
            if response.status() != StatusCode::UNAUTHORIZED || layer.takes_only_kept() {
                return Ok(response);
            }
            layer.provider.reject(&used);
            let Some(mut again) = again else {
                return Ok(response);
            };
            let next = layer.authorize(&mut again).await?;
            if Arc::ptr_eq(&next, &used) {
                return Ok(response);
            }
            // Its body holds a stream's permit, which the retry may need: the
            // proxy's budget refuses rather than waits.
            drop(response);
            inner.oneshot(again).await.map_err(Into::into)
        })
    }
}
