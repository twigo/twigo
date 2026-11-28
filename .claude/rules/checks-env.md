---
paths:
  - "crates/twigo-env/**"
  - ".github/workflows/rust.yml"
---

# Checks and gotchas: twigo-env

- On Linux a script this process wrote is busy (`ETXTBSY`) while a child forked meanwhile holds its descriptor until `exec`, and a spawn with `pre_exec` always forks, so twigo-env's tests have `cp` write their scripts.
  twigo-core's and twigo-kube's tests write theirs in-process; no such failure has been seen there.
- `crates/twigo-env/tests/live.rs` runs bash and zsh from `PATH` as login shells and fails if either is missing, so CI installs zsh.
  It runs without the test harness, because the shells re-run it with `--dump-env`.
- `crates/twigo-env/tests/terminal.rs` runs zsh and bash from `PATH` on a pty and fails if either is missing, and fish and pwsh where they are on `PATH`, so CI installs fish on Linux; ubuntu-latest's image has pwsh.
  It types only once the shell's line editor has the terminal out of canonical mode: a line typed before is read cooked, its return a line feed, which pwsh's PSReadLine takes for Ctrl+J and leaves unrun, and on a pty of no size PSReadLine divides by zero (pwsh 7.7.0, 2026-11-11).
