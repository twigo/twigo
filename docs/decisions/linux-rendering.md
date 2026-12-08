# On Linux Twigo works around NVIDIA's blank window by itself, `--safe-rendering` turns the GPU off, and WebKitGTK 2.50 is the oldest supported

Decided 2026-12-08 (ARCHITECTURE 4.10, 6.1, 6.7).

## Context

With NVIDIA's own driver, WebKitGTK's window can stay blank on X11, and on Wayland its process can die as it starts, with `Error 71 (Protocol error)` ([WebKit bug 280210](https://bugs.webkit.org/show_bug.cgi?id=280210), open, last reported on 2.54.1; [bug 303811](https://bugs.webkit.org/show_bug.cgi?id=303811), open, on 2.50.3).
Variables read once as the engine starts avoid both, so a person with no window cannot be offered a setting.
They do not cost the same ([Tauri's guide](https://v2.tauri.app/develop/debug/linux-graphics/)):

- `__NV_DISABLE_EXPLICIT_SYNC=1` ends the Wayland crash and keeps the GPU;
- `WEBKIT_DISABLE_DMABUF_RENDERER=1` ends both and gives up hardware acceleration, compositing included, in 2.50 as in 2.54 ([2.50.0](https://github.com/WebKit/WebKit/blob/webkitgtk-2.50.0/Source/WebKit/UIProcess/gtk/HardwareAccelerationManager.cpp#L40-L55), [2.54.2](https://github.com/WebKit/WebKit/blob/webkitgtk-2.54.2/Source/WebKit/UIProcess/gtk/HardwareAccelerationManager.cpp#L40-L47)), so `WEBKIT_DISABLE_COMPOSITING_MODE` beside it adds nothing.

Ubuntu 22.04 has WebKitGTK 2.50.4, 24.04 and 26.04 have 2.52.6, Debian 12 has 2.50.6 and 13 has 2.52.6 (Launchpad's and sources.debian.org's APIs, 2026-12-08).

## Decision

- **`webkit2gtk-nvidia-quirk` says which workaround a machine needs**, and Twigo sets it.
  It answers only where the primary GPU is NVIDIA's on NVIDIA's own driver, and nothing where the person set one of these variables: no hardware buffers on X11 and Hyprland, no explicit sync on other Wayland desktops, and nothing where `egl-wayland2` copes.
  Which desktop needs what changes with drivers and compositors, so the list is a dependency's to keep.
- **`twigo --safe-rendering`** sets `WEBKIT_DISABLE_DMABUF_RENDERER=1` for one run, over whatever the environment says, for a machine the crate misses.
- **The variable is the web engine's alone.**
  `main()` sets it while the process has one thread, and the login shell, terminals and credential plugins never get it (`twigo_env::hide`): a browser that a sign-in starts would otherwise lose explicit sync too.
- **WebKitGTK 2.50 is the oldest supported.**
  The deb requires it, and an older one is a warning in the log.
- **The log's first line and a report's Engine fact name the variables in force**, whoever set them.

## Limits

- A laptop whose primary GPU is Intel's or AMD's while X11 runs on NVIDIA's is not recognised: `--safe-rendering` is its way out.
- `--safe-rendering` does nothing while Twigo already runs, since a second launch hands over to the first.
- A link or a file that Twigo opens through the opener plugin, and Twigo itself after the fatal path's Restart, inherit the variable; after that Restart so do the login shell and what it feeds.
- The rpm cannot require a version: Tauri's bundler writes each requirement without one ([rpm.rs](https://github.com/tauri-apps/tauri/blob/tauri-cli-v2.13.0/crates/tauri-bundler/src/bundle/linux/rpm.rs#L134-L136)).
- Not run on a machine with an NVIDIA GPU.
