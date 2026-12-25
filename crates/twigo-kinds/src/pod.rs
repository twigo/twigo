//! What a pod's status says, which the describers and logs read alike.

use jiff::{SignedDuration, Timestamp};
use twigo_ipc::{RowHealth, Tone};

/// The tone of a pod's Status column, as the pod list gives it (its
/// `podStatus` rule in `packages/kube/src/columns.ts`, over the statuses
/// printPod prints in kubernetes v1.37.1): neutral once it runs or
/// completed, a warning while it waits or its init containers run, danger
/// otherwise, since kubelets, runtimes and admission keep adding reasons.
pub fn status_tone(status: &str) -> Tone {
    const HEALTHY: &[&str] = &["Running", "Completed", "Succeeded", "ExitCode:0"];
    const WAITING: &[&str] = &[
        "Pending",
        "ContainerCreating",
        "PodInitializing",
        "SchedulingGated",
        "NotReady",
        "Terminating",
        "RestartingAllContainers",
    ];
    let init = status.strip_prefix("Init:");
    let running_inits =
        init.and_then(|counts| counts.split_once('/'))
            .is_some_and(|(done, all)| {
                [done, all]
                    .iter()
                    .all(|count| !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit()))
            });
    let state = init.unwrap_or(status);
    if running_inits || WAITING.contains(&state) {
        Tone::Warning
    } else if HEALTHY.contains(&state) {
        Tone::Neutral
    } else {
        Tone::Danger
    }
}

/// The health of a pod, from its Status, from how many of its containers its Ready says are
/// ready, of how many, and from how many of its readiness gates the server says are open, of how
/// many: [`status_tone`] says which Status fails or waits, a pod that runs with a container not
/// ready or a gate shut waits too, and any other Status that [`status_tone`] keeps neutral is
/// that of a pod that ran to completion.
pub fn health(status: &str, ready: Option<(u64, u64)>, gates: Option<(u64, u64)>) -> RowHealth {
    let short = |counts: Option<(u64, u64)>| counts.is_some_and(|(done, all)| done < all);
    match status_tone(status) {
        Tone::Danger => RowHealth::Failing,
        Tone::Warning => RowHealth::Pending,
        _ if status != "Running" => RowHealth::Finished,
        _ if short(ready) || short(gates) => RowHealth::Pending,
        _ => RowHealth::Healthy,
    }
}

/// What a pod Status that fails says of the workload that owns the pod, in the two places that
/// word it: the object page after `Revision 4`, the home after the workload's name.
pub struct Failure {
    pub page: &'static str,
    pub home: &'static str,
}

const FAILURES: &[(&[&str], Failure)] = &[
    (
        &["CrashLoopBackOff"],
        Failure {
            page: "crashes on start",
            home: "can't start",
        },
    ),
    (
        &[
            "ErrImagePull",
            "ImagePullBackOff",
            "ErrImageNeverPull",
            "InvalidImageName",
            "ImageInspectError",
        ],
        Failure {
            page: "cannot pull its image",
            home: "can't pull its image",
        },
    ),
    (
        &[
            "CreateContainerConfigError",
            "CreateContainerError",
            "RunContainerError",
        ],
        Failure {
            page: "cannot create its container",
            home: "can't create its container",
        },
    ),
];

/// The phrase of a Status, whether it is an init container's or not; none for one that has no
/// phrase of its own.
pub fn failure(status: &str) -> Option<&'static Failure> {
    let state = status.strip_prefix("Init:").unwrap_or(status);
    FAILURES
        .iter()
        .find(|(statuses, _)| statuses.contains(&state))
        .map(|(_, failure)| failure)
}

