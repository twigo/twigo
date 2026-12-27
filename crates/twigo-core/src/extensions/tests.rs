use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use twigo_extension::index::{Entry, Index};
use twigo_kube::files::Read;
use twigo_log::problems;

use super::*;
use crate::Started;
use crate::testing::{self, TestCore, until};

mod previews;

fn file(title: &str) -> String {
    twigo_extension::testing::file(
        title,
        "- group: example.com\n  kind: Widget\n  resource: widgets\n  versions: [v1]\n  health: healthy",
    )
}

fn write(folder: &Path, name: &str, text: &str) {
    fs::create_dir_all(folder).unwrap();
    fs::write(folder.join(name), text).unwrap();
}

fn installed(extensions: &UserExtensions) -> Vec<(String, Option<String>)> {
    let wire = extensions.wire.borrow();
    let of = wire.installed.iter().map(|extension| {
        let title = match &extension.file {
            ExtensionFile::Used(about) => Some(about.title.clone()),
            ExtensionFile::Refused { .. } => None,
        };
        (extension.name.clone(), title)
    });
    of.collect()
}

fn used(extensions: &UserExtensions) -> Vec<String> {
    let set = extensions.current();
    set.iter()
        .map(|extension| extension.title.clone())
        .collect()
}

fn opened(dir: PathBuf) -> Arc<UserExtensions> {
    let kept = dir.with_extension("json");
    UserExtensions::open(dir, kept)
}

fn one(name: &str, title: Option<&str>) -> (String, Option<String>) {
    (name.to_owned(), title.map(str::to_owned))
}

#[tokio::test]
async fn the_folder_is_followed_as_extensions_come_break_mend_link_and_go() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("extensions");
    let extensions = opened(dir.clone());
    let (reporter, _reports) = twigo_panic::reports();
    extensions.watch(&reporter);
    let is = |wanted: &[(String, Option<String>)]| installed(&extensions) == wanted;
    assert!(is(&[]));

    write(&dir.join(".hidden"), FILE, &file("Hidden"));
    write(&dir, "notes.txt", "not a folder");
    let widgets = dir.join("widgets");
    write(&widgets, FILE, &file("Widgets"));
    let held = [one("widgets", Some("Widgets"))];
    until("a folder made later", || is(&held)).await;
    assert_eq!(used(&extensions), ["Widgets"]);

    write(&widgets, ICON, "<svg/>");
    until("an icon", || {
        let wire = extensions.wire.borrow();
        wire.installed[0].icon.as_deref() == Some("<svg/>")
    })
    .await;

    write(&widgets, FILE, "title: [\n");
    until("a broken file", || is(&[one("widgets", None)])).await;
    assert_eq!(used(&extensions), Vec::<String>::new());
    write(&widgets, FILE, &file("Mended"));
    until("a mended file", || is(&[one("widgets", Some("Mended"))])).await;

    let elsewhere = root.path().join("elsewhere");
    write(&elsewhere, FILE, &file("Gadgets"));
    symlink(&elsewhere, dir.join("gadgets")).unwrap();
    let both = |title| [one("gadgets", Some(title)), one("widgets", Some("Mended"))];
    until("a linked folder", || is(&both("Gadgets"))).await;
    write(&elsewhere, FILE, &file("Gizmos"));
    until("a save at the link's end", || is(&both("Gizmos"))).await;

    fs::remove_dir_all(&widgets).unwrap();
    until("a folder removed", || is(&[one("gadgets", Some("Gizmos"))])).await;
    fs::remove_file(dir.join("gadgets")).unwrap();
    until("a link removed", || is(&[])).await;
    assert_eq!(used(&extensions), Vec::<String>::new());
}

