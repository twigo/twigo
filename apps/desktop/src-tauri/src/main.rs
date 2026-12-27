// Without it, Windows opens a console next to the release app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(feature = "bench")]
mod bench;
mod fatal;
mod host;
mod ipc;
mod main_window;
#[cfg(target_os = "linux")]
mod rendering;

use std::ffi::OsString;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;

use tauri::async_runtime::JoinHandle;
use tauri::webview::PageLoadEvent;
use tauri::{Manager, RunEvent, WindowEvent};
use twigo_commands::Table;
use twigo_core::{Core, PolicyFile, Windows, config_dir};
use twigo_keyboard::{LayoutWatch, MainThread};
use twigo_log::{Facts, Log};

/// The explicit mode's kubeconfig (ARCHITECTURE 5.5): the only source of
/// contexts, of which only `kind-*` and `kwok-*` count. Debug and bench
/// builds only.
#[cfg(any(debug_assertions, feature = "bench"))]
const EXPLICIT_KUBECONFIG: &str = "TWIGO_KUBECONFIG";

/// The explicit mode's MCP socket, which both the app's listener and the
/// `twigo mcp` shim use in place of the user's own place for it. Debug and
/// bench builds only, as `TWIGO_KUBECONFIG` is.
#[cfg(any(debug_assertions, feature = "bench"))]
const EXPLICIT_MCP_SOCKET: &str = "TWIGO_MCP_SOCKET";

const MCP_USAGE: &str = "usage: twigo mcp --client <id>";

/// The address of the store's index in place of its own. Debug and bench
/// builds only, as `TWIGO_KUBECONFIG` is.
#[cfg(any(debug_assertions, feature = "bench"))]
const EXPLICIT_EXTENSIONS_INDEX: &str = "TWIGO_EXTENSIONS_INDEX";

/// The name of a duty or an item that panics each time it runs, for the check
/// build that has the `inject` feature, as `TWIGO_KUBECONFIG` is for the
/// kubeconfig.
#[cfg(feature = "inject")]
const INJECTED_PANIC: &str = "TWIGO_PANIC";

/// The core, the pages of its windows, and the command table over them.
struct App {
    core: Arc<Core>,
    windows: Windows,
    table: Table,
}

/// The tasks of the core's duties and of the MCP socket, if it is served,
/// which the exit ends before the sessions.
struct Duties {
    core: JoinHandle<()>,
    #[cfg(unix)]
    mcp: Option<Mcp>,
}

/// The MCP socket's duty and the server it runs, whose connections the exit
/// ends.
#[cfg(unix)]
struct Mcp {
    server: Arc<twigo_mcp::Server>,
    duty: JoinHandle<()>,
}

fn explicit_kubeconfig() -> Option<PathBuf> {
    #[cfg(any(debug_assertions, feature = "bench"))]
    if let Some(file) = std::env::var_os(EXPLICIT_KUBECONFIG).filter(|v| !v.is_empty()) {
        return Some(file.into());
    }
    None
}

fn explicit_extensions_index() -> Option<String> {
    #[cfg(any(debug_assertions, feature = "bench"))]
    if let Ok(url) = std::env::var(EXPLICIT_EXTENSIONS_INDEX)
        && !url.is_empty()
    {
        return Some(url);
    }
    None
}

/// Starts the MCP server on its socket. Where the socket has no place, or
/// cannot be served, the app goes on without it.
#[cfg(unix)]
fn serve_mcp(identifier: &str, core: &Arc<Core>) -> Option<Mcp> {
    let (server, path) = twigo_mcp::server_for(identifier, explicit_mcp_socket(), core)?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the duty of the MCP socket: `Server::run` supervises it, a panic starts it again and past the limit the log says no agent connects; the exit aborts it and ends its connections"
    )]
    let duty = tauri::async_runtime::spawn(Arc::clone(&server).run(path));
    Some(Mcp { server, duty })
}

fn explicit_mcp_socket() -> Option<PathBuf> {
    #[cfg(any(debug_assertions, feature = "bench"))]
    if let Some(file) = std::env::var_os(EXPLICIT_MCP_SOCKET).filter(|v| !v.is_empty()) {
        return Some(file.into());
    }
    None
}

#[cfg(feature = "inject")]
fn arm_panic() {
    if let Some(name) = std::env::var(INJECTED_PANIC)
        .ok()
        .filter(|name| !name.is_empty())
    {
        twigo_panic::inject::arm(&name, u32::MAX);
    }
}

