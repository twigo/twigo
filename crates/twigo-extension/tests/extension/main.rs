mod checker;
mod faults;
mod health;
mod pages;
mod schema;
mod set;

use std::path::PathBuf;

use semver::Version;
use twigo_extension::{Extension, Fault, Kind};

fn read(yaml: &str) -> Result<Extension, Fault> {
    Extension::read("widgets", yaml, &Version::new(0, 1, 0))
}

/// A file whose kinds are `kinds`, written as list items from the first column.
fn file(kinds: &str) -> String {
    format!(
        "title: Widgets\nversion: 0.1.0\ntwigo: \">=0.1\"\nsummary: Widgets.\nkinds:\n{}",
        indented(kinds, 2)
    )
}

/// A file of one kind, `example.com` `Widget`, with `fields` beside its names.
fn widget_file(fields: &str) -> String {
    file(&format!(
        "- group: example.com\n  kind: Widget\n  resource: widgets\n  versions: [v1]\n{}",
        indented(fields, 2)
    ))
}

fn widget(fields: &str) -> Kind {
    let mut extension = read(&widget_file(fields)).unwrap_or_else(|fault| panic!("{fault}"));
    std::sync::Arc::into_inner(extension.kinds.remove(0)).expect("the only one that holds it")
}

fn indented(text: &str, by: usize) -> String {
    text.lines()
        .map(|line| format!("{:by$}{line}\n", ""))
        .collect()
}

fn folders() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/extensions")
}
