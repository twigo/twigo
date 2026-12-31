//! What the extensions in use say of an object, as its page shows it
//! ([the format](../../../docs/extensions.md)).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;
use twigo_extension::{self as extension, Extensions, Kind, Read, Severity};
use twigo_ipc::{
    ActionRef, Block, Field, Finding, ObjectRef, RowAction, Section, Span, TableRow, Tone,
    Value as Shown, Vital,
};
use twigo_kinds::group_version;

use crate::show::{plain, section};
use crate::{Described, Found, Input, Need};

#[cfg(test)]
mod tests;

/// What the extensions of `set` say of the object's kind, whatever versions of it they were
/// written for.
pub fn kinds<'a>(object: &'a Value, set: &'a Extensions) -> impl Iterator<Item = &'a Arc<Kind>> {
    let (group, _) = group_version(object);
    set.kinds(group, object["kind"].as_str().unwrap_or_default())
}

/// Those of [`kinds`] written for the object's version, which alone say anything of it.
pub fn speaking<'a>(object: &'a Value, set: &'a Extensions) -> impl Iterator<Item = &'a Arc<Kind>> {
    let (_, version) = group_version(object);
    kinds(object, set).filter(move |kind| kind.speaks(version))
}

/// The lists that the pages of the extensions read, as needs of the object's page.
pub(crate) fn needs<'a>(object: &'a Value, set: &'a Extensions) -> impl Iterator<Item = Need> + 'a {
    speaking(object, set)
        .flat_map(|kind| &kind.page_needs.reads)
        .map(|read| read_need(read, object))
}

/// What the page of `object` asks for by `read`, under which its fact is found.
pub fn read_need(read: &Read, object: &Value) -> Need {
    Need {
        resource: read.resource.clone(),
        namespace: crate::text(&object["metadata"]["namespace"])
            .filter(|_| read.resource.namespaced),
        field_selector: None,
        label_selector: None,
    }
}

/// What the extensions add to the page of one object, and what they change of it.
#[derive(Default)]
pub(crate) struct Spoken {
    /// Their findings, vitals, sections and sentence, and the conditions they explain.
    pub described: Described,
    /// One of them tells the page, so a generic page leaves out the printed Summary.
    pub tells: bool,
    /// The condition types that tell a state.
    pub states: Vec<String>,
    /// The condition types whose True is bad news.
    pub bad_when_true: Vec<String>,
    /// For each extension written for other versions of the kind alone, what says so.
    pub unwritten: Vec<Field>,
}

pub(crate) fn spoken(input: &Input<'_>) -> Spoken {
    let (_, version) = group_version(input.object);
    let mut spoken = Spoken::default();
    for said in kinds(input.object, input.extensions) {
        if !said.speaks(version) {
            spoken.unwritten.push(Field {
                default: false,
                label: "Extension".to_owned(),
                value: plain(format!(
                    "{} describes {} of this kind",
                    said.extension_title,
                    said.versions.join(", ")
                )),
            });
            continue;
        }
        spoken.states.extend_from_slice(&said.states);
        spoken.bad_when_true.extend_from_slice(&said.bad_when_true);
        spoken.tells |= said.tells_page();
        page(input, said, &mut spoken.described);
    }
    distinct(&mut spoken.described.sections);
    spoken
}

