//! The files a person writes beside Twigo's own (ARCHITECTURE 4.8, 5.2):
//! `settings.json` and `keybindings.json` in the person's configuration
//! directory, which the core reads as it starts and follows after, and
//! saves only as the app's editor asks; and the schema the editor checks
//! `settings.json` against.

mod jsonc;
mod keybindings;
mod layers;
#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use aws_lc_rs::digest::{SHA256, digest};
use tokio::sync::watch;
use twigo_ipc::{
    ColorTheme, ErrorCode, FileVersion, IpcError, KeybindingsFile, SaveUserFile, Settings,
    UserFile, UserFileSaved, UserFileText,
};
use twigo_kube::files::{self, Read, Settling, Watch};
use twigo_log::problems;
use twigo_panic::Reporter;

use crate::Core;
use crate::windows::{Follows, Unfollow, Window};
pub(crate) use layers::{ForContext, Layers};

const FILES: [UserFile; 2] = [UserFile::Settings, UserFile::Keybindings];

/// What the core holds of the two files, as last read.
pub(crate) struct UserFiles {
    dir: PathBuf,
    settings_text: watch::Sender<Option<Content>>,
    keybindings_text: watch::Sender<Option<Content>>,
    layers: watch::Sender<Layers>,
    keybindings: watch::Sender<KeybindingsFile>,
    /// The problems it last reported, so that it logs each change once.
    reported: Mutex<Problems>,
    /// The files the watch could not see, as last logged.
    unseen: Mutex<Vec<(PathBuf, String)>>,
    watch: Mutex<Option<Watch>>,
    /// How the watch's reads of each file settle, from what `open` took, and
    /// afresh after a panic under its lock, which may have left it half
    /// changed. A read holds the lock from the bytes it reads to the texts
    /// it sends, and a save from the version it checks to the text it sends,
    /// so a save replaces the version it checks, and a read after it sends
    /// any bytes but those it wrote. A save, which changes none of it, takes
    /// it as it is after a panic and leaves the poison to the next read.
    settling: Mutex<[Settling; 2]>,
}

#[derive(Debug, Clone, PartialEq)]
struct Content {
    text: String,
    version: FileVersion,
}

impl Content {
    fn of(bytes: Vec<u8>) -> Self {
        Self {
            version: version(&bytes),
            text: jsonc::text(&bytes),
        }
    }
}

#[derive(Debug, Default, PartialEq)]
struct Problems {
    unreadable: Option<IpcError>,
    invalid: Option<IpcError>,
}

impl UserFiles {
    /// Reads the files in `dir`, which need not exist.
    pub(crate) fn open(dir: PathBuf) -> Arc<Self> {
        let reads = FILES.map(|file| load(&dir.join(name(file))));
        let settling = reads.each_ref().map(|read| match read {
            Ok(found) => Settling::taken(found.as_deref().map(jsonc::text).as_deref()),
            Err(_) => {
                let mut settling = Settling::default();
                settling.unread();
                settling
            }
        });
        let files = Arc::new(Self {
            dir,
            settings_text: watch::Sender::new(None),
            keybindings_text: watch::Sender::new(None),
            layers: watch::Sender::new(Layers::default()),
            keybindings: watch::Sender::new(KeybindingsFile {
                version: None,
                rules: Vec::new(),
                problems: Vec::new(),
                left_out: 0,
            }),
            reported: Mutex::default(),
            unseen: Mutex::default(),
            watch: Mutex::default(),
            settling: Mutex::new(settling),
        });
        for (file, read) in FILES.into_iter().zip(reads) {
            files.take(file, read);
        }
        files
    }

    /// Follows the files from now on, in place of a watch before, which a
    /// panic ended; the watch's own panic goes to `reporter`.
    pub(crate) fn watch(self: &Arc<Self>, reporter: &Reporter) {
        let this = Arc::downgrade(self);
        let reporter = reporter.clone();
        let started = Watch::start(
            "settings watch",
            files::fixed(FILES.map(|file| self.path(file)).to_vec()),
            move |reading| {
                let Some(files) = this.upgrade() else {
                    return Read::Ended;
                };
                files.unseen(reading.unseen);
                files.read()
            },
            move || reporter.panicked("settings watch"),
        );
        let watch = started
            .map(|(watch, _)| watch)
            .inspect_err(|error| {
                tracing::error!(path = %self.dir.display(), %error, "could not watch the settings files, so Twigo sees no change to them");
            })
            .ok();
        *self.watch.lock().expect("settings watch lock") = watch;
    }

