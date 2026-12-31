//! What the file writes with `${…}` in it, compiled: a text split into its parts, a list whose
//! entries may carry `each` and `when`, a map, a constant.

use std::sync::Arc;

use cel::Value as Computed;
use serde_json::Value as Json;

use crate::expression::{Expression, Names, bind};
use crate::fault::Fault;

#[derive(Debug)]
pub(crate) enum Template {
    Constant(Computed),
    /// A string that is one `${…}`, which takes the expression's own type.
    Expression(Box<Expression>),
    /// Any other string with `${…}` in it.
    Text(Vec<Part>),
    List(Vec<Entry<Template>>),
    Map(Vec<(String, Template)>),
}

#[derive(Debug)]
pub(crate) enum Part {
    Literal(String),
    Expression(Box<Expression>),
}

/// An entry of a list: there where its `when` is true, once or for each element of its `each`.
#[derive(Debug)]
pub(crate) struct Entry<T> {
    pub each: Option<Expression>,
    pub when: Option<Expression>,
    pub body: T,
}

/// A string cut at its `${…}`.
enum Piece<'a> {
    Literal(&'a str),
    Expression(&'a str),
}

impl Template {
    /// A string of the file at `at`.
    pub(crate) fn text(source: &str, names: &mut Names<'_>, at: &str) -> Result<Self, Fault> {
        let pieces = pieces(source).map_err(|message| Fault::new(at, message))?;
        if let [Piece::Expression(source)] = pieces.as_slice() {
            return Ok(Template::Expression(Box::new(compile(source, names, at)?)));
        }
        if pieces
            .iter()
            .all(|piece| matches!(piece, Piece::Literal(_)))
        {
            return Ok(Template::Constant(Computed::String(Arc::new(
                source.to_owned(),
            ))));
        }
        pieces
            .into_iter()
            .map(|piece| match piece {
                Piece::Literal(literal) => Ok(Part::Literal(literal.to_owned())),
                Piece::Expression(source) => {
                    Ok(Part::Expression(Box::new(compile(source, names, at)?)))
                }
            })
            .collect::<Result<_, _>>()
            .map(Template::Text)
    }

    /// Any value of the file at `at`.
    pub(crate) fn value(value: &Json, names: &mut Names<'_>, at: &str) -> Result<Self, Fault> {
        Ok(match value {
            Json::Null | Json::Bool(_) | Json::Number(_) => Template::Constant(
                Computed::try_from(bind(value).as_ref())
                    .map_err(|error| Fault::new(at, error.to_string()))?,
            ),
            Json::String(text) => Template::text(text, names, at)?,
            Json::Array(items) => Template::List(
                items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| Template::item(item, names, &format!("{at}[{index}]")))
                    .collect::<Result<_, _>>()?,
            ),
            Json::Object(fields) => Template::Map(
                fields
                    .iter()
                    .map(|(key, value)| {
                        let at = format!("{at}.{key}");
                        if key.contains("${") {
                            return Err(Fault::new(at, "is a key, which holds no `${…}`"));
                        }
                        Ok((key.clone(), Template::value(value, names, &at)?))
                    })
                    .collect::<Result<_, Fault>>()?,
            ),
        })
    }

    /// An item of a written list, whose `each` and `when` are the entry's own.
    fn item(item: &Json, names: &mut Names<'_>, at: &str) -> Result<Entry<Self>, Fault> {
        let mut body = item.clone();
        let mut taken = |key| {
            body.as_object_mut()
                .and_then(|fields| fields.remove(key))
                .map(|written| match written {
                    Json::String(written) => Ok(written),
                    _ => Err(Fault::new(
                        format!("{at}.{key}"),
                        "is written as one `${…}`",
                    )),
                })
                .transpose()
        };
        let (each, when) = (taken("each")?, taken("when")?);
        entry(each, when, names, at, |names| {
            Template::value(&body, names, at)
        })
    }

    /// What it is without evaluating anything, where it holds no `${…}`.
    pub(crate) fn constant(&self) -> Option<Computed> {
        match self {
            Template::Constant(value) => Some(value.clone()),
            Template::Map(fields) => fields
                .iter()
                .map(|(key, field)| Some((key.clone(), field.constant()?)))
                .collect::<Option<std::collections::HashMap<_, _>>>()
                .map(Into::into)
                .map(Computed::Map),
            Template::List(entries) => entries
                .iter()
                .map(|entry| match entry {
                    Entry {
                        each: None,
                        when: None,
                        body,
                    } => body.constant(),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()
                .map(|items| Computed::List(Arc::new(items))),
            Template::Expression(_) | Template::Text(_) => None,
        }
    }
}

/// The entry at `at`, whose `each` gives its `when` and its body the name `item`.
pub(crate) fn entry<T>(
    each: Option<String>,
    when: Option<String>,
    names: &mut Names<'_>,
    at: &str,
    body: impl FnOnce(&mut Names<'_>) -> Result<T, Fault>,
) -> Result<Entry<T>, Fault> {
    let each = each
        .map(|source| expression(&source, names, &format!("{at}.each")))
        .transpose()?;
    let outer = names.item;
    names.item |= each.is_some();
    let when = when
        .map(|source| expression(&source, names, &format!("{at}.when")))
        .transpose()?;
    let body = body(names)?;
    names.item = outer;
    Ok(Entry { each, when, body })
}

/// A string that has to be one `${…}`.
pub(crate) fn expression(
    source: &str,
    names: &mut Names<'_>,
    at: &str,
) -> Result<Expression, Fault> {
    // A block of YAML, `when: >`, ends with a line break.
    match pieces(source.trim())
        .map_err(|message| Fault::new(at, message))?
        .as_slice()
    {
        [Piece::Expression(source)] => compile(source, names, at),
        _ => Err(Fault::new(at, "is written as one `${…}`")),
    }
}

fn compile(source: &str, names: &mut Names<'_>, at: &str) -> Result<Expression, Fault> {
    Expression::compile(source, names).map_err(|message| Fault::new(at, message))
}

fn pieces(source: &str) -> Result<Vec<Piece<'_>>, &'static str> {
    let mut pieces = Vec::new();
    let mut rest = source;
    while let Some(start) = rest.find("${") {
        if start > 0 {
            pieces.push(Piece::Literal(&rest[..start]));
        }
        let body = &rest[start + 2..];
        let end = closing_brace(body.as_bytes()).ok_or("has a `${` that is not closed")?;
        pieces.push(Piece::Expression(&body[..end]));
        rest = &body[end + 1..];
    }
    if !rest.is_empty() {
        pieces.push(Piece::Literal(rest));
    }
    Ok(pieces)
}

/// Where the `}` stands that closes the `${` before `body`: the braces of CEL's maps nest, and
/// one in a string literal or a comment is not one.
fn closing_brace(body: &[u8]) -> Option<usize> {
    let (mut depth, mut at) = (0_usize, 0);
    while at < body.len() {
        match body[at] {
            b'{' => depth += 1,
            b'}' if depth == 0 => return Some(at),
            b'}' => depth -= 1,
            b'\'' | b'"' => at = string_end(body, at)?,
            b'/' if body.get(at + 1) == Some(&b'/') => {
                at += body[at..].iter().position(|byte| *byte == b'\n')?;
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// The last byte of the string literal whose quote stands at `start`: `'…'`, `"…"`, either of
/// them three times over, and raw with an `r` before it, where `\` escapes nothing.
fn string_end(body: &[u8], start: usize) -> Option<usize> {
    let word = body[..start]
        .iter()
        .rposition(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_')
        .map_or(0, |last| last + 1);
    let raw = matches!(
        &body[word..start],
        [b'r' | b'R'] | [b'b' | b'B', b'r' | b'R']
    );
    let quote = [body[start]; 3];
    let quote = if body[start..].starts_with(&quote) {
        &quote[..]
    } else {
        &quote[..1]
    };
    let mut at = start + quote.len();
    while at < body.len() {
        if !raw && body[at] == b'\\' {
            at += 2;
        } else if body[at..].starts_with(quote) {
            return Some(at + quote.len() - 1);
        } else {
            at += 1;
        }
    }
    None
}
