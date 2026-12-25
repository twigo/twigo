//! A workload whose pods fail: what the page says of them, from the Status the pod list prints for
//! each (ARCHITECTURE 3.6), in words the home's causes share (4.1). Where it does not know its pods
//! it says nothing of them, and the describers say what they always did; where the page could not
//! read them, its Diagnostics say so.

use serde_json::Value;
use twigo_ipc::{Finding, Span, Tone};
use twigo_kinds::pod::failure;

use crate::{Controlled, counted, text};

/// The pods of the controller with `uid` that fail, none where there are none or the page does
/// not read pods.
pub(crate) fn failing<'a>(pods: &'a [Controlled], uid: &str) -> Option<&'a Controlled> {
    pods.iter()
        .find(|pods| pods.controller == uid && pods.failing > 0)
}

/// What `failing` pods, as `pods` names them, print: `2 of its 3 pods print CrashLoopBackOff`
/// where all of them print the Status that most print, `status` with how many print it, or
/// `3 pods fail, most print ImagePullBackOff` where they print other Statuses too.
pub fn failing_pods(pods: &str, failing: u32, status: Option<(&str, u32)>) -> String {
    match status {
        Some((status, count)) if count == failing => format!(
            "{pods} {} {status}",
            if failing == 1 { "prints" } else { "print" }
        ),
        Some((status, _)) => format!("{pods} fail, most print {status}"),
        None => format!("{pods} fail"),
    }
}

/// How many pods run, worded by the revisions they run beside `revision`, the one whose pods
/// fail: `own` of its pods run, and of each other revision as many as `others` says. Counted of
/// `desired`, `4 of 5 pods still run revision 3`, else `4 pods still run revision 3`.
pub fn running_pods(
    revision: Option<u64>,
    own: u64,
    others: &[(Option<u64>, u64)],
    desired: Option<u64>,
) -> String {
    let others: Vec<(Option<u64>, u64)> = others
        .iter()
        .copied()
        .filter(|(_, running)| *running > 0)
        .collect();
    let running = own + others.iter().map(|(_, running)| running).sum::<u64>();
    let (pods, run) = match desired {
        Some(desired) => (format!("{running} of {desired} pods"), "run"),
        None => (
            counted(running as usize, "pod"),
            if running == 1 { "runs" } else { "run" },
        ),
    };
    let earlier = |other: Option<u64>| matches!((other, revision), (Some(other), Some(failed)) if other < failed);
    match others.as_slice() {
        _ if running == 0 => "no pod runs".to_owned(),
        _ if own > 0 => format!("{pods} {run}"),
        [(Some(other), _)] if earlier(Some(*other)) => {
            format!("{pods} still {run} revision {other}")
        }
        [(Some(other), _)] => format!("{pods} {run} revision {other}"),
        _ if others.iter().all(|(other, _)| earlier(*other)) => {
            format!("{pods} still {run} an earlier revision")
        }
        _ => format!("{pods} {run} other revisions"),
    }
}

/// `2 of its 3 pods print CrashLoopBackOff`, or, where they print other Statuses too,
/// `3 of its 4 pods fail, most print ImagePullBackOff`.
fn says(pods: &Controlled, made: Option<u64>) -> String {
    let of = match made {
        Some(made) => format!("{} of its {made} pods", pods.failing),
        None => format!("{} of its pods", pods.failing),
    };
    let status = pods
        .status
        .as_ref()
        .map(|(status, count)| (&**status, *count));
    failing_pods(&of, pods.failing, status)
}

/// The finding of a StatefulSet, a DaemonSet, a ReplicaSet or a Job whose own pods fail.
pub(crate) fn own(pods: &Controlled) -> Finding {
    Finding {
        logs: None,
        tone: Tone::Danger,
        title: says(pods, None),
        // A pod that waits, or runs with a container not ready or a readiness gate shut.
        detail: match pods.waiting {
            0 => Vec::new(),
            waiting => {
                let are = if waiting == 1 { "is" } else { "are" };
                vec![Span::Text {
                    text: format!("{waiting} more {are} not ready."),
                }]
            }
        },
        message: None,
    }
}

