//! The file read into a checked [`Extension`]: the Twigo it needs before anything else, then its
//! shape, then each expression and what it names.

use std::sync::Arc;

use cel::Value as Computed;
use semver::{BuildMetadata, Op, Prerelease, Version, VersionReq};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value as Json, json};
use serde_saphyr::{MessageFormatter, UserMessageFormatter};
use twigo_kinds::Resource;

use crate::eval::Variable;
use crate::expression::{Expression, Names, Scope, Used};
use crate::fault::{Fault, one_line};
use crate::kind::{HealthRule, Kind, Needs, Read};
use crate::overview::{Body, Field, Finding, Overview, Row, Rows, Section, Vital};
use crate::page;
use crate::source;
use crate::template::{self, Entry, Template};
use crate::words;

mod actions;

/// One extension's file, checked.
#[derive(Debug)]
pub struct Extension {
    /// Its folder's name.
    pub name: String,
    pub title: String,
    pub version: Version,
    pub summary: String,
    pub homepage: Option<String>,
    pub kinds: Vec<Arc<Kind>>,
}

impl Extension {
    /// The `extension.yaml` of the folder `name`, for this Twigo.
    pub fn read(name: &str, yaml: &str) -> Result<Self, Fault> {
        let twigo = Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo's version is semver");
        // A newer Twigo may write what this one does not know, and then that is all there is
        // to say of the file.
        let file: source::File =
            parse(yaml).map_err(|fault| newer(yaml, &twigo).unwrap_or(fault))?;
        requirement(&file.twigo, &twigo)?;
        words::title(&file.title).map_err(|message| Fault::new("title", message))?;
        let version = semver(&file.version)?;
        // Nothing else opens from Twigo.
        if let Some(homepage) = &file.homepage
            && !homepage.starts_with("https://")
        {
            return Err(Fault::new("homepage", "is not an https address"));
        }
        let extension: Arc<str> = name.into();
        let title: Arc<str> = file.title.as_str().into();
        let mut kinds: Vec<Arc<Kind>> = Vec::new();
        for (index, written) in file.kinds.into_iter().enumerate() {
            let at = format!("kinds[{index}]");
            if kinds.iter().any(|kind| {
                kind.group == written.group
                    && (kind.resource == written.resource || kind.kind == written.kind)
            }) {
                return Err(Fault::new(at, "another entry speaks of this kind"));
            }
            kinds.push(Arc::new(kind(written, &at, &extension, &title)?));
        }
        Ok(Extension {
            name: name.to_owned(),
            title: file.title,
            version,
            summary: file.summary,
            homepage: file.homepage,
            kinds,
        })
    }
}

/// What the file's `version` alone says, whatever the rest of it holds.
pub(crate) fn version(yaml: &str) -> Result<Version, Fault> {
    #[derive(Deserialize)]
    struct Versioned {
        version: String,
    }
    let file: Versioned = parse(yaml)?;
    semver(&file.version)
}

fn semver(version: &str) -> Result<Version, Fault> {
    Version::parse(version)
        .map_err(|error| Fault::new("version", format!("is not a version by semver: {error}")))
}

/// What the file's `twigo` alone says, where the rest of the file cannot be read.
fn newer(yaml: &str, twigo: &Version) -> Option<Fault> {
    #[derive(Deserialize)]
    struct Needs {
        twigo: String,
    }
    let needs: Needs = parse(yaml).ok()?;
    requirement(&needs.twigo, twigo).err()
}

/// Holds the running Twigo to the file's `twigo`.
fn requirement(written: &str, twigo: &Version) -> Result<(), Fault> {
    let fault = || {
        Fault::new(
            "twigo",
            "is written as `>=` and a version, such as \">=0.1\"",
        )
    };
    let needed = VersionReq::parse(written).map_err(|_| fault())?;
    let [comparator] = needed.comparators.as_slice() else {
        return Err(fault());
    };
    if comparator.op != Op::GreaterEq {
        return Err(fault());
    }
    let release = Version {
        pre: Prerelease::EMPTY,
        build: BuildMetadata::EMPTY,
        ..twigo.clone()
    };
    if needed.matches(&release) {
        return Ok(());
    }
    let oldest = comparator.to_string();
    Err(Fault {
        at: None,
        message: format!(
            "needs Twigo {} or newer; this is {twigo}",
            oldest.trim_start_matches(">=")
        ),
    })
}

/// The YAML reader's own word on the file, on one line.
fn parse<T: DeserializeOwned>(yaml: &str) -> Result<T, Fault> {
    serde_saphyr::from_str(yaml).map_err(|error| {
        let message = UserMessageFormatter.format_message(error.original_error());
        Fault {
            at: error
                .location()
                .map(|location| format!("line {}", location.line())),
            message: one_line(&message),
        }
    })
}

