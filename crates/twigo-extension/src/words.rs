//! The words a person reads before a write goes out: an extension's author, or whoever wrote what
//! an expression quotes, may have put a character in them that hides the rest.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;

/// A control, a break of the line, the blank of Braille, and what Unicode says shows as nothing or
/// turns the order of what stands beside it: the bidirectional and the zero-width characters are
/// among these.
static HIDDEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}\x{2800}]")
        .expect("a class of characters")
});

/// The longest title, in characters.
const TITLE: usize = 60;

/// Holds a title that the file writes out to what a button can say.
pub(crate) fn title(title: &str) -> Result<(), String> {
    if title.trim().is_empty() {
        return Err("is empty".to_owned());
    }
    if let Some(hidden) = HIDDEN.find(title) {
        let escape = hidden.as_str().escape_default();
        return Err(format!("holds `{escape}`, a character that does not show"));
    }
    if title.chars().count() > TITLE {
        return Err(format!("is longer than {TITLE} characters"));
    }
    let letters: String = title.chars().filter(|c| c.is_alphanumeric()).collect();
    if letters.eq_ignore_ascii_case("cancel") {
        return Err("is what the dialog's other button says".to_owned());
    }
    Ok(())
}

/// `text` with each character that does not show as its escape, `\u{202e}`, but for the line
/// breaks and the tabs that lay it out.
pub fn shown(text: &str) -> Cow<'_, str> {
    HIDDEN.replace_all(text, |hidden: &Captures<'_>| match &hidden[0] {
        layout @ ("\n" | "\t") => layout.to_owned(),
        hidden => hidden.escape_default().to_string(),
    })
}

/// [`shown`], for words that have one line: a line break and a tab are escaped too.
pub(crate) fn line(text: &str) -> Cow<'_, str> {
    HIDDEN.replace_all(text, |hidden: &Captures<'_>| {
        hidden[0].escape_default().to_string()
    })
}

/// `value` as JSON whose characters that do not show are JSON's own escapes, `\u202e`: they stand
/// only in its strings, so it reads as the same value.
pub fn shown_json(value: &Value) -> String {
    let escaped = |hidden: &Captures<'_>| -> String {
        hidden[0]
            .encode_utf16()
            .map(|unit| format!("\\u{unit:04x}"))
            .collect()
    };
    HIDDEN.replace_all(&value.to_string(), escaped).into_owned()
}
