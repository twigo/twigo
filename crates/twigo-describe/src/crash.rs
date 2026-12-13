//! A workload whose pods fail: what the page says of them, from the Status the pod list prints for
//! each (ARCHITECTURE 3.6). Where it does not know its pods it says nothing, and the describers say
//! what they always did.

use serde_json::Value;
use twigo_ipc::{Finding, Span, Tone};

use crate::{Controlled, text};

/// The pods of the controller with `uid` that fail, none where there are none or the page does
/// not read pods.
pub(crate) fn failing<'a>(pods: &'a [Controlled], uid: &str) -> Option<&'a Controlled> {
    pods.iter()
        .find(|pods| pods.controller == uid && pods.failing > 0)
}

/// The Status most of a controller's failing pods print, and whether all of them print it.
fn printed(pods: &Controlled) -> Option<(&str, bool)> {
    let (status, count) = pods.status.as_ref()?;
    Some((status, *count == pods.failing))
}

/// What a Status that fails says a pod does, as a sentence's verb phrase.
fn failure(status: &str) -> &'static str {
    match status {
        "CrashLoopBackOff" => "crashes on start",
        "ErrImagePull" | "ImagePullBackOff" | "InvalidImageName" => "cannot pull its image",
        "CreateContainerConfigError" | "CreateContainerError" => "cannot create its container",
        _ => "fails",
    }
}

/// `2 of its 3 pods print CrashLoopBackOff`, or, where they print other Statuses too,
/// `3 of its 4 pods fail, most print ImagePullBackOff`.
fn says(pods: &Controlled, made: Option<u64>) -> String {
    let of = match made {
        Some(made) => format!("{} of its {made} pods", pods.failing),
        None => format!("{} of its pods", pods.failing),
    };
    match printed(pods) {
        Some((status, true)) => format!(
            "{of} {} {status}",
            if pods.failing == 1 { "prints" } else { "print" }
        ),
        Some((status, false)) => format!("{of} fail, most print {status}"),
        None => format!("{of} fail"),
    }
}

/// The finding of a StatefulSet, a DaemonSet, a ReplicaSet or a Job whose own pods fail.
pub(crate) fn own(pods: &Controlled) -> Finding {
    Finding {
        logs: None,
        tone: Tone::Danger,
        title: says(pods, None),
        detail: match pods.waiting {
            0 => Vec::new(),
            waiting => vec![Span::Text {
                text: format!("{waiting} more {} waiting.", pods.pods_waiting()),
            }],
        },
        message: None,
    }
}

impl Controlled {
    fn pods_waiting(&self) -> &'static str {
        if self.waiting == 1 { "is" } else { "are" }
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
        let what = printed(self.pods).map_or("fails", |(status, _)| failure(status));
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
            .filter(|(_, ready)| *ready > 0)
            .collect();
        let running = self.ready + others.iter().map(|(_, ready)| ready).sum::<u64>();
        let earlier = |other: Option<u64>| matches!((other, self.revision), (Some(other), Some(own)) if other < own);
        let tail = match others.as_slice() {
            _ if running == 0 => "no pod runs.".to_owned(),
            _ if self.ready > 0 => format!("{running} of {desired} pods run."),
            [(Some(other), _)] => format!(
                "{running} of {desired} pods {} revision {other}.",
                if earlier(Some(*other)) {
                    "still run"
                } else {
                    "run"
                }
            ),
            _ if others.iter().all(|(other, _)| earlier(*other)) => {
                format!("{running} of {desired} pods still run an earlier revision.")
            }
            _ => format!("{running} of {desired} pods run other revisions."),
        };
        vec![Span::Text {
            text: format!("{}; {tail}", self.title()),
        }]
    }
}

/// The failing pods of the ReplicaSet `replica_set`, capped by its pods that are not ready.
pub(crate) fn of_replica_set(pods: &[Controlled], replica_set: &Value, unready: u32) -> u32 {
    text(&replica_set["metadata"]["uid"])
        .and_then(|uid| failing(pods, &uid))
        .map_or(0, |pods| pods.failing.min(unready))
}
