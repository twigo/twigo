//! The commands the webview invokes, each a request answered with
//! `Result<Response, IpcError>`, a subscription's messages over a channel
//! beside it. [`commands!`](crate::commands) lists them for every
//! transport's table and for the TypeScript module.

use serde::Serialize;
use serde::de::DeserializeOwned;
use ts_rs::TS;

use crate::{
    AccessQuery, Ack, ActionForm, ActionRequest, AgentEvent, AnswerApproval, AnswerKubeconfigOffer,
    ApplyPreviewed, ApplyRequest, ApprovalEvent, Attention, AttentionBatch, Catalog,
    ClusterVersion, CompareRevisions, CompareWorkloadRevisions, ComparedRevisions,
    ComparedTemplates, ContextAuth, CountKinds, DebugContainers, DiagnosticsEntry, Discovered,
    DownloadLogs, DraftId, DraftOpened, ExecReview, Execute, ExtensionPreview, Extensions,
    FirstRows, Forward, ForwardEvent, ForwardId, ForwardPorts, ForwardStarted, ForwardTarget,
    GetValues, History, IpcError, KeybindingsFile, KeyboardLayout, KindCount, KubeconfigOffer,
    KubeconfigOfferEvent, ListBatch, ListQuery, ListedRows, LogBatch, MakeMcpClient, McpClient,
    McpClientContext, McpClientMade, Message, NewTerminal, NoChannel, ObjectBatch, OpenIssue,
    OpenLogs, OpenObject, OpenRelease, OpenShell, OperationEvent, PageId, Plan, PlanId,
    PlanRequest, PreviewExtension, ReleaseBatch, ReleaseListQuery, Report, ResumeForward,
    RollbackPreviewed, RollbackRequest, SaveReport, SaveUserFile, SchemaQuery, SetLogLevel,
    SetLogSource, SetLogView, SetLogWindow, SetParts, SetReleaseView, SetView, SetWindow, Settings,
    ShellAck, ShellContainers, ShellEnvironment, ShellInput, ShellMessage, ShellPod, ShellResize,
    Space, SpaceScope, SpaceTrouble, StartForward, StateEntry, StateSnapshot, SubscriptionId,
    TerminalSession, TroubleQuery, UserFile, UserFileSaved, UserFileText, WorkloadRef,
};

/// A command of [`commands!`](crate::commands), which alone implements
/// [`Listed`](listed::Listed), so that a command outside the list does not
/// compile.
pub trait Command: listed::Listed {
    const NAME: &'static str;
    type Request: TS + DeserializeOwned + Send + 'static;
    type Response: TS + Serialize + Send + 'static;
    /// What the command's channel carries; [`NoChannel`] when it has none.
    type Message: Message;
}

mod listed {
    pub trait Listed {}
}

macro_rules! listed {
    ($($command:ty),* $(,)?) => {
        $(impl listed::Listed for $command {})*
    };
}

crate::commands!(listed);

macro_rules! names {
    ($($command:ty),* $(,)?) => {
        /// The name of every command the webview invokes, `page_id` first,
        /// as Tauri's ACL allows them.
        pub const NAMES: &[&str] = &[PageId::COMMAND, $(<$command as Command>::NAME),*];
    };
}

crate::commands!(names);

