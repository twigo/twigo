---
paths:
  - "apps/devhost/**"
  - "apps/desktop/devhost.ts"
  - "apps/desktop/src-tauri/src/ipc.rs"
  - "crates/twigo-commands/**"
  - "packages/protocol/src/socket.ts"
---

# The development host

- The webview runs outside the app only in the browser mode, on the real core through `twigo-devhost` ([decision](../../docs/decisions/dev-host.md)).
- The host never ships.
  It is not bundled and is no feature of the app, and nothing in the app depends on it.
- A command is a handler of the table in `crates/twigo-commands`, which both transports serve.
  A transport adds no command of its own; only `page_id` is the shell's.
- What a handler needs from the OS goes through `Host`, which each transport implements; a handler never names Tauri or the socket.
- Every way into the host passes the handshake's gate: 127.0.0.1 only, the `Host` and `Origin` checks, and the run's token.
- The browser mode serves the page on `http://127.0.0.1:1431` alone, which is the one origin the host accepts: `localhost` may reach `::1` or `127.0.0.1`, and another account can hold the one Vite does not.
  It serves only `kind-*` and `kwok-*` contexts and keeps a data directory of the run's own.
- A connection is one page.
  Its commands run on a thread of its own, outside tokio's runtime, as the app's run on the main thread.
  The socket carries no page ids or send numbers, which are the guard of Tauri's IPC.
- The host ends with its parent: on SIGINT, SIGTERM or SIGHUP, or when its stdin closes, and each removes its directory, as soon as the directory exists, since the host registers the signals before it makes it.
  A SIGKILL of the host itself leaves the directory.
- The host never drops a frame: a page that reads nothing fills the queue, and the host closes its connection.
