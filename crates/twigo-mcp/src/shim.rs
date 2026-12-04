use std::io;
use std::path::Path;
use std::time::Duration;

use nix::unistd::Uid;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, copy};
use tokio::net::UnixStream;
use tokio::runtime::Builder;
use tokio::time::timeout;

use crate::client::ClientText;
use crate::preamble;

/// How long the shim waits for the app to answer what was in flight once the
/// agent's input has closed.
const GRACE: Duration = Duration::from_secs(1);

/// Why the shim ends before the agent closes its input.
#[derive(Debug, thiserror::Error)]
pub enum ShimError {
    #[error("Twigo is not running")]
    NotRunning,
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
/// until the agent closes its input. Only the app's bytes go to stdout.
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

/// Names `client` to the app at `path`, then copies `input` to the app and the
/// app's bytes to `output`, until `input` ends and the app has answered what
/// was in flight, or one second after.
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
    mut input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> Result<(), ShimError> {
    let mut stream = connect(path, user).await?;
    stream
        .write_all(preamble::line(client).as_bytes())
        .await
        .map_err(sent)?;
    let (mut from_app, mut to_app) = stream.into_split();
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
/// process of `user`'s.
async fn connect(path: &Path, user: u32) -> Result<UnixStream, ShimError> {
    let stream = match UnixStream::connect(path).await {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Err(ShimError::NotRunning);
        }
        Err(error) => return Err(ShimError::Connect(error)),
    };
    let peer = stream.peer_cred().map_err(ShimError::Connect)?;
    if peer.uid() != user {
        return Err(ShimError::Foreign);
    }
    Ok(stream)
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

        assert!(connect(&path, user()).await.is_ok());
        assert!(matches!(
            connect(&path, user() + 1).await,
            Err(ShimError::Foreign)
        ));
    }

    #[tokio::test]
    async fn no_socket_and_a_stale_one_both_say_twigo_is_not_running() {
        let home = home();
        let path = home.path().join("mcp.sock");
        assert!(matches!(
            connect(&path, user()).await,
            Err(ShimError::NotRunning)
        ));

        drop(UnixListener::bind(&path).unwrap());
        assert!(matches!(
            connect(&path, user()).await,
            Err(ShimError::NotRunning)
        ));
    }
}