/// Hands every command, in the order of the generated `Commands`, to the
/// macro it names, as a comma-separated list of their types.
#[macro_export]
macro_rules! commands {
    ($($then:ident)::+) => {
        $($then)::+! {
            $crate::command::SpacesList,
            $crate::command::ContextsWatch,
            $crate::command::ContextRelock,
            $crate::command::CommandPlan,
            $crate::command::CommandExecute,
            $crate::command::CommandCancel,
            $crate::command::AccessReview,
            $crate::command::ApplyPreview,
            $crate::command::RollbackPreview,
            $crate::command::SpaceOpen,
            $crate::command::SpaceClose,
            $crate::command::ResourcesWatch,
            $crate::command::TroubleWatch,
            $crate::command::NamespacesList,
            $crate::command::ClusterVersionGet,
            $crate::command::ListSubscribe,
            $crate::command::ListQueryOnce,
            $crate::command::KindsCount,
            $crate::command::ListSetWindow,
            $crate::command::ListSetView,
            $crate::command::ListAck,
            $crate::command::ListUnsubscribe,
            $crate::command::ObjectOpen,
            $crate::command::ObjectSetParts,
            $crate::command::ObjectAck,
            $crate::command::ObjectValues,
            $crate::command::ObjectClose,
            $crate::command::AttentionOpen,
            $crate::command::AttentionAck,
            $crate::command::AttentionClose,
            $crate::command::AttentionQueryOnce,
            $crate::command::RevisionsGet,
            $crate::command::RevisionsCompare,
            $crate::command::HelmListSubscribe,
            $crate::command::HelmReleaseOpen,
            $crate::command::HelmReleaseSetView,
            $crate::command::HelmReleaseAck,
            $crate::command::HelmReleaseClose,
            $crate::command::HelmCompare,
            $crate::command::SchemaGet,
            $crate::command::ShellContainersGet,
            $crate::command::DebugContainersGet,
            $crate::command::ShellOpen,
            $crate::command::ShellSendInput,
            $crate::command::ShellSetSize,
            $crate::command::ShellAcknowledge,
            $crate::command::ShellClose,
            $crate::command::TerminalCreate,
            $crate::command::KubeconfigOffersWatch,
            $crate::command::KubeconfigOfferAnswerSend,
            $crate::command::ForwardPortsGet,
            $crate::command::ForwardStart,
            $crate::command::ForwardStop,
            $crate::command::ForwardResume,
            $crate::command::ForwardRemove,
            $crate::command::ForwardsWatch,
            $crate::command::LogsOpen,
            $crate::command::LogsSetSource,
            $crate::command::LogsSetView,
            $crate::command::LogsSetWindow,
            $crate::command::LogsAck,
            $crate::command::LogsDownload,
            $crate::command::LogsClose,
            $crate::command::KeyboardLayoutWatch,
            $crate::command::StateLoad,
            $crate::command::StateSet,
            $crate::command::ProblemsWatch,
            $crate::command::UserFileWatch,
            $crate::command::UserFileSave,
            $crate::command::UserFileReveal,
            $crate::command::SettingsWatch,
            $crate::command::KeybindingsWatch,
            $crate::command::ExtensionsWatch,
            $crate::command::ExtensionsReveal,
            $crate::command::ExtensionsRefresh,
            $crate::command::ExtensionInstall,
            $crate::command::ExtensionRemove,
            $crate::command::ExtensionPreviewGet,
            $crate::command::ExtensionActionForm,
            $crate::command::ShellEnvironmentWatch,
            $crate::command::ShellEnvironmentRetry,
            $crate::command::ContextAuthWatch,
            $crate::command::ContextRetry,
            $crate::command::ContextSignIn,
            $crate::command::ContextSignInCancel,
            $crate::command::ExecReviewGet,
            $crate::command::ExecTrust,
            $crate::command::ApprovalsWatch,
            $crate::command::ApprovalAnswerSend,
            $crate::command::UrlOpen,
            $crate::command::DiagnosticsLog,
            $crate::command::LogReveal,
            $crate::command::LogLevelSet,
            $crate::command::ReportProblem,
            $crate::command::ReportOpenIssue,
            $crate::command::ReportSave,
            $crate::command::McpClientsGet,
            $crate::command::McpClientMake,
            $crate::command::McpClientForget,
            $crate::command::McpGrantWithdraw,
            $crate::command::McpAskDismiss,
            $crate::command::AgentsWatch,
            $crate::command::DraftOpen,
            $crate::command::DraftDismiss,
        }
    };
}

pub struct SpacesList;

impl Command for SpacesList {
    const NAME: &'static str = "spaces_list";
    type Request = ();
    type Response = Vec<Space>;
    type Message = NoChannel;
}

/// Answers with every context the catalog lists, with or without a space,
/// once its sources have been read, then sends the list again on every
/// change.
pub struct ContextsWatch;

impl Command for ContextsWatch {
    const NAME: &'static str = "contexts_watch";
    type Request = ();
    type Response = Catalog;
    type Message = Catalog;
}

/// Answers with what Twigo's own files could not do this run (the state set
/// aside, an audit log that records nothing, tokens kept in memory), then
/// sends the list again on every change.
pub struct ProblemsWatch;

impl Command for ProblemsWatch {
    const NAME: &'static str = "problems_watch";
    type Request = ();
    type Response = Vec<IpcError>;
    type Message = Vec<IpcError>;
}

/// Ends a context's unlock now, by its name, which the audit log records.
/// A change that lowers protection is a plan of the command bus instead.
pub struct ContextRelock;

impl Command for ContextRelock {
    const NAME: &'static str = "context_relock";
    type Request = String;
    type Response = ();
    type Message = NoChannel;
}

/// Plans a command that changes a cluster or shows secret-grade data
/// (ARCHITECTURE 5.1, 6.4): what it will do and the friction it asks for,
/// or the gate's refusal before anything is asked.
pub struct CommandPlan;

impl Command for CommandPlan {
    const NAME: &'static str = "command_plan";
    type Request = PlanRequest;
    type Response = Plan;
    type Message = NoChannel;
}

/// Runs a plan once its friction is met, refused when it is not, when the
/// plan ran or was dropped, when its context names another cluster now, or
/// when the mode asks for more than the plan did. Answers once it starts,
/// and its channel tells how it goes.
pub struct CommandExecute;

impl Command for CommandExecute {
    const NAME: &'static str = "command_execute";
    type Request = Execute;
    type Response = ();
    type Message = OperationEvent;
}

/// Drops a plan that has not run, or stops one that runs at its next point
/// where stopping leaves what it sent standing, as between two objects or in
/// a wait; nothing for a plan already ended.
pub struct CommandCancel;

impl Command for CommandCancel {
    const NAME: &'static str = "command_cancel";
    type Request = PlanId;
    type Response = ();
    type Message = NoChannel;
}

