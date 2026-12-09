# TODO

Findings that belong to no step yet.

- What the smoke passes over (`apps/desktop/smoke/app.ts`, `KNOWN_VIOLATIONS`), each entry to go with its fix:
  - `aria-input-field-name`: both sides of Monaco's diff editor have no name, though `DiffView` gives them theirs.
    Monaco 0.58.0 reads `originalAriaLabel` and `modifiedAriaLabel` only from the options that just changed, and sets the sides' options with neither as the editor is created and each time its options change or it switches between side by side and inline (`renderSideBySide`), so both names are blank ([`diffEditorEditors.ts`](https://github.com/microsoft/vscode/blob/c132f72ae9f5ff80093e7d722c36f03755865b20/src/vs/editor/browser/widget/diffEditor/components/diffEditorEditors.ts#L82-L100)).
    The entry goes once Monaco keeps them.
- Proxies (`twigo_kube::client::proxy`):
  - Go converts non-ASCII hosts and `NO_PROXY` entries to punycode before matching; Twigo compares them as written.
  - An http API server goes through an HTTP proxy's CONNECT tunnel, where Go sends the proxy the request in absolute form.
  - No test reaches a cluster through an https proxy, whose certificate would have to be in the OS trust store.
  - hyper-util 0.1.21's tunnel keeps no status but 407, so an HTTP proxy's 403 and 502 read alike.
- Exec, attach and port-forward open only WebSockets, which the API server authorizes as `get`, and from 1.35 as `create` too, while kubectl falls back to SPDY, which needs `create` alone: a role that grants `create` and no `get` opens no stream in Twigo that kubectl opens, and the disabled verb's reason and the refusal say so (ARCHITECTURE 6.3, [decision](docs/decisions/pod-stream-access.md)).
  An SPDY fallback in `twigo-sessions` waits for people who meet it; kube-rs has none.
