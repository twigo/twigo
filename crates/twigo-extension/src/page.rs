//! What an object's page says, and how an evaluated value is taken into it.

use std::sync::Arc;

use cel::Value as Computed;
use cel::common::value::Val;
use cel::objects::{Key, Map, OptionalValue};
use serde::Serialize;
use serde_json::{Map as Fields, Number, Value as Json};
use twigo_ipc::{ActionIcon, RowHealth, Tone};

use crate::action::Given;
use crate::expression;
use crate::fault::Fault;
use crate::words;

/// The words a file writes, each with what it means.
pub(crate) const HEALTHS: [(&str, RowHealth); 4] = [
    ("failing", RowHealth::Failing),
    ("pending", RowHealth::Pending),
    ("healthy", RowHealth::Healthy),
    ("finished", RowHealth::Finished),
];
pub(crate) const TONES: [(&str, Tone); 4] = [
    ("neutral", Tone::Neutral),
    ("success", Tone::Success),
    ("warning", Tone::Warning),
    ("danger", Tone::Danger),
];
pub(crate) const SEVERITIES: [(&str, Severity); 2] =
    [("warning", Severity::Warning), ("danger", Severity::Danger)];
pub(crate) const ICONS: [(&str, ActionIcon); 12] = [
    ("sync", ActionIcon::Sync),
    ("restart", ActionIcon::Restart),
    ("back", ActionIcon::Back),
    ("stop", ActionIcon::Stop),
    ("pause", ActionIcon::Pause),
    ("resume", ActionIcon::Resume),
    ("create", ActionIcon::Create),
    ("edit", ActionIcon::Edit),
    ("approve", ActionIcon::Approve),
    ("upgrade", ActionIcon::Upgrade),
    ("archive", ActionIcon::Archive),
    ("key", ActionIcon::Key),
];

/// How wrong a finding is, or what a section holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Warning,
    Danger,
}

