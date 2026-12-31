use std::fs;
use std::process::Command;

use tempfile::TempDir;
use twigo_extension::check;

use crate::{change, copy_folder, folders};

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

#[test]
fn a_difference_is_said_where_the_two_part() {
    let folder = widgets();
    change(
        folder.path(),
        "expected/pod.yaml",
        "name: sprocket",
        "name: cog",
    );
    assert_eq!(
        check::folder(folder.path(), false),
        ["expected/pod.yaml: page.vitals[0].value.link.name: expected \"cog\", said \"sprocket\""]
    );
}

#[test]
fn an_expression_that_fails_fails_the_check() {
    let folder = widgets();
    change(
        folder.path(),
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
    change(
        folder.path(),
        "examples/healthy.yaml",
        "gadgets:",
        "gadgetz:",
    );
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
fn a_key_that_an_example_does_not_have_fails_the_check() {
    let folder = widgets();
    change(folder.path(), "examples/healthy.yaml", "now:", "nwo:");
    let failures = check::folder(folder.path(), false);
    assert!(
        failures[0].starts_with("examples/healthy.yaml: ") && failures[0].contains("nwo"),
        "{failures:#?}"
    );
}

#[test]
fn an_action_needs_an_example_it_can_be_done_with() {
    let folder = widgets();
    fs::remove_file(folder.path().join("examples/degraded.yaml")).unwrap();
    assert_eq!(
        check::folder(folder.path(), false),
        ["kinds[0].actions[0]: no example is of a Widget that `repair` can be done with"]
    );
}

#[test]
fn what_an_example_gives_an_action_is_held_to_it() {
    let cases = [
        (
            "repair: { zone: c }",
            "stop: {}",
            "Widget has no action `stop`",
        ),
        (
            "{ zone: c }",
            "{ zones: c }",
            "actions.repair: has no input `zones`",
        ),
        (
            "{ zone: c }",
            "{ zone: b }",
            "actions.repair: \"Zone\" \"b\" is none of its options",
        ),
        (
            "user: { username: ann }\n",
            "",
            "actions.repair: reads `user`, so the example needs one",
        ),
        (
            "className: standard",
            "className: standard\n    paused: true",
            "actions.repair: cannot be done with this object",
        ),
    ];
    for (from, to, said) in cases {
        let folder = widgets();
        change(folder.path(), "examples/degraded.yaml", from, to);
        assert_eq!(
            check::folder(folder.path(), true)[0],
            format!("examples/degraded.yaml: {said}")
        );
    }
}

#[test]
fn an_action_that_never_comes_out_the_same_fails_the_check() {
    let folder = widgets();
    let labels = (0..20).fold("    labels:\n".to_owned(), |labels, label| {
        format!("{labels}      l{label}: x\n")
    });
    change(
        folder.path(),
        "examples/degraded.yaml",
        "    labels:\n",
        &labels,
    );
    change(
        folder.path(),
        "extension.yaml",
        "The gadgets of zone ${inputs.zone} go one after the other.",
        "${object.metadata.labels.map(l, l).join(', ')}",
    );
    assert_eq!(
        check::folder(folder.path(), true)[0],
        "examples/degraded.yaml: actions.repair: comes out another way each time; a list made from a map has to be sorted"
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
        folder.path(),
        "extension.yaml",
        "title: Widgets",
        "titel: Widgets",
    );
    let output = run();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stdout).contains("unknown field `titel`"));
}
