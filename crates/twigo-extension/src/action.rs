//! What a person can do with an object of a kind: the form an action asks, the one write it
//! computes from the answers, and how it says that it ended.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use cel::Value as Computed;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};
use twigo_ipc::{ActionIcon, ActionWrites, FormField, FormInput, FormOption};
use twigo_kinds::is_segment;

use crate::eval::Evaluation;
use crate::expression::Expression;
use crate::fault::Fault;
use crate::kind::{Kind, Needs};
use crate::overview::optional;
use crate::page;
use crate::read::label;
use crate::template::{Entry, Template};
use crate::words;

/// The most options of one input: a form is made again at each change of it.
const OPTIONS: usize = 5_000;

/// An action of a kind, compiled.
#[derive(Debug)]
pub struct Action {
    pub name: String,
    pub title: String,
    pub icon: Option<ActionIcon>,
    pub pinned: bool,
    pub many: bool,
    pub writes: ActionWrites,
    /// What its form reads.
    pub form_needs: Needs,
    /// What the whole of it reads.
    pub needs: Needs,
    /// Its place in the kind, `actions[2]`.
    pub(crate) at: String,
    pub(crate) when: Option<Expression>,
    pub(crate) note: Option<Template>,
    pub(crate) inputs: Vec<Input>,
    pub(crate) destructive: Option<Template>,
    /// The merge patch, or the new object.
    pub(crate) body: Template,
    pub(crate) follow: Option<Follow>,
}

#[derive(Debug)]
pub(crate) struct Input {
    pub name: String,
    pub title: String,
    pub when: Option<Expression>,
    pub field: Arc<Field>,
}

/// How an input is asked, with its default.
#[derive(Debug)]
pub(crate) enum Field {
    Text {
        default: Template,
        required: bool,
    },
    Flag {
        default: Template,
    },
    Choice {
        options: Options,
        default: Option<Template>,
    },
    Choices {
        options: Options,
        default: Option<Template>,
        required: bool,
    },
}

#[derive(Debug)]
pub(crate) enum Options {
    Written(Vec<Entry<InputOption>>),
    Computed(Box<Expression>),
}

#[derive(Debug)]
pub(crate) struct InputOption {
    pub value: Template,
    pub text: Template,
    pub detail: Option<Template>,
}

#[derive(Debug)]
pub(crate) struct Follow {
    pub running: Option<Template>,
    pub done: Expression,
    pub failed: Option<Template>,
}

/// Who the API server says the person is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct User {
    pub username: String,
    #[serde(default)]
    pub groups: Vec<String>,
}

/// What an action's expressions see of one object.
#[derive(Clone, Copy)]
pub struct Sight<'a> {
    pub object: &'a Json,
    /// What each of the lists it needs found, by its name.
    pub lists: &'a HashMap<&'a str, &'a [Json]>,
    /// None only where nothing needs it.
    pub user: Option<&'a User>,
    pub now: jiff::Timestamp,
}

/// The inputs a person touched, by their names.
pub type Given = BTreeMap<String, Json>;

/// What an action asks once for the objects it is to be done with.
#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    /// Of each object, whether it can be done with it now.
    pub offered: Vec<bool>,
    /// The inputs to show, in their order.
    pub inputs: Vec<FormInput>,
    /// What failed, each with the object's place among them.
    pub faults: Vec<(usize, Fault)>,
    /// Whether each object it is offered on has all it needs to be written.
    pub ready: bool,
    /// The values that count: those of the inputs that are asked.
    pub given: Given,
}

/// What is wrong with an action that gives another write each time for the same object.
pub const UNSORTED: &str =
    "comes out another way each time; a list made from a map has to be sorted";

/// The one write of an action for one object.
#[derive(Debug, Clone, PartialEq)]
pub struct Write {
    pub body: Written,
    pub note: Option<String>,
    pub destructive: bool,
    answers: Vec<Answer>,
}

impl Write {
    /// Whether both write the same and say the same of it.
    pub fn is_as(&self, other: &Self) -> bool {
        self.body == other.body && self.note == other.note && self.destructive == other.destructive
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Written {
    /// A merge patch of the object.
    Patch(Json),
    /// An object to create.
    Create(Json),
}

/// Why there is nothing to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unwritten {
    /// It cannot be done with the object now.
    NotOffered,
    /// The input of this title has to hold something, or cannot hold what it was given.
    Unanswered {
        title: String,
        problem: Option<String>,
    },
    /// What failed on this object.
    Faults(Vec<Fault>),
}

/// How an action goes once its write is taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    /// Under way, as the extension says where it does.
    Running(Option<String>),
    Done,
    Failed(String),
}

