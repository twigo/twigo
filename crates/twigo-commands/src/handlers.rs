//! The handler of every command. A watch binds its sink to a follower of
//! the core's; the rest call the core, its page or the host.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use twigo_core::Window;
use twigo_ipc::command::{
    AccessReview, AgentsWatch, ApplyPreview, ApprovalAnswerSend, ApprovalsWatch, AttentionAck,
    AttentionClose, AttentionOpen, AttentionQueryOnce, ClusterVersionGet, CommandCancel,
    CommandExecute, CommandPlan, ContextAuthWatch, ContextRelock, ContextRetry, ContextSignIn,
    ContextSignInCancel, ContextsWatch, DebugContainersGet, DiagnosticsLog, DraftDismiss,
    DraftOpen, ExecReviewGet, ExecTrust, ExtensionActionForm, ExtensionInstall,
    ExtensionPreviewGet, ExtensionRemove, ExtensionsRefresh, ExtensionsReveal, ExtensionsWatch,
    ForwardPortsGet, ForwardRemove, ForwardResume, ForwardStart, ForwardStop, ForwardsWatch,
    HelmCompare, HelmListSubscribe, HelmReleaseAck, HelmReleaseClose, HelmReleaseOpen,
    HelmReleaseSetView, KeybindingsWatch, KeyboardLayoutWatch, KindsCount,
    KubeconfigOfferAnswerSend, KubeconfigOffersWatch, ListAck, ListQueryOnce, ListSetView,
    ListSetWindow, ListSubscribe, ListUnsubscribe, LogLevelSet, LogReveal, LogsAck, LogsClose,
    LogsDownload, LogsOpen, LogsSetSource, LogsSetView, LogsSetWindow, McpAskDismiss,
    McpClientForget, McpClientMake, McpClientsGet, McpGrantWithdraw, NamespacesList, ObjectAck,
    ObjectClose, ObjectOpen, ObjectSetParts, ObjectValues, ProblemsWatch, ReportOpenIssue,
    ReportProblem, ReportSave, ResourcesWatch, RevisionsCompare, RevisionsGet, RollbackPreview,
    SchemaGet, SettingsWatch, ShellAcknowledge, ShellClose, ShellContainersGet,
    ShellEnvironmentRetry, ShellEnvironmentWatch, ShellOpen, ShellSendInput, ShellSetSize,
    SpaceClose, SpaceOpen, SpacesList, StateLoad, StateSet, TerminalCreate, TroubleWatch, UrlOpen,
    UserFileReveal, UserFileSave, UserFileWatch,
};
use twigo_ipc::{
    DiagnosticsEntry, DiagnosticsLevel, ErrorCode, IpcError, LogVerbosity, McpClientMade,
};
use twigo_log::Level;

use crate::{Answer, Cx, Filter, Handler, Sink};

/// Commands of a page's own item that answer now: its window, its view, an
/// acknowledgement or its close.
macro_rules! of_the_page {
    ($($command:ty => $method:ident),* $(,)?) => {$(
        impl Handler for $command {
            type Page = Arc<Window>;

            fn run(
                _: &Cx<'_>,
                window: Arc<Window>,
                request: Self::Request,
                _: Sink<Self::Message>,
            ) -> Answer<Self::Response> {
                Answer::Now(window.$method(request))
            }
        }
    )*};
}

of_the_page! {
    ListSetWindow => list_set_window,
    ListAck => list_ack,
    ListUnsubscribe => list_unsubscribe,
    HelmReleaseSetView => helm_release_set_view,
    HelmReleaseAck => helm_release_ack,
    HelmReleaseClose => helm_release_close,
    ObjectSetParts => object_set_parts,
    ObjectAck => object_ack,
    ObjectValues => object_values,
    ObjectClose => object_close,
    AttentionAck => attention_ack,
    AttentionClose => attention_close,
    LogsSetSource => logs_set_source,
    LogsSetView => logs_set_view,
    LogsSetWindow => logs_set_window,
    LogsAck => logs_ack,
    LogsClose => logs_close,
    ShellSetSize => shell_resize,
    ShellAcknowledge => shell_ack,
    ShellClose => shell_close,
}

