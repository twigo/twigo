//! The gate in every actor's clients (ARCHITECTURE 6.4): a request the policy
//! blocks ends at the top of the stack, before a credential plugin runs or a
//! stream's permit is taken, and one that passed is checked again just above
//! the socket, since a mode may change while it waits below. A run's stop is
//! asked at both, so nothing that waits between them goes out after it.

use std::future::{Future, pending, poll_fn, ready};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::task::{Context, Poll};

use http::{Request, Response, StatusCode};
use tokio::sync::watch;
use tower::{BoxError, Layer, Service};
use twigo_ipc::{Blocked, Mode, RequestClass};

use crate::{Actor, Approval, Attributes, ClusterDigest, Connection, Policy, Server};

/// An actor's way through the policy on one context.
#[derive(Clone)]
pub struct Gate {
    policy: Arc<Policy>,
    context: Arc<str>,
    actor: Actor,
    /// What the context's connection was when the gate was made: its clients
    /// reach that, whatever the name means later.
    connection: Option<Connection>,
    /// The cluster its clients reach, which an MCP client's grant must
    /// name: none until the clients built with it say.
    cluster: Option<ClusterDigest>,
    /// What it lets through for every request of its clients, beside the
    /// approval a request carries: the writes of the plan they run, which
    /// the person confirmed ([`Steward::planned`](crate::Steward::planned)).
    approvals: Arc<[Approval]>,
    /// The stop of the run its clients send for, where it holds back what
    /// they send ([`Gate::until`]).
    stop: Option<Stopping>,
}

/// How a run is told to stop: an extension of each request of
/// [`Gate::until`], for what one still waits for below the second check.
#[derive(Clone)]
pub struct Stopping(watch::Receiver<bool>);

impl Stopping {
    /// Ends once the run is told to stop, which a sender that is gone never
    /// does.
    pub async fn heard(mut self) {
        if self.0.wait_for(|stop| *stop).await.is_err() {
            pending::<()>().await;
        }
    }
}

/// What a request of [`Gate::until`] ends with once the run is stopped: it
/// never reached the server, or it is a read whose answer nobody waits for.
#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("Twigo was told to stop before it sent this")]
pub struct Stopped;

impl Gate {
    pub(crate) fn new(
        policy: Arc<Policy>,
        context: &str,
        actor: Actor,
        connection: Option<Connection>,
    ) -> Self {
        Self {
            connection,
            cluster: None,
            policy,
            context: context.into(),
            actor,
            approvals: Arc::new([]),
            stop: None,
        }
    }

    /// The same gate, with `approvals` for every request of its clients.
    pub(crate) fn approving(&self, approvals: Vec<Approval>) -> Self {
        Self {
            approvals: approvals.into(),
            ..self.clone()
        }
    }

    pub(crate) fn context(&self) -> &str {
        &self.context
    }

    /// The gate of the tools and tests that own the clusters they reach.
    #[cfg(any(test, feature = "test-util"))]
    pub fn unrestricted() -> Self {
        let gate = Policy::open().gate("", Actor::Ui);
        gate.approving(vec![Approval::every("")])
    }

    /// The same gate, for clients that reach `cluster`.
    pub fn reaching(&self, cluster: ClusterDigest) -> Self {
        Self {
            cluster: Some(cluster),
            ..self.clone()
        }
    }

    /// The same context's gate for another actor, with no approval.
    pub fn of(&self, actor: Actor) -> Self {
        Self {
            actor,
            approvals: Arc::new([]),
            ..self.clone()
        }
    }

    /// The same gate, whose clients send nothing more once `stop` says so:
    /// what has not gone out is given up at once with [`Stopped`], and so is
    /// a read that went out; anything else that went out is waited for, as
    /// only its answer says what the server did.
    pub fn until(&self, stop: watch::Receiver<bool>) -> Self {
        Self {
            stop: Some(Stopping(stop)),
            ..self.clone()
        }
    }

