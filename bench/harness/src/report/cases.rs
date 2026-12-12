//! The cases of 20,000 and 50,000 pods (ARCHITECTURE 3.8): each a fresh launch of the app that
//! `bench/harness.sh` drives with `TWIGO_BENCH_CASE`, into `cases/<name>` of the run's
//! directory. They are shown beside the judged rows and never judged.

mod background;
mod deployments;
mod home;
mod palette;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{Filters, cpu_percent, median_mb, read, read_memory, stopped, text};
use crate::process::{Launch, Sample};
use crate::sessions::{core_percent, series};
use crate::stats::Spread;

/// The cases of one pod list, which share their rows.
const LISTS: [&str; 4] = ["five", "reader-30", "reader-100", "reader-300"];

pub const NAMES: [&str; 8] = [
    "five",
    "reader-30",
    "reader-100",
    "reader-300",
    "deployments",
    "home",
    "background",
    "palette",
];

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

/// What a pod list's case left, which the pod lists and `deployments` share.
pub struct Listed {
    pub results: Results,
    pub launch: Launch,
    pub memory: Vec<Sample>,
    pub visible: (Sample, Sample),
    pub idle: (Sample, Sample),
    pub connections: Connections,
    /// The API server's `/metrics` before the app started and while it held the case.
    pub apiserver: (String, String),
}

pub enum Measured {
    List(Box<Listed>),
    Home(home::Home),
    Background(background::Background),
    Palette(palette::Palette),
}

pub struct Case {
    pub name: &'static str,
    pub measured: Result<Measured, String>,
}

impl Measured {
    fn read(name: &str, dir: &Path) -> Result<Self, String> {
        if let Some(message) = stopped(dir, "failure.json") {
            return Err(format!("the run stopped: {message}"));
        }
        match name {
            "home" => home::Home::read(dir).map(Measured::Home),
            "background" => background::Background::read(dir).map(Measured::Background),
            "palette" => palette::Palette::read(dir).map(Measured::Palette),
            _ => Listed::read(dir).map(|listed| Measured::List(Box::new(listed))),
        }
    }
}

