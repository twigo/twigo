---
paths:
  - "Cargo.toml"
  - "Cargo.lock"
  - "crates/*/Cargo.toml"
  - "apps/*/src-tauri/Cargo.toml"
  - "apps/devhost/Cargo.toml"
  - "bench/**/Cargo.toml"
  - ".github/dependabot.yml"
  - ".github/workflows/**"
  - "deny.toml"
---

# Checks and gotchas: dependencies

- k8s-openapi moves only together with kube: kube 5.0 requires `^0.29`.
  Dependabot bumps both in its `kube` group; a group PR that carries only k8s-openapi cannot build until a kube release requires that version.
- json-patch moves only together with kube-core: `kube::api::Patch::Json` takes the `json_patch::Patch` of kube-core's own json-patch, `^4` in kube-core 5.0.0 and 5.1.0, and the bench harness builds that patch.
  With json-patch 5 beside it the harness fails to compile (`expected json_patch::Patch, found a different json_patch::Patch`), which failed every live job of Dependabot's PR #50 on 2026-11-14; json-patch 5's source differs from 4.2.0's only in its `jsonptr` requirement, 0.7.1 to 0.8.2.
  Dependabot ignores json-patch majors until kube-core requires 5.
- jiff moves only together with kube-core and k8s-openapi: kube-core's `LogParams::since_time` is a `Timestamp` of the jiff both require, `^0.2` in kube-core 5.1.0 and k8s-openapi 0.29.0, and twigo-sessions sets it from its own.
  With jiff 1.0 beside it twigo-sessions fails to compile (`expected k8s_openapi::jiff::Timestamp, found jiff::Timestamp`, `logs/stream.rs:585`), which failed `rust`, `app`, `macos` and every live job of Dependabot's PR #71 on 2026-11-21.
  Dependabot ignores jiff majors until kube-core and k8s-openapi require 1.
- rmcp stays on `=3.15.0`: it logs each request's arguments and each result at `trace`, at `debug` before 3.13.0 (its issue #1561), `twigo-log` caps its target at `info` whatever the filter says, and a new release is a PR of its own, which Dependabot opens outside its group, that reads what the release logs and what it refuses before a service hears it.
  In Dependabot's PR #140 clippy failed on another crate of the group before any test ran, which hid that rmcp 3.13.0 took a call whose params fit none out of the audit log.
  It requires jiff `1`, so the lock holds jiff 0.2.46, which kube-core, k8s-openapi and Twigo use, and 1.1.0, which only rmcp requires (`cargo tree -i jiff@1.1.0`, 2026-12-04).
  rmcp's jiff stays inside it (`time.rs` of 3.15.0, whose functions are `pub(crate)`, is the one non-test use), so the two never meet, and `cargo deny` warns of the duplicate.
- tokio-tungstenite moves only together with kube-client, which requires `0.30.0` in 5.2.0 for its WebSocket sessions, so the development host shares its tungstenite; axum 0.8.9 would bring a second one, so the host has none.
- gtk, gdkwayland-sys and gdkx11-sys, which twigo-keyboard builds on Linux, move only together with Tauri's gtk: gtk-sys and gdk-sys link their C library once per graph (`links = "gtk-3"`, `"gdk-3"`).
  With tauri 2.13, on gtk 0.19, and 0.18 beside it Cargo could not resolve the lock at all (2026-12-05).
- Linux builds two D-Bus stacks: twigo-netmon, which listens on the system bus, has zbus 6, since RUSTSEC-2026-0724 is fixed only from 6.9.0, and `tauri-plugin-opener` and `tauri-plugin-single-instance` require 5.
  `deny.toml` ignores the advisory for the plugins, so it no longer says when twigo-netmon falls below 6.9.0.
- TLS takes aws-lc-rs alone: `rustls`, `hyper-rustls`, `tokio-rustls` and `rcgen` name it, and `kube` too, with its default features off, since they name `ring`.
  A crate that turns `ring` on beside it leaves rustls two providers, and `ClientConfig::builder()`, which kube's `rustls_client_config` calls for every client, then panics, as rustls picks a process default only when exactly one is on (`CryptoProvider::from_crate_features`, rustls 0.23.48).
  `cargo tree -i ring --target all` finds nothing; `Cargo.lock` still lists ring 0.17.14, which rustls-webpki's weak feature `ring?/alloc` keeps there unbuilt ([cargo#10801](https://github.com/rust-lang/cargo/issues/10801)).
- `cargo deny --locked check` reads `deny.toml` (cargo-deny 0.22.2 in CI): an advisory is fixed by an update of the lock file, and one that no release fixes yet is ignored only with a reason and an `@todo`.
- Every action is pinned to a commit with its tag in a trailing comment, which Dependabot keeps current; resolve a tag with `gh api repos/<owner>/<repo>/git/ref/tags/<tag>`, dereferencing an annotated tag to its commit.