- `twigo-netmon` on macOS is tested only for registering its listeners: no test provokes a wake or a network change there, while on Linux a private bus and a dummy link do.
- After a GOAWAY that came between requests, hyper-util 0.1.21 sends the requests it hands back unsent again by itself, dialling a connection for each, below the gate of `crates/twigo-kube/src/client/connections.rs`; its public API tells such a retry from a failed request in no way (`retry_canceled_requests`).
- `twigo_policy::write_whole`, which ends every whole write of a file Twigo keeps and of a kubeconfig, syncs the file before atomic-write-file 0.3.1's `commit` does and carries an `@todo`: the crate marks the file done before its own sync, so a sync that failed there would leave the temporary file, tokens included, beside the target; a rename that fails still leaves it, since 0.3.1 keeps the temporary file's name to itself, and so does the sync `commit` makes again after ours, if that one fails.
  It goes once a release carries [andreacorbellini/rust-atomic-write-file#18](https://github.com/andreacorbellini/rust-atomic-write-file/pull/18).
- Credentials (`twigo_kube::credentials`, ARCHITECTURE 6.2):
  - `aws eks get-token` and aws-iam-authenticator run unattended, but an AWS profile with `mfa_serial` or a `credential_process` can prompt; Twigo cannot tell from the exec entry.
  - On Linux, killing a plugin's process group on a timeout or a cancel may kill a browser `xdg-open` started inside it; not verified.
  - The oidc refresh follows no redirect of the issuer's discovery document or token endpoint, where Go's client follows up to ten.
  - The webview reads whether a plugin may ask the person to sign in when its status changes, not when the login shell's environment does, so an `AAD_LOGIN_METHOD` the shell gains later shows at the next run.
  - A quit while refreshed oidc tokens are written back may leave `<file>.lock` beside the kubeconfig, which makes kubectl refuse its own write-back until the file is removed.
  - kube's loader turns an empty `tokenFile`, `client-certificate` or `client-key` into the kubeconfig's directory, so such a context fails where client-go skips the empty path.
  - A CA file the kubeconfig names, the cluster's or the IdP's, is read again only when a kubeconfig changes: the watcher follows the kubeconfig files, not the files they name.
- The watch hub (`twigo_cache::hub`, ARCHITECTURE 3.2):
  - The access review that lets more than four namespaces share a cluster-wide upstream is kept with the context's clients, a no for 30 s, so a RoleBinding granted later counts for the lists opened after; those open keep their watch of each namespace.
  - A resumed watch reports `ready` on its `200`, before a `410 Gone` in its body turns it to `relisting`, so a view can flash ready for a moment.
  - When a watch reconnects with other column definitions, as a CRD's edited printer columns might bring (not verified that the API server sends them on a re-watch), the rows stored before keep their old cells, which the query view reads by the new columns until each row changes or a relist; the per-namespace upstreams of one list may disagree on columns meanwhile.
  - No deadline covers a list response's body: `fetch` in `crates/twigo-cache/src/upstream.rs`, as kube-client 5.2.0's `request_text` does, sends the request under the 70 s request timeout, which ends with the response's headers, then collects the body, so a connection that dies in the middle of a body is caught only by the HTTP/2 keep-alive ping, after 30 s without a read and 15 s without an answer (ARCHITECTURE 3.2).
- Metrics (`twigo_cache::metrics`, ARCHITECTURE 3.6):
  - A pod deleted and created again under one name, with the same values at the next scrape, shows no sample until its values change: the view drops a sample with its row's uid, and the poller tells only what changed, since the API carries no uid.
  - A view keeps its last samples while it reads none, as a hidden window does, so they show for as long as the first answer takes when the window comes back; nothing marks them as old.
  - An open pod's requests and limits come from its containers: a pod-level `spec.resources` is not read.
  - A context's follower that a list or an object holds while no watch does, or while the watch is replaced, keeps a CRD or APIService upstream that a `401` ended: following again asks only a follower that a failed credential stopped to fetch again, so a CRD installed since goes unseen until nothing holds the follower or the context's fingerprint changes (ARCHITECTURE 3.6).
  - A refusal the poller remembers survives the Metrics API being removed and installed again when the context's follower ended between that change and the next reader: the follower's channel is closed by then, and the value it held last equals the one it holds again.
  - `tests::twenty_five_plugins_that_never_answer_run_only_for_the_space_opened` in `twigo-core` failed once in three full runs of its library tests on 2026-11-13 and passed alone every time; nothing in it reads metrics.
- OpenAPI documents (`twigo_kube::openapi` and `twigo_apply::openapi`, ARCHITECTURE 3.6):
  - The cache keeps every hash a group/version has had for good, so a CRD that is edited often leaves a file for each edit in the cache directory: nothing evicts them yet.
  - The server converts a CRD that has `spec.preserveUnknownFields: true` as preserving unknown fields everywhere ([`NewTypeConverter`'s flag](https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apiextensions-apiserver/pkg/apiserver/customresource_handler.go#L695)); the merge shapes read every schema as if it were false, and not verified whether the document says otherwise.
  - The first load of a group/version leaves the process 4,576 to 7,808 KiB larger for good (ARCHITECTURE 3.6), against a core footprint budget of 70 MB that the bench's runs of 2026-11-26 read 51 to 59 MB of ([bench](docs/bench.md#why-the-targets-moved)); not measured with the editor open under the bench's churn.
- Open objects (`twigo_core::objects`, ARCHITECTURE 4.3):
  - The Related tab lists the objects that the core controllers own (`twigo_kinds::Kind::makes`); a custom resource's owned objects need an owner index across kinds.
- Overviews (`twigo_describe`, ARCHITECTURE 4.3):
  - A CronJob shows its last schedule and last success but not its next run, which needs its schedule read in its time zone.
  - A claim's Used By follows the whole objects of every pod in its namespace while its page is open on any view, as kubectl lists them; a projection watch (3.3) that keeps only their volumes would cost less (decision 8 of M1).
  - A node's Overview asks for `resource.k8s.io/v1` ResourceSlices, which Kubernetes 1.33 does not serve: there the need fails and retries while the page is open on any view, and the section stays out, as kubectl leaves it out.
  - A node's Pods section, which is folded until it is opened, draws its embedded list three rows high while it loads and as high as its rows once loaded, up to eight (`packages/kube/src/object/EmbeddedList.tsx`), so opening it grows the page below it.
    The growth was 152 px within 5 to 20 ms of the first paint (Chromium on the mock, 1280x760, 2026-11-14, rows of 26 px, the section open from the start); not measured since the section folds by default and the rows are 24 px.
- The object page (`packages/kube/src/object`, ARCHITECTURE 4.3, [decision](docs/decisions/object-page.md)):
  - A width that narrows at once paints one frame at the stage the old width decided in the header's lines, as the observer reports after layout and the redraw is at the next frame's start: 1 or 2 frames and a part outside its line by 3.47 px at most while the explorer's sash is dragged, 3 frames of a run and a part outside by up to 136 px where the details' width or the explorer's sash jumps (a per-frame probe of the parts' boxes, not in the repository, in Chrome 157.0.8103.80 on the mock at `c1711200`, 2026-11-19, [the runs](docs/decisions/parts-give-way-by-width.md)).
    The vitals, the containers and the full page report so too, and the parts that read with `useWidth` (the header's `ActionRow`, the views' `TabBar`, the filter row, embedded lists, the title bar, a list's actions) set state in the observer's callback, which renders in a task of React's scheduler after the frame that reported; neither was measured.
    Not fixed; a stage decided before layout was not looked for.
  - After each ↓ in a list with the details open the page under the strip is the row's cells until the object's first batch, 150 ms of dwell first (ARCHITECTURE 4.3): for 11 frames, 201 to 267 ms, at `c1711200`, with the header and the strip keeping their boxes, in six presses (Chrome on the mock, 2026-11-19), and for 10 or 11 frames, 200 to 267 ms, at `4f1450c5`, which has no strip (2026-11-18); both counts are from a per-frame probe of the parts' boxes that is not in the repository.
    Keeping the last object's page drawn until the next comes was not tried.
- Printed durations (`twigo_cache::printed`, `packages/kube/src/list/cells.tsx`, ARCHITECTURE 3.4, [decision](docs/decisions/printed-durations.md)):
  - A running Job's Duration counts from its start and stops at its completion ([`printJob`](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/printers/internalversion/printers.go#L1312-L1318)), which its text does not say, so it is drawn as printed and stands still while the Job runs; so do some rarer printed durations, a ResourcePoolStatusRequest's `Completed` and a DeviceTaintRule's `TimeAdded` ([L716](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/printers/internalversion/printers.go#L716), [L731](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/printers/internalversion/printers.go#L731)), and the alpha Eviction's Responder Status, Responder Expected Finish and Responder Heartbeat ([L806-L807](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/printers/internalversion/printers.go#L806-L807), [L810](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/printers/internalversion/printers.go#L810), printed at [L3709-L3729](https://github.com/kubernetes/kubernetes/blob/v1.37.2/pkg/printers/internalversion/printers.go#L3709-L3729): `Started (5m ago)`, `in 3m`, `5m ago`), which `table::PRINTED` leaves out.
  - An Overview's printer columns, the generic overview's (`twigo_describe`), carry no stamp, so a duration among them reads as the server printed it until the object changes.
- Lists (`packages/kube/src/list`, ARCHITECTURE 4.4):
  - A list opened with a health in its URI (`?h=error`) cannot go back to All: `ListStates.setHealth(uri, null)` (`packages/kube/src/listState.ts`) compares the choice with the list's own, still undefined, through optional chaining, takes them for the same and changes nothing.
  - An editor group narrower than its list's actions at their last stage, the scope chip folded to its glyph, lets the actions overlap the list's tab, since nothing gives way past that stage (`ListActions.tsx`); reported for a Deployments list scoped to several namespaces in a 320 px group, not measured on this tree.
- Tabs and views (`packages/workbench/src/styles.css`, `packages/ui/src/components/tab-bar.tsx`, ARCHITECTURE 4.9):
  - A row of views narrower than its shown tab cut to its 2em floor and More together lets More overflow the row (`TabBar`), and an editor group can be that narrow, as dockview 8.11.1 lets a group narrow to 100 px (`MINIMUM_DOCKVIEW_GROUP_PANEL_WIDTH`); the width where it starts was not measured on this tree.
  - Dockview's tab overflow list opens at the click ([tabsContainer.ts](https://github.com/mathuo/dockview/blob/v8.9.1/packages/dockview-core/src/dockview/components/titlebar/tabsContainer.ts#L532-L537)), so it lies 10 to 27 px under its button by where the button was clicked (measured on the mock on dockview 8.8.3, 2026-11-16; the links are at 8.9.1, and 8.11.1, the tree's, does the same, read from its installed bundle, which ships no sources); its button is a `div` that opens the list on `click` alone ([tabOverflowControl.ts](https://github.com/mathuo/dockview/blob/v8.9.1/packages/dockview-core/src/dockview/components/titlebar/tabOverflowControl.ts#L9-L17)), so no key reaches it; and dockview moves the list back into its area only past 10 px of overshoot ([dom.ts](https://github.com/mathuo/dockview/blob/v8.9.1/packages/dockview-core/src/dom.ts#L725-L737)), so it may pass its area's edge by up to 10 px.
- Menus (`packages/ui/src/components/dropdown-menu.tsx`):
  - A menu does not open on an accessibility press: Radix's `DropdownMenuTrigger` (`@radix-ui/react-dropdown-menu` 2.2.1) opens on the left button's `pointerdown` and on Enter, Space and ArrowDown, and has no `click` handler, while WebKit's accessibility press dispatches a `mousedown`, a `mouseup` and a `click`, with no `pointerdown` ([`press`](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/accessibility/AccessibilityObject.cpp#L1656), [`simulateClick`](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/dom/SimulatedClick.cpp#L161-L183)); read from the sources, not run with VoiceOver.
    A fix that also opens on `click` must not toggle twice on an engine that sends a pointer event and a click for one press; what WebView2's accessibility press sends is not verified.
- The visible window ([bench](docs/bench.md#the-visible-window)):
  - The cells that count a printed duration cost about one point of one core: the bench's Visible CPU read 9.18 % at the median of five runs of `db4b4724` with the churn of `aa7e9866` and 8.10 % of three runs of the same build with their ticking stopped, WebContent 4.78 % against 4.05 % (`bench/harness.sh`, kind 1.37 with 5,000 pods, 2026-11-17); the row is shown and not judged, and nothing cheaper was tried.
- Applying an edit (`twigo_core::actions::apply`, ARCHITECTURE 6.5):
  - A window reloaded during a recreate's wait stops it with the object gone and nothing created, which the audit log records but the page cannot show.
- Modes (`twigo_policy`, ARCHITECTURE 6.4):
  - The policy file is read once, as the app starts, so an admin's change takes a restart.
  - A type a person marks stays over the kubeconfig's, with no way back to it but marking the same type, which hides a later change of the kubeconfig's.
  - The accepted mockup also shows the type in the context picker and on the cluster's home; so far the title bar shows it, and so do the dialogs that confirm or ask on a context (`ContextBadge`, `packages/workbench/src/operations/ContextBadge.tsx`).
  - A CronJob's resume asks even when it missed no run while suspended: telling which needs its schedule read in its time zone, as its next run does.
- A countdown's toast behind three newer ones is hidden by sonner (`visibleToasts`) and takes no focus, so only ⌘Z cancels it until they go: keep a waiting countdown in front.
- The policy proxy and its broker (`twigo_core::proxy`, `twigo_core::approvals`, ARCHITECTURE 6.4):
  - No token is pre-approved yet: a process started by a confirmed command, as Helm's release actions will be (7.2), should get one for exactly what the person confirmed.
  - Agent sessions have neither the scope "this process" nor the Rule of Two (6.6) yet; both come with the agent panel over ACP (7.2).
  - The approval dialog's diff of a create shows a removed empty line 1 and an added empty last line, as `RequestDetail` (`packages/kube/src/approvals/RequestDetail.tsx`) diffs `""` against the dry run's YAML.
- The bench:
  - `no rows sorted by Restarts descending` stopped one driver run in about forty on 2026-11-07, in a build with the clock of ages off; not investigated.
  - One run read a webview footprint of 404 MB with 235 MiB resident; what it held is not known.
  - The first paint came one or three 50 ms steps of the batcher later than in the other runs: 359 to 363 ms against 268 to 313 ms in 5 of 25 runs on 2026-11-17, and 416 ms against 255 to 262 ms in 2 of 10 runs on 2026-11-26 (`bench/harness.sh`, kind 1.37 with 5,000 pods, an Apple M4 Max); its target of 1 s holds, and the cause was not looked for.
  - A hidden page still takes a terminal's output: with the window hidden and `kubectl get pods -A -w` printing about 11 KB a second in the terminal, the app and WebContent read far more CPU than hidden with the list alone ([bench](docs/bench.md#the-sessions)).
    Why the page keeps parsing the output and the core keeps reading it while hidden was not looked into; the bench's sessions rows are sampled with the watch stopped.
  - What the fifteen runs of 2026-12-09 on the fixture left open ([bench](docs/bench.md#results-on-the-fixture)):
    - The first run after `fixture apply` read the lowest first paint of its five at each size, 343, 969 and 2,404 ms against 480 to 544, 1,026 to 1,297 and 2,810 to 2,864 ms; why was not looked into.
    - First paint at 5,000 pods read 343 to 544 ms on the fixture and 255 to 262 ms, twice 416 ms, on the clusters `bench/pods.sh` scaled on 2026-11-26; the app's code and the cluster's shape both changed between them, and which moved the row was not measured.
    - One launch of fifteen took 3.8 s to have its window where the others took 0.9 to 1.0 s; what held it was not looked into.
    - kwok's controller reads every pod again every five to seven minutes, which adds the cluster's pods to a case's events and one streaming list to its cluster scope when it falls between the case's snapshots, as it did in 14 of 40 launches ([bench](docs/bench.md#the-limits-of-the-cases)); the report does not tell such a launch from the others, and whether kwok can be kept from it was not looked into.
    - The first `five` after the resize to 20,000 pods read 9,955 events more than the other four with no list more; what sent them is not known.
    - The bench app comes to the front at each launch, five times in a run at 20,000 or 50,000 pods, though it asks for no focus ([bench](docs/bench.md#the-window)); why is not known, and it interrupts whoever is at the Mac.
  - What the bench does not measure, each for its reason:
    - 200,000 pods: the control plane's container held 5.6 GiB at 20,000 pods and 11.1 GiB at 50,000, of the 15.6 GiB given to Docker (2026-12-09), which at that slope is about 39 GiB at 200,000; it is also past the 150,000 pods that SIG Scalability's thresholds give a cluster ([thresholds.md](https://github.com/kubernetes/community/blob/a049723a0d247dbb5cdc461d92bc929eb0380f01/sig-scalability/configs-and-limits/thresholds.md?plain=1#L62)).
    - A WAN: it needs a link shaper between the app and the API server, which the harness has none of; the replay of packet loss on the one HTTP/2 connection (ARCHITECTURE 3.8) waits for the same.
    - A Linux desktop: the sampler has no branch for WebKitGTK, whose processes are the app's children, and Xvfb in Docker says nothing about a desktop ([bench](docs/bench.md#what-is-left)).
    - A slower machine: every run so far is on an Apple M4 Max, and no other machine was at hand.
    - A 120 Hz display: every run so far was on a display whose frame the report read as 16 to 17 ms.
- The grid's row actions (`packages/ui/src/grid/DataGrid.tsx`):
  - Shift+Tab no longer stops on the menu button of a row without the cursor, which mounts once the focus is on that row.
  - WebView2 may fire `focusout` when the window deactivates, which would unmount a focused menu button of a row without the cursor; not verified, matters once Windows ships (D2).
  - The menu key and Shift+F10 on the focused grid open no row menu: the context-menu trigger wraps only the rows' container inside the grid (`ActionContextMenu` in `DataGrid.tsx`), and the key's `contextmenu` event is aimed at the focused element, the grid.
    Tab to the cursor row's ⋯ and Enter open it.
    A `contextmenu` event dispatched at the grid opened no menu and one dispatched at a row did, in headless Chrome on the mock (2026-11-12); the key itself was not pressed in any browser.
- The YAML editor (`packages/kube/src/edit`, ARCHITECTURE 4.3, 4.6):
  - monaco-yaml's worker runs in the app under its CSP, with no violation logged, and marks a line such as `apiVersion: v1:` (a debug build on kind 1.37, macOS 27.2, 2026-11-28).
    A line `: `, a mapping with an empty key, throws `TypeError: null is not an object (evaluating 'Object.keys(t)')` in the worker twice and shows no marker; the cause is not traced.
  - The alias in `apps/desktop/vite.config.ts` and the `createWebWorker` in `monaco.ts` carry `@todo`s for monaco-worker-manager to follow Monaco 0.56 and later; a newer monaco-yaml or monaco-worker-manager than 5.5.1 and 2.0.1 may make both go (not published on 2026-11-29, by `registry.npmjs.org`; 2.0.1 still imports `monaco-editor/esm/vs/editor/editor.worker.js`, which Monaco 0.58.0's `exports` still does not map).
  - `monaco.ts` imports `suggestController` from `monaco-editor/editor/contrib/suggest/browser/`, which Monaco 0.58.0's `features/suggest/register` leaves out, so that completion works; it carries an `@todo` for a release whose `register` imports it (the tree is on 0.58.0, the latest on 2026-11-29 by `registry.npmjs.org`, whose `register` imports only the inline completions, as 0.57.0's did, read from the installed package).
  - `pnpm-workspace.yaml` overrides Monaco's dompurify with 3.5.0 or later and carries an `@todo`: Monaco 0.58.0, the latest on 2026-12-04 by `registry.npmjs.org`, pins 3.4.17, which two advisories on `SAFE_FOR_TEMPLATES` cover (fixed in 3.4.18 and 3.5.0); whether Monaco sets that option was not checked.
    The override goes once a Monaco release depends on 3.5.0 or later.
  - `pnpm-workspace.yaml` patches monaco-editor 0.58.0 and carries an `@todo`: the patch drops the imports of every editor contribution from `esm/vs/internal/common/workers.js`, which the JSON, CSS, HTML and TypeScript modes load, and keeps its `import { editor }` (ARCHITECTURE 4.6).
    [microsoft/monaco-editor#5508](https://github.com/microsoft/monaco-editor/pull/5508) makes the same change upstream, for [#5507](https://github.com/microsoft/monaco-editor/issues/5507); it was open on 2026-12-08, and `src/internal/common/workers.ts` still imported `monaco-editor-core` at [`e9e91505`](https://github.com/microsoft/monaco-editor/blob/e9e9150579fa9c3681559eb8370e8df10d9f01b3/src/internal/common/workers.ts#L1).
    The patch goes once a release carries it.
  - After an apply the editor holds the applied text until the live object differs from the one the edit was based on or equals the preview's result (`WorkingCopies.applied`), and a Secret's is never held: an admission webhook or a controller that puts the change back before the watch delivers it, as something else than the result, leaves the held text until it is edited or its editor closed, and the order of the plan's end and the watch against kind was not measured.
  - Closing a dirty editor keeps its copy and Discard Changes asks nothing.
  - Compare with… offers the objects of the kind in the space and those opened lately, not another space's.
- The integrated terminal (`twigo_core::terminal`, ARCHITECTURE 4.6):
  - On Ubuntu the global zshrc runs `compinit` while `ZDOTDIR` is still Twigo's (`crates/twigo-env/src/terminal.rs`), so `.zcompdump` is written into the terminal's directory and goes with its tab: each terminal builds its completion dump anew; not measured how long that takes.
- The terminal (`packages/kube/src/xterm`, `packages/kube/src/terminal`, ARCHITECTURE 4.6):
  - `theme.ts` hands xterm the tokens in sRGB hex and carries an `@todo`: the WebGL addon's pattern glyphs, such as ░, throw on `oklch` (`drawPatternChar` in 0.20.0-beta.333); xterm.js had no issue for it on 2026-11-10.
  - xterm is on 6.1.0-beta.340, past the 6.1.0-beta.304 VS Code 1.145.2 locks, for [#6201](https://github.com/xtermjs/xterm.js/pull/6201) (a resize parsed again what the write queue had parsed), until a 6.1.0 release.
  - WebGL draws an emoji with a skin tone, or a flag, a cell per code point; xterm's `unicode-graphemes` addon was not tried.
- Port-forwards (`twigo_sessions::forward`, `twigo_core::forward`, ARCHITECTURE 4.6):
  - The HTTP request tester of 4.3 comes later: the `forward` tab has Open in browser and Copy address only.
  - A server that answers only after end of input gets no answer through a forward, as through kubectl on containerd: no half-close reaches the pod over `v4.channel.k8s.io`, and kubectl's SPDY tunnel loses the answer after 1 s on containerd 2.3.4 (kind 1.37, 2026-11-11, ARCHITECTURE 4.6).
    CRI-O was not read or run.
  - A forward's `failure` is the runtime's text as it comes, which on containerd names the sandbox's id and both loopback dials.
  - A Pod target whose upgrade answers `404` fails as gone, though a kubelet answers `404` around its restart (ARCHITECTURE 4.6); it looks again at its next connection.
  - A `500` or a timeout from one pod behind a Service makes the forward `Reconnecting`, though another pod may be ready.
  - The resume's second check, under the table's lock, has no test: nothing can hold a resume between its bind and that check.
    Its claim is one guard held to the end of the command, and `a_stop_waits_for_the_resume_of_its_forward_until_the_resume_has_answered` and `a_start_and_a_resume_wait_for_the_claim_of_their_port_once_the_target_is_read` fail without it.
  - On macOS a socket is made close-on-exec in a second call after `socket()` and `accept()`, so a child spawned between the two keeps a forward's listener or connection for as long as it runs, and the port stays listening after a stop.
    The listeners come from tokio's [`TcpSocket::new`](https://github.com/tokio-rs/tokio/blob/tokio-1.54.1/tokio/src/net/tcp/socket.rs#L163-L191), which calls socket2's [`Socket::new`](https://github.com/rust-lang/socket2/blob/v0.6.5/src/socket.rs#L116-L118) and so [`set_common_flags`](https://github.com/rust-lang/socket2/blob/v0.6.5/src/socket.rs#L773-L805), and the accepted connections from mio's [`accept`](https://github.com/tokio-rs/mio/blob/v1.2.4/src/sys/unix/tcp.rs#L110-L118) (tokio 1.54.1, socket2 0.6.5, mio 1.2.4).
    A terminal's shell is not such a child: `crates/twigo-sessions/src/terminal/spawn.rs` marks every descriptor above 2 close-on-exec in `pre_exec`.
    The children that can be are a credential plugin (`crates/twigo-kube/src/credentials/run.rs`; one the person signs in with is allowed 10 minutes, `source.rs`) and the login shell (`crates/twigo-env/src/lib.rs`).
    Starting those with only their stdio (`POSIX_SPAWN_CLOEXEC_DEFAULT`, or closing the descriptors above 2 in `pre_exec` as terminals do) would end it; not done.
  - A stop, a move or a shutdown followed at once by a bind of the same port can find it in use for a moment, since a child Twigo starts then holds a copy of the closed listeners until its program starts: a start or a resume answers `Busy` for that moment (ARCHITECTURE 4.6).
    It was seen on macOS 27.2 (2026-11-12) and not run on Linux, where a forked child holds its parent's descriptors until it execs as well.
    A probe process's children held the probe's closed listener for under 50 µs when they were started with `posix_spawn` and for up to about 1 ms when they were forked (macOS 27.2, 2026-11-12); Twigo's own children were not measured.
    std 1.99.1 uses `posix_spawnp` on Apple only for a command with no `pre_exec` closure and no `setsid`, and, when its environment was cleared or sets `PATH`, only for a program given by a path ([`posix_spawn`](https://github.com/rust-lang/rust/blob/1.99.1/library/std/src/sys/process/unix/unix.rs#L467-L474) and its [`setsid` branch](https://github.com/rust-lang/rust/blob/1.99.1/library/std/src/sys/process/unix/unix.rs#L756-L765)); any other command forks.
    Twigo's children fork: a terminal's shell and the login shell through `pre_exec`, and a credential plugin named without a path through its cleared environment; a plugin given by a path meets the conditions for `posix_spawnp`.
    So the figure that applies to Twigo is the fork's, about 1 ms, not 50 µs, except for a plugin given by a path.
  - Safari and Firefox were not measured against the session budget.
    Chrome 157.0.8103.39, headless, held five to six connections to a forwarded port (kind 1.37, 2026-11-11, ARCHITECTURE 4.6).
  - On Windows a forward binds its ports without `SO_REUSEADDR`, as mio does there, since the option lets a socket in use be bound over (`crates/twigo-sessions/src/forward/listen.rs`).
    Not verified on Windows: whether a port just closed binds again at once there, after connections it served.
- Tests that failed once in CI and passed on a rerun (2026-11-12, on a branch that touches neither):
  - `apply::a_status_write_during_a_preview_does_not_answer_stale` (`crates/twigo-core/tests/live/bus/apply.rs`) answered `Stale` on Kubernetes 1.33 and passed on 1.34 to 1.37 in the same run; the cause was not looked for.
- A test that failed once in a local run and passed on the next (2026-11-18, on a branch of the object page): `a sort by a column the width has dropped stays, and the Name header says so until the column is back` in `packages/kube/src/list/ResourceGrid.test.tsx` (`pnpm --filter @twigo/kube test`, vitest 5.1.0) read the rows one row apart from the order they had before the width fell; the next run passed 1,167 tests, and the cause was not looked for.
- Panics (`.claude/rules/panics.md`, ARCHITECTURE 2.1): the spawned tasks and threads whose panic only the log shows carry `uncontained:` in the reason of their `#[expect]`, `git grep 'uncontained:'` lists them, and each stays until a change gives it an end.
- Helm releases, not built in the step that reads them only (ARCHITECTURE 4.3, 4.4):
  - The live state of the objects a release created: the Overview's Objects section lists what the manifest holds, and nothing reads those objects in the cluster.
  - A link from an object's page to the release that created it.
  - A `helm ` prefix in quick access that takes a release's name.
  - Run in Terminal for a release's helm command, which Copy helm Command only copies.
  - Hiding Helm's storage Secrets (`sh.helm.release.v1.*`) in the Secrets list, where they show as any Secret does.
