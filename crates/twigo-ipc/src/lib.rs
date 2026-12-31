//! The protocol between the Rust core and the webview. `packages/protocol`
//! gets its TypeScript types from these, through [`typescript`]. [`mcp`]
//! holds what the core answers the MCP server with.

mod access;
mod action;
mod apply;
mod approval;
mod attention;
mod channel;
pub mod command;
mod credentials;
mod diagnostics;
mod discovery;
mod environment;
mod error;
mod extension;
mod forward;
mod grants;
mod helm;
pub mod hex;
mod keyboard;
mod list;
mod logs;
pub mod mcp;
mod object;
mod page;
mod report;
mod rollout;
mod schema;
mod settings;
mod shell;
mod space;
mod state;
mod terminal;
mod text;
mod typescript;

pub use access::{
    Access, AccessQuery, BlockReason, Blocked, ContextAccess, Environment, Lock, LockSource, Mode,
    ModeSource, RequestClass,
};
pub use action::{
    Affected, ChangedLine, DryRun, Execute, Friction, LineMark, OperationEvent, Plan, PlanChange,
    PlanContext, PlanId, PlanRequest, ResourceRef,
};
pub use apply::{
    ApplyConflict, ApplyPreviewed, ApplyRequest, ApplyStrategy, OpenedEdit, PreviewId,
};
pub use approval::{
    AnswerApproval, ApprovalAnswer, ApprovalAsk, ApprovalDetail, ApprovalEvent, ApprovalId, NoDiff,
};
pub use attention::{Attention, AttentionBatch, Cause, Change, Changes};
pub use channel::{Frame, Message, NoChannel};
pub use command::NAMES;
pub use credentials::{
    ContextAuth, DeniedPlugin, EnvVar, ExecPlugin, ExecReview, PluginStatus, ReviewedPlugin,
};
pub use diagnostics::{DiagnosticsEntry, DiagnosticsLevel, LogVerbosity, SetLogLevel};
pub use discovery::{ClusterVersion, Discovered, Resource};
pub use environment::ShellEnvironment;
pub use error::{ErrorCode, ErrorKind, IpcError, ServerCause, ServerStatus};
pub use extension::{
    ActionForm, ActionIcon, ActionRef, ActionRequest, ActionWrites, Extension, ExtensionAbout,
    ExtensionAction, ExtensionFile, ExtensionKind, ExtensionPlace, ExtensionPreview, Extensions,
    FormField, FormInput, FormOption, OfferedExtension, PreviewCounts, PreviewExtension, PreviewOf,
    PreviewRow, RowAction,
};
pub use forward::{
    BusyWhy, Forward, ForwardEvent, ForwardId, ForwardPort, ForwardPorts, ForwardStarted,
    ForwardState, ForwardTarget, ResumeForward, StartForward,
};
pub use grants::{
    AgentEvent, Draft, DraftId, DraftOpened, GrantHolds, ListFilters, MakeMcpClient, McpClient,
    McpClientContext, McpClientMade, McpGrant, McpSnippet, Namespaces, Opening, SnippetPlace,
};
pub use helm::{
    CompareRevisions, ComparedPart, ComparedRevisions, HelmPart, ManifestSecret, OpenRelease,
    ReleaseBatch, ReleaseListQuery, ReleaseManifest, ReleaseParts, ReleaseRef, ReleaseValues,
    RevisionLine, Scrubbed, SetReleaseView, UnreadDocument, ValueStep,
};
pub use keyboard::{KeyMapping, KeyboardLayout};
pub use list::{
    Ack, Cell, Column, ColumnKind, ColumnValues, CountKinds, CountedKind, FirstRows, Grouping, Gvr,
    HealthUnread, Item, ItemKind, KindCount, Largest, ListBatch, ListQuery, ListedRows,
    MetricsState, Part, PartState, Parts, PodCounts, PodsJoin, Row, RowGroup, RowHealth, RowId,
    Run, SetView, SetWindow, Sort, SubscriptionId, ValueCount, ViewState, Why, Window, Workload,
};
pub use logs::{
    AnsiColor, Bucket, Containers, DownloadLogs, Histogram, Level, LevelFilter, LogAround,
    LogBatch, LogContainer, LogEntries, LogEntry, LogMatches, LogPod, LogSource, LogTarget,
    LogView, LogWindow, OpenLogs, SetLogSource, SetLogView, SetLogWindow, Since, StreamState,
    TextStyle, TimeRange,
};
pub use object::{
    Block, Condition, Container, ContainerRole, ContainerState, ContainerUsage, DataEntry,
    EmbeddedList, EventList, Field, Finding, FindingLogs, Fold, GetValues, Header, Label, Measure,
    ObjectBatch, ObjectEvent, ObjectParts, ObjectQuery, ObjectRef, OpenObject, Overview,
    OwnedObject, OwnerRef, Printed, ReplicaSetPods, Replicas, Section, SetParts, Span, TableRow,
    Tone, Tree, TreeNode, TreeValue, UnreadHealth, UnreadKind, Usage, Value, Vital,
};
pub use page::{PageId, SEND_HEADER};
pub use report::{Fact, FactId, Hidden, OpenIssue, Report, SaveReport};
pub use rollout::{
    CompareWorkloadRevisions, ComparedTemplates, History, Revision, RevisionPods,
    RollbackPreviewed, RollbackRequest, WorkloadRef,
};
pub use schema::SchemaQuery;
pub use settings::{
    ColorTheme, ContextSettings, FileProblem, FileVersion, ForwardsOnStart, KeybindingsFile,
    Placed, SaveUserFile, Settings, UserFile, UserFileSaved, UserFileText, UserRule,
};
pub use shell::{
    DebugContainer, DebugContainers, DebugRights, DebugSession, OpenShell, ShellAck,
    ShellContainers, ShellEnd, ShellEvent, ShellInput, ShellKind, ShellMessage, ShellPod,
    ShellResize, ShellTarget,
};
pub use space::{
    Catalog, CatalogFailure, Context, ContextColor, Space, SpaceScope, SpaceTrouble, Trouble,
    TroubleQuery, TroubleUntil,
};
pub use state::{StateEntry, StateSnapshot};
pub use terminal::{
    AnswerKubeconfigOffer, KubeconfigNames, KubeconfigOffer, KubeconfigOfferAnswer,
    KubeconfigOfferEvent, KubeconfigOfferId, NewTerminal, ProxyWhy, TerminalKind, TerminalSession,
};
pub use text::TextRange;
pub use typescript::{error_kinds, typescript};
