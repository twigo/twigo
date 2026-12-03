---
paths:
  - "crates/twigo-ipc/**"
  - "packages/protocol/**"
  - "crates/twigo-commands/**"
  - "apps/desktop/src-tauri/**"
  - "apps/devhost/**"
---

# IPC types

- Wire types live only in `crates/twigo-ipc`; `packages/protocol/src/generated.ts` is rendered from them, never edited ([decision](../../docs/decisions/ipc-codegen.md)).
- After changing a type or a command, run `TWIGO_UPDATE_TYPESCRIPT=1 cargo test -p twigo-ipc --test ipc typescript` and commit the module with the change.
- A new command is a `Command` impl in `crates/twigo-ipc/src/command.rs`, listed in `commands!`, and a `Handler` in `crates/twigo-commands/src/handlers.rs`; no transport and no mock has a handler of its own.
- A rule the webview copies from Rust is held by a case file in `packages/protocol/src` that Rust and the webview both run (`address-cases.json`, `text-cases.json`), and nothing is copied without one ([decision](../../docs/decisions/command-bus.md)); the cases only Rust runs are in its crate's `tests/cases`.
