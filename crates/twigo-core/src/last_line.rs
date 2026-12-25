//! The line that says why a container's last instance ended, which an open pod and the home's
//! attention show (ARCHITECTURE 4.1, 4.6): one read of the last lines of that instance, and from
//! them the last that starts a crash report, else the last of all; and what the core keeps of the
//! reads, so that a page and a home read an instance once between them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::{BoxFuture, Shared, WeakShared};
use tokio::time::Instant;
use twigo_cache::hub::Hub;
use twigo_kube::client::Clients;
use twigo_kube::errors::{self, Class};

/// How long an answer that nothing has asked for stays, until the next answer comes.
pub(crate) const KEPT: Duration = Duration::from_secs(600);

const TAIL: i64 = 20;

/// What the lines that start a crash report begin with, as a runtime prints them as it dies.
const MARKERS: &[&str] = &["panic:", "fatal error:", "Traceback", "Exception", "Error:"];

/// The line of the container's instance that ended last, without its escapes: the last line of its
/// last [`TAIL`] that begins with a marker, else its last; None when it wrote none or the kubelet
/// could not read it.
///
/// The kubelet keeps one ended instance of a container, so that one is read: the previous instance
/// while a new one runs, else the one the kubelet reads without `previous`, the ended current one
/// or, in a crash loop's back-off, the last (`validateContainerLogStatus`, kubernetes v1.37.0).
/// With `previous` there a quick crash loop's status may still name an instance the kubelet
/// removed. A body it cannot read says why in a line without a time. A read that failed gives the
/// class of its failure: the context's clients could not be had, or the request failed.
async fn read(
    hub: &Hub,
    context: &str,
    namespace: &str,
    pod: &str,
    container: &str,
    running: bool,
) -> Result<Option<String>, Class> {
    let params = &kube::api::LogParams {
        container: Some(container.to_owned()),
        previous: running,
        tail_lines: Some(TAIL),
        timestamps: true,
        ..kube::api::LogParams::default()
    };
    let pods = twigo_kinds::PODS.resource();
    let path = pods.path(&twigo_kinds::Scope::Namespace(namespace.to_owned()));
    let path = path.as_str();
    let logs = |clients: Arc<Clients>| async move {
        let request = kube::core::Request::new(path)
            .logs(pod, params)
            .map_err(|_| Class::Refused)?;
        let text = clients.api.request_text(request).await;
        text.map_err(|error| errors::classify(&error))
    };
    let text = hub
        .over(context, logs)
        .await
        .map_err(|error| error.class())??;
    Ok(choose(&text))
}

/// Whether a read that failed of `class` may be made again: the cluster did not answer for now,
/// or the read got no credential that it took, which a sign-in changes. Any other failure answers
/// for the instance.
pub(crate) fn passes(class: Class) -> bool {
    matches!(class, Class::Transient | Class::Credential { .. })
}

/// The instance of a container that a line is read for: the one that ended last, by the pod's uid
/// and the container's restart count. `running` says that a new one runs, so the one that ended
/// is the previous, which the same restart count names while the container waits or has ended.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Instance {
    pub context: String,
    pub uid: Arc<str>,
    pub container: String,
    pub restarts: u64,
    pub running: bool,
}

type Read = BoxFuture<'static, Result<Option<String>, Class>>;

#[derive(Default)]
struct Held {
    lines: HashMap<Instance, (Option<String>, Instant)>,
    /// The reads on their way, which an item that wants one polls in place of making its own, for
    /// as long as an item holds it.
    reading: HashMap<Instance, WeakShared<Read>>,
}

/// The lines read of the instances, which every item that shows one takes as it is, and the reads
/// on their way, so that items that want the same one run it once. A read that the cluster did
/// not answer for now ([`passes`]) is no answer, so the next item that wants it makes it again;
/// any other failure is the answer, no line.
#[derive(Default)]
pub(crate) struct Cache {
    held: Mutex<Held>,
}

impl Cache {
    fn lock(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().expect("last line lock")
    }

    /// The line read for the instance, none while no read has answered for it.
    pub(crate) fn of(&self, instance: &Instance) -> Option<Option<String>> {
        let mut held = self.lock();
        let (line, used) = held.lines.get_mut(instance)?;
        *used = Instant::now();
        Some(line.clone())
    }

    /// The read of the instance's line that is on its way for another item, else the one `hub`
    /// makes of the pod's log, which puts its answer here as it ends; where the line is held, the
    /// read is done. The reads are futures of the items that poll them, so a panic in one ends the
    /// items that poll it and none runs on its own.
    pub(crate) fn read(
        self: &Arc<Self>,
        hub: &Hub,
        instance: Instance,
        namespace: &str,
        pod: &str,
    ) -> Shared<Read> {
        let mut held = self.lock();
        if let Some((line, used)) = held.lines.get_mut(&instance) {
            *used = Instant::now();
            return futures::future::ready(Ok(line.clone())).boxed().shared();
        }
        held.reading
            .retain(|_, on_its_way| on_its_way.upgrade().is_some());
        if let Some(on_its_way) = held.reading.get(&instance).and_then(WeakShared::upgrade) {
            return on_its_way;
        }
        let (cache, hub, namespace, pod) = (
            Arc::clone(self),
            hub.clone(),
            namespace.to_owned(),
            pod.to_owned(),
        );
        let key = instance.clone();
        let read: Read = async move {
            let read = read(
                &hub,
                &instance.context,
                &namespace,
                &pod,
                &instance.container,
                instance.running,
            )
            .await;
            cache.put(&instance, &read);
            read
        }
        .boxed();
        let read = read.shared();
        if let Some(on_its_way) = read.downgrade() {
            held.reading.insert(key, on_its_way);
        }
        read
    }

