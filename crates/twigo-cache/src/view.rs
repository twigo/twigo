//! Query views (ARCHITECTURE 3.4): a subscription's rows filtered, counted,
//! grouped, sorted and windowed in Rust, kept in an ordered index that each
//! change updates in O(log n), and the batches that tell the webview what
//! changed in its window.
//!
//! A list of pods or nodes joins their metrics as two columns (ARCHITECTURE
//! 3.6): each row reads the sample of its namespace and name, kept apart
//! from the row.

mod batch;
mod filter;
mod groups;
mod health;
mod index;
pub(crate) mod labels;
mod layout;
mod metrics;
mod sequence;
mod sort;
mod why;
mod workload;

#[cfg(test)]
use std::cell::Cell as Counter;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexset::BTreeSet;

use twigo_extension::HealthRule;
use twigo_ipc::RowHealth;

use crate::hub::Delta;
use crate::metrics::Sample;
use crate::owners::Owners;
use crate::reasons::{Ailing, Reasons};
use crate::store::RowKey;
use crate::table::{Cell, Column, Row};

use batch::Sent;
use groups::Groups;
use health::{Pods, Told};
use index::{Entry, Tracked};
use layout::Layout;
use metrics::{Metrics, Used};
use sequence::Segment;

pub use filter::{DfaFilter, TextFilter};
pub use health::Judge;
pub use labels::Selector;
pub use layout::{Shape, Spec};

/// What `rule` makes of each of `rows`, the cells of a table of `columns`, as a list of them says
/// their health.
pub fn told_health<'a>(
    rule: &HealthRule,
    columns: &[Column],
    rows: impl IntoIterator<Item = &'a [Cell]>,
) -> Vec<Option<RowHealth>> {
    let cells = health::named(columns);
    let mut told = Told::default();
    rows.into_iter()
        .map(|row| told.ask(rule, &cells, row))
        .collect()
}

#[cfg(test)]
thread_local! {
    /// The rows `insert` was asked to place on this thread, which a test of one runtime counts.
    static INSERTS: Counter<usize> = const { Counter::new(0) };
}

#[cfg(test)]
pub(crate) fn take_inserts() -> usize {
    INSERTS.with(|inserts| inserts.replace(0))
}

#[cfg(test)]
thread_local! {
    /// The batches `batch` computed on this thread, which a test of one runtime counts.
    static COMPUTES: Counter<usize> = const { Counter::new(0) };
}

#[cfg(test)]
pub(crate) fn take_computes() -> usize {
    COMPUTES.with(|computes| computes.replace(0))
}

pub struct QueryView {
    spec: Spec,
    layout: Layout,
    rows: HashMap<RowKey, Tracked>,
    /// How many of them the values keep.
    kept: u32,
    /// The order of those, from the first window that reads rows: a view that only counts has none.
    index: Option<BTreeSet<Entry>>,
    counts: HashMap<Arc<str>, u32>,
    groups: Groups,
    /// The sequence of a grouped list, until its groups or which of them are closed change.
    grouped: Option<Arc<[Segment]>>,
    /// The kept rows of each health, those of an unknown one last.
    healths: [u32; 5],
    /// The entries of the index that have a second line.
    lined: std::collections::BTreeSet<Entry>,
    window: (u32, u32),
    sent: Sent,
    /// The view the batches reflect, as the webview numbered it.
    view: u32,
    /// None while the context serves no metrics for the list's resource.
    metrics: Option<Metrics>,
    /// What a list that joins the pods of its rows knows of them.
    pods: Option<Pods>,
    /// What an extension's rule came to on the rows, of a list whose health one tells.
    told: Told,
    reasons: Option<Box<dyn Reasons>>,
    /// The pods and owners the second lines of the last batch's window speak of, top first.
    ailing: Vec<Ailing>,
    /// Somebody looks at the list.
    seen: bool,
    /// The cluster rejected the credentials, so nothing beside the rows is read.
    rejected: bool,
    /// The ReplicaSets a pods list grouped by workload joins, empty otherwise.
    replica_sets: Owners,
    /// By the uid of their ReplicaSet, the rows of a list grouped by workload that have one.
    made: HashMap<Box<str>, HashSet<RowKey>>,
    used: Used,
    /// Rows that entered the index without a sample since `sample_entered` last ran.
    entered: Vec<RowKey>,
    /// After a change of text the view holds no row and no index, only the samples its rows had,
    /// until the source's `Delta::Reset` of every row the text keeps.
    awaiting: Option<HashMap<RowKey, Arc<Sample>>>,
    /// Something a batch compares changed since the last one was computed.
    dirty: bool,
}

