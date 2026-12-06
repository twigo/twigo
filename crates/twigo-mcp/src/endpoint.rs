#[cfg(unix)]
use std::ffi::OsString;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;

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
/// - Linux: the identifier's directory in `/run/user/<uid>` where that is the
///   user's own and private, else the macOS place under `~/.local/share`.
///
/// The shim runs with what its agent passes a server, which is `HOME` and a
/// few more variables but neither `XDG_RUNTIME_DIR` nor `XDG_DATA_HOME` (the
/// TypeScript SDK 1.32.2, `src/client/stdio.ts`, lines 53-70, and Codex
/// rust-v0.174.0, `codex-rs/rmcp-client/src/utils.rs`, lines 163-175), so
/// the place depends on the user's id and `HOME` alone, which both ends have.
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

#[cfg(unix)]
fn default(identifier: &str) -> Result<PathBuf, EndpointError> {
    if cfg!(target_os = "linux") {
        let user = nix::unistd::Uid::effective().as_raw();
        let run_user = PathBuf::from(format!("/run/user/{user}"));
        linux_place(identifier, |name| std::env::var_os(name), &run_user, user)
    } else {
        data_directory(identifier, dirs::data_dir())
    }
}

#[cfg(unix)]
fn data_directory(identifier: &str, data: Option<PathBuf>) -> Result<PathBuf, EndpointError> {
    let data = data.ok_or(EndpointError::NoDataDir)?;
    Ok(data.join(identifier).join("mcp").join(SOCKET))
}

/// The place on Linux: `run_user` where `user` owns it alone, else under the
/// home that `env` names as `HOME`, or the passwd entry of `user` where it
/// names none.
#[cfg(unix)]
fn linux_place(
    identifier: &str,
    env: impl Fn(&str) -> Option<OsString>,
    run_user: &Path,
    user: u32,
) -> Result<PathBuf, EndpointError> {
    if crate::directory::verify(run_user, user).is_ok() {
        return Ok(run_user.join(identifier).join(SOCKET));
    }
    tracing::warn!(
        "no private runtime directory for the MCP socket, which goes in the app's data directory"
    );
    let home = env("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            nix::unistd::User::from_uid(nix::unistd::Uid::from_raw(user))
                .ok()
                .flatten()
                .map(|entry| entry.dir)
        });
    data_directory(identifier, home.map(|home| home.join(".local/share")))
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

    mod linux_place {
        use std::collections::HashMap;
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

        fn session() -> HashMap<&'static str, &'static str> {
            HashMap::from([
                ("HOME", "/home/me"),
                ("LOGNAME", "me"),
                ("PATH", "/usr/bin"),
                ("SHELL", "/bin/zsh"),
                ("TERM", "xterm"),
                ("USER", "me"),
                ("LANG", "C.UTF-8"),
                ("LC_ALL", "C.UTF-8"),
                ("TMPDIR", "/tmp"),
                ("TZ", "UTC"),
                ("XDG_RUNTIME_DIR", "/mnt/wslg/runtime-dir"),
                ("XDG_DATA_HOME", "/data/xdg"),
            ])
        }

        fn place(env: &HashMap<&str, &str>, run_user: &Path) -> PathBuf {
            linux_place(
                "io.twigo.ide",
                |name| env.get(name).map(OsString::from),
                run_user,
                me(),
            )
            .unwrap()
        }

        fn passed(names: &[&str]) -> HashMap<&'static str, &'static str> {
            let mut env = session();
            env.retain(|name, _| names.contains(name));
            env
        }

        #[test]
        fn the_app_and_the_shim_of_each_agent_find_the_same_place_in_the_environment_it_passes() {
            let typescript_sdk = ["HOME", "LOGNAME", "PATH", "SHELL", "TERM", "USER"];
            let codex = [
                "HOME", "LOGNAME", "PATH", "SHELL", "USER", "LANG", "LC_ALL", "TERM", "TMPDIR",
                "TZ",
            ];
            let private = run_user(0o700);
            let missing = Path::new("/nonexistent/run/user");
            for (run_user, expected) in [
                (private.path(), private.path().join("io.twigo.ide/mcp.sock")),
                (
                    missing,
                    PathBuf::from("/home/me/.local/share/io.twigo.ide/mcp/mcp.sock"),
                ),
            ] {
                assert_eq!(place(&session(), run_user), expected);
                for names in [typescript_sdk.as_slice(), codex.as_slice()] {
                    assert_eq!(place(&passed(names), run_user), expected, "{names:?}");
                }
            }
        }

        #[test]
        fn a_run_directory_that_is_open_or_another_users_is_left_alone() {
            let env = passed(&["HOME"]);
            let home = PathBuf::from("/home/me/.local/share/io.twigo.ide/mcp/mcp.sock");
            let open = run_user(0o755);
            assert_eq!(place(&env, open.path()), home);

            let private = run_user(0o700);
            let other = linux_place(
                "io.twigo.ide",
                |name| env.get(name).map(OsString::from),
                private.path(),
                me() + 1,
            )
            .unwrap();
            assert_eq!(other, home);
        }

        #[test]
        fn without_a_home_in_the_environment_the_passwd_entry_names_it() {
            let missing = Path::new("/nonexistent/run/user");
            let expected = nix::unistd::User::from_uid(nix::unistd::Uid::from_raw(me()))
                .ok()
                .flatten()
                .map(|entry| entry.dir.join(".local/share/io.twigo.ide/mcp/mcp.sock"));
            let placed = linux_place("io.twigo.ide", |_| None, missing, me());
            assert_eq!(placed.ok(), expected);
        }
    }
}
