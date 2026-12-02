---
paths:
  - "crates/twigo-core/**"
  - "apps/desktop/src-tauri/**"
---

# Windows and pages

- A page owns what it asked for: a new kind of item is a variant of the page's table in `crates/twigo-core/src/windows.rs`, and a new follower a slot of the page; never a registry keyed by a window's label ([decision](../../docs/decisions/windows.md)).
- What outlives a call names its page by `WindowId`, and refuses or denies once the page has ended.
- Only the shell mints a `Window`, through the `Windows` that `Core::new` returns; a test takes one from `TestCore`.
