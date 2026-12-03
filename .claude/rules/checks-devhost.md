---
paths:
  - "apps/devhost/**"
---

# Checks and gotchas: twigo-devhost

## Commands

- Its tests: `cargo test -p twigo-devhost --tests`; the fatal path's test runs a duty that keeps panicking, so it needs the feature: `cargo test -p twigo-devhost --features inject --test devhost binary::`.
- The host as it ships, without the dev-dependencies' `test-util`: `cargo check -p twigo-devhost --bin twigo-devhost`.
- Running it: `TWIGO_KUBECONFIG=<kind kubeconfig> TWIGO_DEVHOST_TOKEN=$(openssl rand -hex 32) TWIGO_DEVHOST_ORIGINS=http://localhost:1431,http://127.0.0.1:1431 cargo run -p twigo-devhost -- --layout us`.
  It prints `twigo-devhost listening on ws://127.0.0.1:<port>` and nothing else on stdout; stop it by its pid with SIGINT, SIGTERM or SIGHUP, which writes the state and removes its directory.
  It ends the same way when its stdin closes, Ctrl-D in a terminal included, so run it in the foreground or give it a pipe.

## Gotchas

- `cargo test` builds the binary with the dev-dependencies' features, `twigo-core`'s `test-util` among them, so only `cargo check --bin` above shows that the binary calls none of it.
- The binary's tests start it with a cleared environment, a `HOME` and `TMPDIR` of the test's own, so its directory is made where the test can see that it is gone, and a pipe on its stdin that they keep open: a null stdin would end it at once.
- tungstenite's message and frame limits bound only what the host reads; what it writes, up to a Helm release of about 1 MB, is bounded by the connection's queue.
