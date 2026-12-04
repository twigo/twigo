---
paths:
  - "crates/twigo-core/**"
  - "crates/twigo-commands/**"
  - "apps/desktop/src-tauri/**"
  - "apps/devhost/**"
---

# Windows and pages

- A page owns what it asked for: a new kind of item is a variant of the page's table in `crates/twigo-core/src/windows.rs`, and a new follower a slot of the page; never a registry keyed by a window's label ([decision](../../docs/decisions/windows.md)).
- A follower of a watched value is a `Core::follow_*` that takes the page and a sink and keeps its follower in the page's slot of its kind; the shell's handler only binds its channel to the sink.
- A follow takes its turn, `window.id().turn()`, before it awaits anything, and a registry's follower takes it in `Followers::insert`, under the registry's lock; the `Unfollow` it hands the page carries it, and the later turn is the one the page keeps.
- A page-bound command's handler takes the page as `Arc<Window>`, which its transport resolves: the page its `twigo-page` header names in the app, the connection's in the development host; only `page_id` resolves a page from the label alone.
- A command of the app is a handler of the command table, which the shell's invoke handler reaches only through `once`, which receives each `twigo-send` number of a page once before the handler runs; only `page_id` names no number.
- What outlives a call names its page by `WindowId`, and refuses or denies once the page has ended.
- `Core::clients` and `Core::proxy_process` stay private to the crate, since the first gives the UI's clients and the second a terminal's kubeconfig to a caller with no page; an integration test takes clients from `Core::hub` and a process from `Core::proxy_process_for_tests`.
- Only a transport, the shell or the development host, mints a `Window`, through the `Windows` that `Core::new` returns; a test takes one from `TestCore`, and a unit test of the crate with no core from `Pages::default().page()`.
