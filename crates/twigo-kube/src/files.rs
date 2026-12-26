//! The files a person or a tool writes, which Twigo follows as they change:
//! the kubeconfigs and their terminals' copies, kubectl's kuberc, Twigo's
//! settings files, and the folders of extensions, whose entries come and go.
//!
//! Writers replace such a file by a rename, write it in place, delete it and
//! make it again, so a watch follows the directory each file's way ends in
//! rather than the file: where writes through the symbolic links on the way
//! land, or the closest directory that exists, where a write makes the file
//! and a directory made later is seen. It walks the ways again every 2 s
//! while one passes a link, so a link pointed elsewhere is followed, rather
//! than watch a link's directory, unless it watches that directory for an
//! end: on macOS that would bring every file event below it into the watch,
//! as notify's FSEvents stream gets a directory's whole tree and drops what
//! is not watched only in its callback. For that reason it never watches the
//! root directory, and walks a way that ends at a top-level directory that
//! does not exist, so one made later is seen too.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use atomic_write_file::AtomicWriteFile;
use notify_debouncer_full::notify::{ErrorKind, PathOp, RecommendedWatcher, Watcher};
use notify_debouncer_full::{
    Config, DebounceEventResult, DebouncedEvent, Debouncer, NoCache, new_debouncer_opt,
};
use twigo_panic::inject;

pub use notify_debouncer_full::notify::Error;

/// Long enough to take a writer's temporary file, rename and chmod as one
/// change.
const DEBOUNCE: Duration = Duration::from_millis(250);
/// How long a torn read that differs from the last waits for the next change
/// before it reads again, or the rest of the 2 s after a read that found the
/// file missing or could not read it, where that is longer.
const RETRY: Duration = Duration::from_millis(200);
/// How long after a read first found a file missing, or could not read it,
/// a read takes it as missing, or as a text that is not whole that
/// followed, unless a whole text was read or taken between, which ends the
/// count, so that a writer that deletes it
/// and writes it again within that time, as `stow -D` and then `stow` or a
/// sync client's delete and download may, or a link to it whose end goes
/// and comes back, loosens nothing, even where it makes the file empty
/// first and fills it later.
const MISSING: Duration = Duration::from_secs(2);
/// How often a watch walks the ways to its files again while one may move
/// with no event it gets.
const RECHECK: Duration = Duration::from_secs(2);

/// Why a file whose way ends in the root directory goes unseen: on macOS a
/// stream for it would get every file event on the disk.
const ROOT: &str = "Twigo does not watch the root directory";

/// The most links one path may pass, Linux's `MAXSYMLINKS`: more is a loop.
const LINKS: usize = 40;

type Shared = Arc<Mutex<Watched>>;

/// Follows files until it is dropped or its follower wants no more reads.
pub struct Watch {
    _watched: Shared,
}

/// What a watch follows.
#[derive(Debug, Clone)]
pub enum Follow {
    File(PathBuf),
    /// A folder, of which every change of a direct entry counts.
    Entries(PathBuf),
}

impl Follow {
    fn path(&self) -> &Path {
        let (Follow::File(path) | Follow::Entries(path)) = self;
        path
    }
}

/// Follows `files`, the same at every walk.
pub fn fixed(files: Vec<PathBuf>) -> impl FnMut() -> Vec<Follow> + Send + 'static {
    move || files.iter().cloned().map(Follow::File).collect()
}

/// What a follower made of its read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Read {
    Taken,
    /// Not whole yet, as a write in place caught halfway is: it reads again
    /// at the next change of its files, or once this has passed.
    Torn(Duration),
    /// The follower wants no more reads: the watch's thread ends, and the
    /// watch keeps its directories until it is dropped.
    Ended,
}

impl Read {
    /// What a follower made of two reads: torn where either is, for the
    /// shorter wait of the two.
    pub fn and(self, other: Self) -> Self {
        match (self, other) {
            (Read::Ended, _) | (_, Read::Ended) => Read::Ended,
            (Read::Torn(one), Read::Torn(other)) => Read::Torn(one.min(other)),
            (torn @ Read::Torn(_), Read::Taken) | (Read::Taken, torn) => torn,
        }
    }
}

