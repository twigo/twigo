//! What `twigo mcp` answers while no Twigo serves the socket: the handshake,
//! the tool list and `ping`, by rmcp and the functions the app answers them
//! by, and every call as a refusal that says to open Twigo.

use std::path::Path;

use rmcp::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, ListToolsResult, PaginatedRequestParams, ServerConfig,
};
use rmcp::service::{RequestContext, RoleServer};
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
    DuplexStream, copy, duplex, split,
};
use tokio::net::UnixStream;
use tokio::time::timeout;
use twigo_ipc::ErrorCode;

use crate::answer::{failed, invalid};
use crate::said::{Head, Said};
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
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, rmcp::ErrorData> {
        let entry = tools::named(&request.name)?;
        if let Err(reason) = entry.check(&request.arguments.unwrap_or_default()) {
            return Ok(invalid(&reason).into());
        }
        Ok(failed(
            ErrorCode::McpNotRunning,
            "Twigo is not running; open Twigo and call again",
        )
        .into())
    }
}

/// The app's stream, and the line that found it.
pub(crate) struct Handover {
    pub(crate) stream: UnixStream,
    /// Nothing where the app was there first.
    pub(crate) request: Vec<u8>,
}

impl Handover {
    pub(crate) fn of(stream: UnixStream) -> Self {
        Self {
            stream,
            request: Vec::new(),
        }
    }
}

/// Answers the lines of `input` on `output` until a request finds the app's
/// socket served, and hands the app over; or until `input` ends. A server
/// that begins after an app has gone hears first what the app had heard of
/// the agent in `said`, and answers the requests the app left. `line` holds
/// what has been read of the next line.
pub(crate) async fn answer<I, O>(
    path: &Path,
    user: u32,
    said: &mut Said,
    input: &mut BufReader<I>,
    line: &mut Vec<u8>,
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
    let (handover, ()) = tokio::join!(relay(path, user, said, input, line, output, agent), serving);
    handover
}

/// Feeds the agent's lines to the server over `agent` and its answers to
/// `output`. Whatever ends it, the answers already given come out first.
async fn relay<I, O>(
    path: &Path,
    user: u32,
    said: &mut Said,
    input: &mut BufReader<I>,
    line: &mut Vec<u8>,
    output: &mut O,
    agent: DuplexStream,
) -> Result<Option<Handover>, ShimError>
where
    I: AsyncRead + Unpin,
    O: AsyncWrite + Unpin,
{
    let (answers, mut to_server) = split(agent);
    let mut answers = BufReader::new(answers);
    let mut chunk = [0; CHUNK];
    let handover = async {
        replay(said, &mut to_server, &mut answers).await?;
        loop {
            tokio::select! {
                read = input.read_until(b'\n', &mut *line) => {
                    if read.map_err(ShimError::Io)? == 0 || !line.ends_with(b"\n") {
                        return Ok(None);
                    }
                    let head = Head::of(line);
                    if head.method.is_some() && head.id.is_some()
                        && let Some(stream) = reach(path, user).await?
                    {
                        return Ok(Some(Handover {
                            stream,
                            request: std::mem::take(line),
                        }));
                    }
                    said.heard(&head, line, true);
                    to_server.write_all(line).await.map_err(ShimError::Io)?;
                    line.clear();
                }
                read = answers.read(&mut chunk) => {
                    let read = read.map_err(ShimError::Io)?;
                    if read == 0 {
                        return Err(ShimError::Away);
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

/// Tells a server that begins after an app has gone what the app had heard:
/// the `initialize`, whose answer the agent has, and then the requests the app
/// left unanswered, which this server answers. rmcp takes the `initialized`
/// notification as any other and serves requests without it.
async fn replay(
    said: &mut Said,
    to_server: &mut (impl AsyncWrite + Unpin),
    answers: &mut (impl AsyncBufRead + Unpin),
) -> Result<(), ShimError> {
    if let Some(initialize) = &mut said.initialize {
        to_server
            .write_all(initialize.line())
            .await
            .map_err(ShimError::Io)?;
        if initialize.answered {
            let read = answers
                .read_until(b'\n', &mut Vec::new())
                .await
                .map_err(ShimError::Io)?;
            if read == 0 {
                return Err(ShimError::Away);
            }
        }
        initialize.answered = true;
    }
    for request in said.take_unanswered() {
        to_server
            .write_all(&request.line)
            .await
            .map_err(ShimError::Io)?;
    }
    Ok(())
}