/// Whether the person may do each check, by SelfSubjectAccessReviews kept
/// with the context's clients, a no for 30 s (ARCHITECTURE 5.1): the
/// `capability.*` context keys. A check of one object asks for its whole
/// resource first, and by name only when that says no. A check the cluster
/// cannot answer counts as allowed, so the server decides.
pub struct AccessReview;

impl Command for AccessReview {
    const NAME: &'static str = "access_review";
    type Request = AccessQuery;
    type Response = Vec<bool>;
    type Message = NoChannel;
}

/// Builds the apply configuration of an edit and dry-runs it (ARCHITECTURE
/// 6.5): it writes nothing, and a plan asked for by the answer's id sends
/// what it prepared.
pub struct ApplyPreview;

impl Command for ApplyPreview {
    const NAME: &'static str = "apply_preview";
    type Request = ApplyRequest;
    type Response = ApplyPreviewed;
    type Message = NoChannel;
}

/// Dry-runs the rollback of a Deployment, a StatefulSet or a DaemonSet to
/// one of its revisions: it writes nothing, and a plan asked for by the
/// answer's id sends what it prepared.
pub struct RollbackPreview;

impl Command for RollbackPreview {
    const NAME: &'static str = "rollback_preview";
    type Request = RollbackRequest;
    type Response = RollbackPreviewed;
    type Message = NoChannel;
}

/// The one-context space of a context, created if it has none (ARCHITECTURE 4.2).
pub struct SpaceOpen;

impl Command for SpaceOpen {
    const NAME: &'static str = "space_open";
    /// The context's name.
    type Request = String;
    type Response = Space;
    type Message = NoChannel;
}

/// Takes a space off the list, by its id: its forwards stop, and what it
/// remembers stays for when its context is opened again (ARCHITECTURE 4.2).
pub struct SpaceClose;

impl Command for SpaceClose {
    const NAME: &'static str = "space_close";
    type Request = String;
    type Response = ();
    type Message = NoChannel;
}

/// Follows the resources a space's context serves, by the space's id
/// (ARCHITECTURE 3.6): answers at once, then sends them once discovery
/// answers and again on every change. Discovery may wait on the network or
/// a sign-in, which would hold up the watch of the next space.
pub struct ResourcesWatch;

impl Command for ResourcesWatch {
    const NAME: &'static str = "resources_watch";
    type Request = String;
    type Response = ();
    type Message = Discovered;
}

/// Follows the side bar's count of the failing pods of each space it names
/// whose context has its clients (ARCHITECTURE 4.2): answers at once, then sends
/// the counts once a read ends and again whenever they change, each space read
/// once a minute at most whatever pages follow it. A later follower of the
/// same page replaces an earlier one.
pub struct TroubleWatch;

impl Command for TroubleWatch {
    const NAME: &'static str = "trouble_watch";
    type Request = TroubleQuery;
    type Response = ();
    type Message = Vec<SpaceTrouble>;
}

/// A context's Kubernetes version, by the context's name.
pub struct ClusterVersionGet;

impl Command for ClusterVersionGet {
    const NAME: &'static str = "cluster_version";
    type Request = String;
    type Response = ClusterVersion;
    type Message = NoChannel;
}

/// The namespaces of a space, by its id, as the cluster lists them.
pub struct NamespacesList;

impl Command for NamespacesList {
    const NAME: &'static str = "namespaces_list";
    type Request = String;
    type Response = Vec<String>;
    type Message = NoChannel;
}

pub struct ListSubscribe;

impl Command for ListSubscribe {
    const NAME: &'static str = "list_subscribe";
    type Request = ListQuery;
    type Response = SubscriptionId;
    type Message = ListBatch;
}

/// Reads the first rows of a list once, with no subscription, channel or window (ARCHITECTURE
/// 3.4).
pub struct ListQueryOnce;

impl Command for ListQueryOnce {
    const NAME: &'static str = "list_query";
    type Request = FirstRows;
    type Response = ListedRows;
    type Message = NoChannel;
}

/// How many objects of each kind a space's scope holds, a request of one
/// object for each kind and namespace.
pub struct KindsCount;

impl Command for KindsCount {
    const NAME: &'static str = "kinds_count";
    type Request = CountKinds;
    type Response = Vec<KindCount>;
    type Message = NoChannel;
}

pub struct ListSetWindow;

impl Command for ListSetWindow {
    const NAME: &'static str = "list_set_window";
    type Request = SetWindow;
    type Response = ();
    type Message = NoChannel;
}

/// Changes the text, the columns' choices, the sort, the counts, the groups
/// and the values of a list's query without a new subscription: the next
/// batch that reflects the change carries its `view`.
pub struct ListSetView;

impl Command for ListSetView {
    const NAME: &'static str = "list_set_view";
    type Request = SetView;
    type Response = ();
    type Message = NoChannel;
}

pub struct ListAck;

impl Command for ListAck {
    const NAME: &'static str = "list_ack";
    type Request = Ack;
    type Response = ();
    type Message = NoChannel;
}

pub struct ListUnsubscribe;

