//! What a person goes through before a command runs (ARCHITECTURE 6.4):
//! friction grows with what the command risks, and the context's mode and
//! type raise it.

use std::time::Duration;

use tokio::time::Instant;
use twigo_ipc::{ContextAccess, Environment, Friction, Mode, ModeSource};

/// How long a toast counts down before a pod its controller replaces is
/// deleted, as Headlamp holds it.
pub const COUNTDOWN_SECONDS: u32 = 5;

/// What a command risks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Risk {
    /// An undo puts it back: scale, cordon, suspend (ARCHITECTURE 6.4).
    Reversible,
    /// A pod that its controller replaces goes.
    Replaced,
    /// What it does stays: an object goes, pods are replaced, a Job runs.
    Lasting,
    /// It reaches everything an object holds, as deleting a namespace, a
    /// node or a CustomResourceDefinition does, or many objects at once;
    /// `name` is what the person types: the object's name, or for many the
    /// context's, as `guarded` asks.
    Wide { name: String },
    /// Secret-grade data shows (3.6).
    Reveal,
    /// The person has just read what it changes: the two plans that take a
    /// preview, an apply, whose diff 6.5 shows before it runs, and a
    /// rollback to a revision, whose dry run it shows the same way; and a
    /// rollback's undo, whose diff is the rollback's read the other way,
    /// while it leaves the annotations that preview read.
    Reviewed,
    /// What an extension says can be done with an object, whose dialog shows
    /// the server's dry run of the write: a person confirms it on every
    /// context, as the extension's words are not Twigo's.
    Extension,
    /// A shell, an attach or a debug container, which a person opens often,
    /// so `guarded` asks in a dialog rather than for a typed name (6.4).
    Shell,
    /// A lasting change of the context's own protection: the context's
    /// access before and after it, as it is first, then under each set of
    /// the locks that may go taken away, the person's choices kept.
    Protection(Vec<(ContextAccess, ContextAccess)>),
    /// An unlock, which ends by itself and leaves every write in `guarded`
    /// asking for the context's name.
    Unlock,
    /// A grant to an MCP client, which lets an agent read and nothing more,
    /// so it weighs alike on every context: a person confirms it.
    Grant,
}

/// The friction of `risk` on `context`. A `read-only` context blocks a
/// write before its friction matters, and asks the most of anything else.
pub fn friction(risk: &Risk, context: &str, access: &ContextAccess) -> Friction {
    let typed_context = || Friction::Typed {
        text: context.to_owned(),
    };
    match (risk, access.mode) {
        (Risk::Unlock | Risk::Grant | Risk::Extension, _) => Friction::Confirm,
        (Risk::Protection(_), _) if access.source == ModeSource::Unmarked => Friction::AtOnce,
        (Risk::Protection(views), _) if views.iter().all(|(from, to)| keeps(from, to)) => {
            Friction::AtOnce
        }
        (Risk::Protection(_), _) => typed_context(),
        (Risk::Reveal, Mode::ReadWrite) => Friction::AtOnce,
        (Risk::Reveal, Mode::Guarded | Mode::ReadOnly) => Friction::Confirm,
        (Risk::Reviewed, Mode::ReadWrite) => Friction::AtOnce,
        (Risk::Reviewed, Mode::Guarded | Mode::ReadOnly) => Friction::Confirm,
        (Risk::Shell, Mode::ReadWrite) => Friction::AtOnce,
        (Risk::Shell, Mode::Guarded | Mode::ReadOnly) => Friction::Confirm,
        (_, Mode::Guarded | Mode::ReadOnly) => typed_context(),
        (Risk::Reversible, Mode::ReadWrite) => Friction::AtOnce,
        (Risk::Replaced, Mode::ReadWrite)
            if access.environment != Some(Environment::Production) =>
        {
            Friction::Countdown {
                seconds: COUNTDOWN_SECONDS,
            }
        }
        (Risk::Replaced | Risk::Lasting, Mode::ReadWrite) => Friction::Confirm,
        (Risk::Wide { name }, Mode::ReadWrite) => Friction::Typed { text: name.clone() },
    }
}

/// The friction of starting over from the person's protection file named
/// `file`. It leaves every context the file held `read-only` unmarked or
/// at what its locks say, the admin's entries aside, and a change that
/// leaves a context unmarked weighs as one to `read-write`, which from
/// `read-only` asks for the name typed (ARCHITECTURE 6.4): it acts on no
/// context, so the name is the file's.
pub fn start_over(file: &str) -> Friction {
    Friction::Typed {
        text: file.to_owned(),
    }
}

