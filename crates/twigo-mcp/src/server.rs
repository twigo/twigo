//! The MCP server: each connection of an agent is an rmcp service over its
//! stream, whose calls read through the core's `Agent` of that client.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rmcp::ErrorData as McpError;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ClientNotification, ClientRequest,
    JsonObject, ListToolsResult, PaginatedRequestParams, ProtocolVersion, ServerConfig,
    ServerResult,
};
use rmcp::service::{NotificationContext, RequestContext, RoleServer};
use rmcp::{ServerHandler, Service, ServiceExt};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use twigo_core::{Agent, Core};
use twigo_ipc::{ErrorCode, IpcError};
use twigo_log::Repeats;
use twigo_panic::{Supervisor, contain, reports};
use twigo_policy::ClientId;

use crate::answer::{failed, invalid, refused};
use crate::endpoint::endpoint;
use crate::limit::Limits;
use crate::listen::listen;
use crate::tools::{self, Failure};

const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

/// Serves the agents of the person's that connect: what the connections of
/// one process share.
pub struct Server {
    core: Arc<Core>,
    limits: Limits,
    ending: CancellationToken,
    connections: TaskTracker,
}

impl Server {
    pub fn new(core: Arc<Core>) -> Arc<Self> {
        Arc::new(Self {
            core,
            limits: Limits::default(),
            ending: CancellationToken::new(),
            connections: TaskTracker::new(),
        })
    }

    /// Ends every connection and returns once each has: a call under way is
    /// cancelled, so its line of the audit log is written, which nothing else
    /// does where the process ends without dropping the runtime's tasks, as
    /// the app's does.
    pub async fn end(&self) {
        self.ending.cancel();
        self.connections.close();
        self.connections.wait().await;
    }

    /// Serves the socket at `path` for the life of the process, as a duty of
    /// its own supervisor: a panic of its loop starts it again, and past the
    /// limit the log says that no agent connects. Where the socket cannot be
    /// served it logs once and returns, and nothing else fails.
    pub async fn run(self: Arc<Self>, path: PathBuf) {
        let (_reporter, reports) = reports();
        let mut duties = Supervisor::new(reports, |fatal| {
            tracing::error!(
                duty = fatal.duty,
                "the MCP socket cannot be served any more, so no agent connects"
            );
        });
        duties.task("mcp socket", move || Arc::clone(&self).accept(path.clone()));
        duties.run().await;
    }

    async fn accept(self: Arc<Self>, path: PathBuf) {
        let mut listener = match listen(&path).await {
            Ok(listener) => listener,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "no MCP server: its socket cannot be served");
                return;
            }
        };
        let mut failures = Repeats::default();
        loop {
            match listener.accept().await {
                Ok(connection) => {
                    if let Some(followed) = failures.ended() {
                        tracing::info!(followed, "the MCP socket accepts connections again");
                    }
                    let server = Arc::clone(&self);
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "an item, one agent's connection: `serve` contains its panic and the stream's end is the item's end, which the agent sees"
                    )]
                    tokio::spawn(async move {
                        server
                            .serve(
                                connection.client.as_str(),
                                connection.session,
                                connection.stream,
                            )
                            .await;
                    });
                }
                Err(error) => {
                    if failures.failed() {
                        tracing::warn!(%error, "the MCP socket could not accept a connection");
                    }
                    tokio::time::sleep(ACCEPT_PAUSE).await;
                }
            }
        }
    }

    /// Serves one connection of the client `client` over `stream` until the
    /// stream ends, in the session `session` of the `twigo mcp` process that
    /// made it, which its other connections share. A client text that is no
    /// client id is served too, and every call of it answers that the agent
    /// is not connected, as the audit log records.
    pub async fn serve<S>(self: &Arc<Self>, client: &str, session: u64, stream: S)
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        let client = client.parse::<ClientId>().ok();
        let handler = Audited(Handler {
            server: Arc::clone(self),
            client,
            agent: match client {
                Some(id) => self.core.agent(id, session),
                None => self.core.stranger(session),
            },
        });
        tracing::debug!(session, "an MCP connection opened");
        let served = self
            .connections
            .track_future(contain("mcp connection", async {
                match handler
                    .serve_with_ct(stream, self.ending.child_token())
                    .await
                {
                    Ok(running) => Some(running.waiting().await),
                    Err(_) => None,
                }
            }))
            .await;
        match served {
            Ok(Some(Ok(_))) => tracing::debug!(session, "an MCP connection ended"),
            Ok(Some(Err(_))) => {
                tracing::error!(session, "an MCP connection's service ended on a panic");
            }
            Ok(None) => tracing::debug!(session, "an MCP connection ended before it began"),
            Err(_) => {}
        }
    }
}