/// Commands bound to no page that the core answers later.
macro_rules! of_the_core {
    ($($command:ty => $method:ident),* $(,)?) => {$(
        impl Handler for $command {
            type Page = ();

            fn run(
                cx: &Cx<'_>,
                (): (),
                request: Self::Request,
                _: Sink<Self::Message>,
            ) -> Answer<Self::Response> {
                let core = Arc::clone(cx.core);
                Answer::later(async move { core.$method(request).await })
            }
        }
    )*};
}

of_the_core! {
    AccessReview => access_review,
    ListQueryOnce => list_query,
    KindsCount => kinds_count,
    AttentionQueryOnce => attention_query,
    HelmCompare => helm_compare,
    RevisionsGet => revisions_get,
    RevisionsCompare => revisions_compare,
    SchemaGet => schema,
    UserFileSave => user_file_save,
    ShellContainersGet => shell_containers,
    DebugContainersGet => debug_containers,
    ForwardPortsGet => forward_ports,
    ForwardStart => forward_start,
    ForwardStop => forward_stop,
    ForwardResume => forward_resume,
    ForwardRemove => forward_remove,
    ExtensionInstall => extension_install,
    ExtensionRemove => extension_remove,
    ExtensionPreviewGet => extension_preview,
    ExtensionActionForm => extension_action_form,
}

/// Commands bound to no page that the core answers later for a context it
/// names.
macro_rules! of_a_context {
    ($($command:ty => $method:ident),* $(,)?) => {$(
        impl Handler for $command {
            type Page = ();

            fn run(
                cx: &Cx<'_>,
                (): (),
                context: String,
                _: Sink<Self::Message>,
            ) -> Answer<Self::Response> {
                let core = Arc::clone(cx.core);
                Answer::later(async move { core.$method(&context).await })
            }
        }
    )*};
}

of_a_context! {
    SpaceOpen => space_open,
    SpaceClose => space_close,
    ClusterVersionGet => cluster_version,
    NamespacesList => namespaces,
    ContextRetry => retry,
    ContextSignIn => sign_in,
    ContextSignInCancel => cancel_sign_in,
}

impl Handler for SpacesList {
    type Page = ();

    fn run(cx: &Cx<'_>, (): (), (): (), _: Sink<Self::Message>) -> Answer<Self::Response> {
        Answer::Now(Ok(cx.core.spaces_list()))
    }
}

impl Handler for ContextsWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        (): (),
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            Ok(core
                .follow_contexts(&window, move |catalog| sink.send(catalog))
                .await)
        })
    }
}

impl Handler for ProblemsWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        (): (),
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            Ok(core
                .follow_problems(&window, move |problems| sink.send(problems))
                .await)
        })
    }
}

impl Handler for UserFileWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        file: Self::Request,
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            Ok(core
                .follow_user_file(&window, file, move |text| sink.send(text))
                .await)
        })
    }
}

/// Shows `path`, which is `what`, in the file manager.
fn reveal(cx: &Cx<'_>, path: &Path, what: &str) -> Result<(), IpcError> {
    cx.host.reveal(path).map_err(|error| {
        IpcError::new(
            ErrorCode::FileUnrevealed,
            format!("could not show {what}: {error}"),
        )
    })
}

/// Shows a user file, or its directory, in the file manager.
impl Handler for UserFileReveal {
    type Page = ();

    fn run(
        cx: &Cx<'_>,
        (): (),
        file: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let path = cx.core.user_file_to_reveal(file);
        Answer::Now(reveal(cx, &path, "the file"))
    }
}

impl Handler for ExtensionsRefresh {
    type Page = ();

    fn run(cx: &Cx<'_>, (): (), (): (), _: Sink<Self::Message>) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move { core.extensions_refresh().await })
    }
}

/// Shows an extension's folder, or the folder of them all, in the file
/// manager.
impl Handler for ExtensionsReveal {
    type Page = ();

    fn run(
        cx: &Cx<'_>,
        (): (),
        name: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        Answer::Now(
            cx.core
                .extensions_to_reveal(name.as_deref())
                .and_then(|path| reveal(cx, &path, "the folder")),
        )
    }
}