/// Why a follower reads, and what of its files the watch cannot see.
pub struct Reading<'a> {
    /// The read as the watch starts; every later one follows a change.
    pub first: bool,
    /// The files whose way ends in a directory the watch cannot watch, one
    /// the OS would not watch or the root directory, each with why, in words
    /// that name no path.
    pub unseen: &'a [(PathBuf, String)],
}

/// Tells a write caught halfway from a file left as it is: a read that is
/// not whole is torn the first time it is read, and taken once it reads the
/// same again, as a writer that is done leaves it, but where a read since
/// one last took what the file holds found no file or could not read it, no
/// sooner than 2 s after the first such read; then again at once while it
/// reads the same.
#[derive(Debug, Default)]
pub struct Settling {
    /// The read last taken that was not whole, or the follower's own read
    /// before its watch started, whole or not, which a read that finds the
    /// same takes at once; none once a whole read, or one that could not
    /// read the file, is taken.
    taken: Option<Found>,
    /// The last read, where it was torn.
    torn: Option<Found>,
    /// When a read first found no file, or could not read it, since one
    /// last took what the file holds.
    missing: Option<Instant>,
}

/// What a read found: a text, or no file.
type Found = Option<String>;

impl Settling {
    /// One that has taken `text`, or no file, as a follower that read the
    /// file before its watch started has.
    pub fn taken(text: Option<&str>) -> Self {
        Self {
            taken: Some(text.map(str::to_owned)),
            ..Self::default()
        }
    }

    /// What a follower makes of a read that found `text`, or no file, which
    /// is `whole` or not.
    pub fn read(&mut self, text: Option<&str>, whole: bool) -> Read {
        if whole {
            *self = Self::default();
            return Read::Taken;
        }
        if self
            .taken
            .as_ref()
            .is_some_and(|taken| taken.as_deref() == text)
        {
            *self = Self::taken(text);
            return Read::Taken;
        }
        let now = Instant::now();
        if text.is_none() {
            self.missing.get_or_insert(now);
        }
        let left = self.missing.map_or(Duration::ZERO, |since| {
            MISSING.saturating_sub(now.saturating_duration_since(since))
        });
        if self
            .torn
            .as_ref()
            .is_none_or(|torn| torn.as_deref() != text)
        {
            self.torn = Some(text.map(str::to_owned));
            return Read::Torn(left.max(RETRY));
        }
        if !left.is_zero() {
            return Read::Torn(left);
        }
        *self = Self::taken(text);
        Read::Taken
    }

    /// What a follower makes of a read that could not read the file, which
    /// it takes at once, keeping the values it last took: as those are not
    /// what the file holds, the 2 s count starts here where none runs, and
    /// runs on where one does.
    pub fn unread(&mut self) -> Read {
        *self = Self {
            missing: Some(self.missing.unwrap_or_else(Instant::now)),
            ..Self::default()
        };
        Read::Taken
    }
}

struct Watched<W: Watcher = RecommendedWatcher> {
    /// No file id cache: renames need no tracking, as every change rereads
    /// the files, and the cache would walk the watched directories.
    debouncer: Debouncer<W, NoCache>,
    /// The directories notify may hold a watch for: those it watches, and
    /// those whose watch it refused again or would not stop, which it may
    /// still hold, so that a later follow stops them once they leave the ways.
    dirs: HashSet<PathBuf>,
    /// The entries that lead to a file: where each way ends, and the links
    /// on it, so a link in a directory watched for an end is followed at
    /// its next change.
    targets: HashSet<PathBuf>,
    /// The folders followed for their entries.
    folders: HashSet<PathBuf>,
    /// The ways to the files as last followed.
    ways: Vec<Way>,
}

