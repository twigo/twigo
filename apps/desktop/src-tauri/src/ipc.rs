//! The app's one invoke handler, which serves the command table over Tauri's
//! IPC, and the capability that lets the main window invoke every command.

use std::str::FromStr;
use std::sync::Arc;

use serde_json::Value;
use serde_json::value::RawValue;
use tauri::ipc::{
    CapabilityBuilder, Invoke, InvokeBody, InvokeError, InvokeMessage, InvokeResponseBody,
    JavaScriptChannelId,
};
use tauri::{Manager, Runtime};
use twigo_commands::{Answer, Caller, Outbox};
use twigo_core::{Window, Windows};
use twigo_ipc::{ErrorCode, Frame, IpcError, PageId, SEND_HEADER};

use crate::App;

/// The main window's permission of every command, which `build.rs` declares
/// from the same list; `capabilities/main.json` holds the core's.
pub fn capability() -> CapabilityBuilder {
    let main = CapabilityBuilder::new("commands").window("main");
    twigo_ipc::NAMES.iter().fold(main, |main, name| {
        main.permission(format!("allow-{}", name.replace('_', "-")))
    })
}

/// Answers each command of a page: a number its page sent before answers
/// `command.repeated` (`once`), `page_id` answers the page's id, and the
/// table the rest, with the page the command's header names where it is
/// bound to one, the payload's `request` and its `channel`. An answer now
/// goes back at once, on the main thread, in the order the commands came;
/// one later goes back once its future ends on Tauri's runtime.
pub fn handler<R: Runtime>(invoke: Invoke<R>) -> bool {
    let Invoke {
        message, resolver, ..
    } = invoke;
    let webview = message.webview_ref();
    let app = webview.state::<App>();
    if let Err(error) = once(&message, &app.windows) {
        resolver.reject(error);
        return true;
    }
    if message.command() == PageId::COMMAND {
        match app.windows.page_id(webview.label()) {
            Ok(page) => resolver.resolve(page),
            Err(error) => resolver.reject(error),
        }
        return true;
    }
    let mut caller = Invoked {
        message: &message,
        windows: &app.windows,
    };
    match app
        .table
        .call(message.command(), webview.label(), &mut caller)
    {
        Answer::Now(answered) => resolver.respond(answered.map(json).map_err(InvokeError::from)),
        Answer::Later(answer) => resolver.respond_async_serialized(async move {
            answer.await.map(json).map_err(InvokeError::from)
        }),
    }
    true
}

fn json(answer: Box<RawValue>) -> InvokeResponseBody {
    InvokeResponseBody::Json(Box::<str>::from(answer).into_string())
}

/// Receives each command a page sends once, before its handler: Tauri sends
/// a command again over `postMessage` when its `fetch` fails, as a reload
/// fails every one in flight though the core may have received it
/// (ARCHITECTURE 2.1). Only `page_id` names no number.
fn once<R: Runtime>(message: &InvokeMessage<R>, windows: &Windows) -> Result<(), IpcError> {
    if message.command() == PageId::COMMAND {
        return Ok(());
    }
    let page = named_page(message)?;
    let number = named(message, SEND_HEADER, "number")?;
    windows.receive(page, number).inspect_err(|error| {
        tracing::debug!(
            page = page.0,
            command = message.command(),
            code = %error.code,
            "a command was refused before its handler ran"
        );
    })
}

/// The page a command names in its header.
fn named_page<R: Runtime>(message: &InvokeMessage<R>) -> Result<PageId, IpcError> {
    named(message, PageId::HEADER, "page").map(PageId)
}

/// The number a command names in its header `header`, else `window.gone`,
/// since a page names its page and its number in every command but
/// `page_id`.
fn named<R: Runtime>(
    message: &InvokeMessage<R>,
    header: &str,
    what: &str,
) -> Result<u64, IpcError> {
    let value = message.headers().get(header);
    value
        .and_then(|value| value.to_str().ok()?.parse().ok())
        .ok_or_else(|| {
            IpcError::new(
                ErrorCode::WindowGone,
                format!(
                    "a command to the window {} names no {what}",
                    message.webview_ref().label()
                ),
            )
        })
}

/// An invoke as the table's caller.
struct Invoked<'a, R: Runtime> {
    message: &'a InvokeMessage<R>,
    windows: &'a Windows,
}

