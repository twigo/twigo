//! The state store (ARCHITECTURE 4.8): what the UI leaves behind, such as
//! layouts and recent items, and the spaces the person opened. It lives in
//! memory and in one JSON file, which a thread of its own rewrites
//! atomically a moment after a change; [`State::flush`] writes at once, for
//! the app's exit.

#[cfg(test)]
mod addresses;
mod section;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use twigo_ipc::{ErrorCode, IpcError, Space, StateEntry, StateSnapshot};
use twigo_log::problems;
use twigo_panic::{Reporter, inject};

pub(crate) use section::{Registered, Section};

/// A write waits this long after the change that starts it, so the changes
/// that follow within it share the write.
const WRITE_DELAY: Duration = Duration::from_secs(1);

/// A space is dropped, with its state, as the store opens once the catalog
/// has been noted this long after the space was closed, or after the catalog
/// first lacked one of its contexts, and lacked it every time in between.
/// Only a noting moves the clock: each run's first reading of the sources and
/// each change of the catalog. So a context back at the first reading after a
/// long break keeps its space, and so does opening a closed one again.
const AWAY: SignedDuration = SignedDuration::from_hours(90 * 24);

/// Bumped when the file's shape changes; a file of another version is set
/// aside, and the store starts empty.
const VERSION: u32 = 1;

/// The webview's key for the namespaces a space is on
/// (`packages/workbench/src/spaces/store.ts`), which the problem report
/// hides by name. The webview stores each key's value as `{"version": n,
/// "value": ...}` (`packages/workbench/src/state/keys.ts`), and this reads
/// only the version it knows, [`NAMESPACES_VERSION`].
const NAMESPACES: &str = "namespaces";
const NAMESPACES_VERSION: u32 = 1;

/// The webview's key for the editors a space opened, as `{ uri, title }`
/// (`packages/workbench/src/editors/recent.ts`), read at [`RECENT_VERSION`].
const RECENT: &str = "recent";
const RECENT_VERSION: u32 = 1;

#[derive(Debug, Default)]
pub(crate) struct Named {
    pub contexts: BTreeSet<String>,
    pub namespaces: BTreeSet<String>,
    pub objects: BTreeSet<String>,
}

#[derive(Deserialize)]
struct Stored<T> {
    version: u32,
    value: T,
}

fn stored<T: serde::de::DeserializeOwned>(value: &RawValue, version: u32) -> Option<T> {
    serde_json::from_str::<Stored<T>>(value.get())
        .ok()
        .filter(|stored| stored.version == version)
        .map(|stored| stored.value)
}

#[derive(Deserialize)]
struct Recent {
    uri: String,
}

/// An editor's address bound to a space, `twigo://<space>/<kind>/<rest>`
/// (`packages/kube/src/uri.ts`), as far as the names it carries are read:
/// its kind, the segments of its path after the kind, each percent-encoded,
/// and its query. One of no space, an app page or a shared link, carries none.
struct Address<'a> {
    kind: String,
    path: Vec<String>,
    query: &'a str,
}

impl<'a> Address<'a> {
    fn of(uri: &'a str) -> Option<Self> {
        let (space, rest) = uri.strip_prefix("twigo://")?.split_once('/')?;
        if space.is_empty() {
            return None;
        }
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let mut segments = path
            .split('/')
            .map(|segment| percent_decode_str(segment).decode_utf8_lossy().into_owned());
        Some(Self {
            kind: segments.next()?,
            path: segments.collect(),
            query,
        })
    }

    fn of_kind(uri: &'a str, kinds: &[&str]) -> Option<Self> {
        Self::of(uri).filter(|address| kinds.contains(&address.kind.as_str()))
    }
}

/// The namespace and the name of the object that an editor's address opens,
/// `twigo://<space>/object/<group>/<version>/<resource>[/<namespace>]/<name>`.
fn object_of(uri: &str) -> Option<(Option<String>, String)> {
    let address = Address::of_kind(uri, &["object"])?;
    let (version, resource, namespace, name) = match address.path.as_slice() {
        [_, version, resource, name] => (version, resource, None, name),
        [_, version, resource, namespace, name] => (version, resource, Some(namespace), name),
        _ => return None,
    };
    if [version, resource, name]
        .iter()
        .any(|segment| segment.is_empty())
        || namespace.is_some_and(|namespace| namespace.is_empty())
    {
        return None;
    }
    Some((namespace.cloned(), name.clone()))
}

