//! The extensions of the person's folder (ARCHITECTURE 5.3): each folder in
//! `extensions` in the configuration directory, which the core reads as it
//! starts and follows after, and the set of those in use, which lists, open
//! objects and agents are given.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use semver::Version;
use tokio::sync::watch;
use twigo_extension::{Extension, Extensions, Fault};
use twigo_ipc::{ErrorCode, ExtensionFile, ExtensionKind, ExtensionPlace, IpcError};
use twigo_kube::files::{Follow, Read, Settling, Watch};
use twigo_kube::kubeconfig;
use twigo_panic::Reporter;

use crate::Core;
use crate::settings::{load, replace};
use crate::windows::{Follows, Unfollow, Window};

const FILE: &str = "extension.yaml";
const ICON: &str = "icon.svg";
const WATCH: &str = "extensions watch";

/// What the core holds of the extensions' folder, as last read.
pub(crate) struct UserExtensions {
    dir: PathBuf,
    set: watch::Sender<Arc<Extensions>>,
    wire: watch::Sender<twigo_ipc::Extensions>,
    /// By the folder's name.
    folders: Mutex<BTreeMap<String, Folder>>,
    /// What the watch could not see, as last logged.
    unseen: Mutex<Vec<(PathBuf, String)>>,
    watch: Mutex<Option<Watch>>,
}

/// What an `extension.yaml` gives.
type Given = Result<Arc<Extension>, Fault>;

#[derive(Default)]
struct Folder {
    path: PathBuf,
    /// How the reads of its `extension.yaml` settle.
    settling: Settling,
    /// The `extension.yaml` last parsed and what came of it, so that no text
    /// is parsed twice.
    parsed: Option<(Vec<u8>, Given)>,
    /// What it gives, none until a read of it is taken.
    taken: Option<Given>,
    icon: Option<String>,
}

impl UserExtensions {
    /// Reads the folders in `dir`, which need not exist.
    pub(crate) fn open(dir: PathBuf) -> Arc<Self> {
        // What the start finds is taken at once, whole or not.
        let folders = found(&dir)
            .unwrap_or_default()
            .into_iter()
            .map(|(name, path)| {
                let text = fs::read(path.join(FILE)).ok();
                let text = text.as_deref().map(String::from_utf8_lossy);
                let folder = Folder {
                    settling: Settling::taken(text.as_deref()),
                    path,
                    ..Folder::default()
                };
                (name, folder)
            })
            .collect();
        let extensions = Arc::new(Self {
            dir,
            set: watch::Sender::default(),
            wire: watch::Sender::default(),
            folders: Mutex::new(folders),
            unseen: Mutex::default(),
            watch: Mutex::default(),
        });
        extensions.read();
        extensions
    }

    /// Follows the folder from now on, in place of a watch before, which a
    /// panic ended; the watch's own panic goes to `reporter`.
    pub(crate) fn watch(self: &Arc<Self>, reporter: &Reporter) {
        let this = Arc::downgrade(self);
        let dir = self.dir.clone();
        let reporter = reporter.clone();
        let started = Watch::start(
            WATCH,
            move || follows(&dir),
            move |reading| {
                let Some(extensions) = this.upgrade() else {
                    return Read::Ended;
                };
                extensions.unseen(reading.unseen);
                extensions.read()
            },
            move || reporter.panicked(WATCH),
        );
        let watch = started
            .map(|(watch, _)| watch)
            .inspect_err(|error| {
                tracing::error!(path = %self.dir.display(), %error, "could not watch the extensions folder, so Twigo sees no change to it");
            })
            .ok();
        *self.watch.lock().expect("extensions watch lock") = watch;
    }

    /// The set in use, which changes as the extensions do.
    pub(crate) fn subscribe(&self) -> watch::Receiver<Arc<Extensions>> {
        self.set.subscribe()
    }

    /// The set in use now.
    pub(crate) fn current(&self) -> Arc<Extensions> {
        self.set.borrow().clone()
    }