/// What an input came to, or what failed in it.
type Answer = Result<Json, Vec<Fault>>;

/// The form of one object.
struct Filled {
    offered: bool,
    inputs: Vec<FormInput>,
    /// Of every input, shown or not.
    answers: Vec<Answer>,
    faults: Vec<Fault>,
}

impl Kind {
    /// The kind's action of this name.
    pub fn action(&self, name: &str) -> Option<&Action> {
        self.actions.iter().find(|action| action.name == name)
    }

    /// What `action` asks for the objects of `sights`, with the values given so far. An input
    /// whose options are not the same for all of them is not asked, and its value does not count.
    pub fn form(&self, action: &Action, sights: &[Sight<'_>], given: &Given) -> Form {
        let mut given = given.clone();
        loop {
            let filled: Vec<Filled> = sights
                .iter()
                .map(|sight| self.filled(action, sight, &given))
                .collect();
            let mut inputs = Vec::new();
            let mut unasked = false;
            for input in &action.inputs {
                let each: Vec<&FormInput> = filled
                    .iter()
                    .flat_map(|filled| &filled.inputs)
                    .filter(|shown| shown.name == input.name)
                    .collect();
                let differ = differ(&each);
                if differ && given.remove(&input.name).is_some() {
                    unasked = true;
                    break;
                }
                inputs.extend(together(&each, differ));
            }
            if unasked {
                continue;
            }
            let ready = filled.iter().any(|filled| filled.offered)
                && filled.iter().all(|filled| {
                    filled.faults.is_empty() && filled.inputs.iter().all(is_answered)
                });
            return Form {
                offered: filled.iter().map(|filled| filled.offered).collect(),
                inputs,
                faults: filled
                    .into_iter()
                    .enumerate()
                    .flat_map(|(index, filled)| {
                        filled.faults.into_iter().map(move |fault| (index, fault))
                    })
                    .collect(),
                ready,
                given,
            };
        }
    }

    fn filled(&self, action: &Action, sight: &Sight<'_>, given: &Given) -> Filled {
        let ((offered, inputs, answers), faults) =
            self.evaluated(sight, None, false, |evaluation| {
                let offered = action.holds(evaluation);
                let mut inputs = Vec::new();
                let mut answers = Vec::new();
                for (index, input) in action.inputs.iter().enumerate().filter(|_| offered) {
                    let at = format!("{}.inputs[{index}]", action.at);
                    let (shown, answer) = input.asked(evaluation, given.get(&input.name), &at);
                    evaluation.input(&input.name, answer.as_ref().map_err(Clone::clone));
                    inputs.extend(shown);
                    answers.push(answer);
                }
                (offered, inputs, answers)
            });
        Filled {
            offered,
            inputs,
            answers,
            faults,
        }
    }

    /// What `action` writes for the object: the same for the same sight and values.
    pub fn write(
        &self,
        action: &Action,
        sight: &Sight<'_>,
        given: &Given,
    ) -> Result<Write, Unwritten> {
        let filled = self.filled(action, sight, given);
        if !filled.faults.is_empty() {
            return Err(Unwritten::Faults(filled.faults));
        }
        if !filled.offered {
            return Err(Unwritten::NotOffered);
        }
        if let Some(input) = filled.inputs.into_iter().find(|input| !is_answered(input)) {
            return Err(Unwritten::Unanswered {
                title: input.title,
                problem: input.problem,
            });
        }
        let answers = filled.answers;
        let (written, faults) = self.evaluated(sight, None, false, |evaluation| {
            action.answered(evaluation, &answers);
            let body = action.body(evaluation);
            let note = optional(
                evaluation,
                action.note.as_ref(),
                None,
                &format!("{}.note", action.at),
            )
            .map(|note| words::shown(&note).into_owned());
            let destructive = action.destructive.as_ref().is_some_and(|destructive| {
                let at = format!("{}.destructive", action.at);
                evaluation
                    .read(destructive, None, &at, page::boolean)
                    .unwrap_or_default()
            });
            body.map(|body| (body, note, destructive))
        });
        match written {
            Some((body, note, destructive)) if faults.is_empty() => Ok(Write {
                body,
                note,
                destructive,
                answers,
            }),
            _ => Err(Unwritten::Faults(faults)),
        }
    }

    /// How `action` goes after `write`, on the object as it is now, or on the one that was
    /// `created`.
    pub fn progress(
        &self,
        action: &Action,
        sight: &Sight<'_>,
        write: &Write,
        created: Option<&Json>,
    ) -> Result<Progress, Vec<Fault>> {
        let Some(follow) = &action.follow else {
            return Ok(Progress::Done);
        };
        let at = |field| format!("{}.follow.{field}", action.at);
        let (progress, faults) = self.evaluated(sight, created, false, |evaluation| {
            action.answered(evaluation, &write.answers);
            let failed = optional(evaluation, follow.failed.as_ref(), None, &at("failed"));
            if let Some(failed) = failed {
                return Progress::Failed(words::shown(&failed).into_owned());
            }
            if evaluation.holds(&follow.done, None, &at("done")) {
                return Progress::Done;
            }
            let running = optional(evaluation, follow.running.as_ref(), None, &at("running"));
            Progress::Running(running.map(|running| words::line(&running).into_owned()))
        });
        // One that could not be told does not make it done.
        if faults.is_empty() {
            Ok(progress)
        } else {
            Err(faults)
        }
    }
}

impl Action {
    /// Whether it has a form to fill in.
    pub fn asks(&self) -> bool {
        !self.inputs.is_empty()
    }

