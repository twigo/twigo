//! `settings.json` read into its layers (ARCHITECTURE 4.8): the person's
//! values over the defaults, each key on its own, and the `[context:<glob>]`
//! sections over them for the contexts their globs match.

use std::collections::HashSet;
use std::sync::LazyLock;

use jsonc_parser::ast::{ObjectProp, Value as Node};
use jsonc_parser::common::Ranged;
use regex::Regex;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use twigo_ipc::{ContextSettings, ErrorCode, IpcError, Settings};
use twigo_policy::ContextGlob;

use super::jsonc::{self, Places, last_of_each, name, value};

/// The one key that reads closed, `true`, wherever its value cannot be read:
/// losing the file must not loosen what it tightens.
pub(super) const CLOSED: &str = "terminal.usePolicyProxy";

/// The most places a problem's words list.
const LISTED: usize = 3;

const KEPT: &str = "Twigo keeps the settings it last read, or its defaults, and every new terminal goes through the policy proxy";

static SECTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(Settings::CONTEXT_SECTION).expect("a section's key is a regex"));

static KEYS: LazyLock<HashSet<String>> = LazyLock::new(|| keys(&Settings::default()));
static SECTION_KEYS: LazyLock<HashSet<String>> =
    LazyLock::new(|| keys(&ContextSettings::default()));

fn keys(declared: &impl serde::Serialize) -> HashSet<String> {
    match serde_json::to_value(declared) {
        Ok(Value::Object(keys)) => keys.into_iter().map(|(key, _)| key).collect(),
        _ => unreachable!("the settings are a JSON object"),
    }
}

/// The settings as the file sets them: the last that could be read, which a
/// file that cannot be read leaves in place, with `terminal.usePolicyProxy`
/// closed.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Layers {
    pub(crate) top: Settings,
    /// The values `top` was read from, which a section's are set over.
    set: Map<String, Value>,
    /// In the file's order.
    sections: Vec<Section>,
    /// `terminal.usePolicyProxy` reads `true` for every context.
    closed: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Section {
    glob: ContextGlob,
    set: Map<String, Value>,
    /// Its `terminal.usePolicyProxy` cannot be read, so it reads `true` for
    /// the contexts its glob matches.
    closed: bool,
}

/// The settings of one context.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ForContext {
    pub(crate) settings: ContextSettings,
    /// `terminal.usePolicyProxy` could not be read for the context, so it
    /// reads `true`.
    pub(crate) unreadable: bool,
}

/// Why a text holds no settings, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unreadable {
    Unparsed(usize),
    NotAnObject(usize),
}

/// A place whose key or value the reader left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Fault {
    pub(super) place: Place,
    /// The byte it starts at.
    pub(super) at: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    UnknownKey,
    Unfit,
    NotASection,
    SectionKey,
    Glob,
}

impl Place {
    fn words(self) -> &'static str {
        match self {
            Place::UnknownKey => "a key Twigo does not know",
            Place::Unfit => "a value that does not fit its key",
            Place::NotASection => "a [context:…] section that is not an object",
            Place::SectionKey => "a key a [context:…] section cannot set",
            Place::Glob => "a context glob that does not parse",
        }
    }
}

impl Layers {
    /// The settings of `context`: the top's, with every section whose glob
    /// matches it set over them in the file's order.
    pub(crate) fn for_context(&self, context: &str) -> ForContext {
        let (mut set, mut settings) = (self.set.clone(), self.top.context.clone());
        let mut unreadable = self.closed;
        for section in &self.sections {
            if !section.glob.matches(context) {
                continue;
            }
            unreadable |= section.closed;
            for (key, value) in &section.set {
                if let Some(read) = with(&mut set, key, value) {
                    settings = read;
                }
            }
        }
        ForContext {
            settings,
            unreadable,
        }
    }

    /// These values, with `terminal.usePolicyProxy` closed everywhere, as
    /// a file that cannot be read leaves them.
    pub(super) fn closed(&self) -> Self {
        Self {
            closed: true,
            ..self.clone()
        }
    }
}

