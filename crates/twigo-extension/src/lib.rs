//! An extension's `extension.yaml`: read, checked, and evaluated over the objects of its kinds
//! (`docs/extensions.md` is its contract).
//!
//! Text and JSON go in and a checked [`Extension`] and its answers come out; only [`check`] reads
//! files. What an expression may cost is bounded in part: a page's expressions share 100 ms of
//! their thread's time, a row's `health` has 5 ms, and one evaluation takes at most 100,000
//! comprehension steps. The time is looked at between expressions and between those steps, so one
//! call that is slow by itself runs to its end, and nothing bounds the memory an expression takes.

mod action;
pub mod check;
mod eval;
mod expression;
mod fault;
pub mod index;
mod kind;
mod overview;
mod page;
mod read;
mod source;
mod template;
#[cfg(feature = "test-util")]
pub mod testing;
mod words;

use std::sync::Arc;

pub use action::{Action, Form, Given, Progress, Sight, UNSORTED, Unwritten, User, Write, Written};
pub use fault::Fault;
pub use kind::{HealthFault, HealthRule, Kind, Needs, Read, Reader};
pub use page::{
    Body, Field, Finding, Link, Page, Row, RowAction, Section, Severity, Table, Value, Vital,
};
pub use read::Extension;
pub use source::{Owned, Place, schema};
pub use words::{shown, shown_json};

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

    /// The kinds the extensions say the controller of this one makes, each once, and none where
    /// no extension says.
    pub fn owns<'a>(&'a self, group: &'a str, kind: &'a str) -> Option<Vec<&'a Owned>> {
        let mut owns: Option<Vec<_>> = None;
        for said in self
            .kinds(group, kind)
            .filter_map(|said| said.owns.as_ref())
        {
            let owns = owns.get_or_insert_default();
            for owned in said {
                if !owns.contains(&owned) {
                    owns.push(owned);
                }
            }
        }
        owns
    }

    /// What tells the health of the resource's rows at this served version: the rule of the first
    /// extension that has one.
    pub fn health(&self, group: &str, resource: &str, version: &str) -> Option<Arc<HealthRule>> {
        self.iter()
            .flat_map(|extension| &extension.kinds)
            .filter(|kind| kind.group == group && kind.resource == resource && kind.speaks(version))
            .find_map(|kind| kind.health.clone())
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
