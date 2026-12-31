//! A kind's `actions`, and what a table's row says of them.

use std::collections::BTreeMap;
use std::mem;
use std::sync::Arc;

use serde_json::{Map, Value as Json};
use twigo_ipc::ActionWrites;
use twigo_kinds::split_api_version;

use super::{entries, held, is_readable, named, needs, optional, served};
use crate::action::{
    Action, Field, Follow, Input, InputOption, METADATA, Options, UNNAMED, chosen,
    creates_metadata, is_named, patches_metadata,
};
use crate::eval::Variable;
use crate::expression::{Names, Scope, Used};
use crate::fault::Fault;
use crate::kind::{Needs, Read};
use crate::overview::{Preset, RowAction};
use crate::page;
use crate::source;
use crate::template::{self, Template};
use crate::words;

/// The kind's actions, each compiled with `names` of its own. What its `when` reads is added to
/// `page`, which asks it too.
pub(super) fn actions<'a>(
    written: Vec<source::Action>,
    page: &mut Names<'_>,
    names: impl Fn() -> Names<'a>,
    reads: &[Read],
    variables: &[Variable],
    at: &str,
) -> Result<Vec<Action>, Fault> {
    let mut actions: Vec<Action> = Vec::new();
    for (index, written) in written.into_iter().enumerate() {
        let place = format!("actions[{index}]");
        let at = format!("{at}.{place}");
        if !is_readable(&written.name) {
            return Err(Fault::new(
                format!("{at}.name"),
                "is not a name, which is written as a variable's",
            ));
        }
        if actions.iter().any(|action| action.name == written.name) {
            return Err(Fault::new(at, "another action has this name"));
        }
        title(&written.title, &at)?;
        let icon = written
            .icon
            .map(|icon| {
                page::icon(&icon.into())
                    .map_err(|message| Fault::new(format!("{at}.icon"), message))
            })
            .transpose()?;

        let input_names: Vec<String> = written
            .inputs
            .iter()
            .map(|input| input.name.clone())
            .collect();
        let sees = |before, created| Scope::Action {
            inputs: &input_names,
            before,
            created,
        };
        let mut names: Names<'_> = names();
        let when = expression(written.when, &mut names, &format!("{at}.when"))?;
        page.used.add(&names.used);
        let mut inputs: Vec<Input> = Vec::new();
        for (index, written) in written.inputs.into_iter().enumerate() {
            let at = format!("{at}.inputs[{index}]");
            if inputs.iter().any(|input| input.name == written.name) {
                return Err(Fault::new(at, "another input has this name"));
            }
            names.scope = sees(index, false);
            inputs.push(input(written, &mut names, &at)?);
        }
        let form_needs = needs(&names.used, variables, reads);

        names.scope = sees(inputs.len(), false);
        let note = optional(written.note, &mut names, &format!("{at}.note"))?;
        let destructive = written
            .destructive
            .map(|written| flag(&written, &mut names, &format!("{at}.destructive")))
            .transpose()?;
        let (writes, body) = match (written.patch, written.create) {
            (Some(patch), None) => patched(patch, &mut names, &format!("{at}.patch"))?,
            (None, Some(object)) => created(object, &mut names, &format!("{at}.create"))?,
            _ => {
                return Err(Fault::new(
                    at,
                    "has a `patch` or a `create`, one of the two",
                ));
            }
        };
        names.scope = sees(inputs.len(), matches!(writes, ActionWrites::Create { .. }));
        let follow = written
            .follow
            .map(|written| {
                let at = format!("{at}.follow");
                follow(written, &mut names, &at, |used| {
                    needs(used, variables, reads)
                })
            })
            .transpose()?;
        actions.push(Action {
            name: written.name,
            title: written.title,
            icon,
            pinned: written.pinned,
            many: written.many,
            writes,
            form_needs,
            needs: needs(&names.used, variables, reads),
            at: place,
            when,
            note,
            inputs,
            destructive,
            body,
            follow,
        });
    }
    Ok(actions)
}

/// A title, which stands where no object is known.
fn title(written: &str, at: &str) -> Result<(), Fault> {
    let at = format!("{at}.title");
    if is_computed(written) {
        return Err(Fault::new(
            at,
            "is the same for every object, so it holds no `${…}`",
        ));
    }
    words::title(written).map_err(|message| Fault::new(at, message))
}

/// An option's or a row's title, which may be computed.
fn titled(written: &str, names: &mut Names<'_>, at: &str) -> Result<Template, Fault> {
    held(Template::text(written, names, at)?, at, |written| {
        words::title(&page::text(written)?)
    })
}

fn is_computed(written: &str) -> bool {
    written.contains("${")
}

fn expression(
    written: Option<String>,
    names: &mut Names<'_>,
    at: &str,
) -> Result<Option<crate::expression::Expression>, Fault> {
    written
        .map(|written| template::expression(&written, names, at))
        .transpose()
}