impl Command for ListUnsubscribe {
    const NAME: &'static str = "list_unsubscribe";
    type Request = SubscriptionId;
    type Response = ();
    type Message = NoChannel;
}

/// Opens an object for the drawer or a resource editor, whose batches come
/// over the channel until it closes.
pub struct ObjectOpen;

impl Command for ObjectOpen {
    const NAME: &'static str = "object_open";
    type Request = OpenObject;
    type Response = SubscriptionId;
    type Message = ObjectBatch;
}

/// Says what the views of an open object show, which Rust follows.
pub struct ObjectSetParts;

impl Command for ObjectSetParts {
    const NAME: &'static str = "object_set_parts";
    type Request = SetParts;
    type Response = ();
    type Message = NoChannel;
}

pub struct ObjectAck;

impl Command for ObjectAck {
    const NAME: &'static str = "object_ack";
    type Request = Ack;
    type Response = ();
    type Message = NoChannel;
}

/// The values of an open ConfigMap's keys, None for a key it lacks or holds
/// as binary data.
pub struct ObjectValues;

impl Command for ObjectValues {
    const NAME: &'static str = "object_values";
    type Request = GetValues;
    type Response = Vec<Option<String>>;
    type Message = NoChannel;
}

pub struct ObjectClose;

impl Command for ObjectClose {
    const NAME: &'static str = "object_close";
    type Request = SubscriptionId;
    type Response = ();
    type Message = NoChannel;
}

/// Opens what needs attention in a space for the home, whose batches come over the channel until
/// it closes: the workloads whose pods fail, folded by cause (ARCHITECTURE 4.1).
pub struct AttentionOpen;

impl Command for AttentionOpen {
    const NAME: &'static str = "attention_open";
    type Request = SpaceScope;
    type Response = SubscriptionId;
    type Message = AttentionBatch;
}

pub struct AttentionAck;

impl Command for AttentionAck {
    const NAME: &'static str = "attention_ack";
    type Request = Ack;
    type Response = ();
    type Message = NoChannel;
}

pub struct AttentionClose;

impl Command for AttentionClose {
    const NAME: &'static str = "attention_close";
    type Request = SubscriptionId;
    type Response = ();
    type Message = NoChannel;
}

/// Reads what needs attention once, with no subscription, channel or acknowledgement, as
/// `list_query` reads rows: it waits until the pods and the Deployments have listed or been
/// refused, 3 s at most from the call, and answers with what it holds then, leaving its upstreams
/// to linger.
pub struct AttentionQueryOnce;

impl Command for AttentionQueryOnce {
    const NAME: &'static str = "attention_query";
    type Request = SpaceScope;
    type Response = Attention;
    type Message = NoChannel;
}

/// The revisions of a Deployment, a StatefulSet or a DaemonSet, read once,
/// for Roll Back… where no object is open.
pub struct RevisionsGet;

impl Command for RevisionsGet {
    const NAME: &'static str = "revisions_get";
    type Request = WorkloadRef;
    type Response = History;
    type Message = NoChannel;
}

/// Two revisions of a workload, their pod templates as a rollback would
/// write them, for the diff editor.
pub struct RevisionsCompare;

impl Command for RevisionsCompare {
    const NAME: &'static str = "revisions_compare";
    type Request = CompareWorkloadRevisions;
    type Response = ComparedTemplates;
    type Message = NoChannel;
}

/// The Helm releases of a space's namespaces, as a list whose batches come
/// over the channel until `list_unsubscribe`.
pub struct HelmListSubscribe;

impl Command for HelmListSubscribe {
    const NAME: &'static str = "helm_list_subscribe";
    type Request = ReleaseListQuery;
    type Response = SubscriptionId;
    type Message = ListBatch;
}

/// Opens a Helm release for its editor or the inspector, whose batches come
/// over the channel until it closes.
pub struct HelmReleaseOpen;

impl Command for HelmReleaseOpen {
    const NAME: &'static str = "helm_release_open";
    type Request = OpenRelease;
    type Response = SubscriptionId;
    type Message = ReleaseBatch;
}

/// Says which revision an open release shows and what its views show, which
/// Rust follows.
pub struct HelmReleaseSetView;

impl Command for HelmReleaseSetView {
    const NAME: &'static str = "helm_release_set_view";
    type Request = SetReleaseView;
    type Response = ();
    type Message = NoChannel;
}

pub struct HelmReleaseAck;

impl Command for HelmReleaseAck {
    const NAME: &'static str = "helm_release_ack";
    type Request = Ack;
    type Response = ();
    type Message = NoChannel;
}

pub struct HelmReleaseClose;

impl Command for HelmReleaseClose {
    const NAME: &'static str = "helm_release_close";
    type Request = SubscriptionId;
    type Response = ();
    type Message = NoChannel;
}

/// Two revisions of a release, masked, for the diff editor.
pub struct HelmCompare;

impl Command for HelmCompare {
    const NAME: &'static str = "helm_compare";
    type Request = CompareRevisions;
    type Response = ComparedRevisions;
    type Message = NoChannel;
}