fn kind(
    file: source::Kind,
    at: &str,
    extension: &Arc<str>,
    title: &Arc<str>,
) -> Result<Kind, Fault> {
    if file.group.is_empty() && (file.kind == "Secret" || file.resource == "secrets") {
        return Err(Fault::new(at, "no extension sees a Secret"));
    }
    // One that no cluster could serve is a slip that nothing else would tell.
    named(&file.group, &file.kind, at)?;
    resource(&file.resource, at)?;
    for (index, owned) in file.owns.iter().flatten().enumerate() {
        named(&owned.group, &owned.kind, &format!("{at}.owns[{index}]"))?;
    }
    if file.versions.is_empty() {
        return Err(Fault::new(format!("{at}.versions"), "names no version"));
    }
    for (index, version) in file.versions.iter().enumerate() {
        served(version, &format!("{at}.versions[{index}]"))?;
    }
    let reads = file
        .reads
        .into_iter()
        .map(|(name, written)| read(name, written, at))
        .collect::<Result<Vec<_>, _>>()?;
    let read_names: Vec<String> = reads.iter().map(|read| read.name.clone()).collect();
    let variable_names: Vec<String> = file.variables.keys().cloned().collect();
    let names = || Names {
        scope: Scope::Page,
        item: false,
        variables: &variable_names,
        reads: &read_names,
        actions: &[],
        used: Used::default(),
    };
    let health = file
        .health
        .map(|written| {
            let at = format!("{at}.health");
            let mut names = Names {
                scope: Scope::Health,
                ..names()
            };
            let rule = held(
                Template::text(&written, &mut names, &at)?,
                &at,
                page::health,
            )?;
            Ok(Arc::new(HealthRule {
                extension_title: Arc::clone(title),
                rule,
            }))
        })
        .transpose()?;
    let mut variables = Vec::new();
    for (name, value) in &file.variables {
        let at = format!("{at}.variables.{name}");
        if !is_readable(name) {
            return Err(Fault::new(at, "is not a name that `vars.<name>` can read"));
        }
        let mut names = names();
        let template = Template::value(value, &mut names, &at)?;
        variables.push(Variable {
            name: name.clone(),
            template,
            used: names.used,
        });
    }
    if let Some(circle) = circle(&variables) {
        return Err(Fault::new(
            format!("{at}.variables"),
            format!("go round in a circle: {circle}"),
        ));
    }
    // What each action's `when` reads is the page's to read too.
    let mut page = names();
    let actions = actions::actions(file.actions, &mut page, names, &reads, &variables, at)?;
    let overview = file
        .overview
        .map(|written| {
            let mut names = Names {
                actions: &actions,
                ..names()
            };
            let overview = overview(written, &mut names, &format!("{at}.overview"))?;
            page.used.add(&names.used);
            Ok(overview)
        })
        .transpose()?;
    let page_needs = needs(&page.used, &variables, &reads);
    Ok(Kind {
        extension: Arc::clone(extension),
        extension_title: Arc::clone(title),
        group: file.group,
        kind: file.kind,
        resource: file.resource,
        versions: file.versions,
        place: file.place,
        owns: file.owns,
        states: file.conditions.states,
        bad_when_true: file.conditions.bad_when_true,
        reads,
        health,
        actions,
        page_needs,
        variables,
        overview,
    })
}

/// Whether an expression can read the name after a dot, as `vars.<name>`.
fn is_readable(name: &str) -> bool {
    let known = [name.to_owned()];
    let mut names = Names {
        scope: Scope::Page,
        item: false,
        variables: &known,
        reads: &[],
        actions: &[],
        used: Used::default(),
    };
    Expression::compile(&format!("vars.{name}"), &mut names).is_ok()
        && names.used.variables.contains(&0)
}

/// What `used` comes to with the variables it goes through.
fn needs(used: &Used, variables: &[Variable], reads: &[Read]) -> Needs {
    let mut reached = used.clone();
    let mut pending: Vec<usize> = used.variables.iter().copied().collect();
    while let Some(index) = pending.pop() {
        let used = &variables[index].used;
        pending.extend(used.variables.difference(&reached.variables));
        reached.add(used);
    }
    Needs {
        reads: reached
            .reads
            .into_iter()
            .map(|index| reads[index].clone())
            .collect(),
        now: reached.now,
        user: reached.user,
    }
}

fn read(name: String, file: source::Read, at: &str) -> Result<Read, Fault> {
    let at = format!("{at}.reads.{name}");
    // These go into the path of a request, so that nothing in them may lead it elsewhere.
    group(&file.group, &at)?;
    served(&file.version, &format!("{at}.version"))?;
    resource(&file.resource, &at)?;
    if file.group.is_empty() && file.resource == "secrets" {
        return Err(Fault::new(at, "no extension sees a Secret"));
    }
    Ok(Read {
        name,
        resource: Resource {
            group: file.group,
            version: file.version,
            resource: file.resource,
            namespaced: file.namespaced,
        },
    })
}