/// The settings `text` sets, with the places it left out.
pub(super) fn read(text: &str) -> Result<(Layers, Vec<Fault>), Unreadable> {
    let root = jsonc::parse(text).map_err(|range| Unreadable::Unparsed(range.start))?;
    let mut layers = Layers::default();
    let mut faults = Vec::new();
    let Some(root) = root else {
        return Ok((layers, faults));
    };
    let Node::Object(root) = root else {
        return Err(Unreadable::NotAnObject(root.start()));
    };
    for prop in last_of_each(&root) {
        let key = name(prop);
        if let Some(glob) = SECTION.captures(key).and_then(|found| found.get(1)) {
            read_section(glob.as_str(), prop, &mut layers, &mut faults);
        } else if !KEYS.contains(key) {
            faults.push(at(Place::UnknownKey, &prop.name));
        } else if let Some(top) = with(&mut layers.set, key, &value(&prop.value)) {
            layers.top = top;
        } else {
            faults.push(at(Place::Unfit, &prop.value));
            layers.closed |= key == CLOSED;
        }
    }
    Ok((layers, faults))
}

fn read_section(glob: &str, prop: &ObjectProp<'_>, layers: &mut Layers, faults: &mut Vec<Fault>) {
    let Node::Object(body) = &prop.value else {
        faults.push(at(Place::NotASection, &prop.value));
        return;
    };
    let mut set = Map::new();
    let mut closed = false;
    let mut tightens = false;
    for prop in last_of_each(body) {
        let key = name(prop);
        if !SECTION_KEYS.contains(key) {
            faults.push(at(Place::SectionKey, &prop.name));
            continue;
        }
        let value = value(&prop.value);
        tightens |= key == CLOSED && value != Value::Bool(false);
        if with::<ContextSettings>(&mut set, key, &value).is_none() {
            faults.push(at(Place::Unfit, &prop.value));
            closed |= key == CLOSED;
        }
    }
    match ContextGlob::new(glob) {
        Ok(glob) => layers.sections.push(Section { glob, set, closed }),
        Err(_) => {
            faults.push(at(Place::Glob, &prop.name));
            // Where it would tighten, nothing says which contexts it meant.
            layers.closed |= tightens;
        }
    }
}

fn at(place: Place, node: &impl Ranged) -> Fault {
    Fault {
        place,
        at: node.start(),
    }
}

/// `T` read from `set` with `key` set to `value`, which `set` then keeps;
/// none where the value does not fit, and `set` stays as it was.
fn with<T: DeserializeOwned>(set: &mut Map<String, Value>, key: &str, value: &Value) -> Option<T> {
    let before = set.insert(key.to_owned(), value.clone());
    match serde_json::from_value(Value::Object(set.clone())) {
        Ok(read) => Some(read),
        Err(_) => {
            match before {
                Some(before) => set.insert(key.to_owned(), before),
                None => set.remove(key),
            };
            None
        }
    }
}

/// What `settings.json` cannot be, `why` in words, at the start of the run
/// or after it.
pub(super) fn unreadable(why: &str) -> IpcError {
    IpcError::new(
        ErrorCode::SettingsUnreadable,
        format!("settings.json {why}: until it can be read, {KEPT}."),
    )
}

impl Unreadable {
    pub(super) fn problem(self, places: &Places) -> IpcError {
        let (what, byte) = match self {
            Unreadable::Unparsed(byte) => ("does not parse", byte),
            Unreadable::NotAnObject(byte) => ("is not an object", byte),
        };
        let (line, column) = places.at(byte);
        unreadable(&format!("{what} at line {line}, column {column}"))
    }
}

/// The problem of the places a read left out, none for a clean read.
pub(super) fn invalid(faults: &[Fault], places: &Places) -> Option<IpcError> {
    if faults.is_empty() {
        return None;
    }
    let mut listed: Vec<_> = faults
        .iter()
        .take(LISTED)
        .map(|fault| {
            let (line, column) = places.at(fault.at);
            format!("{} at line {line}, column {column}", fault.place.words())
        })
        .collect();
    if faults.len() > LISTED {
        listed.push(format!("{} more", faults.len() - LISTED));
    }
    let last = listed.pop().expect("a fault at least");
    let list = if listed.is_empty() {
        last
    } else {
        format!("{}, and {last}", listed.join(", "))
    };
    Some(IpcError::new(
        ErrorCode::SettingsInvalid,
        format!("settings.json has {list}, which Twigo leaves out."),
    ))
}