#[test]
fn a_file_written_halfway_is_waited_out_and_one_left_broken_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let widgets = root.path().join("widgets");
    write(&widgets, FILE, &file("Widgets"));
    let extensions = opened(root.path().to_owned());
    let set = extensions.subscribe();

    assert!(matches!(extensions.read(), Read::Taken));
    assert!(
        !set.has_changed().unwrap(),
        "the same text makes no new set"
    );

    write(&widgets, FILE, "title: [\n");
    assert!(matches!(extensions.read(), Read::Torn(_)));
    assert_eq!(used(&extensions), ["Widgets"]);
    assert_eq!(installed(&extensions), [one("widgets", Some("Widgets"))]);

    assert!(matches!(extensions.read(), Read::Taken));
    assert_eq!(used(&extensions), Vec::<String>::new());
    assert_eq!(installed(&extensions), [one("widgets", None)]);
}

#[test]
fn a_change_the_page_has_no_word_of_is_said_again_and_the_same_text_is_not() {
    let root = tempfile::tempdir().unwrap();
    let widgets = root.path().join("widgets");
    let kinds = |sentence: &str| {
        let kind = "- group: example.com\n  kind: Widget\n  resource: widgets\n  versions: [v1]\n  overview: { sentence: ";
        twigo_extension::testing::file("Widgets", &format!("{kind}{sentence} }}"))
    };
    write(&widgets, FILE, &kinds("One"));
    let extensions = opened(root.path().to_owned());
    let mut wire = extensions.wire.subscribe();
    let said = wire.borrow_and_update().clone();

    extensions.read();
    assert!(!wire.has_changed().unwrap());
    write(&widgets, FILE, &kinds("Two"));
    extensions.read();
    assert!(wire.has_changed().unwrap());
    assert_eq!(*wire.borrow(), said);
}

#[test]
fn what_goes_for_a_moment_keeps_its_extension_and_what_is_gone_does_not() {
    let root = tempfile::tempdir().unwrap();
    let dotfiles = root.path().join("dotfiles");
    let held = dotfiles.join("extensions");
    write(&held.join("folder"), FILE, &file("Folder"));
    write(&dotfiles.join("linked"), FILE, &file("Linked"));
    symlink(dotfiles.join("linked"), held.join("linked")).unwrap();
    write(&dotfiles, "one.yaml", &file("One"));
    fs::create_dir(held.join("one")).unwrap();
    symlink(dotfiles.join("one.yaml"), held.join("one").join(FILE)).unwrap();
    let dir = root.path().join("extensions");
    symlink(&held, &dir).unwrap();
    let extensions = opened(dir.clone());
    let all = ["Folder", "Linked", "One"];
    assert_eq!(used(&extensions), all);

    let aside = root.path().join("aside");
    let parts = [
        held.join("folder"),
        dotfiles.join("linked"),
        dotfiles.join("one.yaml"),
    ];
    for part in parts.iter().chain([&dir]) {
        fs::rename(part, &aside).unwrap();
        assert!(matches!(extensions.read(), Read::Torn(_)), "{part:?}");
        assert_eq!(used(&extensions), all, "{part:?}");
        fs::rename(&aside, part).unwrap();
        assert!(matches!(extensions.read(), Read::Taken), "{part:?}");
        assert_eq!(used(&extensions), all, "{part:?}");
    }

    fs::create_dir(&aside).unwrap();
    for part in &parts {
        fs::rename(part, aside.join(part.file_name().unwrap())).unwrap();
    }
    while let Read::Torn(wait) = extensions.read() {
        std::thread::sleep(wait);
    }
    assert_eq!(
        installed(&extensions),
        [one("linked", None), one("one", None)]
    );
}

#[test]
fn reveal_shows_the_folder_of_an_extension_and_makes_the_one_that_holds_them() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("extensions");
    let extensions = opened(dir.clone());
    assert_eq!(extensions.to_reveal(None).unwrap(), dir);
    assert!(dir.is_dir());

    write(&dir.join("widgets"), FILE, &file("Widgets"));
    extensions.read();
    assert_eq!(
        extensions.to_reveal(Some("widgets")).unwrap(),
        dir.join("widgets")
    );
    let refused = extensions.to_reveal(Some("..")).unwrap_err();
    assert_eq!(refused.code, ErrorCode::FileUnrevealed);
}

