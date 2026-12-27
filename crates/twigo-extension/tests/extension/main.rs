mod checker;
mod faults;
mod health;
mod pages;
mod schema;
mod set;

use std::path::PathBuf;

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
