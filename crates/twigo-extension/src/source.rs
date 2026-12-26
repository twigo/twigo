//! The shape of `extension.yaml` as it is written: what the reader takes it into and the schema
//! is derived from. The doc comments here are the schema's descriptions, written for an author.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;
use serde::de::value::MapAccessDeserializer;
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Number, Value as Json};

/// The JSON Schema of `extension.yaml`, which an editor completes and checks it with.
pub fn schema() -> Json {
    schemars::schema_for!(File).to_value()
}

/// What an extension says of the kinds of one product.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Twigo extension")]
pub(crate) struct File {
    /// The product's name as it writes it.
    pub title: String,
    /// The extension's own version, by semver.
    pub version: String,
    /// The lowest Twigo it was written for, always as `>=`, such as `">=0.1"`. An older Twigo
    /// says which one it needs instead of reading the rest.
    pub twigo: String,
    /// One sentence: what the person sees with it.
    pub summary: String,
    /// The product's site, `https://` alone.
    pub homepage: Option<String>,
    /// What it says of each kind.
    pub kinds: Vec<Kind>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Kind {
    /// The kind's API group, as `kubectl api-resources` prints it; the core group is `""`.
    pub group: String,
    /// The kind, as `kubectl api-resources` prints it.
    pub kind: String,
    /// The resource, the kind's plural, as `kubectl api-resources` prints it.
    pub resource: String,
    /// The served versions the expressions were written for. Of another one Twigo keeps its place
    /// and shows the rest as of any kind, and the page says so.
    pub versions: Vec<String>,
    /// Its row in the side bar.
    pub place: Option<Place>,
    /// The health of a list's row, one of `failing`, `pending`, `healthy` and `finished`. It sees
    /// only `cells`, the row's cells by their column's name.
    #[serde(default)]
    #[schemars(schema_with = "health")]
    pub health: Option<String>,
    /// Which of its conditions are no news, and which are bad news while True.
    #[serde(default)]
    pub conditions: Conditions,
    /// Other objects the page needs, by the name its expressions read them under, as
    /// `lists.<name>`.
    #[serde(default)]
    pub reads: Ordered<Read>,
    /// Values that the page's expressions share, as `vars.<name>`. They may use each other in any
    /// order.
    #[serde(default)]
    pub variables: Ordered<Json>,
    /// What the object's page says.
    pub overview: Option<Overview>,
}

/// A kind's row in the side bar.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Place {
    /// The caption the row stands under.
    pub group: String,
    /// The row's title.
    pub title: String,
}

#[derive(Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Conditions {
    /// Types that tell a state, so neither status is news.
    #[serde(default)]
    pub states: Vec<String>,
    /// Types whose True is the bad news.
    #[serde(default)]
    pub bad_when_true: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Read {
    /// The API group; the core group is `""`.
    pub group: String,
    /// The served version.
    pub version: String,
    /// The resource, the kind's plural.
    pub resource: String,
    /// False for a resource that is not namespaced, which is then read whole. A namespaced one is
    /// read in the object's namespace, or in all of them for an object that has none.
    #[serde(default = "namespaced")]
    pub namespaced: bool,
}

