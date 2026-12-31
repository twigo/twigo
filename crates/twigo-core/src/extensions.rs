//! The extensions (ARCHITECTURE 5.3): each folder in `extensions` in the
//! configuration directory, which the core reads as it starts and follows
//! after, and those the person installed from the store. The set of those in
//! use, which lists, open objects and agents are given, is both, a folder of
//! theirs in the place of an installed one of its name.

mod preview;
mod store;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::watch;
use twigo_extension::{Extension, Extensions, Fault};
use twigo_ipc::{
    ErrorCode, ExtensionAbout, ExtensionAction, ExtensionFile, ExtensionKind, ExtensionPlace,
    IpcError, OfferedExtension,
};
use twigo_kube::client::ProxyEnv;
use twigo_kube::files::{Follow, Read, Settling, Watch};
use twigo_kube::kubeconfig;
use twigo_panic::Reporter;

use self::store::{Installed, Offer};
use crate::Core;
use crate::follow::follow_value;
use crate::settings::{load, replace};
use crate::windows::{Follows, Window};

const FILE: &str = "extension.yaml";
const ICON: &str = "icon.svg";
const WATCH: &str = "extensions watch";

/// What the core holds of the extensions.
pub(crate) struct UserExtensions {
    dir: PathBuf,
    /// `extensions.json`, which only Twigo writes, so nothing watches it.
    kept: PathBuf,
    set: watch::Sender<Arc<Extensions>>,
    wire: watch::Sender<twigo_ipc::Extensions>,
    held: Mutex<Held>,
    index: store::Reader,
    /// What the watch could not see, as last logged.
    unseen: Mutex<Vec<(PathBuf, String)>>,
    watch: Mutex<Option<Watch>>,
}