fn entry(name: &str, title: &str, version: &str) -> Entry {
    Entry {
        name: name.to_owned(),
        extension: file(title).replace("version: 0.1.0", &format!("version: {version}")),
        icon: Some(format!("<svg>{title}</svg>")),
        examples: Vec::new(),
    }
}

fn newer(name: &str) -> Entry {
    let mut entry = entry(name, "Newer", "0.1.0");
    entry.extension = entry.extension.replace(">=0.1", ">=999");
    entry
}

struct Served {
    url: String,
    answer: Arc<Mutex<(&'static str, Vec<u8>)>>,
    open: watch::Sender<bool>,
    requests: Arc<AtomicUsize>,
}

impl Served {
    async fn start(entries: &[Entry]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let served = Served {
            url: format!("http://{}/index.json", listener.local_addr().unwrap()),
            answer: Arc::new(Mutex::new(("200 OK", Vec::new()))),
            open: watch::Sender::new(true),
            requests: Arc::default(),
        };
        served.offers(entries);
        let (answer, open, requests) = (
            Arc::clone(&served.answer),
            served.open.subscribe(),
            Arc::clone(&served.requests),
        );
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(stream.read_u8().await.unwrap());
                }
                requests.fetch_add(1, Ordering::SeqCst);
                open.clone().wait_for(|open| *open).await.unwrap();
                let (status, body) = answer.lock().unwrap().clone();
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).await.unwrap();
                stream.write_all(&body).await.unwrap();
            }
        });
        served
    }

    fn offers(&self, entries: &[Entry]) {
        let index = Index {
            extensions: entries.to_vec(),
        };
        *self.answer.lock().unwrap() = ("200 OK", serde_json::to_vec(&index).unwrap());
    }

    fn fails(&self, status: &'static str) {
        *self.answer.lock().unwrap() = (status, Vec::new());
    }

    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

fn core_over(data: &Path, served: &Served) -> Started {
    let (core, _) = TestCore::new(data)
        .kubeconfig(&testing::kubeconfig(&[], None))
        .start();
    core.set_extensions_index(served.url.clone());
    core
}

async fn pass(minutes: u64) {
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(60 * minutes)).await;
    tokio::time::resume();
}

fn offered(core: &Core) -> Option<Vec<(String, String)>> {
    let wire = core.extensions.wire.borrow();
    let offered = wire.offered.as_ref()?.iter();
    Some(
        offered
            .map(|offer| (offer.name.clone(), offer.about.version.clone()))
            .collect(),
    )
}

fn held(extensions: &UserExtensions) -> Vec<(String, Option<String>, bool)> {
    let wire = extensions.wire.borrow();
    let held = wire.installed.iter().map(|extension| {
        let version = match &extension.file {
            ExtensionFile::Used(about) => Some(about.version.clone()),
            ExtensionFile::Refused { .. } => None,
        };
        (extension.name.clone(), version, extension.own)
    });
    held.collect()
}

fn from_store(name: &str, version: &str) -> (String, Option<String>, bool) {
    (name.to_owned(), Some(version.to_owned()), false)
}

fn named(entries: &[(&str, &str)]) -> Option<Vec<(String, String)>> {
    let entries = entries
        .iter()
        .map(|(name, version)| ((*name).to_owned(), (*version).to_owned()));
    Some(entries.collect())
}