    /// Reads every folder after a change, waiting out an `extension.yaml`
    /// that is not whole and a folder that is gone, as `settings.json` is
    /// waited out.
    fn read(&self) -> Read {
        let mut folders = self.folders.lock().unwrap_or_else(PoisonError::into_inner);
        let found = match found(&self.dir) {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(path = %self.dir.display(), %error, "could not read the extensions folder");
                self.publish(&folders);
                return Read::Taken;
            }
        };
        let found = BTreeMap::from_iter(found);
        let mut torn: Option<Duration> = None;
        folders.retain(|name, folder| {
            if found.contains_key(name) {
                return true;
            }
            if let Read::Torn(wait) = folder.settling.read(None, false) {
                torn = Some(torn.map_or(wait, |held| held.min(wait)));
                return true;
            }
            tracing::info!(path = %folder.path.display(), "an extension is gone");
            false
        });
        for (name, path) in found {
            let folder = folders.entry(name.clone()).or_insert_with(|| Folder {
                path,
                ..Folder::default()
            });
            if let Some(wait) = folder.read(&name) {
                torn = Some(torn.map_or(wait, |held| held.min(wait)));
            }
        }
        self.publish(&folders);
        torn.map_or(Read::Taken, Read::Torn)
    }

    fn publish(&self, folders: &BTreeMap<String, Folder>) {
        let set = Extensions::new(
            folders
                .values()
                .filter_map(|folder| folder.taken.as_ref()?.as_ref().ok().cloned()),
        );
        self.set.send_if_modified(|held| {
            let changed = **held != set;
            if changed {
                *held = Arc::new(set);
            }
            changed
        });
        let wire = twigo_ipc::Extensions {
            folder: kubeconfig::named(std::env::home_dir().as_deref(), &self.dir),
            installed: folders
                .iter()
                .filter_map(|(name, folder)| folder.wire(name))
                .collect(),
        };
        self.wire.send_if_modified(|held| replace(held, wire));
    }

    fn unseen(&self, unseen: &[(PathBuf, String)]) {
        let mut held = self.unseen.lock().unwrap_or_else(PoisonError::into_inner);
        if *held == unseen {
            return;
        }
        for (path, why) in unseen {
            tracing::error!(path = %path.display(), why, "Twigo cannot watch a directory of an extension, so it sees no change in it");
        }
        if unseen.is_empty() {
            tracing::info!(path = %self.dir.display(), "Twigo watches the extensions again");
        }
        *held = unseen.to_vec();
    }

    /// What Reveal shows: the folder of the extension of `name`, or with none
    /// the folder that holds them all, made where it does not exist.
    fn to_reveal(&self, name: Option<&str>) -> Result<PathBuf, IpcError> {
        let unrevealed = |why| IpcError::new(ErrorCode::FileUnrevealed, why);
        match name {
            Some(name) => self
                .folders
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(name)
                .map(|folder| folder.path.clone())
                .ok_or_else(|| unrevealed(format!("there is no extension named {name}"))),
            None => fs::create_dir_all(&self.dir)
                .map(|()| self.dir.clone())
                .map_err(|error| unrevealed(format!("could not make the folder: {error}"))),
        }
    }
}

impl Folder {
    /// Reads the folder's files and takes what they say, but for an
    /// `extension.yaml` that is not whole yet, for which it answers how long
    /// to wait before it reads it again.
    fn read(&mut self, name: &str) -> Option<Duration> {
        self.icon = fs::read_to_string(self.path.join(ICON)).ok();
        let (settled, found) = match load(&self.path.join(FILE)) {
            Ok(Some(bytes)) => {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let found = self.parse(name, bytes);
                (self.settling.read(Some(&text), found.is_ok()), found)
            }
            Ok(None) => (
                self.settling.read(None, false),
                Err(refused("has no extension.yaml".to_owned())),
            ),
            Err(why) => (
                self.settling.read(None, false),
                Err(refused(format!("extension.yaml cannot be read ({why})"))),
            ),
        };
        if let Read::Torn(wait) = settled {
            return Some(wait);
        }
        self.log(&found);
        self.taken = Some(found);
        None
    }