/// The JSON Schema (draft-07) of a kind, as the JSON text that monaco-yaml
/// takes, from the OpenAPI document of its group/version in the space's
/// cluster (ARCHITECTURE 3.6): fetched when first asked for and kept on disk,
/// never in memory.
pub struct SchemaGet;

impl Command for SchemaGet {
    const NAME: &'static str = "schema_get";
    type Request = SchemaQuery;
    type Response = String;
    type Message = NoChannel;
}

/// Opens a logs tab's session (ARCHITECTURE 4.6), whose batches come over
/// the channel until it closes.
pub struct LogsOpen;

impl Command for LogsOpen {
    const NAME: &'static str = "logs_open";
    type Request = OpenLogs;
    type Response = SubscriptionId;
    type Message = LogBatch;
}

pub struct LogsSetSource;

impl Command for LogsSetSource {
    const NAME: &'static str = "logs_set_source";
    type Request = SetLogSource;
    type Response = ();
    type Message = NoChannel;
}

pub struct LogsSetView;

impl Command for LogsSetView {
    const NAME: &'static str = "logs_set_view";
    type Request = SetLogView;
    type Response = ();
    type Message = NoChannel;
}

pub struct LogsSetWindow;

impl Command for LogsSetWindow {
    const NAME: &'static str = "logs_set_window";
    type Request = SetLogWindow;
    type Response = ();
    type Message = NoChannel;
}

pub struct LogsAck;

impl Command for LogsAck {
    const NAME: &'static str = "logs_ack";
    type Request = Ack;
    type Response = ();
    type Message = NoChannel;
}

/// Saves a session's lines to a file the person picks in a save dialog;
/// answers with its path, or null when they cancel.
pub struct LogsDownload;

impl Command for LogsDownload {
    const NAME: &'static str = "logs_download";
    type Request = DownloadLogs;
    type Response = Option<String>;
    type Message = NoChannel;
}

pub struct LogsClose;

impl Command for LogsClose {
    const NAME: &'static str = "logs_close";
    type Request = SubscriptionId;
    type Response = ();
    type Message = NoChannel;
}

/// Answers with the active keyboard layout, then sends it again on every change.
pub struct KeyboardLayoutWatch;

impl Command for KeyboardLayoutWatch {
    const NAME: &'static str = "keyboard_layout_watch";
    type Request = ();
    type Response = KeyboardLayout;
    type Message = KeyboardLayout;
}

/// Follows one of the files a person writes beside Twigo's own: answers with
/// its text as it is on disk, then sends it again whenever its bytes change,
/// none while it does not exist. A later follower of the same file and page
/// replaces an earlier one.
pub struct UserFileWatch;

impl Command for UserFileWatch {
    const NAME: &'static str = "user_file_watch";
    type Request = UserFile;
    type Response = UserFileText;
    type Message = UserFileText;
}

/// Saves the app's editor's text of a user file, through a symbolic link to
/// its end and with the file's mode kept; refused as `user-file.changed`
/// when the file on disk is no longer the one the text was edited from.
pub struct UserFileSave;

impl Command for UserFileSave {
    const NAME: &'static str = "user_file_save";
    type Request = SaveUserFile;
    type Response = UserFileSaved;
    type Message = NoChannel;
}

/// Shows a user file in the system's file manager, or its directory while
/// the file does not exist.
pub struct UserFileReveal;

impl Command for UserFileReveal {
    const NAME: &'static str = "user_file_reveal";
    type Request = UserFile;
    type Response = ();
    type Message = NoChannel;
}

/// Follows the settings: answers with them as `settings.json` sets them,
/// without its `[context:…]` sections, then sends them again at each change.
/// What is wrong in the file reaches the person through `problems_watch`. A
/// later follower of the same page replaces an earlier one.
pub struct SettingsWatch;

impl Command for SettingsWatch {
    const NAME: &'static str = "settings_watch";
    type Request = ();
    type Response = Settings;
    type Message = Settings;
}

/// Follows the rules of `keybindings.json`: answers with those Rust could
/// read, with what it could not, then sends them again at each change. A
/// later follower of the same page replaces an earlier one.
pub struct KeybindingsWatch;

impl Command for KeybindingsWatch {
    const NAME: &'static str = "keybindings_watch";
    type Request = ();
    type Response = KeybindingsFile;
    type Message = KeybindingsFile;
}

/// Follows the extensions installed and offered: answers with them, then
/// sends them again at each change. A later follower of the same page replaces
/// an earlier one.
pub struct ExtensionsWatch;

impl Command for ExtensionsWatch {
    const NAME: &'static str = "extensions_watch";
    type Request = ();
    type Response = Extensions;
    type Message = Extensions;
}

/// Shows the folder of the extension of that name in the system's file
/// manager, or with none the folder that holds them all, made first where it
/// does not exist.
pub struct ExtensionsReveal;

impl Command for ExtensionsReveal {
    const NAME: &'static str = "extensions_reveal";
    type Request = Option<String>;
    type Response = ();
    type Message = NoChannel;
}