    fn stopped(&self) -> bool {
        (self.stop.as_ref()).is_some_and(|Stopping(stop)| *stop.borrow())
    }

    pub fn actor(&self) -> Actor {
        self.actor
    }

    /// What its clients reach: the context's connection as it was when the
    /// gate was made.
    pub fn connection(&self) -> Option<Connection> {
        self.connection
    }

    pub fn layer(&self) -> GateLayer {
        GateLayer(self.clone())
    }

    pub fn recheck(&self) -> RecheckLayer {
        RecheckLayer(self.clone())
    }

    /// What it reads of `request`, with what its clients' context is known
    /// to serve itself.
    pub fn attributes<B>(&self, request: &Request<B>) -> Attributes {
        Attributes::served(request, |group, version| self.served(group, version))
    }

    /// Who serves `group/version` for its clients, as last read in the
    /// last 5 minutes.
    pub fn served(&self, group: &str, version: &str) -> Option<Server> {
        let served = self.policy.served();
        served.get(&self.context, self.connection, group, version)
    }

    /// Keeps who serves `group/version` for its clients, as read.
    pub fn keep(&self, group: &str, version: &str, server: Server) {
        let served = self.policy.served();
        served.keep(&self.context, self.connection, group, version, server);
    }

    /// What the gate decides of a request of `attributes` of its clients
    /// with its own approvals, with no audit line and no grant's use noted:
    /// a check before anything is sent. Says the mode it would let the
    /// request through in.
    pub fn weigh(&self, attributes: &Attributes) -> Result<Mode, Box<Blocked>> {
        self.policy.authorize_built(
            &self.context,
            self.connection,
            self.cluster,
            attributes,
            self.actor,
            self.approvals.iter(),
        )
    }

    /// Whether the request may go on with the approval it carries and the
    /// gate's; `sending` where it goes out next, where the audit log notes
    /// what it lets through, and the grant that let an MCP client's read
    /// through notes its use.
    fn check(&self, read: &Read, sending: bool) -> Result<(), BoxError> {
        let attributes = &read.attributes;
        let decided = self.policy.authorize_built(
            &self.context,
            self.connection,
            self.cluster,
            attributes,
            self.actor,
            read.approval.iter().chain(self.approvals.iter()),
        );
        let audit = self.policy.audit();
        match decided {
            Ok(mode) => {
                if sending {
                    audit.request(&self.context, self.actor, attributes, mode, None);
                    if let Actor::Mcp(client) = self.actor {
                        self.policy.used(client, &self.context);
                    }
                }
                Ok(())
            }
            Err(blocked) => {
                audit.request(
                    &self.context,
                    self.actor,
                    attributes,
                    blocked.mode,
                    Some(blocked.reason),
                );
                Err(BoxError::from(*blocked))
            }
        }
    }
}

/// What the top of the stack read of the request, for the check below, where
/// its path has the server's prefix and it may have waited: its attributes
/// and the approval it carries, which a relock meanwhile overrules.
struct Read {
    attributes: Attributes,
    approval: Option<Approval>,
    /// Whether it passed that check and the server may have taken it.
    sent: AtomicBool,
}

impl Read {
    /// Whether a stop has to wait for its answer.
    fn is_due(&self) -> bool {
        let reads = matches!(
            self.attributes.class,
            RequestClass::Read | RequestClass::SecretRead
        );
        !reads && self.sent.load(Relaxed)
    }
}

type Answer<R> = Pin<Box<dyn Future<Output = Result<R, BoxError>> + Send>>;