impl Listed {
    fn read(dir: &Path) -> Result<Self, String> {
        Ok(Listed {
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
            measured: Measured::read(name, &cases.join(name)),
        })
        .collect()
}

/// The resource a series is of. The watch events' series name it by `resource`, and by `kind` on
/// 1.33, whose `k8s.io/apiserver` v0.33.12 labels them group, version and kind where v0.34.11 has
/// group, version and resource (`endpoints/metrics/metrics.go`).
struct Of {
    group: &'static str,
    resource: &'static str,
    kind: &'static str,
}

const PODS: Of = Of {
    group: "",
    resource: "pods",
    kind: "Pod",
};

const REPLICASETS: Of = Of {
    group: "apps",
    resource: "replicasets",
    kind: "ReplicaSet",
};

const DEPLOYMENTS: Of = Of {
    group: "apps",
    resource: "deployments",
    kind: "Deployment",
};

const NODES: Of = Of {
    group: "",
    resource: "nodes",
    kind: "Node",
};

const EVENTS: Of = Of {
    group: "",
    resource: "events",
    kind: "Event",
};

impl Of {
    fn matches(&self, labels: &HashMap<&str, &str>) -> bool {
        labels.get("group") == Some(&self.group)
            && (labels.get("resource") == Some(&self.resource)
                || labels.get("kind") == Some(&self.kind))
    }
}

/// The growth of a series of `of` whose labels include `wanted`, and of any scope where `scope`
/// names none.
fn grew(
    apiserver: &(String, String),
    of: &Of,
    name: &str,
    scope: Option<&str>,
    wanted: &[(&str, &str)],
) -> f64 {
    let read = |metrics: &str| {
        series(metrics, name, |labels| {
            of.matches(labels)
                && scope.is_none_or(|scope| labels.get("scope") == Some(&scope))
                && wanted
                    .iter()
                    .all(|(key, value)| labels.get(key) == Some(value))
        })
    };
    read(&apiserver.1) - read(&apiserver.0)
}

/// WATCHes that `apiserver_longrunning_requests` held of `of` in a scope while the case ran.
fn watches(apiserver: &(String, String), of: &Of, scope: Option<&str>) -> f64 {
    grew(
        apiserver,
        of,
        "apiserver_longrunning_requests",
        scope,
        &[("verb", "WATCH")],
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

/// What a row built from the two snapshots says where they cannot be compared.
fn compared(apiserver: &(String, String), value: String) -> String {
    if restarted(apiserver) {
        "not comparable: the API server restarted between the snapshots".to_owned()
    } else {
        value
    }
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
fn lists(apiserver: &(String, String), of: &Of, scope: Option<&str>) -> Lists {
    let paged = |name| grew(apiserver, of, name, scope, &[("verb", "LIST")]);
    Lists {
        streaming: grew(
            apiserver,
            of,
            "apiserver_watch_list_duration_seconds_count",
            scope,
            &[],
        ),
        paged: paged("apiserver_request_total"),
        paged_bytes: paged("apiserver_response_sizes_sum"),
    }
}

/// A paged list is one LIST request for each page, so the two are told apart and never added.
fn listed(apiserver: &(String, String), of: &Of, scope: Option<&str>) -> String {
    let lists = lists(apiserver, of, scope);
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

/// What the API server counted of one resource, whoever asked: its streaming lists and paged LIST
/// requests with their bytes, and the WATCHes held at the second snapshot by scope.
fn requests(apiserver: &(String, String), of: &Of) -> String {
    let held = |scope| watches(apiserver, of, Some(scope)).max(0.0);
    let (cluster, namespace) = (held("cluster"), held("namespace"));
    compared(
        apiserver,
        format!(
            "{}; {cluster:.0} {} held at cluster scope, {namespace:.0} at namespace scope",
            listed(apiserver, of, None),
            if cluster == 1.0 { "WATCH" } else { "WATCHes" },
        ),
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
        grew(apiserver, &PODS, "apiserver_watch_events_total", None, &[]),
        (grew(apiserver, &PODS, SIZES, None, &[("kind", "Pod")]) == 0.0)
            .then(|| grew(apiserver, &PODS, SIZES, None, &[])),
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
    let cluster = Some("cluster");
    if lists(apiserver, &PODS, cluster).streaming > watches(apiserver, &PODS, cluster).max(0.0) {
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

fn values(name: &str, case: &Listed) -> Vec<String> {
    let Listed {
        results,
        launch,
        memory,
        visible,
        idle,
        connections,
        apiserver,
    } = case;
    let counted = |value: String| compared(apiserver, value);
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
        counted(format!(
            "{:.0}",
            watches(apiserver, &PODS, Some("namespace"))
        )),
        counted(format!("{:.0}", watches(apiserver, &PODS, Some("cluster")))),
        connections.established.to_string(),
        format!("{:.0} MB", median_mb(memory, |s| s.app.footprint)),
        format!("{:.2} %", core_percent(&visible.0, &visible.1)),
        format!("{:.2} %", cpu_percent(&idle.0, &idle.1)),
        counted(listed(apiserver, &PODS, Some("namespace"))),
        counted(listed(apiserver, &PODS, Some("cluster"))),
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
    let labels: &[&'static str] = match case.name {
        "deployments" => &deployments::LABELS,
        "home" => &home::LABELS,
        "background" => &background::LABELS,
        "palette" => &palette::LABELS,
        _ => &LABELS,
    };
    let values = match &case.measured {
        Ok(Measured::List(listed)) if case.name == "deployments" => deployments::values(listed),
        Ok(Measured::List(listed)) => values(case.name, listed),
        Ok(Measured::Home(held)) => home::values(held),
        Ok(Measured::Background(left)) => background::values(left),
        Ok(Measured::Palette(opened)) => palette::values(opened),
        Err(why) => std::iter::once(format!("not measured: {why}"))
            .chain(std::iter::repeat_n("-".to_owned(), labels.len() - 1))
            .collect(),
    };
    CaseReport {
        name: case.name,
        rows: labels
            .iter()
            .copied()
            .zip(values)
            .map(|(metric, value)| CaseRow { metric, value })
            .collect(),
    }
}

/// The pod lists' cases side by side, one column each, and every other case in a table of its own,
/// whose rows are its own.
pub fn table(cases: &[CaseReport]) -> String {
    use std::fmt::Write as _;

    let (lists, others): (Vec<&CaseReport>, Vec<&CaseReport>) =
        cases.iter().partition(|case| LISTS.contains(&case.name));
    let mut out = String::new();
    if !lists.is_empty() {
        let _ = writeln!(
            out,
            "Cases, each a fresh launch of the app; shown, never judged"
        );
        let _ = writeln!(out);
        let names: Vec<&str> = lists.iter().map(|case| case.name).collect();
        let _ = writeln!(out, "| Metric | {} |", names.join(" | "));
        let _ = writeln!(out, "| --- |{}", " --- |".repeat(names.len()));
        for (i, metric) in LABELS.into_iter().enumerate() {
            let cells: Vec<&str> = lists
                .iter()
                .map(|case| case.rows[i].value.as_str())
                .collect();
            let _ = writeln!(out, "| {metric} | {} |", cells.join(" | "));
        }
    }
    for case in others {
        if !out.is_empty() {
            let _ = writeln!(out);
        }
        let _ = writeln!(
            out,
            "Case {}, a fresh launch of the app; shown, never judged",
            case.name
        );
        let _ = writeln!(out);
        let _ = writeln!(out, "| Metric | {} |", case.name);
        let _ = writeln!(out, "| --- | --- |");
        for row in &case.rows {
            let _ = writeln!(out, "| {} | {} |", row.metric, row.value);
        }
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
        assert_eq!(watches(&apiserver, &PODS, Some("namespace")), 24.0);
        assert_eq!(watches(&apiserver, &PODS, Some("cluster")), 0.0);
        let counted = |scope| {
            let lists = lists(&apiserver, &PODS, Some(scope));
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
            listed(&apiserver, &PODS, Some("namespace")),
            "24 streaming; 6 paged LIST requests, 5.0 MB after compression"
        );
        assert_eq!(
            listed(&apiserver, &PODS, Some("cluster")),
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

    use crate::process::Process;

    #[test]
    fn the_report_reads_the_cases_the_harness_runs_in_the_order_it_runs_them() {
        let script =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../harness.sh")).unwrap();
        let listed = script
            .lines()
            .find_map(|line| line.strip_prefix("CASES=\""))
            .and_then(|line| line.strip_suffix('"'))
            .expect("the harness lists its cases");
        assert_eq!(listed.split(' ').collect::<Vec<_>>(), NAMES);
    }

    fn put(dir: &Path, name: &str, value: serde_json::Value) {
        std::fs::write(dir.join(name), value.to_string()).unwrap();
    }

    fn sampled(at_ms: f64, footprint_mb: u64, rss_mb: u64, cpu_ns: u64) -> serde_json::Value {
        serde_json::to_value(Sample {
            at_ms,
            app: Process {
                pid: 700,
                responsible: 700,
                name: "twigo".to_owned(),
                rss: rss_mb * 1_000_000,
                footprint: footprint_mb * 1_000_000,
                cpu_ns,
            },
            webkit: vec![],
            other_webkit: vec![],
        })
        .unwrap()
    }

    fn list_case(
        run: &Path,
        name: &str,
        footprint_mb: u64,
        snapshots: (&str, &str),
    ) -> std::path::PathBuf {
        let dir = run.join("cases").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        put(
            &dir,
            "case.json",
            serde_json::json!({
                "rows": 5692, "firstPaintMs": 410.0, "firstRowsAt": 8000.0, "readyMs": 900.0,
                "parts": { "count": 1, "omitted": 0, "unready": {} }, "filter": null,
            }),
        );
        put(
            &dir,
            "launch.json",
            serde_json::json!({ "spawnedAtMs": 5000.0 }),
        );
        for (n, footprint) in [footprint_mb - 2, footprint_mb, footprint_mb + 3]
            .into_iter()
            .enumerate()
        {
            put(
                &dir,
                &format!("memory-{}.json", n + 1),
                sampled(0.0, footprint, footprint + 40, 0),
            );
        }
        put(&dir, "visible-start.json", sampled(0.0, 1, 1, 0));
        put(
            &dir,
            "visible-end.json",
            sampled(20_000.0, 1, 1, 100_000_000),
        );
        put(&dir, "idle-start.json", sampled(0.0, 1, 1, 0));
        put(&dir, "idle-end.json", sampled(30_000.0, 1, 1, 60_000_000));
        put(
            &dir,
            "connections.json",
            serde_json::json!({ "established": 1 }),
        );
        std::fs::write(dir.join("apiserver-before.txt"), snapshots.0).unwrap();
        std::fs::write(dir.join("apiserver-after.txt"), snapshots.1).unwrap();
        dir
    }

    fn read_case(run: &Path, name: &str) -> CaseReport {
        let cases = read_all(run);
        report(cases.iter().find(|case| case.name == name).unwrap())
    }

    fn cell<'a>(case: &'a CaseReport, metric: &str) -> &'a str {
        &case
            .rows
            .iter()
            .find(|row| row.metric == metric)
            .unwrap_or_else(|| panic!("no row {metric:?}"))
            .value
    }

    const DEPLOYMENTS_BEFORE: &str = r#"apiserver_longrunning_requests{group="",resource="pods",scope="cluster",verb="WATCH"} 2
apiserver_longrunning_requests{group="apps",resource="deployments",scope="cluster",verb="WATCH"} 0
apiserver_longrunning_requests{group="apps",resource="replicasets",scope="cluster",verb="WATCH"} 0
apiserver_request_total{code="200",group="apps",resource="deployments",scope="cluster",verb="LIST"} 4
apiserver_response_sizes_sum{group="apps",resource="deployments",scope="cluster",verb="LIST"} 1000000
apiserver_watch_list_duration_seconds_count{group="",resource="pods",scope="cluster"} 5
apiserver_watch_list_duration_seconds_count{group="apps",resource="deployments",scope="cluster"} 3
"#;

    const DEPLOYMENTS_AFTER: &str = r#"apiserver_longrunning_requests{group="",resource="pods",scope="cluster",verb="WATCH"} 3
apiserver_longrunning_requests{group="metrics.k8s.io",resource="pods",scope="namespace",verb="WATCH"} 9
apiserver_longrunning_requests{group="apps",resource="deployments",scope="cluster",verb="WATCH"} 1
apiserver_longrunning_requests{group="apps",resource="deployments",scope="namespace",verb="WATCH"} 2
apiserver_longrunning_requests{group="apps",resource="replicasets",scope="cluster",verb="WATCH"} 1
apiserver_request_total{code="200",group="apps",resource="deployments",scope="cluster",verb="LIST"} 7
apiserver_request_total{code="200",group="apps",resource="replicasets",scope="cluster",verb="LIST"} 12
apiserver_response_sizes_sum{group="apps",resource="deployments",scope="cluster",verb="LIST"} 3500000
apiserver_response_sizes_sum{group="apps",resource="replicasets",scope="cluster",verb="LIST"} 920000
apiserver_watch_list_duration_seconds_count{group="",resource="pods",scope="cluster"} 6
apiserver_watch_list_duration_seconds_count{group="apps",resource="deployments",scope="cluster"} 4
"#;

    #[test]
    fn the_deployments_case_reads_what_each_resource_it_holds_cost_the_api_server_and_the_core() {
        let run = tempfile::tempdir().unwrap();
        list_case(
            run.path(),
            "deployments",
            100,
            (DEPLOYMENTS_BEFORE, DEPLOYMENTS_AFTER),
        );
        let case = read_case(run.path(), "deployments");
        let labels: Vec<&str> = case.rows.iter().map(|row| row.metric).collect();
        assert_eq!(labels, deployments::LABELS);
        assert_eq!(cell(&case, "Rows"), "5692");
        assert_eq!(cell(&case, "First paint"), "410 ms");
        assert_eq!(cell(&case, "All parts ready"), "0.9 s");
        assert_eq!(
            cell(&case, "Core footprint, and resident size"),
            "100 MB footprint, 140 MB resident"
        );
        assert_eq!(
            cell(
                &case,
                "Pods: streaming lists; paged LIST requests; WATCHes held"
            ),
            "1 streaming; 0 paged LIST requests, 0.0 MB after compression; 1 WATCH held at cluster scope, 0 at namespace scope"
        );
        assert_eq!(
            cell(
                &case,
                "ReplicaSets: streaming lists; paged LIST requests; WATCHes held"
            ),
            "0 streaming; 12 paged LIST requests, 0.9 MB after compression; 1 WATCH held at cluster scope, 0 at namespace scope"
        );
        assert_eq!(
            cell(
                &case,
                "Deployments: streaming lists; paged LIST requests; WATCHes held"
            ),
            "1 streaming; 3 paged LIST requests, 2.5 MB after compression; 1 WATCH held at cluster scope, 2 at namespace scope"
        );
        assert_eq!(cell(&case, "Core CPU at rest, window on screen"), "0.50 %");
        assert_eq!(cell(&case, "Idle CPU, window hidden"), "0.20 %");
    }

    #[test]
    fn the_deployments_case_has_a_table_of_its_own_beside_the_pod_lists() {
        let run = tempfile::tempdir().unwrap();
        for name in ["reader-30", "deployments"] {
            list_case(
                run.path(),
                name,
                100,
                (DEPLOYMENTS_BEFORE, DEPLOYMENTS_AFTER),
            );
        }
        let reports: Vec<CaseReport> = read_all(run.path()).iter().map(report).collect();
        let table = table(&reports);
        let (lists, deployments) = table
            .split_once("\nCase deployments, a fresh launch of the app; shown, never judged\n")
            .expect("a table of its own");
        assert!(lists.contains("| Metric | reader-30 |"), "{lists}");
        assert!(!lists.contains("Deployments:"), "{lists}");
        assert!(
            deployments.contains("| Metric | deployments |"),
            "{deployments}"
        );
        assert!(deployments.contains("| Rows | 5692 |"), "{deployments}");
    }

    #[test]
    fn a_deployments_case_that_stopped_says_why_in_its_first_row_and_leaves_the_others_empty() {
        let run = tempfile::tempdir().unwrap();
        let dir = list_case(
            run.path(),
            "deployments",
            100,
            (DEPLOYMENTS_BEFORE, DEPLOYMENTS_AFTER),
        );
        put(
            &dir,
            "failure.json",
            serde_json::json!({ "message": "no first rows" }),
        );
        let case = read_case(run.path(), "deployments");
        assert_eq!(case.rows.len(), deployments::LABELS.len());
        assert_eq!(
            case.rows[0].value,
            "not measured: the run stopped: no first rows"
        );
        assert!(case.rows[1..].iter().all(|row| row.value == "-"));
    }

    #[test]
    fn the_deployments_case_does_not_compare_snapshots_of_a_restarted_api_server() {
        let run = tempfile::tempdir().unwrap();
        list_case(
            run.path(),
            "deployments",
            100,
            (
                &format!("{DEPLOYMENTS_BEFORE}process_start_time_seconds 1.7e9\n"),
                &format!("{DEPLOYMENTS_AFTER}process_start_time_seconds 1.8e9\n"),
            ),
        );
        let case = read_case(run.path(), "deployments");
        for label in &deployments::LABELS[4..7] {
            assert!(
                cell(&case, label).contains("not comparable: the API server restarted"),
                "{label}"
            );
        }
        assert_eq!(cell(&case, "Rows"), "5692");
    }

    fn home_case(run: &Path, snapshots: (&str, &str), items: u32) -> std::path::PathBuf {
        let dir = run.join("cases").join("home");
        std::fs::create_dir_all(&dir).unwrap();
        put(
            &dir,
            "case.json",
            serde_json::json!({ "attentionMs": 1830.0, "items": items }),
        );
        for (n, footprint) in [70, 71, 72, 73, 74].into_iter().enumerate() {
            put(
                &dir,
                &format!("memory-{}.json", n + 1),
                sampled(0.0, footprint, footprint + 40, 0),
            );
        }
        std::fs::write(dir.join("apiserver-before.txt"), snapshots.0).unwrap();
        std::fs::write(dir.join("apiserver-after.txt"), snapshots.1).unwrap();
        dir
    }

    const HOME_BEFORE: &str = r#"apiserver_longrunning_requests{group="",resource="nodes",scope="cluster",verb="WATCH"} 40
apiserver_longrunning_requests{group="",resource="events",scope="cluster",verb="WATCH"} 0
apiserver_watch_list_duration_seconds_count{group="",resource="nodes",scope="cluster"} 16
"#;

    const HOME_AFTER: &str = r#"apiserver_longrunning_requests{group="",resource="pods",scope="cluster",verb="WATCH"} 1
apiserver_longrunning_requests{group="",resource="nodes",scope="cluster",verb="WATCH"} 41
apiserver_longrunning_requests{group="metrics.k8s.io",resource="nodes",scope="cluster",verb="WATCH"} 9
apiserver_longrunning_requests{group="",resource="events",scope="cluster",verb="WATCH"} 1
apiserver_longrunning_requests{group="events.k8s.io",resource="events",scope="cluster",verb="WATCH"} 5
apiserver_longrunning_requests{group="apps",resource="deployments",scope="cluster",verb="WATCH"} 1
apiserver_watch_list_duration_seconds_count{group="",resource="pods",scope="cluster"} 1
apiserver_watch_list_duration_seconds_count{group="",resource="nodes",scope="cluster"} 17
apiserver_watch_list_duration_seconds_count{group="",resource="events",scope="cluster"} 2
apiserver_watch_list_duration_seconds_count{group="events.k8s.io",resource="events",scope="cluster"} 4
apiserver_watch_list_duration_seconds_count{group="apps",resource="deployments",scope="cluster"} 1
"#;

    #[test]
    fn the_home_case_reads_when_its_attention_was_painted_and_what_each_resource_it_tallies_cost() {
        let run = tempfile::tempdir().unwrap();
        home_case(run.path(), (HOME_BEFORE, HOME_AFTER), 0);
        let case = read_case(run.path(), "home");
        let labels: Vec<&str> = case.rows.iter().map(|row| row.metric).collect();
        assert_eq!(labels, home::LABELS);
        assert_eq!(
            cell(&case, "Space opened → Needs attention painted"),
            "1830 ms, its words that nothing needs attention"
        );
        assert_eq!(
            cell(&case, "Core footprint, 45 to 60 s after the space opened"),
            "72 MB"
        );
        let pods = "Pods: streaming lists; paged LIST requests; WATCHes held";
        assert_eq!(
            cell(&case, pods),
            "1 streaming; 0 paged LIST requests, 0.0 MB after compression; 1 WATCH held at cluster scope, 0 at namespace scope"
        );
        assert_eq!(
            cell(
                &case,
                "Nodes: streaming lists; paged LIST requests; WATCHes held"
            ),
            "1 streaming; 0 paged LIST requests, 0.0 MB after compression; 1 WATCH held at cluster scope, 0 at namespace scope"
        );
        assert_eq!(
            cell(
                &case,
                "Events: streaming lists; paged LIST requests; WATCHes held"
            ),
            "2 streaming; 0 paged LIST requests, 0.0 MB after compression; 1 WATCH held at cluster scope, 0 at namespace scope",
            "the events of events.k8s.io are another resource's"
        );
        assert_eq!(
            cell(
                &case,
                "ReplicaSets: streaming lists; paged LIST requests; WATCHes held"
            ),
            "0 streaming; 0 paged LIST requests, 0.0 MB after compression; 0 WATCHes held at cluster scope, 0 at namespace scope"
        );
    }

    #[test]
    fn the_home_case_says_how_many_rows_its_attention_drew() {
        let run = tempfile::tempdir().unwrap();
        for (items, drew) in [(1, "1 row"), (3, "3 rows")] {
            home_case(run.path(), (HOME_BEFORE, HOME_AFTER), items);
            let case = read_case(run.path(), "home");
            assert_eq!(
                cell(&case, "Space opened → Needs attention painted"),
                format!("1830 ms, {drew}")
            );
        }
    }

    #[test]
    fn a_home_case_without_what_the_driver_writes_says_which_file_is_missing() {
        let run = tempfile::tempdir().unwrap();
        let dir = home_case(run.path(), (HOME_BEFORE, HOME_AFTER), 0);
        std::fs::remove_file(dir.join("case.json")).unwrap();
        let case = read_case(run.path(), "home");
        assert!(
            case.rows[0].value.starts_with("not measured: case.json: "),
            "{}",
            case.rows[0].value
        );
        assert_eq!(case.rows.len(), home::LABELS.len());
        assert!(case.rows[1..].iter().all(|row| row.value == "-"));
    }

    fn background_case(run: &Path, snapshots: (&str, &str)) -> std::path::PathBuf {
        let dir = run.join("cases").join("background");
        std::fs::create_dir_all(&dir).unwrap();
        put(
            &dir,
            "case.json",
            serde_json::json!({ "context": "kind-bench-background", "homeMs": 2100.0 }),
        );
        put(
            &dir,
            "idle-start.json",
            sampled(5_000.0, 60, 100, 1_000_000_000),
        );
        put(
            &dir,
            "idle-end.json",
            sampled(185_000.0, 60, 100, 1_900_000_000),
        );
        std::fs::write(dir.join("apiserver-idle-start.txt"), snapshots.0).unwrap();
        std::fs::write(dir.join("apiserver-idle-end.txt"), snapshots.1).unwrap();
        dir
    }

    const BACKGROUND_START: &str = r#"apiserver_request_total{code="200",group="",resource="pods",scope="cluster",verb="LIST"} 10
apiserver_request_total{code="200",group="",resource="nodes",scope="cluster",verb="LIST"} 4
apiserver_response_sizes_sum{group="",resource="pods",scope="cluster",verb="LIST"} 1000000
apiserver_watch_list_duration_seconds_count{group="",resource="pods",scope="cluster"} 5
"#;

    const BACKGROUND_END: &str = r#"apiserver_request_total{code="200",group="",resource="pods",scope="cluster",verb="LIST"} 133
apiserver_request_total{code="200",group="",resource="pods",scope="namespace",verb="LIST"} 3
apiserver_request_total{code="200",group="metrics.k8s.io",resource="pods",scope="namespace",verb="LIST"} 50
apiserver_request_total{code="200",group="",resource="pods",scope="cluster",verb="GET"} 9
apiserver_request_total{code="200",group="",resource="nodes",scope="cluster",verb="LIST"} 60
apiserver_response_sizes_sum{group="",resource="pods",scope="cluster",verb="LIST"} 11000000
apiserver_response_sizes_sum{group="",resource="pods",scope="namespace",verb="LIST"} 500000
apiserver_watch_list_duration_seconds_count{group="",resource="pods",scope="cluster"} 5
"#;

    #[test]
    fn the_background_case_counts_every_pod_list_in_any_scope_over_the_hidden_window_per_minute() {
        let run = tempfile::tempdir().unwrap();
        background_case(run.path(), (BACKGROUND_START, BACKGROUND_END));
        let case = read_case(run.path(), "background");
        let labels: Vec<&str> = case.rows.iter().map(|row| row.metric).collect();
        assert_eq!(labels, background::LABELS);
        assert_eq!(cell(&case, "Background space's home painted"), "2100 ms");
        assert_eq!(
            cell(&case, "Pod lists over the hidden window, whoever asked"),
            "126 paged LIST requests in 180 s, 42.0 a minute, 10.5 MB after compression; 0 streaming; counted for every client of the API server, whose metrics do not say who asked"
        );
        assert_eq!(
            cell(&case, "Core CPU over the hidden window"),
            "0.50 % over 180 s"
        );
    }

    #[test]
    fn a_background_case_that_read_no_pod_list_says_zero_and_one_request_is_not_plural() {
        let run = tempfile::tempdir().unwrap();
        background_case(run.path(), (BACKGROUND_START, BACKGROUND_START));
        let case = read_case(run.path(), "background");
        assert_eq!(
            cell(&case, "Pod lists over the hidden window, whoever asked"),
            "0 paged LIST requests in 180 s, 0.0 a minute, 0.0 MB after compression; 0 streaming; counted for every client of the API server, whose metrics do not say who asked"
        );
        let one = BACKGROUND_START.replace(
            "scope=\"cluster\",verb=\"LIST\"} 10",
            "scope=\"cluster\",verb=\"LIST\"} 11",
        );
        background_case(run.path(), (BACKGROUND_START, &one));
        let case = read_case(run.path(), "background");
        assert!(
            cell(&case, "Pod lists over the hidden window, whoever asked")
                .starts_with("1 paged LIST request in 180 s, 0.3 a minute"),
            "{}",
            cell(&case, "Pod lists over the hidden window, whoever asked")
        );
    }

    #[test]
    fn a_background_case_without_its_snapshots_or_over_a_restart_says_so() {
        let run = tempfile::tempdir().unwrap();
        let dir = background_case(
            run.path(),
            (
                &format!("{BACKGROUND_START}process_start_time_seconds 1.7e9\n"),
                &format!("{BACKGROUND_END}process_start_time_seconds 1.8e9\n"),
            ),
        );
        let case = read_case(run.path(), "background");
        assert!(
            cell(&case, "Pod lists over the hidden window, whoever asked")
                .starts_with("not comparable: the API server restarted"),
        );
        assert_eq!(
            cell(&case, "Core CPU over the hidden window"),
            "0.50 % over 180 s"
        );
        std::fs::remove_file(dir.join("apiserver-idle-start.txt")).unwrap();
        let case = read_case(run.path(), "background");
        assert!(
            case.rows[0]
                .value
                .starts_with("not measured: apiserver-idle-start.txt: "),
            "{}",
            case.rows[0].value
        );
    }

    fn palette_case(run: &Path, snapshots: (&str, &str)) -> std::path::PathBuf {
        let dir = run.join("cases").join("palette");
        std::fs::create_dir_all(&dir).unwrap();
        put(
            &dir,
            "case.json",
            serde_json::json!({
                "cold": { "firstRowsMs": 412.0, "rows": 50 },
                "warm": { "firstRowsMs": 38.0, "rows": 1 },
            }),
        );
        std::fs::write(dir.join("apiserver-steady.txt"), snapshots.0).unwrap();
        std::fs::write(dir.join("apiserver-after.txt"), snapshots.1).unwrap();
        dir
    }

    const PALETTE_STEADY: &str = r#"apiserver_request_total{code="200",group="",resource="pods",scope="cluster",verb="LIST"} 2
apiserver_longrunning_requests{group="apps",resource="replicasets",scope="cluster",verb="WATCH"} 0
"#;

    const PALETTE_AFTER: &str = r#"apiserver_request_total{code="200",group="",resource="pods",scope="cluster",verb="LIST"} 43
apiserver_request_total{code="200",group="apps",resource="replicasets",scope="cluster",verb="LIST"} 12
apiserver_response_sizes_sum{group="",resource="pods",scope="cluster",verb="LIST"} 3460000
apiserver_response_sizes_sum{group="apps",resource="replicasets",scope="cluster",verb="LIST"} 920000
apiserver_longrunning_requests{group="apps",resource="replicasets",scope="cluster",verb="WATCH"} 1
"#;

    #[test]
    fn the_palette_case_reads_each_open_and_what_the_opens_asked_of_the_api_server() {
        let run = tempfile::tempdir().unwrap();
        palette_case(run.path(), (PALETTE_STEADY, PALETTE_AFTER));
        let case = read_case(run.path(), "palette");
        let labels: Vec<&str> = case.rows.iter().map(|row| row.metric).collect();
        assert_eq!(labels, palette::LABELS);
        assert_eq!(
            cell(&case, "⌘P cold → first rows painted"),
            "412 ms, 50 rows"
        );
        assert_eq!(cell(&case, "⌘P warm → first rows painted"), "38 ms, 1 row");
        assert_eq!(
            cell(
                &case,
                "Pods: streaming lists; paged LIST requests; WATCHes held"
            ),
            "0 streaming; 41 paged LIST requests, 3.5 MB after compression; 0 WATCHes held at cluster scope, 0 at namespace scope"
        );
        assert_eq!(
            cell(
                &case,
                "ReplicaSets: streaming lists; paged LIST requests; WATCHes held"
            ),
            "0 streaming; 12 paged LIST requests, 0.9 MB after compression; 1 WATCH held at cluster scope, 0 at namespace scope"
        );
        assert_eq!(
            cell(
                &case,
                "Deployments: streaming lists; paged LIST requests; WATCHes held"
            ),
            "0 streaming; 0 paged LIST requests, 0.0 MB after compression; 0 WATCHes held at cluster scope, 0 at namespace scope"
        );
    }

    #[test]
    fn a_palette_case_without_the_snapshot_at_steady_says_which_file_is_missing() {
        let run = tempfile::tempdir().unwrap();
        let dir = palette_case(run.path(), (PALETTE_STEADY, PALETTE_AFTER));
        std::fs::remove_file(dir.join("apiserver-steady.txt")).unwrap();
        let case = read_case(run.path(), "palette");
        assert!(
            case.rows[0]
                .value
                .starts_with("not measured: apiserver-steady.txt: "),
            "{}",
            case.rows[0].value
        );
        assert_eq!(case.rows.len(), palette::LABELS.len());
        assert!(case.rows[1..].iter().all(|row| row.value == "-"));
    }
}
