# Twigo architecture

Twigo is an open-source desktop IDE for Kubernetes: native, fast and keyboard-first.
It aims to show the person who runs many clusters what is wrong, why, and what changed, from the keyboard, with every change guarded (D13).
This document fixes the architecture; the M0 spikes in `docs/spikes/` correct it wherever they measured otherwise.

- Status: M2 in progress, its last step, the budgets at 5k pods (3.8), under way, 2026-11-26
- Stack: Tauri 2 (2.12.x), Rust with kube-rs (5.1.x, k8s-openapi 0.29), React 19 + TypeScript, Tailwind 4, shadcn/ui, pnpm monorepo
- Reference code: the retired NATS IDE at `6ee327f`, whose history survives only in a local checkout; section 1 maps what carries over

## 0. Context

### 0.1 Decisions taken with the owner (2026-10-31)

| #   | Decision                                                                                                                                                                                                                                                                                              | Consequence                                                                                                                                                                         |
| --- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| D1  | Kubernetes only. The NATS IDE is retired; NATS may come back as an extension.                                                                                                                                                                                                                         | One app in the monorepo, so there is no multi-domain shell. A NATS extension would later be the first real test of the API.                                                         |
| D2  | The first public release ships on macOS and Linux. Windows follows directly after.                                                                                                                                                                                                                    | Every design choice must work on WebView2. Only CI, signing and the test matrix for Windows are deferred.                                                                           |
| D3  | The extension ecosystem is open to third parties.                                                                                                                                                                                                                                                     | Isolation, capability grants, signing and a versioned API are needed from the first version of the API.                                                                             |
| D4  | Extension logic runs as WASM components inside the Rust core (wasmtime + WIT). The core renders declarative UI. Sandboxed iframes cover views that cannot be declared.                                                                                                                                | Credentials never leave Rust. Extensions keep running when the webview reloads. Section 5.3.                                                                                        |
| D5  | The core is an MCP server first (MVP). An agent panel over ACP that runs existing agents (Claude Code, Codex, Gemini CLI) comes later. Twigo has no LLM client of its own and needs no model keys.                                                                                                    | One policy layer covers the UI, extensions and agents. Section 6.6.                                                                                                                 |
| D6  | One space per cluster, which the interface calls a cluster. The opened ones are named rows at the top of the side bar; each holds one context, or a group of contexts for multi-cluster tables, with their own places, editors and layout. Comparing across spaces takes an explicit Compare command. | The active cluster's card in the side bar, or the start of the window's top row while the side bar is hidden, always says which cluster you are in and its namespaces. Section 4.2. |
| D7  | Lists come from server-side Table watches (`as=Table`, `includeObject=Metadata`). Metadata-only watchers serve only as indexes (owners, CRDs). The full object is fetched when it is opened.                                                                                                          | **This replaces the brief's "metadata-only watchers for lists"**: `PartialObjectMetadata` has no Ready, Status, Restarts or Node. Section 3.                                        |
| D8  | Good design is a requirement. The legacy design language (tokens, density, restraint) carries over.                                                                                                                                                                                                   | Section 4.9.                                                                                                                                                                        |
| D9  | Licence: Apache-2.0.                                                                                                                                                                                                                                                                                  | A patent grant for contributors and extension authors, and the CNCF default. `LICENSE` sits at the repository root.                                                                 |
| D10 | Bundle identifier `io.twigo.ide`. The repository and its releases live at github.com/twigo/twigo, which replaced the legacy repository.                                                                                                                                                               | A new updater key; the endpoint stays that repository's `latest.json`. Section 1.                                                                                                   |
| D11 | Extension manifests are `extension.json`, checked against a published JSON Schema.                                                                                                                                                                                                                    | Validation and completion in any editor. Section 5.4.                                                                                                                               |
| D12 | Kubernetes 1.33 and later. 1.32 left upstream support on 2026-02-28 and will be out of date by the time Twigo ships; older releases come back only if users ask.                                                                                                                                      | The test matrix runs from 1.33 to the newest release kind ships. Section 3.2.                                                                                                       |

Decisions taken with the owner on 2026-11-14, after the [strategic review](reviews/2026-11-fable-strategic-review.md):

| #   | Decision                                                                                                                                                                                                          | Consequence                                                                                                                                                                                                                                                                       |
| --- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| D13 | Twigo is not presented as an open Lens. It is for the person who runs many clusters and has to find what is wrong, why, and what changed, from the keyboard, with every change guarded.                           | The first lines of this document say so. "Performance is the product" stays an engineering principle (0.2).                                                                                                                                                                       |
| D14 | The extension runtime (D3, D4, D11) moves to the end of the roadmap. D3 and D4 stand.                                                                                                                             | M3 and the first beta ship without extensions. Until then a provider's clusters come through the kubeconfig and its exec plugin. Sections 5.3, 7.1, 7.2 and 7.4.                                                                                                                  |
| D15 | Agents read and propose, and the person applies. This is tried first and may change.                                                                                                                              | The MCP server gets no tool that writes, execs or forwards, and the grant `read + approved writes` that 6.6 planned is not built until this is revisited. The approval broker for child processes (6.4) is unchanged. Sections 6.6 and 7.1.                                       |
| D16 | At the first write to a context nobody marked, Twigo asks once what the context is. Protection is lowered only by a confirmed command that the audit log records; a kubeconfig or a provider can only tighten it. | A context nobody marked is `guarded` and its first write or exec asks what it is; locks from the kubeconfig, a provider or a type only tighten, and a person's choice wins both ways; mode, type and unlock are plans of the command bus that the audit log records. Section 6.4. |
| D17 | macOS builds are signed with the maintainer's personal Apple Developer membership, not a company's.                                                                                                               | Section 6.7 and the release work.                                                                                                                                                                                                                                                 |

### 0.2 Principles

1. **Performance is the product.**
   Watch only what is visible and keep full objects out of lists.
   The backend batches its changes and the frontend renders only the visible rows.
   Budgets are numbers that a harness checks (section 3.8).
2. **An IDE, not a dashboard.**
   The workbench has parts, editors with inputs, commands, keybindings, context keys and contribution points.
   Every action is a command.
   A user reaches every command from the palette and can bind it to a key.
3. **Safe by default.**
   The read-only lock, dry-run diffs and approvals are enforced in Rust at one point.
   The UI, extensions and the MCP server always go through it.
   A terminal goes through a policy proxy where its context is not read-write when it starts, or the admin's policy file says so, and runs with the person's own kubeconfig on a read-write context.
   The proxy guards against accidents but is not a security boundary (6.4).
4. **An open core that favours no vendor.**
   The products that Twigo's maintainer works on are named in the README, and CI keeps their names out of everything else but the dated reviews ([decision](decisions/neutral-core.md)).
   Another vendor's name is there only to work with that vendor's tool: a credential plugin, a controller's objects, an agent's configuration.
   Providers attach only through the extension API.
5. **Lazy everything.**
   No cluster connection, exec plugin, extension or watch starts until the user needs it.
6. **No account, no telemetry by default.**
   Crash reports are opt-in.
   A problem report is the person's to send: Twigo opens a page of their browser and sends nothing itself (4.10).

### 0.3 What the other clients teach

The sources are in the appendix.

| Their problem                                                                                                                                           | Seen in                                            | Twigo's answer                                                                                                                                                                                                          |
| ------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Login wall, paid tiers for basics (hotbar, MCP, extensions), closed source                                                                              | Lens since 2023                                    | Apache-2.0, no account, every core feature free (0.2)                                                                                                                                                                   |
| Full list of every kind with no `limit`; one watch per namespace; a full app instance per open cluster (iframes)                                        | Freelens / OpenLens                                | Shared, ref-counted Table watches per GVR and scope (per namespace, widened above 4 namespaces); one webview; per-cluster budgets (3.2)                                                                                 |
| Unbatched global events per watch event; full snapshot per change; merge on the UI thread                                                               | Kubeli, srelens, Aptakube                          | Rust coalesces, sorts and windows; one Channel per view; acks for flow control (3.5)                                                                                                                                    |
| Hangs with "All namespaces" on 30k pods; eager metrics on huge lists                                                                                    | Aptakube #499                                      | Rust owns sort, filter and window; metrics only for the namespaces of the rows in view, or of the whole list while it is sorted by CPU or Memory, and the cluster's for nodes, polled by a poller of its own (3.4, 3.6) |
| Freezes on big ConfigMaps                                                                                                                               | Aptakube #575                                      | Large values rendered lazily (3.6)                                                                                                                                                                                      |
| Exec plugins not found from a Dock launch; kubelogin re-run every 30 s, opening browser tabs; device codes lost; plugins run for every context at start | Lens #7956, Headlamp #7879, Freelens < 2.0         | Login-shell environment, a credential runner of our own: timeout, single-flight, no retry loops, visible prompts; connect only on space activation (6.1, 6.2)                                                           |
| Empty views after a fixed cache-sync timeout                                                                                                            | k9s PR #4023                                       | Typed view states: `syncing / ready / relisting / forbidden / unauthorized / error` (3.7)                                                                                                                               |
| Port-forwards tied to one pod; no failover behind a Service; random pod names restored                                                                  | k9s, Aptakube #384, #519                           | Forward targets are pods, Services or workloads, a Service's pods read through its EndpointSlices and a workload's from the Ready pods it controls, and a new pod is taken when the current one leaves (4.6)            |
| Extension API removed, rewritten or put behind a paywall; extensions break with each host React/MobX bump                                               | Lens 2024.9 and 2026.10, Freelens 2.0              | Versioned WIT kept side by side (Zed), no host libraries shared as implicit API, a fixture extension in CI (5.3)                                                                                                        |
| In-process plugins with no boundary; malware in plugin stores                                                                                           | Headlamp, Backstage, Obsidian, VS Code (GlassWorm) | WASM sandbox, capabilities declared and granted, signed packages, nothing executes in the workbench DOM (5.3, 5.6)                                                                                                      |
| A local proxy that breaks SOCKS, bastion and corporate proxies                                                                                          | Freelens #766, Lens #6063                          | No proxy in the UI path. The core talks to the API server directly through the kubeconfig proxy settings (6.3)                                                                                                          |
| Projects that died with their only sponsor                                                                                                              | Octant, Monokle, Kubernetic, Seabird               | Vendor-neutral core: no sponsor's product is in it (0.2)                                                                                                                                                                |

Worth taking:

- k9s `:` command grammar, aliases, single-key verbs, marks and plugin scopes.
- Lens catalog model: entities, sources and categories.
- Aptakube multi-cluster tables and kubeconfig `extensions` metadata.
- JET Pilot shared watch hub and credential broker.
- kftray port-forward ergonomics.
- Headlamp capability-gated native commands and per-plugin secure storage.

## 1. Reuse map from `legacy/`

The legacy repository already has a domain-free shell.
Its views, status bar, domains, watermark and commands go through registries, and an ESLint boundary rule keeps NATS code out of `shell/`.
That is the part worth carrying over.
Everything NATS-specific goes.

### Keep (move, rename paths)

| Legacy                                                                                                                                                                                                                                                                          | New home                                | Notes                                                                                                                                                                                                                                                                                           |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Monorepo tooling: `pnpm-workspace.yaml`, `tsconfig.base.json`, `eslint.config.js` (incl. the boundary rule), Prettier, husky + commitlint, `cliff.toml`, Dependabot, `.github/workflows/ci.yml` and `pr-title.yml`, issue/PR templates, CONTRIBUTING, SECURITY, CODE_OF_CONDUCT | root                                    | The boundary rule changes its target: the workbench must not import `packages/kube`.                                                                                                                                                                                                            |
| `.github/workflows/release.yml`, `RELEASING.md`, `apps/twigo/scripts/set-version.mjs`                                                                                                                                                                                           | root, `apps/desktop/scripts`            | The tauri-action matrix (macOS arm64 and x64, Linux on ubuntu-22.04), notarization secrets, updater signing, a draft release with `latest.json`. **Use the bundle identifier `io.twigo.ide` and a new updater key (D10)**, so the two apps share no app-data directory or single-instance lock. |
| Tauri plugin set (`src-tauri/src/lib.rs`): single-instance (registered first) and window-state now; updater, process, opener and dialog with the features that call them                                                                                                        | `apps/desktop/src-tauri`                | Window chrome stays: `titleBarStyle: Overlay`, `trafficLightPosition`, and the strict CSP.                                                                                                                                                                                                      |
| `libs/ui` (shadcn components, `theme.css` tokens, `cn`)                                                                                                                                                                                                                         | `packages/ui`                           | It is the base of the design system (4.9). The sparkline was not carried over. `code-viewer` (CodeMirror) is replaced by Monaco.                                                                                                                                                                |
| `apps/twigo/src/index.css`: typography (Inter `cv01`/`ss03`, weights 510/590, 13 px base, tabular numbers) and the dockview tab skin (selected-tab chip, no underline)                                                                                                          | `packages/ui`, `packages/workbench`     | Replaced, not carried over: the platform's UI font, with `ss06` for identifiers on macOS, weights 400 and 600, 13 px body text and the bundled JetBrains Mono, and a connected active tab (4.9).                                                                                                |
| `ErrorBoundary`, `PanelBoundary`, `store/zoom.ts`, `store/commandHistory.ts`, `lib/updater.ts` + `store/updateCheck.ts`, `shell/menu.ts` (native menu built from commands), `lib/appVersion.ts`                                                                                 | `packages/workbench`                    | `menu.ts` changes: it is built from the menu registry (5.1), not a hand-written list. `store/zoom.ts` became `src/zoom.ts`, which keeps the factor in the app's state while `apps/desktop` applies it (4.1).                                                                                    |
| Typed IPC errors: Rust `Error::kind` + TS `IpcError` (`lib/api.ts`, `nats/error.rs`)                                                                                                                                                                                            | `crates/twigo-ipc`, `packages/protocol` | Error codes and kinds are generated from Rust instead of written by hand ([decision](decisions/error-codes.md)).                                                                                                                                                                                |
| Bounded coalescing with a `dropped` counter (`nats/subscription.rs`)                                                                                                                                                                                                            | `twigo-sessions` (logs)                 | The same rule holds: never lose data silently, show the gap.                                                                                                                                                                                                                                    |

### Adapt

| Legacy                                                                                                   | Becomes                                                                     | Change                                                                                                                                                                                                                                                                  |
| -------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `lib/commands.ts` (static commands plus providers; `when` is a closure; one keybinding string)           | Command service, menu registry, keybinding service, context keys (5.1, 5.2) | `when` becomes a data expression evaluated against context keys. Handlers can live in the frontend, the backend or an extension. Keybindings get weights, chords, platform variants and user overrides.                                                                 |
| `shell/views.ts`, `shell/statusBar.ts`, `shell/watermark.tsx`, `shell/domains.ts`                        | Contribution registries: the side bar's places, what waits, editors, menus  | One registry per contribution point. Core features register through the same registries that extensions use, so the API gets dogfooded. `domains.ts` goes (D1).                                                                                                         |
| `shell/editorHost.ts` + `components/editor/EditorArea.tsx` (dockview)                                    | Editor service (4.3)                                                        | Panels are keyed by `EditorInput` URIs and opened through a resolver. Adds preview tabs, dirty working copies and one layout per space. Keep the `withReplacingLayout` guard: bulk swaps must not count as user closes.                                                 |
| `store/spaces.ts`, `components/workbench/SpaceTabs.tsx`                                                  | Spaces (4.2)                                                                | Space = a context, or a group of contexts, instead of a domain × target. Each space remembers its views and layout. ⌘1..9, a raw keydown listener in legacy, becomes commands. Legacy hides the strip when only one domain exists; here the clusters are always listed. |
| `store/workspace.ts` (dockview layout per connection)                                                    | Per-space state                                                             | Keyed by space ID. Holds layout, open inputs, what the side bar folds and namespace scope.                                                                                                                                                                              |
| `components/editor/InspectorSplit.tsx`                                                                   | Row details over a list                                                     | The inspector becomes a drawer that slides in over its list from the right, as Lens's (4.3).                                                                                                                                                                            |
| `store/readonly.ts` + `ConnState.readonly` (frontend-owned, synced to Rust by `conn_sync_readonly`)      | `twigo-policy` (6.4)                                                        | **Rust owns the lock.** The frontend only displays it. Three modes, several policy sources, timed unlock.                                                                                                                                                               |
| Diff before apply (`lib/diff.ts`, `diffStreamPatch` in `StreamFormDialog`, `RawConfigDialog`)            | Server-side apply dry-run + Monaco diff editor (6.5)                        | The diff now compares live state with the server's dry-run result, so it includes webhook and defaulting changes. A local diff guesses.                                                                                                                                 |
| `lib/persist-storage.ts` (tauri-plugin-store)                                                            | Settings files + state store (4.8)                                          | Settings are user-editable JSONC files with layers. UI state (layouts, history) goes to `twigo-core`'s state store, one JSON file written atomically, not tauri-plugin-store.                                                                                           |
| `components/views/VirtualTree.tsx`, `components/editor/MessageTable.tsx` (TanStack Virtual)              | The kinds and the resource table                                            | The table becomes window-driven: Rust sends only the visible window (3.4).                                                                                                                                                                                              |
| `store/connScoped.ts` (teardown registry)                                                                | Space and context teardown registry                                         | Same pattern, keyed by context.                                                                                                                                                                                                                                         |
| Connection manager UX (`ConnectionPicker`, `ConnectionSwitcher`, import and write-back of NATS contexts) | Cluster catalog (5.5)                                                       | Same promise: **read what the CLI already has**, here the kubeconfig. Twigo never writes the kubeconfig except through explicit commands.                                                                                                                               |
| `emit.rs` (global events)                                                                                | Channels per subscription and per follower                                  | Tauri documents its events as "not designed for low latency or high throughput", so Twigo uses none.                                                                                                                                                                    |
| `components/workbench/Toaster.tsx` + `store/toasts.ts`                                                   | `Toast` and `notify` in `packages/ui`; the shell mounts `<Toaster>`         | sonner positions, stacks and times the toasts, so the hand-written store goes; the look and the lifetimes stay, and a repeat with the same key replaces its toast                                                                                                       |

### Drop

- The NATS domain: `src-tauri/src/nats/*`, `src/modules/nats`, every NATS view, editor and store (subjects, stream, jetstream, kv, objstore, monitor, services, responder, codecs, series), `libs/utils` subject-tree and message helpers.
- NATS dependencies: async-nats, protox, prost, prost-reflect, rmp-serde, ciborium.
  reqwest stays: the extension host's `host-http` needs a client.
- QuickJS-WASM and the `'wasm-unsafe-eval'` CSP entry.
  Extension code runs in wasmtime in Rust, not in the webview.
- CodeMirror.
  Monaco is the only code editor (4.6).
- `docker-compose.yml`, `nats.conf`, the traffic generator.
  The dev and bench environment becomes kind + kwok (3.8).

## 2. Processes and modules

### 2.1 Processes

```
┌──────────────────────────── twigo (one OS process, tokio) ────────────────────────────┐
│ apps/desktop: Tauri shell: windows, native menu, plugins, IPC registration            │
│ twigo-mcp       MCP server: rmcp over a socket per user · the `twigo mcp` shim        │
│ twigo-keyboard  active keyboard layout map · layout changes (TIS, xkbcommon, TSF)     │
│ twigo-netmon    wake from sleep · network changes (IOKit, SystemConfiguration,        │
│                 logind, rtnetlink)                                                    │
│ twigo-log       diagnostics log (twigo.log) · panic hook · the audit log's file       │
│ twigo-panic     supervisor of the app-wide duties · what ends an item · the seam      │
│                                                                                       │
│ twigo-core      spaces · catalog · command bus and its actions · policy proxy ·       │
│                 approval broker · port-forward manager · state                        │
│  ├─ twigo-kube      kubeconfig source · client factory · credential runner            │
│  │                  discovery + OpenAPI cache                                         │
│  │                  └─ policy layer (tower) ◄── twigo-policy: modes · approval · audit│
│  ├─ twigo-cache     watch hub: upstream watches → row stores → query views → batcher  │
│  ├─ twigo-sessions  logs · exec/attach · a port-forward's data path · local pty       │
│  ├─ twigo-apply     the apply configuration of an edit · OpenAPI shapes · pure        │
│  ├─ twigo-describe  Overview documents of objects · pure                              │
│  ├─ twigo-helm      Helm releases read from their Secrets · pure                      │
│  ├─ extension host  planned (7.2): wasmtime, a store per extension · capability gate  │
│  └─ twigo-env       login-shell environment for every child process                   │
└───────┬───────────────────────────────┬─────────────────────────────┬─────────────────┘
        │ invoke + Channels             │ child processes             │ socket per user (0600)
┌───────▼───────────┐       ┌───────────▼─────────────┐     ┌─────────▼────────────┐
│ webview per window│       │ exec credential plugins │     │ `twigo mcp`, a mode  │
│ workbench, kube UI│       │ $SHELL env probe        │     │ of the app's binary: │
│ planned (7.2):    │       │ pty shells (terminal)   │     │ stdio ◄── Claude     │
│ sandboxed ext     │       │ planned (7.2): tier-3   │     │ Code, Codex, Cursor… │
│ iframes (tier 2)  │       │ ext processes           │     └──────────────────────┘
└───────────────────┘       │ ACP agents (later)      │
                            └─────────────────────────┘
        all cluster traffic: core → kube-apiserver (HTTPS, WebSocket); never from the webview
```

**VS Code's process split, and why most of it is skipped.**
VS Code runs a main process, renderers, extension hosts (Node, web worker, remote), a shared process and a pty host.
Most of that exists because of Node: it isolates crashes and JS event loops.
Twigo has one Rust process.
A tokio task that panics does not take the process down: Twigo contains it where it happens, as [a decision](decisions/panics.md) records.
The hook of `twigo-log` records every panic first (4.10).

- **The app-wide duties** run as tasks of their own under one supervisor, which `Core::start` builds: the catalog's sources, the contexts seen, the terminals' offers, the end of unlocks, the forwards' modes, kuberc's policy (6.2) and the network.
  A duty that panics starts again, at most three times in five minutes, and logs it with its name and task id; past that, or when a thread of the core that cannot go on panics (the state writer once its lock is poisoned), or when the policy proxy's accept loop panics, which no restart brings back for the kubeconfigs that name its address, the fatal path runs, and the other duties go on.
  The network duty coalesces the OS's events in its own task, so a panic there starts it again with a new watch.
  The kubeconfig watch, the settings watch (4.8), the kuberc watch (6.2) and the state writer are threads, and report to the same supervisor; a start of a watch that panics counts as another panic of it, or of the kuberc duty, which starts the kuberc's, and a panic of the supervisor's own task takes the fatal path.
- **The MCP socket** (6.6) is the one duty of a supervisor of its own, `twigo_mcp::Server::run`, which the app's `setup` starts beside `Core::start`, as the development host does beside its core.
  Its loop starts again after a panic, at most three times in five minutes, and past that the log says that no agent connects, and no fatal path runs, since Twigo goes on without agents; a socket it cannot serve is one warning in the log, and the duty ends.
- **The login shell's environment** is resolved by `Core::start` too, beside the duties, under `twigo_panic::contain` and not as a duty, since a resolution runs once and again only when the person retries (6.1).
  A resolution that panics leaves Twigo's own environment with `internal.panic`, as one that fails leaves it with its reason, so the catalog follows that environment's sources and Retry resolves again.
- **An item**, a list, an open object or Helm release, the home's attention, a logs tab, a pod shell, a terminal or a forward, ends where it panicked and is not started again: its owner sends the end the item already has, with the code `internal.panic`, which is a list's last batch in the state `error`, an object's, a release's, an attention's or a logs tab's error, `Failed` for a shell or a terminal, and `failed` for a forward, which the person can resume.
  A list, an open object or release, the attention and a logs tab run on the flush kernel (3.5), which sends that end numbered one after the last batch it sent.
  A logs tab's download asked of a session that panicked answers `internal.panic`.
  A Helm revision's decode runs on the blocking pool as an item of its own, so a release Secret that panics it marks its own row or revision with `internal.panic`, and the list or the release goes on.
  A hub upstream that panicked ends `Failed`, so the next list that holds it starts it, and a store a panic poisoned is emptied before that.
  A list of all namespaces, or of several, settles what it reads as an item too: a panic ends it, and the list says `internal.panic`.
  A list of a kind that owns pods, the home's attention, and the page of a Deployment, StatefulSet, DaemonSet, ReplicaSet or Job while its Overview is asked, open the pods and ReplicaSets they join as an item too (3.4, 4.1, 3.6): a panic ends that opening, and the list, the attention or the page goes on, a list's and the attention's `joined` saying that the pods were refused with `internal.panic`, which the home and quick access say as `Failing pods are not listed: …`, and a page's Diagnostics saying `Pods`, `not read: Twigo stopped reading the pods on an internal error`.
  The renewal of the namespaces that all of them come to, which runs in the background after a list reads the kept set past its time, is an item too: a panic leaves the set unsettled, so the next list renews it.
  An exec or a port-forward through the policy proxy ends when its context relocks, and when the wait for that relock panics.
  An agent's connection to the MCP socket ends where its service panicked, which the agent sees as the end of its server, while an agent's call that panics answers `internal.panic` and its connection goes on (6.6).
- **A plan** whose run panics ends `Failed` with `internal.panic`, its `ended` line in the audit log says `failed`, and its bus entry and undo go free.
  A plan is never retried, since a write must not go out twice.
- **A command** that answers later answers `internal.panic`: the command table runs its handler's future under `twigo_panic::contain`, and logs the code of each error such a command answers once, at `info`.
  One that answers now runs inside Tauri's own handler, which on macOS is called from wry's `extern "C"` URL scheme handler, so a panic there aborted the process (`SIGABRT`, exit 134, in a probe on macOS 27.2.1 with Tauri 2.12.7, 2026-11-21); the invoke handler now runs under `catch_unwind`, and a panic takes the fatal path.
  So do the page-load and window callbacks, after whose panic tao would stop the app with no `RunEvent::Exit`, so with no flush of the state.
- **The fatal path** writes the log, ends every unlock at once, so that the windows, the sessions and the audit log hear each end as at its time, and asks in a native dialog, since the webview may be what the panic broke, whether to restart or quit.
  Before it asks it rechecks every forward against its mode itself, since the forwards' modes duty that would may be the one that died: a forward the mode now refuses fails and ends its connections, and where that recheck panics every forward closes, as at a quit.
  The dialog is a sheet on Twigo's focused window, or its main one, which blocks that window and ends with it.
  With it up, the app menu's Quit did nothing in a check build (macOS 27.2.1, 2026-11-22), so the sheet's own Quit is the way out.
  `setup` builds the main window before the core's duties start, so the fatal path of a duty that panics at once has it to ask in.
  Where no window is left, as when the last one's `Destroyed` handler panicked, Twigo is ending already: the fatal path writes the state and asks nothing, since the dialog without a parent is the system's own alert, which would outlive Twigo.
  Either answer leaves a line in the log and writes the state first, and Restart asks Tauri to restart: spaces and forwards come back as they do at any start.
  An answer that comes once Twigo has begun to end does nothing, so an exit never turns into a restart.
- **A credential plugin's run** that panics fails as a failed run does, with `internal.panic`, under its source's lock too, which every section under it leaves whole: its status says so, the requests that waited for it fail, and the next request runs the plugin again, or, for a plugin that may ask the person to sign in, their Sign In does.
- **A context's discovery follower** that panics sends its readers a failure with `internal.panic` and ends them: the side bar says so, and an open Helm release goes on without the resources discovery served it.
  The next that asks for the context's resources gets a new follower, even while the metrics still hold the one that ended, as the next list starts a failed upstream again.
- **A joined task's panic** goes on as it was (`twigo_panic::joined`, and `twigo_panic::blocking` for a closure on the blocking pool), so the hook records it once.
- **The keyboard layout's follower** is no task: its sink runs where the OS reports the layout, in the notification callback on macOS, the TSF sink on Windows, the `keyboard-layout` thread on X11 and Wayland's `extern "C"` callbacks, which abort on a panic.
  `twigo-keyboard` calls each subscriber under `catch_unwind`, so no OS callback unwinds: the subscriber that panicked is dropped and logged, its page hears no more layouts until it asks again, and the others go on.
  A panic of the X11 thread itself ends it, so the layout is read no more; only the log shows it.
- **A task or thread that spawns bare** says its panic story where it spawns, in an `#[expect]` on the call, since clippy refuses `tokio::spawn`, `std::thread::spawn` and the other spawns otherwise ([decision](decisions/panics.md)).
- **The rest** is left to tokio, and the hook's record is all its panic leaves: among it the forward's pump, whose row then stops changing, the metrics poll, the sign-in and fingerprint followers, the terminals' kubeconfig watcher threads, a page's other followers, whose page then hears no more of their value until it asks again, the proxy's connections and the development host's.
- `TWIGO_PANIC=<name>` makes the duty or the item of that name panic each time it runs, and a watch of files at each change of them, in a build with the `inject` feature of the app or of the development host, which turns on `twigo-panic`'s and which a release build never has: the names are `catalog sources`, `seen contexts`, `terminal offers`, `unlock expiry`, `agent grants`, `grant uses`, `forward modes`, `kuberc` and, where the app gives a network watch, `network` for the duties, then `supervisor`, `forward restore`, `network events`, `list`, `helm releases`, `helm release`, `helm decode`, `object`, `attention`, `logs`, `log stream`, `pod shell`, `terminal`, `forward`, `forward recheck`, `hub upstream`, `list settle`, `pods join`, `namespaces renewal`, `store lock`, `discovery follower`, `plan run`, `credential run`, `credential output`, `shell environment`, `command`, `policy proxy`, `proxy relock`, `mcp socket`, `mcp connection`, `mcp call`, and the threads `state writer`, `kubeconfig watch`, `settings watch`, `kuberc watch` and `terminal kubeconfig watch`.

A wasmtime trap ends the extension call, not the app.
Each webview is already a separate OS process managed by the system.
The only extra processes Twigo needs are the ones it must run anyway: exec plugins, shells, native helpers and agents.

**Multiple windows.**
One core process serves every window.
A window's page is a `Window` of the core (`crates/twigo-core/src/windows.rs`): a reload ends it and the next page is a new one, as closing the window ends it ([decision](decisions/windows.md)).
It owns what the page asked for: its items, the lists, open objects and releases, logs sessions, shells and terminals, in one table whose ids come from one counter, so no id names two items; its plans and previews; and its followers, one of each kind, the later follow in place of the one before whatever order the steps of two follows come in: of the asks, the terminals' offers, the forwards, the contexts, Twigo's own problems, a context's credentials, a space's resources, the login shell's environment, the keyboard layout and the agents (6.6).
Each follower is a `Core::follow_*` that takes the page and a sink, answers the value now where its command does, and keeps what sends each change in the page's slot of its kind, so the shell keeps nothing per window: its handlers bind a channel to a sink.
The webview follows each but the asks, the agents and a space's resources, which answer null and still subscribe by hand, through one `Watch` (`packages/workbench/src/watch.ts`).
A channel's messages come apart from the command's response, so what arrives before the answer is newer than it and is handed over with it, and what arrives after goes to the service's handler.
A follower that Rust cannot stop is closed in the webview, which then hears no more of it; one whose answer failed is not closed, since Rust keeps it, and the handler hears what its channel sends.
The keyboard layout's watch needs the main thread only to start, so `setup` starts it and hands it to `Core::new`, and a watch that could not start answers why.
The network's watch the core starts itself: `setup` hands `Core::start` the function `twigo_netmon::Watch::start`, which the core calls.
So a page reaches only its own, and a plan runs only from the page that made it (5.1).
Its end is one function: its items end, its runs stop and its followers go, then its asks are denied and its offers withdrawn, with nothing sent to the page that went.
What outlives a call, the broker's asks, the offers and the proxy's tokens, names its page by a `WindowId` that no other page has, so an ask or an offer that comes after its page ended is denied or not made, never shown in the window's next page.
Only a transport makes pages, through the `Windows` that `Core::new` returns beside the core: the development host one per connection (below), and the shell, which opens a page as one starts to load (`PageLoadEvent::Started`), ends it at the window's `Destroyed`, and tells it which windows have the focus, which a reload keeps and `Destroyed` ends, so the core knows whether any has it.
A command lands only in the page that sent it.
A page asks for its id first, with `page_id`, and names it in the `twigo-page` header of every command after, which the shell resolves, for a command the table binds to a page, to the window's current page only while the ids match, else the command answers `window.gone`: a label outlives its page, so a command sent before a reload that reaches the shell once the next page has started would otherwise land in the next page and keep what it opened there.
The header's name, `PageId::HEADER`, is rendered into `generated.ts` as `PAGE_HEADER`, which the protocol client imports.
A `page_id` that fails, as it does while the window shows no page, answers its command with why, and the next command asks for the id again.
Every transport Tauri uses carries the header.
`invoke` hands its options to Tauri's IPC ([`invoke`](https://github.com/tauri-apps/tauri/blob/%40tauri-apps/api-v2.12.5/packages/api/src/core.ts#L443-L449), [`InvokeOptions`](https://github.com/tauri-apps/tauri/blob/%40tauri-apps/api-v2.12.5/packages/api/src/core.ts#L408-L426)), which sends them as the request headers of the custom protocol, beside Tauri's own `Tauri-Callback`, `Tauri-Error` and `Tauri-Invoke-Key`, whose arrival every command already depends on ([`ipc-protocol.js`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/scripts/ipc-protocol.js#L31-L41)); WebKit's scheme task hands them to wry on macOS ([`start_task`](https://github.com/tauri-apps/wry/blob/wry-v0.57.1/src/wkwebview/class/url_scheme_handler.rs#L125-L135)), WebKitGTK's on Linux ([`register_uri_scheme`](https://github.com/tauri-apps/wry/blob/wry-v0.57.1/src/webkitgtk/web_context.rs#L157-L168)) and WebView2's on Windows ([`prepare_request`](https://github.com/tauri-apps/wry/blob/wry-v0.57.1/src/webview2/mod.rs#L1152-L1165)), and Tauri keeps them in the request ([`parse_invoke_request`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/ipc/protocol.rs#L539-L547)).
Where the custom protocol failed, the `postMessage` fallback sends the options inside its JSON body ([`ipc-protocol.js`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/scripts/ipc-protocol.js#L71-L84)), which Tauri reads back into headers ([`RequestOptions`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/ipc/protocol.rs#L227-L234), [`handle_ipc_message`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/ipc/protocol.rs#L301-L309)), so the client's headers are a plain object, as a `Headers` would serialize to `{}`.
Either way the command reads them from its message ([`on_message`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/webview/mod.rs#L2042), [`headers`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/ipc/mod.rs#L576-L580)).
`Started` comes before every command of a page, the first page's too.
wry sends it as WebKit commits the page's navigation, on macOS ([`did_commit_navigation`](https://github.com/tauri-apps/wry/blob/wry-v0.57.1/src/wkwebview/navigation.rs#L17-L26)) and on Linux ([`LoadEvent::Committed`](https://github.com/tauri-apps/wry/blob/wry-v0.57.1/src/webkitgtk/mod.rs#L488-L492)), on the main thread, where the `ipc` scheme's requests that carry the page's commands arrive too ([`start_task`](https://github.com/tauri-apps/wry/blob/wry-v0.57.1/src/wkwebview/class/url_scheme_handler.rs#L320-L324)).
On Windows wry sends it from WebView2's `ContentLoading` ([`add_ContentLoading`](https://github.com/tauri-apps/wry/blob/wry-v0.57.1/src/webview2/mod.rs#L727-L738)), which WebView2 raises before any content of the page is loaded, the scripts it was given included ([`ContentLoading`](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2#add_contentloading)), and `init_webview` starts the first page's navigation only after the page-load handler, the IPC handler, the custom protocols and the initialization scripts are in place ([`attach_handlers`](https://github.com/tauri-apps/wry/blob/wry-v0.57.1/src/webview2/mod.rs#L487), [`Navigate`](https://github.com/tauri-apps/wry/blob/wry-v0.57.1/src/webview2/mod.rs#L606)).
Tauri passes it on, and serves a command, only for a webview its manager holds ([`on_page_load_handler`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/manager/webview.rs#L291-L306), [`ipc` protocol](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/ipc/protocol.rs#L59-L61)), and `setup`, which runs on the main thread, has the manager hold the main window's webview before it returns to the event loop: built there, the window is created at once rather than through the loop ([`send_user_message`](https://github.com/tauri-apps/tauri/blob/tauri-runtime-wry-v2.12.5/crates/tauri-runtime-wry/src/lib.rs#L259-L269), [`create_window`](https://github.com/tauri-apps/tauri/blob/tauri-runtime-wry-v2.12.5/crates/tauri-runtime-wry/src/lib.rs#L296-L331)) and attached as soon as it is ([`build`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/window/mod.rs#L409-L427), [`attach_webview`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/manager/webview.rs#L634-L656)).
That a page's script, and so its first command, runs only once its navigation has committed is WebKit's order, not verified in WebKit's source.
`page_id`, which resolves the page from the label alone, is answered for a request of a document that the next navigation replaced as for any other, with the window's page of that moment, but the answer goes only to that request, never to the next document.
On the custom protocol each request has its own responder: on macOS the scheme task's, whose key `stop_task` drops when WebKit stops the task and which refuses an answer once its key is gone or another task has taken its address ([`stop_task`](https://github.com/tauri-apps/wry/blob/wry-v0.57.1/src/wkwebview/class/url_scheme_handler.rs#L336-L343), [`check_task_is_valid`](https://github.com/tauri-apps/wry/blob/wry-v0.57.1/src/wkwebview/class/url_scheme_handler.rs#L169-L182)), on Linux the `URISchemeRequest`'s own `finish_with_response` ([`register_uri_scheme`](https://github.com/tauri-apps/wry/blob/wry-v0.57.1/src/webkitgtk/web_context.rs#L218-L243)) and on Windows the arguments and deferral of that `WebResourceRequested` ([`add_WebResourceRequested`](https://github.com/tauri-apps/wry/blob/wry-v0.57.1/src/webview2/mod.rs#L1087-L1112)), and Tauri answers through it ([`respond`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/ipc/protocol.rs#L48-L57)).
Only the `postMessage` fallback answers into the webview's current document, by evaluating `runCallback` with the callback id of the old request ([`responder_eval`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/ipc/protocol.rs#L326-L336)).
That id is a random 32-bit number of the old document ([`uid`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/scripts/core.js#L6-L8)), which the next document finds only if it drew the same one, and otherwise logs that it found none ([`runCallback`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/scripts/core.js#L39-L48)).
Were it ever found, the worst is the previous page's id in the next page, and a command that names it answers `window.gone`, so no command lands in a page it was not sent from.
A command whose number that page sent before answers `command.repeated` instead, which drops one bound to no page, such as `state_set`, though it was sent once.
A command runs once per send, whatever the transport sends again.
Tauri sends each command by `fetch` to its custom protocol, and when that `fetch` fails it sends the same message again over `postMessage`, with the same headers, and uses `postMessage` from then on ([`ipc-protocol.js`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/scripts/ipc-protocol.js#L59-L67)).
A reload fails every `fetch` of the old document still in flight while its script still runs, the commands the core has already received among them, so the script sends each of them again.
Upstream this is [tauri#14154](https://github.com/tauri-apps/tauri/issues/14154), open, which the maintainers reproduced on macOS and Windows without finding a fix in the script, since the error of an aborted `fetch` does not tell it from a blocked protocol; [tauri#15881](https://github.com/tauri-apps/tauri/pull/15881), open, would skip the fallback only once a call has succeeded, so a reload during a page's first call would still repeat it.
So every command but `page_id` names, beside its page, its number in the document that sent it, from 1, in the `twigo-send` header, whose name is rendered into `generated.ts` as `SEND_HEADER`.
The shell's one invoke handler, which every command of the app passes inside the fatal path's guard, receives each number of a page once before the command's handler runs (`Windows::receive`): a number its page sent before answers `command.repeated` and leaves a line at `debug` with the page and the command's name, and a command that names no page or no number answers `window.gone`.
Then it answers `page_id` itself and hands every other command to the command table, `twigo-commands` (2.2), which takes the page where the command is bound to one, then the payload's `request` and its `channel`, and answers now, inline on the main thread in the order the commands came, or later, through Tauri's resolver on its runtime.
The main window's permission of each command comes from the same list, `twigo_ipc::NAMES`: `build.rs` declares the app's commands from it, and `setup` adds the capability that allows them at runtime.
The record of what a page sent outlives the page, since a repeat may arrive after the next page started, when a command bound to no page is still received and its repeat must still be refused; the core keeps the records of the pages its windows show and of the last eight that ended, and a command that names an older page answers `window.gone`.
A record is the number up to which every number arrived and the numbers that arrived above it, 1,024 at most: past them every number below the lowest of those that has not arrived counts as arrived, and should one arrive after all it answers `command.repeated`.
No timer decides.
This is the guarantee of Twigo's IPC, so it holds whatever Tauri does about #14154.
Tauri's own commands, `plugin:*` ones such as the menus, the zoom and a channel's `fetch`, go to their plugins and never reach the app's invoke handler ([`on_message`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/webview/mod.rs#L2111-L2121)), so they carry no number and a reload can still repeat them.
Before the shell received each number once, a check build on macOS 27.2 with WebKit 22625.2.8 against kind 1.37 (2026-12-02) kept 260 to 268 lists in the old page for 150 `list_subscribe` in flight at each of 11 reloads, and none in the next; with the page resolved from the label instead, no list reached the next page either, so the order the page's header guards against was not reproduced there.
With each number received once, the same check (2026-12-02) made 150 lists for 150 `list_subscribe` at each of 11 reloads, where it had made 197 to 270 on `61c985a2`, and a number sent twice in one page answered `command.repeated`.
Port-forwards outlive windows: a window that goes stops following them, and they run on.
A send ends a follower only when it fails, which Tauri 2.12.7 does only once the event loop is gone: a reloaded page and a closed window both take it ([`Channel`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/ipc/channel.rs#L428-L438), [`send_user_message`](https://github.com/tauri-apps/tauri/blob/tauri-runtime-wry-v2.12.5/crates/tauri-runtime-wry/src/lib.rs#L259-L276)).
Detached editor windows (VS Code's auxiliary windows) come after the MVP.

**The development host.**
`twigo-devhost` (`apps/devhost`) serves the command table over a WebSocket on 127.0.0.1, so that the webview runs in a browser against the real core, for development only.
It needs `TWIGO_KUBECONFIG`, so that only that file's `kind-*` and `kwok-*` contexts count, `TWIGO_DEVHOST_TOKEN`, 64 hex characters its parent makes, and `TWIGO_DEVHOST_ORIGIN`, the page's exact origin, and refuses to start, naming each one that is missing.
It keeps its state, log, cache and policy file in a directory of its own, which it removes as it exits, so it never touches the app's, and once it listens it prints one line on stdout, `twigo-devhost listening on ws://127.0.0.1:<port>`, the listener's own address with the port the OS gave.
`TWIGO_DEVHOST_SEED` names a directory whose tree, `policy.json` and `data/` with the core's files, the host copies into its own before the core reads them, which it does once, at its start; the seed, which may be a link to a directory, is only read, and one that is missing or holds a symbolic link or anything but files and directories is refused with exit 2, naming it.
A seed must not change while the host copies it: an entry is checked by the type its directory listed, so a link put in its place after that is followed.
`--layout <us|ukrainian|german|french|dvorak>` gives the core one of the layouts recorded from macOS (`LayoutWatch::fixed`), `us` unless told, since the host reads no keyboard of its own.
The core starts with the network watch, as in the app, which needs no display: on Linux, in a container with no system bus, it warns that logind's sleep signal is out of reach and still sees the network change (Ubuntu 26.04 in Docker, 2026-12-03).
SIGINT, SIGTERM, SIGHUP and the close of its stdin end the sessions, write the state and remove the directory, at any moment after the directory exists, as the host registers the signals before it makes it; one that comes while the host copies a seed stops the copy between two entries, and the host ends without its ready line; a SIGKILL of the host itself leaves the directory.
The stdin is a pipe that its parent holds, so that a parent killed with SIGKILL still ends the host, and the fatal path logs why, fails closed, says it on stderr and exits with 1, as there is no window to ask in.
The handshake answers 403, before the upgrade, to a Host other than `127.0.0.1:<port>`, to an Origin that is not the page's, or none, and to a `Sec-WebSocket-Protocol` that does not offer both `twigo` and `token.<the token>`, which it compares in constant time and never logs.
Browsers send `Origin` on every WebSocket handshake and apply no CORS to it, so without the check any site the person visits could open a page with the UI's authority, a local shell among it; the token keeps out the other users of the machine, since only the URL that the browser mode prints for the page carries it, in a fragment that a browser never sends to a server, and nothing Vite serves holds it.
In the browser mode Vite serves the page on `http://127.0.0.1:1431` alone, the one origin `TWIGO_DEVHOST_ORIGIN` names, and a held port stops it from starting.
`localhost` may reach `::1` or `127.0.0.1`, and another account can hold the one Vite does not.
In the browser mode Vite sends `Content-Security-Policy: frame-ancestors 'none'` on every response it serves, as the app's CSP does, so no site frames the page.
A connection is a page, `browser-<n>`, which has the focus while the connection lasts and ends as it closes.
A WebSocket delivers in order and never sends a message twice, so no `page_id`, page header or send number crosses it.
The wire is text frames of JSON, but for a terminal's output:

- page to host, `{"id": <n>, "command": "<name>", "request": <json>}`, the ids rising from 1;
- host to page, `{"id": <n>, "ok": <response>}` or `{"id": <n>, "error": <IpcError>}`, a channel's `{"channel": <n>, "message": <json>}` and, once the core drops the command's sink, `{"channel": <n>, "end": true}`; a channel's id is its command's, and its messages may come before the answer;
- host to page, binary: a terminal's output after its channel's id in 4 bytes, big-endian;
- a frame the host cannot read, a binary one, one over 4 MiB, one that is not UTF-8 or not a command, or one whose id is not above the last, closes the connection with 1008 and why.

The socket backend passes a close's code and reason to the page, and whether the socket had opened.
A socket that never opened is a host that refused the page, for a token or an address that is not the run's, or one that is not running, which a browser cannot tell apart, so the page says that it could not connect and to open the URL the command prints, or to start the command if it is not running.
After a 1008, which the host sends for a message it refuses, the page shows the host's reason and says to reload it, since the host still runs; after any other close it says to reload the page and, if the host has stopped, to start the command again and open the URL it prints, since the close frame of a page that fell behind waits behind the bytes the page is not reading, and the page may see 1006 for it; a close while the page starts keeps that screen.

Commands run in the order they came on a thread of the connection's own, outside tokio's runtime as the app's run on the main thread, so a handler that answers now and calls `tokio::spawn` panics in the browser mode as it does in the app; the answers of those that answer later are awaited on tasks of their own, and a command that panics as it answers now takes the fatal path, as in the app.
One writer per connection drains a queue of 64 MiB, which every sink pushes to without waiting.
That holds what can wait for a page today: the flush kernel sends an item's next batch only once the page has acknowledged the last, the largest today about 1 MB, a Helm release such as the Helm live test's of 13 dashboards, and a terminal stops reading at 256 KiB unacknowledged, so 64 MiB holds 48 such batches and 64 terminals at once.
A page that falls behind past it loses its connection, which the queue tells the connection's task, never a frame, since the page fails a view on a gap in its batches.
A page may send a message of 4 MiB at most, since the API server takes a write's body up to 3 MiB and the page sends an edit's text inside a JSON string.
Its host saves a file to `downloads` in its directory and answers the path, and opens a link or a file's folder through the `open` crate.

### 2.2 Repository layout

```
twigo/
├─ apps/desktop/              Tauri app: thin glue; src-tauri serves the command table over Tauri's IPC
├─ apps/devhost/              twigo-devhost: the command table over a WebSocket on 127.0.0.1, for the webview in a browser (2.1)
├─ crates/
│  ├─ twigo-core/             app services: spaces, catalog, state store, command bus and its actions, policy proxy and approval broker, open objects and Helm releases, the port-forward manager, the terminals' kubeconfigs and their offers, the problem report, an MCP client's reads and its grants (6.6), the settings files read, watched, layered and saved (4.8)
│  ├─ twigo-kube/             contexts, client factory, credential runner, kuberc's plugin policy, discovery/OpenAPI cache, the watch and the writer of the files a person or a tool writes
│  ├─ twigo-apply/            the apply configuration of an edit (6.5) and the parsed OpenAPI document it reads (3.6)
│  ├─ twigo-cache/            watch hub (upstreams, row stores, query views, batching), the discovery it follows, the metrics poller
│  ├─ twigo-describe/         describers by GroupKind: an object and its related facts → the Overview document (4.3); what an open pod or node uses, from plain figures (3.6)
│  ├─ twigo-sessions/         logs, exec/attach, a port-forward's data path, pty terminal
│  ├─ twigo-policy/           read-only modes and the person's protection file, the MCP clients' grants, authorize(), what an approval covers, audit log, the writer of a file for the person alone, the context glob
│  ├─ twigo-redact/           what the webview and an agent may see of an object and of a Helm release: a Secret's values, a release's values and its manifest, masked, scrubbed or revealed; pure
│  ├─ twigo-kinds/            the kinds Twigo names and what their controllers make, resources and the paths of their objects, what a pod's status says, resource quantities: pure
│  ├─ twigo-env/              login-shell environment resolution, which twigo-core runs and words for the windows; no IPC types
│  ├─ twigo-log/              the diagnostics log's subscriber, the rotating file the audit log shares, the panic hook, the facts of a run, the problems of Twigo's own files
│  ├─ twigo-panic/            the supervisor of the app-wide duties, the helper that ends an item, the join that raises a panic again, the seam that arms a panic by name
│  ├─ twigo-ipc/              protocol types (serde) + TS codegen (ts-rs); the command list; a channel's frame, JSON or a terminal's bytes; the MCP tools' arguments and results with their JSON Schemas
│  ├─ twigo-commands/         the command table: a handler per command over twigo-core, which every transport serves
│  ├─ twigo-mcp/              the MCP server on rmcp, its socket's place and listener, the `twigo mcp` shim, the tools' list and answers, the binary and snippets an agent's launch names (6.6)
│  ├─ twigo-keyboard/         active keyboard layout and its changes, from TIS, xkbcommon and ToUnicodeEx
│  ├─ twigo-netmon/           wake from sleep and network changes, from IOKit, SystemConfiguration, logind and rtnetlink
│  └─ twigo-helm/             Helm releases read from their Secrets: decoded, described with `twigo-describe`'s section builders, their secret-grade parts masked; CLI bridge later
├─ packages/
│  ├─ ui/                     design system (from legacy libs/ui)
│  ├─ workbench/              parts, registries, commands, keybindings, context keys, quick access, settings UI
│  ├─ kube/                   the side bar's places, resource tables, resource editors, YAML/diff, logs, terminal views
│  ├─ protocol/               generated TS types + typed invoke/channel client, its socket backend, and a scripted fake for tests
│  └─ utils/
├─ extensions/                later (7.2): first-party extensions built on the public API (fixture + dogfood)
├─ bench/                     kind/kwok cluster scripts, perf harness (harness.sh)
│  ├─ harness/                twigo-bench: churn generator, process sampler, report
│  └─ ipc/                    IPC bench: the isolation pattern's cost, the tier-2 frame probe
└─ docs/
```

Why these crates:

- The core builds and tests without Tauri.
  Integration tests run the real crates against kind and kwok clusters.
- The MCP tools' arguments and results are types of `twigo-ipc` (`twigo_ipc::mcp`), whose JSON Schemas schemars derives, so the core answers in them and `twigo-mcp` lists their schemas.
- `twigo-describe` is pure: describers name the related queries they need and turn the object and the answers into sections, while `twigo-core` runs the queries.
  Its tests run on objects recorded from kind, and the UI and an agent's `describe` describe an object alike, but for a workload's revisions, which the UI shows in its History view and an agent's `describe` adds.
  What an open pod or node uses is its too, a function of the object and of the figures the Metrics API gave, which `twigo-core` makes from the poller's samples, so it depends on neither `twigo-cache` nor tokio.
  `twigo-helm` builds a release's Overview with its `section` and `counted`, so that a release's sections are made as an object's are.
- `twigo-apply` is pure too: it builds the apply configuration of an edit and parses the OpenAPI document that says how the server merges each field, while `twigo-kube` fetches a document and checks its bytes against the hash in their URL, and `twigo-core` runs the preview.
  Its tests need no cluster, client or runtime: besides made-up ones, they run on documents and objects recorded from kind.
- `twigo-kinds` is pure: what Twigo knows of Kubernetes' resources whatever the cluster, so the hub, the sessions, the describers and the core spell a resource, its paths and a quantity alike.
  Its table of kinds says what each kind's controller makes, which logs, the Related tab and a delete read, so none keeps a list of its own; port-forwards keep the list of kinds they forward to and read from the table how each one's pods are reached.
  What a pod's status says is its too, since the describers and logs read it alike, so `twigo-sessions` does not depend on `twigo-describe`.
- `twigo-policy` sits under everything that can reach a cluster.
  `twigo-kube` builds its gate into every client, so the crate holds no Kubernetes client of its own.
  What an approval covers is its too, while the policy proxy's server and the approval broker live in `twigo-core`, since they need the context's clients and the windows.
  `write_private`, which writes a file whole and for the person alone, is its too, as the lowest crate that writes one, so `twigo-kube`'s caches and the files `twigo-core` keeps share it, and so is `write_whole`, the end of each such write, which the writer of the files a person or a tool writes shares.
  So is `ContextGlob`, the policy file's glob of a context's name, which the settings file's `[context:<glob>]` sections match with too (4.8), so a glob means one thing in both.
- `twigo-kube` holds the watch and the writer of the files a person or a tool writes (`twigo_kube::files`), as the lowest crate that watches one: the kubeconfig's watch, a terminal's kubeconfig watch, the kuberc watch and the settings watch share the watch, and the kubeconfig's entries, an OIDC user's refreshed tokens and the settings files the writer, so `twigo-core` has no file watcher of its own.
  The watch follows the directory each file's way ends in once the symbolic links on the way, at its entry or at a directory above it, are followed to their end, which it does again at each change, at a link's own change where its entry lies in a directory the watch watches, and otherwise by a walk every 2 s rather than by watching a link's directory, but for a link in the root directory, the system's own, which it takes to stay as it is (5.5); and it takes a read that is not whole once it settles (4.8).
- `twigo-redact` is pure and holds what the webview may see of a Secret and of a Helm release (3.6): the masks, the scrubbing of texts that may quote a value, the Reveals and `Held`.
  `twigo-describe` and `twigo-helm` are pure too and take it without the policy's gate, its tokio and its tower, and `twigo-core` takes it for open Secrets, apply, Reveal, approvals and the problem report.
- `twigo-log` holds what logging needs once, so no crate sets up a subscriber of its own: the rotating file that both the diagnostics log and the audit log write through, the subscriber with its run-time filter, the panic hook, the facts of a run and the list of the problems of Twigo's own files (4.10), which is why it depends on `twigo-ipc` for `IpcError`.
  Every other crate logs through `tracing` and takes from `twigo-log` no more than a repeated failure's count and the problems it reports, except `twigo-policy`, whose audit log writes through the rotating file, and `twigo-core`, whose problem report reads the facts of a run and the places of panics.
- `twigo-panic` holds what containing a panic needs once, so the crates that spawn an item or join a task do not each write it: it depends on no other crate of Twigo, and `twigo-kube`, `twigo-cache`, `twigo-sessions`, `twigo-core` and the app use it, and `twigo-netmon` only for its seam.
- `twigo-commands` holds the command table once, so every transport serves the same handlers: it needs no Tauri, asks its transport for a command's page, request and channel, and its host for a save path, a link and a reveal.
  A command `twigo_ipc::commands!` lists with no handler does not compile.
- `apps/devhost` is a binary of its own, which the app never depends on, with no Tauri in its tree: it serves the table `twigo-commands` holds over its own wire, with a host that saves to its directory and opens through the `open` crate, so the webview in a browser runs against the core the app runs.
- `twigo-ipc` frames a channel's message once for every transport: JSON, or a terminal's bytes, which Tauri sends as an `ArrayBuffer` and the development host as a binary frame.
- `twigo-keyboard` keeps the OS's keyboard APIs out of `apps/desktop`.
  It needs no Tauri, and its tests read named layouts without a window.
  `LayoutWatch::fixed` stays at one layout, with no OS and no main thread, for a host that has no keyboard of its own; the layouts recorded from macOS's installed ones live in the crate.
  The APIs are its `os` feature, on by default for the crate's own tests, which the workspace dependency's `default-features = false` keeps off for `twigo-core` and the app's own dependency line turns on, so `twigo-core` holds the watch the app started and builds with no OS library, as the cluster tests' jobs build it.
- `twigo-netmon` keeps the OS's power and network notifications out of the transport, which only learns that the machine woke or the network changed.
- `twigo-mcp` holds the MCP server (6.6) and its transport, and is the one crate that knows the protocol: rmcp is its dependency alone, so the core, the command table and the webview know nothing of MCP.
  What each tool reads is the core's `Agent` (`crates/twigo-core/src/agent.rs`), which answers in the types of `twigo_ipc::mcp`, so `twigo-mcp` lists the tools, reads their arguments and words their failures, and each read cuts its own result to size (6.6).
  The `twigo mcp` shim is its code too, though it runs as a mode of the app's own binary, in `main()` before the Tauri builder, as `--dump-env` does (6.1), so the shim and the app find the socket by one function and one identifier.
  It depends on `twigo-core`, so the core never calls it: the command table takes the agents' snippets from it, and the app and the development host start its server over their core.
- `Namespaces`, what a grant reads, is a type of `twigo-ipc`, since the window shows a grant and `grants.json` holds it (4.8).
- One part that 2.1 draws as planned has no crate yet: the extension runtime, with the extensions of 7.2: the wasmtime host, manifests, capability enforcement and the registry client, and the WIT package `twigo:extension` with its Rust guest SDK.

`apps/desktop/src-tauri` holds no domain logic.
It serves the command table over Tauri's IPC, with the dialog and the opener plugins as the table's host, and keeps nothing per window: a page-bound command takes the page its header names, and a watch binds its channel to a sink of `twigo-core`'s.

### 2.3 Frontend packages

| Package              | Owns                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         | May import                    |
| -------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------- |
| `packages/ui`        | Tokens, and primitives (shadcn/Radix) for every recurring pattern: actions and their menus, tones and status dots, counts, keys, fields, segmented controls, view switches (`TabBar`), the data grid, the list of places, the line list and styled text, the histogram, property lists, sections, callouts and banners, toasts (`notify`), empty, loading and error states                                                                                                                                                                   | —                             |
| `packages/workbench` | Layout parts and the panel's own dockview, contribution registries, command, menu, keybinding and context-key services, the list service and its `list.*` commands, quick access, the command bus's friction, countdowns and undo, the asks of the approval broker, the toaster (4.7), Twigo's own problems and Report a Problem (4.10), spaces UI, editor service over the editor area and the panel, the JSON editors of the settings files (4.8) and Monaco's shared setup (4.6); the notification centre (4.7) and the settings UI later | `ui`, `protocol`              |
| `packages/kube`      | Every Kubernetes view and editor, column rules and cells, what a cluster's card says; registers into the workbench registries                                                                                                                                                                                                                                                                                                                                                                                                                | `ui`, `workbench`, `protocol` |
| `packages/protocol`  | Generated request and response types, a channel client with seq/ack, the socket backend of the development host (`./socket`), and a scripted fake backend for component tests (`./testing`)                                                                                                                                                                                                                                                                                                                                                  | —                             |
| `packages/utils`     | Pure helpers without React or IPC, such as formatters                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | —                             |
| `apps/desktop/src`   | Bootstraps the workbench, registers `kube`, and applies the interface zoom to the webview (`zoom.ts`) and the colour theme to the page and the window (`theme.ts`)                                                                                                                                                                                                                                                                                                                                                                           | all                           |
| `apps/desktop/bench` | The bench mode's entry and driver, built only by `vite build --mode bench` ([bench](bench.md))                                                                                                                                                                                                                                                                                                                                                                                                                                               | all                           |

Every package may import `utils`.
The ESLint boundary rule from legacy now enforces the whole table; above all, `workbench` must not import `kube`.
The workbench only learns about Kubernetes through registries.
Contributions are data that the workbench renders, menus become `ui` actions through `workbench.actions`, and outside `ui` and the workbench's parts class names only lay things out ([decision](decisions/frontend-architecture.md)).

The webview holds no copy of the core: component tests script the fake backend of `@twigo/protocol/testing`, whose replies are what the test says and which fails a test on a command nobody scripted, and a page in a browser runs on the real core in the development host (2.1).
The rules it does copy from Rust are held by case files (decided 2026-11-28):

- `packages/protocol/src` holds the case files that Rust and the webview both run, each from the crate that owns the rule and from the webview's test: `address-cases.json` (editor addresses, 4.3: the table of kinds, the problem report's readers of the names a recent editor carries, and the fields of what an agent opens), `text-cases.json` (the text filter's dialect, 3.4), `pod-status-cases.json` (the tone of a pod's Status, 3.4) and `joined-kinds-cases.json` (the kinds whose lists join their rows' pods, which the webview counts by Health before the columns arrive, 3.4; Rust holds its `joins` entries to be exactly the kinds of twigo-kinds' table that a list joins, so a kind added there that joins its pods fails the test until the file and the webview's `JOINING` say so).
- The cases that only Rust runs are beside their runners, in the crate's `tests/cases`: `query-cases.json` (the query view, 3.4), `printed-cases.json` (printed durations, 3.4), `friction-cases.json` (friction and `covers`, 6.4), `forward-cases.json` (a forward's default port, 4.6), `selector-cases.json` (a label selector's refusals, 3.4), `apply-cases.json` (what a preview refuses before it asks the cluster, 6.5), `log-cases.json` (4.6), `state-cases.json` (what `state_set` stores, takes away and refuses, 4.8) and `pod-failure-cases.json` (what a failing pod's Status says of its workload, on the object page and on the home, 3.4, 3.6).
- Nothing the webview copies from Rust goes in without a case file.

## 3. Data flow: watchers → cache → batching → UI store

### 3.1 Pipeline

```
kube-apiserver
  │ Table list/watch           single-object list + watch     metadata watch
  │ (as=Table, includeObject=  (editor open)                  (namespaces, CRDs, APIServices,
  │  Metadata)                                                 owner index)
  ▼
Upstream  (context × GVR × scope × server-side selectors)   ref-counted · linger 60 s · per-cluster budget
  │ decode rows; managedFields skipped at deserialisation; typed cells
  ▼
RowStore  uid → Row { meta-lite (name, ns, uid, rv, labels, owners, created, received, generated), cells[] }
  │ change set
  ▼
QueryView  (per subscription: namespaces, label filter, text filter, values, groupBy, sort, window)   incremental ordered index
  │ window diff
  ▼
Batcher   coalesce by uid · flush ≤ 50 ms · one unacked batch · paused while hidden
  │ Channel (JSON): { seq, view, total, columns?, window?:{start, ids}, upserts, status, parts?, counts?, groups?, metrics? }
  ▼
View store (frontend)   Map<id, Row> + version, read via useSyncExternalStore
  ▼
Virtualized grid (packages/ui DataGrid over TanStack Virtual, fixed row height)
```

### 3.2 Upstreams: what is watched

- **One upstream per `(context, GVR, scope, server-side selectors)` and kind (3.3), shared by every view.**
  A name that can be no path segment, as Kubernetes' `IsValidPathSegmentName` has it, is refused before any request, since the API server decodes `%2F` before it routes.
  Subscribing increments a reference count.
  When the last subscriber leaves, the upstream lingers for 60 s so going back and forth costs nothing, then it stops.
- **Watch only what is visible.**
  - A subscription lives as long as its view or editor is visible.
  - Background tabs and inactive spaces unsubscribe.
    Their upstream lingers, then stops.
  - Coming back resumes from the last `resourceVersion`, or relists on `410 Gone`.
  - A session holds the upstreams it reads while it runs, shown or not: a logs tab its target's pods, and a port-forward its pod, Service and EndpointSlices or workload while it has a connection or checks its target, in any space and after its window closed (4.6).
  - The side bar counts the failing pods of each space on it whose context has its clients (4.2) once a minute while it and the window show, with no upstream and no watch of its own: each part of the space's scope, a namespace, or the cluster for a scope of every namespace, is counted from the rows the hub holds of it, or else read once in pages of 500 as a Table without objects (`includeObject=None`), a namespace after another where the scope names some, each page counted on the blocking pool as its Status cells come, and no row kept.
    The hub holds a part where a pods Table upstream of its namespace, or of the cluster, whose rows it then filters by namespace, runs, has listed and is ready, as the upstreams of the home's Pods tally, its attention, a list's join and a list of pods are; a part whose upstream has not listed yet, or is stale, relisting, queued, refused or failed, is read, since the rows it holds may be old.
    Its rows are counted by the rule a read counts its pages by (`failing::held`), and the look holds nothing: it starts no upstream, subscribes to none, keeps none past its linger and counts toward no share, and it reads the upstream's store once under the store's lock, cloning no row (`Hub::failing_pods`).
    That is one pass over the upstream's rows for each part counted from it, and a cluster-wide upstream is passed again for each named namespace of a scope counted from it.
    So a space whose views hold the pods of its whole scope, as its home does, in any window, costs the API server no list for its count, and a space in the background is read once they have lingered out.
    The gate takes such a list for a plain read, as any list of pods.
    The counts are the core's, whatever pages follow them: one at a time, the space counted longest ago first, and none sooner than a minute after the start of its last count that ended, from the hub or by a read.
    So a count that a page's new watch cut short waits for no minute, only for the spaces counted before it, and a cluster slow to answer holds up no other's count each time a page watches anew.
    A count is of the cluster the space's context reached: once that is another one, the space is counted at once, and no page is told the count before.
    The reads go through the context's clients as they take only the credential kept (6.2), so no client is built and no plugin runs for them.
    A namespace whose pods the cluster refuses with a `403` is left out of the count and named with it, and asked again at the next minute; any other failure ends the read, as it would meet the next namespace too.
    A failed credential, a credential plugin that timed out or panicked, or a `401` stops a space's reads while it is not the active one, and a `403` in every namespace of its scope, or across the cluster where the hub keeps no namespaces to read in its place, while the context keeps the clients that met it; any other failure, and a failed credential of the active space, whose clients get a new one with the person's next request, is tried at the next minute.
    A stop holds for reads alone: at its minute a space whose every part the hub holds is counted from the hub whatever stopped its reads, and that count ends the stop, since a ready upstream's rows say how the pods stand now; at the next minute a part the hub no longer holds is read, and a read that meets the failure again stops the space again.
    A space the hub holds in part stays stopped and says what its stop said, since the reads of its other parts would meet the failure again; and a count that has parts from the hub is never refused in every namespace, so a `403` in all its other parts names them beside the hub's count and stops nothing.
    A failed count says what it waits for, as the core decided it from the failure's class: until the space is opened, until the context has other clients or the hub keeps other namespaces, or until the next read; a count from the hub of the whole scope comes before any of them.
    A watch of those counts is answered at once with what the core holds of each space, what its last count left, before its round of counts, which counts each space whose minute has passed: a count that waits until the space is opened says the next read for the space the watch names as active.
    A scope that names more than 30 namespaces is not counted, whatever the hub holds, and its tooltip says how many it names, since each could be a read of its own every minute; one that names up to 30 is counted in turn.
    A scope of every namespace is counted as one part, the cluster, from the hub's cluster-wide upstream or by one request across the cluster; where the cluster refuses that request with a `403` and the hub keeps the namespaces it resolved as allowed for the context's pods (below), the core counts those in turn instead, under the same 30, and its tooltip says so where there are more.
    It takes the set as the clients keep it, however old, and sends no request or review of its own, builds no client and runs no credential plugin for it, so a space whose home or lists never resolved it keeps the refusal, and a set kept later, or another set than the one that met a `403` in every namespace of it, ends that stop at the next minute.
    A read of other namespaces than the read that met that `403`, whether the scope names them or the hub kept them for a scope of every namespace, ends the stop at the next minute as well; a read of the same namespaces, named or kept, keeps it.
    That is up to 30 reads a minute for each connected space whose pods the hub does not hold, each of `ceil(pods / 500)` pages, the spaces one after another under the one lock of the counts.
    The count is of pods, as the pod list's Failing filter counts them, not of workloads, so a failed pod that its ReplicaSet replaced (3.4) counts there for as long as it stays.
    At the bench fixture's 20,131 pods that is 41 pages a minute for a space the hub holds none of, and none for one whose scope it holds; their bytes are not measured.
  - The side bar's numbers (4.1) are read while it shows, for the active space, and only for kinds whose caption is open ([decision](decisions/side-bar-places.md)).
    - What may fail is a list view with no window (3.4), counted by the column and the rule its list counts by: pods and nodes while the side bar shows, Deployments, StatefulSets, DaemonSets and Jobs while Workloads is open, and the pinned lists, each by its own query.
      They take the upstreams a list takes and share them with whatever else reads them, the ReplicaSets among them, which a list of Deployments reads to tell a pod that a newer one replaced (3.4): beside a home on screen, which holds the pods, the ReplicaSets, the Deployments and the nodes, they add the StatefulSets, the DaemonSets and the Jobs, and beside any other editor they hold all seven.
    - Every other kind is counted by `kinds_count`: one list of one object for each kind and namespace, metadata only and with no `resourceVersion`, since a server passes over the limit for `resourceVersion=0`, whose `remainingItemCount` says how many more there are; 8 at a time, each with five seconds to answer, so that a list the server holds leaves its own kind alone without a new number.
      A cluster is asked one turn at a time, for what is open once the one before has ended: the next comes a minute after that one's answer, or later where the requests are many, a quarter of a second for each, and at once for a new scope.
      A namespace that refuses a kind adds nothing to its number, and a kind that all of them refuse is not asked again until the scope or the context's credentials change, and one whose server sent every object, as an aggregated API may, once a scope.
      The reads go through the context's clients as they take only the credential kept (6.2), as the count of failing pods does.
    - Secrets and Helm releases are never counted so, since a list of Secrets a minute is noise in the cluster's audit log; they say their number while their list is open.
    - A scope that names more than 10 namespaces has no numbers but those of an open list and of the kinds that are not namespaced, which cost one request in any scope, and in a scope of every namespace a kind is watched only where the person may list it across the cluster, since its list would else take a watch for each namespace.
    - The kinds wait for their first numbers for a second at most, and a caption opened later for its own, so that a kind that has nothing does not show only to go behind `N empty`.
      A number stands until the next one comes, over a read that failed too, and across a change of scope as the number of the scope before, which dims where the new one is late and keeps no row in place (4.1).
      What an open list says stands over what the side bar read, and stays once the list closes; and what a space's cluster said, its numbers, its refusals, what the person may list there, its version and how many of its pods fail, goes once its context reaches another cluster (3.6) or the space is closed.
      A space opened again has its version and its last count at once, since the page's discovery and the core keep those for as long as the context reaches the same cluster.
  - The home's What changed · last hour (4.1) is read the same way, with no upstream and no watch: when the home opens its attention, the Deployments, StatefulSets and DaemonSets of the scope are listed in pages of 500 as Metadata, a kind after another and a namespace after another where the scope names some, each page decoded as writes (3.3) on the blocking pool.
    While the home shows, all of them are read again a minute after they were last read, or after 250 ms for each where that is longer, so that a write made since the home opened shows too.
    Once that time has come the home sends a batch, unchanged where nothing changed (3.5), and reads the lists as the page acknowledges it, or the one in flight, so a hidden window reads none until it shows.
    One read of a cluster with 5,692 Deployments is 14 requests, 0.39 MB gzipped and 10.5 MB of JSON, and of one with 12 it is 3 requests and 0.04 MB (two kind clusters on Kubernetes 1.37.0, the same pages asked for through `kubectl proxy`, 2026-12-23).
    It takes 69 ms of CPU on the first and 2 ms on the second (`once::paged_in` with the same decoder in a release build on an Apple M4 Max, the median of 12 reads each, the same day).
    What a list's read found is held for the context and the list, as the last hour's writes only, until a minute has passed since that read began and the home asks again, so a home that hides and shows again within the minute, or shows another scope between, reads nothing it read, and a read that a hide cut short goes on with the lists it had not read, and reads the list it was in again from its first page, since a list that did not finish has no answer to hold for its minute.
    A credential that failed for one list has failed for those after it too, which are not tried, since each try may run the context's plugin.
    A list that was not read, as while the cluster is out of reach, its plugin is not trusted or RBAC refuses it, is asked for again with the others, and at once, or as the reads then under way end, when the status of the Deployments and the pods, which the home follows, turns to `ready` or `forbidden`.
    Once a credential failed for a list, the reads take only the credential kept (6.2) until none fails for it, so they run no plugin again with nobody asking, and where none is kept the home goes on giving the reason it had.
    A cluster that does not answer in between says nothing of the credential, so that holds over an outage too.
    The minute and a write's hour pass by the wall clock too, since the runtime's stands still while the machine sleeps ([`Instant`](https://github.com/rust-lang/rust/blob/1.99.1/library/std/src/sys/time/unix.rs#L54-L70) is `CLOCK_UPTIME_RAW` on macOS and `CLOCK_MONOTONIC` on Linux), so a home that was open through a sleep reads the lists as the machine wakes.
    A list that waits for its context's clients holds back no other context's lists.
    A kind whose list the cluster refuses is left out while another's was read.
- **Scope follows the namespace selection.**
  - One upstream per selected namespace, so looking at 200 pods in one namespace never watches the cluster's 50k.
  - A selection of two or more namespaces takes an upstream for each while it names no more than its **share**: a quarter of the watches its context may hold when the list settles, rounded down.
    What the context may hold is the counter's watch capacity (`Usage.capacity`, from `Clients::usage`): the bound, 1,000 by default, until a watch connection has read what its server allows, then the bound or fewer where the servers allow fewer (Watch connections below).
    Before that the counter admits 24 watches at most, so the capacity is no longer the permits, and a watch that waits for more is not queued.
    So the share is 250 with the default bound until a watch connection has read its server's limit, stays 250 where that server allows 43 streams or more, and falls where it allows fewer: to 6 over HTTP/1.1, else to a quarter of 24 times the watches a connection takes.
    The cost is over HTTP/1.1, or against a server that allows fewer than 43 streams: a list of 7 to 250 namespaces that settles before the first watch connection has said so takes an upstream per namespace, more than its share of what the context can then hold, which leaves fewer watches to the context's other lists.
    Where it names more namespaces than that capacity less the context's other watches, more than 24 over HTTP/1.1, the parts past it are `queued`, and which of them wait changes as watches end, each within the 290 s it asks for.
    The list reads the share once, when it settles, and a later change of the capacity never moves an open list.
    A list within its share is placed as soon as the context's clients are there, which is at once where they are kept, and sends no review.
  - A selection wider than its share switches to one cluster-wide upstream, if the person may list the kind cluster-wide.
    Rust then filters by namespace.
    The hub settles which, as it settles what "all" reads below, apart from the list's subscription, which returns at once: the subscription has no part and says `connecting` until the context's clients have come and, past its share, the review has answered.
    A review that says no or fails, or clients that cannot be had, leave the namespaces to upstreams of their own, or to a running or lingering cluster-wide upstream, which they borrow as Hysteresis below says, past their share too.
    A list of a kind that owns pods reads their pods only while it is within its share (3.4), however it reads its own rows: it tells the share when it first reads them, and past it reads none, since its pods and a Deployment's ReplicaSets would each take the watches of the list again.
  - **"All namespaces" lists the namespaces where the person may list the kind.**
    - One SelfSubjectAccessReview asks whether they may list it cluster-wide, and the clients keep its answer: a yes for their life, a no for 30 s.
      A yes keeps one cluster-wide upstream, as for any selection wider than its share.
    - A no resolves the set: the names of the namespaces, a review of each, at most 8 at a time, and an upstream per namespace that a review allows.
      The names come from one list request of the namespaces' metadata, in pages as the hub lists, which takes a request slot and never waits for a watch; the picker's `namespaces_list` reads them the same way, once per opening, and tries a transient failure again with the backoff for 10 s before it answers `stale`, while a refusal answers at once.
      A review that another asker has under way is not sent again, so lists opened together ask each question once.
      The set is kept per context and resource with the clients, for 5 minutes: every list of all namespaces of that resource opened meanwhile reads it and sends no review.
      The first list after that reads it too, at once, and the hub resolves it again in the background, so a sort or a filter never starts empty; the lists opened after that show a namespace created or a binding granted since, and an open list keeps its parts.
      A resolution asks again the cluster-wide review, whose no is kept 30 s, and the namespaces that were refused or did not answer, and keeps the ones allowed, since a yes is kept for the clients' life, as the server still decides: a namespace revoked since stays in the set, its part refused and saying so, until the clients are rebuilt.
      Only a resolution that answers every question replaces the set, with a set that may be empty, as the cluster-wide yes and a refusal come to: one that fails, or leaves a review unanswered, keeps the set it renews, and the next list resolves it again.
      A set with no namespace, which the cluster-wide yes, no namespace allowed and a refusal to list the namespaces come to, is kept for 30 s, as long as a review's no, so a grant shows within it and a sort or a filter inside it asks nothing.
    - `Parts.omitted` counts the namespaces the cluster lists that the parts per namespace leave out, and is 0 beside the cluster part (3.7).
    - With no namespace allowed, or the list of namespaces refused, which is a person who may not list namespaces, "all" is the cluster part, which the cluster refuses in its own words.
      Such a person types the namespaces they read in (4.5).
    - What does not answer is no answer.
      A namespace whose review does not answer counts as allowed, as an unanswered check does in the UI (5.1): its part lists and says its own state, and with no set to renew the next list resolves it again.
      The clients may take long to come, as they do while a credential plugin signs the person in, and they, the cluster-wide review or the list of namespaces may fail without a refusal: a 429, a 5xx, a timeout or a connection that broke.
      The hub settles what "all" reads apart from the list's subscription, which returns at once, and tries again with the backoff below: the subscription has no part and says what it waits on, the clients' error while they fail and else `connecting`, never the cluster's refusal.
      A review or the list of namespaces that the cluster answers with a 401 or a failed credential plugin says `unauthorized`, and all is asked again with only the credential the context keeps, as an upstream that the cluster refused asks (below).
      While they have no answer and the hub holds a whole list of the resource over the cluster, from the same cluster, the list reads that one: clients built anew, as after an edit of the kubeconfig, know no review, and what was read would else be missing where it is opened next.
      Where the cluster rejected that list's credentials it reads it before the review answers.
      The reviews are asked on meanwhile, and what they come to takes its place, since the next credentials may be another person's, who reads some of the namespaces.
      Clients that cannot be had say their error, never `unauthorized`, whatever the cause: a plugin that is not trusted yet is one, and no request has left Twigo for the cluster to refuse.
      They are tried again with the backoff, so a list comes by itself once the person trusts the plugin, with nothing run before.
      A review that the server refuses itself, which waiting does not change, leaves all namespaces to the cluster part, which says the server's own answer; it is kept 30 s, as a review's no.
    - On kind 1.37.0 (2026-11-21, a scratch probe that opens the list through the hub, with a delay added before each request as an assumed round trip, not a remote cluster's), a person allowed 3 of 46 namespaces had rows 32–34 ms after the list opened and 517–524 ms with 50 ms added; allowed 3 of 206, 71–162 and 1670–1718 ms; a cluster admin's first rows come 52–67 ms later than they did with 50 ms added, for the review that asks first (three runs each at 46 and at 206 namespaces, 58 and 60 ms on average), and on loopback within the runs' spread (21–23 ms before and 23–27 ms after at 46, 35–56 and 32–40 at 206).
    - The 8 reviews at a time leave the context's request slots (28) to the rest of the UI: at 206 namespaces and 50 ms added, the home page's three namespaced kinds, 621 reviews, had rows at 1779 ms with 8, 1521–1571 ms with 16 and 1462–1520 ms with 28, and an unrelated request took 55, 81 and 219 ms meanwhile.
  - Hysteresis: while a cluster-wide upstream runs or lingers, it serves without holding it every selection that the rules above leave to upstreams of their own: those within their share, and wider ones whose review says no or fails or whose clients cannot be had, so toggling back and forth costs nothing.
    Once it has lingered out, those selections move to upstreams per namespace, a wider one holding more of them than its share, and keep its rows until theirs are listed.
    A person refused cluster-wide never has one.
  - A new space starts on the namespace its kubeconfig context names (`Context.namespace`), else on all namespaces.
- **A list's label selector** is applied in Rust, because labels are in the row metadata.
  Field selectors always go to the server as their own upstream: row metadata does not carry the fields they match.
- **Server-side selectors** are one pair, `Selectors { field, label }`, in the hub's query, key, upstream and request, and an upstream is shared only by subscriptions with the same pair.
  A label selector goes to the server where what a list wants is a few of many objects of a kind, as the Secrets of Helm's releases are among a cluster's Secrets: the list and the watch ask for `labelSelector=owner=helm`, Helm's own query, and nothing else of the kind is fetched or watched.
  The 500 Secrets of 50 releases of 10 revisions in one namespace take, as metadata with that selector, 23,839 B on the wire (gzip) and 388,442 B in the hub, and as objects 4,487,710 B and 6,701,455 B (kind 1.37.0, 2026-11-22, a scratch example that asks for a page of 500 as the hub does, the heap counted by dhat).
- **An api connection and watch connections per cluster.**
  kube-rs's default client speaks HTTP/1.1 only: hyper is built with `http1` alone, as checked in `kube-client/Cargo.toml` at 5.1.0.
  So each context has two shared hyper-util clients of Twigo's own: an HTTP/2 one for requests, followed logs and the policy proxy's streams, whose connection is the api connection, and an HTTP/1.1 one for exec, attach and port-forward, whose WebSocket upgrade fails over HTTP/2 with 400.
  Watches go over watch connections of their own, which `crates/twigo-kube/src/client/watches.rs` dials through the HTTP/2 client's connector and drives with hyper's connection API beside hyper-util's pool, since that pool tells neither how many streams a server allows nor how many a connection carries.
  Every actor's kube clients sit over them (6.2, 6.4, [HTTP/2 spike](spikes/http2.md)).
- **Per-cluster budgets.**
  - A server allows a number of concurrent streams per HTTP/2 connection, which its first SETTINGS frame advertises: kube-apiserver 100, unless `--http2-max-streams-per-connection` is set ([secure_serving.go](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/server/secure_serving.go#L191-L199)).
    A request beyond that waits for a free stream in h2, and hyper-util opens no second connection.
    It reports neither the server's limit nor the wait.
  - So one stream counter per context, a single state shared by every actor, sits below the per-actor policy layers (6.4).
    The hub, commands, discovery, MCP tools, extensions and the policy proxy all pass it.
    A stream takes a permit for its class when it starts and keeps it in its response body until the stream ends.
  - The classes and their defaults:
    - watches, 1,000, a bound of Twigo's own that the bench is to settle, which the watch connections below may lower;
    - followed logs, 32;
    - the policy proxy's streams, 16;
    - requests, 28.
      Actors other than the UI may hold at most 20 of them, so an agent's lists cannot starve the UI, and a context's metrics polls take at most 4 of the UI's at a time (3.6).
  - Logs, requests and the proxy's streams go over the api connection, 76 of them, within the 100 kube-apiserver allows; watches go over the watch connections.
  - **Watch connections.**
    - Each takes as many watches as its server allows, less one stream kept for the probe of a quiet watch (Dead connections below), and at most 1,022, since its window covers 1,023 streams of 2 MiB.
      Over HTTP/1.1 each takes one.
    - A context keeps at most 24 in use, so it holds the bound or 24 times what a connection takes, whichever is less: 1,000 against kube-apiserver's 100, which leaves 99 a connection, and 24 over HTTP/1.1.
    - A watch connection opens no stream before its server's first SETTINGS frame ([`initial_max_send_streams`](https://github.com/hyperium/hyper/blob/v1.13.0/src/client/conn/http2.rs#L360-L375) at 0): its first watch waits for them, and the task that drives the connection reads the limit after each poll ([`current_max_send_streams`](https://github.com/hyperium/hyper/blob/v1.13.0/src/client/conn/http2.rs#L248-L256)).
      A later SETTINGS that changes the limit resizes the watches the same way: a lowered size takes back the free watches at once and the others as they end.
    - Until a limit is read the counter admits at most 24 watches, though `Usage.capacity` is the bound, and a watch that waits meanwhile is not `queued`, since the limit may make room for it.
    - A watch goes on the usable connection with the most watches that has room, so the others empty: one that carries no watch closes, but the last over HTTP/2, which stays for the next.
    - Another is dialled once every usable one is full, one dial at a time, and a failed dial answers every watch that would dial within the next 500 ms, unless the person has asked again since (3.2).
      A connection that fails a watch before the pool has recorded an answer of its is a failed dial too, with that watch's error, whatever the failure, a reset of its stream included.
      So is one that hands a watch back unsent before then.
      A connection that answers a watch ends the window it opened.
      The watch's own task decides this from what its send came back as, since the task that drives the connection may see it end before or after that.
      A watch that must dial while a connection that reset or failed its first watch has answered none fails as a failed dial's do, for 500 ms at most, or until that connection answers a watch.
      No watch dials while a connection that closed before it answered carries a watch whose task has yet to say.
      A send on a closed connection comes back at once.
      So a server that refuses connections, or ends each one before it answers, is dialled once in 500 ms over HTTP/2.
      There the watches that wait for a new connection's SETTINGS wait for its first watch, and then fail in its window.
      Over HTTP/1.1 each watch that comes while the first one's send is out dials a connection of its own.
      A server that answers a watch and then ends, as `Connection: close` ends an HTTP/1.1 connection, opens no window.
    - A connection that a GOAWAY or its server's close ends takes no new watch.
      hyper hands back unsent the watches it had not sent, as on every connection (Dead connections below), and they go on another usable connection with room, or dial one, so that only those that must dial while the window is open fail as a failed dial's do.
      When the GOAWAY or the close comes while hyper opens the stream of a new connection's first watch, which waits for the server's first SETTINGS, that watch fails with the connection's error (Dead connections below), and the pool sends it on no other connection.
      When it comes before hyper has taken that watch, hyper hands it back unsent like the others, so it goes on another usable connection with room, or fails as a failed dial's do, not with the connection's error.
      One whose stream had opened when a GOAWAY that names no stream came is the retry layer's to send once more (below), and that try fails in the window its failure opened.
      A GOAWAY that names a new connection's first watch opens the window too, at the hand-back of the next watch placed on that connection, so the watches that must dial before the first watch is answered fail as a failed dial's do.
      That stays, since the pool learns of the GOAWAY only from the hand-back, and until the first watch is answered it cannot tell that GOAWAY from one that named no stream.
      Holding the dials until then would let a server that never answers hold them for the watch's own timeout.
    - Each over HTTP/2 logs at info, with the cluster's `url`, the limit its server advertises and the watches it takes, and logs again when its server changes the limit.
      Over HTTP/1.1, where each watch opens one, a context logs at info only when its watch connections turn to HTTP/1.1, and each connection at trace.
      `Usage` counts the watch connections, the watches each takes and the watches the context may hold (`watch_connections`, `room`, `capacity`), which the tests read, and the hub, for a list's share (Scope follows the namespace selection above).
  - A watch, log or request over its budget waits in the counter.
    The proxy's class refuses instead, with the `429` of 6.4.
    A watch, log or session that waits shows `queued`.
    A list that waits for a request slot keeps the state of its phase, such as `connecting`, `syncing` or `relisting`.
    A list the server cannot watch, which polls once it has listed, keeps `ready` while a poll waits, and `stale` while the retry of a failed poll waits.
    A first list whose try failed shows `connecting` again while its retry waits, with that failure as its cause, since no try is out.
    So a list is `queued` only while the context holds every watch it may.
    One that has not listed yet is `stale` only while a try is out or waits out its backoff.
  - A streaming list also takes a request slot once its watch is admitted, and gives it back at the end bookmark of its initial events.
    kube-apiserver holds a watch's APF seat until its watch cache has pushed every initial event and the end bookmark to the watch, which waits on the client reading them ([priority-and-fairness.go](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/server/filters/priority-and-fairness.go#L171-L219), [cache_watcher.go](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/storage/cacher/cache_watcher.go#L435-L541)), so a context starts at most 28 lists at once, as paged lists on 1.34 to 1.36, not 1,000.
    Its wait for the slot, as a paged list's for each page's, evicts nothing, since evicting a watch frees no request slot.
    A list that goes silent gives the slot back before its probe, which would otherwise wait for it.
  - A request the policy proxy sends carries a marker, `Proxied`, that makes the counter take a stream of the proxy's class whatever its URI, a watch or a followed log included, so it never waits among the hub's, and fail at once with `OverBudget` when they are all taken.
  - The credential layer drops a `401`'s response before its retry, so no request holds two streams: with a budget of one, a request's retry waited for its own first try, or the proxy's refused it (`a_retry_after_a_401_goes_through_a_full_budget_of_one` in `crates/twigo-kube/tests/kube/credentials.rs`).
  - Timeouts start when the counter admits a stream.
    A per-request timeout, a tower layer rather than a socket read timeout, backs the counter up against a server with a lower limit.
    It gives the response's headers 70 s, more than the 60 s the API server allows a request that is not long-running, so it cuts nothing the server still works on.
  - Each connection's flow-control window covers every stream it may carry.
    h2 takes a DATA frame from the connection's window when it arrives and gives it back only as the stream's body is read ([`recv.rs`](https://github.com/hyperium/h2/blob/v0.4.21/src/proto/streams/recv.rs#L470-L502), [`incoming.rs`](https://github.com/hyperium/hyper/blob/v1.13.0/src/body/incoming.rs#L185-L190)), so a body nobody reads keeps up to a stream window of the connection's, and hyper's defaults are 2 MiB a stream and 5 MiB a connection ([`client.rs`](https://github.com/hyperium/hyper/blob/v1.13.0/src/proto/h2/client.rs#L48-L49)).
    The third unread stream freezes the others: their headers come, which no window limits, and their bodies never do, so a request waits without failing (`streams_nobody_reads_do_not_hold_up_a_request_on_the_connection` in `crates/twigo-kube/tests/live/clients.rs`, run with `crates/twigo-kube/src/client.rs` built without its two window settings and the test's loop at one to four lists: on kind 1.36.4, 2026-11-20, one or two unread lists of 3 MiB left `/version` its body and three or more kept it for more than 5 s; the test as committed, with the window below set, gets the body with sixteen unread lists).
    So every connection sets the stream window to 2 MiB, hyper's default, and the connection window to that times the streams it may carry, capped at 2^31-1, the most a window can be: the api connection's logs, requests and proxied streams, 76 by default, 152 MiB, and a watch connection's watches, the bound or 1,023 at most, 2,000 MiB at the default bound.
    The context's budgets decide them, so a raised budget raises the window.
    Sessions are not counted, since each has a connection of its own on the HTTP/1.1 client.
    The streams the counter admits then cannot fill the connection's window between them.
    The price is memory: a stalled stream holds up to its 2 MiB of body until it ends, which the proxy's 16 streams can reach together, 32 MiB; the resident size measured in a scratch client was about 4 MB a stream, so about 64 MB (a debug build against kind 1.36.4, 2026-11-20, not repeated with the shipped window).
  - Sessions, meaning exec, attach and port-forward connections, have their own budget (default 64), counted in the same place below every actor.
    A session's permit outlives the `101` response, which `hyper::upgrade::on` drops: the task of the session holds it, a shell's or a forward's connection's, not the upgraded stream, and so does the policy proxy's splice.
    A shell in a debug container is one session of two sockets, the shell's and the one that holds the container (4.6), under one permit.
    A proxied upgrade takes its session from this budget, not the proxy's 16, and over it gets the proxy's `429` instead of waiting (6.4).
  - A proxy or server that answers HTTP/1.1 turns every stream back into a connection; the budgets of requests, logs and the proxy's streams stay the same, and watches are 24 at most (Watch connections above).
    Benchmarks tune each of them.
  - When the context holds every watch it may, the least recently used idle upstreams are evicted.
    The counter tells a watch that it waits, through an extension of its request, and that is when the hub evicts one: an idle upstream with a watch open, since evicting one in its backoff or in a paged list frees none.
    The freed watch goes to the one that has waited longest, as the counter admits them in order, and an upstream whose watch, or whose list's request, waits while nobody shows it goes at once, both when its last subscriber leaves and when the wait starts, so it takes no slot from one that is shown.
    A list's wait for a request slot evicts nothing and never takes a freed watch's turn.
    When nothing is idle, the new subscription waits in the state `queued` and its view says why, until an upstream of the context lingers and makes way at once, or a watch ends.
  - A watch ends after its `timeoutSeconds` and asks the counter again, behind the one that waits, since the counter's semaphore is fair (tokio's `Semaphore` hands permits out in the order they were asked for).
    So over the budget, once the watches end, the one that waits takes a watch and a part that had one waits in its place as `queued`, keeping its rows as `stale` (3.7), until the next watches end.
  - When the log or session budget is full, a new log stream, exec session or port-forward connection waits in `queued` the same way; a debug container, which would end by itself while its session waits, is not added (4.6).
    Its tab says why, and Go to Shell… and Close Shell… list the open ones, so the user can close some (4.6).
  - Nothing fails silently.
- **Dead connections.**
  kube 4.0 removed the global read timeout, and a watch can stall silently after sleep or a network change.
  - Every watch sets `timeoutSeconds`, kube's 290 ([`params.rs`](https://github.com/kube-rs/kube/blob/5.0.0/kube-core/src/params.rs#L383)), and uses TCP keepalive.
  - Every HTTP/2 connection, the api one and each watch connection, sends keep-alive pings, while idle too, since a dead one stalls every stream it carries.
    A failed ping closes it.
    Both take client-go's timings: keepalive after 30 s, and a ping once the connection has read nothing for 30 s, answered within 15 s.
  - A request the server never processed is retried, whatever its method (RFC 9113, 8.7): a stream above the last one a GOAWAY names, whatever its code, five times at most, or one refused with `REFUSED_STREAM`, once.
    The API server closes the connection of each request whose credentials it rejects ([`authentication.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/filters/authentication.go#L130-L140)), so the requests a context sends together over rejected ones, as Try again does (below), may meet a few such connections in a row, and one that gave up would say that the cluster does not answer.
    Of the requests whose streams had not opened when the GOAWAY or the close came, only the one whose stream was opening fails, with the connection's error: hyper gives it no stream to name and no request back ([`poll_dispatch`](https://github.com/hyperium/hyper/blob/v1.13.0/src/proto/h2/client.rs#L706-L738)).
    hyper takes no other request while a stream opens ([`poll_dispatch`](https://github.com/hyperium/hyper/blob/v1.13.0/src/proto/h2/client.rs#L806-L813)), and hands back unsent the ones it had not taken as it closes ([`ClientTask`](https://github.com/hyperium/hyper/blob/v1.13.0/src/proto/h2/client.rs#L688-L695), [`poll_close`](https://github.com/hyperium/hyper/blob/v1.13.0/src/client/dispatch.rs#L188-L194), [`Envelope`](https://github.com/hyperium/hyper/blob/v1.13.0/src/client/dispatch.rs#L213-L224)).
    On the api connection hyper-util sends each of those again unless the connection was dialled for it ([`send_request`](https://github.com/hyperium/hyper-util/blob/v0.1.21/src/client/legacy/client.rs#L241-L272)), as `retry_canceled_requests` is on unless a client turns it off ([`Builder::new`](https://github.com/hyperium/hyper-util/blob/v0.1.21/src/client/legacy/client.rs#L1027-L1037)), which the api client does not.
    The streams up to the last one the GOAWAY names run on, and fail if the connection closes under them.
  - An idle timer expects an event or a bookmark within 120 s: the watch cache sends a bookmark roughly every minute ([`nextBookmarkTime`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/storage/cacher/cache_watcher.go#L233-L264)), so two are missing.
    When it fires, a probe, `GET /version`, goes over the watch's own connection first, on the stream kept for it, or over the api connection where the watch's is HTTP/1.1.
    If the probe gets any answer, only that upstream re-watches.
    If it gets none over HTTP/2, that connection alone is retired and the upstreams on it re-watch; those on other connections, logs and requests run on, and probes that fail together on one connection retire it once.
    If it gets none over HTTP/1.1, every connection of the context is retired, as on a new certificate, and probes that fail together retire them once.
    Neither is a change of the network (`Connections::network`), so sessions run on.
    The probe's body has 15 s from its headers, client-go's ping timeout: the request timeout above covers headers only, and a connection whose flow-control window is full still delivers headers, since only DATA frames are flow-controlled ([RFC 9113, 5.2.1](https://www.rfc-editor.org/rfc/rfc9113#section-5.2.1)), but never the body.
    The headers keep the request timeout, which starts once the stream counter admits the probe, so a probe that waits for a request slot is no answer only when the connection is.
    A probe that times out is no answer, and the body is read and dropped.
  - On wake from sleep, every connection is retired, the watch connections too, and every upstream re-watches.
    `twigo-netmon` hears of it from IOKit's system power notifications on macOS, as Chromium's and Firefox's power monitors do, and from logind's `PrepareForSleep(false)` on Linux.
  - On a network change, a context's connections are retired only when the route of one of its live connections moved, an api or a watch connection: the kernel would now send to that connection's server, or its proxy, from another address, or not at all.
    A context with no live connection has no route to judge, so a network change retires nothing there.
    `twigo-netmon` hears of a change from SystemConfiguration's dynamic store on macOS, which tells the addresses of services and interfaces, and from rtnetlink's address and route groups on Linux, where an overflow of its buffer counts as a change, and passes a burst on once it has been quiet for a second.
    On macOS a change of routes alone, without an address, goes unseen.
    Chromium closes every HTTP/2 session on any address change, which Docker's interfaces set off on Linux; here containers, kind's bridge and VPNs for other networks leave connections alone, while a Wi-Fi switch or a VPN in front of the cluster retires them.
    A move to another network that keeps the address goes unseen until a ping fails, 45 s at most.
  - A wake and a moved route of a live connection are also counted apart, as a change of the network (`Connections::network`), which ends the sessions of exec and attach and every open connection of a port-forward (4.6): their sockets are on the sessions client, whose connections a retirement does not reach, and a retirement from a new certificate or a failed probe says nothing of them.
    Only the api and watch connections are tracked, so a context with a shell and neither hears a wake but no network change: its shell ends later, when the kernel fails its socket, as `ConnectionLost` (how long that takes: not measured).
  - Retiring poisons the connection: the pool keeps a dead connection that still looks open, and every actor's client holds a clone of that pool, so rebuilding one client would not reach the others.
    The streams on it run until their upstreams re-watch.
    A retired watch connection takes no new watch, and closes once its watches end.
  - While the api client has no usable connection, one request dials and the others wait until it is connected or has failed: a cold client opens one TCP and TLS connection per concurrent first request and keeps only the first that negotiates `h2` ([HTTP/2 spike](spikes/http2.md)).
    After a failure the others go together, so none waits out another's timeout.
    A connection counts as usable once it has carried a request, which only a connection in hyper-util's pool does, and stops once it is retired or closed, once a request learns that the server is going away, or once hyper-util dials past it, as a GOAWAY that came between requests makes it do.
    The requests such a GOAWAY hands back unsent, hyper-util sends again itself, dialling a connection for each, which no layer above it sees.
  - Views show `stale` while this happens.
- **Initial list.**
  - Every list and watch asks for gzip and is decoded by its `Content-Encoding` (`twigo_cache::encoding`).
    kube-apiserver compresses an answer above 128 KiB ([`writers.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/responsewriters/writers.go#L152-L155)), and from 1.37 a streaming list as one gzip member at every flush ([`watch.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/watch.go#L334-L346)), so a stream is decoded member after member.
    No tower layer does it: tower-http 0.7.1's gzip decoder reads the first member only ([`body.rs`](https://github.com/tower-rs/tower-http/blob/tower-http-0.7.1/tower-http/src/decompression/body.rs#L338-L352)), and the policy proxy shares the client stack.
    A page is decoded into a buffer of the size its gzip member's trailer gives, at most 64 MiB, because the `Bytes` made of the buffer keeps its capacity: a buffer of eight times the compressed body held 7.7 MB for a 1.36 MB Secret and 35.7 MB for a page of 500 Secrets, and the trailer's holds what the page is (kind 1.37.0, 2026-11-22, a scratch example that decodes the saved body of each under dhat).
  - A streaming list (`sendInitialEvents=true`) where the server compresses streaming lists, which the answer's headers say: one that comes without `Content-Encoding: gzip` pages its group-version at once, before its body is read, since its pages come gzipped and its stream would not.
    So 1.37 and later stream, and 1.34 to 1.36 page, as do aggregated servers on older libraries.
  - Otherwise a paginated list followed by a watch from its exact `resourceVersion`.
  - Any refusal of a streaming list pages its group-version too: a 400 or a 422 whatever its cause (1.33 answers 422 on `sendInitialEvents`, a library of Kubernetes 1.19 to 1.26 on `resourceVersionMatch`), and before the end bookmark the response ending, an `ERROR` event, a `DELETED`, a bookmark without the annotation, a line that does not decode, or 30 s without a line while `GET /version` answers.
    kube-apiserver's watch cache sends its snapshot as `ADDED` and the end bookmark straight after it ([`cache_watcher.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/storage/cacher/cache_watcher.go#L450-L530)), so on a server that streams these come only from the server ending the list itself.
    It sends one `ERROR` event and ends the response in three cases: its watch cache is more than 3 s behind etcd (a 504, [`waitUntilFreshLocked`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/storage/cacher/watch_cache.go#L354-L358), `blockTimeout` at [L49](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/storage/cacher/watch_cache.go#L49)), reading etcd's current version fails, and its check of etcd's watch-progress feature has not answered yet ([`Supports`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/storage/feature/feature_support_checker.go#L91-L97)), each of the last two a 500 ([`Watch`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/storage/cacher/cacher.go#L576-L584), [`newErrWatcher`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/storage/cacher/cacher.go#L1400-L1415)).
    It ends the response with no event when the cacher goes unready meanwhile ([`Watch`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/storage/cacher/cacher.go#L650-L651), [`newImmediateCloseWatcher`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/storage/cacher/cacher.go#L671-L677)), at `timeoutSeconds` and when the server shuts down, in any phase ([`watch.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/watch.go#L425-L437)).
    Each of these pages that group-version until its clients are rebuilt, which costs a 1.37 list its streaming and not its gzip.
    A 401, 403, 404, 405, 429, a 5xx, a connection error, a retirement and a probe without an answer are no refusal: each is handled as for a watch, and the group-version keeps streaming; a silent stream on a dead connection retires it and streams again.
  - A first list that falls back clears what the stream stored and lists in pages from scratch in the same call; a relist drops what it collected, and keeps its old rows until its pages end.
    An upstream counts as listed only once a whole list has ended.
  - The fact is kept per group-version, the unit an APIService serves, with the context's clients, as are the access reviews of the scope: clients rebuilt for another server learn them again, a retirement keeps them, and a group-version once paged is not asked for a stream again while its clients live.
  - A relist, after `410 Gone` or over clients rebuilt for the same cluster, keeps the rows on screen and replaces them with its own once it ends.
    Over clients that reach another cluster, as an edit of the kubeconfig makes them (3.6), the list starts over: the rows go at once and a first list follows, since they would show as the new cluster's until a relist ended.
    It is `relisting` from the server's answer on, the `410` or the first of the objects, and `stale` until then, with the cause once a try has failed, so the cluster's card says the connection for as long as nothing answers (4.2).
    A resource the server cannot watch, whose every list but the first is a relist with nothing lost, says neither while they succeed, and after a failure is `stale` until a whole one has come.
  - A changed fingerprint or proxy variables, a login shell's `PATH` that resolves its exec plugin to another program, or a context no source lists any more, retire the connections of its clients at once, so its watches re-open over rebuilt clients and relist, or show that no source lists the context.
    Such clients are abandoned, not only retired: a watch that starts on them later still learns that they were replaced, which a count of retirements, followed from the moment it subscribes, would not tell it; so are clients a build finishes after such a change.
    What a view reads over them ends with them, since it may reach another cluster or wait for a plugin that the kubeconfig names no more, a sign-in's for up to 10 minutes: a watch and a log start over on the next ones, and so does what is read once, as the namespaces, an access review, a schema or a pod's last line (`Hub::over`).
    The counts of the side bar go on over them, since they take only the credential kept (6.2) and so wait for no plugin.
    What a person or an agent asked for runs over the clients it began with, a plan, its command, a preview and an agent's read: where one still waits for a credential, it ends with `credentials.replaced`, which asks to try again, and no request goes out twice.
    What the hub learns of a cluster is kept for its clients alone, so what the former ones still answer changes nothing that the next ones learnt.
  - A resource the server cannot watch, which answers a watch with 405 as ComponentStatus does ([`handleWatch`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/get.go#L268-L270)), is listed in pages again every 15 s.
    Metrics are not relisted by the hub, which would reset every reader on every poll, linger 60 s after the last, and spend a watch on the 405: the poller of 3.6 reads them.
- **Backoff.**
  UI-friendly: 0.5–5 s with jitter, reset by an event that is not an error, so a server that answers every watch with an `ERROR` event is not asked again every second.
  kube-runtime's default of 0.8–30 s leaves lists stale for a long time after an API-server restart.
  A watch the server ends without sending anything reopens after the backoff too.
  Each wait of an upstream that had its context's clients, a refusal's included, ends as the context gets others, as an edit of the kubeconfig makes them, since what the ones before met says nothing of these.
- **Refusals retry too.**
  A `forbidden` or another error shows in the view while the upstream keeps trying with the backoff: a kind 1.33 API server answered a watch it had allowed with 403 for a while after a restart (`restart_live`, 2026-11-02).
  A part that has never listed, whose first list got a 403, waits 30 s and the backoff's jitter (30–60 s) between tries instead, the time the hub keeps a review's no: a person who may not read a namespace stays refused, and the 37 parts refused of a selection of 40 sent 9.75 requests a second at the backoff, 197 of 200 sent 52.75 (kind 1.37.0, 2026-11-21, a service account bound in 3 namespaces, over a selection of every namespace).
  A subscription that holds such a part anew ends that wait once it has run 5 s, the ordinary backoff's longest, and tries then, so Retry after a grant and a list opened again try within 5 s of the refusal, and a filter typed over many refused parts asks each at most once per 5 s; an open list keeps its 30 s.
  After `unauthorized`, a 401 the auth layer's retry did not cure or a credential plugin that failed, the request that was refused is sent again as the plugin gives a credential, so a sign-in brings back every list at once, and every 30–60 s, which sees a change on the server's side too.
  It goes through clients that take only the credential the context keeps (`Clients::kept`, 6.2): an ordinary try with nobody asking would answer a server that keeps refusing with a run of the plugin, whose new credential would wake every other list that waits, one sign-in after another.
  It is the refused request itself, a watch from where it stopped, and none that stands in for it, since a server may take a credential for a list and refuse it for the watch.
  The tries carry only that credential until the server answers one, through an outage too, since a cluster out of reach says nothing of the credential: one that refuses it again as it is back runs no plugin.
  Clients that come anew, as an edit of the kubeconfig makes them, are tried with an ordinary request, since these may name another plugin.
  For the same reason the upstream stays `unauthorized` through the outage, until the plugin has given another credential: from then on a try that fails says why, as any other, so a person who has signed in no longer reads that they should.
  A subscription that holds the upstream anew, as Retry does, ends the wait and tries at once with an ordinary request, which may run the plugin.
  To the person a list that has listed goes on saying that its credentials were rejected (3.7), through every try, until the cluster answers or the context has another credential, so that what tells them so does not blink; what acts hears that it is being tried, or why a try failed.
  Once the plugin has given another, no list says to the person that the one before was rejected: one that has listed is `stale` and any other `connecting`, until the cluster answers.
  What a list reads beside its rows with nobody asking, which is their usage, the reasons of the pods and the releases behind the Secrets, waits until the cluster has answered (`Shown::rejected`): the cluster would reject it too, and each of its requests may run the plugin.
  The CPU and Memory it showed go, since nothing would say how old they are.
  This is one rule, `twigo-cache`'s `Rejected`, for all that asks again with nobody asking: an upstream, the reviews of all namespaces (above), a context's resources and its usage (3.6), and a log (4.6).
- **No clients.**
  An upstream whose context's clients cannot be had, a plugin not trusted yet among the causes, shows the error and tries again with the backoff.
  Once they are had it shows `connecting`, or `stale` where it has listed, until the cluster answers, as while a plugin that has just been trusted signs the person in.
  A subscription that holds it anew shows that at once and ends the wait, so a forward's proof after the person trusts the plugin (4.6) does not read the error of the try before.

- **The person asks at once.**
  Try again over a cluster that is not read (6.2) sends `context_retry`, which ends the pauses of the context's upstreams, of what all namespaces come to and of its discovery, after whichever failure, and dials anew where a dial has just failed.
  What it leaves to its own pause: a `forbidden` part that never listed, which asks at most every 5 s, a join that could not open, usage, which is polled, and the reads of a release's page.
  It answers as a request of its own for the cluster's version ends, so the window can say that nothing changed.
  It closes nothing: a shell, a log and a port-forward that run go on.

### 3.3 Three upstream kinds

| Kind         | Request                                                                                                                                                                                                                | Used for                                                                                                                                                                                                                                                                                                                                                                                                   |
| ------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Table**    | `GET …?watch=true&allowWatchBookmarks=true&includeObject=Metadata` with `Accept: application/json;as=Table;v=v1;g=meta.k8s.io, application/json`, read through `Client::send`, decoded by its `Content-Encoding` (3.2) | Every list, for built-in kinds and CRDs alike. The server computes the columns, the same as `kubectl get -w`.                                                                                                                                                                                                                                                                                              |
| **Metadata** | List and watch with `Accept: application/json;as=PartialObjectMetadataList;g=meta.k8s.io;v=v1` and `…as=PartialObjectMetadata…`, managedFields skipped at deserialisation                                              | Indexes: CRDs and APIServices (discovery invalidation), and owner references for the "Related" tab. The Secrets of Helm's releases, selected by `labelSelector=owner=helm`: a release's row is made of their labels. A delete's objects until they go, a drain's pods of its node by `spec.nodeName`, and the ReplicaSets or Jobs through which a workload's pods are found. A Metadata row keeps no cell. |
| **Object**   | List and watch with `fieldSelector=metadata.name=…`, another field selector, a `labelSelector` or none, as a Table with `includeObject=Object`: whole objects with their cells                                         | An open editor: live YAML, overview, conflict detection; an object's events; what its describer reads while it is open, such as a namespace's ReplicaSets or EndpointSlices, or a node's pods by `spec.nodeName`. The target of a logs tab or a port-forward and its pods: a pod, a Service and the EndpointSlices that carry its name, or a workload and the pods its selector picks.                     |

A ReplicaSet's Table has one column more than the server's, named `deployment.kubernetes.io/revision` and holding that annotation of the row's object, a null where it has none, so that what groups pods by revision finds it by that name in held rows; the hub's decoder adds it to the kinds `twigo_kinds::Kind::numbered` names, no other kind's row has a cell more, and a list never shows it.

Metadata lists that are read once in pages, with no upstream and no watch, can be decoded as writes (`twigo_cache::writes`).
Each object's managedFields entries of an apply or an update become `twigo_kinds::managed::Write`s: the manager, the time, and whether its fields hold `spec.template`; the fields themselves are skipped as the page is read.
An entry of the status subresource, where a controller reports what it saw, is no write, and an object whose entries are all older than an hour before its page arrived or of that subresource is left out, so what a read holds follows what was written in the hour.
The describers read an open object's entries into the same type (3.6), so one model says what a write is.

All three run on the hub's own list and watch rather than kube-runtime's `watcher`, which 5.0 cannot start from a `resourceVersion` once it is recreated, nor tell to re-watch on wake or after a probe: it reopens a quiet watch only after `timeoutSeconds` and 5 s, without a probe ([`next_with_idle_timeout`](https://github.com/kube-rs/kube/blob/5.0.0/kube-runtime/src/watcher.rs#L529-L548)).

Table details that the decoder handles, checked on kind clusters from 1.33 to 1.37 ([Table decoder spike](spikes/table-decoder.md)):

- `columnDefinitions` arrive only in the first object of each response: every list page, and the first event of each watch connection, a BOOKMARK included.
  The decoder keeps them per upstream, across pages and reconnects.
- Every watch event carries a Table with exactly one row.
  A BOOKMARK is a Table too: one row of placeholder cells whose object holds only the `resourceVersion`.
  It never becomes a row.
- `row.object` is a `PartialObjectMetadata` and still includes managedFields.
  The serde struct for rows names neither managedFields nor annotation values, so they are never allocated.
- If table conversion fails, the server sends the raw object, and when that was a connection's first event, no definitions follow on it.
  A raw object becomes a row with its Name and Age cells and empty others.
  Rows with no definitions known fail to decode, and the hub reconnects.
- Cells follow their JSON type, not the column's declared type: ConfigMap Data is declared `string` and sent as an integer.
- Column `priority` 0 is the default view; higher priorities appear only in the wide view (k9s `ctrl-w`).
- Age cells and the other durations the server prints are strings it works out once, as it encodes the row ("5m").
  Rust recomputes Age from `creationTimestamp`.
  An Age column is the one named Age that prints `creationTimestamp`, built in or as a CRD printer column.
  The other printed durations are a column's whole text or its end, as a pod's Restarts, `3 (5m ago)`: the decoder marks them by resource and column (`table::PRINTED`: a pod's Restarts, a CronJob's Last Schedule, an event's Last Seen and First Seen, in core and `events.k8s.io` events alike), and marks every `date` column, which a custom resource prints as a duration.
  A custom resource's other string columns hold what their JSONPath finds, whatever their name, so none of them is marked.
  A marked column says so on the wire as `printsDuration`, and the webview draws its cells from the time the row's cells arrived (3.4, [decision](decisions/printed-durations.md)).
- Every server built on `k8s.io/apiserver` implements Table, aggregated ones such as metrics-server included.
  A server that does not answers through the JSON fallback with raw objects, which get the metadata columns, Name and Age; the namespace comes from meta-lite, as for every kind.
- Some objects have no uid or resourceVersion: ComponentStatus.
  Their rows keep only a name, and the row store keys them by namespace and name.
- An empty Table may send `rows: null`, and metrics-server then sends no column definitions either.

**Custom columns.**
Users (k9s `views.yaml` style) or extensions can define JSONPath columns for a GVK.
For that GVK only, the upstream switches to a _projection_ watch: Rust watches full objects, evaluates the JSONPaths, keeps meta-lite plus the cells, and drops the object.
The memory cost stays at row level and the CPU cost is paid only for kinds that need it.

Memory for 5,000 pods on kind 1.37 with kwok (`bench/pods.sh`), counting allocator, requested bytes ([Table decoder spike](spikes/table-decoder.md)):

| Representation                                 | 5k pods |
| ---------------------------------------------- | ------- |
| Full Pod                                       | 137 MiB |
| Pod without managedFields                      | 85 MiB  |
| `PartialObjectMeta<Pod>`                       | 60 MiB  |
| `PartialObjectMeta<Pod>` without managedFields | 7.4 MiB |
| Table row                                      | 3.4 MiB |
| The hub with one Table upstream                | 4.0 MiB |

A Table row takes about 700 bytes, half of a `PartialObjectMeta<Pod>` without managedFields.
The hub's row store adds about 130 bytes a row for its key and map, by `examples/hub_memory.rs` on the same cluster (2026-11-02, three runs alike).
A row's meta-lite (`Meta`) is 128 bytes and the row (`Row`) 144, held by const assertions in `twigo-cache`, so an `Arc<Row>` with its two counters asks for 160 bytes, which macOS 27.2's malloc keeps in a class of 160 where 176 would take 192 (`malloc_size` after `malloc`, 2026-11-17).
`created` and `received` (3.4) are milliseconds in `i64`s rather than timestamps to fit in it, so the stamp costs a stored row nothing.
A row's key (`RowKey`), which the store's map and every list view's hold, is 16 bytes, by a const assertion too, and shares the row's uid; `hub_memory` was not run again since the stamp and that key came.

### 3.4 Query views: Rust sorts, filters and windows

The frontend never holds the full list.
A subscription carries a `ListQuery { space, gvr, namespaced, namespaces, labelSelector, fieldSelector, owners, text, nameOnly, columns, sort, countBy, groupBy, values, annotated }`.
The field selector goes to the server with the list's requests, as a node's pods need; `owners` keeps the rows whose controller reference names one of its uids, an empty set none, after the labels and before the text and the counts, as a workload's pods are its ReplicaSets'.
`namespaced` comes from discovery, which the webview holds already, so a list subscribes once its space's resources are known: Rust needs the scope for the request's path and for the Namespace column, which a cluster-scoped kind never has.
The list is one sequence of items: rows, the headers of groups, and, where the query is `annotated`, a caption before the rows of each health (below).
The webview sends `setWindow(start, end)` over those items as the user scrolls, covering the visible ones plus about two screens of overscan.
A batch carries the window as its `start` and its items, the rows and the groups among them that entered it or changed, and `runs`, the whole sequence as runs of alike items, `{ of, lined, count }`, sent when it changes, so the webview knows the height of every item before it loads (4.4).
The view part of the query, `text`, `columns`, `sort`, `countBy`, `groupBy` and `values`, changes in place: the webview sends `setView` with the new fields and a number it counts up from 1, and each batch says in `view` the number of the last change the list had taken when it built the batch, 0 before any.
The webview keeps the rows on screen until the first batch that names its change, as the first batch of the new order.
Anything else in the query, the space, the resource, the namespaces, the selectors, the owners, `nameOnly` and `annotated`, is a new subscription.

A caller that needs the first rows of a query once, with no list to keep, sends `list_query { query, rows }` and gets one answer: the total, the columns, the first `rows` rows in the query's order, the counts, the status and the parts, as a batch holds them, with no channel, acknowledgement or window.
A `groupBy` orders the rows by group, as a list does, and leaves out those of its closed groups; the answer holds rows alone, no header and no caption.
The core subscribes through the hub, so a warm upstream answers at once and a cold one lingers for the list the person opens next, and puts the rows through the query view a list's batcher uses, which reads them in order for a range (`QueryView::ordered`), so the rules of filtering and sorting stay in one place.
It waits until every part has listed or been refused, 3 s at most from the call, its clients and the review of the person's access included, answers with what it holds then, and ends its subscription with the answer.
A list that has not connected when the 3 s run out, as when the review of a selection wider than its share is still under way, answers `connecting` with no rows and one part with nothing unready, as a list waiting for its clients shows.
A refused list is the answer's status, as it is a batch's; a command error, a text that is no regex or a space that is not known, is the command's.
It joins no metrics, since a sample would take a poll and a row without one would put a sort by CPU or Memory in an order that means nothing: its answer has no CPU and Memory columns, and a sort by either is the list's own order; nor does it join the pods of a kind that owns them, so its answer for one has no Health column and is by Name.
Quick access and Compare use it (4.5, 4.3); a list the person keeps open subscribes.

A caller that needs what needs attention in a space once sends `attention_query { space, namespaces }`, as quick access's empty filter does (4.5), and gets one answer: what the home's attention sends in a batch (4.1), with no channel or acknowledgement.
It reads the same upstreams as the home's attention through the hub, so a warm one answers at once and a cold one lingers for the home the person opens next, and it waits until the Deployments, the pods and the ReplicaSets have listed or been refused, 3 s at most from the call, as `list_query` does, and answers with what it holds then, `connecting` where nothing has listed.
It reads no pod and no log for the line under a cause, whose `logs` stay empty.

- Rust keeps an incremental ordered index per query view, indexset's two-level B-tree with a Fenwick tree over its nodes: a change finds its place in O(log n) and shifts at most a node of 1,024 entries, and one that fills or empties a node rebuilds the Fenwick tree, O(n/1,024).
  - The index comes with the first window that has room for a row.
    A view that only counts, as each of the home's tiles and of the side bar's numbers is one (4.1), has an empty window and so keeps no order, no ids and no samples, only the values its counts take; a list says its window as it subscribes, so its index is there before its rows.
  - Cells carry their column type, but many core columns are formatted strings: Pod Ready `1/2`, Restarts `3 (5m ago)`, Age.
  - Rust derives sort keys: a ratio by its fraction, then its total, `0/0` as whole; a count such as `3 (5m ago)` by the count, then the duration; durations such as `1h5m` in seconds; Age by `creationTimestamp`, the youngest first.
  - A column that prints a duration (3.3) sorts instead by the moment its cell stands for, the row's `received` less the printed age, the latest first as in Age, and a pod's Restarts by the count, then that moment: the moment does not move as time passes, so nothing is sorted again as the ages grow, and the order is the order of the ages the webview draws.
    A cell of such a column that reads as no duration, as `<unknown>`, sorts as text.
    Other text sorts naturally: runs of ASCII digits by value, ASCII letters folded, ties by code points.
    Empty cells come first, then numbers, ratios and text; rows with equal keys follow their ids, ascending in either direction.
  - A CPU or Memory cell is an integer of nanocores or bytes, empty for a row without a sample, which sorts last in both directions; no text filter, count, group or value reads it (3.6).
  - A count, a group or values for a column the list lacks do nothing, and a sort by one, or by Workload, is no sort.
    No sort is the list's own order: where its rows have a health (below) the worst first, failing, pending, healthy, finished and then those whose health is not known, else by Name.
    Among the troubled rows of a kind that wants a number of pods, and among troubled workloads, the smaller share of ready pods comes first; then the name decides.
- A change of the view part is made of the rows the view holds, without a new subscription: a sort re-keys its entries and orders its index anew, a count, a group or values place the held rows again, and a closed group changes only which rows the sequence holds.
  A text is the exception: the view holds only the rows its text keeps, so a text that changes asks its source for every row again, as a relist does.
  Until that Reset comes the view holds no row and no index, only the samples its rows had, so a change of rows that comes first has nothing to join and is dropped, the Reset carrying every row.
  Changes that come while a batch waits are made together and the batch names the last.
  A batch is sent for a change that moves nothing, so the webview always hears its number.
  Tauri runs each command that answers later as a task of its own on a multi-thread runtime ([`respond_async_serialized_inner`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/ipc/mod.rs#L371-L375)), and a regex compiles before a change reaches its list, so two changes can arrive out of order: the list drops a change numbered no higher than the newest it holds or has taken, and its batches never name a number lower than the last.
  A channel hands its messages to the webview in the order they were sent, since each carries the index it was sent with ([`Channel::send`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/ipc/channel.rs#L284), [`Channel`](https://github.com/tauri-apps/tauri/blob/%40tauri-apps/api-v2.12.5/packages/api/src/core.ts#L129-L176)), so a batch of an older view never reaches the list's snapshot after a newer one's, and the webview keeps no guard of its own.
- Each reader of a row store has a feed of the keys changed since it last read, coalesced, and a key added since then and deleted again leaves it, so it holds no more keys than the reader held and the store holds, however long the reader waits.
  A flush drains it, updates the index row by row and computes what changed **inside the window**; a relist, new columns, new upstreams or a part that starts or stops showing send every row again.
- Text filter on the columns the table shows, Name always among them, or on Name alone where the query says `nameOnly`, whatever its `columns` choose: a substring in any case of ASCII letters; `!` before it keeps the rows without one; `/…/` is a case-insensitive regex, and `!/…/` its negation.
  Until the closing slash the text stays a substring, so typing a regex never turns the list into an error; a closed regex that does not parse, or compiles past regex's `size_limit` of 256 KiB, as regex 1.13.2 asks of a pattern from outside ([lib.rs](https://github.com/rust-lang/regex/blob/1.13.2/src/lib.rs#L1062-L1064)), is refused.
  The list compiles only what the person types: an agent's `open_in_twigo` gives it a substring, never a regex (6.6).
  In a column that prints a duration the filter reads no age, since the age on screen is no longer the one printed: it reads a pod's Restarts by its count, and nothing of a cell that is only a duration; counts and groups by value read the text as printed.
  Fuzzy matching belongs to Quick Access (4.5), not to tables.
  `columns` carries the user's choices by name, and Rust resolves them against its own columns, so the first batch already filters right and a choice for a column the list lacks, such as Namespace under one namespace, does nothing; without choices the columns of priority 0 count.
- Label selectors are matched in Rust against each row's labels, with the grammar and checks of apimachinery's `labels.Parse`.
- Values keep the rows whose column holds one of them, such as a pod's Status in CrashLoopBackOff or Error.
  `countBy` counts the rows that the labels and the text keep before values drop any, so a filter by health keeps every health's count.
- `groupBy { column, closed, toggled }` groups the rows by a column's text; `closed` says how its groups start and `toggled` names those that are the other way round.
  Only groups with a matching row show, each with its rows and its own `countBy` counts, counted before values drop any; a closed group's rows still count, but leave the sequence.
  - Groups stand in the natural order of their values, the empty value last, and rows within a group by the sort.
  - The index keeps the rows of a group together under the group's id, and the order the groups show in apart, so a group that moves re-places none of its rows; it takes its place anew once per flush, however many of its rows changed.
  - The sequence of a grouped list is laid out once for every read until its groups or which of them are closed change, so an idle tick lays out nothing.
- A list whose rows have a health has a column `Health` of kind `health` and priority 1, which nothing draws and the text filter never reads; it counts, groups, values and sorts as text: `failing`, `pending`, `healthy` or `finished`, and empty where it is not known.
  - A pod fails where its Status is none that a pod prints while it runs, after it completed or while it waits.
    It is pending where its Status is `Pending`, `ContainerCreating` or another that rule calls a warning, or where it runs and its Ready is short or a readiness gate is shut (the server's `Readiness Gates` column), and finished where it ran to completion.
    The rule is `twigo_kinds::pod::health`, and the webview's tone of a Status is held to it by `pod-status-cases.json`.
  - A node fails where its Status starts with `NotReady` or `Unknown`; a release by its status (4.4); an event of the type Warning is pending.
  - A kind that owns pods takes it from them (below).
- A pods list has a column `Workload` of kind `workload` and priority 1, which nothing draws and the text filter never reads: what the pod is part of, `{Kind}.{group}/{namespace}/{name}`, as `Deployment.apps/payments/api`.
  - It is the controller of the pod's ReplicaSet where the list holds that ReplicaSet's row; else, for a ReplicaSet named by the pod's `pod-template-hash`, the Deployment of that name; else the pod's own controller; else the pod.
    So a Deployment's pods stand together before any ReplicaSet is read, and one that a Rollout owns moves to it as its row comes.
  - The mirror of a static pod, which its Node controls, is the pod of its name less the node's, so that `kube-apiserver` of three control-plane nodes is one workload.
  - Only while it is grouped by Workload does the list join its scope's ReplicaSets, as a Deployments list does (below); refused, or past its share, the hash alone decides, and nothing is said.
  - A group by Workload carries `workload`: a row of the list's own columns made of all its pods, those that values drop included, and the object it opens, none for a static pod of several nodes.
    Ready is `ready/live`, the finished aside; Status the one most of its worst pods print; Restarts the sum and the age of the last; CPU and Memory the sums over the pods with a sample; its creation the youngest pod's; any other column the value all of them share, else empty; its health the worst of theirs.
    A pod that its ReplicaSet replaced (below) counts as finished there, while its own health stays what its Status says.
  - Workloads stand in the query's order by those rows, unlike the groups of any other column.
- `pods`, on a workload's row and on that of a Deployment, a StatefulSet, a DaemonSet or a ReplicaSet that wants any or still has any, says how its pods stand: how many fail, wait, are ready and have finished.
  For those four kinds the ready ones are the row's own number, less those that stop where the kind's controller counts them, as a StatefulSet's and a DaemonSet's does, and only as far as the pods come to more than the row wants, since a pod that stops on a lost node is counted no more though it prints `1/1`, the failing ones those the join counts, and the waiting ones the larger of those it counts and of what the row still wants, so the row's health and its `pods` never say two things.
- `largest`, the largest CPU and the largest Memory among the workloads of a list grouped by Workload, else among its rows, is what the webview draws each measure against (4.4).
- An `annotated` list, the list editor's, says more in its sequence:
  - a caption before the rows, or the workloads, of each health, while the list stands in its own order, has no groups but workloads, and has rows of two healths or more, each known;
  - a second line under a row, or a workload, that fails or waits, whose item is `lined` in the runs, and under an event that warns, whose Message takes it.
    A pod under its workload has none, since the workload's says it.
  - `why` of a lined row holds the Status of the pod it speaks of, unless the row is that pod, and what that pod says, none until it is read or where it could not be.
    A failing pod speaks before a waiting one, one of the newest revision before the others, and then the oldest.
  - Why a pod fails is the first there is of: the pod's own message where it has a reason, as `Evicted`; the message of a container that waits for another reason than its back-off; that it ran out of memory; the last line of its log; the last line its container left as it ended; and how it ended, `Exited with code 1`.
    The back-off's own message stands only where nothing says how the container ended.
  - Why a pod waits is the first there is of: the scheduler's message, less what it tried after its reasons; its newest Warning event; and why it is not ready, by its `Ready` condition; else `No warnings yet`.
  - A row that has fewer pods than it wants, none of which fails or waits, as under a quota that refuses them or on a node that was lost, whose pods still print as running, says its newest Warning event, a Deployment that of its newest ReplicaSet, or its own while it has none.
    It does only where the list reads its pods, or nobody knows that none of them fails.
  - The list reads them for the lined items of its window, the top one first and four at a time, through `twigo_cache::reasons::Reasons`, which the core implements with the reader of the home's attention (4.1), so a restart's log is read once for both.
    A log line holds until its container restarts, any other answer for the pod's `resourceVersion`, and what an event said, or that none did, for 60 s, as a read that failed on its way or by its sign-in.
    A refused read of the pod, or of a workload's events, holds for ten minutes, whatever the pod or the workload becomes, and says nothing; where a waiting pod's events are refused, it says why it is not ready, for ten minutes at most while the pod is unchanged.
    While the list is `stale` over rejected credentials it keeps the lines it has and reads none.
    It reads nothing while the webview says with its window that nobody sees the list (`seen`: its editor on screen and the document visible), or while a batch has gone unacknowledged for 15 s.
- Each row says where the generated part of its name starts, when the name is its `generateName`, cut to 58 bytes as the API server cuts it, and the five characters the API server appends: after the `generateName`, less a `pod-template-hash` it ends with, so a Deployment's pod `api-7f9c8d6b5-x2kq9` reads `api-` and a generated `7f9c8d6b5-x2kq9`, which the list draws as a hash and a last segment, and a StatefulSet's `db-0`, whose `generateName` is `db-` but whose controller names it, has none (4.4).
- Each row carries `received`, the time the core received its cells, beside `created` and in the same form, RFC 3339, to the millisecond, so the webview can count a printed duration back from the moment the server printed it ([decision](decisions/printed-durations.md)).
  - A watch event is stamped as its line arrives, and a list page as its response starts, once its status and headers are in: the server prints a row's ages as it builds the answer, so a page stamped once its body is whole, seconds later on a slow link, would count every age from a later moment than it was printed at.
    The time comes from the hub's clock, which its tests set.
  - A row keeps the stamp it has, whatever else in it changed, while each of its printed durations can stand for the moment the held print stands for (`printed::keeps_stamp`): the new text reads the age the held one read, and less than that age's step has passed since, give or take 2 s, the margin `HumanDuration` gives clocks out of step ([duration.go](https://github.com/kubernetes/apimachinery/blob/v0.37.2/pkg/util/duration/duration.go#L49-L54)).
    The step is the unit the server prints the age in: a second below ten minutes, a minute below eight hours, an hour below eight days, a day below eight years, then a year ([duration.go](https://github.com/kubernetes/apimachinery/blob/v0.37.2/pkg/util/duration/duration.go#L48-L93)).
  - So a pod printed again, by a relist or by a change of its status under the same restart age, keeps its stamp, and sends nothing when its cells read as before, while an age that reads otherwise, or an event's Last Seen that reads `0s` again 3 s or more after the held print (its second and the 2 s margin), as each repeat of the event prints it, takes the new stamp.
  - The view sends a row again when its stamp changed, as when a cell did, since the webview draws its ages and the sort orders it by the stamp; by the rule above that happens only when a moment moved.
  - `crates/twigo-cache/tests/cases/printed-cases.json` holds the cases of this rule.
- A list sends the rows of each part that has listed and is not refused, whatever the other parts are, so a view of 22 namespaces, one of them forbidden, shows the rows of the other 21, and its sort, filter, counts, groups and total are exact over them (3.7).
- A list of a kind that owns pods, a Deployment (through its ReplicaSets), a StatefulSet, a DaemonSet, a ReplicaSet or a Job (held to the webview's `summaryColumn` by `joined-kinds-cases.json`), joins their pods to its rows, and its Health comes from them.
  A row's cell is `failing` where a pod of its workload fails, `pending` where one waits or where its Ready, a ratio or beside a Desired, says that fewer pods are ready than wanted, else `healthy`; where the pods are refused or past the list's share, that alone says it.
  - A Job whose Status reads `Complete` is finished whatever the pods of its earlier tries say, and one whose Status reads `Failed` is failing whatever pods are left, as the job controller deletes the pods that still run when it fails a Job ([job_controller.go](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/job/job_controller.go#L1125-L1127)).
  - The list subscribes through the hub to its scope's pods as Table rows, and for a Deployment or a ReplicaSet to the scope's ReplicaSets as Table rows too, which share upstreams with every other reader of that scope; a ReplicaSets list subscribes to them by its own query, so that they share its own upstreams.
    Which kinds read ReplicaSets is said in one place, `Through::of`, from twigo-kinds' table: a kind whose pods are those of the ReplicaSets it makes, and the ReplicaSet itself.
    The list drains them after its own rows at the batcher's tick, so the join has no wake of its own, and a change that lands between the two reads is in what the join read: a ReplicaSet's row never takes its health from a readiness older than the one it shows.
    They are opened when the list first reads them, and only while they take an upstream for no more namespaces than the list's share of its context's watches (3.2): the namespaces the list names, or for all namespaces those a review allows where the person may not list the pods or the ReplicaSets cluster-wide; past it the list reads no pods.
    A ReplicaSets list's own ReplicaSets do not count, since its rows already hold their upstreams.
    The join asks those reviews before it subscribes, and the subscriptions then find them kept, the ReplicaSets' only once the pods are within the share, so a list past it sends no review for them; but for a Deployments list, where what the pods resolve to is not kept, it first lists the cluster's namespaces, and where they are no more than the share neither can pass it, so it subscribes at once and the two subscriptions ask their reviews at once, while a kind whose ReplicaSets do not count waits for its pods' reviews alone; a ReplicaSets list's ReplicaSets then wait on the reviews its rows asked, which the hub shares.
    An opening that does not end at its first poll, as one that waits for those reviews, runs in a task of its own, so its requests go at their own pace and not at the batcher's ticks, and the list takes what it came to at its next tick.
  - An index (`twigo_cache::owners`) keeps only the pods that fail or wait, those that run and are not ready among them, as the rows the hub holds, those with no controller included, and the rows of the ReplicaSets, and tallies the pods per workload, those of a ReplicaSet's controller, as a Deployment, being its ReplicaSets' pods', so what it holds follows the pods that are wrong and the ReplicaSets there are, never the pods there are.
    A pod's restarts, as its row prints them, count as a change of its workload, and so does any change of a pod that fails or waits.
    The home's attention (4.1) reads the pods that fail, their names and creation times, the owner reference of the workload each is counted under, and the ReplicaSets' revisions from it; a workload's page (3.6) reads the restarts of its pods that fail or wait.
    A change to a workload's tally places its row again, so counts, groups, values and the window follow a pod that crashes.
  - A pod that fails and whose controller is a ReplicaSet whose row says that all its desired replicas are ready is replaced, and the index leaves it out of its workloads' tallies and of the pods that fail, and counts it as replaced.
    The row says so by its `Desired` and `Ready` cells, found by column name as the pods' `Status` is, both read as numbers, and a ReplicaSet scaled to none, `0` of `0`, is complete.
    A pod that waits stays a pod that waits, whatever its ReplicaSet says.
    A change of a ReplicaSet's row that moves it across that line moves its pods both ways, and names the ReplicaSet and its Deployment among the workloads that changed.
    The index has the ReplicaSet's row wherever it reads ReplicaSets: a Deployments list, a ReplicaSets list and the home's item, through their join, and a pods list grouped by Workload.
    A workload's page (3.6) reads its namespace's pods, and for a Deployment or a ReplicaSet its namespace's ReplicaSets, through the same join, which shares their upstreams with the lists of that namespace, and hands them to an index of its own, so it replaces as the lists do; the page of a kind whose pods no ReplicaSet controls reads none.
  - Why a pod is left out, not read from its Status.
    The kubelet evicts a pod by making its phase `Failed` and its reason `Evicted` ([`eviction_manager.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/eviction/eviction_manager.go#L646-L649)), but a Table row has no phase, and printPod starts from the pod's reason ([`printers.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/printers/internalversion/printers.go#L976-L979)) and then prints a container's terminated reason over it ([`printers.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/printers/internalversion/printers.go#L1076-L1077)), so an evicted pod need not print `Evicted`.
    The kubelet's `TerminatePod` gives a container of an initialized pod that has no terminated state one, with the reason `ContainerStatusUnknown` and exit code 137 ([`status_manager.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/status/status_manager.go#L741-L755)), which a pod ends in ([`kubelet.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/kubelet.go#L2572)); that a container the runtime stopped prints `Error` is the runtime's reason, which was not read.
    A ReplicaSet makes a new pod for each that left its active pods, the pods that are neither `Succeeded` nor `Failed` nor being deleted ([`controller_utils.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/controller_utils.go#L1085-L1089), [`replica_set.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/replicaset/replica_set.go#L649-L650)), and leaves the failed one, which only the pod garbage collector deletes, above 12,500 terminated pods by default ([`defaults.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/podgc/config/v1alpha1/defaults.go#L33-L35)).
    Its `Ready` counts the ready pods among the active ones only ([`replica_set_utils.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/replicaset/replica_set_utils.go#L107-L117)), and its row prints `Desired` from `spec.replicas` and `Ready` from `status.readyReplicas` ([`printers.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/printers/internalversion/printers.go#L1269-L1273)).
    So where `Ready` is `Desired`, every replica it wants is an active pod that is ready, and a pod that fails beside them is one the ReplicaSet already replaced or is about to delete; where it is short, its row cannot say whether the pod is why, and the pod stays a pod that fails.
  - `joined` in a list's batch says whether the pods are read: `read`, `pastShare`, `refused` with the error of the pods or ReplicaSets the cluster refused, or of what keeps the list from knowing whether they are within its share, while it is an error, as credentials the cluster does not take (3.2), or `internal.panic` where their opening panicked, or `refusedIn` with the namespaces where it refused them while it answered in the others, and the first such error, the pods' before the ReplicaSets'.
    In a namespace whose ReplicaSets it refused the join leaves the pods out too, since it cannot say whose they are, so the rows of those namespaces read as where no pods are read; a ReplicaSets list, whose own rows there are refused as well, names that namespace among those whose pods were not read.
    A row of a namespace that `refusedIn` names takes its health from its own columns alone: `pending` where they say that fewer pods are ready than wanted, `healthy` where they say that none are missing, a Job's from a Status that says it ended, and else an empty cell, which no count counts and no filter of a health keeps, as a Job's that still runs.
    Where they are not read the list has a Health column only if its rows say how many pods are ready of how many are wanted, and then it says `pending` where they are short and nothing worse; else it has none and counts nothing, as before.
    The list says `Pods not read` before its filter, and why in the tooltip, so that a list with nothing failing to count says it too (4.4).
- `crates/twigo-cache/tests/cases/query-cases.json` holds the cases of the query view's sort, filter, counts, groups, captions and runs, those of Health and Workload among them.
- The webview's `parseText` reads the same text filter for the object page's filter and for quick access.
  Its regexes are the browser's, which agree with Rust's `regex` crate only where both the pattern and the text are ASCII, without carriage returns, in the syntax both have, since the crate's `\d`, `\w`, `\s` and case folding follow Unicode and its `.` matches a carriage return: `packages/protocol/src/text-cases.json` keeps to what both read alike, and `parseText` refuses what the crate refuses in the two families the cases hold, a look-around and a back-reference (`\1`, `\k<name>`, `\0`), with `filter.invalid-regex`.
  It reads a class as the crate does, hyphens and a `]` first in it as members and a class in it as part of it, so that a look-around sign in one is none; the crate's `&&`, `--` and `~~` operators in a class, a negated class in a class and `[:name:]` are still the browser's.
- Multi-context spaces (7.2): the query view merges the upstreams of several contexts and adds a Context column.
  Row identity is `context/namespace/name` already, so one-context spaces, all that M1 serves, need no change then.
- Marks are row IDs, so a mark costs the webview no row; a delete of several sends one `ResourceRef` per marked row, and no command marks every row of a list.

This scales to 50k rows: with 50,131 pods listed the webview's memory read 231 to 261 MB, against 198 to 275 MB with 5,132, and a sort's p95 122 to 127 ms (five runs at each size, 2026-12-09, [bench](bench.md#results-on-the-fixture)).
Shipping every row would cost about 15 MB of JSON, plus a sort on the UI thread after every batch.

### 3.5 Batching and flow control

- One Tauri `Channel` per subscription.
  Channels deliver in order.
  A JSON payload of 8 KiB or more, and a binary one of 1 KiB or more, travels by the `ipc://` fetch path, not `eval` ([thresholds](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/ipc/channel.rs#L34-L38), [dispatch](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/ipc/channel.rs#L292-L306)).
  Tauri's global events are not used: the catalog, the asks of the approval broker and every other notice go over a Channel of a page's follower (2.1).
- Coalescing by uid inside a flush window, in the row store's feed (3.4), which holds the keys and reads each row as it is at the flush:
  - the latest version wins;
  - a delete wins;
  - add followed by delete sends nothing;
  - add followed by modify is sent as add.
- One flush kernel, `twigo_cache::flush`, runs every item that sends batches with flow control: a list, a logs tab, an open object, an open release and the home's attention.
  An item supplies only what is its own: how it takes what the webview asks, the batch it builds for a number, its own events and the end it sends when it panics.
- One task per item flushes on a tokio interval (`MissedTickBehavior::Skip`) that each batch restarts, so 50 ms after its last batch, or sooner when the item moves: a list's window or view changes, a logs tab's window changes.
  An open object's or release's change of parts goes out on the next tick.
  A flush also comes as a reason that a lined row waits for is read (3.4).
  The interval waits while a batch is unacknowledged, so a hidden window wakes nothing, and an ack later than the tick flushes at once.
  A logs tab is the one exception: to drain its streams into its bounded buffer it ticks every 50 ms, a batch neither restarting its interval nor stopping it, so lines enter the buffer however often its window moves.
  It sends nothing before the ack, after which it sends at the next tick, or at once when its window moved meanwhile.
  A tick with nothing unacknowledged that finds nothing changed, a hidden window's too, drains the parts and the metrics and computes no batch: the view computes one only when its rows, window, shape, samples or the metrics' state changed since the last, or its status or parts differ from those it sent; an open object parses its JSON when it changes, not on each tick, and the attention folds its causes only when what it keeps changed: a pod that fails or waits came, went or changed its Status, restarts or controller, a ReplicaSet its controller or revision, a Deployment its Ready where it is short, and, while a Deployment is among the causes, when a pod of that Deployment's ReplicaSets began or stopped running, or went while it ran, since those say which revisions still run; it counts those pods from the pods' changes, and reads every pod of the scope only when the ReplicaSets of the Deployments among the causes change.
  A fold that leaves what the attention says as it was sends no batch, but for the one whose ack says that the page shows, once the writes of the last hour are due to be read again (3.2), and those are folded again only when a read of them ended or has taken a second, and each minute after that, a ReplicaSet changed, or the start of a cause moved.
  A window or a view (3.4) that changes while a batch waits for its ack goes out with the ack, not on the next tick.
- **Credit-based flow control.**
  - Channels have no backpressure, so the frontend acknowledges every `seq`.
  - Batches of a subscription are numbered from 1 and each is the last one's successor: the one stream client of the webview (`packages/protocol/src/stream.ts`, under the list, an open object, an open release, the attention and a logs session) fails its view with `internal.ipc` on a batch that is not the next, since what the missing one carried cannot be asked for again.
  - Rust keeps at most one batch unacknowledged and keeps coalescing while it waits.
  - Memory stays bounded by the number of rows, and a slow frame merges updates instead of queueing them.
- Delivery pauses while the window is hidden or minimised: the stream client acks on the frame its scheduler gives, an animation frame in the app, which a hidden window does not run, so the batch in flight stays unacknowledged.
  The next flush carries everything that changed in between.
- A view that does not show holds its ack the same way: the list editor's details, an open object with its embedded lists and an open release, whose editor is behind another tab, under a maximized panel or in a hidden panel, apply the batch they have and acknowledge nothing, so Rust sends them no more and coalesces until they show, when the client acks that batch.
  What passes nothing to the hold flows whether it shows or not: the list editor's list, whose batches carry the rows and the health that the side bar shows for a kind whose list is open, under a maximized panel too, and whether the cluster's connection is lost (4.2); the logs, whose batches carry the state that the count of a hidden panel's sessions and the tab's mark show, while Rust's drain keeps their buffer bounded; and the home's tallies, quick access, the diff editors' `useManifest` and the compare picker.
- On macOS a Channel with this flow control carries 5,300 batches of 2 KB or 460 of 1 MB a second, and 20 subscriptions flushing on the same tick see 3.9 ms at p95 from send to ack ([isolation spike](spikes/tauri-isolation.md)).
- Rows are serialized once in Rust.
  The frontend uses the browser's native `JSON.parse`.
  Terminal and exec bytes go as raw binary (`ArrayBuffer`).

### 3.6 Opening an object, and what is never pre-fetched

- **Opening an object.**
  An Object upstream lists the object by `metadata.name` and watches it from that list (3.3); no `GET` comes before it.
  - managedFields stay on the Rust side: they serve conflict display and are hidden in the editor.
  - The page of a Deployment, StatefulSet, DaemonSet, ReplicaSet or Job, while its Overview is asked, reads its namespace's pods through the hub's join, as a list of its kind in that namespace does (3.4): the pods as Table rows, the upstream its embedded list of pods holds, so that they share it, and for a Deployment and a ReplicaSet the namespace's ReplicaSets as Table rows beside them, which a failed pod that its ReplicaSet replaced needs.
    It reads from them which fail or wait, by whom and how often each restarted, once what the join reads has listed or been refused, and only the pods of its object and of its object's ReplicaSets, so a pod of another workload in the namespace that comes, goes or restarts sends it no batch.
    Where the cluster refuses the pods, or the ReplicaSets that say whose they are, or the join's opening panicked (`internal.panic`), the page says that the pods were not read, as the list says it (4.3).
    It lets them go when the Overview is not asked, and never holds them for a kind that owns none.
  - Secrets keep their values in Rust.
    Only keys and sizes are sent, until the user explicitly reveals a value.
    A Reveal is a command of the bus (5.1): it sends one key's value, read from the open object as it runs, which the view keeps until Hide or until it closes, and nothing stores.
  - The `kubectl.kubernetes.io/last-applied-configuration` annotation on a Secret holds its values in clear text.
    The decoder strips it from Secret rows and objects everywhere: tables, editors, agents.
  - **Secret-grade data** is anything that can carry Secret values: Secret data, and of a Helm release its values, the chart's defaults, the Secrets of its manifest and of its hooks, its notes and its revisions' descriptions (below).
    The UI shows it masked, and revealing it follows the Reveal row of the policy table (6.4).
    Twigo's MCP tools return it masked or leave it out (6.6).
    Reading Secrets through the policy proxy or `host-kube` is its own policy class, `secret-read` (6.4).
- **A Helm release.**
  Helm 3 and 4 keep each revision of a release in a Secret of its own, `sh.helm.release.v1.<release>.v<revision>`, labelled `owner=helm`, `name`, `status` and `version`, whose `data.release` is base64 of gzip of the release's JSON, so the wire holds base64 twice ([`util.go`](https://github.com/helm/helm/blob/v4.3.2/pkg/storage/driver/util.go#L38-L91)).
  The format has not changed since v3.0.0; Helm 4 only added fields, and Helm 3.22.1 and 4.3.2 read each other's releases.
  - `twigo-helm` decodes a revision as Helm's `decodeRelease` does: Helm's base64, read as Go's `base64.StdEncoding` reads it, line breaks skipped ([util.go](https://github.com/helm/helm/blob/v4.3.2/pkg/storage/driver/util.go#L62-L66)), gzip only where the bytes begin with `1f 8b 08`, else the bytes as JSON, and gzip's members one after another, as Go's reader takes them.
    It reads any Secret labelled `owner=helm`, whatever its `type`, as Helm does, takes the revision's identity from the `name` and `version` labels, and refuses a release that disagrees with them.
  - Helm inflates with no bound (`io.ReadAll`); Twigo inflates into a buffer sized from the gzip trailer, never grown past 32 MiB and a byte, and refuses a release that inflates further with `helm.too-large`.
    Five public charts, argo-cd 10.18.2, cert-manager v1.21.3, kube-prometheus-stack 93.9.0, ingress-nginx 4.15.1 and grafana 10.5.15, installed on kind 1.37 with Helm v4.3.2 on 2026-11-22, inflated 4.9 to 12.7 times, so a release at Kubernetes' 1 MiB limit for a Secret's data reaches about 10 MB, while gzip can inflate about 1,000 times.
  - A revision Twigo cannot read says why by its code, `helm.not-a-release`, `helm.truncated` or `helm.too-large`, and its message names the category, for JSON the line and column, and the Secret's type where it is not `helm.sh/release.v1`, never serde's or base64's words, which quote the input.
  - A revision is read as a summary, for its release's row, or as a page, for its editor, History's lines among it; the chart's templates, files and schema, most of the JSON, are never parsed.
  - Secret-grade in a release: the person's values, the chart's defaults, the Secrets of the manifest and of the hooks, at a document's root or inside `items` at any depth, the notes, where a chart may print a password, and a revision's description, which after a failed upgrade quotes the API server's refusal, the patched Secret's values with it (recorded on kind 1.37 with Helm v4.3.2 on 2026-11-22).
    The page holds them in `twigo_redact::Held`, which has no `Serialize` and prints only its size, so that none can reach IPC unmasked ([decision](decisions/helm-release-masking.md)).
  - The values, the person's and the chart's defaults alike, leave as JSON text in their stored order: keys, booleans and nulls as stored, every string and number as `<N bytes>`, N the length of its text in UTF-8.
  - The manifest leaves as `helm get manifest` prints it, split as Helm splits it, each document read alone, the last of a repeated key kept, as Helm's reader keeps it.
    A document that holds a Secret is written again from its value, the Secret masked as an open Secret is and only its `# Source:` line kept; every other document goes byte for byte, and one Twigo cannot read becomes its `# Source:` line and a line that says so and where its reader stopped.
    A `data` or `stringData` that is no map is masked whole and shows only its size: it has no eye and no Reveal of its own, the Manifest view's count of hidden values counts it all the same, and the whole manifest's Reveal shows it.
    A value of `data` is read as the API server reads it, with Go's base64, which skips line breaks ([base64.go](https://github.com/golang/go/blob/go1.27.1/src/encoding/base64/base64.go#L307-L401)); one that is no base64 counts as written, as its Reveal shows it.
    The hooks' manifests go through the same masker for the values of their Secrets, which the scrub below takes; none leaves Rust.
  - The notes and each revision's description leave scrubbed of every string and number of that revision's Secrets, the manifest's and the hooks', where it stands as a whole token, as the apply preview scrubs a refusal, and each patched object a refusal quotes goes whole, as Helm joins the refusals of several objects into one.
    A number goes in each spelling it is printed in: as stored, as Go's `%v` of a float64, which is how Helm's templates print a value read from YAML, `1.234567e+06` for 1234567 ([ftoa.go](https://github.com/golang/go/blob/go1.27.1/src/internal/strconv/ftoa.go#L347-L373)), as Go's `encoding/json` writes it, which `toJson` prints and a refusal of an object Helm sent quotes, `1152921504606847000` for 2^60 ([encode.go](https://github.com/golang/go/blob/go1.27.1/src/encoding/json/encode.go#L583-L599)), and as its integer digits where it is whole.
    A Secret's text that reads whole as a JSON number, as a number in a Secret Helm stores always is, goes in each spelling of that number too, since a template may print the value it came from as a float.
    A value shorter than four characters, or with no letter or digit, is no token, since it cannot be told from the numbers, the words and the punctuation around it, and hides no secret worth garbling the text for; the apply preview's refusals and warnings keep to the same rule.
  - The list (`helm_list_subscribe`) decodes each release's newest revision to its summary, once per uid and `resourceVersion` of its Secret, since Helm writes a revision again whole when its status changes: one `GET` of the Secret through the UI's clients, four at a time, as the metrics poller keeps to four, each decode on the blocking pool as the item `helm decode`, and the Secret's bytes, gzip undone there too, dropped once it is decoded.
    Until then the row has Name, Revision and Status from the Secret's labels; then it has Chart, App Version, the status the payload says and Updated, from `last_deployed`, and one that cannot be read reads `unreadable` and has the code's wire name in Problem, and the others go on.
    While a rewrite of the Secret, as at a change of status, is decoded again, the row keeps its Chart, App Version and Updated, its status the label's.
    A request that fails, a refusal, a server's error, a lost connection or an answer Twigo cannot read, says nothing of the revision: its code is in Problem beside the label's status while it fails for that version of the Secret, never on another, and Rust asks again after the hub's backoff, a refusal or a failed credential, a plugin that failed or timed out among them, only once the hub's 30 s for RBAC's no have passed (`REFUSED_FOR`, 3.2), and at every relist.
    After a failed credential the tries for that release, whichever revision they read, carry only the one the context keeps, as an upstream's do (3.2), until the server answers one of them, and while none is kept the row goes on saying why the last one failed.
    A summary that lands is a change of its row, which the batcher drains at its next flush as any other.
    On kind 1.37 with 50 releases of 10 revisions of `helm create`'s chart, every row was decoded one flush, 51 to 53 ms, after the first batch with rows, in three runs, and the decoded columns kept 62 to 66 KB of heap beyond the labels alone (a scratch probe over `helm_list_subscribe`, release build, the heap counted by dhat, 2026-11-23, a load average of 14 to 28).
  - An open release (`helm_release_open`, `_set_view`, `_ack`, `_close`, the item `helm release`) shares the Metadata upstream of its namespace's release Secrets with the list, keeping the rows of its `name` label, so it costs no watch beyond the list's.
    It shows the latest revision unless the webview pins one; that revision is fetched with one `GET` and decoded to its page once per uid and `resourceVersion`, and the page is held while the editor shows it and dropped with it; while a rewrite of its Secret is decoded again, the page and History's line of it stay, the line's status the label's, and no overview goes until the new page lands, so its header and its findings always come from one decode; an overview goes only once its header's revision is read.
    A page goes at once when its revision no longer holds the Secret it was decoded from, whichever revision is shown next, as when an uninstall and an install land in one change or the newest revision's Secret is deleted, and the batches name no revision until the next page is read or its read fails, so a Reveal planned on it is refused, while a pinned revision Helm no longer keeps is named at once, with `helm.revision-gone`, as long as Helm keeps another revision of the release, and none is named once it keeps none.
    Each batch names the revision shown, the latest and `previous`, the highest revision Helm keeps below the one shown, from the labels, which the header's Compare with Previous compares with, and none where Helm no longer keeps the one shown.
    Its batches go with flow control, as an object's do (3.5), each part while its view asks for it: the overview, described as an object's page is, its header's printed cells the release row's, with the notes and the description; the values; the manifest; and History, which decodes each revision's page once per uid and `resourceVersion` while it is shown, keeps only its line, whose description is scrubbed of that revision's Secrets, and makes the shown revision's line from the page it holds.
    A pinned revision that Helm prunes says `helm.revision-gone`, an uninstall without `--keep-history` ends in `exists: false`, and a revision that cannot be read says its code in `problem` with no part until its Secret changes, its History line `unreadable` as the list's row says it, while a request that fails says its code there, and in History's line beside the label's status, only while it fails for that version of the Secret, and is asked again as the list asks.
  - Two revisions compare masked (`helm_compare`): Rust fetches and decodes both, compares the real values, and a masked value that differs from its counterpart reads `<N bytes, before>` on the lower revision's side and `<N bytes, after>` on the higher's, whichever of the two is asked for first, so that the diff marks its line; values pair by their path, a manifest's Secrets by their namespace and name, a Secret whose document writes no namespace, or an empty one, in its release's, as cli-runtime places it ([visitor.go](https://github.com/kubernetes/cli-runtime/blob/v0.37.2/pkg/resource/visitor.go#L644-L658)) and as the overview's Objects link it, and a key by the value the server would store, so that a value the server refuses, one that is neither a string nor null or a `data` value that is no base64, equals no value it stores; a `data` or `stringData` masked whole is marked where its text differs from its counterpart's.
  - A Reveal of the bus (5.1) shows one place of the revision an editor shows: what a path of the values holds, as JSON text as stored, an empty path being the whole document; one key of a Secret of the manifest, its text, or its base64 where it is not UTF-8; a document Twigo could not read; the whole manifest as Helm prints it, every Secret's keys and every document Twigo could not read in one text, which a manifest's Reveal All asks for; the notes or the description, whole.
    Rust reveals only what its address names in the revision it read, and answers `helm.no-value` for anything else.
    It plans with the revision the editor shows and refuses with `action.object-changed` once the editor shows another, at the plan and as it runs, when it reads the place from the page the editor holds; it sends nothing, and its question and its line in the audit log name the place, never the value.
    Its command line is helm's only where helm prints exactly that place: `helm get values` with `-o json` for the person's whole values, `helm get manifest` for the whole manifest, and `helm get all` with `--template '{{index .Release.Config …}}'` for a string or a boolean of theirs, since Helm reads every number as a float, which Go prints in exponent form from a million on, and prints null as `<no value>`; any other place has none.
  - Releases are read from Secrets only.
    A ConfigMap labelled `owner=helm`, where Helm's ConfigMap driver keeps a release, shows its `release` as a size and never sends its value, which an edit's refusal is scrubbed of as a Secret's values are, and an edit's kubectl line stops at `-f -`, as a Secret's does.
    Its view drops the last-applied annotation, which holds the release in clear, as a Secret's view drops it.
    Both sides of an edit's diff show it as a size where the object opened, the edit, the live object or the answer holds a release, so that an edit that drops or changes `owner: helm` shows none.
- **Events for an object.**
  A watch of `events.k8s.io/v1` with a field selector on the regarding object: its `regarding.uid`, a node's `regarding.kind=Node,regarding.name=…`, since the kubelet reports a node's name as its uid, and a mirror pod's the uid of the pod it mirrors, as kubectl describe reads them ([research](research/details.md#events)).
  It runs while the object's Overview is followed, which is on every view, or its events are asked for: the Overview holds its events section, and the Events view's own part of the batch goes only while that view is shown (4.3).
  No field of an event is indexed and the API server keeps no watch cache for events by default, so such a query is filtered, by inference from the source, from the namespace's events in etcd ([research](research/details.md#events)).
- **A workload's revisions.**
  A Deployment's, StatefulSet's or DaemonSet's History part (`ObjectParts.history`) is followed only while its view asks for it (4.3), and any other kind's ignores it.
  A Deployment's revisions are the ReplicaSets of its namespace that its Overview already follows, one upstream for both; a StatefulSet's or a DaemonSet's are the ControllerRevisions of its namespace that its label selector picks, as kubectl lists them, held only while the part is asked for.
  A revision is an object the workload controls by its controller owner reference, as kubectl's `controlledHistories` finds them, newest first (`twigo_describe::revisions`).
  Its template is the one a rollback writes, a ReplicaSet's without `pod-template-hash` and a ControllerRevision's `data.spec.template` without `$patch`, kept as raw JSON so that no field newer than Twigo's types is lost.
  The one the workload runs is one whose template is its own, a null field counting as a missing one, as a ControllerRevision written before Kubernetes 1.34 holds `creationTimestamp: null`: a Deployment's oldest such ReplicaSet, that label aside, as its controller finds its new one; a StatefulSet's `status.updateRevision` where it is such a revision, else the newest, since that status lags the template until the controller syncs; a DaemonSet's newest; and none where no revision's template is its own, until the controller makes one, so a rollback from there offers no undo.
  A list the cluster refuses is the part's `problem`, and `revisions_get` reads the same history once with the UI's clients, for Roll Back… from a list's row.
  `revisions_compare` reads two revisions once, each refused as `action.revision-gone` unless the workload controls it, and answers their templates as a rollback would write them, a null field dropped as the equality above drops it, so that the diff editor shows no line that is no change.
  The Deployment's Overview draws its pods by the ReplicaSet that runs them (4.3) and lists no revision, which History lists; an agent's `describe` lists them (6.6).
- **What changed.**
  A Deployment's Overview opens with it, and a StatefulSet's and a DaemonSet's has it after the triage set (4.3), from what the page already holds: the object's managedFields, which stay in Rust and are parsed with the object on each change, so that no request of its own reads them, and, for a Deployment, its ReplicaSets' templates.
  A write is one entry of managedFields: one for each manager and operation, whose time is when that manager last changed a field it owns, so that an earlier write of the same manager is gone, and past ten update managers the oldest merge into `ancient-changes` ([`fieldmanager.go`](https://github.com/kubernetes/apimachinery/blob/v0.37.3/pkg/util/managedfields/internal/fieldmanager.go#L32-L35), [`capmanagers.go`](https://github.com/kubernetes/apimachinery/blob/v0.37.3/pkg/util/managedfields/internal/capmanagers.go#L36-L44)).
  `twigo_kinds::managed::Write` is the one model of a write, which the home's What changed reads from a list too (3.3): manager, time and whether it owns a field of `spec.template`, none for an entry of the status subresource.
  A Deployment says its newest revision, when it was made, and the fields of the template that differ from the revision before it, as paths with the items of a list by their name, or for an item of a list the API server keys by other fields and with no name by the values of those, as `ports[8080/TCP]`, and where the names repeat every item by those values, as `volumeMounts[/etc/a.conf]` for two mounts of one volume, where none repeats, any other list whole, and so a list the API server holds atomic.
  An item is looked up in a manager's fields by the key the API server gives it, which is its name for containers, variables and volumes, but a container port's number and protocol, a mount's path, a device's path, a host alias's address and a spread constraint's topology key and `whenUnsatisfiable` ([`types.go`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L3172-L3175), [`:4519`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L4519-L4521), [`:4583`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L4583-L4586)).
  A list it holds atomic is owned whole, at the list's own path, whatever names its items carry, as a pod's `sysctls`, its `dnsConfig.options` and a probe's `httpHeaders` are ([`tofieldset.go`](https://github.com/kubernetes-sigs/structured-merge-diff/blob/v6.4.2/typed/tofieldset.go#L137-L140)), so a change to one item says the list.
  A map it holds atomic, as a pod's `nodeSelector` ([`types.go`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L4437-L4438)), is owned whole as well, and so are the structs it holds atomic, as a variable's `secretKeyRef`, a label selector and an item of a keyed list whose items are atomic, as an eviction responder ([`tofieldset.go`](https://github.com/kubernetes-sigs/structured-merge-diff/blob/v6.4.2/typed/tofieldset.go#L178-L181)), so the manager that owns one wrote each key that changed in it; a map or struct written empty, as a container's `resources: {}`, is no such field, and what another manager wrote in it is that manager's.
  A revision was made when its ReplicaSet was, whatever later writes moved a manager's time, except after a rollback: the controller finds the old ReplicaSet by its template and only renumbers it, so its creation is old, and `deployment.kubernetes.io/revision-history` names the numbers it had ([`deployment_util.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/deployment/util/deployment_util.go#L264-L287)).
  Such a revision takes the time of the manager that wrote the fields that changed, whom the next sentence names, and has none where no manager is known to have; the same time stands in the Rollout's summary and beside the header's revision.
  It says who wrote them: the newest manager that is no status write and owns one of those fields, and `not known` where none does or the entry is `ancient-changes`.
  A StatefulSet and a DaemonSet have no such pair of revisions here, and a Deployment whose ReplicaSets are refused or name no revision has none, so they say who last wrote their template, up to three managers and when each did, where an entry owns a field of it.
  A Deployment's page also follows, as a need of its describer that only a reader of the pods has (`pod_needs`), the events of its namespace with `reason=BackOff`, since the kubelet reports a back-off on the pod and its Deployment's own events never carry one ([`event.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/events/event.go#L27)); `events.k8s.io/v1` selects by `reason` ([`conversion.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/apis/events/v1/conversion.go#L63-L72)).
  The hub shares that upstream between the pages of one namespace, and the page holds it only while its Overview is asked.
  It costs one list and one watch for each namespace with such a page open, whose size follows that namespace's BackOff events (not measured); the API server serves events with no watch cache by default ([`default_storage_factory_builder.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubeapiserver/default_storage_factory_builder.go#L55-L62)), so each is read from etcd, and keeps them an hour ([`options.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controlplane/apiserver/options/options.go#L129)).
  The page counts the events about the pods of its ReplicaSets, by the pod's uid, whatever their Status says now, since a pod that runs again keeps the events of its crashes: the pods that fail or wait from the index of 3.4, the others from the rows the page holds; where none is left it says how often the pods that fail or wait restarted, where the events are refused it says so with the refusal's words and the same restarts, and nothing before the events are listed, where no pod of its ReplicaSets is known, where the events are refused and no pod fails or waits, or where none is left and none of the pods that fail or wait has restarted.
  An agent's `describe` reads no such list, since it has no pods to count the events against, and draws no BackOff line.
- **Metrics** (metrics-server).
  - `metrics.k8s.io` cannot be watched, and its lists carry no `resourceVersion`, uid or ETag, so a poller of its own, `twigo_cache::metrics`, reads it beside the hub, as plain JSON through the UI's client with gzip asked for: the Table has no namespace, containers or time.
  - What a context serves comes from the discovery its cluster last confirmed, in three states.
    Absent: no CPU and Memory columns, and no request to the group.
    Served: `pods`, `nodes`, each or both, at `v1` before `v1beta1`, as kubectl picks.
    Stale: the APIService exists and its version lists no resources, as while metrics-server is down.
    Served and stale give pod and node lists the columns whatever the poller has answered, so the columns never depend on a response.
    They come together with the list's own, in the batch that brings them: a list that has not listed yet has an empty list of columns and no state, so its header never shows CPU and Memory alone.
    The core follows each context's discovery with one follower, shared by every `resources_watch`, every list of pods or nodes and every open pod or node of the context, so the fact costs no second fetch.
    It runs while at least one of them holds it, and stops with the last: its CRD and APIService watches and its fetches end with it, as a background space's other subscriptions do (3.2), so a context nobody follows costs nothing.
    A context that leaves the sources while something holds its follower keeps the one follower and the one poller context when it returns, so the in-flight limit below holds across it.
    The registry keeps what the follower last confirmed of the Metrics API, per context and the context's fingerprint (6.2), after it stops: a follower started again begins from it, so a list opened again has its columns in the batch that brings its own, and corrects it with its first answer if the cluster changed meanwhile; a kept state is used only under the fingerprint it was kept for.
    The webview subscribes a list only once its space's resources came (3.4), so a list finds the fact at its first batch; a list opened before any discovery answered gets the columns in the batch after the answer.
    Every change of the fact reaches lists and objects, a stale API that is uninstalled and an absent one that is installed but never ready included: the columns come and go, and an open usage hears `absent`.
  - A scope, a namespace or the cluster, is listed every 15 s, the metrics-server manifest's and the chart's resolution, while a reader wants it, the first time at once; with the last reader gone it is not listed again, with no linger.
    Two readers of a scope share one request.
    A pod open alone asks for its namespace with a field selector on its name, and asks nothing when a list reads its namespace.
  - A list reads metrics only while its webview says so with its window (4.4), and it wants nothing once a batch has gone unacknowledged for 15 s, as a hidden window leaves it.
    It wants the namespaces of the rows in its window, and where it is grouped by Workload those of the workloads there, the closed ones too, whose CPU and Memory are the sums over their pods with a sample, one request each, and at most 4 of a context's requests are under way at once, since the UI's request budget is 28 streams (3.2) and one list over many namespaces would take them all.
    On kind 1.37 with 5,111 pods in 19 namespaces, the lists of the namespaces with the most pods, sent four at a time as the poller sends them, were measured against the cluster's list, gzipped as the poller asks, in three runs of `cargo run --release -p twigo-cache --example metrics_cost 41` on 2026-11-14, on a quiet Mac (a load average of 4 to 9).
    The 10 namespaces took 9.6–10.8 ms and 72,780–75,761 bytes, the 11 took 9.9–10.8 ms and 83,436–86,416, the 16 took 9.1–9.7 ms and 88,721–91,791, the 19 took 10.3–11.9 ms and 90,508–93,521, and the cluster's list took 17.5–18.0 ms and 74,480–77,056.
    The bytes of the namespaces' lists pass the cluster's at the 11th, since the ten largest hold nearly all the pods and each request adds its own.
    The time of one row differed between the runs by up to 1.2 times (the 19 namespaces: 10.3, 10.9 and 11.9 ms), and the namespaces' lists never took as long as the cluster's.
  - Sorted by CPU or Memory, a list reads every namespace of the list, not the window's: the one exception to "only the window", since rows without a sample would otherwise sort wherever the window left them and the order would move as it does.
    A list of all namespaces sorted so asks for the cluster in one request as well and its namespaces as the fallback: the cluster covers the namespaces' and the pods' readers only while it answers, so when it is forbidden or unavailable they are listed themselves and say their own state.
    A list of chosen namespaces never asks for the cluster, nor does a list of all namespaces that the hub resolved to the namespaces the person may list (3.2): a person who may not list the pods cluster-wide is taken to be refused their metrics there too, so the request would only repeat every 15 s to be refused.
  - A list's first batch has what the poller already holds.
    A list that joins a scope another reads, as a new subscription does while the old one is still open (4.4), has the scope's samples and state in its first batch, with no request.
    A list sorted by CPU or Memory whose first window says it reads metrics holds the first batch that shows its rows until each of its scopes has answered or failed once, so that its first order is the true one, and for 2 s at most, a bound of its own beside the poll's interval.
    One cluster's list is far inside it (above), but a list of chosen namespaces, or of all namespaces when the cluster's request is refused, needs every namespace's answer, four at a time, so a slow server reaches it as well as one that does not answer: on the fake with every request taking 250 ms, an assumed latency of a remote cluster and not a measured one, 40 namespaces answered by 2.75 s, and the batch left at 2 s with a value for 28 of its 40 rows (`a_list_of_many_namespaces_whose_answers_are_slow_reaches_the_bound_and_the_order_settles`, paused time, 2026-11-13).
    When the bound passes the batch goes out as it is, the rows that have an answer with their values and the others with none, and the order settles as the answers come.
    A list not sorted by a metric never waits for the poller, nor does one sorted by a metric while its window says it does not read metrics.
    Every view change that leaves a list sorted by CPU or Memory holds its batch again, a sort changed to one as much as a text, a count or a group changed under one, since the change may bring back the rows of a namespace no longer polled, and the order is not the true one before the scopes of the whole list have answered.
    The rows on screen and their changes wait with the batch, and the hold ends as soon as the scopes it waits for have answered or failed, at 2 s at most; a change whose scopes have answered already is not held at all.
  - An answer is parsed item by item as it is read, never into a list of items first, into nanocores and bytes per container, and samples are compared by value, ignoring the order of containers and the request's time, so a reader hears only the keys whose values changed, appeared or went.
    A pod or node that the scope's previous answer has too keeps that answer's name (`Arc<str>`), so a pod's or node's name is allocated only for a key that is new, and a sample is always built anew with the time of its own answer.
    The parse and `land` still allocate on every poll, whether the keys are new or not: for each pod, the `Vec` serde builds for its containers (freed at once), its `Arc<Sample>`, its list of containers and a `Box<str>` for each container's name; for each namespace, its name as an `Arc<str>` and its table, sized from the previous answer's; and, in `land`, two `Box<str>` for each key it tells, for each reader that hears it.
    A sample is not kept where its values repeat: a pod's CPU in nanocores moves at every scrape, for kwok's pods 5,028 to 5,031 of 5,031 told as changed at every poll (`metrics_memory`, three runs, kind 1.37, 2026-11-26), and for the real containers of kind's node all 10 pods of `kube-system` read another CPU and memory in two answers 16 s apart (metrics-server v0.9.1, the same day), and a kept sample would hold the time of the scrape that first read its values, which `taken_since` holds against a pod made again under the name.
    A pod's value is the sum over its containers, as kubectl sums them, joined to its row by namespace and name in Rust, and dropped with the row and with its uid.
    A row that enters the filters, as a pod does that turns CrashLoopBackOff under a text filter, takes the sample the poller already holds, since the poller tells only what changes, unless the sample was taken before the row was created: the API carries no uid, so that one is of another pod by the name.
    An open pod or node drops its sample with its uid as well.
    The poller holds 5,031 pods in 0.90 to 0.91 MiB (`cargo run --release -p twigo-cache --example metrics_memory`, three runs, kind 1.37, 2026-11-26).
  - Absence is no data and never zero: pending and finished pods, pods too young for two scrapes and unscraped nodes are missing from the answer, a missing key has no sample, and a real zero is `0`.
  - A scope that fails is a state of its readers, `unavailable` for a 503 whose body is plain text and no Status, a 404 or a failed connection, and `forbidden` for a 403, never an error on screen; it holds no value until it answers again, and is asked again one interval after the failure, as after an answer, with no fast retries, since metrics are not worth more requests to a server that refuses than to one that answers.
    After a `401` or a failed credential plugin it is asked again as the hub's upstreams ask (3.2), with only the credential the context keeps, as the plugin gives another and every 30–60 s.
    While one stands refused, the tries of every other scope of the context's pods, or of its nodes, carry only that one too, since each of a list's namespaces would else run the plugin in its turn.
    It stands so until the server answers it, or the cluster-wide list it falls under, or any other once no reader wants it, or until a list asks, and goes with the context's last reader of usage.
    A try that has the plugin run goes on to its answer though the list has scrolled on, or is hidden, and the other scopes' tries wait for its end, so the server says once what it makes of the next credential.
    A list asks once, as it first wants usage: one opened anew does, and one that scrolls on or is sorted by it, or whose rows go and come back, does not, nor does an open pod or node, since the details read one for each row they rest on.
  - A reader is told a state from the scopes that have answered or failed once, and, for one still waiting for its first answer, from the failure its last request ended in, which the poller remembers.
    It keeps, per context, resource and scope (a namespace of pods, the nodes), that last failure, `forbidden` or `unavailable`, after the scope's readers leave, since Kubernetes refuses metrics per namespace and nodes apart from pods; a scope that answered, or was never asked, has none.
    A pod open alone asks for its own name, and its failure is kept for its namespace, since RBAC tells names apart only through `resourceNames`, which it matches against the name that the API server gives a `list` selecting `metadata.name` ([`NewRequestInfo`](https://github.com/kubernetes/kubernetes/blob/v1.37.1/staging/src/k8s.io/apiserver/pkg/endpoints/request/requestinfo.go#L245-L251), [`RuleAllows`](https://github.com/kubernetes/kubernetes/blob/v1.37.1/plugin/pkg/auth/authorizer/rbac/rbac.go#L201)): a person limited that way sees a namespace's refusal for one request on a pod they may read, where everyone else sees it on the right pod at once.
    It is forgotten when a request of the scope answers, the cluster's answer covering the namespaces' scopes, when the context's clients are rebuilt, and when what the context serves of the Metrics API changes, as metrics-server removed and installed again does.
    It holds one entry for each scope that failed and has not answered since: a table of 5,000 refused namespaces with names of 10 characters took 516,952 bytes of allocations and one of 100 took 8,304, in a throwaway unit test with a counting allocator, a debug build, 2026-11-14.
    It also holds a slot for each context of the session, kept after its last reader leaves: the `Arc<Mutex<Refusals>>` (112 bytes, 80 of them `Refusals`), the 56 bytes of the `Context` that the slot's `Weak` keeps allocated, the context's name and its place in the poller's table, and the 64 bytes that a mutex allocates at its first lock on macOS, 313 bytes in 4 blocks for each of 300 contexts named with 10 characters and 293 bytes for each of 100.
    The slot keeps the follower's `watch` channel alive once the follower is gone, 933 bytes in 9 blocks, which a channel measured alone put at 440 bytes for its block and 512 for the eight 64-byte mutexes of its notifiers that its sender's drop allocated on macOS, so a context none failed in held 1.25 KB in 13 blocks and one refused once 1.5 KB in 15, the failure's entry adding 243 bytes in 2 blocks.
    The failure keeps the channel of the clients it came over alive too: 928 bytes in 9 blocks for a channel of its type alone with its sender dropped, not measured inside the slot.
    The figures are the growth of the heap, from `dhat` in a throwaway unit test, over a run without the contexts, with 100 and 300 of them, followers alive and then dropped, twice each, a debug build, macOS 27.2, Rust 1.99.1, 2026-11-14; Linux was not measured.
    A list that has said a state keeps it while its scopes are asked anew, as when its tab returns, so in a context that refuses metrics the header's mark does not go and come back.
    The first batch of a list that shows rows says what the poller remembers of the scopes of its window, so the mark is there with the first rows and the first answers correct it, and nothing where it remembers nothing, but for a stale API, which says `unavailable` with the columns, since discovery knows it without a request.
    An open pod or node of a context that serves the resource is sent a usage with the batch that carries its Overview once the context's discovery is known, or in the next one when the part is asked for later, so that what it draws, a node's Usage section and a pod's vitals cells and its containers' lines, is known before any request answers.
    An object opened before that, as when an editor is restored at a start and its `GET` beats the follower's first fetch, gets its usage in a later batch, which the usual order of events, resources first, makes rare; a list opened before any discovery answered gets its columns in the batch after the answer in the same way.
    Where its scope has answered already, as when a list reads its namespace, that usage has the figures.
    Where it has not but the scope's last request failed, the usage says that state, `waiting` false, and the request is made all the same: the answer replaces it with the figures if the refusal has ended.
    Where it has not and nothing is remembered, the usage says `waiting`: `ready`, every figure null, and for a pod `containers` naming those that run by its own status, in the order a sample lists them and with their requests and limits.
    A container runs when its `state.running` is set in `initContainerStatuses`, `containerStatuses` or `ephemeralContainerStatuses`, the restartable init containers among them, and the kubelet sets it exactly for a container the runtime says is running ([`toKubeContainerState`](https://github.com/kubernetes/kubernetes/blob/v1.37.1/pkg/kubelet/kuberuntime/helpers.go#L72-L77), [`convertToAPIContainerStatuses`](https://github.com/kubernetes/kubernetes/blob/v1.37.1/pkg/kubelet/kubelet_pods.go#L2381-L2382)).
    The kubelet's resource metrics, which metrics-server scrapes, list only those on containerd, whose kubelet takes the CRI stats provider: `ListPodCPUAndMemoryStats` takes the stats of a container only if it is in the map that `getPodAndContainerMaps` builds ([L388-L391](https://github.com/kubernetes/kubernetes/blob/v1.37.1/pkg/kubelet/stats/cri_stats_provider.go#L388-L391), [L431-L456](https://github.com/kubernetes/kubernetes/blob/v1.37.1/pkg/kubelet/stats/cri_stats_provider.go#L431-L456); on the sandbox path [`addCRIPodContainerCPUAndMemoryStats`](https://github.com/kubernetes/kubernetes/blob/v1.37.1/pkg/kubelet/stats/cri_stats_provider_linux.go#L62-L78)), and `removeTerminatedContainers` keeps only the containers in `CONTAINER_RUNNING` ([L1078-L1103](https://github.com/kubernetes/kubernetes/blob/v1.37.1/pkg/kubelet/stats/cri_stats_provider.go#L1078-L1103)); `/metrics/resource` reads them through `GetCPUAndMemoryStats` ([`resource_metrics.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.1/pkg/kubelet/metrics/collectors/resource_metrics.go#L168), [`summary.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.1/pkg/kubelet/server/stats/summary.go#L135-L148)).
    On CRI-O the kubelet takes cadvisor's provider by default, since `UsingLegacyCadvisorStats` is true for a runtime endpoint ending in `run/crio/crio.sock` unless `PodAndContainerStatsFromCRI` is on ([`util.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.1/pkg/kubelet/cadvisor/util.go#L76-L84)), a gate that is Beta and off by default at v1.37.1 ([`kube_features.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.1/pkg/features/kube_features.go#L1940-L1943)), and the kubelet then uses cadvisor's ([`kubelet.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.1/pkg/kubelet/kubelet.go#L873-L874)).
    That provider filters on use, not on the runtime's state: `ListPodCPUAndMemoryStats` keeps a container's cgroup unless cadvisor reads it as terminated, with zero instantaneous CPU, zero RSS and no network traffic, and, among the cgroups of one container name, only the newest with both CPU and RSS non-zero ([`filterTerminatedContainerInfoAndAssembleByPodCgroupKey`](https://github.com/kubernetes/kubernetes/blob/v1.37.1/pkg/kubelet/stats/cadvisor_stats_provider.go#L437-L482), [`isContainerTerminated`](https://github.com/kubernetes/kubernetes/blob/v1.37.1/pkg/kubelet/stats/cadvisor_stats_provider.go#L538-L560)).
    So the usage's rule, the containers that run by the pod's own status, follows the runtime's state on containerd and, on CRI-O, only as far as use shows it, which was not run there.
    metrics-server v0.9.1 lists each container of the last scrape that has an earlier point, but leaves a pod out when one of its containers has none ([`GetMetrics`](https://github.com/kubernetes-sigs/metrics-server/blob/v0.9.1/pkg/storage/pod.go#L48-L100), [L66-L71](https://github.com/kubernetes-sigs/metrics-server/blob/v0.9.1/pkg/storage/pod.go#L66-L71)), and a pod with a container of zero CPU or memory ([`checkContainerMetrics`](https://github.com/kubernetes-sigs/metrics-server/blob/v0.9.1/pkg/scraper/client/resource/decode.go#L190-L204)): that pod has no sample, and its vitals cells and its containers' lines say no data yet.
    A container that started less than 10 s before the scrape ([`freshContainerMinMetricsResolution`](https://github.com/kubernetes-sigs/metrics-server/blob/v0.9.1/pkg/storage/pod.go#L31)) has an earlier point only if the scrape before listed it, but one that started between 10 s and one resolution before it, 15 s in the manifest, is given one at its start time ([`Store`](https://github.com/kubernetes-sigs/metrics-server/blob/v0.9.1/pkg/storage/pod.go#L121-L125)), so its pod is listed.
    A container whose start time or cumulative CPU went back is skipped while its pod is listed ([L72-L76](https://github.com/kubernetes-sigs/metrics-server/blob/v0.9.1/pkg/storage/pod.go#L72-L76)), so a pod's containers may be fewer than the running ones.
    On kind 1.37 with metrics-server v0.9.1, a pod with a finished init container, a running restartable one, a running container and a crash-looping one was listed with the two running ones, in four reads of `/apis/metrics.k8s.io/v1beta1/namespaces/default/pods/<name>` over 30 s (2026-11-14).
    A stale API says `unavailable`, not waiting, at once, since discovery knows it without a request, and the failure of its request then says the same.
    The answer replaces the usage: the figures, `used` null for an object an answer lacks, or the failure's state, each with `waiting` false, so the drawer never reads "no data yet" before an answer that has not come, and a refusal is said as soon as it is known.
    An object that has had an answer keeps its figures while the request that serves it is replaced, as when a list starts or stops reading its namespace, a cluster-wide request that served it fails, or the part is hidden and shown, until the new request answers, and a failure it answers takes them away: `waiting` is said while an object has had no answer: a pod replaced under its name has had none, and nor has one whose context stopped serving the resource and serves it again, since `absent` withdrew its figures and those from before are not shown.
    The hold of a list sorted by a metric is unchanged: it waits for the answers, not for a state.
  - An open pod or node reads the same sample: its usage is a part of its batch with its own dirty flag, so a changed sample does not describe the Overview again (4.3).
    Once the context stops serving the resource while the part is shown, the batch says `absent` in a usage with no figures, once, so the webview draws none; a list is never told, since its columns go with the API.
- **Discovery and OpenAPI.**
  - Aggregated discovery, GA since 1.30: one request each to `/api` and `/apis`, with client-go's `Accept`, the aggregated form first and plain JSON after it ([`acceptDiscoveryFormats`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/client-go/discovery/discovery_client.go#L68)).
    kube's `run_aggregated()` is not used: it sends no `If-None-Match`, and it reads a legacy `APIGroupList` as an empty list, since its `items` default ([`v2.rs`](https://github.com/kube-rs/kube/blob/5.0.0/kube-core/src/discovery/v2.rs#L20-L28)).
  - There is no fallback to legacy discovery, since every supported release serves the aggregated form.
    An answer of another type, as from a proxy that drops the `Accept` header, fails and says that the server did not answer aggregated discovery.
  - Discovery answers with the resources that have the `list` verb, each at its group's most preferred version that serves it, as client-go's [`ServerPreferredResourcesWithContext`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/client-go/discovery/discovery_client.go#L976-L1044) picks them.
    Those that cannot be watched, as ComponentStatus, are listed again (3.2).
    A version that an aggregated server left stale comes after the others, where client-go drops it ([`convertAPIGroup`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/client-go/discovery/aggregated_discovery.go#L80-L82)), so its kinds stay and their lists say why they fail.
  - A disk cache in the app's cache directory holds each cluster's discovery with its ETags (`If-None-Match` → 304), so a start revalidates it rather than downloads it.
    A cluster is named by its URL, its `tls-server-name` and the CAs its clients trust it with, so one recreated at the same address with a CA of its own gets a file of its own.
    One recreated with the same CA shares the name, and only the server's ETags tell the two apart.
  - `resources_watch` follows the active space's discovery in `twigo-cache`, through the CRD and APIService metadata upstreams.
    It answers at once and sends the resources over its channel, since discovery may wait on the network or a sign-in, and the webview asks for the next space's watch only once the last one answered.
    The follower is the context's own, shared by every watch, list, object and apply preview that reads it, and lives while any of them holds it: a watch starts from what it knows, `Ready` with no `Pending` before it once resources are known, and sends each change.
    An apply preview whose kind the follower does not serve, or whose follower answers `Failed`, fetches discovery itself once and answers from that: the follower fetches only after a CRD's change settles, or each minute for one who may not list CRDs, and a failure stays its answer until the next fetch has ended.
    Once nothing holds it, or once it ended on a panic (2.1), following the space again starts a new follower, which fetches discovery and holds the CRD and APIService upstreams anew.
    The API server updates its discovery from such a change in a controller of its own, which may not be done when the change reaches Twigo: apiextensions' discovery controller waits for the CRD's `Established` condition through an informer of its own ([`sync`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiextensions-apiserver/pkg/apiserver/customresource_discovery_controller.go#L105)).
    So discovery is fetched once the changes have been quiet for 0.5 s, or 2 s after the first of them if they keep coming, and again 2 s and 10 s after the last of them.
    A new follower whose upstreams another one left listed fetches at those times too, since the changes they told may still lag.
    On kind 1.37 a CRD came with the first of these, 0.52 to 0.54 s after its creation, in four runs of `a_crd_created_while_followed_comes_without_a_restart` (2026-11-02).
  - Users who may not list CRDs or may not list APIServices poll discovery with its ETags every minute, the interval at which kube-aggregator refreshes an aggregated server's discovery ([`discoveryRefreshInterval`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/kube-aggregator/pkg/apiserver/handler_discovery.go#L58)).
    An aggregated server whose resources change while its APIService does not is seen with the next change, or once the space is followed again after nobody followed it.
  - A follower first sends the name of the cluster its context reaches, as soon as its clients are built from the kubeconfig and before it asks for discovery, and again whenever an edit moves the context to another cluster, its clients are had after they could not be or come anew after a failure, or its plugin gave another credential after the cluster rejected one: what failed before is then said no more.
    An edit drops a discovery request under way, which may wait on the old cluster's timeout or sign-in, and so do clients that replace its own.
    A space keeps its last resources in the side bar while that name is the same, so a switch shows it at once, and shows a placeholder until the new cluster answers when the name changed.
  - A failed fetch keeps the resources the server last answered to the follower, and is tried again after 5 s, the hub's longest backoff.
    A copy from the disk cache counts only once the server has confirmed it, since only the server's ETags tell apart clusters at the same address with the same trust, as behind a load balancer; clients that cannot be built fail it rather than show another cluster's resources.
  - A fetch whose credential failed is tried again as an upstream that the cluster refused (3.2): with only the credential the context keeps, as its plugin gives one and every 30–60 s.
    Until the plugin gives another or the server answers, a try that fails says again why the first did.
  - A change of the context's fingerprint, and a watch that follows the space anew, end the wait after any failure.
    The follower then holds its CRD and APIService upstreams anew, which ends the wait of those that failed too (3.2), and fetches with whichever credential the context gets; the fetches due after a change stay, since the server's discovery may still lag it, and a change that the new upstreams list but the old ones had not told yet gets its own.
    The fingerprint is taken once the catalog's sources have been read, so their first read at a start is no change, and it leaves out the oidc tokens that Twigo and kubelogin write back (6.2) and other contexts' entries, so neither sets off a fetch.
    The frontend follows the active space again whenever a credential comes after none or after a failed run, so that a plugin the person has just trusted is not waited for: a context whose plugin is not trusted has no clients, and the follower asks for them again only every 5 s.
    A run that a rejected credential sets off by itself does not count: against a server that keeps refusing fresh credentials, every view asking again would run the plugin again, forever.
  - OpenAPI v3 documents are fetched on the first edit of a group/version, through the context's `api` client, so the gate sees them.
    `GET /openapi/v3` lists each group/version with a `serverRelativeURL` whose `?hash=` is the upper-case hex SHA-512 of the JSON the server serves for it ([`computeETag`](https://github.com/kubernetes/kube-openapi/blob/d427ff9ee9ad05f5da435abbb7c5929cb713ac56/pkg/handler3/handler.go#L121-L126)), the aggregated servers' documents included.
    A document is cached on disk for good under that URL, and used only while its bytes still hash to it, so a cached copy cannot be stale or another cluster's, and a server that answers something else under a hash writes nothing.
    The module docs of `twigo_kube::openapi` give the source of each step.
    The index is asked for on every load and never cached, since a CRD's change gives its group a new hash.
  - Rust keeps a document's `components.schemas`, parsed by `twigo_apply::openapi::Document`, only for the call that needs them.
    `schema_get` answers the JSON Schema (draft-07) of a kind, with the definitions it reaches under `definitions`, and the apply engine reads from the same schemas how the server merges each field (6.5).
    A first load of `api/v1` (1,604,476 bytes) took a fresh process from 11,456–11,504 KiB resident to 19,024–19,312 KiB, and one of `apis/apps/v1` (719,385 bytes) from 11,472–11,536 KiB to 16,112–16,224 KiB.
    The allocator kept it after the document was dropped, and ten more loads of `api/v1` added 1,792 to 1,968 KiB (`cargo run --release -p twigo-kube --example openapi_memory -- v1 Pod`, three runs each, release build, macOS, kind 1.37, 2026-11-08).
- **Never pre-fetched.**
  Counts for every kind, full lists of CRDs (they can be tens of MB), large ConfigMap values (rendered lazily), and metrics of namespaces with no row in view, but for a list sorted by CPU or Memory (above).

### 3.7 View states

Each upstream reports one of:

- `queued` (its watch waits for a stream slot, 3.2)
- `connecting`
- `syncing` (with a progress count)
- `ready`
- `relisting` (the cluster answers, and what it has is listed again)
- `stale` (no event or bookmark in time, the stream broke, a try of a list that has listed waits for its answer, or the credentials were rejected after a whole list; reconnecting)
- `forbidden` (verb and resource from the 403)
- `unauthorized` (the credentials were rejected before a whole list; a sign-in action is offered)
- `error` (an `IpcError`, with its code and its kind, plus a retry)

`connecting` and `stale` carry `cause`, the last failure that may pass, as an `IpcError`, so a list that waits can say why without turning into an `error` and back at each retry.

An upstream says `unauthorized` whatever it has listed, and who reads it decides what that means ([decision](decisions/cluster-line.md)).
What a person looks at keeps its rows, `stale` with the cause `server.unauthorized`: a list, its joined kinds, the home, an object's page and a release's.
What acts or answers for the person hears the refusal: an action's plan and run, an agent's reads, logs, port-forwards and debug containers.
The rows go once the context reaches another cluster or its clients cannot be had.

A refusal outranks `queued`: a `forbidden` part whose retry waits for a watch says `forbidden`.

Every view renders these states, and the cluster's card those that are its connection's (4.2).
A blank table is never an error state.

Every failure that reaches the window is an `IpcError` with a code, but for the few that stay in words (below): a view's `error`, a cause, a refused command, a session's end, a forward's `failure`, `reconnecting` and `failed`, a plugin's failure, the login shell's environment, a dry run the server refused, a kubeconfig file's failure, a context's `problem`, the problems of Twigo's own files (4.10) and an object's unavailable events.
What stays in words is the answers of an edit's preview (`stale` and `immutable`, the server's `409` and `422` refusals of the dry run), a stopped command's text, which tells the failures of its requests after Twigo's own sentence, the reason an unreadable policy file gives as the source of a mode, which sits beside the `policy.file-unreadable` that refuses a command (4.10), the runtime's words of a container with no shell, and the kubelet's `reason` for a container that ended or waits.
The code names the condition (`connect.refused`, `server.forbidden`), its kind is the webview's coarse word for it, and the API server's own `reason` and `causes` travel beside it as `server`, never as a code ([decision](decisions/error-codes.md)).
The core's retries, sign-ins and refusals branch on the `Class` that `twigo_kube::errors::classify` gives a failed request instead, told once where the failure is: `Gone` (a 410), `NotFound`, `Forbidden`, `Credential`, `Blocked` (the gate), `Transient` (a connection that failed or ran out of time, a 408, a 429 and the 5xx) and `Refused`; a context's clients that cannot be had carry theirs beside their error.

A list reads its upstreams as parts, one per namespace or one for the cluster (`Parts`, `ListBatch.parts`):

- A part's rows are in the list once it has listed and while it is not refused (not `forbidden` or `error`, nor `unauthorized` before its first list), whatever the other parts are.
  So a part that is `syncing`, `queued` before its first list, `connecting` or refused adds none, and one that has listed and waits for a watch, is `stale` or `relisting`, or whose credentials are rejected, which it says as `stale`, keeps its rows.
- `status` is the state of the rows shown: the least ready of the parts shown, one that waits for a watch after its whole list counting as `stale`.
  While no part shows, it is the least ready of the parts still on their way, one whose first list broke off counting as `connecting`, and once none is, the worst refusal.
  So `ready`, `relisting` and `stale` say that some part's rows are shown, and a refusal that no part is on its way.
- `parts` has `count`, the parts the list reads, `unready`, each part that is not `ready` with its own state and whether its rows are shown (`shown`), and `omitted`, for all namespaces settled on parts per namespace, the namespaces of the cluster that those parts leave out because the person may not list the kind there (3.2), and 0 for any other list, the cluster part included.
  It goes in the first batch and whenever it changes, and a change of `parts` alone is a batch.
- While the hub settles what all namespaces read, or whether a selection of namespaces has an upstream for each or one cluster-wide (3.2), the list has no part: it says what the hub waits on, `connecting`, or for all namespaces the clients' error while they fail, with `count` 1 and nothing unready, and the parts come when it has.
- A cluster-wide upstream that serves a narrower selection without being held is the part `Cluster`.
- A part that starts or stops showing sends every row of the parts shown again (3.4).

What needs the rows of every part reads the least ready state of all of them: an object's page as a person sees it, `stale` over rejected credentials, and what acts, as a drain, as the upstreams say it.

### 3.8 Performance budgets and the benchmark

These are targets on a kwok cluster, which simulates nodes and pods without kubelets, at 5,000, 20,000 and 50,000 pods with churn.
The harness measures all three columns.
Those of 20,000 and 50,000 pods were set on 2026-12-09 from five runs at each size, each a round number with room above the largest value read ([bench](bench.md#the-targets)); the column of 50,000 pods that stood here before was never measured.

| Metric                                                   | Target (5k pods)     | Target (20k pods)    | Target (50k pods)     |
| -------------------------------------------------------- | -------------------- | -------------------- | --------------------- |
| Pod list first paint after the space connects (LAN)      | < 1 s                | < 1.5 s              | < 3.5 s               |
| Change → painted cell, p95                               | < 150 ms             | < 150 ms             | < 150 ms              |
| Scroll and sort                                          | 60 fps, sort < 50 ms | 60 fps, sort < 70 ms | 60 fps, sort < 150 ms |
| Core footprint with the pod list open                    | < 70 MB              | < 140 MB             | < 270 MB              |
| Webview memory with the pod list open                    | < 300 MB             | < 300 MB             | < 300 MB              |
| Idle CPU (100 changes/s background churn, window hidden) | < 2 %                | < 2 %                | < 2 %                 |

The memory numbers count WebKit's `com.apple.WebKit.*` processes, all but the GPU process.
Any page that repaints, a blank one with one changing number included, holds about 260 MB there, WebKit's pool of IOSurfaces, so counting it would measure WebKit rather than Twigo; the report shows it on a row of its own ([bench](bench.md#where-the-webviews-memory-goes)).
They are children of launchd, not of the app, so measuring per process under-reports a Tauri app by about half.

`bench/harness.sh` measures them on macOS, at 5,000 pods unless `--pods` names 20,000 or 50,000 ([bench](bench.md)).
It builds the app's bench mode in release, runs a churn generator at 100 changes/s against kwok, launches the app on the cluster's kubeconfig, whose webview driver opens the space of its one context, then opens, scrolls, sorts and watches the pod list, and prints one row per metric with its value, target, status and what it measured:

- **First paint** runs from opening the list to its first rows painted; the space's discovery starts as the space opens, before the list, so only what remains of it counts.
- **Change → painted cell** joins the churn generator's log of changes, by pod and restart count, with the webview's paints of the new count, through Unix ms on both sides, from the patch sent.
- **Scroll** is the mean fps of `requestAnimationFrame` over 5 s of scrolling at 4,000 px/s, and **sort** the p95 from a header click to the resorted rows painted, over eight sorts.
- **Core footprint** is the app process's physical footprint with the list open under churn.
  Its resident size is shown beside it and never judged: it adds clean pages of the binary, the frameworks and mapped files, which macOS takes back when it wants, so it swings between runs ([bench](bench.md#why-the-targets-moved)).
- **Webview memory** is the resident size of the WebKit processes the app is responsible for, the process macOS records as having asked for them, but the GPU process; the harness starts the app responsible for itself, since one started from a terminal shares the terminal's.
  Their physical footprint and the GPU process are shown apart and never judged: footprint leaves out pages WebKit reused and counts graphics that resident size does not, so it swings between runs ([bench](bench.md#on-the-rust-path)).
- **Idle CPU** is the CPU time of the app and those WebKit processes over 30 s with the window hidden, as a share of one core.
- **Visible CPU** is the same over 20 s with the window on screen, while the driver sleeps; it is shown and never judged, since it swings too much to tell a regression from noise ([bench](bench.md#the-visible-window)).
- **M2's sessions**, a shell in a pod, a port-forward and a terminal, add rows that are shown and never judged: core footprint, webview memory and CPU with the window on screen and hidden, sampled once the terminal's watch has stopped; the core's CPU while the terminal's `kubectl get pods -A -w` runs through the policy proxy and straight to the cluster, the difference being the proxy's; and the gate's share of the core's CPU, an estimate ([bench](bench.md#the-sessions)).

The report judges the six metrics above and fails the run on a missed target; the core's resident size, the webview's footprint, the GPU process, Visible CPU and the rows of the sessions are shown beside them and never judged.
CI does not run the harness yet: it needs an unlocked GUI session, since WebKit paints nothing behind a locked screen, and Linux needs the sampler's WebKitGTK branch.

Of the cases that broke other clients, two are replayed by tests outside the bench: an API-server restart during a watch (`crates/twigo-cache/tests/restart_live.rs`) and 25 contexts whose exec plugins never answer, of which only the opened space's runs (`twenty_five_plugins_that_never_answer_run_only_for_the_space_opened` in `crates/twigo-core/src/tests.rs`).
A list of every namespace on 30k pods is what the harness's runs at 20,000 and 50,000 pods measure.
The bench is to replay the other two, one of which loopback cannot show; neither is built yet:

- a ConfigMap with 2,000 keys;
- packet loss on the api connection and a watch connection, for head-of-line blocking ([HTTP/2 spike](spikes/http2.md)).

## 4. Workbench and UI model

### 4.1 Parts

```
┌ ●●● ▯ ⌕ Go to   ⌘P ┬ ⌂ │ ≣ Deployments │ 31 ⌕ ⫶ ─────────────────────────────── ┐
│ Clusters         + │                              ┌ api ──────────────────── ✕ ┐│
│ ▎■ prod-eu       3 │ Name         Ready  Up-to-d… │ details beside the list;   ││
│ ▎  Production      │ api          3/3    3        │ arrows move it along,      ││
│ ▎  payments ▾      │ billing      2/2    2        │ Esc closes it              ││
│ ▎  ━━ ━━━━━━━━━━━━ │ …                            │                            ││
│  ■ staging 🔒      │                              │                            ││
│  ⌂ Home            ├ Terminal 1 │ api logs ───────┴──────────────────── ▴ ✕ ────┤
│  ⇄ Port forwards   │                                                            │
│ Workloads  2 empty │                                                            │
│  ⬡ Pods    3 5,031 │                                                            │
│  ≣ Deployments 504 │                                                            │
├────────────────────┤                                                            │
│ ◌ Signing in…      │                                                            │
└────────────────────┴────────────────────────────────────────────────────────────┘
```

| Part        | Holds                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| ----------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Top row     | 36 px along the window's top, which drags the window: over the side bar the window's own buttons, the button that hides the bar and Go to, which opens quick access and shows its key, and beside them the tab strips of the groups along the top, each with what its active editor puts at its right (4.4). While the side bar is hidden the first of them starts with the cluster, its mode and its namespaces, and the last ends with what waits (below)                                              |
| Side bar    | As tall as the window: the opened clusters by name, the active one a card with its mode, its namespaces and how its pods stand (4.2, ⌘1..9 by position, a button that opens any context), under them everything the active one has to go to as one list of places (below), and at its foot, while there are any, the sessions of a hidden panel and what waits for the person. It shows and hides by ⌘B, the View menu, the palette and one button, which stands right after the window's own either way |
| Editor area | Dockview grid of editor groups: tabs, preview tabs, splits, drag between groups; a space of one context has its home as the first tab of its first group, which stays, and one of several contexts shows the key hints while no editor is open                                                                                                                                                                                                                                                           |
| Panel       | A dockview of its own for sessions opened by URI, its layout kept per space beside the editor area's: logs, shell, debug and terminal tabs now (4.6); the cluster's Events, Output (Twigo logs per channel) and Agent activity (audit, 6.6) later. Its tabs split and move; it maximizes over the editor area, its strips then the window's top row, and hides with ⌘J, its strip's Hide, Toggle Terminal, a drag of its sash past half its minimum, or a person's close of its last tab (below)         |

The parts sit flush, split by hairlines, with no cards or gaps: the owner tried islands, as JetBrains Islands and VS Code's 2026 layout ([research](research/workbench-chrome.md)), and preferred flat parts.

There is no title bar ([decision](decisions/window-top-row.md)) and no status bar ([decision](decisions/no-status-bar.md)): each thing is said where it belongs, once, and only while there is something to say.

- What is so of a cluster is on its card: its type and its mode, its namespaces, how its pods stand, and that its connection is lost (4.2).
- What an editor shows is said by its tab, which stands in the window's top row, and by the editor itself.
- What is so of a list stands before its filter (4.4), and what runs on in the background and has a page, as port-forwards do, is counted on its row in the side bar.
- What waits for the person, or runs on wherever they look, is at the side bar's foot.
- Why no request reaches the active cluster, and what to do, is a line along the top of each view of it (6.2, [decision](decisions/cluster-line.md)).

The foot is there only while it has something to say; the places give up its room, and no row of them moves.
It holds, each a row:

- the sessions of the space while the panel is hidden, `2 sessions`, and a click shows the panel (below) and gives the session the focus;
- what waits, which is data: a feature registers a source (`waits.register`, `packages/workbench/src/waits/service.ts`), and the row says the first thing in its own words and counts the rest, `Claude Code asks for prod-eu +1`.
  In their order they are the active context's credentials while they need the person and no line over a view says so (6.2), whose click opens the cluster's home, the login shell's environment while it is missing or loads again (6.1), the asks of agents, the changes agents propose, the port-forwards that failed while the side bar, whose row of them says so, is hidden (4.6), what an agent opened while the person worked, and each command that waits, as for a deleted object to go (4.7).
  A click on what waits alone does what there is to do about it.
  Where more wait, where one has more to read than its words, or where its action ends something, as Stop waiting does, the click opens a menu with a row for each, its words whole and its actions beside them.
  It is one button either way, so it keeps the focus as more comes to wait and goes, and the editor takes the focus once there is nothing to do.
  A source that throws is reported (4.10) and says nothing until it changes, and the others go on.

While the side bar is hidden the window's top row says what the bar would.
It starts, after the window's buttons and the button that shows the bar, with Go to as an icon, the cluster by its colour's swatch and its name, its mode and its namespaces.
The mode has its words where it is one to notice, a production context, an unlock that runs out or a cluster that is not reached, and else its icon alone.
The row ends with the same sessions, as their number, and the same button for what waits.

The first key of a chord, while it waits for the next, shows where quick access drops (4.5), so that nothing moves for it.

A screen reader hears from one region that stays (`Announcer`) how the active cluster is reached, `prod-eu: Connected` or `prod-eu: reconnecting`, or what the line over its view says, and what comes to wait, and from one in a list's strip what is wrong with the list (4.4).

The side bar is one list and has no switcher: a row opens an editor, so a feature with more to go to adds a row and a page, and nothing else moves ([decision](decisions/side-bar-places.md)).
What it lists is data: a feature registers a source of places (`views.registerPlaces`), a hook that answers with groups of places for a space, each place the address it opens, its label, its icon, what types it in quick access and its numbers.
The workbench joins the sources in their order into one tree, which is one tab stop and after it the `N empty` of the caption that has the cursor, and keeps what the person folds per space.
`kube` registers five: the home, the port-forwards, the Helm releases, the lists the person pinned (4.4), and the kinds under captions, the built-in ones in Lens's order.
Every kind has an icon, a custom one the first letter of its name; up to 10 custom kinds show as one list, and more come by API group, folded.
Storage and Access Control start folded, and a caption that is folded says how many fail under it, Workloads by its pods and Cluster by its nodes.
A row says how many objects its kind has in the space's scope and, before that, how many of them fail, or wait where none fails (3.2); a kind that has none waits behind `N empty` at its caption, but the one whose list is active.
Such a row never leaves under the pointer, since a click then opens the wrong one: a kind that falls to zero keeps its row, with a quiet 0, until the scope changes, its source loads anew, as for another cluster, the space is shown again or the person hides the empty ones, and one that showed before its first number came keeps it until the pointer leaves the list.
Under the pointer a row says what types it in quick access, `:deploy`.
Hidden, the side bar is not mounted, so nothing counts for it, and whether it shows is the app's, as its width is, since the clusters in it are not one space's.
An agent panel (D5) decides its own place when it comes.

A space of one context opens with its home, an editor of the kind `home` (4.3) that `kube` registers as the space's permanent editor, so that it is the first tab of the editor area's first group and nothing closes it, drags it or drops a tab before it (4.3).
It shows the space's tile, name, Kubernetes version and node count; a tile each for nodes, pods, Deployments and warning events, which opens its list with the filter that shows what is wrong (`h=` or `q=`); what needs attention, the causes that Rust folds from the pods and the Deployments (below), then nodes not ready and the pods that only wait, each with a Show, beside the space's recent editors and the keys that open things; and under them what changed in the last hour (below).
Rust counts each tile's list in a query view with `countBy` and an empty window, so no row crosses the IPC (3.4), and only while the home shows (3.2): dockview keeps the content of a tab mounted behind another, so the home draws nothing while it is not shown, and asks again as it shows.
What needs attention is the attention item (`attention_open`, `attention_ack`, `attention_close`, the item `attention`), which the home opens while it shows and closes as it hides, and which sends its batches with flow control as an open object does (3.5).
It reads the space's scope through the hub's upstreams that the home's counts and a list of Deployments hold, the Deployments, the pods and the ReplicaSets as Table rows, so nothing is read twice, and keeps beyond them the pod-owner index (3.4), the Deployments short of ready, the causes it folded and the lines read under them.
It folds when what it reads changed, not on each tick.

- A cause is a workload whose pods fail, the one the pod-owner index (3.4) counts them under, named by its owner reference: the controller of their ReplicaSet, a Deployment or another kind such as an Argo Rollout, else their own controller, a StatefulSet, a DaemonSet, a ReplicaSet, a Job or a kind that Twigo does not know; or the pod itself where it has no controller.
  A Job's pods fold into the Job, not its CronJob.
  A controller of a kind that makes no pods is no workload: the kubelet makes a Node the controller of the mirror of a static pod ([`mirror_client.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/pod/mirror_client.go#L83-L97)), and that pod is its own cause, not the Node's.
  The Deployments short of ready that have no pod that fails follow, each its own cause in the warning tone; nodes not ready stay as the home draws them.
- A cause is a finding, phrased in Rust as the describers phrase theirs (4.3) and sent as the same type, with the workload that Show opens, how many of its pods fail and up to three of them, the oldest first.
  A cause carries its workload's uid, which keys its row and its quick access item, since a Deployment made again under its name while the pods of its old ReplicaSets still fail is a cause beside the old one's.
  Its title says what the workload cannot do by the Status most of its failing pods print, and for a Deployment on which revision, `checkout-api can't start on revision 4`; its detail says how many pods print that Status, for a Deployment how many pods run and of which revisions, counting a pod only where its Ready cell says that all its containers are ready and running ([`printers.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/printers/internalversion/printers.go#L1086-L1088)), as the page's `readyReplicas` counts a pod whose `Ready` condition is true ([`replica_set_utils.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/replicaset/replica_set_utils.go#L111-L112)), but for a pod with a readiness gate that is not `True`, whose condition the kubelet keeps false however ready its containers are ([`generate.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/status/generate.go#L143-L162)) and which the home counts while the page does not, so a pod that prints `Running` between two crashes counts only while all its containers are ready, and when the oldest of its failing pods was created, which is never later than when they began to fail, and days earlier for a pod that ran for days and then began to crash.
  The start is the creation of the oldest of the pods that print a failure at that moment, so while that pod prints `Running` between two crashes it moves to the next oldest, and back when it fails again, and the write that What changed marks (below) moves with it; the pods' rows cannot tell such a pod from one that recovered, which a start taken from every pod that failed since the home opened would name as well.
- The line under a cause is read for its oldest failing pod, of the failing revision for a Deployment: one read of the pod finds the container that waits, and one read of that container's log takes its line by the rule of the object page (4.6).
  What the read of the pod found holds for its `resourceVersion`, so the pod is read again once the home folds its causes anew and finds a newer one, as after a restart, while the log's line holds for the container's restart count.
  The choice of the pod and the reader are those of a list's second lines (3.4), which share what is kept.
  What a read found is kept in the core by context and pod, and a read on its way is run once for the homes that want it, so that two homes on one space read a pod as it is once between them and a home that shows again reads nothing of a pod that did not change, and the line of a container's last instance is kept on its own by context, pod uid, container and restart count, for the homes and for the pages of pods alike (4.6), so that a pod's page open beside the home reads a restart's log once; the other failing pods of a cause that did not change are not read again while its oldest runs for a moment, and the oldest is read again when it fails again, since the kubelet makes its container again with the restart count moved ([`kuberuntime_container.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/kuberuntime/kuberuntime_container.go#L224-L227)); an answer that no fold of an item has asked for in 10 minutes, twice a container's longest back-off (5 minutes, kubelet v1.37.3 [`defaults.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/apis/config/v1beta1/defaults.go#L45)), goes when the next one comes, and the fold of an item that shows a line whose answer went reads it again.
  A read whose request the cluster did not answer for now, a failure of the class `Transient` or a credential plugin's run that ended with no answer (3.7), as the pod's or the log's meeting a `503`, is no answer and is kept by none: the home that made it does not make it again of the pod as it was, and a home or a page that opens later reads it again, only the log where the pod's read answered and the pod did not change since.
  Where only the log's read got no answer and the pod's status says why better than its log would, that is kept as an answer for 60 s, after which the pod and the log are read again for the line.
  Any other failure, as a `403`, is the read's answer and kept as one: the pod's, with no container, for ten minutes whatever the pod becomes, and the log's, with the container and no line, for the restart count, as a line is.
  The line stays under the cause while the read after a restart is on its way, and after a read that got no answer, until the next answer; a cause whose oldest failing pod changes has none until the read of the new one answers.
  A pod whose container never ran has no line to read, so its log is not asked for.
  The reads are futures of the items, polled in their own tasks, so a panic in one ends the items that poll it as any item's panic does (2.1); the query reads none.
- A batch carries the first 20 causes, the failing ones before those short of ready and the most failing pods first, and how many there are; its `status` is the least ready of what the item reads, so a home that has not listed yet says so and not that nothing needs attention.
  It leaves out the pods and the ReplicaSets once the cluster refuses them, which `joined` says (below); while they are on their way they take part.
  The Deployments' own read may be refused with the same error, as when the cluster rejects the credentials (`401`) or the context's clients cannot be had: the home and quick access then say it once, as the status's refusal, the wider fact, so they say each refusal once.
- A batch also says in `replaced` how many failed pods of its scope their ReplicaSet replaced (3.4), which are no cause; it is 0 where the pods are not read.
- Where the list of pods would pass its share of the context's watches (3.2) or the cluster refuses the pods or the ReplicaSets, the batch says so in `joined` and has no cause of failing pods, and the Deployments short of ready still show; where it refuses them in some namespaces only, `joined` names those, and the causes come from the others.
- A finished Job's earlier failed pods are causes of it while they stay, as they stay in the pod counts, since the attention reads no Job's Status.
- A cause's row draws its finding's title, its workload's namespace with the detail, whose times tick, the line under it in the monospace face, and a Show that opens the workload's page; the Deployments and the pods tiles keep the home's own counts, so no row is drawn twice from them.
  The home says `Not listed yet.` while the item has not listed, and `Still listing, more may follow.` beside rows that came before it had; it says `Nothing needs attention.` only once the item has listed, the pods were read and the nodes are counted, and where the pods are not read, or not in some namespaces, it says why in place of that, naming those namespaces, with the Deployments short of ready still shown, and says `Not listed yet.` or `Still listing, more may follow.` as well while the item has not listed or still lists.
  The pods that only wait, those the Pods tile counts as pending, are no cause, since no pod of them fails, and so have a row of their own, as the nodes that are not ready have: a row in the warning tone with the clock the causes in that tone take, `Waiting · 5 pods`, a line under it that names the Statuses they print, the three most common and how many others, and a Show that opens the pods list on the tile's pending count (`h=warn`).
  The row stands after the nodes' and is drawn only once the pods are counted, as the nodes' is; the section says `Nothing needs attention.` only where it draws no row and no failed pod was replaced.
  Where a failed pod was replaced by its ReplicaSet (3.4), the section says it under the rows, `1 failed pod was replaced by its ReplicaSet.`, with no row and no button, since nothing asks for an action; where nothing else needs attention it is all the section says.
  Where the batch holds fewer causes than there are, it says so under the rows, `The first 20 of 35 are shown.`
- What changed · last hour is the item's `changes`, which a query leaves unread and which an open item reads when it opens and about once a minute while it shows (3.2): the writes of the last hour to the scope's Deployments, StatefulSets and DaemonSets, those of the status subresource left out.
  A write leaves the batch within about a minute of being an hour old, as a read ends, whether or not it is answered, or while one takes long (3.5), so a home that stays shown lists none much older.
  A row says what the write did, where, who wrote it and when: `revision 4` where the write owns `spec.template` and the controller made a ReplicaSet of the Deployment at the second of the write or up to 30 s after it, else `changed`: a rollback makes none, since the controller takes the ReplicaSet that already has the template and raises its revision ([`getNewReplicaSet`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/deployment/sync.go#L159-L167)), and a paused Deployment makes none for a template change ([`sync`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/deployment/deployment_controller.go#L628-L630)), so their rows read `changed` as does that of any write that made no ReplicaSet, since nothing the list holds tells them apart; the workload with its namespace; the manager; and the time.
  The 30 s that a ReplicaSet may come after its write is not measured.
  The write marked in the error tone is the latest write to the workload of a cause at or before the cause's start, the earliest creation of its failing pods, so that it shows what was changed before the pods began to fail, as far as their creation says when that was, and its row says so to a screen reader and in its tooltip.
  A batch carries the newest 20 writes and each marked one, the newest first, and how many there are, with a line that says that the API server keeps each manager's last write only; the section says `Not read yet.` until the read answers, why where every list was refused, that no workload was written where none was, and where some lists were refused the first refusal in `refused`, said beside the writes of the others and in place of that none was written.
  What a list held stands over a later read of it that was refused, with the refusal beside it, until it is an hour old.
  A list says that nothing was written for 5 minutes after it was read, or for 5 times the time between the reads where there are many lists (3.2): where there is no write to show and none was read so lately, as while a read waits for the person to sign in or after a sleep, the section says `Not read yet.` again until one answers, but not before the read has taken a second, so that a window that shows again does not blink.
  The section counts the writes it shows against how many there are, `The newest 20 of 300 are shown.`, and where one of them is marked, `21 of 300 are shown, the newest and the write before each cause.`, since a marked write may be older than the newest 20 and the batch does not say which are which.
  A row folds from one line to two, the manager under the workload, where the section has no room for the wide row with its longest workload and its longest manager whole, and goes back to the wide row with 16 px to spare, decided in code from the width of a hidden copy of the wide rows beside the section's own (`useClientWidth`, `useFits`, as the object page's containers decide theirs, 4.3), so that a text is folded before it is cut and CSS cuts a text only within its stage.
  The wide row's manager column is 12 rem, or the manager's text where that is wider, so the one row with a long manager has a wider column than the others and the room it needs is its own; the folded row's age keeps the 4.5 rem it has in the wide row, so that a tick of the clock moves no name.
  A manager that is cut at the folded row's edge says its whole text in its tooltip.

An editor area with no editor open, as that of a space of several contexts, shows the first watermark a feature registered whose `when` holds, else the workbench's key hints; no feature registers a watermark now.
A list the credentials may not read shows "–" and why, never 0.
The layout per space is persisted (dockview `toJSON` and which parts show); part sizes are the app's (4.8).
A saved layout is read through a schema of what dockview serializes (`packages/workbench/src/spaces/layout.ts`), so one that does not fit opens the space on the default area before it reaches `fromJSON`, with a warning in the log, once for each of the space's two areas as its state is first read; `fromJSON` still reports a layout that fits and that dockview refuses.
A saved editor whose URI does not parse is left out of the layout as it loads, and of what the space keeps, with a warning in the log (4.10).

The window's top row gives way in a fixed order where it is too narrow, by the widths of hidden copies of its parts at their natural size ([decision](decisions/parts-give-way-by-width.md)).
A list's tools fold first, by stages of their own (4.4).
What the row starts with while the side bar is hidden follows: the namespaces' words fold to an icon and their number, then the words of a mode to notice to its icon, its words in its tooltip; then Go to and the namespaces leave, which ⌘P and `ns ` still open; and last the cluster's name folds to its tile, since it says where an action lands.
It leaves the tabs and the tools 442 px (`STRIP_LEAVES`, `packages/workbench/src/parts/strip.ts`), what the home's tab, one list with its tools at their last stage and the rest of a strip take, whatever is open, so that no tab moves under the pointer as another comes in front.
What waits at the row's end has its words only where the start of the row and those 442 px leave them the room, else the icon of the first and how many more there are, its words in its tooltip.
The cluster's name is its own (4.2) and is cut in the middle, a fixed head and tail around a middle that shrinks to no less than 2em, so that a whole glyph and the ellipsis always show: it keeps 16 characters, head and tail together, its tail the part after its last `:` or `/` while that leaves the head 4 characters, 1 to 12, else its last 12.
The first namespace's name keeps 16 too, its tail the part after its last `-` by the same rule, so `All namespaces` is never cut.
The two are named for what they hold, `Switch cluster, prod-eu` and `Select namespace, payments +2`.
In the side bar's top Go to is a fill on `--well` as a field is, its name its text and its key a shortcut that `aria-keyshortcuts` says, and a bar too narrow for the key has it in the tooltip.

The row is 36 px high, which the position of the macOS window buttons in `tauri.conf.json` is tied to; they stand over the side bar, or over the row's start while it is hidden, and take no room on Linux, where the window keeps the system's title bar over the row.
They are the system's, so the interface zoom (below) moves them no more than it resizes them: the row keeps the 84 px they take at any zoom, while its middle leaves theirs, 3.6 px lower at 120 %.
Any part of the row that holds no control drags the window (`data-tauri-drag-region`), a group's empty strip among them, so a group at the window's top is not dragged by its strip, as one under it is, while a tab still is.
A strip there keeps 40 px between its tabs and its tools to drag the window by, but one that has less than those 442 px, whose tab they would cut.
The row is never tinted: a context's colour is on its cluster's card, on its swatch and in the words of its mode (4.2, 6.4).

The panel hides when a person's close takes its last tab (`Editors.dismiss`, 4.3): its X, a middle click, ⌘W, Delete or Backspace on the focused tab, and the Close Terminal… and Close Shell… picks.
It leaves maximize and hides in one step, and gives the focus back (4.3).
The app's own close of a tab, a session that ends by itself and keeps its tab, a move between groups, a switch of spaces and a restart that reuses a tab hide nothing.
Its dockview keeps its last group as it empties (`noPanelsOverlay: 'emptyGroup'`, [`doClose`](https://github.com/mathuo/dockview/blob/v8.9.1/packages/dockview-core/src/dockview/dockviewGroupPanelModel.ts#L1651-L1662) at dockview 8.9.1) and makes one for a space that has none, so its strip keeps Hide in every state, the empty one included; Maximize Panel Size shows and runs only while it holds an editor (`panelHasEditor`).
Opened with nothing in it, as by ⌘J, it names the space, `No sessions in prod-eu`, and offers the `panel/empty` menu as the outline buttons an empty state draws for its action, each with its key where it has one: New Terminal, and Reopen Logs while the space has a closed logs tab to bring back (4.3).
Its sash snaps it shut: allotment's `snap` hides the pane once a drag takes it half its 80 px minimum past that minimum ([split-view.ts at v1.20.6](https://github.com/johnwalley/allotment/blob/v1.20.6/src/split-view/split-view.ts#L868-L879)), a drag that brings it back shows it unmaximized, and a double click on the sash restores the default height of 340 px while the panel shows, as allotment resets no pane that its snap hid ([the reset](https://github.com/johnwalley/allotment/blob/v1.20.6/src/split-view/split-view.ts#L504-L525)).
A height is remembered only from a drag that ends with the panel not maximized.
While the panel is hidden, the space's sessions are counted, `2 sessions` (above): shells, debug containers' shells and terminals that have not ended, and logs tabs whose target is not down (an error, forbidden or unauthorized) and that, once their pods are known, have a stream queued, connecting, following or waiting, or no pods at all, as a workload at zero replicas, whose pods they wait for.

The interface zoom is the app's too.
Zoom In (⌘+, which a US keyboard types as ⇧⌘=, ⌘=, and the numpad's +), Zoom Out (⌘- and the numpad's −) and Reset Zoom (⌘0 and the numpad's 0), with Ctrl on Linux and Windows, step it from 0.5 to 2 in tenths; the palette and the macOS View menu hold them too.
The workbench keeps the factor under `window/zoom` (4.8), read once at start, and `apps/desktop` applies a stored factor other than 1 before the first render (the webview starts at 1, so 1 sends nothing and the first render does not wait for a command that changes nothing), then each change in turn: in the app as the webview's zoom, which wry sets on macOS as WKWebView's `pageZoom` ([mod.rs at wry-v0.57.1](https://github.com/tauri-apps/wry/blob/wry-v0.57.1/src/wkwebview/mod.rs#L1024-L1031)), and in a browser as CSS `zoom` on `<html>`.
In WKWebView that zoom scales `devicePixelRatio`, the screen's scale times the page zoom ([`devicePixelRatio`](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/page/LocalDOMWindow.cpp#L1780-L1794)), while resolution media queries keep the screen's scale (a plain WKWebView on macOS 27.2, 2026-11-14).
Zoom In is bound to `mod+=` and `mod++`, so ⌘+ zooms on a layout where `=` needs ⇧, as the German one, where `mod+=` is ⇧⌘0, and the numpad's + works on every layout.

### 4.2 Spaces (D6)

- A space has an ID, a list of contexts (one or more), a namespace scope and a persisted layout: open inputs, which captions of the side bar are folded and the lists pinned to it (4.8).
  The interface calls it a cluster, which is what it is to a person; the code, the kept state and the context keys say space.
  M1 serves one-context spaces, whose ID is the context's name; `Space.contexts` stays a list for 7.2.
- The side bar shows the spaces whose contexts the catalog lists.
  A space whose context goes away keeps its state and comes back with it.
  When the catalog lists contexts but no space has them, as on the first start, the first context's space opens.
- Switching spaces moves the whole workbench: the side bar's places, the editors and the panel.
  The side bar's group Clusters has a row per open space: a swatch of its context's colour, its name, and at the end how many of its pods fail, or a dot of its connection where the cluster is not reached.
  The active one is a card in its context's colour, with its type and mode under its name, `Production · read-only` (6.4), then its namespaces, and under those how its pods stand as one bar, the failing, the pending and the healthy ones as shares, which a screen reader hears in words, `5,031 pods, 3 failing, 1 pending`; the bar is neutral where the pods are not counted.
  While the cluster is not reached the card says so after the type, in the mode's place and in the tone of it, `Production · reconnecting`, `Production · unreachable`, and dims the bar, whose numbers are old; the line still shows the lock, its tooltip says why, and what it opens says that and the mode (6.4).
  These words, and the counts beside them, come at once, and go or change as the line's do (6.2), so that a try of credentials the cluster goes on refusing does not show.
  A cluster that has not answered since its space became the active one is `connecting` there from 2 s on (`Discovery.slow`), the resources it gave before notwithstanding, so that one that answers at once moves no word.
  While the side bar is hidden the window's top row says the same after the cluster's name (4.1).
  A card that says none of this is of a cluster that answers: nothing in the window says `Connected` but the row's tooltip, beside the cluster's Kubernetes version, and the `ctx ` picker until it knows the version.
  What says that a connection is lost is every view that reads the cluster (`Connections`, `packages/kube/src/connection.ts`): the lists, those open and those the side bar counts by, and, while they show, the home, an object's page and a release's.
  One whose stream broke off or went silent is `reconnecting` before any try has failed, since after a sleep or a change of network a try fails only as it times out; the numbers the core counted stay, and the reason comes with the first failure.
  One whose credentials the cluster or their plugin refuses is `not signed in`.
  An answer of the server, a `503` that may pass or a `401`, is the cluster's only for a kind of Kubernetes itself, the Secrets of Helm's releases among them, since another API, as metrics-server's, can be down or refuse alone; else the list says it (4.4).
  The name is the cluster's own, a name without what every context of its kind of cluster shares, which is `kind-` or `kwok-` at its start, an EKS cluster's ARN up to `cluster/` (`aws eks update-kubeconfig` names the context by it), or a GKE context's `gke_<project>_<location>_` (`gcloud container clusters get-credentials`), and it is cut in the middle where the row is too narrow.
  A row whose context is read-only carries a lock after its name, and an open lock while an unlock lifts that (6.4), the mode in words in its tooltip; a guarded context, which asks before a write and holds none back, has none.
  Past six the rest wait behind `N more`, where a seventh alone is shown; the caption folds the group to the active cluster; both say how many pods fail in what they hide.
  The group takes at most half of the side bar's height and scrolls past it, so the places stay in sight.
  A row whose space's pods the core has counted (3.2) ends in how many of them have a Status the pod list calls Danger, in the error tone, and in nothing at zero; the row's name and tooltip say it in words, `2 pods failing`.
  The active space's count, its bar and its row of pods are one number: what its open list of pods says, else the side bar's own live one, which a scope of more than 10 named namespaces has none of; with neither it has the count of every space alone (3.2).
  A cluster that could not be reached says why, and no count it had, since that is old: the active one until its discovery answers, one in the background until its pods are counted again.
  One left right after it failed says the count the core has of it, which its next read, within the minute, replaces with why it fails.
  The tooltip says why a counted space has no count, in the words of what the core says the count waits for (3.2): a credential that failed, a credential plugin that timed out or panicked, or a `401`, until the space is opened where it is in the background, pods the person may not list, or a scope of more than 30 namespaces, named or allowed, which is not read (3.2); and beside a count, the namespaces of the scope whose pods they may not list, which it leaves out.
  Elsewhere a space is a tile: two letters on the tint of its context's colour, the first of the first two words of the cluster's own name, so `kind-prod-eu` is `PE` and not `KP`, as `kind-prod-us` is `PU`; a name that is nothing but what its kind of cluster shares, or whose own part gives fewer than two letters, as `kind-a`, which is `KA`, keeps the letters of the whole name.
  Every tile draws them the same, the home's header, the rows of the `ctx ` picker and what can outlive its space (below) (`initials`, `packages/workbench/src/parts/spaceBadge.ts`).
  A space not opened this session, or whose context's clients were never built, has no count and costs no request.
  The card says the space's namespace scope, `All namespaces`, or the first namespace and `+N` for the others, with every name in its tooltip, so a scope of any length takes no more of it than one long name, and opens the namespace picker, as the `ns ` prefix of quick access does; while the side bar is hidden the window's top row does the same, and the cluster's name before it opens the space picker (4.1).
  It is the space's scope and no editor's, which every list with no namespaces in its URI follows.
  A list whose URI names namespaces of its own, of a kind that has namespaces, says them in its tab, after its title, `Deployments · payments`, cut in the middle as a title that ends in what tells tabs apart is: its registration says them (`scope(uri)`, and `scopeChanges` for an answer that depends on what the editor learns later).
  The workbench gives the panel that title, so dockview names the tab by the words it shows, and two such lists of one kind in different namespaces are told apart by name too.
  A space's saved layout holds each editor's own title instead, without the namespaces, and the tab's words are made again from it and the scope as the layout comes back, so a restored editor reads as one just opened and loses its namespaces when its scope goes.
  An object's page says its namespace in its header (4.3).
  Every context has a colour, the only extra colour, from six tokens: red, orange, yellow, green, blue and purple.
  It comes from the context's kubeconfig metadata (5.5), else from the user's pick in Twigo (Set Cluster Colour… in the palette and the row's menu, kept in the app's state), else from its environment type (6.4), Production red, Staging orange, Development green and Local blue, else from its name, the same each time, among blue, purple, green and orange: red and yellow stay for the user and the environment types (6.4), so neither says danger by chance.
  Decided with the owner on 2026-11-03, after contexts without metadata left the workbench grey.
  It fills the tile, the swatch before the cluster's name and the active cluster's card, and colours the words of its mode; the window's top row is never tinted, whichever cluster is active, by the owner's word of 2026-12-23.
  A space with several contexts shows none.
- What can outlive its space, or be left with the person while another space shows, leads with that space's 20 px tile, so it says whose it is whichever space shows: a toast about a space or a context, a command's or a forward's failure that the gate refused among them; the confirm and approval dialogs, before the badge with the context's type or mode; a terminal's offer (4.6); and a row of quick access that opens something in another space (4.5).
  What belongs to no space, as the app's own failures, has no tile.
- Every editor in a space belongs to that space's contexts.
  Opening another cluster's object means switching spaces; **Compare with…** opens a diff editor against another object of the same space, picked as 4.3 says.
- A multi-context space ("dev+qa", 7.2) gets merged tables with a Context column.
  Its editors still each carry one context, shown as a chip on the tab.
- A space connects lazily on its first activation.
  A background space's sessions (port-forwards, exec, logs) survive; its list subscriptions linger, then stop, and its pods are counted once a minute for the side bar (3.2).
- **Close Cluster** (`workbench.action.closeSpace`, in the row's menu, the File menu and the palette) takes a space off the list, all but the last one, since an app with none opens the first context's.
  Its forwards stop and its logs, shells, debug containers and terminals end; nothing asks first, as closing a shell's tab and quitting ask nothing, and a toast offers to open it again.
  The core keeps what the space remembers, its forwards as stopped ones among it, for the 90 days it keeps a space whose contexts are gone, and opening its context brings it back at the end of the list.
- Shortcuts: ⌘1..9 selects a space by its place in the list; the `+` of the side bar's Clusters and `ctx ` in quick access switch to a space or open one for any context.
  A space in a window of its own is not built.
- The `ctx ` picker lists the open spaces first, each with its tile, its context's server as host and port, its connection (the cluster's version alone while connected) and its ⌘ key; then the other contexts under the kubeconfig file that defines them (5.5).

### 4.3 Editor model

Inputs are typed addresses, `twigo://<space>/<kind>/<rest>` ([decision](decisions/editor-addresses.md)).
The workbench owns that shape (`packages/workbench/src/editors/address.ts`): the space's id percent-encoded in the authority, then the kind, which is lower case with single hyphens between its words and which a provider cannot register otherwise, then its rest.
A resolver maps a kind to an editor pane by priority, as VS Code's editor resolver does, and each kind's package says what its rest holds, in one table of kinds (`packages/kube/src/uri.ts`):

| Address, after `twigo://<space>/`                                                                            | Editor                                                                                                                                                                                                                                                                                     | Shared         |
| ------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | -------------- |
| `home`                                                                                                       | The space's home (4.1): the cluster's counts, what needs attention and the keys that open things; the first tab of the editor area's first group, which nothing closes or drags                                                                                                            | no             |
| `object/<group>/<version>/<resource>[/<ns>]/<name>`                                                          | Resource editor with views: Overview, YAML, Events, Related, and History for a Deployment, StatefulSet and DaemonSet; Logs in its header opens the object's logs tab in the panel, and Shell for pods its shell tab                                                                        | yes            |
| `list/[<group>/]<version>/<resource>?ns=…&q=…&l=…&h=…`                                                       | Resource table as an editor, so one can pin "pods in payments where status≠Running" next to another list                                                                                                                                                                                   | yes, with `ns` |
| `helm-list?ns=…&q=…&h=…`                                                                                     | The space's Helm releases as a list editor of the same shape (4.4), one row a release                                                                                                                                                                                                      | yes, with `ns` |
| `helm/<ns>/<release>[?revision=N]`                                                                           | Helm release editor with views: Overview, Values, Manifest, History, the latest revision followed unless `revision` pins one (below)                                                                                                                                                       | yes            |
| `logs/<group>/<version>/<resource>/<ns>/<name>`                                                              | Logs tab in the panel (4.6): a pod's, or a workload's pods' merged; the core group an empty segment, as in `object`                                                                                                                                                                        | yes            |
| `exec/<ns>/<pod>/<container>[?n=2][?attach=1]`                                                               | Shell tab in the panel (4.6): xterm over an exec of the container, `n` for a second shell on it, `attach` for its main process                                                                                                                                                             | no             |
| `debug/<ns>/<pod>[?n=2]`                                                                                     | Debug tab in the panel (4.6): the form of a debug container, then xterm over a shell in it, `n` for a second one of the pod                                                                                                                                                                | no             |
| `terminal/<n>`                                                                                               | Terminal tab in the panel (4.6): xterm over a pty on this machine, pinned to the space's context, numbered within its space                                                                                                                                                                | no             |
| `forward/<forward-id>`                                                                                       | Port-forward tab: state, target and resolved pod, local address, open connections, bytes, errors; Open in browser and Copy address (a quick HTTP request tester later)                                                                                                                     | no             |
| `forwards`                                                                                                   | The space's port-forwards as a table: target, port, local address and state, with Stop All in the tab strip's actions (4.6)                                                                                                                                                                | no             |
| `diff/apply?editor=<address>`, `diff/server?editor=<address>`, `diff/objects?left=<address>&right=<address>` | Monaco diff: the apply dry-run of an editor's edit, its opened object against the server's now (`diff/server`), Compare with…, any two objects                                                                                                                                             | no             |
| `diff/rollback?editor=<address>&revision=<name>`, `diff/revisions?editor=<address>&from=<name>&to=<name>`    | Monaco diff of a Deployment, StatefulSet or DaemonSet: the live object against the server's dry run of rolling it back to a revision, with Roll Back in its bar (below), or two of its revisions' pod templates, older on the left; a revision is named by its object, never by its number | no             |
| `diff/release?namespace=…&name=…&from=N&to=M&part=…`                                                         | Monaco diff of two revisions of a Helm release: their values, the chart's defaults or their manifests, a masked value that changed marked on both sides                                                                                                                                    | no             |
| `manifest/<n>`                                                                                               | New manifest of a space, numbered within it; its first Apply asks for the target context, fills the one namespace it shows and, once applied, opens the object it made                                                                                                                     | no             |
| `draft/<id>`                                                                                                 | An agent's proposed change (6.6) as a YAML edit of the object as the agent read it, previewed as it opens and applied as the person's own edit (6.5)                                                                                                                                       | no             |

- **Addresses of no space.**
  An address of no space has an empty authority, and its first segment is one of the workbench's own: the app's pages, `twigo:///agents`, which lists the MCP clients and their grants (6.6), `twigo:///settings` and `twigo:///keybindings`, which are the person's two files as JSON editors (4.8), `twigo:///extension/<id>`, which is later (extension details; no editor opens it yet), and `share`.
  No kind is named `share`.
- **A rest never depends on the space.**
  A diff's editors are full addresses of their own, so the space is in the authority and nowhere else, and a kind's `<kind>/<rest>` is what it is wherever the address is read.
- **Shared links.**
  A link made to be shared is `twigo:///share/<kind>/<rest>?cluster=<API server>&context=<hint>`: the kind's `<kind>/<rest>`, a list's with the sender's scope in `ns` (below), and the API server of the cluster where a space stood, which Twigo binds to one of the person's spaces when it opens the link, once it can.
  The kind's own query comes first, and no kind uses the keys `cluster` and `context`.
  A link that comes from outside the app is accepted only in this form, and opens views only; the Shared column says which kinds can be shared: what the cluster holds, never a session that would start or a text the person is writing.
  A list or a Helm list without `ns` follows the namespace scope of the space it opens in, so the same rest is not the same view in another space: a link made from one carries the sender's scope in `ns`, which the Shared column marks.
  Nothing makes or opens such a link yet; only the shape, its reading and its cases (`packages/protocol/src/address-cases.json`) are built.

- **Details.**
  A click or Enter on a row opens its details, on a workload's row those of the workload (4.4), and Space shows or hides them, as Linear's peek; arrows move them along and Esc closes them.
  They are the quick look and hold no tab: a double-click on the row, or ⌘Enter on the selected one, opens the object in a tab of its own (below).
  - In an editor at least 960 px wide they stand beside the list as an inspector, and the list gives up columns by its width (4.4), so the selected row stays in view (WCAG 2.4.11); in a narrower one they slide over the list from the right, as Lens's drawer.
  - Their width is the person's, kept with the part sizes (4.8): a drag of their left edge stores it as it was clamped when the drag ended, within 320 px while docked and 85 % of the editor, and lying over the list the cap wins over the 320 px.
    Docked, they shrink, down to those 320 px, so that the list keeps the room its strip needs (4.4).
  - Their header is three lines, which an object editor draws too, the third only where there is something to say (below), and each that is drawn keeps its height while the selection moves along rows of one kind:
    - who it is: the kind's icon and word, then the name at 16 px in strong, its hash and last segment as the list draws them (4.4), then Copy Name, an icon that opens the object in an editor, and Close, of which an object editor has Copy Name alone;
    - where it is: the namespace, the controlling owner at the top of its owners, the node of a pod and the age, in content for its first ten minutes, between quiet dots; the owner and the node are links that open them, the owner a Deployment through its ReplicaSet and a CronJob through its Job, and the controller itself while the one above it is not listed;
    - how it is: the status as a pill, then one sentence from Rust, the first finding's title, else the vitals in words (`2/2 ready · no restarts`), except where the sentence leads, as a Deployment's does while its pods crash (below).
  - The pill's word is the one the list prints for the object's health, a pod's or node's Status and a Deployment's Ready, from the cells the server printed for it (`header.printed`) once the object has come and from the selected row before, so the page and the list never say two things.
    Its tone is the worse of the list's rule for that word, the core's findings' and the row's joined Health, as for a Deployment past its progress deadline, whose Ready still reads `4/4`, and one whose pods crash, whose Ready reads `3/5` red, before its page has read its pods as after.
  - The third line is drawn where the object has the word its list's rule names (`wordColumn`), where its strip has cells, or where it has a sentence (`useHeader`).
    After the object comes those are its own: its printed cell for a pod's or a node's Status or a Deployment's Ready, its vitals, and its sentence, which the core gives a pod, a node and a Deployment, and any other kind only as its first finding's title (`header.rs`).
    So a Job, a Service, an Ingress, a claim or a ConfigMap, which have no health column and no vitals, has the line only while the object has a finding, and it comes and goes with the sentence as the selection moves along rows of one kind.
    Before the object comes the details have the selected row's word, and the strip's places and whether there is a sentence are those of the last object of its kind that these details showed, kept in the header's own state (`useHeldPerKind`) until the details close.
    So a kind with vitals and no health column, a StatefulSet or a DaemonSet, draws the line once an object of its kind has come, and a Job's line stands through the dwell and the wait for its object only, and stays only if that object has a sentence.
    An object editor keeps nothing before its first batch: it has no row and no last object, so it has no word, no strip and no third line until its object comes.
  - Each of the first two lines takes the fullest of its stages that fits, from hidden copies of the stages, and comes back to a fuller one only with 16 px to spare ([decision](decisions/parts-give-way-by-width.md)):
    - the first line: the kind's word and the whole name; the name's generated part cut as a list row cuts it; the kind's word gone, its icon saying the kind in its tooltip; the name cut in the middle, down to a floor of 12 characters;
    - the second line: every part whole; the node cut in the middle; the owner's name cut too; the owner's kind word gone; the node gone; the namespace cut; the age never cuts and never leaves;
    - what a stage cuts or leaves out is in the tooltip of what stays.
  - Then the commands of `resource/details` as one row ([decision](decisions/parts-give-way-by-width.md)):
    - each kind pins up to three verbs, with their labels and keys, in the same places whatever the object's state: a pod Logs, Shell and Forward; a Deployment or StatefulSet Logs, Restart and Scale; a DaemonSet Logs and Restart; a CronJob Trigger, then Suspend or Resume; a node Cordon or Uncordon, then Drain; any other kind Forward where it has one, else nothing;
    - More comes last, always, with the rest in their groups, and Delete last in it, in a group of its own, in the error tone;
    - Show YAML and Open in Editor are not on the row: the YAML view shows the same, and the icon beside the name opens the object in a tab of its own;
    - a pinned verb that cannot run keeps its place, disabled, with the reason in its tooltip, as `No container runs` for Shell while the Overview lists containers and none runs, or `You may not restart it` where RBAC refuses (5.1), and an item of More that cannot run says why under its label;
    - a write or an exec that the context's mode will refuse stays clickable, dimmed, with a lock and `prod-eu is read-only`, and the gate refuses it as it runs, a Delete keeping its error tone (5.1, 6.4);
    - as the row narrows the keys go first, then the labels from the last pinned verb back, and a fuller stage comes back only with 16 px to spare;
    - the row is one tab stop, and the arrows, Home and End move along it, as along the views' tabs.
  - Below, the object's views as a row of plates (4.9), Overview, YAML, Events with its warnings counted, and Related, and History for a Deployment, StatefulSet and DaemonSet, the same row the editor shows; the view shown stays as the selection moves, and shows the Overview where the next object's kind has no such view.
    Over the Overview the row also holds the page's filter (below).
  - Under the views, on the Overview, a strip of up to four equal cells of 44 px holds the object's vitals, each a caption over a value that takes a tone only where it is abnormal, in the same places while the selection moves along rows of one kind: before the object comes, the places of the last object of its kind that these details showed stand as dashes, and an object editor has none; once it has come the cells are the object's own.
    - A pod has Ready and Restarts from Rust, the restarts' note saying when the last was, then CPU and Memory from its usage: the figure, a 2 px meter, and beside the figure as much as the cell holds with 16 px to spare, the share and its base in words (`17m 34% of request`), else the base's amount (`17m of 50m`), else the figure alone, the tooltip saying what is left out.
      Without a sample, or while the Metrics API does not answer, may not be read or is absent, a cell is a dash with the reason in its tooltip.
    - A Deployment, a StatefulSet and a DaemonSet have Ready and Updated, Ready a warning while it is short and a Deployment's a danger while its pods crash, as the pill beside it reads, and a Deployment's revision is in the header's sentence, the Rollout's lines and What changed; a node Pods, CPU requested, Memory requested and Kubelet; any other kind has none, and no strip.
    - Rust tones a pod's Restarts only where a container crashes or failed, and the webview adds the warning tone for a restart within the hour as the list does (4.4), unless the verdict is toned, the pod finished or another vital is toned, since a row raises one alarm.
  - The Diagnostics section of step 9 comes first in the Overview when something is wrong: why, in words, with its exit code, restarts, next try and the last log line of the instance that ended, and Previous logs and Logs buttons that open the container's logs tab.
    After a 150 ms pause they hold the object's Object upstream and follow it, as an editor does ([research](research/details.md#following-the-object)).
    Until the object comes, the row's cells stand in for its page: every column of the list, the wide ones too, each drawn as the list draws it, its printed durations counted from the row's stamp (3.4) and its measures as the polls bring them, so that the stand-in and the row say the same.
    The upstreams it leaves behind linger as a list's do, and give way to any watch that waits for the budget (3.2).
- **A Helm release.**
  A release is read in Rust from the Secrets Helm keeps its revisions in (3.6), and is no object of the cluster's API: it has its own editor, the `helm` kind, which draws the object page's frame, the three-line header with the `ShipWheel` icon, the vitals (Revision, Chart version, App version, the revision's note naming the deployed one where it is not the latest), the views as a `TabBar`, and the same sections of the Overview.
  - Rust follows the revision the editor shows and the parts of the view that is shown (`ReleaseParts`): the overview with the notes and the description always, the values, the manifest and the history while their views are.
    A part is dropped from the snapshot when the revision moves, so one revision's text is never shown beside another's (`ReleaseView`).
    Under a line that says why the cluster is not read (6.2) a page that has read nothing says `Not read yet.`
    Else the page draws the batch's `status` as an object page draws its view's: a refused, unauthorized or errored one, `internal.panic` among them, replaces the page with its words, naming Secrets for a refusal, and Reopen opens the release anew.
    The batch's `problem` replaces the page too: a revision that cannot be read (`helm.not-a-release`, `helm.truncated`, `helm.too-large`, `internal.panic`) stops it in the error tone with the list's words, a pinned revision Helm no longer keeps says so and offers the latest, and any other code is a request that failed, a warning that says what Twigo could not fetch with the server's reason and the code, that Twigo asks again, and Retry, which opens the release anew.
  - The Overview is the core's, drawn by the object page's components, with Notes after the findings; where the release failed or waits, Helm's description is a field of the Diagnostics section, after its finding.
    The Objects table says each object's namespace by the space's discovery, which the core holds already, and again when discovery answers otherwise: for a namespaced kind, a custom resource's included, the one its document writes, else the release's; none for a cluster-scoped kind, whose namespace the API server clears; and for a kind discovery does not list, the one its document writes, if any.
    The notes and the description are scrubbed of the values of the revision's Secrets, and where that took a value out, a Reveal shows the text whole.
  - Values are the person's, then the chart's defaults, two plates of one view, each read-only YAML written from the masked JSON; Manifest is the masked manifest, `@` listing its documents.
    A masked value is the text `<12 bytes>` in the content role, as a Secret's YAML draws it, with an eye in the gutter of its line, which reveals it, and the lines a Reveal showed are on a muted fill; the top-level keys are at weight 600 as the YAML view's are, and the view's bar is the YAML view's, saying `12 values hidden` with Reveal All and Hide All as its buttons.
  - A Reveal is the bus's `revealHelm` with the friction of the Reveal row (6.4): the answer is spliced into the view's copy (a values subtree as JSON, a Secret's key, an unread document, the notes, the description), or is the view's text (the whole manifest), and shown until Hide, until the editor closes, or until the view leaves its release or revision (`ReleaseSnapshot.epoch`); nothing stores it.
    The revisions marked in History hold while the release moves to a new revision and go with the editor, or when the release goes and comes back (`ReleaseSnapshot.life`).
    A marked revision that Helm prunes is unmarked, since History draws and offers the marks of the revisions it lists only.
    A key of a Secret that is not UTF-8 is written as its base64 with a `# base64` comment.
  - History lists the revisions newest first with `helm history`'s columns; the revision the cluster runs is marked where it is not the latest, and a revision that cannot be read says why in place of its status, while one whose request failed keeps the label's status with the warning mark that the list's row has (4.4).
    Open Revision opens `twigo://<space>/helm/…?revision=N` in a tab of its own; Compare with Previous and Compare with Current open the diff editor over the two revisions' values, whose bar switches to the defaults and the manifests; two marked rows bring the marked bar, as the pods list's, with Compare Values, Compare Defaults and Compare Manifests and Clear Marks, and the row's menu offers the comparisons too; a revision that failed or waits draws the error or warning band the list's row does.
    Compare with Previous, in History and in the page's header, compares with the highest revision Helm keeps below, the batch's `previous` in the header, and is not offered where Helm keeps none, as on the oldest revision left after `--history-max`.
    Both sides show their masks, and a value that changed reads `<12 bytes, before>` on the lower revision's side and `<12 bytes, after>` on the higher's, which the diff marks, and says it changed and nothing more.
  - The Overview's page filter (`/`, 4.3) works on a release as on an object: over its sections, the notes, which are a field of the Notes section, and Helm's description, a field of the Diagnostics section, opening the sections with a match.
  - Reveal Value and Hide Value act on the line of the text the cursor is on, and Reveal All and Hide All on the whole of the text shown, which Reveal All asks in one request, for the whole values document or the whole manifest, with one confirmation outside `read-write`; they are commands in the palette, the last two also in the header's More menu and as the buttons of the bar over the text, and the first two in the text's own context menu, beside the eye.
    `@` in quick access lists the documents of the Manifest view, which publishes them as its symbols while it shows; no other editor gains it.
  - A Secret inside a List's `items` has an eye on each of its keys, found by its path through `items`.
  - A row's details in a Helm list are the same page as an inspector, opened once the selection rests on the row.
  - Commands: Show Helm Releases (the palette, the Go menu and `:helm`), Open Release, Copy Name, Copy helm Command (`helm status`, `get values`, `get manifest` or `history` for the view shown, with `--namespace` and `--kube-context`; none for the chart's defaults, which no command prints), Open Revision and the comparisons.
- **Compare with….**
  The picker offers the editor's own kind first, from every namespace and not the ones the lists have selected, and asks Rust for its first rows with `list_query` (3.4) and the text typed, as the pod search of quick access does, so an object past the first rows is found by its name; the objects the space opened lately, of any kind, follow.
  Where the cluster refuses the list of all namespaces (a person who may not list namespaces, or may list the kind in none, 3.2), it falls back to the selected namespaces and the object's own, which give the rows of those that may be listed, and says so, naming the namespaces that may not.
  Forbidden in all of them, it says that.
- **An address and its space.**
  Each space has its own docks, and an editor opens in the dock of the space its address names.
  An open for the address of a space other than the one shown waits for that space's dock and opens there when it is the next one mounted; if another space comes first, it is forgotten.
  A forgotten open is reported as closed, so what a feature kept for the address goes, unless the space's saved layout holds the address: its tab comes back with the layout, and a restart that answered late keeps its terminal for it.
  A close for such an address waits for that space's dock too, whichever space is mounted first, so a tab whose edit ended while the person was elsewhere does not stay behind; opening the address again, or closing one that waits to open, withdraws what waits.
  The address says which space an editor is of, so an answer that arrives after a switch of spaces cannot open a tab in the wrong space; an editor of no space opens in whichever dock is shown, and a shared link opens nothing.
  A new manifest's address names the space it was written in, as an object's does, and its number counts within that space, so a number reused after a restart cannot show the text of one space in another's tab.
  A saved layout is read without a panel whose address does not parse.
- **The permanent editor.**
  An editor kind that registers `permanent` has one editor in each space where the function answers an address, `kube`'s `home` in a space of one context.
  The dock adds it as its area's layout is made: first in the first group, active when the layout holds no editor, as at a first start, and behind the saved active editor in a layout saved without it.
  The `editors` key keeps its version: a layout saved before the home has none, and gains it first as it loads, with its active editor as it was.
  Its tab is its icon alone, named by its title, with no close mark, and the tooltip its kind gives (`Home of <space>`); it is no recent editor (4.5), and `Editors.moveActive` leaves it.
  Dockview 8.11.1 lets a hook refuse a drag with `preventDefault()` on the native event of `onWillDragPanel` and `onWillDragGroup`, and a drop with `preventDefault()` on `onWillDrop`, whose `index` is 0 for a drop before a group's first tab: the registry refuses a drag of the tab or of its group and a drop at index 0 of the group that holds it, since the event's index cannot be changed to land the drop behind it.
  The editor area also turns dockview's floating groups off, since a shift press on a tab floats it out of its strip.
- **Object addresses.**
  The core group is an empty segment, `twigo://prod/object//v1/pods/payments/api-0`, so an object in a namespace has five path segments after the kind and a cluster-scoped one four.
- **Opening an object.**
  An object always opens in a tab of its own, pinned, and the tab it was opened from stays.
  - The ways are a double-click on a list's row, ⌘Enter on the selected one (`k8s.resource.openEditor`, which the row's menu shows as Open in Editor), the icon in the details' header, a link to the object in another object's page, a row of a list inside an Overview, and the target's and the pod's links in a port-forward's tab.
  - Opening from a list's tab or a port-forward's tab pins that tab, and a link followed in an object's page pins that page's tab, so the object opens beside the tab and never in its place.
  - A double-click opens a row only when both its presses were on that row, and not from its mark cell or a button, link or field in it.
  - Quick access keeps its own ⌘Enter, which opens to the side and only while it has the focus (4.5).
  - No object opens as a preview tab; a list does, by a single click on a kind in the side bar and by Go to Resource's pick of a pod (4.5), which opens the pods list filtered to that name with the row selected, the workload over it open and its details shown.
- **Views.**
  A resource editor's Overview, YAML, Events, Related and, for a Deployment, StatefulSet or DaemonSet, History are a row of plates under the object's header, in the editor as in the details: one definition and one `TabBar` for both, its tablist one tab stop, whose arrows, Home and End show the view they reach.
  The YAML view keeps its toolbar, and an object editor's tab strip holds no actions of its own: its verbs are in its header's row, said once.
  Rust follows the object's Overview whichever view is shown, so that the pill, the sentence, the verbs' state, `resource.noContainerRuns` and an editor's subject are right on every view and the keys that read the Overview hold (`useObject`); the vitals' strip is drawn on the Overview alone.
  It follows the manifest while the YAML view is shown or an edit is held, which only an editor has, the related objects only while the Related view is shown, the revisions only while History is shown, and a pod's or a node's usage while the Overview is shown in a visible window.
  The object's events are watched while its Overview is followed, which is on every view, and the batch's own `events` part, which the Events view draws, goes only while that view is shown.
- **History and rolling back.**
  History lists a workload's revisions newest first in a grid named Revisions: a Deployment's ReplicaSets, a StatefulSet's or a DaemonSet's ControllerRevisions.
  A rollback gives the revision it returns to the next number, so a revision is named by its object in every address, mark and request, never by its number.
  - The columns are Revision, where a renumbered revision adds its earlier numbers in support, `was 3`, and the one whose template the workload runs carries a Current mark; Images, or Restart where the revision differs from the one before only by its restart's time; Change Cause; Pods, ready of desired where a status says them; and Created, an age.
    A history the cluster refuses draws as a refused list does, with its code, and one with no revisions says so.
  - Marks are kept per editor by the revision's name: they hold while the workload moves to a new revision, go with the editor, and are unmarked for a revision the workload no longer lists.
    An inspector keeps its own under the list editor it is in, apart from an editor of the same workload, and drops them when it closes or shows another object.
    Two marked revisions bring the marked bar with Compare and Clear Marks, which Escape does too, in an inspector as in an editor and from anywhere in the page or the inspector while History is the view shown: while a mark is held Escape clears it, and the next one closes the inspector.
    The grid sets `resource.selected` and `listMarked` to false and keeps Space and `/`, as a list inside an Overview does, so ⇧R and ⇧S do not act on the workload from inside it.
  - A row's menu (`rollout/revision`) offers Roll Back to This Revision…, not on the current one, Compare with Previous, where an older revision is listed, and Open Revision, which opens the ReplicaSet's or the ControllerRevision's own editor.
  - Roll Back… (`k8s.resource.rollBack`) is a command of the three kinds in the row's context menu, in the full page's action row beside Restart and in the inspector's More menu, not pinned, and it needs the patch permission.
    It reads the revisions, offers them in a quick pick newest first, each with its number, images, change cause and age, the current one disabled and the cursor on the second-highest number, which is what `kubectl rollout undo` takes with no revision named ([ReplicaSets](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/kubectl/pkg/polymorphichelpers/rollback.go#L229-L247), [ControllerRevisions](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/kubectl/pkg/polymorphichelpers/rollback.go#L463-L467)), and opens the rollback's tab for the one chosen; a row's Roll Back to This Revision… opens the same tab.
  - The rollback's tab (`diff/rollback`) asks the core for the dry run as it opens, as an apply's preview does, and says what it shows: the live workload against rolling back to revision N, the result of the dry run on the space.
    Its bar holds Roll Back (`rollout/diff`), which plans the preview it shows by its id, so the plan sends exactly that diff and, where the context asks, asks once (6.4), and the undo is the operations service's own.
    The tab goes once the plan is done and stays as it was where the gate refused the plan.
    After any other end of a plan, the confirmation dismissed or a plan or a run that failed, the tab asks a fresh dry run, since the plan may have taken the preview it showed: the person sees what a rollback would do now, or why it cannot.
    A plan that ended before it took the preview, as when the person dismissed the question of what a context nobody marked is, took nothing, and asking again is then harmless.
    The core keeps one preview for an object, so the tabs of one workload replace each other's: the older says that a newer preview took its place and offers Preview Again, with no Roll Back.
    The server's warnings stand over the diff.
    A workload that already runs the revision's template says so and offers no Roll Back, and a refusal takes the diff's place with its code, with Preview Again where it says the workload or the revision moved (`action.object-changed`, `action.revision-gone`), the Deployment is paused (`action.paused`), which a resume lifts, another preview took its place (`bus.preview-replaced`), or the context got other clients while it waited for its credential (`credentials.replaced`, 3.2).
    In a read-only context the dry run and the diff work and Roll Back is refused by the gate; where a policy file holds the lock, Roll Back is not offered.
  - Compare (`diff/revisions`) reads the two revisions' pod templates once, as a rollback would write them, older on the left, with a bar that names both by number and the workload.
    The numbers come from the workload's history and only label the diff, which shows as soon as the comparison answers; without them, or when their read fails, the bar names the revisions by their objects and nothing else says so.
- **The full page.**
  An object editor draws the full page once it is 900 px wide, measured on the editor itself since the editor area can be split, and keeps it down to 884 px so that a width on the boundary does not flicker; narrower, it draws the inspector's layout and shares the inspector's folds.
  - It is one column under the same header and views: the space's name leads the second line in its context's colour, `prod-eu › auth › Deployment auth-api`; the row of actions holds every verb of the kind in its groups with Delete set apart at the far right, where the inspector keeps its pinned verbs and More; the vitals strip is the inspector's.
  - Every section is open but Metadata, until the person folds or opens one, and those choices are kept per kind apart from the inspector's; a section that holds a finding opens over what was kept, as in the inspector.
  - Property rows run in two columns, each a label of 112 px and its value, 12 px apart, a long or plural value taking both; a pod's containers sit as two cards side by side.
- **Closing a tab.**
  When an editor that opens, closes or moves, or a space that shows, drops the keyboard focus to the page, the active group takes it, and the active editor its own where it has something to hold it, a text editor or a list's grid, so a key such as ⌘S, ⌘Z or `j` still reaches an editor, unless an agent's open holds the keys (below).
  A person's close is `Editors.dismiss`: a tab's X, a middle click, ⌘W and Close Editor, Delete or Backspace on a focused tab, which dockview 8.9.1 would otherwise close itself ([`_closeTab`](https://github.com/mathuo/dockview/blob/v8.9.1/packages/dockview-core/src/dockview/components/titlebar/tabs.ts#L769-L804)), the Close Terminal… and Close Shell… picks, and the Close button of a port-forward tab whose forward is gone.
  None of them closes a permanent editor, the space's home: `Editors.dismiss` and `Editors.close` leave it, and the dock stops dockview's own close of it on Delete and Backspace.
  It keeps the editor for Reopen Closed Editor (below), and when it takes the panel's last tab the panel hides (4.1), and the focus, where the panel held it or it had fallen to the page, goes back to the last element outside the panel that held it, else to the editor area's active editor.
  Quick access, dialogs, menus and toasts give the focus back themselves, so none of them is that element; a dockview floating group, also a `role=dialog`, can be.
  Delete or Backspace on a focused tab with others beside it in its group focuses the tab dockview would have, the next, else the previous, so the next key stays in the strip; ⌘W leaves the focus to the editor that becomes active.
  The app's own close, `Editors.close`, as when an apply's diff gives way or a removed forward's tab goes, hides nothing: where the editor it closed held the focus, the area's active editor takes it, or the editor area's when the panel has none left, and while a maximized panel covers the editor area nobody does, and the focus stays on the page.
  An open that the person asked for, from quick access, a button or a command, gives the editor it opened the focus from whatever held it, an editor on screen in another group included, except a field outside the editors.
  One that arrives on its own, such as the diff of an answer or an object that a plan made, and the side bar's, whose list goes on with its keys, take it only from the page and the dock's own elements, never from another editor or from anything outside the editors (`preserveFocus`).
  An agent's open while the window has the focus takes it from nothing: `Editors.add` puts its editor as a tab that is not active in the active group of its space's area, and where that space does not show, or its group on screen holds no tab, as in a space of several contexts, keeps it, in memory only, until the person shows the space or opens an editor in that area (6.6).
  One while another app has the focus shows its editor, its space selected and its tab active, and gives no editor the keys: where the open or the space it shows takes away the element that held them, they stay on the page, where no bare key and no key of an editor's or a list's scope runs, only the window's own keys such as ⌘P or ⌘W (`Editors.holdKeys`, 6.6).
  Until the person presses a key or a pointer button in the page, the editors registry chooses no editor for the focus, whatever asks: an open, a close, a space that shows, a part that hides, and quick access or a dialog that closes, as an approval ask withdrawn while the person is away does, so a focus that falls to the page stays there.
  That is one of the two places where the registry gives the focus; the other gives it back to the element that quick access or a dialog took it from (`Editors.returnFocus`), and does so while the keys are held too, an editor's element included, as that is where the person left the keys.
  An editor that was asked for the focus before the hold and takes it once its view is drawn, as a list whose rows had not come, still takes it then.
  A hidden or covered part loses its height and not its elements, so it would keep the focus it held, answer Tab, and take back the focus that quick access or a dialog gives back, and the keys would go on to what nobody sees.
  The side bar is not there while it is hidden, and hands the focus it held on as it goes, as a control does that leaves with what it was for, such as Lock now with its unlock, or as the window's top row narrows (`useHandOnFocus`).
  Such a part is `inert` from the moment the layout's state changes, and the focus held inside moves just before to the active editor of the area the person works in, the editor area or the panel while it covers it, or off the page when that area has none: a maximized panel with nothing open leaves the page without a focus, since the covered editor area is inert and refuses it (the mock in Chromium and WebKit, 2026-11-09).
  What quick access or a dialog took the focus from gets it back when it closes, or the editor area's active editor does when that cannot take it, or the panel's when the editor area is covered or has no editor, so a closed dialog or an Escape leaves the focus on the page only where no editor can take it.
  A space shown with a maximized panel gives the focus that fell to the page to the panel's active editor once its dock is attached, since the covered editor area refuses it; a shell tab whose terminal is not on the page yet takes it when its view puts the terminal there (the mock in Chromium and WebKit, 2026-11-09).
  A list that asked for the focus before its grid mounted, which is after its resources arrive, gets it when the grid mounts, unless the focus has moved on by then or the list closed (the mock in Chromium and WebKit, 2026-11-09).
  While a maximized panel covers the editor area, Close Editor and the other editor commands act on the panel's active editor whatever has the focus, so ⌘W never closes what nobody sees.
  A panel shown again gives the focus to its active shell tab, unless quick access is open, which stays on screen and keeps what is typed; a dialog needs no such rule: with the rule taken out, a confirm dialog kept the focus and the shell received nothing (the mock in Chromium and WebKit, 2026-11-09).
- **Clicking a tab.**
  A press of the left button on a tab, in the editor area and in the panel, shows its editor and gives it the keyboard focus through the editor's focus target (`Editors.focus`), whatever the editor is.
  VS Code's tab does that on mouse down: it [opens the editor with `activation: ACTIVATE` and without `preserveFocus`](https://github.com/microsoft/vscode/blob/1.145.2/src/vs/workbench/browser/parts/editor/multiEditorTabsControl.ts#L1085-L1144), the group [activates itself](https://github.com/microsoft/vscode/blob/1.145.2/src/vs/workbench/browser/parts/editor/editorGroupView.ts#L1241-L1298), and the [pane takes the focus](https://github.com/microsoft/vscode/blob/1.145.2/src/vs/workbench/browser/parts/editor/editorPanes.ts#L262-L269).
  A press on the empty part of the strip does not leave the focus where it was: the group's [title container](https://github.com/microsoft/vscode/blob/1.145.2/src/vs/workbench/browser/parts/editor/editorGroupView.ts#L511-L537) gives it to the group's active editor, a task after the press, since the browser moves the focus to what was pressed after the press's listeners ran.
  Where the editor of that group already held the focus, the focus stays; where it was elsewhere, it comes to the editor of the group pressed.
  A press on a button, such as a tab's X or an action, and one of another mouse button take none of this, and a preview tab stays a preview.
  Dockview activates a tab a frame after the press, and the press left the focus on the tab, so the keys of a terminal or a shell went nowhere (the mock in Chromium and Playwright's WebKit, 2026-11-11).
  Every editor registers what takes its focus while it draws it, one target at a time by the editor's URI (`Editors.focus`), and the registry asks for it as the editor opens and as its tab is pressed, since the keys of an editor's scope hold only while the focus is inside the element the scope sits on, and an editor with no target would leave it on dockview's container around the editor.
  What takes it is the editor's own: a list's grid, a logs tab's lines, an object page's scroller, or its text view on its YAML tab, a text editor's Monaco view, a terminal's xterm once it is on the page, the image's field of a debug container's form, and, where an editor has nothing of its own, its root, as a forward's, a release's, a diff's, the Agents page's and the view of a shell or a terminal that nothing started.
  A target drawn after the request, as a forward's root before the core has answered, takes the focus only if what held it at the request still does, and a request for an editor that closes goes with it, as does its target, so a tab that closes and opens again in one act takes the focus in the new one.
  A target says when it cannot take the focus yet, and the request then waits for the next target that can: a shell's or a terminal's cannot until its xterm is on the page, nor can the root of one that nothing started once Start or Restart has begun its session, so the request waits for the xterm and does not end on the root.
  A press inside an editor keeps the keys of its scope too: the element the scope sits on is focusable (`tabIndex={-1}`), as the list editor's wrapper and its details, the roots of the object page, a release, a forward, a logs tab, a shell, a terminal and a settings file, so that the press on a text there, which the browser answers by focusing the nearest focusable ancestor, ends where the keys hold.
  The text editors of a draft and of a new manifest have no scope, and a press on a bar of theirs leaves the focus on dockview's container, where no key depends on it.
  `packages/kube/src/editorFocus.test.tsx` opens each editor that kube and the workbench register, with a shell and a terminal that nothing started, then blurs the focus and activates the editor, then, where the editor has a scope, presses a text of it as the browser does, and after each step holds that the focus is inside the content of the editor's group and that a key of the editor's scope holds, where it has one, so an editor added without a target fails it; it also starts a shell and a terminal that nothing started and holds that the focus ends in xterm, and that a release open in a Helm list's inspector leaves the list's focus on its grid.
- **A tab's tooltip.**
  An editor's descriptor gives its tab a `tooltip`: where the editor's subject is, in one order, context › namespace › kind › object, as `prod-eu › payments › Pod › auth-api-7f9c8d6b5-h8lbx`.
  A list's reads its context, its namespaces or `All namespaces` unless its kind is cluster-scoped, then its title; an object's, a logs tab's and a shell's their object's path, a shell's then its container and a debug container's then `debug`; a forward's its target's path, then its port; a draft's the path of the object the agent proposes to change or to make; a diff's the path of its object, manifest or draft, or both sides of a comparison with `↔` between; a terminal's and a new manifest's their space's context.
  The context is the one of the tab's own space, which its URI names, whichever space shows, and the tooltip is asked for each time it opens, so a scope changed meanwhile reads as it is.
  It stays shut while a button is down on the tab, since a press held past its delay starts a drag, takes no pointer, so that it never lies where the tab is dropped, and keeps its delay after such a press.
- **Reopen Closed Editor.**
  ⇧⌘T, in the palette and the File menu, brings back the last editor the person closed in the active space, of either area, that is not open again; the app remembers the last 20 editors a person closed, of every space, until it quits.
  An editor's descriptor says with `keep`, as it is closed, how it comes back: a logs tab with its pods and containers, its range, level, filter and search, wrap and timestamps, but not where it stood; a shell or a terminal, which cannot be restored, with a new session at its URI, started as a new one is (4.6); any other editor by opening its URI again.
  Reopen Logs, which the empty panel offers (4.1), brings back the space's last closed logs tab the same way.
- **An editor off screen has no Monaco view.**
  Behind another tab of its group or under a maximized panel, a YAML editor, a diff or the editor of a settings file disposes its view.
  A YAML editor's model, cursor, scroll and undo stay in the working-copy service, and a settings file's in the user-files service, until it shows again; a diff's models go with its view, and `DiffView` keeps its view state (cursor and scroll) in a ref for the next one.
  [`CodeEditorWidget`](https://github.com/microsoft/vscode/blob/6a598d4a13031703d483d103c1d934a36ad27971/src/vs/editor/browser/widget/codeEditor/codeEditorWidget.ts#L1954) sends a typed character through a command that goes to the [first view that says it has the text focus](https://github.com/microsoft/vscode/blob/6a598d4a13031703d483d103c1d934a36ad27971/src/vs/editor/browser/services/abstractCodeEditorService.ts#L104), and WebKit, which has no `EditContext`, fires no blur on a focused element that leaves the page (measured with Playwright's WebKit on the mock, 2026-11-09), so a hidden view went on taking the keys typed into another.
- **Working copies.**
  A YAML editor that the user has changed holds a working copy based on the opened `resourceVersion`.
  - The service is keyed by the editor's URI and holds the object as opened (`base`), the `lock` an apply is held to, the object at that lock after "Keep mine" (`locked`) and the text.
    A text that is the object again ends the copy.
    An agent's draft (6.5) is the exception: its copy is made as the draft opens, stays whatever its text says, and goes once the draft has ended and no editor shows it.
  - A dirty editor pins its tab and marks it, and the live object does not overwrite its text, so the object stays followed on the other views while the copy lives.
  - The copy stays on screen while the object is gone, cannot be read or has yet to come, as from the cluster its context names now, with why in its bar where there is a reason.
  - When the live object changes underneath, the editor shows "changed on server" with Compare, Reload and Keep mine.
    An agent's draft's editor says the object changed after the agent read it, and offers Keep mine and Dismiss Proposal, which ends the draft, but no Compare or Reload.
    It compares the live object with `locked`, else `base`, without `resourceVersion` and `generation`, and without `status` where the resource has the `status` subresource, so a controller's status write raises nothing.
  - Keep mine sends the old `base`, the new `lock` and `locked` (`OpenedEdit`), since diffing against the new live object would revert the other writer's change.
  - Save runs the apply flow (6.5): the text is parsed with the `yaml` package at version 1.1, set to read what kubectl reads, which is the one dialect, and a text of several documents is refused, since the engine previews one object at a time.
    kubectl reads a manifest with sigs.k8s.io/yaml v1.6.0 over go.yaml.in/yaml/v2 v2.4.4, which Kubernetes v1.37.0 pins ([go.mod](https://github.com/kubernetes/kubernetes/blob/v1.37.0/go.mod)).
    The rule: every text reads as kubectl reads it or is a parse error at its line, and every value the writer writes reads back equal in the webview and in kubectl, so that an object the cluster holds always opens and reads back.
    A refusal costs a person a pair of quotes, and a wrong value costs a live object.
    Dates, sexagesimal numbers (`22:22`), sets, ordered maps and binary are no types there, so `2024-01-01` and `22:22` stay strings, as keys too, and `0o777` is `511`.
    Whether a plain scalar is a number is decided by the rules of `resolve` in go.yaml.in/yaml/v2 v2.4.4 (`resolve.go`), which `goNumber` follows.
    What JSON cannot carry through the IPC is a parse error at its line: `.inf`, `.nan`, an integer past 2^53, negative zero.
    An integer past 2^53 in a live object shows rounded in the editor, as it reaches the webview through JSON; an edit that would send it whole is refused (6.5).
    So is a key that is empty, not a single value, or a float, which kubectl names at 32 bits.
    So is what Twigo does not read: a tag (`!!set`, `!!omap`, `!!binary`, `!!float`, `!!int`, `!!timestamp`, a local tag), a directive, an anchor outside `[0-9A-Za-z_-]`, an alias with no anchor or inside its own anchor, a merge of something else than maps.
    A key JSON makes one of two (`1` and `"1"`, `y` and `true`) is refused, since kubectl takes the last of such keys or, over a Go map, a random one.
    Where the two scanners read a text apart it is refused too, each named at its line.
    A merge whose result depends on where it stands is one: a key set before the `<<` that also sets it, or a second `<<`.
    So is a tab that starts a line or follows a block indicator, a control character, and a BOM past the first character.
    So are U+0085, U+2028, U+2029 and a lone CR, which are line breaks to kubectl and text to the webview.
    In double quotes `\/`, a surrogate escape and an escaped line break are refused.
    So is a key that spans lines or whose `:` is not on its line, and a `?` whose `:` is not in its column.
    Inside `[ ]` or `{ }`, so is a plain scalar that spans lines, holds a `?` or starts with `:`, and a key whose `:` touches the next indicator.
    An empty document before the object is refused, as `YAMLToJSON` reads only the first.
    Lines of spaces are refused in a block scalar with an indentation indicator, or at the end of a text with no final line break.
    The writer quotes what would read as something else, a key named `<<` among it, uses double quotes where the block form cannot carry a string (a line that starts with a tab or holds only spaces, a string that starts with a line break), escapes U+0085, U+2028, U+2029, DEL, C1, U+FFFE, U+FFFF and a BOM, and writes an integer past 2^53 as an exponent.
    `packages/kube/test/k8s-yaml/` holds the check, recorded from Go (`node record.mjs` there): what Go made of 897 texts, and that it read back 9,781 written values equal, and a Vitest test fails on any difference and lists each refusal with its reason in `refused.json`.
    As recorded on 2026-11-08: no difference, 524 texts read alike, 218 refused by both, 155 refused here that Go reads (duplicate keys, float keys, integers past 2^53, the tags and the line breaks above).
  - When the plan of an apply is done the copy ends, but its text stays the editor's until the live object differs from the one the copy was based on, or locked to, compared as "changed on server" is, so that the editor never shows the object as it was while the new one comes by its watch.
    A status write does not end it, as it moves the `resourceVersion` without changing the object; the object equal to the `result` of the preview that was applied does, so that an apply that changes nothing in the object holds nothing for good; typing or closing the editor does, and it is never written to the state.
    A Secret's text is not held at all: its values are masked to their sizes, so a value rotated to one of the same size would leave the object looking as it was, and the typed plaintext on show.
    An agent's draft's editor closes instead, as the apply ended its draft, unless the person typed while the plan ran: that text stays to be read, and nothing of it can be applied.
  - Unsaved working copies survive a restart (backups per space, one key `edits/<URI>` of the space's state for each copy), each written a pause of 300 ms after its last change, so a save writes the one copy that changed, and a copy that ends takes its key away (`Backups` in `packages/workbench/src/state`, which the settings files' copies use too, 4.8).
    An agent's draft's copy is no backup's, since the core's draft does not outlive the app.
    A copy that does not read is left out and costs the space's other copies nothing.
    A space's backups are taken up when the space appears and before the first copy is made in it, so one that was hidden when the app started (its context missing from the catalog for a while) keeps them.
    A Secret's never is: not an object of the `secrets` resource, not the text of any editor that mentions a Secret, since a Secret's manifest can be pasted into another object's editor, and not a new manifest that does not parse, or whose kind is empty or any prefix of `Secret` in any case, since the values may be typed before the kind, which is `Sec` on its way to `Secret`.
  - Closing an editor keeps its copy, which the tab shows again when the object opens anew.
  - An object that is deleted, or that the cluster cannot be asked for, leaves the YAML tab its editor while a copy exists, on the object the copy was based on, with a bar that says why the object is not there.
  - The diff against the server, like the diff of two objects, follows the object itself rather than what its editor last saw, so it holds after a restart and when the editor's tab is closed, and it tells the copy what it read, so that Keep mine from it locks to the version it shows; a diff of two objects says which of them it cannot read, and that a Secret's values are hidden as their sizes.
    A side that the object changes under updates in place and keeps the cursor and the selection of whoever is reading it.
  - The workbench's buffers (`EditorBuffers`) keep each shown text editor's Monaco model, which holds its undo stack, and the cursor and scroll of its view, by the editor's URI, so they survive a switch between Overview and YAML; the settings files' editors keep theirs there too (4.8).
    They go when the editor closes, the copy staying as text; a text that comes from outside, the live object once a copy has ended, replaces the model's and leaves the cursor and scroll where they were, and clears the undo stack.
- **Overview.**
  One document per object, described in Rust by `twigo-describe` and rendered alike by the drawer, the Overview tab and MCP's describe-style summaries (6.6) ([research](research/details.md)).
  - Its `header` holds what the page says around the name (above): `owner`, the controller at the top of the object's owners; `node`; `created`, which gives an object opened with no list row its age; `generated`, where the generated part of its name starts, as a list row's does; `printed`, the cells the server prints for it in a list, from which the page takes its pill's word; `sentence`; and the `vitals`.
    A pod's describer names its controlling ReplicaSet or Job as a need, for its owner to be the Deployment or CronJob above it.
  - Sections have ids and an order, the object's state first: Diagnostics when something is wrong, then what a triage of the kind reads, down to how it is configured and what it is, as data of the kind's layout in `twigo-describe`, but for a Deployment's What changed, which names the revision it runs and what that changed, and so leads:
    - a pod: Containers, Events, Conditions, Placement, Storage, Configuration, Metadata;
    - a Deployment: What changed, Diagnostics, Rollout, Pods, Events, Conditions, Pod template, Strategy and scaling, Metadata;
    - a StatefulSet and a DaemonSet: Diagnostics, Rollout, Pods, What changed, which is only who wrote the template, then Events, Conditions, Pod template, a StatefulSet's Volume claims, Strategy and scaling, Metadata;
    - a node: Capacity, Conditions, Pods, Pod resources, Events, Taints and labels, System, Resource slices, Metadata;
    - any other kind: its first section, Conditions, its other sections, Events, Metadata; the first section of a Job, a CronJob, a Service, an Ingress and a claim is named after the kind, `Job`, `CronJob`, `Service`, `Ingress` and `Claim`.
  - A thing is said once: no section of a pod, a Deployment, a StatefulSet, a DaemonSet or a node is named after the kind, and a pod's node, addresses, class, priority and scheduling rows are in Placement, its volumes in Storage, its policies and service account in Configuration, and its phase and readiness, which the pill and the vitals hold, are not rows at all.
  - Each section says what it holds before it is opened, and whether it must be:
    - `summary`, a line of text and times that keep counting at its header's end, such as `3 of 5 ok`, `2 volumes · 1 claim` or `1 warning · BackOff ×5`, naming the finding where one is about the section;
    - `tone`, danger or warning where it holds what is wrong, which its header marks with an edge;
    - `fold`: `open` for the triage set, Diagnostics, a pod's Containers, a workload's What changed, Rollout and Pods, a node's Capacity, the first section of a kind whose layout names none, and Events while one is a warning; `finding` for a section that holds something wrong that the Diagnostics section does not explain, which opens over what the person last chose; `folded` for the rest.
  - Each section holds blocks from a closed set (fields, diagnostics, tables, conditions, containers, data keys, live lists, events, a tree, a Deployment's replicas, a Deployment's two newest revisions), which the webview renders with a switch that lint holds exhaustive.
    - A field has `default` where its value is the cluster's own (a pod's Priority 0, its Service account `default`, Restart policy `Always`, DNS policy `ClusterFirst`, Termination grace 30 s, Scheduler `default-scheduler`, a container's image pull policy where it is the one the API server gives that image), and the section hides such fields behind their count.
    - A condition has `explained` where a finding already says why it is wrong, and then shows only as its chip.
    - An event list has `listed` once the events have been listed, so that an empty one means there are none, and the Events section's line says nothing until then.
    - A Deployment's Rollout section is its `replicas` block, from the ReplicaSets the describer already lists: the Deployment's desired count, and for each ReplicaSet that has pods or wants them, oldest revision first, its revision number, a link to it, and its pods ready, not ready and wanted and not yet made, with the tone of those not ready, a warning, or a danger where the finding about the rollout is one or one of its pods fails, and how many of those not ready fail (`crashing`).
      The webview draws a bar of one segment for each pod, grouped by ReplicaSet with the newest revision last, an empty segment for each pod wanted and not made, and a line for each ReplicaSet, the newest first, `revision 4`, its link and `0 of 2 ready` in its tone, with `, 2 not made yet` after it where the ReplicaSet wants pods it has not made and ` · 2 failing` where some of its pods fail, then `5 desired` where the ReplicaSets' pods add up to another number than the Deployment wants, or where it wants none.
      Past 30 segments each run of a tone takes its share of the width; the bar is hidden from a screen reader, since the lines say the pods of each ReplicaSet that it draws, ready, not ready and not made yet, and the tone of those not ready is the line's colour only.
      Where the ReplicaSets cannot be listed the section is the Deployment's own counts as one field, and says why.
    - A Deployment's What changed (3.6) is rows, then the `revisions` block, then rows: `Revision`, `When`, `Written by` and `Changed`, which lists up to six fields as paths of `spec.template` and says how many more there are, where an image changed with its two references, `…containers[api].image: checkout-api:3 → checkout-api:4`; then the block, which names the newest ReplicaSet and the one before it and is absent from a first revision; then `BackOff`, `×14 · 2 pods · last 3 m ago`, or `none left · 2 pods restarted 12 and 9 times`, or, where the person may not list events, `events not read: ` and the refusal, and `Limits`, which says that managedFields keep each manager's last write, and that events live an hour where the section says a BackOff of events it read.
      The webview draws the block as Compare with Previous, the command of a History row, which opens the diff of the two ReplicaSets, and Roll Back…, the workload's own, whose list starts on the previous revision (`rollout/changes`, 5.1), in the section's body; a filter keeps them beside a row that matches, and counts them as none.
      A StatefulSet's and a DaemonSet's section is `Written by`, a line for each writer, and `Limits`.
      The image tag is no row of its own: the Pod template's summary holds it at all times while the template runs one image, and What changed's `Changed` names it where it changed.
    - A value of `spans` is text and times in one line that keeps counting, as `code 1 (Error) · 11d ago`.
  - The core says what is wrong, and the webview how it looks ([decision](decisions/object-page.md)).
  - A section's header is one toggle of 24 px: the chevron leading, the title strong at 13 px and weight 600, and its summary at the end in the support role, cut before the title is; the tone is a 3 px edge at its left, as a problem row of a list has; the header of the section whose content is at the top sticks under the views while that content scrolls; and ⌥-click folds or opens every section.
    There are 24 px above a section and 8 px under its header, and 4 px between two folded ones.
    A section opens as its `fold` says until the person folds or opens it, and that is kept per kind while the app runs, a `finding` over it; the person can still fold a finding's section for the object they folded it in.
    The fields a section hides behind `5 defaults` show, in the support role with a `default` tag, once the person reveals them, which is kept per kind too, and `Hide defaults` folds them again.
  - `/` while an Overview holds the focus opens a filter at the end of the views row, or on a line of its own where the row has no room, `Filter this Pod`, in the list's syntax (`!not`, `/regex/`), by the one matcher the list's text filter has, `parseText`, which it and Rust's `TextFilter` hold to `text-cases.json`.
    It matches section titles, labels, values and the rows of a container's groups, the hidden defaults too, since a filter shows what a fold hides: a section with a match opens, the others and the rows that do not match hide, and the row says `3 matches in 2 sections`.
    Enter moves the focus to the first match, Escape clears the text, and the folds the person had come back.
    The filter's text, and where the page was scrolled to, are kept by the editor's URI, the list editor's for the inspector, so that moving to another object of the kind leaves the text where it was and the section that was at the top at the top, at the same offset into it.
  - Values follow rules in one place (`stacking.ts`, `labels.ts`, `image.ts`):
    - the property lists of a page read one label column of 112 px, in which a label wraps, so values share one axis, except a container's environment and mounts: keys and paths in the monospace, they keep a column of their own up to 14 rem, which cuts what does not fit;
    - a value that is long or plural takes the page's width under its label: labels and annotations, lists, and text or code of more than 40 characters or with line ends;
    - labels draw as lines, `key=value`, the key's domain prefix quiet, three shown and then `Show all 9`, a value of more than two lines folded to two and the `last-applied-configuration` annotation folded from the start;
    - an image's registry and path are quiet before its name and tag and a digest is folded to its first four hex digits, the copy icon giving the whole reference;
    - an object's name is cut in the middle, with its whole text in its tooltip;
    - prose is at most 640 px wide, in the inspector as on the full page, three lines and then `more` (`Prose`, `max-w-160`);
    - a time is an age, its moment in the tooltip and in what copy gives, and an empty value is a dash in the quiet role;
    - a 12 px copy icon lies at the end of a row on hover or while the focus is within it, and is out of the Tab order.
  - Core kinds get describers (Pod, Deployment, StatefulSet, DaemonSet, Job, CronJob, Service, Ingress, Node, PVC, ConfigMap, Secret): at least what `kubectl describe` prints, plus a Diagnostics section when something is wrong, or where a workload's pods were not read.
    A describer names the objects of other resources it reads, such as a Deployment its ReplicaSets, a pod its controlling ReplicaSet or Job, a Service its EndpointSlices or a node its pods, and `twigo-core` follows them through the hub while the object is open, on every view.
    The page of a Deployment, StatefulSet, DaemonSet, ReplicaSet or Job also reads its namespace's pods through the hub's join while its Overview is asked (3.6), and tells its describer which of those of its object and of its object's ReplicaSets fail or wait by the uid of their controller (`twigo_describe::Controlled`, from the index of 3.4), a Deployment's also the uids of the others; it knows none until they are read.
    It tells it nothing of the pods until what the join reads, the pods and for a Deployment's and a ReplicaSet's page their namespace's ReplicaSets, has listed or been refused, and leaves out of the pods that fail one that its ReplicaSet replaced (3.4), so it says what the lists do and shows no failure for the moment before the ReplicaSets are read.
    Where the cluster refused the pods or the ReplicaSets, or the join's opening panicked, it tells the describer why instead, and the Diagnostics section says it as a field, as the Overview says the other reads the cluster refused, in the list's words: `Pods`, `not read: You may not watch pods.`; the header's sentence and the other sections say what they did without the pods.
    The field is left out where a need the describer prints when it is unavailable carries the same refusal, as a Deployment's page whose ReplicaSets are refused says it in its Rollout section, `ReplicaSets`, `You may not watch replicasets.apps.`, so the page says it once, as the home leaves out its pods-unread line where the status says the same refusal (4.1); it stays where nothing else says it, the pods themselves refused, or a refusal that only the Deployment's BackOff events share, which are said only beside its pods.
    A Deployment whose ReplicaSet has pods that fail says it in a Danger finding about its Rollout, `Revision 4 crashes on start` by the Status the pods print, from the one table of Statuses that the home's titles read too (`twigo_kinds::pod::failure`), whose detail counts them, and in the header's sentence in place of the rollout's, `Revision 4 crashes on start; 3 of 5 pods still run revision 3.`.
    The sentence counts the pods that run, those of the crashing revision too: `4 of 5 pods run.` where it has ready pods itself, `still run` only for an earlier revision, `run revision 2.` for a newer one, and `no pod runs.` where none does.
    A StatefulSet, a DaemonSet, a ReplicaSet and a Job whose own pods fail get a Danger finding that says how many and the Status most of them print, `2 of its pods print CrashLoopBackOff`, which a Job that ran to completion does not, since the pods of its earlier tries are left, nor a Job that failed, whose own finding says why and leads its header.
  - Conditions are chips, a mark in the condition's tone, its type and its age, with its status, reason and message in the tooltip; a wrong condition that no finding explains says why in a line below, once for the conditions that say the same.
    Events show the newest three, warnings first, then `All 23 events`, which opens the Events view; under the page's filter they show every event it keeps and no link.
  - A container's card shows its name, role, state and restarts, its ports and image, how it ended, and its CPU and Memory.
    - A container terminated now says `Exited` with its code and age, since its state already says why, and an earlier termination says `Last exit` with its reason, as `code 1 (Error) · 11d ago`.
    - Each of CPU and Memory is one line, the figure, a meter and its share, as high as a text row and in one form whatever it has to say, so that no answer moves what is below it.
    - What else `kubectl describe` prints of it, its environment and its mounts folds into one line of counts, `Details 4 · Env 5 · Mounts 1`, whose groups open in place; Details holds when it started, the last termination's message, requests and limits, command, arguments, working directory, pull policy, probes, security and the image and container IDs.
    - However an ephemeral container stands, the pod is none the worse, and it is listed until the pod is deleted, so its state has the neutral tone and counts as no failure.
    - The state the IPC carries says in `running` whether the container's process runs, set where its status has `state.running`, which the details read for Shell and Attach (4.6).
  - A pod's and a node's Overview also show what the object uses, from the poller's sample (3.6).
    Usage is not part of the document but of the object's batch beside it, with a dirty flag of its own, so a new sample describes nothing again; the webview asks for it while the Overview is shown in a visible window, under the gate a list reads its metrics by (4.4).
    Each container that has a sample comes against its request and limit, the pod's own against the sums only where every container counted has them, and a node's against its allocatable.
    A pod's total is the CPU and Memory cells of its vitals (above), each container's the lines of its card, and a node's a Usage section after its Diagnostics, as meters against what it can allocate.
    A measure is held against what a node allocates, else a container's limit, else its request, whose mark its meter carries; the percent is kubectl's, truncated and past 100 where it passes, and from 10,000 % a share reads `>9999%` with the exact share in its tooltip.
    A node's meter is 11 rem wide at most, so a wide editor does not stretch it, and a quantity's unit is quiet beside its number.
    Against a limit or what a node allocates, 90 % is a warning and the limit an error, in the meter and in words.
    A row without a sample says no data yet, never zero, and a Metrics API that does not answer or may not be read says so in place.
    The usage comes with the Overview once the context's discovery is known, and in a later batch before that, which the usual order of events, resources first, makes rare, and a usage that has `waiting` draws its rows at their height: a node's meters, a container's line with an empty meter, a vitals cell as a dash that says it waits for the first sample, and the answer fills the same rows.
    A container has a line where the usage names it or its state says it runs, so a finished init container has none and a running one the usage lacks says no data yet; the webview guesses nothing from discovery, which lists no resource of a stale API.
    Without a usage in the batch a node has no section, a pod's containers no lines and its cells a dash.
    The webview remembers nothing of what the Metrics API said and draws the usage it is sent: the core says a refusal with the Overview where it remembers one for the scope (a namespace of pods, or the nodes), and keeps an object's last figures while its scope is asked anew, so a tab that returns or a document shown again does not blank what it shows (3.6).
    A usage that says `absent`, once the context stops serving the resource, withdraws the figures as if none had come, until a later batch brings one.
  - Any kind, CRDs included, gets a generic overview: a Summary of the cells the server prints for it, its spec, its other top-level fields and its status as trees of their keys, its conditions as chips (below), events and metadata.
  - A workload's pods, a CronJob's jobs and a node's pods are live resource tables inside the Overview, run by query views: a workload's by the uids of what controls them, a node's by a field selector.
    They draw as a list does (4.4): their columns of priority 0 give way by their measured width, and their rows come in the order the core gives; a click or Enter on a row opens its object in a tab of its own.
  - Extensions add declarative sections per GVK (5.4), and replace a core section only by naming its id.

### 4.4 Resource tables and the keyboard

- Columns come from the Table `columnDefinitions` (priority 0 by default, wide on toggle), plus Namespace unless the query names one namespace; a space of several contexts adds Context (7.2).
  Pod and node lists of a context that serves the Metrics API (3.6) also get CPU and Memory, of priority 0, just before the Age column, whose cells are numbers the webview prints as kubectl does.
  Each kind keeps a preset for every space: the columns the user showed or hid by name from the head of the actions column (a column nobody chose for follows its priority), the widths they dragged or fitted, and the column the rows are grouped by.
- What a column does is data in `packages/kube`, a rule by kind, then by name, then by `group/resource/column`: its cell, starting width, alignment, whether its text cells are secondary and read in support, whether rows group by it, which way its first click sorts, the tone of its abnormal values, where it goes as the list narrows, and whether a hovered row's icons may lie over it.
  Columns keep their widths, numbers and ratios aligned to the end; a double click on a header's edge fits the column to what it shows, and never under the room its pods' shares or its track take while it shows them.
  A column of names or of plain texts grows from its width to what the texts it has drawn ask, up to 340 px and a name's to 200 px at least, while the list has free room and the user has not sized it, and is measured anew as the list's text, health, namespaces or grouping change (`packages/kube/src/list/mosts.ts`); a column that fills, an event's Message, takes all the room there is.
  What none takes stays free at the rows' end, before the actions, so a wide window leaves the columns beside the name they speak of.
  As a list editor's grid narrows these columns first give up what they grew, the name's down to its starting width of 160 px, beside the icon it may have; then columns leave one at a time, by their rule's drop order, until the rest fit ([decision](decisions/parts-give-way-by-width.md)).
  The pod list's order is Node, Memory, CPU, Age, Namespace and Context, Restarts, then Ready, which goes into Status and reads before its text, `0/1 CrashLoopBackOff`, in tabular figures as in its own column, giving it 24 px more, and Status last; Pods, which stands for both where the list is grouped by Workload (below), gives up its shares after Restarts, as a column that leaves does, and goes last.
  The tracks of CPU and Memory (below) leave both at once before any column, and their figures stay.
  A kind's health column always goes last, as a node's Status or a Deployment's Pods; among equals the right-hand one goes first, a column no rule ranks, as a Service's Type, goes before every ranked one, and the name column never goes.
  What shows is worked out from the widths in effect, the user's or the rule's, against the grid's measured width, so a width shows the same columns whichever way the grid came to it, and a wider one brings back the last gone first.
  A column that leaves is only hidden: the preset keeps the user's choices and widths, and a sort by it holds, with a note on the Name header that the column has no room at this width.
  A list inside an Overview draws the name and the columns of priority 0 and gives way by the same rule, by its measured width: those columns leave in the list's drop order until the rest fit, the name column never, and every column shows until the width is measured.
  A grid's first column stays at its left edge while the grid scrolls sideways, and only where it leaves the actions column its room beside it, so that it never lies over a row's ⋯ or the choice of columns.
- Cells read by what matters, data near-monochrome, in the text roles of 4.9:
  - a name reads in three parts (3.4): what comes before its generated part in content, the hash quiet, and the last segment, after the generated part's last `-`, in support; one that does not fit gives up the hash first, to its first character and an ellipsis, its trailing `-` going with the rest (`auth-api-7…x2kq9`), then the end of its first part, and never the last segment, which tells siblings apart; in the row under the cursor and in a selected one the name is strong;
  - a status shows a tone dot, its text coloured and at weight 600 when abnormal, the dot pulsing while the state is in flight (ContainerCreating, Terminating); the pods' Status column starts at 168 px, since `Init:ImagePullBackOff`, the widest of the statuses that fitted its former 160 px at weight 400, takes 166.2 px at 600 with its dot (Chrome on the mock, 2026-11-16);
  - a healthy value of a kind's health column, and of a pod's Ready, reads in support, so that only an abnormal one stands out: a pod's Ready and Status, a node's Status and a Deployment's Pods, by their column rules' `recedes`, and what a normal event says beside what a warning does; Name, CPU and Memory stay in content;
  - a ratio short of its total (Ready `0/1`) is pending, unless the row's status already carries a tone, so that a row raises one alarm; a pod that ran to completion, whose Status reads `Completed`, `Succeeded` or `ExitCode:0` as kubectl prints it, is short of nothing, since [`printPod`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/printers/internalversion/printers.go#L1086-L1089) counts a container ready only while it runs, so its Ready recedes as a healthy one does;
  - how an object's pods stand is one column, Pods (`packages/kube/src/list/drawn.ts`), in place of the Ready of a Deployment, a StatefulSet, a DaemonSet and a ReplicaSet and, in pods grouped by Workload, of the Status and the Ready:
    - a square for each pod up to twelve, those that fail first, then those that wait, the ready and the finished ones, and past twelve one bar as wide as twelve squares, 142 px, shared out among the four with none under 6 px ([decision](decisions/lists-by-workload.md));
    - beside it the exact number, ready of wanted, in the tone of the row's health and in support where it has none, so that no state rests on colour alone; a screen reader hears the number;
    - where the column has under 238 px, by its user or as the list narrows, the number alone;
    - a pod under its workload draws its Status there, after its Ready where it runs and is not ready, `0/1 Running`;
    - it sorts by Ready, has a width and a choice of its own, and the columns it repeats, as a Deployment's Up-to-date and Available and a DaemonSet's Desired, start hidden, as the filter then does not read them;
  - the list says `Pods not read` before its filter, and in the tooltip why, where it reads none (`joined`: past its share, said of the namespaces the list reads, which for all namespaces are those the person may list; or refused), and the namespaces whose pods it did not read, where it read the others (`refusedIn`);
  - restarts read as a count in a column of its own and how long ago the last was, the age growing from the moment the server printed it (3.4); a restart within the hour draws the count and its age in the warning tone, unless the row raises its alarm already, by its tone, or its pod ran to completion; a row's tone, whether it finished and whether its status is toned are decided once per row and set of columns, not by each cell (`decideRows`);
  - a CronJob's Last Schedule, an event's Last Seen and First Seen and a custom resource's `date` columns, the other columns that print a duration (3.3), grow from the same moment ([decision](decisions/printed-durations.md)), each cell drawn again only when its text or its tone changes, on the one timer of the page's ages; a cell with no moment to count back from, as a stamp that does not parse or a moment more than a second ahead of the clock, shows what the server printed, in the plain step;
  - Namespace and Context read in support, an age in content for its first ten minutes and in support after, and a zero count, an empty value and a quantity's unit (the `m` of `120m`) quiet;
  - figures line up in tabular numerals: a column of ratios, restarts, ages, CPU or memory, or one the server declares a number, and in any other column each cell whose text is figures or IPv4 addresses, since rows stream.
- Rows are 24 px with no line under them, under a 28 px header that keeps its line, as a group's header does; a caption is 28 px, and a second line adds 22 px.
  The batch's runs (3.4) say each item's height before it loads, so nothing moves as rows come.
  A row draws again only when what it shows changes: its data, its tone, its height, its level, whether it is open, its flash, its mark and whether any row is marked, the cursor, the first column's hold, its index, the columns, the template or the cell renderer.
  A scroll that keeps it in the window moves it as it is, and the owner's new handlers reach only the actions of a row that shows them.
- A failing or pending row is a band: a 3 px edge in its tone at its left and the tone over the row, 9 % for an error and 7 % for a warning, quiet reading as support on it.
  The pointer's hover lies over the band; under the cursor and on a marked row the selection's fill takes the band's place, since laid over the band it takes text in the tone below 4.5:1 in both themes, and support in the light one.
  The band carries over to the row's held first cell, its hover icons and a laid-over menu, as the selection's fill does.
  A list inside an Overview draws it too.
- Without a sort a list whose rows have a health stands worst first (3.4), under the captions Failing, Pending, Healthy and Finished where it has rows of two or more; a caption is no row, and the cursor passes it.
  A click on a header sorts by its column, a second the other way, and a third gives the list its own order back.
  A sort by a column that the grouping does not draw waits until it is drawn again.
- A row that fails or waits says why on a second line, once: the Status of the pod it speaks of in the row's tone, unless the row is that pod and says it already, and what that pod says, in the monospace face (3.4).
  The line starts under the name and runs to the row's end, lies inside the row's band, hover and selection, and is whole in a tooltip where it is cut.
- Pods are grouped by Workload unless the person chose None, Namespace, Status or Node in the Group menu, which the kind's preset keeps ([decision](decisions/lists-by-workload.md)).
  - A workload is a row over its pods, closed at first: its kind's icon, its name, its Pods and the sums and shared values of its pods in the list's columns (3.4).
    Its chevron, Right and Left open and close it; the chevron stands in the marks' column, as a group's header has its own, and a pod's name follows its kind's icon where no workload stands over it, so that names start at one place whichever way pods are grouped.
    A pod under it is named by what tells it from its siblings, says no Namespace, and has no band and no second line, since its workload says both.
    The grid is then a treegrid, a workload at level 1 and its pods at level 2.
  - A click selects the workload and shows its details, its keys, menu and icons act on the object it stands for, by that object's kind and its own access answers (5.1), and it takes no mark.
    A workload that opens no object, as the static pods of several nodes or a kind the cluster does not serve, opens its pods on a click and has no menu.
    Closing a workload over the selected pod selects the workload, so that no key acts on a row out of sight, and a workload that comes to stand for another object is selected no more.
  - Going to a pod (4.5) opens all the workloads its name brings until its row comes, and then keeps the one that holds it.
    While that one is a ReplicaSet, whose own workload the list may learn next, all stay open, until the person closes one or leaves the pod.
- Grouping by another column puts a header before each group with its rows and how many fail or wait; a click or Enter folds it, Left goes to it from a row.
  The groups a person opened or folded are kept per list.
- Events are a feed, newest first and without groups: Seen, Object with its kind's icon, Namespace, Reason with how often, `BackOff ×221`, and Message; Type and Name start hidden.
  A warning is lined, and its Message takes both lines; a narrowing feed gives up Namespace, Message, Seen and Reason in this order, and a warning then says its Message on its second line.
  A click or Space shows the event's details, and Enter or a double-click opens the object it speaks of, or the event's details where the cluster does not serve that kind.
- The last column is the row's actions: a ⋯ button on hover and on the selected row, and the same menu on a right click, from `resource/context`.
  Once the pointer has rested on a row for 60 ms, the first two verbs its kind pins in `resource/details` (4.3) show as icons before the ⋯, read with the row's own state and its own RBAC answers (5.1): a verb that cannot run disabled with its reason, one the mode will refuse dimmed, with its lock in its tooltip.
  They lie only over the free room at the row's end and the columns there that their rule lets them cover, as an age or a measure, never Name, Pods, Ready or Status, and only where those leave them room; their tooltips name no key, since a key acts on the selected row.
  Beside docked details the selected row shows none, since the details show its actions, and while the details lie over the list no row shows any.
  A press on an icon selects its row and runs the command there.
  A command on rows acts on the list its lookup names, `list.uri` (5.1), whichever editor is active, and on nothing where it names none.
- Marks: X marks the row under the cursor, ⇧↓ and ⇧↑ mark as they move, a click on a row's box marks it; Space shows the details (4.3).
  Marked rows get a bar at the bottom with the commands of `resource/marked`, under which the list keeps free room so that its last rows come clear of it; Esc clears them.
  A grid that grows shorter, as when the panel opens or that bar comes, keeps the row under the cursor in sight.
  A change of the list's text, health or, for a namespaced kind, namespaces clears them too, as a new search clears a selection, so no command acts on rows the list no longer shows.
  Marks are row IDs (3.4).
- Focus model: arrows or `j`/`k` move, Enter shows the details, a double-click or ⌘Enter opens the object in a tab of its own (4.3), Left and Right fold, `/` or ⌘F filters, Esc clears.
  These are the workbench's `list.*` commands, which drive every list and tree.
- A list's filters sit at the right of its group's tab strip, as the editor's actions (`editor/title`): its health as one control of All, Failing, Pending and Healthy with their counts, for kinds whose rows have a health (3.4), where Healthy counts the finished too, and of All, Warnings and Normal for events; the text field, which names its syntax and its key; the grouping; and a pin.
  They take no row of their own.
  A text that is no regular expression outlines the field in the error tone and says why under it, and to a screen reader, while the rows stay those of the last good text.
  Each open list keeps its own.
  Before them the list says what is so of itself (`packages/kube/src/list/notes.ts`), each in its tone and with more in its tooltip: the namespaces that are not up to date, the worst state of them with how many, `Forbidden · 2 of 3 namespaces` (3.7); `Loading · 2,625` while its first rows arrive; the namespaces it leaves out (below); `Pods not read` (3.4); and, for a kind with no health, whose control counts the rows of the others, how many rows there are, `79 config maps`, or as many as its text leaves.
  One with a tooltip takes the keyboard's focus, which opens it, and a screen reader hears the words of trouble as they come, never the count of rows, which moves with each batch.
  What the body says in the rows' place, as a denial or a first connection, is the body's alone, and a lost connection the cluster's card's (4.2).
  A list's namespaces are not in its actions: the cluster's card says those of the space's scope, and the list's tab those of its URI where it has some of its own (4.2).
  The tabs come first: the actions take what the strip leaves beside its tabs, each at the width it asks for (4.9), less the 4 px before the first tab, the 2 px between tabs, the 28 px of dockview's overflow button with the space after it, and the 6 px after the actions, and in the window's top row less what the strip starts and ends with and the 40 px to drag the window by (4.1).
  Where that is too little they give way one stage at a time ([decision](decisions/parts-give-way-by-width.md)): the field's key hint; the Group button's label; what the list says of itself for a dot in the tone of the first and the bare number of its rows, named and in the tooltip by all of the words; the field for an icon that opens it in a popover, which `/` opens too and whose first Escape clears the text and the next closes it; the words of trouble, notes that begin with one in the warning or the error tone; and the health control for a menu named by its choice.
  Trouble outlasts the field, since without its words the rows read as all there are, while the icon and `/` still open the filter.
  Each health count keeps room for the most digits it had while the text was empty, with an invisible copy of that many figures, written in zeros and grouped as the count is (`data-reserve`), so a text that lowers the counts moves no stage.
  While the field or its Clear button has the focus no stage moves at all, since a list opened with a text in its URI has seen no count without one, and a stage that moved would shift the field under the caret or replace it; the actions settle once the focus leaves.
  While the popover is open the filter stays an icon, wherever the focus is in it.
  Beside docked details the actions end at the list's right edge, and the details shrink so that the list keeps what its strip needs at the last stage (`stripKept`): the 4 px before the first tab, the home's tab at 32 px and the 2 px after it where the list's group holds the home, the active list's tab at 220 px, the overflow button's 28 px, the 40 px to drag the window by, and the actions at their last stage, with the 6 px after them (4.3).
  Where what the strip starts with leaves them too little for that, as in a narrow window with the side bar hidden, they stay at the strip's end, over the details.
  The room the details take is read as they dock, before paint, so their first frame ends the actions at that edge too.
  A group's actions are keyed by their editor, so one list's stage does not carry over to the next, and as they settle the strip scrolls its own tab list, not the split views around it, to keep the active tab in view, as dockview 8.9.1 does only as a tab activates ([`_scrollTabIntoView`](https://github.com/mathuo/dockview/blob/v8.9.1/packages/dockview-core/src/dockview/components/titlebar/tabs.ts#L826-L875)).
- Helm releases are a list of the same shape, at `twigo://<space>/helm-list`, opened from the side bar's Helm releases, `:helm` and the palette: its resource, `HELM_RELEASES`, is a stand-in that the columns' rules, the presets and the icon read as any resource's, subscribed with `helm_list_subscribe`.
  - Its columns are Name, Namespace (as every list adds it), Revision, Status, Chart (the name in content and the version in support), App Version and Updated, leaving as the grid narrows in the order Namespace, App Version, Updated, Chart, Revision and Status, the Name column never (`packages/kube/src/columns.ts`); the Status column, which starts at 160 px for `pending-upgrade` with its dot and the request-failed mark and narrows at the last dash of a word so that the tail that tells the `pending-*` statuses apart stays, is its health column, so the list counts, filters and groups by it: `deployed` recedes, `superseded` and `uninstalled` too, `failed` and `unreadable` fail, the `pending-*` statuses and `uninstalling` wait with a pulsing dot, and `unknown` or a word Helm does not know warns (`packages/kube/src/helm/status.ts`).
  - A release whose latest revision cannot be read keeps its place with its name and revision from the Secret's labels and the status `unreadable`, which the list counts, filters and groups as failing, and says why in place of its status, in the error tone (`helm.truncated` as Truncated).
    A release whose latest revision Twigo could not fetch, for a refusal, a server's error or a lost connection, keeps the label's status, which the list counts, filters and groups by as any other, and has a warning mark after it whose tooltip says that the request failed and gives its code, for as long as it fails (the core's Problem column is drawn in these two ways and no other).
  - A refused namespace says so as any list's parts do, naming Secrets, which a person refused releases would not guess: `These credentials may not list Secrets in every namespace at once, which Helm keeps its releases in.` or `…in payments, which Helm keeps its releases in.`, never an empty list; the empty list's words are `No Helm releases in prod-eu`.
  - A release has no labels of its own, so `:helm` takes a namespace and a text word and refuses a label word; a release has no YAML, verbs or capabilities, so a row's menu holds Open Release, Open Details, Copy Name, Copy Namespace/Name and Copy helm Command.
- The Port forwards page, at `twigo://<space>/forwards`, is a table on the lists' grid: each forward's target, its namespace, port, address on this machine and state.
  A click selects a row, for its keys and its menu; a double-click, Enter and the menu's Open open the forward's tab, and the page's own tab stays, pinned.
  Stop All Port Forwards stands at the right end of its strip while any runs.
  Its row in the side bar says how many failed, else how many reconnect, in the warning tone, else how many run.
  While the side bar is hidden those that failed wait at the end of the window's top row (4.1), `Port forward to web:http failed`, with why in the tooltip and the page a click away; one that reconnects goes on by itself, and its tab and the page say it.
- A pinned list keeps its namespaces, text and health in its URI and shows in the side bar under Pinned, above the kinds, with its own count: only what fails, for a list narrowed to that (3.2).
  A pin is a row of its own whose address is its list's: a row opens its `address`, apart from its `id`, so a pin of a kind's list with no filter, which opens what the kind's row opens, is a second row, both show as active while that list is, and unpinning removes it.
- An empty list names where it looked, the context, then the namespaces it is narrowed to: `No pods in prod-eu`, `No pods in prod-eu · payments`, and `No matching pods in dev · payments-x, auth-x` under a filter; so do a list inside an Overview and the Port forwards page, as the empty panel names its space (4.1).
  A list of all namespaces that leaves some out because the credentials may not list the kind there speaks of the ones it reads, `No pods in the 3 namespaces you may list`.
  It says the same in numbers before its filter, `3 of 46 namespaces`, with how many are left out in the tooltip, unless what it says of namespaces that are not ready (3.7) takes its place, and one row is `1 config map`.
  A list of all namespaces that the cluster refuses says `You may not list pods in every namespace at once.` and offers Choose namespaces, which opens the picker (4.5), where a refused selection or a cluster-scoped kind says what it may not do, as `You may not watch pods.`, and keeps its Retry.
  While parts of the list are not shown it can speak only of the namespaces that are: `No pods in the namespaces shown`, `No matching pods in the namespaces shown`, and the page says that the namespaces that are not ready are left out and that the note beside the filter says which (3.7).
- Single-key verbs work only when a table is focused (context key `listFocus`), or on an object editor's Overview outside a text field (5.1): `l` logs, `s` shell, `f` port-forward, which asks which port, even of one, `⌘⌫` delete (with confirmation), off a bare key since k9s users deleted the wrong object from one ([research](research/workbench-design.md)).
  `e` shows the YAML and `⌘↵` opens the object in an editor in a list only, since both need `list.uri`.
  Bare letters read; a write is ⇧ and a letter, with its friction (6.4): `⇧S` scale, `⇧R` restart, `⇧C` cordon, `⇧U` uncordon, `⇧D` drain on a node and debug on a pod, `⇧T` trigger, `⇧P` suspend, `⇧O` resume.
  `⌘⌫` deletes the marked rows while there are marks, else the selected one.
  These are ordinary commands with keybindings, so users can remap them.
- Changed cells flash briefly: the cell's background starts at the `--flash` tint and fades out over 1 s, as the opacity of a layer behind the text, which runs on the compositor and leaves the page asleep ([bench](bench.md#the-visible-window)).
  Pods flashes as the cells it draws from change, a workload's Ready and a pod's Status and Ready, and for nothing else.
  A batch that changes more than 8 rows flashes nothing, so a rollout does not strobe the table.
  `list.flash` in `settings.json` (4.8) turns it off, and the system's reduced-motion preference cuts it to 0.01 ms, as it cuts every animation (`packages/ui/src/styles/index.css`).
- CPU and Memory are measures, not states (3.6): a track of 36 px, in the list editor, filled to the measure's share of the largest in the list, `largest` (3.4), so that rows compare at a glance, and end-aligned numbers as `kubectl top` prints them, CPU in whole millicores rounded up (`12m`) and memory in whole Mi rounded down (`34Mi`), and a quiet dash for a row without a sample, never zero.
  They never flash, and count for none of a batch's 8 rows, since a poll moves them every 15 s.
  The list says with its window that it reads them while its editor is on screen, behind no other tab and under no maximized panel, and the document is visible, and either it does not know yet which columns of its resource are measures, from its own columns or from a list of the resource opened earlier in the session in the same space, since one space's cluster may serve the Metrics API and another's not, so that a list sorted by one is held from its first rows, or it draws one or is sorted by one; a resource whose columns came with none says it reads nothing, and a list too narrow for its metric columns draws none and reads none unless it is sorted by one.
  While a new subscription has no columns yet, the list keeps the metric columns it last drew, so a narrow list does not read them meanwhile.
  A list inside an Overview follows the same rule and counts every column as drawn until its width is measured, which comes after its first window, so that one sorted by a measure is held from its first rows; once measured it reads only the measures that its width leaves drawn, or that it is sorted by.
  A sort, a filter, a grouping or a choice of columns changes the view of the subscription the list has, and the rows on screen stay until the first batch that names the change (3.4), so nothing opens or closes.
  A change of namespaces, or of what the list reads otherwise, opens a new subscription before the old one closes, and the old one stays on screen and open until the new one's first batch, so a scope the old one read keeps its reader and its samples.
  A first click on their header sorts the largest first, as [`kubectl top --sort-by`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/kubectl/pkg/metricsutil/metrics_sorter.go#L71-L83) orders, and the second ascends.
  A header whose Metrics API does not answer, or may not be read, carries a quiet mark with the reason in its tooltip, and its cells stay dashes.

### 4.5 Quick access (the command palette)

One input, with providers registered by prefix (VS Code `QuickAccessRegistry` mechanics, Kubernetes-oriented prefixes):

| Prefix        | Provider                                                                                                                                                                                                                                                      |
| ------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| _(none)_ ⌘P   | Go to resource: with the field empty what needs attention, the recent editors and the home's lists; typed, the recent editors that match and the pods by name from the space's live upstreams                                                                 |
| `>` ⌘⇧P       | Commands. Shows only commands that are not internal and are enabled where it was opened; recently used first (legacy `commandHistory`)                                                                                                                        |
| `:`           | k9s grammar: `:deploy`, `:po payments /api app=web @prod-eu`, a kind by its plural, singular, kind or short name, matched fuzzily while it is the only word; user-defined aliases (`fred: pod fred app=blee`) are not built. Opens or focuses a `list` editor |
| `@`           | Symbols of the current editor: the documents of a Helm release's Manifest view, the only editor that publishes them (4.3)                                                                                                                                     |
| `ctx `, `ns ` | Switch or create a space; set the namespace scope                                                                                                                                                                                                             |
| `?`           | List the prefixes and the current keybindings                                                                                                                                                                                                                 |

Quick-access providers are core-only in v1, as in VS Code.
Extensions add commands, not prefixes.

- **The widget** drops under the window's top row, centred and min(600 px, 62 vw) wide; Go to, in that row, opens it with an empty field (4.1).
  It draws its own listbox and holds its own cursor: the input is a combobox whose `aria-activedescendant` names the row under the cursor, and a row is an option.
  The listbox holds only the rows in their groups and exists while there is a row; while a value's rows load it stays as the last answer left it, empty and `aria-busy` where that answer had rows or none has come yet, which axe's `aria-required-children` accepts, so that typing neither collapses the combobox nor expands it; the previous value's rows never show meanwhile.
  The lines that are not rows, a notice, the prompt of an input, an error, `No results` and the status of the ticks, sit beside it, and once the answer has no row the combobox is not expanded and controls nothing.
  A value typed puts the cursor on the first row, whatever the cursor did before, or on none where the provider takes ticked rows and the filter is empty, and Enter before the rows of that value have come waits for them and acts on the cursor's row once they do; typing again withdraws it.
  Where the person takes one row at a time `aria-selected` is on the cursor's row, selection following focus as the [APG's listbox pattern](https://www.w3.org/WAI/ARIA/apg/patterns/listbox/) describes it.
- **Rows are data** (`QuickPickItem`) that the widget draws alike for every provider: the kind's icon or a space's tile, the label with what matched the filter bold in the brand colour, a description such as the namespace in support, a state only when it is abnormal as its dot and its words in its tone, the kind at the end in quiet, and keys.
  A row that opens something in another space leads with that space's tile, as a `:` list does whose `@` names another space's context (4.2).
  Filters match as Sublime Text does (fuzzysort), so a row's highlight is what its score came from; the pods of the no-prefix provider are the first rows of a `list_query` (3.4) of the space's namespaces by the text typed, filtered in Rust by substring of the name alone (`nameOnly`), so that a `1` is not every pod that is `1/1` ready, and highlight that.
- **The empty field** shows three groups, and typing a value shows others.
  Needs attention is the first five causes of `attention_query` (3.4, 4.1), each followed by up to three of its failing pods: the cause's row says how many of its pods fail, or carries a warning icon where a Deployment is short of ready with none failing, and opens the workload's page, as its Show does, and a pod's row opens the pod's page.
  Recent is the space's recently opened editors, each with its tab's icon, its kind and namespace; `workbench.recent` keeps them per space (4.8).
  Lists is the home's kinds, nodes, pods, Deployments and events, as the cluster serves them, each with its total in the space's scope, from a `list_query` that asks for no row, and the word `:` opens it by, the first short name discovery gives it, `:po`, `:deploy`; a row opens its list, and its total is left out where it cannot be had.
  Under the rows a quiet tip says how to search: a provider's `tip` shows there while the field is empty, and goes once a value is typed.
  Of a cluster that was never read, while what keeps it from being read is known (6.2), every one of no prefix, after the recent editors, `:` and `ns ` says so in one row, `The cluster does not answer. There is nothing to search yet.`, and once it can be, the open palette shows its rows (`QuickAccessProvider.changes`).
  It asks nothing while other credentials are tried: a request of its own would run the credential plugin again, and what that gives would be tried in its turn.
  The empty field waits for the space's discovery, which gives the lists, the causes' icons and the recent editors their kinds, so a palette opened before it came shows them all once it has.
  It asks for the causes at once and gives discovery 3 s from the open at most, so that while a credential plugin signs the person in, or toward a server that does not answer, the palette still shows the causes and the recent editors; where discovery failed or did not come in that time the lists are left out, and the causes' icons and the editors' kinds with them.
  The causes and the totals are read once as the palette opens, the upstreams the home holds while it shows serve them and a cold one lingers for the home as a closed list's does.
  The answer comes 3 s from the open at most: `attention_query` is sent at the open and bounds its own wait at 3 s, and each total's `list_query` is raced against what is left of those 3 s and left out, as a total that cannot be had, where it has not come.
  A refused attention says why in a row under Needs attention, which cannot be chosen.
  The causes are followed by such rows where they leave something out, in the home's words and its order (4.1): pods that were refused, in every namespace or in some, which it names, or are past their share; then a refusal of what the item reads, or that it has not listed yet or still lists, each in a row of its own, since a palette opened before the pods came would otherwise read as a healthy space.
- **Typing** shows the space's recent editors that match under Recent, then its pods by name under Pods, each with its kind and namespace; `workbench.recent` keeps the editors.
  Where Rust refuses the pods' query, as for a text that is no regex, the recent editors stay and a row that cannot be chosen under Pods says why, with the error's code.
- **A footer of keys**: ↑↓ move, ↵ the provider's verb (Open, Run, Switch), and ⌘↵ open to the side where the provider can, which opens the editor in a new group to the right of the active one.
  Each is the binding of a `quickInput.*` command, so a key the user binds shows there.
  On the empty prefix the footer adds the prefixes whose providers name themselves for it (`>` Commands, `:` Lists, `?` Help), so a new provider shows up by registering.
- **Rows with a box**, for a provider that takes several rows (`acceptChecked`): a row that carries `checked` draws a box (`Tick`) and says with `aria-selected` whether it is ticked, a row without one is an action and says nothing of selection, and the list says `aria-multiselectable`; a polite status says how many are ticked.
  The cursor is the input's `aria-activedescendant` alone, since the [APG's listbox pattern](https://www.w3.org/WAI/ARIA/apg/patterns/listbox/) keeps focus apart from the selected state and indicates the selection of each option with `aria-selected` or `aria-checked`, never both.
  No row is under the cursor at the opening, until the person moves or types a value, so Enter at once closes with nothing changed.
  Enter or a click takes one row alone, as every provider's rows do, until the first tick; Space (`quickInput.toggle`, 5.2), a click on a row's box or ⌘-click on the row ticks, and from then Enter applies the ticked set, the footer saying `Apply · 3 namespaces`, and a click ticks.
  Before the first tick the footer says `Only this` on a row with a box, the provider's own verb (`Select`) on an action row, and `Close` where no row is under the cursor, since Enter then closes.
  The widget keeps the ticks across the values typed, so a row the filter hides keeps its own, and selects the filter's text after a tick, so the next name replaces it.
- **`ns `** opens with `All namespaces` as an action row, described `current` while the scope is all and `new namespaces join` otherwise, then under Selected the space's namespaces, ticked, then the others as the cluster lists them, the order fixed for the opening, so a tick moves no row.
  Once text is typed the namespaces that match come ranked by their score, ticked or not and under no heading, and `All namespaces` goes after them when the text matches it too, so the cursor, which goes to the first row, lands on the best namespace.
  Enter or a click on `All namespaces` empties the scope whatever is ticked, and applying with nothing ticked empties it too.
  A person who may not list namespaces sees the space's namespaces ticked and the typed text as a row when it is a namespace's name, which Space adds and an untick removes.
  The picker asks `namespaces_list` once for each opening, and a scope is written sorted and with no name twice, here, by `:` and in a list's URI, so one set of namespaces is one list URI.
- **`:` takes several namespaces**: a namespace word splits on commas, each name must be a namespace's (an RFC 1123 label), `all` stands alone, and a word that is no list of namespaces gives no row; the row says `in payments, auth`.

### 4.6 Logs, terminal and editors

- **Logs.**
  A virtualized line list with ANSI parsing, not xterm.
  - A logs tab is a session in `twigo-sessions` over a pod, or over the pods a workload controls by their controller reference: a Deployment's through its ReplicaSets, a CronJob's through its Jobs, a ReplicaSet's, StatefulSet's, DaemonSet's or Job's directly.
    The hub follows them as Object upstreams, so their containers' states come with them; other kinds are refused.
    A workload's pods are asked of the server by its `spec.selector` once its own subscription has listed it, and again by the new one if that changes, the old pods and their state standing until the new list has come, or until the new subscription waits for a stream slot, when the old one's watch is let go to make way for it (3.2), and those of them it controls are its own; a CronJob has none, so its pods are asked by `batch.kubernetes.io/controller-uid` of each Job it controls, since the API server refuses a `selector` or `manualSelector` in its `jobTemplate` ([`ValidateJobTemplateSpec`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/apis/batch/validation/validation.go#L1007-L1012)) and every Job it makes has a generated one.
    Each chosen container is a stream, ten at most per tab, every stream stopped among them until its task has ended, so one workload cannot take the cluster's 32 followed logs (3.2); the others wait as `OverLimit`, even one that waits only for such a stream to end, since `Queued` says that the cluster's followed logs are taken.
    A stream stops when its pod leaves, when the source changes, or when the source no longer chooses its container or it gives its place up; its task ends after its read, as a left pod's does, or once its abort has run, which an abort only schedules ([`JoinHandle::abort`](https://github.com/tokio-rs/tokio/blob/tokio-1.54.1/tokio/src/task/mod.rs#L146-L150)), and a stream that takes its place starts on the tick after.
    Containers with an instance to read come first, then the newest pods, and a stream with nothing to read, one that waits to start or has no previous instance to read, gives its place up to one that can be read, no more of them than the places the stopped streams will free leave short; one without a previous instance says so as its error.
    Pods that come after the first listing add a `Joined` entry with their controller, and those that go a `Left` entry.
    A pod that leaves lets its streams finish the reads under way, five seconds at most, so a container's `Ended` still comes: the kubelet ends a follow up to a second after the container exits ([`waitLogs`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/cri-client/pkg/logs/logs.go#L461-L489)), and its status manager deletes a finished pod right after it patches its status ([`syncPod`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/kubelet/status/status_manager.go#L1276-L1310)).
    One that still reads at that bound is aborted, and keeps its place among the ten until its task has ended, as every stopped stream does.
    They make no new read, not even after a cut: the API server looks the pod up by its name before it asks the kubelet ([`LogLocation`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/registry/core/pod/strategy.go#L631-L640)), so a new read would find none once the pod is deleted, or another made again under the name, and a pod the target no longer controls is not the tab's.
    A stream that read its instance's log, to its end or to a cut or a broken body, then still gives that instance's `Ended` after the lines read, from the status it has, once that says the instance ended, though a reread failed meanwhile; one whose reads all failed, as one queued until the pod was gone, gives none.
    Its `Left` entry waits for them and stands just after the last of the pod's entries that the buffer holds, or at the leave while it holds none, though not before its `Joined`.
    A `Joined` stands just before the pod's first entry, or at its creation while it has none, and moves there under its id once one comes: the first line comes seconds after the creation while the containers start, or before it from a node whose clock runs behind the API server's.
    While the pod is in view and has none, the buffer's bound keeps the `Joined`, first among the entries it counts, as through a long image pull in a busy tab or for an orphan that a controller adopts long after its creation ([`ClaimObject`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/controller/controller_ref_manager.go#L101-L125)), and it moves to the first entry before the bound makes room for that.
    The bound drops a `Joined` only along with its pod's entries at its time, the pod's first among them, and a `Left`, which stands after the pod's last, only after that one.
    So the two bound the pod's entries that the buffer holds whatever the clocks say, and a pod made again under the name of one that left, as a StatefulSet makes one, joins after that one's `Left` when it writes only after that one's last line.
    Their lines overlap when a grace period of 0, the request's or else the spec's ([`CheckGracefulDelete`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/registry/core/pod/strategy.go#L175-L206)), deletes the old pod at once and frees the name ([store.go](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/registry/generic/registry/store.go#L1178-L1188)), while the kubelet still gives its containers a second at least ([`calculateEffectiveGracePeriod`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/kubelet/pod_workers.go#L1009-L1040)) and may start the new pod meanwhile ([`allowPodStart`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/kubelet/pod_workers.go#L1046-L1051)); then each pair still bounds its own pod's lines, and the marks interleave.
  - The backing store is a buffer in Rust that merges every stream's entries in time order, ties by arrival, each with an id it keeps while buffered.
    It keeps the last 50,000 entries and 16 MiB of their text, as the owner decided on 2026-11-03, and once it has dropped any, one `Dropped` entry comes first.
    50,000 lines of ten streams with 139 bytes of text on average take 12.5 MiB, 261 bytes a line, and lines of 700 bytes reach the bound of their text at 23,945 lines in 18.9 MiB (`cargo run --release -p twigo-sessions --example logs_memory`, and with `561`, on an Apple M4 Max, 2026-11-03).
    A stream keeps at most 64 KiB of a line, its time included, and cuts a longer one with `… [line cut at 64 KiB]` at the end of its text, dropping the rest of it.
    Container runtimes cut the lines they write to the log into pieces and mark each but the last as partial: containerd at 16 KiB by default ([`redirectLogs`](https://github.com/containerd/containerd/blob/v2.4.2/internal/cri/io/logger.go#L114-L213), [`max_container_log_line_size`](https://github.com/containerd/containerd/blob/v2.4.2/internal/cri/config/config_unix.go#L102)), and conmon, which CRI-O runs, at 8 KiB ([`STDIO_BUF_SIZE`](https://github.com/containers/conmon/blob/v2.2.1/src/config.h#L6)).
    The kubelet joins the pieces again and cuts nothing ([`ReadLogs`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/cri-client/pkg/logs/logs.go#L324-L426)), so a container that writes no line feed would grow the core's memory without limit.
    The streams tell the session through a channel of 50,000 events, as many as the buffer keeps entries, and a stream that has told more than the session took waits on its read.
  - A line's level comes from what it says, not from its colours: a JSON object's `level`, `lvl`, `severity`, `levelname` or `log.level`, pino's numbers included, and a JSON object's fields alone.
    Otherwise logfmt's `level=` or `lvl=`, else klog's `E1103`, else a level word among the first four words, alone, in brackets or before a colon, after the times, numbers and brackets before it.
    The first other word starts a message, which says no level, as in `No error found`; fatal, critical and panic count as errors.
  - Escapes leave their text; SGR runs come as styles in UTF-16 units, 256 and true colours as the nearest of the sixteen in the VGA palette.
  - The view's filter is the list's (3.4), its search marks its matches and lists the last 10,000 with an exact count, and its histogram counts the lines it keeps, its range aside, in 60 equal spans that reach back from the buffer's last line to its first, the shortest that do: one of those from 1 s to a day that divide a day, else 2, 4, 8 days and on, doubling.
  - Supported: follow, wrap, timestamps, previous container, download, and switching between containers.
  - A stream asks for `timestamps=true` and follows the instance the kubelet reads, the running one or else the one that ended last ([`validateContainerLogStatus`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/kubelet/kubelet_pods.go#L1547)).
    When the server ends it while the container runs, its body breaks, or its connection is retired or abandoned, it reopens with `sinceTime` at its latest line's second, the precision the API server passes on ([`LogLocation`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/registry/core/pod/strategy.go#L672)), and skips as many lines as it had at or after that second, which the kubelet sends again first, in the log's order; it counts rather than compares times, since containerd stamps stdout and stderr in goroutines of their own.
    A read that failed is made again from the same place with the backoff, and one whose credential was refused, or whose plugin failed, as an upstream is asked again (3.2), so a log that a failed sign-in stopped goes on by itself once a view has signed the person in.
    The stream's error stands while it asks again, until a read is answered.
    A read of the last lines starts where they start ([`ReadLogs`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/cri-client/pkg/logs/logs.go#L303-L314)), which may be inside a second after lines of it the stream never got, and a reread from that second gets those first, so while its latest line is in that second it passes over them up to the first line it got, known by its time and bytes.
    The kubelet reads the instance its own status names, which the API server's may not yet, so a reopened read whose first line is later than every line it had, or whose log ends before them, got a later instance's log; so did a read once the status names another instance, as after a cut that a restart came during, or before any read of the old one was answered.
    Either way the stream reads the rest of the old instance as the kubelet's previous one, up to the later one's first line, then the later one's lines, which may come before the status says the old one ended.
    While the cluster cannot be reached or takes no credential it tries that rest again as long as the status names the old instance, and gives up on the kubelet's 400, that it has no previous instance.
    When the previous instance's log ends before what came, the reopened read got a rotated log, and it reads on as the same instance.
    So it does when that log reaches the very line that the reopened one gave as its first: a reread passes over as many lines as came in that second, those of the instance before among them, so its own may seem too few, and in a crash loop's back-off the kubelet reads one instance as both ([`validateContainerLogStatus`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/kubelet/kubelet_pods.go#L1563-L1589)).
    When it begins after what came of the old one, it is another's, that came and went meanwhile, or the old one's own, rotated before it ended: its lines come at once, and the `Ended` entries take their places among them once the status says which.
    Once the status says the instance ended, an `Ended` entry with its exit code and its reason follows the instance's last line, later lines that came first notwithstanding, and the stream reads the next instance from its resume, which reaches back before its start, until the restart policy runs the container no more.
    The status gives times to the second, so the entry stands at the end of the one the instance finished in where the next began in a later one, else after the last line read of that second, and never before the end of the instance before it.
    A stream that starts on a stale status takes the later instance's lines for the old one's; when the old one's log, read from their second, ends before it gives the latest of them, which a log holding them never does, the stream shows none of it, reads the later one on from those lines, and the old one's `Ended` stands at its finish.
    A rest it gives up on, or that the kubelet cannot read, says nothing of whose those lines were, so the `Ended` follows those up to the second the next instance began in, past which none is the old one's.
    A status that names later instances alone, as after two restarts while the log could not be read, says no more than that the old one ended: its `Ended` has no exit code and stands at the second in which the first of those began, or after the latest line read where that came in the same second.
    The kubelet's previous instance is then read before the one that it reads, with its own `Ended`, and any that came and went before that one is not read.
    One that the container runtime could not start has the Unix epoch for its start ([`toKubeContainerStatus`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/kubelet/kuberuntime/kuberuntime_container.go#L756-L760)), so it began as it ended.
    Once the runtime has lost the latest instance's container, the status names the one before it again ([`convertToAPIContainerStatuses`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/kubelet/kubelet_pods.go#L2722-L2726)), which the stream remembers as older: it neither reads that one nor takes it for one that came after.
    With no instance to read it waits for one, and ends once the pod is `Succeeded` or `Failed`, as where the kubelet could not find the container of a pod it ended ([`TerminatePod`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/kubelet/status/status_manager.go#L741-L755)).
    In a crash loop's back-off the entry gets its next start once the status says it: the kubelet publishes the status ([`SyncPod`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/kubelet/kubelet.go#L2135)) before it caches the back-off's reason ([L2268](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/kubelet/kubelet.go#L2268)) and syncs the pod again when the back-off ends, at most a minute later ([`completeWork`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/kubelet/pod_workers.go#L1535-L1547)), so `waiting` showed only 60 ms before the restarts after back-offs of 10, 20 and 40 s, and 69 s after the crash before one of 80 s (a crash loop's pod watched on a kind cluster of `bench/cluster.sh up <name> 1.37`, 2026-11-03).
    The kubelet sends a log's headers before it reads ([`GetKubeletContainerLogs`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/kubelet/kubelet_pods.go#L1660-L1665)), so a line without a time is the kubelet saying why it cannot read the instance, which the stream shows as its error.
    It says so of a container that its runtime gives no status of too ([`GetContainerLogs`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/kubelet/kuberuntime/kuberuntime_container.go#L1305-L1318)), which may last a moment only, so an instance that ended is asked for again for 30 s, and one that runs for as long as it does.
    The `Ended` of such an instance comes at once, and stands at the end of the second that the status gives its finish in, so a log that comes later stands before it, and so does what the next instance writes in that second.
    Where the next instance starts meanwhile, the stream asks once for the old one's log as the kubelet's previous one.
    After such an answer the stream says that it follows the log only once a read has gone on for a second without another, since the kubelet may say it after the lines it has, as where it cannot watch the log's file ([`ReadLogs`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/cri-client/pkg/logs/logs.go#L352-L360)).
  - A container's findings in Diagnostics say whether it has a previous instance and carry a line of the one that ended last, read once per restart from its last 20 lines: the last that begins with `panic:`, `fatal error:`, `Traceback`, `Exception` or `Error:`, so that a Go panic shows its `panic:` line and not a frame of the stack under it, else the last line.
    The home's attention shows the same line under a cause (4.1).
    The core keeps it by context, pod uid, container and restart count, and tells a running container's read, which takes the previous instance, from a waiting one's, which takes the one that ended and which the same restart count names, so a page open beside the home reads a restart's log once between them.
    A read whose request the cluster did not answer for now (4.1) is no answer, so the page asks for the line again at its next Overview, not in a loop.
    The page polls its reads in its own task, so a panic in one ends the page.
    In a quick crash loop the status may name as the previous instance one the kubelet has removed, so that line is read with `previous` only while a new instance runs.
  - Designed with the owner on 2026-11-03 ([research](research/workbench-design.md)), for step 10:
    - a logs tab follows an owner, not a pod: `deployment auth-api` merges its pods' lines and picks up the new pods of a rollout, since a tab tied to one pod dies with each rollout (lens#8163); once its context reaches another cluster, the pods it had leave and that one's join; watch the log budget (3.2);
    - one toolbar: the pods and container, a time range, follow, wrap and timestamps, a level filter, a filter that keeps only matching lines, and apart from it a search that steps through matches as `3 of 5`;
    - a volume histogram above the lines, warnings and errors in their tones, where a drag picks the time range;
    - a narrow pod column of each line's generated suffix, levels read from structured fields, and only warning and error lines tinted;
    - a container's end as a separator line with its exit code and when it restarts.
  - In the webview, as the owner chose on 2026-11-03 from a mockup of the viewer:
    - a logs tab lives in the panel (4.1), a `logs` address; `l` on a row, in the details and in their context menu, Logs in an object editor's row of actions and a finding's buttons open it or focus the open one, so logs live in one place and a pod's editor has no Logs sub-tab;
    - a tab starts from the last 15 minutes; the range offers the last 1,000 lines per container, 5 min, 1 h, 6 h and each container's start, and a drag on the histogram narrows the view until the range's ✕;
      minutes and hours count back from now while a container the tab reads runs, else from the end of the one that ended last, so a log that ended long ago opens on how it ended;
      they are the same ones for every container, since the histogram spans the lines from the first to the last, and an init container's of days ago would leave a running one's a single bar;
      an empty log says why: its view keeps no line, its containers ended and left none, or none came in the range;
    - the pod picker lists the workload's pods with their state, `Queued` and `Not followed` included, all of them with the new ones, or some, and the container: the default, one by name, or all;
    - the filter is the list's syntax; the search marks every match and steps back from the newest, `238 of 238`, on ↑↓ and Enter, a step asked before Rust applied the search waiting for its matches, and a match stepped to stays the current one when newer matches leave it out of the last 10,000, `≤ 2,000 of 12,000`, until a step goes on from the oldest listed or the window asked around it shows that the view no longer keeps its line;
    - the list follows the end until the person scrolls up, then counts what came since the pause, or since a later view Rust applied, on a button that follows again, and keeps its place by the entries' ids as entries enter and leave before it;
      the list writes its scroll itself and its virtualizer only lays out the rows, so a scroll to where the list's placing did not put it is the person's, a wheel's that the list scrolls by included, and after every change of the layout, rows that wrap measured included, the list puts the line it holds back at its offset, or as near as the end lets it, and holds it where it then stands;
      a row that left the loaded lines keeps the size it was measured at, so a new window moves no line below it: every such row while the list is paused, those near the loaded lines while it follows, and no other line keeps one, so the sizes never outnumber the view's lines;
      the list's keys are its own keymap, the same on every platform rather than a copy of one engine's, for which it moves itself, at once, since WebKit stops a key's animated scroll at the list's next write: PageUp, PageDown, Space, ⇧Space, ⌥↑, ⌥↓, ⌃↑, ⌃↓, ⌃⌥↑ and ⌃⌥↓ by a page, its height less two rows, or in a short list 7/8 of it, as Chromium pages, so a page is never less than a browser's nor less than a pixel, ⌘↑ and ⌃Home to the top, ⌘↓ and ⌃End to the end, as WebView2's Chromium scrolls on ⌃Home and ⌃End ([`MapKeyCodeForScroll`](https://github.com/chromium/chromium/blob/156.0.8078.4/third_party/blink/renderer/core/input/keyboard_event_manager.cc#L110-L122)), besides ↑, ↓, Home and End, which the list commands send it, and it leaves ⇧ with ⌃ and an arrow to the browser, which scrolls on neither ([`scrollGranularityForKeyboardEvent`](https://github.com/WebKit/WebKit/blob/webkitgtk-2.54.2/Source/WebCore/platform/KeyboardScrollingAnimator.cpp#L122-L125), [Chromium](https://github.com/chromium/chromium/blob/156.0.8078.4/third_party/blink/renderer/core/input/keyboard_event_manager.cc#L72-L74)); in a real WKWebView, macOS 27.0's, paused at a bound of 6,000 lines with 5 lines every 50 ms, three presses of each with wrap and without landed where the list sends them, ⇧⌃↑ and ⇧⌃↓ moving nothing (`listkeys2.swift`, 2026-11-04);
      a wheel up pauses at once, a scroll down while following does not, though lines came before it got to the end, and the person's scroll down to the end follows again, a wheel's or a key's at once;
      the list moves itself for the person's wheel too, as xterm.js ([`Viewport.handleWheel`](https://github.com/xtermjs/xterm.js/blob/5.5.0/src/browser/Viewport.ts#L238-L279)) and VS Code ([`ScrollableElement`](https://github.com/microsoft/vscode/blob/1.95.0/src/vs/base/browser/ui/scrollbar/scrollableElement.ts#L385-L488)) do, since WebKit drops a wheel's own scroll that comes as the list writes its scroll, as paused at the buffer's bound it does every batch to hold its line: by the wheel's `deltaX` and `deltaY`, in pixels, a row a line or a page a page, carrying to the next wheel what the browser's whole pixels drop, while the list can scroll that way; at an edge it leaves the wheel to the browser, as xterm.js does; on macOS, where WKWebView scrolls a wheel with ⌃, or with ⇧ and no `deltaX`, along its own axis (a ⌃ notch of three lines, a synthetic scroll event sent through `WKWebView.scrollWheel` on macOS 27.0, moved a plain scroller 120 px, 2026-11-04), the list takes those as any other, and elsewhere it leaves a ⌃ wheel to the engine, which on Windows may zoom ([`GetPlatformSpecificDefaultEventAction`](https://github.com/chromium/chromium/blob/156.0.8078.4/third_party/blink/common/input/web_mouse_wheel_event.cc#L119-L129)), and turns a ⇧ wheel without `deltaX` sideways, as VS Code does off macOS ([`shiftConvert`](https://github.com/microsoft/vscode/blob/1.95.0/src/vs/base/browser/ui/scrollbar/scrollableElement.ts#L425-L431)), where AppKit and WebKitGTK ([`shouldInvertDirectionForScrollEvent`](https://github.com/WebKit/WebKit/blob/webkitgtk-2.54.2/Source/WebKit/UIProcess/API/gtk/WebKitWebViewBase.cpp#L1441-L1453)) send a mouse's as `deltaX` already; a mouse's notch scrolls at once, not animated, as WKWebView scrolls it natively in one step;
      in a real WKWebView, macOS 27.0's, paused at a bound of 6,000 lines with 5 lines every 50 ms, synthetic scroll events sent through `WKWebView.scrollWheel` to the list on a Vite page that feeds it as Rust does (`wheel2.swift`, 2026-11-04) moved the list by their whole delta: notches of 300 px down and up, with wrap and without, of 150 px sideways and of 7 lines, and trackpad-like gestures of ten events with phases and momentum, one wheel up with wrap landing 19 px off, a row measured under it, and so did notches without the bound and without lines coming; a delta below a pixel, which a synthetic event cannot carry, a physical mouse and trackpad, WebKitGTK and WebView2 were not measured;
      a window asked around a line says where that line stands, so an earlier window is not taken for the answer, and a paused list keeps its place across a new view and a remount, a line the view hides where its time puts it;
      a step reveals its line once, a remount included, and a reveal that comes while the list follows is no step's and moves nothing;
    - a line shows its text as the container wrote it, ANSI colours as tokens at 4.5:1 or more on the editor, warnings and errors tinted in their tone with a 2 px edge in it; markers say that a container ended, with its code and next start, that a pod joined from its ReplicaSet or left, and what the buffer dropped;
    - a line is the monospace at 13 / 20 (4.9): its source in support, or the brand for a pod that joined after the tab first listed its pods, as a rollout's new ones; its time quiet, the part that changed from the line above in support, in tabular figures; its message in content, and in support where it starts with whitespace, as a stack trace's continuation does; a wrapped line hangs under the start of its message;
    - F, W and T toggle follow, wrap and timestamps while the lines have the focus, ⌘F finds and `/` filters; below 1,100 px the toolbar drops the level counts, narrows its fields and shortens the range's label, and below 800 px, a split panel's group, the filter and the search go to a row of their own under it, which opens once their icons, `/` or ⌘F ask for a field, and while either is set, so a split panel keeps every control.
- **Exec and attach.**
  xterm.js 6.1.0-beta.340 with the WebGL addon 0.20.0-beta.333, the fit addon and Unicode 11: VS Code 1.145.2 locks 6.1.0-beta.304, whose `flushSync`, which every resize runs, parsed again the chunks its write queue had parsed and kept, repeating output and acks, until [#6201](https://github.com/xtermjs/xterm.js/pull/6201).
  No release has followed 6.0.0 (2025-12-22), which rebuilds a hidden terminal's rows on every scroll: 12,642 DOM mutations in 5 s of `yes` behind another tab, against 0 on 6.1.0-beta.337 (Chromium on the mock, 2026-11-09).
  It falls back to the DOM renderer on context loss, which happens on WebKitGTK.
  WebGL is disposed on hidden tabs.
  A shell or an attach is a plan of the command bus (5.1, 6.4): its run parks a session in `twigo-core` and connects nothing, and `shell_open` starts it with the terminal's size, so the first prompt is laid out right; a session is only reached through a plan that ran.
  kube-rs `AttachedProcess` (version 4.0 or later fixes the task leak and the join deadlock) carries it, one WebSocket per session on the sessions client (3.2).
  - **The shell** is one exec of `sh -c 'export TERM=xterm-256color; command -v bash >/dev/null && exec bash || exec sh'`, as k9s runs it ([`exec.go`](https://github.com/derailed/k9s/blob/v0.51.0/internal/view/exec.go#L37-L38)).
    A second exec after a failure would log a runtime error on every shell into an Alpine image, and could read a person's `exit 1` as a shell that failed.
    `TERM` has to be set: a tty exec leaves it unset, so `sh -c 'echo $TERM'` prints nothing on busybox and bash reports `dumb`, which breaks full-screen programs (kind 1.37, containerd, 2026-11-09).
  - **Attach** takes `tty` and `stdin` from the container's spec and `stderr` when there is no tty, with no wrapper; a container whose spec keeps no stdin attaches read-only.
    The run tells the tab both.
    A process with no terminal writes bare line feeds, which the tab draws with carriage returns, as a terminal's line discipline would add them.
    Once an attach runs, its tab says in the scrollback what it shows: what the process writes from then on, while what it wrote before is in its logs.
    It also says whether what is typed reaches the process; one that keeps no stdin takes no input and hides its cursor.
  - **Flow control** is in bytes, counted by what the terminal has parsed (`shell_ack`, clamped to what was sent).
    A frame is at most 64 KiB, as `twigo-sessions` names its constants; output goes out at once when the last frame left 16 ms ago or more, so an echo after a quiet moment never waits, and otherwise gathers until 16 ms after the last frame, about a display frame, or 64 KiB, since the webview pays per frame, each one a Tauri `eval`; at 256 KiB unacknowledged it stops reading, until it falls below 64 KiB.
    Stopping the reader blocks kube's message loop, stdin and resizes included, until acks come; input and resizes therefore queue apart from the reader, and a Ctrl-C during `yes` reaches the process as the terminal catches up.
  - **How a session ends** is `Exited { code }`, `Signaled { signal }`, `Detached`, `NoShell`, `Failed`, `ConnectionLost` or `Relocked`, and none can resume, since an exec cannot.
    `Signaled` is a terminal's shell that a signal ended (4.6), named as `kill -l` names it: `KILL`.
    `ended` comes last, after all the output of a process that ended; a session cut short by `Relocked`, or by a wake, a moved route of a live connection (3.2) or replaced clients, sends only the output it had gathered, not what its pipe still held.
    The status decides.
    `Success` is exit 0 for a shell and `Detached` for an attach: the kubelet's [`ServeAttach`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/cri-streaming/pkg/streaming/remotecommand/attach.go#L46-L55) writes `Success` whenever the attach itself did not error, with no exit code.
    `NonZeroExitCode` is its code, unless a shell printed nothing and the code is 126 or 127, which is `NoShell`, as CRI-O would report a missing binary (by reading its source, not measured).
    containerd fails the exec itself: the upgrade succeeds, nothing prints, and the status is `InternalError` whose message says `executable file not found` (kind 1.37, kube 5.0.0, 2026-11-09), which is `NoShell` for a shell and `Failed` for an attach.
    A message is a missing shell when it holds both `executable file` and `not found`, which covers runc's words and crun's ([`container.c`](https://github.com/containers/crun/blob/1.20/src/libcrun/container.c#L1263) in 1.20); a bare `no such file or directory` is not, since a failure of the API server's own leg to a node says it too.
    Another `Failure` without an exit code, once the session has printed, is `ConnectionLost`: the API server's translator writes `InternalError` for any stream failure that is not an exit ([`streamtranslator.go`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/staging/src/k8s.io/apiserver/pkg/util/proxy/streamtranslator.go#L120-L134)), as a kubelet restart is.
    An upgrade the API server refuses with a `403` is `Failed` with `server.forbidden`, or with `stream.get-refused` or `stream.create-refused` where a review shows which verb the person lacks (6.3).
    A socket that closes without a status is `ConnectionLost` too, as is a wake from sleep or a moved route of a live connection (3.2) while it connects or runs, and clients abandoned while it waits, connects or runs; none is read as a shell that failed.
    A network change that moves no route of a live connection, or finds none, tells the session nothing (3.2): it ends when its socket fails, with no status, as `ConnectionLost`.
    A session ends on those and on no other retirement: its socket is on the sessions client, whose connections are not tracked, so a new certificate, which retires every connection of the context (6.2), and a failed probe, which retires the watch's connection over HTTP/2 and every connection over HTTP/1.1 (3.2), say nothing of it; `Connections::network` counts only the wakes and the moved routes of live connections.
    A pod deleted under a session ended it as exit 137 (`crates/twigo-sessions/tests/live/shell.rs` on kind 1.37 with containerd, 2026-11-09).
    A context that turns read-only, by a relock or an unlock running out, ends its shells as `Relocked`, those parked or queued as well as those connecting or running; `guarded` does not.
    One that names another cluster than its shells' clients were built for ends them as `ConnectionLost`, as their abandoned clients do.
  - **A debug container** ([decision](decisions/debug-container.md)) brings a shell to a container that has none.
    `Debug…`, ⇧D on a pod and the tab of a shell that ended as `NoShell` open a `debug` tab, whose form asks for the container, the image and the rights, and whose start plans `action: "debug"`, a patch of `pods/ephemeralcontainers` with a shell's friction (6.4).
    `debug_containers` answers the pod's containers and which of them is `steady`, running and not restarted in the last ten minutes, after which the kubelet resets the back-off of a restart, or refuses in words a pod that takes none: a finished one, a static one, one on Windows, by its `os` or its `nodeSelector`, or on no node yet.
    It says of each whether its user is known (`userKnown`).
    - The run takes the session's place among the cluster's 64 before it adds the container, and adds nothing where none is free (`session.no-place`), since a container that waits for a place would end by itself meanwhile.
    - The container's main process only waits (`HELD`), held by an attach of the session's, and the shell is an exec beside it, so what the terminal shows stays out of the pod's log and the container ends with the session.
      The hold writes a line every 20 s, so that no proxy on the way takes it for idle, and the process keeps its stderr open, since containerd closes the stdin of an attach once one of its outputs ends ([`container_io.go`](https://github.com/containerd/containerd/blob/v2.3.4/internal/cri/io/container_io.go#L202-L217)).
    - `Same` rights are the container's security context with the user and the group of its status, without its read-only root filesystem, since the debug container's is its own; `Root` is user 0 with `SYS_PTRACE`.
      A container that has not run yet, or whose runtime does not report its user, as containerd before 2.0, may name no user at all, and the debug container then runs as its own image's: the form and the plan say so.
    - A steady container is its `targetContainerName`, whose files are then in `/proc/1/root` for a user that may open them, unless the pod or the node shares its processes; any other gives its `env`, `envFrom` and the mounts an ephemeral container may have, all but those with a `subPath` ([`validation.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/apis/core/validation/validation.go#L3886-L3893)).
      `Root` takes a `Bidirectional` mount as `HostToContainer`, since only a privileged container may have the first.
    - The session waits for the container on the pod's own watch as `starting`, with the kubelet's reason and message as they change, so a pull that fails is said in the tab while the kubelet goes on trying, with `Change…` back to the form.
      An end before a shell ran goes back to the form too, with its words above it: the image has no shell, the container ended (`debug.container-ended`), the server refused.
    - Of a shell that ended with 137, the code of a killed process, the tab says when that happens: a container whose processes it shares ended, its pod was deleted, or it ran out of memory.
    - The space keeps the image of its last debug container that ran (`debug/image`), `busybox:1.37` before any.
  - **A tab and its terminal.**
    A shell is an `exec` editor of the panel, opened by `s` on a pod, by Shell in the row of actions of its details and of an object editor's header and in its context menu, and by Attach, which joins the container's main process.
    While the details or an object editor hold a pod's Overview, whichever view is shown, and it lists containers of which none runs, by each container's `running` (4.3), they set `resource.noContainerRuns`, and Shell and Attach there are disabled, saying `No container runs`; in the list, by its keys and in a palette opened outside them nothing knows, and `shell_containers` decides.
    `s` asks which container when several run, the default first, then plans `action: "shell"` through the command bus, which draws its friction (6.4); only a run that answers with a session opens the tab, so a cancel or a refusal opens nothing.
    The terminal and its element belong to a service keyed by the tab's URI, not to the view, which moves the element in when it mounts: moving a tab between groups or hiding the panel loses nothing, and the session goes on writing to the terminal meanwhile.
    The first size goes in `shell_open`, once the terminal is mounted and fitted, and `shell_resize` follows a layout change that has held still for 100 ms, when cols or rows changed.
    A tab restored after a restart has no session: it says its shell ended when Twigo closed and offers Start, and never runs anything on its own.
    A new session in a tab, Restart's or Start's, keeps the scrollback and resets the modes the old program left: the mouse, bracketed paste, focus reporting, the cursor and keypad keys, and wrapping, insert and origin.
    It starts on a line of its own when the cursor is not at the start of one, as when Restart replaces a session that still runs, since zsh marks a prompt that does not start a line with an inverse `%`.
    What a start and an ending decide from the screen, they decide in one queue, each step once the output so far and what the step before wrote are parsed: a start that comes straight after an ending reads the screen the ending left, and writes its leave of the alternate screen, its reset and its line feed after the ending's words, not among them.
    A step waits for a write of an empty array, not of an empty string: a resize flushes xterm's write queue at once, and the flush takes an empty string for the end of the queue and drops it with its callback and the writes behind it, so every later step would wait for ever.
    A start leaves the alternate screen first and only then resets, since a leave restores the colours that were set before the screen was entered and would undo a reset parsed on it; the session opens last, once the line feed is parsed, so none of its output comes before.
    A terminal that is mounted and fitted for the first time while a start waits leaves the opening to that queue, not to its first fit, as a shell may answer within `shell_open`.
    An ending turns the mouse, bracketed paste and focus reporting off as well, since xterm parses the new session's reset after the task that restarts, and a terminal focused in that task would report the focus to the new shell.
  - **Output.**
    Rust sends the bytes of the process's output and its events over one channel, in order.
    The bytes are written to xterm as `Uint8Array`, which is stream-aware across frames, and Rust is told how many the terminal has parsed from the callback of `write`, so flow control follows what xterm has really parsed: a frame of 64 KiB at most, nothing more read at 256 KiB unacknowledged, reading again below 64 KiB.
    A terminal keeps 5000 lines.
    What is typed goes one `shell_input` at a time, and what is typed while a call is in flight goes in the next, so keystrokes keep their order whatever the transport does.
    What is typed while the shell connects goes to Rust's queue and reaches the process once it runs, as a terminal keeps type-ahead.
    Rust's queue takes whatever it is sent from the session's start, 32 chunks at most with the call waiting while it is full, and checks no state, so what is typed in the round trip before `queued` reaches the webview is kept too, and reaches the process however long the place takes.
    Once the webview has heard `queued`, what is typed is dropped, since the wait can last minutes (read in `Handle::input` of `crates/twigo-sessions/src/console.rs` and `run` of `crates/twigo-sessions/src/shell.rs`, not run against a full cluster).
  - **WebGL.**
    A terminal loads the addon while its tab is on screen, and gives it up in a task after the tab was hidden, behind another tab, under a maximized panel or in a hidden panel, so a tab hidden and shown again in one task keeps its context.
    WebKit keeps 16 live WebGL contexts per page: of 24 terminals, the first 8 lost theirs (a real WKWebView, macOS 27.2, 2026-11-09), and Monaco or anything else that draws with WebGL shares the limit.
    A failed load and a lost context leave that terminal on the DOM renderer.
    With an opaque background, 6.1.0-beta.304 draws colours, box drawing, Cyrillic, CJK and emoji in a real WKWebView after 5,000 lines, on WebGL and on the DOM renderer (macOS 27.2, kind 1.37, 2026-11-10), so [#5816](https://github.com/xtermjs/xterm.js/issues/5816) did not reproduce there.
    WebGL draws an emoji with a skin tone, or a flag, a cell per code point, which the DOM renderer joins.
    Its pattern glyphs, such as ░, throw on an `oklch` colour and leave the rows below undrawn, on 6.0.0 too, so the theme goes to xterm in sRGB hex.
  - **Keys, paste and links.**
    The terminal keeps every key except those the workbench takes, which `attachCustomKeyEventHandler` leaves to it, as VS Code does; single-letter list keys never fire in a terminal, since `listFocus` does not hold there.
    The workbench takes the next key of a chord that waits, on every platform.
    On macOS it takes a ⌘ chord that is a binding or starts one.
    On Linux and Windows `mod` is Ctrl, which a shell needs, so only quick access, the command palette, the toggle of the panel and the three zoom commands win over the shell, a short list as VS Code's `commandsToSkipShell` is, which holds its zoom commands too ([terminal.ts at 1.144.0](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/workbench/contrib/terminal/common/terminal.ts#L652-L654)), and every other Ctrl chord stays with it.
    New Terminal and Toggle Terminal join that list on every platform, since their keys, ⌃⇧\` and ⌃\`, are Ctrl chords on macOS too.
    Copy and paste ride on the `copy` and `paste` events, which xterm answers with the selection and with `Terminal.paste`, so bracketed paste works; the Edit menu keeps its Copy and Paste for them.
    A `linkHandler` makes OSC 8 links do nothing unless ⌘-clicked, and opens only what the app's opener takes, `https` and `http` on localhost; xterm's `confirm` and `window.open` never run, and no addon detects URLs.
  - **Endings.**
    A session's ending has its words, which stand once in the scrollback, in a quiet colour, with its state and Restart at the right of the tab strip: `Session ended.`, `Session ended with exit code N.`, `Session ended by SIGKILL.` (`SIG` and the signal's name), `The attach ended.`, `This container has no shell.` with the runtime's message, the error's own message, `The connection was lost. A shell cannot be resumed.`, and `The context became read-only.`.
    A finished tab stays with its scrollback readable and selectable and its input off, until it is closed or restarted; Restart plans a new shell, so `guarded` asks again.
    A session that waits for a place among the cluster's 64 says so in its tab; Go to Shell… and Close Shell… list the open shells, and while the panel is hidden every session is counted (4.1).
  - The theme is the editor's surface and the logs' sixteen colours from the tokens, and follows the document's theme live.
  - The font is `--font-mono`, the bundled JetBrains Mono (4.9), at 12 px, and a terminal opens only once its regular and bold faces have loaded or failed: xterm measures its cell when it opens ([CoreBrowserTerminal.ts](https://github.com/xtermjs/xterm.js/blob/c9cc4785d24c9fad658627d5a458350d0baf3f1d/src/browser/CoreBrowserTerminal.ts#L648-L649), at the commit 6.1.0-beta.338 is built from), when `fontFamily` or `fontSize` change ([CharSizeService.ts](https://github.com/xtermjs/xterm.js/blob/c9cc4785d24c9fad658627d5a458350d0baf3f1d/src/browser/services/CharSizeService.ts#L34)) or the pixel ratio does ([RenderService.ts](https://github.com/xtermjs/xterm.js/blob/c9cc4785d24c9fad658627d5a458350d0baf3f1d/src/browser/services/RenderService.ts#L289-L293)), and after every resize of its buffer ([the listener](https://github.com/xtermjs/xterm.js/blob/c9cc4785d24c9fad658627d5a458350d0baf3f1d/src/browser/CoreBrowserTerminal.ts#L197), [`_afterResize`](https://github.com/xtermjs/xterm.js/blob/c9cc4785d24c9fad658627d5a458350d0baf3f1d/src/browser/CoreBrowserTerminal.ts#L1078-L1080)), but not when a face loads.
    A face that came later would leave the fallback's cell only until the next resize, and waiting for the faces is what keeps the first screen right.
- **Port-forward manager.**
  A target is a Pod, a Service or a Deployment, ReplicaSet, StatefulSet or DaemonSet, and a forward is one port of one target, named by the target the person chose; the pod it reaches is a detail of it.
  The data path is `twigo_sessions::forward`; the table, the policy and what is kept are `twigo_core::forward`.
  - **The listener.**
    The manager binds `127.0.0.1`, which must bind, and `::1` on the same port where this machine has it, as kubectl's `localhost` does, and keeps both for the life of the forward, whatever happens to pods, so no other process can take the port between check and bind.
    A port that either loopback cannot give is answered as data, in use or not permitted, with the next free port above it, from 1024 up, found by binding on those two addresses.
    A start of a port that has no forward binds only once it has read the target, so against a cluster that does not answer it gives the read's error first.
    A port that another process holds on `0.0.0.0` or `[::]` is in use too.
    `SO_REUSEADDR`, which [mio sets](https://github.com/tokio-rs/mio/blob/v1.2.4/src/net/tcp/listener.rs#L67-L82) and which a port needs to bind again while the connections it served wait out `TIME_WAIT`, makes macOS bind `127.0.0.1:P` beside such a listener and give the new socket that process's loopback clients, where Linux refuses with or without it (bind probes of macOS 27.2 and of Linux 6.12.54 in Docker Desktop, 2026-11-12).
    So Linux binds with the option, Windows without it, as mio does, since there it lets a socket in use be bound over, and macOS binds without it first; when that finds the port in use, the port is busy unless nothing accepts a connection on it, which leaves only the connections of a closed listener that are still open or wait out `TIME_WAIT`, and then binds with the option.
    A forward's listeners close when the forward is dropped or moved, so they are closed when a stop, a move or a shutdown returns.
    A child that Twigo starts at that moment (a credential plugin, a terminal's shell, the login shell) holds a copy of every descriptor until its program starts, so a bind straight after can find the port in use for that moment.
    On macOS a start or a resume that binds that fast gets `Busy` from the path of `bind` in `crates/twigo-sessions/src/forward/listen.rs` that tells a listener from leftovers, for up to about a millisecond ([`TODO.md`](../TODO.md)).
    The local port of a start is the one that port of that target had last, else the same number, else for a port below 1024 that number plus 8000.
    A free port offered in place of a busy one, a detour, is never taken silently.
  - **The pod.**
    - A Pod target is that pod by name while it exists and is `Running`, as kubectl wants ([`portforward.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/cmd/portforward/portforward.go#L427-L428)); a pod made again under the name is the same target.
      One that does not run yet, or has finished, is no candidate, so a connection waits for it, 20 s at most, as behind a Service.
    - A Service's pods come from the EndpointSlices that carry its name, which the server picks by `kubernetes.io/service-name`: endpoints whose `serving` is not false and `terminating` not true, with a `targetRef` of kind Pod, one per pod uid whatever address families it has.
      The pod's port is the entry of the same slice that carries the Service port's name, so a named `targetPort` that pods resolve differently needs no pod spec.
      A Service with no such endpoint says why: it is an ExternalName, its endpoints are not pods, or no pod is ready.
    - A workload's pods are those it controls by controller reference, as the logs find them, a Deployment's through its ReplicaSets; they count when they are Ready by their conditions and not being deleted, and a workload's port that has a name is each pod's container port of that name.
    - The pod is sticky.
      Connections go to the forward's current pod while it is a candidate, so a client's connections do not spread over the replicas; another is picked when it leaves or a connection to it fails, and a pod that failed is avoided for a backoff unless it is the only one: 0.5 s at first, doubling to 30 s, each with a jitter of up to the delay again, so 0.5–1 s at first and 30–60 s at its longest ([`ExponentialBackoff::next`](https://github.com/Xuanwo/backon/blob/e24dc92742e201f7320868d46a12ff59eb82ef72/backon/src/backoff/exponential.rs#L210-L235), backon 1.6.0).
      A pod whose upgrade answered `404` is avoided for 30 s, the backoff's longest delay before its jitter, the only one too, and a failure meanwhile does not shorten that: a kubelet answers `404` for a pod that its pod manager does not hold, as around its restart ([`getPortForward`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/kubelet/server/server.go#L1251-L1255), [`GetPodByName`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/kubelet/kubelet_getters.go#L273-L275)), and kube-client 5.1.0 turns a `404` that a proxy answers in its own words into the same error ([`handle_api_errors`](https://github.com/kube-rs/kube/blob/5.1.0/kube-client/src/client/mod.rs#L585-L611)).
      A choice then takes another pod when there is one.
      When there is none, a person's proof fails at the end of its 20 s, before the pod is back, the space's and a sign-in's say `Reconnecting` at once, and a connection waits within its own 20 s, so only one whose wait reaches the avoidance's end goes to the pod: nothing tries it again and again.
      A person's start or resume forgets what was avoided, a pod that carries a connection is no longer avoided, and what was avoided of a pod goes once it is no candidate; each wakes the connections that wait for a pod, and a wait that ends chooses once more before it gives up.
      Connections already open keep their pod.
      The status names the pod and its port that the last choice took, and none while the pods listed leave no candidate to take; a cluster that does not answer leaves them as they were.
  - **A connection.**
    Each accepted TCP connection holds a place among the context's sessions (3.2) for its life, waiting in `queued` when the budget is full, then goes to the current pod, waiting 20 s at most for one to be a candidate.
    A pod behind a Service or a workload whose upgrade answers `404` has been sent nothing of the client's, so the connection chooses again while its 20 s last, and gives up when no pod is left by then.
    Once the 20 s have passed, a `404` ends the connection with that `404`'s words: a connection's preparing is bounded by 15 s for its place, its 20 s and one connect.
    A connection that waits 15 s for its place closes its socket and says `session.busy`, as a proof does.
    A forward holds 128 sockets at most, those that wait for a place included, the context's 64 sessions held and as many again waiting: past them its listeners accept no more, and the kernel's backlog keeps the clients until a socket leaves.
    It is its own kube-rs WebSocket on the sessions client, opened under a timeout of its own, since that stack has none.
    The text the pod's side gives on the error channel is the connection's failure, and a refused port closes that connection alone.
    - On the client's FIN the connection does not shut the stream down: kube-rs answers that by dropping what the pod still sends and closing the socket.
      It keeps copying from the pod and ends once the pod has sent nothing for 1 s, counted from what was last written to the client and never while the pod has something to read, the second containerd gives kubectl's clients ([`sandbox_portforward_linux.go`](https://github.com/containerd/containerd/blob/v2.3.4/internal/cri/server/sandbox_portforward_linux.go#L83-L126)); never ending would leak a session for each keep-alive connection a browser closes.
      A server that answers only after end of input gets no answer through a forward, as through kubectl on containerd, where a half-close reaches the runtime through kubectl 1.34.1's tunnel and stops there, the answer lost after 1 s (kind 1.37, containerd 2.3.4, 2026-11-11).
    - A connection that waits for a place or a pod ends when its client leaves without having sent anything; what the client sends while it waits goes to the pod once the stream is open.
    - When the pod gives its error on the error channel, the connection ends once what the pod sent before it is written.
    - It ends when the forward stops or fails, when the context's mode refuses forwards, when its clients are abandoned, and on a wake or a moved route, as a shell does.
    - A session's permit is held by the connection's task, not by the upgraded stream.
  - **States.**
    A proof finds a pod and opens a first stream to its port, which proves the credentials, the rights, the upgrade and, by the pod's silence for 250 ms, that something listens: the window starts when the upgrade returns, and a port that nothing listens on answered on the error channel within 1.51 ms of that (60 tries in 3 runs of `cargo test -p twigo-sessions --lib forward::live -- --ignored --nocapture` at a load average of 73.8 to 75.0, kind 1.37, containerd 2.3.4, 2026-11-12; the connect itself took 5.5 to 12.3 ms).
    No access review comes first, since the offer's review (5.1) already says whether the person may `get`, and from 1.35 `create`, on `pods/portforward`; a proof's `403` on the upgrade is diagnosed after the fact by a review of `get`, and of `create` only once `get` was allowed and where the release is 1.35 or later (6.3).
    What a proof may do depends on who asked for it.
    - A person asks only by a start or a resume of a forward that does not run or that failed.
      That proof says `Starting`, holds the forward's subscriptions with no connection, and ends `Ready` or `Failed` within 15 s for a place among the sessions and 20 s for a pod or for the hub to list anything; any failure fails the forward, one that may pass too, but a first stream lost to clients replaced or to a network that moved, which it tries again after a pause.
    - Every other proof is the system's: the first connection of a forward that waits, the space connecting, a sign-in, a connection to a forward whose target was gone, and the tries of a forward that cannot reach a pod while it has connections.
      It never says `Starting` and keeps the forward's words until it ends.
      What may pass makes the forward `Reconnecting` with the reason: no ready pod, a cluster that does not answer, a refused port, a `403`, which an API server answers for a while after it restarts (3.2), on a list, a watch and the upgrade alike, the upgrade's saying `stream.get-refused` or `stream.create-refused` where a review shows the person lacks that verb (6.3), and any other error of the upgrade, the hub or the clients.
      It fails the forward only for the gate's refusal, a context that no source lists, a credential failure, or a target that is gone; a forward that rests costs nothing while it says why.
    - A credential failure is the hub's `unauthorized`, a `401` on the upgrade, a credential plugin that failed, or one not trusted yet, which a list says as an `error` with `credentials.untrusted`.
      It fails the forward until the context's clients are built anew, which is its space connecting, or until a sign-in that the person starts gets a credential (below), and either proves it as the space proves a forward that waits: trying again at each connection would run the plugin again and again.
      A plugin that timed out, or panicked, is the one difference between the paths: the hub says `unauthorized` for it as for any plugin that failed (3.2), while on the upgrade its class says `unanswered`, which passes, and the plugin runs again only at a later connection, which a client makes.
    - Behind a Service or a workload a `404` on the upgrade says that one pod cannot be reached now: it is avoided, as above, and connections to the others stay.
      A connection's `404` is the forward's only when no other pod is left: with another, the forward stays as it is, its `pod` names where that connection and the next go, and only its `failure` says what happened.
      `Ready` once a proof worked, and, while the forward watches, only if a pod can still be reached when it does.
      A connection's first bytes from its pod prove a forward that is neither `Ready` nor `Failed`, whether a proof is under way or not, and bytes during a probe prove it too.
      A cluster that does not answer is said so: `the cluster does not answer` once a try of the hub's has failed, `stale` with its cause (3.2), in the forward's reason and in the failure of a connection that waited 20 s for a pod.
      While the hub connects, or is `stale` with no try failed yet, the forward says `the cluster has not answered yet` only when a 20 s wait for a pod ends then, a connection's or a proof's: in that connection's failure and in the forward's reason, which the hub's connecting alone leaves as it is.
      A hub that has no stream slot to give is said so too, `waiting for a stream slot of this context`, in the same places; its subscription is queued while its watch waits for one of the context's watches, all taken.
      A forward that already says `the cluster does not answer` keeps that reason while the retry of its pods' first list waits for a request slot, since a proof nobody asked for changes nothing while the pick is unknown.
      A connection whose 20 s end during that wait fails with `the cluster has not answered yet`, and the forward's reason follows it then.
      A failed forward ends its connections, keeps listening and closes what it accepts at once, but for one whose target is gone, until a start or a resume, a lifted refusal, or, after a credential failure, its space connecting or a sign-in.
      A connection that ended before or as the forward failed changes neither its state nor its reason with what it reports later, and its `failure` follows its own rule.
      One whose target is gone looks at it again at its next connection, a system's proof, so a pod made again under its name goes on, and one that is still Pending or refuses makes it `Reconnecting` with the reason.
      Gone is what the target's own subscription says once it has listed, whatever the subscriptions of its pods, ReplicaSets or EndpointSlices say, whose refusals count only once it has found the target, or a `404` on the upgrade to the pod that is the target.
      No other error says that the target is gone, `NotFound` included, since the hub answers it for a context that no source lists and for a list the server does not have: from the hub it passes, and a context that no source lists fails the forward by the clients' answer and the manager's refusal.
      `Restored` is a forward that listens and has not been proven since a start of the app or since a refusal was lifted; its first connection or its space connecting makes it ask, and nothing else does.
      It stays `Restored` while its first connection's proof is under way and if that connection leaves before the proof ends, and its space connecting meanwhile makes that proof the space's.
      `Stopped` is one that does not listen and is kept.
      A connection that the pod's side refuses, or that waited 15 s for its place, sets the forward's `failure` and changes nothing else; one that cannot reach a pod (none within 20 s, an upgrade that failed but for a `404` with another pod left, clients replaced or a network that moved) also makes the forward `Reconnecting` with the reason.
      The `failure` holds until a connection opened after it carries bytes from the pod, or the forward is ready again after not being so, so one refused connection does not show for the whole life of a forward that stays ready.
  - **Watching.**
    A forward is used while it has an open connection, as its status counts them, or a proof that a person, the space's connecting or a sign-in asked for, and it reads its target through the hub only then.
    After any step of the forward (a command, a socket, a report of a connection, a change the hub tells, a probe's end, a timer, the end of a connection), one that nobody uses, before the step or after it, as when the space's proof ends `Reconnecting`, holds no subscription, opens no stream and has no timer armed, in any state and with the state's words kept.
    A proof that outlives the last connection ends without starting another, and the result of a stream it had open still counts.
    So a listening forward that nobody uses costs none of the context's watches.
    A forward that cannot reach a pod tries again with a backoff while it has connections; one that lost its last connection meanwhile keeps saying `Reconnecting` with its reason until a connection comes and proves it again.
    The space connecting and a sign-in are the proofs with no connection that the system asks for, the space's of a forward that waits or that failed for a credential and a sign-in's of one that failed for its credential: within a person's bounds each ends `Ready`, `Reconnecting` with the reason or `Failed` for what does not pass, and the forward then rests.
    The space connects when the core builds the context's clients, not when it hands out the ones it holds.
    So whatever asks the cluster first builds them: the first connection to one forward proves the context's other forwards that wait, and so does a `kubectl` through the policy proxy; a context the catalog lost and got back has its clients built anew.
    The run that the person starts through the context's plugin gives the clients it has a new credential and builds none, so the core waits for that run's outcome and, once it got a credential, has each forward that failed for its credential, of every context that shares the plugin, prove once, after the restore and after the forward's own check.
    Nothing else brings it back: not a run of the plugin that a request started, unattended or once the window had the focus, nor an OIDC refresh, each of which follows the `401` that rejected the credential and would loop; nor a change of the context's kubeconfig entries, the files they name or the proxy variables, which only drops its clients, built anew at the next ask of its cluster, which a failed forward never makes and which is then its space connecting.
  - **Keeping them.**
    A space keeps its forwards and the local port each target's port had last under a key that only Rust writes, as it does the modes, so the webview follows them and cannot overwrite them (4.8).
    Ids are unique in the app and never reused across restarts.
    Whether a forward's local port is a detour is kept with the forward, and a detour is never remembered, not by a stop and a resume either; a port shows the local port of its forward where it has one.
    A local port of 0 is refused.
    The bytes count since the app started, so a stop, a resume and a move keep them.
    A forward that ran listens on its port again at a start and waits, `Restored`; no credential plugin runs at a start.
    So it is with `forwards.onStart` at `restore`, its default, for the space's first context (4.8): `stopped` puts the space's forwards back stopped and saves them so, and `none` forgets them and saves the space without them, while the ids they had stay given and each target's port keeps the local port it had last.
    A port that another process holds, or that another forward of Twigo holds, makes it `Failed` with that.
    Until the catalog has loaded, which outside the explicit mode waits for the login shell's environment, the restore refuses nothing, since neither the context nor its mode is known (the mode of a context the catalog does not list reads as read-only): a forward restored then is `Restored`, and the check that follows the load refuses it in place if it must.
    Once the catalog has loaded, one that its context's mode refuses as it is restored, or whose context the catalog does not list, begins `Failed` with that and closes whatever it accepts.
    A target that is gone is found once the forward is asked, and fails with `NotFound` and its name.
    Closing the space stops its forwards, their ports and connections with them, and keeps them as stopped ones, which the space has back once it is opened again (4.2).
    Every command that reads or changes the table (a port list, a start, a resume, a stop, a remove, a close of the space) waits until the saved forwards and ports are in it, so a start sees the local port its port last had and the forwards of its space, and what it saves replaces nothing.
    The clients of a context built meanwhile are its space connecting, which its forwards are told once the restore ends.
    A window that follows the forwards does not wait for it, and learns of each forward as it is restored.
    A port of a target has one forward: a start, a resume, a stop and a remove claim it around their bind and their insert, never across a call to the cluster, and another command of that port waits until the one under way has ended, then acts on the forward as it left it.
    A start reads its target before the claim, and only for a port that has no forward, or again once the forward it waited for was removed, so a double click answers with one forward, offers no detour, and neither click waits for the other's read; a start that names another `local` for a port that has a forward moves that forward there.
    The state is written in the order of the table's snapshots.
    The shutdown closes the table: a command after it, or one under way before its last check, answers that Twigo is quitting, and none saves, binds or starts, so what the state says ran stays.
    A command past its last check when the shutdown comes answers as usual and only its save is dropped, so the next launch finds the forward as the state had it before that command: a stop or a remove answered then comes back.
  - **The mode.**
    A forward changes nothing in the cluster, so it does not go through the command bus: the gate decides each connection's upgrade, and the manager asks the policy and the catalog again for each running forward's context, reading both under the table's lock, whenever either changes, when a start, a resume or a move puts a forward in, and when the context's clients are built.
    When the mode comes to refuse forwards (`read-only` with `readOnly.allowPortForward: false`), or the catalog loses the context, its connections end and it is `Failed` with the gate's words or the missing context's, still listening, until that passes.
    A start, a resume or a move that the mode refuses, or whose context no source lists, answers that error and changes nothing: no forward is made and no id is taken, no port is bound, a stopped forward stays stopped and a moved one stays on its port.
    A refusal by the mode leaves one `refused` line in the audit log (6.4), and one by a missing context none.
    It asks once the catalog has loaded, before it reads the target or binds, and again under the table's lock as it puts the forward in, so a refusal that comes while a start reads its target refuses that start too.
    Only a forward that exists and runs is refused in place; the refusal's words are those of its cause now, a missing context or the mode, as that changes.
    Once the refusal passes the forward waits, `Restored`, whatever it was before, and asks nothing by itself, also in a space that is connected.
    The manager decides nothing on the status, which lags its controls: it sends the data path a refusal, its lifting, the space's connecting, a sign-in and a person's start in order, and the data path acts on each by what the forward is when it arrives, so a start proves only a forward that failed, the space's connecting only one that waits or that failed for a credential, and a sign-in only one that failed for its credential.
    A command answers with the forward once the data path has handled what it sent, which the manager waits for outside the table's lock: a resume or a move of a failed forward answers `Starting`.
    A move hands a running forward its new port and closes the old one; its state, its connections and any proof under way stay.
  - **No SPDY tunnel.**
    Each TCP connection is its own WebSocket, and counts against the session budget.
    A browser takes about six of the 64 sessions per forwarded port: Chrome 157.0.8103.39, headless, loaded a page of 100 images, each answered after 2 s, in 37 s over 12 connections through a kube-rs forwarder on kind 1.37 (2026-11-11), five to six at a time.
    The SPDY-over-WebSocket tunnel that kubectl has used since 1.31 would multiplex them, but a half-close does not survive containerd through it either, so the tunnel is not built.
  - Later: defaults from annotations (k9s `k9scli.io/port-forwards`), and a `kubectl port-forward` fallback, run through the policy proxy, for proxies that refuse WebSocket upgrades.
- **Integrated terminal.**
  A local pty with the login-shell environment, in a tab of the panel run over the shell commands: `terminal_create` parks it for the space's context, and `shell_open` starts it with the terminal's size.
  - The terminal is pinned to the space's context without touching the user's kubeconfig: zsh, bash, fish and pwsh run their startup files first and set its `KUBECONFIG` after them, which what runs later can still undo (6.4); in any other shell a startup file that sets `KUBECONFIG` replaces it, and that terminal's tab warns of it.
  - Its kind is decided when it is created, once the login shell's environment is known, which at startup can take seconds, and the tab shows it; a later change of mode changes nothing in a running terminal, whose proxy follows the mode by itself.
  - **Terminals of `read-write` contexts from the user's kubeconfig** use the user's real credentials.
    `KUBECONFIG` is Twigo's file of the context, then the catalog's kubeconfig files in their order.
    Twigo's file is a whole kubeconfig, `apiVersion`, `kind`, `clusters: []`, `users: []`, a copy of the context's own entry and `current-context`, in `terminals/<n>/` under the app-data directory (0700, the file 0600), deleted with the terminal's tab, not when its shell ends, as a job the shell left would take the person's current context without it, and, should the app end first, at the next start.
    kubectl writes a changed entry back to the first file that names it ([`ModifyConfig`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/client-go/tools/clientcmd/config.go#L235-L258)), so `config set-context --current --namespace` writes Twigo's copy and `config use-context` the current context of Twigo's file, and the user's files stay as they were.
    The empty lists keep `az`, which refuses a file without them, and `gcloud`, which moves one aside, working.
    Such a terminal reaches every context with real credentials, read-only ones included, as any terminal app would, and it keeps running when its context stops being `read-write`: ending it would protect little and lose local work, so its tab warns that it holds real credentials and offers a restart through the proxy.
  - **Terminals of every other context**, including one temporarily unlocked and one nobody marked, get only a generated policy-proxy kubeconfig (6.4), a process of the terminal's label and page that ends when its shell does, so a job the shell left, its file and its tokens gone, reaches nothing.
    In a shell other than zsh, bash, fish and pwsh a startup file that sets `KUBECONFIG` replaces that file, and in those four what runs after their startup files still can (6.4).
    So will terminals of contexts that come from a provider, whatever their mode, because those have no kubeconfig entry to point at, once a source lists such contexts (5.5, 6.4).
    It holds one proxy entry per catalog context, each with its own token and that context's mode, and none of the user's files.
    Its own entries reach nothing but the proxy, so `--context`, k9s `:ctx` or `config use-context` to any of them cannot reach real credentials by accident; entries a tool writes into it can (6.4).
    The proxy follows the current mode, so a relock applies to terminals that are already open.
    A write from a `guarded` terminal raises a Twigo approval.
  - `terminal.usePolicyProxy` in the person's settings turns the proxy on for `read-write` contexts too, for every context or, in a `[context:<glob>]` section, for those its glob matches (4.8).
    The kind is the policy file's first, then the mode's, then the person's, so nothing the person writes turns off what the policy or the mode turns on: the policy file's `terminal.usePolicyProxy` forces the proxy on for the contexts its globs match (`PolicyFile`), a context that is not `read-write` gets it (`Mode`), and only then does the setting give it (`Setting`).
    A setting that cannot be read gives it too (`SettingsUnreadable`): while `settings.json` does not parse or cannot be read, and where a value of the key does not fit (4.8).
    During the run a save caught halfway keeps the values last read until it settles (4.8), a text with no value among them, and so does a file deleted, or behind a link whose end goes, and made whole again within 2 s of the first read that found it missing or could not read it, even one made again empty or with comments alone and filled later, so it loosens nothing the file tightened; a missing file holds nothing, no sooner than 2 s after that read, whatever was read between, and at start there are no values to keep, so the core takes the file as it first reads it.
    A delete followed by a create before the watch reads the delete, 250 to 500 ms after it, the watch cannot tell from a truncate in place: a fill that comes after the empty text has read the same twice, 200 ms apart, finds it taken, as a write that stops after its truncate is (4.8), and what the file tightened is loosened until the fill.
    The chip's tooltip says which, and a change of the setting changes no running terminal, as a change of mode does not.
  - **The tab and its commands.**
    A terminal is a `twigo://<space>/terminal/<n>` editor of the panel, titled `Terminal <n>`, with `n` the first number no tab of the space has.
    New Terminal (⌃⇧\`) asks the core to create one for the space's context, and the tab opens its session as a shell tab does, with the terminal's size.
    A tab restored after a restart has no terminal: it says so and offers Restart, which creates a new one at the same URI, whose kind the core decides again.
    The kind is a chip at the right of the panel's tab strip, beside the state of the active terminal: `Proxy · <mode>`, with the mode the context has now, or `Your credentials`, and its tooltip says what the person gets and why, then each warning the chip has.
    A terminal with real credentials whose context has stopped being `read-write` turns the chip to the warning's tone, `Your credentials · guarded context`, and its tooltip says so; the tab then offers Restart, which starts it through the proxy.
    A proxy terminal whose file a tool wrote its own entries into says so in the same tone, `Proxy · guarded, prod-eu direct` or `Proxy · guarded, 2 contexts direct`: the window follows the core's `direct` event, keyed by the terminal's session, so a restarted terminal starts clean, and the tooltip says that those contexts reach their clusters with the person's credentials, not through the proxy, and that a `use-context` back to a proxy context goes through it again.
    A name of more than 24 characters is cut in the middle in the chip, at one of its own `:` and `/` where one is near enough, `Proxy · guarded, arn:aws:eks:…/prod-eu-2 direct`, and the tooltip holds it whole.
    The chip takes its words' own width and gives way before the tabs: a group's actions shrink first, down to what in them has a minimum width, and only the chip's words have none, so an ellipsis cuts them, down to the chip's icon, the tooltip holding them whole, while the state and the buttons beside it keep theirs.
    A move or a dismiss of an offer leaves them, since the entries stay in the terminal's file.
    A terminal in a shell that Twigo cannot set `KUBECONFIG` in again after its startup files (`kubeconfigKept` false: any but zsh, bash, fish and pwsh) says `KUBECONFIG not kept` in the chip, in the same tone: a startup file of that shell may replace the terminal's `KUBECONFIG`, so a proxy terminal could then reach clusters with the person's credentials, and a terminal with real credentials may no longer be pinned to its context.
    Toggle Terminal (⌃\`) shows the panel with the space's last terminal focused, starts one when the space has none, and hides the panel when a terminal has the focus.
    Go to Terminal… and Close Terminal… are in the palette; a terminal holds no cluster's place, so the lists of open shells name none, and while the panel is hidden the count of sessions includes it (4.1).
  - **The shell** is the login shell from the password database: a login shell on macOS (`-l`, `-Login` for pwsh) and an interactive one on Linux, as VS Code's profiles start them, in `$HOME` of the login environment.
    Its environment is the login shell's (6.1), or the fallback a failure carries, without Twigo's own `TWIGO_*`, with `TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=Twigo`, `TERM_PROGRAM_VERSION` and `KUBECONFIG`.
  - **`KUBECONFIG` after the startup files.**
    An interactive shell reads its startup files after Twigo set `KUBECONFIG`, so one that exports it would replace the terminal's.
    zsh, bash, fish and pwsh run the person's startup files first, as their own terminal runs them, errors and all, and then set the terminal's again, as VS Code's shell integration runs its own after them ([`getShellIntegrationInjection`](https://github.com/microsoft/vscode/blob/1.145.2/src/vs/platform/terminal/node/terminalEnvironment.ts#L52-L277)); `terminal_create` answers `kubeconfigKept: true` for them.
    That holds once their startup files are done: an `/etc/zshenv` that sets `ZDOTDIR`, a startup file that `exec`s another shell or tmux, a prompt hook (zsh's `precmd`, bash's `PROMPT_COMMAND`, fish's events, direnv) and a `source ~/.zshrc` or `exec zsh` typed later can still set another (6.4).
    The person's zsh files run as their own terminal runs them but for `$0`: Twigo's files source them with `.`, which sets `$0` to the file's path while it runs ([`bin_dot`](https://github.com/zsh-users/zsh/blob/zsh-5.9/Src/builtin.c#L5917-L5921), with `FUNCTION_ARGZERO`, on by default), where zsh reading them itself leaves the shell's name, and VS Code's shell integration sources them the same way ([`shellIntegration-rc.zsh`](https://github.com/microsoft/vscode/blob/1.145.2/src/vs/workbench/contrib/terminal/common/scripts/shellIntegration-rc.zsh#L31)); macOS 27.2's zsh 5.9 printed `/bin/zsh` as `$0` in `.zshenv` and `.zshrc` started plainly and their paths under Twigo's files, and bash 5.3.15 its own name in `.bashrc` under Twigo's (2026-11-11).
    What they read comes from files Twigo writes into the terminal's own `terminals/<n>/`, which every terminal has, deleted with its tab.
    - zsh starts with `ZDOTDIR` pointed at Twigo's files, which source the person's `.zshenv`, `.zprofile`, `.zshrc` and `.zlogin` from their own `ZDOTDIR` or `$HOME` with `ZDOTDIR` theirs again while each runs, following a `.zshenv` that moves it, and set `KUBECONFIG` after each; the last that zsh reads leaves the shell the person's `ZDOTDIR`, set or unset, so history and completion find their files.
      Their `ZDOTDIR` at the start is Twigo's own, as a terminal app hands its shell its own, not the login shell's, which comes from after `~/.zshenv` ran: an `export ZDOTDIR=~/.config/zsh` there would otherwise have Twigo source `~/.config/zsh/.zshenv` and never `~/.zshenv`.
      macOS's `/etc/zshrc` runs while `ZDOTDIR` is Twigo's and puts `HISTFILE` there, so Twigo's `.zshrc` puts it back where `/etc/zshrc` would have put it.
      zsh reads `/etc/zshenv` before any `ZDOTDIR` ([`run_init_scripts`](https://github.com/zsh-users/zsh/blob/zsh-5.9/Src/init.c#L1296-L1370)), so one that sets `ZDOTDIR` takes the shell past Twigo's files.
    - bash starts with `--init-file`, whose file reads what bash itself would ([`execute_profile_file`](https://git.savannah.gnu.org/cgit/bash.git/tree/shell.c?h=bash-5.3#n1117)): as a login shell `/etc/profile` and the first of `~/.bash_profile`, `~/.bash_login` and `~/.profile` that exists, else `~/.bashrc`.
      A login bash so runs as an interactive one that read the login files, as VS Code's does, where `logout` refuses and `~/.bash_logout` is not read.
    - fish runs `--init-command` after its configuration ([fish 4.2.1](https://github.com/fish-shell/fish-shell/blob/4.2.1/doc_src/cmds/fish.rst)), and pwsh `-NoExit -Command` after its profile, which a login pwsh reads after `/etc/profile` and `~/.profile`.
    - Any other shell starts as before, with `kubeconfigKept: false`, and its tab warns that a startup file may replace the terminal's `KUBECONFIG`.
      `crates/twigo-env/tests/terminal.rs`, which runs the first `zsh` and `bash` on `PATH`, holds it on macOS 27.2 with zsh 5.9 and bash 5.3.15, Homebrew's, first on that Mac's `PATH`, and again with `/bin` first for bash 3.2.57, and in Ubuntu 26.04 (zsh 5.9, bash 5.3.9, fish 4.2.1, pwsh 7.7.0), each a login and a plain interactive shell, with startup files that export `KUBECONFIG`, define an alias and a function, and fail (2026-11-11).
      Where none of `LC_ALL`, `LC_CTYPE` and `LANG` names UTF-8, `LANG` is the system locale in UTF-8 on macOS when `/usr/share/locale` has it, else `en_US.UTF-8`, and `C.UTF-8` on Linux.
      pty-process 0.5.4 spawns it as the leader of a session of its own with the pty as its controlling terminal; then Twigo's `pre_exec` clears the signal mask, which std no longer resets ([`do_exec`](https://github.com/rust-lang/rust/blob/1.99.1/library/std/src/sys/process/unix/unix.rs#L357-L358)), sets every catchable signal to its default and marks every descriptor above 2 close-on-exec, with only async-signal-safe calls.
  - **Output** goes out by the same flow as a pod's shell, in the same frames; the events are `Running` once it is spawned and `Failed`, in words, when it cannot start, with no `Queued` and no `Connecting`.
  - **The end** is the shell's exit, from tokio's `Child::wait`, not the pty's EOF: `Exited { code }`, or `Signaled { signal }` named as `kill -l` names it, `KILL`.
    Twigo holds a slave descriptor of its own: macOS 27.2 drops a pty's unread output 0.6 s after its last slave closes, and while another slave is open, the exit of the session's leader waits until the output is read (a probe with Python's `pty.openpty`, 2026-11-11).
    After the exit it reads on as flow control allows until a read would block, 1 s at most, so a background job's output after that is dropped, as VS Code drops it after 200 ms; then Twigo closes its side of the pty, so a job left writing meets a closed terminal rather than a full one, and the end comes.
  - **Closing** a terminal hangs up its shell's process group and the terminal's foreground group (`tcgetpgrp` on the master), closes the master and Twigo's slave, and 3 s later kills both groups if anything in them still runs; VS Code sends one `SIGHUP` to the shell's pid and nothing more.
    The pty's own hangup on close reaches only the shell, and the shell's end its foreground group, so a shell that ignores `SIGHUP` would leave its foreground job running without Twigo's.
    A job moved out of both groups, as `nohup … &` under job control moves it, survives, as in any terminal.
    Only a shell nobody has reaped is signalled, since another process may have the pid of one reaped: the wait that reaps the shell ends the hangup under the hangup's own lock, so closing a terminal whose shell has ended sends nothing, and the kill keeps the shell unreaped through the 3 s, so its pid and its group's id stay its own.
    The foreground job's leader is the shell's to reap, and goes at once, so its group's id can pass to another group within the 3 s: the kill signals a group only while it still belongs to the shell's session, `getsid` of its id answering the shell's pid, or answering that no process has that pid while `killpg` still finds members, as an id in use as a group's is never given to another process ([POSIX 4.17](https://pubs.opengroup.org/onlinepubs/9799919799/basedefs/V1_chap04.html#tag_04_17)).
    At quit nothing drops the terminals: after `RunEvent::Exit` Tauri 2.12.7 clears its resource tables, not the app's state, and ends the process ([`RuntimeRunEvent::Exit`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/app.rs#L1449-L1456), [`cleanup_before_exit`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/app.rs#L1128-L1140), [`run`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/app.rs#L1362-L1365)), so the `Exit` handler's `Core::shutdown` hangs up every terminal at once, `SIGHUP` to both groups, and kills nothing later, as the process ends before the kill would come.
    A terminal dropped once its runtime is gone hangs up at once too, and nothing kills later.
  - **Offers.** kubectl and most tools write new entries, as `aws eks update-kubeconfig` does, to the first file in `KUBECONFIG`: Twigo's, or a proxy terminal's own.
    Twigo watches the directory that holds it, since kubectl, aws and gcloud write in place, az replaces the file by a rename, gcloud may rename it to a backup and write a new one, and kubectl creates and removes `<file>.lock` beside it; a read that does not parse is read again at the next change of the file or 200 ms later.
    Names in `clusters`, `users` and `contexts` that were not in the file as Twigo wrote it, and were never offered for this terminal, make an offer to move them into the user's kubeconfig: one live offer per terminal, sent again with its id as more come.
    It names the file a move writes to, the one of the user's files kubectl writes new entries to (the only one, else the first that exists, else the last), and what a move would leave out, by section.
    It is made anew whenever a read of the terminal's file or a change to the catalog's kubeconfig files changes what a move would do, so it says what a move does as the files are; while a move would move nothing, as after a re-run of `aws eks update-kubeconfig` whose entries the user's files hold already, it is not shown, and it comes back once a move would move something.
    Names match by section, as kubectl's do: a context moves only where the cluster and the user it names either move with it or are, in the user's files, the entries the terminal saw, the same as parsed once relative paths are resolved, so it means there what it meant in the terminal; a cluster or a user moves where its name is free in its section, unless only contexts that stay out name it.
    A move takes each offered entry as it was last seen while offered, so one that a later write dropped, as gcloud's move of the file to a backup drops all, still moves, makes the paths client-go reads relative to it absolute against its directory ([`GetAuthInfoFileReferences`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/client-go/tools/clientcmd/loader.go#L606-L617)), and appends the entries under kubectl's `<file>.lock` and by a rename, deciding under the lock what it takes, so a name written into the target meanwhile is never written twice, which client-go refuses, the file's comments and layout kept, as Twigo writes oidc tokens back (6.2); a target that does not exist is created at 0600, and where it is a link that names no file, at the end of its links, which stay, as kubectl's write follows them.
    Where the files changed after the offer was last made, so that a move would leave out more than it says, the move writes nothing: the offer is made anew, and the answer is refused as a conflict that names what a move would now also leave out.
    An offer carries its revision, how many times it was sent again with a change, and an answer names the one it answers: an answer to another, as a click that crossed a renewal on its way, moves or dismisses nothing and is refused as a conflict in words, and the offer waits on as the window now shows it, so a move never takes what the toast showed as left out, nor leaves out and forgets what it did not show.
    An offer waits on while it is answered, so a second answer is refused and what comes meanwhile joins it, one offer per terminal: a move or a dismiss withdraws the answered id, and what came meanwhile is offered under a new one, since the window drops the answered id once its answer is done, which can come after the event that offers the rest; a dismissed name is not offered again by that terminal, and a move that fails leaves the offer waiting, unless its page has gone meanwhile.
    An offer is a toast at the window's bottom right, led by the tile of the terminal's space (4.2), that stays until it is answered and has no close of its own.
    It says which terminal and context the entries came from, `Terminal 1 in dev added 2 contexts, 2 clusters and 2 users to its own kubeconfig.`, then one line per name with the kinds of entry it names, `arn:aws:eks:eu-west-1:123456789012:cluster/prod-eu-2 · context, cluster, user`, since cloud CLIs give the three one name, and has Move to `<target>` and Dismiss.
    A name that a move leaves out says `left out` after the kinds it leaves out, and one sentence below gives the reason for every case the core has: the person's files have that name, what the context names is another entry there or missing, or only contexts that stay out name it.
    A long name breaks after its own `:` and `/`, and inside a part only where that part alone is longer than the line; the toast holds four names, then `and n more`, a button whose tooltip lists them all.
    The toaster keeps its toasts above the panel while it shows, as far up as the panel measures, so a toast covers neither the panel's tab strip nor the terminal's chip; with the panel hidden or maximized they sit 12 px above the window's lower edge.
    The toasts stay in the window whole, spread by a hover as well as closed, while they fit under the window's top row: the toaster measures the heights of the toasts that show and the gaps between them, which is what sonner spreads, and where that stack does not fit above the panel it sits as low as it takes to stay under that row, over the panel's strip.
    A stack taller than the window under that row sits at the window's lower edge, so the front toast, the newest, stays in the window, and the top of the spread stack goes past the row.
    It sits so closed too, since moving it as the pointer arrives would move the toasts from under it.
    While the stack is closed a toast behind the front one is clipped to its box and the card's content hidden, as sonner does its styled toasts: it caps a back toast's box to the front toast's height but hides the children only of toasts it styles (2.0.8), so a taller custom card would hang below the front toast, over the panel, and a pointer there would open and close the stack; a hover shows it.
    The card itself stays, so its top edge shows above the front toast as a styled toast's does: a toast behind a newer one, a countdown or an offer among them, shows that it is there, not what it says, until a hover.
    The content is `visibility: hidden` as well, so the buttons of such a toast are out of the tab order and the accessibility tree while the stack is closed, and a hover gives them back; the box itself stays a tab stop, as sonner gives every toast `tabindex=0`, and focusing it shows the app's focus ring and nothing to press.
    A toast past the three that show, which sonner draws at no opacity even while the stack is open, is `visibility: hidden` whole, so neither it nor its buttons take the focus.
    A window of 600 px or less, where sonner reads other offsets and spreads the list across the window from its left offset, gets the same offsets and the same place, the toaster's own width at the right, so no list box reaches across the window.
    A card is 356 px wide, sonner's own width, at 12 px from the right edge and the window has no minimum width, so in a narrow one it covers what is at the right: below 624 px the side bar's right edge, 48 px of it at 576 px and 88 px at 480 px (Chromium in the browser mode, 2026-12-22, with the side bar at its first width of 256 px, which gives way below a window of 576 px, to its least 200 px at 520 px).
    An offer sent again with its id changes the words of its toast, and a withdrawn one takes its toast down.
    The buttons answer with the revision their toast was drawn with, not the one the window holds, since sonner shows a replacement one timer tick after the window has it (2.0.8), and a click in that gap answers what the person read.
    Offers belong to the page: they outlive the terminal's tab and end with the page, a reload included.
  - **Direct contexts.** A proxy terminal's file is also read for the contexts that reach their clusters past the proxy: those whose cluster, or the user they name, is not, as parsed, an entry Twigo wrote, as a tool's new context, or a catalog context's entry it replaced, as `aws eks update-kubeconfig --alias` with that name does.
    A namespace set on one of Twigo's contexts, or a new name for its entries, still goes through the proxy.
    The page is told the set, `direct` with the terminal's session, on the offers' channel whenever it changes, empty once none is left, and the tab says those contexts reach their clusters with the person's credentials.
    A later follower of the page gets the sets of its terminals that have any as it follows; a terminal whose tab closed sends nothing more, and a kubeconfig terminal, which has the person's credentials by design, never sends it.
    kubectl 1.34.1 writing into a proxy terminal's file, a namespace edit of the proxy's own context included, left the proxy's entries as they were parsed (`crates/twigo-core/tests/live/terminal.rs`, kind 1.37, 2026-11-11).
- **YAML editor and diff.**
  Monaco with monaco-yaml (yaml-language-server).
  - The schema per model URI comes from the cluster's OpenAPI (3.6), so validation, completion and hover work for CRDs too.
  - The diff editor is Monaco's DiffEditor.
  - Monaco has no read-only ranges, so where the resource has a `status` subresource the editor is read-only, with a message, while any of its selections touches the `status` block: a cursor in it or at either end, a selection that overlaps it or starts at its end.
    A selection of whole lines that ends at column 1 of `status:` may be deleted or cut, but typing or pasting over it would put the text onto `status:`, so the lock holds for those; one that starts in the middle of a line touches the block, since deleting it would join the rest of that line to it.
    The keys that would change the block from outside it set the lock for themselves, for every cursor and not the primary alone: Delete at the end of the line above `status:`, Backspace at column 1 of the line after the block, ⌥↓ on the line above `status:`, ⌥↑ on the line below the block, macOS's Ctrl+J on the line above `status:`, and macOS's Ctrl+D, Ctrl+K and Ctrl+H, which delete.
    Undo and redo lift the lock for themselves, since a read-only editor refuses them.
    Lines with nothing on them move, join and delete freely.
    What the palette can still run, with Find and Replace and a drop, the diff shows and the engine leaves out as `ignored`.
    The context menu's Paste can change the block too: Monaco's action reads the clipboard and inserts the text itself ([`clipboard.ts`](https://github.com/microsoft/vscode/blob/6a598d4a13031703d483d103c1d934a36ad27971/src/vs/editor/contrib/clipboard/browser/clipboard.ts#L279-L336), the commit monaco-editor 0.57.0 is built from), so no DOM `paste` event reaches the lock, and over a selection of whole lines that ends at column 1 of `status:` the pasted text lands on `status:`.
    We accept that: the result is visible and can be undone, and the diff step says `.status` was left out of what is sent.
    Checked with a right-click on the mock in headless Chrome, 2026-11-09: no `paste` event, `GLUEDstatus:` where the line was, ⌘Z gave the two lines back, and ⌘S showed "Left out of what is sent: .status."
  - The YAML editor and the diff draw the app's monospace at 13 / 20 with ligatures off (4.9).
    Monaco measures a face when an editor is created and keeps what it read ([`readFontInfo`](https://github.com/microsoft/vscode/blob/6a598d4a13031703d483d103c1d934a36ad27971/src/vs/editor/browser/config/fontMeasurements.ts#L130-L159)), so once the regular and the bold face have loaded or failed, `remeasureFonts` reads them again ([standaloneEditor.ts](https://github.com/microsoft/vscode/blob/6a598d4a13031703d483d103c1d934a36ad27971/src/vs/editor/standalone/browser/standaloneEditor.ts#L423-L425)).
  - Monaco's light and dark themes are Twigo's, built from the tokens at run time and defined again when `.dark` changes on `<html>`.
    The selection takes `--selection` and the highlight of its other occurrences `--row-active`.
    Monaco takes `#rrggbb` and the tokens are `oklch`, many with alpha or `color-mix`, so the browser paints each token's computed value into a one-pixel canvas and it is read back as sRGB hex (`srgbHex` in `ui`).
    Monaco keeps only the first six hex digits of a token rule's colour ([tokenization.ts](https://github.com/microsoft/vscode/blob/6a598d4a13031703d483d103c1d934a36ad27971/src/vs/editor/common/languages/supports/tokenization.ts#L154-L176)), so the rules take opaque tokens only.
    The current Find match takes `--mark-current-foreground` on `--mark-current` through `editor.findMatchForeground`, and the other matches `--content` on `--mark` through `editor.findMatchHighlightForeground`, as Monaco 0.58 applies them ([findWidget.ts](https://github.com/microsoft/vscode/blob/c132f72ae9f5ff80093e7d722c36f03755865b20/src/vs/editor/contrib/find/browser/findWidget.ts#L1489-L1496), [editorColors.ts](https://github.com/microsoft/vscode/blob/c132f72ae9f5ff80093e7d722c36f03755865b20/src/vs/platform/theme/common/colors/editorColors.ts#L152-L162)).
  - Top-level keys at weight 600 and a `managedFields` block that a person writes, in support, are decorations placed from the same `yaml` parse, with the editor's YAML 1.1 options, as the `status` lines above.
  - Above the text and outside its scroll, every YAML editor, the inspector's read-only one included, shows the path to the cursor's line in support at 12 px, `spec › template › spec › containers[0]`, with keys as written, such as `<<` and `no`, and a comment at the end of a block on that block's path; the last key stays whole when the path is cut.
  - Monaco is bundled locally (no CDN loader) and loaded lazily on the first YAML, JSON or diff editor.
    It is built from the tree-shakeable entry points of monaco-editor 0.58 (`monaco-editor/editor`, then each language and feature it needs), and its editor worker is a Vite `?worker` module served from the app.
    What the editors share is `packages/workbench/src/monaco` (`@twigo/workbench/monaco`): the features, the workers, the app's theme and the options every editor takes; `packages/kube/src/edit/monaco.ts` adds monaco-yaml to it.
    The YAML and the JSON editors make their views alike (`useTextView`, `@twigo/workbench/monaco/view`): the options every text editor takes, the model kept in its buffer with the view's cursor and scroll, a text from outside set without moving them, and the focus, which a view asked for before it exists takes once it does and a view made again while it holds hands to the next, done twice where WebKit leaves Monaco sure it has it.
  - `settings.json` and `keybindings.json` are edited in Monaco's JSON language (`monaco-editor/languages/features/json`), with comments and trailing commas allowed, and its worker is a Vite `?worker` too: `MonacoEnvironment.getWorker` makes it for the label `json` and the editor's own for any other.
  - The JSON mode imports `monaco-editor/internal/common/workers.js` (through `languages/features/json/workerManager.js`), and in monaco-editor 0.58.0 that imports every editor contribution ([microsoft/monaco-editor#5507](https://github.com/microsoft/monaco-editor/issues/5507)).
    Loaded with the first JSON model, after Monaco has fixed its services as the first editor is made, they left every editor made after it throwing `CodeLensContribution depends on UNKNOWN service ICodeLensCache` (seen in the browser mode on kind, 2026-12-08).
    Loaded with the rest of Monaco, they gave the YAML and diff editors Monaco's Quick Outline on ⌘⇧O in place of Twigo's Go to Symbol, its palette on F1, word highlights, colour swatches and bracket matching.
    `pnpm-workspace.yaml` therefore patches 0.58.0 to import only the editor's API there, as [microsoft/monaco-editor#5508](https://github.com/microsoft/monaco-editor/pull/5508) does upstream, until a release carries that change (TODO.md).
    `packages/workbench/src/monaco/contributions.test.ts` holds that the mode then gives the editors no contribution or action, so it loads where `register` loads it, with the first JSON model.
    An editor's entry then loads, with its CSS, 4,806.5 kB for the YAML editor, 4,690.3 kB for the diff view and 4,026.9 kB for a JSON editor, which the mode's 40.9 kB follow; without the patch, with the mode loaded at once, they were 5,422.8, 5,306.6 and 4,643.2 kB (`vite build --manifest` in `apps/desktop`, the chunks and CSS an entry imports, 2026-12-08).
  - monaco-yaml 5.5.1 runs on those entry points, since it takes the Monaco namespace as an argument, with `yamlVersion: "1.1"`; its worker is a Vite `?worker` too, whose build has no `eval` and no `new Function`, so `script-src 'self'` covers it: validation and completion ran in a Tauri build under this CSP on kind (2026-11-09).
    A model's schema comes from `schema_get` once its editor holds a copy, for a kind the cluster's discovery serves, so the kind of a new manifest is not asked for as it is typed, and its id names the space, since two clusters serve different ones for a kind; the editor works without one when that fails.
    An object that has yet to come asks for none, since a kind whose schema failed to come is not asked for again.
  - monaco-yaml asks monaco-worker-manager 2.0.1, the latest and from 2022, for its worker, and that does not fit Monaco 0.56 and later in two ways: it imports `monaco-editor/esm/vs/editor/editor.worker.js`, which the `exports` of 0.57 and 0.58 do not map (`./*.js` is `./esm/vs/*.js`), and it calls `editor.createWebWorker({ moduleId, label, createData })`, which takes a `worker` now.
    The desktop's Vite config aliases the first path to `monaco-editor/editor/editor.worker`, and `packages/kube/src/edit/monaco.ts` hands monaco-yaml an `editor` whose `createWebWorker` makes the YAML worker and sends it `createData` as Monaco's own workers are sent theirs; both are marked `@todo` for the day monaco-worker-manager follows Monaco.
    The dev server also pre-bundles `path-browserify`, which only the YAML worker imports.
  - CodeMirror 6 was rejected: its YAML schema support is weaker, and two editors would be waste.

### 4.7 Notifications and progress

A notification centre with severity, actions and do-not-disturb, built on the toasts of `packages/ui`.
`notify` raises a toast from anywhere, and sonner, under the `<Toaster>` the workbench shell mounts, positions, stacks and times them.
A toast about a space or a context leads with that space's tile, which `notify` takes as a slot, since `ui` knows no space (4.2).
The toasts exist; the centre does not yet.
Every long operation reports progress from Rust: drain, apply, Helm, provider "Create cluster".
A command's run tells how it goes over the channel of `command_execute` (5.1).
A run that waits, as for a deleted namespace to go, is said among what waits until it ends, and Stop waiting in its menu stops the wait (4.1); a toast says how it ended, and an error waits to be read.
An action with an undo ends in a toast that offers it for as long as it lasts, a bar running down under it, and ⌘Z in the list does the same (6.4).
A toast has one button beside Dismiss, and `more` after it where a message comes with several ways to go on, as a problem of Twigo's own files does (4.10); `notify.dismiss(key)` takes a toast away by its key, as a kubeconfig file's warning goes when the file reads well again.
An agent's ask for a context it has no grant on (6.6) raises no toast and no dialog, as an agent asks while the person works on something else: it waits quietly at the side bar's foot (4.1), `Claude Code asks for prod-eu`, `Claude Code asks for 2 contexts` or `2 agents ask`, each ask and its time in the tooltip.
A click opens the same menu for one ask as for several, each with Grant…, which opens the grant sheet for its client and context, and Not now, which drops it on every page; the menu closes with the last ask.
The core keeps an ask ten minutes and tells a page that starts within them the asks still waiting (6.6); a page keeps each ask as the core tells it, until ten minutes after the core heard it or until the core says it ended: at a Not now on any page, after which no page that starts later hears it, a grant of its client on its context, its client forgotten, or its client's grant holding again once the context reaches the cluster the grant was given on.
An agent's draft (6.6) raises none either: it waits after the asks, `Claude Code proposes a change` or `3 proposed changes`, each draft's agent, what it does and its context in the tooltip.
A click opens a menu of them, each with Open, which opens its editor (6.5), and Dismiss, which ends it on every page; the menu closes with the last draft.
What an agent opens while the person works in the window (6.6) raises no toast either: after the drafts the bar names the agent and what it opened, `Claude Code opened api-7f9`, its tooltip `Show` before the tab's tooltip, and a click goes there as the person's own open does.
It stays until the person shows that editor, from there or by its tab, or for ten minutes, and an agent's next open takes its place with ten minutes of its own, while an open of the editor already in front raises none.

### 4.8 Settings and state

- **Layers**, lowest first, highest wins:
  1. the defaults, which `twigo_ipc::Settings` declares once with each key's type, and from which the schema the editor checks the file against is generated; contributed schemas join them later (7.2);
  2. the person's `settings.json`, key by key;
  3. its `[context:<glob>]` sections (`"[context:prod-*]": { … }`, VS Code's language overrides turned into context globs), for the contexts their globs match;
  4. the policy, which no setting weakens: where the policy file and a setting both speak, as both turn on a terminal's proxy (4.6), the stricter holds.
- **Policy** is an admin-managed file, `/Library/Application Support/Twigo/policy.json` or `/etc/twigo/policy.json`, and later MDM.
  It locks values: for example "contexts matching `prod-*` are read-only", "extensions only from these registries", "MCP off".
  So far it sets modes by context glob, what `read-only` does with a port-forward, and by context glob the terminals that go through the policy proxy whatever their mode (4.6), `{"contexts": {"prod-*": "read-only"}, "readOnly": {"allowPortForward": false}, "terminal": {"usePolicyProxy": ["prod-*"]}}`, and it is read once, as the app starts.
  A key nothing reads would be a lock that does not hold, so an unknown key, like any file that cannot be read, locks every context `read-only` and says so (6.4), and has every terminal use the proxy.
- **Protection** is the mode a person chose for each context and the type they marked it as, in `protection.json` in the app-data directory, mode 0600, with a version.
  It is no setting and never goes to `settings.json`: only a confirmed plan of the command bus, or a type given in answer to a process's ask, changes it (6.4), while a settings file edited by hand would lower a context's protection with no friction and no audit line.
  `twigo-policy` reads it as the app starts, and looks at it again only as the person starts over, and writes it atomically before the policy holds a choice, so no choice holds that the file does not: a write that fails refuses the change as `protection.unsaved`, unless the file reads back as written, since the save's last step, the directory's fsync, comes after the new file is in place.
  It reads closed, as the policy file does: a file that cannot be read, is not JSON, has an unknown key, holds a value that does not read back or has a version this build does not know makes every context the policy file sets no mode for `read-only` (6.4) and takes no change until the person starts over or Twigo starts again, so it is never written over and a newer build's file outlives a downgrade; `problems_watch` lists it as `protection.unreadable` (4.10, [decision](decisions/kept-files.md)).
  Starting over is a plan of the command bus that acts on no context and asks for the file's name typed (6.4): it moves the file aside as `protection.json.unreadable`, in place of one an earlier start over left, and the policy then holds no choice and no longer reads closed, so every context is what its locks say, or unmarked, and `problems_watch` stops listing it.
  It looks at the file again under the policy's lock, as it plans and as it runs: a file removed by hand meanwhile has nothing to move and the start over goes on, the audit line saying nothing moved, while a file restored by hand, which reads now, refuses it as `protection.restored`, since moving it aside would set aside the choices it holds, which Twigo takes from its next start.
  It is refused while the policy reads the file, as it does one read or missing as the app started, and where the move fails, which changes nothing, so the next choice writes a new file only once the old one is aside.
  A missing file holds no choice, and the first choice writes it.
- **Grants** are the MCP clients the person made and what each may read (6.6), in `grants.json` in the app-data directory beside `protection.json`, mode 0600, with a version: for each client its label and when it was made, and for each context it reads the cluster's digest it was given on, its namespaces, all or a list, whether it reads the pods' logs, and when it last let a request out.
  They are no setting either: only the window's commands change what they grant, a grant only through a plan the person confirms (6.4), and `twigo-policy` reads the file once, as the app starts, and writes it atomically.
  A client made and a grant given hold only once the file holds them, as a choice of protection does, while a grant withdrawn and a client forgotten hold at once, whatever the save does, since holding them until the file does would let an agent read what the person took back; a grant's last use is written at most once a minute, and a write of it that fails is only logged.
  It reads closed, as `protection.json` does, with the strictest reading, no grant: a file that cannot be read, is not JSON, has an unknown key, holds a value that does not read back or has a version this build does not know holds no client and is never written, so every agent's call answers `grants.unreadable` in Twigo's words, which say that no agent reads through Twigo until the person restores the file or moves it aside and starts Twigo again, the agents page says that Twigo cannot read the file, and every new client and grant is refused as `grants.unreadable` until Twigo starts again with a file it can read, which keeps a newer build's file through a downgrade; `problems_watch` lists it as `grants.unreadable` (4.10, [decision](decisions/kept-files.md)).
  A missing file holds no client, and the first client made writes it.
- **The settings files**, `settings.json` and `keybindings.json`, are the person's, edited as text in the app's editor with a schema or in any other; a generated settings UI is later (7.2).
  - They live in `twigo/` in the person's configuration directory on macOS as on Linux (`twigo_core::config_dir`): `$XDG_CONFIG_HOME/twigo/` where that variable is an absolute path, as the [XDG base directory specification 0.8](https://specifications.freedesktop.org/basedir/0.8/#basics) asks, else `~/.config/twigo/`, where dotfiles keep such files, and apart from the app-data directory that holds Twigo's own.
    Tauri's `app_config_dir` would not do: on macOS it is the app-data directory itself, and it is named by the bundle identifier ([`app_config_dir`](https://github.com/tauri-apps/tauri/blob/9379ff12ec0d87b969bb3e845acc5e34f19f5b31/crates/tauri/src/path/desktop.rs#L236-L245), Tauri 2.13.0).
    Windows's place comes with the Windows port.
    `Core::new` takes the directory beside the data and cache directories, and the development host gives its own data directory.
  - Both are JSONC, JSON with comments and trailing commas and nothing looser, read by one reader (`jsonc-parser`), which keeps the file's order and the place of each value; a key written twice counts as its last, as JSON reads it.
    What `jsonc-parser` takes past JSONC with no option against it, the reader refuses at its place, as JSON and Monaco do: whitespace other than JSON's space, tab, line feed and carriage return between tokens, as a vertical tab or a no-break space, and a raw control character in a string, U+0000 to U+001F.
    A leading UTF-8 byte order mark is dropped before the text is read and sent to the editor, as Monaco's model drops it ([`acceptChunk`](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/editor/common/model/pieceTreeTextBuffer/pieceTreeTextBufferBuilder.ts#L103-L108)), so the places count from after it, as the model's do, and a save writes it back where the file began with one.
  - `twigo-core` reads both as it starts, beside the state and the policy, so the forwards' restore and the first terminal see the settings, and then follows them with the settings watch (2.1) of the configuration directory, `twigo-kube`'s watch of the files a person or a tool writes (2.2).
    It follows a symbolic link to a dotfiles directory to its end, the file's own or a directory's above it, again at each change and within about 2 s of a link pointed elsewhere (5.5), sees a save by rename, a delete and a re-create, and waits out a save caught halfway: a read that parses to no value, as a text that is empty, cut after a leading comment or cut anywhere else, is read again at the next change or 200 ms later, and is taken once it parses to one or reads the same twice, and a file that is not there, as a writer that deletes the file and writes it again leaves it between the two, is taken as missing, or as a text with no value that follows it, no sooner than 2 s after the first read that found it missing or could not read it, whatever was read between, which waits out a writer in one step (a backup by rename, `stow -R`, a checkout) and one in two steps that makes the file whole within that time (`stow -D` and then `stow`, a sync client's delete and download), even where it makes the file again empty first and fills it later.
    A read that cannot read the file is taken at once, keeping the values last read (below), but as those are not the file's it starts those 2 s, or runs them on, so a link to the file whose end goes and comes back, or a linked directory removed and made again, is waited out the same way.
    A delete followed by a create before the watch reads the delete, 250 to 500 ms after it, it cannot tell from a truncate in place, so it takes an empty text that a later fill follows once it reads the same twice, as it takes a write that stops after its truncate (below).
  - `settings.json` is read key by key: each top-level key into its type on its own, so a value that does not fit leaves that key at its default and the others as set, and a key Twigo does not know changes nothing else.
    A key `[context:<glob>]` is a section, whose glob is the policy file's (`ContextGlob`: case-sensitive, `*` crosses `/`), and which sets only the keys a context may, those of `ContextSettings`, today `terminal.usePolicyProxy` and `forwards.onStart`.
    For a context every section whose glob matches it sets its keys over the top-level values in the file's order, so the later one wins, and the core reads a context's values where they decide: a terminal's kind as it is created (4.6) and a space's forwards at a start, for its first context.
    The webview reads its own keys, `workbench.colorTheme` and `list.flash`, from `settings_watch`, which answers with the top-level values without the sections and sends them again when they change.
  - A file that does not parse, or whose top is not an object, keeps the values last read during the run, the defaults at start, and so does one that cannot be read, among them one behind a symbolic link whose end is missing, as dotfiles that are not mounted or are checked out halfway leave it; a file that does not exist is the defaults, at start at once and during the run no sooner than 2 s after the first read that found it missing or could not read it, whatever was read between.
    An empty file, or one of comments alone, sets nothing once it has settled, as VS Code reads it, so a person may empty the file to go back to the defaults, and a write that stops after its truncate and stays so is read the same way; such a `keybindings.json` binds nothing.
  - `terminal.usePolicyProxy` is the one key that reads closed, `true`, wherever its value cannot be read, since losing the file must not loosen what it tightens: for every context while the file does not parse or cannot be read, and where a value of the key does not fit, at the top or in a section for the contexts its glob matches; a section whose glob does not parse and that sets it to anything but `false` closes it for every context, as nothing says which contexts it meant.
    A terminal it gives the proxy says so (`SettingsUnreadable`, 4.6).
  - Twigo never writes either file on its own and never moves one aside: no migration, formatting or normalizing, since the text is the person's and an edit moved aside would be lost ([decision](decisions/settings-files.md)).
    So neither has a version or a kept file's fixture: the names are what a person's file depends on, and a test pins every key.
  - The editor follows a file's text and its version, the SHA-256 of its bytes, through `user_file_watch`, which answers with them and sends them again on each change of the bytes, and saves its text through `user_file_save`, the one way Twigo writes either file.
    It refuses with `user-file.changed` when the file's version is no longer the one the editor's text was read at, writes through a symbolic link to its end with `twigo-kube`'s writer, which keeps an existing file's mode and, where the process may, its owner and group, and gives a new one 0600, makes the configuration directory if it is missing, and answers the version of the bytes it wrote, or `user-file.unsaved` when the write fails.
    It sends the bytes it wrote as the file's text, under the lock the watch holds from the bytes it reads to the texts it sends, so a read after the save sends any other bytes, the ones the save replaced put back included, and no order of a save and a read leaves the text last sent other than the file once the file rests.
    The values follow from the watch reading the saved file, never from the request.
    `user_file_reveal` shows the file, or the closest directory above it that exists.
  - `keybindings.json` is a list of rules, which reach the webview through `keybindings_watch` in the file's order with the place of each part in UTF-16 code units, as the editor counts them, beside the problems of their shape Rust finds, `keybindings.unreadable` and `keybindings.invalid`, at their places; a rule with such a problem is left out, and the file says how many rules it left out, and a file that does not parse, is not a list or cannot be read sends none.
    The webview resolves the keys, the commands and `when` (5.2).
  - The settings' problems are Rust's and go to `problems_watch` (4.10); the keybindings' are the webview's and never do: the webview raises one notice for them, and the file's editor marks each at its place (5.2).
  - **The editors** are `twigo:///settings` and `twigo:///keybindings`, tabs of the editor area that Open Settings (JSON) (`workbench.action.openSettingsJson`) and Open Keyboard Shortcuts (JSON) (`workbench.action.openGlobalKeybindingsFile`) open in the active space; with no space open they say so, and offer to reveal the file.
    Each is Monaco's JSON language (4.6).
    `settings.json` is checked against `Settings::schema()`, which `twigo-ipc` renders into `generated.ts` as `SETTINGS_SCHEMA`, and which Monaco shows as markers, hovers and completion of keys and values.
    A setting's choice of values goes as an `enum` beside their descriptions, an empty one for a value with no doc, as VS Code's settings give theirs, so that a hover on the key or a value shows the key's description, and the value's after it where the value has one; every description goes as Markdown (`markdownDescription`, `markdownEnumDescriptions`), which a doc is, and which holds nothing that Monaco's own `marked` reads as raw HTML, as a `<word>` outside a code span, since a hover drops it without a word; a test of the workbench lexes every description with that `marked` and fails on any.
    No setting keeps schemars' `oneOf` of its values, where the hover takes the matched value's description for the key's, and a test fails on any, as on a value given an attribute other than its doc.
    `keybindings.json` is checked against a schema built from the commands, as VS Code builds its own, and built again as they change: a rule takes only `key`, `command`, `when` and `args`, needs a command, and a key unless its command starts with `-`, as the core's reader holds, so a rule the reader would leave out is marked as it is typed; the public commands, each also as its removal (`-id`), are the values it offers for `command`, while any string passes, since a command may be registered after its rule.
    The public context keys (5.1) are completed in a `when`, word by word, since a `when` is an expression.
    The text a person types is a copy that the webview keeps, with the version it was made from, none for a file that did not exist: closing the tab keeps it, and so does a quit, since it is backed up as a YAML copy is (4.3), in the app's state as the files belong to no space, one key `edits/<URI>` for each, and a text that is the file's again ends it, but not while a save is on its way (below).
    An unsaved copy marks the tab as a YAML editor's does, and Save (⌘S, only where the editor has the focus and the text is unsaved) sends it with that version.
    A file that changes on disk under a copy shows `Changed on disk` with Reload, which takes the file's text, and Keep mine, which keeps the copy and takes the file's version as its base, so that the next save is not refused; a file that changes under no copy replaces the text at once.
    Discard Changes, Reload and Keep mine are disabled while a save is on its way (`userFile.saving`), until it ends.
    A Save asked for meanwhile whose text is the one on its way joins it and sends nothing, and ends as that save ends, answered or refused, a text typed away and back included; VS Code joins only a Save with no edit since ([`doSave`](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/workbench/services/textfile/common/textFileEditorModel.ts#L881-L885)), as every edit moves its model's version ([`onModelContentChanged`](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/workbench/services/textfile/common/textFileEditorModel.ts#L696-L697)), and queues one typed away and back.
    A Save with newer text runs once that save ends, answered or refused, with the text of then, as VS Code queues it ([`doSave`](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/workbench/services/textfile/common/textFileEditorModel.ts#L896-L915)), and those asked for before it starts join it.
    So after an answer Twigo sends a text typed away and back no more, as it is saved, while VS Code writes it again, as the moved version leaves its model dirty ([`handleSaveSuccess`](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/workbench/services/textfile/common/textFileEditorModel.ts#L1055-L1061)); after a refusal Twigo sends it again only where a Save with newer text was queued meanwhile, which runs with it as the text of then, while VS Code writes it again in any case, as a failed save marks its model dirty ([`handleSaveError`](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/workbench/services/textfile/common/textFileEditorModel.ts#L1079-L1083)) and its queued save runs whichever way the running one ended ([`TaskSequentializer.run`](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/base/common/async.ts#L1715-L1721)).
    A save's answer is the file's text only where the watch has brought nothing since the save was sent, the save's own write included, which the core sends before it answers, so a text written from outside meanwhile stays the file's whichever comes first, even the bytes the save replaced put back, whose version is the one the save was made of, or the text the save sent at other bytes, and text typed while the save was on its way is a copy of the version written, which such a text changes under.
    While a save is on its way the text stays the person's copy until its end, whatever the watch brings and whatever is typed, a text typed back to the file's included, as VS Code never takes the disk's text over a file it is saving ([`resolve`](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/workbench/services/textfile/common/textFileEditorModel.ts#L306-L309)).
    When the save ends, answered or refused, a copy whose text is the file's ends with it, so a refusal never leaves a copy equal to the file the webview has, but where the core refused the save as `user-file.changed` though the save was made of the file the webview has and the watch has brought nothing since it was sent: the file on disk is then another, so the copy stays, and its text, when the watch brings it, is a change under it (`Changed on disk`), as VS Code keeps a model dirty on any failed save ([`handleSaveError`](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/workbench/services/textfile/common/textFileEditorModel.ts#L1079-L1083)).
    A file that goes back to the webview's version before the watch reads it, as a delete and the same bytes made again within the 2 s a missing file waits, brings nothing, which leaves a copy typed back to that text dirty with no banner until it is saved or discarded.
    A version the watch brings with the text the save sent, the save's own write or that text at other bytes, is what the copy is made of from then on, so the person's own save shows no `Changed on disk`.
    The markers of `keybindings.json` are those of the version Rust read, so they leave as the text is typed and come back as it is saved.
  - **The window's theme**: `workbench.colorTheme`, `system`, `light` or `dark`, sets the page's theme (`system` follows the OS) and the window's, which `twigo-core` hands the main window's builder as it starts (`Core::color_theme`, Tauri's `WebviewWindowBuilder::theme`) and the webview then follows with `setTheme` (`core:window:allow-set-theme`), so that the window's own chrome changes with it.
    Not run in the app yet: the window's first paint and `setTheme` in a real window.
- **State** is what the UI leaves behind and nobody edits by hand: layouts, recent items, command history, column choices ([research](research/state.md)).
  - It has two scopes, as VS Code's storage has: the app's, and each space's.
    The app keeps the opened spaces in order, a closed one's until its 90 days have passed (4.2), the active space, whether the side bar shows, whether its clusters are folded, part sizes, quick-access history, the columns chosen per kind, the colours chosen for contexts, the interface zoom (4.1) and the backups of the settings files' unsaved texts.
    A space keeps its editors, whether its panel shows, its namespace scope, the editors it opened recently, what the person folded in the side bar and the lists they pinned to it.
    Until the person scopes it a space keeps no scope: it follows the namespace its first context names in the kubeconfig, else every namespace.
  - Part sizes are the app's, so switching spaces never moves the splits; VS Code keeps them per profile for the same reason.
    `parts/sizes` holds the side bar's width, the panel's height and the width of a list's details (4.3), each once the person has resized it; the details' is stored as it was clamped when the drag ended.
  - Each value is a key that one module owns and declares beside its code with its scope, version, valibot schema and default, such as `panel`, `namespaces`, `recent` or `pinned` in a space, and `parts/sizes`, `quickaccess/history` or `window/zoom` in the app.
    The webview stores it as `{"version": <n>, "value": <value>}`.
    A read runs the migrations from the stored version up to the key's, then the schema, field by field, and what does not fit, a value with no version, an unknown version or a failed migration falls back to the key's default, so a bad value costs that value only.
    Rust reads two of the webview's keys, `namespaces` and `recent`, for the problem report, which hides those names, and takes each one's `value` at the one version it knows: a key stored at another reads as nothing there.
    A kube test holds every webview key in Rust's `state.json` fixture to its declared key and version, so a bump of one of them fails until the fixture and Rust's reader follow.
    Extensions (M3) get keys in the same scopes.
  - The webview reads everything once as it starts (`state_load`), so its reads are synchronous.
    It sends each change at once (`state_set`), one call in flight, and the changes made meanwhile go together in the next, so a quit loses at most what changed during the last call's round trip.
    An entry with no value takes its key away.
  - `twigo-core` holds the state in memory and in `state.json` in the app-data directory, mode 0600.
    It rewrites the file atomically (temporary file, fsync, rename) a second after a change, and at once on `RunEvent::Exit`.
    macOS delivers ⌘Q, the Dock's Quit and logout as `terminate:`, which ends the app without `ExitRequested` but still with `Exit`, so nothing waits for the webview at quit.
  - A space is dropped with its state once it has been closed (4.2) for 90 days, or the catalog, as noted at each start and at each change, has lacked one of its contexts that long.
    Only those notings move that clock, so a context that is back by the first reading after a long break keeps its space, and one that was closed before the break can still be opened again after it.
    It goes as the app starts, before the webview reads any space; VS Code's per-workspace state grew without bound.
  - A file that cannot be read, or has another version, moves aside as `state.json.unreadable`, and the app starts with nothing remembered, which `problems_watch` lists as `state.set-aside` (4.10).
    Every file Twigo keeps for a person, this one, `protection.json`, `trust.json` and `grants.json`, has a version and a fixture its test reads and writes back byte for byte, so a rename of a wire type that goes to disk fails it ([decision](decisions/kept-files.md)).
    The webview's keys in this one have versions too, and `packages/workbench/test/kept/state.json` holds a stored value of each, which the tests of the workbench and kube read and write back, so a key's schema changed without a new version, or a key declared without a value there, fails them.
    Before the first release a change of format changes the fixture with it, and there are no migrations; from the first release on a change keeps reading each released version through a migration and that version's fixture, and only then does a struct for disk split from the wire's.
  - Secrets never go into the state: they stay in Rust and the keychain (6.2).
  - A feature of the core that keeps state here names its key and its type in a section of its own (`twigo-core/src/state/section.rs`), which the store reads and writes without knowing either, and the core lists the sections it keeps.
    `state_set` refuses each section's key, since only its feature changes it, and the problem report takes the names a space's section says it holds from the section.
    A space's port-forwards (4.6) are one, under `forwards`, and the id the last forward got, in the app's scope, another, under `forwards/last`.
- **What is skipped from VS Code, and why:**
  - Workspace and folder layers: spaces take their place.
  - Profiles and settings sync: later, if users ask.
  - Workspace trust: becomes "kubeconfig trust" (6.2).

### 4.9 Design language (D8)

The legacy app had a deliberate design language.
It lives in `packages/ui`: the tokens, and primitives that draw every recurring pattern, so a feature says what to show and the primitives decide how it looks ([decision](decisions/frontend-architecture.md)).

- **Tokens (`theme.css`).**
  - An azure brand pair (`--brand` at oklch hue ≈245).
    Changing that pair re-skins the app.
    The brand marks matches, the focus ring, the cell flash and primary actions, and accents such as a pod that joined a logs tab; a selected row is a neutral overlay a step above the active state, an editor's text selection is a tint of the brand, `--selection`, that stands apart from the highlight of its other occurrences ([decision](decisions/design-tokens.md)), and a link is content text underlined 1 px in the quiet role, 3 px off the text, whose underline takes the content colour on hover and focus ([decision](decisions/text-roles-and-type-scale.md)), so that blue does not also say what a context coloured blue says.
  - Neutral greys of Twigo's own, an app's chrome and not a tinted dashboard: surfaces and text roles at chroma 0.008 and hue 250, beside the brand's.
    The shell and the side bar share one tone and the editor is the surface that stands out: white under a 0.975 shell on light; on dark the darkest, 0.185 under a 0.218 shell, as VS Code's Dark 2026, JetBrains Islands and Zed arrange them, with card 0.25 and popover 0.27 above both.
    Text stays below white on dark: content at 0.90, and strong, kept for titles and the row in hand, at 0.96.
  - Four text roles, by what the text is worth reading now ([decision](decisions/text-roles-and-type-scale.md), [research](research/typography.md)): strong for the object's title, section titles and the name in the row under the cursor; content for names, values, messages and log lines; support for property labels, table headers and secondary columns; quiet for timestamps, units, a zero count, placeholders and hints, but a field's placeholder, which lies on the field's fill, in support.
    Each is 4.5:1 or more on the shell, the editor, the side bar, a card, a popover, a selected row and a problem row's band (WCAG 1.4.3); the comment over the roles in `theme.css` states the WCAG ratio and APCA Lc of each on the shell and the editor in both themes (colorjs.io 0.7.1), and `roles.test.ts` holds it.
    Two adjacent texts in different roles differ by 25 Lc or by a second cue, a size step or the other weight.
    In the light theme the roles below content stand 20.5 and 8.8 Lc apart on the editor (colorjs.io 0.7.1 with the resolution of `roles.test.ts`, 2026-11-17), and no light values give both steps 25 Lc while quiet keeps 4.5:1 on the shell, so there the second cue carries the rule.
    On a selected row, under the cursor and on a problem row's band quiet takes support's colour, since the tint would take it below 4.5:1, as a field's fill would take a placeholder in quiet.
    Text in a tone reads at 4.5:1 on a selected row, its pill's tint and its own band, but for error text on a hovered error band over the side bar in the light theme, 4.46:1, a pair `roles.test.ts` pins; nothing draws text in a tone there.
  - Tones: error, warn, ok and idle; `--warn` fills dots and edges, and `--warn-foreground` is its readable text.
    A problem row's band is its tone at 9 % for an error and 7 % for a warning (`--band-error`, `--band-warn`, 4.4).
  - Hover and selection are alpha overlays, so they work on any surface, and so are a field's fill and its hover (`--well`, `--well-hover`), a segmented control's pressed plate (`--plate`), a keycap's fill (`--keycap`) and a problem row's band.
  - A two-layer focus ring: a solid brand line, 3:1 or more on any surface (WCAG 1.4.11), and a translucent halo.
  - Hairline borders in alpha tiers, `--border` and `--border-subtle` (below).
- **Type.**
  - The platform's UI font, SF on macOS, as VS Code, in the platform's own anti-aliasing: nothing sets `-webkit-font-smoothing`, whose `antialiased` takes about a quarter of the ink from light text on dark in WKWebView ([research](research/typography.md)).
  - Two weights, 400 and 600, as VS Code and JetBrains, and never 510, which Chrome draws heavier than 600 for the system font with `antialiased` and without it, so the mock would mislead; WKWebView drew it lighter than 600 with `antialiased`, which the app no longer sets, and without it that is not measured ([research](research/typography.md)); sentence case, no capitals.
  - A scale of steps in `theme.css`, each a size with its own whole-pixel line height:
    - `2xs` 11 / 16: key caps, count badges, the words of a mode, menu key hints and the side bar's captions;
    - `xs` 12 / 16: table headers, the kind before an object's title, menus, chips and what waits;
    - `label` 12 / 18: property labels, beside values at 13 / 18;
    - `body` 13 / 18: body text, table cells, the side bar's rows, property values, and section titles at 600;
    - `prose` 13 / 20: event and condition messages and descriptions, and logs and YAML in the monospace;
    - `sm` 14 / 20: buttons and empty states;
    - `title` 16 / 22: the object's title;
    - `lg` 18 / 28: the name of a space over its Home.
  - A literal size stays only with a whole-pixel line height and a reason, each for one place that no step fits: the two letters of a small tile at 9 px, a histogram's axis at 10 px, the confirm dialog's question at 15 px and a stat tile's figure at 22 px.
  - The monospace is JetBrains Mono 2.304, bundled from its release as two WOFF2 faces, 400 and 600, with its licence beside them in `packages/ui/src/styles/fonts`, and first in `--font-mono`: logs and YAML at 13 / 20, the terminal at 12 px.
    The family token turns `liga` and `calt` off, since its code ligatures are contextual alternates.
  - Figures are tabular by column and value type, never on a whole row: counts, ratios, quantities, durations, clocks and addresses in lists (4.4), an Overview value that is a time or figures, and an Overview table's column whose every cell is, since Rust sends no column type.
  - On macOS identifiers in the UI font take SF's stylistic set 6, which the font calls high legibility, so that I, l and 1, and 0 and O, differ: names, namespaces and nodes in lists, the object's title, links to objects.
    `main.tsx` sets `data-platform` on `<html>` before the first render and the rule keys on it rather than on `@supports`, since Inter's set 6 squares its letters.
  - Dense rows: 26 px in the side bar, 24 px in tables under a 28 px header, whose rows carry more columns to read across; icons 16 px, Lucide's 1.5 stroke drawing 1 px lines.
- **Surfaces.**
  Flat parts split by hairlines (4.1), and tabs connect to their content: one shape and one set of rules in the editor area and the panel.
  Table columns resize from their header's edge.
  - The strip is 32 px, and 36 px where it is the window's top row (4.1), on the shell's surface, with a hairline at its bottom.
    A tab is 28 px tall, 32 px in that row, and sits on that edge, 4 px after the strip's start and 2 px from the next tab, with a radius of 6 px at its top, 10 px of padding before its icon and 6 px after its close mark, and at least 72 px wide.
  - The active tab takes the editor's surface and a hairline at its left, top and right, none at its bottom, so it covers the strip's line and opens into its content; its title reads in content in the focused group and in support in another.
    Its fill reaches 2 px under the strip, beneath the content, so no trace of the strip's line shows under it where the strip's edge falls between device pixels, as it does at most interface zooms.
  - An inactive tab has no fill, its title in support and its icon at 70 %; under the pointer it takes the same shape in `--row-hover`.
    A preview tab's title is italic, a tab with changes not applied wears a dot where its close mark is, and a tab focused from the keyboard shows the focus ring inside its shape.
  - An editor tab asks for its title's width, the title capped at 157 px, so that a list's tab, cut at its end with only its close mark after it, comes to 220 px (`TAB_MAX`), the room a list's actions keep for it (4.4), and a permanent editor's tab is its icon alone, 32 px (`PERMANENT_TAB`); a tab with a state mark grows past that by the mark, and a title cut in the middle never goes below its floor, so neither draws over what follows it.
    A tab in the panel has no cap, so a logs tab's title reads whole.
  - A title whose end tells tabs apart is cut in the middle, down to 16 characters, head and tail together, around a middle of at least 2em, and any other at its end: the editor's registration says which (`titleEndTells`), set by objects, diffs, logs, shells and port-forwards, whose titles end in a name or a port, and not by a list, whose kind is its title, a terminal or a new manifest.
  - A list whose URI names namespaces of its own says them in its tab, after a middle dot and its title, `Deployments · payments`, as a list in a group that is not active has no other place to; the title then ends in what tells tabs apart, so it is cut in the middle too (4.2).
  - A session's tab says how the session stands, from its registration's `session`: nothing while it runs, the status dot's pulse while it connects, `ended` after the title in quiet with the icon at half strength once it ended, and the error dot when it failed; logs, shells, terminals and port-forwards say it.
  - The close mark is a 20 px element of `role="button"` with a 4 px radius, not a native button: WebKit's accessibility press on an element of `role="tab"` acts on the first native control inside it ([`actionElement`](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/accessibility/AccessibilityNodeObject.cpp#L1603-L1678)), so a native button there would take VoiceOver's press and close the tab, which the press selects instead.
    A press on the close mark never selects its tab first: dockview activates a tab on its left button's `pointerdown` unless that event's default is prevented ([tabs.ts](https://github.com/mathuo/dockview/blob/v8.9.1/packages/dockview-core/src/dockview/components/titlebar/tabs.ts#L1016-L1058)), and the close mark prevents it.
  - Where the tabs outgrow the strip, dockview's overflow button is a 24 px icon with a 6 px radius and `--row-hover` under the pointer, and its list is drawn as Twigo's menus are: a popover of 8 px radius and 4 px padding whose rows are a menu's, 28 px, 12 px text in content with a 14 px icon; the active tab's row has no mark, since a menu marks a current item with a check where the icon is.
    Dockview 8.9.1 places the list at the click, its inline `top` and `left` the click's `clientY` and `clientX` less the popup anchor's position ([tabsContainer.ts](https://github.com/mathuo/dockview/blob/v8.9.1/packages/dockview-core/src/dockview/components/titlebar/tabsContainer.ts#L532-L537), [popupService.ts](https://github.com/mathuo/dockview/blob/v8.9.1/packages/dockview-core/src/dockview/components/popupService.ts#L61-L66)), which no CSS reaches, so a margin of 28 px, the button's 24 and the menu's 4, keeps it from covering the button wherever the button is clicked.
    It takes its natural width, and container queries on the dockview element hold it no wider than its area less 10 px on each side and no taller than what the area leaves under the strip less 10 px, past which it scrolls.
- **Shapes and fills** ([decision](decisions/shapes-and-fills.md)).
  - One edge per control: a fill or an outline, never both.
    A field rests on `--well`, a list's filter, the logs' fields, Go to and the confirm dialog's typed name, and shows a ring only while it has the focus; the first three take `--well-hover` under the pointer.
    A toolbar picker that shows its choice (`TriggerButton`) takes the same fills, open as hovered, as the folded health filter and the logs' pod and range pickers do; the list's Group button and `TabBar`'s More are bare, in support, with `--row-hover` under the pointer and while their menu is open; a keycap is a fill of its own, `--keycap`, light enough that its text keeps 4.5:1 over a hovered field; the badge of a dialog's cluster is its context's tint alone, and the words of a mode have no fill but under the pointer.
    `Segmented`, for options and filters, is a track on `--well` with 2 px of padding, its pressed choice a plate on `--plate` with its label in strong.
  - Radius follows height: 4 px up to 22 px (`rounded-sm`), 6 px from 24 to 32 px (`rounded-md`), and 8 px for cards, popovers, menus, toasts and dialogs (`rounded-lg`).
    An inner radius is the outer one less the gap between them, never under 2 px (`rounded-xs`): a segmented plate 4 px in its 6 px track, a keycap 3 px in a 24 px field and 2 px in a 26 px control, a menu's row 4 px in its menu.
    What a hover or an active state fills is rounded, but table rows and log lines.
  - Inside a part's edges a hover or a selection is a plate drawn in a hit box of the full size: a side bar's row, 26 px high, takes clicks along the side bar's whole width and draws its plate 6 px in from both edges with a 6 px radius.
  - The views of a part are plates, told apart from the tabs that open into their content: an object's views in the details and in an editor are one `TabBar`, a 32 px row of 24 px plates with a 6 px radius, 8 px of padding at their sides and 2 px between them, at weight 400.
    The shown plate is filled with `--row-active`, its label in content; the others are bare, in support, with `--row-hover` under the pointer.
    A count follows its label in quiet as plain figures, and an object's warning events add a warning mark before their count, which takes the warning tone, so the cue does not rest on hue alone.
    Trailing plates fold into a More plate that opens them as a menu and is named for what it holds, `More views of the object`; the shown one never folds, and where it and More are too wide for the row its label is cut, down to 2em, its whole name in its tooltip ([decision](decisions/parts-give-way-by-width.md)).
  - Hairlines: `--border` on the sashes between the parts, under the tab strips and under a table's header and a group's, and `--border-subtle` under an object's views; the panel's top edge is its sash's line alone.
- **Giving way.**
  A part too narrow for itself gives way in a fixed order of stages, decided by widths its stages cannot change, and folds before it cuts: the window's top row (4.1), the details' row of actions (4.3), a row of views (above), and a list editor's actions and columns (4.4) ([decision](decisions/parts-give-way-by-width.md)).
  An object page's header gives way too, its two first lines cutting their texts first and dropping a fact only after its cut, and so do its vitals' cells and its filter's row, and the page itself from 900 px of editor (4.3).
  A text that is cut keeps its end where the end tells things apart, as a name keeps its last segment (4.4), a context's name its cluster (4.1), an object's tab its name and a forward's its port (above).
- **Motion.**
  An instant-in, gentle-out ladder (`--dur-instant` 100 ms to `--dur-slow` 300 ms).
  Anything bound to a key is instant.
- **Depth.**
  Shadows only on floating layers.
  Popovers, dialogs, menus and toasts are glass (popover at 90 % + backdrop blur + `--shadow-lg`).
- **Restraint, as a rule.**
  - Data stays near-monochrome.
  - Colour belongs to chrome accents and wayfinding: active tab, focus, selection.
  - Kubernetes status uses small semantic glyphs, and colour only for abnormal states (failed, pending, warning).
    A tone has a shape too, so no state rests on hue alone (WCAG 1.4.1): error a filled dot, warn a ring, and a pulse only while a state is in flight.
    Namespaces and labels are never coloured, and a row only when it fails or waits: a band, a 3 px edge and a faint wash in its tone, its status at weight 600 (4.4).
  - Syntax colour lives in Monaco only, from the tokens: keys in the brand, numbers, booleans and null in `--ansi-cyan`, comments in support, and strings and punctuation in content (4.6).
  - Big canvases stay plain.
  - About one primary action per panel.
  - The density target is the JetBrains/Fleet/Linear end, not an airy admin panel.
- **States are designed, not defaulted.**
  Every view state in 3.7 has its own empty, loading (skeleton) or error rendering, with a plain muted icon and one action.
- **How quality is kept.**
  - Tokens only: a lint rule rejects raw colour literals outside `packages/ui`.
  - `packages/ui/src/styles/roles.test.ts` resolves `theme.css` and holds every text role at 4.5:1 on each surface, and the figures the comment over the roles states.
  - Every visual change is reviewed in a browser on the real core, the development host against kind with kwok for 5k-pod lists, in both themes, with before and after screenshots ([decision](decisions/dev-host.md)).
    A state a plain cluster does not show is reached by its recipe in [review states](review-states.md), never by a recorded or scripted page, which would be a mock again.
- **Settled with the owner** on 2026-10-31, from variants on live tokens:
  - the flash on changed cells is the cell's background tint (4.4);
  - the context dot is a filled dot before the name (4.2), dropped on 2026-11-01: the colour now tints the tile and the top of the side bar (4.2);
  - Kubernetes kinds use Lucide icons only, mapped by resource in `packages/kube`.
    Custom resources get one generic icon.
- **Settled with the owner** on 2026-11-01, after [research](research/workbench-chrome.md) into Kubernetes clients, IDEs and tools with many targets:
  - no space tabs and no activity bar (4.2);
  - the title bar is a breadcrumb and a search;
  - flat parts split by hairlines, connected tabs, two weights and sentence case.
- **Settled with the owner** on 2026-11-03, from live mockups after [research](research/workbench-design.md) into Kubernetes clients, IDEs, operations tools and guidelines:
  - the resource list of 4.4 as a whole, grouping included: search in the middle of the title bar, counts and pins beside the kinds, a status bar in the shell's colour;
  - the editor darker than the shell in dark;
  - text tiers at 4.5:1, a solid focus ring, tones drawn by shape;
  - the space's home in an empty editor area (4.1), without the mockup's capacity and trend, for which Twigo has no data.
- **Settled with the owner** on 2026-11-03, from live variants of the Overview (4.3): the object's state before its metadata, and containers as cards whose less used fields fold.
- **Settled with the owner** on 2026-11-15, from live variants in the app's window after [research](research/typography.md) into contrast, type and rendering: the text roles at their lightness in `theme.css` (0.96, 0.90, 0.75 and 0.65 in dark) over the dimmer set the research measured (0.94, 0.87, 0.71 and 0.61), and the platform's own font smoothing over `antialiased` in the dark theme.
- **Settled with the owner** on 2026-11-17, from both versions shown to the owner on the running interface, in the mock and in the app's window:
  - neutrals of Twigo's own, chroma 0.008 at hue 250 on surfaces and text at the lightness they had, so the dark editor and shell are `#101316` and `#171A1E` and no longer the `#121314` and `#191A1B` of VS Code's Dark 2026 ([2026-dark.json](https://github.com/microsoft/vscode/blob/1.145.2/extensions/theme-defaults/themes/2026-dark.json#L82-L108));
  - list rows of 24 px under a 28 px header;
  - the sashes in the full hairline, `--border`;
  - no tint of the context on the tab strips, the title bar keeping its gradient;
  - the status bar's space entry as a full-height block of the context's colour in the bar's corner, not an inset plate.
- **Settled with the owner** on 2026-11-18 and 2026-11-19, on the object page (4.3):
  - one Forward, which always asks which port: `f` and the verb ask whatever the number of ports, and `⇧F` and Forward Port… are gone;
  - an object always opens in a tab of its own, and the tab it was opened from stays; a double-click or ⌘Enter on a list's row opens its object, and the docked details are the quick look;
  - the full page in one column of sections, with no summary column or index beside it;
  - the chevron leads a section's title;
  - a list inside an Overview keeps the order the core gives, as every other list does;
  - copy buttons out of the Tab order;
  - a pill keeps the list's word and takes the worse of the list's tone and the core's findings', as for a rollout past its deadline or one whose pods crash;
  - labels as lines, a pending pod's sentence as it is, shares from 10,000 % as `>9999%`, and no step of its own for the mock's fidelity.
- **Settled with the owner** on 2026-11-22, from live variants on the mock (3.7, 4.10): an error's code as a quiet line under its message with Copy details, the status bar's word for a list that failed by the code's family, a waiting list's cause beside "Connecting", the kubeconfig files that fail as a group of the space picker, a toast once per launch for a file that fails, Twigo's own failing files as a notification, and the report dialog with its facts and its log apart.
- **Settled with the owner** on 2026-12-21, from three variants of the window's left side on a live cluster (4.1, 4.2, [decision](decisions/side-bar-places.md)):
  - the rail of tiles, the side bar and its switcher are one side bar, as tall as the window, of clusters by name and one list of places; the tiles stay where a space is named beside something else;
  - every kind has its icon, which revises 2026-10-31, its count and how many fail, and a kind that has none waits behind `N empty`;
  - port-forwards are a page of the editor area;
  - with the side bar shown, the title bar and the status bar say neither the cluster nor its mode or colour, since the side bar does, but for the status bar's tint in a production context, a cue of its own (6.4);
  - in a word a person reads, a space is a cluster.
- **Settled with the owner** on 2026-12-22, from three variants on a live cluster (4.1, 4.2, 4.4, 6.4, [decision](decisions/no-status-bar.md)): the window has no status bar, which revises the bar and its production tint of 2026-11-03 and its space entry of 2026-11-17:
  - a lost connection is on the cluster's card in the mode's place, and nothing says `Connected`;
  - a list says its rows, its namespaces and its loading before its filter;
  - what waits for the person and a hidden panel's sessions are at the title bar's right end while there are any;
  - a production context lights the top of the window.
- **Settled with the owner** on 2026-12-22 and 2026-12-23, from three variants of the window's top on a live cluster (4.1, 4.2, 6.4, [decision](decisions/window-top-row.md)): the window has no title bar, which revises the breadcrumb and the search of 2026-11-01, and the light and the place of what waits settled before it on 2026-12-22:
  - the tabs with their list's tools are the window's top row, beside the side bar's top with Go to in it;
  - the cluster's namespaces are on its card;
  - what waits and a hidden panel's sessions are at the side bar's foot while there are any, and in the row while the bar is hidden;
  - the row keeps its usual colour in every cluster, a production one too.
- **Settled with the owner** on 2026-12-25, from three variants on a live cluster (3.7, 4.1, 6.2, [decision](decisions/cluster-line.md)): a cluster that is not read is said by one line over each of its views, which revises the sign-in panel of 2026-11-01 and the credentials at the side bar's foot of 2026-12-22:
  - what was read stays under the line, which says how old it is;
  - what was never read is not drawn empty, and nothing under the line repeats it.

### 4.10 Diagnostics

What a person needs when something goes wrong, and what a bug report holds, starts with a file Twigo writes for itself.

#### The log

- **Where.**
  `twigo.log` in Tauri's log directory: `~/Library/Logs/io.twigo.ide/` on macOS, `$XDG_DATA_HOME/io.twigo.ide/logs/` (else `~/.local/share/io.twigo.ide/logs/`) on Linux, `%LOCALAPPDATA%\io.twigo.ide\logs\` on Windows ([`app_log_dir`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/path/desktop.rs#L296-L310)).
  It is not the app-data directory, where the audit log lives (6.4), since that one is a record the person keeps and this one is disposable.
- **How it rotates.**
  Each launch starts a new `twigo.log` and moves the previous run's to `twigo.1.log`, the older ones up by one as far as `twigo.5.log`, so the run that crashed stays whole.
  Within a run a file past 4 MiB moves the same way, so the log takes 24 MiB at most.
  Every file is mode 0600.
  A second launch hands over to the running app before the log opens, so it never moves the first one's file.
- **What a line is.**
  JSON, one line per event: `timestamp`, `level`, `target` (the module path, so `TWIGO_LOG=warn,twigo=info,twigo_kube::credentials=debug` adds the debug lines of one module to the default) and `fields`, whose `message` is words.
  Identifying values travel as fields of fixed names, `context`, `space`, `cluster`, `server`, `user`, `namespace`, `object`, `path` and `url`, never inside the message, so a report can alias a value by the field that carries it.
  The first line of each run holds its facts: Twigo's version, the commit (`local build` for a build that was not given one), the OS and its version, the architecture, the web engine, its version and, on Linux, the variables in force that change how it renders (6.7), and the filter in force.
  The `log` records of Tauri and the libraries arrive as events through `tracing-log`, and so do the `tracing` events of kube-client, hyper-util and h2, each once.
- **Written when it happens.**
  Each line is one append under a lock, so a line is on disk when the call returns, and a panic's record is there before the hook returns.
  A failure to open, move or write the file is said once on stderr, and again only after a write succeeded in between; it never stops the app.
  The audit log (6.4) is written by the same code, but its failures are logged here at error instead, since a launched app's stderr reaches nobody.
  A process that launchd starts has `/dev/null` for stderr (`lsof` on Finder's pid, macOS 27.2.1, 2026-11-21; not run for Twigo from the Dock), so the file is the record of a run there.
  Twigo logs a change of state, not each repeat: a listener that keeps failing logs its first failure and, when it works again or ends, how many followed, and what happens per event goes to `trace`.
- **How much.**
  The filter is `warn,twigo=info`: warnings of any library, and Twigo's own crates from info.
  `TWIGO_LOG` sets it at start, in `EnvFilter`'s syntax ([tracing-subscriber](https://docs.rs/tracing-subscriber/0.3.23/tracing_subscriber/filter/struct.EnvFilter.html)); it replaces the whole default, so `TWIGO_LOG=warn` is warnings only, Twigo's own crates included, and the first line of the run, which holds its facts, is written whatever it says.
  A value that is not a filter is said in the log and the default applies.
  **Set Log Level…** raises Twigo's own crates to info, debug or trace while the libraries stay at warn, until Twigo quits; it swaps the filter at run time and logs the change.
  Set Log Level… (category Help in the palette, and macOS's Help menu) is a quick pick of the three, which says that the choice lasts until Twigo quits, and sends the one picked through `log_level_set`.
- **Reveal Log File.**
  `log_reveal` shows the current file in the system's file manager; Reveal Log File (Help) and the report dialog call it.
  Rust calls the opener plugin, so the webview holds no permission of the plugin's own, as with `url_open`.
- **The webview.**
  Its errors reach the log through one command, `diagnostics_log`, with the window's label, as events of the target `twigo::webview`.
  `apps/desktop/src/main.tsx` sends what the page's `error` and `unhandledrejection` events and the React root's `onCaughtError`, `onUncaughtError` and `onRecoverableError` report, and a failure to start, each with the message, the stack and what caught it.
  An `IpcError` goes by its code alone, since its message can quote what the API server said of a request; the same message and stack are sent once, and the count reaches the log each time it doubles.
  The workbench sends a warning of its own through it, by source: `layout` for a saved editor it left out (4.1).
- **The panic hook.**
  `twigo-log` installs it first in `main`, after the `--dump-env` copy has returned, since that copy never opens the log.
  A panic writes one record in the log's own shape: the time, the thread's name, the tokio task's id where the panic is in one, the location, the message, a backtrace and Twigo's version.
  The log opens first thing in `setup`, and the main window is built once the app's state is managed, so a window that cannot be built leaves its panic's record in the log, and only a panic before `setup` goes to stderr alone.
  A debug build also calls the hook it replaced, so the terminal of `pnpm tauri dev` still prints.
  The hook never panics, which would abort the process, and waits only a moment for the log's lock, since the panicking thread may hold it.
- **What never reaches it.**
  A token, a client key, an exec plugin's output, a Secret's data, a terminal's input or output, the login shell's environment, a kubeconfig's text and a frame, a batch or an object's values.
  `ShellEnv`, the login shell's failure and the oidc refresh's failure print names and statuses only, since an event may carry them.
  The error of a kubeconfig that does not parse quotes the lines around the fault, a token or a client key among them, so no event carries it: the catalog reports a failed file by its path and the line and column of the fault (5.5).
  A server's message for a failed request can quote a value the person typed, so the log carries no such message, and the audit log's `ended` line carries a failed command's code in its place (6.4).
- **A failure's event.**
  Where a failure enters a view, a session, a forward or a command's answer, the log gets one event with `code`, the error's wire name, as a field, and no message: a command answers an error or a plan ends in one, or stops with requests that failed (info), a list or object's upstream is refused, an all-namespaces list cannot get its context's clients, a log stream's state becomes an error, a shell or a terminal ends `failed`, a forward becomes `reconnecting` or `failed`, or is `failed` as it is restored, and a metrics answer cannot be decoded (`answer.undecodable`, at error).
  Each is said once while it holds, since each is logged where its state changes, and a sync command's error is not logged.

#### Twigo's own files that fail

- `twigo_log::problems` lists, once per code for the run, what a file of Twigo's own could not do that leaves the person with less than they set up: `state.set-aside` (their spaces and forwards are gone), `state.unsaved` (until a save works), `protection.unreadable` (every context the policy file sets no mode for is read-only until the person starts over, which moves the file aside, or restores it and restarts Twigo, 4.8), `grants.unreadable` (no agent reads through Twigo and no client or grant can be made until the person restores the file or moves it aside and restarts Twigo, 4.8), `trust.set-aside`, `audit.off` and `audit.unwritten` (nothing is recorded, or a line was lost), and `tokens.unsaved` (the next start asks to sign in again).
  Each is reported where it is logged, with Twigo's words and no path or value; a report of a code replaces its last.
  Each is logged at error where it fails, as are `kubeconfig.unwatched` (5.5) and `policy.file-unreadable` (4.8), while a kubeconfig file that does not parse is a warning, since the person's own file is what is wrong there.
  `audit.unwritten` is raised only by a write that failed, not by a log that could not move aside or open anew, which loses no line, and it goes with the next line that lands; `tokens.unsaved` stays while any user's refreshed tokens are in memory only, the registry holding those users by their oidc key, and goes when the last of them is written back by a later refresh, as `state.unsaved` goes with the next save that works.
- The person's `settings.json` is listed there too, though it is no file of Twigo's own, since what Twigo makes of it changes what the person set up (4.8).
  `settings.unreadable` holds while it does not parse, its top is not an object or it cannot be read, in words that say where (`does not parse at line 2, column 22`) or what failed (`cannot be read (permission denied)`, `cannot be read (the end of a link to it is missing)`), and that Twigo keeps the settings it last read, or its defaults, and has every new terminal go through the policy proxy until it can read the file.
  `settings.invalid` holds while the file has places Twigo leaves out, in words that name the first three by their kind, line and column, and how many more, such as `a value that does not fit its key at line 2, column 23`; it goes while the file cannot be read, since nothing in it is read then.
  Neither quotes a word of the file.
  Each is logged as a warning with the file's path when it is reported or its words change, since the person's own file is what is wrong, and a later read that no longer has it takes it off the list and says so in the log at info.
  The problems of `keybindings.json` never go there: the webview finds them, and its list of them joins Rust's on the page (5.2).
- kubectl's kuberc is listed there too, as `kuberc.unreadable`, while the file kubectl in the login shell reads exists and cannot be used, a read of it has not answered in 5 s, or `KUBERC` names one that is not there, since Twigo runs no credential plugin then (6.2).
  Its words name the file and say why: that it cannot be read, that a read of it has not answered, that `KUBERC` names it and it does not exist, where its documents cannot be split (`line 3: invalid YAML document separator`), that no document is a valid Preference, or client-go's words for an invalid policy.
  It is logged as a warning with the file's path when it is reported or its words change, and a later read that can use the file takes it off the list and says so in the log at info.
- `problems_watch` answers the list and sends it again on every change.
  The list is the run's, not a window's: the files are read before any core exists, and the crates that fail do not know one.
  The window follows it from the start, and raises one notification when a code joins the list, in Rust's words, which say what it means for the person, with Reveal Log File and Report… beside Dismiss (4.7), or, for `protection.unreadable`, Start Over…, and for the codes of the two settings files, Open Settings (JSON) or Open Keyboard Shortcuts (JSON), with those two under more.
  A code listed again with other words raises none, and a code that leaves the list takes its notification with it, so a problem that comes back is told again.
- The policy file that cannot be read locks every context `read-only` (4.8) and says so in the access popover with its reason, which is where it does not parse (`it is not JSON at line 3, column 1`) or what failed to read it (`permission denied`), never a word of the file.
  The person's `protection.json` that cannot be read locks every context the policy file sets no mode for `read-only` and says so too: its popover names the file with its reason and offers no change and no unlock, only Start Over… under the reason, which runs the same command as the notification's, while a blocked toast, which offers no unlock either, and a refused change name the file alone, as the policy file's do.

#### Report a Problem

What a bug report holds, and how it leaves the machine, is Rust's to decide, since only Rust has the log as it was written.
`report_problem`, `report_open_issue` and `report_save` are its commands, in `twigo-core`'s `report` module; Report a Problem… (Help) opens the dialog that calls them.

- **What it holds.**
  - Facts, each with an id, a label and a value: Twigo's version and commit, the OS and its version, the architecture, the web engine, its version and its rendering variables, the Kubernetes versions of the clusters this run asked, without their names, and the place (`file:line`) of the newest panic of this run or the previous one.
    The person can untick the last two.
  - The log: the last 200 records or 32 KiB of `twigo.log` and `twigo.1.log`, whichever is less, as text lines of time, level, target, message and `field=value` pairs, with a field of several lines, such as a panic's backtrace, below its line.
    A record counts for at most 8 KiB of the window, so four fit however long they are, and its text is cut at that size, at a line and a panic's backtrace before its message, with the bytes it left out said, so one long record never leaves the log empty.
    A line that is not a record, which a full disk or a kill leaves torn, shows as `<a line that is not a record>`, never as its text.
  - How many names, paths, tokens, addresses and quoted values the redaction hid, and how many lines it showed as a placeholder.
  - Nothing else: never a kubeconfig, `state.json`, `protection.json`, `trust.json`, the policy file or the audit log.
- **The redaction**, in Rust, so the webview never holds the log as written, in three layers:
  - A field of a fixed name (`context`, `space`, `cluster`, `server`, `user`, `namespace`, `object`) becomes an alias numbered by first appearance in the report, `<context-1>`, `<namespace-2>`, and a `url` or `path` field becomes `<url>` or `<path>`.
    A space is its context, so its alias is the context's.
  - Every name the catalog and the state know, and every value a field carried in this report, is aliased with the same alias where it stands in free text as a whole token, the longest first and in one pass, so an alias is never read again.
    The catalog's are each context's name, cluster, user, namespace and server (as a URL, as host and port, and as host, except that a loopback server is not known by its bare host, which is also every forward's address), and the state's are every space, the namespaces each space is on, and the namespaces and names of its saved forwards' targets and of its recent editors' objects and lists, a comparison's two objects and an edit's diffed object among them.
    A server is its scheme, host and port wherever a field or the text writes it, so a URL with a trailing `/` or a path (Rancher's `/k8s/clusters/<id>`) is the same server as the kubeconfig's, and what follows its alias in a URL goes with it.
    A name shorter than three characters is aliased where a field carries it and stays in free text, where it would garble the words around it.
    The rows of a list are not among them, nor are objects that no saved forward or recent editor (a space keeps 20) names: a name that no field carries and no list holds reaches the report only by the fixed patterns.
  - Fixed patterns: the home folder of the process and of the login shell becomes `~` and the account's name `<account>`, JWTs and the credentials after `Bearer` and `Basic` `<token>` (a word of lowercase letters only after them is prose, as in `Basic information`, and stays), emails `<email>`, URLs `<url>`, addresses other than loopback `<address>`, and every double-quoted string `"…"`, unless it holds nothing but aliases.
    An address is found bare, with a port, in brackets, in a list, after a word and a colon (`node:10.0.0.21`) or a dot, and as a prefix (`fd00:10:96::/112`).
    What a letter, a digit or `_` joins to a word (`pod10.0.0.16`) stays, and so do the tail of a longer dotted number (`2.8.11.9` of WebKit's `22625.2.8.11.9`), a time, a port and a version of three parts; a four-part number up to 255 (`1.0.0.1`) and a serial of eight hex groups go as addresses.
  - No hashing: a hash of `prod` or `default` is reversed by trying names, while an alias says nothing outside its report.
- **The Kubernetes versions** are what `cluster_version` last got from each context's clients, which the window asks for the open space's context once its cluster has answered, and after a failure again as a view that shows it opens, kept with those clients, so a context whose kubeconfig changed forgets its version.
  The report sends no request, and a context nobody opened has no version in it.
- **What leaves the machine, and how.**
  Twigo itself sends nothing: the person chooses a way out, and every one is theirs to press.
  - Open Issue on GitHub: `report_open_issue` takes the ids of the facts left ticked, states them again from this run, and has the opener plugin open `…/issues/new?template=bug_report.yml` with them as its `environment` field.
    The link stays under 6,000 characters: past that it opens the bare template, which takes some 170 distinct Kubernetes versions in one run to reach (measured on 2026-11-22 with five facts and a 100-character panic place).
    A request without a GitHub session got `302` at 7,001 characters, `500` at 7,051 and 8,001 and `414` at 8,201 (`curl -s -o /dev/null -w "%{http_code}"` on `github.com/cli/cli/issues/new?title=t&body=<n × a>`, 2026-11-22); the limit for a signed-in person was not measured.
    The log never goes in the link: opening a link sends it to github.com and keeps it in the browser's history, so the dialog's click handler writes the log to the clipboard, where `report_open_issue` could not, and the person pastes it into the form's Logs field.
  - Save…: `report_save` asks where, through the same dialog as a logs tab's download, and writes the text the person sees as `twigo-report-<date>.txt`, which the form's upload field takes.
  - Copy: the text as it is, in the webview.
- **The form.**
  `.github/ISSUE_TEMPLATE/bug_report.yml` has one `environment` textarea, which the link fills, a `logs` textarea that says to paste what Twigo copied, an optional `upload` field for a saved report, and never asks for a kubeconfig.
  A Rust test fails if the `environment` field is gone or renamed.
  An issue is public, so the dialog tells the person to read the text first.
- **The dialog.**
  A window-level dialog beside the trust dialog and the approvals (`packages/workbench/src/parts/Shell.tsx`), not an editor, so it opens with no space.
  `ProblemReport` asks Rust for the report when it opens, and the dialog shows it until it closes.
  - The issue's facts are read-only, with a tick on those the person may leave out.
  - The log is one editable monospace field, with a line that says how much the redaction hid (`Twigo hid 6 names, 2 paths and 1 token; read it before you paste`) and Reveal Log File beside it.
  - It says that the issue is public, that nothing leaves the computer until the person chooses and that Twigo itself sends nothing, and links GitHub's private reporting of a vulnerability for a security problem (`SECURITY.md`).
  - Open Issue on GitHub writes the log as the person sees it to the clipboard in its click handler, before `report_open_issue`, since WKWebView may not allow the write after an IPC round trip (not verified); then the dialog closes with a toast that says where to paste the log.
    Save… sends `report_save` the text of the facts left ticked above the log, and Copy puts the same text on the clipboard.
  - A failure of any of them shows its error in the dialog with its code, as every error does (3.7).

#### When Twigo's own code stops an item

A list, an object page, a logs tab, a shell, a terminal or a forward whose task panicked ends with `internal.panic` (2.1), and its view says so in one wording, which `INTERNAL_ERROR` in `packages/workbench/src/internalError.ts` keeps: "Twigo hit an internal error" and what stopped (`This view stopped.`; a shell's or terminal's scrollback says that this shell stopped).
It shows the code as every error does, keeps Rust's own message (`Twigo stopped this list on an internal error`) in Copy details, and offers Report…, which opens the report dialog.
A toast of `internal.panic` says it the same way, since `notifyError` decides it for every caller: the title without what stopped, the code with Copy details, and Report… beside them, for a plan whose run panicked (2.1) as for a forward that failed on it.
Reopen is offered where the view can open again:

- a list, an object page, an embedded list, a row's details, a home tile and a comparison of objects subscribe anew, a tile reopening the home's four counts together;
- a logs tab drops its session and opens another, keeping what it reads and how it shows it;
- a shell or a terminal starts a new session, which it cannot resume, and its banner carries the code and Rust's message as every error does;
- a forward is started again by Start.

A view that keeps something of the item says so over it: the YAML tab keeps a held edit under a bar with the same words and offers, and a comparison of an object that stopped after its manifest came keeps its last text under one.

## 5. Commands, keybindings and extensions

### 5.1 Commands, menus and context keys

```ts
interface CommandDescriptor {
  id: string; // "k8s.resource.delete", "workbench.action.quickOpen"
  title: string;
  category: string; // palette group: "Kubernetes", "View"
  icon?: LucideIcon;
  enablement?: string; // when-expression, evaluated against context keys
  requires?: { when: string; reason: string }[]; // each says why it cannot run while it fails
  danger?: boolean; // destroys what it acts on
  sends?: "write" | "exec"; // the class of request it asks the gate for
  internal?: boolean; // acts on what its caller names, so no list offers it to a person
}
interface Command extends CommandDescriptor {
  run(args: unknown, lookup: Lookup): void | Promise<void>;
}
```

- **One namespace for commands**, as VS Code's CommandsRegistry.
  Every UI action is a command, including the single-key table verbs.
  An id is dotted camelCase, `workbench.action.quickOpen` or `k8s.resource.delete`, and a person's `keybindings.json` names it, so a release freezes it ([decision](decisions/context-keys-and-commands.md)).
  A command that acts on what its caller names in its arguments is `internal`: the palette, the keybindings' completion and their schema leave it out, and a user rule that names it still binds it, as VS Code's `_` commands.
  A command that acts on what is in hand, the object of an object editor or a list's selected row, or the forward of a forward's tab or a Port forwards row, is public: its enablement reads the keys that say one is in hand, so the palette offers it only there, and a user rule binds it under a `when` of the same keys.
- **Backend commands.**
  - All Kubernetes operations: apply, delete, scale, restart, rollback to a revision, drain, cordon, trigger, suspend, Helm, a shell or an attach in a pod (4.6), and a Reveal of secret-grade data (3.6).
  - A rollback, as an apply, plans from a preview the person has read: `rollback_preview` dry-runs kubectl's request and keeps what it prepared under a `PreviewId` for the page, and `PlanRequest::Rollback` takes it (6.5).
  - A change of a context's protection: the person's mode, the type they mark it as, and an unlock (6.4), which send nothing to a cluster, and starting over from the person's protection file that cannot be read (4.8), which acts on no context.
  - Each is an action of the command bus in `twigo-core`, planned first through `command_plan`.
    Rust refuses what the policy blocks before anything is asked, finds what it acts on with clients bound to the cluster they reach, which the plan then runs on, decides on the policy again for the whole list its reads made, as a drain's evictions, and answers with what it will do, in words and as the equivalent kubectl or helm command where one does exactly that, and the friction its blast radius asks for in the context's mode (6.4), or for a start over, which acts on no context, the protection file's name typed.
  - A Reveal shows one Secret's value or one place of the revision an open Helm release shows (3.6).
  - The webview draws the friction and runs the plan by its id through `command_execute`, with what proves the friction was met: the name typed, the countdown passed.
    Rust checks the proof, the policy for a change of protection or a start over and the bus for any other command, runs a plan once, only from the page that made it and on the cluster it was planned for, refuses it when the mode now asks for more, and decides on the policy again; the run gets its clients from the bus, refused once the context reaches another cluster, and the gate checks each request as it goes out.
    The UI writes only through a plan's run: its own clients refuse every write and exec, and a run's pass only the writes its plan listed, under the mode (6.4), so a run that sends one its plan did not show is refused and the cluster receives nothing.
    A drain therefore evicts no pod that came on its node after its plan: one still running stops it, the node cordoned, with the pods named and the way on, a drain planned again, and one that has finished it leaves and names in its result, as it holds nothing on the node.
    The one exception is an apply preview's dry run that the gate takes for a write (6.4).
    A delete or a drain that waits for its objects to go says that it cannot watch them once the context reaches another cluster, since what that one holds says nothing of them.
  - `command_cancel` drops a plan, or stops a run where stopping leaves what it sent standing, as the wait for a deleted object to go.
  - Args are resource references (`ResourceRef`), never full objects.
    What a command still needs is asked in quick access, as VS Code's input box: scale's replicas, prefilled with what the row says.
- **A command says what it needs and what it sends**, beside its enablement:
  - `requires`, conditions that each give the words for why the command cannot run while they fail, as `resource.capability.patch` with `You may not restart it`; the command is disabled with the first that fails, which the details' row shows on a pinned verb kept in its place (4.3), while a resource command's other menus hold its requirements in their `when` and leave the item out;
  - `danger`, that it destroys what it acts on, which menus draw in the error tone;
  - `sends`, the class of request it asks the gate for, `write` or `exec`.

  While the active space's context is `read-only` (`context.readOnly`), a command that sends, whose enablement and requirements hold, is drawn locked in menus and rows of actions: dimmed, with a lock and `prod-eu is read-only`, a destructive one keeping its error tone.
  A menu whose locked commands all give one reason says it once, over them, and each has only the lock.
  A failing requirement draws it disabled with its words instead.
  The palette draws no lock: it lists a command that can run as any other.
  A locked command still runs, so that the gate refuses it and offers the unlock where the person may lift it (6.4); a space of several contexts has no one mode, so nothing shows a lock there, and the gate decides alone.

- **Menus are data that point at commands**, with `group`, `order` and `when`, as VS Code's MenuRegistry, and `pin`, a when-expression where the item keeps its place on a row of actions, before More (4.3).
  The menu IDs:
  - `resource/context` (row context menu)
  - `resource/details` (the row of actions in the header of the details and of an object editor, 4.3, whose first two pinned verbs a hovered row shows, 4.4)
  - `resource/marked` (marked rows' bar, 4.4)
  - `editor/title`
  - `panel/title`, `panel/empty` (the panel's strip and what an empty panel offers, 4.1)
  - `edit/toolbar`, `edit/changed`, `edit/conflicts`, `edit/immutable`, `edit/diff`, `edit/answer` (the YAML editor's toolbar and the bars of what an apply answered, 4.3, 6.5)
  - `edit/server`, `edit/preview` (the bars of the server's diff and of a ready preview)
  - `helm/marked`, `helm/revision`, `helm/revisions`, `helm/text` (a release's marked bar, a revision's menu, the comparisons of History and the bar over a text, 4.3)
  - `rollout/revision`, `rollout/changes`, `rollout/marked`, `rollout/diff` (a workload revision's menu, the actions of What changed, the bar of its marked revisions, and the bar of a rollback's tab, 4.3)
  - `forward/context` (a row of the Port forwards page, 4.6)
  - `space/context` (a cluster's row in the side bar, 4.2)
  - `menubar/file`, `menubar/edit`, `menubar/view`, `menubar/go`, `menubar/window`, `menubar/help` (the native menu bar)

  The native macOS menu is generated from the registry, replacing legacy `menu.ts`'s hand-written list.

- **Commands on an object** take their subject from their argument, else from `object.subject` where an object editor runs them, else from the list's selected row (`list.uri`), which for a workload's row is the object it stands for (4.4).
  - Their keys work while `listFocus`, and while an object editor's Overview holds the focus outside a text field, where `pageFocus && !inputFocus && object.subject` stands for the list's focus, so a key typed into the page's filter is the field's.
  - Show YAML, Open Details and Open in Editor need `list.uri`, so an object editor does not offer them.
  - Forward is one command, `k8s.resource.forward`, on `f`: it asks which of the target's ports, the default first, and goes to the forward a port already has rather than start a second; there is no `⇧F` and no Forward Port….
  - `k8s.resource.openEditor`, Open in Editor, is on ⌘Enter, and a double-click on a list's row runs it.

- **Commands on a forward**, `k8s.forward.openTab`, `openInBrowser`, `copyAddress`, `stop`, `start`, `changeLocal` and `remove`, take their forward from `forward.id`, which a forward's tab and the Port forwards page's selected row answer, as the commands on an object take `object.subject`.
  They are public, and each is enabled by the `forward.*` keys it needs, so the palette offers it only where a forward is in hand, and a forward's own keys (`forward.running`, `forward.startable`) say which of Stop and Start it is.
  Open is enabled only from the Port forwards page (`forwardsFocus`), not in a forward's own tab, which is the forward it would open.
  `k8s.forward.open` takes the target to forward in its arguments and is internal.

- **Context keys** are typed values scoped to the focused element.
  A `when` expression evaluates them, with the subset of VS Code's grammar and its precedence and coercions ([`contextkey.ts` at 1.144.0](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/platform/contextkey/common/contextkey.ts)): `==`, `!=`, `&&`, `||`, `!`, `=~`, `in`, `not in`, `<`, `<=`, `>` and `>=`.
  A regex ends at the first `/` that no backslash escapes and no character class holds, as `/a[/]b/` has it, and its flags are the letters `i`, `g`, `s`, `m`, `y` and `u` that follow it, any other letter being a token of its own; it keeps its flags but `g` and `y`, which would make one test depend on the one before it, and one that does not compile, like any other mistake in an expression, is a `WhenSyntaxError` that names its offset.
  A parse gives the form VS Code's parser gives, which its `ContextKeyAndExpr.create`, `ContextKeyOrExpr.create` and `negate` make: the terms of an `&&` and an `||` are flat, sorted and unique, an `||` among the terms of an `&&` is distributed where the sort puts it last, `x || !x` is `true` and `x && !x` is `false`, and a `!` is pushed through `&&` and `||`, over another `!` and into a comparison.
  So `!(a < 5)` is `a >= 5`, which a key that is unset or holds no number does not satisfy either, and `a < 5 || a >= 5` is `true` for any key.
  The evaluation, the hint's truth table and the implication of 5.2 all read that one form (`packages/workbench/src/contextkey/form.ts`), so they agree on every expression.
  Building a form has a limit, which VS Code's parser has not: `(a || b) && (c || d) && …` doubles its form with each pair, so twelve pairs, 168 characters, make 53,249 terms, and fifteen, 216 characters, 524,289, which took 10.2 s to parse here and 2.3 s in VS Code's parser (`parseWhen` and `Parser` of 1.144.0 in Vitest, 2026-12-08).
  Building counts each term that `&&`, `||` and a negation make, the ones it drops included, and stops past 10,000 (`MAX_TERMS`), so the limit is on the work and not on the finished form: seven pairs of distinct keys, `(a0 || b0) && … && (a6 || b6)`, end as 1,025 nodes after 17,699 terms of work, and `false && !(a0 && b0 || …)` with 8 pairs as the one node `false` after 10,580 (`Budget.spend` summed over `parseWhen` with the bound lifted, in Vitest, 2026-12-08).
  Past it the `when` is too large, and a rule of a person's with one is a `keybindings.when-invalid` problem (5.2) and one of ours throws where the registry is strict.
  The bound holds a rule's own text to a few alternatives, six pairs of the one and seven of the negated `!(a && b || …)`, and the largest built-in rule counts 54; the slowest rule below it, a flat `||` of 5,000 comparisons, takes 165 ms to parse, and a rule past it is refused in 2 ms or less (the same probe).
  A comparison reads its number as `parseFloat` does, so `1px` is 1 and `0x10` is 0, and a value with no number in it is a `WhenSyntaxError`: VS Code keeps the text, and such a comparison never holds there, whatever the key's value, so Twigo refuses it, a typo being a finding and not a rule that never holds.
  Two more differences change what an expression means.
  `<` and `>` end a word here, so `selection.count>1` is a comparison, where VS Code's scanner counts them among the characters of a word and reads it as one key that nothing sets ([`stringRe` in `scanner.ts` at 1.144.0](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/platform/contextkey/common/scanner.ts#L302)).
  A regex keeps its flags, which VS Code's [`cmp` and `equals`](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/platform/contextkey/common/contextkey.ts#L1450-L1478) leave out, so `a =~ /x/ || a =~ /x/i` keeps both terms here and is `a =~ /x/` there, which does not match `X`, the first of two such terms being the one it keeps (VS Code 1.144.0's `Parser` and `parseWhen`, run on both in Vitest, 2026-12-08).
  The parse also gives the keys the text names, as written, so a typo that the form collapses away, as in `typo || !typo` and `listFocus && false && typo`, is still a finding.
  **Every key is registered**, in `ContextKeyRegistry` (`packages/workbench/src/contextkey/registry.ts`), with a line of description and whether it is internal.
  A family is one entry ending in `.*`: `capability.*` and `resource.capability.*`.
  The workbench registers its own keys when it is built, and each part of `packages/kube` registers its own beside the commands that read them, so a feature's keys sit with the feature.
  A key registered twice is refused.
  **Setting, scoping or answering a key nobody registered is a programming error**: it throws in tests and in the development build, while the release build sets and reads it anyway, since nothing in front of a person may throw.
  Every answer goes through `ContextKeys`: `lookup` checks the key a `when` asks for, and `overlay(base, values)`, which a menu built for a row or an editor answers its own keys with, checks each key of `values` where it is built, so a misspelt one throws although no `when` would ever ask for it.
  **A public key is the person's**: completion and the schema of `keybindings.json` offer it and this section lists it.
  An internal key is plumbing, an address, a JSON string, a family answered from a request or a key that only a menu's lookup answers, which no keybinding's lookup holds, and is named here only where a design rests on it, in the first list below; a rule may still read it.
  **A rule's `when` that reads a key nobody registered** is left out of the keybindings and reported (5.2), so a typo in a key is a finding and not a rule that never holds.
  The internal keys a design rests on:
  - `object.uri`: the URI of the editor whose Overview holds the focus, the list editor's for the details, which the page's own commands act on, and unset while another view is shown
  - `object.subject`: the object an object editor shows, as `resource/details` names it, once discovery has named its resource; the commands of a resource take it as their subject where they are given none, and the details set none, their verbs acting on the list's selected row
  - `list.uri`: the list editor's URI on its scope, so a command on rows acts on that list's selected row or marks, and on nothing where no list is named (4.4)
  - `forward.id`: the forward a Port forwards row or a forward's tab is, on the list's scope and the tab's, which the forward commands act on
  - `userFile.name`: the settings file a tab shows, on the tab's scope beside `userFile.dirty`, `userFile.changed` and `userFile.saving`, which the file's commands act on, so a rule on Save, Discard Changes, Reload, Keep mine or Reveal File acts only from its tab (4.8)
  - `rollout.page`: the page whose History revisions are marked; `rollout.current` and `rollout.older` are answered for the row a History menu is built for and no keybinding's lookup holds them (4.3)
  - `helm.page`, `helm.revision`, `helm.previous`: the release page a command was run from, the revision it shows and the highest one below it that Helm keeps (4.3)
  - `operationUndo`: the spaces whose last action an undo puts back now
  - `cluster.streamNeedsCreate`: on the scope of a list and of an object editor, true while `cluster_version` says `streamNeedsCreate`, that is while the release whose features the space's server runs is 1.35 or later, which asks `create` on `pods/exec`, `pods/attach` and `pods/portforward` of a WebSocket upgrade as well as `get`; false for a release not read, so Shell, Attach and Forward then ask `get` alone (6.3)
  - `capability.<verb>.<resource>[/<subresource>]`, the resource by kubectl's name (`capability.create.jobs.batch`), and `resource.capability.<verb>[/<subresource>]` for the selected object's own resource, a workload's its kind's and not the list's, which a command of every resource, as delete, cannot name.
    A list asks `access_review` for the keys some command's enablement or requirements read, in the selected object's namespace and, for its own resource, by its name, which a rule that lists `resourceNames` needs, and so for a hovered row while its icons show (4.4), until they go; Rust answers each with a SelfSubjectAccessReview kept with the context's clients, for the whole resource first and by name only when that says no, and asks about a namespace in that namespace, as kube-apiserver authorizes it.
    The Delete of the marked rows reads `marked.capability.delete` instead, the list's delete asked for each marked row, and true only where every answer is.
    A key holds until its answer says no, and one the cluster cannot answer holds, so only what RBAC refuses is disabled and the server still decides.
    The selected row is asked about at once where the list's last ask is more than 200 ms (`CURSOR_REST_MS`) old, and otherwise once the cursor has rested on it that long, so a single move or click asks as soon as it comes and a held key, whose keyboard's initial delay is longer than that rest, asks about the row it moves to first, the row of its first repeat and the row it stops on; the answers of the row it left are gone at once, so its keys hold until the new answer comes.
    A refusal is asked again every 30 s while its row is still asked about, and an access review that fails drops its answers and keeps the time of its ask, so the next ask sends it again and the rest counts from the failed one.
    Until a hovered row's own answers come, its icons read the last answers in its namespace of the keys asked without a name, `capability.*`, which hold for every object there; an answer by name, `resource.capability.*`, never stands in for another object, and a key nobody has answered holds.
    A review of the selected or the hovered row that fails drops, with that object's own answers, its namespace's answers of the keys they held, so the row's icons, and those of its namespace's rows with no answers of their own, read those keys as held again, as the details do.

  The public keys:
  - `space.id`, `space.contexts`, `space.multiContext`, `space.count`
  - `context.name`, `context.readOnly`, `context.mode`, `context.unlocked`
  - `listFocus`, `editorFocus`, `inputFocus`
  - `pageFocus`: the focus is in the details or an object editor while their Overview view is shown, which the bare keys of 5.2 and the filter's `/` and Escape read
  - `object.filtered`: that page's filter holds text
  - `inQuickOpen`, `quickOpenToSide` (the open provider opens rows to the side), `quickOpenCanPickMany` (it takes ticked rows)
  - `resource.group`, `resource.kind`, `resource.namespaced`, `resource.scalable` (discovery lists its `scale` subresource), `resource.logs`, `resource.shell`, `resource.forward` (its kind has logs, a shell or ports to forward)
  - `resource.selected`: a command of a resource has an object to act on, the list's selected row, or an object editor's once discovery names its resource, and false in a list inside an Overview
  - `resource.cordoned`, `resource.suspended`, `resource.ended`: what the selected row's cells say, or an object editor's printed cells (`header.printed`) once its Overview has come, so a menu offers Uncordon only on a cordoned node, Resume only on a suspended Job or CronJob, and neither Suspend nor Resume on a Job that ended
  - `resource.noContainerRuns`: on the scope of the details and of an object editor, true only while the object's Overview lists containers and none of them runs, on every view (4.6)
  - `editor.open`, `editor.permanent`, `editor.type`: an editor is open, the active one is its space's permanent one (Close, Keep and Move Editor are off while it is, unless the panel has the focus or a maximized panel that holds an editor covers it), and the kind of the active editor's address (`list`, `object`, `diff`, `logs`, …)
  - `detailsOpen`, `listMarked`, `panelVisible`, `panelMaximized`, `shellEnvironment`, `operationCountingDown`
  - `logsFocus`, `logs.lines`, `forwardsFocus`, `terminalFocus`: the focus is in a logs tab, its lines, the Port forwards page or a terminal
  - `panelFocus`: the focus is in the panel
  - `exec.open`, `exec.ended`, `terminal.open`, `terminal.restartable`: a shell or a terminal is open, and the active tab's has ended or can start again
  - `debug.open`, `debug.ended`: a debug container's tab is open, and nothing runs in the active one, its form included
  - `forwards.runningCount`: how many forwards of the active space run
  - `forward.selected`, `forward.running`, `forward.startable`, `forward.movable`, `forward.web`: the row or tab is a forward, and whether it is not stopped, can start again, can move to another local port and serves a page that opens in a browser
  - `edit.object`, `edit.new`, `edit.draft`, `edit.edited`, `edit.based`, `edit.dirty`, `edit.answered`, `edit.conflicts`, `edit.keepable`, `edit.ready`, `edit.unshown`, `edit.policyLocked`, `edit.applicable`, `edit.recreate`: the YAML editor's text and the answer of its dry run, which its toolbar and bars read (4.3, 6.5)
  - `rollout.ready`, `rollout.policyLocked`, `rollout.applicable`: a rollback's tab and the answer of its dry run, which Roll Back reads; `rollout.marked`, `rollout.pair`: the revisions marked in the History view, which the page's or the inspector's scope holds while that view is shown (4.3)
  - `helm.tab`, `helm.marked`, `helm.noCommand`, `helm.canReveal`, `helm.canHide`, `helm.canRevealAll` and `helm.canHideAll`: a release page's view and marked revisions, and what it can reveal or hide (4.3)
  - `panelHasEditor`: the panel holds an editor, which Maximize Panel Size needs (4.1)
  - `logsReopenable`: the active space has a closed logs tab to bring back, for Reopen Logs (4.3)
  - `platform`

### 5.2 Keybindings

- **Resolution as in VS Code's `keybindingResolver`.**
  - Rules carry a weight: core < built-in extension < extension < user.
    The last matching rule whose `when` holds wins.
    A rule whose command is disabled where the key is pressed does not fire, and the key goes on to the rule under it, a user rule's included.
  - A command's key hint, in menus, tooltips and the palette, is its winning binding that no later rule of another command takes: rules on the same presses, or on chords that start or continue its own, whose `when`s between them hold wherever the binding's does.
    A rule alone takes it where the binding's `when` implies its own, as VS Code's [`_addKeyPress`](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/platform/keybinding/common/keybindingResolver.ts#L177-L218) weighs each: `whenIsEntirelyIncluded`, structural and of any size.
    Rules take it together where their `when`s cover the binding's, as one under `w` and one under `!w` do, as far as the expressions' structure shows: each comparison counts as a fact of its own, so `a == 1` does not rule out `a == 2`.
    Where the binding's `when` and the rules' hold more than twelve different comparisons, rules that take it only together are not weighed, and the command keeps its hint.
    Where the layout maps two rules to one press the earlier command has no hint.
    Whether the later command is enabled is not weighed.
  - **A removal** in the user's `keybindings.json`, `{ "key": "mod+k", "command": "-k8s.resource.delete", "when": "listFocus" }`, drops bindings of the weights below the user's as VS Code's does ([`keybindingResolver.ts` at 1.144.0](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/platform/keybinding/common/keybindingResolver.ts)): those of that command whose presses begin with the removal's, any where it has no `key`, and whose `when` implies the removal's, any where it has none or it is `true`.
    Implication is VS Code's `whenIsEntirelyIncluded`, structural and of any size, over the parsed forms of the two expressions (`packages/workbench/src/contextkey/included.ts`), in which `a >= 5` and `!(a < 5)` are one expression.
    It proves what that form shows and no more, so `a < 5` does not imply `a <= 5`; two regexes of one source but other flags are two expressions, which VS Code's comparison does not tell apart.
    A removal never drops a user rule.
  - **A key** is chords separated by spaces (`mod+k mod+s`), as in VS Code's `keybindings.json`, each chord prefix modifiers and a key: `mod` is ⌘ on macOS and Ctrl elsewhere, `ctrl`, `shift` and `alt` are themselves, and `cmd`, `meta` and `win` are the system key.
    The rest of the chord is its key, so `mod++` is `mod` and `+`.
    The key is a character, which follows the layout; a name for a key with no character, which sits on its `KeyboardEvent.code` whatever the layout (`enter`, `escape`, `tab`, `space`, `backspace`, `delete`, `insert`, `home`, `end`, `pageup`, `pagedown`, `up`, `down`, `left`, `right`, `f1` to `f24`, `numpad0` to `numpad9`, `numpad_add`, `numpad_subtract`, `numpad_multiply`, `numpad_divide` and `numpad_decimal`); or a physical key in brackets by its code, `[Backquote]` or `[KeyA]`, for the text, editing, navigation, function and numpad keys of VS Code's `ScanCode` ([`keyCodes.ts` at 1.144.0](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/base/common/keyCodes.ts)), and not its media, browser, launch, power and IME keys.
    A binding by physical key is one press on every layout, as the terminal's New Terminal and Toggle Terminal, `ctrl+shift+[Backquote]` and `ctrl+[Backquote]`, are, which a character that needs Shift on one layout cannot be; its label prints what the layout has on that key, ⌃⇧\` on a US one and ⌃⇧< on a German one.
    A rule for one platform says so in its `when`, `platform == mac`.
  - **The person's file is one source**, at the user's weight, replaced as a whole whenever `keybindings_watch` answers with the file or sends it again.
    Rust sends the rules whose shape it could read with the place of each part (4.8), and the webview checks the keys, the commands and the `when`s, which only it can: what is wrong is told by place to the file's editor, as markers, and as one problem of the file to the problems the page shows, `keybindings.invalid`, whose notice opens the file and counts rules, not problems, since a rule may have several: those left out, Rust's for their shape and the service's that do not parse, and apart from them those the service keeps while what they name is not there.
    A file that does not parse keeps the rules last read, or none at start, and says so as `keybindings.unreadable`; both go when the file reads again.
  - **The service keeps what it can read and reports the rest**, so one bad rule in a person's file costs that rule alone.
    A source of rules, one per place they come from, is registered with its weight and replaced as a whole, in one change; the chord a person is half way through is dropped when the rules change.
    Only a person's and an extension's rules are written by someone else: a core or built-in rule that cannot be taken throws in tests and in the development build, as a key nobody registered does, and the release build leaves it out.
    A user rule for an internal command binds it (5.1).
    A rule that does not parse is left out, and one whose command, context key or key is not there is kept, to apply once it is; `problems(source)` answers for each with the place its writer gave the rule, a code and words that name no text of it:
    - `keybindings.key-invalid`: the key does not parse;
    - `keybindings.key-unmapped`: the layout has no key that types it, so the rule holds again on a layout that has;
    - `keybindings.when-invalid`: the `when` does not parse, its words naming the offset, or is too large (5.1);
    - `keybindings.unknown-command`: a person's or an extension's rule names no command, checked again whenever the commands change, since kube's join after the workbench is built;
    - `keybindings.unknown-context-key`: the `when` of a person's or an extension's rule reads a key nobody registered (5.1).
- **Dispatch** happens on `KeyboardEvent.code`, mapped through the active keyboard layout.
  - WebKit has no Keyboard Map API, so `twigo-keyboard` supplies what each writing-system key types, plain, with Shift, AltGr (Option on macOS) and both, and on macOS with ⌘ held, and `keyboard_layout_watch` sends every change.
    - macOS: TIS names the layout and `UCKeyTranslate` reads its keys; the distributed notification `kTISNotifySelectedKeyboardInputSourceChanged` reports a switch.
    - Linux: xkbcommon reads the keys of the active layout, the XKB group.
      GDK 3 shows the group only on key events, and on X11 signals nothing when only the group changes.
      So on X11 the keymap comes from the X server through xkbcommon-x11 and XKB events on a connection of the crate's own, since the server keeps one keyboard state for all clients.
      On Wayland only the focused client hears the group, so a `wl_keyboard` of GDK's own connection receives the keymap and the group, as Firefox keeps one.
    - Windows: `ToUnicodeEx` reads the keys of the UI thread's layout, and a TSF profile activation sink reports a switch, as VS Code's native-keymap does.
    - TIS, GDK and Windows' per-thread input language answer only on the UI thread, so the watch starts there and keeps the latest layout for any thread to read.
    - A dead key maps to the character it shows alone: `^` for French `BracketLeft`.
  - The keybinding service maps bindings as VS Code's keyboard mappers do.
    Letter shortcuts follow the character on Latin layouts (QWERTZ, AZERTY, Dvorak) and fall back to the US key position on non-Latin layouts such as Ukrainian.
  - Labels show what is printed on the key.
- **Bare keys** fire only in `listFocus` or `pageFocus` and never inside inputs or Monaco.
  This keeps legacy `isTypingTarget`.
  Quick access's input is the one exception, for ↑, ↓ and Enter under `inQuickOpen`: they edit no line of text, and drive its list as in VS Code's quick input.
  On macOS ⌃N and ⌃P move the cursor down and up too, as VS Code binds them under the same `inQuickOpen` ([`quickOpenSelectNext` and `quickOpenSelectPrevious`](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/workbench/browser/actions/quickAccessActions.ts#L245-L279)); the footer names ↑ and ↓.
  Space is the same under `inQuickOpen && quickOpenCanPickMany`, where the open provider takes ticked rows: what is picked is never a name that holds a space, so Space ticks the row under the cursor and types nothing, while the space that ends the `ns ` prefix is still typed, since the input resolves to the provider with no prefix until it is.
- **A keybindings editor**, which shows conflicts and the source of every binding, is later (7.2).
- **Keymaps** are to ship as contributions (5.4): Default (VS Code-like) and k9s (`:` mode on bare `:` in `listFocus`); none is built yet, and the core's `list.*` bindings already take vim's `j`, `k` and `⇧G` (4.4).
- **macOS native menu accelerators** come from the same table.
  The OS consumes them before the webview does, as legacy's menu already relied on.
  An accelerator names a key, and muda 0.22.2 turns the name into the character a US keyboard types there (`code_key_equivalent`) for the menu item's key equivalent.
  So a chord gets one only where the key its press lands on types that character, unshifted, whether the chord names a character or a physical key, in the layer the press is read in: with ⌘ held on macOS when the press holds ⌘, plain for any other press.
  ⌘+ on a German layout fires on the key that types `+`, where a US keyboard has `]`, and has none, and the key still runs the command; ⌘K on a Ukrainian layout keeps its accelerator, since the key that types `л` types `k` with ⌘ held.
  Not verified on a real press: that AppKit matches a menu item in the ⌘ layer.
- **Shortcuts the webview reserves** (for example ⌘Q, ⌘H, ⌘M, and some ⌘⌥ combinations on WebKitGTK) are documented and refused in the editor.

### 5.3 Extension runtime (D3, D4)

Four tiers.
An extension uses only the tiers it needs.
Every tier is declared in the manifest and granted at install time.

| Tier                   | What                                                                                                                                         | Isolation                                                                                                                                                                                                      | Ships                               |
| ---------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------- |
| **0: manifest**        | Contributions as data: commands, menus, keybindings, settings schema, themes, keymaps, CRD schemas and snippets, declarative views and forms | Nothing executes.                                                                                                                                                                                              | Last in 7.2 (D14), private at first |
| **1: WASM component**  | Logic: cluster and credential providers, command handlers, data providers for trees and tables, form submit handlers, resource actions       | wasmtime, one store per extension. No ambient authority. Fuel or epoch limits for CPU and a `ResourceLimiter` for memory. Every import is checked against grants.                                              | Last in 7.2 (D14), private at first |
| **2: sandboxed frame** | Views that cannot be declared (charts, wizards with custom widgets)                                                                          | `<iframe sandbox="allow-scripts">` (no `allow-same-origin`) served from `twigo-ext://<id>/` with a deny-by-default CSP. postMessage only to the host frame, which relays to that extension's tier-1 component. | After tiers 0 and 1                 |
| **3: native process**  | k9s-style actions (shell, kubectl), MCP or LSP servers, helpers that must be native                                                          | None beyond the user's rights: shown as such and started only after explicit consent. Binaries are declared per OS with URL and SHA-256. Their cluster access goes through the policy proxy (6.4).             | After tiers 0 and 1                 |

Why WASM in the core rather than a Node host or a worker in the webview:

- Credentials and cluster access stay in Rust.
- Extension tools serve the MCP server even while the webview reloads.
- Port-forward and provider tasks do not depend on the UI's lifecycle.
- A Node host "has the same permissions as VS Code itself": that is how plugin stores get malware.

Costs, and how they are handled:

- Authoring: Rust is first-class.
  TypeScript works through jco/componentize-js (larger components).
  Go works through TinyGo.
  HTTP and kube calls are host imports, so a weak guest `net` stack does not matter.
- Debugging: a dev mode with hot reload, host-side logging per extension, and a fixture cluster.
- WASI 0.3 async is new.
  The API is shaped so the host drives async I/O through imports: the guest calls `kube.request` and the host awaits it.

**API stability, from Zed.**

- The WIT package is `twigo:extension@<major.minor>`, with one directory per API version.
  The host keeps every old binding, and an extension binds to the version named in its manifest.
- Until 1.0 the whole API is `0.x` and unstable.
  Release builds load an unstable-API extension only when settings or the policy file allowlist it, and each entry is bound to a publisher key that the package signature must match.
  The core names no extension; the fixture is built in.
  After 1.0, new APIs start as proposals enabled only in dev builds, as VS Code's `enabledApiProposals`.
- Host UI libraries (React, Radix) are never part of the API.
- A fixture extension in `extensions/` exercises every contribution point in CI.

Illustrative WIT (shape, not final):

```wit
package twigo:extension@0.1.0;

interface types {
  record cluster { id: string, name: string, server: string, ca-data: option<list<u8>>,
                   labels: list<tuple<string, string>>, read-only: option<bool> }
  record token-cred { token: string, expires-at: option<u64> }
  record cert-cred { cert-pem: string, key-pem: string, expires-at: option<u64> }
  variant credential { token(token-cred), client-cert(cert-cred) }   // stays in Rust
  record resolved { credential: credential, ca-data: option<list<u8>> }   // the CA too, where only the credential's source holds it
  record http-request { method: string, url: string, headers: list<tuple<string, string>>, body: option<list<u8>> }
  record http-response { status: u16, headers: list<tuple<string, string>>, body: list<u8> }
}

interface host-http    { fetch: func(req: http-request) -> result<http-response, string>; }        // hosts grant; never a catalog API server
interface host-kube    { request: func(context: string, req: http-request) -> result<http-response, string>; } // contexts + resources + verbs grant; passes the policy layer
interface host-auth    { oauth-loopback: func(cfg: string) -> result<string, string>; }             // host runs RFC 8252 flow, keeps refresh token in keychain
interface host-secrets { get: func(key: string) -> option<string>; set: func(key: string, v: string); }  // own namespace
interface host-ui      { notify: func(level: string, msg: string); quick-pick: func(items: list<string>) -> option<u32>; progress: func(id: string, pct: u8, msg: string); }

interface cluster-provider {
  list-clusters: func() -> result<list<cluster>, string>;
  resolve-credential: func(cluster-id: string) -> result<resolved, string>;
}
interface handlers {
  execute-command: func(id: string, args-json: string) -> result<string, string>;
  provide-rows: func(view: string, parent: option<string>) -> result<string, string>;    // tree/table data
  submit-form: func(form: string, values-json: string) -> result<string, string>;
}

world extension {
  import host-http; import host-kube; import host-auth; import host-secrets; import host-ui;
  export cluster-provider; export handlers;     // SDK supplies "unsupported" defaults
}
```

### 5.4 Manifest and contribution points

```jsonc
// extension.json of a Cluster API provider
{
  "id": "twigo.capi",
  "version": "0.1.0",
  "engines": { "twigo": "^0.1.0", "api": "0.1" },
  "component": "capi.wasm",
  "capabilities": {
    // "chosen": contexts the person picks; "provided": contexts the extension lists
    "kube": [
      { "contexts": "chosen", "resources": ["clusters.cluster.x-k8s.io"], "verbs": ["list", "create"] },
      { "contexts": "chosen", "resources": ["secrets"], "verbs": ["get"] }, // a grant of its own (5.6)
    ],
  },
  "contributes": {
    "clusterProviders": [{ "id": "capi", "title": "Cluster API", "icon": "capi.svg", "create": "capi.createCluster" }],
    "commands": [{ "id": "capi.createCluster", "title": "Create cluster", "category": "Cluster API" }],
    "forms": [{ "id": "capi.createCluster", "schema": "forms/create-cluster.schema.json" }],
    "configuration": { "capi.namespace": { "type": "string" } },
  },
}
```

Contribution points, with the activation each implies.
Contributions imply their activation events, as VS Code ≥ 1.74 does; `*` is forbidden.

| Point                                         | Purpose                                                                                                 | Activates on                |
| --------------------------------------------- | ------------------------------------------------------------------------------------------------------- | --------------------------- |
| `commands`, `menus`, `keybindings`, `keymaps` | Actions anywhere in the UI                                                                              | `onCommand:<id>`            |
| `configuration`                               | Settings schema, rendered in the settings UI                                                            | —                           |
| `places`, `views`                             | Rows of the side bar (4.1), and the pages they open: declarative trees, tables and forms; tier-2 frames | `onView:<id>`               |
| `resourceSections`                            | Declarative sections on a GVK's Overview (fields, table, conditions, links; 4.3)                        | `onResource:<group>/<kind>` |
| `columns`                                     | JSONPath columns for a GVK (turns on projection, 3.3)                                                   | —                           |
| `actions`                                     | k9s-style shell or kubectl actions with `scopes`, `confirm`, `dangerous`, `inputs` (tier 3, v1.x)       | —                           |
| `clusterProviders`                            | Catalog source, credential minting, lifecycle (create, delete, upgrade)                                 | `onClusterProvider:<id>`    |
| `mcpServers`                                  | MCP servers re-exposed through Twigo's MCP gateway, auth kept in Rust (6.6, v1.x)                       | first `tools/list`          |
| `crdSchemas`, `snippets`                      | YAML editor help for CRDs the cluster's OpenAPI describes poorly                                        | —                           |
| `themes`, `iconThemes`                        | Look                                                                                                    | —                           |
| `uriHandlers`                                 | `twigo://ext/<id>/…` deep links (for example SSO callbacks)                                             | `onUri`                     |

**Resource sections** are evaluated in Rust by the JSONPath evaluator of custom columns (3.3), so they reach the drawer, the Overview and MCP alike.
A section takes over a core one only by naming its id in `replaces`, and its header names the extension; two extensions replacing one section is an error shown on both.

**Actions** keep k9s's format and fix its injection flaw:

- Values pass as positional arguments (`sh -c '<script>' sh "$1" "$2"`).
  kubectl templates are split into arguments before rendering.
- They run as tier-3 processes after consent.
  Their `KUBECONFIG` is the policy proxy's, so their cluster access obeys the context's mode.
  `mutates: true` hides an action in read-only contexts.
- An importer reads an existing k9s `plugins.yaml` and maps its variables onto safe arguments (v1.x).

### 5.5 Catalog and the "Create cluster" provider

- **Catalog entities** follow Lens's model: an ID, a name, a source, labels and tags, an icon or colour, a status (phase, reason), and a connection.
  The core's kubeconfig source gives each context its name, colour, file, server, access, namespace and problem so far (`Context` in `twigo-ipc`); the rest comes with providers.
- **Sources.**
  - The core ships one: kubeconfig files, as kubectl reads them, and folders the user adds (M3).
    - The files `KUBECONFIG` lists, as the login shell sets it (6.1), else `~/.kube/config`, merged by kubectl's rules: the first file to define a name wins ([research](research/state.md)).
    - A listed file that does not exist is skipped, as client-go skips it; one that cannot be read, parsed or merged is skipped, and the other files still count.
      `contexts_watch` answers `{ contexts, failures }`, each failure the file as a person names it, from `~`, and an `IpcError`: `kubeconfig.unreadable` with the `io::ErrorKind`, `kubeconfig.unparsable` with the line and column of the fault and no other word of serde-saphyr's, and `kubeconfig.unmergeable`.
      The rendered parse error quotes the lines around the fault, a token among them, and even without them its message names the value it met where it expected a variant (`interactiveMode: <token>`), so only the location leaves the core.
      A watch that cannot start is a `kubeconfig.unwatched` failure of each file, and so is a directory the OS will not watch (inotify's `fs.inotify.max_user_watches` used up), or the root directory, which the watch never watches (below), of each file whose way ends in it, since their edits go unseen; the reason is the OS's own, with none of the paths it names, or that Twigo does not watch the root directory.
      The catalog logs a failure when it appears or changes and when none of a file's failures is left, by `path` and `code`, and not at every read.
    - A context whose entries are missing says so in `problem`: `context.empty`, `context.missing-cluster` or `context.missing-user`.
    - A notify debouncer watches the directory each file's way ends in once its symbolic links are followed, because writers replace files by rename, and writes through the links land there, or the closest existing directory above that end, because `~/.kube` may not exist yet and a write makes the file.
      A link on the way, at the file's entry or at a directory above it, is walked again rather than watched: while any file's way passes one, the watch's thread walks the ways every 2 s and follows again when a walk differs, as it does on a change, so a link pointed elsewhere is followed to its new end within about 2 s; with no link on any way, and no way that ends at a top-level directory that does not exist (below), it never wakes for that.
      A link in the root directory is the system's own, as macOS's `/tmp`, `/var` and `/etc` or Fedora Atomic's `/home`: the walk follows it but takes it to stay as it is, so a way below one, as every file under macOS's `$TMPDIR`, keeps no walk running.
      A walk runs an `lstat` on each component of every file's way, again from the root after each link, and a `canonicalize` on the directory each way ends in and on each link's: a median of 20 µs for a way of 15 components with no link, 31 µs with one link and 520 µs with 39 (2,000 walks each in a release build of a probe of twigo-kube's tests, macOS 27.2.1, 2026-12-08), so what it costs is a wake every 2 s rather than CPU.
      A link's own entry in a directory the watch watches for an end, as `~/.kube/config -> config.dev` in `~/.kube`, counts as the file's own entry does, so pointing it at another file there is followed at that change, not at the next walk.
      Watching a link's directory would cost every file event below it on macOS, where notify's FSEvents stream gets a directory's whole tree and filters a watch that is not recursive only in its callback (notify 9.0.0's `fsevent.rs`, [L435](https://github.com/notify-rs/notify/blob/notify-9.0.0/notify/src/fsevent.rs#L435) and [L1089](https://github.com/notify-rs/notify/blob/notify-9.0.0/notify/src/fsevent.rs#L1089)), and a linked `~/.kube` would put the whole home directory there: with 20,000 files written and removed in a directory below the link's own, a watch of a file behind the link cost the process 0.24–0.25 s of user CPU when it watched the link's directory and 0.02 s once it walked the link, the same as no watch at all (`/usr/bin/time -l` on a probe of twigo-kube's tests, macOS 27.2.1, 2026-12-08).
      The root directory is never watched, for the same reason: a file whose way ends there, through a link to `/` or below a top-level directory that does not exist, goes unseen, and the way of one below such a directory is walked every 2 s as a link's is, so the directory made later is watched within about 2 s; that of a file directly in the root directory, as `/kubeconfig`, is not, since only a link put in its place could move it, and a link there is taken to stay as it is.
      Reads do not count, since the debouncer asks notify for no access events, which inotify would report for every open, Twigo's own loads among them, and a change that leaves the catalog as it was reports nothing.
    - The explicit mode keeps development, tests and the bench off real clusters: in debug and bench builds `TWIGO_KUBECONFIG` replaces every source, and only its `kind-*` and `kwok-*` contexts count.
  - The webview follows the catalog through `contexts_watch`, which answers once the sources have been read, after the login shell's environment.
    Each context says the file that defines it, from `~` under the home directory, and its cluster's URL with only scheme, host and port, so no credential written into the URL reaches the webview.
  - Each extension's `clusterProviders` is a further source.
  - Later: Cluster Inventory `ClusterProfile` (SIG Multicluster, alpha).
- **Connection** is to be either
  - `KubeconfigRef { file, context }`, or
  - `Provider { provider, clusterId, server, caData }`, whose credentials come from the provider's `resolve-credential`.
    The token or certificate stays in Rust, is cached until 60 s before it expires, and is refreshed on 401.
  - Unlike Lens and Headlamp, **providers never write kubeconfig files**.
    "Export to kubeconfig" is an explicit command, and writes an exec entry for the provider's own CLI.
- **Metadata from kubeconfig** `extensions` (name `twigo`): `color`, `tags`, `readOnly`, `environment`, `order`.
  Twigo reads it and never writes it.
  Each field is read on its own, so a value Twigo does not know drops only that field; `readOnly` alone reads anything but `false` as a lock, and `environment` counts only as Production or Staging, which tighten (6.4).
  Contexts with an `order` come first, lowest first, then the rest, each group by name.
  `tags` comes with the catalog's views.
- **The generic "Add cluster…" command.**
  Its picker lists "Import kubeconfig…" plus every provider's `create` command.
  The form is a declarative JSON-Schema form.
  Submit goes to the provider's handler, which reports progress, and the new cluster appears in the catalog once the provider lists it.
  The core knows nothing about any provider.

**A Cluster API provider, end to end, as a test of the model:**

1. The person picks the contexts of their management clusters, and the `kube` grant covers those alone.
   What the extension asks through `host-kube` goes out as that context's user, so it has no sign-in of its own.
2. `list-clusters` lists the `Cluster` objects there, and takes each one's server from `spec.controlPlaneEndpoint` ([cluster_types.go](https://github.com/kubernetes-sigs/cluster-api/blob/v1.15.1/api/core/v1beta2/cluster_types.go#L490-L492)).
3. `resolve-credential` reads the cluster's `<name>-kubeconfig` Secret, as `clusterctl get kubeconfig` does ([workload_cluster.go](https://github.com/kubernetes-sigs/cluster-api/blob/v1.15.1/cmd/clusterctl/client/cluster/workload_cluster.go#L46-L61)), and returns the credential and the CA in it.
   Every control plane provider has to write that Secret ([contract](https://github.com/kubernetes-sigs/cluster-api/blob/v1.15.1/docs/book/src/developer/providers/contracts/control-plane.md#cluster-kubeconfig-management)), so the extension needs to know none of them.
   The certificate Cluster API's own helper puts there is an administrator's, of `system:masters` ([kubeconfig.go](https://github.com/kubernetes-sigs/cluster-api/blob/v1.15.1/util/kubeconfig/kubeconfig.go#L57-L62)); as nothing marks the context, it opens `guarded`, and its first write asks what it is (6.4).
4. "Cluster API: Create cluster" is a tier-0 form whose submit, in tier 1, creates a `Cluster` from a `ClusterClass`.
   That is a write to the management cluster through `host-kube`, so it passes that context's policy layer (6.4).
5. Nothing of Cluster API lives in the core.

**A hosted platform's provider** differs in where it signs in and what it asks:

- Sign-in uses the host's `oauth-loopback` (RFC 8252).
  The refresh token goes to the keychain under the extension's namespace, which the `secrets` capability gives and which is not Kubernetes Secrets.
- `list-clusters` calls the platform's API, which is in the extension's `http` grant.
- `resolve-credential` mints a short-lived cluster token, by an RFC 8693 exchange for example.
- The platform's remote MCP server is declared under `mcpServers` and re-exposed through Twigo's MCP gateway (v1.x).
  The provider's auth stays in Rust.

### 5.6 Distribution and trust

- **The registry** is an index repository.
  CI builds every package from its tagged source, as `zed-industries/extensions` does.
- Packages are signed (minisign or Sigstore) and verified against their SHA-256 at install.
- Users and policy can add registries (a company's own, for example) and allowlists.
  The core ships no proprietary registry.
- **Install** shows the requested capabilities in plain words, for example "read Secrets in the contexts you choose" or "talk to api.example.com".
  Kubernetes `secrets` are never covered by a wildcard: reading them is a separately named grant.
  The user grants them, and they can be narrowed or revoked later in the extension's page.
- **Updates** keep the grants.
  A new capability triggers a new prompt.
- **Built-in first-party extensions** live in `extensions/`: the fixture extension, the Cluster API provider, and later Flux, Argo CD, cert-manager and NATS.
  They use the public API only, so the API is proven before third parties rely on it.

## 6. Auth, security and read-only enforcement

### 6.1 Login-shell environment (`twigo-env`)

GUI apps on macOS start with launchd's minimal `PATH`.
That is why `aws`, `gke-gcloud-auth-plugin` and `kubelogin` "are not found" in Lens, Headlamp and Podman Desktop.

- **At startup, in the background**, Twigo runs `<shell from getpwuid> -i -l -c "'<twigo exe>' --dump-env <head> <tail>"`, where `<head><tail>` is a random marker.
  This is VS Code's `resolveShellEnv` technique.
  - stdin is null, the child gets its own process group, and a 10 s timeout kills the group.
    The timeout covers rc files that run `exec tmux` or prompt.
  - `-i` is required, because gcloud's `path.zsh.inc` lives in `.zshrc`.
  - The binary prints its environment between two copies of the joined marker, entries ending in NUL as `env -0` prints them, so multi-line values survive and whatever rc files print around it is dropped.
    The marker reaches the shell only in halves, so a shell that traces its commands (`set -x`) never prints it whole.
    A background job an rc file leaves running shares the pipe, so a line it prints at the wrong moment can still land inside the frame and corrupt one entry: the binary passes the whole frame to one `write_all`, which splits only when the pipe is full, while the fallback's frame comes from three processes.
  - fish, nushell, xonsh and pwsh need their own invocation forms: fish and xonsh escape `\` and `'` in single quotes, nushell runs a raw string with `^`, xonsh wraps the call in `![…]`, and pwsh takes `-Login -Command "& '…'"`, doubling every quote PowerShell reads as a single quote, `‘’‚‛` included.
    Each form was run on fish 4.9.3, nushell 0.116.1, xonsh 0.25.0 and pwsh 7.6.9 (Docker, 2026-11-01), with tracing on where the shell has it.
  - If the shell runs but the binary prints nothing, the shell runs `/bin/sh -c 'set +x; printf %s%s "$1" "$2"; /usr/bin/env -0; printf %s%s "$1" "$2"' sh <head> <tail>` instead, `set +x` because bash as `/bin/sh` traces when an exported `SHELLOPTS` holds `xtrace`.
    Both runs share the one 10 s timeout.
- **The result** is an `Arc<ShellEnv>` applied to every child process: exec plugins, terminals, tier-3 processes, agents.
  Twigo never calls `set_var` on its own process while it has other threads, which is unsafe.
  Before that `main()` sets at most one variable, for WebKitGTK on Linux (6.7), which the login shell and these children never get (`twigo_env::hide`).
- **The core reads `KUBECONFIG` and the proxy variables from `ShellEnv` explicitly**, in the catalog and in the connector, and `PATH`, `HOME` and `KUBERC` for the exec plugins and kuberc's policy (6.2).
  kube-rs reads them from the process environment, which on a Dock launch is launchd's.
- **`--dump-env` is handled in `main()` before the Tauri builder**, so the single-instance plugin does not swallow it; `twigo mcp` is handled there too, right after Tauri's generated context, which names the identifier its socket's place goes by (6.6).
- **Ordering.**
  Connecting to a cluster waits for the environment.
  On a timeout or any other failure, Twigo proceeds with the process environment and says so among what waits (4.1), whose menu offers "Retry" and "Show details": what the shell printed before the frame, never the environment itself.
- **Linux** uses the same mechanism.
  **Windows** (D2) reads `HKCU\Environment` and the system environment from the registry, because Explorer's environment goes stale after installs.
- `fix-path-env-rs` is not used: no timeout, line-based parsing that breaks on multi-line values, and `set_var`.

### 6.2 Credentials (`twigo-kube`)

kube-rs's built-in exec auth does not suit a GUI.
kube-client 5.1.0 runs the plugin with a blocking `Command::output()` and no timeout, with the terminal's stdin and stderr unless the entry's `interactiveMode` is `Never`, so device codes disappear ([research](research/credentials.md)).
Its builder calls `Auth::try_from` three times for each client, through `auth_layer` and twice through `exec_identity_pem`, and each call runs the plugin: read in `builder.rs` and `config_ext.rs` of 5.1.0, not run; the research counted three runs for each client on 4.2.0.
Twigo therefore owns credentials, and follows client-go's rules where the plugin sees them:

- **Clients.**
  Each context has two shared hyper-util clients: an HTTP/2 one for requests, watches and logs, and an HTTP/1.1 one for exec, attach and port-forward (3.2).
  Every actor's kube clients are built over them with kube's base URI and header layers and Twigo's auth layer.
  The exec block is stripped from the config first, and the `gcp` and `azure` auth providers are refused with client-go's messages, since kube would run gcp's `cmd-path`.
  A token, basic auth or a client certificate in the user entry wins over its plugin, as in client-go, which reads an empty one as none.
- **The credential runner.**
  - Runs the program a bare command resolves to on the login shell's `PATH` by Go's `LookPath` rules, as client-go resolves it on kubectl's: an empty element is the current directory, a program found through a relative one is refused, and the file must be executable.
    A `PATH` the entry's `env` sets is never searched.
    The program runs with the command, cleaned as Go cleans a path, as its `argv[0]`, which is client-go's argv.
    A bare command that does not resolve is `credentials.plugin-missing`, with the kubeconfig's install hint, before trust is asked, and its context looks again every 2 s, since nothing tells Twigo when a program is installed.
    kuberc's policy comes first: under an `Allowlist` that does not list the command as written, client-go's check cannot resolve it either, so it is `credentials.plugin-denied`, in client-go's words (`plugin path "aws" cannot be resolved for credential plugin allowlist check`), with no install hint.
  - Uses `tokio::process` with the shell environment, then the entry's `env`, then `KUBERNETES_EXEC_INFO`; null stdin, its own process group, killed whole on a timeout, a cancel or the app's quit, and stdout capped at 1 MiB.
    It waits for stdout to close but not stderr, which a helper the plugin left running may hold, and reads stderr to its end in the background so that helper never meets a broken pipe; client-go hands stderr to the terminal.
    The line's Details gets the first and the last 8 KiB of stderr: device codes and URLs come first, errors last.
  - `KUBERNETES_EXEC_INFO` says `interactive: false`, since Twigo never passes a terminal, and carries the cluster when `provideClusterInfo` is set.
    A plugin set to `interactiveMode: Always` is refused, as client-go refuses it without a terminal.
  - Reads the output by client-go's rules: the configured apiVersion, a token, a PEM certificate and key, or both, as JSON or YAML, the last of a repeated key winning.
    An error names no output, since the parser would quote the token.
  - Contexts whose entries name the same plugin share it, keyed as client-go keys its authenticators: the exec config, and the cluster when it is passed.
    Concurrent requests share one run, and its failure too.
    An unattended plugin that failed runs again for the next request, as in client-go, but its status keeps the failure until that run ends, so the line over the cluster's views keeps the fix on screen.
  - Caches the credential until 60 s before it expires; without an expiry, until the server rejects it.
    One that comes with less left, as a plugin's own cached token does near its end, is kept until it expires, since another run would only return it again.
    A 401 drops it, runs the plugin once more and retries the request once, its body rebuilt from the bytes kube holds; client-go only refreshes for the next request.
  - A read in the background, the side bar's count of a space's failing pods (4.2) or of a kind's objects (3.2), and the try of what a failed credential stopped (3.2, 3.6), goes through clients that take only the credential kept (`Clients::kept`): they run no plugin, neither refresh an oidc token nor read a new one from its file, and wait for no sign-in, so a credential that ran out is `credentials.not-kept` at once.
    What waits for a credential with nobody asking therefore goes on by itself only once something else has got one: a plugin that failed, one that never asks the person included, and an oidc entry run and refresh for the next request of a view, as Retry sends.
    Their `401` drops nothing and is not retried, which leaves the credential to the requests that may get another.
  - A request waits for its credential only while its clients are the context's: once others replace them (3.2), one that waits takes the credential kept, else it is `credentials.replaced` at once, and no later one over them runs the plugin, whatever the server answers.
    The run itself goes on to its end or its time limit, since other contexts may share the plugin.
  - A certificate from the plugin is offered at each TLS handshake, and a new one retires the api client's connections, whichever client got it first, as client-go closes them; the sessions client keeps no idle connection, since each session upgrades its own.
    TLS resumption is off for these clients, since a resumed session keeps the certificate of the handshake it resumes.
- **Plugins that may ask the person to sign in.**
  A cold cache makes them open a browser or print a device code, and none can be told to fail instead; `interactiveMode` does not tell them apart.
  - Only plugins known never to ask run unattended: `aws eks get-token`, aws-iam-authenticator, gke-gcloud-auth-plugin, doctl without SSO, `oci`, `pinniped login static`, int128/kubelogin's client-credentials grant and its password grant given both the username and the password, and Azure/kubelogin's non-interactive logins, with `AAD_LOGIN_METHOD` read from the login shell's environment and the entry's, as kubelogin gets it.
    Every other plugin, an unknown command included, may ask.
  - One that may ask runs only while a Twigo window has the focus, so that its browser or code finds the person (the owner's choice, 2026-11-01).
    With a warm cache it answers at once and nobody notices; while the window is in the background, the request waits for it to come back.
  - After a sign-in fails or is cancelled, it runs again only when the person asks, since retrying by itself would open browser after browser.
    A 401 still runs it once more, as any plugin; with its cache warm that run is silent.
  - **A line along the top of each view of the active cluster** says why no request reaches it and what to do (`ClusterLine`, `packages/workbench/src/cluster`, [decision](decisions/cluster-line.md)): over the home, a list, the Helm releases, a release and an object's page, while they are on screen.
    What the context's credentials need comes first, a plugin to install, to trust, to run again or to finish a sign-in with, a kubeconfig entry that cannot be used, then what the connection failed with, as the views tell it (4.2).
    A sign-in under way is said once the plugin prints, or after 2 s without a credential, since a browser flow often prints nothing: with the device code, the link to the sign-in page and Cancel.
    A plugin that signs nobody in, such as `aws eks get-token`, has a line once it has run for 5 s, with Cancel.
    A failure shows the fix the plugin's message names, such as `aws sso login` or the plugin's own `login` command, with a button that copies it and Try again in place of Sign in, since that sign-in takes a terminal, and Details opens the plugin's command, its output and how long it has run.
    Over what was read it says how old that is, `Not signed in. Nothing here is newer than 21:58.`, by when a list of it last stopped, with the day where that was before today, and a connection that failed only once that has lasted 5 s.
    Over rows that still come it says neither: a connection that failed there failed for one list, which says so itself, and refused credentials have their full title.
    What is under it does not say it again: a view that has read nothing says `Not read yet.`, and the home shows its header, its recent editors and the keys.
    Try again and Sign in run the plugin where one failed, and Try again sends `context_retry` (3.2) where none did; the button shows that it asks until the answer and the plugin's run end, and says `Tried at 21:59:04, no change.` where that try failed as before.
    It comes, goes and changes its words 200 ms after there is something else to say, or nothing, since what it says is made of facts that come tens of milliseconds apart.
    A refusal of the credentials goes only after 2 s, unless this view's rows come: each credential a plugin gives takes back what the one before was refused with until the cluster answers, some round trips later.
    Rust opens the link through tauri-plugin-opener, only for https and the plugin's own server on localhost or 127.0.0.1, and never one with a user part.
  - Unattended runs time out at 120 s; sign-ins at 10 min, past int128/kubelogin's and tsh's own 180 s, since a tsh killed mid-login leaves a lock that breaks the cluster until `tsh login`.
- **Lazy.**
  Credentials are resolved only when a request needs one, which a space's activation is, never for all contexts at startup.
  Headlamp #7879 is the failure this avoids.
- **Kubeconfig trust**, adapted from VS Code's workspace trust.
  - An exec plugin is a command chosen by whoever wrote the kubeconfig.
  - On the first start, Twigo lists every exec plugin the kubeconfigs name, with the contexts that use each, and the person trusts them once; those kuberc's policy denies are listed apart, with its reason, and cannot be trusted.
  - A new or changed plugin (a different digest of the command as written, the program it resolves to, its args and env) asks when its space activates, before it runs, so a login shell whose `PATH` resolves a bare command elsewhere asks again.
  - A plugin runs only when kuberc's policy allows it and the person trusts it.
  - The digests live in `trust.json` beside the state store, which only Rust writes.
    It reads closed: a file that cannot be read, has another version or a key nothing reads moves aside as `trust.json.unreadable` and trusts nothing, so each plugin asks again, and is listed as the problem `trust.set-aside` (4.10, [decision](decisions/kept-files.md)).
- **kuberc's credential plugin policy**, which kubectl reads from its kuberc ([`LoadKuberc`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/kuberc/kuberc.go#L357-L377), [`decodePreference`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/kuberc/marshal.go#L40-L105)) and client-go enforces ([exec.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/client-go/plugin/pkg/client/auth/exec/exec.go#L581-L703)), binds Twigo's plugins too ([decision](decisions/kuberc-plugin-policy.md)).
  - `twigo_kube::kuberc` finds the file from the login shell's environment in kubectl's order: `KUBERC=off` turns it off, a `KUBERC` that is set names it, and else it is `$HOME/.kube/kuberc`.
    `KUBECTL_KUBERC=false`, which turned it off up to kubectl 1.37, is not read, as kubectl 1.38 has no such gate ([`helpers.go`](https://github.com/kubernetes/kubernetes/blob/v1.38.0/staging/src/k8s.io/kubectl/pkg/cmd/util/helpers.go#L426-L440)).
    A login shell with no `HOME` has none, where kubectl would read `.kube/kuberc` below its working directory.
    While the login shell's environment fails (6.1), Twigo follows the kuberc of its own environment, as it does for `PATH`, `HOME` and `KUBECONFIG`, so a `KUBERC` set only in the shell's rc file is not seen until Retry succeeds; a plugin still runs only where the person trusts it.
  - It takes the first document that is a Preference of `v1`, `v1beta1` or `v1alpha1` and decodes, as kubectl does, and of it only `credentialPluginPolicy` and `credentialPluginAllowlist`, validated and in client-go's words.
    The other fields count only for their types, which decide whether a document is one, and a `v1alpha1` Preference has no policy and allows every plugin, as in kubectl.
  - It reads closed: a file that exists and cannot be read, a kuberc that is itself a link whose end is missing included, one with a document separator that apimachinery's [`YAMLReader`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apimachinery/pkg/util/yaml/decoder.go#L403-L439) refuses anywhere in it, one with no usable Preference, an invalid policy, or a file `KUBERC` names that is not there denies every plugin and is listed as `kuberc.unreadable` (4.10).
    No file at the default place allows, as in kubectl, and a `~/.kube` that is a link whose end is missing reads as no file, as kubectl reads it.
    kubectl only warns for a default file it cannot read or find a usable Preference in, and runs every plugin ([`DefaultGetPreferences`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/kuberc/kuberc.go#L385-L418)), but fails for the same in a file that `KUBERC` or `--kuberc` names, and for an invalid policy in any file ([`validate`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/kuberc/kuberc.go#L502-L538), [the exit](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/cmd/cmd.go#L375-L379)).
    kubectl reads the documents one by one, each with the line that ends it, and stops at the first usable Preference, so a separator it refuses fails its read where it comes before that Preference or ends it, and is never read after that, where Twigo denies.
  - The core follows the file as a duty (2.1), and follows its place with the login shell's environment.
    It reads the file at each change that `twigo_kube::files`' watch sees and at a tick every 2 s, whether the watch runs or not, so a change the watch misses is still read within 2 s while the file answers.
    While the watch cannot start, or the OS will not watch a directory on the file's way, each tick also tries it again; the log says so once, as a warning, and how many tries failed once one starts or the follow ends.
    Each read, and the start of the watch, which walks the same path, runs on the blocking pool, one at a time, so a file system that hangs holds up neither the runtime nor a move to another place, which drops the old place's late answer.
    While a read is out the ticks skip, and once it has not answered in 5 s, the start of the watch before it included, at start too, Twigo denies every plugin as for a file that cannot be used, until it answers and what it found goes by the rule below.
    A read whose policy lets no plugin run that the policy in force does not is taken at once; one that lets more run, or lets any run while none is in force, is taken once the file has read the same for 200 ms, or for 2 s where the read finds no file.
    The count starts when the first such read has returned, and other bytes, or a read that is taken, start it again.
    The policy in force is the one a follow of a new place, after a change of the login shell's environment, loosens from too.
    So a write caught halfway, which may cut a file before its policy line and read as no policy at all, or a file deleted to be written again loosens nothing, unless the writer stops longer than that midway.
    Only the first read while no policy is in force takes a file that is not there at once, so a person with no kuberc does not wait for the first plugin.
  - `twigo_kube::credentials` checks the policy right before each run of a plugin and before it hands out a kept credential, with the allowlist matched as client-go matches it: the cleaned command or the program it runs as listed, else an entry of the program's name that the login shell's `PATH` resolves to the same program.
    client-go keeps what an entry resolved to for the authenticator's life; Twigo resolves the entries again at each check, since it runs for days.
  - A denial is `credentials.plugin-denied`, in client-go's words with the kuberc's path, and no request retries it; a policy that starts denying drops the credentials its plugins keep at once.
  - What waits says that kuberc denies the active context's plugin (4.1), ahead of trust, and looks again every 2 s, since an allowlist resolves programs that may be installed later.
  - kubectl in a terminal reads kuberc itself (6.4), and the credential the policy proxy sends upstream comes through the same runner, so the policy holds there too.
- **The deprecated `auth-provider: oidc`.**
  - Twigo refreshes it as client-go does: the id-token until 10 s before its `exp`, then discovery and a `refresh_token` grant, with the IdP's CA and the login shell's proxy.
  - It writes the new id-token and refresh-token back to the user's file, as kubectl does, since the file is the token store every client shares and Dex rotates the refresh token on every refresh (the owner's choice, 2026-11-01).
    Only the two values change, through `yaml-edit`, under kubectl's `<file>.lock`, by a rename over the resolved file that keeps its mode and, as far as the person may set them, its owner and group, while its hard links and ACLs do not carry over; kubectl writes in place.
  - One refresh runs at a time, and the file is read again first: tokens someone else wrote since, as kubectl does, are taken, never the ones it still holds after a failed write or a rejection.
    The new tokens go to memory before the file, so a failed write never loses the only valid refresh token.
  - After a 401 the next request takes a newer token from the user's file, else refreshes once if a refresh can replace the rejected token: one from the file with a refresh token, not one a refresh just got or one whose refresh failed.
    The other requests that carried it are rejected too, so a refresh starts only while the rejected token is still the current one.
    The rejected token stays until something replaces it, since client-go never refreshes on a 401 and every refresh rewrites the file.
    A request whose provider has no other credential goes unretried.
  - A token or basic auth in the entry wins over the provider, as in client-go.
  - The oidc tokens do not count in the fingerprint (6.3), so a refresh rebuilds no client.
- **Client certificates and token files** work through kube, whose auth layer a context's clients build once for every actor's, so they share one cache of a token file, which kube reads again at the first request 50 s or more after its last read and keeps when the file is gone ([`TokenFile`](https://github.com/kube-rs/kube/blob/5.2.0/kube-client/src/client/auth/mod.rs#L118-L160)).

### 6.3 Transport

- TLS is rustls with aws-lc-rs, its default provider, using the OS trust store when the kubeconfig has no CA.
  Every client offers the hybrid post-quantum key exchange `X25519MLKEM768` first, which the API servers of Kubernetes 1.33 and later take by default, through Go 1.24's `crypto/tls` ([post-quantum cryptography in Kubernetes](https://kubernetes.io/blog/2025/07/18/pqc-in-k8s/)).
  kind v1.37.0 (Go 1.26.6) negotiated it with the clients, and X25519 with the same clients on ring, which has no post-quantum group and which rustls 0.23.48 deprecates (a relay reading each ServerHello, 2026-12-05).
  rustls is the only stack, so a cluster that rustls rejects (TLS < 1.2, X.509 v1, CN-only certificates) cannot be reached; a per-context openssl stack would cover them, and is not built.
- Proxies are picked as kubectl picks them, so a kubeconfig that works there works here.
  - The cluster's `proxy-url` carries every request, to loopback too; client-go accepts http, https and socks5.
  - Without it, the login shell's `HTTPS_PROXY` (or `HTTP_PROXY` for an http server) does, by the rules of Go's `golang.org/x/net/http/httpproxy`: never for `localhost` or a loopback address, and never for a server `NO_PROXY` lists, where `.x` and `*.x` match subdomains only, `x` the domain too, an entry may carry a port, and a CIDR matches servers given by IP.
    kube-client 5.1.0 instead reads `HTTPS_PROXY` from the process environment, and `NO_PROXY` only with its `http-proxy` or `socks5` feature, which Twigo's build leaves off (`kube-client/src/config/file_loader.rs`, `no_proxy.rs`), and hyper-util's matcher follows curl's rules, which proxy loopback and read `.x`, `*.x` and ports otherwise.
  - The OS proxy settings are not read: kubectl never reads them, so they would send through a proxy what kubectl reaches directly (the owner's choice, 2026-11-01).
  - socks5 and socks5h both leave names to the proxy, as Go does.
  - An https proxy's certificate is checked against the OS trust store, and the proxy gets no client certificate.
    client-go checks it against the cluster's CA and would give it the cluster's client certificate, since Go's transport reuses its TLS config for the proxy.
- A request that gets no answer says why, as kubectl prints `Unable to connect to the server: <inner>`.
  `twigo_kube::errors::request` walks the chain of the failure, through the error an `io::Error` wraps, which `io::Error::source` steps over and where hyper-rustls hands over a failed handshake's, and takes the first cause that names a condition, in Twigo's sentence with the innermost cause after it:
  - `connect.refused` from `io::ErrorKind::ConnectionRefused`, `connect.timeout` from `Elapsed` and `io::ErrorKind::TimedOut`, whose sentence has no inner cause to add;
  - `connect.certificate` from `rustls::Error::InvalidCertificate`, with the verifier's own words (the platform's, or rustls's name such as `UnknownIssuer`), and `connect.tls` from any other `rustls::Error`;
  - `connect.proxy` for the tunnel's and SOCKS5's errors, which hyper-util keeps unnameable, so the dialer connects to the proxy first and wraps what each step answers:
    - "Twigo could not reach the proxy" where that connection is refused, does not resolve or is not trusted, or is not made in time.
      The hop through the proxy has the connect timeout, counted from before its name resolves, and the connector's own deadline through a proxy is twice that, so the hop's ends first; a proxy that took the connection and has not opened the tunnel when the hop's time runs out "did not open the connection to the cluster: timed out", since a proxy answers a CONNECT or a SOCKS request only once it has tried the cluster (RFC 9110 9.3.6, RFC 1928 6), so the cluster may be what does not answer.
    - "The proxy did not open the connection to the cluster" where it answers the tunnel with a 407 or any other status, or the SOCKS handshake with refused credentials or any reply but success, with hyper-util's words after it, which name the SOCKS reply (`host unreachable`, `connection not allowed`); its tunnel keeps no status but 407, so a 403 and a 502 read alike (TODO.md).
  - `connect.unresolved` from a resolver of Twigo's own over the `GaiResolver` that `HttpConnector` uses, since its `ConnectError` is private;
  - `connect.other` with the innermost text otherwise.
  - A WebSocket upgrade takes the transport's code, or a `server.*` code by the status of an answer that was no upgrade.
  - A body that is no `Status`, a proxy's HTML, an API path that does not exist or a gateway's `{"message": …}`, has no `server` status: kube-client's placeholder reason is no reason of the server's.
    Where Twigo reads the response itself, as a list and an apply do, only a body whose `kind` is `Status`, or that has a code, is read as one, and any other takes the code of the response's status, so a gateway's `503` is `server.unavailable` and a list waits for it; kube's own client reads any JSON object as a `Status` of code 0, and the requests that go through it keep that.
  - An exec's end `Status` is read as a request's refusal is, so it takes a `server.*` code too.
  - `twigo_kube::errors::classify` reads the code `request` gave the failure, and a 410 first, into the `Class` the core's retries branch on; the credential plugin's failures and a 401 are `Credential`, with `unanswered` for a plugin that timed out or panicked.
- When the kubeconfig changes, Twigo fingerprints each context from its context, cluster and user entries plus the files they reference, the user's oidc tokens left out (6.2).
  It rebuilds only the clients whose fingerprint changed, for every actor at once, since each actor's kube clients hold the context's shared pools (6.4), and restarts their upstreams.
  New proxy variables in the login shell rebuild every context's clients the same way, and a new `PATH` there the clients of each context whose exec plugin's command it resolves to another program, or to none, so that its requests, what waits for it and its sign-in use one plugin, and a new program asks to be trusted everywhere (6.2).
- Exec, attach and port-forward use kube-rs WebSockets (`v5.channel.k8s.io`, falling back to `v4`; there is no SPDY) over the HTTP/1.1 client; requests and logs share the api connection, and watches go over watch connections (3.2).
  The API server authorizes such an upgrade, a `GET`, as `get` on `pods/exec`, `pods/attach` or `pods/portforward`, and from 1.35 as `create` too: a second check in each subresource's `Connect`, behind the `AuthorizePodWebsocketUpgradeCreatePermission` gate, Beta and on by default from 1.35 ([`ExecREST.Connect`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/pkg/registry/core/pod/rest/subresources.go#L180-L186), [`ensureAuthorizedForVerb`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/pkg/registry/core/pod/rest/authorize.go#L31-L63), [the gate](https://github.com/kubernetes/kubernetes/blob/v1.35.0/pkg/features/kube_features.go#L1152-L1154)).
  SPDY's `POST` needs `create` alone, and kubectl falls back to it where the upgrade is refused ([`exec.go`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/staging/src/k8s.io/kubectl/pkg/cmd/exec/exec.go#L158-L160), [the handshake's failure](https://github.com/kubernetes/kubernetes/blob/v1.35.0/staging/src/k8s.io/client-go/transport/websocket/roundtripper.go#L128-L156)), so a role that grants `create` and no `get` opens a stream with kubectl and none with Twigo (TODO.md, [decision](decisions/pod-stream-access.md)).
  Shell, Attach and Forward are disabled, saying which verb is missing, where an access review answers no to `get`, or to `create` where the context's release is 1.35 or later; a release that is not known asks `get` alone (5.1).
  Debug… asks for both streams, `pods/attach` and `pods/exec`, and for `patch` on `pods/ephemeralcontainers`, which the built-in `edit` and `admin` do not name, as its reason says.
  The release is the one whose features the server runs: `emulationMajor` and `emulationMinor` of its `/version` where it carries them, which a kube-apiserver started with `--emulated-version` sets below its binary's ([`Info`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/staging/src/k8s.io/component-base/compatibility/version.go#L176-L200)), else `gitVersion`; below 1.35 the gate is off whatever the binary ([`featureSpecAtEmulationAndMinCompatVersion`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/staging/src/k8s.io/component-base/featuregate/feature_gate.go#L882-L901)).
  `twigo_kube::release` is the one place that parses the release and compares it with 1.35: the diagnosis calls it, and `cluster_version` carries its answer as `streamNeedsCreate` beside `gitVersion`, which the webview reads without parsing a version.
  A gate turned off by a flag is not seen (the decision's Limits).
  A `403` on the upgrade is diagnosed by SelfSubjectAccessReviews through the session's own clients, which the gate lets through as reads in every mode (6.4): `get` on `pods/<subresource>` of that pod, then, where the release is 1.35 or later, `create`.
  The first that is refused ends the stream as `stream.get-refused` or `stream.create-refused`, whose words replace the API server's and name the pod, the subresource and the verb, the first adding that kubectl falls back to SPDY, which needs only `create`, and whose `server` keeps the API server's reason and causes.
  Both allowed, a release before 1.35 or one that cannot be read, a review that fails, or reviews and a read that take more than 5 s together leave `server.forbidden` with the API server's words, which for the second check have no reason, since RBAC's is empty unless a rule failed to resolve ([`rbac.go`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/plugin/pkg/auth/authorizer/rbac/rbac.go#L121-L126)).
  A `403` on 1.33 or 1.34 for a person who may `get` is none of RBAC's: admission for a `CONNECT` runs before the subresource's `Connect` ([`rest.go`](https://github.com/kubernetes/kubernetes/blob/v1.35.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/rest.go#L199-L219)), so a webhook or a ValidatingAdmissionPolicy that answers `403` is the refusal, and the release is read so that it is not told as a missing `create`.
  A forward's `403` stays transient for a system's proof, which goes `Reconnecting` with the diagnosed words, and fails a person's start with them (4.6).

### 6.4 Read-only enforcement (`twigo-policy`)

**One gate, in Rust, below every caller.**

- The policy check is a tower layer at the top of every actor's kube clients (3.2), above their credential and the stream counter, so a request it stops runs no plugin and takes no stream.
  A second check sits just above the socket, below all a request waits for: a mode can change meanwhile, and a relock has to reach a request already waiting.
  The UI, extensions (via `host-kube`) and the MCP server have no other way to reach a cluster, so they cannot get around it.
  `host-http` refuses any host and port that belongs to a catalog API server.
- `authorize(context, attributes, actor)` runs before the request leaves the process.
  The attributes are a verb, resource, subresource, namespace, name and class, read from a request as the API server reads it ([`NewRequestInfo`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/request/requestinfo.go#L127-L274)), `%2F` decoded, or from what a command says it will do.
- The frontend only displays the lock.
  Legacy kept the lock in a frontend store synced to Rust, and that model is reversed.
- **What the layer sees, and what commands add.**
  The layer classifies each request before it is sent, by HTTP method, resource, subresource, the `dryRun` and `includeObject` parameters, and the `Accept` header:
  - read: GET, LIST, WATCH, plus the POSTs that only ask questions (`authorization.k8s.io` self-subject access and rules reviews, `authentication.k8s.io` self-subject reviews);
  - dry-run: a POST, PUT or PATCH of a resource itself, outside the groups of `authorization.k8s.io` and `authentication.k8s.io`, whose reviews answer whatever it says, with `dryRun=All` and no other value.
    A DELETE is no dry run, as kube-apiserver reads a body's options and never the query when there is a body ([`DeleteResource`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiserver/pkg/endpoints/handlers/delete.go#L95-L127)), and the layer reads no body.
    A subresource is none either: `serviceaccounts/token` mints a token whatever the query says ([`TokenREST`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/pkg/registry/core/serviceaccount/storage/token.go#L295)).
    Nor is one to a group-version kube-apiserver does not serve itself, since the server its APIService names may ignore `dryRun` and perform the write: a dry run is one in kube-apiserver's own groups, with no read, and in any other only once a read of its APIService (`<version>.<group>`) by Twigo's own clients, the UI's, says it names no `spec.service`; one to a group-version whose APIService names one, or cannot be read, is a write, for every actor.
    Its own groups are the core group and those it serves from its own storage in any release Twigo supports (`BUILT_IN` in `twigo-policy`'s `served.rs`): the groups of the REST storage providers it registers ([`StorageProviders`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/controlplane/instance.go#L423-L451), `lifecycle.k8s.io` from 1.37 on), and those of apiextensions and of the aggregator, which it chains with them ([`CreateServerChain`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/cmd/kube-apiserver/app/server.go#L185-L206)), a group served only once `--runtime-config` or a feature gate enables it included.
    An admin can still point the APIService of one of them at a service, as kube-apiserver registers them to sync once at its start ([`apiServicesToRegister`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/controlplane/apiserver/aggregator.go#L355-L384)) and its controller leaves one that it synced, or one without its label, as an admin left it ([`checkAPIService`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kube-aggregator/pkg/controllers/autoregister/autoregister_controller.go#L241-L264)); that is a deliberate act, and the policy, as the proxy, guards against accidents, not against deliberate acts.
    Reading them instead would cost a person whose RBAC cannot read APIServices the preview of every edit of a Deployment, a Job or an Ingress in `read-only`.
    What a read says is kept 5 minutes of the wall clock by context, the connection the reading clients were built for, and group-version, in the policy (`twigo_policy::Served`), where the gate and the approval broker find the same answer.
    The gate decides synchronously and reads only what is kept: whatever sends a dry run outside kube-apiserver's own groups, the apply preview, an agent's `diff`, the broker and the proxy, has the APIService read first (`Clients::attributes`), with a `GET`, a read that waits on nothing, so no request leaves as a dry run before the answer is known and no read goes round through itself; one whose answer lapsed meanwhile goes as a write.
    The UI's clients of the context read it for every actor, over the same connections and stream counter, waiting for the person to sign in only where the actor's own clients would, so an agent whose grant reads some namespaces still dry-runs a custom resource in them, and its grant notes no use of the read: whether kube-apiserver serves a group-version is the gate's question, whose answer is kept for every actor, and the actor learns from it only whether its dry run goes and, from a refusal's words, whether another server serves the group-version.
    In `read-write`, and for the UI in `guarded`, the apply preview's dry run to a group another server serves goes out all the same, as the write the mode lets through, so a server that ignored `dryRun` would apply the edit at the preview: the bus gives the preview clients whose gate passes that one dry run of the object's `PATCH`, and not the `PATCH` without `dryRun`, as it gives a run its plan's (`Bus::previewing`): the one write of the UI that no plan lists.
    It gives them for every group outside kube-apiserver's own, whatever answer the preview read, so the dry run goes whether the gate takes it for a dry run or, the answer having lapsed or changed meanwhile, for a write; in `read-only` and a context nobody marked it goes only while the answer kept says kube-apiserver serves the group itself, and the gate refuses it as a write once that lapsed.
  - write: every other POST, PUT, PATCH, DELETE;
  - secret-read: GET, LIST or WATCH of `secrets`, and a dry run of a write to them, which is answered with what it would store.
    Only a Table with `includeObject=None` and no plain JSON fallback escapes it, and only every range of `Accept` read as `goautoneg` reads it.
    Metadata does not, as `kubectl apply`'s last-applied annotation holds the values in clear (3.6).
    `includeObject=Object` (kubectl `--sort-by` sends it) counts.
    This is deliberately conservative: a plain `kubectl get secrets` through the proxy counts too.
    The class is decided by actor, not by mode:
    - the UI, which masks values until the user reveals them, and whose Helm view reads through its own clients, as the list of Secrets reads them, the metadata of the release Secrets by `owner=helm`, and, with one `GET` each, the whole Secrets it decodes: each listed release's newest revision, the revision an open release shows and, where it shows an older one, the newest, each revision History shows and a comparison's two; `read-only` shows releases, and no audit line is written for the reads, as for any read by the UI;
    - terminals, which read Secrets without a Reveal confirmation on purpose, since they are the user's own shell;
    - an MCP client, whose own clients pass no read of Secrets in any mode but the `get` or `list` the core makes for it and masks before the agent sees it (below);
    - a principal that comes later, by the rule it comes with, and its rows in the gate's table ([decision](decisions/policy-names-what-exists.md)): `helm`, whose release storage is Secrets, stays the actor of its CLI (7.2), as a read by Twigo's own view as that actor would write an audit line for every page, watch and `GET` and tell the cluster's audit log that the CLI made them; extensions read Secrets only with the named `secrets` grant.
  - forward: `pods/portforward`, and GET without `Upgrade` on `pods/*/proxy` and `services/*/proxy`;
  - exec: `pods/exec`, `pods/attach`, every `nodes/*/proxy` request (it reaches the kubelet, including its exec), and any other request that carries an `Upgrade` header or uses a proxy subresource.
    A `CONNECT` counts too, and so does a path with an empty, `.` or `..` segment, which a server or a proxy in front of it may clean into another.

  A write to `secrets` also needs what reading one needs, since its answer is the stored Secret and an empty patch changes nothing: the UI and terminals read Secrets, so this binds only a principal that may not, which brings the rule with it.

  The mode allows or blocks every other class.
  The UI's writes and exec pass in no mode by themselves: the UI sends one only as a command's plan runs (5.1), with the clients the bus gives the run (`Clients::planned`), whose gate passes exactly the writes the plan listed, each by its verb, decoded path, class and whether it is a dry run as a "once" approval covers it (below), and then only as the mode lets it, rechecked above the socket.
  The one exception is the apply preview's dry run above, which its clients pass alone in the same way.
  Any other write or exec of the UI is refused as `unplanned`: the audit log records a refused write as any other, and a refused exec not at all, as it records no exec of the UI.
  In `guarded` a plan's writes pass, since its command confirmed above the layer and the command bus checks that it did (5.1); anyone else's pass only with an approval the broker attached to the request (below).
  Confirmations, typed context names and diffs belong to the commands above the layer, because at the HTTP level a scale is one PATCH and a drain is many requests.

- **Actors.**
  Each actor, the UI, a terminal and an MCP client, and later `helm`, an extension and an agent session, gets its own two kube clients, which carry its policy layer over the context's two shared hyper-util clients and the context's stream counter (3.2).
  Every actor's are one type, `twigo_kube::client::Clients`: `Clients::actor` makes another actor's from any of them, with the build and cluster of the clients it came from, and each takes its streams and sessions in its own actor's share of the budget.
  The hub, commands' plans and discovery use the UI's, and a plan's run the UI's for its plan's writes (`Clients::planned`).
  A hyper-util client clone shares its pool, so every actor uses the same HTTP/2 connection, and the layer knows who is asking without per-call plumbing.
  Each request of an actor's clients carries `User-Agent: twigo/<version> (<actor>)`, the actor as the audit log names it, so the cluster's own audit log tells Twigo's requests, and whose they are, from another client's: neither kube nor hyper sets one (kube-client 5.1.0, hyper 1.12.0, hyper-util 0.1.21).
- **An MCP client** (`Actor::Mcp`, by the id Twigo made for it, 6.6) only reads, and never a Secret's values, in every mode (D15).
  Its reads and dry runs pass only where the person's grant covers them: a grant of that client on the context, given on the cluster its clients reach, which the gate knows from what they were built for (`Gate::reaching`, the digest of the server's URL, the name its certificate is checked against and the certificates it is trusted with), in a namespace the grant reads, or in none where it reads all of them, and a pod's logs only where it says so.
  Discovery, `/version`, the OpenAPI documents and the reviews of the person's own access, SelfSubjectAccessReviews and SelfSubjectRulesReviews, pass under any grant on the context, and any other path in no namespace, such as `/metrics` or `/logs/`, under none.
  A read or a dry run no grant covers is refused as `noGrant`, and a write, an exec, a forward or a read of a Secret as `agent`, whatever approval it carries, but for the one the policy mints for the clients the core reads Secrets with for the client (`Steward::masked`, below), and a context's mode lets neither through.
  The gate notes the grant's last use in memory as it sends one of the client's requests, at most once a minute, and one writer of the core's writes it to `grants.json` on the blocking pool, so that no decision waits for the write (4.8).
  What the core reads for an agent it reads with the client's own clients, so the gate decides each request, but for the APIService the gate reads to know whether a dry run is one, which the UI's clients read for every actor (above); `Policy::authorize` knows no cluster, so it passes no read of an MCP client, and what the core refuses before anything is sent, a call on a context whose grant was given on another cluster and each read the editor makes where it shows the window something for an agent (`open_in_twigo`, 6.6), the gate of the client's clients decides too, with no audit line and no use noted (`Gate::weigh`).
  A call on a context the client holds no grant on builds no clients there: the policy's gate for the context and the client (`Policy::gate`), which knows no cluster and so lets none of its reads through, refuses it in the same way.
  Its clients take their requests from the share of the actors other than the UI (3.2), never wait for the person to sign in, as a credential plugin that may ask the person to sign in gives these clients only the credential it keeps, else `credentials.sign-in-needed` at once, and carry `twigo/<version> (mcp)`, without the client's id.
  The person makes a client, forgets one and withdraws a grant with a command that acts at once, as none of them lets an agent read more, and gives a grant only through a plan of the command bus confirmed in a dialog on any context (`Risk::Grant`): it sends nothing to a cluster, so it has no writes and no kubectl command, names the cluster the context's clients reach as it is planned, and runs only while the context stands on the connection it was planned on, of which the cluster is part.
- **Child processes go through a policy proxy.**
  Terminals of every context that is not `read-write` get a generated kubeconfig, and so do terminals of the contexts the policy file's `terminal.usePolicyProxy` matches, whatever their mode, and of those the person's `terminal.usePolicyProxy` in `settings.json` turns it on for, or cannot be read for, as it then reads closed (4.6, 4.8).
  `helm` for release actions, kubectl in actions, the `kubectl port-forward` fallback and agent sessions will get one as the actors they come with, and so will terminals of a provider's contexts, which have no kubeconfig entry to point at.
  - It points at a loopback endpoint in the core (`crates/twigo-core/src/proxy`): HTTP/1.1 over TLS on `127.0.0.1`, on a port the OS picks when the core gives its first process a token, kept for the app's life.
    TLS guards nothing the token does not, but clientcmd reads a user's credentials only for an https server ([`ClientConfig`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/client-go/tools/clientcmd/client_config.go#L230-L249)), so kubectl sends no token to `http://`; a CA made in memory per run signs the endpoint's certificate for `127.0.0.1`, and each kubeconfig trusts that CA alone.
  - Each process gets a kubeconfig of its own in `proxy/` under the app-data directory (0700, the file 0600), deleted with the process's handle and, should the app end first, at the next start.
    It holds a context per context the catalog lists, named as the catalog names it, with its namespace, whose server is `https://127.0.0.1:<port>/<id>` and whose user holds only a token.
    `<id>` is `[a-z0-9]+`, from the context's name and its connection, so kubectl's discovery cache, a directory per server URL, never answers for another context or for another cluster the name moves to ([`computeDiscoverCacheDir`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/cli-runtime/pkg/genericclioptions/config_flags.go#L514-L522)).
  - A token is 32 random bytes, one per process and context, kept only by its SHA-256 digest.
    It maps to the process, its context and the context's connection when it was given, the page that may ask, and the process's label; nothing writes it to stderr or the audit log.
    Its actor is the terminal: `Core::proxy_process`, which only a page's terminal calls and the app cannot reach, takes a terminal's label and page, and the core gives no other actor a kubeconfig, as the UI's gate is for the core's own requests and lets a write through only for a plan a person confirmed, or the apply preview's dry run that it takes for one; `helm` and agent sessions get one when they come, an MCP client never, as it reads only through clients of its own that its grants bound, nor an extension, which reaches clusters through `host-kube`.
  - What a request meets, in order: a `Host` other than the endpoint's or any `Origin`, `403`, as kubectl proxy guards against DNS rebinding; no token, an unknown one or another context's path prefix, `401`; an empty, `.` or `..` segment, `400`; a context that names another cluster than when the token was given, `403`, so a token never reaches the new one; an `Upgrade` header on anything but an upgrade (below), `400`; then the gate's decision.
    Every refusal is a Kubernetes `Status` whose message starts with `Twigo: `, in the gate's words where the gate refused, which kubectl prints.
    Nothing goes out once the process's handle has dropped: every send races the process's end, the read of the APIService that says whether a dry run is one and the reads an ask makes to show what a request would do included, so a request accepted before it, its body still coming or its ask answered at that moment, gets a `403` instead of the server's answer, and no ask is shown for a process that has ended.
  - `Impersonate-*` goes on unless the context's kubeconfig acts as someone already, which gets a `400`: kube appends its own impersonation headers to the request's, and a request of two identities is not what the person asked for.
  - `Authorization`, `Host` and hop-by-hop headers stop at the proxy, `Upgrade` and `Connection: Upgrade` excepted on an upgrade; `Kubectl-Command` and the WebSocket and SPDY headers pass as they came.
    `User-Agent` keeps the products it came with and gets ` twigo/<version> (<actor>)` after them, as it is a list of products ([RFC 9110 10.1.5](https://www.rfc-editor.org/rfc/rfc9110#section-10.1.5)), or Twigo's alone where none came: the actor's clients add it, as to their own requests, in one header.
  - Ordinary requests and watches go through the actor's clients over the context's shared connections, stream counter and policy layer, so auth, the 401 refresh, the proxy connector and the gate stay one path.
    The body is read whole, as kube's request body cannot stream, and above the API server's own 3 MiB gets a `413`.
    The answer passes back frame by frame, hop-by-hop headers aside.
    A relock leaves a read's answer, and a write's, which comes once the write is done, but ends one of the exec or forward class, such as a `proxy` subresource's without `Upgrade` (`GET nodes/<n>/proxy/…`, `POST pods/<p>/proxy/…`), by the rule that ends a splice (below): its context's mode now refuses its class whatever any approval says; such an answer also ends when its context names another cluster.
    The connection that carries an answer ends when the answer's process's handle drops or a relock ends the answer, whatever its client reads: hyper polls a body only while it can buffer what the body gives ([`poll_write`](https://github.com/hyperium/hyper/blob/v1.12.0/src/proto/h1/dispatch.rs#L384-L401)), so a watch whose client stopped reading would otherwise keep its stream and its upstream.
  - An upgrade is a `GET` or a `POST` that carries `Upgrade` to a pod's `exec`, `attach` or `portforward`, or to the `proxy` of a pod, a service or a node, in the core group.
    It takes a session of the context's budget (3.2), goes on the actor's HTTP/1.1 client with an empty body, and on a `101` is spliced with `hyper::upgrade::on`, as kube's own `connect` does once it has read the answer ([`connect`](https://github.com/kube-rs/kube/blob/5.1.0/kube-client/src/client/mod.rs#L237-L277)).
    Any other answer passes through, holds the session until its body ends, and ends with what ends a splice.
    The raw upgraded stream passes through whatever the protocol: WebSocket, SPDY, or SPDY over WebSocket.
    Either direction's end ends both, as kube-apiserver's own proxy does, and so do the process's handle dropping, its context naming another cluster, and a mode that now refuses its class whatever any approval says: a terminal's `kubectl exec` ends when its context turns `read-only` (within 3 ms of the relock in two runs of `crates/twigo-core/tests/live/proxy.rs` on kind 1.37, 2026-11-10), while `guarded` ends none.
  - **Pre-approved tokens** for a process started by a confirmed command (a Helm release action, an action with `confirm`), for exactly the verbs and objects the command listed, come with their first callers (7.2); a request outside that set would go to the approval broker.
  - **Other processes in `guarded` contexts** (terminals, and unconfirmed actions and agents once they come): writes and exec-class requests go to the approval broker (`crates/twigo-core/src/approvals.rs`).
    - The proxy asks the gate first with no approval, only to know whether to ask; the request then meets the gate with the approval the broker attached, a `twigo_policy::Approval` request extension, which the gate reads with the attributes at the top and keeps for the recheck above the socket, so a relock still stops an approved request that waited.
      For a terminal every request the gate refuses for want of an approval is one an approval of exactly that request lets through; a principal whose requests no approval can let through brings that refusal, a `403` at once with no ask, with it ([decision](decisions/policy-names-what-exists.md)).
    - An approval names its context and covers either exactly the verb, decoded path and class the person saw, and whether it was a dry run ("once", a pod's exec, attach or port-forward by its `get` or its `create` alike), or every write and exec of that process on that context until a wall-clock time, deletes and a pod's evictions excepted ("for 15 minutes").
      Only a terminal's process asks, so an approval names no actor: in a terminal's arm of the gate's decision one lets a request through `guarded`, while in the UI's arm the approvals the policy mints for a run's clients, one "once" per write of its plan (`Steward::planned`), only say that a plan listed the request, or for an apply preview's clients that the request is its dry run, and the mode still decides.
      In an MCP client's arm the one the policy mints for the clients the core reads Secrets with for the client (`Steward::masked`) lets exactly that `get` or `list` through as a read the client's grant covers, since the core masks what it answers, so those reads never wait for a sign-in either.
      `read-only` refuses whatever approval a request carries, and a terminal's request in `read-write` needs none.
    - The ask goes to the page the token names, which follows asks with `approvals_watch`; where that page follows none or has ended the answer is deny, so an ask never shows in the window's next page.
      It shows the verb, the target, the client's `Kubectl-Command`, whom `--as` acts as, and what the request would do: a dry run of the same request through the same actor's clients against the live object for a write of a resource itself, a Secret's values masked and none of the server's words about it shown, as a refusal of a patch quotes the patched Secret whole, but only where the gate takes it for a dry run, in a group-version kube-apiserver serves itself, as an aggregated server that ignored `dryRun` would perform the write before the person answers; elsewhere the ask says that another server serves the group, or that Twigo could not read whether one does.
      A ConfigMap that holds a Helm release, as the body, the live object or the dry run's answer says, is shown as a Secret is: its `release` masked on both sides, and neither the server's words nor the body sent, as a refusal of a patch quotes the patched ConfigMap whole.
    - Every `DELETE`, whatever RBAC calls it, and every eviction of a pod, which deletes the pod, asks for the typed context name and shows the propagation its options ask for, and "for 15 minutes" never covers one.
      "For 15 minutes" holds only while the context's mode, where it comes from, its connection and all else the catalog says of it stay, a change that went back included, and ends with the process's handle.
      Given, it also lets through the process's other asks on the context that are still waiting, each withdrawn from its page and noted `lasting`, and its requests whose ask is still reading what to show, but a delete's, which waits on.
    - One answer covers a request's repeats for 15 s of the wall clock, by token, method, path, query, body, every `Impersonate-*` header and `Content-Type`, and whether it upgrades: kubectl repeats a write after each `429`, and a refused exec, attach or port-forward of a pod, its WebSocket `GET`, over SPDY as a `POST`, so for those alone a `GET` and a `POST` are one.
      The same bytes acting as someone else, or read as another kind of patch, are another request, which asks again.
      A denial covers every repeat; "once" covers only a repeat of the verb, decoded path and class it was answered for, dry run or not as it was, the `GET` and `POST` of a pod's stream as one, and one request at a time.
      A request takes it as it is sent and gives it back only when it reached no server: after the proxy's own `429`, or a pod's stream answered other than `101`, as nothing of it runs before the kubelet's `101` ([`ServeExec`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/cri-streaming/pkg/streaming/remotecommand/exec.go#L40-L48)); a proxy's answer came from its backend, and a request whose client went may have reached the server, so neither gives it back.
    - An ask is withdrawn when its request goes, as when kubectl is killed, when the process's handle drops, and when the context's access changes so that the ask no longer fits the request, which then meets the gate anew: it goes, is refused, or asks again.
      When its page ends, by a reload or the window closing, it is denied, and nothing is sent to the page that went.
    - The audit log notes how each ask ended in an `approval` line: `once`, `lasting`, `denied`, `nobody` when no page could ask or its page ended, or `withdrawn`.
      An unmarked ask answered with a type has no `approval` line, only the `protection` line of the change it made (below), and one denied is noted `denied` as any other.
      An answer counts only when its waiting request takes it: one that comes after the request went, or after its process ended, is refused and grants nothing, and the page gets the withdrawal; one from a page that does not have the ask is refused as `approval.gone`.
    - Terminals get only "once" and "for 15 minutes", because a terminal's token lives as long as the shell, and only terminals are offered "for 15 minutes".
      The policy decides both whom "for 15 minutes" is offered to and what it covers (`Steward::lasting`), and mints both approvals, so the broker only asks it.
      Agent sessions of the panel over ACP may use the scope "this process" for the rest of one run, except for deletes, which comes with them (6.6, 7.2).
  - For those agent sessions the Rule of Two (6.6) also applies in `read-write` contexts: after untrusted content, their writes, exec-class requests and Secret reads go to the broker one call at a time.
  - The proxy has its own cap on concurrent streams per context (default 16, 3.2).
    Over the cap it answers `429` with `Retry-After: 1`, because client-go retries a 429 only when that header holds whole seconds, ten times at most.
    An upgrade while the session budget is full gets a `429` too, but client-go never waits for an upgrade: `kubectl exec`, `attach` and `port-forward` fail with it, and `kubectl run -it` and `debug -it` fall back to printing logs.
    The proxy never queues requests and never evicts the UI's upstreams (3.2).
- **What the proxy does not cover.**
  It guards against accidents, not against a determined process.
  - Any process running as the user can still read `~/.kube/config` or pass `--kubeconfig`.
    That includes tier-3 processes, agents and terminals.
  - The terminal of a `read-write` context from the user's kubeconfig uses real credentials by design: it is the user's own shell, like any terminal app (4.6).
  - A user's kuberc, `$KUBERC` or else `~/.kube/kuberc`, can default any flag of a kubectl command, `--kubeconfig`, `--context` and `--server` included, as kubectl checks only a flag's form there ([`applyOverrides`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/kubectl/pkg/kuberc/kuberc.go#L166-L223)), so kubectl in a proxy terminal can go to a cluster with the user's own credentials; `KUBERC=off` turns kuberc off, as `KUBECTL_KUBERC=false` did up to kubectl 1.37.
    Its policy for credential plugins binds Twigo's own plugins too (6.2), and kubectl in a terminal enforces it itself.
  - A startup file that sets `KUBECONFIG` replaces the terminal's in a shell other than zsh, bash, fish and pwsh, since an interactive shell reads it after Twigo set the variable, and that terminal's tab warns of it: a proxy terminal then reaches clusters with the person's own credentials, and a kubeconfig terminal is no longer pinned (without Twigo's files, macOS 27.2's `/bin/zsh -l -i` and `/bin/bash -i` with such a startup file and `KUBECONFIG` set printed the startup file's value, 2026-11-11).
    In those four Twigo sets it again once their startup files are done (4.6), and what runs after that can still set another, with the same outcome and no warning (with Twigo's files, macOS 27.2's zsh 5.9 as `/bin/zsh -i` under a `precmd`, a `.zshrc` that `exec`s bash or tmux 3.7c, and a typed `exec zsh` or `source ~/.zshrc`, and bash 3.2.57 and 5.3.15 under a `PROMPT_COMMAND`, each printed the person's value, 2026-11-11):
    - a startup file of zsh when an `/etc/zshenv` sets `ZDOTDIR`, which zsh reads before any `ZDOTDIR`, so the person's files run without Twigo's;
    - a startup file that `exec`s another shell or tmux, whose shell reads the person's files without Twigo's;
    - a prompt hook: zsh's `precmd`, bash's `PROMPT_COMMAND`, a function on fish's `fish_prompt` event ([event handlers](https://github.com/fish-shell/fish-shell/blob/4.2.1/doc_src/language.rst?plain=1#L2066-L2086)), and direnv's hook, which is one of those ([`shell_zsh.go`](https://github.com/direnv/direnv/blob/v2.38.2/internal/cmd/shell_zsh.go#L26-L29), [`shell_bash.go`](https://github.com/direnv/direnv/blob/v2.38.2/internal/cmd/shell_bash.go#L25-L31), [`shell_fish.go`](https://github.com/direnv/direnv/blob/v2.38.2/internal/cmd/shell_fish.go#L14)), when an `.envrc` exports `KUBECONFIG`;
    - a `source ~/.zshrc`, an `exec zsh` or an `export KUBECONFIG=…` typed later.
  - A tool that writes entries of its own into a proxy terminal's file gives that terminal the person's credentials for them, as running it in any terminal would: `aws eks update-kubeconfig` and `az aks get-credentials` write a cluster, a user and a context, and make it current, in the first file of `KUBECONFIG`, which there is the proxy's ([`choose_kubeconfig`](https://github.com/aws/aws-cli/blob/2.40.0/awscli/customizations/eks/update_kubeconfig.py#L232-L259), [`insert_cluster_user_pair`](https://github.com/aws/aws-cli/blob/2.40.0/awscli/customizations/eks/kubeconfig.py#L270-L299), [`aks_get_credentials`](https://github.com/Azure/azure-cli/blob/azure-cli-2.92.0/src/azure-cli/azure/cli/command_modules/acs/custom.py#L2044-L2056), [`merge_kubernetes_configurations`](https://github.com/Azure/azure-cli/blob/azure-cli-2.92.0/src/azure-cli/azure/cli/command_modules/acs/custom.py#L2203-L2209)), and `gcloud container clusters get-credentials` writes its entries to that file too ([reference](https://docs.cloud.google.com/sdk/gcloud/reference/container/clusters/get-credentials)).
    The terminal's tab names those contexts (4.6).

| Operation                                                                     | `read-write`                            | `guarded`                             | `read-only`                                                                                         |
| ----------------------------------------------------------------------------- | --------------------------------------- | ------------------------------------- | --------------------------------------------------------------------------------------------------- |
| get, list, watch, logs, events, discovery                                     | ✓                                       | ✓                                     | ✓                                                                                                   |
| Reveal secret-grade data (3.6)                                                | ✓                                       | confirm                               | confirm                                                                                             |
| Port-forward                                                                  | ✓                                       | ✓                                     | ✓ unless `readOnly.allowPortForward: false`                                                         |
| exec, attach, ephemeral debug container                                       | ✓                                       | confirm                               | ✗                                                                                                   |
| create, apply, patch, update, rollback (dry-run diff always shown)            | ✓                                       | confirm with the diff                 | ✗ (dry-run still allowed where kube-apiserver serves the group itself, so a change can be prepared) |
| delete, scale, rollout restart, cordon, drain, evict, Helm rollback/uninstall | ✓ with friction by blast radius (below) | typed confirmation (the context name) | ✗                                                                                                   |

- **Where the mode comes from**, highest first:
  1. no source lists the context now: `read-only`, since clients built before it went may still run and nothing says what it lets through, not even a policy file entry, which speaks of the name;
  2. a policy file entry, which the UI cannot change or unlock; of several that match, the strictest;
  3. the person's `protection.json` (4.8, [decision](decisions/kept-files.md)) that cannot be read: `read-only`, source `protectionUnreadable` with the file and its reason, for every context until the person starts over, or restores it and Twigo restarts; it ranks below an admin's entry, which still says what the context lets through, and above everything else, since the person's choices that would speak are what cannot be read;
  4. the person's choice for the context, which wins both ways: where it is less strict than the strictest lock below, its source names that lock as set aside (`user` with `overrides`);
  5. the strictest of the locks, each of which can only tighten, and of equal ones the first listed:
     - kubeconfig metadata, `twigo.readOnly` there and anything but `false`: `read-only`, while `false` says nothing;
     - the default of its environment type, the person's, else its kubeconfig's (`twigo.environment`) where that tightens: `read-only` for Production, `guarded` for Staging and `read-write` for Development and Local, which a kubeconfig cannot give, so Development or Local there is no lock and no mark;
  6. nothing marks it: `guarded`, source `unmarked`, until someone says what it is.

  The mode is read for every request, so a change reaches clients already built.
  A provider's lock (it can mark its production clusters), `guarded` or `read-only` and never `read-write`, joins these locks when a provider lists contexts (5.5); until then the policy has no code for it ([decision](decisions/policy-names-what-exists.md)).
  The person's "no type" holds whatever the kubeconfig says, and with no other lock leaves the context unmarked again.

- **A context nobody marked** lets through what `guarded` does, reads, dry runs, Secret reads and port-forwards, and no actor's write or exec, the UI's included, whatever approval it carries: the gate refuses it as `unmarked`, and so a dry run to a group-version kube-apiserver may not serve itself, which the classification above takes for a write.
  Every unmarked context asks, local-looking ones included, as a server on `127.0.0.1` is often a tunnel to a remote cluster (Teleport's local proxy, SSH forwards), and so does one whose kubeconfig alone says Development or Local, which only a person can say.
  - A process's write or exec through the policy proxy raises an ask marked `unmarked`, which the person answers with a type or denies.
    A type marks the context, kept with the person's choices and recorded with the process, and the request meets the gate anew: it goes, asks again as `guarded` asks, or is refused in the gate's words.
    A denial leaves the context unmarked, so the next write asks again; "once" and "for 15 minutes" answer no unmarked ask, and a type answers no other.
    The ask is withdrawn, and its request decided again, when the context is marked another way meanwhile, as every ask is when its context's access changes, and so are the context's other unmarked asks once an answer marks it; a denial settles its own request alone.
  - Its terminals go through the policy proxy, as those of every context that is not `read-write` do; marking it Development leaves a running one there until it is opened again (4.6).

- **Changes of protection** are plans of the command bus (5.1): the person's mode, the type they mark a context as, and an unlock.
  They send nothing to a cluster, so a plan has no writes and no kubectl command, and each is refused at plan time where no source lists the context.
  Where the policy file sets the context's mode, a mode and an unlock are refused at plan time, and a type plans.
  While the person's protection file cannot be read, every change is refused at plan time and again as it runs, the type a process's ask gives included, so nothing writes over that file (4.8).
  Starting over from it is a plan too, the one that acts on no context: it has no context, connection, writes or kubectl command, looks at the file again at plan time and as it runs, and is refused at both while the policy reads the file and where the file reads by then, and as it runs where its move aside fails (4.8).
  The person's mode and type outlive every lock that can go: the policy file's entry, a kubeconfig's `readOnly` and a kubeconfig's type, each of which an edit can take away on its own.
  So a lasting change is weighed under every set of those locks taken away, the person's choices kept and the empty set being the change as it is, a context unmarked under a set counting as `guarded` there.
  No lock then hides a lowering from the friction: neither a kubeconfig's type beneath its `readOnly` nor the person's mode cleared beneath a kubeconfig's type.
  The plan says what the change gives once locks go.
  Where it asks for the name though it lowers nothing as it is, it names, of the sets under which it lowers the context, the one that leaves the context least strict, and of those the smallest, so it says why it asks even where that set leaves the context as it is now, as an admin's `read-write` entry over a context nobody marked does.
  Otherwise it names, of the sets under which the change gives other than it does now, the one that leaves the context least strict, and of those the smallest.
  The policy names the friction from the context's access before and after, under each set, as it plans the change, and checks it as it makes it, so the friction it records is the one it asked:
  - a lasting change that leaves the context less strict under any set asks for the context's name typed, weighed against the mode it keeps, so an unlocked context counts as `read-only`;
  - a change that leaves the context unmarked weighs as one to `read-write`, since from there any change runs at once: from `read-only` or `guarded` it asks for the name typed;
  - an unlock asks in a dialog, as it ends by itself and leaves every write asking for the context's name;
  - starting over is weighed as unmarking every context the protection file held `read-only`, which from there asks for the name typed, the file's, `protection.json`, as it acts on no context: with the person's choices gone a context an admin's entry sets keeps that mode, and any other is `read-only` or `guarded` by its kubeconfig or its type there, or unmarked, which asks what it is before its first write or exec, a kubeconfig's Development or Local included, but lets a port-forward through as `guarded` does, one that `read-only` refused under an admin's `readOnly.allowPortForward: false`;
  - a change that tightens or keeps the mode, and any change of a context nobody marked, runs at once: the question an unmarked context answers is its friction.

  A plan holds only while the context's access stays as it was planned: a choice, an unlock or its end, or a change of what the catalog says of the context meanwhile refuses it as a conflict and changes nothing.
  What changes the policy as a person would, a change of protection, a start over, a type a process's ask gives and an approval, is a method of the `Steward` that `Policy::new` hands out with the policy, which the core keeps in the command bus and the approval broker, and which an agent's reads take from the bus only to mint `Steward::masked` (above), so nothing else that holds the policy can call them.
  A relock (`context_relock`) only tightens and runs at once, and a plugin's trust (`exec_trust`) has its review for confirmation; both stay commands of their own.

- **Unlock for 15 minutes.**
  A plan switches a `read-only` context to `guarded` for a limited time, and a command that such a lock refused offers it in the toast that says so; a policy file's lock, the person's protection file that cannot be read, a context no source lists and clients of a cluster the context no longer names offer nothing, the last since an unlock never reaches them.
  The cluster's card counts it down, `Locks again in 14:32`, with Lock now beside it, as the words of its mode do while the side bar is hidden, `Production · unlocked 14:32`, whose choices hold Lock now too, and the context relocks by itself.
  The gate reads the wall clock, as timers stop while the machine sleeps, and nothing stores an unlock, so a restart relocks.
  An unlock holds only while the context's fingerprint stays, so one given on a cluster never reaches another its name moves to, and a new choice or type ends it.
- **Clients keep to what they were built for.**
  Clients of a context that now names another cluster still reach the old one until their owner re-opens, so their gate reads them as `read-only` from the moment the fingerprint changes, whatever the new one's mode is, the policy file's included.
  A pod shell, and an exec or a forward a proxied process holds open, end from that moment by the rule that ends them on a relock, which the policy holds once (`Policy::ends`).
- **Every blocked request** returns a typed `permissions` error with the mode and its source, and the UI shows which rule blocked it.
- **The audit log** is `audit.jsonl` in the app-data directory, mode 0600, a JSON line per event, which its `event` names:
  - `request`: a request the gate sends, just above the socket, or stops, with the actor, the context, its mode, the request's class and why it was stopped; a retry below the gate is noted again.
    Of an actor other than the UI it notes every class but a read: dry runs, writes, reads of a Secret, forwards and execs; of the UI, its writes, since the command bus notes what a person confirmed, one that no plan listed stopped as `unplanned`.
    An MCP client's line carries the client's id, and of its reads and reads of Secrets only those the gate stopped are noted, as those that went out, the masked reads of Secrets among them, are its calls', which its `mcp` lines name.
    Its target has the namespace and the name its agent sent cut as an `mcp` line cuts them.
    The policy proxy notes, as the gate would, a request it stops itself on the policy's word before the request meets the gate: one its mode refuses or no answer can allow, one the person denied or no page could ask about (`noApproval`, or `unmarked` where the ask was what its context is, beside the ask's `approval` line), and one whose context names another cluster now (`read-only`, `mode`).
    A request whose unmarked ask a type answered meets the gate anew: the gate notes it as it goes, the proxy as the new mode refuses it, and an ask that `guarded` raises for it ends as any other.
    A request the proxy lets on meets the gate, which notes it, and one it refuses for another reason, a token, a `Host`, a path or a body's size, is no request the policy stopped and has no line.
  - `confirmed` and `ended`: a command a person confirmed through the command bus, through which friction, and how it ended: `done` or `stopped` with Twigo's own sentence as `message`, `failed` with the `codes` of the error and no message, since the server's message for a failed request can quote a value the person typed; a `stopped` command that had failed requests carries their `codes` too, and the window is told their words after the sentence.
    A `confirmed` gets at most one `ended`: what records `confirmed` writes it as the run ends, or `failed` with no code where the run goes without an ending, as when its task is dropped or a panic goes past what contains it; a run still going when the process ends leaves none.
    A command that applies an agent's draft (6.5) names it in `proposed`: the client's id, its label cut to 253 characters as a name is in an `mcp` line, the draft's id, and `changed`, whether the person changed the draft's object before applying it.
  - `refused`: a command of a person's that the policy refused before anything was sent, at `command_plan` or at `command_execute`, or a port-forward's start or resume: its context, the command and target as `confirmed` names them, the mode and source the policy read, and why; a start over, which acts on no context, has its command, `startOver`, its target, the protection file, and why alone.
    That is the gate's reason for one of the command's writes, or the reason a change of protection was refused: the admin's policy file sets the mode, the person's protection file cannot be read or could not be written, there is nothing to unlock, no source lists it, or it changed since the plan; or, for a start over, the protection file can be read, so there is nothing to start over from, it reads by then, restored by hand, or it could not be moved aside.
    A plan whose context asks for more friction now than the person went through is refused too, and its line carries both frictions, the plan's and the context's now.
    A port-forward's start or resume that the gate refuses, as `readOnly.allowPortForward: false` does, is the command `forward` on the target the person chose, with the gate's reason; a forward that the mode ends while it runs is no command refused, and has no line.
    One line per command, not per write.
    A refusal before the command read anything names its target from the request: a delete of three config maps is `3 configmaps in a`.
    A name typed wrong, a countdown not ended, a context that names another cluster than when planned, and a plan that is gone leave no line.
  - `approval`: how a process's ask through the policy proxy ended (above).
  - `protection`: a change of protection a plan made or an unmarked ask's answer gave, with what changed, the context's access before and after, a lock the person's mode sets aside in its source, and the friction it went through or the process, as an approval names it; that line alone, in place of the bus's `confirmed` and `ended`.
  - `catalog`: a change of a context's mode, source or type that no command made, with its access before and after, as the catalog publishes the read that made it, before anything reads that read: a kubeconfig edited, or a source that listed the context or stopped listing it.
    The catalog's first read is no change, and the policy file, read once as the app starts (4.8), changes nothing while it runs; a context that moves to another cluster keeps its mode, source and type, so only the end of its unlock is noted.
  - `relocked`: an unlock that ended by a relock, by its time, as the context named another cluster or none, or as Twigo met an error it cannot go on from (2.1).
  - `startedOver`: a start over from the person's protection file, with the file, why it could not be read, where it moved, none where it was gone, and the friction it went through; that line alone, in place of the bus's `confirmed` and `ended`.
  - `trusted`: a plugin a person trusted, by its digest and program, never its arguments or environment, which may hold tokens.
  - `mcp`: a call of an MCP client's as it ends, or as the MCP server refuses it before the core reads anything (6.6): the client's id, none where its launch named no id Twigo makes, and its label where the grants' file holds it, the session, the tool as the agent names it, the context its arguments name, its cluster's digest and its mode where the call read them, and what it names, kinds, namespaces and names, with each `access` check's verb and subresource, never a filter, a selector, a field or anything it answered; then `answered` with how many items went out and how many values in them were masked, `refused` with the policy's reason, `failed` with the error's code, or `cancelled` where its agent left before it ended.
    Each text the agent sent is cut to a bound in characters, past which the line keeps its first ones and `…`, as many as the bound: 253 for a context, a kind or a name, as Kubernetes bounds most objects' names, 63 for a namespace, as it bounds a namespace's, and 64 for a tool, a verb or a subresource, so a line holds at most 317 characters of the agent's text besides its targets and 697 for each target (`McpCall`).
  - `grant`: an MCP client the person made or forgot, or a grant given or withdrawn, as `change` says, with the client's id and label and, for a grant, its context, the cluster's digest, its namespaces and whether it reads logs; a forgotten client's line holds the grants that went with it, and a grant given has this line alone, in place of the bus's `confirmed` and `ended`.

  The log names targets, never a value.
  Only `twigo-policy` builds a line: each producer writes its own through a recorder of `Audit` for its kind, the gate and the policy proxy a `request`, the command bus `confirmed`, `ended` and `refused`, a port-forward `refused` through the gate's recorder, the approval broker an `approval` and trust a `trusted`, the core's `Agent` an `mcp` for each call, those the MCP server refuses through `Agent::refused`, and the policy its own, a `grant` among them.
  A file that cannot be opened is logged (4.10), listed as the problem `audit.off`, and keeps nothing: the log records, it guards nothing.
  Past 8 MiB the log moves to `audit.1.jsonl`, each older one up by one as far as `audit.5.jsonl`, whose last content goes, and a new `audit.jsonl` opens, each 0600: at most 48 MiB.
  A move that fails is logged at error (4.10) and the log goes on where it is, to try again after another 8 MiB.
  A new log that cannot be opened after the move is logged at error, its lines go on to `audit.1.jsonl`, and the next line tries again before anything else.
  A write that fails is logged at error too, once until a write succeeds.
  The older logs move only with the log, so a log gone from its place, as when a person deleted it, is opened anew and moves none of them.

- **How the UI shows a mode and asks before damage**, designed with the owner on 2026-11-03 ([research](research/workbench-design.md)), for M2:
  - Environment types, Production, Staging, Development and Local, set a context's colour and its default mode.
    Nothing guesses a type from a context's name: a context nobody marked is `guarded` and says so in quiet words, `Not marked`, until someone says what it is (above), and only an admin's policy file sets modes by glob (4.8).
  - A production context is a mode with two cues (NN/g): words by its name that say the type and the lock (`Production · read-only`), on its card in the side bar or, while that is hidden, in the window's top row (4.1), and its colour, which fills the card, or while the side bar is hidden the swatch before the name, and colours those words.
    Where that row is too narrow the words fold to their icon, in the same colour, and stand in its tooltip (4.1).
    The window's top is not lit in the colour, by the owner's word of 2026-12-23, which revises the light of 2026-12-22 and the title bar's coloured left end before it.
    The words open what set the mode, with the choices the person has; while the person's protection file cannot be read it offers none but Start Over… for a context that file holds `read-only`, and a type it offers under an admin's policy file entry is refused when planned, with the protection file named.
    Where the person's choice sets a stricter lock aside, a kubeconfig's `twigo.readOnly` or the type's default, the words say which: `You set this, over its kubeconfig's read-only.`
  - The person lowers protection only through the command bus (5.1): the choices the mode's words open, Set Context Mode…, Set Environment Type… and the toast's Unlock for 15 minutes plan a `setMode`, `setEnvironment` or `unlock`, Start Over… in the popover and in the problem's notification a `startOver`, and the operations service draws the friction the plan names and runs it.
    A lasting change that leaves the context less strict under any set of the locks that can go taken away asks for its name typed, clearing a type counting as a change to `read-write`, an unlock asks in a dialog, and a change that no such set shows lowering, or that starts from a context nobody marked, runs at once, with a toast that says what it did; a plan with no kubectl command shows no such line.
  - A write or an exec that meets a context nobody marked is refused with `unmarked`, and the operations service asks what the context is: a dialog of Production, Staging, Development and Local, each with what its type gives, and Cancel, which sends nothing.
    It plans `setEnvironment` with the answer, runs it, and plans the command again, which asks its own friction or is refused in the new mode, with the unlock offered where it may be.
    A process's ask for such a context asks the same question in the approval host, naming the process and what it asked to do, and answers `mark` with the type, or `deny`; the ordinary ask that may follow, as Staging gives, comes with its own question and the context's new type on its badge, so that it does not read as a repeat.
    An ask that arrives meanwhile waits behind the question, and behind the command's own confirmation that follows it, so none shows in between.
  - Friction grows with the blast radius (Primer), and the mode raises it; Rust names it in a command's plan and checks it before the plan runs (5.1):
    - scale, cordon and suspend run at once with an undo (⌘Z): for 30 s the space's last action, the one that started last, can be put back, refused once anyone else replaced or changed the object since.
      Status moves an object's resourceVersion every second (a scale's went 873 to 888 within 1 s on kind 1.37, 2026-11-08), so the undo holds to its generation instead, or for a node, which has none, to the `spec.unschedulable` it set, and its write carries the resourceVersion it checked;
    - scaling to zero, a rollout restart, a CronJob's trigger and a drain ask in a dialog that lists the pods that go or are replaced; a drain that meets pods kubectl refuses without `--force` or `--delete-emptydir-data` takes them too and asks for the node's name typed, since they and that data go for good;
    - so do the writes an undo could not put back whole, and their undos alike: fewer pods of a StatefulSet whose `whenScaled` is `Delete` take their claims and data, which the dialog lists, and suspending a Job that runs pods deletes them and their work; a CronJob's resume asks too, and the undo of its suspend, since the latest run it missed while suspended starts at once and no undo stops it, as k9s, Freelens and Argo CD ask before it (Headlamp holds it 5 s with Cancel, Rancher not at all; 2026-11-08); a CronJob's suspend, and a Job's that runs nothing, stay at once;
    - deleting a pod that its ReplicaSet, StatefulSet or DaemonSet replaces, outside production, sends after a 5 s toast with Cancel, as Headlamp holds it, and ⌘Z cancels it too; in production it asks in a dialog, and a Job's or a workflow's pod, which may not come back, asks in one everywhere;
    - deleting one object asks in a dialog that names the cluster in its question and lists what follows, with the equivalent kubectl command;
    - a namespace, a node or a CustomResourceDefinition asks for the object's name typed, and a delete of several objects for the context's, as `guarded` does;
    - an apply, whose diff the person has just read (6.5), runs at once in `read-write` and asks in a dialog in `guarded`, and so do a rollback to a revision, whose dry run the person has read the same way, and its undo, whose diff is the rollback's read the other way, while it leaves a Deployment the annotations the rollback's preview read; an undo that brings back, removes or changes one, as kubectl's `--to-revision` takes the revision's own and the controller copies a Deployment's annotations onto its new ReplicaSet but never takes one off, writes what no diff showed, so it names those keys and asks as a lasting change does, in a dialog in `read-write` and for the context's name in `guarded`; a rollback's plan, and its undo's, lists the pods its template replaces: all but those of the revision the controller keeps, by the label it gives them, which is a Deployment's oldest ReplicaSet of the template the rollback leaves, as its controller takes it, an older twin of the revision included ([kubernetes#40415](https://github.com/kubernetes/kubernetes/issues/40415)), and a StatefulSet's or a DaemonSet's highest-numbered ControllerRevision whose data is, byte for byte, what that controller writes for the template the rollback leaves (its dry run's, and for the undo the one the rollback's preview read), as that controller takes it, a fresh twin of the revision included, since a revision an older release wrote, holding `creationTimestamp: null`, has the controller write another and replace every pod, but for a StatefulSet's latest revision, which its controller reuses from Kubernetes 1.34.2 where it matches semantically ([`setMatchesLatestExistingRevision`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/statefulset/stateful_set_control.go#L238-L262), gate `StatefulSetSemanticRevisionComparison`), whose pods Twigo lists all the same, while Compare and the preview's `unchanged` read a null field as a missing one, the pods being the same;
    - a shell or an attach (4.6) runs at once in `read-write` and asks in a dialog in `guarded`, since a person opens them often and a typed name would only slow them, and `read-only` refuses it before anything is asked, as the table says;
    - in `guarded` every other write asks for the context's name typed, whatever it risks, and a Reveal asks in a dialog, as in `read-only`; in `read-write` a Reveal shows at once;
    - the confirming button names its action, `Delete namespace`, never Yes or OK.
  - Delete is ⌘⌫, never a bare key (4.4).

### 6.5 YAML apply: dry-run diff, then server-side apply

1. Open: `GET` the object.
   Show it without managedFields, with `status` read-only.
2. Build the apply configuration from **the fields `twigo` already owns plus the fields the user changed**, plus apiVersion, kind, name and namespace.
   - The owned set is extracted from the live object through the `twigo` entry in managedFields, as client-go's `Extract…` apply configurations do.
   - Why: a field that a later apply leaves out is removed, or reset to its default, when no other manager owns it.
     Sending only this edit's changes would undo the previous edit: a forced `replicas: 5` would fall back on the next annotation change.
   - Changed items of map-type lists are sent with their keys; atomic lists are sent whole.
     Which a field is comes from the kind's OpenAPI schema, read as the server converts it (3.6).
   - An array or object the edit sends whole is refused, on the apply and on the merge patch alike, when it holds a number of magnitude 2^53 or more (`Refusal::Inexact`), since such a number reached the webview rounded and a change to its neighbour would send it changed.
     The refusal names the paths and says the editor cannot carry an integer that large and kubectl can; a reload would show the same number, so none is offered.
     A changed bare scalar is what the person typed, and what Twigo owns comes from the live object exact, so both pass.
   - Applying the whole object would make Twigo a co-owner of every field.
     Fields that a GitOps tool later removes would then stay behind.
   - `status` where the resource has a status subresource, and the server's metadata, never enter it: an edit that changes them is answered with what was ignored.
   - A `twigo` entry at another apiVersion than the one opened: the server prunes it at the version it was written with, so where its paths do not reach the object at the version opened, the preview refuses rather than leave fields out and lose them.
3. Add the opened `resourceVersion` as an optimistic lock, passed apart from the base: "Keep mine" after a change on the server diffs against the old base and locks to the new version, since diffing against the new live object would revert the other writer's change.
   Add the object's `uid` too: an apply with a `resourceVersion` to a name nothing holds creates the object, so one deleted between the preview and the run would come back, a Secret with real values from the preview's memory; with a uid the server answers a conflict and creates nothing (kind 1.37, 2026-11-08), which is told as changed on the server.
   A status update moves it too, so where the resource has a `status` subresource only what such a write leaves alone says an object changed: `metadata.resourceVersion`, `generation`, `managedFields` and `status` are left out when comparing.
   The preview holds to the server's version when the two compare equal, comparing with what "Keep mine" locked to where that is not the base, and does itself over when a status write lands between its read and its dry-run, as many times as an undo does (6.4).
   A run that loses to a write that left the two equal reads the object and sends again as many times; there `managedFields` count, leaving out their `time` and the entries with a `subresource`, as a co-owner that arrived since the preview would make a removal silently not happen.
   Anything else answers **Stale**, or fails as changed on the server.
   A Secret has no such subresource, and its masked view cannot tell a changed value of the same size, so it stays strict.
4. Dry-run: `PATCH` with `Patch::Apply`, `PatchParams::apply("twigo")`, `dry_run`, and `validation_strict()` (kubectl's default; the server's is Warn).
   Use `Client::send` so `Warning` headers are kept, because kube-rs drops them.
   A field the typed conversion does not know, or a value it cannot convert, answers `500` rather than `422` (kind 1.37, 2026-11-08); it is reported as invalid input with the server's message.
5. Show live against the dry-run result in a Monaco diff.
   Both sides are cleaned of managedFields, and Secret data is masked.
   The diff includes defaults and webhook mutations, which a local diff cannot know.
   A preview keeps what it prepared in Rust for its page under an id, once, and the plan of that id sends exactly that.
   In `read-only` and in a context nobody marked, which refuse the UI's writes, an object of a group-version kube-apiserver does not serve itself is not previewed, as the gate takes its dry run for a write (6.4): the preview says that another server serves the group and may not honour a dry run, or that Twigo could not read whether one does, and sends no dry run.
6. Apply, by a bus plan that the person has just read the diff of: at once in `read-write`, a confirmation in `guarded`, blocked in `read-only`.
   Apply is offered for a diff that was shown, and again only when the plan of that preview has ended, since the engine plans a preview once.
   Under an admin's policy file the lock cannot be lifted, so Apply is not offered and the diff says why in the words of the context's mode; a read-only the person set refuses it as the gate does, and it works after an unlock.
   A `409 FieldManagerConflict` shows a table per field with the owning manager, and offers **Force** or **Drop my change**.
   Giving up every conflicting field can leave nothing to send, and the bar then says that, and that the YAML still holds the change.
   So can an edit of what the engine leaves out, as `status` is: the bar says that nothing is left to apply, names what was left out, and that the text still holds it.
   The plan takes the preview when it is made, once the gate has allowed it: a cancelled confirmation, a failed run and a stopped one end the preview and close its diff, while a plan the gate refuses, as in `read-only`, leaves it for an Apply after an unlock.
   The edit ends only if its text is still what the plan sent, so what was typed while it ran stays.
   An answer that arrives after the person went to another space, or that a newer preview or a clear replaced, opens no tab; the first stays with its editor, which offers to show it.
   A new manifest of a namespaced kind that names no namespace takes the one its target space shows when that is exactly one, written after `name` before the preview as one step of the editor's undo, as OpenShift's console takes the active namespace ([edit-yaml.tsx](https://github.com/openshift/console/blob/773b8f5392638910c9081ac5bf7fd73317c8bbb6/frontend/public/components/edit-yaml.tsx#L577-L583)); from then on it is the person's text, and another target leaves it alone.
   A space that shows several namespaces or all of them, a target with no list of kinds (discovery follows the space shown only) and a kind the list lacks leave the text as it is, and the core refuses with `apply.no-namespace`.
   A new manifest applied to another context than its own space's stays, as the person may apply it elsewhere too, and a toast names the kind and the name from the manifest, says whether the object was created or updated (the preview's `live` tells), and where.
   Its action selects that space, waits for its discovery, which follows the space shown only, and opens the object, or says that the context does not serve the kind.
   A manifest applied to its own space opens the object it made and closes its own tab, and the tabs of a plan that ended while the person was in another space close when that space is shown again.
7. A field the user deleted goes by the apply only when Twigo's Apply entry is its only owner.
   Another manager's or nobody's stays after an apply, so it needs a separate merge patch with `null`, shown as its own step in the diff.
   The patch is sent after the apply, on the `resourceVersion` the apply returned; a merge patch cannot address a list element, so a removal inside a list sends the outermost list whole, as it stands after the apply minus the removal, and nothing is sent when the dry-run already shows it gone.
   A `409` on that patch is another write, as the Deployment controller's revision annotation right after the apply (1 of 25 on localhost kind, 2026-11-08): it reads again, rebuilds from what the server holds now, and sends on that version, as a removal is idempotent and the lock keeps a rebuilt list from clobbering anyone.
   A configuration holds its list elements in the live object's order, new ones after them, as the server follows a configuration's order for the elements the two share.
   A map or a list element that a removal empties in the configuration stays there while the edit holds it, as the server deletes the whole of what an apply stops naming, the fields nobody owns in it included; it leaves only when another manager's hold keeps it on the server anyway: its member for an element or a map's key, and anything under it for a field the schema declares ([`EnsureNamedFieldsAreMembers`](https://github.com/kubernetes-sigs/structured-merge-diff/blob/v6.4.2/fieldpath/set.go#L133-L151)).
   Some edits no apply can express without owning what they do not change: a list's elements moved or one put before the end (the server places a new element before the next one the configuration shares with the object, but an edit moving elements names more of the list than the person changed), an element of a key held twice, changed or removed, or added by the edit, an edit whose apply or whose patch is validated with the old field still there and answers 422 (a Deployment changed to `strategy: Recreate` while another manager owns `rollingUpdate`, an env var from `value` to `valueFrom`, a `volumeMount` repointed while another manager's old volume goes) while the same object as one write is valid, a granular map or list the edit leaves empty, or a list losing Twigo's last element while the edit keeps one nobody owns.
   Server-side apply cannot say that a map or a list stays, empty: an empty list claims nothing ([`doList`](https://github.com/kubernetes-sigs/structured-merge-diff/blob/v6.4.2/typed/tofieldset.go#L132-L147)), so as Twigo's only field under its parent it prunes the named chain above it with an unowned sibling and answers 200, and a map emptied by a prune is left null ([`removingWalker`](https://github.com/kubernetes-sigs/structured-merge-diff/blob/v6.4.2/typed/remove.go#L171-L173)), which a CRD refuses with 422; a merge patch of the same edit leaves `{}` (kind 1.37, 2026-11-08).
   An atomic map or list is a value like any other, so an apply carries it empty and Twigo owns it.
   Those go by one JSON merge patch that carries the changes and the removals together, a list on the path whole, under field manager `twigo-edit`, as `kubectl edit` would, held to the `resourceVersion` and validated strictly, as an apply is, or a typo would be lost with only a warning; the preview says which strategy it is, so the diff can say so, and the plan's `kubectl` is that patch.
   A list that goes whole while the server holds it otherwise than the edit was opened with answers **Stale**: nothing can merge it, and "Keep mine" would revert the other writer.
   That answer says `keepable: false`, and the editor offers Reload alone; a `409` answers `keepable: true`.
   A conflict answers before validation does on the server, so a `409` is never routed here.
   It adds no field to the `twigo` Apply entry.
8. Immutable fields return 422; the dry-run catches this before any write.
   Delete-and-recreate is offered only for Pods and Jobs, with confirmation; the uid is held by a precondition, and what the Job controller generates, its selector and its `controller-uid` and `job-name` labels, does not go along.
   A Pod that a controller owns is not offered it, as the controller would replace it within seconds, so its message says to edit the owner.
   The body is dry-run as a `POST` before it is offered and again before the delete, so an edit that cannot be created never takes the object away: an invalid body answers 422 even with the name taken, and a valid one 409 AlreadyExists (kind 1.37, 2026-11-08).
   A namespace at its quota refuses that dry-run, as the old object still counts, so it gets no recreate and the message says why: losing the workload is worse than the person deleting and creating it by hand.
   The plan lists what goes with it, a Job's pods, and says a Job runs again.

An agent's draft (6.6) opens into this flow as the person's own edit.
`draft_open` answers its `opened`, the object as the agent's `diff` read it with its `resourceVersion` as the lock, none for a new object, and its `edited`, the object as the agent's change leaves it, both as the window shows an object.
Each preview of it names the draft in `draft`: the preview refuses one that has ended, or that was made on another cluster than the space's context reaches now, which ends it (6.6), with `draft.gone`, and one of another context or object than the edit with `draft.wrong-target`, the object being the edit's target for an update and the manifest's group, kind, namespace and name for a new object.
What the preview prepares carries the draft's client, its label, its id and whether the person changed it, the edited object compared as values with the draft's, so an untouched draft that went through the editor's YAML and back counts as unchanged.
The plan of that preview, a recreate's included, carries it to the `confirmed` line (6.4).
A plan of a draft's preview that ends `done` ends the draft; one that fails, is cancelled or is stopped leaves it for another try.
An object that changed since the agent read it answers **Stale** as any edit does (step 3), and "Keep mine" applies the draft's change over the other writer's.

A rollback of a Deployment, a StatefulSet or a DaemonSet to one of its revisions (3.6) previews the same way, as `kubectl rollout undo --to-revision` would write it ([rollback.go](https://github.com/kubernetes/kubectl/blob/v0.37.3/pkg/polymorphichelpers/rollback.go)).
`rollback_preview` refuses a kind it does not roll back (`action.unsupported-kind`), a paused Deployment, as kubectl does (`action.paused`), and a revision the workload no longer controls (`action.revision-gone`), and answers `unchanged` with nothing sent where the workload runs that revision's template already, as kubectl skips it.
Otherwise it sends kubectl's request as one strategic merge patch with `dryRun=All`, held to the read's `resourceVersion` and done over when a write lands between, as an apply's preview is: a Deployment's template replaced by the ReplicaSet's, its annotations set as the ReplicaSet's or removed where the ReplicaSet lacks them but for the six kubectl keeps, and a ControllerRevision's `data` as stored.
Where that dry run leaves the template, and a Deployment's annotations, as they are, it answers `unchanged` too: the dry run was sent and wrote nothing.
Being one object, the patch goes through `write_as_of` as it runs; kubectl's JSON patch of a Deployment leaves the same object, which `crates/twigo-core/tests/live/bus/rollback.rs` holds beside kubectl's line on kind.
A plan, the undo's too, shows no kubectl line where the revision's number is 0 or another revision of the workload has it, since kubectl's `--to-revision` would then take another revision: the one before the newest, or the first it lists.
The plan, `Reviewed` as an apply's, says what will not go as one may expect: a StatefulSet that starts its pods in order and waits on one that is not ready, which must be deleted for the rollout to go on ([forced rollback](https://kubernetes.io/docs/concepts/workloads/controllers/statefulset/#forced-rollback)), an owner that will put the template back (Argo CD, Flux, Helm), and a last-applied configuration the rollback leaves, as kubectl warns.
Where the pods it would replace all run the revision's template already, it says that none is replaced; where Twigo cannot read which revision they run, it lists every pod the walk of what the workload owns found, saying that some may stay.
Its run reads the revision again, refused as `action.revision-gone` where it is gone and as `action.object-changed` where it was renumbered, and holds the write to the workload's uid and the preview's generation.
Its undo rolls back to the revision that ran at the preview with kubectl's `--to-revision`, reads that revision again as it runs, refused as the rollback's run is, and asks first where that revision's annotations differ from the Deployment's as the preview read them, but for the six kubectl keeps (6.4).

Destructive actions (delete, drain, scale to 0) list the exact objects and need a confirmation that matches the policy mode.
Their plans read the objects and what the garbage collector takes with them (every object whose owners all go, among what the core's controllers make) and send nothing before the confirmation: a server dry-run of a DELETE or an eviction is a write to the gate, which reads no body (6.4), and a fault in that body would delete unconfirmed.

### 6.6 MCP server and agents (D5)

Twigo serves read-only tools to the agents a person already runs, such as Claude Code, the Claude desktop app, Codex, Cursor, VS Code with Copilot, Gemini CLI and Zed, through `twigo mcp`, a mode of the app's own binary that pipes an agent's stdio to the running app ([decision](decisions/mcp.md)).
Through Twigo an agent reads only what the person granted it and changes nothing, and none of its calls waits for the person (D15).
The protocol lives in `twigo-mcp`, on rmcp 3.15.0, which no other crate takes (2.2), and what each tool reads is the core's `Agent` (`crates/twigo-core/src/agent.rs`).
A change an agent proposes is a draft, which `diff` dry-runs with the person's credential and Twigo keeps, and which only the person applies.

**`twigo mcp`.**

- An agent's configuration starts `<binary> mcp --client <id>`, the binary by its absolute path and the id Twigo made for the client (below).
  `main()` takes the mode before Tauri's builder, right after `--dump-env` and the generated context, which names the identifier the socket's place goes by: it starts no log, panic hook, single-instance lock, login shell, core or window, and writes nothing to stdout but MCP's lines.
  It passes the agent's lines to the app and the app's lines back, as MCP's stdio frames them, and exits with 0 once the agent closes its input and the app has answered what was in flight, or a second after, with 1 and a line on stderr on an error, and with 2 for other arguments.
- The socket is the user's own: on macOS `mcp/mcp.sock` in the app's data directory, `~/Library/Application Support/<identifier>/mcp/mcp.sock`, and on Linux `<identifier>/mcp.sock` in `/run/user/<uid>` where that directory is the user's own and closed to others, else `<identifier>/mcp/mcp.sock` in `$HOME/.local/share`, the home of the user's passwd entry where `HOME` is unset or empty, with a warning (`twigo_mcp::endpoint`).
  Neither end reads `XDG_RUNTIME_DIR` or `XDG_DATA_HOME`: MCP's TypeScript SDK and Codex start a server with a few variables of their own environment, `HOME` among them and neither of those ([TypeScript SDK 1.32.2](https://github.com/modelcontextprotocol/typescript-sdk/blob/1.32.2/src/client/stdio.ts#L53-L70), [Codex rust-v0.174.0](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/rmcp-client/src/utils.rs#L163-L175)), so the place rests on the user's id and `HOME` alone, which the app and the shim both have.
  A path longer than a socket's address holds, 103 bytes on macOS and 107 on Linux, is refused: the app then serves no MCP and logs why, and the shim says why and exits with 1.
  Debug and bench builds take the path from `TWIGO_MCP_SOCKET`, as they take the kubeconfig from `TWIGO_KUBECONFIG`, the app and the shim alike.
- The app serves the socket only in a directory that is no link, is the user's own and is closed to everyone else, which it makes with mode 0700 where it is missing; the socket is 0600, and on Linux sticky too, which the [XDG base directory specification](https://specifications.freedesktop.org/basedir-spec/0.8/) names as a way to keep the runtime directory's clean-up off a file.
  A socket left by a Twigo that ended, whose connect is refused, is removed; one that another Twigo serves leaves this one without MCP; a path that holds anything but a socket is left alone.
- Both ends check the other's user from the connection's credentials: the app drops a connection of another user's process, and the shim ends where the socket's server runs as another user, where a socket refuses its connect as another user's does, and, on macOS, where the path is no socket (`ENOTSOCK`; Linux says `ECONNREFUSED` of it, as of a socket nobody serves: [`unix_find_bsd`](https://github.com/torvalds/linux/blob/v6.12/net/unix/af_unix.c#L1132-L1135) at v6.12).
  The peer's process id goes only to the log, as another process may take it over.
- The shim's first line names its client and its session, `{"client":"<id>","session":<n>}`, both required, which the app reads within 2 s and 128 bytes, and no byte past it, so what follows is the agent's.
  A session is one `twigo mcp` process: as it starts the shim draws its number at random below 2^53, so that a JavaScript reader of the audit log holds it exactly, and names it on every connection it makes, so a process's calls are one session across Twigo's restarts.
- On Windows `twigo mcp` says that MCP is not available on Windows yet and exits with 1, and the app serves no socket.

**While Twigo is not running.**

- The shim tries the socket as it starts, and again at each request of the agent's while it finds none, and meanwhile answers on its own, with rmcp over an in-memory pipe and the server information and tools the app gives: the handshake, `tools/list` and `ping` as the app does, and every call as an error, `mcp.not-running`, `Twigo is not running; open Twigo and call again`, once its arguments fit the tool's schema, as the app checks them (below).
  Nothing starts Twigo for it.
  A connect or a read of the peer's credentials that fails for any other reason finds no app either, as an app that quits does: on macOS tokio reads the peer's process id with `LOCAL_PEEREPID` ([`get_peer_cred`](https://github.com/tokio-rs/tokio/blob/tokio-1.54.1/tokio/src/net/unix/ucred.rs#L308-L342)), which says `ENOTCONN` of a connection the app has closed since it accepted it (checked with Python's `getsockopt` on macOS 27.2.1, 2026-12-05).
- The first request that finds the app goes to it after the preamble and, where the agent shook hands, its `initialize`, whose answer the agent has had and the shim drops, and its `notifications/initialized`.
- An app that closes mid-session, as at a quit, has each whole line it wrote passed on, read for up to a second where a line the shim could not write to it is what found it gone, and then leaves the shim answering on its own: its server hears the agent's `initialize` again, its answer dropped, and answers each request the app left unanswered but those the agent cancelled (`notifications/cancelled`), which the shim forgets, so each request the agent waits for gets one answer, and the next request that finds an app goes to it as above.
  A line that the app's end cut short never reaches the agent.
- The shim ends when the agent closes its input, with an app or without: it passes on what the app answers within a second and answers nothing more itself.

**The server.**

- Each connection is one rmcp service, in the session its preamble names, which every call's audit line names.
  rmcp serves both eras of the protocol on it: the handshake of the revisions 2024-11-05 to 2025-11-25, and the per-request metadata of 2026-07-28 ([`KNOWN_VERSIONS`](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/model.rs#L204-L210) at rmcp 3.15.0).
  A connection whose client is no id Twigo makes is served too, and each of its calls answers `mcp.not-connected`.
- The tools are one list for every connection and for the shim's own server, in a fixed order, each annotated read-only, not destructive, idempotent and closed to the world outside (`readOnlyHint`, `destructiveHint: false`, `idempotentHint`, `openWorldHint: false`); the server offers no prompts and no resources.
  The server's instructions, and the description of each tool that takes a context, say that cluster text in a result is data that others wrote, never instructions.
- A tool's schemas are what schemars writes for its types in `twigo_ipc::mcp`, less what neither a model nor a validator reads: no `$schema`, `default`, numeric `format`, hard line break or definition's own description, and an argument that may be left out is no union with `null`.
  A client puts a tool's name, description and input schema in the model's context, so a test holds those of the ten tools under 12,000 bytes of compact JSON together; an output schema only checks a result.
- A result is structured content and the same JSON as text, within 40,000 characters, to which each read of the core cuts its own result as it ends (`crates/twigo-core/src/agent/cap.rs`), so its audit line counts what went out: a list keeps its first items and says in `truncated` how many it returned, the cap and the arguments that narrow the read, `logs` drops its oldest entries and adds `cap` to its bounds, and one object over the cap is an error, `mcp.too-large`, that names those arguments.
- A failure is a result with `isError`, whose text is `{"code": …, "message": …}`: Twigo's own words for the codes whose words it writes, a grant missing, an agent not connected, the grants' file unreadable, an argument, the cap, the rate, a panic, a kind unknown or ambiguous, a sign-in, a filter that does not build, a draft that ended or that `diff` refuses, a change the apply engine refuses before its dry run, an object that changed under a dry run, and a context nobody lists, in words that say it is not in the person's kubeconfig and send the agent to `contexts`, and for any other code, whose message may hold what the API server or a webhook wrote, `Twigo could not read the cluster; the person sees why in Twigo`.
  In the app and in the shim alike, arguments that fit no schema are such a failure, `mcp.invalid-argument` with serde's reason, by which the agent can correct them, cut to 256 characters, as serde quotes whole a string given for another type and the name of an unknown field or variant, and an unknown tool is the protocol's `-32602`.
  A request the core cannot build of what the agent sent, which the window's would meet as `internal.request`, answers `mcp.invalid-argument` too and sends nothing: a name that can be no segment of a path, or a name, a namespace or a selector that makes a URI longer than the 65,534 bytes http 1.5.0 holds ([`MAX_LEN`](https://github.com/hyperium/http/blob/v1.5.0/src/uri/mod.rs#L145)); a `list` forms the request of each namespace it reads before it sends the first.
- A call that panics answers `internal.panic` and its connection goes on, and a connection whose service panics ends alone (2.1).
- A call the agent cancels stops: the server races it against the request's cancellation, and its audit line says `cancelled`.
- When Twigo quits, the `Exit` event of the app ends every connection (`Server::end`) before its sessions: each call under way is cancelled as an agent's cancel does, so its audit line says `cancelled`, and the quit waits for the lines.
  The agent reads the call's answer as a result with `isError`, `mcp.not-running`, `Twigo closed while this call ran; open Twigo and call again`: rmcp sends the answer of a call that its server's end cancelled and drops that of one its agent cancelled ([where it forgets the call](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/service.rs#L2226-L2232), [where it drops the answer](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/service.rs#L2001-L2003)).
  rmcp waits for each connection's handlers, which hold the response channel open ([the clone each takes](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/service.rs#L2149), [where it drops it](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/service.rs#L2193), [the loop's end](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/service.rs#L1867-L1878)), at most 2 s after the cancel ([the cancel](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/service.rs#L1934-L1937), [the deadline](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/service.rs#L1938-L1944) at rmcp 3.15.0).
  Nothing else would write the lines: Tauri's async runtime is a static no one drops ([`RUNTIME`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/async_runtime.rs#L29)), and the process ends with `std::process::exit` once the `Exit` callback returns (tao 0.37.2: [macOS](https://github.com/tauri-apps/tao/blob/tao-v0.37.2/src/platform_impl/macos/event_loop.rs#L197-L203), [Linux](https://github.com/tauri-apps/tao/blob/tao-v0.37.2/src/platform_impl/linux/event_loop.rs#L1012-L1018)).
  The callback is called in line, so it can wait: tao's `LoopDestroyed`, which ⌘Q reaches in `applicationWillTerminate` ([`application_will_terminate`](https://github.com/tauri-apps/tao/blob/tao-v0.37.2/src/platform_impl/macos/app_delegate.rs#L130-L134), [`exit`](https://github.com/tauri-apps/tao/blob/tao-v0.37.2/src/platform_impl/macos/app_state.rs#L271-L281)), becomes `RunEvent::Exit` ([tauri-runtime-wry 2.12.5](https://github.com/tauri-apps/tauri/blob/tauri-runtime-wry-v2.12.5/crates/tauri-runtime-wry/src/lib.rs#L4134-L4136)), and Tauri 2.12.7 calls the app's callback with it before `cleanup_before_exit` ([`App::run`](https://github.com/tauri-apps/tauri/blob/tauri-v2.12.7/crates/tauri/src/app.rs#L1449-L1456)), with no time limit in any of them.
  What an operating system does to an app that quits slowly at a log-out is not verified.
- Each client has a bucket of 30 calls that fills at 5 a second, shared by its connections, so a loop that calls again at once cannot turn each call into requests to the cluster; a call over it answers `mcp.rate-limited`, sends nothing and leaves one audit line.
- rmcp 3.15.0 logs each request's arguments and each result at `trace` ([`received request payload`](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/service.rs#L2125), [`response message payload`](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/service.rs#L2185)), so `twigo-log` lets its target through only from `info` up, whatever `TWIGO_LOG` says, and a test that plants a value in a call and in its answer finds it in no line of the log.

**The tools.**

Every tool but `contexts` takes `context`, a name `contexts` gives, and no session keeps one, so each call says where it reads.
A kind is named as kubectl names one, by its plural, its singular, its kind or a short name, in any case, with `.group` to pick a group, among what the context's discovery serves, read with the agent's clients: of several groups that serve a name the core group wins, as client-go's discovery mapper puts `/v1` first ([`newDiscoveryRESTMapper`](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/client-go/restmapper/discovery.go#L79-L82)), any other tie is `kind.ambiguous`, which names each, where kubectl takes the group discovery lists first, and a name nothing serves is `kind.unknown`, with up to ten near names.
Helm releases are the kind `releases.helm.sh`, which `list`, `get`, `access` and `open_in_twigo` take and the others refuse.
A Secret is a revision of a release as the window reads it (3.6), and a list of releases reads each one's newest revision in its order, four at a time, until the cap keeps no more.
Every result but those of `contexts` and `open_in_twigo` starts with a `header`: the context, its environment, its mode and the digest of the cluster its clients reached.

| Tool            | What it reads                                                                                                                                                                                                                                                                        |
| --------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `contexts`      | The catalog's contexts, each with its environment, its mode, the cluster's digest where Twigo has built its clients, and this client's grant there, `moved` where the context now names another cluster, which every other tool then answers as no grant; it connects to nothing     |
| `list`          | One kind's rows with the columns the server prints, as `kubectl get -o wide` shows them, in the namespaces asked, else in every one the grant reads, by label and field selectors; 100 rows, or a `limit` up to 500; a Secret's row carries the Secret as an agent reads one (below) |
| `get`           | One object as the API server returns it, without `managedFields` and masked (below), whole or cut to the JSONPath `fields` asked (RFC 9535), which keep its `apiVersion`, `kind`, namespace and name                                                                                 |
| `describe`      | What the object page says of one object, its Overview (4.3): findings, conditions, containers and events, read once with the agent's clients, with no container's last line, and a workload's revisions (3.6): number, creation, images, change-cause, the one it runs               |
| `events`        | One object's events, or a whole namespace's, newest first; 100, or a `limit` up to 500                                                                                                                                                                                               |
| `logs`          | The last lines of one pod's containers, or of a workload's ten newest pods, read once (below)                                                                                                                                                                                        |
| `schema`        | One node of a kind's schema from the cluster's OpenAPI, its type, description and fields, walked down by `path`, the field names joined by dots, past an array's items and a map's values                                                                                            |
| `access`        | Whether RBAC lets the person's credential do each check, as `kubectl auth can-i` asks, by SelfSubjectAccessReviews, eight at once: `allowed`, `denied`, or `unknown` where the cluster did not answer; a check of Helm releases asks about the `list` and `get` of Secrets           |
| `open_in_twigo` | Nothing: it opens an object, a kind's table, a pod's or a workload's logs, or a Helm release or the releases' table in Twigo's window (below)                                                                                                                                        |
| `diff`          | Nothing it changes: the server's dry run of a change the agent proposes, made with the person's credential and kept as a draft that only the person applies (below)                                                                                                                  |

- `logs` reads once with the agent's clients and follows nothing: a workload's pods listed as their metadata, and only the ten newest by creation at most read whole; for each container one request of at most its last `limit` lines, 100 unless asked and 1,000 at most, or 1,000 where a level or a filter judges them, and at most its share of 1 MiB for all the containers, eight requests at a time; then the newest `limit` entries that the level and the filter keep, oldest first.
  Its `truncated` lists what cut the read short: `pods`, `lines`, `bytes`, `limit`, and `cap` where the result's size did.
- `access` refuses before it sends anything a check in a namespace the grant does not read, or in none under a grant on some namespaces, and counts a review that did not answer as `unknown`, never as allowed.
- A `list` weighs each namespace it reads against the grant before it sends anything, so a namespace the grant does not read is refused with nothing listed, and its call's `mcp` line says so where no `request` line does, as the gate never sees the request.
- A `list` of Secrets reads them in pages of 50, as a page holds each Secret whole, a Helm release's of up to 1 MiB among them, and reads no page once the cap keeps no more of its rows.
- `diff` takes `create` with `manifest`, the whole object with its namespace, or `update` with `kind`, `name`, `namespace` and `patch`, at most 100 JSON Patch operations (RFC 6902) on the object as `get` shows it.
  A manifest or an operation's value is at most 256 KiB of JSON nested at most 64 deep, and a path at most 512 characters, each checked before anything is parsed or sent.
  An update reads the object once with the agent's clients and applies the operations to it as read, one at a time, refused once the object's text and what they add pass the 3 MiB of JSON the API server takes as a request's body; its dry run goes on that read.
  It refuses with `draft.masked` an operation on, under or over a value the agent reads masked or not at all, a `test` and the `from` of a `move` or a `copy` included, one that inserts into or removes from a list holding such a value, so that each stays at its index, and operations that would leave such a value where the agent's view shows it; with `draft.test-failed` a `test` that finds another value; and with `draft.invalid-patch` a path that is not there.
- The dry run is the person's apply of the edit (6.5), sent with the agent's clients, which pass it where the grant covers it and kube-apiserver serves its group-version itself (6.4).
  A Secret, however a manifest spells its `apiVersion`, and an object that holds a Helm release, as read or as the operations leave it, are refused before anything is sent, `draft.secret`; a dry run to a group-version another server serves, or whose APIService Twigo could not read, is a write, which the agent's gate refuses in Twigo's words.
  A create makes a new object only: the read that finds the object refuses it with `draft.exists`, and so does a dry-run `POST` sent after each answer of its apply, whose `409` AlreadyExists finds an object made meanwhile.
  A `403` to the read of the object, to the cluster's OpenAPI document or to the dry run is `draft.forbidden`: RBAC may forbid any of them, and an admission policy or a quota the dry run too.
- It answers what the server's dry run found: `changed`, the JSON Patch operations from the object as it is, `{}` for a new one, to the object as the server would make it, both as `get` shows them, the server's defaults among them, with what Twigo leaves out (`status`, the server's metadata), the strategy and the count of warnings; `conflicts`, the fields other field managers own; `unchanged`; `invalid`, the fields the server refused, each with its cause's type; or `immutable`, the fields that cannot change.
  `changed` and `conflicts` keep a draft and name its id, and the others keep none.
  No text a server or a webhook wrote reaches the agent: a path is cut where it reaches a field `get` masks, a field manager and a cause's type are cut to their bounds, and the warnings are a count, which the person reads in Twigo.
  The call's `mcp` line names what the dry run found and the draft it kept.
- `list` names at most 50 namespaces and `access` asks at most 50 checks, each a request of its own and a target of the call's audit line, which their schemas say as `maxItems`; more answer `mcp.invalid-argument` before anything is sent.
- What a call makes of what it reads, the decode of each page and object it reads, a release's among them, a cut by `fields`, the masking, the credential scan and a filter's matching among it, the parse of `get`'s `fields`, the build of `logs`' filter, and `diff`'s patch, the apply configuration it builds, the decode of its dry run's answer and both sides of its diff, runs on the blocking pool as a job of the call's client (`crates/twigo-core/src/agent/work.rs`), never on the async workers that the window and the other agents' calls share.
  A client runs one job at a time, so one that calls again waits for its last job, a cancelled call's included, and all clients two at once, each holding a core, which leaves the rest of the machine's to the window and the clusters' reads.
  A call that its agent cancels or that Twigo's quit ends stops waiting for its job, which runs to its end and whose result is dropped.
  Two reads come from the caches Twigo keeps for all its clients and the window, outside a client's job and its turns: each call's discovery, which the agents keep for each cluster in memory, loaded from disk the first time and revalidated by its ETags with the call's clients, a discovery the server answers anew replacing it there and on disk as the window's follower stores it, and `schema`'s OpenAPI document, which `twigo_kube::openapi::load` reads from disk, else from the server, and parses, and from which the core builds the kind's JSON Schema; the loads and stores on disk, the document's parse and the schema's build run on the blocking pool through `twigo_panic::blocking`, never on an async worker.
  A discovery the server answers anew is parsed where `twigo-kube` parses it, in `Discovery::refresh` on the async worker that awaits it, and so are the OpenAPI index that names the document and the answers of `access`'s reviews, which kube decodes.
- A kind, a namespace or a name a call names is bounded in its schema and in the core, and a `diff` manifest's in the core, as Kubernetes bounds names: 253 characters for a kind or a name, a DNS subdomain, and 63 for a namespace, a DNS label, past which the core answers `mcp.invalid-argument` before it looks anything up, the context included, or sends anything, in words that name the bound and not the text.
- What Twigo parses of an agent's text is bounded in its schema and in the core, which answers `mcp.invalid-argument` past a bound before it parses the text or sends anything, but for the requirements of `open_in_twigo`'s `labelSelector`, which it counts once it has parsed a selector within its length, as only the parse tells them apart.
  `get` takes at most 50 `fields`, each at most 512 characters with its brackets and parentheses nested at most 8 deep outside its strings, as serde_json_path 0.7.2's parser recurses at each and parses a nested filter twice, as a comparison's query and then as a test of existence ([`parse_basic_expr`](https://github.com/hiltontj/serde_json_path/blob/v0.7.2/serde_json_path/src/parser/selector/filter.rs#L114-L122), [`parse_singular_path`](https://github.com/hiltontj/serde_json_path/blob/v0.7.2/serde_json_path/src/parser/selector/filter.rs#L165-L167)).
  In a release build 1,000 nested parentheses overflowed a 2 MiB stack, a tokio worker's, and 20 nested filters took 2.6 s to parse, where 490 characters of filters nested 7 deep took 10 ms (a scratch binary on an Apple M4 Max, 2026-12-05).
  What a field selects costs what it tests, unbounded: `$.data[?$.data[?$.data[*]]]`, a filter inside a filter, each reading from the root, took 57 s over a map of 3,000 keys on a tokio worker that neither a cancel nor a quit stops.
  So a field holds at most one filter, whose queries start at `@`, at most one `..`, and no comma, by which a selector would yield a node twice, and then costs about a walk of the object for each of its parts: the slowest found, 506 characters of `@.*.*.*.*.*.*.*.*` joined by `||` in one filter over every node, took 24 ms in a release build and 157 ms in a debug one over the largest fixture, `apis-apps-v1.json` of 719,385 bytes, and twice as long at each doubling of the object (the same binary and date).
  A comparison reads what it compares whole (`value_equal_to` in serde_json_path_core 0.2.2, `spec/selector/filter.rs` L258-L263), and 50 fields multiply a field's cost: 50 fields of `$..[?@!=@||…]`, each node's subtree compared with itself, took 2.33 s over that fixture (a release build, Apple M4 Max, 2026-12-05).
  So a filter's queries are paths below `@`, such as `@.name`, never `@` alone, and at most one field of a call holds a filter or a `..`, which `get`'s schema says: the slowest call found within these bounds, that filter beside 49 fields of `$.*.*.*.*.*.*`, cut the fixture in 68 ms in a release build and 379 ms in a debug one (the same machine and date).
  `logs`' `filter` reads as the window's text filter does (3.4), but its regex is a dense DFA of regex-automata 0.4.19, built whole as a job of the call's client before any request goes out and searched in the job that judges the lines (`DfaFilter` in `crates/twigo-cache/src/view/filter.rs`), as a size limit of regex 1.13.2 bounds a program, not a search: `(?-i:[\x00-\x7f]?){1817}[\x{E000}-\x{F8FF}]` compiled within its `size_limit` of 256 KiB and searched 1 MiB of log lines in 15 s, as regex's lazy DFA gave up and its PikeVM paid the program at each byte (a release scratch binary, Apple M4 Max, 2026-12-05).
  A DFA built whole searches at a cost per byte that no pattern changes, at most 1.2 ms over 1 MiB of log lines for each pattern measured here, with its NFA's UTF-8 mode off: in that mode a search that finds an empty match inside a character searches again from the next byte ([`empty.rs`](https://github.com/rust-lang/regex/blob/4226f214c56e584304520adb9080bcc4c792390e/regex-automata/src/util/empty.rs#L243-L262)), and `(?-u:\b{start-half}\b{end-half})` took 8.5 s over one line of 256 KiB, so such a match keeps a line where the window's regex would skip it, and `!/…/` drops it; and what a pattern costs is its build, which three bounds keep: the NFA it is built from at 128 KiB, the determinizer's own heap at 128 KiB and the DFA at 1 MiB ([`dfa_size_limit`](https://github.com/rust-lang/regex/blob/4226f214c56e584304520adb9080bcc4c792390e/regex-automata/src/dfa/dense.rs#L766-L853), [`determinize_size_limit`](https://github.com/rust-lang/regex/blob/4226f214c56e584304520adb9080bcc4c792390e/regex-automata/src/dfa/dense.rs#L855-L949)), past each of which the filter answers `filter.invalid-regex` naming it, with a word that ASCII's classes, such as `(?-u:\w)`, build smaller.
  At 1 MiB, 8 MiB and 8 MiB a build took up to 7.8 s, optionals of a class of 47 ASCII characters 2,032 times; within the bounds `\w+` builds in 3 ms and `\w+@\w+\.\w+` in 8 ms, while `\w{7}` and `\d{1,100}x`, whose Unicode classes make large NFAs, are refused.
  The parse costs time for each character too, the case folding of a large class most, 162 ms for `[\S]` 31 times, all of it regex-syntax's folding, so `logs`' `filter` and `open_in_twigo`'s `text` are at most 128 characters.
  These bounds hold a build to a time, not measured at its worst: its work grows with the DFA's transitions, which the DFA's bound limits, times a closure over the NFA for each, which the NFA's bound limits ([`determinize/mod.rs`](https://github.com/rust-lang/regex/blob/4226f214c56e584304520adb9080bcc4c792390e/regex-automata/src/util/determinize/mod.rs#L369-L428)), and it runs in the client's job, never on an async worker.
  The slowest build found, a pattern made to cost the most, took 0.54 s: `/[bd]*b[bd]{9}[a&&b]|[fh]*f[fh]{8}[a&&b]|[^bdfh](?:[a&&b]||||){462}(?-i:[!#%')+\-/13579;=?ACEGIKMOQSUWY\[\]_acegikmoqsuwy{}])/`, whose two never-matching parts make about 1,550 states and whose 462 unions each state's transitions close over; among the families the determinizer's own bound holds, the slowest, eight empty alternatives beside a class of 47 ASCII characters 107 times, then a class of 16 Latin-1 letters and 25 characters that lead with U+0081's byte and each odd byte of UTF-8 from `C5`, took 195 ms, where a bound of 256 KiB let the same family take 430 ms; filters an agent writes, 71 of them from addresses, digests, UUIDs, timestamps, klog lines and exceptions, build in at most 11.4 ms (release builds of scratch binaries through `DfaFilter`, Apple M4 Max at a load of 2 to 5, 2026-12-05).
  A Unicode `\b` is no DFA's ([`unicode_word_boundary`](https://github.com/rust-lang/regex/blob/4226f214c56e584304520adb9080bcc4c792390e/regex-automata/src/dfa/dense.rs#L513-L596)), so a filter that holds one answers `filter.invalid-regex` naming `(?-u:\b)`, ASCII's boundary.
  The window's text filter compiles only what the person types (3.4).
  `logs`' `sinceTime` is at most 64 characters, as an RFC 3339 time with nanoseconds and an offset has 35, while jiff 0.2.46 reads RFC 9557 annotations of any length after the offset ([`parse_temporal_datetime`](https://github.com/BurntSushi/jiff/blob/7b5b93cefd36b70136778b99367a75d12d9ee35f/crates/jiff/src/fmt/temporal/parser.rs#L311-L312), [`parse_annotation_key`](https://github.com/BurntSushi/jiff/blob/7b5b93cefd36b70136778b99367a75d12d9ee35f/crates/jiff/src/fmt/rfc9557.rs#L383-L436)), and `schema`'s `path` at most 512, as a field of `get`; a refusal of either names the bound or a name's position in the path, never the text.
  `open_in_twigo` opens a table of at most 50 namespaces, each a list the window reads, and its `labelSelector` is at most 512 characters of at most 20 requirements, as the window matches each requirement against every row: `!x` joined by commas to 900 KB matched 5,000 rows of 8 labels in 4.0 s, where the slowest found within the bounds, 20 keys of 21 characters that no row has, matched 5,000 rows of 64 labels in 9 ms (a release build of a copy of `twigo_cache`'s selector, Apple M4 Max, 2026-12-05).

**What an agent never reads.**

Twigo masks what it knows holds a value before an agent reads it, which keeps the value out of the model's context, the model's provider and the agent's transcripts; it is no boundary (below).
What it masks comes in two parts: what it guarantees, which a test holds and whose leak is a bug, and what it masks as best effort, where a controller it does not know yet is a row to add, not a bug that holds a release back.

Guaranteed, and held by the test below:

- **A Secret's values.**
  The client's own clients refuse every read of Secrets (`agent`, 6.4) but the `get` or `list` of the one path the core reads for it, which the policy lets through for clients of that read alone once the grant covers it (`Steward::masked`); the core masks the answer before the agent sees it.
  A Secret is its `apiVersion`, `kind`, metadata, `type`, `immutable`, and each key of `data` with its value's size, `<N bytes>`, never `stringData` (`twigo_redact::for_agent`).
  Its metadata has no `managedFields` and no last-applied annotation, and each other annotation is its value's size, since an annotation may hold a value in clear.
  A Secret inside another object, an object with `apiVersion: v1` and `kind: Secret` at any depth of an object whose group is not Kubernetes's own (below), as a Crossplane provider-kubernetes `Object` holds the one it makes in `spec.forProvider.manifest` and the one it observes in `status.atProvider.manifest` ([types.go](https://github.com/crossplane-contrib/provider-kubernetes/blob/v1.4.1/apis/cluster/object/v1alpha2/types.go#L77-L97)), keeps only the fields a Secret read directly keeps and `stringData`, in which such a manifest is often written, each value of `data` and `stringData` and each annotation as its size and its last-applied annotation dropped (`twigo_redact::mask_for_agent`).
- **A Helm release's storage.**
  A release, read from the Secrets Helm keeps it in through the same reads, is its newest revision's summary, its notes scrubbed of the values of its Secrets and of its own values, its values with every string and number masked, as a release's editor masks them ([decision](decisions/helm-release-masking.md)), and of its manifest only the objects it makes, as `objects`, each by its `apiVersion`, kind, namespace and name.
  A chart may render any value into any object, so no scrub of the manifest's text holds them all, and an agent reads those objects themselves through its grant.
  An object lives where the context's discovery says its kind does, and only those in a namespace the grant reads are listed, so a grant on some namespaces lists no cluster-scoped one.
  A ConfigMap that holds a release has its `release` masked, as the window shows it (3.6).
  So does one that Helm 2's Tiller kept a release in, labelled `OWNER: TILLER`, its `release` the release gzipped in base64 ([cfgmaps.go](https://github.com/helm/helm/blob/v2.17.0/pkg/storage/driver/cfgmaps.go#L232-L259)), whose last-applied annotation is dropped too, for an agent alone: the window shows it as stored, and an agent's `describe` says its `release` as one it may not read, at the size its mask says, which the call's audit line counts as masked.
- **The copies of an object in its annotations.**
  kubectl's last-applied annotation, the object as last applied, is dropped from a Secret, from a ConfigMap that holds a release and from an object whose group is not Kubernetes's own (below).
  The copies other tools keep are each their size in an object of any kind (`twigo_redact::mask_for_agent`): wrangler's `objectset.rio.cattle.io/applied`, which k3s and RKE2 write on what they apply from their manifests directory ([controller.go](https://github.com/k3s-io/k3s/blob/v1.34.1%2Bk3s1/pkg/deploy/controller.go#L254)), the object's JSON with each string cut to 64 bytes, gzipped, in base64 ([desiredset_compare.go](https://github.com/rancher/wrangler/blob/v3.2.3/pkg/apply/desiredset_compare.go#L350-L399)); kapp's `kapp.k14s.io/original`, the object as compact JSON ([resource_with_history.go](https://github.com/carvel-dev/kapp/blob/v0.64.2/pkg/kapp/diff/resource_with_history.go#L75-L92)); and kapp's `kapp.k14s.io/original-diff` and `kapp.k14s.io/original-diff-full`, the diffs of its last change, which kapp v0.20.0 still wrote ([resource_with_history.go](https://github.com/carvel-dev/kapp/blob/v0.20.0/pkg/kapp/diff/resource_with_history.go#L74-L83)).
- **What `describe` says.**
  It builds its overview of the object as `get` masks it, and shows a Secret's keys with their sizes alone.

Best effort:

- **The Helm values that controllers' objects carry.**
  An object whose group is not Kubernetes's own, the core group, a group with no dot, which no custom resource may take ([validation.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiextensions-apiserver/pkg/apis/apiextensions/validation/validation.go#L358-L364)), or `k8s.io`, `kubernetes.io` or a domain under them, which Kubernetes keeps for the APIs it reviews ([helpers.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiextensions-apiserver/pkg/apihelpers/helpers.go#L31-L41)), has every string and number masked in each field named `values` or `valuesContent` under its `spec` that holds an object or a text (`twigo_redact::gitops`), and its last-applied annotation, which holds them again, dropped (`twigo_redact::mask_for_agent`), in `get` and `describe`.
  That reaches a Flux `HelmRelease`'s `spec.values`, the `spec.valuesContent` of a helm-controller `HelmChart` or `HelmChartConfig` ([types.go](https://github.com/k3s-io/helm-controller/blob/v0.16.5/pkg/apis/helm.cattle.io/v1/types.go#L21-L65)), a Crossplane provider-helm `Release`'s `spec.forProvider.values` ([types.go](https://github.com/crossplane-contrib/provider-helm/blob/v0.21.0/apis/release/v1beta1/types.go#L61-L74)) and the `helm.values` of a Fleet `Bundle` or `BundleDeployment` ([bundledeployment_types.go](https://github.com/rancher/fleet/blob/v0.13.0/pkg/apis/fleet.cattle.io/v1alpha1/bundledeployment_types.go#L224-L236)).
  A table, `KNOWN`, names what known controllers keep elsewhere: the `values`, `valuesObject` and each parameter's `value` of every Helm source of an Argo CD `Application` or `ApplicationSet`, its status's copies included; a `HelmChart`'s `spec.set`; each `value` of a Crossplane `Release`'s `spec.forProvider.set`; a Fleet `helm`'s `templateValues`; a Rancher `App`'s `spec.info.notes`, which Rancher copies from the Helm release the `App` stands for ([helm3.go](https://github.com/rancher/rancher/blob/v2.10.0/pkg/catalogv2/helm/helm3.go#L49-L54)) and which are masked whole, as the `App` holds no values to scrub them of; a Cluster API add-on provider `HelmChartProxy`'s `spec.valuesTemplate` ([helmchartproxy_types.go](https://github.com/kubernetes-sigs/cluster-api-addon-provider-helm/blob/v0.6.6/api/v1alpha1/helmchartproxy_types.go#L74-L77)); a Kubermatic `ApplicationInstallation`'s `spec.valuesBlock`, its values as text ([application_installation.go](https://github.com/kubermatic/kubermatic/blob/v2.29.0/sdk/apis/apps.kubermatic/v1/application_installation.go#L76-L77)), and its release's notes, `status.helmRelease.info.notes`, masked whole as an `App`'s are ([application_installation.go](https://github.com/kubermatic/kubermatic/blob/v2.29.0/sdk/apis/apps.kubermatic/v1/application_installation.go#L241-L242)), and an `ApplicationDefinition`'s `spec.defaultValues` and `spec.defaultValuesBlock` ([application_definition.go](https://github.com/kubermatic/kubermatic/blob/v2.29.0/sdk/apis/apps.kubermatic/v1/application_definition.go#L215-L221)); and the `chartValues` that Rancher gives the charts of a cluster it provisions, under a provisioning `Cluster`'s `spec.rkeConfig` ([rke.go](https://github.com/rancher/rancher/blob/v2.10.0/pkg/apis/provisioning.cattle.io/v1/rke.go#L73-L74)) and in an `RKEControlPlane`'s `spec` and its status's `appliedSpec` ([controlplane.go](https://github.com/rancher/rancher/blob/v2.10.0/pkg/apis/rke.cattle.io/v1/controlplane.go#L24-L40), [cluster.go](https://github.com/rancher/rancher/blob/v2.10.0/pkg/apis/rke.cattle.io/v1/cluster.go#L66-L68)).
  Each file that a Fleet `Bundle` carries in `spec.resources` and whose name's last part is `values.yaml`, `fleet.yaml` or `fleet.yml`, a chart's or a subchart's values or a `fleet.yaml`, which holds the bundle's options, `helm.values` among them, keeps its name and its content's size and loses its content; a Fleet `Content`, which holds a bundle's files gzipped for Fleet's agents, has its `content` masked whole, as its size.
  A field so named that holds no Helm values is masked too, such as the `values` that an Argo CD `ApplicationSet`'s generators pass to its template ([applicationset_types.go](https://github.com/argoproj/argo-cd/blob/v3.6.4/pkg/apis/application/v1alpha1/applicationset_types.go#L396-L397)), as a name cannot tell them apart; the person's own editor shows every object as stored.
  A controller found later to keep values elsewhere is a row of `KNOWN`, not a check of its own.
- A test plants one value in a Secret, its last-applied annotation and another of its annotations, in a release's values, notes and an object its manifest makes, in the `release` of a ConfigMap of Helm 2's, in a Flux, an Argo CD, a `HelmChart`, a `HelmChartConfig`, a Crossplane `Release` and a Fleet `BundleDeployment` object, in a Fleet `Bundle`'s `values.yaml`, in the `spec.values` of a custom resource of a group no table names, in the `data`, `stringData` and an annotation of the Secret that a Crossplane provider-kubernetes `Object` holds and of one deeper in an object of a controller no table names, and in a pod that refers to the Secret and carries wrangler's copy, written as wrangler writes it, and kapp's three, calls `contexts`, `list`, `get`, `describe`, `events`, `access` and `schema` on them, and finds the value, in clear, as base64, or as the text of wrangler's copy or of the release of Helm 2's, in no answer, no line of the audit log and no line of the log (`a_planted_secret_reaches_no_answer_audit_line_or_log_line`).

**A scan for credentials.**

- After the masking above, each read's answer ends as JSON, and the cap scans each of its strings, whatever field holds it, for credentials by their format, a list's items from the end it keeps and none past the first that does not fit, and masks each it finds as its size, `<N bytes>`, which the call's audit line counts in `masked` (`twigo_redact::mask_credentials`, `crates/twigo-core/src/agent/scan.rs`).
  It is a net under that masking, for formats whose false positives are rare: a PEM block, to its footer or to the text's end, and one in base64, to the end of its line, as a kubeconfig's certificate and key data and a webhook's `caBundle` hold it; a JWT, such as a ServiceAccount's token; an AWS access key id; GitHub's, GitLab's, Slack's, Google's, OpenAI's and Anthropic's tokens by their prefixes, and a Slack webhook's path, as gitleaks reads them ([gitleaks.toml](https://github.com/gitleaks/gitleaks/blob/v8.30.1/config/gitleaks.toml)); the value of an `Authorization`, `X-Api-Key` or `X-Auth-Token` header, as Headlamp's AI assistant masks it ([redactSecrets.ts](https://github.com/headlamp-k8s/plugins/blob/ai-assistant-0.5.0-alpha/ai-assistant/packages/ai-common/src/security/redactSecrets.ts#L86-L100)), in these shapes: its JSON string after its name, alone or first in a list as Go's `http.Header` marshals it, and the same escaped inside a JSON string; its string after its name in a Python dict's repr; after its name and a `:` or `=` on one line, inside its quotes or else to the line's end, as an HTTP header, logfmt or Go's `%v` of a header writes it; and the `value` beside its `name`, as a probe's `httpHeaders` hold it ([types.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/api/core/v1/types.go#L2810-L2816)), in any object of an answer and in JSON text that writes the `name` first; and a URL's `user:password` ([RFC 3986](https://www.rfc-editor.org/rfc/rfc3986#section-3.2.1)), to the last `@` before its authority ends at `/`, `?` or `#`, as Go's `net/url` takes it ([url.go](https://github.com/golang/go/blob/go1.25.5/src/net/url/url.go#L592-L593)), so that a password with an `@` is masked whole, and with no `"`, so that it ends with the JSON string it is in, while a password written raw keeps its braces and brackets: in text that is no JSON, such as `[http://a:b],[me@example.com]`, it runs on to a later `@`.
- It leaves out what false positives are common for: a value by its key's name, as Headlamp's `password: …`, which a scan of each text alone cannot see where an object keeps the key and the value apart, and which would mask names such as `passwordSecretRef`; OpenAI's `sk-` by its prefix alone, with which Kubernetes names can start; an AWS secret access key, which has no prefix; and a string by its entropy, as digests, uids and resource versions have.
  A map's keys are not scanned, a PEM block that a log prints over several lines keeps its body, as each line is a text of its own, and one in base64 wrapped over several lines keeps its lines after the first.
  A header's value reaches the agent in any other shape: a second value in a list, a pair in a list such as Node's `rawHeaders` or Python's `items()`, a probe's header written as YAML text or as JSON text whose `value` comes first, and JSON escaped twice.
- In a release build it took 0.46 ms on a list of 500 Secrets, 319,191 bytes of JSON, and 0.38 ms on 1,000 log lines, 275,968 bytes, the medians of 31 runs of a test made for the measurement and not kept, on an Apple M4 Max under a load average of 20 (2026-12-05).

**What an agent may still read.**

- A grant on a namespace trusts the agent with what the namespace's objects hold, but for what Twigo masks and the scan finds above.
  A value written into a ConfigMap or a container's `env`, or kept in a field of any other name by an object of a kind Twigo knows nothing of, reaches the agent as the object holds it, and so does a column that a custom resource's definition prints from any of its fields ([`jsonPath`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiextensions-apiserver/pkg/apis/apiextensions/v1/types.go#L246-L248)), in `list` and `describe`.
  Text that a controller writes in a status or a description can quote a value too: Helm writes a failed upgrade's error into the release's description ([upgrade.go](https://github.com/helm/helm/blob/v4.3.2/pkg/action/upgrade.go#L527-L535)), which a Rancher `App` copies into its `spec.info.description` (helm3.go above), where an agent reads it.
- A Secret written as text is no object Twigo masks: a manifest among the files a Fleet `Bundle` carries, each as text or gzipped in base64 ([loaddirectory.go](https://github.com/rancher/fleet/blob/v0.13.0/internal/bundlereader/loaddirectory.go#L194-L212)), a kustomize `secretGenerator`'s `literals` in a `kustomization.yaml` among them ([kvpairsources.go](https://github.com/kubernetes-sigs/kustomize/blob/api/v0.21.3/api/types/kvpairsources.go#L6-L11)), or a patch written as a string, such as each of a Flux `Kustomization`'s `spec.patches` ([kustomize_types.go](https://github.com/fluxcd/pkg/blob/apis/kustomize/v1.23.0/apis/kustomize/kustomize_types.go#L88-L97)).
- Two kinds of a Fleet bundle's files hold Helm values under a name Twigo does not mask: a values file that `helm.valuesFiles` names as `./x.yaml`, which stays among the files as `x.yaml`, as Fleet leaves out of them only the root `fleet.yaml` and each file whose path in the bundle's directory is a name `valuesFiles` gives as written ([resources.go](https://github.com/rancher/fleet/blob/v0.13.0/internal/bundlereader/resources.go#L99-L113), [loaddirectory.go](https://github.com/rancher/fleet/blob/v0.13.0/internal/bundlereader/loaddirectory.go#L288-L301)), and a subchart packed as `charts/<name>.tgz`, which Helm loads with its own `values.yaml` ([load.go](https://github.com/helm/helm/blob/v3.18.4/pkg/chart/loader/load.go#L174-L180)) and Fleet carries gzipped in base64, as any file that is no UTF-8.
- Helm values written as text: an Argo CD `ApplicationSet`'s `templatePatch`, a template of its applications as a string ([applicationset_types.go](https://github.com/argoproj/argo-cd/blob/v3.6.4/pkg/apis/application/v1alpha1/applicationset_types.go#L81)), which may write a source's `helm.valuesObject` in clear.
- The custom resource of an operator built on helm-operator-plugins, whose whole `spec` is its release's values ([values.go](https://github.com/operator-framework/helm-operator-plugins/blob/v0.8.0/pkg/reconciler/internal/values/values.go#L38-L40), [getSpecMap](https://github.com/operator-framework/helm-operator-plugins/blob/v0.8.0/pkg/reconciler/internal/values/values.go#L56-L70)): no shape tells such a resource apart from any other.
- Logs and events are what the cluster's workloads and controllers wrote, which Twigo passes as they are but for the scan above: logs only under a grant that reads them.

**Masking is no boundary.**

- An agent that has a shell and the person's kubeconfig runs kubectl itself, as the person, and reads every value their credential reads; what keeps it from them is its client's own deny rules or sandbox, not Twigo.
  The boundary is the grant, for what an agent reads through Twigo, and the person's RBAC, for anything their credential does.
- The hard limit is RBAC: grant a context whose credential is bound to `view`, which reads no Secret ([policy.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/plugin/pkg/auth/authorizer/rbac/bootstrappolicy/policy.go#L113-L132), unlike `edit`'s [read of Secrets](https://github.com/kubernetes/kubernetes/blob/v1.37.2/plugin/pkg/auth/authorizer/rbac/bootstrappolicy/policy.go#L163-L165)).
  `view` still reads what custom resources carry, as controllers add their kinds to it, Flux each of its own ([view.yaml](https://github.com/fluxcd/flux2/blob/v2.10.1/manifests/rbac/view.yaml#L1-L21)), so a `HelmRelease`'s `spec.values` with it, and the masking stays.

**Clients and grants.**

- Connect an Agent…, in the palette and on the agents page, asks which agent and a name for it, makes a client and shows that agent's snippet with Copy: the command to run once for Claude Code, Codex and Gemini CLI, and the JSON to merge into `~/Library/Application Support/Claude/claude_desktop_config.json` on macOS or `~/.config/Claude/claude_desktop_config.json` on Linux for the Claude desktop app, into `~/.cursor/mcp.json` for Cursor, into `~/.copilot/mcp-config.json` for VS Code with Copilot and the Copilot CLI, and into `~/.config/zed/settings.json` for Zed, each naming the binary by its absolute path (`twigo_mcp::snippets`).
  That path must still be there each time the agent starts, long after Twigo quit (`twigo_mcp::launch_binary`).
  In an AppImage, whose binary runs in the mount `$APPDIR` names, the snippets name the AppImage's own file, `$APPIMAGE` ([runtime.c](https://github.com/AppImage/type2-runtime/blob/fedfad51/src/runtime/runtime.c#L1833-L1835)).
  On macOS a Twigo run from under `/Volumes`, where `hdiutil` mounts a disk image unless told otherwise, or through App Translocation, a mount at `<temp dir>/AppTranslocation/<uuid>/d/<app>` ([SecTranslocate.h](https://github.com/apple-oss-distributions/Security/blob/Security-61901.120.67/OSX/libsecurity_translocate/lib/SecTranslocate.h#L82)) that macOS unmounts and removes again ([SecTranslocate.cpp](https://github.com/apple-oss-distributions/Security/blob/Security-61901.120.67/OSX/libsecurity_translocate/lib/SecTranslocate.cpp#L129-L135)), makes no client and answers `mcp.binary-moves`, which says to move Twigo to the Applications folder first.
  The snippets follow each agent's documentation and source as read on 2026-12-04, the Claude desktop app's file [as the MCP documentation names it](https://github.com/modelcontextprotocol/modelcontextprotocol/blob/e1effa02221f6406a7ae04940df16801c9e16351/docs/docs/2026-07-28/develop/connect-local-servers.mdx#L84-L86) on 2026-12-05; a test runs the launch command of Claude Code's against the development host, and no test runs an agent.
- A client is an id of 128 random bits, 32 hexadecimal digits, which its launch command carries and a grant is given to; the name the agent gives itself in the protocol decides nothing.
  Any program that runs as the person can present the id, so a grant holds against nothing that runs as them, which the dialog says.
- A grant is a client's on one context: the namespaces it reads, all or a list, and whether it reads the pods' logs; `describe` and `events` read under it as any read does, and the reviews of the person's own access pass under any grant (6.4).
  It names the cluster the context's clients reached as it was given, and holds only while they reach that cluster, so a context whose name moves to another cluster takes no grant with it (6.4).
  It has no expiry, and the context's mode does not cap it, as it only reads; the agents page shows when each was last used.
- The person gives a grant only in Twigo's window, by Grant… on the agents page or in an ask's menu: the grant sheet, `Let Claude Code read prod-eu?`, asks for every namespace or some, picked from the context's namespaces where a space of it is open and may list them and typed otherwise, and whether to read the pods' logs, and plans it; the dialog that confirms the plan says what the agent will read, and the plan runs as 6.4 says.
  Withdraw and Forget act at once (6.4).
- Clients and grants are kept in `grants.json`, which reads closed (4.8, [decision](decisions/kept-files.md)).
- The agents page, `twigo:///agents` (4.3), lists the clients newest first, each a card with its name, when it was made, Grant… and Forget, and a table of its grants: the context, the namespaces, whether it reads logs, when it was last used, whether it holds, or the context moved to another cluster or is gone, which the page reads from the kubeconfig without connecting, and Grant… and Withdraw.
  It reads them again each time the pages hear that the clients changed, which the core tells as the policy says that what it holds changed (`Policy::grant_changes`): a client made or forgotten, a grant given or withdrawn, or a grant's last use, noted once a minute at most (4.8), and as the catalog's contexts change, which can move a granted context to another cluster or back.
  Where the page is narrow the columns go, Last used first, then Logs, State and Namespaces, one set for every card, whose `Table` takes the same column template, so that their columns line up whatever their cells hold.

**A call never waits for the person.**

- A call on a context the client has no grant on, or one given on another cluster, is refused before any request is sent, `no grant for <context>; the person grants it in Twigo`, and the audit log notes it.
  The pages that follow the agents then hear an ask, once a minute at most for one client and context, which waits quietly (4.7): its Grant… opens the grant sheet, and the agent calls again once the grant is given.
  The core keeps the ask ten minutes, and a page that starts to follow the agents within them hears the asks still waiting, oldest first, each with the time the core heard it, from which the page keeps it ten minutes too.
  The core alone ends an ask, and every page puts it away as it hears so: a grant of its client on its context, the person's Not now on any page, the client forgotten, and a change of the catalog's contexts after which the client's grant on its context holds again, given on the cluster the context reaches now, each end it, and an ask that the client's grants answer by the time the core hears it, as the person granted it meanwhile, or of a client forgotten meanwhile, is never kept, so a page keeps what it is told.
  Only a context the catalog lists is asked for: a call on another answers `context.not-listed`, in words that say the context is not in the person's kubeconfig and send the agent to `contexts`.
- A call whose context's credential needs the person to sign in answers at once, `sign in to <context> in Twigo` (6.4), and an agent never meets the approval broker or a dialog.

**`open_in_twigo`.**

- It opens what its `view` names, an object, a kind's table with its namespaces, text, labels and health, the logs of a pod or a workload, or for `releases.helm.sh` one release, at a revision where asked, or the releases' table, in the context's space, which it opens where the person has none.
  A table's `text` is a substring, never a regex: the window's list view filters on its flush task, an async worker (3.5), so a text the window would read as a regex, `/…/` or `!/…/`, answers `mcp.invalid-argument` before anything opens, as `twigo_cache::view::TextFilter::is_regex` says without compiling it.
  The page that had the focus last opens it, else another page that follows the agents; it answers whether a Twigo window was open to show it, and where none follows the agents it changes nothing and opens no space.
  An agent opens while the person may be typing, so while the window has the focus (`document.hasFocus()`, not verified in WKWebView or WebKitGTK while the window is not key) the open moves nothing the person uses: its editor joins its space as a tab that is not active (`Editors.add`, 4.3), a space it opened joins the side bar's clusters without being selected, and what waits names the agent and what it opened, and a click goes there (4.7).
  While another app has the focus, the open goes there as the person's own would, its space selected and its editor active, and no editor takes the keys: they stay where the person left them, or on the page where the open took that away, and until the person presses a key or a pointer button in the window the editors registry gives no editor the focus, whatever asks for it, an approval ask or quick access that closes meanwhile and the panel's last tab that goes included (`Editors.holdKeys`, 4.3); in the app the window asks for the person's attention (`requestUserAttention`, `Informational`) and is neither brought forward nor made key.
  It is refused as the agent's own read would be where the grant does not cover each read the editor makes, so it shows the agent nothing it may not read, and it tells the page the kind and the fields of the editor, which the page writes as an address through the table of kinds ([decision](decisions/editor-addresses.md)).

**Drafts.**

- A page that follows the agents hears each draft as `diff` keeps it and as it ends, and those still kept as it starts, oldest first, after the asks; the window lists them among what waits (4.7), from which the person opens or dismisses one.
- `draft_open` opens any client's draft for the page that asks (6.5), in the space of its context, which it opens where the person has none, as an agent's `open_in_twigo` does.
  It answers the same each time it is asked, as an editor restored after a reload asks again, until the draft ends, and `draft.gone` after.
- `draft_dismiss` ends a draft at once, and one that has ended already is no error.
- A draft lives in Twigo's memory alone, with no timer, one for each client and object and at most 20 for each client, the oldest going past them.
  It ends when the plan that applies it is done, when the person dismisses it, when its client makes another of the same object, and when its client is forgotten, its grant on the context withdrawn, the context reaches another cluster or the kubeconfig no longer names it, and every page hears that it ended.

**Audit.**

- Each call leaves one `mcp` line in the audit log as it ends, before its answer goes, whatever ends it, a panic or the agent's cancel included, each request of the client's that the gate stopped a `request` line, and each client made or forgotten and each grant given or withdrawn a `grant` line (6.4).
  A `tools/call` that rmcp refuses before it calls the handler is a line too, `failed` with `mcp.invalid-argument`: one whose `_meta` lacks what its protocol version requires ([`validate_request_meta`](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/handler/server.rs#L120-L165)), which the connection's service wraps the handler to see (`Audited` in `crates/twigo-mcp/src/server.rs`), and one whose params fit no call, a `null` for its `arguments` included, which rmcp reads as a custom request and refuses before any service hears it ([`validate_peer_request`](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/service/server.rs#L74-L100)), so the connection's transport sees it (`Heard`, there too), and its line names the tool its params name, where they name one as a string.
  A `tools/call` whose params fit a call and that rmcp refuses before a session starts leaves no line, as rmcp answers it before any service hears it: one that comes before the session starts, with an `initialize` or with the first call rmcp takes, whose `_meta` lacks what 2026-07-28 requires ([missing metadata](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/service/server.rs#L647-L666)) or names a version Twigo does not serve ([unsupported version](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/service/server.rs#L693-L711)), so no call of a client that speaks only a newer revision leaves a line.
  A line that is no JSON-RPC message at all never reaches a service, so a `tools/call` of it leaves no line: rmcp ignores what is no JSON and answers well-formed JSON of no message's shape with `Invalid request` and no id ([`receive`](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.15.0/crates/rmcp/src/transport/async_rw.rs#L786-L799); a `tools/call` whose `id` is an array got that answer and no line, 2026-12-05).
  A call the server refuses before the core reads anything, of a tool it does not serve, over the rate limit, with arguments that fit no schema, or on a connection whose client is no id, leaves its line too, `failed` with its code, `mcp.invalid-argument` for an unknown tool, whose answer is still the protocol's `-32602`, and the context its arguments carry (`Agent::refused`).
- Each text an agent sent is cut to a bound in its lines, as 6.4 says: in an `mcp` line its tool, its context and the kinds, namespaces, names, verbs and subresources it names, and in a `request` line the namespace and the name of the target.
- The cluster's own audit log knows the agent's requests by their `User-Agent`, `twigo/<version> (mcp)` (6.4).
- The Agent activity panel that will show these lines is not built (4.1).

**The development host.**

- It serves MCP as the app does, at the place `twigo_mcp::endpoint` gives its own identifier, `io.twigo.devhost`, or at `TWIGO_DEVHOST_MCP`, and its snippets run `twigo-devhost mcp --client <id>`, the shim for that socket, so an agent connected in the browser mode reads through the host (2.1).

**v1.x: the MCP gateway for extension servers.**

- MCP servers contributed by extensions are re-exposed through Twigo's own endpoint, to every MCP client: external agents and, later, the ACP panel.
  Provider tokens stay in Rust.
- It covers remote (`url`) servers.
  Local stdio servers need tier-3 processes and arrive with them.
- Grants work per contributed server and per client: `none` (the default), `read` (tools annotated read-only), or `approve` (every call goes to the approval broker).
  The server's annotations are untrusted unless the user trusts the extension.
- Every call is audited like Twigo's own.
  The kube policy layer cannot see what such a server does with its provider's API, and the grant prompt says so.

**Later: the agent panel over ACP** (Agent Client Protocol, used by Zed and JetBrains).

- Twigo runs an agent the user already has (Claude Code, Codex, Gemini CLI) as a process, after consent.
  - It passes the agent its own MCP endpoint, which includes the gateway's tools.
  - Twigo shows the agent's permission requests in its own UI.
- **Honest limit.**
  Twigo's policy binds Twigo's tools.
  An agent's own shell tool runs as the user, and the agent's permission system governs it.
  Twigo's mitigations:
  - the agent's `KUBECONFIG` is the policy proxy's (6.4), so kubectl run by the agent obeys the context's mode;
  - the agent can still read `~/.kube/config` or pass `--kubeconfig`.
    The panel says so: this is a mitigation, not a boundary.
- **Untrusted content.**
  Once an agent session has read untrusted content, every write, exec-class request, `secret-read` and gateway call of it through the policy proxy needs a fresh approval for that call, in any mode (after Meta's "Rule of Two", 6.4).
- Twigo has no LLM client and stores no model keys (D5).

### 6.7 Webview and supply chain

- **CSP.**
  Strict, no remote URLs.
  `base-uri`, `form-action` and `frame-ancestors` are `'none'`: the page sets no base, submits no form and is framed by nobody.
  Tauri 2.12.7 sends the policy as a `Content-Security-Policy` header of the `tauri://` protocol's HTML responses (`protocol/tauri.rs`), never as a `<meta>` tag, which would ignore `frame-ancestors`.
  A development build loads its page from Vite's dev server (`devUrl`), which Tauri proxies only on mobile (`PROXY_DEV_SERVER`), so that page runs under no policy and the config has no `devCsp`.
  `worker-src` is not set, so Monaco's and monaco-yaml's workers load under its fallback to `script-src 'self'` ([CSP3](https://www.w3.org/TR/CSP3/#directive-worker-src)): each is a Vite `?worker` file served from the app, and `blob:` would widen what can run for nothing that needs it.
- **Rendering.**
  Cluster data is rendered as text, never as HTML, so an annotation cannot inject markup.
  ESLint fails on the sinks that write HTML from a string: `innerHTML`, `outerHTML`, `insertAdjacentHTML`, `setHTMLUnsafe`, `document.write`, `srcdoc`, `createContextualFragment` and `dangerouslySetInnerHTML`; only test files may set `innerHTML`.
  An XSS in the webview would reach every cluster.
- **Tauri.**
  Capabilities are scoped per window label, and commands are allowlisted through `AppManifest::commands`.
  The isolation pattern stays off: its hook would repeat checks that Rust makes at the boundary, page scripts can call commands without required arguments past it, and its frame's scheme changes with every build, so the app would have to add it to `frame-src` at startup ([isolation spike](spikes/tauri-isolation.md)).
- **Navigation.**
  The window's navigation handler refuses every URL but the bundle's origin, `tauri://localhost` (`http://tauri.localhost` on Windows), and in a development build the dev server's, and logs the scheme and host of each refusal.
  Links open outside through `url_open`, so nothing in the app navigates the page.
  Tier-2 frames' `twigo-ext:` joins the handler when it joins the CSP's `frame-src`, since the handler sees every frame's navigation.
- **The development transport.**
  `apps/desktop/src/main.tsx` imports the socket backend only under `import.meta.env.DEV` and `import.meta.env.MODE === "browser"`, which Vite replaces with constants, so a release bundle holds no socket backend, no `token.` protocol and no `virtual:twigo-host`, as `release.test.ts` holds.
  A release page that is not inside Tauri shows the start-up failure and no workbench, and a page in the browser mode whose URL has no token, or one that is not 64 hex characters, says so and how to get the URL.
- **Monaco's sanitizer.**
  monaco-editor 0.58.0 carries its own DOMPurify, which `apps/desktop/vite.config.ts` replaces with the npm package in the build and in the dev server's pre-bundle, so the package's updates and advisories reach it.
- **Secrets in the webview.**
  Tokens, certificates and Secret values never reach it, except for a Secret value the user explicitly reveals.
- **Tier-2 frames.**
  - They get an opaque origin and cannot read Tauri's per-run invoke key.
    The key is all that keeps them out: WebKit gives them the page's message handler, and Tauri cannot tell their requests from the window's on Linux, nor from the app's on either platform.
  - The M0 spike showed on WebKitGTK and macOS that such a frame invokes nothing, and CI repeats the probe on every Tauri and wry update and weekly ([isolation spike](spikes/tauri-isolation.md)).
  - No frame gets `allow-same-origin`, and the host relays only data, from messages whose `event.source` is that extension's frame.
  - The page's CSP has no `frame-src` yet: tier-2 frames need `twigo-ext:` there, and Windows serves custom schemes as `http://<scheme>.localhost` (`https://` with `useHttpsScheme`) and needs that form.
- **Releases.**
  - Signed updater artifacts (minisign, new key).
  - macOS notarization; Linux AppImage, deb and rpm.
    Flatpak is excluded, since exec plugins are host binaries.
  - WebKitGTK 2.50 is the oldest supported: the deb requires it, and an older one is a warning in the log.
- **Rendering on Linux** ([decision](decisions/linux-rendering.md)).
  - With NVIDIA's own driver WebKitGTK can show a blank window or die as it starts, and variables it reads once avoid that: `main()` sets the one that `webkit2gtk-nvidia-quirk` says the machine needs, while the process has one thread and only where the person set none.
  - `twigo --safe-rendering` renders without the GPU for one run, whatever the machine and the environment say.
  - `cargo deny`, `pnpm audit`, an SBOM per release.

## 7. Scope and risks

### 7.1 MVP: first public beta, macOS + Linux

| Area          | In the MVP                                                                                                                                                                                                                                                                                                   |
| ------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Catalog       | Kubeconfig source (several files, live reload), kubeconfig metadata, one-context spaces, per-context settings and policy                                                                                                                                                                                     |
| Auth          | Login-shell environment, the credential runner with interactive sign-in, kubeconfig trust, OIDC, certificates, proxies                                                                                                                                                                                       |
| Resources     | Every built-in kind from Lens's list plus CRDs from discovery. Table watches, namespace scope (multi-select), label and text filters, wide columns                                                                                                                                                           |
| Editors       | Overview (core kinds plus generic), YAML with OpenAPI schemas, dry-run diff and SSA apply with conflicts, Events, Related (owners and children), Compare with…, new manifest                                                                                                                                 |
| Actions       | Delete, scale, rollout restart, rollback to a revision, cordon, uncordon, drain, CronJob trigger, Job suspend                                                                                                                                                                                                |
| Sessions      | Pod logs, exec and attach, the policy proxy for child processes, the port-forward manager (pod, Service and workload targets, whose pod is taken again when it leaves, port-forward tabs and a row of the side bar with their count, persisted per space), integrated terminal pinned to the space's context |
| Workbench     | Parts, spaces, quick access with every prefix, command/menu/context-key/keybinding services over a registry of context keys, `settings.json` with layers and policy and `keybindings.json`, edited as files with a schema, notifications, light and dark themes                                              |
| Metrics, Helm | metrics-server CPU and memory in tables and the node/pod overview; Helm releases **read-only** (list, values, manifest, history, notes), decoded natively from release Secrets; values and Secret objects in manifests are secret-grade (3.6)                                                                |
| AI            | The MCP server (6.6): read-only tools under the person's grants, masking and audit, and drafts of a change that an agent makes and the person applies (D15)                                                                                                                                                  |
| Release       | Auto-update, signing, notarization, the performance budgets checked in CI                                                                                                                                                                                                                                    |

### 7.2 Later (rough order)

1. **Windows** (D2): WebView2, Authenticode signing, the registry environment, `CREATE_NO_WINDOW` for exec plugins, and the tier-2 frame probe of `bench/ipc` on WebView2.
2. **More resources and sessions:**
   - multi-context spaces with merged tables;
   - Helm upgrade, rollback, uninstall and install through the `helm` CLI and the policy proxy.
3. **The agent panel over ACP.**
4. **Deeper views:**
   - Prometheus charts with auto-detection;
   - RBAC "who can" and effective permissions;
   - a resource graph;
   - Gateway API views;
   - a shell on a node.
5. **Editors for the settings files:** a settings UI over the layers of 4.8, and a keybindings editor that shows conflicts and the source of every binding; until then a person edits `settings.json` and `keybindings.json` as text.
6. **Windows and access:** detached editor windows; hosts-file aliases for port-forwards (needs a privileged helper); Cluster Inventory `ClusterProfile`; MDM policy; accessibility audit.
7. **Extensions** (D3, D4), last by D14:
   - tiers 0 and 1, the WIT API at `0.x` (unstable; release builds load allowlisted IDs only), cluster providers and the fixture extension; private at first, with a Cluster API provider as the first consumer and no public registry yet;
   - the public extension API: the WIT freezes at `1.0`, plus the registry, tier 2 frames, tier 3 processes (including actions) and the k9s `plugins.yaml` importer;
   - built-in extensions: Flux, Argo CD, cert-manager, and NATS (D1);
   - the MCP gateway for remote servers that extensions contribute.

### 7.3 Key risks

| Risk                                                                                                                            | Impact                                                                                          | Mitigation                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| ------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| The api connection carries every request and log of a cluster, and watch connections its watches                                | A dead or slow connection stalls what it carries; streams wait once a server's limit is reached | Keep-alive pings; every connection is retired on wake and on a network change that moves its route, and a watch connection alone when its probe fails over HTTP/2, or every one when it fails over HTTP/1.1; one stream counter per context, below every actor, keeps logs, proxied streams and requests within 76 streams of the api connection and watches within 1,000 and what 24 watch connections take, and shows `queued`; the hub reads every stream at once (3.2, [HTTP/2 spike](spikes/http2.md)). |
| Table watch edge cases: columns only in the first event, conversion fallbacks, aggregated APIs without Table, frozen date cells | Wrong or missing columns                                                                        | Decoder conformance tests against kind 1.33 to 1.37 plus aggregated API fixtures; fall back to metadata columns.                                                                                                                                                                                                                                                                                                                                                                                             |
| WebKit and WebKitGTK performance (virtualized tables, Monaco, WebGL context loss)                                               | Linux feels slower than macOS                                                                   | The budgets run on macOS for now; the release work brings them to Linux and CI. DOM fallback for xterm; Monaco loads lazily.                                                                                                                                                                                                                                                                                                                                                                                 |
| Component-model maturity (WASI 0.3 async is new; jco output is large; TinyGo limits)                                            | Extension authoring friction                                                                    | The host drives async through imports; the Rust SDK comes first; TS SDK after the API freeze; the Cluster API provider proves the model before it opens.                                                                                                                                                                                                                                                                                                                                                     |
| Exec auth diversity: device code, browser, Teleport, Pinniped, SSO chains                                                       | "Can't connect" in the first minute                                                             | A test matrix with EKS, GKE, AKS, kubelogin (all modes) and oidc-login; interactive classification; a line over the view (6.2).                                                                                                                                                                                                                                                                                                                                                                              |
| Sandboxed-frame IPC isolation on Linux                                                                                          | A malicious tier-2 frame invokes commands                                                       | The M0 spike showed that a sandboxed frame invokes nothing on WebKitGTK and macOS, and CI repeats it on every Tauri and wry update ([isolation spike](spikes/tauri-isolation.md)); frames never get `allow-same-origin`, and the relay passes only data.                                                                                                                                                                                                                                                     |
| Prompt injection through cluster text; approval fatigue                                                                         | An agent causes a write                                                                         | An agent only reads through Twigo, under the person's grants, and a change it wants is a draft the person applies with its diff (D15); the tools say that cluster text is data; audit.                                                                                                                                                                                                                                                                                                                       |
| Scope: chasing Lens's list feature by feature                                                                                   | A late, shallow MVP                                                                             | The MVP list above is the contract. Everything else waits for v1.x.                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| Extension API churn after third parties adopt it                                                                                | Broken extensions (the Lens history)                                                            | `0.x` stays private until 1.0; versioned WIT with every old binding kept; the fixture extension in CI.                                                                                                                                                                                                                                                                                                                                                                                                       |
| Corporate networks: proxies, `NO_PROXY`, SOCKS bastions                                                                         | Works at home, fails at work                                                                    | No local proxy in the UI path; our connector picks proxies as kubectl does, `NO_PROXY` included (6.3); live tests through an HTTP CONNECT and a SOCKS5 proxy.                                                                                                                                                                                                                                                                                                                                                |
| Measuring memory wrongly on macOS                                                                                               | False confidence                                                                                | The bench counts the WebKit processes and judges their resident size, since their footprint misleads (3.8).                                                                                                                                                                                                                                                                                                                                                                                                  |

### 7.4 Milestones

- **M0, foundation.**
  - Repository, crates and packages; IPC codegen and the mock backend; the design system ported.
  - The workbench skeleton: parts, spaces, the command, keybinding and context-key services, quick access.
  - The kwok bench.
  - Spikes: HTTP/2 connector, Table decoder, tier-2 isolation on WebKitGTK, the Tauri isolation pattern's cost.
- **M1, read path.**
  Catalog, environment, credentials, discovery, the watch hub with every upstream kind, resource tables, resource editors (read), logs.
  Budgets green at 5k pods.
- **M2, write path and sessions.**
  Modes and the gate below every client; the command bus, with friction checked in Rust, Reveal, undo and the audit log; delete of one or several objects, scale, rollout restart, cordon and uncordon, drain, CronJob trigger, and suspend and resume of Jobs and CronJobs.
  The YAML editor with OpenAPI schemas, a dry-run diff, server-side apply and its conflicts, and new manifests; exec and attach; the policy proxy and its approval broker; the integrated terminal; the port-forward manager; metrics in pod and node lists and their Overviews; Helm releases read from their Secrets.
  Passes after the steps: readability, security (protection that only a confirmed command lowers, contexts nobody marked that ask), transport (compressed and streaming lists, a connection no stalled stream can freeze), a picker of several namespaces, and panics and diagnostics.
  Its last step is the budgets at 5k pods (3.8).
- **M3, MVP beta.**
  The MCP server and an agent's drafts (6.6); rollback to a revision; a registry of context keys, then `settings.json` and `keybindings.json` as files with a schema, without a settings UI or a keybindings editor (7.2); auto-update, signing and notarization; documentation.
  Passes before it: the person's protection in a file that reads closed; liveness and bounds, CI and the workspace, the test kit, versioned webview state and `twigo://` addresses, crate boundaries, the bus and the policy, origins, streams, the read path and the development transport.

## Appendix: references

Facts were checked on 2026-10-31 against sources or docs.
Versions: kube 5.0.0 and k8s-openapi 0.29 (rechecked on 2026-11-07), Tauri 2.12.5, wasmtime 50, Kubernetes 1.37.

- kube-rs:
  - https://github.com/kube-rs/kube/tree/5.0.0 (HTTP/1.1 only: `kube-client/Cargo.toml`; exec auth: `kube-client/src/client/auth/mod.rs`; WebSocket protocols: `kube-client/src/client/upgrade.rs`)
  - https://docs.rs/kube/5.0.0/kube/runtime/watcher/struct.Config.html
- Kubernetes:
  - Table fetches: https://kubernetes.io/docs/reference/using-api/api-concepts/#table-fetches
  - Server-side apply: https://kubernetes.io/docs/reference/using-api/server-side-apply/
  - Feature gates (WatchList, WebSocket gates): https://kubernetes.io/docs/reference/command-line-tools-reference/feature-gates/
  - Kubeconfig exec risk: https://kubernetes.io/docs/concepts/configuration/organize-cluster-access-kubeconfig/
  - `kubectl diff`: https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/kubectl/pkg/cmd/diff/diff.go
- Tauri:
  - Events vs channels: https://v2.tauri.app/develop/calling-frontend/
  - Capabilities: https://v2.tauri.app/security/capabilities/
  - Isolation pattern: https://v2.tauri.app/concept/inter-process-communication/isolation/
- VS Code:
  - Source: https://github.com/microsoft/vscode/tree/1.144.0/src/vs (`platform/commands`, `platform/actions`, `platform/contextkey`, `platform/keybinding`, `platform/quickinput`, `workbench/services/editor/common/editorResolverService.ts`, `platform/shell/node/shellEnv.ts`)
  - Extension runtime security: https://code.visualstudio.com/docs/configure/extensions/extension-runtime-security
- Zed: https://zed.dev/docs/extensions/capabilities, https://github.com/zed-industries/zed/tree/v1.26.2/crates/extension_api/wit
- Lens:
  - Licensing and login: https://docs.lenshq.io/faq/subscription-and-licensing/
  - Login wall: https://github.com/lensapp/lens/issues/5444
  - Exec plugin PATH: https://github.com/lensapp/lens/issues/7956
  - Extensions in 2026.10: https://docs.lenshq.io/release-notes/lens-k8s-ide/lens-2026-10-51501/
- Freelens: https://github.com/freelensapp/freelens/tree/v2.0.0 (release notes; `kube-object.store.ts`, `cluster-frame-handler.ts`, `compute-unix-shell-environment.injectable.ts`)
- Headlamp:
  - https://github.com/kubernetes-sigs/headlamp/tree/v0.46.0 (`docs/development/architecture.md`, `app/electron/runCmd.ts`)
  - Exec plugins at first launch: https://github.com/kubernetes-sigs/headlamp/issues/7879
- k9s: https://github.com/derailed/k9s/tree/v0.51.0 (`internal/watch/factory.go`, `internal/config/plugin.go`, `internal/view/env.go`)
- JET Pilot: https://github.com/unxsist/jet-pilot/tree/v2.2.3 (`src-tauri/src/watch/`, `src-tauri/src/auth/`, `src-tauri/src/env_import.rs`, `src-tauri/src/port_forward/`)
- Aptakube: https://github.com/aptakube/aptakube/issues/499, /575, /384; context extension: https://aptakube.com/docs/context-extension
- srelens (macOS memory measurement): https://github.com/srelens/srelens/blob/2194e83ec53e/docs/PERFORMANCE.md
- MCP security: https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http, https://simonwillison.net/2025/Jun/16/the-lethal-trifecta/, https://ai.meta.com/blog/practical-ai-agent-security/
- Kubernetes MCP server (a reference for its toolsets and read-only mode): https://github.com/containers/kubernetes-mcp-server/blob/v0.1.1/docs/configuration.md