/// The `answer` to what `read` is of, or [`Stopped`] once `stop` is heard and
/// its answer is not due. The layers between the two checks run as `answer` is
/// polled, so what they did is known each time it is not ready.
async fn until<R>(
    answer: impl Future<Output = Result<R, BoxError>>,
    read: Arc<Read>,
    stop: Stopping,
) -> Result<R, BoxError> {
    let mut answer = pin!(answer);
    let mut heard = pin!(stop.heard());
    let mut stopped = false;
    poll_fn(|cx| {
        if let Poll::Ready(answer) = answer.as_mut().poll(cx) {
            return Poll::Ready(answer);
        }
        stopped = stopped || heard.as_mut().poll(cx).is_ready();
        if stopped && !read.is_due() {
            return Poll::Ready(Err(Stopped.into()));
        }
        Poll::Pending
    })
    .await
}

/// Goes at the top of a client's stack, where the path starts at the API
/// server's root.
#[derive(Clone)]
pub struct GateLayer(Gate);

impl<S> Layer<S> for GateLayer {
    type Service = Gated<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Gated {
            gate: self.0.clone(),
            inner,
        }
    }
}

#[derive(Clone)]
pub struct Gated<S> {
    gate: Gate,
    inner: S,
}

impl<S, B> Service<Request<B>> for Gated<S>
where
    S: Service<Request<B>>,
    S::Error: Into<BoxError>,
    S::Future: Send + 'static,
    S::Response: Send + 'static,
{
    type Response = S::Response;
    type Error = BoxError;
    type Future = Answer<S::Response>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        self.inner.poll_ready(cx).map_err(Into::into)
    }

    fn call(&mut self, mut request: Request<B>) -> Self::Future {
        if self.gate.stopped() {
            return Box::pin(ready(Err(Stopped.into())));
        }
        let read = Arc::new(Read {
            attributes: self.gate.attributes(&request),
            approval: request.extensions().get::<Approval>().cloned(),
            sent: AtomicBool::new(false),
        });
        if let Err(blocked) = self.gate.check(&read, false) {
            return Box::pin(ready(Err(blocked)));
        }
        let stop = self.gate.stop.clone();
        let extensions = request.extensions_mut();
        extensions.insert(Arc::clone(&read));
        if let Some(stop) = &stop {
            extensions.insert(stop.clone());
        }
        let answer = self.inner.call(request);
        let answer = async move { answer.await.map_err(Into::into) };
        match stop {
            Some(stop) => Box::pin(until(answer, read, stop)),
            None => Box::pin(answer),
        }
    }
}

/// Goes as low in the stack as it can, below whatever a request waits for.
#[derive(Clone)]
pub struct RecheckLayer(Gate);

impl<S> Layer<S> for RecheckLayer {
    type Service = Rechecked<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Rechecked {
            gate: self.0.clone(),
            inner,
        }
    }
}

#[derive(Clone)]
pub struct Rechecked<S> {
    gate: Gate,
    inner: S,
}

impl<S, B, R> Service<Request<B>> for Rechecked<S>
where
    S: Service<Request<B>, Response = Response<R>>,
    S::Error: Into<BoxError>,
    S::Future: Send + 'static,
    R: Send + 'static,
{
    type Response = Response<R>;
    type Error = BoxError;
    type Future = Answer<Response<R>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        self.inner.poll_ready(cx).map_err(Into::into)
    }

    fn call(&mut self, request: Request<B>) -> Self::Future {
        if self.gate.stopped() {
            return Box::pin(ready(Err(Stopped.into())));
        }
        let read = request
            .extensions()
            .get::<Arc<Read>>()
            .expect("the gate at the top of the stack read the request");
        if let Err(blocked) = self.gate.check(read, true) {
            return Box::pin(ready(Err(blocked)));
        }
        let read = Arc::clone(read);
        read.sent.store(true, Relaxed);
        let answer = self.inner.call(request);
        Box::pin(async move {
            let answer = answer.await.map_err(Into::into)?;
            // The server turned it away, and it may wait for another
            // credential before it goes again.
            if answer.status() == StatusCode::UNAUTHORIZED {
                read.sent.store(false, Relaxed);
            }
            Ok(answer)
        })
    }
}
