//! The files a person writes beside Twigo's own (ARCHITECTURE 4.8, 5.2):
//! `settings.json` and `keybindings.json`, JSONC that Rust reads, watches
//! and saves for the page. The settings are declared here once; the rules
//! of `keybindings.json` reach the webview as Rust read them, with their
//! places, and the webview checks and resolves them.

use schemars::generate::SchemaSettings;
use schemars::transform::{RecursiveTransform, Transform};
use schemars::{JsonSchema, Schema};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use ts_rs::TS;

use crate::ErrorCode;

/// One of the two files a person writes beside Twigo's own. The page never
/// names a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum UserFile {
    Settings,
    Keybindings,
}

/// Names one content of a user file, so a save can say what it was edited
/// from. Opaque to the page; equal for equal bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
pub struct FileVersion(pub String);

/// A span of `keybindings.json`'s text, in UTF-16 code units from its
/// start, as the editor's model counts (`getPositionAt`). A problem of
/// `settings.json` says its line and column in its words instead, through
/// `problems_watch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct TextSpan {
    pub start: u32,
    pub end: u32,
}

/// Something wrong at a place in `keybindings.json`, which the webview
/// reports with its own findings. Its words name the place's kind, never the
/// person's text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct FileProblem {
    pub span: TextSpan,
    pub code: ErrorCode,
    pub message: String,
}

/// A user file's text as it is on disk, without a leading byte order mark,
/// as the editor's model holds it, sent again whenever its bytes change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct UserFileText {
    pub file: UserFile,
    /// None while the file does not exist.
    pub text: Option<String>,
    /// None while the file does not exist.
    pub version: Option<FileVersion>,
}

/// A save from the app's editor. It writes through a symbolic link to its
/// end and keeps the file's mode, and is refused when the file on disk is no
/// longer `base`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SaveUserFile {
    pub file: UserFile,
    pub text: String,
    /// The version the text was edited from; None when the file did not
    /// exist.
    pub base: Option<FileVersion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct UserFileSaved {
    pub version: FileVersion,
}

/// Every setting, declared once: Rust reads the file by it, the JSON Schema
/// is generated from it, and TypeScript gets it as a type. The wire and file
/// names are the dotted keys, each key's doc is its description in the
/// schema, and the keys a `[context:<glob>]` section may set are those of
/// [`ContextSettings`]. A person's file names them, so once a release has
/// shipped a key it is never renamed or removed, nor a value it takes: the
/// test `settings` pins every key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(default)]
pub struct Settings {
    #[serde(flatten)]
    pub context: ContextSettings,
    #[serde(rename = "workbench.colorTheme")]
    pub workbench_color_theme: ColorTheme,
    /// A list's changed cells flash briefly as they change.
    #[serde(rename = "list.flash")]
    pub list_flash: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            context: ContextSettings::default(),
            workbench_color_theme: ColorTheme::System,
            list_flash: true,
        }
    }
}

/// The settings a `[context:<glob>]` section may set again for the contexts
/// its glob matches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(default)]
pub struct ContextSettings {
    /// Terminals of read-write contexts go through Twigo's policy proxy too,
    /// so that what they send follows the context's mode. It only adds the
    /// proxy: the policy file and the other modes turn it on whatever this
    /// says.
    #[serde(rename = "terminal.usePolicyProxy")]
    pub terminal_use_policy_proxy: bool,
    #[serde(rename = "forwards.onStart")]
    pub forwards_on_start: ForwardsOnStart,
}

impl Default for ContextSettings {
    fn default() -> Self {
        Self {
            terminal_use_policy_proxy: false,
            forwards_on_start: ForwardsOnStart::Restore,
        }
    }
}

impl Settings {
    /// A key of `settings.json` that is a `[context:<glob>]` section, the
    /// glob its one group.
    pub const CONTEXT_SECTION: &str = r"^\[context:(.+)\]$";

    /// The JSON Schema of `settings.json`, as Monaco's JSON language reads
    /// it: each key with its default and its description, the sections of
    /// [`Self::CONTEXT_SECTION`] with the keys of [`ContextSettings`], no
    /// other key, and comments and trailing commas allowed.
    pub fn schema() -> Value {
        let mut generator = SchemaSettings::draft2020_12()
            .with(|settings| settings.inline_subschemas = true)
            .into_generator();
        let mut section = generator.subschema_for::<ContextSettings>();
        section.insert("additionalProperties".to_owned(), false.into());
        let mut schema = generator.into_root_schema_for::<Self>();
        schema.remove("title");
        schema.remove("description");
        schema.insert(
            "patternProperties".to_owned(),
            Value::Object(Map::from_iter([(
                Self::CONTEXT_SECTION.to_owned(),
                section.into(),
            )])),
        );
        schema.insert("additionalProperties".to_owned(), false.into());
        schema.insert("allowComments".to_owned(), true.into());
        schema.insert("allowTrailingCommas".to_owned(), true.into());
        RecursiveTransform(for_monaco).transform(&mut schema);
        schema.into()
    }
}