/// Adds what `kind` says of the object once every list it reads is answered: one still to come
/// is not an empty one.
fn page(input: &Input<'_>, kind: &Kind, described: &mut Described) {
    let mut lists = HashMap::new();
    let mut unavailable = Vec::new();
    for read in &kind.page_needs.reads {
        let need = read_need(read, input.object);
        let Some(fact) = input.facts.iter().find(|fact| fact.need == need) else {
            return;
        };
        match &fact.found {
            Found::Listed { objects } => {
                lists.insert(read.name.as_str(), objects.as_slice());
            }
            Found::Unavailable { message } => {
                let what = format!("could not read {}", read.resource.name());
                unavailable.push(trouble(kind, &what, message));
            }
        }
    }
    let of = |name: String| ActionRef {
        extension: kind.extension.to_string(),
        name,
    };
    let page = kind.page(input.object, &lists, input.now, input.reader);
    if described.sentence.is_empty()
        && let Some(sentence) = page.sentence
    {
        described.sentence = words(Some(sentence));
    }
    described
        .vitals
        .extend(page.vitals.into_iter().map(|vital| Vital {
            label: vital.label,
            value: shown(vital.value),
            note: words(vital.note),
        }));
    described.actions.extend(page.actions.into_iter().map(of));
    for finding in page.findings {
        described.explained.extend(finding.explains);
        described.findings.push(Finding {
            tone: severity(finding.tone),
            title: finding.title,
            detail: words(finding.detail),
            message: finding.message,
            logs: None,
        });
    }
    described.findings.append(&mut unavailable);
    if !page.faults.is_empty() {
        let faults: Vec<String> = page.faults.iter().map(ToString::to_string).collect();
        described
            .findings
            .push(trouble(kind, "failed on this object", &faults.join("\n")));
    }
    described
        .sections
        .extend(page.sections.into_iter().map(|said| {
            let blocks = vec![match said.body {
                extension::Body::Fields(fields) => Block::Fields {
                    fields: fields
                        .into_iter()
                        .map(|field| Field {
                            default: false,
                            label: field.label,
                            value: shown(field.value),
                        })
                        .collect(),
                },
                extension::Body::Table(table) => Block::Table {
                    columns: table.columns,
                    rows: table
                        .rows
                        .into_iter()
                        .map(|row| TableRow {
                            cells: row.cells.into_iter().map(shown).collect(),
                            actions: row
                                .actions
                                .into_iter()
                                .map(|offered| RowAction {
                                    of: of(offered.action),
                                    title: offered.title,
                                    inputs: offered.inputs,
                                })
                                .collect(),
                        })
                        .collect(),
                },
            }];
            let id = format!("extension.{}.{}", kind.extension, slug(&said.title));
            Section {
                summary: words(said.summary),
                tone: said.tone.map(severity),
                ..section(&id, &said.title, blocks)
            }
        }));
}

/// Numbers the ids that several of `sections` have, since folding is kept by them.
fn distinct(sections: &mut [Section]) {
    let mut taken = HashSet::new();
    for section in sections {
        let mut id = section.id.clone();
        for number in 2.. {
            if taken.insert(id.clone()) {
                break;
            }
            id = format!("{}-{number}", section.id);
        }
        section.id = id;
    }
}

/// A warning of what the extension of `kind` could not do.
fn trouble(kind: &Kind, what: &str, message: &str) -> Finding {
    Finding {
        tone: Tone::Warning,
        title: format!("The {} extension {what}", kind.extension_title),
        detail: Vec::new(),
        message: Some(message.to_owned()),
        logs: None,
    }
}

/// A title as part of a section's id: its words in lower case, joined by hyphens.
fn slug(title: &str) -> String {
    title
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase()
}

fn words(text: Option<String>) -> Vec<Span> {
    text.map(|text| Span::Text { text }).into_iter().collect()
}

fn severity(severity: Severity) -> Tone {
    match severity {
        Severity::Warning => Tone::Warning,
        Severity::Danger => Tone::Danger,
    }
}

fn shown(value: extension::Value) -> Shown {
    match value {
        extension::Value::Text(text) => Shown::Text { text },
        extension::Value::Toned { text, tone } => Shown::Toned { text, tone },
        extension::Value::Time { time } => Shown::Time { at: time },
        extension::Value::Code { code } => Shown::Code { text: code },
        extension::Value::Link { link, text } => Shown::Link {
            target: ObjectRef {
                group: link.group,
                version: String::new(),
                kind: link.kind,
                namespace: link.namespace,
                name: link.name,
            },
            text,
        },
    }
}
