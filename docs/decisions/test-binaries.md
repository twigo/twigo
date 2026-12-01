# A crate's integration tests are one binary, and its cluster tests are one `live` binary behind a feature

Decided 2026-11-29.

## Context

Cargo builds every file under `tests/` as a binary of its own, and links each against the crate and everything it depends on.
twigo had 58 integration test targets, and `cargo test --tests` built 74 test executables of 2.14 GB with the unit tests (macOS, `CARGO_PROFILE_DEV_DEBUG=0`, 2026-11-28).

The tests that need a Kubernetes cluster are `#[ignore]`d, and CI's Kubernetes job ran them with `-- --ignored`.
Built without a cluster, `cargo test … -- --ignored` ran the 13 ignored tests of the libraries and passed where 185 were listed: a target of cluster tests that the run line did not build left no sign (kind 1.37.0, 2026-11-28).

## Decision

- **One binary per crate for its integration tests**: `tests/<name>/main.rs` with a module per file, named after the crate's area (`tests/kube/`, `tests/core/`).
  The modules run as threads of one process, as unit tests do, so a test that changes a process-wide thing (an environment variable, the current directory, a panic hook, a global allocator or subscriber) has a binary of its own.
- **One `live` binary per crate for its cluster tests**: `tests/live/main.rs` with a module per file, declared in the manifest as `[[test]] name = "live"` with `required-features = ["live"]`, and a feature `live = []` in the crate.
  Without the feature `cargo test --tests` neither builds nor lists them, and `cargo test -p <crate> --test live` fails with "requires the features: `live`" instead of passing with nothing run.
  Clippy runs with `--features live`, so the cluster tests are linted too.
- **A binary of its own only for a stated reason**, written in the manifest above its `[[test]]`: a global allocator that counts the heap (helm's `big`), the process's panic hook or log, or a program that runs itself again for a child (log's `hook`, `hook_before_log` and `process`), a list of problems that another test of the process reads (policy's `start_over`), a count of the process's connections by `lsof` (cache's `streams_live`) or of the API server's port-forward requests (core's `forward_live`), a restart of the API server (cache's `restart_live`), a port a child of another test may still hold (core's `forward_release`), no test harness (keyboard's `layouts`, env's `live`), or a display server a CI step starts (keyboard's `x11` and `wayland`).
- **The live run is `bench/live-tests.sh`**, which CI's Kubernetes job and `bench/test-matrix.sh` both call: it runs the live tests of the crates that hold them and fails unless it ran as many as `-- --ignored --list` shows for the same crates.
  A cluster test is `#[ignore = "needs TWIGO_TEST_KUBECONFIG"]` and takes its cluster from `twigo_kube::testing::cluster()`.

## Why

- Merging cut the integration targets from 58 to 28, and the feature leaves 8 of those out of `cargo test --tests`, so it builds 20: with the unit tests, 74 test executables of 2.14 GB became 36 of 0.74 GB, and a cold `cargo test --tests --no-run` took 36 s and 306 s of CPU where it took 39 s and 403 s (macOS, load average 5.9 to 10.9 before and 5.4 to 9.5 after, 2026-11-28).
- The feature keeps the build of a pull request free of binaries that cannot run without a cluster, and the count keeps a run line that builds none from passing: with `--features live` dropped from `bench/live-tests.sh`'s run it ran 13 of the 185 and exited 1, with it 185 of 185 and 0 (kind 1.37.0, 2026-11-28).
- A reason in the manifest keeps the next binary of its own from being added without one, and lets a later change see that the reason is gone.

## Consequences

- The modules of a `live` binary run in parallel against one cluster, where separate binaries ran one after another: a live test makes what it needs in a namespace of its own, named with a prefix of its own and a counter, and where it lists across namespaces it takes the whole list and picks its own rows out, since the other modules' objects are in it.
  Three runs of the live suite on kind 1.37.0 (2026-11-29) passed 185 of 185 each, and a list with a window of 40 rows over the pods of one node was the one test found to depend on what the other modules had made: it peaked at 37 and 39 pods on that node, and failed with 60 more in a namespace that sorts first.
- A test is run by its module path: `cargo test -p twigo-cache --test cache table_fixtures::<name>`, `cargo test -p twigo-core --features live --test live proxy:: -- --ignored`.
- A new crate with cluster tests adds the feature, the `[[test]]` entry and its place in `bench/live-tests.sh` and the Kubernetes job's build line.

## Where it is implemented

- The `[[test]]` entries and the `live` feature in the manifests of `twigo-cache`, `twigo-kube`, `twigo-core`, `twigo-sessions` and `bench/harness`.
- `bench/live-tests.sh`, `bench/test-matrix.sh` and `.github/workflows/kubernetes.yml`.
- The rule [`.claude/rules/checks.md`](../../.claude/rules/checks.md) holds it for work on tests.
