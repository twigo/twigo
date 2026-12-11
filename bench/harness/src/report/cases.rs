//! The cases of 20,000 and 50,000 pods (ARCHITECTURE 3.8): each a fresh launch of the app that
//! `bench/harness.sh` drives with `TWIGO_BENCH_CASE`, into `cases/<name>` of the run's
//! directory. They are shown beside the judged rows and never judged.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{Filters, cpu_percent, median_mb, read, read_memory, stopped, text};
use crate::process::{Launch, Sample};
use crate::sessions::{core_percent, series};
use crate::stats::Spread;

pub const NAMES: [&str; 4] = ["five", "reader-30", "reader-100", "reader-300"];

/// As long as `apps/desktop/bench/case.ts` waits for every part of the list to be ready.
const READY_CAP_SECONDS: u32 = 120;

const LABELS: [&str; 16] = [
    "Rows",
    "Parts",
    "Launch → first rows",
    "First paint",
    "All parts ready",
    "Pod WATCHes held, namespace scope",
    "Pod WATCHes held, cluster scope",
    "Connections to the API server",
    "Core footprint",
    "Core CPU at rest, window on screen",
    "Idle CPU, window hidden",
    "Pod lists, namespace scope: streaming lists; paged LIST requests, one a page",
    "Pod lists, cluster scope: streaming lists; paged LIST requests, one a page",
    "Pod events sent, to every watcher of pods",
    "Filter → painted",
    "Filter cleared → painted",
];

/// The parts of the list when the case settled, by the state of those that were not ready.
#[derive(Deserialize)]
pub struct Parts {
    pub count: u32,
    pub omitted: u32,
    pub unready: BTreeMap<String, u32>,
}

/// `case.json`, which the driver writes (`apps/desktop/bench/case.ts`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Results {
    pub rows: u32,
    pub first_paint_ms: f64,
    pub first_rows_at: f64,
    pub ready_ms: Option<f64>,
    pub parts: Parts,
    pub filter: Option<Filters>,
}

/// How many TCP connections the app held to the API server's port, which the harness counted.
#[derive(Deserialize)]
pub struct Connections {
    pub established: u32,
}

pub struct Measured {
    pub results: Results,
    pub launch: Launch,
    pub memory: Vec<Sample>,
    pub visible: (Sample, Sample),
    pub idle: (Sample, Sample),
    pub connections: Connections,
    /// The API server's `/metrics` before the app started and while it held the case.
    pub apiserver: (String, String),
}

pub struct Case {
    pub name: &'static str,
    pub measured: Result<Measured, String>,
}

impl Measured {
    fn read(dir: &Path) -> Result<Self, String> {
        if let Some(message) = stopped(dir, "failure.json") {
            return Err(format!("the run stopped: {message}"));
        }
        Ok(Measured {
            results: read(dir, "case.json")?,
            launch: read(dir, "launch.json")?,
            memory: read_memory(dir)?,
            visible: (
                read(dir, "visible-start.json")?,
                read(dir, "visible-end.json")?,
            ),
            idle: (read(dir, "idle-start.json")?, read(dir, "idle-end.json")?),
            connections: read(dir, "connections.json")?,
            apiserver: (
                text(dir, "apiserver-before.txt")?,
                text(dir, "apiserver-after.txt")?,
            ),
        })
    }
}

pub fn read_all(dir: &Path) -> Vec<Case> {
    let cases = dir.join("cases");
    NAMES
        .into_iter()
        .filter(|name| cases.join(name).is_dir())
        .map(|name| Case {
            name,
            measured: Measured::read(&cases.join(name)),
        })
        .collect()
}

/// A series of the core group's pods. The watch events' series name them by `resource`, and by
/// `kind` on 1.33, whose `k8s.io/apiserver` v0.33.12 labels them group, version and kind where
/// v0.34.11 has group, version and resource (`endpoints/metrics/metrics.go`).
fn of_pods(labels: &HashMap<&str, &str>) -> bool {
    labels.get("group") == Some(&"")
        && (labels.get("resource") == Some(&"pods") || labels.get("kind") == Some(&"Pod"))
}