impl Handler for ExtensionsWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        (): (),
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            Ok(core
                .follow_extensions(&window, move |installed| sink.send(installed))
                .await)
        })
    }
}

impl Handler for SettingsWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        (): (),
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            Ok(core
                .follow_settings(&window, move |settings| sink.send(settings))
                .await)
        })
    }
}

impl Handler for KeybindingsWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        (): (),
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            Ok(core
                .follow_keybindings(&window, move |file| sink.send(file))
                .await)
        })
    }
}

impl Handler for ContextRelock {
    type Page = ();

    fn run(cx: &Cx<'_>, (): (), context: String, _: Sink<Self::Message>) -> Answer<Self::Response> {
        cx.core.relock(&context);
        Answer::Now(Ok(()))
    }
}

impl Handler for CommandPlan {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move { core.command_plan(&window, request).await })
    }
}

impl Handler for CommandExecute {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            core.command_execute(&window, request, move |event| sink.send(event))
                .await
        })
    }
}

impl Handler for CommandCancel {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        cx.core.command_cancel(&window, request);
        Answer::Now(Ok(()))
    }
}

impl Handler for ApplyPreview {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move { core.apply_preview(&window, request).await })
    }
}

impl Handler for RollbackPreview {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move { core.rollback_preview(&window, request).await })
    }
}

impl Handler for ResourcesWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        space: String,
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            core.follow_resources(&window, &space, move |resources| sink.send(resources))
                .await;
            Ok(())
        })
    }
}

impl Handler for TroubleWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        query: Self::Request,
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            core.follow_trouble(&window, query, move |troubles| sink.send(troubles))
                .await;
            Ok(())
        })
    }
}

impl Handler for ListSubscribe {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            core.list_subscribe(&window, request, move |batch| sink.send(batch))
                .await
        })
    }
}

/// Later, so that a text filter's regex compiles off the transport's thread;
/// the view's number keeps the newest whatever order two views arrive in.
impl Handler for ListSetView {
    type Page = Arc<Window>;

    fn run(
        _: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        Answer::later(async move { window.list_set_view(request) })
    }
}

impl Handler for ObjectOpen {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            core.object_open(&window, request, move |batch| sink.send(batch))
                .await
        })
    }
}

impl Handler for AttentionOpen {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            core.attention_open(&window, request, move |batch| sink.send(batch))
                .await
        })
    }
}

impl Handler for HelmListSubscribe {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            core.helm_list_subscribe(&window, request, move |batch| sink.send(batch))
                .await
        })
    }
}

impl Handler for HelmReleaseOpen {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            core.helm_release_open(&window, request, move |batch| sink.send(batch))
                .await
        })
    }
}

impl Handler for LogsOpen {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            core.logs_open(&window, request, move |batch| sink.send(batch))
                .await
        })
    }
}

/// Asks where to save a session's lines, then has the core write them
/// there; None when the person cancels.
impl Handler for LogsDownload {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let (host, label) = (Arc::clone(cx.host), cx.label.to_owned());
        Answer::later(async move {
            let name = window.logs_file_name(request.id)?;
            let filter = Filter {
                name: "Logs",
                extensions: &["log", "txt"],
            };
            let Some(path) = host.save_path(&label, name, filter).await? else {
                return Ok(None);
            };
            window.logs_write(request, &path).await?;
            Ok(Some(path.display().to_string()))
        })
    }
}

impl Handler for KeyboardLayoutWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        (): (),
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        Answer::Now(
            cx.core
                .follow_keyboard(&window, move |layout| sink.send(layout)),
        )
    }
}

impl Handler for StateLoad {
    type Page = ();

    fn run(cx: &Cx<'_>, (): (), (): (), _: Sink<Self::Message>) -> Answer<Self::Response> {
        Answer::Now(Ok(cx.core.state_load()))
    }
}

impl Handler for StateSet {
    type Page = ();

    fn run(
        cx: &Cx<'_>,
        (): (),
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        Answer::Now(cx.core.state_set(request))
    }
}

impl Handler for ShellEnvironmentWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        (): (),
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            Ok(core
                .follow_shell_environment(&window, move |environment| sink.send(environment))
                .await)
        })
    }
}

