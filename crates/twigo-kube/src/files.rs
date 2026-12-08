//! The files a person or a tool writes, which Twigo follows as they change:
//! the kubeconfigs and their terminals' copies, and Twigo's settings files.
//!
//! Writers replace such a file by a rename, write it in place, delete it and
//! make it again, so a watch follows the files' directories rather than the
//! files: the closest one that exists, so that a directory made later is
//! seen too, and the directory of a symbolic link's target, which is where
//! writes through the link land, or the closest one above the end of links
//! that name no file, where a write through them makes it.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use atomic_write_file::AtomicWriteFile;
use notify_debouncer_full::notify::{ErrorKind, RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{
    Config, DebounceEventResult, DebouncedEvent, Debouncer, NoCache, new_debouncer_opt,
};
use twigo_panic::inject;

pub use notify_debouncer_full::notify::Error;

/// Long enough to take a writer's temporary file, rename and chmod as one
/// change.
const DEBOUNCE: Duration = Duration::from_millis(250);
/// How long a torn read waits for the next event before it reads again.
const RETRY: Duration = Duration::from_millis(200);

/// The most links one path may pass, Linux's `MAXSYMLINKS`: more is a loop.
const LINKS: usize = 40;

type Shared = Arc<Mutex<Watched>>;

/// Follows files until it is dropped.
pub struct Watch {
    _watched: Shared,
}

/// What a follower made of its read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Read {
    Taken,
    /// Not whole yet, as a write in place caught halfway is: it reads again
    /// at the next event, or 200 ms later.
    Torn,
}

/// Why a follower reads, and what of its files the watch cannot see.
pub struct Reading<'a> {
    /// The read as the watch starts; every later one follows a change.
    pub first: bool,
    /// The files that need a directory the OS would not watch, each with
    /// why, in words that name no path.
    pub unseen: &'a [(PathBuf, String)],
}

/// Tells a write caught halfway from a file left as it is: a text that is
/// not whole is torn the first time it is read, and taken once it reads the
/// same again, as a writer that is done leaves it.
#[derive(Debug, Default)]
pub struct Settling {
    torn: Option<String>,
}

impl Settling {
    /// What a follower makes of `text`, which is `whole` or not.
    pub fn read(&mut self, text: &str, whole: bool) -> Read {
        if whole || self.torn.as_deref() == Some(text) {
            self.torn = None;
            return Read::Taken;
        }
        self.torn = Some(text.to_owned());
        Read::Torn
    }
}

struct Watched {
    /// No file id cache: renames need no tracking, as every change rereads
    /// the files, and the cache would walk the watched directories.
    debouncer: Debouncer<RecommendedWatcher, NoCache>,
    dirs: HashSet<PathBuf>,
    /// The entries of the watched directories that lead to a file.
    targets: HashSet<PathBuf>,
}

impl Watch {
    /// Watches the directories `files` need, then calls `read` before it
    /// returns, and again on a thread of its own after each change to the
    /// files, until the watch is dropped. A panic on that thread ends it,
    /// and `on_panic` is called from it. `name` names the thread and the
    /// seam that arms a panic of it.
    pub fn start(
        name: &'static str,
        files: Vec<PathBuf>,
        mut read: impl FnMut(Reading<'_>) -> Read + Send + 'static,
        on_panic: impl FnOnce() + Send + 'static,
    ) -> Result<Self, Error> {
        let (events, received) = mpsc::channel::<DebounceEventResult>();
        let mut watched = Watched {
            debouncer: new_debouncer_opt(
                Config::default()
                    .with_timeout(DEBOUNCE)
                    .with_tick_rate(DEBOUNCE),
                events,
                NoCache,
            )?,
            dirs: HashSet::new(),
            targets: HashSet::new(),
        };
        let unseen = watched.follow(&files);
        let shared = Arc::new(Mutex::new(watched));
        let weak = Arc::downgrade(&shared);
        let mut torn = read(Reading {
            first: true,
            unseen: &unseen,
        }) == Read::Torn;
        let scope = inject::Scope::current();
        #[expect(
            clippy::disallowed_methods,
            reason = "a watch's thread, which ends with its `Watch`: the loop runs under catch_unwind and a panic calls `on_panic`, through which the kubeconfig and the settings watch tell the supervisor, which starts them again, while a terminal's watch is left to tokio (ARCHITECTURE 2.1), its offers end and only the log shows it"
        )]
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                // Ends once the watch is dropped: the debouncer goes with it,
                // and so does the sending half of the channel.
                let followed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    loop {
                        let result = if torn {
                            match received.recv_timeout(RETRY) {
                                Ok(result) => Some(result),
                                Err(RecvTimeoutError::Timeout) => None,
                                Err(RecvTimeoutError::Disconnected) => return,
                            }
                        } else {
                            match received.recv() {
                                Ok(result) => Some(result),
                                Err(_) => return,
                            }
                        };
                        let Some(shared) = weak.upgrade() else { return };
                        let unseen = {
                            let mut watched = lock(&shared);
                            if !torn && result.is_some_and(|result| !watched.relevant(&result)) {
                                continue;
                            }
                            // Before the read, so that a file written meanwhile
                            // in a directory that has just appeared is seen.
                            watched.follow(&files)
                        };
                        drop(shared);
                        scope.check(name);
                        torn = read(Reading {
                            first: false,
                            unseen: &unseen,
                        }) == Read::Torn;
                    }
                }));
                if followed.is_err() {
                    on_panic();
                }
            })?;
        Ok(Self { _watched: shared })
    }
}

