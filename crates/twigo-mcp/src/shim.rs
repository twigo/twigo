use std::io;
use std::path::Path;
use std::time::Duration;

use nix::unistd::Uid;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::runtime::Builder;
use tokio::time::timeout;

use crate::away::{self, Handover};
use crate::client::ClientText;
use crate::preamble;
use crate::said::Said;

/// How long the shim waits for the app to answer what was in flight once the
/// agent's input has closed.
pub(crate) const GRACE: Duration = Duration::from_secs(1);

/// The largest session number, which a JavaScript reader of the audit log
/// holds exactly.
const SESSION_MAX: u64 = (1 << 53) - 1;

/// Why the shim ends before the agent closes its input.
#[derive(Debug, thiserror::Error)]
pub enum ShimError {
    #[error("could not connect to Twigo: {0}")]
    Connect(io::Error),
    #[error("the MCP socket is served by another user's process")]
    Foreign,
    #[error("the server that answers while Twigo is not running ended")]
    Away,
    #[error("the connection to Twigo failed: {0}")]
    Io(io::Error),
}

/// Pipes this process's stdin and stdout to the app's MCP socket at `path`
/// until the agent closes its input. Only the app's bytes and, while no app
/// serves the socket, the shim's own answers go to stdout.
pub fn pipe_stdio(path: &Path, client: &ClientText) -> Result<(), ShimError> {
    let runtime = Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(ShimError::Io)?;
    let ended = runtime.block_on(run(path, client, tokio::io::stdin(), tokio::io::stdout()));
    // A read of stdin that has no input yet holds a thread of the blocking
    // pool, which the end of the process, not the runtime, takes down.
    runtime.shutdown_background();
    ended
}

/// Pipes `input` to the app's MCP socket at `path`, and the app's bytes to
/// `output`, until `input` ends and the app has answered what was in flight,
/// or one second after. Both go by lines, as MCP's stdio does. While no app
/// serves the socket it answers the agent's requests itself, and takes the
/// first of them that finds the app served to it, which hears the client's
/// handshake again first. An app that closes first has its answers passed on,
/// then leaves the agent with the shim's own answers, among them to each
/// request the app had not answered, until the agent closes its input: then
/// the shim answers nothing more.
pub async fn run(
    path: &Path,
    client: &ClientText,
    input: impl AsyncRead + Unpin,
    output: impl AsyncWrite + Unpin,
) -> Result<(), ShimError> {
    pipe(path, Uid::effective().as_raw(), client, input, output).await
}

async fn pipe(
    path: &Path,
    user: u32,
    client: &ClientText,
    input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> Result<(), ShimError> {
    let hello = preamble::line(client, fastrand::u64(1..=SESSION_MAX));
    let mut input = BufReader::new(input);
    let mut line = Vec::new();
    let mut said = Said::default();
    let mut found = reach(path, user).await?;
    loop {
        let handover = match found.take() {
            Some(stream) => Handover::of(stream),
            None => {
                match away::answer(path, user, &mut said, &mut input, &mut line, &mut output)
                    .await?
                {
                    Some(handover) => handover,
                    None => return Ok(()),
                }
            }
        };
        match join(
            &hello,
            handover,
            &mut said,
            &mut input,
            &mut line,
            &mut output,
        )
        .await?
        {
            Ended::Input => return Ok(()),
            Ended::App => {}
        }
    }
}

/// What ended a stay with an app.
enum Ended {
    /// The agent closed its input, which abandons what it asked: the shim
    /// passes on what the app answers within a second and ends.
    Input,
    /// The app closed first.
    App,
}

/// Why an exchange with the app stops short: the app went, or the shim failed.
enum Stop {
    Gone,
    Failed(ShimError),
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::NotConnected
            | io::ErrorKind::UnexpectedEof => Self::Gone,
            _ => Self::Failed(ShimError::Io(error)),
        }
    }
}

impl From<ShimError> for Stop {
    fn from(error: ShimError) -> Self {
        Self::Failed(error)
    }
}

