// Without it, Windows opens a console next to the release app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(feature = "bench")]
mod bench;
mod fatal;
mod main_window;

use std::ffi::OsString;
use std::future::Future;
use std::ops::Deref;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;

use tauri::async_runtime::JoinHandle;
use tauri::ipc::{
    Channel, CommandArg, CommandItem, Invoke, InvokeError, InvokeMessage, InvokeResponseBody,
};
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Manager, RunEvent, Runtime, State, Webview, WindowEvent};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use twigo_core::{Core, PolicyFile, Window, Windows};
use twigo_ipc::{
    AccessQuery, Ack, AnswerApproval, AnswerKubeconfigOffer, ApplyPreviewed, ApplyRequest,
    ApprovalEvent, Catalog, ClusterVersion, CompareRevisions, ComparedRevisions, ContextAuth,
    DiagnosticsEntry, DiagnosticsLevel, Discovered, DownloadLogs, ErrorCode, ExecReview, Execute,
    FirstRows, Forward, ForwardEvent, ForwardId, ForwardPorts, ForwardStarted, ForwardTarget,
    Frame, GetValues, IpcError, KeyboardLayout, KubeconfigOffer, KubeconfigOfferEvent, ListBatch,
    ListQuery, ListedRows, LogBatch, LogVerbosity, Message, NewTerminal, ObjectBatch, OpenIssue,
    OpenLogs, OpenObject, OpenRelease, OpenShell, OperationEvent, PageId, Plan, PlanId,
    PlanRequest, ReleaseBatch, ReleaseListQuery, Report, ResumeForward, SEND_HEADER, SaveReport,
    SchemaQuery, SetLogLevel, SetLogSource, SetLogView, SetLogWindow, SetParts, SetReleaseView,
    SetView, SetWindow, ShellAck, ShellContainers, ShellEnvironment, ShellInput, ShellPod,
    ShellResize, Space, StartForward, StateEntry, StateSnapshot, SubscriptionId, TerminalSession,
};
use twigo_keyboard::{LayoutWatch, MainThread};
use twigo_log::{Facts, Level, Log};

/// The explicit mode's kubeconfig (ARCHITECTURE 5.5): the only source of
/// contexts, of which only `kind-*` and `kwok-*` count. Debug and bench
/// builds only.
#[cfg(any(debug_assertions, feature = "bench"))]
const EXPLICIT_KUBECONFIG: &str = "TWIGO_KUBECONFIG";

/// The name of a duty or an item that panics each time it runs, for the check
/// build that has the `inject` feature, as `TWIGO_KUBECONFIG` is for the
/// kubeconfig.
#[cfg(feature = "inject")]
const INJECTED_PANIC: &str = "TWIGO_PANIC";

/// Whether `result` reached the webview. Tauri's send succeeds for a reloaded
/// page and a closed window alike, and fails only when the event loop is gone
/// (tauri 2.12.7), so a failure is for `debug` and whoever sent stops sending.
/// A follower of a page ends with its replacement or with the page.
fn sent(channel: &str, result: tauri::Result<()>) -> bool {
    result
        .inspect_err(|error| tracing::debug!(channel, %error, "could not send to the webview"))
        .is_ok()
}

/// An async command that answers `internal.panic` where it would otherwise
/// leave the webview's promise pending for good, since Tauri answers only
/// once the command's future ends.
async fn contained<T>(command: impl Future<Output = Result<T, IpcError>>) -> Result<T, IpcError> {
    let answered = twigo_panic::contain("command", command)
        .await
        .unwrap_or_else(|_| Err(IpcError::panicked("this command")));
    if let Err(error) = &answered {
        tracing::info!(code = %error.code, "a command answered an error");
    }
    answered
}

#[tauri::command]
fn keyboard_layout_watch(
    window: Page,
    app: State<'_, App>,
    channel: Channel<KeyboardLayout>,
) -> Result<KeyboardLayout, IpcError> {
    app.core.follow_keyboard(&window, move |layout| {
        sent("the keyboard layout", channel.send(layout))
    })
}

#[tauri::command]
async fn shell_environment_watch(
    window: Page,
    app: State<'_, App>,
    channel: Channel<ShellEnvironment>,
) -> Result<ShellEnvironment, IpcError> {
    contained(async {
        Ok(app
            .core
            .follow_shell_environment(&window, move |environment| {
                sent("the shell environment", channel.send(environment))
            })
            .await)
    })
    .await
}