    /// Whether it says how what it wrote goes on.
    pub fn follows(&self) -> bool {
        self.follow.is_some()
    }

    /// The first name among `given` that is none of its inputs.
    pub fn unknown<'a>(&self, given: &'a Given) -> Option<&'a str> {
        let known = |name: &str| self.inputs.iter().any(|input| input.name == name);
        given.keys().map(String::as_str).find(|name| !known(name))
    }

    /// Whether it can be done with the object now.
    pub(crate) fn holds(&self, evaluation: &mut Evaluation<'_>) -> bool {
        self.when
            .as_ref()
            .is_none_or(|when| evaluation.holds(when, None, &format!("{}.when", self.at)))
    }

    fn answered(&self, evaluation: &mut Evaluation<'_>, answers: &[Answer]) {
        for (input, answer) in self.inputs.iter().zip(answers) {
            evaluation.input(&input.name, answer.as_ref().map_err(Clone::clone));
        }
    }

    fn body(&self, evaluation: &mut Evaluation<'_>) -> Option<Written> {
        let create = matches!(self.writes, ActionWrites::Create { .. });
        let at = format!("{}.{}", self.at, if create { "create" } else { "patch" });
        let mut body = evaluation.read(&self.body, None, &at, page::json)?;
        let unwritable = if create {
            uncreatable(&mut body)
        } else {
            unpatchable(&body)
        };
        if let Some((key, why)) = unwritable {
            return evaluation.said(Err(why), &format!("{at}.{key}"));
        }
        Some(if create {
            Written::Create(body)
        } else {
            Written::Patch(body)
        })
    }
}

impl Input {
    /// The input as it is shown, where it is, and what it comes to: the value given where it is
    /// shown, else its default.
    fn asked(
        &self,
        evaluation: &mut Evaluation<'_>,
        given: Option<&Json>,
        at: &str,
    ) -> (Option<FormInput>, Answer) {
        let failed = |evaluation: &mut Evaluation<'_>, faults: Vec<Fault>| {
            evaluation.faults.extend(faults.iter().cloned());
            (None, Err(faults))
        };
        let (shown, faults) = evaluation.apart(|evaluation| match &self.when {
            Some(when) => evaluation.truth(when, None, &format!("{at}.when")),
            None => Some(true),
        });
        let Some(shown) = shown else {
            return failed(evaluation, faults);
        };
        let given = given.filter(|_| shown);
        let mut options = None;
        if shown {
            let (each, faults) = evaluation.apart(|evaluation| self.field.options(evaluation, at));
            let Some(each) = each else {
                return failed(evaluation, faults);
            };
            options = Some(each);
        }
        let (value, faults) = evaluation
            .apart(|evaluation| self.field.value(evaluation, given, options.as_deref(), at));
        let input = shown.then(|| FormInput {
            name: self.name.clone(),
            title: self.title.clone(),
            required: self.field.is_required(),
            field: self
                .field
                .shown(value.as_ref(), options.unwrap_or_default()),
            problem: faults.first().map(|fault| match given {
                Some(_) => fault.message.clone(),
                None => fault.to_string(),
            }),
        });
        // A problem is said once, on the input that has it.
        let faults = if shown { Vec::new() } else { faults };
        (input, value.ok_or(faults))
    }
}

