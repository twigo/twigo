//! The gate in every actor's clients (ARCHITECTURE 6.4): a request the policy
//! blocks ends at the top of the stack, before a credential plugin runs or a
//! stream's permit is taken, and one that passed is checked again just above
//! the socket, since a mode may change while it waits below.

use std::future::{Future, ready};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use http::Request;
use tower::{BoxError, Layer, Service};
use twigo_ipc::{Blocked, Mode};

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
}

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
#[derive(Clone)]
struct Read {
    attributes: Arc<Attributes>,
    approval: Option<Approval>,
}

type Answer<R> = Pin<Box<dyn Future<Output = Result<R, BoxError>> + Send>>;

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
        let read = Read {
            attributes: Arc::new(self.gate.attributes(&request)),
            approval: request.extensions().get::<Approval>().cloned(),
        };
        if let Err(blocked) = self.gate.check(&read, false) {
            return Box::pin(ready(Err(blocked)));
        }
        request.extensions_mut().insert(read);
        let answer = self.inner.call(request);
        Box::pin(async move { answer.await.map_err(Into::into) })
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

impl<S, B> Service<Request<B>> for Rechecked<S>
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

    fn call(&mut self, request: Request<B>) -> Self::Future {
        let read = request
            .extensions()
            .get::<Read>()
            .expect("the gate at the top of the stack read the request");
        if let Err(blocked) = self.gate.check(read, true) {
            return Box::pin(ready(Err(blocked)));
        }
        let answer = self.inner.call(request);
        Box::pin(async move { answer.await.map_err(Into::into) })
    }
}