impl Watch {
    /// Watches the directories that what `follows` answers needs, asking it
    /// again at each walk, then calls `read` before it returns, and again on
    /// a thread of its own after each change to them,
    /// until the watch is dropped or `read` ends. A panic on that
    /// thread ends it, and `on_panic` is called from it. `name` names the
    /// thread and the seam that arms a panic of it. Answers the watch with
    /// the files it could not see as it started, as the first `read` got
    /// them.
    pub fn start(
        name: &'static str,
        mut follows: impl FnMut() -> Vec<Follow> + Send + 'static,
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
            folders: HashSet::new(),
            ways: Vec::new(),
        };
        let asked = follows();
        let unseen = watched.follow(&asked, walk(&asked));
        let (mut walks, mut walked) = (watched.walks(), Instant::now());
        let shared = Arc::new(Mutex::new(watched));
        let weak = Arc::downgrade(&shared);
        let mut last = read(Reading {
            first: true,
            unseen: &unseen,
        });
        let scope = inject::Scope::current();
        #[expect(
            clippy::disallowed_methods,
            reason = "left to tokio (ARCHITECTURE 2.1): a watch's thread, which ends with its `Watch` or its follower; the loop runs under catch_unwind and a panic calls `on_panic`, through which the kubeconfig, the settings and the kuberc watch tell the supervisor, which has them start again, while a terminal's kubeconfig watch, the one 2.1 leaves to tokio, then offers no more of its file, and only the log shows it"
        )]
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                // Ends once the follower has, or once the watch is dropped:
                // the debouncer goes with it, and so does the sending half of
                // the channel.
                let followed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut again = retry(last);
                    while last != Read::Ended {
                        let wake = again
                            .into_iter()
                            .chain(walks.then(|| walked + RECHECK))
                            .min();
                        let result = match wake {
                            Some(wake) => match received
                                .recv_timeout(wake.saturating_duration_since(Instant::now()))
                            {
                                Ok(result) => Some(result),
                                Err(RecvTimeoutError::Timeout) => None,
                                Err(RecvTimeoutError::Disconnected) => return,
                            },
                            None => match received.recv() {
                                Ok(result) => Some(result),
                                Err(_) => return,
                            },
                        };
                        let Some(shared) = weak.upgrade() else { return };
                        let unseen = {
                            let mut watched = lock(&shared);
                            let changed = result.is_some_and(|result| watched.relevant(&result));
                            let (asked, ways) =
                                if changed || again.is_some_and(|again| again <= Instant::now()) {
                                    let asked = follows();
                                    let ways = walk(&asked);
                                    (asked, ways)
                                } else if walks && walked.elapsed() >= RECHECK {
                                    walked = Instant::now();
                                    let asked = follows();
                                    match watched.moved(&asked) {
                                        Some(ways) => (asked, ways),
                                        None => continue,
                                    }
                                } else {
                                    continue;
                                };
                            // Before the read, so that a file written meanwhile
                            // in a directory that has just appeared is seen.
                            let unseen = watched.follow(&asked, ways);
                            (walks, walked) = (watched.walks(), Instant::now());
                            unseen
                        };
                        drop(shared);
                        scope.check(name);
                        last = read(Reading {
                            first: false,
                            unseen: &unseen,
                        });
                        again = retry(last);
                    }
                }));
                if followed.is_err() {
                    on_panic();
                }
            })?;
        Ok((Self { _watched: shared }, unseen))
    }
}

/// When a follower that made `read` of its files reads them again with no
/// change.
fn retry(read: Read) -> Option<Instant> {
    match read {
        Read::Torn(wait) => Some(Instant::now() + wait),
        Read::Taken | Read::Ended => None,
    }
}

fn lock(shared: &Shared) -> std::sync::MutexGuard<'_, Watched> {
    shared.lock().expect("file watch lock")
}

impl<W: Watcher> Watched<W> {
    fn relevant(&self, result: &DebounceEventResult) -> bool {
        match result {
            Ok(events) => touches(events, &self.targets, &self.dirs, &self.folders),
            Err(errors) => {
                for error in errors {
                    tracing::warn!(%error, "a file watch failed");
                }
                true
            }
        }
    }