/// The editors that a comparison's address opens,
/// `twigo://<space>/diff/objects?left=<address>&right=<address>`, or the
/// `editor` of `twigo://<space>/diff/<apply|server|rollback|revisions>?editor=<address>…`.
fn compared(uri: &str) -> Vec<String> {
    let Some(address) = Address::of_kind(uri, &["diff"]) else {
        return Vec::new();
    };
    let wanted: &[&str] = match address.path.as_slice() {
        [what] if matches!(what.as_str(), "apply" | "server" | "rollback" | "revisions") => {
            &["editor"]
        }
        [what] if what == "objects" => &["left", "right"],
        _ => return Vec::new(),
    };
    form_urlencoded::parse(address.query.as_bytes())
        .filter(|(key, _)| wanted.contains(&key.as_ref()))
        .map(|(_, uri)| uri.into_owned())
        .collect()
}

/// The namespaces that a list's address is scoped to,
/// `twigo://<space>/list/[<group>/]<version>/<resource>?ns=a,b`, or a Helm
/// list's, `twigo://<space>/helm-list?ns=a,b`.
fn list_scope(uri: &str) -> Vec<String> {
    let Some(address) = Address::of_kind(uri, &["list", "helm-list"]) else {
        return Vec::new();
    };
    form_urlencoded::parse(address.query.as_bytes())
        .filter(|(key, _)| key == "ns")
        .flat_map(|(_, names)| names.split(',').map(str::to_owned).collect::<Vec<_>>())
        .filter(|name| !name.is_empty())
        .collect()
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no cluster {0:?} is open")]
    NoSpace(String),
    #[error("{0:?} is set only through its command")]
    Reserved(String),
    #[error("the value of {key:?} is not JSON: {source}")]
    NotJson {
        key: String,
        #[source]
        source: serde_json::Error,
    },
}

pub struct State {
    inner: Arc<Inner>,
    wake: Sender<()>,
}

struct Inner {
    path: PathBuf,
    /// The keys of the features that keep state here, which `state_set` refuses.
    sections: &'static [Registered],
    data: Mutex<Data>,
    /// The version last written, so that a slow write never replaces a newer
    /// one.
    written: Mutex<u64>,
    scheduled: AtomicBool,
    /// Told when the writer thread's write panics.
    reporter: OnceLock<Reporter>,
    /// The last write failed and said so as a problem, which this store takes
    /// back when a write works.
    unsaved: AtomicBool,
}

struct Data {
    file: File,
    /// Counts changes; compared with `Inner::written`.
    version: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    version: u32,
    /// When the catalog was last noted ([`State::saw`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    saw: Option<Timestamp>,
    app: BTreeMap<String, Box<RawValue>>,
    /// The open ones in the order the person sees them, among the closed.
    spaces: Vec<SpaceRecord>,
}

#[derive(Debug, Serialize, Deserialize)]
struct SpaceRecord {
    id: String,
    contexts: Vec<String>,
    /// Since when a context of the space has been missing from the sources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    missing_since: Option<Timestamp>,
    /// When the person closed the space, which stays off the list until it is
    /// opened again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    closed: Option<Timestamp>,
    state: BTreeMap<String, Box<RawValue>>,
}

impl SpaceRecord {
    fn space(&self) -> Space {
        Space {
            id: self.id.clone(),
            name: self.contexts.join(" + "),
            contexts: self.contexts.clone(),
        }
    }

    /// Since when nobody can have used the space.
    fn away_since(&self) -> Option<Timestamp> {
        self.missing_since.into_iter().chain(self.closed).min()
    }
}

impl State {
    /// Reads the file at `path`, and drops the spaces that have been [`AWAY`]
    /// too long: here, before the webview reads any, so it never holds a
    /// space the store has dropped. A file that cannot be read as state is
    /// moved aside, so the app starts, with nothing remembered. `sections`
    /// are the features that keep state here.
    pub(crate) fn open(path: PathBuf, sections: &'static [Registered]) -> Self {
        Self::open_with(path, WRITE_DELAY, sections)
    }

