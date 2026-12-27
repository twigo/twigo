use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::json;
use tempfile::TempDir;
use twigo_extension::index::Index;

use crate::{change, copy_folder, folders};

fn index(root: &Path, after: Option<&Path>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_twigo-extension"));
    command.arg("index").arg(root);
    if let Some(after) = after {
        command.arg("--after").arg(after);
    }
    command.output().unwrap()
}

fn written(output: &Output) -> Index {
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn refused(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn catalogue(names: &[&str]) -> TempDir {
    let root = tempfile::tempdir().unwrap();
    for name in names {
        copy_folder(&folders().join(name), &root.path().join(name));
    }
    root
}

#[test]
fn the_index_holds_each_extension_by_name_with_its_text_logo_and_examples() {
    let root = catalogue(&["widgets", "cluster-api"]);
    fs::write(root.path().join("widgets/icon.svg"), "<svg/>").unwrap();
    fs::create_dir(root.path().join(".drafts")).unwrap();
    fs::write(root.path().join(".drafts/extension.yaml"), "title: [").unwrap();
    fs::create_dir(root.path().join("notes")).unwrap();
    fs::write(root.path().join("README.md"), "A catalogue.").unwrap();

    let index = written(&index(root.path(), None));

    let names: Vec<&str> = index.extensions.iter().map(|one| &*one.name).collect();
    assert_eq!(names, ["cluster-api", "widgets"]);
    let [cluster_api, widgets] = &index.extensions[..] else {
        panic!("{names:?}");
    };
    let text = fs::read_to_string(folders().join("widgets/extension.yaml")).unwrap();
    assert_eq!(widgets.extension, text);
    assert_eq!(widgets.icon.as_deref(), Some("<svg/>"));
    assert_eq!(cluster_api.icon, None);
    assert_eq!(widgets.examples.len(), 3);
    let degraded = &widgets.examples[0];
    assert_eq!(degraded.object["metadata"]["name"], "sprocket");
    let columns: Vec<&str> = degraded.cells.keys().map(String::as_str).collect();
    assert_eq!(columns, ["Name", "Ready", "Phase"], "in the columns' order");
    assert_eq!(degraded.lists["gadgets"].len(), 4);
    assert!(degraded.now.is_some());
}

#[test]
fn a_folder_that_does_not_hold_keeps_the_index_from_being_written() {
    let root = catalogue(&["widgets", "cluster-api"]);
    change(
        &root.path().join("widgets"),
        "expected/pod.yaml",
        "name: sprocket",
        "name: cog",
    );

    let said = refused(&index(root.path(), None));

    assert_eq!(
        said,
        format!(
            "{}: expected/pod.yaml: page.vitals[0].value.link.name: expected \"cog\", said \"sprocket\"\n",
            root.path().join("widgets").display()
        )
    );
}

#[test]
fn a_change_of_text_or_logo_needs_a_greater_version() {
    let root = catalogue(&["widgets", "cluster-api"]);
    let widgets = root.path().join("widgets");
    let published = tempfile::tempdir().unwrap();
    let after = published.path().join("index.json");
    fs::write(&after, index(root.path(), None).stdout).unwrap();
    let next = || index(root.path(), Some(&after));
    written(&next());

    change(&widgets, "extension.yaml", "holds it back", "keeps it back");
    let said = refused(&next());
    assert!(
        said.contains("widgets: extension.yaml: version: is still 0.1.0"),
        "{said}"
    );
    change(
        &widgets,
        "extension.yaml",
        "version: 0.1.0",
        "version: 0.2.0",
    );
    written(&next());
    change(
        &widgets,
        "extension.yaml",
        "version: 0.2.0",
        "version: 0.0.9",
    );
    let said = refused(&next());
    assert!(
        said.contains("widgets: extension.yaml: version: went down from 0.1.0 to 0.0.9"),
        "{said}"
    );

    fs::write(&after, index(root.path(), None).stdout).unwrap();
    fs::write(widgets.join("icon.svg"), "<svg/>").unwrap();
    let said = refused(&next());
    assert!(said.contains("is still 0.0.9"), "{said}");
}

#[test]
fn an_extension_may_be_new_or_gone_since_the_published_index() {
    let before = catalogue(&["widgets"]);
    let after = before.path().join("index.json");
    fs::write(&after, index(before.path(), None).stdout).unwrap();
    let root = catalogue(&["cluster-api"]);

    let next = written(&index(root.path(), Some(&after)));

    assert_eq!(next.extensions.len(), 1);
    fs::write(&after, "<html>").unwrap();
    let said = refused(&index(root.path(), Some(&after)));
    assert!(said.contains("index.json: "), "{said}");
}

#[test]
fn a_reader_passes_over_what_it_does_not_know() {
    let index: Index = serde_json::from_value(json!({
        "served": "2027-01-01",
        "extensions": [{
            "name": "widgets",
            "extension": "title: Widgets",
            "icon": null,
            "stars": 5,
            "examples": [{ "object": {}, "shows": "a widget" }],
        }],
    }))
    .unwrap();

    assert_eq!(index.extensions[0].examples.len(), 1);
}
