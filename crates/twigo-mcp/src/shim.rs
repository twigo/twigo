use std::io;
use std::path::Path;
use std::time::Duration;

use nix::unistd::Uid;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, copy};
use tokio::net::UnixStream;
use tokio::runtime::Builder;
use tokio::time::timeout;

use crate::away::{self, Handover};
use crate::client::ClientText;
use crate::preamble;

/// How long the shim waits for the app to answer what was in flight once the
/// agent's input has closed.
pub(crate) const GRACE: Duration = Duration::from_secs(1);

/// Why the shim ends before the agent closes its input.
#[derive(Debug, thiserror::Error)]
pub enum ShimError {
    #[error("could not connect to Twigo: {0}")]
    Connect(io::Error),
    #[error("the MCP socket is served by another user's process")]
    Foreign,
    #[error("Twigo closed the connection")]
    Closed,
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
/// or one second after. While no app serves the socket it answers the
/// agent's requests itself, and takes the first of them that finds the app
/// served to it, which hears the client's handshake again first.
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
    let mut input = BufReader::new(input);
    let handover = match reach(path, user).await? {
        Some(stream) => Handover::of(stream),
        None => match away::answer(path, user, &mut input, &mut output).await? {
            Some(handover) => handover,
            None => return Ok(()),
        },
    };
    join(client, handover, input, output).await
}

/// Names `client` to the app, tells it what it missed, then copies `input` to
/// the app and the app's bytes to `output`.
async fn join(
    client: &ClientText,
    handover: Handover,
    mut input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> Result<(), ShimError> {
    let (from_app, mut to_app) = handover.stream.into_split();
    let mut from_app = BufReader::new(from_app);
    to_app
        .write_all(preamble::line(client).as_bytes())
        .await
        .map_err(sent)?;
    if let Some(initialize) = &handover.initialize {
        to_app.write_all(initialize).await.map_err(sent)?;
        let answered = from_app
            .read_until(b'\n', &mut Vec::new())
            .await
            .map_err(ShimError::Io)?;
        if answered == 0 {
            return Err(ShimError::Closed);
        }
        if let Some(initialized) = &handover.initialized {
            to_app.write_all(initialized).await.map_err(sent)?;
        }
    }
    to_app.write_all(&handover.request).await.map_err(sent)?;
    let up = async {
        copy(&mut input, &mut to_app).await?;
        to_app.shutdown().await
    };
    let down = copy(&mut from_app, &mut output);
    tokio::pin!(up, down);
    tokio::select! {
        ended = &mut down => {
            ended.map_err(ShimError::Io)?;
            Err(ShimError::Closed)
        }
        sent_all = &mut up => {
            sent_all.map_err(sent)?;
            match timeout(GRACE, down).await {
                Ok(answered) => answered.map(drop).map_err(ShimError::Io),
                Err(_) => Ok(()),
            }
        }
    }
}

/// The stream of the app that serves the socket at `path`, which must be a
/// process of `user`'s, or none where no app serves it.
pub(crate) async fn reach(path: &Path, user: u32) -> Result<Option<UnixStream>, ShimError> {
    let stream = match UnixStream::connect(path).await {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(ShimError::Connect(error)),
    };
    let peer = stream.peer_cred().map_err(ShimError::Connect)?;
    if peer.uid() != user {
        return Err(ShimError::Foreign);
    }
    Ok(Some(stream))
}

/// A write to the app that fails because the app has closed its end.
fn sent(error: io::Error) -> ShimError {
    match error.kind() {
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset => ShimError::Closed,
        _ => ShimError::Io(error),
    }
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
    async fn no_socket_and_a_stale_one_both_mean_no_app() {
        let home = home();
        let path = home.path().join("mcp.sock");
        assert!(reach(&path, user()).await.unwrap().is_none());

        drop(UnixListener::bind(&path).unwrap());
        assert!(reach(&path, user()).await.unwrap().is_none());
    }
}
