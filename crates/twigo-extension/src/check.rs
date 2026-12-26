//! Holds an extension's folder to its examples (`docs/extensions.md`, "Examples and the
//! checker"). The one module of this crate that reads and writes files.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{fs, io};

use semver::Version;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};

use crate::{Extension, Health, Kind, Page};

/// What Twigo would have in hand for one object.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Example {
    object: Json,
    #[serde(default)]
    cells: Map<String, Json>,
    #[serde(default)]
    lists: BTreeMap<String, Vec<Json>>,
    now: Option<jiff::Timestamp>,
}

/// What the extension says of an example.
#[derive(Serialize)]
struct Said {
    #[serde(skip_serializing_if = "Option::is_none")]
    health: Option<Health>,
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<Page>,
}

/// What is wrong with the extension in `folder`, a line each; nothing where all holds. With
/// `update` the expected files are written rather than compared with.
pub fn folder(folder: &Path, update: bool) -> Vec<String> {
    let extension = match read(folder) {
        Ok(extension) => extension,
        Err(failure) => return vec![failure],
    };
    let examples = match examples(folder) {
        Ok(examples) => examples,
        Err(error) => return vec![format!("examples: {error}")],
    };
    let mut failures = Vec::new();
    let mut covered = BTreeSet::new();
    for path in examples {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let said = match say(&extension, &path, &mut covered) {
            Ok((said, faults)) => {
                failures.extend(
                    faults
                        .into_iter()
                        .map(|fault| format!("examples/{name}: {fault}")),
                );
                said
            }
            Err(failure) => {
                failures.push(format!("examples/{name}: {failure}"));
                continue;
            }
        };
        let expected = folder.join("expected").join(&name);
        let held = if update {
            write(&expected, &said)
        } else {
            compare(&expected, &said)
        };
        if let Err(failure) = held {
            failures.push(format!("expected/{name}: {failure}"));
        }
    }
    for (index, kind) in extension.kinds.iter().enumerate() {
        if (kind.tells_health() || kind.tells_page()) && !covered.contains(&index) {
            failures.push(format!("kinds[{index}]: no example is of {}", kind.kind));
        }
    }
    failures
}

fn read(folder: &Path) -> Result<Extension, String> {
    let yaml = fs::read_to_string(folder.join("extension.yaml"))
        .map_err(|error| format!("extension.yaml: {error}"))?;
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let twigo =
        Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo's version is one by semver");
    Extension::read(&name, &yaml, &twigo).map_err(|fault| format!("extension.yaml: {fault}"))
}

/// The `examples/*.yaml` of `folder`, in their names' order.
fn examples(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(folder.join("examples")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut examples = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension() == Some(OsStr::new("yaml")) {
            examples.push(path);
        }
    }
    examples.sort();
    Ok(examples)
}

/// What the extension says of the example at `path`, and what failed in saying it.
fn say(
    extension: &Extension,
    path: &Path,
    covered: &mut BTreeSet<usize>,
) -> Result<(Said, Vec<String>), String> {
    let example: Example = yaml(path)?;
    let field = |name| example.object.get(name).and_then(Json::as_str);
    let (Some(api), Some(kind)) = (field("apiVersion"), field("kind")) else {
        return Err("`object` has no `apiVersion` and `kind`".to_owned());
    };
    let (group, version) = api.split_once('/').unwrap_or(("", api));
    let (index, said) = extension
        .kinds
        .iter()
        .enumerate()
        .find(|(_, said)| said.group == group && said.kind == kind)
        .ok_or_else(|| format!("the extension has no kind {kind} of {api}"))?;
    if !said.speaks(version) {
        return Err(format!("{kind}'s `versions` have no {version}"));
    }
    if said.uses_now() && example.now.is_none() {
        return Err("the page reads `now`, so the example needs one".to_owned());
    }
    let read = |list: &String| said.reads.iter().any(|read| read.name == *list);
    if let Some(list) = example.lists.keys().find(|list| !read(list)) {
        return Err(format!("`lists` has `{list}`, which `reads` does not"));
    }
    covered.insert(index);
    Ok(evaluate(said, &example))
}

fn evaluate(kind: &Kind, example: &Example) -> (Said, Vec<String>) {
    let mut faults = Vec::new();
    let health = kind.tells_health().then(|| {
        let cells = example
            .cells
            .iter()
            .map(|(column, cell)| (column.as_str(), cell));
        kind.health(cells)
            .map_err(|fault| faults.push(format!("health: {}", fault.message)))
            .ok()
    });
    let page = kind.tells_page().then(|| {
        // A page that does not read the time says the same at any.
        let now = example.now.unwrap_or(jiff::Timestamp::UNIX_EPOCH);
        let lists = example
            .lists
            .iter()
            .map(|(name, objects)| (name.as_str(), objects.iter().collect()))
            .collect();
        let page = kind.page(&example.object, &lists, now);
        faults.extend(page.faults.iter().map(ToString::to_string));
        page
    });
    let said = Said {
        health: health.flatten(),
        page,
    };
    (said, faults)
}

fn yaml<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = fs::read_to_string(path).map_err(|error| error.to_string())?;
    serde_saphyr::from_str(&text).map_err(|error| error.to_string())
}

fn write(path: &Path, said: &Said) -> Result<(), String> {
    // Lists indented under their keys, as Prettier writes them.
    let options = serde_saphyr::ser_options! { compact_list_indent: false };
    let text =
        serde_saphyr::to_string_with_options(said, options).map_err(|error| error.to_string())?;
    path.parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(path, text))
        .map_err(|error| error.to_string())
}

fn compare(path: &Path, said: &Said) -> Result<(), String> {
    if !path.exists() {
        return Err("is not there; `--update` writes it".to_owned());
    }
    let expected: Json = yaml(path)?;
    let actual = serde_json::to_value(said).map_err(|error| error.to_string())?;
    difference(&expected, &actual, "").map_or(Ok(()), Err)
}

/// Where the two part first, and what each has there.
fn difference(expected: &Json, actual: &Json, at: &str) -> Option<String> {
    let below = |key: &str| {
        if at.is_empty() {
            key.to_owned()
        } else {
            format!("{at}.{key}")
        }
    };
    match (expected, actual) {
        (Json::Object(expected), Json::Object(actual)) => expected
            .keys()
            .chain(actual.keys())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .find_map(|key| match (expected.get(key), actual.get(key)) {
                (Some(expected), Some(actual)) => difference(expected, actual, &below(key)),
                (Some(expected), None) => Some(format!("{}: {expected} is not said", below(key))),
                (None, actual) => actual.map(|actual| format!("{}: {actual} is new", below(key))),
            }),
        (Json::Array(expected), Json::Array(actual)) if expected.len() == actual.len() => expected
            .iter()
            .zip(actual)
            .enumerate()
            .find_map(|(index, (expected, actual))| {
                difference(expected, actual, &format!("{at}[{index}]"))
            }),
        _ if expected == actual => None,
        _ => Some(format!("{at}: expected {expected}, said {actual}")),
    }
}
