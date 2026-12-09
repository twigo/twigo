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

- `bench/harness/tests/live/view.rs` creates `bench/bench` at 5,000 pods, runs `twigo-bench churn` for 20 s and deletes the namespace `bench`, so it refuses a cluster that has the namespace `bench` already, such as one `bench/pods.sh` scaled; the harness's fixture has none.
  The churn restarts every pod that carries `bench.twigo.io/churn=true` in any namespace, so on a cluster that holds the fixture it restarts the fixture's 5,000 hot pods too; that run was not tried.
- The IPC bench: `export TWIGO_BENCH_DIR=$(mktemp -d)`, then `bench/ipc/run.sh frames` or `bench/ipc/run.sh cost 3` on macOS, and `bench/ipc/linux.sh frames` for WebKitGTK in Docker.
  Each run opens a window and exits by itself.
- The bench harness ([bench](../../docs/bench.md)): `export TWIGO_BENCH_DIR=$(mktemp -d)`, then `bench/harness.sh [--pods 5000|20000|50000] [kubeconfig]` on macOS with the screen unlocked, Low Power Mode off (WebKit draws every page at half speed under it, which its record of the page does not show, so the driver fails the run, [bench](../../docs/bench.md#the-window); no run was made with it on) and `kubectl` on `PATH` (`log show` reads WebKit's record of the page, as an account in the `admin` group in every run so far, and was not tried outside it, [bench](../../docs/bench.md#webkits-record-of-the-page)), and at 5,000 pods, the default, local port 8080 free (the app opens a port-forward on it).
  Without a kubeconfig it creates its cluster, kind 1.37 with 10, 24 or 60 kwok nodes, makes [the fixture](../../docs/bench.md#the-fixture) on it and deletes the cluster at the end.
  A kubeconfig it is given must be a cluster that `twigo-bench fixture check --pods N` passes, or the harness stops at once; one that `bench/pods.sh` scaled does not pass.
  At 5,000 pods it makes and deletes the namespace `bench-sessions` in it, deleting one an earlier run left first.
  At 20,000 and 50,000 pods it runs [the cases](../../docs/bench.md#the-cases) in place of the sessions.
  The app asks for no focus and its window stays at the screen's left edge, behind other windows, so the desktop stays in use; the bench app came to the front at each launch all the same (2026-12-09, [bench](../../docs/bench.md#webkits-record-of-the-page)), and WebKit counts the window active at the start, so the bench keeps the page from napping once another app is activated; the report prints, and its JSON lands in `$TWIGO_BENCH_DIR/harness`.
- The fixture alone: `cargo run --release -p twigo-bench -- fixture apply --kubeconfig <path> --pods 20000` brings a kwok cluster to that size's shape and waits until every pod runs, deleting only the Deployments of the fixture that the shape lacks.
  `fixture check` with the same flags writes nothing, and prints a JSON line of the fixture's counts or fails with what differs ([the fixture](../../docs/bench.md#the-fixture)).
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
- A 50,000-pod cluster takes most of a Docker VM's memory: on kind 1.37 with 60 kwok nodes the control plane's container held 10.1 GiB on a fresh cluster after `fixture apply --pods 50000`, and 12.3 GiB on one that had been resized to 20,000 and back, of the 15.6 GiB given to Docker (2026-12-09, [what it costs](../../docs/bench.md#what-it-costs)).
- Make the sizes on a fresh cluster in rising order: at 50,000 pods etcd's storage is 754 MiB on a fresh cluster and was 1,287 MiB on one resized to 20,000 and back, 1,088 MiB before that (2026-12-09), and `bench/cluster.sh` raises etcd's quota to 8 GiB for it ([the etcd quota](../../docs/bench.md#the-etcd-quota)).
- kwok's controller opens its watch of every pod at resource version 0 again each time the watch's timeout ends, 309 to 435 s in three seen (kwok v0.8.0, 2026-12-09), and the API server sends it every pod once more: a case with that between its two snapshots reads the cluster's pods more in its events and one more streaming list at cluster scope, and the report marks its events cell on 1.37, where the app's lists stream and the server counts them, and may not elsewhere ([the limits](../../docs/bench.md#the-limits-of-the-cases)).
- `fixture check` fails on pods that are not the fixture's, which only a person removes: a running pod with the churn label and not the fixture's, or one outside `kube-system`, `local-path-storage` and `bench-sessions`.
  A cluster that `bench/pods.sh` scaled never passes it ([`fixture check`](../../docs/bench.md#fixture-check)).
- `bench/pods.sh` annotates every pod it scales with its own usage, one `kubectl annotate` each, 16 at a time: 200 pods took 1.5 s (2026-11-13), the time at 5,000 is not measured.
- WebKit paints nothing while the screen is locked, with the display asleep or awake: the document turns `hidden` and `requestAnimationFrame` stops, so the bench driver fails at once rather than measure.
  A window that others cover turns `hidden` too, unless WebKit's occlusion detection is off, as in the bench ([bench](../../docs/bench.md#the-window)).
  A window that is not key has its page napped 5 s after it turns visually idle, its frames then 149 ms apart at most, unless the page's process suppression is off, as in the bench; the half-speed drawing of a visually idle page stays ([bench](../../docs/bench.md#the-window)).
- A process started from a terminal has the terminal as its responsible process, and so do its `com.apple.WebKit.*` processes; `twigo-bench launch` starts the app responsible for itself, and `twigo-bench sample` refuses an app that is not.
- The bench build has the identifier `io.twigo.ide.bench`, so it shares neither the single-instance lock nor the window state with Twigo.
- WebContent's physical footprint misleads: pages WebKit reused stay off it and unmapped graphics count on it, so read resident size and the `WebKit Malloc` zone's allocated bytes in `vmmap -summary`; blocks of 16 KB in `heap` are JavaScriptCore's heap ([bench](../../docs/bench.md#on-the-rust-path)).
- `bench/` scripts run on macOS's bash 3.2: no associative arrays, and no `$(…)` inside a command's arguments where its failure must stop the script.
