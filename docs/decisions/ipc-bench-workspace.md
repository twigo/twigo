# The IPC bench's Tauri apps stay in the repository and out of the workspace's default commands

Decided 2026-11-28 (ARCHITECTURE 6.7, 7.3).

## Context

`bench/ipc` and its two apps, `bench/ipc/brownfield` and `bench/ipc/isolation`, answer M0's questions on tier-2 frames and on the isolation pattern's cost ([spike](../spikes/tauri-isolation.md)).
The extension runtime that needs them comes last (7.2, D14), but 6.7 and 7.3 say CI repeats the frame probe on every Tauri and wry update, which `webview.yml` does.

`isolation` turns on tauri's `isolation` and `uuid` features, and Cargo unifies the features of the packages one command selects.
`cargo clippy --workspace` and `cargo test --workspace` therefore checked and tested a tauri the app never ships with, and every workspace build linked two more Tauri apps.

## Decision

- **`default-members`** of the root manifest holds the app, the harness and every crate, and not the three bench packages.
- **The workspace's Rust commands run without `--workspace`**, in CI and in `CONTRIBUTING.md`: `--workspace` selects every member whatever `default-members` says, and `--exclude` for the three would be a list to keep in step in each command.
- **Only `bench/ipc/run.sh`, `bench/ipc/linux.sh` and `webview.yml` build the bench's apps**, each with `-p twigo-bench-ipc-<pattern>`, which `default-members` does not change.
- The three packages stay in `members`, so they keep the workspace's lock file, lints and dependency versions.

## Why

- For the default members `cargo tree -e features -i tauri` shows the features that `-p twigo` shows; with `--workspace` it also shows `isolation` and `uuid` (cargo 1.99.1, tauri 2.12.7, 2026-11-28).
- Deleting the apps and `webview.yml` until tier 2 returns would go against the mitigations of 6.7 and of 7.3's risk table, and the probe is cheap to keep: it runs when `bench/ipc`, the Cargo files or `clippy.toml` change, and weekly.
- One list in the manifest cannot drift from the commands that read it.

## Consequences

- CI's clippy and test steps no longer check the bench's three packages: `webview.yml` lints and builds them and runs the probe.
- A command that names `--workspace` builds the bench's apps with the unified features, which is not what the app ships with.
- A package added to the workspace goes into `default-members` unless it is one of these.

## Where it is implemented

- `Cargo.toml`, `.github/workflows/rust.yml` and `CONTRIBUTING.md`.
- `bench/ipc/run.sh` and `.github/workflows/webview.yml` build the apps.
- The rule [`.claude/rules/workspace.md`](../../.claude/rules/workspace.md) holds it for work in the manifest, the bench and the workflows.
