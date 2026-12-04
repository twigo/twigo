# A window's page owns what it asked for

Decided 2026-12-02 (ARCHITECTURE 2.1 "Multiple windows", 5.1, 6.4).

## Decision

- A page of a webview window is a `Window` of the core: a reload ends it and the next page is a new one, as closing the window ends it.
- A page owns what it asked for: its items, lists, open objects and releases, logs sessions, shells and terminals, in one table with one id counter for every kind; its plans and previews; and its followers, one slot per kind, each holding what removes the follower as it drops.
  A follow takes its turn from the page before it awaits anything, or, for a registry's follower, as it enters the registry under the registry's lock, and the page keeps the follower of the later turn, so two follows of a kind that interleave leave the later one followed.
- Every follower of a watched value is the page's: a `Core::follow_*` that takes the page and a sink, answers the value now, and keeps its follower in the page's slot of its kind.
  The shell keeps nothing per window; a watch binds its channel to a sink, and the keyboard layout's watch, which starts on the main thread, is handed to `Core::new`.
- Its end is one function, which takes everything out under the page's lock and drops it outside: its items end, its runs stop and its followers go; then its asks are denied and its offers withdrawn, with nothing sent to the page that went.
- What outlives a call names its page by a `WindowId` that no other page has, never by the window's label: the broker's asks, the offers and their direct contexts, and the proxy's tokens.
  An ask, an offer or a `keep` that comes after the page ended is denied, not made or refused, never shown in the window's next page.
- Only a transport makes a `Window`, through the `Windows` that `Core::new` returns beside the core: the shell opens a page as one starts to load, ends it when the window is destroyed, and tells it which windows have the focus; the development host opens one per connection, focused while the connection lasts, and ends it as the connection closes.
  Tests get one from `TestCore`, the bus's tests from their `Kit`, and the crate's unit tests of a registry, which have no core, from `Pages::default().page()`.
- A command lands only in the page that sent it: a page asks for its `PageId` before any other command and names it in the `twigo-page` header of each, and a page-bound command takes the page the shell resolves from it, the window's current page while the ids match, else `window.gone`.
  Only `page_id`, which tells a page its own id, resolves a page from the label alone.
- A command runs once per send: every command but `page_id` names, beside its page, its number in the document that sent it, from 1, in the `twigo-send` header, and the shell's invoke handler receives each number of a page once before the command's handler runs, else `command.repeated`.
  The record of what a page sent outlives the page, for the last pages that ended, and holds the numbers that arrived above the lowest one missing, 1,024 at most; no timer decides.
- Only a `Window` plans, runs or cancels a plan, and only a page's terminal gets a policy-proxy process ([decision](command-bus.md)): `Core::clients`, which would hand the UI's clients to a caller with no page, and `Core::proxy_process` are private to the crate, and the integration tests reach them through `Core::hub` and `Core::proxy_process_for_tests`.
- A new kind of item is a variant of the page's table, and a new follower a slot of the page; never a registry keyed by a label.

## Why

Nine registries of the core kept a window's state by its label, the lists', objects', releases', logs' and shells', the bus's, the asks', the offers' and the forwards', with two copies of a generation and a ticket that told one page of the window from the next, and the end of a window named each of them.
A label outlives its page, so whatever kept it reached the next page of the window: a terminal's ask after a reload showed in the new page, and the asks' and offers' withdrawals went to a follower whose page had gone.
A plan ran for any string that named its window, so nothing in the types said that a person's page made it.
With the page as a value the core cannot reach another page's state and its end cannot miss a registry, and a new kind of item is a line of the page's table and its methods, where it was a field, its construction, a line of the window's end, its methods and its name.
The shell still kept six followers of watched values in maps by label, and resolved each command's page from the label, so a command sent before a reload landed in the next page and kept there what it opened.
A new watched value touched ten places, among them the shell's map, its initialiser and the window's end; the core's `follow_*` and its slot of the page, a variant of `Follows`, take those three, so it touches nine.
Tauri 2.12.7 sends a command again over `postMessage` when its `fetch` fails, and a reload fails every one in flight, so a command the core had received ran again: a check build minted lists twice in the old page, and a `state_set`, a `forward_start` or a shell's input in flight would reach the core twice the same way.
The script cannot tell a reload from a blocked protocol ([tauri#14154](https://github.com/tauri-apps/tauri/issues/14154)), so the guarantee is the IPC's own, made where every command passes.

## Where it is implemented

- `crates/twigo-core/src/windows.rs`: `Windows`, `Window`, `WindowId`, the table of items and the followers' slots.
- The bus's plans in `crates/twigo-core/src/bus.rs`, the asks in `approvals.rs`, the offers in `terminal/offers.rs`, the forwards' followers in `forward.rs`, and the proxy's tokens in `proxy/tokens.rs`.
- The followers of watched values in `crates/twigo-core/src/follow.rs`, `auth.rs` and `shell_environment.rs`.
- The record of what each page sent in `crates/twigo-core/src/windows/sent.rs`, behind `Windows::receive`.
- The shell's page load and window events in `apps/desktop/src-tauri/src/main.rs`, and its invoke handler, with `once` and the page a header names, in `apps/desktop/src-tauri/src/ipc.rs`; the page's and the number's headers, whose names `twigo-ipc` renders into `generated.ts`, in `packages/protocol/src/tauri.ts`.