#[tokio::test]
async fn the_store_offers_what_this_twigo_reads_for_an_hour_and_a_failed_read_holds_nothing() {
    let root = tempfile::tempdir().unwrap();
    let served = Served::start(&[
        entry("widgets", "Widgets", "0.1.0"),
        newer("cogs"),
        entry("gadgets", "Gadgets", "1.0.0"),
    ])
    .await;
    let core = core_over(root.path(), &served);
    served.fails("503 Service Unavailable");
    let log = twigo_log::capture();

    for _ in 0..2 {
        let unread = core.extensions_refresh().await.unwrap_err();
        assert_eq!(unread.code, ErrorCode::ExtensionsUnreachable);
        assert!(unread.message.contains("503"), "{unread:?}");
    }
    assert_eq!(offered(&core), None);
    assert_eq!(served.requests(), 2, "a failed read holds nothing");
    let warned = log
        .lines()
        .into_iter()
        .filter(|line| line["level"] == "WARN");
    assert_eq!(warned.count(), 1, "a change of state, not each repeat");

    let all = named(&[("gadgets", "1.0.0"), ("widgets", "0.1.0")]);
    served.offers(&[
        entry("widgets", "Widgets", "0.1.0"),
        newer("cogs"),
        entry("gadgets", "Gadgets", "1.0.0"),
    ]);
    core.extensions_refresh().await.unwrap();
    assert_eq!(offered(&core), all);
    assert_eq!(held(&core.extensions), []);

    served.offers(&[entry("widgets", "Widgets", "0.2.0")]);
    pass(59).await;
    core.extensions_refresh().await.unwrap();
    assert_eq!((served.requests(), offered(&core)), (3, all.clone()));

    pass(2).await;
    served.fails("500 Internal Server Error");
    core.extensions_refresh().await.unwrap_err();
    assert_eq!(offered(&core), all, "what was offered stays offered");
    served.offers(&[entry("widgets", "Widgets", "0.2.0")]);
    core.extensions_refresh().await.unwrap();
    assert_eq!(offered(&core), named(&[("widgets", "0.2.0")]));
    assert_eq!(served.requests(), 5);
}

#[tokio::test]
async fn a_proxy_that_does_not_answer_keeps_its_password_out_of_the_error_and_the_log() {
    let log = twigo_log::capture();
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let env = ProxyEnv::from_vars(|name| {
        (name == "HTTPS_PROXY").then(|| format!("http://person:hunter2@{closed}"))
    });
    let reader = store::Reader::default();
    let error = reader
        .read(&env, |_| panic!("nothing was read"))
        .await
        .unwrap_err();
    assert!(error.message.contains("onnection refused"), "{error:?}");
    assert!(!format!("{error:?}").contains("hunter2"), "{error:?}");
    let lines = log.lines();
    assert_eq!(lines.len(), 1);
    assert!(!format!("{lines:?}").contains("hunter2"), "{lines:?}");
}

#[tokio::test]
async fn a_second_caller_waits_for_the_read_of_the_first() {
    let root = tempfile::tempdir().unwrap();
    let served = Served::start(&[entry("widgets", "Widgets", "0.1.0")]).await;
    served.open.send_replace(false);
    let core = core_over(root.path(), &served);

    let (first, second, ()) = tokio::join!(
        core.extensions_refresh(),
        core.extensions_refresh(),
        async {
            until("a request", || served.requests() == 1).await;
            served.open.send_replace(true);
        }
    );

    first.unwrap();
    second.unwrap();
    assert_eq!(served.requests(), 1);
}