fn flag(written: &Json, names: &mut Names<'_>, at: &str) -> Result<Template, Fault> {
    held(Template::value(written, names, at)?, at, page::boolean)
}

fn input(written: source::Input, names: &mut Names<'_>, at: &str) -> Result<Input, Fault> {
    if !is_readable(&written.name) {
        return Err(Fault::new(
            format!("{at}.name"),
            "is not a name that `inputs.<name>` can read",
        ));
    }
    title(&written.title, at)?;
    let when = expression(written.when, names, &format!("{at}.when"))?;
    let required = written.required;
    let field = match (written.text, written.flag, written.choice, written.choices) {
        (Some(text), None, None, None) => Field::Text {
            default: Template::text(&text, names, &format!("{at}.text"))?,
            required,
        },
        (None, Some(default), None, None) if !required => Field::Flag {
            default: flag(&default, names, &format!("{at}.flag"))?,
        },
        (None, None, Some(choice), None) if !required => {
            let (options, default) = choices(choice, names, &format!("{at}.choice"))?;
            Field::Choice { options, default }
        }
        (None, None, None, Some(choice)) => {
            let (options, default) = choices(choice, names, &format!("{at}.choices"))?;
            Field::Choices {
                options,
                default,
                required,
            }
        }
        (None, Some(_), None, None) | (None, None, Some(_), None) => {
            return Err(Fault::new(
                format!("{at}.required"),
                "is of a `text` and of `choices`, which can be left empty",
            ));
        }
        _ => {
            return Err(Fault::new(
                at,
                "has one of `text`, `flag`, `choice` and `choices`",
            ));
        }
    };
    if let Field::Choice {
        default: Some(default),
        ..
    } = &field
    {
        fits(&field, default, &format!("{at}.choice.default"))?;
    }
    if let Field::Choices {
        default: Some(default),
        ..
    } = &field
    {
        fits(&field, default, &format!("{at}.choices.default"))?;
    }
    Ok(Input {
        name: written.name,
        title: written.title,
        when,
        field: Arc::new(field),
    })
}

fn choices(
    written: source::Choice,
    names: &mut Names<'_>,
    at: &str,
) -> Result<(Options, Option<Template>), Fault> {
    let place = format!("{at}.options");
    let options = match written.options {
        source::Listed::Computed(written) => {
            Options::Computed(Box::new(template::expression(&written, names, &place)?))
        }
        source::Listed::Written(options) => Options::Written(entries(
            options,
            names,
            &place,
            |option| (option.each.take(), option.when.take()),
            |option, names, at| {
                let value = format!("{at}.value");
                Ok(InputOption {
                    value: held(
                        Template::value(&option.value, names, &value)?,
                        &value,
                        chosen,
                    )?,
                    text: titled(&option.text, names, &format!("{at}.text"))?,
                    detail: optional(option.detail, names, &format!("{at}.detail"))?,
                })
            },
        )?),
    };
    let default = written
        .default
        .map(|default| Template::value(&default, names, &format!("{at}.default")))
        .transpose()?;
    Ok((options, default))
}

/// Holds a value that is known without an object to its input.
fn fits(field: &Field, value: &Template, at: &str) -> Result<(), Fault> {
    let options = match field {
        Field::Choice { options, .. } | Field::Choices { options, .. } => options.constant(),
        Field::Text { .. } | Field::Flag { .. } => None,
    };
    let Some(value) = value.constant() else {
        return Ok(());
    };
    field
        .decode(&value)
        .and_then(|value| field.settled(value, options.as_deref()))
        .map(drop)
        .map_err(|message| Fault::new(at, message))
}

fn patched(
    patch: BTreeMap<String, Json>,
    names: &mut Names<'_>,
    at: &str,
) -> Result<(ActionWrites, Template), Fault> {
    if let Some(key) = ["apiVersion", "kind"]
        .into_iter()
        .find(|key| patch.contains_key(*key))
    {
        return Err(Fault::new(
            format!("{at}.{key}"),
            "says which object it is, and a patch is of the object it is on",
        ));
    }
    if let Some(metadata) = patch.get("metadata") {
        let place = format!("{at}.metadata");
        let computed = metadata.as_str().is_some_and(is_computed);
        match metadata.as_object() {
            Some(fields) => {
                if let Some(key) = fields.keys().find(|key| !patches_metadata(key)) {
                    return Err(Fault::new(format!("{place}.{key}"), METADATA));
                }
            }
            None if computed => {}
            None => return Err(Fault::new(place, METADATA)),
        }
    }
    if changes_nothing(&patch) {
        return Err(Fault::new(at, "changes nothing"));
    }
    let writes = if patch.contains_key("status") {
        if patch.len() > 1 {
            return Err(Fault::new(
                format!("{at}.status"),
                "is a write of its own, so nothing else stands beside it",
            ));
        }
        ActionWrites::Status
    } else {
        ActionWrites::Object
    };
    let patch = Json::Object(patch.into_iter().collect());
    Ok((writes, Template::value(&patch, names, at)?))
}