    /// Reads both files after a change, and takes at once each read that
    /// parses to a value or cannot read its file: one that does not parse to
    /// a value, as a write in place caught halfway may be empty, cut after a
    /// leading comment or cut anywhere else, waits for the next read and is
    /// taken once it reads the same again, and a file that is not there, as
    /// a writer that deletes it and writes it again leaves it between the
    /// two, and such a text after it, no sooner than 2 s after a read first
    /// found it missing or could not read it; either is taken at once where
    /// it reads as last taken.
    fn read(&self) -> Read {
        let mut settling = self.settling.lock().unwrap_or_else(|poisoned| {
            self.settling.clear_poison();
            let mut settling = poisoned.into_inner();
            *settling = Default::default();
            settling
        });
        let mut torn: Option<Duration> = None;
        for (file, settling) in FILES.into_iter().zip(settling.iter_mut()) {
            let read = load(&self.path(file));
            let settled = match &read {
                Ok(Some(bytes)) => {
                    let text = jsonc::text(bytes);
                    let whole = matches!(jsonc::parse(&text), Ok(Some(_)));
                    settling.read(Some(&text), whole)
                }
                Ok(None) => settling.read(None, false),
                Err(_) => settling.unread(),
            };
            if let Read::Torn(wait) = settled {
                torn = Some(torn.map_or(wait, |held| held.min(wait)));
                continue;
            }
            self.take(file, read);
        }
        torn.map_or(Read::Taken, Read::Torn)
    }

    pub(crate) fn for_context(&self, context: &str) -> ForContext {
        self.layers.borrow().for_context(context)
    }

    fn path(&self, file: UserFile) -> PathBuf {
        self.dir.join(name(file))
    }

    fn text(&self, file: UserFile) -> &watch::Sender<Option<Content>> {
        match file {
            UserFile::Settings => &self.settings_text,
            UserFile::Keybindings => &self.keybindings_text,
        }
    }

    /// Takes what a read of `file` found: its bytes, none while it does not
    /// exist, or why it could not be read, which leaves its text as it was.
    fn take(&self, file: UserFile, read: Result<Option<Vec<u8>>, Unread>) {
        let read = read.map(|bytes| bytes.map(Content::of));
        match file {
            UserFile::Settings => self.take_settings(&read),
            UserFile::Keybindings => self.take_keybindings(&read),
        }
        if let Ok(content) = read {
            self.text(file)
                .send_if_modified(|held| replace(held, content));
        }
    }

    fn take_settings(&self, read: &Result<Option<Content>, Unread>) {
        let (layers, problems) = match read {
            Ok(Some(Content { text, .. })) => {
                let places = jsonc::Places::of(text);
                match layers::read(text) {
                    Ok((layers, faults)) => (
                        Some(layers),
                        Problems {
                            unreadable: None,
                            invalid: layers::invalid(&faults, &places),
                        },
                    ),
                    Err(unreadable) => (
                        None,
                        Problems {
                            unreadable: Some(unreadable.problem(&places)),
                            invalid: None,
                        },
                    ),
                }
            }
            Ok(None) => (Some(Layers::default()), Problems::default()),
            Err(why) => (
                None,
                Problems {
                    unreadable: Some(layers::unreadable(&format!("cannot be read ({why})"))),
                    invalid: None,
                },
            ),
        };
        self.layers.send_if_modified(|held| {
            let next = layers.unwrap_or_else(|| held.closed());
            replace(held, next)
        });
        self.tell(problems);
    }

    fn take_keybindings(&self, read: &Result<Option<Content>, Unread>) {
        let (version, (rules, problems, left_out)) = match read {
            Ok(Some(Content { text, version })) => (Some(*version), keybindings::read(text)),
            Ok(None) => (None, (Vec::new(), Vec::new(), 0)),
            Err(why) => (None, (Vec::new(), vec![keybindings::unread(why)], 0)),
        };
        let next = KeybindingsFile {
            version,
            rules,
            problems,
            left_out,
        };
        self.keybindings
            .send_if_modified(|held| replace(held, next));
    }

