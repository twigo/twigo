use std::any::TypeId;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

use ts_rs::{Config, TS, TypeVisitor};

use crate::command::{
    AccessReview, ApplyPreview, ApprovalAnswerSend, ApprovalsWatch, ClusterVersionGet, Command,
    CommandCancel, CommandExecute, CommandPlan, ContextAuthWatch, ContextRelock, ContextSignIn,
    ContextSignInCancel, ContextsWatch, DiagnosticsLog, ExecReviewGet, ExecTrust, ForwardPortsGet,
    ForwardRemove, ForwardResume, ForwardStart, ForwardStop, ForwardsWatch, HelmCompare,
    HelmListSubscribe, HelmReleaseAck, HelmReleaseClose, HelmReleaseOpen, HelmReleaseSetView,
    KeyboardLayoutWatch, KubeconfigOfferAnswerSend, KubeconfigOffersWatch, ListAck, ListQueryOnce,
    ListSetView, ListSetWindow, ListSubscribe, ListUnsubscribe, LogLevelSet, LogReveal, LogsAck,
    LogsClose, LogsDownload, LogsOpen, LogsSetSource, LogsSetView, LogsSetWindow, NamespacesList,
    ObjectAck, ObjectClose, ObjectOpen, ObjectSetParts, ObjectValues, PageIdGet, ProblemsWatch,
    ReportOpenIssue, ReportProblem, ReportSave, ResourcesWatch, SchemaGet, ShellAcknowledge,
    ShellClose, ShellContainersGet, ShellEnvironmentRetry, ShellEnvironmentWatch, ShellOpen,
    ShellSendInput, ShellSetSize, SpaceOpen, SpacesList, StateLoad, StateSet, TerminalCreate,
    UrlOpen,
};
use crate::{ErrorCode, PageId, SEND_HEADER, ShellEvent};

/// The TypeScript module of `packages/protocol`: every type the commands
/// reach, the `Commands` table that types its invoke client, and the names of
/// the headers that name a command's page and its number in the page.
pub fn typescript() -> String {
    let mut module = Module {
        cfg: Config::new().with_large_int("number"),
        seen: HashSet::new(),
        declarations: BTreeMap::new(),
        commands: String::new(),
    };
    module.command::<PageIdGet>();
    module.command::<SpacesList>();
    module.command::<ContextsWatch>();
    module.command::<ContextRelock>();
    module.command::<CommandPlan>();
    module.command::<CommandExecute>();
    module.command::<CommandCancel>();
    module.command::<AccessReview>();
    module.command::<ApplyPreview>();
    module.command::<SpaceOpen>();
    module.command::<ResourcesWatch>();
    module.command::<NamespacesList>();
    module.command::<ClusterVersionGet>();
    module.command::<ListSubscribe>();
    module.command::<ListQueryOnce>();
    module.command::<ListSetWindow>();
    module.command::<ListSetView>();
    module.command::<ListAck>();
    module.command::<ListUnsubscribe>();
    module.command::<ObjectOpen>();
    module.command::<ObjectSetParts>();
    module.command::<ObjectAck>();
    module.command::<ObjectValues>();
    module.command::<ObjectClose>();
    module.command::<HelmListSubscribe>();
    module.command::<HelmReleaseOpen>();
    module.command::<HelmReleaseSetView>();
    module.command::<HelmReleaseAck>();
    module.command::<HelmReleaseClose>();
    module.command::<HelmCompare>();
    module.command::<SchemaGet>();
    module.command::<ShellContainersGet>();
    module.command::<ShellOpen>();
    module.visit::<ShellEvent>();
    module.command::<ShellSendInput>();
    module.command::<ShellSetSize>();
    module.command::<ShellAcknowledge>();
    module.command::<ShellClose>();
    module.command::<TerminalCreate>();
    module.command::<KubeconfigOffersWatch>();
    module.command::<KubeconfigOfferAnswerSend>();
    module.command::<ForwardPortsGet>();
    module.command::<ForwardStart>();
    module.command::<ForwardStop>();
    module.command::<ForwardResume>();
    module.command::<ForwardRemove>();
    module.command::<ForwardsWatch>();
    module.command::<LogsOpen>();
    module.command::<LogsSetSource>();
    module.command::<LogsSetView>();
    module.command::<LogsSetWindow>();
    module.command::<LogsAck>();
    module.command::<LogsDownload>();
    module.command::<LogsClose>();
    module.command::<KeyboardLayoutWatch>();
    module.command::<StateLoad>();
    module.command::<StateSet>();
    module.command::<ProblemsWatch>();
    module.command::<ShellEnvironmentWatch>();
    module.command::<ShellEnvironmentRetry>();
    module.command::<ContextAuthWatch>();
    module.command::<ContextSignIn>();
    module.command::<ContextSignInCancel>();
    module.command::<ExecReviewGet>();
    module.command::<ExecTrust>();
    module.command::<ApprovalsWatch>();
    module.command::<ApprovalAnswerSend>();
    module.command::<UrlOpen>();
    module.command::<DiagnosticsLog>();
    module.command::<LogReveal>();
    module.command::<LogLevelSet>();
    module.command::<ReportProblem>();
    module.command::<ReportOpenIssue>();
    module.command::<ReportSave>();

    let mut out = String::from(
        "// Generated from crates/twigo-ipc: TWIGO_UPDATE_TYPESCRIPT=1 cargo test -p twigo-ipc --test ipc typescript\n",
    );
    for declaration in module.declarations.values() {
        out.push('\n');
        out.push_str(declaration);
        out.push('\n');
    }
    out.push_str("\nexport type Commands = {\n");
    out.push_str(&module.commands);
    out.push_str("};\n");
    writeln!(
        out,
        "\nexport const PAGE_HEADER = {};",
        serde_json::to_string(PageId::HEADER).expect("a header serializes")
    )
    .expect("writing to a String cannot fail");
    writeln!(
        out,
        "\nexport const SEND_HEADER = {};",
        serde_json::to_string(SEND_HEADER).expect("a header serializes")
    )
    .expect("writing to a String cannot fail");
    out
}

