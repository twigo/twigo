//! The MCP server: each connection of an agent is an rmcp service over its
//! stream, whose calls read through the core's `Agent` of that client.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rmcp::ErrorData as McpError;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ListToolsResult,
    PaginatedRequestParams, ServerConfig,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ServerHandler, ServiceExt};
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
        let handler = Handler {
            server: Arc::clone(self),
            client,
            agent: match client {
                Some(id) => self.core.agent(id, session),
                None => self.core.stranger(session),
            },
        };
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
        let arguments = request.arguments.unwrap_or_default();
        let context_name = arguments.get("context").and_then(Value::as_str);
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
        // still finds its audit line, which the dropped call writes.
        let called = tokio::select! {
            biased;
            called = called => called,
            () = context.ct.cancelled() => {
                return Err(McpError::internal_error("the agent cancelled this call", None));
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