impl Field {
    fn is_required(&self) -> bool {
        match self {
            Field::Text { required, .. } | Field::Choices { required, .. } => *required,
            Field::Choice { default, .. } => default.is_none(),
            Field::Flag { .. } => false,
        }
    }

    /// The field that holds its options in the file.
    fn word(&self) -> &'static str {
        match self {
            Field::Text { .. } => "text",
            Field::Flag { .. } => "flag",
            Field::Choice { .. } => "choice",
            Field::Choices { .. } => "choices",
        }
    }

    /// The options, of which a text and a flag have none; none at all where one failed.
    fn options(&self, evaluation: &mut Evaluation<'_>, at: &str) -> Option<Vec<FormOption>> {
        let (Field::Choice { options, .. } | Field::Choices { options, .. }) = self else {
            return Some(Vec::new());
        };
        let at = format!("{at}.{}.options", self.word());
        let options = match options {
            Options::Written(entries) => {
                evaluation.every(entries, None, &at, |evaluation, option, item, at| {
                    let value =
                        evaluation.read(&option.value, item, &format!("{at}.value"), chosen);
                    let text =
                        evaluation.read(&option.text, item, &format!("{at}.text"), page::line);
                    let at = format!("{at}.detail");
                    let detail = optional(evaluation, option.detail.as_ref(), item, &at);
                    Some(FormOption {
                        value: value?,
                        text: text?,
                        detail: detail.map(|detail| words::line(&detail).into_owned()),
                    })
                })?
            }
            Options::Computed(expression) => {
                let options = evaluation.evaluate(expression, None, &at)?;
                let options = evaluation.said(page::list(&options), &at)?;
                let options: Result<Vec<_>, _> =
                    options.iter().take(OPTIONS + 1).map(option).collect();
                evaluation.said(options, &at)?
            }
        };
        let held = if options.len() > OPTIONS {
            Err(format!(
                "are more than {OPTIONS}, the most that one input has"
            ))
        } else {
            Ok(options)
        };
        evaluation.said(held, &at)
    }

    /// The value given, or the default, held to the options where they are known.
    fn value(
        &self,
        evaluation: &mut Evaluation<'_>,
        given: Option<&Json>,
        options: Option<&[FormOption]>,
        at: &str,
    ) -> Option<Json> {
        if let Some(given) = given {
            return evaluation.said(self.settled(given.clone(), options), at);
        }
        let (default, at) = match self {
            Field::Text { default, .. } | Field::Flag { default } => {
                (Some(default), format!("{at}.{}", self.word()))
            }
            Field::Choice { default, .. } | Field::Choices { default, .. } => {
                (default.as_ref(), format!("{at}.{}.default", self.word()))
            }
        };
        match default {
            Some(default) => evaluation.read(default, None, &at, |value| {
                self.settled(self.decode(value)?, options)
            }),
            None => Some(match self {
                Field::Choices { .. } => Json::Array(Vec::new()),
                _ => Json::Null,
            }),
        }
    }

    /// What an expression gave, as the input holds it.
    pub(crate) fn decode(&self, value: &Computed) -> Result<Json, String> {
        match self {
            Field::Text { .. } => page::text(value).map(Json::String),
            Field::Flag { .. } => page::boolean(value).map(Json::Bool),
            Field::Choice { .. } => page::json(value),
            Field::Choices { .. } => page::list(value)?.iter().map(page::json).collect(),
        }
    }

    /// The value, held to the input's type and to its options where they are known: an option's
    /// own value, and several in the options' order.
    pub(crate) fn settled(
        &self,
        value: Json,
        options: Option<&[FormOption]>,
    ) -> Result<Json, String> {
        let is_none_of = |value: &Json| format!("{value} is none of its options");
        match (self, &value) {
            (Field::Text { .. }, Json::String(_)) | (Field::Flag { .. }, Json::Bool(_)) => {
                Ok(value)
            }
            (Field::Text { .. }, _) => Err("takes a text".to_owned()),
            (Field::Flag { .. }, _) => Err("takes true or false".to_owned()),
            (Field::Choice { .. }, Json::Null) => Ok(value),
            (Field::Choice { .. }, _) => match options {
                Some(options) => options
                    .iter()
                    .find(|option| option.value == value)
                    .map(|option| option.value.clone())
                    .ok_or_else(|| is_none_of(&value)),
                None => Ok(value),
            },
            (Field::Choices { .. }, Json::Array(chosen)) => {
                let Some(options) = options else {
                    return Ok(value);
                };
                let values = || options.iter().map(|option| &option.value);
                let known: HashSet<&Json> = values().collect();
                if let Some(unknown) = chosen.iter().find(|chosen| !known.contains(chosen)) {
                    return Err(is_none_of(unknown));
                }
                let chosen: HashSet<&Json> = chosen.iter().collect();
                Ok(values()
                    .filter(|value| chosen.contains(value))
                    .cloned()
                    .collect())
            }
            (Field::Choices { .. }, _) => Err("takes a list of its options".to_owned()),
        }
    }

    fn shown(&self, value: Option<&Json>, options: Vec<FormOption>) -> FormField {
        match self {
            Field::Text { .. } => FormField::Text {
                value: value.and_then(Json::as_str).map(str::to_owned),
            },
            Field::Flag { .. } => FormField::Flag {
                value: value.and_then(Json::as_bool),
            },
            Field::Choice { .. } => FormField::Choice {
                value: value.filter(|value| !value.is_null()).cloned(),
                options,
            },
            Field::Choices { .. } => FormField::Choices {
                value: value.and_then(Json::as_array).cloned(),
                options,
            },
        }
    }
}