impl Handler for ShellEnvironmentRetry {
    type Page = ();

    fn run(cx: &Cx<'_>, (): (), (): (), _: Sink<Self::Message>) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            core.retry_shell_environment().await;
            Ok(())
        })
    }
}

impl Handler for ContextAuthWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        context: String,
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move {
            Ok(core
                .follow_auth(&window, context, move |auth| sink.send(auth))
                .await)
        })
    }
}

impl Handler for ExecReviewGet {
    type Page = ();

    fn run(cx: &Cx<'_>, (): (), (): (), _: Sink<Self::Message>) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move { Ok(core.review().await) })
    }
}

impl Handler for ExecTrust {
    type Page = ();

    fn run(
        cx: &Cx<'_>,
        (): (),
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        Answer::Now(cx.core.trust_plugins(request))
    }
}

impl Handler for ApprovalsWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        (): (),
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        cx.core
            .follow_approvals(&window, move |event| sink.send(event));
        Answer::Now(Ok(()))
    }
}

impl Handler for ApprovalAnswerSend {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        Answer::Now(cx.core.answer_approval(&window, request))
    }
}

impl Handler for UrlOpen {
    type Page = ();

    fn run(cx: &Cx<'_>, (): (), url: String, _: Sink<Self::Message>) -> Answer<Self::Response> {
        Answer::Now(twigo_core::openable_url(&url).and_then(|openable| {
            cx.host.open_url(&openable).map_err(|error| {
                IpcError::new(
                    ErrorCode::LinkOpenFailed,
                    format!("could not open {url}: {error}"),
                )
            })
        }))
    }
}

/// Writes what the webview caught, or did not, to the diagnostics log under
/// the target `twigo::webview`, which the default filter's `twigo=info`
/// covers.
impl Handler for DiagnosticsLog {
    type Page = ();

    fn run(
        cx: &Cx<'_>,
        (): (),
        request: DiagnosticsEntry,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let DiagnosticsEntry {
            level,
            message,
            stack,
            source,
        } = request;
        let (window, stack) = (cx.label, stack.as_deref());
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
        Answer::Now(Ok(()))
    }
}

/// Shows the current log file in the file manager.
impl Handler for LogReveal {
    type Page = ();

    fn run(cx: &Cx<'_>, (): (), (): (), _: Sink<Self::Message>) -> Answer<Self::Response> {
        Answer::Now(reveal(cx, cx.log.path(), "the log file"))
    }
}

impl Handler for LogLevelSet {
    type Page = ();

    fn run(
        cx: &Cx<'_>,
        (): (),
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        cx.log.set_level(match request.level {
            LogVerbosity::Info => Level::INFO,
            LogVerbosity::Debug => Level::DEBUG,
            LogVerbosity::Trace => Level::TRACE,
        });
        Answer::Now(Ok(()))
    }
}

impl Handler for ReportProblem {
    type Page = ();

    fn run(cx: &Cx<'_>, (): (), (): (), _: Sink<Self::Message>) -> Answer<Self::Response> {
        let (core, log) = (Arc::clone(cx.core), Arc::clone(cx.log));
        Answer::later(async move { Ok(core.report(log.facts(), &log.files()).await) })
    }
}

/// Twigo builds the link, so it goes through no `openable_url` check.
impl Handler for ReportOpenIssue {
    type Page = ();

    fn run(
        cx: &Cx<'_>,
        (): (),
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let (core, log, host) = (Arc::clone(cx.core), Arc::clone(cx.log), Arc::clone(cx.host));
        Answer::later(async move {
            let url = core.report_issue(log.facts(), &log.files(), request).await;
            host.open_url(&url).map_err(|error| {
                IpcError::new(
                    ErrorCode::LinkOpenFailed,
                    format!("could not open the new-issue form: {error}"),
                )
            })
        })
    }
}

impl Handler for ReportSave {
    type Page = ();

    fn run(
        cx: &Cx<'_>,
        (): (),
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let (host, label) = (Arc::clone(cx.host), cx.label.to_owned());
        Answer::later(async move {
            let name = twigo_core::report::file_name();
            let filter = Filter {
                name: "Report",
                extensions: &["txt"],
            };
            let Some(path) = host.save_path(&label, name, filter).await? else {
                return Ok(None);
            };
            twigo_core::report::write(&request.text, &path).await?;
            Ok(Some(path.display().to_string()))
        })
    }
}