/// What a person did not go through of the friction a command asked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unmet {
    #[error("the countdown has not ended")]
    Countdown,
    #[error("type {0} to confirm")]
    Typed(String),
}

/// Whether a person went through `friction`, asked `since`: its countdown
/// ended, or `typed` is its text. The command bus checks a command's here,
/// and the policy a change of protection's and a start over's.
pub fn met(friction: &Friction, since: Instant, typed: Option<&str>) -> Result<(), Unmet> {
    match friction {
        Friction::Countdown { seconds }
            if since.elapsed() < Duration::from_secs((*seconds).into()) =>
        {
            Err(Unmet::Countdown)
        }
        Friction::Typed { text } if typed != Some(text.as_str()) => Err(Unmet::Typed(text.clone())),
        _ => Ok(()),
    }
}

/// Whether a change from `from` to `to` leaves the context at least as
/// strict as the mode it keeps. Leaving it unmarked weighs as `read-write`,
/// since any change from there runs at once, unless it was unmarked already;
/// a context unmarked before, which only a lock leaves unasked, counts as
/// its `guarded`.
pub fn keeps(from: &ContextAccess, to: &ContextAccess) -> bool {
    let unmarked = |access: &ContextAccess| access.source == ModeSource::Unmarked;
    let to = if unmarked(to) && !unmarked(from) {
        Mode::ReadWrite
    } else {
        to.mode
    };
    to >= lasting(from)
}

/// The mode a context keeps: an unlocked one relocks to `read-only`, which
/// a lasting change is weighed against.
fn lasting(access: &ContextAccess) -> Mode {
    if access.unlocked_until.is_some() {
        Mode::ReadOnly
    } else {
        access.mode
    }
}