#[tauri::command]
async fn shell_environment_retry(app: State<'_, App>) -> Result<(), IpcError> {
    contained(async {
        app.core.retry_shell_environment().await;
        Ok(())
    })
    .await
}

/// The core and the pages of its windows.
struct App {
    core: Arc<Core>,
    windows: Windows,
}

/// The page that sent a command, by the id it names in its header: the
/// page its window shows now, else the command answers `window.gone` and
/// lands nowhere.
struct Page(Arc<Window>);

impl<'de, R: Runtime> CommandArg<'de, R> for Page {
    fn from_command(command: CommandItem<'de, R>) -> Result<Self, InvokeError> {
        let webview = command.message.webview_ref();
        let page = named_page(command.message)
            .and_then(|id| webview.state::<App>().windows.page(webview.label(), id));
        page.map(Page).map_err(InvokeError::from)
    }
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

/// Runs each command a page sends once, before its handler: Tauri sends a
/// command again over `postMessage` when its `fetch` fails, as a reload
/// fails every one in flight though the core may have received it
/// (ARCHITECTURE 2.1). A number its page sent before answers
/// `command.repeated`.
fn once<R: Runtime>(
    handler: impl Fn(Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        let message = &invoke.message;
        if message.command() == PageId::COMMAND {
            return handler(invoke);
        }
        let received = named_page(message).and_then(|page| {
            let number = named(message, SEND_HEADER, "number")?;
            let webview = message.webview_ref();
            webview
                .state::<App>()
                .windows
                .receive(page, number)
                .inspect_err(|error| {
                    tracing::debug!(
                        page = page.0,
                        command = message.command(),
                        code = %error.code,
                        "a command was refused before its handler ran"
                    );
                })
        });
        match received {
            Ok(()) => handler(invoke),
            Err(error) => {
                invoke.resolver.reject(error);
                true
            }
        }
    }
}

impl Deref for Page {
    type Target = Window;

