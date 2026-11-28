---
paths:
  - "bench/**"
  - "docs/bench.md"
  - "apps/desktop/src-tauri/tauri.bench.conf.json"
  - "crates/twigo-policy/examples/gate_cost.rs"
  - ".github/workflows/kubernetes.yml"
---

# Checks and gotchas: the bench

## Commands

- `bench/harness/tests/view_live.rs` creates `bench/bench` at 5,000 pods, runs `twigo-bench churn` for 20 s and deletes the namespace `bench`, so it refuses a cluster that has it already, such as one the bench harness scaled.
- The IPC bench: `export TWIGO_BENCH_DIR=$(mktemp -d)`, then `bench/ipc/run.sh frames` or `bench/ipc/run.sh cost 3` on macOS, and `bench/ipc/linux.sh frames` for WebKitGTK in Docker.
  Each run opens a window and exits by itself.
- The bench harness ([bench](../../docs/bench.md)): `export TWIGO_BENCH_DIR=$(mktemp -d)`, then `bench/harness.sh` on macOS with the screen unlocked, `kubectl` on `PATH` and local port 8080 free (the app opens a port-forward on it); it creates and deletes its cluster, or takes the kubeconfig of one that `bench/pods.sh` scaled to 5000, and makes and deletes the namespace `bench-sessions` in it, deleting one an earlier run left first.
  The app asks for no focus and its window stays at the screen's left edge, behind other windows, so the desktop stays in use; WebKit counts the window active at the start all the same, so the bench keeps the page from napping once another app is activated; the report prints, and its JSON lands in `$TWIGO_BENCH_DIR/harness`.
- The bench app alone: `pnpm tauri build --no-bundle --features bench --config src-tauri/tauri.bench.conf.json`, then `TWIGO_BENCH=<dir> target/release/twigo-bench launch target/release/twigo`.
- State across ⌘Q and a restart, on macOS with the screen unlocked: `bench/restart.sh <kind kubeconfig>` after the debug build; it runs the app with a temporary `HOME` and presses keys through System Events, which needs the terminal's Accessibility permission.
- What the gate costs one request, which the harness runs for its row of the gate's share of the core's CPU: `cargo run --release -p twigo-policy --example gate_cost`.
- The churn generator alone: `cargo run --release -p twigo-bench -- churn --kubeconfig <path> --rate 100 --seconds 60 --log churn.jsonl`.

## Gotchas

- tauri-build fails unless the `isolation` features in `Cargo.toml` match the config's pattern, so each pattern of the IPC bench is a crate of its own: `bench/ipc/brownfield` and `bench/ipc/isolation`.
- Under the isolation pattern a `frame-src` must list the isolation frame's scheme, or every invoke waits forever.
  Tauri names it `isolation-<uuid>` anew on every build and adds it to `default-src` only, so `bench/ipc/isolation/src/main.rs` adds it to `frame-src` at startup from `Context::pattern()`.
- `bench/cluster.sh up` installs the metrics-server release whose README lists the cluster's minor, v0.8.1 for 1.33 and v0.9.1 for 1.34 and later (the compatibility matrix of its README at each tag lists 0.8.x for 1.31 and later and 0.9.x for 1.34 and later), with `--kubelet-insecure-tls`, kwok's `metrics-usage.yaml` and the annotation `metrics.k8s.io/resource-metrics-path` on each kwok node, and waits until every kwok node has a sample, which takes two scrapes; it checks the manifests against their pinned checksums.
  kwok's annotation needs metrics-server 0.7.0 or later (kwok v0.8.0, `resource-usage-configuration.md`), which both releases are.
  A new Kubernetes minor takes the release whose README lists it, with the checksum of its `components.yaml`.
- A kwok node's address is the IP of the kwok-controller pod, which metrics-server scrapes: after a restart of Docker, or of that pod, the node keeps the old address, and metrics-server logs `connection refused` for every kwok node, `kubectl top node` printing `<unknown>`.
  Patch each node's `status.addresses` to the pod's IP, or recreate the cluster.
- metrics-server leaves out a pod whose container reports zero CPU or zero memory (`decode.go` at v0.9.1), so a kwok pod annotated `kwok.x-k8s.io/usage-cpu: "0"` has no sample; a pod needs two scrapes, 20 to 45 s on kind 1.37 (2026-11-13), before it has one.
- `bench/pods.sh` annotates every pod it scales with its own usage, one `kubectl annotate` each, 16 at a time: 200 pods took 1.5 s (2026-11-13), the time at 5,000 is not measured.
- WebKit paints nothing while the screen is locked, with the display asleep or awake: the document turns `hidden` and `requestAnimationFrame` stops, so the bench driver fails at once rather than measure.
  A window that others cover turns `hidden` too, unless WebKit's occlusion detection is off, as in the bench ([bench](../../docs/bench.md#the-window)).
  A window that is not key has its page napped 5 s after it turns visually idle, its frames then 149 ms apart at most, unless the page's process suppression is off, as in the bench; the half-speed drawing of a visually idle page stays ([bench](../../docs/bench.md#the-window)).
- A process started from a terminal has the terminal as its responsible process, and so do its `com.apple.WebKit.*` processes; `twigo-bench launch` starts the app responsible for itself, and `twigo-bench sample` refuses an app that is not.
- The bench build has the identifier `io.twigo.ide.bench`, so it shares neither the single-instance lock nor the window state with Twigo.
- WebContent's physical footprint misleads: pages WebKit reused stay off it and unmapped graphics count on it, so read resident size and the `WebKit Malloc` zone's allocated bytes in `vmmap -summary`; blocks of 16 KB in `heap` are JavaScriptCore's heap ([bench](../../docs/bench.md#on-the-rust-path)).
- `bench/` scripts run on macOS's bash 3.2: no associative arrays, and no `$(…)` inside a command's arguments where its failure must stop the script.
