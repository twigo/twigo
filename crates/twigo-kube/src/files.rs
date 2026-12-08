//! The files a person or a tool writes, which Twigo follows as they change:
//! the kubeconfigs and their terminals' copies, and Twigo's settings files.
//!
//! Writers replace such a file by a rename, write it in place, delete it and
//! make it again, so a watch follows the files' directories rather than the
//! files: the directory of each symbolic link on the way to a file, which
//! pointing the link elsewhere changes, and the directory the way ends in,
//! where writes through the links land, or the closest one that exists,
//! where a write makes the file and a directory made later is seen.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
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

/// Follows files until it is dropped or its follower wants no more reads.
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
    /// The follower wants no more reads: the watch's thread ends, and the
    /// watch keeps its directories until it is dropped.
    Ended,
}

/// Why a follower reads, and what of its files the watch cannot see.
pub struct Reading<'a> {
    /// The read as the watch starts; every later one follows a change.
    pub first: bool,
    /// The files that need a directory the OS would not watch, each with
    /// why, in words that name no path.
    pub unseen: &'a [(PathBuf, String)],
}

/// Tells a write caught halfway from a file left as it is: a read that is
/// not whole is torn the first time it is read, and taken once it reads the
/// same again, as a writer that is done leaves it.
#[derive(Debug, Default)]
pub struct Settling {
    torn: Option<Option<String>>,
}

impl Settling {
    /// What a follower makes of a read that found `text`, or no file, which
    /// is `whole` or not.
    pub fn read(&mut self, text: Option<&str>, whole: bool) -> Read {
        if whole || self.torn.as_ref().map(Option::as_deref) == Some(text) {
            self.torn = None;
            return Read::Taken;
        }
        self.torn = Some(text.map(str::to_owned));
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
    /// files, until the watch is dropped or `read` ends. A panic on that
    /// thread ends it, and `on_panic` is called from it. `name` names the
    /// thread and the seam that arms a panic of it. Answers the watch with
    /// the files it could not see as it started, as the first `read` got
    /// them.
    pub fn start(
        name: &'static str,
        files: Vec<PathBuf>,
        mut read: impl FnMut(Reading<'_>) -> Read + Send + 'static,
        on_panic: impl FnOnce() + Send + 'static,
    ) -> Result<(Self, Vec<(PathBuf, String)>), Error> {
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
        let mut last = read(Reading {
            first: true,
            unseen: &unseen,
        });
        let scope = inject::Scope::current();
        #[expect(
            clippy::disallowed_methods,
            reason = "left to tokio (ARCHITECTURE 2.1): a watch's thread, which ends with its `Watch` or its follower; the loop runs under catch_unwind and a panic calls `on_panic`, through which the kubeconfig and the settings watch tell the supervisor, which starts them again, while a terminal's kubeconfig watch, the one 2.1 leaves to tokio, then offers no more of its file, and only the log shows it"
        )]
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                // Ends once the follower has, or once the watch is dropped:
                // the debouncer goes with it, and so does the sending half of
                // the channel.
                let followed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    while last != Read::Ended {
                        let torn = last == Read::Torn;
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
                        last = read(Reading {
                            first: false,
                            unseen: &unseen,
                        });
                    }
                }));
                if followed.is_err() {
                    on_panic();
                }
            })?;
        Ok((Self { _watched: shared }, unseen))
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
/// paths, each with its entry on the way to `file`: the directory of each
/// symbolic link on the way, and the directory the way ends in, the file's
/// or the closest one that exists. A link in the root directory is the
/// system's, as macOS's `/var` is, and is left out: notify's FSEvents stream
/// for `/` would get every file event below it and filter them only then.
fn watched(file: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut found = Vec::new();
    let mut add = |dir: PathBuf, name: &OsStr| {
        let dir = dir.canonicalize().unwrap_or(dir);
        let entry = dir.join(name);
        if !found.contains(&(dir.clone(), entry.clone())) {
            found.push((dir, entry));
        }
    };
    let Ok(mut path) = std::path::absolute(file) else {
        return found;
    };
    for _ in 0..=LINKS {
        match step(&path) {
            Some(Step::Link { dir, name, next }) => {
                if dir.parent().is_some() {
                    add(dir, &name);
                }
                path = next;
            }
            Some(Step::End { dir, name }) => {
                add(dir, &name);
                break;
            }
            None => break,
        }
    }
    found
}

/// Where the way to a path first meets a symbolic link, or where it ends.
enum Step {
    /// `name` in `dir` is a link, and the way goes on at `next`.
    Link {
        dir: PathBuf,
        name: OsString,
        next: PathBuf,
    },
    /// `name` in `dir` is the path's last part, or the first that does not
    /// exist.
    End { dir: PathBuf, name: OsString },
}

/// The first step of the way to an absolute `path`: its first link, or its
/// end.
fn step(path: &Path) -> Option<Step> {
    let mut dir = PathBuf::new();
    let mut rest = path.components();
    while let Some(component) = rest.next() {
        let name = match component {
            Component::Normal(name) => name.to_owned(),
            Component::CurDir => continue,
            Component::ParentDir => {
                dir.pop();
                continue;
            }
            Component::RootDir | Component::Prefix(_) => {
                dir.push(component);
                continue;
            }
        };
        let entry = dir.join(&name);
        let last = rest.as_path().as_os_str().is_empty();
        match fs::symlink_metadata(&entry) {
            Ok(found) if found.is_symlink() => {
                let next = dir.join(fs::read_link(&entry).ok()?).join(rest.as_path());
                return Some(Step::Link { dir, name, next });
            }
            Ok(_) if !last => dir = entry,
            _ => return Some(Step::End { dir, name }),
        }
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
