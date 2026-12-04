use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use nix::unistd::Uid;
use tokio::net::{UnixListener, UnixStream};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::client::ClientText;
use crate::directory::{self, DirectoryError};
use crate::preamble;

/// How long a connection has to send its preamble, which a shim writes as it
/// connects.
const PREAMBLE_TIMEOUT: Duration = Duration::from_secs(2);

/// The socket's mode: its owner's alone. On Linux with the sticky bit, which
/// the XDG base directory specification names as one way to keep the runtime
/// directory's clean-up from removing a file.
#[cfg(target_os = "linux")]
const SOCKET_MODE: u32 = 0o1600;
#[cfg(not(target_os = "linux"))]
const SOCKET_MODE: u32 = 0o600;

/// Why the socket could not be served.
#[derive(Debug, thiserror::Error)]
pub enum ListenError {
    #[error("the MCP socket's directory {}: {source}", path.display())]
    Directory {
        path: PathBuf,
        source: DirectoryError,
    },
    #[error("another Twigo already serves the MCP socket at {}", path.display())]
    Served { path: PathBuf },
    #[error("{} is no socket, and Twigo leaves other files alone", path.display())]
    NotSocket { path: PathBuf },
    #[error("could not {action} the MCP socket at {}: {source}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}

impl ListenError {
    fn io(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> Self {
        move |source| Self::Io {
            action,
            path: path.to_path_buf(),
            source,
        }
    }
}

/// A connection of a process of this user that named its client.
#[derive(Debug)]
pub struct Connection {
    /// The stream, whose first bytes are the agent's: the preamble's line has
    /// been read and nothing after it.
    pub stream: UnixStream,
    pub client: ClientText,
    /// The `twigo mcp` process that connected, which keeps the number across
    /// the connections it makes.
    pub session: u64,
    /// The peer's process id, for the log: the id can be reused by another
    /// process, so nothing decides by it.
    pub pid: Option<i32>,
}

/// The app's end of the MCP socket.
#[derive(Debug)]
pub struct Listener {
    socket: UnixListener,
    user: u32,
    handshakes: JoinSet<Option<Connection>>,
}

/// Serves the socket at `path`, in a directory that only this process's user
/// can enter, which is made where it is missing.
///
/// A socket left by a Twigo that ended is removed, and one that another Twigo
/// serves is an error.
pub async fn listen(path: &Path) -> Result<Listener, ListenError> {
    Listener::bind(path, Uid::effective().as_raw()).await
}

impl Listener {
    async fn bind(path: &Path, user: u32) -> Result<Self, ListenError> {
        let dir = path.parent().unwrap_or(path);
        directory::private(dir).map_err(|source| ListenError::Directory {
            path: dir.to_path_buf(),
            source,
        })?;
        claim(path).await?;
        let socket = UnixListener::bind(path).map_err(ListenError::io("bind", path))?;
        if let Err(error) = fs::set_permissions(path, Permissions::from_mode(SOCKET_MODE)) {
            let _ = fs::remove_file(path);
            return Err(ListenError::io("set the mode of", path)(error));
        }
        Ok(Self {
            socket,
            user,
            handshakes: JoinSet::new(),
        })
    }

    /// The next connection of this user's that sent its preamble. One that
    /// fails either check is dropped with a line in the log, and one that is
    /// slow to send its preamble holds no other up.
    pub async fn accept(&mut self) -> io::Result<Connection> {
        loop {
            tokio::select! {
                accepted = self.socket.accept() => {
                    let (stream, _) = accepted?;
                    self.handshakes.spawn(handshake(stream, self.user));
                }
                Some(done) = self.handshakes.join_next() => match done {
                    Ok(Some(connection)) => return Ok(connection),
                    Ok(None) => {}
                    Err(error) => tracing::error!(%error, "a handshake of the MCP socket ended without an answer"),
                }
            }
        }
    }
}

/// Makes the path free to bind: nothing there, or a socket no one serves.
async fn claim(path: &Path) -> Result<(), ListenError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(ListenError::io("inspect", path)(error)),
    };
    if !meta.file_type().is_socket() {
        return Err(ListenError::NotSocket {
            path: path.to_path_buf(),
        });
    }
    match UnixStream::connect(path).await {
        Ok(_) => Err(ListenError::Served {
            path: path.to_path_buf(),
        }),
        Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
            fs::remove_file(path).map_err(ListenError::io("remove the stale", path))
        }
        Err(error) => Err(ListenError::io("probe", path)(error)),
    }
}

