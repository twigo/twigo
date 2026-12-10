# Checks and gotchas

## Commands

- Rust, one crate: `cargo test -p twigo-cache`, `cargo clippy -p twigo-cache --all-targets -- -D warnings`, `cargo fmt --all --check`.
- Rust, as CI runs it: `cargo clippy --all-targets --features live -- -D warnings`, `cargo test --tests`, `cargo test --doc`; never `--workspace`, which builds the IPC bench's apps ([workspace](workspace.md)).
  The tests that need a cluster are targets with `required-features = ["live"]`: `cargo test --tests` leaves them out, and clippy needs the feature to lint them.
- One Rust test: `cargo test -p twigo-cache --test cache table_fixtures::<name>`.
- Frontend: `pnpm -r typecheck`, `pnpm -r lint`, `pnpm -r test`, `pnpm format:check`; one package: `pnpm --filter @twigo/workbench test`.
- The app: `TWIGO_KUBECONFIG=<kind kubeconfig> pnpm tauri dev`; the CI build is `pnpm tauri build --debug --no-bundle`.
- A panic in the app: build with `--features inject` (`pnpm tauri dev --features inject`, or `cargo build -p twigo --features inject`) and start it with `TWIGO_PANIC=<name>`, the name of a duty or an item (ARCHITECTURE 2.1), such as `unlock expiry`: it panics each time it runs, so a duty starts again three times and the fourth panic shows the dialog, a sheet on Twigo's window.
  Give the check build an identifier of its own (`TAURI_CONFIG='{"identifier":"io.twigo.ide.check"}'` when it is built) and a temporary `HOME`, so it shares neither the single-instance lock nor the state of the Twigo that is running.
- Live tests against kind, one release: `export TWIGO_BENCH_DIR=$(mktemp -d)`, then `bench/test-matrix.sh 1.37`.
  Without an argument it runs every supported release.
- A cluster to keep: `export TWIGO_BENCH_DIR=$(mktemp -d)`, `kubeconfig=$(bench/cluster.sh up <name> 1.37 | tail -1)`, then `TWIGO_TEST_KUBECONFIG=$kubeconfig bench/live-tests.sh`, and `bench/cluster.sh down <name>` with the same `TWIGO_BENCH_DIR` when done.
  `bench/live-tests.sh` is the one run of the live tests that CI and `bench/test-matrix.sh` share: it fails unless it ran as many tests as `cargo test … --features live -- --ignored --list` shows for the same crates, since an `--ignored` run without the feature builds no cluster test and still passes.
- Before a push, run only the checks the change affects.
  CI runs the rest: the live tests on every release when anything under `crates/`, `bench/harness`, `bench/cluster.sh`, `bench/live-tests.sh`, `bench/pods.sh` or the Cargo files changes, the webview's smoke on 1.37 (`pnpm --filter @twigo/desktop smoke`, [the webview checks](checks-webview.md)) when anything under `crates/`, `apps/` or `packages/`, `bench/cluster.sh` or the Cargo and pnpm files changes, and the frame probe on WebKitGTK when `bench/ipc` or the Cargo files change.

## Gotchas

- On macOS a debug build's debug info stays in `.rcgu.o` files beside it (`split-debuginfo = "unpacked"`), and every incremental build leaves its own in `target/debug/deps` without removing the old ones.
  At 492,498 of them (3 days of work, 2026-11-03) starting an FSEvents stream in a test binary there took 1–3 s, the same binary copied to `target/debug` 0.5 ms, so twigo-kube's kubeconfig watcher tests, which start one per watch and unwatch, timed out in parallel.
  When they time out locally, count the files (`find target/debug/deps -maxdepth 1 | wc -l`) and `cargo clean`.
- pnpm 12 comes from `packageManager`, and pnpm installs the Node of `devEngines.runtime`.
  An install fails on a package younger than a day (`minimumReleaseAge`): pin the previous version instead of excluding the new one.
- `tsc` is TypeScript 7 (`@typescript/native`), while `typescript` is `@typescript/typescript6`, the API typescript-eslint needs.
  Keep both aliases.
- The app reads the kubeconfigs kubectl reads, the user's real clusters among them, unless `TWIGO_KUBECONFIG` names one file: in debug and bench builds only that file's `kind-*` and `kwok-*` contexts count, so development and tests always set it.
  With a `HOME` of its own the app also keeps its state and window position apart, since Tauri finds the app-data directory through `HOME`.
- Kubernetes clients come only from `twigo_kube::client::Clients`: `api` speaks HTTP/2, `sessions` HTTP/1.1 for exec, attach and port-forward.
  `api` counts its streams and puts watches on connections of their own, 1,000 at most by default (`Options::budgets`), so a test or tool that opens more raises the budget, or its watches wait.
  Never `~/.kube/config` or the current context (clippy refuses `Config::infer()` and the other calls that read them, `clippy.toml`): tests and examples take their cluster from `twigo_kube::testing::cluster()` (or `kind()` where they need a kubelet), which reads `TWIGO_TEST_KUBECONFIG` and refuses contexts other than `kind-*` and `kwok-*`.
- `Clients::new` takes the gate of the context it is for, so no client goes around the policy: the app's comes from `Policy::gate`, and tests and tools that own their clusters pass `Gate::unrestricted()`, which exists only under `twigo-policy`'s `test-util` feature.
- A command's handler that answers now runs on its transport's thread, in the app the main thread and in the development host a thread of each connection, outside tokio's runtime, where `tokio::spawn` panics; tests that call the core inside `#[tokio::test]` never see it.
  A core method that spawns is `async`, so its handler answers later, as `command_execute`'s does.
- A crate's integration tests are modules of one binary, `tests/<name>/main.rs`, and its cluster tests are modules of its `live` binary behind `required-features = ["live"]`; one that needs a process of its own is a target of its own, with the reason in the crate's manifest ([decision](../../docs/decisions/test-binaries.md)).
  The modules of the `live` binary run in parallel against one cluster: a test makes what it needs in a namespace of its own, and where it lists across namespaces it takes the whole list.
- A test that counts connections with `lsof` gets a test binary of its own, because `lsof` counts the whole process.
  `crates/twigo-core/tests/forward_release.rs` has one for the same kind of reason: it binds the port a forward has just closed, and on macOS a child that another test spawns at that moment holds a copy of the closed listener until its program starts, so nothing in it spawns.
- Files under `crates/*/tests/fixtures` are recorded server responses: never reformat or edit them by hand.
- Files under `crates/*/tests/kept` are the bytes Twigo writes for a file it keeps for a person, written by hand to match its writer, which their tests hold byte for byte: change one with its format, never reformat it ([kept files](kept-files.md)).
