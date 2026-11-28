---
paths:
  - "packages/**"
  - "apps/desktop/src/**"
---

# Checks and gotchas: the webview

## Commands

- The UI on the mock backend: `pnpm --filter @twigo/desktop dev`, then http://localhost:1420/ in a browser; its `?scenario=` and `?layout=` switches are listed in [the mock's README](../../packages/protocol/src/mock/README.md).
- How kubectl reads YAML, which the manifest editor's parser is held to: `node record.mjs` in `packages/kube/test/k8s-yaml` has Go read each text of its `cases.json` and each value of `values.ts` as our writer writes it, with the sigs.k8s.io/yaml and go.yaml.in/yaml/v2 versions Kubernetes pins, rewrites `read.json` and `written.json` beside it and prints what changed; add a case to `cases.json`, run it again, and refresh what the parser refuses with `pnpm --filter @twigo/kube exec vitest run src/edit/object.test.ts --update`.

## Gotchas

- A test makes its mock backend with `createMockBackend` of `@twigo/protocol/testing`, which disposes it when the test ends, timers included; the one of `@twigo/protocol/mock` leaves them running past the test and its jsdom.
- `packages/kube/test/k8s-yaml/read.json` and `written.json` are recorded by `node record.mjs` beside them, and `refused.json` by the test that reads them: never edit them by hand.
- Tailwind scans `packages/` through `@source "../../../packages"` in `apps/desktop/src/index.css`.
  A glob such as `packages/*/src` there generated no utilities from the packages (Tailwind 4.3.3, 2026-10-31).
- eslint-plugin-react-hooks warns that `useVirtualizer` cannot be memoized by React Compiler; the app does not run the compiler, so the warning stays visible rather than silenced.
