//! A feature's section of the state file (ARCHITECTURE 4.8): the key it keeps a
//! value under and the type of that value, in one place of the feature's own.
//! The store reads and writes a section without knowing either, refuses the
//! webview its key, and asks it for the names it holds.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;

use super::Named;

/// What a feature of the core keeps in the state file, which only the feature
/// changes.
pub(crate) trait Section {
    /// The key it is kept under, in a space's state or in the app's, which
    /// `state_set` refuses.
    const KEY: &'static str;
    /// What it holds where the file has none or has one that does not read back.
    type Value: Default + Serialize + DeserializeOwned;

    /// The namespaces and the objects a space's value names, which the
    /// problem report hides.
    fn names(_value: &Self::Value, _named: &mut Named) {}
}

/// A section the store was opened with.
pub(crate) struct Registered {
    pub(super) key: &'static str,
    pub(super) names: fn(&RawValue, &mut Named),
}

impl Registered {
    pub(crate) const fn of<S: Section>() -> Self {
        Self {
            key: S::KEY,
            names: read_names::<S>,
        }
    }
}

fn read_names<S: Section>(value: &RawValue, named: &mut Named) {
    if let Ok(value) = serde_json::from_str(value.get()) {
        S::names(&value, named);
    }
}
