---
paths:
  - "crates/twigo-commands/**"
---

# Checks and gotchas: twigo-commands

- A command that `twigo_ipc::commands!` lists and the table has no `Handler` for does not compile, nor does a `Handler` of a type the list does not have: the table and `typescript()` expand the same list.
- A handler that answers now runs on its transport's thread: in the app the main thread, outside tokio's runtime, where `tokio::spawn` panics, so a handler whose core method spawns or awaits answers later, as `command_execute` does; tests that call the table inside `#[tokio::test]` never see it.
- A test that starts a `Log` calls `twigo_log::capture()` first: the capture sets the process's subscriber, and `Log::start` then keeps it, where the other order makes the capture panic.
