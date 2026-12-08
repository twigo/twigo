//! `keybindings.json` read into its rules: the shape of each and its
//! places, which the webview checks and resolves (ARCHITECTURE 5.2).

use jsonc_parser::ast::{ObjectProp, Value as Node};
use jsonc_parser::common::Ranged;
use twigo_ipc::{ErrorCode, FileProblem, Placed, TextSpan, UserRule};

use super::jsonc::{self, Places, last_of_each, name, value};

/// The rules of `text` in its order, and the places it could not read: a
/// text that does not parse, or is not a list, has none.
pub(super) fn read(text: &str) -> (Vec<UserRule>, Vec<FileProblem>) {
    let places = Places::of(text);
    let unreadable = |node: &dyn Ranged, why: &str| {
        let problem = problem(&places, node, ErrorCode::KeybindingsUnreadable, why);
        (Vec::new(), vec![problem])
    };
    let root = match jsonc::parse(text) {
        Ok(Some(root)) => root,
        Ok(None) => return (Vec::new(), Vec::new()),
        Err(range) => {
            return unreadable(
                &range,
                "keybindings.json does not parse here: Twigo reads none of its rules until it does.",
            );
        }
    };
    let Node::Array(rules) = &root else {
        return unreadable(
            &root,
            "keybindings.json is a list of rules: Twigo reads none of them until it is one.",
        );
    };
    let mut read = Reader {
        places: &places,
        rules: Vec::new(),
        problems: Vec::new(),
    };
    for rule in &rules.elements {
        read.rule(rule);
    }
    (read.rules, read.problems)
}

/// What a file that cannot be read gives the webview: no rules, and why.
pub(super) fn unread(why: impl std::fmt::Display) -> FileProblem {
    FileProblem {
        span: TextSpan { start: 0, end: 0 },
        code: ErrorCode::KeybindingsUnreadable,
        message: format!(
            "keybindings.json cannot be read ({why}): Twigo reads none of its rules until it can."
        ),
    }
}

struct Reader<'p> {
    places: &'p Places,
    rules: Vec<UserRule>,
    problems: Vec<FileProblem>,
}

impl Reader<'_> {
    /// Keeps `node` as a rule where its shape is one, else says why not.
    fn rule(&mut self, node: &Node<'_>) {
        let Node::Object(object) = node else {
            return self.invalid(node, "A rule is an object, with a key and a command.");
        };
        let before = self.problems.len();
        let props = last_of_each(object);
        let (mut key, mut command, mut when, mut args) = (None, None, None, None);
        for prop in &props {
            match name(prop) {
                "key" => key = self.string(prop, "A rule's key is a string."),
                "command" => command = self.string(prop, "A rule's command is a string."),
                "when" => when = self.string(prop, "A rule's when is a string."),
                "args" => args = Some(value(&prop.value)),
                _ => self.invalid(&prop.name, "A rule takes only key, command, when and args."),
            }
        }
        let named = |field: &str| props.iter().any(|prop| name(prop) == field);
        if !named("command") {
            self.invalid(node, "A rule needs a command.");
        }
        let binds = command
            .as_ref()
            .is_some_and(|command: &Placed<String>| !command.value.starts_with('-'));
        if binds && !named("key") {
            self.invalid(
                node,
                "A rule needs a key, unless its command starts with - to remove the command's bindings.",
            );
        }
        if let Some(command) = command
            && self.problems.len() == before
        {
            self.rules.push(UserRule {
                span: self.places.span(node.range()),
                key,
                command,
                when,
                args,
            });
        }
    }

    fn string(&mut self, prop: &ObjectProp<'_>, why: &str) -> Option<Placed<String>> {
        let Node::StringLit(literal) = &prop.value else {
            self.invalid(&prop.value, why);
            return None;
        };
        Some(Placed {
            value: literal.value.to_string(),
            span: self.places.span(literal.range),
        })
    }

    fn invalid(&mut self, node: &dyn Ranged, why: &str) {
        let problem = problem(self.places, node, ErrorCode::KeybindingsInvalid, why);
        self.problems.push(problem);
    }
}

fn problem(places: &Places, node: &dyn Ranged, code: ErrorCode, why: &str) -> FileProblem {
    FileProblem {
        span: places.span(node.range()),
        code,
        message: why.to_owned(),
    }
}