impl Options {
    /// The options, where nothing has to be evaluated for them.
    pub(crate) fn constant(&self) -> Option<Vec<FormOption>> {
        let Options::Written(entries) = self else {
            return None;
        };
        let text = |template: &Template| page::text(&template.constant()?).ok();
        entries
            .iter()
            .map(|entry| {
                if entry.each.is_some() || entry.when.is_some() {
                    return None;
                }
                Some(FormOption {
                    value: page::json(&entry.body.value.constant()?).ok()?,
                    text: text(&entry.body.text)?,
                    detail: None,
                })
            })
            .collect()
    }
}

/// An option that an expression gave.
fn option(value: &Computed) -> Result<FormOption, String> {
    let shape = || "an option is {value, text, detail}".to_owned();
    let map = page::map(value).ok_or_else(shape)?;
    let part = |key| page::field(map, key);
    let detail = part("detail");
    if map.map.len() != 2 + usize::from(detail.is_some()) {
        return Err(shape());
    }
    Ok(FormOption {
        value: chosen(part("value").ok_or_else(shape)?)?,
        text: page::line(part("text").ok_or_else(shape)?)?,
        detail: detail
            .map(page::line)
            .transpose()?
            .filter(|detail| !detail.is_empty()),
    })
}

/// The value of an option.
pub(crate) fn chosen(value: &Computed) -> Result<Json, String> {
    match page::json(value)? {
        Json::Null => Err("null is what a choice holds where nothing is chosen".to_owned()),
        value => Ok(value),
    }
}

/// Whether the input holds what the write needs of it.
fn is_answered(input: &FormInput) -> bool {
    let holds = match &input.field {
        FormField::Text { value } => value.as_ref().is_some_and(|text| !text.is_empty()),
        FormField::Flag { value } => value.is_some(),
        FormField::Choice { value, .. } => value.is_some(),
        FormField::Choices { value, .. } => value.as_ref().is_some_and(|chosen| !chosen.is_empty()),
    };
    input.problem.is_none() && (holds || !input.required)
}

fn options(input: &FormInput) -> &[FormOption] {
    match &input.field {
        FormField::Choice { options, .. } | FormField::Choices { options, .. } => options,
        FormField::Text { .. } | FormField::Flag { .. } => &[],
    }
}

/// Whether the objects have different options for this input.
fn differ(each: &[&FormInput]) -> bool {
    each.windows(2)
        .any(|pair| options(pair[0]) != options(pair[1]))
}

