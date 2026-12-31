mod actions;
mod checker;
mod faults;
mod health;
mod index;
mod pages;
mod schema;
mod set;

use std::fs;
use std::path::{Path, PathBuf};

use twigo_extension::testing;
use twigo_extension::{Extension, Fault, Kind};

fn read(yaml: &str) -> Result<Extension, Fault> {
    Extension::read("widgets", yaml)
}

/// A file whose kinds are `kinds`, written as list items from the first column.
fn file(kinds: &str) -> String {
    testing::file("Widgets", kinds)
}

/// A file of one kind, `example.com` `Widget`, with `fields` beside its names.
fn widget_file(fields: &str) -> String {
    file(&format!(
        "- group: example.com\n  kind: Widget\n  resource: widgets\n  versions: [v1]\n{}",
        fields
            .lines()
            .map(|line| format!("  {line}\n"))
            .collect::<String>()
    ))
}

fn widget(fields: &str) -> Kind {
    let mut extension = read(&widget_file(fields)).unwrap_or_else(|fault| panic!("{fault}"));
    std::sync::Arc::into_inner(extension.kinds.remove(0)).expect("the only one that holds it")
}

fn folders() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/extensions")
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

fn change(folder: &Path, file: &str, from: &str, to: &str) {
    let path = folder.join(file);
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains(from), "{file} has no {from}");
    fs::write(path, text.replacen(from, to, 1)).unwrap();
}
