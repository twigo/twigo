//! The bench mode of `bench/harness.sh` (ARCHITECTURE 3.8), in builds with the `bench` feature
//! only. `TWIGO_BENCH` names the directory the webview's driver writes into: `write` stores one
//! JSON file, `setup` hands the driver the case `TWIGO_BENCH_CASE` names and what
//! `TWIGO_BENCH_SESSIONS` holds, `idle` hides the window, says so in `<name>.json`, and after
//! `IDLE`, the time the harness samples idle CPU in, quits or shows the window again, and `quit`
//! ends the run. The window's focus is kept in `focus.json` as it changes.
//!
//! A run leaves the desktop alone: the window has 40 pt on screen, at the left edge
//! (`tauri.bench.conf.json`), behind other windows, and the app asks for no focus. WebKit paints
//! nothing in a window it counts as covered, so it is told not to look, and it naps a page whose
//! window is not key, so napping stays off until the window hides.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tauri::ipc::CapabilityBuilder;
use tauri::plugin::{Builder, TauriPlugin};
#[cfg(target_os = "macos")]
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Manager, RunEvent, Runtime, State, WebviewWindow, WindowEvent};

const IDLE: Duration = Duration::from_secs(45);

struct Dir(PathBuf);

/// When the main window gained or lost the focus, in Unix milliseconds, for the report to tell
/// WebKit's half-speed drawing of a window that is not key (docs/bench.md) from the app's own
/// slow frames.
#[derive(Default)]
struct Focus(Mutex<Vec<serde_json::Value>>);

impl Focus {
    fn note(&self, dir: &Dir, focused: bool) -> Result<(), String> {
        let mut changes = self.0.lock().map_err(|e| e.to_string())?;
        changes.push(serde_json::json!({ "atMs": now_ms()?, "focused": focused }));
        store(dir, "focus", &serde_json::Value::Array(changes.clone()))
    }
}

fn now_ms() -> Result<u128, String> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis())
}

pub fn plugin<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("twigo-bench")
        .invoke_handler(tauri::generate_handler![write, idle, setup, quit])
        .setup(|app, _| {
            #[cfg(target_os = "macos")]
            {
                app.set_activation_policy(tauri::ActivationPolicy::Accessory)?;
                stay_awake();
            }
            let dir = std::env::var_os("TWIGO_BENCH")
                .ok_or("a bench build runs only with TWIGO_BENCH set to a directory")?;
            app.manage(Dir(dir.into()));
            app.manage(Focus::default());
            app.add_capability(
                CapabilityBuilder::new("bench")
                    .window("main")
                    .permission("twigo-bench:allow-write")
                    .permission("twigo-bench:allow-idle")
                    .permission("twigo-bench:allow-setup")
                    .permission("twigo-bench:allow-quit"),
            )?;
            Ok(())
        })
        .on_event(|app, event| {
            if let RunEvent::WindowEvent {
                label,
                event: WindowEvent::Focused(focused),
                ..
            } = event
                && label == "main"
                && let Err(error) = app.state::<Focus>().note(&app.state::<Dir>(), *focused)
            {
                #[expect(clippy::print_stderr, reason = "the bench's stderr is its interface")]
                {
                    eprintln!("could not record the window's focus: {error}");
                }
            }
        })
        .on_page_load(|webview, payload| {
            #[cfg(target_os = "macos")]
            if matches!(payload.event(), PageLoadEvent::Started)
                && let Err(error) = webview.with_webview(paint_when_covered)
            {
                #[expect(clippy::print_stderr, reason = "the bench's stderr is its interface")]
                {
                    eprintln!("could not keep the bench page visible: {error}");
                }
            }
        })
        .build()
}

/// App Nap slows an app whose windows others cover.
#[cfg(target_os = "macos")]
fn stay_awake() {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    const USER_INITIATED: u64 = 0x00FF_FFFF;
    unsafe {
        let info: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
        let reason: *mut AnyObject =
            msg_send![class!(NSString), stringWithUTF8String: c"bench".as_ptr()];
        let activity: *mut AnyObject =
            msg_send![&*info, beginActivityWithOptions: USER_INITIATED, reason: &*reason];
        let _: *mut AnyObject = msg_send![&*activity, retain];
    }
}

/// The setter only stores its flag, so the view hides and shows for WebKit to read it
/// (`WebViewImpl.h`, docs/bench.md).
#[cfg(target_os = "macos")]
fn paint_when_covered(platform: tauri::webview::PlatformWebview) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    let view = platform.inner().cast::<AnyObject>();
    unsafe {
        let _: () = msg_send![&*view, _setWindowOcclusionDetectionEnabled: false];
        let _: () = msg_send![&*view, setHidden: true];
        let _: () = msg_send![&*view, setHidden: false];
    }
    allow_app_nap(&platform, false);
}