/// Whether going through `planned` also meets `now`: what a plan's friction
/// was is enough while the mode asks no more, and a typed name holds only
/// for the same name.
pub fn covers(planned: &Friction, now: &Friction) -> bool {
    fn rank(friction: &Friction) -> u8 {
        match friction {
            Friction::AtOnce => 0,
            Friction::Countdown { .. } => 1,
            Friction::Confirm => 2,
            Friction::Typed { .. } => 3,
        }
    }
    planned == now || rank(planned) > rank(now)
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use twigo_ipc::ModeSource;

    use super::*;

    const CASES: &str = include_str!("../tests/cases/friction-cases.json");

    #[derive(Deserialize)]
    struct Cases {
        friction: Vec<Asked>,
        covers: Vec<Covered>,
    }

    #[derive(Deserialize)]
    struct Asked {
        name: String,
        risk: CaseRisk,
        context: String,
        access: Held,
        expect: Friction,
    }

    #[derive(Deserialize)]
    struct Covered {
        name: String,
        planned: Friction,
        now: Friction,
        covers: bool,
    }

    #[derive(Deserialize)]
    #[serde(tag = "kind", rename_all = "camelCase")]
    enum CaseRisk {
        Reversible,
        Replaced,
        Lasting,
        Wide { name: String },
        Reveal,
        Reviewed,
        Extension,
        Shell,
        Unlock,
        Grant,
        Protection { steps: Vec<Step> },
    }

    #[derive(Deserialize)]
    struct Step {
        from: Held,
        to: Held,
    }

    #[derive(Deserialize)]
    struct Held {
        mode: Mode,
        #[serde(default)]
        environment: Option<Environment>,
        #[serde(default)]
        source: Option<String>,
        #[serde(default)]
        unlocked: bool,
    }

    impl Held {
        fn access(&self) -> ContextAccess {
            ContextAccess {
                mode: self.mode,
                source: match self.source.as_deref() {
                    None => ModeSource::User { overrides: None },
                    Some("unmarked") => ModeSource::Unmarked,
                    Some("kubeconfig") => ModeSource::Kubeconfig,
                    Some(environment) => ModeSource::Environment {
                        environment: serde_json::from_value(environment.into()).unwrap(),
                    },
                },
                environment: self.environment,
                unlocked_until: self.unlocked.then_some(1),
            }
        }
    }

    impl CaseRisk {
        fn risk(&self) -> Risk {
            match self {
                CaseRisk::Reversible => Risk::Reversible,
                CaseRisk::Replaced => Risk::Replaced,
                CaseRisk::Lasting => Risk::Lasting,
                CaseRisk::Wide { name } => Risk::Wide { name: name.clone() },
                CaseRisk::Reveal => Risk::Reveal,
                CaseRisk::Reviewed => Risk::Reviewed,
                CaseRisk::Extension => Risk::Extension,
                CaseRisk::Shell => Risk::Shell,
                CaseRisk::Unlock => Risk::Unlock,
                CaseRisk::Grant => Risk::Grant,
                CaseRisk::Protection { steps } => Risk::Protection(
                    steps
                        .iter()
                        .map(|step| (step.from.access(), step.to.access()))
                        .collect(),
                ),
            }
        }
    }

    fn access(mode: Mode, environment: Option<Environment>) -> ContextAccess {
        ContextAccess {
            mode,
            source: ModeSource::User { overrides: None },
            environment,
            unlocked_until: None,
        }
    }

    #[test]
    fn the_friction_cases_pass() {
        let cases: Cases = serde_json::from_str(CASES).unwrap();
        let wrong: Vec<&str> = cases
            .friction
            .iter()
            .filter(|case| {
                friction(&case.risk.risk(), &case.context, &case.access.access()) != case.expect
            })
            .map(|case| case.name.as_str())
            .collect();
        assert_eq!(wrong, Vec::<&str>::new());
    }

    #[test]
    fn the_covers_cases_pass() {
        let cases: Cases = serde_json::from_str(CASES).unwrap();
        let wrong: Vec<&str> = cases
            .covers
            .iter()
            .filter(|case| covers(&case.planned, &case.now) != case.covers)
            .map(|case| case.name.as_str())
            .collect();
        assert_eq!(wrong, Vec::<&str>::new());
    }

    #[test]
    fn a_friction_is_met_once_its_countdown_ended_or_its_text_is_typed() {
        let now = Instant::now();
        let countdown = Friction::Countdown {
            seconds: COUNTDOWN_SECONDS,
        };
        let waited = Duration::from_secs(COUNTDOWN_SECONDS.into());
        let almost = now
            .checked_sub(waited - Duration::from_millis(100))
            .unwrap();
        assert_eq!(met(&countdown, almost, None), Err(Unmet::Countdown));
        assert_eq!(
            met(&countdown, now.checked_sub(waited).unwrap(), None),
            Ok(())
        );

        let typed = Friction::Typed {
            text: "kind-a".to_owned(),
        };
        let mismatch = Err(Unmet::Typed("kind-a".to_owned()));
        assert_eq!(met(&typed, now, None), mismatch);
        assert_eq!(met(&typed, now, Some("kind-b")), mismatch);
        assert_eq!(met(&typed, now, Some("kind-a")), Ok(()));
        assert_eq!(met(&Friction::Confirm, now, None), Ok(()));
        assert_eq!(met(&Friction::AtOnce, now, None), Ok(()));
    }

    #[test]
    fn a_change_asks_for_the_name_where_it_lowers_the_context_under_any_set_of_locks_gone() {
        let typed = Friction::Typed {
            text: "kind-a".to_owned(),
        };
        let locked = ContextAccess {
            source: ModeSource::Kubeconfig,
            ..access(Mode::ReadOnly, None)
        };
        let typed_as = |mode, environment| ContextAccess {
            source: ModeSource::Environment { environment },
            ..access(mode, Some(environment))
        };
        let unmarked = ContextAccess {
            source: ModeSource::Unmarked,
            ..access(Mode::Guarded, None)
        };
        let (development, staging, production) = (
            typed_as(Mode::ReadWrite, Environment::Development),
            typed_as(Mode::Guarded, Environment::Staging),
            typed_as(Mode::ReadOnly, Environment::Production),
        );
        let held = (locked.clone(), locked.clone());
        let cases = [
            (&unmarked, &development, typed.clone()),
            (&unmarked, &staging, Friction::AtOnce),
            (&unmarked, &production, Friction::AtOnce),
            (&unmarked, &unmarked, Friction::AtOnce),
            (&staging, &production, Friction::AtOnce),
        ];
        for (before, after, expected) in cases {
            let risk = Risk::Protection(vec![held.clone(), (before.clone(), after.clone())]);
            assert_eq!(
                friction(&risk, "kind-a", &locked),
                expected,
                "from {before:?} to {after:?} beneath the lock"
            );
        }
        let guarded = access(Mode::Guarded, None);
        let lowered = Risk::Protection(vec![
            (locked.clone(), guarded.clone()),
            (unmarked.clone(), guarded),
        ]);
        assert_eq!(friction(&lowered, "kind-a", &locked), typed);
        let between = Risk::Protection(vec![
            held,
            (production, staging.clone()),
            (unmarked, staging),
        ]);
        assert_eq!(friction(&between, "kind-a", &locked), typed);
    }
}