    fn open_with(path: PathBuf, delay: Duration, sections: &'static [Registered]) -> Self {
        let mut file = read(&path);
        if let Some(saw) = file.saw {
            file.spaces.retain(|record| {
                record
                    .away_since()
                    .is_none_or(|since| saw.duration_since(since) < AWAY)
            });
        }
        let inner = Arc::new(Inner {
            path,
            sections,
            data: Mutex::new(Data { file, version: 0 }),
            written: Mutex::new(0),
            scheduled: AtomicBool::new(false),
            reporter: OnceLock::new(),
            unsaved: AtomicBool::new(false),
        });
        let (wake, woken) = mpsc::channel();
        let writer = Arc::clone(&inner);
        let scope = inject::Scope::current();
        #[expect(
            clippy::disallowed_methods,
            reason = "the state writer, a thread of a duty: a write runs under catch_unwind and a panic is told to the supervisor through `Reporter`, which lets the writer go on, or takes the fatal path once the state lock is poisoned"
        )]
        std::thread::Builder::new()
            .name("state-writer".into())
            .spawn(move || writer.write_after(delay, &woken, scope))
            .expect("the state writer thread starts");
        Self { inner, wake }
    }

    /// Everything the webview keeps, for its start.
    pub fn snapshot(&self) -> StateSnapshot {
        let data = self.inner.lock();
        let text = |values: &BTreeMap<String, Box<RawValue>>| -> HashMap<String, String> {
            values
                .iter()
                .map(|(key, value)| (key.clone(), value.get().to_owned()))
                .collect()
        };
        StateSnapshot {
            app: text(&data.file.app),
            spaces: data
                .file
                .spaces
                .iter()
                .map(|space| (space.id.clone(), text(&space.state)))
                .collect(),
        }
    }

    /// A space's section; none where it has none or it does not read back.
    pub(crate) fn section<S: Section>(&self, space: &str) -> S::Value {
        let data = self.inner.lock();
        data.file
            .spaces
            .iter()
            .find(|record| record.id == space)
            .map(|record| read_section::<S>(&record.state, Some(space)))
            .unwrap_or_default()
    }

    /// The contexts of the spaces, closed ones too, the namespaces they are
    /// on, and the namespaces and the names of the objects their sections and
    /// their recent editors name, as far as they read back.
    pub(crate) fn named(&self) -> Named {
        let data = self.inner.lock();
        let mut named = Named::default();
        for record in &data.file.spaces {
            named.contexts.extend(record.contexts.iter().cloned());
            let chosen = record
                .state
                .get(NAMESPACES)
                .and_then(|value| stored::<Vec<String>>(value, NAMESPACES_VERSION));
            named.namespaces.extend(chosen.into_iter().flatten());
            for section in self.inner.sections {
                if let Some(value) = record.state.get(section.key) {
                    (section.names)(value, &mut named);
                }
            }
            let recent = record
                .state
                .get(RECENT)
                .and_then(|value| stored::<Vec<Recent>>(value, RECENT_VERSION));
            for editor in recent.into_iter().flatten() {
                let compared = compared(&editor.uri);
                for uri in std::iter::once(&editor.uri).chain(&compared) {
                    if let Some((namespace, name)) = object_of(uri) {
                        named.namespaces.extend(namespace);
                        named.objects.insert(name);
                    }
                    named.namespaces.extend(list_scope(uri));
                }
            }
        }
        named
    }

    /// Replaces a space's section, unless the space is gone.
    pub(crate) fn set_section<S: Section>(
        &self,
        space: &str,
        value: &S::Value,
    ) -> Result<(), Error> {
        let value = serde_json::value::to_raw_value(value).expect("plain data serializes to JSON");
        let mut data = self.inner.lock();
        let record = data
            .file
            .spaces
            .iter_mut()
            .find(|record| record.id == space)
            .ok_or_else(|| Error::NoSpace(space.to_owned()))?;
        record.state.insert(S::KEY.to_owned(), value);
        self.changed(&mut data);
        Ok(())
    }

    /// Changes the section the app keeps, in its own scope, and stores it.
    pub(crate) fn update_app<S: Section, R>(&self, change: impl FnOnce(&mut S::Value) -> R) -> R {
        let mut data = self.inner.lock();
        let mut value = read_section::<S>(&data.file.app, None);
        let result = change(&mut value);
        let value = serde_json::value::to_raw_value(&value).expect("plain data serializes to JSON");
        data.file.app.insert(S::KEY.to_owned(), value);
        self.changed(&mut data);
        result
    }

    /// Stores the entries, and takes away the keys of those with no value, all or none.
    pub fn set(&self, entries: Vec<StateEntry>) -> Result<(), Error> {
        let mut parsed = Vec::with_capacity(entries.len());
        for StateEntry { space, key, value } in entries {
            if self.inner.sections.iter().any(|section| section.key == key) {
                return Err(Error::Reserved(key));
            }
            let value = value
                .map(|value| {
                    RawValue::from_string(value).map_err(|source| Error::NotJson {
                        key: key.clone(),
                        source,
                    })
                })
                .transpose()?;
            parsed.push((space, key, value));
        }
        let mut data = self.inner.lock();
        for (space, ..) in &parsed {
            if let Some(id) = space
                && !data.file.spaces.iter().any(|record| &record.id == id)
            {
                return Err(Error::NoSpace(id.clone()));
            }
        }
        for (space, key, value) in parsed {
            let values = match space {
                None => &mut data.file.app,
                Some(id) => {
                    let record = data.file.spaces.iter_mut().find(|r| r.id == id);
                    &mut record.expect("checked above").state
                }
            };
            match value {
                Some(value) => {
                    values.insert(key, value);
                }
                None => {
                    values.remove(&key);
                }
            }
        }
        self.changed(&mut data);
        Ok(())
    }

    /// The open spaces, in the order the person sees them.
    pub fn spaces(&self) -> Vec<Space> {
        self.inner
            .lock()
            .file
            .spaces
            .iter()
            .filter(|record| record.closed.is_none())
            .map(SpaceRecord::space)
            .collect()
    }

    /// The one-context space of `context`, added at the end of the list if it
    /// has none open: a closed one, with all it remembers, else a new one. The
    /// space's id is the context's name, which stays the same wherever its
    /// kubeconfig moves.
    pub fn open_space(&self, context: &str) -> Space {
        let mut data = self.inner.lock();
        let at = data
            .file
            .spaces
            .iter()
            .position(|record| record.contexts == [context]);
        let record = match at {
            Some(at) if data.file.spaces[at].closed.is_none() => {
                return data.file.spaces[at].space();
            }
            Some(at) => SpaceRecord {
                closed: None,
                ..data.file.spaces.remove(at)
            },
            None => SpaceRecord {
                id: context.to_owned(),
                contexts: vec![context.to_owned()],
                missing_since: None,
                closed: None,
                state: BTreeMap::new(),
            },
        };
        let space = record.space();
        data.file.spaces.push(record);
        self.changed(&mut data);
        space
    }

    /// Takes an open space off the list, as of `now`. Its state stays, and
    /// can still be changed.
    pub(crate) fn close_space(&self, space: &str, now: Timestamp) -> Result<(), Error> {
        let mut data = self.inner.lock();
        let record = data
            .file
            .spaces
            .iter_mut()
            .find(|record| record.id == space && record.closed.is_none())
            .ok_or_else(|| Error::NoSpace(space.to_owned()))?;
        record.closed = Some(now);
        self.changed(&mut data);
        Ok(())
    }

    /// Notes which contexts the sources list now, so that a space knows
    /// since when one of its contexts has been missing.
    pub fn saw(&self, contexts: &HashSet<String>, now: Timestamp) {
        let mut data = self.inner.lock();
        data.file.saw = Some(now);
        for record in &mut data.file.spaces {
            let missing = !record.contexts.iter().all(|c| contexts.contains(c));
            let since = match record.missing_since {
                Some(since) if missing => Some(since),
                _ if missing => Some(now),
                _ => None,
            };
            record.missing_since = since;
        }
        self.changed(&mut data);
    }

    /// Writes what changed since the last write, now.
    pub fn flush(&self) -> io::Result<()> {
        self.inner.write()
    }

    /// Tells `reporter` when a write of the writer thread panics, which the
    /// thread goes on after.
    pub(crate) fn report_to(&self, reporter: Reporter) {
        // Once: the core that opened the store is the one that reports.
        let _ = self.inner.reporter.set(reporter);
    }

    /// Whether the writer thread can go on after a panic: not once the state
    /// lock is poisoned, since nothing else saves.
    pub(crate) fn can_write(&self) -> bool {
        !self.inner.data.is_poisoned()
    }

    fn changed(&self, data: &mut Data) {
        data.version += 1;
        if !self.inner.scheduled.swap(true, Ordering::AcqRel) {
            // The writer thread lives as long as the store.
            let _ = self.wake.send(());
        }
    }
}