#[tokio::test]
async fn an_extension_is_installed_updated_and_removed_and_a_restart_finds_it_so() {
    let root = tempfile::tempdir().unwrap();
    let served = Served::start(&[entry("widgets", "Widgets", "0.1.0")]).await;
    let core = core_over(root.path(), &served);
    let unoffered = core.extension_install("widgets".to_owned()).await;
    assert_eq!(unoffered.unwrap_err().code, ErrorCode::ExtensionsNotFound);
    core.extensions_refresh().await.unwrap();

    core.extension_install("widgets".to_owned()).await.unwrap();

    assert_eq!(held(&core.extensions), [from_store("widgets", "0.1.0")]);
    assert_eq!(used(&core.extensions), ["Widgets"]);
    let icon = core.extensions.wire.borrow().installed[0].icon.clone();
    assert_eq!(icon.as_deref(), Some("<svg>Widgets</svg>"));
    let first = core.extensions.current();
    pass(61).await;
    core.extensions_refresh().await.unwrap();
    core.extension_install("widgets".to_owned()).await.unwrap();
    assert_eq!(core.extensions.current(), first, "the same extension");
    assert!(Arc::ptr_eq(
        core.extensions.current().iter().next().unwrap(),
        first.iter().next().unwrap()
    ));

    served.offers(&[entry("widgets", "Widgets 2", "0.2.0")]);
    pass(61).await;
    core.extensions_refresh().await.unwrap();
    assert_eq!(used(&core.extensions), ["Widgets"], "not until asked");
    core.extension_install("widgets".to_owned()).await.unwrap();
    assert_eq!(used(&core.extensions), ["Widgets 2"]);

    drop(core);
    let core = core_over(root.path(), &served);
    assert_eq!(held(&core.extensions), [from_store("widgets", "0.2.0")]);
    assert_eq!(used(&core.extensions), ["Widgets 2"]);
    assert_eq!(offered(&core), None);
    core.extension_remove("widgets".to_owned()).await.unwrap();
    assert_eq!(held(&core.extensions), []);
    assert_eq!(used(&core.extensions), Vec::<String>::new());
    let gone = core.extension_remove("widgets".to_owned()).await;
    assert_eq!(gone.unwrap_err().code, ErrorCode::ExtensionsNotFound);

    drop(core);
    let core = core_over(root.path(), &served);
    assert_eq!(held(&core.extensions), []);
}

#[tokio::test]
async fn what_cannot_be_written_is_not_installed_and_stays_installed() {
    let root = tempfile::tempdir().unwrap();
    let served = Served::start(&[
        entry("widgets", "Widgets", "0.1.0"),
        entry("gadgets", "Gadgets", "1.0.0"),
    ])
    .await;
    let core = core_over(root.path(), &served);
    core.extensions_refresh().await.unwrap();
    core.extension_install("widgets".to_owned()).await.unwrap();
    let kept = root.path().join("extensions.json");
    fs::remove_file(&kept).unwrap();
    fs::create_dir(&kept).unwrap();

    let installed = core.extension_install("gadgets".to_owned()).await;
    assert_eq!(installed.unwrap_err().code, ErrorCode::ExtensionsUnsaved);
    let removed = core.extension_remove("widgets".to_owned()).await;
    assert_eq!(removed.unwrap_err().code, ErrorCode::ExtensionsUnsaved);

    core.extensions.read();
    assert_eq!(held(&core.extensions), [from_store("widgets", "0.1.0")]);
    assert_eq!(used(&core.extensions), ["Widgets"]);
}

#[test]
fn a_folder_of_the_person_s_takes_the_place_of_an_installed_one_of_its_name() {
    let root = tempfile::tempdir().unwrap();
    let (dir, kept) = (
        root.path().join("extensions"),
        root.path().join("kept.json"),
    );
    let from_the_store = Installed {
        entry: Arc::new(entry("widgets", "Store", "1.0.0")),
        given: Extension::read("widgets", &file("Store")).map(Arc::new),
    };
    store::save(
        &kept,
        &BTreeMap::from([("widgets".to_owned(), from_the_store)]),
    )
    .unwrap();
    let extensions = UserExtensions::open(dir.clone(), kept);
    assert_eq!(used(&extensions), ["Store"]);

    let widgets = dir.join("widgets");
    write(&widgets, FILE, &file("Own"));
    extensions.read();
    assert_eq!(used(&extensions), ["Own"]);
    let own = |version: Option<&str>| ("widgets".to_owned(), version.map(str::to_owned), true);
    assert_eq!(held(&extensions), [own(Some("0.1.0"))]);

    write(&widgets, FILE, "title: [\n");
    while let Read::Torn(wait) = extensions.read() {
        std::thread::sleep(wait);
    }
    assert_eq!(
        used(&extensions),
        Vec::<String>::new(),
        "refused, not replaced"
    );
    assert_eq!(held(&extensions), [own(None)]);

    fs::remove_dir_all(&widgets).unwrap();
    while let Read::Torn(wait) = extensions.read() {
        std::thread::sleep(wait);
    }
    assert_eq!(used(&extensions), ["Store"]);
    assert_eq!(held(&extensions), [from_store("widgets", "1.0.0")]);
}

