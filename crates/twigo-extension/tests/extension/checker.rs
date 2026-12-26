use std::fs;
use std::path::Path;
use std::process::Command;

use tempfile::TempDir;
use twigo_extension::check;

use crate::folders;

#[test]
fn every_extension_of_the_tests_holds() {
    for folder in fs::read_dir(folders()).unwrap() {
        let folder = folder.unwrap().path();
        assert_eq!(
            check::folder(&folder, false),
            Vec::<String>::new(),
            "{}",
            folder.display()
        );
    }
}

/// A copy of the widgets extension to break.
fn widgets() -> TempDir {
    let copy = tempfile::tempdir().unwrap();
    copy_folder(&folders().join("widgets"), copy.path());
    copy
}

fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_folder(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).unwrap();
        }
    }
}

fn change(folder: &TempDir, file: &str, from: &str, to: &str) {
    let path = folder.path().join(file);
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains(from), "{file} has no {from}");
    fs::write(path, text.replacen(from, to, 1)).unwrap();
}

#[test]
fn a_difference_is_said_where_the_two_part() {
    let folder = widgets();
    change(&folder, "expected/pod.yaml", "name: sprocket", "name: cog");
    assert_eq!(
        check::folder(folder.path(), false),
        ["expected/pod.yaml: page.vitals[0].value.link.name: expected \"cog\", said \"sprocket\""]
    );
}

#[test]
fn an_expression_that_fails_fails_the_check() {
    let folder = widgets();
    change(
        &folder,
        "examples/healthy.yaml",
        "className: small",
        "klass: small",
    );
    let failures = check::folder(folder.path(), false);
    assert!(
        failures[0].starts_with("examples/healthy.yaml: overview.sentence: No such key"),
        "{failures:#?}"
    );
}

#[test]
fn a_list_that_is_not_read_fails_the_check() {
    let folder = widgets();
    change(&folder, "examples/healthy.yaml", "gadgets:", "gadgetz:");
    assert_eq!(
        check::folder(folder.path(), true),
        ["examples/healthy.yaml: `lists` has `gadgetz`, which `reads` does not"]
    );
}

#[test]
fn a_kind_that_says_something_needs_an_example() {
    let folder = widgets();
    fs::remove_file(folder.path().join("examples/pod.yaml")).unwrap();
    assert_eq!(
        check::folder(folder.path(), false),
        ["kinds[1]: no example is of Pod"]
    );
}

#[test]
fn an_update_writes_what_then_holds() {
    let folder = widgets();
    fs::remove_dir_all(folder.path().join("expected")).unwrap();
    assert_eq!(check::folder(folder.path(), false).len(), 3);
    assert_eq!(check::folder(folder.path(), true), Vec::<String>::new());
    assert_eq!(check::folder(folder.path(), false), Vec::<String>::new());
}

#[test]
fn the_binary_fails_where_a_folder_does() {
    let folder = widgets();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_twigo-extension"))
            .arg("check")
            .arg(folder.path())
            .output()
            .unwrap()
    };
    assert!(run().status.success());
    change(
        &folder,
        "extension.yaml",
        "title: Widgets",
        "titel: Widgets",
    );
    let output = run();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stdout).contains("unknown field `titel`"));
}
