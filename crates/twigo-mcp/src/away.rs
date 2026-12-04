//! What `twigo mcp` answers while no Twigo serves the socket: the handshake,
//! the tool list and `ping`, by rmcp and the functions the app answers them
//! by, and every call as a refusal that says to open Twigo.

use std::path::Path;

use rmcp::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, ListToolsResult, PaginatedRequestParams, ServerConfig,
};
use rmcp::service::{RequestContext, RoleServer};
use serde::Deserialize;
use serde::de::IgnoredAny;
use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, DuplexStream,
    copy, duplex, split,
};
use tokio::net::UnixStream;
use tokio::time::timeout;
use twigo_ipc::ErrorCode;

use crate::answer::failed;
use crate::shim::{GRACE, ShimError, reach};
use crate::tools;

const BUFFER: usize = 1 << 20;

const CHUNK: usize = 8 << 10;

struct Away;

impl ServerHandler for Away {
    fn get_info(&self) -> ServerConfig {
        tools::config()
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, rmcp::ErrorData> {
        Ok(ListToolsResult::with_all_items(tools::listed()))
    }

    async fn call_tool(
        &self,
        _request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, rmcp::ErrorData> {
        Ok(failed(
            ErrorCode::McpNotRunning,
            "Twigo is not running; open Twigo and call again",
        )
        .into())
    }
}

/// The app's stream, and what the agent sent that the app has to hear first.
pub(crate) struct Handover {
    pub(crate) stream: UnixStream,
    /// The agent's `initialize` and `notifications/initialized`, which only
    /// the eras with a handshake have sent: the app never saw them.
    pub(crate) initialize: Option<Vec<u8>>,
    pub(crate) initialized: Option<Vec<u8>>,
    /// The line that found the app, or nothing where the app was there first.
    pub(crate) request: Vec<u8>,
}

impl Handover {
    pub(crate) fn of(stream: UnixStream) -> Self {
        Self {
            stream,
            initialize: None,
            initialized: None,
            request: Vec::new(),
        }
    }
}

#[derive(Default, Deserialize)]
struct Head<'a> {
    #[serde(borrow)]
    method: Option<&'a str>,
    id: Option<IgnoredAny>,
}

/// Answers the lines of `input` on `output` until a request finds the app's
/// socket served, and hands the app over; or until `input` ends.
pub(crate) async fn answer<I, O>(
    path: &Path,
    user: u32,
    input: &mut BufReader<I>,
    output: &mut O,
) -> Result<Option<Handover>, ShimError>
where
    I: AsyncRead + Unpin,
    O: AsyncWrite + Unpin,
{
    let (agent, service) = duplex(BUFFER);
    let serving = async {
        if let Ok(running) = rmcp::serve_server(Away, service).await {
            let _ = running.waiting().await;
        }
    };
    let (handover, ()) = tokio::join!(relay(path, user, input, output, agent), serving);
    handover
}

/// Feeds the agent's lines to the server over `agent` and its answers to
/// `output`. Whatever ends it, the answers already given come out first.
async fn relay<I, O>(
    path: &Path,
    user: u32,
    input: &mut BufReader<I>,
    output: &mut O,
    agent: DuplexStream,
) -> Result<Option<Handover>, ShimError>
where
    I: AsyncRead + Unpin,
    O: AsyncWrite + Unpin,
{
    let (mut answers, mut to_server) = split(agent);
    let mut line = Vec::new();
    let mut initialize = None;
    let mut initialized = None;
    let mut chunk = [0; CHUNK];
    let handover = async {
        loop {
            tokio::select! {
                read = input.read_until(b'\n', &mut line) => {
                    if read.map_err(ShimError::Io)? == 0 || !line.ends_with(b"\n") {
                        return Ok(None);
                    }
                    let head: Head = serde_json::from_slice(&line).unwrap_or_default();
                    if head.method.is_some() && head.id.is_some()
                        && let Some(stream) = reach(path, user).await?
                    {
                        return Ok(Some(Handover {
                            stream,
                            initialize,
                            initialized,
                            request: std::mem::take(&mut line),
                        }));
                    }
                    match head.method {
                        Some("initialize") => initialize = Some(line.clone()),
                        Some("notifications/initialized") => initialized = Some(line.clone()),
                        _ => {}
                    }
                    to_server.write_all(&line).await.map_err(ShimError::Io)?;
                    line.clear();
                }
                read = answers.read(&mut chunk) => {
                    let read = read.map_err(ShimError::Io)?;
                    if read == 0 {
                        return Err(ShimError::Closed);
                    }
                    output.write_all(&chunk[..read]).await.map_err(ShimError::Io)?;
                    output.flush().await.map_err(ShimError::Io)?;
                }
            }
        }
    }
    .await;
    let _ = to_server.shutdown().await;
    let _ = timeout(GRACE, copy(&mut answers, output)).await;
    let _ = output.flush().await;
    handover
}