/// Reads the store's index where none was read within the hour, and answers
/// once it is read; what it offers comes through `extensions_watch`.
pub struct ExtensionsRefresh;

impl Command for ExtensionsRefresh {
    const NAME: &'static str = "extensions_refresh";
    type Request = ();
    type Response = ();
    type Message = NoChannel;
}

/// Installs the extension of that name as the store offers it, in place of
/// another version of it.
pub struct ExtensionInstall;

impl Command for ExtensionInstall {
    const NAME: &'static str = "extension_install";
    type Request = String;
    type Response = ();
    type Message = NoChannel;
}

/// Removes the extension of that name that the store installed.
pub struct ExtensionRemove;

impl Command for ExtensionRemove {
    const NAME: &'static str = "extension_remove";
    type Request = String;
    type Response = ();
    type Message = NoChannel;
}

/// What an extension, offered or installed, would show: of the cluster's
/// objects, else of its examples; none where it has none of either.
pub struct ExtensionPreviewGet;

impl Command for ExtensionPreviewGet {
    const NAME: &'static str = "extension_preview";
    type Request = PreviewExtension;
    type Response = Option<ExtensionPreview>;
    type Message = NoChannel;
}

/// What an extension's action asks before it is planned, for the values given
/// so far; it writes nothing.
pub struct ExtensionActionForm;

impl Command for ExtensionActionForm {
    const NAME: &'static str = "extension_action_form";
    type Request = ActionRequest;
    type Response = ActionForm;
    type Message = NoChannel;
}

/// Every stored value.
pub struct StateLoad;

impl Command for StateLoad {
    const NAME: &'static str = "state_load";
    type Request = ();
    type Response = StateSnapshot;
    type Message = NoChannel;
}

/// Stores the entries, all or none.
pub struct StateSet;

impl Command for StateSet {
    const NAME: &'static str = "state_set";
    type Request = Vec<StateEntry>;
    type Response = ();
    type Message = NoChannel;
}

/// Answers with where the login shell's environment stands, then sends it
/// again on every change.
pub struct ShellEnvironmentWatch;

impl Command for ShellEnvironmentWatch {
    const NAME: &'static str = "shell_environment_watch";
    type Request = ();
    type Response = ShellEnvironment;
    type Message = ShellEnvironment;
}

/// Resolves the login shell's environment again after a failure.
pub struct ShellEnvironmentRetry;

impl Command for ShellEnvironmentRetry {
    const NAME: &'static str = "shell_environment_retry";
    type Request = ();
    type Response = ();
    type Message = NoChannel;
}

/// Answers with how a context gets its credentials, by the context's name,
/// then sends it again on every change.
pub struct ContextAuthWatch;

impl Command for ContextAuthWatch {
    const NAME: &'static str = "context_auth_watch";
    type Request = String;
    type Response = ContextAuth;
    type Message = ContextAuth;
}

/// Asks a context's cluster again at once, by the context's name, whatever waits out a failure,
/// and answers once a request of its own has, with why it failed if it did.
pub struct ContextRetry;

impl Command for ContextRetry {
    const NAME: &'static str = "context_retry";
    type Request = String;
    type Response = ();
    type Message = NoChannel;
}

/// Runs a context's plugin now, by the context's name: how the person signs
/// in, again after a failure too.
pub struct ContextSignIn;

impl Command for ContextSignIn {
    const NAME: &'static str = "context_sign_in";
    type Request = String;
    type Response = ();
    type Message = NoChannel;
}

/// Ends the run of a context's plugin, by the context's name.
pub struct ContextSignInCancel;

impl Command for ContextSignInCancel {
    const NAME: &'static str = "context_sign_in_cancel";
    type Request = String;
    type Response = ();
    type Message = NoChannel;
}

/// The plugins the person has not trusted yet.
pub struct ExecReviewGet;

impl Command for ExecReviewGet {
    const NAME: &'static str = "exec_review";
    type Request = ();
    type Response = ExecReview;
    type Message = NoChannel;
}

/// Trusts the plugins of these digests (`ExecPlugin::digest`) and marks the
/// review answered, an empty list included; the audit log records each
/// plugin trusted.
pub struct ExecTrust;

impl Command for ExecTrust {
    const NAME: &'static str = "exec_trust";
    type Request = Vec<String>;
    type Response = ();
    type Message = NoChannel;
}

/// Follows the asks of the processes that belong to this page
/// (ARCHITECTURE 6.4): sends each waiting ask, then every new one and every
/// one withdrawn. A page that follows none denies them all, and a later
/// follower of the same page replaces an earlier one.
pub struct ApprovalsWatch;

impl Command for ApprovalsWatch {
    const NAME: &'static str = "approvals_watch";
    type Request = ();
    type Response = ();
    type Message = ApprovalEvent;
}

/// The person's answer to an ask, refused when its page no longer has the
/// ask, or when a typed name does not match.
pub struct ApprovalAnswerSend;

impl Command for ApprovalAnswerSend {
    const NAME: &'static str = "approval_answer";
    type Request = AnswerApproval;
    type Response = ();
    type Message = NoChannel;
}