impl QueryView {
    pub fn new(spec: Spec) -> Self {
        let layout = Layout::new(&spec, Arc::default(), false, None);
        Self {
            spec,
            layout,
            rows: HashMap::new(),
            kept: 0,
            index: None,
            counts: HashMap::new(),
            groups: Groups::default(),
            grouped: None,
            healths: Default::default(),
            lined: Default::default(),
            window: (0, 0),
            sent: Sent::default(),
            view: 0,
            metrics: None,
            pods: None,
            told: Told::default(),
            reasons: None,
            ailing: Vec::new(),
            seen: true,
            rejected: false,
            replica_sets: Owners::default(),
            made: HashMap::new(),
            used: Used::default(),
            entered: Vec::new(),
            awaiting: None,
            dirty: true,
        }
    }

    pub fn set_rejected(&mut self, rejected: bool) {
        if rejected && !self.rejected {
            self.forget_samples();
        }
        self.rejected = rejected;
    }

    pub fn apply(&mut self, delta: Delta<Row>) {
        if delta.is_empty() {
            return;
        }
        self.dirty = true;
        match delta {
            Delta::Reset { rows, columns } => {
                let columns = columns.unwrap_or_default();
                if *columns != *self.layout.server {
                    self.layout =
                        Layout::new(&self.spec, columns, self.metrics.is_some(), self.joined());
                }
                let held = match self.awaiting.take() {
                    Some(held) => held,
                    None => self.forget_rows(),
                };
                if self.spec.takes_all() {
                    self.rows.reserve(rows.len());
                }
                for row in rows {
                    let sample = held.get(&RowKey::of(&row.meta)).cloned();
                    self.insert(row, sample, None);
                }
            }
            Delta::Changed { .. } if self.awaiting.is_some() => {}
            Delta::Changed { upserted, removed } => {
                for key in &removed {
                    self.remove(key);
                }
                for row in upserted {
                    let sample = self.remove(&RowKey::of(&row.meta));
                    self.insert(row, sample, None);
                }
            }
        }
    }

    /// Changes the shape of the query in place, and numbers it `view`, which the batches
    /// reflect from the next on. Returns whether the rows must come again from their source:
    /// the view holds only the rows its text keeps, so it drops its rows and waits for a
    /// `Delta::Reset` of every row the labels keep, which a `Delta::Changed` meanwhile has no
    /// index to join. Any other change is made of the rows it holds.
    #[must_use]
    pub fn reshape(&mut self, view: u32, shape: Shape) -> bool {
        self.dirty = true;
        self.view = view;
        let old = &self.spec.shape;
        let again =
            old.text != shape.text || (shape.text.is_some() && old.choices != shape.choices);
        self.spec.shape = shape;
        if !self.reads_join() {
            self.replica_sets = Owners::default();
        }
        let layout = self.layout();
        let held = std::mem::replace(&mut self.layout, layout);
        self.grouped = None;
        if again {
            let samples = self.forget_rows();
            self.awaiting.get_or_insert_default().extend(samples);
            return true;
        }
        if !held.keeps_rows_of(&self.layout) {
            self.place_again();
        } else if !held.orders_as(&self.layout) {
            self.order_again();
        }
        false
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) fn window_rows(window: &twigo_ipc::Window) -> Vec<&str> {
    window.rows().map(|id| id.0.as_str()).collect()
}
