# The webview in a browser runs on the real core

Decided 2026-12-03 (ARCHITECTURE 2.3, 4.9).

## Decision

- The app's commands are one table, in `crates/twigo-commands`, which names no transport.
  Each command is a `Handler` that answers now or later.
  It takes the sender's page, the request, and a sink for its channel from its transport.
  What only the OS can do, a save dialog, an opener and a reveal, it asks of the transport's `Host`.
- Two transports serve the table, and the release app opens no listener for the UI.
  - In the app it is Tauri's IPC, through one invoke handler: the page's number is received once (`once`), then the table runs.
    `page_id`, which tells a page its own id, stays the shell's.
  - In development it is a WebSocket on 127.0.0.1 in `twigo-devhost`.
- The development host is a binary of its own, never bundled.
  It has no Tauri and no window: it builds fast, takes no focus and runs in CI without a display.
  - Its keyboard layout is fixed for the run (`--layout`).
  - A save goes to the run's downloads folder without a dialog.
  - Links and files open through the OS's opener.
- A connection is a page.
  - The host opens a `Window` at the handshake, focused while the connection lasts, and ends it at the close.
  - Its commands run in the order they come on a thread of its own, outside tokio's runtime, as the app's run on the main thread; only an answer that comes later is awaited on the runtime.
  - The socket has no page ids, send numbers or reconnect, since it never sends a command twice.
  - A reload is a new connection and a new page.
- The envelope:
  - it listens on 127.0.0.1 only, at a port the OS picks;
  - the handshake is refused with 403 unless `Host` is `127.0.0.1` or `localhost` at that port, `Origin` is the page's origin, and the page offers the run's token, 32 random bytes in hex, in `Sec-WebSocket-Protocol`, compared in constant time;
  - only the `kind-*` and `kwok-*` contexts of the one kubeconfig in `TWIGO_KUBECONFIG` are served;
  - state, log and cache live in a directory made for the run and removed at its end, on SIGINT, SIGTERM, SIGHUP and a closed stdin, and not after a SIGKILL of the host itself.
- The wire:
  - Requests, answers and channel messages are JSON text frames.
  - A terminal's output is a binary frame: the channel's id in 4 bytes, big-endian, then the bytes.
  - A channel's id is the id of the request that opened it.
  - Reads stop at 4 MiB a message, above the API server's 3 MiB body.
  - What the host writes waits in a queue of 64 MiB at most, and an overflow closes the connection rather than drop a frame.
  - A frame the host cannot read closes the connection with 1008.
    The page shows the host's reason and says to reload the page; after any other close it says to reload the page and, if the host has stopped, to start the command again.
- `pnpm --filter @twigo/desktop browser` runs Vite in its `browser` mode.
  Its plugin starts the host and hands the page the host's address through `virtual:twigo-host`, and the host stops with Vite, or by itself when its stdin, a pipe the plugin holds, closes, as it does when Vite is killed.
  The page is served on `http://127.0.0.1:1431` alone, and that is the one origin the host accepts.
  The token goes in the fragment of the page's URL, which the plugin prints and a browser never sends to a server, so nothing Vite serves holds it.
  A page opened without it, or with one that is not 64 hex characters, says so and how to get the URL.
  A page whose socket never opens, as the host refuses its token or address or is not running, says that it could not connect and to open the URL the command prints, or to start the command if it is not running.
  Vite's server sends `Content-Security-Policy: frame-ancestors 'none'` on every response it serves, as the app's CSP does, so no site frames the page.
  A page in a browser outside that mode, or a production build, refuses to start.
- Component tests script `createFake` of `@twigo/protocol/testing`.
  - A reply is a value the test gives, or a function of the request that the test writes.
  - A command nobody scripted fails the test.
  - A helper over the fake holds data and looks replies up by a key the test set.
  - Neither the fake nor a helper works out what the core would answer.
- No copy of the core's behaviour is kept in TypeScript.
  A rule the webview applies itself is held to Rust's by a case file that both run, as the text dialect's `text-cases.json` is.