async fn handshake(mut stream: UnixStream, user: u32) -> Option<Connection> {
    let peer = match stream.peer_cred() {
        Ok(peer) => peer,
        Err(error) => {
            tracing::warn!(%error, "dropped a connection to the MCP socket, whose peer is unknown");
            return None;
        }
    };
    if peer.uid() != user {
        tracing::warn!(
            pid = ?peer.pid(),
            "dropped a connection to the MCP socket from another user's process"
        );
        return None;
    }
    match timeout(PREAMBLE_TIMEOUT, preamble::read(&mut stream)).await {
        Ok(Ok(named)) => Some(Connection {
            stream,
            client: named.client,
            session: named.session,
            pid: peer.pid(),
        }),
        Ok(Err(error)) => {
            tracing::warn!(pid = ?peer.pid(), %error, "dropped a connection to the MCP socket, whose preamble was bad");
            None
        }
        Err(_) => {
            tracing::warn!(pid = ?peer.pid(), "dropped a connection to the MCP socket that sent no preamble in time");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{MetadataExt, symlink};
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    fn user() -> u32 {
        Uid::effective().as_raw()
    }

    async fn is_closed(peer: &mut UnixStream) -> bool {
        match peer.read(&mut [0; 1]).await {
            Ok(read) => read == 0,
            Err(error) => error.kind() == io::ErrorKind::ConnectionReset,
        }
    }

    fn home() -> tempfile::TempDir {
        let home = tempfile::Builder::new().prefix("tw").tempdir().unwrap();
        fs::set_permissions(home.path(), Permissions::from_mode(0o700)).unwrap();
        home
    }

    async fn next(listener: &mut Listener) -> Connection {
        timeout(Duration::from_secs(30), listener.accept())
            .await
            .unwrap()
            .unwrap()
    }

    async fn bound(path: &Path) -> Listener {
        Listener::bind(path, user()).await.unwrap()
    }

    #[tokio::test]
    async fn the_connection_comes_with_its_client_and_the_bytes_after_the_preamble() {
        let home = home();
        let path = home.path().join("mcp.sock");
        let mut listener = bound(&path).await;

        let mut peer = UnixStream::connect(&path).await.unwrap();
        peer.write_all(b"{\"client\":\"k3j9x\",\"session\":7}\n{\"jsonrpc\":\"2.0\"}\n")
            .await
            .unwrap();
        let mut connection = next(&mut listener).await;

        assert_eq!(connection.client.as_str(), "k3j9x");
        assert_eq!(connection.session, 7);
        assert_eq!(connection.pid, Some(std::process::id() as i32));
        let mut rest = [0; 18];
        timeout(
            Duration::from_secs(30),
            connection.stream.read_exact(&mut rest),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(&rest, b"{\"jsonrpc\":\"2.0\"}\n");
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_sends_nothing_holds_no_one_up() {
        let home = home();
        let path = home.path().join("mcp.sock");
        let mut listener = bound(&path).await;

        let _silent = UnixStream::connect(&path).await.unwrap();
        let mut peer = UnixStream::connect(&path).await.unwrap();
        peer.write_all(b"{\"client\":\"a\",\"session\":7}\n")
            .await
            .unwrap();

        let started = tokio::time::Instant::now();
        assert_eq!(next(&mut listener).await.client.as_str(), "a");
        assert!(started.elapsed() < PREAMBLE_TIMEOUT);
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_with_no_preamble_in_time_is_dropped() {
        let home = home();
        let path = home.path().join("mcp.sock");
        let mut listener = bound(&path).await;

        let mut silent = UnixStream::connect(&path).await.unwrap();
        let waiting = timeout(PREAMBLE_TIMEOUT * 2, listener.accept()).await;
        assert!(waiting.is_err());
        let closed = timeout(PREAMBLE_TIMEOUT * 2, is_closed(&mut silent)).await;
        assert!(closed.unwrap());
    }

    #[tokio::test]
    async fn a_bad_preamble_is_dropped_and_the_next_connection_gets_through() {
        let home = home();
        let path = home.path().join("mcp.sock");
        let mut listener = bound(&path).await;

        let mut bad = UnixStream::connect(&path).await.unwrap();
        bad.write_all(b"{\"client\":\"NOT AN ID\",\"session\":7}\n")
            .await
            .unwrap();
        let mut good = UnixStream::connect(&path).await.unwrap();
        good.write_all(b"{\"client\":\"b\",\"session\":7}\n")
            .await
            .unwrap();

        assert_eq!(next(&mut listener).await.client.as_str(), "b");
        let closed = timeout(PREAMBLE_TIMEOUT, is_closed(&mut bad)).await;
        assert!(closed.unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn a_peer_of_another_user_is_dropped_before_it_is_read() {
        let home = home();
        let path = home.path().join("mcp.sock");
        let mut listener = Listener::bind(&path, user() + 1).await.unwrap();

        let mut peer = UnixStream::connect(&path).await.unwrap();
        peer.write_all(b"{\"client\":\"a\",\"session\":7}\n")
            .await
            .unwrap();

        let waiting = timeout(Duration::from_secs(1), listener.accept()).await;
        assert!(waiting.is_err());
        let closed = timeout(PREAMBLE_TIMEOUT, is_closed(&mut peer)).await;
        assert!(closed.unwrap());
    }

    #[tokio::test]
    async fn the_socket_is_its_owners_alone() {
        let home = home();
        let path = home.path().join("mcp.sock");
        let _listener = bound(&path).await;
        let expected = if cfg!(target_os = "linux") {
            0o1600
        } else {
            0o600
        };
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, expected);
    }

    #[tokio::test]
    async fn a_socket_that_another_twigo_serves_is_an_error_and_is_left_serving() {
        let home = home();
        let path = home.path().join("mcp.sock");
        let mut first = bound(&path).await;

        let second = Listener::bind(&path, user()).await;
        assert!(matches!(second, Err(ListenError::Served { .. })));

        let mut peer = UnixStream::connect(&path).await.unwrap();
        peer.write_all(b"{\"client\":\"a\",\"session\":7}\n")
            .await
            .unwrap();
        assert_eq!(next(&mut first).await.client.as_str(), "a");
    }

    #[tokio::test]
    async fn a_stale_socket_is_removed_and_served_anew() {
        let home = home();
        let path = home.path().join("mcp.sock");
        drop(bound(&path).await);
        assert!(fs::symlink_metadata(&path).unwrap().file_type().is_socket());

        let mut listener = bound(&path).await;
        let mut peer = UnixStream::connect(&path).await.unwrap();
        peer.write_all(b"{\"client\":\"a\",\"session\":7}\n")
            .await
            .unwrap();
        assert_eq!(next(&mut listener).await.client.as_str(), "a");
    }

    #[tokio::test]
    async fn a_file_that_is_no_socket_is_an_error_and_is_left_alone() {
        let home = home();
        let path = home.path().join("mcp.sock");
        fs::write(&path, b"mine").unwrap();

        let result = Listener::bind(&path, user()).await;
        assert!(matches!(result, Err(ListenError::NotSocket { .. })));
        assert_eq!(fs::read(&path).unwrap(), b"mine");
    }

    #[tokio::test]
    async fn the_directory_is_made_private_where_it_is_missing() {
        let home = home();
        let dir = home.path().join("io.twigo.ide").join("mcp");
        let _listener = bound(&dir.join("mcp.sock")).await;
        assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
    }

    #[tokio::test]
    async fn a_directory_that_is_a_link_or_open_to_others_is_refused() {
        let home = home();
        let real = home.path().join("real");
        fs::create_dir(&real).unwrap();
        fs::set_permissions(&real, Permissions::from_mode(0o700)).unwrap();
        let link = home.path().join("link");
        symlink(&real, &link).unwrap();
        let result = Listener::bind(&link.join("mcp.sock"), user()).await;
        assert!(matches!(
            result,
            Err(ListenError::Directory {
                source: DirectoryError::Symlink,
                ..
            })
        ));

        let open = home.path().join("open");
        fs::create_dir(&open).unwrap();
        fs::set_permissions(&open, Permissions::from_mode(0o750)).unwrap();
        let result = Listener::bind(&open.join("mcp.sock"), user()).await;
        assert!(matches!(
            result,
            Err(ListenError::Directory {
                source: DirectoryError::Open { .. },
                ..
            })
        ));
        assert!(!open.join("mcp.sock").exists());
    }
}
