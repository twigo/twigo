use std::cell::RefCell;
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

use notify_debouncer_full::notify::event::{Flag, ModifyKind, RemoveKind};
use notify_debouncer_full::notify::{Event, EventHandler, EventKind, RecursiveMode, WatcherKind};

use super::*;

fn event(kind: EventKind, path: &str) -> DebouncedEvent {
    DebouncedEvent::new(Event::new(kind).add_path(path.into()), Instant::now())
}

/// A watch of `file` that sends what each read after a change finds there,
/// None while it does not exist.
fn follow(file: &Path) -> (Watch, Receiver<Option<String>>) {
    let (sender, reads) = mpsc::channel();
    let read = file.to_owned();
    let watch = Watch::start(
        "test watch",
        fixed(vec![file.to_owned()]),
        move |reading| {
            if !reading.first {
                sender.send(fs::read_to_string(&read).ok()).unwrap();
            }
            Read::Taken
        },
        || {},
    )
    .unwrap()
    .0;
    (watch, reads)
}

fn canonical_tempdir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let canonical = dir.path().canonicalize().unwrap();
    (dir, canonical)
}

/// The next read that finds `text`, within 5 s.
fn read_until(reads: &Receiver<Option<String>>, text: Option<&str>) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match reads.recv_timeout(left) {
            Ok(read) if read.as_deref() == text => return,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    panic!("no read found {text:?}");
}

#[test]
fn only_changes_of_a_file_or_a_watched_directory_count() {
    let targets = HashSet::from([PathBuf::from("/home/.kube/config")]);
    let dirs = HashSet::from([PathBuf::from("/home/.kube")]);
    let folders = HashSet::from([PathBuf::from("/home/extensions")]);
    let touched = |kind, path| touches(&[event(kind, path)], &targets, &dirs, &folders);
    let entry = EventKind::Modify(ModifyKind::Any);
    assert!(touched(entry, "/home/extensions/a"));
    assert!(!touched(entry, "/home/extensions/a/notes"));
    assert!(touched(
        EventKind::Modify(ModifyKind::Any),
        "/home/.kube/config"
    ));
    assert!(touched(
        EventKind::Remove(RemoveKind::Folder),
        "/home/.kube"
    ));
    assert!(!touched(
        EventKind::Modify(ModifyKind::Any),
        "/home/.kube/cache"
    ));
    let lost = Event::new(EventKind::Other).set_flag(Flag::Rescan);
    assert!(touches(
        &[DebouncedEvent::new(lost, Instant::now())],
        &targets,
        &dirs,
        &folders
    ));
}

#[test]
fn a_read_that_is_not_whole_is_torn_until_it_reads_the_same_again_and_then_stays_taken() {
    let mut settling = Settling::default();
    let torn = Read::Torn(RETRY);
    assert_eq!(settling.read(Some("{\"a\": "), false), torn);
    assert_eq!(settling.read(Some("{\"a\": 1"), false), torn);
    assert_eq!(settling.read(Some("{\"a\": 1"), false), Read::Taken);
    assert_eq!(settling.read(Some("{\"a\": 1}"), true), Read::Taken);
    assert_eq!(settling.read(Some("{\"a\": 1"), false), torn);
    assert_eq!(settling.read(Some(""), false), torn);
    assert_eq!(settling.read(Some(""), false), Read::Taken);
    assert_eq!(settling.read(Some(""), false), Read::Taken);
    assert_eq!(settling.read(Some("{"), false), torn);
    assert_eq!(settling.read(Some(""), false), Read::Taken, "as last taken");

    let mut settling = Settling::taken(None);
    assert_eq!(settling.read(None, false), Read::Taken);
    assert_eq!(settling.read(Some("{}"), true), Read::Taken);
    assert_eq!(settling.read(Some(""), false), torn);
}

fn torn(read: Read) -> Duration {
    match read {
        Read::Torn(wait) => wait,
        Read::Taken | Read::Ended => panic!("{read:?}"),
    }
}