/// Allowed, WebKit drops its page's guard against App Nap 5 s after the page turns visually idle
/// in a window that is not key; `stay_awake` guards the app's process only
/// ([WebPage.cpp](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebKit/WebProcess/WebPage/WebPage.cpp#L1603-L1627),
/// [HysteresisActivity.h](https://github.com/WebKit/WebKit/blob/WebKit-7625.2.8.11.9/Source/WebCore/PAL/pal/HysteresisActivity.h#L35)).
#[cfg(target_os = "macos")]
fn allow_app_nap(platform: &tauri::webview::PlatformWebview, allowed: bool) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    let view = platform.inner().cast::<AnyObject>();
    unsafe {
        let configuration: *mut AnyObject = msg_send![&*view, configuration];
        let preferences: *mut AnyObject = msg_send![&*configuration, preferences];
        let _: () =
            msg_send![&*preferences, _setPageVisibilityBasedProcessSuppressionEnabled: allowed];
    }
}

fn store(dir: &Dir, name: &str, value: &serde_json::Value) -> Result<(), String> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(format!("{name:?} is not a bench file name"));
    }
    let partial = dir.0.join(format!(".{name}.json"));
    let json = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    std::fs::write(&partial, json).map_err(|e| e.to_string())?;
    std::fs::rename(&partial, dir.0.join(format!("{name}.json"))).map_err(|e| e.to_string())
}

#[tauri::command]
fn write(name: String, value: serde_json::Value, dir: State<'_, Dir>) -> Result<(), String> {
    store(&dir, &name, &value)
}

/// Shows the hidden window as launch did, ordered front and never made key, which tao does for
/// an unfocused window ([`window.rs`](https://github.com/tauri-apps/tao/blob/tao-v0.37.2/src/platform_impl/macos/window.rs#L605-L612)),
/// and sets the page up as at its start.
#[cfg(target_os = "macos")]
fn show_behind(platform: tauri::webview::PlatformWebview) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    let window = platform.ns_window().cast::<AnyObject>();
    unsafe {
        let _: () = msg_send![&*window, orderFront: std::ptr::null::<AnyObject>()];
    }
    paint_when_covered(platform);
}

/// The case to run, none for the full run, and the sessions' target, which the full run opens the
/// sessions for only where the harness sets it. It also notes the focus the window has now, the
/// first of `focus.json`.
#[tauri::command]
fn setup<R: Runtime>(
    window: WebviewWindow<R>,
    dir: State<'_, Dir>,
    focus: State<'_, Focus>,
) -> Result<serde_json::Value, String> {
    focus.note(&dir, window.is_focused().map_err(|e| e.to_string())?)?;
    let case = optional("TWIGO_BENCH_CASE")?;
    let sessions = optional("TWIGO_BENCH_SESSIONS")?
        .map(|text| {
            serde_json::from_str::<serde_json::Value>(&text)
                .map_err(|e| format!("TWIGO_BENCH_SESSIONS is not JSON: {e}"))
        })
        .transpose()?;
    Ok(serde_json::json!({ "case": case, "sessions": sessions }))
}

fn optional(name: &str) -> Result<Option<String>, String> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(format!("{name}: {error}")),
    }
}

#[tauri::command]
fn quit<R: Runtime>(app: AppHandle<R>) {
    app.exit(0);
}

#[tauri::command]
fn idle<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
    dir: State<'_, Dir>,
    name: String,
    quit: bool,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    window
        .with_webview(|platform| allow_app_nap(&platform, true))
        .map_err(|e| e.to_string())?;
    window.hide().map_err(|e| e.to_string())?;
    let marker = serde_json::json!({ "atMs": now_ms()?, "seconds": IDLE.as_secs() });
    store(&dir, &name, &marker)?;
    #[expect(
        clippy::disallowed_methods,
        reason = "a bench build's timer: a panic ends it, the window stays hidden and the harness's run times out"
    )]
    std::thread::spawn(move || {
        std::thread::sleep(IDLE);
        if quit {
            app.exit(0);
        } else {
            #[cfg(target_os = "macos")]
            let shown = window.with_webview(show_behind);
            #[cfg(not(target_os = "macos"))]
            let shown = window.show();
            if let Err(error) = shown {
                #[expect(clippy::print_stderr, reason = "the bench's stderr is its interface")]
                {
                    eprintln!("could not show the bench window again: {error}");
                }
            }
        }
    });
    Ok(())
}
