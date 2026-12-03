---
paths:
  - "crates/twigo-keyboard/**"
  - ".github/workflows/rust.yml"
---

# Checks and gotchas: twigo-keyboard

## Commands

- The recorded keyboard layouts, which the mock, the keybinding tests and the development host's `--layout` read: `cargo run -p twigo-keyboard --example record` on a Mac reads installed layouts without selecting them and rewrites `crates/twigo-keyboard/layouts`.
- twigo-keyboard on Windows: after `rustup target add x86_64-pc-windows-msvc`, `cargo clippy -p twigo-keyboard --target x86_64-pc-windows-msvc --all-targets -- -D warnings` checks the code; CI's `windows` job runs `cargo check` for every default member and may fail (D2), and `.github/windows-check.sh x86_64-pc-windows-msvc` prints its table.

## Gotchas

- `windows` and `windows-core` move together and by hand: `#[implement]` expands to `::windows_core` paths, so twigo-keyboard names that crate directly, at the version `windows` uses.
  CI's Windows check may fail, so its green says nothing about them and Dependabot ignores both; check a bump with the Windows `cargo clippy` command above.
- `crates/twigo-keyboard/layouts/*.json` are recorded by `cargo run -p twigo-keyboard --example record`: never reformat or edit them by hand.
  `UCKeyTranslate` takes the keyboard type (`LMGetKbdType`), so a Mac with another keyboard may record other characters; the committed ones come from an ANSI keyboard, type 91 (2026-10-31).
- The live X11 test changes the X server's keymap and group, so it runs only where `TWIGO_TEST_X11_DISPLAY` equals `DISPLAY`, as under `xvfb-run`.
- The live Wayland test changes sway's keyboard, so it runs only where `TWIGO_TEST_WAYLAND_DISPLAY` equals `WAYLAND_DISPLAY`, as under `crates/twigo-keyboard/linux/wayland.sh`.
  Headless sway has no input devices, so the test gives its seat a virtual keyboard of its own and sets the keymap and the group through it: sway 1.11, unlike 1.9, applies no input config to a virtual keyboard, `swaymsg input … xkb_layout` included (`sway/input/keyboard.c`, `sway_keyboard_configure`), and Ubuntu 26.04, which `ubuntu-latest` became on 2026-11-04, ships 1.11.
- TIS must run on the main thread, so `crates/twigo-keyboard/tests/layouts.rs` runs without the test harness.
