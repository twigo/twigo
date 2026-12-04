---
paths:
  - "crates/**"
  - "apps/desktop/src-tauri/**"
---

# Panics

- An app-wide duty is a task under the supervisor `Core::start` builds, never a loop spawned and forgotten; a thread of a duty tells the supervisor that it panicked through `twigo_panic::Reporter` ([decision](../../docs/decisions/panics.md)).
- An item that a person opens runs under `twigo_panic::contain`, whose owner keeps the sender outside it and sends the end the item already has, with `internal.panic`; nothing starts an item again.
- A command that answers later runs under `twigo_panic::contain` in the command table, which answers `internal.panic`; a plan whose run panics ends `Failed` and is never retried.
- A joined task that must not panic is joined with `twigo_panic::joined`, and a closure for the blocking pool runs through `twigo_panic::blocking`, never `.expect("… does not panic")`.
- Clippy refuses the calls `clippy.toml` names, which start a task, a closure for the blocking pool or a thread that nobody joins.
  A site that must spawn keeps the call under `#[expect(clippy::disallowed_methods, reason = "…")]`, and the reason says what owns the task or thread, what its panic ends and who sees it.
  A task or thread that is part of an item or a duty, and whose panic only the log shows, starts its reason with `uncontained:`: a debt against the rules above, which `git grep 'uncontained:'` lists.
  One that ARCHITECTURE 2.1 leaves to tokio starts it with `left to tokio (ARCHITECTURE 2.1):`.
- The lint does not see a `JoinSet`'s tasks, which the set joins, nor `hyper_util`'s `TokioExecutor`, which spawns inside hyper: review holds that no `.expect("… does not panic")` stands in for `joined` or `blocking`.
- Clippy has no setting that leaves tests out of it: a library opens its root with `#![cfg_attr(test, allow(clippy::disallowed_methods))]`, which its own non-test build does not see, and the root of an integration test, an example or a test double that spawns opens with `#![allow(clippy::disallowed_methods)]`.
- No `expect` or `unwrap` on an error that carries input text, such as a `KubeconfigError`.
- A test of a panic arms the name with `twigo_panic::inject::arm` in its own runtime and holds that the item ends or the duty starts again; the supervisor's contract is `crates/twigo-panic`'s own tests.
  Where the name's check comes before the path under test, as `list settle`'s comes before the task its first poll leaves, the test makes the work itself panic there, as a test double's `connect` can.
- A thread that checks the seam takes `inject::Scope::current()` where it is started and checks through it.
- A test that starts a core holds what `Core::start_for_tests` returns until its end: dropping it fails the test on a duty's panic nobody armed.
- A subscriber of `twigo-keyboard`'s layout watch runs in the OS's callback: `Shared::publish` calls it under `catch_unwind` and drops the one that panics, so no callback unwinds.