/// Gives the docs as VS Code's settings give theirs, for Monaco's hover to
/// show the key's description on the key and on its values, with a value's
/// own after it. A choice of values goes as an `enum` beside their
/// descriptions, not as schemars' `oneOf` of described constants, where the
/// hover takes the matched constant's description for the key's. Every
/// description goes as Markdown, which a doc is.
fn for_monaco(schema: &mut Schema) {
    if let Some((values, descriptions)) = described_values(schema) {
        schema.remove("oneOf");
        schema.insert("type".to_owned(), "string".into());
        schema.insert("enum".to_owned(), values.into());
        schema.insert("markdownEnumDescriptions".to_owned(), descriptions.into());
    }
    if let Some(description) = schema.remove("description") {
        schema.insert("markdownDescription".to_owned(), description);
    }
}

/// The values and their descriptions of a `oneOf` that lists only strings,
/// as schemars gives an enum of unit variants: a described constant for each
/// variant with a doc, and one `enum` of those without, which get an empty
/// description.
fn described_values(schema: &Schema) -> Option<(Vec<Value>, Vec<Value>)> {
    let mut values = Vec::new();
    let mut descriptions = Vec::new();
    for choice in schema.get("oneOf")?.as_array()? {
        let choice = choice.as_object()?;
        if choice.get("type")? != "string" {
            return None;
        }
        match (choice.len(), choice.get("const"), choice.get("enum")) {
            (3, Some(value), None) => {
                values.push(value.clone());
                descriptions.push(choice.get("description")?.clone());
            }
            (2, None, Some(Value::Array(undocumented))) => {
                values.extend(undocumented.iter().cloned());
                descriptions.extend(undocumented.iter().map(|_| Value::from("")));
            }
            _ => return None,
        }
    }
    Some((values, descriptions))
}

/// What the saved forwards of a space do when Twigo starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ForwardsOnStart {
    /// They come back as they were: running ones start again.
    Restore,
    /// They come back stopped.
    Stopped,
    /// They are forgotten; the next forward still takes a new id.
    None,
}

/// The colors of Twigo's windows: light or dark as the system's appearance
/// is, or always one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ColorTheme {
    System,
    Light,
    Dark,
}

/// A string of a rule with the place it was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Placed<T> {
    pub value: T,
    pub span: TextSpan,
}

/// A rule of `keybindings.json` whose shape Rust could read. The webview
/// checks its key, command and `when`, and resolves it at the user's weight.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct UserRule {
    /// The whole rule.
    pub span: TextSpan,
    /// None only for a removal, which then removes every built-in binding
    /// of its command.
    pub key: Option<Placed<String>>,
    /// A leading `-` removes the command's built-in bindings.
    pub command: Placed<String>,
    pub when: Option<Placed<String>>,
    #[ts(type = "unknown")]
    pub args: Option<Value>,
}

/// The rules of `keybindings.json`, in the file's order, and what Rust could
/// not read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct KeybindingsFile {
    /// The content the rules and the problems are about; none while the
    /// file does not exist or cannot be read.
    pub version: Option<FileVersion>,
    pub rules: Vec<UserRule>,
    pub problems: Vec<FileProblem>,
    /// How many rules Rust left out for their shape: a rule may have
    /// several of `problems`.
    pub left_out: u32,
}

#[cfg(test)]
mod tests {
    use schemars::transform::{RecursiveTransform, Transform};
    use schemars::{JsonSchema, schema_for};
    use serde::Serialize;
    use serde_json::json;

    use super::for_monaco;

    #[derive(Serialize, JsonSchema)]
    #[serde(rename_all = "camelCase")]
    enum Mixed {
        Plain,
        /// Documented.
        Documented,
        Other,
    }

    #[test]
    fn values_with_no_doc_join_those_with_one_in_the_enum_with_an_empty_description() {
        let mut schema = schema_for!(Mixed);
        schema.remove("$schema");
        schema.remove("title");
        RecursiveTransform(for_monaco).transform(&mut schema);
        assert_eq!(
            schema.to_value(),
            json!({
                "type": "string",
                "enum": [Mixed::Plain, Mixed::Other, Mixed::Documented],
                "markdownEnumDescriptions": ["", "", "Documented."],
            })
        );
    }
}