/// Names `client` to the app, tells it what it missed, then passes the
/// agent's lines to the app and the app's to the agent, until either side
/// ends.
async fn join(
    hello: &str,
    handover: Handover,
    said: &mut Said,
    input: &mut BufReader<impl AsyncRead + Unpin>,
    line: &mut Vec<u8>,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<Ended, ShimError> {
    match exchange(hello, handover, said, input, line, output).await {
        Ok(ended) => Ok(ended),
        Err(Stop::Gone) => Ok(Ended::App),
        Err(Stop::Failed(error)) => Err(error),
    }
}

async fn exchange(
    hello: &str,
    handover: Handover,
    said: &mut Said,
    input: &mut BufReader<impl AsyncRead + Unpin>,
    line: &mut Vec<u8>,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<Ended, Stop> {
    let (from_app, mut to_app) = handover.stream.into_split();
    let mut from_app = BufReader::new(from_app);
    let greeted = greet(hello, said, &mut to_app, &mut from_app).await;
    said.sent(&handover.request);
    greeted?;
    to_app.write_all(&handover.request).await?;
    let mut answer = Vec::new();
    loop {
        tokio::select! {
            read = input.read_until(b'\n', &mut *line) => {
                if read.map_err(ShimError::Io)? == 0 || !line.ends_with(b"\n") {
                    break;
                }
                let sent = std::mem::take(line);
                said.sent(&sent);
                if let Err(error) = to_app.write_all(&sent).await {
                    let stop = Stop::from(error);
                    if matches!(stop, Stop::Gone) {
                        within_grace(pass(&mut from_app, &mut answer, said, output)).await?;
                    }
                    return Err(stop);
                }
            }
            read = from_app.read_until(b'\n', &mut answer) => {
                if !forward(read?, &mut answer, said, output).await? {
                    return Ok(Ended::App);
                }
            }
        }
    }
    within_grace(async {
        to_app.shutdown().await?;
        pass(&mut from_app, &mut answer, said, output).await
    })
    .await?;
    Ok(Ended::Input)
}

/// Passes the app's lines to the agent until the app ends.
async fn pass(
    from_app: &mut BufReader<OwnedReadHalf>,
    answer: &mut Vec<u8>,
    said: &mut Said,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<(), Stop> {
    loop {
        let read = from_app.read_until(b'\n', answer).await?;
        if !forward(read, answer, said, output).await? {
            return Ok(());
        }
    }
}

/// Lets `passing` run for at most `GRACE`: only a failure of the shim's own
/// ends it with an error, the app's end or its silence do not.
async fn within_grace(passing: impl Future<Output = Result<(), Stop>>) -> Result<(), ShimError> {
    match timeout(GRACE, passing).await {
        Ok(Err(Stop::Failed(error))) => Err(error),
        _ => Ok(()),
    }
}

/// Names the client and the session to the app with the preamble `hello`,
/// and says again what the app missed of the handshake, whose answer the
/// agent has.
async fn greet(
    hello: &str,
    said: &Said,
    to_app: &mut OwnedWriteHalf,
    from_app: &mut BufReader<OwnedReadHalf>,
) -> Result<(), Stop> {
    to_app.write_all(hello.as_bytes()).await?;
    if let Some(initialize) = &said.initialize {
        to_app.write_all(initialize.line()).await?;
        if from_app.read_until(b'\n', &mut Vec::new()).await? == 0 {
            return Err(Stop::Gone);
        }
        if let Some(initialized) = &said.initialized {
            to_app.write_all(initialized).await?;
        }
    }
    Ok(())
}

/// Passes the app's line to the agent once it is whole; whether the app is
/// still there. A line that the app's end cut short is dropped, as the next
/// line of the shim's own would run into it.
async fn forward(
    read: usize,
    answer: &mut Vec<u8>,
    said: &mut Said,
    output: &mut (impl AsyncWrite + Unpin),
) -> Result<bool, Stop> {
    if read == 0 {
        return Ok(false);
    }
    if answer.ends_with(b"\n") {
        said.answered(answer);
        output.write_all(answer).await.map_err(ShimError::Io)?;
        output.flush().await.map_err(ShimError::Io)?;
        answer.clear();
    }
    Ok(true)
}

/// The stream of the app that serves the socket at `path`, which must be a
/// process of `user`'s, or none where no app serves it. Any other failure of
/// the connect or of the read of the peer's credentials is an app that is
/// quitting, which is none either.
pub(crate) async fn reach(path: &Path, user: u32) -> Result<Option<UnixStream>, ShimError> {
    let stream = match UnixStream::connect(path).await {
        Ok(stream) => stream,
        Err(error) if is_unreachable(&error) => return Err(ShimError::Connect(error)),
        Err(_) => return Ok(None),
    };
    let Ok(peer) = stream.peer_cred() else {
        return Ok(None);
    };
    if peer.uid() != user {
        return Err(ShimError::Foreign);
    }
    Ok(Some(stream))
}

/// Whether a failed connect says the path is not Twigo's to reach: a socket
/// that another user owns refuses the connect, and a path that is no socket
/// is `ENOTSOCK` on macOS, where Linux says `ECONNREFUSED` as of a socket
/// nobody serves.
fn is_unreachable(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(libc::ENOTSOCK)
}

#[cfg(test)]
mod tests {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt;

    use tokio::net::UnixListener;

    use super::*;

    fn user() -> u32 {
        Uid::effective().as_raw()
    }

    fn home() -> tempfile::TempDir {
        let home = tempfile::Builder::new().prefix("tw").tempdir().unwrap();
        fs::set_permissions(home.path(), Permissions::from_mode(0o700)).unwrap();
        home
    }

    #[tokio::test]
    async fn a_socket_served_by_another_user_gets_no_preamble() {
        let home = home();
        let path = home.path().join("mcp.sock");
        let _listener = UnixListener::bind(&path).unwrap();

        assert!(reach(&path, user()).await.unwrap().is_some());
        assert!(matches!(
            reach(&path, user() + 1).await,
            Err(ShimError::Foreign)
        ));
    }

    #[tokio::test]
    async fn a_socket_this_user_may_not_connect_to_is_an_error_not_an_app_that_is_away() {
        let home = home();
        let path = home.path().join("mcp.sock");
        let _listener = UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o000)).unwrap();

        assert!(matches!(
            reach(&path, user()).await,
            Err(ShimError::Connect(error)) if error.kind() == io::ErrorKind::PermissionDenied
        ));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_path_that_is_no_socket_is_an_error_not_an_app_that_is_away() {
        let home = home();
        let path = home.path().join("mcp.sock");
        fs::write(&path, "no socket").unwrap();

        assert!(matches!(
            reach(&path, user()).await,
            Err(ShimError::Connect(_))
        ));
    }

    const INITIALIZE: &[u8] = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-11-25\",\"capabilities\":{},\"clientInfo\":{\"name\":\"t\",\"version\":\"1\"}}}\n";
    const PING: &[u8] = b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n";

    #[tokio::test]
    async fn an_app_gone_before_the_preamble_leaves_the_agent_one_answer_to_its_initialize() {
        let home = home();
        let path = home.path().join("mcp.sock");
        let mut said = Said::default();
        let mut line = Vec::new();
        let mut output = Vec::new();

        let mut input = BufReader::new(INITIALIZE);
        let handover = away::answer(&path, user(), &mut said, &mut input, &mut line, &mut output)
            .await
            .unwrap();
        assert!(handover.is_none());

        let (stream, peer) = UnixStream::pair().unwrap();
        drop(peer);
        let gone = Handover {
            stream,
            request: PING.to_vec(),
        };
        let mut input = BufReader::new(&b""[..]);
        let ended = join("{}\n", gone, &mut said, &mut input, &mut line, &mut output)
            .await
            .unwrap();
        assert!(matches!(ended, Ended::App));

        away::answer(&path, user(), &mut said, &mut input, &mut line, &mut output)
            .await
            .unwrap();
        let answered: Vec<serde_json::Value> = output
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).unwrap())
            .collect();
        let ids: Vec<_> = answered.iter().map(|answer| answer["id"].clone()).collect();
        assert_eq!(ids, [1, 2]);
    }

    #[tokio::test]
    async fn no_socket_and_a_stale_one_both_mean_no_app() {
        let home = home();
        let path = home.path().join("mcp.sock");
        assert!(reach(&path, user()).await.unwrap().is_none());

        drop(UnixListener::bind(&path).unwrap());
        assert!(reach(&path, user()).await.unwrap().is_none());
    }
}