impl<R: Runtime> Caller for Invoked<'_, R> {
    /// The page the command's header names: the page its window shows now,
    /// else `window.gone`, so the command lands nowhere.
    fn page(&mut self) -> Result<Arc<Window>, IpcError> {
        let label = self.message.webview_ref().label();
        named_page(self.message).and_then(|id| self.windows.page(label, id))
    }

    fn request(&mut self) -> Result<&Value, IpcError> {
        match self.message.payload() {
            InvokeBody::Json(payload) => Ok(payload.get("request").unwrap_or(&Value::Null)),
            InvokeBody::Raw(_) => Err(self.unreadable("request")),
        }
    }

    fn channel(&mut self) -> Result<Outbox, IpcError> {
        let id = match self.message.payload() {
            InvokeBody::Json(payload) => payload.get("channel").and_then(Value::as_str),
            InvokeBody::Raw(_) => None,
        };
        let channel = id
            .and_then(|id| JavaScriptChannelId::from_str(id).ok())
            .ok_or_else(|| self.unreadable("channel"))?
            .channel_on::<R, InvokeResponseBody>(self.message.webview());
        let command = self.message.command().to_owned();
        Ok(Box::new(move |frame| {
            let body = match frame {
                Frame::Json(json) => InvokeResponseBody::Json(json),
                Frame::Raw(bytes) => InvokeResponseBody::Raw(bytes),
            };
            sent(&command, channel.send(body))
        }))
    }
}

impl<R: Runtime> Invoked<'_, R> {
    fn unreadable(&self, what: &str) -> IpcError {
        IpcError::new(
            ErrorCode::InternalRequest,
            format!("{} sent no {what} Twigo can read", self.message.command()),
        )
    }
}