/// Opens a link in the person's browser: https, or http to localhost or
/// 127.0.0.1, as a credential plugin's own server or a forward's port is.
pub struct UrlOpen;

impl Command for UrlOpen {
    const NAME: &'static str = "url_open";
    type Request = String;
    type Response = ();
    type Message = NoChannel;
}

/// Writes an error the webview caught, or did not, to the diagnostics log
/// with the window's label; the webview waits for no answer.
pub struct DiagnosticsLog;

impl Command for DiagnosticsLog {
    const NAME: &'static str = "diagnostics_log";
    type Request = DiagnosticsEntry;
    type Response = ();
    type Message = NoChannel;
}

/// Shows the current diagnostics log file in the system's file manager.
pub struct LogReveal;

impl Command for LogReveal {
    const NAME: &'static str = "log_reveal";
    type Request = ();
    type Response = ();
    type Message = NoChannel;
}

/// Sets how much Twigo's own crates write to the diagnostics log until Twigo
/// quits, and logs the change.
pub struct LogLevelSet;

impl Command for LogLevelSet {
    const NAME: &'static str = "log_level_set";
    type Request = SetLogLevel;
    type Response = ();
    type Message = NoChannel;
}

/// The report of this run's problems, redacted: the facts for an issue and
/// the last lines of the log (ARCHITECTURE 4.10). It reads the log and the
/// versions the core already knows, and sends no request.
pub struct ReportProblem;

impl Command for ReportProblem {
    const NAME: &'static str = "report_problem";
    type Request = ();
    type Response = Report;
    type Message = NoChannel;
}

/// Opens the repository's new-issue form in the person's browser, with the
/// facts they left ticked; with no facts, or when the link would pass 6,000
/// characters, it opens the bare template.
pub struct ReportOpenIssue;

impl Command for ReportOpenIssue {
    const NAME: &'static str = "report_open_issue";
    type Request = OpenIssue;
    type Response = ();
    type Message = NoChannel;
}

/// Asks where to save the report's text, as `logs_download` asks for a logs
/// tab's, and writes it there, named `twigo-report-<date>.txt`: the path it
/// wrote, none when the person cancels.
pub struct ReportSave;

impl Command for ReportSave {
    const NAME: &'static str = "report_save";
    type Request = SaveReport;
    type Response = Option<String>;
    type Message = NoChannel;
}

/// The containers of a pod a shell can reach; refused, in words, for a pod
/// that runs none.
pub struct ShellContainersGet;

impl Command for ShellContainersGet {
    const NAME: &'static str = "shell_containers";
    type Request = ShellPod;
    type Response = ShellContainers;
    type Message = NoChannel;
}

/// The containers of a pod a debug container may look into; refused, in
/// words, for a pod that can take none.
pub struct DebugContainersGet;

impl Command for DebugContainersGet {
    const NAME: &'static str = "debug_containers";
    type Request = ShellPod;
    type Response = DebugContainers;
    type Message = NoChannel;
}

/// Starts a session a plan's run answered with; its output and events come
/// over the channel until it ends.
pub struct ShellOpen;

impl Command for ShellOpen {
    const NAME: &'static str = "shell_open";
    type Request = OpenShell;
    type Response = ();
    type Message = ShellMessage;
}

pub struct ShellSendInput;

impl Command for ShellSendInput {
    const NAME: &'static str = "shell_input";
    type Request = ShellInput;
    type Response = ();
    type Message = NoChannel;
}

pub struct ShellSetSize;

impl Command for ShellSetSize {
    const NAME: &'static str = "shell_resize";
    type Request = ShellResize;
    type Response = ();
    type Message = NoChannel;
}

pub struct ShellAcknowledge;

impl Command for ShellAcknowledge {
    const NAME: &'static str = "shell_ack";
    type Request = ShellAck;
    type Response = ();
    type Message = NoChannel;
}

/// Parks a terminal on this machine pinned to a context (ARCHITECTURE 4.6),
/// which starts once `shell_open` names it and runs over the shell commands.
pub struct TerminalCreate;

impl Command for TerminalCreate {
    const NAME: &'static str = "terminal_create";
    type Request = NewTerminal;
    type Response = TerminalSession;
    type Message = NoChannel;
}

/// Follows the offers of this page's terminals to move what a tool wrote
/// into a terminal's own kubeconfig into the user's: answers with those
/// waiting, then sends each new, changed and withdrawn one. It also sends
/// the contexts each proxy terminal of the page reaches past the proxy:
/// at once those of each that has any, then each change. A later follower
/// of the same page replaces an earlier one.
pub struct KubeconfigOffersWatch;

impl Command for KubeconfigOffersWatch {
    const NAME: &'static str = "kubeconfig_offers_watch";
    type Request = ();
    type Response = Vec<KubeconfigOffer>;
    type Message = KubeconfigOfferEvent;
}

/// Moves an offer's entries into the user's kubeconfig, or dismisses it;
/// refused for one its page no longer has, or of another revision than the
/// one answered.
pub struct KubeconfigOfferAnswerSend;