#[derive(Default)]
struct Held {
    /// By the folder's name, as last read.
    folders: BTreeMap<String, Folder>,
    /// By name, as `extensions.json` holds them.
    installed: BTreeMap<String, Installed>,
    /// What the store offers, none until its index was read.
    offered: Option<BTreeMap<String, Offer>>,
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
    /// Reads the folders in `dir`, which need not exist, and the installed
    /// extensions that `kept` holds.
    pub(crate) fn open(dir: PathBuf, kept: PathBuf) -> Arc<Self> {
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
        let held = Held {
            folders,
            installed: store::installed(&kept),
            offered: None,
        };
        let extensions = Arc::new(Self {
            dir,
            kept,
            set: watch::Sender::default(),
            wire: watch::Sender::default(),
            held: Mutex::new(held),
            index: store::Reader::default(),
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
        let mut held = self.held();
        let found = match found(&self.dir) {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(path = %self.dir.display(), %error, "could not read the extensions folder");
                self.publish(&held);
                return Read::Taken;
            }
        };
        let mut all = Read::Taken;
        held.folders.retain(|name, folder| {
            if found.contains_key(name) {
                return true;
            }
            let gone = folder.settling.read(None, false);
            if let Read::Torn(_) = gone {
                all = all.and(gone);
                return true;
            }
            tracing::info!(path = %folder.path.display(), "an extension is gone");
            false
        });
        for (name, path) in found {
            let folder = held.folders.entry(name.clone()).or_insert_with(|| Folder {
                path,
                ..Folder::default()
            });
            all = all.and(folder.read(&name));
        }
        self.publish(&held);
        all
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn publish(&self, held: &Held) {
        let installed = held.installed.iter().filter(|(name, _)| {
            let folder = held.folders.get(*name);
            folder.is_none_or(|folder| folder.taken.is_none())
        });
        let theirs = held
            .folders
            .values()
            .filter_map(|folder| folder.taken.as_ref());
        let given = installed.clone().map(|(_, installed)| &installed.given);
        let set = Extensions::new(
            theirs
                .chain(given)
                .filter_map(|given| given.as_ref().ok().cloned()),
        );
        let changed = self.set.send_if_modified(|held| {
            let changed = **held != set;
            if changed {
                *held = Arc::new(set);
            }
            changed
        });
        let installed = installed.map(|(name, installed)| {
            let extension = twigo_ipc::Extension {
                name: name.clone(),
                icon: installed.entry.icon.clone(),
                own: false,
                file: file(&installed.given),
            };
            (name, extension)
        });
        let theirs = held
            .folders
            .iter()
            .filter_map(|(name, folder)| Some((name, folder.wire(name)?)));
        let by_name: BTreeMap<_, _> = installed.chain(theirs).collect();
        let offered = held.offered.as_ref().map(|offered| {
            let offers = offered.iter().map(|(name, offer)| OfferedExtension {
                name: name.clone(),
                icon: offer.entry.icon.clone(),
                about: about(&offer.extension),
            });
            offers.collect()
        });
        let wire = twigo_ipc::Extensions {
            folder: kubeconfig::named(std::env::home_dir().as_deref(), &self.dir),
            installed: by_name.into_values().collect(),
            offered,
        };
        // Said again where only an expression changed, since what a page previews changed with it.
        self.wire
            .send_if_modified(|held| replace(held, wire) || changed);
    }

    /// Reads the store's index, unless it was read within the hour, and offers
    /// what it holds.
    async fn refresh(&self, env: &ProxyEnv) -> Result<(), IpcError> {
        let offer = |offered| {
            let mut held = self.held();
            held.offered = Some(offered);
            self.publish(&held);
        };
        self.index.read(env, offer).await
    }

    /// Installs the offered extension of `name`, in place of the installed one.
    fn install(&self, name: &str) -> Result<(), IpcError> {
        let mut held = self.held();
        let offer = held
            .offered
            .as_ref()
            .and_then(|offered| offered.get(name))
            .ok_or_else(|| not_found(format!("the store offers no extension named {name}")))?;
        // What did not change stays the same extension to all that hold it.
        let given = match held.installed.get(name) {
            Some(installed) if installed.entry.extension == offer.entry.extension => {
                installed.given.clone()
            }
            _ => Ok(Arc::clone(&offer.extension)),
        };
        let entry = Arc::clone(&offer.entry);
        let mut installed = held.installed.clone();
        installed.insert(name.to_owned(), Installed { entry, given });
        self.keep(&mut held, installed)
    }

    /// Removes the installed extension of `name`.
    fn remove(&self, name: &str) -> Result<(), IpcError> {
        let mut held = self.held();
        let mut installed = held.installed.clone();
        if installed.remove(name).is_none() {
            return Err(not_found(format!(
                "no extension named {name} is installed from the store"
            )));
        }
        self.keep(&mut held, installed)
    }

    /// Holds `installed` once the file does.
    fn keep(
        &self,
        held: &mut Held,
        installed: BTreeMap<String, Installed>,
    ) -> Result<(), IpcError> {
        store::save(&self.kept, &installed)?;
        held.installed = installed;
        self.publish(held);
        Ok(())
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
                .held()
                .folders
                .get(name)
                .map(|folder| folder.path.clone())
                .ok_or_else(|| {
                    unrevealed(format!("there is no folder of an extension named {name}"))
                }),
            None => fs::create_dir_all(&self.dir)
                .map(|()| self.dir.clone())
                .map_err(|error| unrevealed(format!("could not make the folder: {error}"))),
        }
    }
}

impl Folder {
    /// Reads the folder's files and takes what they say, but for an
    /// `extension.yaml` that is not whole yet.
    fn read(&mut self, name: &str) -> Read {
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
        if settled == Read::Taken {
            self.log(&found);
            self.taken = Some(found);
        }
        settled
    }