/// What the extension says of an object. What an expression failed to say is left out, never
/// empty in its place, and is one of `faults`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Page {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sentence: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vitals: Vec<Vital>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<Section>,
    /// The names of the actions that hold on the object now.
    #[serde(skip)]
    pub actions: Vec<String>,
    #[serde(skip)]
    pub faults: Vec<Fault>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Vital {
    pub label: String,
    pub value: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub tone: Severity,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The types of the conditions it explains.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub explains: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Section {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tone: Option<Severity>,
    #[serde(flatten)]
    pub body: Body,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Body {
    Fields(Vec<Field>),
    Table(Table),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Field {
    pub label: String,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Table {
    pub columns: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    /// As many as there are columns.
    pub cells: Vec<Value>,
    /// What can be done from the row now.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<RowAction>,
}

/// An action of the kind as a row offers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RowAction {
    /// Its name.
    pub action: String,
    pub title: String,
    /// What the row fills in of its inputs.
    pub inputs: Given,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Value {
    Text(String),
    Toned {
        text: String,
        tone: Tone,
    },
    /// An RFC 3339 time.
    Time {
        time: String,
    },
    Code {
        code: String,
    },
    Link {
        link: Link,
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Link {
    /// Empty for the core group.
    pub group: String,
    pub kind: String,
    /// None only where neither the link nor the object it is on has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub name: String,
}

pub(crate) fn text(value: &Computed) -> Result<String, String> {
    Ok(match plain(value) {
        Computed::Null => String::new(),
        Computed::String(text) => text.to_string(),
        Computed::Int(number) => number.to_string(),
        Computed::UInt(number) => number.to_string(),
        Computed::Float(number) => number.to_string(),
        Computed::Bool(flag) => flag.to_string(),
        time @ (Computed::Timestamp(_) | Computed::Duration(_)) => string(time.clone())?,
        other => return Err(format!("{} is not a text", what(other))),
    })
}

/// A text of one line, each character of which shows.
pub(crate) fn line(value: &Computed) -> Result<String, String> {
    text(value).map(|text| words::line(&text).into_owned())
}

pub(crate) fn boolean(value: &Computed) -> Result<bool, String> {
    match plain(value) {
        Computed::Bool(flag) => Ok(*flag),
        other => Err(format!("{} is not true or false", what(other))),
    }
}

pub(crate) fn list(value: &Computed) -> Result<Arc<Vec<Computed>>, String> {
    match plain(value) {
        Computed::List(items) => Ok(Arc::clone(items)),
        other => Err(format!("{} is not a list", what(other))),
    }
}

pub(crate) fn health(value: &Computed) -> Result<RowHealth, String> {
    word(value, &HEALTHS)
}

pub(crate) fn tone(value: &Computed) -> Result<Tone, String> {
    word(value, &TONES)
}

pub(crate) fn severity(value: &Computed) -> Result<Severity, String> {
    word(value, &SEVERITIES)
}

/// A vital's, a field's or a cell's value, for an object of `namespace`.
pub(crate) fn value(value: &Computed, namespace: Option<&str>) -> Result<Value, String> {
    match plain(value) {
        Computed::Map(map) => rich(map, namespace),
        Computed::List(_) => Err("a list is not a value".to_owned()),
        other => text(other).map(Value::Text),
    }
}

pub(crate) fn icon(value: &Computed) -> Result<ActionIcon, String> {
    word(value, &ICONS)
}

/// The value as a part of an object that is written to the cluster, a whole number as one. A time
/// is its text, as Kubernetes writes one. An optional without a value is refused, since the null it
/// reads as elsewhere removes the field.
pub(crate) fn json(value: &Computed) -> Result<Json, String> {
    Ok(match value {
        Computed::Null => Json::Null,
        Computed::Bool(flag) => Json::Bool(*flag),
        Computed::Int(number) => Json::Number((*number).into()),
        Computed::UInt(number) => Json::Number((*number).into()),
        Computed::Float(number) => Number::from_f64(*number)
            .map(Json::Number)
            .ok_or_else(|| format!("{number} is not a number JSON has"))?,
        Computed::List(items) => items.iter().map(json).collect::<Result<_, _>>()?,
        Computed::Map(map) => {
            let mut fields = map
                .map
                .iter()
                .map(|(key, value)| match key {
                    Key::String(key) => Ok((key.to_string(), json(value)?)),
                    key => Err(format!("the key {key} is not a text")),
                })
                .collect::<Result<Vec<_>, _>>()?;
            fields.sort_by(|(one, _), (other, _)| one.cmp(other));
            Json::Object(Fields::from_iter(fields))
        }
        Computed::Opaque(opaque) => match opaque.downcast_ref::<OptionalValue>() {
            Some(optional) => json(optional.value().ok_or(
                "an optional without a value is nothing to write: `.orValue(…)` gives one, and null removes the field",
            )?)?,
            None => return Err(format!("{} is not a part of an object", what(value))),
        },
        other => Json::String(text(other)?),
    })
}

/// What the value means, one of `words`.
fn word<T: Copy>(value: &Computed, words: &[(&str, T)]) -> Result<T, String> {
    let text = text(value)?;
    // A block of YAML, `health: >`, ends with a line break.
    let text = text.trim();
    if let Some((_, meaning)) = words.iter().find(|(word, _)| *word == text) {
        return Ok(*meaning);
    }
    let words: Vec<&str> = words.iter().map(|(word, _)| *word).collect();
    let (last, others) = words.split_last().expect("there are words");
    Err(format!("\"{text}\" is not {} or {last}", others.join(", ")))
}

fn rich(map: &Map, namespace: Option<&str>) -> Result<Value, String> {
    let entry = |key| field(map, key);
    let size = map.map.len();
    if let (Some(shown), Some(toned), 2) = (entry("text"), entry("tone"), size) {
        return Ok(Value::Toned {
            text: text(shown)?,
            tone: tone(toned)?,
        });
    }
    if let (Some(time), 1) = (entry("time"), size) {
        let time = text(time)?;
        if time.is_empty() {
            return Ok(Value::Text(time));
        }
        return match time.parse::<jiff::Timestamp>() {
            Ok(time) => Ok(Value::Time {
                time: time.to_string(),
            }),
            Err(_) => Err(format!("\"{time}\" is not an RFC 3339 time")),
        };
    }
    if let (Some(code), 1) = (entry("code"), size) {
        return Ok(Value::Code { code: text(code)? });
    }
    let named = entry("text");
    if let Some(target) = entry("link")
        && size == 1 + usize::from(named.is_some())
    {
        let link = link(plain(target), namespace)?;
        let shown = named.map(text).transpose()?.filter(|name| !name.is_empty());
        let text = shown.unwrap_or_else(|| link.name.clone());
        return Ok(Value::Link { link, text });
    }
    Err("a map here is {text, tone}, {time}, {code} or {link, text}".to_owned())
}

fn link(target: &Computed, namespace: Option<&str>) -> Result<Link, String> {
    let Computed::Map(map) = target else {
        return Err(format!("{} is not a link's object", what(target)));
    };
    let mut link = Link {
        group: String::new(),
        kind: String::new(),
        namespace: None,
        name: String::new(),
    };
    for (key, value) in map.map.iter() {
        match &*key.to_string() {
            "group" => link.group = text(value)?,
            "kind" => link.kind = text(value)?,
            "namespace" => link.namespace = Some(text(value)?),
            "name" => link.name = text(value)?,
            other => return Err(format!("a link has no `{other}`")),
        }
    }
    if link.kind.is_empty() || link.name.is_empty() {
        return Err("a link needs a `kind` and a `name`".to_owned());
    }
    if link.namespace.as_deref().is_none_or(str::is_empty) {
        link.namespace = namespace.map(str::to_owned);
    }
    Ok(link)
}

/// The map the value is, if it is one.
pub(crate) fn map(value: &Computed) -> Option<&Map> {
    match plain(value) {
        Computed::Map(map) => Some(map),
        _ => None,
    }
}

pub(crate) fn field<'a>(map: &'a Map, key: &str) -> Option<&'a Computed> {
    map.map.get(&Key::String(Arc::new(key.to_owned())))
}

/// `value` without the optional around it: a present one's value, an absent one's null.
fn plain(value: &Computed) -> &Computed {
    match value {
        Computed::Opaque(opaque) => match opaque.downcast_ref::<OptionalValue>() {
            Some(optional) => optional.value().map_or(&Computed::Null, plain),
            None => value,
        },
        _ => value,
    }
}

/// What CEL's own `string()` makes of a timestamp or a duration.
fn string(value: Computed) -> Result<String, String> {
    let value = Box::<dyn Val>::try_from(value).map_err(|error| error.to_string())?;
    match expression::call("string", value)? {
        Computed::String(text) => Ok(text.to_string()),
        other => Err(format!("{} is not a text", what(&other))),
    }
}

fn what(value: &Computed) -> String {
    match value {
        Computed::Null => "null".to_owned(),
        Computed::Bytes(_) => "bytes".to_owned(),
        other => format!("a {}", other.type_of()),
    }
}