/// Whether it is empty, or all it has is a `metadata` or a `status` that is: a server keeps no
/// empty `labels` and `annotations`.
fn changes_nothing(patch: &BTreeMap<String, Json>) -> bool {
    let is_empty = |value: &Json| value.as_object().is_some_and(Map::is_empty);
    patch.iter().all(|(key, value)| match key.as_str() {
        "metadata" => value
            .as_object()
            .is_some_and(|fields| fields.values().all(is_empty)),
        "status" => is_empty(value),
        _ => false,
    })
}

fn created(
    object: BTreeMap<String, Json>,
    names: &mut Names<'_>,
    at: &str,
) -> Result<(ActionWrites, Template), Fault> {
    let written = |key: &str| {
        object
            .get(key)
            .and_then(Json::as_str)
            .filter(|value| !is_computed(value))
            .ok_or_else(|| {
                Fault::new(
                    format!("{at}.{key}"),
                    "is written out, so that what an extension creates is known",
                )
            })
    };
    let (api_version, kind) = (written("apiVersion")?, written("kind")?);
    let (group, version) = split_api_version(api_version);
    named(group, kind, at)?;
    served(version, &format!("{at}.apiVersion"))?;
    if group.is_empty() && kind == "Secret" {
        return Err(Fault::new(at, "no extension writes a Secret"));
    }
    // What is computed is held to the same once it is.
    let place = format!("{at}.metadata");
    let computed = |value: &Json| value.as_str().is_some_and(is_computed);
    let elsewhere = match object.get("metadata") {
        Some(metadata) if computed(metadata) => true,
        Some(Json::Object(metadata)) if is_named(metadata) => {
            for (key, value) in metadata {
                creates_metadata(key, Some(value).filter(|value| !computed(value)))
                    .map_err(|why| Fault::new(format!("{place}.{key}"), why))?;
            }
            metadata.contains_key("namespace")
        }
        _ => return Err(Fault::new(place, UNNAMED)),
    };
    let writes = ActionWrites::Create {
        group: group.to_owned(),
        version: version.to_owned(),
        kind: kind.to_owned(),
        elsewhere,
    };
    let object = Json::Object(object.into_iter().collect());
    Ok((writes, Template::value(&object, names, at)?))
}

fn follow(
    written: source::Follow,
    names: &mut Names<'_>,
    at: &str,
    needs: impl Fn(&Used) -> Needs,
) -> Result<Follow, Fault> {
    let place = |part| format!("{at}.{part}");
    Ok(Follow {
        running: moving(names, &place("running"), &needs, |names, at| {
            optional(written.running, names, at)
        })?,
        done: moving(names, &place("done"), &needs, |names, at| {
            template::expression(&written.done, names, at)
        })?,
        failed: moving(names, &place("failed"), &needs, |names, at| {
            optional(written.failed, names, at)
        })?,
    })
}

/// Compiles a part of a follow, which reads no list: one stays as the plan read it, so what waits
/// for it to move never ends.
fn moving<T>(
    names: &mut Names<'_>,
    at: &str,
    needs: impl Fn(&Used) -> Needs,
    compile: impl FnOnce(&mut Names<'_>, &str) -> Result<T, Fault>,
) -> Result<T, Fault> {
    let before = mem::take(&mut names.used);
    let part = compile(names, at)?;
    if let Some(list) = needs(&names.used).reads.first() {
        let list = &list.name;
        return Err(Fault::new(
            at,
            format!("reads `lists.{list}`, which stays as the plan read it"),
        ));
    }
    names.used.add(&before);
    Ok(part)
}

/// An action as a row offers it, held to the action it names.
pub(super) fn row(
    written: source::RowAction,
    names: &mut Names<'_>,
    at: &str,
) -> Result<RowAction, Fault> {
    let action = names
        .actions
        .iter()
        .find(|action| action.name == written.action)
        .ok_or_else(|| {
            Fault::new(
                format!("{at}.action"),
                format!("the kind has no action `{}`", written.action),
            )
        })?;
    let title = written.title.as_ref().unwrap_or(&action.title);
    let title = titled(title, names, &format!("{at}.title"))?;
    let inputs = written
        .inputs
        .into_iter()
        .map(|(name, value)| {
            let at = format!("{at}.inputs.{name}");
            let input = action
                .inputs
                .iter()
                .find(|input| input.name == name)
                .ok_or_else(|| {
                    Fault::new(at.clone(), format!("`{}` has no such input", action.name))
                })?;
            let value = Template::value(&value, names, &at)?;
            fits(&input.field, &value, &at)?;
            Ok(Preset {
                name,
                field: Arc::clone(&input.field),
                value,
            })
        })
        .collect::<Result<_, Fault>>()?;
    Ok(RowAction {
        action: written.action,
        title,
        inputs,
    })
}