#[tokio::test]
async fn an_installed_text_this_twigo_cannot_read_is_refused_and_can_be_removed() {
    let root = tempfile::tempdir().unwrap();
    let served = Served::start(&[]).await;
    let unread = Installed {
        entry: Arc::new(newer("cogs")),
        given: Err(refused(String::new())),
    };
    let kept = root.path().join("extensions.json");
    store::save(&kept, &BTreeMap::from([("cogs".to_owned(), unread)])).unwrap();

    let core = core_over(root.path(), &served);

    assert_eq!(held(&core.extensions), [("cogs".to_owned(), None, false)]);
    assert_eq!(used(&core.extensions), Vec::<String>::new());
    core.extension_remove("cogs".to_owned()).await.unwrap();
    assert_eq!(held(&core.extensions), []);
}

const KEPT: &str = include_str!("../../tests/kept/extensions.json");

#[test]
fn the_kept_extensions_read_to_their_values_and_write_back_to_their_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("read.json");
    fs::write(&path, KEPT).unwrap();

    let installed = store::installed(&path);

    let names: Vec<&str> = installed.keys().map(String::as_str).collect();
    assert_eq!(names, ["gadgets", "widgets"]);
    let gadgets = &installed["gadgets"];
    assert_eq!(gadgets.entry.icon, None);
    assert_eq!(gadgets.entry.examples, []);
    let version = gadgets.given.as_ref().unwrap().version.to_string();
    assert_eq!(version, "1.2.0");
    let widgets = &installed["widgets"];
    assert_eq!(widgets.given.as_ref().unwrap().title, "Widgets");
    assert_eq!(widgets.entry.icon.as_deref(), Some("<svg/>"));
    let [example] = &widgets.entry.examples[..] else {
        panic!("{:?}", widgets.entry.examples);
    };
    assert_eq!(example.object["metadata"]["namespace"], "shop");
    assert_eq!(example.cells["Ready"], "1/3");
    assert_eq!(example.lists["gadgets"], Vec::<serde_json::Value>::new());
    assert_eq!(example.now, Some("2026-01-02T03:04:05Z".parse().unwrap()));
    let written = dir.path().join("written.json");
    store::save(&written, &installed).unwrap();
    assert_eq!(fs::read_to_string(written).unwrap(), KEPT);
}

#[test]
fn an_unreadable_list_of_installed_extensions_is_set_aside_and_says_so() {
    for text in [
        "{ not json",
        r#"{"version": 2, "extensions": []}"#,
        r#"{"version": 1}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("extensions.json");
        fs::write(&path, text).unwrap();
        problems::clear(ErrorCode::ExtensionsSetAside);
        let log = twigo_log::capture();

        let extensions = UserExtensions::open(dir.path().join("extensions"), path);

        assert_eq!(held(&extensions), [], "{text}");
        let listed = problems::watch()
            .borrow()
            .iter()
            .any(|problem| problem.code == ErrorCode::ExtensionsSetAside);
        assert!(listed, "{text}");
        let levels: Vec<_> = log
            .lines()
            .into_iter()
            .map(|line| line["level"].clone())
            .collect();
        assert_eq!(levels, ["ERROR"], "{text}");
        let aside = dir.path().join("extensions.json.unreadable");
        assert_eq!(fs::read_to_string(aside).unwrap(), text);
    }
}
