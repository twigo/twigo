use std::any::TypeId;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

use ts_rs::{Config, TS, TypeVisitor};

use crate::command::Command;
use crate::{ErrorCode, PageId, SEND_HEADER, Settings, ShellEvent};

/// The TypeScript module of `packages/protocol`: every type the commands
/// reach, the `Commands` table that types its clients, what Tauri's client
/// names outside it: the command that asks for the page's id, and the
/// headers that name a command's page and its number in the page, and the
/// JSON Schema that the editor of `settings.json` checks it against.
pub fn typescript() -> String {
    let mut module = Module {
        cfg: Config::new().with_large_int("number"),
        seen: HashSet::new(),
        declarations: BTreeMap::new(),
        commands: String::new(),
    };
    commands(&mut module);
    module.visit::<ShellEvent>();
    module.visit::<PageId>();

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
        "\nexport const PAGE_ID_COMMAND = {};",
        serde_json::to_string(PageId::COMMAND).expect("a name serializes")
    )
    .expect("writing to a String cannot fail");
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
    writeln!(
        out,
        "\nexport const SETTINGS_SCHEMA: object = {};",
        serde_json::to_string_pretty(&Settings::schema()).expect("a schema serializes")
    )
    .expect("writing to a String cannot fail");
    out
}

/// The kind of every error code, as the table the webview reads beside the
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

macro_rules! declare {
    ($($command:ty),* $(,)?) => {
        fn commands(module: &mut Module) {
            $(module.command::<$command>();)*
        }
    };
}

crate::commands!(declare);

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