#[test]
fn a_file_that_goes_missing_is_torn_until_2_s_after_a_read_first_found_it_missing() {
    let mut settling = Settling::default();
    assert_eq!(settling.read(None, false), Read::Torn(MISSING));
    let slept = Duration::from_millis(300);
    std::thread::sleep(slept);
    let left = MISSING - slept;
    assert!(torn(settling.read(None, false)) <= left);
    assert!(torn(settling.read(Some(""), false)) <= left);
    let rest = torn(settling.read(None, false));
    assert!(rest <= left, "{rest:?}");
    std::thread::sleep(rest);
    assert_eq!(settling.read(None, false), Read::Taken);
    assert_eq!(settling.read(None, false), Read::Taken);
}

#[test]
fn a_text_that_is_not_whole_after_a_missing_file_is_torn_until_the_same_2_s_have_passed() {
    let mut settling = Settling::default();
    assert_eq!(settling.read(None, false), Read::Torn(MISSING));
    assert_eq!(settling.read(Some("{}"), true), Read::Taken);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        settling.read(None, false),
        Read::Torn(MISSING),
        "a whole read ends the count"
    );
    assert!(torn(settling.read(Some(""), false)) > RETRY);
    let rest = torn(settling.read(Some(""), false));
    std::thread::sleep(rest);
    assert_eq!(settling.read(Some(""), false), Read::Taken);
    assert_eq!(
        settling.read(None, false),
        Read::Torn(MISSING),
        "a take ends it"
    );
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(settling.read(Some(""), false), Read::Taken);
    assert_eq!(
        settling.read(None, false),
        Read::Torn(MISSING),
        "a take at once ends it"
    );
}

#[test]
fn a_read_that_cannot_read_the_file_is_taken_and_starts_the_2_s_count_or_runs_one_on() {
    let mut settling = Settling::taken(Some(""));
    assert_eq!(settling.unread(), Read::Taken);
    assert!(torn(settling.read(Some(""), false)) > RETRY);
    assert!(matches!(settling.read(Some(""), false), Read::Torn(_)));

    let mut settling = Settling::default();
    assert_eq!(settling.read(None, false), Read::Torn(MISSING));
    let slept = Duration::from_millis(300);
    std::thread::sleep(slept);
    assert_eq!(settling.unread(), Read::Taken);
    let left = torn(settling.read(Some(""), false));
    assert!(left <= MISSING - slept, "{left:?}");
}

#[test]
fn a_torn_read_is_read_again_once_its_wait_has_passed_and_not_at_a_change_beside_it() {
    let (_tempdir, dir) = canonical_tempdir();
    let file = dir.join("settings.json");
    let wait = Duration::from_secs(1);
    let (sender, reads) = mpsc::channel();
    let read = file.clone();
    let (_watch, _) = Watch::start(
        "test watch",
        fixed(vec![file.clone()]),
        move |_| {
            let text = fs::read_to_string(&read).ok();
            let torn = text.as_deref() == Some("torn");
            sender.send((Instant::now(), text)).unwrap();
            if torn { Read::Torn(wait) } else { Read::Taken }
        },
        || {},
    )
    .unwrap();
    while reads.recv_timeout(Duration::from_millis(600)).is_ok() {}

    replace(&file, b"torn").unwrap();
    let torn = loop {
        let (at, text) = reads.recv_timeout(Duration::from_secs(5)).unwrap();
        if text.as_deref() == Some("torn") {
            break at;
        }
    };
    fs::write(dir.join("state.json"), "{}").unwrap();
    let (again, _) = reads.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(again.duration_since(torn) >= wait, "{:?}", again - torn);
}

