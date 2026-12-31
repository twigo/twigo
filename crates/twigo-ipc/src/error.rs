use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::Blocked;

/// The error every command returns, and every state that holds a failure.
///
/// `code` names the condition and is what a person reads, searches and
/// copies, and what a test holds; `kind` is its class, derived from it,
/// which retries, sign-ins and refusals branch on; `message` is for people
/// and is never matched. The core branches on `kind`, the webview on `code`
/// where one condition matters and on `kind` where a class does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[non_exhaustive]
pub struct IpcError {
    pub code: ErrorCode,
    pub kind: ErrorKind,
    pub message: String,
    /// With `permissions`: the mode and its source, when the gate stopped a
    /// request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocked: Option<Box<Blocked>>,
    /// With a request the API server answered: its status, as data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub server: Option<ServerStatus>,
}

impl IpcError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            kind: code.kind(),
            message: message.into(),
            blocked: None,
            server: None,
        }
    }

    /// What an item says when Twigo's own code panicked in its task: `what`
    /// is the item, as "this list". Everything else keeps working.
    pub fn panicked(what: &str) -> Self {
        Self::new(
            ErrorCode::InternalPanic,
            format!("Twigo stopped {what} on an internal error"),
        )
    }

    /// What every call of an MCP client gets that the grants' file does not
    /// hold.
    pub fn mcp_not_connected() -> Self {
        Self::new(
            ErrorCode::McpNotConnected,
            "this agent is not connected to Twigo; connect it with Connect an Agent… on Twigo's Agents page",
        )
    }

    pub fn with_server(mut self, server: ServerStatus) -> Self {
        self.server = Some(server);
        self
    }
}

impl From<Blocked> for IpcError {
    fn from(blocked: Blocked) -> Self {
        let mut error = Self::new(ErrorCode::PolicyBlocked, blocked.to_string());
        error.blocked = Some(Box::new(blocked));
        error
    }
}

/// What the API server said of a request it refused, beside Twigo's own
/// code. The reason is the server's, an open set that an aggregated API or
/// a webhook may answer any string for, so it is never a Twigo code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ServerStatus {
    /// The `reason` of the `Status`: `Forbidden`, `AlreadyExists`, `Invalid`;
    /// empty when the server gave none.
    pub reason: String,
    pub causes: Vec<ServerCause>,
}

/// One cause of an `Invalid` status, as kubectl prints it: `field: message`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ServerCause {
    pub reason: String,
    /// `spec.replicas`; empty when the cause names no field.
    pub field: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ErrorKind {
    InvalidInput,
    NotFound,
    Conflict,
    Forbidden,
    Unauthorized,
    /// Twigo's own policy refused it, where `Forbidden` is the cluster's RBAC.
    Permissions,
    Timeout,
    Unavailable,
    Internal,
}