    /// Whether a way to a file may move with no event the watch gets.
    fn walks(&self) -> bool {
        self.ways.iter().any(Way::walked)
    }

    /// The ways to `follows` now, where they are no longer those last
    /// followed.
    fn moved(&self, follows: &[Follow]) -> Option<Vec<Way>> {
        let ways = walk(follows);
        (ways != self.ways).then_some(ways)
    }

    /// Watches the directories that `follows`, by their `ways` now, need, and
    /// stops watching those they no longer need, in one batch, which notify's
    /// FSEvents stream takes with one restart, or none where each directory
    /// is the one it watches. It asks again for those it watches, since a
    /// directory deleted and created again is another directory to the OS,
    /// which notify tells by its device and inode on macOS and inotify by
    /// the descriptor it answers; inotify drops the watch of a deleted one by
    /// itself, so stopping it may find none. It never watches the root
    /// directory. Says which files go unseen for a directory it would not
    /// watch, and why, in words that name no path: a notify error's words
    /// name its paths.
    fn follow(&mut self, follows: &[Follow], ways: Vec<Way>) -> Vec<(PathBuf, String)> {
        let mut failed = HashMap::new();
        let mut held = HashSet::new();
        let mut dirs = HashSet::new();
        for (dir, _) in ways.iter().filter_map(|way| way.end.as_ref()) {
            if dir.parent().is_none() {
                failed.insert(dir.clone(), ROOT.to_owned());
            } else {
                dirs.insert(dir.clone());
            }
        }
        let mut ops: Vec<_> = self
            .dirs
            .difference(&dirs)
            .map(PathOp::unwatch)
            .chain(dirs.iter().map(PathOp::watch_non_recursive))
            .collect();
        while let Err(failure) = self.debouncer.update_paths(ops) {
            let error = failure.source;
            match failure.origin {
                Some(PathOp::Watch(dir, _)) => {
                    tracing::trace!(path = %dir.display(), %error, "could not watch a directory");
                    if self.dirs.contains(&dir) {
                        held.insert(dir.clone());
                    }
                    failed.insert(dir, error.set_paths(Vec::new()).to_string());
                }
                Some(PathOp::Unwatch(dir)) if !matches!(error.kind, ErrorKind::WatchNotFound) => {
                    tracing::warn!(path = %dir.display(), %error, "could not stop watching a directory");
                    held.insert(dir);
                }
                Some(_) => {}
                None => {
                    tracing::trace!(%error, "could not watch the directories");
                    let why = error.set_paths(Vec::new()).to_string();
                    for dir in &dirs {
                        failed.entry(dir.clone()).or_insert_with(|| why.clone());
                    }
                    held.extend(self.dirs.iter().chain(&dirs).cloned());
                    break;
                }
            }
            ops = failure.remaining;
        }
        dirs.retain(|dir| !failed.contains_key(dir));
        dirs.extend(held);
        self.dirs = dirs;
        self.targets = ways
            .iter()
            .flat_map(|way| way.end.iter().map(|(_, entry)| entry).chain(&way.links))
            .cloned()
            .collect();
        self.folders = ways
            .iter()
            .filter_map(|way| way.end.as_ref())
            .filter(|(dir, entry)| dir == entry)
            .map(|(dir, _)| dir.clone())
            .collect();
        let unseen = follows
            .iter()
            .zip(&ways)
            .filter_map(|(follow, way)| {
                let (dir, _) = way.end.as_ref()?;
                Some((follow.path().to_owned(), failed.get(dir)?.clone()))
            })
            .collect();
        self.ways = ways;
        unseen
    }
}