#[test]
fn a_torn_read_is_read_again_at_once_at_a_change_of_its_file_or_of_another_it_watches() {
    let (_tempdir, dir) = canonical_tempdir();
    let files = [dir.join("settings.json"), dir.join("keybindings.json")];
    fs::write(&files[0], "{}").unwrap();
    let (sender, reads) = mpsc::channel();
    let read = files.clone();
    let mut settling = Settling::default();
    let (_watch, _) = Watch::start(
        "test watch",
        fixed(files.to_vec()),
        move |_| {
            let [settings, keybindings] = read.each_ref().map(|file| fs::read_to_string(file).ok());
            let settled = settling.read(settings.as_deref(), settings.is_some());
            sender
                .send((Instant::now(), settings, keybindings))
                .unwrap();
            settled
        },
        || {},
    )
    .unwrap();
    while reads.recv_timeout(Duration::from_millis(600)).is_ok() {}
    let next = |settings: Option<&str>, keybindings: Option<&str>| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (at, found, other) = reads
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|_| panic!("no read found {settings:?} and {keybindings:?}"));
            if (found.as_deref(), other.as_deref()) == (settings, keybindings) {
                return at;
            }
        }
    };

    fs::remove_file(&files[0]).unwrap();
    let missing = next(None, None);
    replace(&files[1], b"[]").unwrap();
    let other = next(None, Some("[]"));
    assert!(other - missing < MISSING / 2, "{:?}", other - missing);

    replace(&files[0], b"{}").unwrap();
    next(Some("{}"), Some("[]"));
    fs::remove_file(&files[0]).unwrap();
    let missing = next(None, Some("[]"));
    replace(&files[0], b"{}").unwrap();
    let again = next(Some("{}"), Some("[]"));
    assert!(again - missing < MISSING / 2, "{:?}", again - missing);
}

#[test]
fn a_follower_that_ends_at_its_first_read_or_later_is_read_no_more() {
    for ends_at in [true, false] {
        let (_tempdir, dir) = canonical_tempdir();
        let file = dir.join("settings.json");
        let (sender, reads) = mpsc::channel();
        let (_watch, _) = Watch::start(
            "test watch",
            fixed(vec![file.clone()]),
            move |reading| {
                sender.send(reading.first).unwrap();
                if reading.first == ends_at {
                    Read::Ended
                } else {
                    Read::Taken
                }
            },
            || {},
        )
        .unwrap();
        assert!(reads.recv().unwrap());
        if !ends_at {
            fs::write(&file, "{}").unwrap();
            assert!(!reads.recv_timeout(Duration::from_secs(5)).unwrap());
        }
        fs::write(&file, "[]").unwrap();
        assert_eq!(
            reads.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected),
            "the thread has gone, with its follower"
        );
    }
}

#[test]
fn a_save_by_rename_is_seen_and_a_file_beside_it_is_not() {
    let (_tempdir, dir) = canonical_tempdir();
    let file = dir.join("settings.json");
    fs::write(&file, "{}").unwrap();
    let (_watch, reads) = follow(&file);

    let temporary = dir.join(".settings.json.tmp");
    fs::write(&temporary, "{\"a\": 1}").unwrap();
    fs::rename(&temporary, &file).unwrap();
    read_until(&reads, Some("{\"a\": 1}"));
    while reads.recv_timeout(Duration::from_secs(1)).is_ok() {}

    fs::write(dir.join("state.json"), "{}").unwrap();
    assert!(
        reads.recv_timeout(Duration::from_secs(1)).is_err(),
        "a file beside it"
    );
}

#[test]
fn a_file_deleted_and_made_again_is_seen_each_time() {
    let (_tempdir, dir) = canonical_tempdir();
    let file = dir.join("settings.json");
    fs::write(&file, "{}").unwrap();
    let (_watch, reads) = follow(&file);

    fs::remove_file(&file).unwrap();
    read_until(&reads, None);
    fs::write(&file, "{\"a\": 2}").unwrap();
    read_until(&reads, Some("{\"a\": 2}"));
}