fn grew(apiserver: &(String, String), name: &str, wanted: &[(&str, &str)]) -> f64 {
    let pods = |metrics: &str| {
        series(metrics, name, |labels| {
            of_pods(labels)
                && wanted
                    .iter()
                    .all(|(key, value)| labels.get(key) == Some(value))
        })
    };
    pods(&apiserver.1) - pods(&apiserver.0)
}

/// Pod WATCHes that `apiserver_longrunning_requests` held in a scope while the case ran.
pub fn watches(apiserver: &(String, String), scope: &str) -> f64 {
    grew(
        apiserver,
        "apiserver_longrunning_requests",
        &[("verb", "WATCH"), ("scope", scope)],
    )
}

/// A different start time in the two snapshots means the API server restarted: its counters began
/// again and the watches of its other clients were not back yet.
fn restarted(apiserver: &(String, String)) -> bool {
    let started = |metrics: &str| {
        metrics
            .lines()
            .find_map(|line| line.strip_prefix("process_start_time_seconds "))
            .map(str::to_owned)
    };
    started(&apiserver.0) != started(&apiserver.1)
}

struct Lists {
    streaming: f64,
    paged: f64,
    paged_bytes: f64,
}

/// On a server that streams lists, which the app asks for, a list is a watch with initial events:
/// LIST's counters do not move, and `apiserver_request_total` counts a WATCH only when it ends,
/// after the second snapshot. A streaming list is counted when its initial events end, by
/// `apiserver_watch_list_duration_seconds`.
fn lists(apiserver: &(String, String), scope: &str) -> Lists {
    let paged = |name| grew(apiserver, name, &[("verb", "LIST"), ("scope", scope)]);
    Lists {
        streaming: grew(
            apiserver,
            "apiserver_watch_list_duration_seconds_count",
            &[("scope", scope)],
        ),
        paged: paged("apiserver_request_total"),
        paged_bytes: paged("apiserver_response_sizes_sum"),
    }
}

/// A paged list is one LIST request for each page, so the two are told apart and never added.
fn listed(apiserver: &(String, String), scope: &str) -> String {
    let lists = lists(apiserver, scope);
    format!(
        "{:.0} streaming; {:.0} paged LIST {}, {} after compression",
        lists.streaming,
        lists.paged,
        if lists.paged == 1.0 {
            "request"
        } else {
            "requests"
        },
        megabytes(lists.paged_bytes),
    )
}

/// The pod events sent and their bytes. Where the series name pods by `kind`, the size is of
/// another thing: v0.33.12 observes an object's bytes once for each serialization that the
/// watchers share (`endpoints/handlers/response.go`, `storage/cacher/caching_object.go`), so there
/// is none to set beside the count. Each event's bytes for each watcher come with
/// `watchEventMetricsRecorder` (`endpoints/handlers/watch.go`), which v0.34.4, v0.35.1 and v0.36.0
/// have and the images of `bench/cluster.sh` with them. The patches of 1.34 and 1.35 before those
/// name pods by `resource` and still count the old way, which this does not tell apart.
fn events(apiserver: &(String, String)) -> (f64, Option<f64>) {
    const SIZES: &str = "apiserver_watch_events_sizes_sum";
    (
        grew(apiserver, "apiserver_watch_events_total", &[]),
        (grew(apiserver, SIZES, &[("kind", "Pod")]) == 0.0).then(|| grew(apiserver, SIZES, &[])),
    )
}

/// The size of an event is counted before the response's compression, which a paged response's is
/// counted after, so the two never stand together unsaid. A streaming list at cluster scope that
/// is no watch the case holds is another client's (kwok's controller opens its watch of every pod
/// again every few minutes) or a second list of the app's, and the events it sent are in the count.
/// The watches held are the growth of a gauge, negative where another client's watch closed
/// between the snapshots, and then counted as none.
fn sent(apiserver: &(String, String)) -> String {
    let (events, bytes) = events(apiserver);
    let events = super::thousands(events.round() as u32);
    let sent = match bytes {
        Some(bytes) => format!("{events} events, {} before compression", megabytes(bytes)),
        None => format!("{events} events; this server does not count their bytes for each watcher"),
    };
    if lists(apiserver, "cluster").streaming > watches(apiserver, "cluster").max(0.0) {
        format!(
            "{sent}; more cluster-wide streaming lists than watches held, so the events may not be the case's alone"
        )
    } else {
        sent
    }
}