impl Inner {
    fn lock(&self) -> std::sync::MutexGuard<'_, Data> {
        self.data.lock().expect("state lock")
    }

    /// The writer thread: once woken, waits [`WRITE_DELAY`], then writes
    /// everything changed so far. Ends with the store. A write that panics
    /// is told to the reporter and leaves the changes for the next one.
    fn write_after(&self, delay: Duration, woken: &Receiver<()>, scope: inject::Scope) {
        while woken.recv().is_ok() {
            std::thread::sleep(delay);
            self.scheduled.store(false, Ordering::Release);
            let written = catch_unwind(AssertUnwindSafe(|| {
                scope.check("state writer");
                self.write()
            }));
            match written {
                Ok(Ok(())) => {
                    if self.unsaved.swap(false, Ordering::AcqRel) {
                        problems::clear(ErrorCode::StateUnsaved);
                    }
                }
                Ok(Err(error)) => {
                    tracing::error!(path = %self.path.display(), %error, "could not save the state");
                    self.unsaved.store(true, Ordering::Release);
                    problems::report(IpcError::new(
                        ErrorCode::StateUnsaved,
                        "Twigo could not save its state, so what you change is lost when it quits",
                    ));
                }
                Err(_) => {
                    if let Some(reporter) = self.reporter.get() {
                        reporter.panicked("state writer");
                    }
                }
            }
        }
    }

    fn write(&self) -> io::Result<()> {
        // Its number holds no invariant a panic could break.
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        let (version, json) = {
            let data = self.lock();
            if data.version == *written {
                return Ok(());
            }
            let json = serde_json::to_vec_pretty(&data.file).expect("the state serializes");
            (data.version, json)
        };
        twigo_policy::write_private(&self.path, &json)?;
        *written = version;
        Ok(())
    }
}