#[test]
fn a_directory_created_later_is_watched() {
    let (_tempdir, dir) = canonical_tempdir();
    let file = dir.join("twigo").join("settings.json");
    let (_watch, reads) = follow(&file);

    fs::create_dir(dir.join("twigo")).unwrap();
    read_until(&reads, None);
    while reads.recv_timeout(Duration::from_secs(1)).is_ok() {}
    fs::write(&file, "{}").unwrap();
    read_until(&reads, Some("{}"));
}

#[test]
fn a_watched_directory_deleted_and_made_again_is_watched_again() {
    let (_tempdir, dir) = canonical_tempdir();
    let config = dir.join("twigo");
    fs::create_dir(&config).unwrap();
    let file = config.join("settings.json");
    fs::write(&file, "{}").unwrap();
    let (_watch, reads) = follow(&file);

    fs::remove_dir_all(&config).unwrap();
    read_until(&reads, None);

    fs::create_dir(&config).unwrap();
    while reads.recv_timeout(Duration::from_secs(1)).is_ok() {}
    fs::write(&file, "{\"a\": 3}").unwrap();
    read_until(&reads, Some("{\"a\": 3}"));
}

#[cfg(unix)]
#[test]
fn a_link_to_a_dotfiles_directory_is_followed_to_its_end() {
    let (_tempdir, dir) = canonical_tempdir();
    let dotfiles = dir.join("dotfiles");
    let config = dir.join("twigo");
    fs::create_dir(&dotfiles).unwrap();
    fs::create_dir(&config).unwrap();
    let target = dotfiles.join("settings.json");
    fs::write(&target, "{}").unwrap();
    let link = config.join("settings.json");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let (_watch, reads) = follow(&link);

    fs::write(&target, "{\"a\": 4}").unwrap();
    read_until(&reads, Some("{\"a\": 4}"));
    let temporary = dotfiles.join(".settings.json.tmp");
    fs::write(&temporary, "{\"a\": 5}").unwrap();
    fs::rename(&temporary, &target).unwrap();
    read_until(&reads, Some("{\"a\": 5}"));
}

#[cfg(unix)]
#[test]
fn a_way_ends_past_its_links_relative_ones_with_dot_dot_among_them_and_names_their_entries() {
    use std::os::unix::fs::symlink;
    let (_tempdir, root) = canonical_tempdir();
    fs::create_dir_all(root.join("real/twigo")).unwrap();
    fs::create_dir_all(root.join("home/.config")).unwrap();
    symlink("../real", root.join("home/dotfiles")).unwrap();
    symlink("../dotfiles/twigo", root.join("home/.config/twigo")).unwrap();
    symlink("loop-b", root.join("loop-a")).unwrap();
    symlink("loop-a", root.join("loop-b")).unwrap();
    let walk = |file: &str| way(&root.join(file));
    let ends = |entry: &str, links: &[&str]| Way {
        end: Some((root.join("real/twigo"), root.join(entry))),
        links: links.iter().map(|link| root.join(link)).collect(),
        missing_top: false,
    };
    let links = ["home/.config/twigo", "home/dotfiles"];

    assert_eq!(
        walk("home/.config/twigo/settings.json"),
        ends("real/twigo/settings.json", &links)
    );
    assert_eq!(
        walk("home/.config/twigo/later/settings.json"),
        ends("real/twigo/later", &links),
        "a directory made later"
    );
    assert_eq!(
        walk("real/twigo/settings.json"),
        ends("real/twigo/settings.json", &[])
    );
    let looped = walk("loop-a/settings.json");
    assert_eq!(looped.end, None);
    assert!(looped.links.contains(&root.join("loop-b")), "{looped:?}");
}