- A Playwright smoke with axe drives the browser mode on kind in CI, in Chromium.
- Design reviews and UI checkpoints run in the browser mode against kind, with kwok for 5,000 pods (the owner's choice, 2026-12-03).
  A state a plain cluster does not show has a recipe in [review states](../review-states.md): a restricted token, a stopped control plane, a terminal's `kubectl`, an injected panic, and a seed for the host's directory, which gives it the admin's policy file or a file Twigo cannot read.

## Why

- The mock stood in for the core in the browser and in every component test, so the tests held the copy, not the core.
  - It was 72 files: 15,945 lines of TypeScript, 12,443 lines of its own tests and 26,172 lines of JSON.
  - 93 test files booted it, through 75 hand-written doubles.
  - At `b897a71d` it still disagreed with Rust in six places, among them an approval's words and a forward's refusal.
  - Each rule it copied needed a case file that both ran, and a new command needed a mock handler.
- The real core in a browser shows what a person will see, against a real API server.
  The shell already called nothing but the core for 66 of its 73 commands.
- A headless binary, rather than a feature of the app, gives:
  - no window to place, no focus taken while someone works, no display needed in CI;
  - a build of the host alone;
  - no listener, token or origin check that a release could switch on by mistake.
- What it gives up: the OS's keyboard layout, which needs the main thread and a display, and native dialogs.
- Browsers send `Origin` on a WebSocket handshake and apply no CORS to it.
  Without the origin check, any site the person visited could open a page with the UI's authority, a local shell among it.
  The token keeps out other users of the machine and other pages of the same origin, since only the URL that the plugin prints carries it, in a fragment that no server sees.
  Were it in a module Vite serves, any process on loopback could read it and forge an origin.
  A rebinding page's origin is the attacker's, so the origin check stops DNS rebinding too, and the `Host` check is a second guard against it.
- The page has one address, an IP literal.
  `localhost` may reach `::1` or `127.0.0.1`: Vite listened on `[::1]` alone on macOS 27.2 (`lsof`, Vite 8.3.8, 2026-12-03), and Node binds `127.0.0.1:<port>` while `[::1]:<port>` is held (2026-12-04), so another account could hold `127.0.0.1:1431`, the origin the host accepted.
  With the page on `127.0.0.1` and `strictPort`, a held port stops Vite from starting.
- A socket keeps its order and never resends, so Tauri's guard against a command sent twice after a reload is the shell's alone.
  A connection's life is the page's, so the host needs no page ids.
- Back-pressure is the application's: the flush kernel holds one unacknowledged batch per item, a terminal at most 256 KiB.
  The queue's bound only stops a page that reads nothing.
  Dropping a frame would leave a list or a terminal wrong without a sign, so the host closes instead.
- The mock reached any of its 75 states with a click, the 15 kept for reviews among them, but showed what the copy did, not the core.
  On the real core a review shows what the app will show; a rare state takes a recipe, and a recorded or scripted page for it would be a mock again.
- Chromium only: Playwright's WebKit is neither WKWebView nor WebKitGTK.
  The bench and check builds keep the real WebKit.

## Where it is implemented

- The table, `Handler`, `Host`, `Caller` and the channel's sink: `crates/twigo-commands/src`; the command list and the channel's frame: `twigo-ipc`'s `commands!`.
- The app's transport: `apps/desktop/src-tauri/src/ipc.rs`, its `Host` in `host.rs`, and its capability built from the command list.
- The development host: `apps/devhost/src`, with the handshake's checks in `gate.rs`, a connection in `connection.rs` and the write queue in `queue.rs`.
- The fixed layout: `LayoutWatch::fixed` in `crates/twigo-keyboard/src/watch.rs`, the recorded layouts in `crates/twigo-keyboard/layouts`.
- The browser mode: `apps/desktop/devhost.ts` and `apps/desktop/src/main.tsx`; the socket backend: `packages/protocol/src/socket.ts`.
- The fake: `packages/protocol/src/testing`.