/// Whether `result` reached the webview. Tauri's send succeeds for a reloaded
/// page and a closed window alike, and fails only when the event loop is gone
/// (tauri 2.12.7), so a failure is for `debug` and whoever sent stops sending.
/// A follower of a page ends with its replacement or with the page.
fn sent(command: &str, result: tauri::Result<()>) -> bool {
    result
        .inspect_err(|error| tracing::debug!(command, %error, "could not send to the webview"))
        .is_ok()
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;
    use tauri::test::MockRuntime;
    use twigo_commands::Table;
    use twigo_core::Core;
    use twigo_core::testing::TestCore;
    use twigo_ipc::Environment;
    use twigo_log::{Facts, Log};

    use super::*;

    type Bodies = Arc<Mutex<Vec<InvokeResponseBody>>>;

    struct Shell {
        _dir: tempfile::TempDir,
        app: tauri::App<MockRuntime>,
        webview: tauri::WebviewWindow<MockRuntime>,
        sent: Bodies,
    }

    impl Shell {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let (core, windows) = TestCore::new(dir.path()).core();
            Self::over(
                dir,
                core,
                windows,
                tauri::test::mock_context(tauri::test::noop_assets()),
            )
        }

        fn over(
            dir: tempfile::TempDir,
            core: Arc<Core>,
            windows: Windows,
            context: tauri::Context<MockRuntime>,
        ) -> Self {
            let sent = Bodies::default();
            let app = tauri::test::mock_builder()
                .invoke_handler(handler)
                .channel_interceptor({
                    let sent = Arc::clone(&sent);
                    move |_, _, _, body| {
                        sent.lock().unwrap().push(body.clone());
                        true
                    }
                })
                .build(context)
                .unwrap();
            let _ = twigo_log::capture();
            let log = Arc::new(Log::start(dir.path(), &Facts::detect("0.0.0", None, None)));
            let native = Arc::new(crate::host::Native(app.handle().clone()));
            let table = Table::new(Arc::clone(&core), log, native);
            app.manage(App {
                core,
                windows,
                table,
            });
            let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
                .build()
                .unwrap();
            Self {
                _dir: dir,
                app,
                webview,
                sent,
            }
        }

        fn reload(&self) -> PageId {
            let windows = &self.app.state::<App>().windows;
            windows.open("main");
            windows.page_id("main").unwrap()
        }

        fn invoke(
            &self,
            command: &str,
            headers: &[(&'static str, String)],
            payload: Value,
        ) -> Result<Value, Value> {
            let mut map = tauri::http::HeaderMap::new();
            for (name, value) in headers {
                map.insert(*name, value.parse().unwrap());
            }
            let request = tauri::webview::InvokeRequest {
                cmd: command.to_owned(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: "tauri://localhost".parse().unwrap(),
                body: InvokeBody::Json(payload),
                headers: map,
                invoke_key: tauri::test::INVOKE_KEY.to_owned(),
            };
            tauri::test::get_ipc_response(&self.webview, request)
                .map(|body| body.deserialize().unwrap())
                .map_err(|error| error.get("code").cloned().unwrap_or(error))
        }

        fn send(
            &self,
            command: &str,
            page: PageId,
            number: u64,
            payload: Value,
        ) -> Result<Value, Value> {
            self.invoke(
                command,
                &[
                    (PageId::HEADER, page.0.to_string()),
                    (SEND_HEADER, number.to_string()),
                ],
                payload,
            )
        }

        fn set(&self, page: PageId, number: u64, value: &str) -> Result<Value, Value> {
            let entry = json!({"space": null, "key": "kept", "value": json!(value).to_string()});
            self.send("state_set", page, number, json!({ "request": [entry] }))
        }

        fn kept(&self) -> Option<String> {
            let state = self.app.state::<App>().core.state_load();
            state
                .app
                .get("kept")
                .map(|value| serde_json::from_str(value).unwrap())
        }
    }

    fn watch() -> Value {
        json!({"request": null, "channel": "__CHANNEL__:1"})
    }

    #[test]
    fn a_command_lands_only_in_the_page_its_header_names() {
        let shell = Shell::new();
        let before = shell.reload();
        let now = shell.reload();

        assert_eq!(
            shell.send("approvals_watch", now, 1, watch()),
            Ok(Value::Null)
        );
        let gone = Err(json!("window.gone"));
        assert_eq!(shell.send("approvals_watch", before, 1, watch()), gone);
        let unnamed = [(SEND_HEADER, "2".to_owned())];
        assert_eq!(shell.invoke("approvals_watch", &unnamed, watch()), gone);
        let unparsed = [
            (PageId::HEADER, "main".to_owned()),
            (SEND_HEADER, "3".to_owned()),
        ];
        assert_eq!(shell.invoke("approvals_watch", &unparsed, watch()), gone);
    }

    #[test]
    fn a_command_runs_once_per_send_whatever_order_its_copies_come_in() {
        let shell = Shell::new();
        let page = shell.reload();
        let repeated = Err(json!("command.repeated"));

        assert_eq!(shell.set(page, 1, "1"), Ok(Value::Null));
        assert_eq!(shell.set(page, 1, "again"), repeated);
        assert_eq!(shell.kept().as_deref(), Some("1"));

        for number in [4, 2, 3] {
            assert_eq!(
                shell.set(page, number, &number.to_string()),
                Ok(Value::Null)
            );
        }
        for number in [3, 2, 4] {
            assert_eq!(shell.set(page, number, "again"), repeated);
        }
        assert_eq!(shell.kept().as_deref(), Some("3"));
    }

    #[test]
    fn a_page_that_ended_is_still_held_to_what_it_sent_and_the_next_numbers_from_1() {
        let shell = Shell::new();
        let ended = shell.reload();
        assert_eq!(shell.set(ended, 1, "ended 1"), Ok(Value::Null));
        let next = shell.reload();

        assert_eq!(
            shell.set(ended, 1, "ended 1 again"),
            Err(json!("command.repeated"))
        );
        assert_eq!(shell.set(ended, 2, "ended 2"), Ok(Value::Null));
        assert_eq!(shell.kept().as_deref(), Some("ended 2"));
        assert_eq!(shell.set(next, 1, "next 1"), Ok(Value::Null));
        assert_eq!(shell.kept().as_deref(), Some("next 1"));
    }

    #[test]
    fn a_command_of_a_page_whose_record_went_answers_window_gone_and_does_not_run() {
        let shell = Shell::new();
        let first = shell.reload();
        assert_eq!(shell.set(first, 1, "first"), Ok(Value::Null));
        for _ in 0..9 {
            shell.reload();
        }

        assert_eq!(shell.set(first, 1, "late"), Err(json!("window.gone")));
        assert_eq!(shell.set(first, 2, "late"), Err(json!("window.gone")));
        assert_eq!(shell.kept().as_deref(), Some("first"));
    }

    #[test]
    fn every_command_but_page_id_names_its_number() {
        let shell = Shell::new();
        let page = shell.reload();

        let unnumbered = [(PageId::HEADER, page.0.to_string())];
        let entry = json!({"space": null, "key": "kept", "value": "\"1\""});
        assert_eq!(
            shell.invoke("state_set", &unnumbered, json!({ "request": [entry] })),
            Err(json!("window.gone"))
        );
        assert_eq!(shell.kept(), None);
        assert_eq!(shell.invoke("page_id", &[], Value::Null), Ok(json!(page.0)));
    }

    #[test]
    fn a_channel_the_page_did_not_name_answers_internal_request() {
        let shell = Shell::new();
        let page = shell.reload();

        let unnamed = json!({"request": null});
        let refused = Err(json!("internal.request"));
        assert_eq!(shell.send("approvals_watch", page, 1, unnamed), refused);
        let bad = json!({"request": null, "channel": "7"});
        assert_eq!(shell.send("approvals_watch", page, 2, bad), refused);
    }

    #[test]
    fn a_terminal_s_output_reaches_its_channel_as_raw_bytes_and_its_events_as_json() {
        let dir = tempfile::tempdir().unwrap();
        let kubeconfig = "apiVersion: v1
kind: Config
clusters:
- name: kind-a
  cluster:
    server: https://127.0.0.1:6443
users:
- name: kind-a
  user:
    token: secret
contexts:
- name: kind-a
  context:
    cluster: kind-a
    user: kind-a
current-context: kind-a
";
        let (started, windows) = tauri::async_runtime::block_on(
            TestCore::new(dir.path())
                .kubeconfig(kubeconfig)
                .mark("kind-a", Environment::Local)
                .started(),
        );
        started.set_terminal_zdotdir(None);
        started.set_terminal_program("/bin/sh".into(), vec!["-c".into(), "printf hi".into()]);
        let shell = Shell::over(
            dir,
            Arc::clone(&started),
            windows,
            tauri::test::mock_context(tauri::test::noop_assets()),
        );
        let page = shell.reload();

        let created = json!({"request": {"context": "kind-a", "label": "Terminal 1"}});
        let session = shell.send("terminal_create", page, 1, created).unwrap();
        let opened = json!({
            "request": {"id": session["id"], "cols": 80, "rows": 24},
            "channel": "__CHANNEL__:1",
        });
        assert_eq!(shell.send("shell_open", page, 2, opened), Ok(Value::Null));

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let (mut output, mut ended) = (Vec::new(), None);
        while ended.is_none() {
            assert!(std::time::Instant::now() < deadline, "the terminal ends");
            for body in shell.sent.lock().unwrap().drain(..) {
                match body {
                    InvokeResponseBody::Raw(bytes) => output.extend(bytes),
                    InvokeResponseBody::Json(json) => {
                        let event: Value = serde_json::from_str(&json).unwrap();
                        if event["state"] == "ended" {
                            ended = Some(event);
                        }
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(output, b"hi");
        assert_eq!(ended.unwrap()["end"]["reason"], "exited");
    }

    #[test]
    fn the_main_window_may_invoke_every_command_and_no_other() {
        let dir = tempfile::tempdir().unwrap();
        let (core, windows) = TestCore::new(dir.path()).core();
        #[expect(
            clippy::disallowed_methods,
            reason = "joined at once by the macro's own code, as the app's context is"
        )]
        let context = tauri::generate_context!(test = true);
        let shell = Shell::over(dir, core, windows, context);
        shell.app.add_capability(capability()).unwrap();

        for name in twigo_ipc::NAMES {
            let answered = shell.invoke(name, &[], Value::Null);
            assert!(
                answered.as_ref().is_ok_and(Value::is_number)
                    || answered.as_ref().is_err_and(|code| code == "window.gone"),
                "{name}: {answered:?}"
            );
        }
        let refused = shell.invoke("not_listed", &[], Value::Null).unwrap_err();
        assert!(
            refused
                .as_str()
                .is_some_and(|refused| refused.contains("not allowed")),
            "{refused}"
        );
    }
}
