---
paths:
  - "packages/**"
  - "apps/desktop/src/**"
---

# Checks and gotchas: the webview

## Commands

- The UI in a browser, on the real core: `TWIGO_KUBECONFIG=<kind kubeconfig> pnpm --filter @twigo/desktop browser`, then http://localhost:1431/; the command starts the development host, `twigo-devhost`, and serves the page for it, and `TWIGO_LAYOUT` picks the keyboard layout the host reports.
- How kubectl reads YAML, which the manifest editor's parser is held to: `node record.mjs` in `packages/kube/test/k8s-yaml` has Go read each text of its `cases.json` and each value of `values.ts` as our writer writes it, with the sigs.k8s.io/yaml and go.yaml.in/yaml/v2 versions Kubernetes pins, rewrites `read.json` and `written.json` beside it and prints what changed; add a case to `cases.json`, run it again, and refresh what the parser refuses with `pnpm --filter @twigo/kube exec vitest run src/edit/object.test.ts --update`.

## Gotchas

- A test scripts the backend it needs with `createFake` of `@twigo/protocol/testing`, which disposes it when the test ends.
  A reply is a value, a function of the request, a promise the test holds (`hold`) or an `IpcError` by code (`refuse`); a command nobody scripted fails the test, naming it, unless it is one the fake answers at startup.
  A stream or a watch the webview opens is `fake.stream(command)`: the test pushes its messages, which the fake numbers, and reads its acks.
  A plan and its run are `fake.action`.
  The helpers over it are `testWorkbench` of `@twigo/workbench/fake`, `openReport` of `packages/workbench/src/report/fake.tsx`, and `mountKube`, `openList`, `setupEdit`, `setupManifest` and `fakeShells` of `packages/kube/test/fake.tsx`.
  `createMockBackend` of `@twigo/protocol/testing` stays for the tests not yet moved, and the one of `@twigo/protocol/mock` leaves its timers running past the test and its jsdom.
- `packages/kube/test/k8s-yaml/read.json` and `written.json` are recorded by `node record.mjs` beside them, and `refused.json` by the test that reads them: never edit them by hand.
- Tailwind scans `packages/` through `@source "../../../packages"` in `apps/desktop/src/index.css`.
  A glob such as `packages/*/src` there generated no utilities from the packages (Tailwind 4.3.3, 2026-10-31).
- eslint-plugin-react-hooks warns that `useVirtualizer` cannot be memoized by React Compiler; the app does not run the compiler, so the warning stays visible rather than silenced.