    /// Puts the problems on the run's list and takes off what no longer
    /// holds, at every take, which changes nothing where the list already
    /// agrees, so that a panic between the list and `reported` leaves the
    /// list wrong only until the next take; logs only what changed.
    fn tell(&self, next: Problems) {
        let mut reported = self.reported.lock().unwrap_or_else(PoisonError::into_inner);
        let path = self.path(UserFile::Settings);
        for (code, held, told) in [
            (
                ErrorCode::SettingsUnreadable,
                &reported.unreadable,
                &next.unreadable,
            ),
            (ErrorCode::SettingsInvalid, &reported.invalid, &next.invalid),
        ] {
            let changed = held != told;
            match told {
                Some(problem) => {
                    if changed {
                        tracing::warn!(path = %path.display(), "{}", problem.message);
                    }
                    problems::report(problem.clone());
                }
                None => {
                    if changed {
                        tracing::info!(path = %path.display(), %code, "a problem of settings.json no longer holds");
                    }
                    problems::clear(code);
                }
            }
        }
        *reported = next;
    }

    fn unseen(&self, unseen: &[(PathBuf, String)]) {
        let mut held = self.unseen.lock().unwrap_or_else(PoisonError::into_inner);
        if *held == unseen {
            return;
        }
        for (path, why) in unseen {
            tracing::error!(path = %path.display(), why, "Twigo cannot watch the directory of a settings file, so it sees no change to it");
        }
        if unseen.is_empty() {
            tracing::info!(path = %self.dir.display(), "Twigo watches the settings files again");
        }
        *held = unseen.to_vec();
    }

    /// Writes the editor's text, after the byte order mark the file began
    /// with, which the editor's text never has, and sends it as the file's
    /// text.
    fn save(&self, request: SaveUserFile) -> Result<UserFileSaved, IpcError> {
        let SaveUserFile { file, text, base } = request;
        let _settling = self.settling.lock().unwrap_or_else(PoisonError::into_inner);
        let unsaved = |error: io::Error| {
            IpcError::new(
                ErrorCode::UserFileUnsaved,
                format!("could not save {}: {error}", name(file)),
            )
        };
        fs::create_dir_all(&self.dir).map_err(unsaved)?;
        let target = files::linked_end(&self.path(file)).map_err(unsaved)?;
        let on_disk = bytes(&target).map_err(unsaved)?;
        if on_disk.as_deref().map(version) != base {
            return Err(IpcError::new(
                ErrorCode::UserFileChanged,
                format!(
                    "{} changed on disk since the editor read it, so Twigo saved nothing over it",
                    name(file)
                ),
            ));
        }
        let bytes = match on_disk {
            Some(on_disk) if on_disk.starts_with(jsonc::BYTE_ORDER_MARK) => {
                [jsonc::BYTE_ORDER_MARK, text.as_bytes()].concat()
            }
            _ => text.into_bytes(),
        };
        files::replace(&target, &bytes).map_err(unsaved)?;
        let written = Content::of(bytes);
        let version = written.version;
        self.text(file)
            .send_if_modified(|held| replace(held, Some(written)));
        Ok(UserFileSaved { version })
    }

    /// What Reveal shows: the file, or the closest directory above it while
    /// it does not exist.
    fn to_reveal(&self, file: UserFile) -> PathBuf {
        let path = self.path(file);
        path.ancestors()
            .find(|found| found.exists())
            .unwrap_or(&path)
            .to_owned()
    }
}

/// Where the settings files live: `twigo` in the person's configuration
/// directory, `$XDG_CONFIG_HOME` where it is an absolute path and `~/.config`
/// otherwise, on macOS as on Linux, so one dotfiles tree serves both. None
/// where no home is known.
pub fn config_dir() -> Option<PathBuf> {
    config_dir_of(std::env::var_os("XDG_CONFIG_HOME"), std::env::home_dir())
}

fn config_dir_of(xdg: Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
    let base = match xdg.map(PathBuf::from) {
        Some(xdg) if xdg.is_absolute() => xdg,
        _ => home?.join(".config"),
    };
    Some(base.join("twigo"))
}

fn name(file: UserFile) -> &'static str {
    match file {
        UserFile::Settings => "settings.json",
        UserFile::Keybindings => "keybindings.json",
    }
}

/// Why a file that is there could not be read.
#[derive(Debug)]
pub(crate) enum Unread {
    /// A symbolic link on the way to it names nothing, as dotfiles that are
    /// not mounted or are checked out halfway leave it.
    LinkEnd,
    Io(ErrorKind),
}

impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unread::LinkEnd => f.write_str("the end of a link to it is missing"),
            Unread::Io(kind) => kind.fmt(f),
        }
    }
}

