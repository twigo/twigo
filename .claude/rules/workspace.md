---
paths:
  - "Cargo.toml"
  - "bench/ipc/**"
  - ".github/workflows/**"
---

# The workspace's commands

- Run the workspace's Rust commands without `--workspace`: `cargo clippy --all-targets --features live -- -D warnings` and `cargo test` select `default-members`, which leave out the IPC bench's three packages ([decision](../../docs/decisions/ipc-bench-workspace.md)).
  `--workspace` selects every member whatever `default-members` says, and it gives the app's tauri the `isolation` and `uuid` features that only the bench turns on.
- A new member goes into `default-members` too, unless it is one of the IPC bench's.
- `apps/devhost` is a default member that the app never depends on, so no Tauri reaches its tree: `cargo tree -p twigo-devhost -e all -i tauri` finds no such package.
- The bench's apps are built by `bench/ipc/run.sh`, `bench/ipc/linux.sh` and `webview.yml` alone, each with `-p twigo-bench-ipc-<pattern>`, and `webview.yml` lints all three.
