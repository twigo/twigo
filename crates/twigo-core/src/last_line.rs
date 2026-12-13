//! The line that says why a container's last instance ended, which an open pod and the home's
//! attention show (ARCHITECTURE 4.1, 4.6): one read of the last lines of that instance, and from
//! them the last that starts a crash report, else the last of all.

use twigo_cache::hub::Hub;

const TAIL: i64 = 20;

/// What the lines that start a crash report begin with, as a runtime prints them as it dies.
const MARKERS: &[&str] = &["panic:", "fatal error:", "Traceback", "Exception", "Error:"];

/// A read that the cluster did not answer: the context's clients could not be had, or the request
/// failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unanswered;

/// The line of the container's instance that ended last, without its escapes: the last line of its
/// last [`TAIL`] that begins with a marker, else its last; None when it wrote none or the kubelet
/// could not read it.
///
/// The kubelet keeps one ended instance of a container, so that one is read: the previous instance
/// while a new one runs, else the one the kubelet reads without `previous`, the ended current one
/// or, in a crash loop's back-off, the last (`validateContainerLogStatus`, kubernetes v1.37.0).
/// With `previous` there a quick crash loop's status may still name an instance the kubelet
/// removed. A body it cannot read says why in a line without a time.
pub(crate) async fn read(
    hub: &Hub,
    context: &str,
    namespace: &str,
    pod: &str,
    container: &str,
    running: bool,
) -> Result<Option<String>, Unanswered> {
    let clients = hub.clients(context).await.map_err(|_| Unanswered)?;
    let params = kube::api::LogParams {
        container: Some(container.to_owned()),
        previous: running,
        tail_lines: Some(TAIL),
        timestamps: true,
        ..kube::api::LogParams::default()
    };
    let pods = twigo_kinds::PODS.resource();
    let request =
        kube::core::Request::new(pods.path(&twigo_kinds::Scope::Namespace(namespace.to_owned())))
            .logs(pod, &params)
            .map_err(|_| Unanswered)?;
    let text = clients
        .api
        .request_text(request)
        .await
        .map_err(|_| Unanswered)?;
    Ok(choose(&text))
}

fn choose(text: &str) -> Option<String> {
    let lines: Vec<_> = text
        .lines()
        .map(|line| twigo_sessions::logs::line::parse(line.as_bytes()))
        .collect();
    let last = lines.last()?;
    last.at?;
    let shown = lines
        .iter()
        .rev()
        .filter(|line| line.at.is_some())
        .find(|line| MARKERS.iter().any(|marker| line.text.starts_with(marker)))
        .unwrap_or(last);
    Some(shown.text.clone()).filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use twigo_kube::client::Budgets;

    use super::*;

    fn stamped(lines: &[&str]) -> String {
        lines
            .iter()
            .enumerate()
            .map(|(at, line)| format!("2026-12-04T10:00:{at:02}.000000000Z {line}\n"))
            .collect()
    }

    #[test]
    fn a_go_panic_whose_stack_ends_with_a_frame_shows_the_panic_line() {
        let text = stamped(&[
            "starting",
            "panic: PAYMENTS_DB_URL is not set",
            "",
            "goroutine 1 [running]:",
            "main.main()",
            "\t/app/main.go:12 +0x1d",
            "exit status 2",
        ]);
        assert_eq!(
            choose(&text).as_deref(),
            Some("panic: PAYMENTS_DB_URL is not set")
        );
    }

    #[test]
    fn the_last_report_wins_over_an_earlier_one() {
        let text = stamped(&[
            "Traceback (most recent call last):",
            "  File \"a.py\", line 1",
            "Error: first",
            "retrying",
            "fatal error: all goroutines are asleep - deadlock!",
            "goroutine 1 [chan receive]:",
        ]);
        assert_eq!(
            choose(&text).as_deref(),
            Some("fatal error: all goroutines are asleep - deadlock!")
        );
    }

    #[test]
    fn a_crash_with_no_marker_shows_its_last_line() {
        let text = stamped(&[
            "listening on :8080",
            "level=error msg=\"connection refused\"",
        ]);
        assert_eq!(
            choose(&text).as_deref(),
            Some("level=error msg=\"connection refused\"")
        );
    }

    #[test]
    fn a_marker_inside_a_line_starts_no_report() {
        let text = stamped(&["ready", "request failed: Error: timeout", "closing"]);
        assert_eq!(choose(&text).as_deref(), Some("closing"));
    }

    #[test]
    fn escapes_do_not_reach_the_line() {
        let text = stamped(&["\u{1b}[31mpanic: boom\u{1b}[0m"]);
        assert_eq!(choose(&text).as_deref(), Some("panic: boom"));
    }

    #[test]
    fn a_body_the_kubelet_could_not_read_says_why_in_a_line_with_no_time_and_is_no_line() {
        let text = "unable to retrieve container logs for containerd://abc\n";
        assert_eq!(choose(text), None);
        assert_eq!(choose(""), None);
        assert_eq!(choose(&stamped(&[""])), None);
    }

    #[tokio::test]
    async fn the_read_takes_the_last_twenty_lines_of_the_container_that_ended() {
        let fake = twigo_cache::fake::Fake::default();
        fake.log(stamped(&[
            "panic: boom",
            "goroutine 1 [running]:",
            "\t/app/main.go:12",
        ]));
        let (hub, _clients) = fake.hub(Budgets::default());
        let line = read(&hub, "kind-test", "shop", "api-0", "api", false).await;
        assert_eq!(line, Ok(Some("panic: boom".to_owned())));
        let line = read(&hub, "kind-test", "shop", "api-0", "api", true).await;
        assert_eq!(line, Ok(Some("panic: boom".to_owned())));
        let asked = fake.state().requests.clone();
        let uris: Vec<&str> = asked.iter().map(|(_, uri)| uri.as_str()).collect();
        assert_eq!(uris.len(), 2);
        for uri in &uris {
            assert!(
                uri.contains("/pods/api-0/log?")
                    && uri.contains("container=api")
                    && uri.contains("tailLines=20")
                    && uri.contains("timestamps=true"),
                "{uri}"
            );
        }
        assert!(!uris[0].contains("previous") && uris[1].contains("previous=true"));
    }
}