    fn deref(&self) -> &Window {
        &self.0
    }
}

#[tauri::command]
fn page_id<R: Runtime>(webview: Webview<R>, app: State<'_, App>) -> Result<PageId, IpcError> {
    app.windows.page_id(webview.label())
}

/// The task of the core's duties, which the exit ends before the sessions.
struct Duties(JoinHandle<()>);

#[tauri::command]
async fn problems_watch(
    window: Page,
    app: State<'_, App>,
    channel: Channel<Vec<IpcError>>,
) -> Result<Vec<IpcError>, IpcError> {
    contained(async {
        Ok(app
            .core
            .follow_problems(&window, move |problems| {
                sent("the problems", channel.send(problems))
            })
            .await)
    })
    .await
}

#[tauri::command]
async fn contexts_watch(
    window: Page,
    app: State<'_, App>,
    channel: Channel<Catalog>,
) -> Result<Catalog, IpcError> {
    contained(async {
        Ok(app
            .core
            .follow_contexts(&window, move |catalog| {
                sent("the contexts", channel.send(catalog))
            })
            .await)
    })
    .await
}

#[tauri::command]
fn context_relock(app: State<'_, App>, request: String) {
    app.core.relock(&request);
}

#[tauri::command]
async fn command_plan(
    window: Page,
    app: State<'_, App>,
    request: PlanRequest,
) -> Result<Plan, IpcError> {
    contained(async { app.core.command_plan(&window, request).await }).await
}

#[tauri::command]
async fn command_execute(
    window: Page,
    app: State<'_, App>,
    request: Execute,
    channel: Channel<OperationEvent>,
) -> Result<(), IpcError> {
    contained(async {
        app.core
            .command_execute(&window, request, move |event| {
                sent("an operation's event", channel.send(event))
            })
            .await
    })
    .await
}

#[tauri::command]
async fn apply_preview(
    window: Page,
    app: State<'_, App>,
    request: ApplyRequest,
) -> Result<ApplyPreviewed, IpcError> {
    contained(async { app.core.apply_preview(&window, request).await }).await
}

#[tauri::command]
fn command_cancel(window: Page, app: State<'_, App>, request: PlanId) -> Result<(), IpcError> {
    app.core.command_cancel(&window, request);
    Ok(())
}

#[tauri::command]
async fn access_review(app: State<'_, App>, request: AccessQuery) -> Result<Vec<bool>, IpcError> {
    contained(async { app.core.access_review(request).await }).await
}

#[tauri::command]
fn spaces_list(app: State<'_, App>) -> Vec<Space> {
    app.core.spaces_list()
}

#[tauri::command]
async fn space_open(app: State<'_, App>, request: String) -> Result<Space, IpcError> {
    contained(async { app.core.space_open(&request).await }).await
}

#[tauri::command]
fn state_load(app: State<'_, App>) -> StateSnapshot {
    app.core.state_load()
}

#[tauri::command]
fn state_set(app: State<'_, App>, request: Vec<StateEntry>) -> Result<(), IpcError> {
    app.core.state_set(request)
}

#[tauri::command]
async fn cluster_version(app: State<'_, App>, request: String) -> Result<ClusterVersion, IpcError> {
    contained(async { app.core.cluster_version(&request).await }).await
}

#[tauri::command]
async fn namespaces_list(app: State<'_, App>, request: String) -> Result<Vec<String>, IpcError> {
    contained(async { app.core.namespaces(&request).await }).await
}

#[tauri::command]
async fn context_auth_watch(
    window: Page,
    app: State<'_, App>,
    request: String,
    channel: Channel<ContextAuth>,
) -> Result<ContextAuth, IpcError> {
    contained(async {
        Ok(app
            .core
            .follow_auth(&window, request, move |auth| {
                sent("the context's credentials", channel.send(auth))
            })
            .await)
    })
    .await
}

#[tauri::command]
async fn resources_watch(
    window: Page,
    app: State<'_, App>,
    request: String,
    channel: Channel<Discovered>,
) -> Result<(), IpcError> {
    contained(async {
        app.core
            .follow_resources(&window, &request, move |resources| {
                sent("the resources", channel.send(resources))
            })
            .await;
        Ok(())
    })
    .await
}

#[tauri::command]
async fn list_subscribe(
    window: Page,
    app: State<'_, App>,
    request: ListQuery,
    channel: Channel<ListBatch>,
) -> Result<SubscriptionId, IpcError> {
    contained(async {
        app.core
            .list_subscribe(&window, request, move |batch| {
                sent("a list batch", channel.send(batch))
            })
            .await
    })
    .await
}

#[tauri::command]
async fn list_query(app: State<'_, App>, request: FirstRows) -> Result<ListedRows, IpcError> {
    contained(async { app.core.list_query(request).await }).await
}

#[tauri::command]
fn list_set_window(window: Page, request: SetWindow) -> Result<(), IpcError> {
    window.list_set_window(request)
}

#[tauri::command]
async fn list_set_view(window: Page, request: SetView) -> Result<(), IpcError> {
    contained(async { window.list_set_view(request) }).await
}

#[tauri::command]
fn list_ack(window: Page, request: Ack) -> Result<(), IpcError> {
    window.list_ack(request)
}

#[tauri::command]
fn list_unsubscribe(window: Page, request: SubscriptionId) -> Result<(), IpcError> {
    window.list_unsubscribe(request)
}

#[tauri::command]
async fn helm_list_subscribe(
    window: Page,
    app: State<'_, App>,
    request: ReleaseListQuery,
    channel: Channel<ListBatch>,
) -> Result<SubscriptionId, IpcError> {
    contained(async {
        app.core
            .helm_list_subscribe(&window, request, move |batch| {
                sent("a list batch", channel.send(batch))
            })
            .await
    })
    .await
}

#[tauri::command]
async fn helm_release_open(
    window: Page,
    app: State<'_, App>,
    request: OpenRelease,
    channel: Channel<ReleaseBatch>,
) -> Result<SubscriptionId, IpcError> {
    contained(async {
        app.core
            .helm_release_open(&window, request, move |batch| {
                sent("a release batch", channel.send(batch))
            })
            .await
    })
    .await
}

#[tauri::command]
fn helm_release_set_view(window: Page, request: SetReleaseView) -> Result<(), IpcError> {
    window.helm_release_set_view(request)
}

#[tauri::command]
fn helm_release_ack(window: Page, request: Ack) -> Result<(), IpcError> {
    window.helm_release_ack(request)
}

#[tauri::command]
fn helm_release_close(window: Page, request: SubscriptionId) -> Result<(), IpcError> {
    window.helm_release_close(request)
}

#[tauri::command]
async fn helm_compare(
    app: State<'_, App>,
    request: CompareRevisions,
) -> Result<ComparedRevisions, IpcError> {
    contained(async { app.core.helm_compare(request).await }).await
}

#[tauri::command]
async fn object_open(
    window: Page,
    app: State<'_, App>,
    request: OpenObject,
    channel: Channel<ObjectBatch>,
) -> Result<SubscriptionId, IpcError> {
    contained(async {
        app.core
            .object_open(&window, request, move |batch| {
                sent("an object batch", channel.send(batch))
            })
            .await
    })
    .await
}

#[tauri::command]
fn object_set_parts(window: Page, request: SetParts) -> Result<(), IpcError> {
    window.object_set_parts(request)
}

#[tauri::command]
fn object_ack(window: Page, request: Ack) -> Result<(), IpcError> {
    window.object_ack(request)
}

#[tauri::command]
fn object_values(window: Page, request: GetValues) -> Result<Vec<Option<String>>, IpcError> {
    window.object_values(request)
}

#[tauri::command]
fn object_close(window: Page, request: SubscriptionId) -> Result<(), IpcError> {
    window.object_close(request)
}

#[tauri::command]
async fn schema_get(app: State<'_, App>, request: SchemaQuery) -> Result<String, IpcError> {
    contained(async { app.core.schema(request).await }).await
}

#[tauri::command]
async fn logs_open(
    window: Page,
    app: State<'_, App>,
    request: OpenLogs,
    channel: Channel<LogBatch>,
) -> Result<SubscriptionId, IpcError> {
    contained(async {
        app.core
            .logs_open(&window, request, move |batch| {
                sent("a logs batch", channel.send(batch))
            })
            .await
    })
    .await
}

#[tauri::command]
fn logs_set_source(window: Page, request: SetLogSource) -> Result<(), IpcError> {
    window.logs_set_source(request)
}

#[tauri::command]
fn logs_set_view(window: Page, request: SetLogView) -> Result<(), IpcError> {
    window.logs_set_view(request)
}

#[tauri::command]
fn logs_set_window(window: Page, request: SetLogWindow) -> Result<(), IpcError> {
    window.logs_set_window(request)
}

#[tauri::command]
fn logs_ack(window: Page, request: Ack) -> Result<(), IpcError> {
    window.logs_ack(request)
}

/// Asks where to save a session's lines, then has the core write them
/// there; None when the person cancels.
#[tauri::command]
async fn logs_download(
    webview: Webview,
    window: Page,
    request: DownloadLogs,
) -> Result<Option<String>, IpcError> {
    contained(async {
        let name = window.logs_file_name(request.id)?;
        let Some(path) = save_path(&webview, name, ("Logs", &["log", "txt"])).await? else {
            return Ok(None);
        };
        window.logs_write(request, &path).await?;
        Ok(Some(path.display().to_string()))
    })
    .await
}

/// None when the person cancels the dialog.
async fn save_path(
    webview: &Webview,
    name: String,
    filter: (&str, &[&str]),
) -> Result<Option<PathBuf>, IpcError> {
    let (answer, picked) = tokio::sync::oneshot::channel();
    webview
        .dialog()
        .file()
        .set_parent(&webview.window())
        .set_file_name(name)
        .add_filter(filter.0, filter.1)
        .save_file(move |picked| {
            // Once the command is dropped, nothing waits for the answer.
            let _ = answer.send(picked);
        });
    let picked = picked.await.map_err(|error| {
        IpcError::new(
            ErrorCode::FileDialogFailed,
            format!("the save dialog failed: {error}"),
        )
    })?;
    picked
        .map(|picked| {
            picked.into_path().map_err(|error| {
                IpcError::new(
                    ErrorCode::FileNotLocal,
                    format!("Twigo saves only to a file on this computer: {error}"),
                )
            })
        })
        .transpose()
}

#[tauri::command]
fn logs_close(window: Page, request: SubscriptionId) -> Result<(), IpcError> {
    window.logs_close(request)
}

#[tauri::command]
async fn shell_containers(
    app: State<'_, App>,
    request: ShellPod,
) -> Result<ShellContainers, IpcError> {
    contained(async { app.core.shell_containers(request).await }).await
}

#[tauri::command]
async fn shell_open(
    window: Page,
    request: OpenShell,
    channel: Channel<InvokeResponseBody>,
) -> Result<(), IpcError> {
    contained(async {
        window
            .shell_open(request, move |message| {
                let body = match message.frame() {
                    Ok(Frame::Json(json)) => InvokeResponseBody::Json(json),
                    Ok(Frame::Raw(bytes)) => InvokeResponseBody::Raw(bytes),
                    Err(error) => return sent("a shell frame", Err(error.into())),
                };
                sent("a shell frame", channel.send(body))
            })
            .await
    })
    .await
}

#[tauri::command]
async fn shell_input(window: Page, request: ShellInput) -> Result<(), IpcError> {
    contained(async { window.shell_input(request).await }).await
}

#[tauri::command]
fn shell_resize(window: Page, request: ShellResize) -> Result<(), IpcError> {
    window.shell_resize(request)
}

#[tauri::command]
fn shell_ack(window: Page, request: ShellAck) -> Result<(), IpcError> {
    window.shell_ack(request)
}

#[tauri::command]
async fn terminal_create(
    window: Page,
    app: State<'_, App>,
    request: NewTerminal,
) -> Result<TerminalSession, IpcError> {
    contained(async { app.core.terminal_create(&window, request).await }).await
}

#[tauri::command]
fn kubeconfig_offers_watch(
    window: Page,
    app: State<'_, App>,
    channel: Channel<KubeconfigOfferEvent>,
) -> Result<Vec<KubeconfigOffer>, IpcError> {
    Ok(app.core.follow_kubeconfig_offers(&window, move |event| {
        sent("a kubeconfig offer", channel.send(event))
    }))
}

#[tauri::command]
async fn kubeconfig_offer_answer(
    window: Page,
    app: State<'_, App>,
    request: AnswerKubeconfigOffer,
) -> Result<(), IpcError> {
    contained(async { app.core.answer_kubeconfig_offer(&window, request).await }).await
}

#[tauri::command]
fn shell_close(window: Page, request: SubscriptionId) -> Result<(), IpcError> {
    window.shell_close(request)
}

#[tauri::command]
async fn context_sign_in(app: State<'_, App>, request: String) -> Result<(), IpcError> {
    contained(async { app.core.sign_in(&request).await }).await
}

#[tauri::command]
async fn context_sign_in_cancel(app: State<'_, App>, request: String) -> Result<(), IpcError> {
    contained(async { app.core.cancel_sign_in(&request).await }).await
}

#[tauri::command]
async fn exec_review(app: State<'_, App>) -> Result<ExecReview, IpcError> {
    contained(async { Ok(app.core.review().await) }).await
}

#[tauri::command]
fn exec_trust(app: State<'_, App>, request: Vec<String>) -> Result<(), IpcError> {
    app.core.trust_plugins(request)
}

#[tauri::command]
fn approvals_watch(
    window: Page,
    app: State<'_, App>,
    channel: Channel<ApprovalEvent>,
) -> Result<(), IpcError> {
    app.core.follow_approvals(&window, move |event| {
        sent("an approval's ask", channel.send(event))
    });
    Ok(())
}

#[tauri::command]
fn approval_answer(
    window: Page,
    app: State<'_, App>,
    request: AnswerApproval,
) -> Result<(), IpcError> {
    app.core.answer_approval(&window, request)
}

#[tauri::command]
async fn forward_ports(
    app: State<'_, App>,
    request: ForwardTarget,
) -> Result<ForwardPorts, IpcError> {
    contained(async { app.core.forward_ports(request).await }).await
}

#[tauri::command]
async fn forward_start(
    app: State<'_, App>,
    request: StartForward,
) -> Result<ForwardStarted, IpcError> {
    contained(async { app.core.forward_start(request).await }).await
}

#[tauri::command]
async fn forward_stop(app: State<'_, App>, request: ForwardId) -> Result<(), IpcError> {
    contained(async { app.core.forward_stop(request).await }).await
}

#[tauri::command]
async fn forward_resume(
    app: State<'_, App>,
    request: ResumeForward,
) -> Result<ForwardStarted, IpcError> {
    contained(async { app.core.forward_resume(request).await }).await
}

#[tauri::command]
async fn forward_remove(app: State<'_, App>, request: ForwardId) -> Result<(), IpcError> {
    contained(async { app.core.forward_remove(request).await }).await
}

#[tauri::command]
fn forwards_watch(
    window: Page,
    app: State<'_, App>,
    channel: Channel<ForwardEvent>,
) -> Result<Vec<Forward>, IpcError> {
    Ok(app.core.follow_forwards(&window, move |event| {
        sent("a forward's change", channel.send(event))
    }))
}

#[tauri::command]
fn url_open(handle: AppHandle, request: String) -> Result<(), IpcError> {
    let url = twigo_core::openable_url(&request)?;
    handle
        .opener()
        .open_url(url, None::<&str>)
        .map_err(|error| {
            IpcError::new(
                ErrorCode::LinkOpenFailed,
                format!("could not open {request}: {error}"),
            )
        })
}

/// Writes what the webview caught, or did not, to the diagnostics log under
/// the target `twigo::webview`, which the default filter's `twigo=info` covers.
#[tauri::command]
fn diagnostics_log(webview: Webview, request: DiagnosticsEntry) {
    let DiagnosticsEntry {
        level,
        message,
        stack,
        source,
    } = request;
    let (window, stack) = (webview.label(), stack.as_deref());
    match level {
        DiagnosticsLevel::Error => {
            tracing::error!(target: "twigo::webview", window, source, stack, "{message}");
        }
        DiagnosticsLevel::Warn => {
            tracing::warn!(target: "twigo::webview", window, source, stack, "{message}");
        }
        DiagnosticsLevel::Info => {
            tracing::info!(target: "twigo::webview", window, source, stack, "{message}");
        }
    }
}

/// Shows the current log file in the file manager. The opener plugin's own
/// command stays out of the webview's reach, as `url_open` leaves it.
#[tauri::command]
fn log_reveal(handle: AppHandle, log: State<'_, Log>) -> Result<(), IpcError> {
    handle
        .opener()
        .reveal_item_in_dir(log.path())
        .map_err(|error| {
            IpcError::new(
                ErrorCode::FileUnrevealed,
                format!("could not show the log file: {error}"),
            )
        })
}

#[tauri::command]
fn log_level_set(log: State<'_, Log>, request: SetLogLevel) {
    log.set_level(match request.level {
        LogVerbosity::Info => Level::INFO,
        LogVerbosity::Debug => Level::DEBUG,
        LogVerbosity::Trace => Level::TRACE,
    });
}

#[tauri::command]
async fn report_problem(app: State<'_, App>, log: State<'_, Log>) -> Result<Report, IpcError> {
    contained(async { Ok(app.core.report(log.facts(), &log.files()).await) }).await
}

/// Twigo builds the link, so it goes through no `openable_url` check.
#[tauri::command]
async fn report_open_issue(
    handle: AppHandle,
    app: State<'_, App>,
    log: State<'_, Log>,
    request: OpenIssue,
) -> Result<(), IpcError> {
    contained(async {
        let url = app
            .core
            .report_issue(log.facts(), &log.files(), request)
            .await;
        handle
            .opener()
            .open_url(url, None::<&str>)
            .map_err(|error| {
                IpcError::new(
                    ErrorCode::LinkOpenFailed,
                    format!("could not open the new-issue form: {error}"),
                )
            })
    })
    .await
}

#[tauri::command]
async fn report_save(webview: Webview, request: SaveReport) -> Result<Option<String>, IpcError> {
    contained(async {
        let name = twigo_core::report::file_name();
        let Some(path) = save_path(&webview, name, ("Report", &["txt"])).await? else {
            return Ok(None);
        };
        twigo_core::report::write(&request.text, &path).await?;
        Ok(Some(path.display().to_string()))
    })
    .await
}

fn explicit_kubeconfig() -> Option<PathBuf> {
    #[cfg(any(debug_assertions, feature = "bench"))]
    if let Some(file) = std::env::var_os(EXPLICIT_KUBECONFIG).filter(|v| !v.is_empty()) {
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
    #[expect(
        clippy::disallowed_methods,
        reason = "joined at once by the macro's own code: a panic of the thread that makes the context ends the process with exit 101"
    )]
    let context = tauri::generate_context!();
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
                app.manage(Log::start(&app.path().app_log_dir()?, &facts));
                let main = MainThread::new().ok_or("Tauri ran setup off the main thread")?;
                let (core, windows) = Core::new(
                    &app.path().app_data_dir()?,
                    &app.path().app_cache_dir()?,
                    &PolicyFile::default_path(),
                    LayoutWatch::start(main),
                );
                fatal.ready(app.handle(), &core);
                app.manage(App {
                    core: Arc::clone(&core),
                    windows,
                });
                // Before the duties, so that the fatal path of one that panics
                // at once finds the window to ask in.
                main_window::build(app)?;
                #[expect(clippy::disallowed_methods, reason = "the supervisor's own task: `Core::start` contains its first step and `Supervisor::run` takes the fatal path on its own panic; the exit aborts it")]
                app.manage(Duties(tauri::async_runtime::spawn(core.start(
                    explicit_kubeconfig(),
                    Some(twigo_netmon::Watch::start),
                    {
                        let fatal = fatal.clone();
                        move |why| fatal.run(&why.to_string())
                    },
                ))));
                Ok(())
            }
        })
        .invoke_handler(fatal.guarded_handler(once(tauri::generate_handler![
            page_id,
            keyboard_layout_watch,
            shell_environment_watch,
            shell_environment_retry,
            contexts_watch,
            problems_watch,
            context_relock,
            command_plan,
            command_execute,
            command_cancel,
            apply_preview,
            access_review,
            spaces_list,
            space_open,
            state_load,
            state_set,
            cluster_version,
            namespaces_list,
            context_auth_watch,
            resources_watch,
            list_subscribe,
            list_query,
            list_set_window,
            list_set_view,
            list_ack,
            list_unsubscribe,
            helm_list_subscribe,
            helm_release_open,
            helm_release_set_view,
            helm_release_ack,
            helm_release_close,
            helm_compare,
            object_open,
            object_set_parts,
            object_ack,
            object_values,
            object_close,
            schema_get,
            logs_open,
            logs_set_source,
            logs_set_view,
            logs_set_window,
            logs_ack,
            logs_download,
            logs_close,
            shell_containers,
            shell_open,
            shell_input,
            shell_resize,
            shell_ack,
            shell_close,
            terminal_create,
            kubeconfig_offers_watch,
            kubeconfig_offer_answer,
            context_sign_in,
            context_sign_in_cancel,
            exec_review,
            exec_trust,
            approvals_watch,
            approval_answer,
            forward_ports,
            forward_start,
            forward_stop,
            forward_resume,
            forward_remove,
            forwards_watch,
            url_open,
            diagnostics_log,
            log_reveal,
            log_level_set,
            report_problem,
            report_open_issue,
            report_save,
        ])))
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
            app.state::<Duties>().0.abort();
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::{Value, json};
    use tauri::test::MockRuntime;

    use super::*;

    #[tokio::test]
    async fn an_async_command_that_panics_answers_internal_panic() {
        let answered: Result<u8, IpcError> = contained(async { panic!("a command's bug") }).await;
        assert_eq!(answered.unwrap_err().code, ErrorCode::InternalPanic);
        assert_eq!(contained(async { Ok(3) }).await.unwrap(), 3);
        let refused: Result<u8, IpcError> =
            contained(async { Err(IpcError::new(ErrorCode::SpaceNotFound, "no")) }).await;
        assert_eq!(refused.unwrap_err().code, ErrorCode::SpaceNotFound);
    }

    #[tokio::test]
    async fn a_command_that_answers_an_error_leaves_one_line_of_the_commands_with_its_code_and_none_of_its_words()
     {
        let events = twigo_log::capture();
        let refused: Result<u8, IpcError> = contained(async {
            Err(IpcError::new(
                ErrorCode::ServerInvalid,
                r#"Invalid value: "hunter2""#,
            ))
        })
        .await;
        assert!(refused.is_err());
        assert_eq!(contained(async { Ok(3) }).await.unwrap(), 3);
        let lines = events.lines();
        let [event] = &lines[..] else {
            panic!("one event for one error: {lines:?}");
        };
        assert_eq!(event["target"], "twigo");
        assert_eq!(event["fields"]["code"], "server.invalid");
        assert!(!event.to_string().contains("hunter2"), "{event}");
    }

    #[tauri::command]
    fn landed(_window: Page) {}

    #[tauri::command]
    fn counted(runs: State<'_, AtomicUsize>) {
        runs.fetch_add(1, Ordering::Relaxed);
    }

    struct Shell {
        _dir: tempfile::TempDir,
        app: tauri::App<MockRuntime>,
        webview: tauri::WebviewWindow<MockRuntime>,
    }

    impl Shell {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let (core, windows) = Core::new(
                dir.path(),
                &dir.path().join("cache"),
                &dir.path().join("policy.json"),
                Err(twigo_keyboard::Error::Unavailable("no keyboard".to_owned())),
            );
            let app = tauri::test::mock_builder()
                .invoke_handler(once(tauri::generate_handler![page_id, landed, counted]))
                .build(tauri::test::mock_context(tauri::test::noop_assets()))
                .unwrap();
            app.manage(App { core, windows });
            app.manage(AtomicUsize::new(0));
            let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
                .build()
                .unwrap();
            Self {
                _dir: dir,
                app,
                webview,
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
                body: tauri::ipc::InvokeBody::default(),
                headers: map,
                invoke_key: tauri::test::INVOKE_KEY.to_owned(),
            };
            tauri::test::get_ipc_response(&self.webview, request)
                .map(|body| body.deserialize().unwrap())
                .map_err(|error| error["code"].clone())
        }

        fn send(&self, command: &str, page: PageId, number: u64) -> Result<Value, Value> {
            self.invoke(
                command,
                &[
                    (PageId::HEADER, page.0.to_string()),
                    (SEND_HEADER, number.to_string()),
                ],
            )
        }

        fn runs(&self) -> usize {
            self.app.state::<AtomicUsize>().load(Ordering::Relaxed)
        }
    }

    #[test]
    fn a_command_lands_only_in_the_page_its_header_names() {
        let shell = Shell::new();
        let before = shell.reload();
        let now = shell.reload();

        assert_eq!(shell.send("landed", now, 1), Ok(Value::Null));
        let gone = Err(json!("window.gone"));
        assert_eq!(shell.send("landed", before, 1), gone);
        assert_eq!(
            shell.invoke("landed", &[(SEND_HEADER, "2".to_owned())]),
            gone
        );
        let unparsed = [
            (PageId::HEADER, "main".to_owned()),
            (SEND_HEADER, "3".to_owned()),
        ];
        assert_eq!(shell.invoke("landed", &unparsed), gone);
    }

    #[test]
    fn a_command_runs_once_per_send_whatever_order_its_copies_come_in() {
        let shell = Shell::new();
        let page = shell.reload();
        let repeated = Err(json!("command.repeated"));

        assert_eq!(shell.send("counted", page, 1), Ok(Value::Null));
        assert_eq!(shell.send("counted", page, 1), repeated);
        assert_eq!(shell.runs(), 1);

        for number in [4, 2, 3] {
            assert_eq!(shell.send("counted", page, number), Ok(Value::Null));
        }
        for number in [3, 2, 4] {
            assert_eq!(shell.send("counted", page, number), repeated);
        }
        assert_eq!(shell.runs(), 4);
    }

    #[test]
    fn a_page_that_ended_is_still_held_to_what_it_sent_and_the_next_numbers_from_1() {
        let shell = Shell::new();
        let ended = shell.reload();
        assert_eq!(shell.send("counted", ended, 1), Ok(Value::Null));
        let next = shell.reload();

        assert_eq!(
            shell.send("counted", ended, 1),
            Err(json!("command.repeated"))
        );
        assert_eq!(shell.send("counted", ended, 2), Ok(Value::Null));
        assert_eq!(shell.send("counted", next, 1), Ok(Value::Null));
        assert_eq!(shell.runs(), 3);
    }

    #[test]
    fn a_command_of_a_page_whose_record_went_answers_window_gone_and_does_not_run() {
        let shell = Shell::new();
        let first = shell.reload();
        assert_eq!(shell.send("counted", first, 1), Ok(Value::Null));
        for _ in 0..9 {
            shell.reload();
        }

        assert_eq!(shell.send("counted", first, 1), Err(json!("window.gone")));
        assert_eq!(shell.send("counted", first, 2), Err(json!("window.gone")));
        assert_eq!(shell.runs(), 1);
    }

    #[test]
    fn every_command_but_page_id_names_its_number() {
        let shell = Shell::new();
        let page = shell.reload();

        let unnumbered = [(PageId::HEADER, page.0.to_string())];
        assert_eq!(
            shell.invoke("counted", &unnumbered),
            Err(json!("window.gone"))
        );
        assert_eq!(shell.runs(), 0);
        assert_eq!(shell.invoke("page_id", &[]), Ok(json!(page.0)));
    }
}