impl Command for KubeconfigOfferAnswerSend {
    const NAME: &'static str = "kubeconfig_offer_answer";
    type Request = AnswerKubeconfigOffer;
    type Response = ();
    type Message = NoChannel;
}

/// The TCP ports of a pod, a Service or a workload that a forward can reach
/// (ARCHITECTURE 4.6), read from the cluster; refused, in words, for a
/// target that declares none.
pub struct ForwardPortsGet;

impl Command for ForwardPortsGet {
    const NAME: &'static str = "forward_ports";
    type Request = ForwardTarget;
    type Response = ForwardPorts;
    type Message = NoChannel;
}

/// Binds a local port and forwards it to a port of the target, kept with
/// its space until it is removed.
pub struct ForwardStart;

impl Command for ForwardStart {
    const NAME: &'static str = "forward_start";
    type Request = StartForward;
    type Response = ForwardStarted;
    type Message = NoChannel;
}

/// Closes a forward's connections and its local port, and keeps it listed.
pub struct ForwardStop;

impl Command for ForwardStop {
    const NAME: &'static str = "forward_stop";
    type Request = ForwardId;
    type Response = ();
    type Message = NoChannel;
}

pub struct ForwardResume;

impl Command for ForwardResume {
    const NAME: &'static str = "forward_resume";
    type Request = ResumeForward;
    type Response = ForwardStarted;
    type Message = NoChannel;
}

/// Stops a forward and forgets it; the local port its target's port had
/// stays remembered.
pub struct ForwardRemove;

impl Command for ForwardRemove {
    const NAME: &'static str = "forward_remove";
    type Request = ForwardId;
    type Response = ();
    type Message = NoChannel;
}

/// Follows the forwards of every space: the response has them all, then
/// each change comes over the channel. A later follower of the same page
/// replaces an earlier one.
pub struct ForwardsWatch;

impl Command for ForwardsWatch {
    const NAME: &'static str = "forwards_watch";
    type Request = ();
    type Response = Vec<Forward>;
    type Message = ForwardEvent;
}

pub struct ShellClose;

impl Command for ShellClose {
    const NAME: &'static str = "shell_close";
    type Request = SubscriptionId;
    type Response = ();
    type Message = NoChannel;
}

/// Every MCP client the person connected, with its grants and whether each
/// holds; `grants.unreadable` while the grants' file cannot be read.
pub struct McpClientsGet;

impl Command for McpClientsGet {
    const NAME: &'static str = "mcp_clients";
    type Request = ();
    type Response = Vec<McpClient>;
    type Message = NoChannel;
}

/// Makes an MCP client the person named, with no grant, and answers what
/// connects each agent to it. A grant is a plan the person confirms.
pub struct McpClientMake;

impl Command for McpClientMake {
    const NAME: &'static str = "mcp_client_make";
    type Request = MakeMcpClient;
    type Response = McpClientMade;
    type Message = NoChannel;
}

/// Forgets an MCP client by its id, its grants with it, at once.
pub struct McpClientForget;

impl Command for McpClientForget {
    const NAME: &'static str = "mcp_client_forget";
    type Request = String;
    type Response = ();
    type Message = NoChannel;
}

/// Withdraws an MCP client's grant on a context at once.
pub struct McpGrantWithdraw;

impl Command for McpGrantWithdraw {
    const NAME: &'static str = "mcp_grant_withdraw";
    type Request = McpClientContext;
    type Response = ();
    type Message = NoChannel;
}

/// The person's Not now to an agent's ask: no page that starts following
/// later hears it, and the client's next ask for the context is heard once
/// its quiet minute ends.
pub struct McpAskDismiss;

impl Command for McpAskDismiss {
    const NAME: &'static str = "mcp_ask_dismiss";
    type Request = McpClientContext;
    type Response = ();
    type Message = NoChannel;
}

/// Follows what this page hears of the agents: each ask of a context an
/// agent has no grant on, once a minute at most for one client and context,
/// those still waiting for the person when it starts, each change of the
/// clients and their grants, and what an agent opens in Twigo's window. A
/// later follower of the same page replaces an earlier one.
pub struct AgentsWatch;

impl Command for AgentsWatch {
    const NAME: &'static str = "agents_watch";
    type Request = ();
    type Response = ();
    type Message = AgentEvent;
}

/// Opens an agent's draft in the page that asks, in the space of its
/// context, which it opens if the person has none: the edit the person
/// applies as their own, `draft.gone` once the draft has ended. Asked again,
/// it answers the same.
pub struct DraftOpen;

impl Command for DraftOpen {
    const NAME: &'static str = "draft_open";
    type Request = DraftId;
    type Response = DraftOpened;
    type Message = NoChannel;
}

/// Ends an agent's draft the person put away, at once: every page that
/// follows the agents hears it. A draft that has ended already is no error.
pub struct DraftDismiss;

impl Command for DraftDismiss {
    const NAME: &'static str = "draft_dismiss";
    type Request = DraftId;
    type Response = ();
    type Message = NoChannel;
}