/// Whether the events change a file, a watched directory or an entry of a
/// followed folder, or say that events were lost, as an overflowing inotify
/// queue does. Reads do not count: the debouncer's default asks for no access
/// events, which inotify would report for every open, the followers' own
/// reads among them.
fn touches(
    events: &[DebouncedEvent],
    targets: &HashSet<PathBuf>,
    dirs: &HashSet<PathBuf>,
    folders: &HashSet<PathBuf>,
) -> bool {
    events.iter().any(|event| {
        event.need_rescan()
            || event.paths.iter().any(|path| {
                targets.contains(path)
                    || dirs.contains(path)
                    || path.parent().is_some_and(|parent| folders.contains(parent))
            })
    })
}

/// The way to a file once its symbolic links are followed.
#[derive(Debug, PartialEq)]
struct Way {
    /// The directory it ends in, canonical as the OS reports event paths,
    /// with its entry on the way: the file's directory and the file, the
    /// closest directory that exists and the first entry that does not, or a
    /// folder followed for its entries twice; none for a loop of links.
    end: Option<(PathBuf, PathBuf)>,
    /// The entries of the symbolic links on it, canonical as its end, but
    /// for those in the root directory, the system's own, as macOS's `/var`
    /// or Fedora Atomic's `/home`, which it follows and takes to stay as
    /// they are.
    links: Vec<PathBuf>,
    /// Whether it ends at a top-level directory that does not exist, whose
    /// making the watch, which never watches the root directory, does not
    /// see.
    missing_top: bool,
}

impl Way {
    /// Whether only a walk sees it move: it passes a symbolic link, which
    /// may be pointed elsewhere, or ends at a top-level directory that does
    /// not exist, which may be made.
    fn walked(&self) -> bool {
        !self.links.is_empty() || self.missing_top
    }
}

fn walk(follows: &[Follow]) -> Vec<Way> {
    follows
        .iter()
        .map(|follow| match follow {
            Follow::File(file) => way(file),
            Follow::Entries(dir) => folder(dir),
        })
        .collect()
}

/// The way to a folder followed for its entries: that to the folder itself,
/// which ends in the folder where it is there.
fn folder(dir: &Path) -> Way {
    let mut way = way(dir);
    if let Some((watched, entry)) = &mut way.end
        && entry.is_dir()
    {
        watched.clone_from(entry);
    }
    way
}

fn way(file: &Path) -> Way {
    let mut way = Way {
        end: None,
        links: Vec::new(),
        missing_top: false,
    };
    let Ok(mut path) = std::path::absolute(file) else {
        return way;
    };
    for _ in 0..=LINKS {
        match step(&path) {
            Some(Step::Link { dir, name, to }) => {
                let dir = canonical(dir);
                let entry = dir.join(name);
                if dir.parent().is_some() {
                    way.links.push(entry.clone());
                }
                let Some(to) = to else {
                    way.end = Some((dir, entry));
                    break;
                };
                path = to;
            }
            Some(Step::End { dir, name, last }) => {
                let dir = canonical(dir);
                way.missing_top = !last && dir.parent().is_none();
                let entry = dir.join(name);
                way.end = Some((dir, entry));
                break;
            }
            None => break,
        }
    }
    way
}

/// `dir` as the OS reports the paths of events in it.
fn canonical(dir: PathBuf) -> PathBuf {
    dir.canonicalize().unwrap_or(dir)
}

/// Where the way to a path first meets a symbolic link, or where it ends:
/// at `name` in `dir`.
enum Step {
    /// A link, past which the way goes on at `to`, or ends where the link
    /// could not be read, as one replaced since it was seen is, which the
    /// next walk sees.
    Link {
        dir: PathBuf,
        name: OsString,
        to: Option<PathBuf>,
    },
    /// The path's last part, or the first that does not exist, and which.
    End {
        dir: PathBuf,
        name: OsString,
        last: bool,
    },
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
                let to = fs::read_link(&entry)
                    .ok()
                    .map(|to| dir.join(to).join(rest.as_path()));
                return Some(Step::Link { dir, name, to });
            }
            Ok(_) if !last => dir = entry,
            _ => return Some(Step::End { dir, name, last }),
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
