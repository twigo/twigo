//! The one reader of the files a person writes as JSONC: JSON with comments
//! and trailing commas, and nothing looser, in the file's order, with the
//! place of each value.

use std::collections::HashSet;

use jsonc_parser::ast::{Object, ObjectProp, ObjectPropName, Value};
use jsonc_parser::common::Range;
use jsonc_parser::tokens::{Token, TokenAndRange};
use jsonc_parser::{CollectOptions, ParseOptions, parse_to_ast};
use twigo_ipc::TextSpan;

/// The text's one value, none for a text of whitespace and comments alone,
/// or the place where it stops being JSONC.
pub(super) fn parse(text: &str) -> Result<Option<Value<'_>>, Range> {
    let options = ParseOptions {
        allow_comments: true,
        allow_trailing_commas: true,
        allow_loose_object_property_names: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    };
    let collect = CollectOptions {
        tokens: true,
        ..CollectOptions::default()
    };
    let parsed = parse_to_ast(text, &collect, &options).map_err(|error| error.range())?;
    match control(text, parsed.tokens.as_deref().unwrap_or_default()) {
        Some(at) => Err(at),
        None => Ok(parsed.value),
    }
}

/// The first raw control character, U+0000 to U+001F, in a string, which
/// JSON and Monaco refuse and jsonc-parser takes, with no option against it.
fn control(text: &str, tokens: &[TokenAndRange<'_>]) -> Option<Range> {
    tokens
        .iter()
        .filter(|token| matches!(token.token, Token::String(_)))
        .find_map(|token| {
            let raw = &text.as_bytes()[token.range.start..token.range.end];
            let start = token.range.start + raw.iter().position(|&byte| byte < 0x20)?;
            Some(Range {
                start,
                end: start + 1,
            })
        })
}

/// The properties of `object` in its order, each key's last only, as JSON
/// takes a key written twice.
pub(super) fn last_of_each<'b, 'a>(object: &'b Object<'a>) -> Vec<&'b ObjectProp<'a>> {
    let mut seen = HashSet::new();
    let mut props: Vec<_> = object
        .properties
        .iter()
        .rev()
        .filter(|prop| seen.insert(name(prop)))
        .collect();
    props.reverse();
    props
}

pub(super) fn name<'b>(prop: &'b ObjectProp<'_>) -> &'b str {
    match &prop.name {
        ObjectPropName::String(literal) => &literal.value,
        ObjectPropName::Word(word) => word.value,
    }
}

pub(super) fn value(node: &Value<'_>) -> serde_json::Value {
    node.clone().into()
}

/// Places in one text as the editor counts them: lines and columns from 1,
/// columns and offsets in UTF-16 code units, and a line ending at `\n`,
/// `\r\n` or a lone `\r`.
pub(super) struct Places {
    /// The UTF-16 offset of each byte, and of the text's end.
    offsets: Vec<u32>,
    /// The byte each line starts at.
    lines: Vec<usize>,
}

impl Places {
    pub(super) fn of(text: &str) -> Self {
        let mut offsets = Vec::with_capacity(text.len() + 1);
        let mut lines = vec![0];
        let mut offset = 0;
        let mut chars = text.char_indices().peekable();
        while let Some((byte, char)) = chars.next() {
            offsets.extend(std::iter::repeat_n(offset, char.len_utf8()));
            offset += char.len_utf16() as u32;
            let ends = match char {
                '\n' => true,
                '\r' => chars.peek().is_none_or(|(_, next)| *next != '\n'),
                _ => false,
            };
            if ends {
                lines.push(byte + 1);
            }
        }
        offsets.push(offset);
        Self { offsets, lines }
    }

    pub(super) fn span(&self, range: Range) -> TextSpan {
        TextSpan {
            start: self.offsets[range.start],
            end: self.offsets[range.end],
        }
    }

    /// The line and the column of `byte`.
    pub(super) fn at(&self, byte: usize) -> (usize, u32) {
        let line = self.lines.partition_point(|&start| start <= byte);
        let start = self.lines[line - 1];
        (line, self.offsets[byte] - self.offsets[start] + 1)
    }
}
