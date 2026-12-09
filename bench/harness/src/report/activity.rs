//! WebKit's own record of the page's activity state in the full run's app, which `bench/harness.sh`
//! reads from the unified log into `activity.ndjson` (docs/bench.md, the window). WebKit draws a
//! page that it counts visually idle at half speed, so the time the page was held so inside the
//! change window is what tells that drawing from the app's own slow frames.

use std::path::Path;

use k8s_openapi::jiff::Timestamp;
use serde::Deserialize;

/// `ActivityState::IsVisuallyIdle` (`Source/WebCore/page/ActivityState.h`).
const VISUALLY_IDLE: u32 = 1 << 5;
/// The line `WebPageProxy::dispatchActivityStateChange` logs when the state changes, as its
/// format string and as its message hold it.
const TRANSITION_FORMAT: &str = "state changed from %d to %d";
const TRANSITION: &str = "state changed from ";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line {
    timestamp: String,
    format_string: Option<String>,
    event_message: String,
}

/// The page's activity state changing, at a Unix time in milliseconds.
#[derive(Debug, PartialEq)]
pub struct Transition {
    pub at_ms: f64,
    pub from: u32,
    pub to: u32,
}

impl Transition {
    /// None for a line that is not a transition or that does not parse, such as the trailer that
    /// `log show` ends with.
    fn parse(line: &str) -> Option<Transition> {
        let line: Line = serde_json::from_str(line).ok()?;
        let named = match &line.format_string {
            Some(format) => format.contains(TRANSITION_FORMAT),
            None => line.event_message.contains(TRANSITION),
        };
        if !named {
            return None;
        }
        let (_, states) = line.event_message.split_once(TRANSITION)?;
        let (from, to) = states.split_once(" to ")?;
        let at = Timestamp::strptime("%Y-%m-%d %H:%M:%S%.f%z", &line.timestamp).ok()?;
        Some(Transition {
            at_ms: at.as_millisecond() as f64,
            from: from.parse().ok()?,
            to: to.trim().parse().ok()?,
        })
    }
}

/// The transitions of `activity.ndjson`, none where the file is missing or unreadable.
pub fn read(dir: &Path) -> Vec<Transition> {
    std::fs::read_to_string(dir.join("activity.ndjson")).map_or_else(
        |_| Vec::new(),
        |text| text.lines().filter_map(Transition::parse).collect(),
    )
}

/// How long WebKit held the page visually idle over the change window.
#[derive(Debug, PartialEq)]
pub enum Idle {
    /// The record has no transition, or the window's span is not known.
    NotRead,
    /// A line is earlier than the one before it, or its `from` is not the `to` of the one before:
    /// a line is missing or out of place, and what the rest says of the page cannot be trusted.
    NotWhole,
    Never,
    /// For this many milliseconds of the window.
    Held(f64),
}

