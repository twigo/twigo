//! ConfigMaps and Secrets: their keys with sizes, never a Secret's values,
//! nor those of a ConfigMap that holds a Helm release (ARCHITECTURE 3.6).

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;
use twigo_ipc::{Block, DataEntry, Field, Overview, Section, Value as Shown};

use crate::show::{Summary, section};
use crate::{Described, Input, text};

pub(crate) fn config_map(input: &Input<'_>) -> Described {
    let object = input.object;
    let masked = twigo_redact::masked_release(object);
    let mut entries: Vec<DataEntry> = object["data"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, value)| DataEntry {
            key: key.clone(),
            bytes: match masked {
                Some(size) if key == "release" => size,
                _ => value.as_str().map_or(0, str::len) as u64,
            },
            binary: false,
        })
        .collect();
    entries.extend(
        object["binaryData"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(key, value)| DataEntry {
                key: key.clone(),
                bytes: decoded(value).map_or(0, |bytes| bytes.len() as u64),
                binary: true,
            }),
    );
    entries.sort_by(|a, b| a.key.cmp(&b.key));
    let mut blocks = immutable(object);
    let keys = entries.len();
    blocks.push(Block::Data {
        entries,
        readable: masked.is_none() && !twigo_redact::holds_helm_release(object),
    });
    Described {
        sections: vec![keys_section(keys, blocks)],
        ..Described::default()
    }
}

pub(crate) fn secret(input: &Input<'_>) -> Described {
    let object = input.object;
    let mut fields = Vec::new();
    if let Some(kind) = text(&object["type"]) {
        fields.push(Field {
            default: false,
            label: "Type".to_owned(),
            value: Shown::Text { text: kind },
        });
    }
    let mut blocks = vec![Block::Fields { fields }];
    blocks.extend(immutable(object));
    let mut entries: Vec<DataEntry> = object["data"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, value)| {
            let bytes = decoded(value).unwrap_or_default();
            DataEntry {
                key: key.clone(),
                bytes: bytes.len() as u64,
                binary: std::str::from_utf8(&bytes).is_err(),
            }
        })
        .collect();
    entries.sort_by(|a, b| a.key.cmp(&b.key));
    let keys = entries.len();
    blocks.push(Block::Data {
        entries,
        readable: false,
    });
    Described {
        sections: vec![keys_section(keys, blocks)],
        ..Described::default()
    }
}

/// How many values `overview` holds only as their sizes, as an MCP client's
/// audit line counts them: each entry of a Data block whose values may not
/// be read, a Secret's or those of a ConfigMap that holds a Helm release.
pub fn withheld(overview: &Overview) -> usize {
    overview
        .sections
        .iter()
        .flat_map(|section| &section.blocks)
        .map(|block| match block {
            Block::Data {
                entries,
                readable: false,
            } => entries.len(),
            _ => 0,
        })
        .sum()
}

fn keys_section(keys: usize, blocks: Vec<Block>) -> Section {
    Section {
        summary: Summary::default().count(keys, "key").done(),
        ..section("core.data", "Data", blocks)
    }
}

fn immutable(object: &Value) -> Vec<Block> {
    match object["immutable"].as_bool() {
        Some(true) => vec![Block::Fields {
            fields: vec![Field {
                default: false,
                label: "Immutable".to_owned(),
                value: Shown::Text {
                    text: "true".to_owned(),
                },
            }],
        }],
        _ => Vec::new(),
    }
}

fn decoded(value: &Value) -> Option<Vec<u8>> {
    STANDARD.decode(value.as_str()?).ok()
}