/// The kind of every error code, as the table the mock reads beside the
/// generated module, so that it cannot disagree with `ErrorCode::kind`.
pub fn error_kinds() -> String {
    let mut out = String::from(
        "// Generated from crates/twigo-ipc: TWIGO_UPDATE_TYPESCRIPT=1 cargo test -p twigo-ipc --test ipc typescript\n\n",
    );
    out.push_str("import type { ErrorCode, ErrorKind } from \"./generated\";\n\n");
    out.push_str("export const ERROR_KINDS: Record<ErrorCode, ErrorKind> = {\n");
    for code in ErrorCode::ALL {
        let (wire, kind) = (
            serde_json::to_string(code).expect("a code serializes"),
            serde_json::to_string(&code.kind()).expect("a kind serializes"),
        );
        writeln!(out, "  {wire}: {kind},").expect("writing to a String cannot fail");
    }
    out.push_str("};\n");
    out
}

struct Module {
    cfg: Config,
    /// Every type visited, wrappers such as `Vec<T>` too: a wrapper visits
    /// its parameter's dependencies directly, so a recursive type would
    /// recurse forever through it.
    seen: HashSet<TypeId>,
    declarations: BTreeMap<String, String>,
    commands: String,
}

impl Module {
    fn command<C: Command>(&mut self) {
        self.visit::<C::Request>();
        self.visit::<C::Response>();
        self.visit::<C::Message>();
        let cfg = &self.cfg;
        writeln!(
            self.commands,
            "  {}: {{ request: {}; response: {}; message: {} }};",
            C::NAME,
            C::Request::name(cfg),
            C::Response::name(cfg),
            C::Message::name(cfg),
        )
        .expect("writing to a String cannot fail");
    }
}

impl TypeVisitor for Module {
    fn visit<T: TS + 'static + ?Sized>(&mut self) {
        if !self.seen.insert(TypeId::of::<T>()) {
            return;
        }
        if T::output_path().is_some() {
            let name = T::ident(&self.cfg);
            let declaration = format!(
                "{}export {}",
                T::docs().unwrap_or_default(),
                T::decl(&self.cfg)
            );
            self.declarations.insert(name, declaration);
        }
        T::visit_dependencies(self);
        // A wrapper such as Vec<T> reaches T only as a generic.
        T::visit_generics(self);
    }
}