/// A reader's list has a part for each namespace it may read, as many as the reader's name says
/// (`fixture::shape`). With another number the case measured another list: the cluster grants the
/// reader something else, which `fixture check` cannot see in every form, or an access review
/// failed and the hub kept its namespace as a part.
fn listed_parts(case: &str, parts: &Parts) -> String {
    let shown = format!(
        "{} {}, {} omitted",
        parts.count,
        if parts.count == 1 { "part" } else { "parts" },
        parts.omitted
    );
    let granted = case
        .strip_prefix("reader-")
        .and_then(|namespaces| namespaces.parse::<u32>().ok());
    match granted {
        Some(namespaces) if namespaces != parts.count => format!(
            "{shown}; not the fixture's case: it lets this reader read {namespaces} namespaces"
        ),
        _ => shown,
    }
}

fn ready(parts: &Parts) -> String {
    let queued: u32 = parts.unready.values().sum();
    let held = parts.count.saturating_sub(queued);
    std::iter::once(format!("{held} ready"))
        .chain(
            parts
                .unready
                .iter()
                .map(|(state, count)| format!("{count} {state}")),
        )
        .collect::<Vec<_>>()
        .join(", ")
}

fn all_parts_ready(results: &Results) -> String {
    match results.ready_ms {
        Some(ms) => format!("{:.1} s", ms / 1000.0),
        None => format!(
            "not within {READY_CAP_SECONDS} s: {}",
            ready(&results.parts)
        ),
    }
}

fn median(samples: &[f64], error: &Option<String>) -> String {
    match error {
        Some(error) => format!("failed: {error}"),
        None => Spread::of(samples).map_or("-".into(), |s| format!("{:.1} ms", s.p50)),
    }
}

fn megabytes(bytes: f64) -> String {
    format!("{:.1} MB", bytes / super::MB)
}

fn values(name: &str, case: &Measured) -> Vec<String> {
    let Measured {
        results,
        launch,
        memory,
        visible,
        idle,
        connections,
        apiserver,
    } = case;
    let restarted = restarted(apiserver);
    let counted = |value: String| {
        if restarted {
            "not comparable: the API server restarted between the snapshots".to_owned()
        } else {
            value
        }
    };
    let filter = |pick: fn(&Filters) -> (&[f64], &Option<String>)| {
        results.filter.as_ref().map_or("-".into(), |filter| {
            let (samples, error) = pick(filter);
            median(samples, error)
        })
    };
    vec![
        results.rows.to_string(),
        listed_parts(name, &results.parts),
        format!("{:.0} ms", results.first_rows_at - launch.spawned_at_ms),
        format!("{:.0} ms", results.first_paint_ms),
        all_parts_ready(results),
        counted(format!("{:.0}", watches(apiserver, "namespace"))),
        counted(format!("{:.0}", watches(apiserver, "cluster"))),
        connections.established.to_string(),
        format!("{:.0} MB", median_mb(memory, |s| s.app.footprint)),
        format!("{:.2} %", core_percent(&visible.0, &visible.1)),
        format!("{:.2} %", cpu_percent(&idle.0, &idle.1)),
        counted(listed(apiserver, "namespace")),
        counted(listed(apiserver, "cluster")),
        counted(sent(apiserver)),
        filter(|f| (&f.filter_ms, &f.filter_error)),
        filter(|f| (&f.clear_ms, &f.clear_error)),
    ]
}

#[derive(Serialize)]
pub struct CaseRow {
    pub metric: &'static str,
    pub value: String,
}

