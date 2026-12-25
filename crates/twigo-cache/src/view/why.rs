//! The second line of the lined items (ARCHITECTURE 3.4): which pod each of those in the window
//! speaks of, and what the list's reader has read of why it fails or waits.

use std::collections::{HashMap, HashSet};

use twigo_ipc::{RowHealth, Why};
use twigo_kinds::PODS;

use super::QueryView;
use super::index::Tracked;
use super::sequence::Shown;
use crate::owners::Spoken;
use crate::reasons::{Ailing, At, Reasons};
use crate::table::Row;

/// A pod that an item speaks of, and its Status where the item's row is not that pod.
pub(super) type Said<'a> = (Ailing, Option<&'a str>);

impl QueryView {
    pub fn reasons_from(&mut self, reader: Box<dyn Reasons>) {
        self.reasons = Some(reader);
    }

    /// Completes once the reader has an answer, which the next batch then says.
    pub(crate) async fn answered(&mut self) {
        match &mut self.reasons {
            Some(reader) => reader.answered().await,
            None => std::future::pending().await,
        }
        self.dirty = true;
    }

    /// The webview holds a batch unacknowledged, so nothing more is read for it.
    pub(crate) fn unread(&mut self) {
        if let Some(reader) = &mut self.reasons {
            reader.want(&[]);
        }
    }

    pub(crate) fn speaks_of_pods(&self) -> bool {
        self.reasons.is_some() && !self.ailing.is_empty()
    }

    /// The pod that speaks for each lined row of `shown`, of a list of a kind with pods.
    pub(super) fn speakers(&self, shown: &[Shown<'_>]) -> HashMap<&str, Spoken<'_>> {
        let Some(pods) = &self.pods else {
            return HashMap::new();
        };
        let lined: HashSet<&str> = shown
            .iter()
            .filter_map(|item| match item {
                Shown::Row(entry) => {
                    let tracked = &self.rows[&entry.row];
                    tracked.row.meta.uid.as_deref().filter(|_| tracked.lined)
                }
                _ => None,
            })
            .collect();
        pods.owners().speakers(&lined)
    }

    /// Of a lined row: itself in a list of pods, else the speaker of its pods.
    pub(super) fn said_by_row<'a>(
        &self,
        tracked: &Tracked,
        speakers: &HashMap<&str, Spoken<'a>>,
    ) -> Option<Said<'a>> {
        if !tracked.lined {
            return None;
        }
        if self.spec.is_pods() {
            let failing = tracked.health == Some(RowHealth::Failing);
            let restarts = self.layout.restarts(&tracked.row);
            return Some((ailing(&tracked.row, failing, restarts)?, None));
        }
        let spoken = speakers.get(tracked.row.meta.uid.as_deref()?)?;
        let pod = ailing(spoken.pod, spoken.failing, spoken.restarts)?;
        Some((pod, Some(spoken.status)))
    }

    /// Of a lined workload, its speaker: none of its Status where the workload is that pod.
    pub(super) fn said_by_group(&self, id: &str) -> Option<Said<'_>> {
        let workload = self.groups.get(id).workload.as_deref()?;
        let (pod, failing) = workload.speaker.as_ref().filter(|_| self.spec.annotated)?;
        let alone = workload
            .object
            .as_ref()
            .is_some_and(|object| object.group == PODS.group && object.kind == PODS.kind);
        let status = self.layout.status(pod).filter(|_| !alone);
        let pod = ailing(pod, *failing, self.layout.restarts(pod))?;
        Some((pod, status))
    }

    /// The second line of an item that speaks of `said`, whose pod joins those of the window.
    pub(super) fn why(&self, (pod, status): Said<'_>, ailing: &mut Vec<Ailing>) -> Why {
        let said = self.reasons.as_ref().and_then(|reader| reader.said(&pod));
        ailing.push(pod);
        Why {
            status: status.map(str::to_owned),
            said,
        }
    }
}

fn ailing(pod: &Row, failing: bool, restarts: u32) -> Option<Ailing> {
    Some(Ailing {
        uid: pod.meta.uid.clone()?,
        namespace: pod.meta.namespace.clone()?,
        name: pod.meta.name.clone(),
        at: if failing {
            At::Failing {
                restarts,
                resource_version: pod.meta.resource_version.clone(),
            }
        } else {
            At::Waiting {
                resource_version: pod.meta.resource_version.clone(),
            }
        },
    })
}
