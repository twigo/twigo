//! A list's sequence of items (ARCHITECTURE 3.4): the captions of the healths, the headers of
//! the groups and the rows, those of closed groups aside; the window over them, and the runs
//! that say the whole of it, so that the webview knows each height before it loads.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use twigo_ipc::{ItemKind, RowHealth, Run};

use super::QueryView;
use super::groups::Group;
use super::index::Entry;

const HEALTHS: [RowHealth; 4] = [
    RowHealth::Failing,
    RowHealth::Pending,
    RowHealth::Healthy,
    RowHealth::Finished,
];

pub(super) enum Segment {
    Caption(RowHealth),
    Group {
        id: Arc<str>,
        open: bool,
        lined: bool,
    },
    /// Rows next to each other in the index, from `start`.
    Rows {
        start: usize,
        len: usize,
    },
}

impl Segment {
    fn len(&self) -> usize {
        match self {
            Segment::Rows { len, .. } => *len,
            Segment::Caption(_) | Segment::Group { .. } => 1,
        }
    }
}

/// What one place of a window holds.
pub(super) enum Shown<'a> {
    Caption(RowHealth),
    Group { id: &'a Arc<str>, open: bool },
    Row(&'a Entry),
}

impl QueryView {
    /// The whole sequence, that of the groups made once for every read until they change.
    pub(super) fn sequence(&mut self) -> Arc<[Segment]> {
        self.settle();
        if let Some(held) = &self.grouped {
            return Arc::clone(held);
        }
        let Some((_, closed, toggled)) = &self.layout.group else {
            return self.ungrouped().into();
        };
        let starts = if *closed && toggled.is_empty() {
            HashMap::new()
        } else {
            self.groups.starts()
        };
        let captions = self.captions_groups();
        let mut last = None;
        let mut sequence = Vec::new();
        for (id, group) in self.groups.shown() {
            let workload = group.workload.as_ref();
            if captions
                && let Some(health) = workload.and_then(|workload| workload.health)
                && last != Some(health)
            {
                sequence.push(Segment::Caption(health));
                last = Some(health);
            }
            let open = toggled.contains(&**id) == *closed;
            sequence.push(Segment::Group {
                id: Arc::clone(id),
                open,
                lined: self.spec.annotated && workload.is_some_and(|workload| workload.lined()),
            });
            if open {
                sequence.push(Segment::Rows {
                    start: starts[&**id],
                    len: group.rows as usize,
                });
            }
        }
        let sequence: Arc<[Segment]> = sequence.into();
        self.grouped = Some(Arc::clone(&sequence));
        sequence
    }

    /// Whether the groups of workloads, which stand by their health, have two healths or more to
    /// caption, every one known: an unknown one is last.
    fn captions_groups(&self) -> bool {
        let health = |group: &Group| group.workload.as_ref()?.health;
        self.layout.captions
            && self.groups.ends().is_some_and(|(first, last)| {
                health(last).is_some() && health(first) != health(last)
            })
    }

    /// The rows in one list, those of each health after its caption where the list has them: none
    /// while a row's health is not known, which would stand under another's caption.
    fn ungrouped(&self) -> Vec<Segment> {
        let [known @ .., unknown] = &self.healths;
        if !self.layout.captions
            || *unknown > 0
            || known.iter().filter(|&&rows| rows > 0).count() < 2
        {
            return vec![Segment::Rows {
                start: 0,
                len: self.kept as usize,
            }];
        }
        let mut sequence = Vec::new();
        let mut start = 0;
        for (&health, &rows) in HEALTHS.iter().zip(known) {
            if rows > 0 {
                let len = rows as usize;
                sequence.push(Segment::Caption(health));
                sequence.push(Segment::Rows { start, len });
                start += len;
            }
        }
        sequence
    }

    /// The items of the window.
    pub(super) fn windowed<'a>(&'a self, sequence: &'a [Segment]) -> Vec<Shown<'a>> {
        let Some(index) = &self.index else {
            return Vec::new();
        };
        let segments = sequence.iter().map(|segment| (segment.len(), segment));
        let mut shown = Vec::new();
        for (segment, places) in within(segments, self.window.0..self.window.1) {
            match segment {
                Segment::Caption(health) => shown.push(Shown::Caption(*health)),
                Segment::Group { id, open, .. } => shown.push(Shown::Group { id, open: *open }),
                Segment::Rows { start, .. } => {
                    let rows = index.range_idx(start + places.start..start + places.end);
                    shown.extend(rows.map(Shown::Row));
                }
            }
        }
        shown
    }

    /// The entries of the rows from `range.start` up to `range.end` of those the sequence holds.
    pub(super) fn rows_in(&self, sequence: &[Segment], range: Range<u32>) -> Vec<&Entry> {
        let Some(index) = &self.index else {
            return Vec::new();
        };
        let rows = sequence.iter().filter_map(|segment| match *segment {
            Segment::Rows { start, len } => Some((len, start)),
            Segment::Caption(_) | Segment::Group { .. } => None,
        });
        within(rows, range)
            .flat_map(|(start, places)| index.range_idx(start + places.start..start + places.end))
            .collect()
    }

    /// The places of the lined rows in the index, which they share the order of, so ascending.
    /// Those next to each other, as the worst first are, take the places of their ends alone.
    fn lined_at(&self) -> Vec<usize> {
        let (Some(index), Some(first), Some(last)) =
            (&self.index, self.lined.first(), self.lined.last())
        else {
            return Vec::new();
        };
        let (first, last) = (index.rank(first), index.rank(last));
        if last - first + 1 == self.lined.len() {
            return (first..=last).collect();
        }
        self.lined.iter().map(|entry| index.rank(entry)).collect()
    }

    pub(super) fn runs(&self, sequence: &[Segment]) -> Vec<Run> {
        let rows = |segment: &Segment| matches!(segment, Segment::Rows { .. });
        let lined = if sequence.iter().any(rows) {
            self.lined_at()
        } else {
            Vec::new()
        };
        let mut runs = Vec::new();
        for segment in sequence {
            match segment {
                Segment::Caption(_) => add(&mut runs, ItemKind::Caption, false, 1),
                Segment::Group { lined, .. } => add(&mut runs, ItemKind::Group, *lined, 1),
                Segment::Rows { start, len } => {
                    let end = start + len;
                    let mut at = *start;
                    let from = lined.partition_point(|&rank| rank < at);
                    for &rank in lined[from..].iter().take_while(|&&rank| rank < end) {
                        add(&mut runs, ItemKind::Row, false, rank - at);
                        add(&mut runs, ItemKind::Row, true, 1);
                        at = rank + 1;
                    }
                    add(&mut runs, ItemKind::Row, false, end - at);
                }
            }
        }
        runs
    }
}

/// The places within each of `stretches`, given with its length, that `range` covers, counted
/// over all of them in turn.
fn within<T>(
    stretches: impl Iterator<Item = (usize, T)>,
    range: Range<u32>,
) -> impl Iterator<Item = (T, Range<usize>)> {
    let (start, end) = (range.start as usize, range.end as usize);
    let mut before = 0;
    stretches
        .map_while(move |(len, stretch)| {
            let left = end.checked_sub(before).filter(|&left| left > 0)?;
            let places = start.saturating_sub(before)..left.min(len);
            before += len;
            Some((stretch, places))
        })
        .filter(|(_, places)| !places.is_empty())
}

/// `count` more items of one kind at the end of `runs`.
fn add(runs: &mut Vec<Run>, of: ItemKind, lined: bool, count: usize) {
    if count == 0 {
        return;
    }
    let count = u32::try_from(count).unwrap_or(u32::MAX);
    match runs.last_mut() {
        Some(last) if last.of == of && last.lined == lined => last.count += count,
        _ => runs.push(Run { of, lined, count }),
    }
}