#[derive(Serialize)]
pub struct CaseReport {
    pub name: &'static str,
    pub rows: Vec<CaseRow>,
}

/// The rows of one case, every one of them though the case stopped: the first then says why.
pub fn report(case: &Case) -> CaseReport {
    let values = match &case.measured {
        Ok(measured) => values(case.name, measured),
        Err(why) => std::iter::once(format!("not measured: {why}"))
            .chain(std::iter::repeat_n("-".to_owned(), LABELS.len() - 1))
            .collect(),
    };
    CaseReport {
        name: case.name,
        rows: LABELS
            .into_iter()
            .zip(values)
            .map(|(metric, value)| CaseRow { metric, value })
            .collect(),
    }
}

pub fn table(cases: &[CaseReport]) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    let _ = writeln!(
        out,
        "Cases, each a fresh launch of the app; shown, never judged"
    );
    let _ = writeln!(out);
    let names: Vec<&str> = cases.iter().map(|case| case.name).collect();
    let _ = writeln!(out, "| Metric | {} |", names.join(" | "));
    let _ = writeln!(out, "| --- |{}", " --- |".repeat(names.len()));
    for (i, metric) in LABELS.into_iter().enumerate() {
        let cells: Vec<&str> = cases
            .iter()
            .map(|case| case.rows[i].value.as_str())
            .collect();
        let _ = writeln!(out, "| {metric} | {} |", cells.join(" | "));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEFORE: &str = r#"# TYPE apiserver_longrunning_requests gauge
apiserver_longrunning_requests{component="apiserver",group="",resource="pods",scope="cluster",subresource="",verb="WATCH",version="v1"} 2
apiserver_longrunning_requests{component="apiserver",group="",resource="pods",scope="namespace",subresource="",verb="WATCH",version="v1"} 0
apiserver_longrunning_requests{component="apiserver",group="metrics.k8s.io",resource="pods",scope="namespace",subresource="",verb="WATCH",version="v1beta1"} 9
apiserver_longrunning_requests{component="apiserver",group="",resource="nodes",scope="cluster",subresource="",verb="WATCH",version="v1"} 40
apiserver_request_total{code="200",component="apiserver",dry_run="",group="",resource="pods",scope="cluster",subresource="",verb="LIST",version="v1"} 3
apiserver_response_sizes_sum{component="apiserver",group="",resource="pods",scope="cluster",subresource="",verb="LIST",version="v1"} 1000000
apiserver_watch_list_duration_seconds_count{group="",resource="pods",scope="cluster",version="v1"} 22
apiserver_watch_list_duration_seconds_count{group="",resource="pods",scope="namespace",version="v1"} 3
apiserver_watch_list_duration_seconds_count{group="",resource="nodes",scope="cluster",version="v1"} 16
apiserver_watch_events_total{group="",resource="pods",version="v1"} 4.102001e+06
apiserver_watch_events_total{group="",resource="nodes",version="v1"} 100
apiserver_watch_events_sizes_sum{group="",resource="pods",version="v1"} 1.0125816672e+10
"#;

    const AFTER: &str = r#"# TYPE apiserver_longrunning_requests gauge
apiserver_longrunning_requests{component="apiserver",group="",resource="pods",scope="cluster",subresource="",verb="WATCH",version="v1"} 2
apiserver_longrunning_requests{component="apiserver",group="",resource="pods",scope="namespace",subresource="",verb="WATCH",version="v1"} 24
apiserver_longrunning_requests{component="apiserver",group="metrics.k8s.io",resource="pods",scope="namespace",subresource="",verb="WATCH",version="v1beta1"} 9
apiserver_longrunning_requests{component="apiserver",group="",resource="nodes",scope="cluster",subresource="",verb="WATCH",version="v1"} 40
apiserver_request_total{code="200",component="apiserver",dry_run="",group="",resource="pods",scope="cluster",subresource="",verb="LIST",version="v1"} 4
apiserver_request_total{code="200",component="apiserver",dry_run="",group="",resource="pods",scope="namespace",subresource="",verb="LIST",version="v1"} 6
apiserver_request_total{code="200",component="apiserver",dry_run="",group="",resource="pods",scope="namespace",subresource="",verb="WATCH",version="v1"} 9
apiserver_response_sizes_sum{component="apiserver",group="",resource="pods",scope="cluster",subresource="",verb="LIST",version="v1"} 216500000
apiserver_response_sizes_sum{component="apiserver",group="",resource="pods",scope="namespace",subresource="",verb="LIST",version="v1"} 5000000
apiserver_watch_list_duration_seconds_count{group="",resource="pods",scope="cluster",version="v1"} 23
apiserver_watch_list_duration_seconds_count{group="",resource="pods",scope="namespace",version="v1"} 27
apiserver_watch_list_duration_seconds_count{group="",resource="nodes",scope="cluster",version="v1"} 19
apiserver_watch_events_total{group="",resource="pods",version="v1"} 4.152135e+06
apiserver_watch_events_total{group="",resource="nodes",version="v1"} 160
apiserver_watch_events_sizes_sum{group="",resource="pods",version="v1"} 1.0277035462e+10
"#;

    const BEFORE_133: &str = r#"apiserver_watch_events_total{group="",kind="Pod",version="v1"} 4.102001e+06
apiserver_watch_events_total{group="",kind="Node",version="v1"} 100
apiserver_watch_events_sizes_sum{group="",kind="Pod",version="v1"} 1.0125816672e+10
"#;

    const AFTER_133: &str = r#"apiserver_watch_events_total{group="",kind="Pod",version="v1"} 4.152135e+06
apiserver_watch_events_total{group="",kind="Node",version="v1"} 160
apiserver_watch_events_sizes_sum{group="",kind="Pod",version="v1"} 1.0277035462e+10
"#;

    fn snapshots() -> (String, String) {
        (BEFORE.to_owned(), AFTER.to_owned())
    }

    #[test]
    fn the_pod_watches_lists_and_events_a_case_made_are_read_from_the_snapshots() {
        let apiserver = snapshots();
        assert_eq!(watches(&apiserver, "namespace"), 24.0);
        assert_eq!(watches(&apiserver, "cluster"), 0.0);
        let counted = |scope| {
            let lists = lists(&apiserver, scope);
            (lists.streaming, lists.paged, lists.paged_bytes)
        };
        assert_eq!(counted("namespace"), (24.0, 6.0, 5_000_000.0));
        assert_eq!(counted("cluster"), (1.0, 1.0, 215_500_000.0));
        assert_eq!(events(&apiserver), (50_134.0, Some(151_218_790.0)));
    }

    #[test]
    fn streaming_lists_and_paged_requests_are_told_apart_and_never_added() {
        let apiserver = snapshots();
        assert_eq!(
            listed(&apiserver, "namespace"),
            "24 streaming; 6 paged LIST requests, 5.0 MB after compression"
        );
        assert_eq!(
            listed(&apiserver, "cluster"),
            "1 streaming; 1 paged LIST request, 215.5 MB after compression"
        );
    }

    #[test]
    fn the_pod_events_of_both_forms_of_their_series_are_counted() {
        let resource = snapshots();
        let kind = (BEFORE_133.to_owned(), AFTER_133.to_owned());
        assert_eq!(events(&resource), (50_134.0, Some(151_218_790.0)));
        assert_eq!(events(&kind), (50_134.0, None));
        assert_eq!(
            sent(&kind),
            "50,134 events; this server does not count their bytes for each watcher"
        );
    }

    fn at_cluster_scope(watches: (u32, u32), lists: (u32, u32)) -> (String, String) {
        let snapshot = |watches: u32, lists: u32, events: u32| {
            format!(
                "apiserver_longrunning_requests{{group=\"\",resource=\"pods\",scope=\"cluster\",verb=\"WATCH\"}} {watches}\n\
                 apiserver_watch_list_duration_seconds_count{{group=\"\",resource=\"pods\",scope=\"cluster\"}} {lists}\n\
                 apiserver_watch_events_total{{group=\"\",resource=\"pods\"}} {events}\n\
                 apiserver_watch_events_sizes_sum{{group=\"\",resource=\"pods\"}} {}\n",
                events * 3000,
            )
        };
        (
            snapshot(watches.0, lists.0, 100),
            snapshot(watches.1, lists.1, 2600),
        )
    }

    const NOT_ALONE: &str = "more cluster-wide streaming lists than watches held, so the events may not be the case's alone";

    #[test]
    fn the_events_size_says_it_is_counted_before_compression() {
        assert_eq!(
            sent(&at_cluster_scope((0, 1), (10, 11))),
            "2,500 events, 7.5 MB before compression"
        );
    }

    #[test]
    fn events_stand_unmarked_where_every_cluster_wide_list_is_a_watch_the_case_holds() {
        for (case, watches, lists) in [
            (
                "a case that holds one cluster-wide watch and lists once",
                (0, 1),
                (10, 11),
            ),
            ("a reader holds none and lists none", (0, 0), (10, 10)),
            ("two watches and two lists", (0, 2), (10, 12)),
            (
                "another client's watch closed and the case made no list",
                (1, 0),
                (10, 10),
            ),
        ] {
            let events = sent(&at_cluster_scope(watches, lists));
            assert!(!events.contains(NOT_ALONE), "{case}: {events}");
        }
    }

    #[test]
    fn events_say_they_may_not_be_the_cases_alone_where_cluster_wide_lists_outnumber_its_watches() {
        let events = "2,500 events, 7.5 MB before compression";
        assert_eq!(
            sent(&at_cluster_scope((0, 1), (10, 12))),
            format!("{events}; {NOT_ALONE}"),
            "a case that holds one cluster-wide watch, with a list that is no watch of its own"
        );
        assert_eq!(
            sent(&at_cluster_scope((0, 0), (10, 11))),
            format!("{events}; {NOT_ALONE}"),
            "a reader, with a list"
        );
        assert_eq!(
            sent(&at_cluster_scope((1, 0), (10, 11))),
            format!("{events}; {NOT_ALONE}"),
            "a list of the case's own while another client's watch closed"
        );
        assert_eq!(
            sent(&snapshots()),
            format!("50,134 events, 151.2 MB before compression; {NOT_ALONE}")
        );
    }

    fn parts(held: u32, queued: u32) -> Parts {
        Parts {
            count: held + queued,
            omitted: 100,
            unready: BTreeMap::from([("queued".to_owned(), queued)]),
        }
    }

    fn results(ready_ms: Option<f64>, parts: Parts) -> Results {
        Results {
            rows: 0,
            first_paint_ms: 0.0,
            first_rows_at: 0.0,
            ready_ms,
            parts,
            filter: None,
        }
    }

    #[test]
    fn a_reader_whose_parts_are_not_its_namespaces_is_told_in_its_cell() {
        assert_eq!(
            listed_parts("reader-30", &parts(30, 0)),
            "30 parts, 100 omitted"
        );
        assert_eq!(
            listed_parts("reader-30", &parts(24, 5)),
            "29 parts, 100 omitted; not the fixture's case: it lets this reader read 30 namespaces"
        );
        assert_eq!(listed_parts("five", &parts(5, 0)), "5 parts, 100 omitted");
    }

    #[test]
    fn a_filter_that_failed_is_told_in_its_cell() {
        assert_eq!(median(&[22.0, 21.0, 37.0], &None), "22.0 ms");
        assert_eq!(
            median(&[22.0], &Some("no filter field focused".into())),
            "failed: no filter field focused"
        );
    }

    #[test]
    fn parts_ready_in_time_read_the_time_and_those_still_waiting_at_the_cap_read_by_state() {
        assert_eq!(
            all_parts_ready(&results(Some(4200.0), parts(30, 0))),
            "4.2 s"
        );
        assert_eq!(
            all_parts_ready(&results(None, parts(24, 276))),
            "not within 120 s: 24 ready, 276 queued"
        );
    }
}