impl Handler for ShellOpen {
    type Page = Arc<Window>;

    fn run(
        _: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        Answer::later(async move {
            window
                .shell_open(request, move |message| sink.send(message))
                .await
        })
    }
}

impl Handler for ShellSendInput {
    type Page = Arc<Window>;

    fn run(
        _: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        Answer::later(async move { window.shell_input(request).await })
    }
}

impl Handler for TerminalCreate {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move { core.terminal_create(&window, request).await })
    }
}

impl Handler for AgentsWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        (): (),
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        cx.core
            .follow_agents(&window, move |event| sink.send(event));
        Answer::Now(Ok(()))
    }
}

/// Bound to the page, so that a page that has ended opens no space.
impl Handler for DraftOpen {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        _: Arc<Window>,
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move { core.draft_open(request).await })
    }
}

impl Handler for DraftDismiss {
    type Page = ();

    fn run(
        cx: &Cx<'_>,
        (): (),
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        cx.core.end_draft(request);
        Answer::Now(Ok(()))
    }
}

impl Handler for KubeconfigOffersWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        (): (),
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        Answer::Now(Ok(cx
            .core
            .follow_kubeconfig_offers(&window, move |event| sink.send(event))))
    }
}

impl Handler for KubeconfigOfferAnswerSend {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move { core.answer_kubeconfig_offer(&window, request).await })
    }
}

impl Handler for ForwardsWatch {
    type Page = Arc<Window>;

    fn run(
        cx: &Cx<'_>,
        window: Arc<Window>,
        (): (),
        mut sink: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        Answer::Now(Ok(cx
            .core
            .follow_forwards(&window, move |event| sink.send(event))))
    }
}

impl Handler for McpClientsGet {
    type Page = ();

    fn run(cx: &Cx<'_>, (): (), (): (), _: Sink<Self::Message>) -> Answer<Self::Response> {
        let core = Arc::clone(cx.core);
        Answer::later(async move { core.mcp_clients().await })
    }
}

impl Handler for McpClientMake {
    type Page = ();

    fn run(
        cx: &Cx<'_>,
        (): (),
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        Answer::Now(binary().and_then(|binary| {
            let id = cx.core.mcp_client_make(&request.label)?;
            let snippets = twigo_mcp::snippets(&binary, &id);
            Ok(McpClientMade { id, snippets })
        }))
    }
}

/// The path an agent's launch command runs, read before a client is made so
/// that none is made without it.
fn binary() -> Result<String, IpcError> {
    let unknown = || {
        IpcError::new(
            ErrorCode::McpBinaryUnknown,
            "Twigo could not read where its own binary is, which an agent runs, so it made no client",
        )
    };
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|_| unknown())?;
    let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from);
    let appdir = std::env::var_os("APPDIR").and_then(|dir| std::fs::canonicalize(dir).ok());
    twigo_mcp::launch_binary(&exe, appimage.as_deref(), appdir.as_deref())
        .map_err(|moves| IpcError::new(ErrorCode::McpBinaryMoves, moves.to_string()))?
        .into_os_string()
        .into_string()
        .map_err(|_| unknown())
}

impl Handler for McpClientForget {
    type Page = ();

    fn run(cx: &Cx<'_>, (): (), client: String, _: Sink<Self::Message>) -> Answer<Self::Response> {
        Answer::Now(cx.core.mcp_client_forget(&client))
    }
}

impl Handler for McpGrantWithdraw {
    type Page = ();

    fn run(
        cx: &Cx<'_>,
        (): (),
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        Answer::Now(cx.core.mcp_grant_withdraw(request))
    }
}

impl Handler for McpAskDismiss {
    type Page = ();

    fn run(
        cx: &Cx<'_>,
        (): (),
        request: Self::Request,
        _: Sink<Self::Message>,
    ) -> Answer<Self::Response> {
        Answer::Now(cx.core.mcp_ask_dismiss(request))
    }
}