    fn parse(&mut self, name: &str, bytes: Vec<u8>) -> Given {
        if let Some((parsed, found)) = &self.parsed
            && *parsed == bytes
        {
            return found.clone();
        }
        let found = std::str::from_utf8(&bytes)
            .map_err(|_| refused("extension.yaml is not UTF-8".to_owned()))
            .and_then(|text| Extension::read(name, text).map(Arc::new));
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
        Some(twigo_ipc::Extension {
            name: name.to_owned(),
            icon: self.icon.clone(),
            own: true,
            file: file(self.taken.as_ref()?),
        })
    }
}

fn file(given: &Given) -> ExtensionFile {
    match given {
        Ok(extension) => ExtensionFile::Used(about(extension)),
        Err(fault) => ExtensionFile::Refused {
            at: fault.at.clone(),
            message: fault.message.clone(),
        },
    }
}

fn about(extension: &Extension) -> ExtensionAbout {
    let kinds = extension.kinds.iter().map(|kind| ExtensionKind {
        group: kind.group.clone(),
        kind: kind.kind.clone(),
        resource: kind.resource.clone(),
        place: kind.place.as_ref().map(|place| ExtensionPlace {
            group: place.group.clone(),
            title: place.title.clone(),
        }),
        actions: kind
            .actions
            .iter()
            .map(|action| ExtensionAction {
                name: action.name.clone(),
                title: action.title.clone(),
                icon: action.icon,
                pinned: action.pinned,
                many: action.many,
                asks: action.asks(),
                writes: action.writes.clone(),
            })
            .collect(),
    });
    ExtensionAbout {
        title: extension.title.clone(),
        version: extension.version.to_string(),
        summary: extension.summary.clone(),
        homepage: extension.homepage.clone(),
        kinds: kinds.collect(),
    }
}

fn not_found(why: String) -> IpcError {
    IpcError::new(ErrorCode::ExtensionsNotFound, why)
}

fn refused(message: String) -> Fault {
    Fault { at: None, message }
}

/// What the watch follows: the folder for its entries, and the two files of
/// each entry.
fn follows(dir: &Path) -> Vec<Follow> {
    let files = found(dir)
        .unwrap_or_default()
        .into_values()
        .flat_map(|path| [path.join(FILE), path.join(ICON)])
        .map(Follow::File);
    std::iter::once(Follow::Entries(dir.to_owned()))
        .chain(files)
        .collect()
}

/// The entries of `dir` that are or may become extensions: folders, links to
/// folders and links whose end is not there, whose names begin with no dot;
/// none where `dir` does not exist.
fn found(dir: &Path) -> io::Result<BTreeMap<String, PathBuf>> {
    let mut found = BTreeMap::new();
    let entries = match fs::read_dir(dir) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(found),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let path = entry.path();
        if !name.starts_with('.') && (path.is_dir() || path.is_symlink() && !path.exists()) {
            found.insert(name, path);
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
        send: impl FnMut(twigo_ipc::Extensions) -> bool + Send + 'static,
    ) -> twigo_ipc::Extensions {
        let wire = self.extensions.wire.subscribe();
        let kind = Follows::Extensions;
        follow_value(window, kind, wire, twigo_ipc::Extensions::clone, send).await
    }

    /// What Reveal shows of the extensions: the folder of the one of `name`,
    /// or with none the folder that holds them all, made where it does not
    /// exist.
    pub fn extensions_to_reveal(&self, name: Option<&str>) -> Result<PathBuf, IpcError> {
        self.extensions.to_reveal(name)
    }

    /// Reads the store's index from `url` in place of its own address, for
    /// development and tests; once, and before the first read.
    pub fn set_extensions_index(&self, url: String) {
        self.extensions.index.replace(url);
    }

    /// Reads the store's index, unless it was read within the hour, and offers
    /// the extensions it holds.
    pub async fn extensions_refresh(&self) -> Result<(), IpcError> {
        let env = self.login_proxy().await;
        self.extensions.refresh(&env).await
    }

    /// Installs the extension of `name` that the store offers, or takes the
    /// offered one in place of the installed.
    pub async fn extension_install(&self, name: String) -> Result<(), IpcError> {
        let extensions = Arc::clone(&self.extensions);
        twigo_panic::blocking(move || extensions.install(&name)).await
    }

    /// Removes the extension of `name` that the person installed.
    pub async fn extension_remove(&self, name: String) -> Result<(), IpcError> {
        let extensions = Arc::clone(&self.extensions);
        twigo_panic::blocking(move || extensions.remove(&name)).await
    }
}