/// When the kubelet starts a crashing container again: its back-off after
/// the last exit, which it names in the waiting message as Go writes a
/// duration (kubernetes v1.37.1, `kuberuntime_manager.go` `doBackOff`:
/// `back-off 5m0s restarting failed container=…`), a form jiff's friendly
/// format reads; none past jiff's range, which a crafted message reaches.
pub fn next_start(finished: &str, message: &str) -> Option<String> {
    let backoff: SignedDuration = message
        .strip_prefix("back-off ")?
        .split_once(' ')?
        .0
        .parse()
        .ok()?;
    let finished: Timestamp = finished.parse().ok()?;
    Some(finished.checked_add(backoff).ok()?.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Cases {
        cases: Vec<Case>,
    }

    #[derive(serde::Deserialize)]
    struct Case {
        status: String,
        tone: String,
    }

    #[test]
    fn a_pod_s_health_is_its_status_s_and_short_of_ready_while_it_runs() {
        use RowHealth::{Failing, Finished, Healthy, Pending};
        for (status, ready, expected) in [
            ("Running", Some((2, 2)), Healthy),
            ("Running", Some((1, 2)), Pending),
            ("Running", None, Healthy),
            ("Completed", Some((0, 1)), Finished),
            ("Succeeded", Some((0, 1)), Finished),
            ("ExitCode:0", Some((0, 1)), Finished),
            ("Pending", Some((0, 1)), Pending),
            ("Init:1/2", Some((0, 1)), Pending),
            ("NotReady", Some((1, 1)), Pending),
            ("CrashLoopBackOff", Some((0, 1)), Failing),
            ("Error", Some((0, 1)), Failing),
            ("OOMKilled", Some((1, 2)), Failing),
        ] {
            assert_eq!(health(status, ready, None), expected, "{status} {ready:?}");
        }
        for (status, gates, expected) in [
            ("Running", (0, 1), Pending),
            ("Running", (1, 2), Pending),
            ("Running", (2, 2), Healthy),
            ("Completed", (0, 1), Finished),
            ("CrashLoopBackOff", (1, 1), Failing),
        ] {
            let gated = health(status, Some((1, 1)), Some(gates));
            assert_eq!(gated, expected, "{status} {gates:?}");
        }
    }

    #[test]
    fn a_status_takes_the_tone_the_shared_cases_say() {
        let cases: Cases = serde_json::from_str(include_str!(
            "../../../packages/protocol/src/pod-status-cases.json"
        ))
        .unwrap();
        let wrong: Vec<&str> = cases
            .cases
            .iter()
            .filter(|case| {
                let tone = match status_tone(&case.status) {
                    Tone::Neutral => "neutral",
                    Tone::Warning => "warning",
                    Tone::Danger => "danger",
                    _ => "other",
                };
                tone != case.tone
            })
            .map(|case| case.status.as_str())
            .collect();
        assert_eq!(wrong, Vec::<&str>::new());
    }

    #[test]
    fn a_status_takes_the_phrases_the_shared_failure_cases_say() {
        #[derive(serde::Deserialize)]
        struct Cases {
            cases: Vec<Phrases>,
        }

        #[derive(serde::Deserialize)]
        struct Phrases {
            status: String,
            page: Option<String>,
            home: Option<String>,
        }

        let cases: Cases =
            serde_json::from_str(include_str!("../tests/cases/pod-failure-cases.json")).unwrap();
        let wrong: Vec<&str> = cases
            .cases
            .iter()
            .filter(|case| {
                let said = failure(&case.status).map(|failure| (failure.page, failure.home));
                said != case.page.as_deref().zip(case.home.as_deref())
            })
            .map(|case| case.status.as_str())
            .collect();
        assert_eq!(wrong, Vec::<&str>::new());
    }

    #[test]
    fn the_next_start_is_the_back_off_after_the_last_exit() {
        assert_eq!(
            next_start(
                "2026-11-03T10:00:00Z",
                "back-off 2m40s restarting failed container=api pod=api-0_default(5c2f)"
            )
            .as_deref(),
            Some("2026-11-03T10:02:40Z")
        );
        assert_eq!(
            next_start("2026-11-03T10:00:00Z", "back-off 1h0m0s restarting failed").as_deref(),
            Some("2026-11-03T11:00:00Z")
        );
        assert_eq!(
            next_start("2026-11-03T10:00:00Z", "Back-off pulling image"),
            None
        );
        assert_eq!(
            next_start(
                "2026-11-03T10:00:00Z",
                "back-off 99999999999h restarting failed"
            ),
            None
        );
    }
}
