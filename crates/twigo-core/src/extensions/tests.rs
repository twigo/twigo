use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::time::Duration;

use twigo_kube::files::Read;

use super::*;

fn file(title: &str) -> String {
    format!(
        "title: {title}\nversion: 0.1.0\ntwigo: \">=0.1\"\nsummary: x.\nkinds:\n  - group: example.com\n    kind: Widget\n    resource: widgets\n    versions: [v1]\n    health: healthy\n"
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
            ExtensionFile::Used { title, .. } => Some(title.clone()),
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

fn one(name: &str, title: Option<&str>) -> (String, Option<String>) {
    (name.to_owned(), title.map(str::to_owned))
}

async fn until(what: &str, done: impl Fn() -> bool) {
    let waited = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), waited)
        .await
        .unwrap_or_else(|_| panic!("never saw {what}"));
}

#[tokio::test]
async fn the_folder_is_followed_as_extensions_come_break_mend_link_and_go() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("extensions");
    let extensions = UserExtensions::open(dir.clone());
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
    let extensions = UserExtensions::open(root.path().to_owned());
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
    let extensions = UserExtensions::open(dir.clone());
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
    let extensions = UserExtensions::open(dir.clone());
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