/// The server of `core` and the place of the MCP socket of the app with the
/// Tauri identifier `identifier`, `explicit` where the build honours an
/// override of the path (`endpoint`): the app runs it as a duty of its own,
/// `server.run(path)`. Where the socket has no place it warns and the app
/// goes on without MCP.
pub fn server_for(
    identifier: &str,
    explicit: Option<PathBuf>,
    core: &Arc<Core>,
) -> Option<(Arc<Server>, PathBuf)> {
    match endpoint(identifier, explicit) {
        Ok(path) => Some((Server::new(Arc::clone(core)), path)),
        Err(error) => {
            tracing::warn!(%error, "no MCP server: its socket has no place");
            None
        }
    }
}

/// Set by `Handler::call_tool` on its request's extensions, to tell whether
/// the call got as far as the handler.
#[derive(Clone, Default)]
struct Reached(Arc<AtomicBool>);

/// A connection's service: the handler, and the audit line of each call that
/// rmcp refuses before the handler is called, as it does where the call's
/// protocol metadata is missing or names a version the server does not serve.
struct Audited(Handler);

impl Service<RoleServer> for Audited {
    async fn handle_request(
        &self,
        request: ClientRequest,
        mut context: RequestContext<RoleServer>,
    ) -> Result<ServerResult, McpError> {
        let Some((tool, named)) = called(&request) else {
            return Service::handle_request(&self.0, request, context).await;
        };
        let reached = Reached::default();
        context.extensions.insert(reached.clone());
        let answered = Service::handle_request(&self.0, request, context).await;
        if answered.is_err() && !reached.0.load(Ordering::Relaxed) {
            self.0
                .agent
                .refused(&tool, named.as_deref(), ErrorCode::McpInvalidArgument);
        }
        answered
    }

    async fn handle_notification(
        &self,
        notification: ClientNotification,
        context: NotificationContext<RoleServer>,
    ) -> Result<(), McpError> {
        Service::handle_notification(&self.0, notification, context).await
    }

    fn get_info(&self) -> ServerConfig {
        Service::get_info(&self.0)
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Service::supported_protocol_versions(&self.0)
    }
}

/// The tool and the context that a `tools/call` names, as far as its text
/// goes: rmcp takes one whose params fit no call for a custom request.
fn called(request: &ClientRequest) -> Option<(String, Option<String>)> {
    let (tool, arguments) = match request {
        ClientRequest::CallToolRequest(call) => {
            (call.params.name.to_string(), call.params.arguments.as_ref())
        }
        ClientRequest::CustomRequest(custom) if custom.method == "tools/call" => {
            let params = custom.params.as_ref().and_then(Value::as_object);
            (
                params
                    .and_then(|params| params.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                params
                    .and_then(|params| params.get("arguments"))
                    .and_then(Value::as_object),
            )
        }
        _ => return None,
    };
    Some((tool, named_context(arguments).map(str::to_owned)))
}

fn named_context(arguments: Option<&JsonObject>) -> Option<&str> {
    arguments?.get("context").and_then(Value::as_str)
}

struct Handler {
    server: Arc<Server>,
    client: Option<ClientId>,
    agent: Agent,
}

impl ServerHandler for Handler {
    fn get_info(&self) -> ServerConfig {
        tools::config()
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(tools::listed()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        if let Some(Reached(reached)) = context.extensions.get::<Reached>() {
            reached.store(true, Ordering::Relaxed);
        }
        let arguments = request.arguments.unwrap_or_default();
        let context_name = named_context(Some(&arguments));
        let entry = tools::named(&request.name).inspect_err(|_| {
            self.agent
                .refused(&request.name, context_name, ErrorCode::McpInvalidArgument);
        })?;
        let Some(client) = self.client else {
            self.agent
                .refused(&request.name, context_name, ErrorCode::McpNotConnected);
            return Ok(refused(&IpcError::mcp_not_connected()).into());
        };
        if !self.server.limits.take(client) {
            self.agent
                .refused(&request.name, context_name, ErrorCode::McpRateLimited);
            return Ok(failed(
                ErrorCode::McpRateLimited,
                "too many calls in a short time; wait a moment and call again",
            )
            .into());
        }
        let called = contain("mcp call", entry.call(&self.agent, &arguments));
        // The call is polled first, so a cancel that arrived before it began
        // still finds its audit line, which the dropped call writes. rmcp
        // 3.12.1 drops the answer to a call its agent cancelled (`service.rs`
        // L1756-L1761, L1600-L1602), so the agent reads this one only where
        // the server ended as Twigo quit.
        let called = tokio::select! {
            biased;
            called = called => called,
            () = context.ct.cancelled() => {
                return Ok(failed(
                    ErrorCode::McpNotRunning,
                    "Twigo closed while this call ran; open Twigo and call again",
                )
                .into());
            }
        };
        match called {
            Ok(Ok(value)) => Ok(CallToolResult::structured(value).into()),
            Ok(Err(Failure::Arguments(message))) => {
                self.agent
                    .refused(&request.name, context_name, ErrorCode::McpInvalidArgument);
                Ok(invalid(&message).into())
            }
            Ok(Err(Failure::Core(error))) => Ok(refused(&error).into()),
            Err(_) => Ok(refused(&IpcError::panicked("this call")).into()),
        }
    }
}