/// A Deployment's ReplicaSet whose pods fail, the newest revision of those that do.
pub(crate) struct Crash<'a> {
    pub revision: Option<u64>,
    pods: &'a Controlled,
    made: u64,
    ready: u64,
    uid: &'a str,
}

impl<'a> Crash<'a> {
    pub(crate) fn newest(
        owned: &[&'a Value],
        pods: &'a [Controlled],
        revision: impl Fn(&Value) -> Option<u64>,
    ) -> Option<Self> {
        owned
            .iter()
            .filter_map(|replica_set| {
                let uid = replica_set["metadata"]["uid"].as_str()?;
                Some(Crash {
                    revision: revision(replica_set),
                    pods: failing(pods, uid)?,
                    made: replica_set["status"]["replicas"]
                        .as_u64()
                        .unwrap_or_default(),
                    ready: replica_set["status"]["readyReplicas"]
                        .as_u64()
                        .unwrap_or_default(),
                    uid,
                })
            })
            .max_by_key(|crash| crash.revision)
    }

    fn subject(&self) -> String {
        match self.revision {
            Some(revision) => format!("Revision {revision}"),
            None => "Its newest revision".to_owned(),
        }
    }

    fn title(&self) -> String {
        let what = self
            .pods
            .status
            .as_ref()
            .and_then(|(status, _)| failure(status))
            .map_or("fails", |failure| failure.page);
        format!("{} {what}", self.subject())
    }

    pub(crate) fn finding(&self) -> Finding {
        Finding {
            logs: None,
            tone: Tone::Danger,
            title: self.title(),
            detail: vec![Span::Text {
                text: format!("{}.", says(self.pods, Some(self.made))),
            }],
            message: None,
        }
    }

    /// The sentence of the header: what fails, and how many pods run, of which revisions.
    pub(crate) fn sentence(
        &self,
        owned: &[&Value],
        desired: u64,
        revision: impl Fn(&Value) -> Option<u64>,
    ) -> Vec<Span> {
        let others: Vec<(Option<u64>, u64)> = owned
            .iter()
            .filter(|replica_set| replica_set["metadata"]["uid"].as_str() != Some(self.uid))
            .map(|replica_set| {
                (
                    revision(replica_set),
                    replica_set["status"]["readyReplicas"]
                        .as_u64()
                        .unwrap_or_default(),
                )
            })
            .collect();
        let running = running_pods(self.revision, self.ready, &others, Some(desired));
        vec![Span::Text {
            text: format!("{}; {running}.", self.title()),
        }]
    }
}

/// The failing pods of the ReplicaSet `replica_set`, capped by its pods that are not ready.
pub(crate) fn of_replica_set(pods: &[Controlled], replica_set: &Value, unready: u32) -> u32 {
    text(&replica_set["metadata"]["uid"])
        .and_then(|uid| failing(pods, &uid))
        .map_or(0, |pods| pods.failing.min(unready))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pods_that_run_are_worded_by_their_revisions_counted_of_the_desired_or_alone() {
        let said = |own, others: &[(Option<u64>, u64)], desired| {
            running_pods(Some(4), own, others, desired)
        };
        assert_eq!(said(0, &[(Some(3), 0)], Some(5)), "no pod runs");
        assert_eq!(said(2, &[(Some(3), 2)], Some(5)), "4 of 5 pods run");
        assert_eq!(
            said(0, &[(Some(3), 1)], None),
            "1 pod still runs revision 3"
        );
        assert_eq!(
            said(0, &[(Some(5), 3), (Some(3), 0)], None),
            "3 pods run revision 5"
        );
        assert_eq!(
            said(0, &[(Some(2), 1), (Some(3), 2)], Some(5)),
            "3 of 5 pods still run an earlier revision"
        );
        assert_eq!(
            said(0, &[(Some(3), 1), (None, 1)], None),
            "2 pods run other revisions"
        );
    }
}
