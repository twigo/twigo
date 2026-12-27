//! Holds an extension's folder to its examples (`docs/extensions.md`, "Examples and the
//! checker"), and writes the store's index from folders that hold. The one module of this crate
//! that reads and writes files.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{fs, io};

use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use twigo_ipc::RowHealth;
use twigo_kinds::split_api_version;

use crate::index::{Entry, Example, Index};
use crate::read::version;
use crate::{Extension, Kind, Page};

const FILE: &str = "extension.yaml";
const ICON: &str = "icon.svg";

/// An example as its file is written, where a key it does not have is a slip, which the index's
/// reader passes over.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    object: Json,
    #[serde(default)]
    cells: IndexMap<String, Json>,
    #[serde(default)]
    lists: BTreeMap<String, Vec<Json>>,
    now: Option<jiff::Timestamp>,
}

/// What the extension says of an example.
#[derive(Serialize)]
struct Said {
    #[serde(skip_serializing_if = "Option::is_none")]
    health: Option<RowHealth>,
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
        if (kind.health.is_some() || kind.tells_page()) && !covered.contains(&index) {
            failures.push(format!("kinds[{index}]: no example is of {}", kind.kind));
        }
    }
    failures
}

/// The index of the folders of `root` that hold an `extension.yaml`, by name, those whose names
/// begin with a dot passed over; or what is wrong, a line each. `after` is the index published
/// before this one: an extension's text and logo change from it only with a greater version.
pub fn index(root: &Path, after: Option<&Path>) -> Result<Index, Vec<String>> {
    let published = after.map(published).transpose()?;
    let folders = folders(root).map_err(|error| vec![format!("{}: {error}", root.display())])?;
    let mut failures = Vec::new();
    let mut extensions = Vec::new();
    for (name, path) in folders {
        let mut found = folder(&path, false);
        if found.is_empty() {
            match entry(name, &path) {
                Ok(entry) => {
                    let before = published
                        .iter()
                        .flat_map(|published| &published.extensions)
                        .find(|before| before.name == entry.name);
                    found.extend(before.and_then(|before| moved(before, &entry)));
                    extensions.push(entry);
                }
                Err(failure) => found.push(failure),
            }
        }
        failures.extend(
            found
                .into_iter()
                .map(|failure| format!("{}: {failure}", path.display())),
        );
    }
    if failures.is_empty() {
        Ok(Index { extensions })
    } else {
        Err(failures)
    }
}

fn folders(root: &Path) -> io::Result<BTreeMap<String, PathBuf>> {
    let mut folders = BTreeMap::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if !name.starts_with('.') && path.join(FILE).is_file() {
            folders.insert(name, path);
        }
    }
    Ok(folders)
}

fn published(path: &Path) -> Result<Index, Vec<String>> {
    fs::read(path)
        .map_err(|error| error.to_string())
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|error| error.to_string()))
        .map_err(|error| vec![format!("{}: {error}", path.display())])
}

fn entry(name: String, path: &Path) -> Result<Entry, String> {
    let extension =
        fs::read_to_string(path.join(FILE)).map_err(|error| format!("{FILE}: {error}"))?;
    let icon = match fs::read_to_string(path.join(ICON)) {
        Ok(icon) => Some(icon),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("{ICON}: {error}")),
    };
    let examples = examples(path)
        .map_err(|error| format!("examples: {error}"))?
        .iter()
        .map(|example| self::example(example))
        .collect::<Result<_, _>>()?;
    Ok(Entry {
        name,
        extension,
        icon,
        examples,
    })
}

/// Why `next` may not take the place of `before`: its version went down, or is the same though its
/// text or its logo differs.
fn moved(before: &Entry, next: &Entry) -> Option<String> {
    let read = |entry: &Entry| version(&entry.extension);
    let (was, is) = match (read(before), read(next)) {
        (Ok(was), Ok(is)) => (was, is),
        (Err(fault), _) => return Some(format!("the published {FILE}: {fault}")),
        (_, Err(fault)) => return Some(format!("{FILE}: {fault}")),
    };
    match is.cmp_precedence(&was) {
        Ordering::Less => Some(format!("{FILE}: version: went down from {was} to {is}")),
        Ordering::Equal if before.extension != next.extension || before.icon != next.icon => {
            Some(format!(
                "{FILE}: version: is still {is}, though the extension differs from the published one"
            ))
        }
        Ordering::Equal | Ordering::Greater => None,
    }
}

fn read(folder: &Path) -> Result<Extension, String> {
    let yaml = fs::read_to_string(folder.join(FILE)).map_err(|error| format!("{FILE}: {error}"))?;
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    Extension::read(&name, &yaml).map_err(|fault| format!("{FILE}: {fault}"))
}

fn example(path: &Path) -> Result<Example, String> {
    let Written {
        object,
        cells,
        lists,
        now,
    } = yaml(path)?;
    Ok(Example {
        object,
        cells,
        lists,
        now,
    })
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
    let example = example(path)?;
    let field = |name| example.object.get(name).and_then(Json::as_str);
    let (Some(api), Some(kind)) = (field("apiVersion"), field("kind")) else {
        return Err("`object` has no `apiVersion` and `kind`".to_owned());
    };
    let (group, version) = split_api_version(api);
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
    let health = kind.health.as_ref().map(|rule| {
        let cells = example
            .cells
            .iter()
            .map(|(column, cell)| (column.as_str(), cell));
        rule.of(cells)
            .map_err(|fault| faults.push(format!("health: {}", fault.message)))
            .ok()
    });
    let page = kind.tells_page().then(|| {
        // A page that does not read the time says the same at any.
        let now = example.now.unwrap_or(jiff::Timestamp::UNIX_EPOCH);
        let lists = example
            .lists
            .iter()
            .map(|(name, objects)| (name.as_str(), objects.as_slice()))
            .collect();
        let page = kind.page(&example.object, &lists, now, false);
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