impl Idle {
    /// From the transitions of a whole record, in time order, and the change window's span in Unix
    /// milliseconds: the page is visually idle from a transition whose new state has the bit to the
    /// next whose new state has not, and its state before the first transition is that one's `from`.
    pub fn over(transitions: &[Transition], span: Option<(f64, f64)>) -> Idle {
        let (Some((from, to)), Some(first)) = (span, transitions.first()) else {
            return Idle::NotRead;
        };
        if transitions
            .windows(2)
            .any(|pair| pair[1].at_ms < pair[0].at_ms || pair[1].from != pair[0].to)
        {
            return Idle::NotWhole;
        }
        let mut state = first.from;
        let mut at = from;
        let mut held = 0.0;
        for transition in transitions {
            if transition.at_ms <= from {
                state = transition.to;
            } else if transition.at_ms < to {
                if state & VISUALLY_IDLE != 0 {
                    held += transition.at_ms - at;
                }
                at = transition.at_ms;
                state = transition.to;
            } else {
                break;
            }
        }
        if state & VISUALLY_IDLE != 0 {
            held += to - at;
        }
        if held == 0.0 {
            Idle::Never
        } else {
            Idle::Held(held)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL_RUN: &str = include_str!("../../tests/fixtures/activity.ndjson");

    fn at(at_ms: f64, from: u32, to: u32) -> Transition {
        Transition { at_ms, from, to }
    }

    const IDLE: u32 = VISUALLY_IDLE | 30;

    fn over(transitions: &[Transition]) -> Idle {
        Idle::over(transitions, Some((100.0, 200.0)))
    }

    #[test]
    fn the_real_runs_transitions_give_the_time_the_page_was_idle_in_its_change_window() {
        let transitions: Vec<Transition> = REAL_RUN.lines().filter_map(Transition::parse).collect();
        assert_eq!(transitions.len(), 9);
        assert_eq!(
            Idle::over(
                &transitions,
                Some((1_796_804_152_012.0, 1_796_804_212_019.0))
            ),
            Idle::Held(33_835.0)
        );
    }

    #[test]
    fn the_time_is_cut_at_both_ends_of_the_window() {
        assert_eq!(
            over(&[at(50.0, 30, IDLE), at(130.0, IDLE, 30)]),
            Idle::Held(30.0),
            "set before the window, cleared inside it"
        );
        assert_eq!(
            over(&[at(170.0, 30, IDLE), at(250.0, IDLE, 30)]),
            Idle::Held(30.0),
            "set inside the window, cleared after it"
        );
        assert_eq!(
            over(&[
                at(120.0, 30, IDLE),
                at(150.0, IDLE, 30),
                at(180.0, 30, IDLE)
            ]),
            Idle::Held(50.0),
            "set twice inside the window, the second time never cleared"
        );
        assert_eq!(
            over(&[at(50.0, 30, IDLE), at(250.0, IDLE, 30)]),
            Idle::Held(100.0),
            "set before the window and cleared after it"
        );
    }

    #[test]
    fn a_bit_set_before_the_window_and_never_cleared_holds_the_whole_window() {
        assert_eq!(over(&[at(50.0, 30, IDLE)]), Idle::Held(100.0));
    }

    #[test]
    fn a_bit_set_and_cleared_before_the_window_holds_none_of_it() {
        assert_eq!(over(&[at(20.0, 30, IDLE), at(50.0, IDLE, 30)]), Idle::Never);
    }

    #[test]
    fn a_record_whose_transitions_all_lie_after_the_window_says_what_held_by_its_first_from() {
        assert_eq!(over(&[at(250.0, IDLE, 30)]), Idle::Held(100.0));
        assert_eq!(over(&[at(250.0, 30, IDLE)]), Idle::Never);
    }

    #[test]
    fn a_record_without_a_transition_or_a_span_is_not_read() {
        assert_eq!(over(&[]), Idle::NotRead);
        assert_eq!(
            Idle::over(&[at(50.0, 30, IDLE)], None),
            Idle::NotRead,
            "the window's span is not known"
        );
    }

    #[test]
    fn a_record_whose_lines_are_out_of_order_is_not_whole() {
        assert_eq!(
            over(&[at(150.0, 30, IDLE), at(120.0, IDLE, 30)]),
            Idle::NotWhole
        );
    }

    #[test]
    fn a_record_with_a_line_missing_is_not_whole() {
        assert_eq!(
            over(&[at(50.0, 30, 31), at(180.0, IDLE, 30)]),
            Idle::NotWhole
        );
    }

    #[test]
    fn lines_of_one_instant_that_follow_one_from_another_are_whole() {
        assert_eq!(
            over(&[at(150.0, 30, IDLE), at(150.0, IDLE, 30)]),
            Idle::Never
        );
    }

    fn line(timestamp: &str, message: &str) -> String {
        serde_json::json!({
            "timestamp": timestamp,
            "processID": 64991,
            "formatString": "%p - WebPageProxy::dispatchActivityStateChange: state changed from %d to %d",
            "eventMessage": message,
        })
        .to_string()
    }

    #[test]
    fn a_line_that_is_not_a_transition_or_does_not_parse_is_skipped_and_the_rest_counted() {
        let message = |from, to| {
            format!(
                "0x1 - WebPageProxy::dispatchActivityStateChange: state changed from {from} to {to}"
            )
        };
        let other_format = serde_json::json!({
            "timestamp": "2026-12-09 09:15:40.000000+0100",
            "formatString": "%p - dispatchActivityStateChange: potentiallyChangedActivityStateFlags=%d",
            "eventMessage": message(1, 2),
        });
        let no_format = serde_json::json!({
            "timestamp": "2026-12-09 09:15:41.000000+0100",
            "eventMessage": message(3, 4),
        });
        let text = [
            line("2026-12-09 09:15:38.500000+0100", &message(32, 184)),
            "not json at all".to_owned(),
            other_format.to_string(),
            line("2026-12-09 09:15:39", &message(184, 157)),
            line("2026-12-09 09:15:39.500000+0100", &message(157, 29)),
            line(
                "2026-12-09 09:15:39.600000+0100",
                "state changed from x to y",
            ),
            line(
                "2026-12-09 09:15:39.700000+0100",
                "WebPageProxy: nothing changed",
            ),
            no_format.to_string(),
            r#"{"count":5,"finished":1}"#.to_owned(),
        ]
        .join("\n");
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("activity.ndjson"), text).unwrap();
        let read = read(dir.path());
        assert_eq!(
            read.iter().map(|t| (t.from, t.to)).collect::<Vec<_>>(),
            [(32, 184), (157, 29), (3, 4)]
        );
        assert_eq!(read[0].at_ms, 1_796_804_138_500.0);
    }

    #[test]
    fn no_file_an_empty_file_and_a_file_with_only_the_trailer_hold_no_transition() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(dir.path()), []);
        std::fs::write(dir.path().join("activity.ndjson"), "").unwrap();
        assert_eq!(read(dir.path()), []);
        std::fs::write(
            dir.path().join("activity.ndjson"),
            "{\"count\":0,\"finished\":1}\n",
        )
        .unwrap();
        assert_eq!(read(dir.path()), []);
    }
}