fn named(api_group: &str, kind: &str, at: &str) -> Result<(), Fault> {
    group(api_group, at)?;
    if kind.is_empty()
        || !kind
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(Fault::new(format!("{at}.kind"), "is not a kind"));
    }
    Ok(())
}

fn group(group: &str, at: &str) -> Result<(), Fault> {
    if group.is_empty() || group.split('.').all(label) {
        return Ok(());
    }
    Err(Fault::new(
        format!("{at}.group"),
        "is not an API group, which is written without its version",
    ))
}

fn resource(resource: &str, at: &str) -> Result<(), Fault> {
    if label(resource) {
        return Ok(());
    }
    Err(Fault::new(
        format!("{at}.resource"),
        "is not a resource, which is a plural in lower case",
    ))
}

fn served(version: &str, at: &str) -> Result<(), Fault> {
    if label(version) {
        return Ok(());
    }
    Err(Fault::new(at, "is not a version"))
}

pub(crate) fn label(part: &str) -> bool {
    !part.is_empty()
        && part
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// The circle among the variables, as `a → b → a`, if there is one.
fn circle(variables: &[Variable]) -> Option<String> {
    // What waits for another is struck off until nothing changes.
    let mut waiting = vec![true; variables.len()];
    loop {
        let ready: Vec<usize> = (0..variables.len())
            .filter(|&index| {
                waiting[index]
                    && variables[index]
                        .used
                        .variables
                        .iter()
                        .all(|&used| !waiting[used])
            })
            .collect();
        if ready.is_empty() {
            break;
        }
        for index in ready {
            waiting[index] = false;
        }
    }
    // Each that still waits does so for one that does too, so the walk comes back to itself.
    let mut walk = vec![waiting.iter().position(|&waits| waits)?];
    loop {
        let last = *walk.last()?;
        let next = *variables[last]
            .used
            .variables
            .iter()
            .find(|&&used| waiting[used])?;
        let from = walk.iter().position(|&index| index == next);
        walk.push(next);
        if let Some(from) = from {
            let names: Vec<&str> = walk[from..]
                .iter()
                .map(|&index| variables[index].name.as_str())
                .collect();
            return Some(names.join(" → "));
        }
    }
}

/// Holds what is known without an object to its shape as the file is read.
fn held<T>(
    template: Template,
    at: &str,
    decode: impl FnOnce(&Computed) -> Result<T, String>,
) -> Result<Template, Fault> {
    if let Some(value) = template.constant() {
        decode(&value).map_err(|message| Fault::new(at, message))?;
    }
    Ok(template)
}

fn optional(
    written: Option<String>,
    names: &mut Names<'_>,
    at: &str,
) -> Result<Option<Template>, Fault> {
    written
        .map(|written| Template::text(&written, names, at))
        .transpose()
}

fn severity(written: &str, names: &mut Names<'_>, at: &str) -> Result<Template, Fault> {
    held(Template::text(written, names, at)?, at, page::severity)
}

/// A vital's, a field's or a cell's value.
fn value(written: source::Value, names: &mut Names<'_>, at: &str) -> Result<Template, Fault> {
    let written = match written {
        source::Value::Text(text) => Json::String(text),
        source::Value::Number(number) => Json::Number(number),
        source::Value::Flag(flag) => Json::Bool(flag),
        source::Value::Toned { text, tone } => {
            let at = format!("{at}.tone");
            held(Template::text(&tone, names, &at)?, &at, page::tone)?;
            json!({ "text": text, "tone": tone })
        }
        source::Value::Time { time } => json!({ "time": time }),
        source::Value::Code { code } => json!({ "code": code }),
        source::Value::Link { link, text } => {
            let mut target = json!({ "kind": link.kind, "name": link.name });
            for (key, part) in [("group", link.group), ("namespace", link.namespace)] {
                if let Some(part) = part {
                    target[key] = Json::String(part);
                }
            }
            let mut written = json!({ "link": target });
            if let Some(text) = text {
                written["text"] = Json::String(text);
            }
            written
        }
    };
    held(Template::value(&written, names, at)?, at, |constant| {
        page::value(constant, None)
    })
}

/// The entries of a written list.
fn entries<S, T>(
    written: Vec<S>,
    names: &mut Names<'_>,
    at: &str,
    gates: impl Fn(&mut S) -> (Option<source::Each>, Option<source::When>),
    body: impl Fn(S, &mut Names<'_>, &str) -> Result<T, Fault>,
) -> Result<Vec<Entry<T>>, Fault> {
    written
        .into_iter()
        .enumerate()
        .map(|(index, mut written)| {
            let at = format!("{at}[{index}]");
            let (each, when) = gates(&mut written);
            template::entry(
                each.map(|each| each.0),
                when.map(|when| when.0),
                names,
                &at,
                |names| body(written, names, &at),
            )
        })
        .collect()
}

fn overview(file: source::Overview, names: &mut Names<'_>, at: &str) -> Result<Overview, Fault> {
    let sentence = optional(file.sentence, names, &format!("{at}.sentence"))?;
    let vitals = entries(
        file.vitals,
        names,
        &format!("{at}.vitals"),
        |vital| (vital.each.take(), vital.when.take()),
        |vital, names, at| {
            Ok(Vital {
                label: Template::text(&vital.label, names, &format!("{at}.label"))?,
                value: value(vital.value, names, &format!("{at}.value"))?,
                note: optional(vital.note, names, &format!("{at}.note"))?,
            })
        },
    )?;
    let findings = entries(
        file.findings,
        names,
        &format!("{at}.findings"),
        |finding| (finding.each.take(), finding.when.take()),
        finding,
    )?;
    let sections = entries(
        file.sections,
        names,
        &format!("{at}.sections"),
        |section| (section.each.take(), section.when.take()),
        section,
    )?;
    Ok(Overview {
        sentence,
        vitals,
        findings,
        sections,
    })
}

fn finding(file: source::Finding, names: &mut Names<'_>, at: &str) -> Result<Finding, Fault> {
    Ok(Finding {
        tone: severity(&file.tone, names, &format!("{at}.tone"))?,
        title: Template::text(&file.title, names, &format!("{at}.title"))?,
        detail: optional(file.detail, names, &format!("{at}.detail"))?,
        message: optional(file.message, names, &format!("{at}.message"))?,
        explains: file
            .explains
            .iter()
            .enumerate()
            .map(|(index, condition)| {
                Template::text(condition, names, &format!("{at}.explains[{index}]"))
            })
            .collect::<Result<_, _>>()?,
    })
}

fn section(file: source::Section, names: &mut Names<'_>, at: &str) -> Result<Section, Fault> {
    let title = Template::text(&file.title, names, &format!("{at}.title"))?;
    let summary = optional(file.summary, names, &format!("{at}.summary"))?;
    let tone = file
        .tone
        .map(|tone| severity(&tone, names, &format!("{at}.tone")))
        .transpose()?;
    let body = match (file.fields, file.table) {
        (Some(fields), None) => Body::Fields(entries(
            fields,
            names,
            &format!("{at}.fields"),
            |field| (field.each.take(), field.when.take()),
            |field, names, at| {
                Ok(Field {
                    label: Template::text(&field.label, names, &format!("{at}.label"))?,
                    value: value(field.value, names, &format!("{at}.value"))?,
                })
            },
        )?),
        (None, Some(table)) => table_body(table, names, &format!("{at}.table"))?,
        _ => {
            return Err(Fault::new(at, "has `fields` or a `table`, one of the two"));
        }
    };
    Ok(Section {
        title,
        summary,
        tone,
        body,
    })
}

fn table_body(file: source::Table, names: &mut Names<'_>, at: &str) -> Result<Body, Fault> {
    let columns = file
        .columns
        .iter()
        .enumerate()
        .map(|(index, column)| Template::text(column, names, &format!("{at}.columns[{index}]")))
        .collect::<Result<Vec<_>, _>>()?;
    let width = columns.len();
    let at = format!("{at}.rows");
    let rows = match file.rows {
        source::Listed::Computed(written) => {
            Rows::Computed(Box::new(template::expression(&written, names, &at)?))
        }
        source::Listed::Written(rows) => Rows::Written(entries(
            rows,
            names,
            &at,
            |row| (row.each.take(), row.when.take()),
            |row, names, at| {
                let place = format!("{at}.cells");
                if row.cells.len() != width {
                    return Err(Fault::new(
                        place,
                        format!("{} cells for {width} columns", row.cells.len()),
                    ));
                }
                let cells = row
                    .cells
                    .into_iter()
                    .enumerate()
                    .map(|(index, cell)| value(cell, names, &format!("{place}[{index}]")))
                    .collect::<Result<_, _>>()?;
                let actions = entries(
                    row.actions,
                    names,
                    &format!("{at}.actions"),
                    |action| (action.each.take(), action.when.take()),
                    actions::row,
                )?;
                Ok(Row { cells, actions })
            },
        )?),
    };
    Ok(Body::Table { columns, rows })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pre_release_counts_as_its_release() {
        let needed = |twigo: &str| requirement(">=0.4", &Version::parse(twigo).unwrap());
        assert_eq!(needed("0.4.0-dev"), Ok(()));
        assert_eq!(
            needed("0.3.9").unwrap_err().to_string(),
            "needs Twigo 0.4 or newer; this is 0.3.9"
        );
    }
}
