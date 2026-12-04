use std::path::PathBuf;

#[cfg(target_os = "linux")]
use std::path::Path;

/// The socket's file name in its directory.
#[cfg(unix)]
const SOCKET: &str = "mcp.sock";

/// Why no place for the socket could be found.
#[derive(Debug, thiserror::Error)]
pub enum EndpointError {
    #[error("MCP is not available on Windows yet")]
    Unsupported,
    #[error("no home directory to keep the MCP socket's directory in")]
    NoDataDir,
    #[error("the MCP socket's path is over the {max} bytes a socket's path holds: {}", path.display())]
    TooLong { path: PathBuf, max: usize },
}

/// Where the MCP socket of the app with this Tauri identifier lives, which the
/// app's listener and the `twigo mcp` shim both ask: `explicit` where the build
/// honours an override of the path, else the user's own place for it.
///
/// - macOS: `mcp/mcp.sock` in the app's data directory, which is where Tauri
///   keeps the app's files.
/// - Linux: the identifier's directory in `$XDG_RUNTIME_DIR`, else in
///   `/run/user/<uid>` where that is the user's own and private, else the
///   macOS place.
#[cfg(unix)]
pub fn endpoint(identifier: &str, explicit: Option<PathBuf>) -> Result<PathBuf, EndpointError> {
    let path = match explicit {
        Some(path) => path,
        None => default(identifier)?,
    };
    let max = max_len();
    if std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()).len() > max {
        return Err(EndpointError::TooLong { path, max });
    }
    Ok(path)
}

#[cfg(windows)]
pub fn endpoint(_identifier: &str, _explicit: Option<PathBuf>) -> Result<PathBuf, EndpointError> {
    Err(EndpointError::Unsupported)
}

/// The longest path `sun_path` holds, which keeps a byte for its NUL.
#[cfg(unix)]
const fn max_len() -> usize {
    size_of::<libc::sockaddr_un>() - std::mem::offset_of!(libc::sockaddr_un, sun_path) - 1
}

#[cfg(target_os = "linux")]
fn default(identifier: &str) -> Result<PathBuf, EndpointError> {
    let user = nix::unistd::Uid::effective().as_raw();
    let run_user = PathBuf::from(format!("/run/user/{user}"));
    match runtime_directory(identifier, dirs::runtime_dir(), &run_user, user) {
        Some(directory) => Ok(directory.join(SOCKET)),
        None => {
            tracing::warn!(
                "no private runtime directory for the MCP socket, which goes in the app's data directory"
            );
            data_directory(identifier, dirs::data_dir())
        }
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn default(identifier: &str) -> Result<PathBuf, EndpointError> {
    data_directory(identifier, dirs::data_dir())
}

#[cfg(unix)]
fn data_directory(identifier: &str, data: Option<PathBuf>) -> Result<PathBuf, EndpointError> {
    let data = data.ok_or(EndpointError::NoDataDir)?;
    Ok(data.join(identifier).join("mcp").join(SOCKET))
}

/// The identifier's directory in the session's runtime directory: the one
/// `$XDG_RUNTIME_DIR` names, else `run_user` where `user` owns it alone.
#[cfg(target_os = "linux")]
fn runtime_directory(
    identifier: &str,
    xdg: Option<PathBuf>,
    run_user: &Path,
    user: u32,
) -> Option<PathBuf> {
    let base = xdg.or_else(|| {
        crate::directory::verify(run_user, user)
            .is_ok()
            .then(|| run_user.to_path_buf())
    })?;
    Some(base.join(identifier))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn bytes(len: usize) -> PathBuf {
        PathBuf::from(format!("/{}", "a".repeat(len - 1)))
    }

    #[test]
    fn a_socket_path_holds_what_sun_path_does_less_its_nul() {
        assert_eq!(max_len(), if cfg!(target_os = "macos") { 103 } else { 107 });
    }

    #[test]
    fn the_override_is_the_endpoint() {
        let path = PathBuf::from("/tmp/twigo/mcp.sock");
        assert_eq!(endpoint("io.twigo.ide", Some(path.clone())).unwrap(), path);
    }

    #[test]
    fn a_path_of_the_longest_length_is_kept_and_one_byte_more_is_refused_with_its_name() {
        let longest = bytes(max_len());
        assert_eq!(endpoint("x", Some(longest.clone())).unwrap(), longest);

        let over = bytes(max_len() + 1);
        match endpoint("x", Some(over.clone())) {
            Err(EndpointError::TooLong { path, max }) => {
                assert_eq!((path, max), (over, max_len()));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_data_directory_holds_the_sockets_directory_under_the_identifier() {
        let data = PathBuf::from("/home/me/Library/Application Support");
        assert_eq!(
            data_directory("io.twigo.ide", Some(data)).unwrap(),
            PathBuf::from("/home/me/Library/Application Support/io.twigo.ide/mcp/mcp.sock")
        );
        assert!(matches!(
            data_directory("io.twigo.ide", None),
            Err(EndpointError::NoDataDir)
        ));
    }

    #[test]
    fn the_places_of_every_identifier_fit_a_user_whose_name_is_32_characters() {
        let user = "u".repeat(32);
        for identifier in [
            "io.twigo.ide",
            "io.twigo.ide.bench",
            "io.twigo.ide.check",
            "io.twigo.devhost",
        ] {
            for data in [
                format!("/Users/{user}/Library/Application Support"),
                format!("/home/{user}/.local/share"),
            ] {
                let path = data_directory(identifier, Some(PathBuf::from(data))).unwrap();
                let len = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()).len();
                assert!(len <= max_len(), "{}", path.display());
            }
        }
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use std::fs::{self, Permissions};
        use std::os::unix::fs::PermissionsExt;

        use super::*;

        fn me() -> u32 {
            nix::unistd::Uid::effective().as_raw()
        }

        fn run_user(mode: u32) -> tempfile::TempDir {
            let dir = tempfile::tempdir().unwrap();
            fs::set_permissions(dir.path(), Permissions::from_mode(mode)).unwrap();
            dir
        }

        #[test]
        fn the_runtime_directory_of_the_session_comes_first() {
            let xdg = PathBuf::from("/run/session");
            let run_user = run_user(0o700);
            assert_eq!(
                runtime_directory("io.twigo.ide", Some(xdg), run_user.path(), me()),
                Some(PathBuf::from("/run/session/io.twigo.ide"))
            );
        }

        #[test]
        fn without_it_the_users_own_private_run_directory_serves() {
            let run_user = run_user(0o700);
            assert_eq!(
                runtime_directory("io.twigo.ide", None, run_user.path(), me()),
                Some(run_user.path().join("io.twigo.ide"))
            );
        }

        #[test]
        fn a_run_directory_that_is_open_or_another_users_is_left_alone() {
            let open = run_user(0o755);
            assert_eq!(runtime_directory("x", None, open.path(), me()), None);

            let private = run_user(0o700);
            assert_eq!(runtime_directory("x", None, private.path(), me() + 1), None);

            assert_eq!(
                runtime_directory("x", None, &private.path().join("missing"), me()),
                None
            );
        }
    }
}