    fn parse(&mut self, name: &str, bytes: Vec<u8>) -> Given {
        if let Some((parsed, found)) = &self.parsed
            && *parsed == bytes
        {
            return found.clone();
        }
        let twigo = Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo's version is semver");
        let found = std::str::from_utf8(&bytes)
            .map_err(|_| refused("extension.yaml is not UTF-8".to_owned()))
            .and_then(|text| Extension::read(name, text, &twigo).map(Arc::new));
        self.parsed = Some((bytes, found.clone()));
        found
    }

    /// Logs an extension taken into use or refused, where that is not what it
    /// was.
    fn log(&self, next: &Given) {
        let path = self.path.display();
        match (&self.taken, next) {
            (Some(Ok(held)), Ok(next)) if Arc::ptr_eq(held, next) => {}
            (Some(Err(held)), Err(next)) if held == next => {}
            (_, Ok(_)) => tracing::info!(%path, "took an extension into use"),
            (_, Err(fault)) => {
                tracing::warn!(%path, at = fault.at.as_deref(), "refused an extension");
            }
        }
    }

    fn wire(&self, name: &str) -> Option<twigo_ipc::Extension> {
        let file = match self.taken.as_ref()? {
            Ok(extension) => ExtensionFile::Used {
                title: extension.title.clone(),
                version: extension.version.to_string(),
                summary: extension.summary.clone(),
                homepage: extension.homepage.clone(),
                kinds: extension
                    .kinds
                    .iter()
                    .map(|kind| ExtensionKind {
                        group: kind.group.clone(),
                        kind: kind.kind.clone(),
                        resource: kind.resource.clone(),
                        place: kind.place.as_ref().map(|place| ExtensionPlace {
                            group: place.group.clone(),
                            title: place.title.clone(),
                        }),
                    })
                    .collect(),
            },
            Err(fault) => ExtensionFile::Refused {
                at: fault.at.clone(),
                message: fault.message.clone(),
            },
        };
        Some(twigo_ipc::Extension {
            name: name.to_owned(),
            icon: self.icon.clone(),
            file,
        })
    }
}

fn refused(message: String) -> Fault {
    Fault { at: None, message }
}

/// What the watch follows: the folder for its entries, and the two files of
/// each entry.
fn follows(dir: &Path) -> Vec<Follow> {
    let files = found(dir)
        .unwrap_or_default()
        .into_iter()
        .flat_map(|(_, path)| [path.join(FILE), path.join(ICON)])
        .map(Follow::File);
    std::iter::once(Follow::Entries(dir.to_owned()))
        .chain(files)
        .collect()
}

/// The entries of `dir` that are or may become extensions: folders, links to
/// folders and links whose end is not there, whose names begin with no dot;
/// none where `dir` does not exist.
fn found(dir: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    let entries = match fs::read_dir(dir) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let path = entry.path();
        if !name.starts_with('.') && (path.is_dir() || path.is_symlink() && !path.exists()) {
            found.push((name, path));
        }
    }
    Ok(found)
}

impl Core {
    /// The extensions installed, by name; then `send` gets them again at each
    /// change, until it says the page is gone. Async, as it spawns.
    pub async fn follow_extensions(
        &self,
        window: &Window,
        mut send: impl FnMut(twigo_ipc::Extensions) -> bool + Send + 'static,
    ) -> twigo_ipc::Extensions {
        let turn = window.id().turn();
        let mut extensions = self.extensions.wire.subscribe();
        let current = extensions.borrow_and_update().clone();
        let follower = async move {
            while extensions.changed().await.is_ok() {
                let installed = extensions.borrow_and_update().clone();
                if !send(installed) {
                    return;
                }
            }
        };
        window.follow(Follows::Extensions, Unfollow::spawn(turn, follower));
        current
    }

    /// What Reveal shows of the extensions: the folder of the one of `name`,
    /// or with none the folder that holds them all, made where it does not
    /// exist.
    pub fn extensions_to_reveal(&self, name: Option<&str>) -> Result<PathBuf, IpcError> {
        self.extensions.to_reveal(name)
    }
}