    /// Takes in what a read came to, and lets go of the lines that nothing has asked for in
    /// [`KEPT`].
    fn put(&self, instance: &Instance, read: &Result<Option<String>, Class>) {
        let now = Instant::now();
        let mut held = self.lock();
        held.lines
            .retain(|_, (_, used)| now.duration_since(*used) < KEPT);
        held.reading.remove(instance);
        let line = match read {
            Ok(line) => line.clone(),
            Err(class) if passes(*class) => return,
            Err(_) => None,
        };
        held.lines.insert(instance.clone(), (line, now));
    }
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

    fn instance(restarts: u64) -> Instance {
        Instance {
            context: "kind-test".to_owned(),
            uid: "5c2f".into(),
            container: "api".to_owned(),
            restarts,
            running: false,
        }
    }

    const LOG: &str = "/api/v1/namespaces/shop/pods/api-0/log";

    #[tokio::test(start_paused = true)]
    async fn items_that_want_one_instance_run_one_read_and_a_later_one_takes_its_line() {
        let fake = twigo_cache::fake::Fake::default();
        fake.log(stamped(&["panic: boom"]));
        let (hub, _clients) = fake.hub(Budgets::default());
        let cache = Arc::new(Cache::default());
        let first = cache.read(&hub, instance(3), "shop", "api-0");
        let second = cache.read(&hub, instance(3), "shop", "api-0");
        let line = Ok(Some("panic: boom".to_owned()));
        assert_eq!(first.await, line);
        assert_eq!(second.await, line);
        assert_eq!(cache.read(&hub, instance(3), "shop", "api-0").await, line);
        assert_eq!(fake.count("/log"), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_the_cluster_did_not_answer_for_now_is_no_answer_and_any_other_failure_is_one() {
        let fake = twigo_cache::fake::Fake::default();
        fake.log(stamped(&["panic: boom"]));
        fake.state().no_endpoints.insert(LOG.to_owned());
        let (hub, _clients) = fake.hub(Budgets::default());
        let cache = Arc::new(Cache::default());
        let read = cache.read(&hub, instance(3), "shop", "api-0").await;
        assert_eq!(read, Err(Class::Transient));
        assert_eq!(cache.of(&instance(3)), None);

        fake.state().no_endpoints.clear();
        fake.state().unauthorized.insert(LOG.to_owned());
        let read = cache.read(&hub, instance(3), "shop", "api-0").await;
        assert_eq!(read, Err(Class::Credential { unanswered: false }));
        assert_eq!(cache.of(&instance(3)), None);

        fake.state().unauthorized.clear();
        fake.state().forbidden.insert(LOG.to_owned());
        let read = cache.read(&hub, instance(3), "shop", "api-0").await;
        assert_eq!(read, Err(Class::Forbidden));
        assert_eq!(cache.of(&instance(3)), Some(None));
        let read = cache.read(&hub, instance(3), "shop", "api-0").await;
        assert_eq!(read, Ok(None));
        assert_eq!(fake.count("/log"), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_line_that_nothing_asked_for_in_ten_minutes_goes_with_the_next_answer() {
        let fake = twigo_cache::fake::Fake::default();
        fake.log(stamped(&["panic: boom"]));
        let (hub, _clients) = fake.hub(Budgets::default());
        let cache = Arc::new(Cache::default());
        for restarts in [1, 2] {
            let _ = cache.read(&hub, instance(restarts), "shop", "api-0").await;
        }
        tokio::time::sleep(Duration::from_secs(300)).await;
        assert!(cache.of(&instance(1)).is_some());
        tokio::time::sleep(Duration::from_secs(301)).await;
        let _ = cache.read(&hub, instance(3), "shop", "api-0").await;
        assert!(cache.of(&instance(1)).is_some(), "asked for 301 s ago");
        assert!(cache.of(&instance(2)).is_none(), "asked for 601 s ago");
    }

    #[tokio::test(start_paused = true)]
    async fn a_container_that_runs_and_one_that_waits_at_one_restart_count_are_two_instances() {
        let fake = twigo_cache::fake::Fake::default();
        fake.log(stamped(&["panic: boom"]));
        let (hub, _clients) = fake.hub(Budgets::default());
        let cache = Arc::new(Cache::default());
        let running = Instance {
            running: true,
            ..instance(3)
        };
        let _ = cache.read(&hub, running.clone(), "shop", "api-0").await;
        assert_eq!(cache.of(&instance(3)), None);
        let _ = cache.read(&hub, instance(3), "shop", "api-0").await;
        assert_eq!(fake.count("/log"), 2);
        assert_eq!(fake.count("previous=true"), 1);
        assert!(cache.of(&running).is_some() && cache.of(&instance(3)).is_some());
    }
}
