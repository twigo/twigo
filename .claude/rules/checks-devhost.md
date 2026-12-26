---
paths:
  - "apps/devhost/**"
---

# Checks and gotchas: twigo-devhost

## Commands

- Its tests: `cargo test -p twigo-devhost --tests`; the fatal path's test runs a duty that keeps panicking, so it needs the feature: `cargo test -p twigo-devhost --features inject --test devhost binary::`; CI runs the crate's tests and its clippy with the feature too.
- The host as it ships, without the dev-dependencies' `test-util`: `cargo check -p twigo-devhost --bin twigo-devhost`.
- Running it: `TWIGO_KUBECONFIG=<kind kubeconfig> TWIGO_DEVHOST_TOKEN=$(openssl rand -hex 32) TWIGO_DEVHOST_ORIGIN=http://127.0.0.1:1431 cargo run -p twigo-devhost -- --layout us`.
  It prints `twigo-devhost listening on ws://127.0.0.1:<port>` and nothing else on stdout; stop it by its pid with SIGINT, SIGTERM or SIGHUP, which writes the state and removes its directory.
  It ends the same way when its stdin closes, Ctrl-D in a terminal included, so run it in the foreground or give it a pipe.
  A SIGKILL of the host itself leaves its directory in `$TMPDIR`, `twigo-devhost-*`: remove it by hand.
- A run that starts from files: `TWIGO_DEVHOST_SEED=<absolute path>` names a directory whose tree the host copies into its own before the core reads it, `policy.json` at its top for the admin's policy file and `data/` for the core's files (`state.json`, `protection.json`, `audit.jsonl`, and `extensions/<name>/`, since the host's configuration directory is `data/` too), and `pnpm --filter @twigo/desktop browser` passes the variable on.
  The seed is only read: the host writes to its copy and removes it as it ends.
  A seed that is missing or holds a symbolic link or anything but files and directories, or a file the host cannot read, ends the start with exit 2 and a line on stderr that names it; the seed itself may be a link to a directory.
  A seed must not change while the host copies it: an entry is checked by the type its directory listed, so a link put in its place after that is followed.
  A signal or the close of its stdin while the host copies the seed stops the copy between two entries, and the host ends with no ready line and its directory removed.

- MCP on the host: it serves MCP at the place `twigo_mcp::endpoint` gives its own identifier, `io.twigo.devhost` (macOS `~/Library/Application Support/io.twigo.devhost/mcp/mcp.sock`, Linux `/run/user/<uid>/io.twigo.devhost/mcp.sock`, else `~/.local/share/io.twigo.devhost/mcp/mcp.sock`), and `twigo-devhost mcp --client <id>`, which the snippets it gives run, is the shim for that socket, so a snippet works as given.
  `TWIGO_DEVHOST_MCP=<socket path>` names another socket, for the host and for the shim that reads it from its own environment.
  The socket's directory must be one only the user can enter (mode 0700, made when it is missing), so a path in a directory others can enter is refused; a socket another host serves, a path over the platform's limit and a directory that is no place for it each make the host log a warning and go on without MCP.

## Gotchas

- `cargo test` builds the binary with the dev-dependencies' features, `twigo-core`'s `test-util` among them, so only `cargo check --bin` above shows that the binary calls none of it.
- The binary's tests start it with a cleared environment, a `HOME` and `TMPDIR` of the test's own, so its directory is made where the test can see that it is gone, and a pipe on its stdin that they keep open: a null stdin would end it at once.
  Where `/run/user/<uid>` is the user's own, every Linux host's default socket is there, shared with each other host of the user, and on macOS that `HOME` makes the default path longer than a socket's: a host that finds the socket served, or the path too long, logs that it goes on without MCP.
  A test that needs MCP names a socket of its own with `TWIGO_DEVHOST_MCP`, a short one under `/tmp` where the host's shim runs.
- tungstenite's message and frame limits bound only what the host reads; what it writes, up to a Helm release of about 1 MB, is bounded by the connection's queue.