/// Declares [`ErrorCode`] from one table: a variant, its wire name and its
/// kind.
macro_rules! error_codes {
    ($($(#[$doc:meta])* $variant:ident = $wire:literal, $kind:ident;)*) => {
        /// Why something failed, named by a condition: `family.condition`.
        ///
        /// A wire name is written out for each code, so renaming a variant
        /// never moves it, and once a release has shipped a code it is never
        /// reused or removed: a code that no site builds any more stays, as a
        /// report or an issue may still name it. The test `error_codes` pins
        /// every name and kind.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
        pub enum ErrorCode {
            $($(#[$doc])* #[serde(rename = $wire)] $variant,)*
        }

        impl ErrorCode {
            /// Every code, in the order they are declared.
            pub const ALL: &'static [ErrorCode] = &[$(ErrorCode::$variant),*];

            /// The class of the condition.
            pub const fn kind(self) -> ErrorKind {
                match self {
                    $(ErrorCode::$variant => ErrorKind::$kind,)*
                }
            }

            /// The wire name: `connect.refused`.
            pub const fn wire(self) -> &'static str {
                match self {
                    $(ErrorCode::$variant => $wire,)*
                }
            }
        }

        impl std::fmt::Display for ErrorCode {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.wire())
            }
        }
    };
}

error_codes! {
    // The cluster does not answer, or the connection to it breaks.
    ConnectRefused = "connect.refused", Unavailable;
    ConnectUnresolved = "connect.unresolved", Unavailable;
    ConnectTimeout = "connect.timeout", Timeout;
    ConnectCertificate = "connect.certificate", Unavailable;
    ConnectTls = "connect.tls", Unavailable;
    ConnectProxy = "connect.proxy", Unavailable;
    ConnectLost = "connect.lost", Unavailable;
    ConnectOther = "connect.other", Unavailable;

    // The API server answered with a status, by its HTTP code.
    ServerUnauthorized = "server.unauthorized", Unauthorized;
    ServerForbidden = "server.forbidden", Forbidden;
    ServerNotFound = "server.not-found", NotFound;
    ServerConflict = "server.conflict", Conflict;
    ServerInvalid = "server.invalid", InvalidInput;
    ServerTimeout = "server.timeout", Timeout;
    ServerUnavailable = "server.unavailable", Unavailable;
    ServerOther = "server.other", Internal;

    // The request got no credential.
    CredentialsUntrusted = "credentials.untrusted", Unauthorized;
    CredentialsPluginMissing = "credentials.plugin-missing", Unauthorized;
    CredentialsPluginFailed = "credentials.plugin-failed", Unauthorized;
    CredentialsPluginTimeout = "credentials.plugin-timeout", Timeout;
    CredentialsPluginCancelled = "credentials.plugin-cancelled", Unauthorized;
    CredentialsOidcConfig = "credentials.oidc-config", InvalidInput;
    CredentialsOidcRefresh = "credentials.oidc-refresh", Unauthorized;
    CredentialsUnusable = "credentials.unusable", Unauthorized;
    /// The context's plugin keeps no credential and may ask the person to
    /// sign in, which an agent's request never waits for.
    CredentialsSignInNeeded = "credentials.sign-in-needed", Unauthorized;
    /// kuberc's policy does not let the plugin run (ARCHITECTURE 6.2).
    CredentialsPluginDenied = "credentials.plugin-denied", Unauthorized;
    /// The context's provider keeps no credential that lasts, and a read in
    /// the background never gets one (ARCHITECTURE 6.2).
    CredentialsNotKept = "credentials.not-kept", Unauthorized;
    /// Other clients replaced the context's while the request waited for its
    /// credential, as an edit of the kubeconfig makes them (ARCHITECTURE 3.2).
    CredentialsReplaced = "credentials.replaced", Unavailable;

    // kubectl's kuberc, whose policy says which plugins may run.
    /// The kuberc that kubectl in the login shell reads cannot be used, so
    /// no plugin runs: it cannot be read or split into documents, holds no
    /// valid Preference or an invalid policy, or `KUBERC` names a file that
    /// is not there.
    KubercUnreadable = "kuberc.unreadable", InvalidInput;

    // The kubeconfig files.
    KubeconfigUnreadable = "kubeconfig.unreadable", InvalidInput;
    KubeconfigUnparsable = "kubeconfig.unparsable", InvalidInput;
    KubeconfigUnmergeable = "kubeconfig.unmergeable", InvalidInput;
    KubeconfigUnwatched = "kubeconfig.unwatched", Unavailable;

    // A context of the catalog.
    ContextNotListed = "context.not-listed", NotFound;
    ContextEmpty = "context.empty", InvalidInput;
    ContextMissingCluster = "context.missing-cluster", InvalidInput;
    ContextMissingUser = "context.missing-user", InvalidInput;
    /// Its kubeconfig entry cannot build clients.
    ContextInvalid = "context.invalid", InvalidInput;
    ContextNoPlugin = "context.no-plugin", NotFound;

    // Twigo's policy and the changes of a context's mode.
    PolicyBlocked = "policy.blocked", Permissions;
    PolicyFileUnreadable = "policy.file-unreadable", Permissions;
    PolicyFileSetsMode = "policy.file-sets-mode", Permissions;
    PolicyNotLocked = "policy.not-locked", InvalidInput;
    PolicyChanged = "policy.changed", Conflict;
    /// The person's protection file cannot be read, so every context the
    /// policy file sets no mode for is read-only and no change of
    /// protection is made.
    ProtectionUnreadable = "protection.unreadable", Permissions;
    /// A change of protection could not be saved, so it was not made.
    ProtectionUnsaved = "protection.unsaved", Internal;
    /// The person's protection file can be read, or is not there, so there
    /// is nothing to start over from.
    ProtectionReadable = "protection.readable", InvalidInput;
    /// The person's protection file that could not be read reads now, as
    /// one restored by hand does, so Twigo did not start over, which would
    /// set aside the choices it holds: it takes the file from its next
    /// start.
    ProtectionRestored = "protection.restored", Conflict;
    /// The person's protection file that cannot be read could not be moved
    /// aside, so Twigo did not start over.
    ProtectionUnmoved = "protection.unmoved", Internal;
    /// The MCP clients' grants file cannot be read, so no agent reads
    /// through Twigo and no client or grant is made.
    GrantsUnreadable = "grants.unreadable", Permissions;
    /// A client or a grant could not be saved: one made or given was not,
    /// and one forgotten or withdrawn ended now but may come back at the
    /// next start.
    GrantsUnsaved = "grants.unsaved", Internal;
    GrantsNoClient = "grants.no-client", NotFound;
    /// Twigo cannot name its own binary, which an agent's launch command
    /// runs, so it made no client.
    McpBinaryUnknown = "mcp.binary-unknown", Internal;
    /// Twigo runs from a place that is gone once it quits, a disk image or
    /// the copy macOS runs a downloaded app from, so an agent's launch
    /// command could not start it, and no client was made.
    McpBinaryMoves = "mcp.binary-moves", Unavailable;

    // What the server or the cluster answered that Twigo cannot use.
    AnswerUndecodable = "answer.undecodable", Internal;
    DiscoveryNotAggregated = "discovery.not-aggregated", Unavailable;
    OpenapiNoKind = "openapi.no-kind", NotFound;
    OpenapiNotListed = "openapi.not-listed", NotFound;
    OpenapiUnreadable = "openapi.unreadable", Unavailable;

    EnvironmentUnresolved = "environment.unresolved", Internal;

    // Port forwards.
    ForwardNotFound = "forward.not-found", NotFound;
    ForwardInvalidPort = "forward.invalid-port", InvalidInput;
    ForwardNoPort = "forward.no-port", InvalidInput;
    ForwardUnsupportedTarget = "forward.unsupported-target", InvalidInput;
    ForwardPortInUse = "forward.port-in-use", Conflict;
    ForwardPortNotPermitted = "forward.port-not-permitted", Conflict;
    ForwardListenFailed = "forward.listen-failed", Internal;
    ForwardNoReadyPod = "forward.no-ready-pod", Unavailable;
    ForwardPortRefused = "forward.port-refused", Unavailable;
    ForwardWaitingForSlot = "forward.waiting-for-slot", Unavailable;
    ForwardClusterUnanswered = "forward.cluster-unanswered", Unavailable;

    /// The object that a session, or a command that was sent, follows is gone.
    TargetGone = "target.gone", NotFound;

    // Twigo's own files, which fail without a request.
    StateSetAside = "state.set-aside", Internal;
    StateUnsaved = "state.unsaved", Internal;
    StateReserved = "state.reserved", Permissions;
    StateNotJson = "state.not-json", InvalidInput;
    SpaceNotFound = "space.not-found", NotFound;
    TrustSetAside = "trust.set-aside", Internal;
    TrustUnsaved = "trust.unsaved", Internal;
    AuditOff = "audit.off", Internal;
    AuditUnwritten = "audit.unwritten", Internal;
    TokensUnsaved = "tokens.unsaved", Internal;
    FileUnwritten = "file.unwritten", Internal;
    FileUnrevealed = "file.unrevealed", Internal;
    FileDialogFailed = "file.dialog-failed", Internal;
    FileNotLocal = "file.not-local", InvalidInput;

    // The store of extensions and what it installed (ARCHITECTURE 5.3).
    /// Its index did not come, or is none that this Twigo can read.
    ExtensionsUnreachable = "extensions.unreachable", Unavailable;
    /// The store offers no extension of that name, none was installed, or none
    /// in use has the action asked for, or its action the input given.
    ExtensionsNotFound = "extensions.not-found", NotFound;
    /// An extension could not be installed or removed.
    ExtensionsUnsaved = "extensions.unsaved", Internal;
    /// The file of those installed could not be read, so none of them is.
    ExtensionsSetAside = "extensions.set-aside", Internal;
    /// An expression of an extension failed on the object it was asked for.
    ExtensionsFailed = "extensions.failed", InvalidInput;

    // The files a person writes beside Twigo's own, and their saves: Rust
    // finds what is wrong in `settings.json` and the shape of `keybindings.json`,
    // the webview what is wrong in a rule it got.
    /// `settings.json` is not JSONC, its top is not an object, or it cannot
    /// be read: an I/O error, or a symbolic link on the way to it whose end
    /// is missing.
    SettingsUnreadable = "settings.unreadable", InvalidInput;
    /// A value that does not fit its key, an unknown key, a key a
    /// `[context:…]` section may not set, or a section whose glob does not
    /// parse.
    SettingsInvalid = "settings.invalid", InvalidInput;
    /// `keybindings.json` is not JSONC, its top is not an array, or it
    /// cannot be read: an I/O error, or a symbolic link on the way to it
    /// whose end is missing.
    KeybindingsUnreadable = "keybindings.unreadable", InvalidInput;
    /// A rule Rust cannot read: not an object, a `command` missing, a `key`
    /// missing from a rule that removes nothing, either not a string, a
    /// `when` that is not a string, or a field it does not know.
    KeybindingsInvalid = "keybindings.invalid", InvalidInput;
    /// A rule whose command no registry holds.
    KeybindingsUnknownCommand = "keybindings.unknown-command", InvalidInput;
    KeybindingsKeyInvalid = "keybindings.key-invalid", InvalidInput;
    /// A rule's key that the active layout cannot type.
    KeybindingsKeyUnmapped = "keybindings.key-unmapped", InvalidInput;
    KeybindingsWhenInvalid = "keybindings.when-invalid", InvalidInput;
    /// A rule's `when` that names a context key no registry holds.
    KeybindingsUnknownContextKey = "keybindings.unknown-context-key", InvalidInput;
    /// A save whose base is no longer the file on disk.
    UserFileChanged = "user-file.changed", Conflict;
    /// A save that could not be written.
    UserFileUnsaved = "user-file.unsaved", Internal;

    InternalPanic = "internal.panic", Internal;
    InternalIpc = "internal.ipc", Internal;
    /// A request that Rust refuses or cannot build: what the webview sent
    /// that no window sends.
    InternalRequest = "internal.request", Internal;

    // The outcomes of commands that change a cluster.
    /// The object was replaced or changed since the person looked.
    ActionObjectChanged = "action.object-changed", Conflict;
    ActionClusterChanged = "action.cluster-changed", Conflict;
    ActionModeChanged = "action.mode-changed", Conflict;
    ActionKeptChanging = "action.kept-changing", Conflict;
    /// It is so already, or there is nothing to do.
    ActionNoChange = "action.no-change", InvalidInput;
    ActionUnsupportedKind = "action.unsupported-kind", InvalidInput;
    ActionPaused = "action.paused", InvalidInput;
    ActionNoTarget = "action.no-target", InvalidInput;
    ActionMixedTargets = "action.mixed-targets", InvalidInput;
    ActionUnquotable = "action.unquotable", InvalidInput;
    ActionDrainRefused = "action.drain-refused", InvalidInput;
    /// The revision a rollback or its undo returns to is gone.
    ActionRevisionGone = "action.revision-gone", NotFound;
    /// An action of an extension cannot be done with the object now, as the
    /// extension says.
    ActionNotOffered = "action.not-offered", InvalidInput;
    /// An input of an extension's action holds nothing, or what it does not
    /// take.
    ActionUnanswered = "action.unanswered", InvalidInput;
    /// What an extension's action started ended badly, as the extension reads
    /// it on the object it follows.
    ActionEndedBadly = "action.ended-badly", Unavailable;
    /// The command was stopped before this request of it went out, which its
    /// run turns into its own end.
    ActionStopped = "action.stopped", Conflict;
    ApplyInvalidEdit = "apply.invalid-edit", InvalidInput;
    ApplyMaskedValue = "apply.masked-value", InvalidInput;
    ApplyWrongTarget = "apply.wrong-target", InvalidInput;
    ApplyKindNotServed = "apply.kind-not-served", NotFound;
    ApplyNoObject = "apply.no-object", InvalidInput;
    ApplyNoNamespace = "apply.no-namespace", InvalidInput;
    /// The name or namespace of a manifest can be no segment of a request's
    /// path.
    ApplyInvalidName = "apply.invalid-name", InvalidInput;
    ApplyIntegerTooLarge = "apply.integer-too-large", InvalidInput;
    ApplyOtherVersion = "apply.other-version", Conflict;
    UndoNothing = "undo.nothing", NotFound;
    UndoEnded = "undo.ended", Conflict;
    TriggerJobExists = "trigger.job-exists", Conflict;
    BusNotWaiting = "bus.not-waiting", NotFound;
    BusPreviewReplaced = "bus.preview-replaced", Conflict;
    WindowGone = "window.gone", Unavailable;
    /// A command its page sent before, which a transport sent again: the
    /// first ran, and this one does not.
    CommandRepeated = "command.repeated", Conflict;
    SubscriptionNotFound = "subscription.not-found", NotFound;
    AppQuitting = "app.quitting", Unavailable;

    // The person's answers.
    ApprovalGone = "approval.gone", NotFound;
    ApprovalUnmarked = "approval.unmarked", InvalidInput;
    ApprovalMarked = "approval.marked", InvalidInput;
    ApprovalOnceOnly = "approval.once-only", InvalidInput;
    ConfirmNameMismatch = "confirm.name-mismatch", InvalidInput;
    ConfirmCountdown = "confirm.countdown", InvalidInput;
    OfferGone = "offer.gone", NotFound;
    OfferAnswering = "offer.answering", Conflict;
    OfferChanged = "offer.changed", Conflict;
    OfferLocked = "offer.locked", Conflict;
    OfferUnmoved = "offer.unmoved", Internal;

    // Sessions: shells, terminals and logs.
    SessionStarted = "session.started", Conflict;
    SessionBusy = "session.busy", Timeout;
    SessionNoPlace = "session.no-place", Conflict;
    ShellNoContainer = "shell.no-container", NotFound;
    ShellPodNotRunning = "shell.pod-not-running", Conflict;
    /// The kubelet never adds a container to such a pod: a static or a
    /// Windows one.
    DebugUnsupportedPod = "debug.unsupported-pod", InvalidInput;
    DebugContainerEnded = "debug.container-ended", Unavailable;
    /// The API server refused the WebSocket upgrade of an exec, an attach or
    /// a port-forward, and an access review says the person may not `get` the
    /// subresource, which every release asks of it.
    StreamGetRefused = "stream.get-refused", Forbidden;
    /// The same refusal, with `get` allowed and `create` not, which the API
    /// server asks as well from 1.35.
    StreamCreateRefused = "stream.create-refused", Forbidden;
    TerminalStartFailed = "terminal.start-failed", Unavailable;
    TerminalWaitFailed = "terminal.wait-failed", Internal;
    TerminalKubeconfigPath = "terminal.kubeconfig-path", InvalidInput;
    LogsUnsupportedTarget = "logs.unsupported-target", InvalidInput;
    LogsInvalidTime = "logs.invalid-time", InvalidInput;
    LogsNoPrevious = "logs.no-previous", NotFound;
    LogsStreamFailed = "logs.stream-failed", Unavailable;

    FilterInvalidRegex = "filter.invalid-regex", InvalidInput;
    FilterInvalidSelector = "filter.invalid-selector", InvalidInput;

    ObjectNotListed = "object.not-listed", NotFound;
    ObjectValuesWithheld = "object.values-withheld", Forbidden;
    SecretNotASecret = "secret.not-a-secret", InvalidInput;
    SecretNoKey = "secret.no-key", NotFound;

    // A release Secret that does not hold a release Twigo can read.
    /// Not base64, not gzip or JSON, not a release, or labels that its
    /// payload does not match.
    HelmNotARelease = "helm.not-a-release", InvalidInput;
    /// Its gzip stream or JSON ends early.
    HelmTruncated = "helm.truncated", InvalidInput;
    /// It inflates past the bound Twigo reads a release to.
    HelmTooLarge = "helm.too-large", InvalidInput;
    /// A revision asked for that Helm no longer keeps.
    HelmRevisionGone = "helm.revision-gone", NotFound;
    /// A Reveal's place that the revision does not hold.
    HelmNoValue = "helm.no-value", NotFound;

    ProxyUnbound = "proxy.unbound", Internal;
    LinkRefused = "link.refused", InvalidInput;
    LinkOpenFailed = "link.open-failed", Internal;
    KeyboardUnavailable = "keyboard.unavailable", Unavailable;
    KeyboardNotFound = "keyboard.not-found", NotFound;

    /// An MCP client that the grants' file does not hold: forgotten, never
    /// made, or a file that could not be read.
    McpNotConnected = "mcp.not-connected", Permissions;
    /// An MCP client's arguments contradict themselves or what they name.
    McpInvalidArgument = "mcp.invalid-argument", InvalidInput;
    /// One object that an MCP client's read returned is over the size cap of
    /// a result, which only fewer of its fields make smaller.
    McpTooLarge = "mcp.too-large", InvalidInput;
    /// An MCP client made more calls than Twigo answers in the time.
    McpRateLimited = "mcp.rate-limited", Unavailable;
    /// A call that reached `twigo mcp` while no Twigo served the socket.
    McpNotRunning = "mcp.not-running", Unavailable;
    /// A kind's name that nothing the context serves answers to.
    KindUnknown = "kind.unknown", NotFound;
    /// A kind's name that more than one group serves, none of them the core.
    KindAmbiguous = "kind.ambiguous", InvalidInput;
    /// No draft by that id, or none of this MCP client's: it never was, or
    /// it ended.
    DraftGone = "draft.gone", NotFound;
    /// A draft of a Secret, or of a ConfigMap that holds a Helm release,
    /// whose values an agent never reads.
    DraftSecret = "draft.secret", Permissions;
    /// An operation of a draft on, under or over a value the agent reads
    /// masked, or not at all.
    DraftMasked = "draft.masked", Permissions;
    /// A `test` operation of a draft found another value.
    DraftTestFailed = "draft.test-failed", Conflict;
    /// Operations of a draft that do not apply to the object: a path that
    /// is not there.
    DraftInvalidPatch = "draft.invalid-patch", InvalidInput;
    /// The server forbade a request of a draft's dry run with the person's
    /// credential, the read of the object or of the cluster's OpenAPI
    /// document as RBAC may, or the dry run itself as RBAC, an admission
    /// policy or a quota may.
    DraftForbidden = "draft.forbidden", Forbidden;
    /// An edit names an agent's draft of another context or object than its
    /// own.
    DraftWrongTarget = "draft.wrong-target", InvalidInput;
    /// A draft that creates an object that exists, which a draft of an
    /// update changes.
    DraftExists = "draft.exists", Conflict;
}
