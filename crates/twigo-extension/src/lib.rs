//! An extension's `extension.yaml`: read, checked, and evaluated over the objects of its kinds
//! (`docs/extensions.md` is its contract).
//!
//! Text and JSON go in and a checked [`Extension`] and its answers come out; only [`check`] reads
//! files. What an expression may cost is bounded in part: a page's expressions share 100 ms of
//! their thread's time, a row's `health` has 5 ms, and one evaluation takes at most 100,000
//! comprehension steps. The time is looked at between expressions and between those steps, so one
//! call that is slow by itself runs to its end, and nothing bounds the memory an expression takes.

pub mod check;
mod eval;
mod expression;
mod fault;
mod kind;
mod overview;
mod page;
mod read;
mod source;
mod template;

use std::sync::Arc;

pub use fault::Fault;
pub use kind::{HealthFault, Kind, Read};
pub use page::{
    Body, Field, Finding, Health, Link, Page, Section, Severity, Table, Tone, Value, Vital,
};
pub use read::Extension;
pub use source::{Place, schema};

/// The extensions in use, in their names' order. Cheap to clone, and equal where it holds the
/// same extensions.
#[derive(Debug, Clone, Default)]
pub struct Extensions(Arc<[Arc<Extension>]>);

impl Extensions {
    pub fn new(extensions: impl IntoIterator<Item = Arc<Extension>>) -> Self {
        let mut extensions: Vec<_> = extensions.into_iter().collect();
        extensions.sort_by(|one, other| one.name.cmp(&other.name));
        Extensions(extensions.into())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<Extension>> {
        self.0.iter()
    }

    /// What each extension that speaks of the kind says of it.
    pub fn kinds<'a>(
        &'a self,
        group: &'a str,
        kind: &'a str,
    ) -> impl Iterator<Item = &'a Arc<Kind>> {
        self.iter()
            .flat_map(|extension| &extension.kinds)
            .filter(move |said| said.group == group && said.kind == kind)
    }

    /// Who tells the health of the resource's rows at this served version: the first extension
    /// that does.
    pub fn health(&self, group: &str, resource: &str, version: &str) -> Option<Arc<Kind>> {
        self.iter()
            .flat_map(|extension| &extension.kinds)
            .find(|kind| {
                kind.group == group
                    && kind.resource == resource
                    && kind.tells_health()
                    && kind.speaks(version)
            })
            .cloned()
    }
}

impl PartialEq for Extensions {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self
                .iter()
                .zip(other.iter())
                .all(|(one, other)| Arc::ptr_eq(one, other))
    }
}

impl Eq for Extensions {}
