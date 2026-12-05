---
paths:
  - "crates/twigo-mcp/**"
  - "crates/twigo-core/src/agent.rs"
  - "crates/twigo-core/src/agent/**"
  - "crates/twigo-core/tests/core/agent.rs"
---

# Checks and gotchas: twigo-mcp

## Commands

- Its tests: `cargo test -p twigo-mcp --tests`.
  Its modules but the client's id, the launch binary, the socket's place and the snippets, and its whole test binary, are Unix only, so `cargo check -p twigo-mcp --target x86_64-pc-windows-msvc` is what shows that the rest builds on Windows.
- The core's reads for an agent, the canary among them: `cargo test -p twigo-core --test core agent::`.
- The tests that need a binary are the development host's: `cargo test -p twigo-devhost --features inject --test devhost binary::` serves MCP from the built host, runs the launch command of the Claude Code snippet it gives, and has it go on without MCP where its socket cannot be served ([twigo-devhost](checks-devhost.md)).
  The app's own `serve_mcp` and the `Exit` event's `Server::end` (`apps/desktop/src-tauri/src/main.rs`) have no test; `ending_the_server_writes_the_audit_line_of_a_call_under_way_before_it_returns` holds `Server::end` itself.

## Gotchas

- A socket's path holds 103 bytes on macOS and 107 on Linux, and `twigo_mcp::endpoint` refuses a longer one (`TooLong`), so the app serves no MCP and the shim exits with 1.
  On macOS the default is `$HOME/Library/Application Support/<identifier>/mcp/mcp.sock`, which leaves `HOME` 49 bytes for `io.twigo.ide` and 43 for `io.twigo.ide.check`, while `mktemp -d` made a directory of 63 bytes under `/var/folders` (macOS 27.2.1, 2026-12-04): give a check build a short `HOME` under `/tmp`, or `TWIGO_MCP_SOCKET`.
  `the_places_of_every_identifier_fit_a_user_whose_name_is_32_characters` holds the default paths of the four identifiers within the limit.
- The listener serves only in a directory of the user's own with mode 0700, so `TWIGO_MCP_SOCKET=/tmp/x.sock` is refused: name a path in a private directory, as the tests' `socket()` does.
- rmcp logs each request's arguments and each result at `debug`, and `twigo-log` caps its target at `info` whatever `TWIGO_LOG` says, so no filter shows rmcp's frames in the log: read them where they pass, on the shim's stdio.
  `rmcp_leaves_what_a_call_carries_out_of_the_log_whatever_the_filter_says` captures at `trace` and holds the cap for a call, and `rmcp_logs_from_info_up_whatever_the_filter_says` in `twigo-log` holds it for the filter.
- The shim's hand-over, to an app that comes up and to its own server when the app goes, rests on what `said.rs` keeps of the agent's side: its `initialize`, its `notifications/initialized` and each request by its `id` until the app's answer passes or a `notifications/cancelled` names it.
  A change to how a line's `method` and `id` are read (`Head::of`) breaks it, which `tests/mcp/away.rs` holds.
  A test whose fake app answers and then closes reads what the app heard before it closes, since one that closes first passes or fails by the scheduler's order.
- The shim passes on the app's answers for a second (`GRACE`) once the agent's input closes, and once a line it could not write to the app found the app gone, before its own server answers what is left, so a test reads only what the app wrote within that second.
- A connection serves `Audited` (`server.rs`), the handler wrapped as an rmcp `Service`, since rmcp refuses a `tools/call` with unusable `_meta` before it calls the handler, and the handler's own refusal of an unknown tool writes no line: a test or a caller that serves the handler alone leaves such a call without its audit line.
- The shim's own server and the app answer alike what fits no tool: an unknown tool with `-32602`, and arguments that fit no schema with `mcp.invalid-argument`, which the shim's server checks before it says that Twigo is not running.
- `World` in `tests/mcp/world.rs` and the core's agent tests serve a core over `twigo_cache::fake`, which lists the objects a test put as they were put, whole ones for a list of metadata too, so the bytes a releases list reads there are more than a real server sends.
