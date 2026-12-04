//! The MCP server: each connection of an agent is an rmcp service over its
//! stream, whose calls read through the core's `Agent` of that client.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rmcp::ErrorData as McpError;
use rmcp::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, ListToolsResult, PaginatedRequestParams, ServerConfig,
};
use rmcp::service::{RequestContext, RoleServer};
use tokio::io::{AsyncRead, AsyncWrite};
use twigo_core::{Agent, Core};
use twigo_ipc::{ErrorCode, IpcError};
use twigo_panic::contain;
use twigo_policy::ClientId;

use crate::answer::{answered, failed, refused};
use crate::limit::Limits;
use crate::tools::{self, Failure};

/// Serves the agents of the person's that connect: what the connections of
/// one process share.
pub struct Server {
    core: Arc<Core>,
    limits: Limits,
    sessions: AtomicU64,
}

impl Server {
    pub fn new(core: Arc<Core>) -> Arc<Self> {
        Arc::new(Self {
            core,
            limits: Limits::default(),
            sessions: AtomicU64::new(0),
        })
    }

    /// Serves one connection of the client `client` over `stream` until the
    /// stream ends. A client text that is no client id is served too, and
    /// every call of it answers that the agent is not connected.
    pub async fn serve<S>(self: &Arc<Self>, client: &str, stream: S)
    where
        S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        let session = self.sessions.fetch_add(1, Ordering::Relaxed) + 1;
        let handler = Handler {
            server: Arc::clone(self),
            agent: client
                .parse::<ClientId>()
                .ok()
                .map(|id| (id, self.core.agent(id, session))),
        };
        tracing::debug!(session, "an MCP connection opened");
        let served = contain("mcp connection", async {
            match rmcp::serve_server(handler, stream).await {
                Ok(running) => Some(running.waiting().await),
                Err(_) => None,
            }
        })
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
    agent: Option<(ClientId, Agent)>,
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
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let Some(entry) = tools::find(&request.name) else {
            return Err(McpError::invalid_params(
                format!("unknown tool {}", request.name),
                None,
            ));
        };
        let Some((client, agent)) = &self.agent else {
            return Ok(refused(&IpcError::mcp_not_connected()).into());
        };
        if !self.server.limits.take(*client) {
            return Ok(failed(
                ErrorCode::McpRateLimited,
                "too many calls in a short time; wait a moment and call again",
            )
            .into());
        }
        let arguments = request.arguments.unwrap_or_default();
        match contain("mcp call", entry.call(agent, &arguments)).await {
            Ok(Ok(value)) => Ok(answered(entry, &arguments, value).into()),
            Ok(Err(Failure::Arguments(message))) => Err(McpError::invalid_params(message, None)),
            Ok(Err(Failure::Core(error))) => Ok(refused(&error).into()),
            Err(_) => Ok(refused(&IpcError::panicked("this call")).into()),
        }
    }
}