/// A user file's bytes, none where there is no file, or why it could not
/// be read.
pub(crate) fn load(path: &Path) -> Result<Option<Vec<u8>>, Unread> {
    match bytes(path) {
        Ok(None) if dangles(path) => Err(Unread::LinkEnd),
        read => read.map_err(|error| Unread::Io(error.kind())),
    }
}

fn bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether the closest entry on the way to `path` that exists is a link
/// whose end does not.
fn dangles(path: &Path) -> bool {
    path.ancestors()
        .find_map(|entry| Some((entry, fs::symlink_metadata(entry).ok()?)))
        .is_some_and(|(entry, found)| found.is_symlink() && fs::metadata(entry).is_err())
}

fn version(bytes: &[u8]) -> FileVersion {
    FileVersion::new(
        digest(&SHA256, bytes)
            .as_ref()
            .try_into()
            .expect("SHA-256 is 32 bytes"),
    )
}

fn text_of(content: &Option<Content>) -> UserFileText {
    let (text, version) = match content {
        Some(Content { text, version }) => (Some(text.clone()), Some(*version)),
        None => (None, None),
    };
    UserFileText { text, version }
}

/// Puts `next` in `held`, and says whether it changed it.
pub(crate) fn replace<T: PartialEq>(held: &mut T, next: T) -> bool {
    if *held == next {
        return false;
    }
    *held = next;
    true
}

impl Core {
    /// A user file's text as the editor's model holds it; then `send` gets it
    /// again whenever its bytes change, until it says the page is gone.
    /// Async, as it spawns.
    pub async fn follow_user_file(
        &self,
        window: &Window,
        file: UserFile,
        mut send: impl FnMut(UserFileText) -> bool + Send + 'static,
    ) -> UserFileText {
        let turn = window.id().turn();
        let mut texts = self.user_files.text(file).subscribe();
        let current = text_of(&texts.borrow_and_update());
        let follower = async move {
            while texts.changed().await.is_ok() {
                if !send(text_of(&texts.borrow_and_update())) {
                    return;
                }
            }
        };
        window.follow(Follows::UserFile(file), Unfollow::spawn(turn, follower));
        current
    }

    /// Writes the app's editor's text of a user file, refused when the file
    /// on disk is no longer the one it was edited from. What the file then
    /// sets comes from the watch, which reads it as any change.
    pub async fn user_file_save(&self, request: SaveUserFile) -> Result<UserFileSaved, IpcError> {
        let files = Arc::clone(&self.user_files);
        twigo_panic::blocking(move || files.save(request)).await
    }

    /// What Reveal shows of a user file: the file, or the closest directory
    /// above it while the file does not exist.
    pub fn user_file_to_reveal(&self, file: UserFile) -> PathBuf {
        self.user_files.to_reveal(file)
    }

    /// The settings as `settings.json` sets them, without its `[context:…]`
    /// sections; then `send` gets them again at each change, until it says
    /// the page is gone. Async, as it spawns.
    pub async fn follow_settings(
        &self,
        window: &Window,
        mut send: impl FnMut(Settings) -> bool + Send + 'static,
    ) -> Settings {
        let turn = window.id().turn();
        let mut layers = self.user_files.layers.subscribe();
        let current = layers.borrow_and_update().top.clone();
        let mut sent = current.clone();
        let follower = async move {
            while layers.changed().await.is_ok() {
                let top = layers.borrow_and_update().top.clone();
                if top != sent {
                    if !send(top.clone()) {
                        return;
                    }
                    sent = top;
                }
            }
        };
        window.follow(Follows::Settings, Unfollow::spawn(turn, follower));
        current
    }

    /// The rules of `keybindings.json` Rust could read, with what it could
    /// not; then `send` gets them again at each change, until it says the
    /// page is gone. Async, as it spawns.
    pub async fn follow_keybindings(
        &self,
        window: &Window,
        mut send: impl FnMut(KeybindingsFile) -> bool + Send + 'static,
    ) -> KeybindingsFile {
        let turn = window.id().turn();
        let mut keybindings = self.user_files.keybindings.subscribe();
        let current = keybindings.borrow_and_update().clone();
        let follower = async move {
            while keybindings.changed().await.is_ok() {
                let file = keybindings.borrow_and_update().clone();
                if !send(file) {
                    return;
                }
            }
        };
        window.follow(Follows::Keybindings, Unfollow::spawn(turn, follower));
        current
    }

    /// The theme `settings.json` sets, which the main window is built with so
    /// that its first paint is in it.
    pub fn color_theme(&self) -> ColorTheme {
        self.user_files.layers.borrow().top.workbench_color_theme
    }
}