fn lock(shared: &Shared) -> std::sync::MutexGuard<'_, Watched> {
    shared.lock().expect("file watch lock")
}

impl Watched {
    fn relevant(&self, result: &DebounceEventResult) -> bool {
        match result {
            Ok(events) => touches(events, &self.targets, &self.dirs),
            Err(errors) => {
                for error in errors {
                    tracing::warn!(%error, "a file watch failed");
                }
                true
            }
        }
    }

    /// Watches the directories `files` need now, afresh: a directory
    /// deleted and created again is another directory to the OS, and
    /// inotify drops the watch of a deleted one by itself. Says which files
    /// go unseen for a directory the OS would not watch, and why.
    fn follow(&mut self, files: &[PathBuf]) -> Vec<(PathBuf, String)> {
        let files: Vec<_> = files.iter().map(|file| (file, watched(file))).collect();
        let dirs: HashSet<_> = files
            .iter()
            .flat_map(|(_, found)| found.iter().map(|(dir, _)| dir.clone()))
            .collect();
        let targets = files
            .iter()
            .flat_map(|(_, found)| found.iter().map(|(_, target)| target.clone()))
            .collect();
        for dir in self.dirs.drain() {
            match self.debouncer.unwatch(&dir) {
                Err(error) if !matches!(error.kind, ErrorKind::WatchNotFound) => {
                    tracing::warn!(path = %dir.display(), %error, "could not stop watching a directory");
                }
                _ => {}
            }
        }
        let mut failed = HashMap::new();
        for dir in dirs {
            match self.debouncer.watch(&dir, RecursiveMode::NonRecursive) {
                Ok(()) => {
                    self.dirs.insert(dir);
                }
                Err(error) => {
                    tracing::warn!(path = %dir.display(), %error, "could not watch a directory");
                    failed.insert(dir, error.set_paths(Vec::new()).to_string());
                }
            }
        }
        self.targets = targets;
        unseen(&files, &failed)
    }
}

/// The files that need a directory that could not be watched, each with why:
/// a notify error's words name its paths, which a message never does.
fn unseen(
    files: &[(&PathBuf, Vec<(PathBuf, PathBuf)>)],
    failed: &HashMap<PathBuf, String>,
) -> Vec<(PathBuf, String)> {
    files
        .iter()
        .filter_map(|(file, found)| {
            let why = found.iter().find_map(|(dir, _)| failed.get(dir))?;
            Some(((*file).clone(), why.clone()))
        })
        .collect()
}

/// Whether the events change a file or a watched directory, or say that
/// events were lost, as an overflowing inotify queue does. Reads do not
/// count: the debouncer's default asks for no access events, which inotify
/// would report for every open, the followers' own reads among them.
fn touches(events: &[DebouncedEvent], targets: &HashSet<PathBuf>, dirs: &HashSet<PathBuf>) -> bool {
    events.iter().any(|event| {
        event.need_rescan()
            || event
                .paths
                .iter()
                .any(|path| targets.contains(path) || dirs.contains(path))
    })
}

/// The directories to watch for `file`, canonical as the OS reports event
/// paths, each with its entry on the way to `file`: the closest existing
/// directory above it, and the directory of its target when it is a symlink,
/// or the closest one above the end of its links when they name no file,
/// where a write through them creates it.
fn watched(file: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut found: Vec<_> = closest(file).into_iter().collect();
    let landing = match file.canonicalize() {
        Ok(target) => target.parent().map(|dir| (dir.to_owned(), target.clone())),
        Err(_) => linked_end(file).ok().and_then(|end| closest(&end)),
    };
    if let Some(landing) = landing
        && !found.contains(&landing)
    {
        found.push(landing);
    }
    found
}

/// The closest existing directory above `path`, canonical, with its entry on
/// the way to `path`.
fn closest(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut entry = path;
    while let (Some(parent), Some(name)) = (entry.parent(), entry.file_name()) {
        if let Ok(dir) = parent.canonicalize() {
            return Some((dir.clone(), dir.join(name)));
        }
        entry = parent;
    }
    None
}

/// Replaces `target` whole, keeping its mode and, where the process may, its
/// owner, or at 0600 for a target that does not exist. `target` is the file
/// a link names, [`linked_end`], since the rename would replace the link.
pub fn replace(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = AtomicWriteFile::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    twigo_policy::write_whole(options.open(target)?, bytes)
}

/// The path the links from `path` end at, each read against the directory
/// that holds it; `path` itself where it is no link.
pub fn linked_end(path: &Path) -> io::Result<PathBuf> {
    let mut end = path.to_owned();
    for _ in 0..=LINKS {
        if !fs::symlink_metadata(&end).is_ok_and(|found| found.is_symlink()) {
            return Ok(end);
        }
        let next = fs::read_link(&end)?;
        end = end.parent().unwrap_or(Path::new("")).join(next);
    }
    Err(nix::errno::Errno::ELOOP.into())
}

#[cfg(test)]
mod tests;
