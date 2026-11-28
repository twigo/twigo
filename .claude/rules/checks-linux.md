---
paths:
  - "crates/twigo-keyboard/**"
  - "crates/twigo-netmon/**"
  - "crates/twigo-env/**"
  - "crates/twigo-sessions/**"
  - ".github/workflows/rust.yml"
---

# Checks and gotchas: Linux

- twigo-keyboard on Linux: `crates/twigo-keyboard/linux/run.sh` runs its tests in Docker, the live X11 test under Xvfb and the live Wayland test under a headless sway included; given a command, such as `cargo clippy -p twigo-keyboard --all-targets -- -D warnings`, it runs that instead.
- twigo-netmon on Linux: `crates/twigo-netmon/linux.sh` runs its tests in Docker, the ignored ones included; CI runs the netlink one as root in a network namespace of its own.
- twigo-env on Linux: `crates/twigo-env/linux.sh` runs its tests in Docker, with the zsh, fish and pwsh a terminal's shells are tested with; given a command, such as `cargo clippy -p twigo-env --all-targets -- -D warnings`, it runs that instead.
- twigo-sessions on Linux: `crates/twigo-sessions/linux.sh` runs its tests in Docker, with the vi and zsh its terminal's tests run, and, in a privileged container, the ignored ones that give a dead shell's pid or a foreground job's group id to another process group through `ns_last_pid`, which the live tests skip; given a command, such as `cargo clippy -p twigo-sessions --all-targets --features live -- -D warnings`, it runs that instead.