fn read_section<S: Section>(
    values: &BTreeMap<String, Box<RawValue>>,
    space: Option<&str>,
) -> S::Value {
    values
        .get(S::KEY)
        .map(|value| {
            serde_json::from_str(value.get()).unwrap_or_else(|error| {
                tracing::warn!(space, key = S::KEY, %error, "could not read a section from the state");
                S::Value::default()
            })
        })
        .unwrap_or_default()
}

fn read(path: &Path) -> File {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return File {
                version: VERSION,
                ..File::default()
            };
        }
        Err(error) => return set_aside(path, &error),
    };
    match serde_json::from_slice::<File>(&bytes) {
        Ok(file) if file.version == VERSION => file,
        Ok(file) => set_aside(path, &format!("version {}", file.version)),
        Err(error) => set_aside(path, &error),
    }
}

fn set_aside(path: &Path, reason: &dyn std::fmt::Display) -> File {
    crate::kept::set_aside(
        path,
        reason,
        IpcError::new(
            ErrorCode::StateSetAside,
            "Twigo could not read its saved state, so it started without it: the clusters you opened and your forwards are gone",
        ),
    );
    File {
        version: VERSION,
        ..File::default()
    }
}

impl From<&Error> for twigo_ipc::IpcError {
    fn from(error: &Error) -> Self {
        let code = match error {
            Error::NoSpace(_) => twigo_ipc::ErrorCode::SpaceNotFound,
            Error::Reserved(_) => twigo_ipc::ErrorCode::StateReserved,
            Error::NotJson { .. } => twigo_ipc::ErrorCode::StateNotJson,
        };
        Self::new(code, error.to_string())
    }
}
