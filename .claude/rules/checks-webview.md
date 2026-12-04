---
paths:
  - "packages/**"
  - "apps/desktop/src/**"
  - "apps/desktop/smoke/**"
---

# Checks and gotchas: the webview

## Commands

- The UI in a browser, on the real core: `TWIGO_KUBECONFIG=<kind kubeconfig> pnpm --filter @twigo/desktop browser`, then the URL it prints, http://127.0.0.1:1431/#token=<the run's token>, which is the one address it serves the page on and the host accepts, and a held port stops it from starting; the command starts the development host, `twigo-devhost`, and serves the page for it, `TWIGO_LAYOUT` picks the keyboard layout the host reports, and `TWIGO_DEVHOST_TOKEN` gives the token instead of a new one, `TWIGO_DEVHOST_FEATURES` the Cargo features it is built with (`inject`, for `TWIGO_PANIC`), and `TWIGO_DEVHOST_SEED` the directory the host starts from, which the command passes on to it as it is set ([the host's checks](checks-devhost.md)).
- The smoke, the page in Chromium on the real core, with axe in both themes: `export TWIGO_BENCH_DIR=$(mktemp -d)`, `kubeconfig=$(bench/cluster.sh up smoke 1.37 | tail -1)`, `kubectl --kubeconfig $kubeconfig apply -f apps/desktop/smoke/fixtures.yaml`, `pnpm --filter @twigo/desktop exec playwright install chromium` once, then `TWIGO_KUBECONFIG=$kubeconfig pnpm --filter @twigo/desktop smoke`.
  The command starts the host itself, on 127.0.0.1:1431, with a token its config makes and a `HOME` of its own.
  It writes nothing inside the repository, which Vite serves, since a trace records the page's URL and its fragment holds the token: the run's directory, mode 0700 under `$TMPDIR` or at `TWIGO_SMOKE_DIR`, holds the traces, the host's log, its `HOME` and its `TMPDIR`, and the run removes all but the traces of the failed flows, the host's log and Playwright's `.last-run.json`, which `--last-failed` reads, and prints where they are, so a passing run still leaves the log and that file.
  The config makes the directory only once it has checked `TWIGO_KUBECONFIG`, so a refused start leaves nothing.
  The flows share one host and change the fixtures (a scale, a key in a ConfigMap): apply them again after a failed run.
  The object page's flow reads the Deployment's events, which the API server keeps an hour (`--event-ttl`): on an older cluster delete `ticker` and apply the fixtures again.
  A flow that writes or opens a shell sets the context's type itself (`setType` in `smoke/app.ts`), since the host keeps it for the run and an unmarked context asks what it is first, so each flow passes alone: add `--grep "<its name>"`.
  A page that logs an error, or reloads without the flow's `reload` asking for it, fails its flow; what the app breaks and the flows pass over is listed in `smoke/app.ts`, each entry with its reason.
- How kubectl reads YAML, which the manifest editor's parser is held to: `node record.mjs` in `packages/kube/test/k8s-yaml` has Go read each text of its `cases.json` and each value of `values.ts` as our writer writes it, with the sigs.k8s.io/yaml and go.yaml.in/yaml/v2 versions Kubernetes pins, rewrites `read.json` and `written.json` beside it and prints what changed; add a case to `cases.json`, run it again, and refresh what the parser refuses with `pnpm --filter @twigo/kube exec vitest run src/edit/object.test.ts --update`.
- The tests run in a random order, each package's `vitest.config.ts` has `sequence.shuffle`, and a run prints its seed under its banner: `Running tests with seed "1796330230896"`.
  Run a failed one again with `pnpm --filter @twigo/<package> exec vitest run --sequence.seed=<seed>`, and add the file to run only it.
  The order follows from the seed and the number of tests in each file and suite, so a seed brings back its order only on the tree that printed it.
  The fix of a test that fails in some orders is what it shares with the others, never its seed.

## Gotchas

- A test scripts the backend it needs with `createFake` of `@twigo/protocol/testing`, which disposes it when the test ends.
  A reply is a value, a function of the request, a promise the test holds (`hold`) or an `IpcError` by code (`refuse`); a command nobody scripted fails the test, naming it, unless it is one the fake answers at startup.
  A reply that throws anything but an `IpcError` fails it too: a test that means such a rejection scripts it with `reject`.
  A stream or a watch the webview opens is `fake.stream(command)`: the test pushes its messages, which the fake numbers, and reads its acks.
  A plan and its run are `fake.action`.
  The helpers over it are `testWorkbench` of `@twigo/workbench/fake`, `openReport` of `packages/workbench/src/report/fake.tsx`, and `mountKube`, `openList`, `setupEdit`, `setupManifest` and `fakeShells` of `packages/kube/test/fake.tsx`.
- Sonner keeps its toasts in a state of its own, and a `Toaster` that mounts shows the ones still there.
  The setup of `ui`, `workbench` and `kube` dismisses them after every test with `dismissToasts` of `@twigo/ui/testing`, and `checkToastsDismissed()` in a test file of the package holds that: a test sees only its own toasts, and none cleans up for the next.
  A package whose tests mount a `Toaster` does the same.
- The page's time (`useNow` and `useNowAs`, `packages/kube/src/useNow.ts`) is read once and held until a microtask or a tick lets it go: a test that moves the fake clock with no tick to follow, by `setSystemTime` or by an advance with no timer running or short of the next tick, awaits `Promise.resolve()` before the next render reads it, or that render sees the held time.
- `packages/kube/test/k8s-yaml/read.json` and `written.json` are recorded by `node record.mjs` beside them, and `refused.json` by the test that reads them: never edit them by hand.
- Tailwind scans `packages/` through `@source "../../../packages"` in `apps/desktop/src/index.css`.
  A glob such as `packages/*/src` there generated no utilities from the packages (Tailwind 4.3.3, 2026-10-31).
- eslint-plugin-react-hooks warns that `useVirtualizer` cannot be memoized by React Compiler; the app does not run the compiler, so the warning stays visible rather than silenced.