fn main() {
    // Before Tauri, so that the single-instance plugin never sees the login
    // shell's copy of Twigo and no window opens.
    let args: Vec<OsString> = std::env::args_os().collect();
    if let [_, flag, head, tail] = &args[..]
        && flag == twigo_env::DUMP_ENV
    {
        if let Err(error) = twigo_env::dump(head, tail) {
            #[expect(
                clippy::print_stderr,
                reason = "the login shell reads this copy's stderr, and it never opens the log"
            )]
            {
                eprintln!("could not print the environment: {error}");
            }
            std::process::exit(1);
        }
        return;
    }

    // The context names the app's identifier, which the MCP socket's place
    // depends on. It comes before everything else Tauri needs: the shim of an
    // agent starts no log, panic hook, single-instance lock, login shell,
    // core or window, and nothing but the app's MCP frames goes to its stdout.
    #[expect(
        clippy::disallowed_methods,
        reason = "joined at once by the macro's own code: a panic of the thread that makes the context ends the process with exit 101"
    )]
    let context = tauri::generate_context!();
    if let [_, mode, rest @ ..] = &args[..]
        && mode == twigo_mcp::MODE
    {
        std::process::exit(i32::from(twigo_mcp::run_shim(
            rest,
            &context.config().identifier,
            explicit_mcp_socket(),
            MCP_USAGE,
        )));
    }

    // SAFETY: no other thread runs: the one that made the context is joined.
    #[cfg(target_os = "linux")]
    unsafe {
        rendering::apply(&args);
    }

    // After the `--dump-env` copy has returned, which never opens the log.
    twigo_log::install_hook(env!("CARGO_PKG_VERSION"));
    #[cfg(feature = "inject")]
    arm_panic();
    let fatal = fatal::Path::default();

    let builder = tauri::Builder::default()
        // First: a second launch must hand over to the running app before any
        // other plugin touches shared state, such as the window-state file.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let shown = window
                    .unminimize()
                    .and_then(|()| window.show())
                    .and_then(|()| window.set_focus());
                if let Err(error) = shown {
                    tracing::warn!(%error, "could not bring the running window forward");
                }
            }
        }))
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init());
    #[cfg(feature = "bench")]
    let builder = builder.plugin(bench::plugin());
    #[cfg(all(feature = "bench", target_os = "macos"))]
    let builder = builder.activate_ignoring_other_apps(false);
    let app = builder
        .setup({
            let fatal = fatal.clone();
            move |app| {
                // Before `Core::new` reads the policy, the state, the trust
                // file and the person's protection, so what it says of them is
                // logged.
                let facts = Facts::detect(
                    env!("CARGO_PKG_VERSION"),
                    option_env!("TWIGO_COMMIT"),
                    tauri::webview_version().ok(),
                );
                #[cfg(target_os = "linux")]
                let facts = Facts {
                    rendering: rendering::in_force(),
                    ..facts
                };
                let log = Arc::new(Log::start(&app.path().app_log_dir()?, &facts));
                #[cfg(target_os = "linux")]
                rendering::check(facts.engine_version.as_deref());
                let main = MainThread::new().ok_or("Tauri ran setup off the main thread")?;
                let (core, windows) = Core::new(
                    &app.path().app_data_dir()?,
                    &config_dir().ok_or("no home directory")?,
                    &app.path().app_cache_dir()?,
                    &PolicyFile::default_path(),
                    LayoutWatch::start(main),
                );
                fatal.ready(app.handle(), &core);
                if let Some(url) = explicit_extensions_index() {
                    core.set_extensions_index(url);
                }
                let native = Arc::new(host::Native(app.handle().clone()));
                app.manage(App {
                    core: Arc::clone(&core),
                    windows,
                    table: Table::new(Arc::clone(&core), log, native),
                });
                app.add_capability(ipc::capability())?;
                // Before the duties, so that the fatal path of one that panics
                // at once finds the window to ask in.
                main_window::build(app, core.color_theme())?;
                #[expect(clippy::disallowed_methods, reason = "the supervisor's own task: `Core::start` contains its first step and `Supervisor::run` takes the fatal path on its own panic; the exit aborts it")]
                let duties = tauri::async_runtime::spawn(core.start(
                    explicit_kubeconfig(),
                    Some(twigo_netmon::Watch::start),
                    {
                        let fatal = fatal.clone();
                        move |why| fatal.run(&why.to_string())
                    },
                ));
                app.manage(Duties {
                    core: duties,
                    #[cfg(unix)]
                    mcp: serve_mcp(&app.config().identifier, &core),
                });
                Ok(())
            }
        })
        .invoke_handler(fatal.guarded_handler(ipc::handler))
        // A page that starts to load, as on a reload, is a new page, which
        // has nothing of the one it replaces.
        .on_page_load({
            let fatal = fatal.clone();
            move |webview, payload| {
                fatal.guarded("a page load panicked", || {
                    if payload.event() == PageLoadEvent::Started {
                        webview.state::<App>().windows.open(webview.label());
                    }
                });
            }
        })
        .on_window_event({
            let fatal = fatal.clone();
            move |window, event| {
                fatal.guarded("a window event panicked", || {
                    window_event(window, event);
                });
            }
        })
        .build(context)
        .expect("error while building Twigo");
    app.run(move |app, event| match event {
        RunEvent::ExitRequested { .. } => fatal.ending(),
        // macOS delivers ⌘Q, the Dock's Quit and logout as `terminate:`,
        // which ends the process without `ExitRequested`, but still with
        // `Exit`: the webview cannot be asked for anything by then, so it
        // sends every change at once and this writes them.
        RunEvent::Exit => {
            fatal.ending();
            let duties = app.state::<Duties>();
            #[cfg(unix)]
            if let Some(mcp) = &duties.mcp {
                mcp.duty.abort();
                tauri::async_runtime::block_on(mcp.server.end());
            }
            duties.core.abort();
            let state = app.state::<App>();
            // On its own, so that a poisoned lock here leaves the flush to
            // run, for the restart a fatal path asked for too.
            if catch_unwind(AssertUnwindSafe(|| state.core.shutdown())).is_err() {
                tracing::error!("could not end the sessions on exit, which panicked");
            }
            fatal::flush(&state.core);
        }
        _ => {}
    });
}

/// A window's focus, and a window gone: its page and its focus end with it.
fn window_event(window: &tauri::Window, event: &WindowEvent) {
    let windows = &window.state::<App>().windows;
    match event {
        WindowEvent::Focused(focused) => windows.focus(window.label(), *focused),
        // A webview window's webview has the window's label.
        WindowEvent::Destroyed => windows.end(window.label()),
        _ => {}
    }
}
