//! The extensions that tests write.

use std::sync::Arc;

use crate::Extension;

/// The file of an extension whose `kinds` are written as list items from the first column.
pub fn file(title: &str, kinds: &str) -> String {
    let kinds: String = kinds.lines().map(|line| format!("  {line}\n")).collect();
    format!("title: {title}\nversion: 0.1.0\ntwigo: \">=0.1\"\nsummary: {title}.\nkinds:\n{kinds}")
}

/// The extension of the folder `name` that [`file`] writes.
pub fn extension(name: &str, title: &str, kinds: &str) -> Arc<Extension> {
    let read = Extension::read(name, &file(title, kinds));
    Arc::new(read.unwrap_or_else(|fault| panic!("{fault}")))
}