#[cfg(unix)]
#[test]
fn a_link_in_the_root_directory_is_followed_and_taken_to_stay_as_it_is() {
    let mut entries: Vec<_> = fs::read_dir("/")
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    let link = entries
        .into_iter()
        .find(|entry| entry.is_symlink() && entry.is_dir())
        .expect(
            "a link to a directory in the root directory, as macOS's /etc or a merged /usr's /bin",
        );
    let missing = format!("twigo-no-such-{}", std::process::id());
    let end = link.canonicalize().unwrap();
    assert_eq!(
        way(&link.join(&missing).join("settings.json")),
        Way {
            end: Some((end.clone(), end.join(&missing))),
            links: Vec::new(),
            missing_top: false,
        },
        "{link:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_way_is_walked_while_it_passes_a_link_or_ends_at_a_missing_top_level_directory() {
    let (_tempdir, root) = canonical_tempdir();
    fs::create_dir(root.join("real")).unwrap();
    std::os::unix::fs::symlink("real", root.join("link")).unwrap();
    let top = PathBuf::from(format!("/twigo-no-such-{}", std::process::id()));

    assert!(!way(&root.join("real/settings.json")).walked());
    assert!(way(&root.join("link/settings.json")).walked());
    assert!(way(&top.join("settings.json")).walked());
    assert!(way(&top.join("twigo/settings.json")).walked());
    assert!(!way(&top).walked(), "a file in the root directory");
}

#[cfg(unix)]
#[test]
fn the_root_directory_is_never_watched() {
    let (_tempdir, dir) = canonical_tempdir();
    std::os::unix::fs::symlink("/", dir.join("to-root")).unwrap();
    let files = vec![
        dir.join("to-root/settings.json"),
        PathBuf::from(format!(
            "/twigo-no-such-{}/settings.json",
            std::process::id()
        )),
    ];
    for file in &files {
        assert_eq!(way(file).end.unwrap().0, Path::new("/"), "{file:?}");
    }
    let (_watch, unseen) =
        Watch::start("test watch", fixed(files.clone()), |_| Read::Taken, || {}).unwrap();
    assert_eq!(
        unseen,
        files
            .into_iter()
            .map(|file| (file, ROOT.to_owned()))
            .collect::<Vec<_>>()
    );
}

thread_local! {
    static ASKED: RefCell<Vec<Asked>> = const { RefCell::new(Vec::new()) };
    static REFUSED: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Asked {
    Watch(PathBuf),
    Unwatch(PathBuf),
}

struct Asking;

impl Watcher for Asking {
    fn new<F: EventHandler>(_: F, _: notify_debouncer_full::notify::Config) -> Result<Self, Error> {
        Ok(Self)
    }

    fn watch(&mut self, path: &Path, _: RecursiveMode) -> Result<(), Error> {
        if path.ends_with("refused")
            || REFUSED.with_borrow(|refused| refused.contains(&path.to_owned()))
        {
            return Err(Error::new(ErrorKind::MaxFilesWatch).add_path(path.to_owned()));
        }
        ASKED.with_borrow_mut(|asked| asked.push(Asked::Watch(path.to_owned())));
        Ok(())
    }

    fn unwatch(&mut self, path: &Path) -> Result<(), Error> {
        ASKED.with_borrow_mut(|asked| asked.push(Asked::Unwatch(path.to_owned())));
        if path.exists() {
            Ok(())
        } else {
            Err(Error::watch_not_found())
        }
    }

    fn kind() -> WatcherKind {
        WatcherKind::NullWatcher
    }
}

fn asking() -> Watched<Asking> {
    Watched {
        debouncer: new_debouncer_opt(Config::default(), |_: DebounceEventResult| {}, NoCache)
            .unwrap(),
        dirs: HashSet::new(),
        targets: HashSet::new(),
        folders: HashSet::new(),
        ways: Vec::new(),
    }
}

fn followed(files: &[PathBuf]) -> Vec<Follow> {
    fixed(files.to_vec())()
}

fn asked() -> Vec<Asked> {
    let mut asked = ASKED.take();
    asked.sort();
    asked
}

#[test]
fn a_follow_that_finds_the_ways_as_they_were_unwatches_nothing_and_one_that_moves_only_what_left() {
    let (_tempdir, root) = canonical_tempdir();
    for dir in ["a", "b"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    let files = [
        root.join("a/settings.json"),
        root.join("b/keybindings.json"),
    ];
    let mut watched = asking();
    let both = || vec![Asked::Watch(root.join("a")), Asked::Watch(root.join("b"))];

    let files = followed(&files);
    watched.follow(&files, walk(&files));
    assert_eq!(asked(), both());
    watched.follow(&files, walk(&files));
    assert_eq!(asked(), both());

    fs::remove_dir(root.join("b")).unwrap();
    watched.follow(&files, walk(&files));
    assert_eq!(
        asked(),
        [
            Asked::Watch(root.clone()),
            Asked::Watch(root.join("a")),
            Asked::Unwatch(root.join("b")),
        ]
    );
    assert_eq!(watched.dirs, HashSet::from([root.clone(), root.join("a")]));
}

#[test]
fn a_directory_the_os_will_not_watch_leaves_its_files_unseen_and_the_others_watched() {
    let (_tempdir, root) = canonical_tempdir();
    for dir in ["a", "refused", "b"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    let files = [
        root.join("a/settings.json"),
        root.join("refused/settings.json"),
        root.join("b/settings.json"),
    ];
    let mut watched = asking();

    let unseen = watched.follow(&followed(&files), walk(&followed(&files)));
    assert_eq!(
        unseen,
        [(files[1].clone(), "OS file watch limit reached.".to_owned())]
    );
    assert_eq!(
        asked(),
        [Asked::Watch(root.join("a")), Asked::Watch(root.join("b"))]
    );
    assert_eq!(
        watched.dirs,
        HashSet::from([root.join("a"), root.join("b")])
    );
}

#[test]
fn a_directory_whose_watch_the_os_refuses_again_is_stopped_once_it_leaves_the_ways() {
    let (_tempdir, root) = canonical_tempdir();
    for dir in ["a", "b"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    let files = [root.join("a/settings.json"), root.join("b/settings.json")];
    let follows = followed(&files);
    let mut watched = asking();
    watched.follow(&follows, walk(&follows));
    asked();

    REFUSED.set(vec![root.join("b")]);
    let unseen = watched.follow(&follows, walk(&follows));
    assert_eq!(
        unseen,
        [(files[1].clone(), "OS file watch limit reached.".to_owned())]
    );
    asked();

    watched.follow(&follows[..1], walk(&follows[..1]));
    assert_eq!(
        asked(),
        [Asked::Watch(root.join("a")), Asked::Unwatch(root.join("b"))]
    );
    assert_eq!(watched.dirs, HashSet::from([root.join("a")]));
}

#[cfg(unix)]
#[test]
fn a_linked_directory_pointed_elsewhere_is_followed_to_its_new_end() {
    let (_tempdir, dir) = canonical_tempdir();
    let config = dir.join("twigo");
    for (name, text) in [("a", "a"), ("b", "b")] {
        fs::create_dir(dir.join(name)).unwrap();
        fs::write(dir.join(name).join("settings.json"), text).unwrap();
    }
    std::os::unix::fs::symlink("a", &config).unwrap();
    let (_watch, reads) = follow(&config.join("settings.json"));

    fs::remove_file(&config).unwrap();
    std::os::unix::fs::symlink("b", &config).unwrap();
    read_until(&reads, Some("b"));
    while reads.recv_timeout(Duration::from_secs(1)).is_ok() {}
    fs::write(dir.join("b/settings.json"), "b2").unwrap();
    read_until(&reads, Some("b2"));
}

#[cfg(unix)]
#[test]
fn a_link_in_a_watched_directory_pointed_elsewhere_is_followed_at_its_next_change() {
    let (_tempdir, root) = canonical_tempdir();
    fs::write(root.join("config.prod"), "prod").unwrap();
    fs::write(root.join("config.dev"), "dev").unwrap();
    let config = root.join("config");
    std::os::unix::fs::symlink("config.prod", &config).unwrap();
    let (_watch, reads) = follow(&config);
    while reads.recv_timeout(Duration::from_millis(600)).is_ok() {}

    fs::remove_file(&config).unwrap();
    std::os::unix::fs::symlink("config.dev", &config).unwrap();
    let pointed = Instant::now();
    read_until(&reads, Some("dev"));
    assert!(pointed.elapsed() < RECHECK / 2, "{:?}", pointed.elapsed());
}

#[cfg(unix)]
#[test]
fn a_walk_that_finds_every_way_as_it_was_reads_nothing() {
    let (_tempdir, root) = canonical_tempdir();
    fs::create_dir(root.join("dotfiles")).unwrap();
    fs::write(root.join("dotfiles/settings.json"), "{}").unwrap();
    std::os::unix::fs::symlink("dotfiles", root.join("twigo")).unwrap();
    let (_watch, reads) = follow(&root.join("twigo/settings.json"));
    while reads.recv_timeout(Duration::from_millis(600)).is_ok() {}

    assert!(reads.recv_timeout(RECHECK * 2).is_err());
}

#[cfg(unix)]
#[test]
fn a_way_that_gains_its_first_link_is_walked_from_then_on() {
    let (_tempdir, root) = canonical_tempdir();
    for name in ["a", "b"] {
        fs::create_dir(root.join(name)).unwrap();
        fs::write(root.join(name).join("settings.json"), name).unwrap();
    }
    let config = root.join("twigo");
    fs::create_dir(&config).unwrap();
    let (_watch, reads) = follow(&config.join("settings.json"));

    fs::remove_dir(&config).unwrap();
    std::os::unix::fs::symlink("a", &config).unwrap();
    read_until(&reads, Some("a"));
    while reads.recv_timeout(Duration::from_secs(1)).is_ok() {}
    fs::remove_file(&config).unwrap();
    std::os::unix::fs::symlink("b", &config).unwrap();
    read_until(&reads, Some("b"));
}

#[cfg(unix)]
#[test]
fn a_file_keeps_its_mode_and_its_group_and_a_new_one_only_its_user_reads() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let (_tempdir, dir) = canonical_tempdir();
    let target = dir.join("config");
    fs::write(&target, "apiVersion: v1\n").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
    let made = fs::metadata(&target).unwrap().gid();
    let groups = std::process::Command::new("id")
        .arg("-G")
        .output()
        .unwrap()
        .stdout;
    let group = String::from_utf8(groups)
        .unwrap()
        .split_whitespace()
        .filter_map(|gid| gid.parse::<u32>().ok())
        .find(|&gid| gid != made && std::os::unix::fs::chown(&target, None, Some(gid)).is_ok())
        .expect("a second group of the user that runs the tests");

    replace(&target, b"apiVersion: v1\nkind: Config\n").unwrap();
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "apiVersion: v1\nkind: Config\n"
    );
    let metadata = fs::metadata(&target).unwrap();
    assert_eq!(metadata.permissions().mode() & 0o777, 0o640);
    assert_eq!(metadata.gid(), group);

    let new = dir.join("settings.json");
    replace(&new, b"{}").unwrap();
    assert_eq!(
        fs::metadata(&new).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

/// Each entry of a followed folder with the text of its `extension.yaml`.
type Listed = Vec<(String, Option<String>)>;

/// A watch of the folder `dir` and of `extension.yaml` in each of its entries
/// that is no file, which sends what each read after a change finds.
fn follow_folder(dir: &Path) -> (Watch, Receiver<Listed>) {
    let (sender, reads) = mpsc::channel();
    let entries = |dir: &Path| {
        let mut entries: Vec<PathBuf> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().path())
            .filter(|entry| !entry.is_file())
            .collect();
        entries.sort();
        entries
    };
    let (asked, read) = (dir.to_owned(), dir.to_owned());
    let watch = Watch::start(
        "test watch",
        move || {
            std::iter::once(Follow::Entries(asked.clone()))
                .chain(
                    entries(&asked)
                        .into_iter()
                        .map(|entry| Follow::File(entry.join("extension.yaml"))),
                )
                .collect()
        },
        move |reading| {
            if !reading.first {
                let listed = entries(&read)
                    .into_iter()
                    .map(|entry| {
                        let name = entry.file_name().unwrap().to_string_lossy().into_owned();
                        (name, fs::read_to_string(entry.join("extension.yaml")).ok())
                    })
                    .collect();
                sender.send(listed).unwrap();
            }
            Read::Taken
        },
        || {},
    )
    .unwrap()
    .0;
    (watch, reads)
}

/// The next read that lists `entries`, within 5 s.
fn listed(reads: &Receiver<Listed>, entries: &[(&str, Option<&str>)]) {
    let entries: Listed = entries
        .iter()
        .map(|&(name, text)| (name.to_owned(), text.map(str::to_owned)))
        .collect();
    let deadline = Instant::now() + Duration::from_secs(5);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match reads.recv_timeout(left) {
            Ok(read) if read == entries => return,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    panic!("no read listed {entries:?}");
}

/// Past the reads of the changes made so far.
fn settle(reads: &Receiver<Listed>) {
    while reads.recv_timeout(Duration::from_millis(600)).is_ok() {}
}

#[test]
fn a_folder_made_later_is_followed_and_so_are_the_entries_that_come_and_go_in_it() {
    let (_tempdir, dir) = canonical_tempdir();
    let folder = dir.join("extensions");
    let (_watch, reads) = follow_folder(&folder);

    fs::create_dir(&folder).unwrap();
    listed(&reads, &[]);
    settle(&reads);
    fs::create_dir(folder.join("a")).unwrap();
    listed(&reads, &[("a", None)]);
    settle(&reads);
    fs::rename(folder.join("a"), folder.join("b")).unwrap();
    listed(&reads, &[("b", None)]);
    settle(&reads);
    fs::write(folder.join("b/extension.yaml"), "1").unwrap();
    listed(&reads, &[("b", Some("1"))]);
    settle(&reads);
    fs::write(folder.join("b/notes"), "").unwrap();
    assert!(
        reads.recv_timeout(Duration::from_secs(1)).is_err(),
        "a file of an entry that is not followed"
    );
    fs::remove_dir_all(folder.join("b")).unwrap();
    listed(&reads, &[]);
}

#[cfg(unix)]
#[test]
fn an_entry_that_is_a_link_to_a_folder_elsewhere_is_followed_to_its_end() {
    let (_tempdir, dir) = canonical_tempdir();
    let folder = dir.join("extensions");
    fs::create_dir(&folder).unwrap();
    for (checkout, text) in [("one", "1"), ("two", "3")] {
        fs::create_dir(dir.join(checkout)).unwrap();
        fs::write(dir.join(checkout).join("extension.yaml"), text).unwrap();
    }
    std::os::unix::fs::symlink(dir.join("one"), folder.join("a")).unwrap();
    let (_watch, reads) = follow_folder(&folder);
    settle(&reads);

    fs::write(dir.join("one/extension.yaml"), "2").unwrap();
    listed(&reads, &[("a", Some("2"))]);
    settle(&reads);
    fs::remove_file(folder.join("a")).unwrap();
    std::os::unix::fs::symlink(dir.join("two"), folder.join("a")).unwrap();
    listed(&reads, &[("a", Some("3"))]);
    settle(&reads);
    fs::write(dir.join("two/extension.yaml"), "4").unwrap();
    listed(&reads, &[("a", Some("4"))]);
}

#[cfg(unix)]
#[test]
fn a_followed_folder_that_is_a_link_is_watched_at_its_end() {
    let (_tempdir, dir) = canonical_tempdir();
    fs::create_dir(dir.join("dotfiles")).unwrap();
    std::os::unix::fs::symlink("dotfiles", dir.join("extensions")).unwrap();
    let (_watch, reads) = follow_folder(&dir.join("extensions"));
    settle(&reads);

    fs::write(dir.join("dotfiles/README.md"), "").unwrap();
    listed(&reads, &[]);
}
