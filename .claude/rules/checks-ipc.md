---
paths:
  - "crates/twigo-ipc/**"
  - "packages/protocol/src/generated.ts"
---

# Checks and gotchas: twigo-ipc

- The TypeScript of the IPC types: `TWIGO_UPDATE_TYPESCRIPT=1 cargo test -p twigo-ipc --test ipc typescript`.
- A command `commands!` lists is in `NAMES`, which the app's `build.rs` declares and its `setup` allows at runtime, so a new command reaches the main window with no capability file edited.
- A channel's `Frame` is JSON or a terminal's raw bytes, which each transport writes in its own way: Tauri as an `ArrayBuffer`, the development host as a binary frame after the channel's id in 4 bytes, big-endian, so a new kind of frame changes both transports and the webview's readers of each.
