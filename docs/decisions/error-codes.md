# Every error has a code, and a code is a closed enum with its wire name written out

Decided 2026-11-21.

## Decision

- `IpcError` is `{ code, kind, message, blocked, server }`.
  It is built only through `IpcError::new(code, message)`, which sets `kind` from the code.
- `ErrorCode` is one closed enum in `crates/twigo-ipc/src/error.rs`, each variant with its wire name, `family.condition`, written out beside it.
  A Rust rename never moves the wire.
- A code a release has shipped is never reused or removed, and its wire name and kind never change: an issue, a log or a person's note may name it.
  A code that no site builds any more stays.
  Before the first release a code that turns out to name no condition goes outright, as `exec.failed` did once an exec's end took the `server.*` code of its status.
- `kind` is derived by `ErrorCode::kind`, which is total, and stays on the wire for the webview, which branches on `code` where one condition matters.
- The core's retries, sign-ins and refusals branch on the `Class` that `twigo_kube::errors::classify` gives a failed request, computed once where the failure is told and carried beside its `IpcError` where a reader needs both; no reader of a failure reads `kind` (decided 2026-12-02).
  A context's clients that cannot be had carry their class in `ConnectError`, which is not a request's failure: a plugin that is not trusted yet is a `Credential` there too.
- A code names a condition, not a site: sites that say one thing share a code, and `message` carries what differs.
- The API server's `reason` and `causes` travel as data in `server`, never as a Twigo code: an aggregated API or a webhook can answer any reason.
- A test holds a code, never a message's text.
- `crates/twigo-ipc/tests/ipc/error_codes.rs` pins every wire name and kind in a literal table.
  `TWIGO_UPDATE_TYPESCRIPT=1 cargo test -p twigo-ipc --test ipc typescript` writes `ErrorCode` into `generated.ts` and the table of kinds into `errorKinds.ts`, from which the webview takes `kind`, so it cannot disagree with Rust.

## Why

- A message is for people and changes with the wording: a test in `crates/twigo-sessions/src/logs/stream.rs` held `error.message.starts_with("failed to try resolving symlinks")`, and a cluster's refusal was worded in four places that disagreed.
- A kind is the webview's coarse word for what went wrong, and a finer kind would make each new condition an edit in every reader of it, while a string code is checked by nothing.
- Seven readers of a failure, the upstream, the hub's reviews, discovery, the metrics poll, log streams, forwards and an object read, each decided again what it meant for their retries, and `kind` alone did not tell enough: a plugin that timed out is `credentials.plugin-timeout`, kind `Timeout`, which a reader that forgets to ask `no_credential` first retries, running the plugin again, and four of them had to remember it.
  A forward passes that timeout on purpose (ARCHITECTURE 4.6), so the copies had to differ by one flag, which `Class::Credential { unanswered }` holds in one place.
- Branching on the core's own class frees the wire: a code's kind is pinned for the webview and an issue that names it, and the core's retries no longer change with it.
- A code is something to search for, copy and report, and unlike a message it carries no host, path or value.
- A closed enum makes the webview's tables over `ErrorCode` exhaustive, and the generated union fails to compile where a code is missing.