/// One input as each object shows it, asked once for all of them; none where they have `different`
/// options and each keeps its default. A value that is not the same for all is none, as each has
/// its own until the person gives one.
fn together(each: &[&FormInput], different: bool) -> Option<FormInput> {
    let (first, others) = each.split_first()?;
    let answered = each.iter().all(|input| is_answered(input));
    if different && answered {
        return None;
    }
    let mut shown = (*first).clone();
    if different {
        shown.problem = Some(
            "The objects have different options, so it has to be chosen for one at a time"
                .to_owned(),
        );
        if let FormField::Choice { options, .. } | FormField::Choices { options, .. } =
            &mut shown.field
        {
            options.clear();
        }
    } else {
        shown.problem = each.iter().find_map(|input| input.problem.clone());
    }
    if different || others.iter().any(|other| other.field != first.field) {
        shown.required = !answered;
        match &mut shown.field {
            FormField::Text { value } => *value = None,
            FormField::Flag { value } => *value = None,
            FormField::Choice { value, .. } => *value = None,
            FormField::Choices { value, .. } => *value = None,
        }
    }
    Some(shown)
}

/// What a computed patch may not hold: where it stands in it, and why.
fn unpatchable(patch: &Json) -> Option<(String, &'static str)> {
    let metadata = patch.get("metadata")?;
    let Some(fields) = metadata.as_object() else {
        return Some(("metadata".to_owned(), METADATA));
    };
    let key = fields.keys().find(|key| !patches_metadata(key))?;
    Some((format!("metadata.{key}"), METADATA))
}

pub(crate) const METADATA: &str =
    "a patch holds `labels` and `annotations` of `metadata`, and nothing else";

/// Whether a patch may hold this field of `metadata`.
pub(crate) fn patches_metadata(key: &str) -> bool {
    matches!(key, "labels" | "annotations")
}

/// [`unpatchable`], of a computed new object. A name and a namespace that came out empty are none
/// of the object's.
fn uncreatable(object: &mut Json) -> Option<(String, &'static str)> {
    let Some(metadata) = object["metadata"].as_object_mut() else {
        return Some(("metadata".to_owned(), UNNAMED));
    };
    for name in ["name", "generateName", "namespace"] {
        let empty = |value: &Json| value.is_null() || value == "";
        if metadata.get(name).is_some_and(empty) {
            metadata.remove(name);
        }
    }
    for (key, value) in &*metadata {
        if let Err(why) = creates_metadata(key, Some(value)) {
            return Some((format!("metadata.{key}"), why));
        }
    }
    (!is_named(metadata)).then(|| ("metadata".to_owned(), UNNAMED))
}

pub(crate) const UNNAMED: &str = "has a `name` or a `generateName`";

const NAME: &str = "is no name that an object can have";

/// Whether the `metadata` of a new object names it, or has the server do so.
pub(crate) fn is_named(metadata: &Map<String, Json>) -> bool {
    metadata.contains_key("name") || metadata.contains_key("generateName")
}

/// Holds a field of a new object's `metadata` to what an author writes there, and its value,
/// where it is known, to what a server takes of every kind
/// ([create.go](https://github.com/kubernetes/apiserver/blob/v0.37.2/pkg/registry/rest/create.go#L156-L159),
/// [path.go](https://github.com/kubernetes/apimachinery/blob/v0.37.2/pkg/api/validate/content/path.go#L24-L63)).
/// The other fields are the server's to set, and what a dialog shows leaves some of them out.
pub(crate) fn creates_metadata(key: &str, value: Option<&Json>) -> Result<(), &'static str> {
    let held = |holds: &dyn Fn(&str) -> bool, why| match value {
        Some(value) if !value.as_str().is_some_and(holds) => Err(why),
        _ => Ok(()),
    };
    match key {
        "name" => held(&is_segment, NAME),
        // What the server adds to it makes `.` a name.
        "generateName" => held(
            &|start| !start.is_empty() && is_segment(&format!("{start}0")),
            NAME,
        ),
        "namespace" => held(
            &is_namespace,
            "is no namespace's name, which has at most 63 letters in lower case, digits and `-`",
        ),
        "labels" | "annotations" | "finalizers" | "ownerReferences" => Ok(()),
        _ => Err(
            "is none of `name`, `generateName`, `namespace`, `labels`, `annotations`, `finalizers` and `ownerReferences`, which a new object's `metadata` holds",
        ),
    }
}

/// Whether a namespace can have this name, a label of RFC 1123
/// ([generic.go](https://github.com/kubernetes/apimachinery/blob/v0.37.2/pkg/api/validation/generic.go#L66-L69)).
fn is_namespace(name: &str) -> bool {
    label(name) && name.len() <= 63 && !name.starts_with('-') && !name.ends_with('-')
}