fn namespaced() -> bool {
    true
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Overview {
    /// One line under the object's name that says how it stands.
    pub sentence: Option<String>,
    /// The few numbers beside it.
    #[serde(default)]
    pub vitals: Vec<Vital>,
    /// What is wrong and nothing else; what is under way and not wrong belongs in a section.
    #[serde(default)]
    pub findings: Vec<Finding>,
    /// The page's sections. The object's own spec and status follow them.
    #[serde(default)]
    pub sections: Vec<Section>,
}

/// One `${…}` that gives a list: the entry is repeated for each element, which its other fields
/// see as `item`.
#[derive(Deserialize, JsonSchema)]
pub(crate) struct Each(pub String);

/// One `${…}` that gives a bool: the entry is there only where it is true. With `each`, it is
/// asked of each element.
#[derive(Deserialize, JsonSchema)]
pub(crate) struct When(pub String);

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Vital {
    pub each: Option<Each>,
    pub when: Option<When>,
    /// What the number is.
    pub label: String,
    pub value: Value,
    /// What follows the value, quieter.
    pub note: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Finding {
    pub each: Option<Each>,
    pub when: Option<When>,
    /// `warning` or `danger`.
    #[schemars(schema_with = "severity")]
    pub tone: String,
    /// What is wrong, in a few words.
    pub title: String,
    /// What more there is to know about it.
    pub detail: Option<String>,
    /// A message quoted from the object.
    pub message: Option<String>,
    /// The types of the conditions this finding explains, which the page then does not repeat.
    #[serde(default)]
    pub explains: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Section {
    pub each: Option<Each>,
    pub when: Option<When>,
    /// The section's title.
    pub title: String,
    /// What stands beside the title.
    pub summary: Option<String>,
    /// `warning` or `danger`, for a section that holds what is wrong.
    #[serde(default)]
    #[schemars(schema_with = "severity")]
    pub tone: Option<String>,
    /// Labels with their values. A section has `fields` or a `table`, not both.
    pub fields: Option<Vec<Field>>,
    /// A table. A section has `fields` or a `table`, not both.
    pub table: Option<Table>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Field {
    pub each: Option<Each>,
    pub when: Option<When>,
    pub label: String,
    pub value: Value,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Table {
    /// The columns' titles.
    pub columns: Vec<String>,
    /// The rows, each with its cells, or one `${…}` that gives a list of rows, each a list of
    /// values.
    pub rows: Rows,
}

pub(crate) enum Rows {
    Written(Vec<Row>),
    Computed(String),
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Row {
    pub each: Option<Each>,
    pub when: Option<When>,
    /// One value per column.
    pub cells: Vec<Value>,
}

/// A text, a number or a bool, or one of the maps below. A text may hold `${…}`, and one that is
/// a single `${…}` takes the expression's own type, so that it can give any of these.
#[derive(JsonSchema)]
#[schemars(untagged, deny_unknown_fields)]
pub(crate) enum Value {
    Text(String),
    Number(Number),
    Flag(bool),
    /// A text in a tone.
    Toned {
        text: String,
        #[schemars(schema_with = "tone")]
        tone: String,
    },
    /// The age of an RFC 3339 time, with its date on hover.
    Time {
        time: String,
    },
    /// Code, such as an image or an address.
    Code {
        code: String,
    },
    /// A link to an object.
    Link {
        link: Link,
        /// What it reads as; the name where it is left out.
        text: Option<String>,
    },
}

/// The object a link opens, in whichever version the cluster serves.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Link {
    /// The API group; the core group where it is left out or `""`.
    pub group: Option<String>,
    pub kind: String,
    /// The object's own namespace where it is left out.
    pub namespace: Option<String>,
    pub name: String,
}

/// The maps a value can be, before it is known which one is written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Maps {
    text: Option<String>,
    tone: Option<String>,
    time: Option<String>,
    code: Option<String>,
    link: Option<Link>,
}

const VALUE: &str =
    "a value: a text, a number, a bool, {text, tone}, {time}, {code} or {link, text}";

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ValueVisitor)
    }
}

struct ValueVisitor;

impl<'de> Visitor<'de> for ValueVisitor {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(VALUE)
    }

    fn visit_str<E: de::Error>(self, text: &str) -> Result<Value, E> {
        Ok(Value::Text(text.to_owned()))
    }

    fn visit_bool<E: de::Error>(self, flag: bool) -> Result<Value, E> {
        Ok(Value::Flag(flag))
    }

    fn visit_i64<E: de::Error>(self, number: i64) -> Result<Value, E> {
        Ok(Value::Number(number.into()))
    }

    fn visit_u64<E: de::Error>(self, number: u64) -> Result<Value, E> {
        Ok(Value::Number(number.into()))
    }

    fn visit_f64<E: de::Error>(self, number: f64) -> Result<Value, E> {
        Number::from_f64(number)
            .map(Value::Number)
            .ok_or_else(|| E::custom(format!("{number} is not a number a page can show")))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Value, A::Error> {
        match Maps::deserialize(MapAccessDeserializer::new(map))? {
            Maps {
                text: Some(text),
                tone: Some(tone),
                time: None,
                code: None,
                link: None,
            } => Ok(Value::Toned { text, tone }),
            Maps {
                text: None,
                tone: None,
                time: Some(time),
                code: None,
                link: None,
            } => Ok(Value::Time { time }),
            Maps {
                text: None,
                tone: None,
                time: None,
                code: Some(code),
                link: None,
            } => Ok(Value::Code { code }),
            Maps {
                text,
                tone: None,
                time: None,
                code: None,
                link: Some(link),
            } => Ok(Value::Link { link, text }),
            _ => Err(de::Error::custom(format!("this map is not {VALUE}"))),
        }
    }
}

impl<'de> Deserialize<'de> for Rows {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(RowsVisitor)
    }
}

struct RowsVisitor;

impl<'de> Visitor<'de> for RowsVisitor {
    type Value = Rows;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a list of rows, or one `${…}` that gives a list of rows")
    }

    fn visit_str<E: de::Error>(self, expression: &str) -> Result<Rows, E> {
        Ok(Rows::Computed(expression.to_owned()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut rows: A) -> Result<Rows, A::Error> {
        let mut written = Vec::new();
        while let Some(row) = rows.next_element()? {
            written.push(row);
        }
        Ok(Rows::Written(written))
    }
}

impl JsonSchema for Rows {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "Rows".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "anyOf": [generator.subschema_for::<Vec<Row>>(), generator.subschema_for::<String>()]
        })
    }
}

/// A map in the order the file writes it, which the YAML reader has checked for repeated keys.
pub(crate) struct Ordered<T>(pub Vec<(String, T)>);

impl<T> Default for Ordered<T> {
    fn default() -> Self {
        Ordered(Vec::new())
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Ordered<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(OrderedVisitor(PhantomData))
    }
}

struct OrderedVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for OrderedVisitor<T> {
    type Value = Ordered<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a map")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Ordered<T>, A::Error> {
        let mut entries = Vec::new();
        while let Some(entry) = map.next_entry()? {
            entries.push(entry);
        }
        Ok(Ordered(entries))
    }
}

impl<T: JsonSchema> JsonSchema for Ordered<T> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        BTreeMap::<String, T>::schema_name()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        BTreeMap::<String, T>::json_schema(generator)
    }
}

/// One of `words` as written, which an editor completes, or a text that computes it.
fn word_or_template(words: &[&str]) -> Schema {
    json_schema!({
        "anyOf": [{ "enum": words }, { "type": "string", "pattern": "\\$\\{" }]
    })
}

pub(crate) const HEALTHS: [&str; 4] = ["failing", "pending", "healthy", "finished"];
pub(crate) const TONES: [&str; 4] = ["neutral", "success", "warning", "danger"];
pub(crate) const SEVERITIES: [&str; 2] = ["warning", "danger"];

fn health(_: &mut SchemaGenerator) -> Schema {
    word_or_template(&HEALTHS)
}

fn tone(_: &mut SchemaGenerator) -> Schema {
    word_or_template(&TONES)
}

fn severity(_: &mut SchemaGenerator) -> Schema {
    word_or_template(&SEVERITIES)
}
