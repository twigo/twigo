use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;

/// The `mcp` mode of a binary that carries the shim: `<binary> mcp --client
/// <id>` pipes this process's stdio to the MCP socket of the app with the
/// Tauri identifier `identifier`, at `explicit` where the build honours an
/// override of the path (`endpoint`). Whatever the process must say goes to
/// stderr, `usage` for arguments that name no client. The exit code: 0 once
/// the agent closed its input, 1 where the socket has no place or the pipe
/// failed, 2 for arguments that name no client.
#[cfg(unix)]
pub fn run_shim(args: &[OsString], identifier: &str, explicit: Option<PathBuf>, usage: &str) -> u8 {
    let Some(client) = crate::client_argument(args) else {
        say(usage);
        return 2;
    };
    let path = match crate::endpoint(identifier, explicit) {
        Ok(path) => path,
        Err(error) => {
            say(error);
            return 1;
        }
    };
    match crate::shim::pipe_stdio(&path, &client) {
        Ok(()) => 0,
        Err(error) => {
            say(error);
            1
        }
    }
}

/// MCP is not available where there are no Unix sockets.
#[cfg(not(unix))]
pub fn run_shim(
    _args: &[OsString],
    _identifier: &str,
    _explicit: Option<PathBuf>,
    _usage: &str,
) -> u8 {
    say(crate::EndpointError::Unsupported);
    1
}

fn say(line: impl std::fmt::Display) {
    let _ = writeln!(io::stderr(), "{line}");
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn args(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn arguments_that_name_no_client_exit_with_2() {
        for given in [&[][..], &["--client"], &["--client", "K3"], &["k3j9x"]] {
            assert_eq!(run_shim(&args(given), "io.twigo.ide", None, "usage"), 2);
        }
    }

    #[test]
    fn a_socket_with_no_place_exits_with_1() {
        let over = PathBuf::from(format!("/{}", "a".repeat(300)));
        assert_eq!(
            run_shim(
                &args(&["--client", "k3j9x"]),
                "io.twigo.ide",
                Some(over),
                "usage"
            ),
            1
        );
    }
}
