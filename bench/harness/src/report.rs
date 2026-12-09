//! The report of ARCHITECTURE 3.8's metrics at 5,000, 20,000 or 50,000 pods and of what M2's
//! sessions add at 5,000, from what the app's bench mode, the process sampler, the churn generator
//! and the gate's cost wrote into one directory, with the cases of the larger sizes beside it.

mod cases;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::churn::Summary as Churn;
use crate::process::{Launch, Process, Sample};
use crate::sessions::{self, Baseline};
use crate::stats::{Spread, percentile};

/// requestAnimationFrame jitters, so a scroll passes at 95 % of the target's frames.
const FPS_PASS_SHARE: f64 = 0.95;
const MB: f64 = 1_000_000.0;
const GPU_PROCESS: &str = "com.apple.WebKit.GPU";
/// A second whose median frame interval is this long or more was drawn at half speed or slower
/// (docs/bench.md, the window).
const HALF_SPEED_MS: f64 = 25.0;
/// A frame this long after the last means the page napped.
const NAP_MS: f64 = 100.0;

/// The pod counts a run is measured at, each with its own column of targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub enum Pods {
    K5,
    K20,
    K50,
}

impl TryFrom<u32> for Pods {
    type Error = String;

    fn try_from(pods: u32) -> Result<Self, String> {
        match pods {
            5_000 => Ok(Pods::K5),
            20_000 => Ok(Pods::K20),
            50_000 => Ok(Pods::K50),
            _ => Err(format!(
                "{pods} pods have no column of targets: 5000, 20000 or 50000"
            )),
        }
    }
}

impl From<Pods> for u32 {
    fn from(pods: Pods) -> u32 {
        match pods {
            Pods::K5 => 5_000,
            Pods::K20 => 20_000,
            Pods::K50 => 50_000,
        }
    }
}

/// What a column judges against; a metric with no target yet is shown and never fails.
struct Targets {
    first_paint_ms: Option<f64>,
    change_p95_ms: Option<f64>,
    scroll_fps: Option<f64>,
    sort_p95_ms: Option<f64>,
    core_footprint_mb: Option<f64>,
    webview_mb: Option<f64>,
    idle_cpu_percent: Option<f64>,
}

impl Targets {
    const NONE: Targets = Targets {
        first_paint_ms: None,
        change_p95_ms: None,
        scroll_fps: None,
        sort_p95_ms: None,
        core_footprint_mb: None,
        webview_mb: None,
        idle_cpu_percent: None,
    };
}

impl Pods {
    fn targets(self) -> Targets {
        match self {
            Pods::K5 => Targets {
                first_paint_ms: Some(1000.0),
                change_p95_ms: Some(150.0),
                scroll_fps: Some(60.0),
                sort_p95_ms: Some(50.0),
                core_footprint_mb: Some(70.0),
                webview_mb: Some(300.0),
                idle_cpu_percent: Some(2.0),
            },
            Pods::K20 | Pods::K50 => Targets::NONE,
        }
    }
}

/// What the app's webview driver measured (`apps/desktop/bench`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Webview {
    pub rows: u32,
    pub refresh_ms: f64,
    pub first_paint_ms: f64,
    pub first_rows_at: f64,
    pub scroll: Scroll,
    pub sort: Vec<SortSample>,
    pub changes: Changes,
}

/// What a person does with the list once the window is shown again after the judged idle sample
/// (`touches.json`), which the driver writes when the keys and the filter end.
#[derive(Deserialize)]
pub struct Touches {
    pub keys: Keys,
    pub filter: Filters,
}

/// The time from a key's command to its row painted, per press, and why the presses stopped where
/// one failed.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Keys {
    pub last: Vec<f64>,
    pub first: Vec<f64>,
    pub last_error: Option<String>,
    pub first_error: Option<String>,
}

/// The time from a filter's text typed, and from it cleared, to the rows painted, per repeat, and
/// why the repeats stopped where one failed.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filters {
    pub filter_ms: Vec<f64>,
    pub clear_ms: Vec<f64>,
    pub filter_error: Option<String>,
    pub clear_error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scroll {
    pub seconds: f64,
    pub px_per_second: f64,
    pub frame_ms: Vec<f64>,
    pub blank_frames: u32,
}

#[derive(Deserialize)]
pub struct SortSample {
    pub column: String,
    pub descending: bool,
    pub ms: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Changes {
    pub seconds: f64,
    /// When the window began and ended, in Unix milliseconds.
    pub from: Option<f64>,
    pub to: Option<f64>,
    pub painted: Vec<Paint>,
    pub offscreen: u32,
    pub superseded: u32,
    pub timed_out: u32,
    pub frame_ms: Vec<f64>,
}

/// A restart count painted, in Unix milliseconds.
#[derive(Deserialize)]
pub struct Paint {
    pub pod: String,
    pub restarts: i32,
    pub at: f64,
}

/// A change of the window's focus in Unix milliseconds, from `focus.json`, whose first entry is
/// the window's focus when the driver started.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusChange {
    pub at_ms: f64,
    pub focused: bool,
}

/// A line of the churn's log: a count it set, and when it sent the patch,
/// in Unix milliseconds.
#[derive(Deserialize)]
pub struct Logged {
    pub pod: String,
    pub restarts: i32,
    pub sent: f64,
    #[serde(default)]
    pub error: Option<String>,
}

/// What the webview reported once the window was hidden.
#[derive(Deserialize)]
pub struct Hidden {
    pub visibility: String,
}

/// When `idle` hid the window (`idle.json`) and for how long, before the app showed it again or
/// quit.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Away {
    pub at_ms: f64,
    pub seconds: f64,
}

/// What `twigo-bench fixture` printed of the cluster the run measured.
#[derive(Deserialize, Serialize)]
pub struct Fixture {
    pub pods: u32,
    pub hot: u32,
    pub namespaces: u32,
    pub deployments: u32,
    pub nodes: u32,
}

/// The run, from `bench/harness.sh`.
#[derive(Deserialize, Serialize)]
pub struct Run {
    pub date: String,
    pub machine: String,
    pub os: String,
    pub commit: String,
    pub build: String,
    /// The version of the program the terminal ran, which the proxy rows depend on.
    pub kubectl: Option<String>,
    pub pods: Pods,
    pub fixture: Fixture,
    /// What the API server's `/metrics` said of its etcd storage and its own memory once the run began.
    pub apiserver_storage_size_bytes: u64,
    pub apiserver_resident_memory_bytes: u64,
}

pub struct Inputs {
    pub run: Run,
    pub launch: Launch,
    pub webview: Webview,
    /// Err says why `touches.json` is missing.
    pub touches: Result<Touches, String>,
    pub memory: Vec<Sample>,
    pub visible: (Sample, Sample),
    pub idle: (Sample, Sample),
    pub away: Away,
    pub hidden: Option<Hidden>,
    /// Absent from a run made before the bench app recorded the window's focus.
    pub focus: Option<Vec<FocusChange>>,
    pub churn: Option<Churn>,
    pub log: Vec<Logged>,
    /// Only a run of 5,000 pods opens the sessions.
    pub sessions: Option<sessions::Inputs>,
    pub cases: Vec<cases::Case>,
}

pub(crate) fn read<T: DeserializeOwned>(dir: &Path, name: &str) -> Result<T, String> {
    let text = std::fs::read_to_string(dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("{name}: {e}"))
}

pub(crate) fn read_optional<T: DeserializeOwned>(
    dir: &Path,
    name: &str,
) -> Result<Option<T>, String> {
    if dir.join(name).exists() {
        read(dir, name).map(Some)
    } else {
        Ok(None)
    }
}

/// Why a phase stopped, from the file the driver or the harness wrote for it.
#[derive(Deserialize)]
struct Failure {
    message: String,
}

pub(crate) fn text(dir: &Path, name: &str) -> Result<String, String> {
    std::fs::read_to_string(dir.join(name)).map_err(|e| format!("{name}: {e}"))
}

/// The message of `name`, a file of a failure, where it is there; an unreadable one is a reason too.
pub(crate) fn stopped(dir: &Path, name: &str) -> Option<String> {
    match read_optional::<Failure>(dir, name) {
        Ok(failure) => failure.map(|failure| failure.message),
        Err(unreadable) => Some(unreadable),
    }
}

/// `touches.json`, which the harness goes on without. Where it is missing, `touches-failure.json`
/// says why as far as the harness could tell: no file within its wait, or the app quit.
fn read_touches(dir: &Path) -> Result<Touches, String> {
    read_optional(dir, "touches.json")?.ok_or_else(|| {
        stopped(dir, "touches-failure.json").unwrap_or_else(|| "there is no touches.json".into())
    })
}

/// `memory-1.json`, `memory-2.json` and on, as many as the harness took.
fn read_memory(dir: &Path) -> Result<Vec<Sample>, String> {
    let mut samples = Vec::new();
    while let Some(sample) = read_optional(dir, &format!("memory-{}.json", samples.len() + 1))? {
        samples.push(sample);
    }
    if samples.is_empty() {
        return Err(format!("{}: no memory-1.json", dir.display()));
    }
    Ok(samples)
}

/// `churn.jsonl`, one change a line.
fn read_log(dir: &Path) -> Result<Vec<Logged>, String> {
    let path = dir.join("churn.jsonl");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    text.lines()
        .map(|line| serde_json::from_str(line).map_err(|e| format!("{}: {e}", path.display())))
        .collect()
}

impl Inputs {
    pub fn read(dir: &Path) -> Result<Self, String> {
        let run: Run = read(dir, "run.json")?;
        let sessions = (run.pods == Pods::K5).then(|| sessions::Inputs::read(dir));
        Ok(Inputs {
            run,
            launch: read(dir, "launch.json")?,
            webview: read(dir, "webview.json")?,
            touches: read_touches(dir),
            memory: read_memory(dir)?,
            visible: (
                read(dir, "visible-start.json")?,
                read(dir, "visible-end.json")?,
            ),
            idle: (read(dir, "idle-start.json")?, read(dir, "idle-end.json")?),
            away: read(dir, "idle.json")?,
            hidden: read_optional(dir, "hidden.json")?,
            focus: read_optional(dir, "focus.json")?,
            churn: read_optional(dir, "churn.json")?,
            log: read_log(dir)?,
            sessions,
            cases: cases::read_all(dir),
        })
    }
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Pass,
    Fail,
    /// Shown beside a metric, never judged.
    Shown,
}

impl Status {
    fn judged(pass: bool) -> Self {
        if pass { Status::Pass } else { Status::Fail }
    }

    fn label(&self) -> &'static str {
        match self {
            Status::Pass => "pass",
            Status::Fail => "FAIL",
            Status::Shown => "shown, not judged",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Row {
    pub metric: String,
    pub value: Option<String>,
    pub target: String,
    pub status: Status,
    pub measured: String,
}

#[derive(Serialize)]
pub struct Report {
    pub run: Run,
    pub rows: Vec<Row>,
    pub churn: Option<Churn>,
    pub cases: Vec<cases::CaseReport>,
}

impl Report {
    pub fn failed(&self) -> Vec<&str> {
        self.rows
            .iter()
            .filter(|row| row.status == Status::Fail)
            .map(|row| row.metric.as_str())
            .collect()
    }
}

/// CPU time of the app and its WebKit processes between two samples, as a share of one core.
/// A process that started in between counts whole; one that ended in between is lost.
pub fn cpu_percent(start: &Sample, end: &Sample) -> f64 {
    let before: HashMap<i32, u64> = std::iter::once(&start.app)
        .chain(&start.webkit)
        .map(|p| (p.pid, p.cpu_ns))
        .collect();
    let used: u64 = std::iter::once(&end.app)
        .chain(&end.webkit)
        .map(|p| {
            p.cpu_ns
                .saturating_sub(before.get(&p.pid).copied().unwrap_or(0))
        })
        .sum();
    used as f64 / ((end.at_ms - start.at_ms) * 1e6) * 100.0
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / MB
}

fn is_gpu(process: &Process) -> bool {
    process.name == GPU_PROCESS
}

pub(crate) fn median_mb(samples: &[Sample], bytes: impl Fn(&Sample) -> u64) -> f64 {
    let values: Vec<f64> = samples.iter().map(|s| mb(bytes(s))).collect();
    percentile(&values, 50.0).unwrap_or(0.0)
}

pub(crate) fn budgeted(sample: &Sample, bytes: fn(&Process) -> u64) -> u64 {
    sample.webkit.iter().filter(|p| !is_gpu(p)).map(bytes).sum()
}

pub fn fps(frame_ms: &[f64]) -> f64 {
    1000.0 * frame_ms.len() as f64 / frame_ms.iter().sum::<f64>()
}

/// Each painted count's latency from the patch that set it, joined by pod
/// and count, and how many paints the log lacks.
pub fn change_latencies(painted: &[Paint], log: &[Logged]) -> (Vec<f64>, usize) {
    let sent: HashMap<(&str, i32), f64> = log
        .iter()
        .filter(|line| line.error.is_none())
        .map(|line| ((line.pod.as_str(), line.restarts), line.sent))
        .collect();
    let mut latencies = Vec::new();
    let mut unjoined = 0;
    for paint in painted {
        match sent.get(&(paint.pod.as_str(), paint.restarts)) {
            Some(sent) => latencies.push(paint.at - sent),
            None => unjoined += 1,
        }
    }
    (latencies, unjoined)
}

fn spread_text(spread: &Spread) -> String {
    format!(
        "p50 {:.1} ms, max {:.1} ms, n = {}",
        spread.p50, spread.max, spread.n
    )
}

/// How the page drew the frames of the change window.
#[derive(Debug, PartialEq)]
pub struct Regime {
    pub seconds: usize,
    pub half_speed: usize,
    pub longest_ms: f64,
}

impl Regime {
    /// Half-speed drawing, or a nap: the window's latencies are then no measure of the app unless
    /// the app drew slowly itself.
    pub fn is_slow(&self) -> bool {
        self.half_speed > 0 || self.longest_ms >= NAP_MS
    }
}

/// What the window's focus did over the change window.
#[derive(Debug, PartialEq)]
pub enum Focus {
    Unrecorded,
    /// The window never had the focus, so none was lost.
    Never,
    Kept,
    /// The window was without the focus for this many milliseconds of it, having had it before.
    Lost(f64),
}

impl Focus {
    /// From the changes of the window's focus and the span of the change window, whose changes
    /// before it say the state at its start.
    pub fn over(changes: Option<&[FocusChange]>, span: Option<(f64, f64)>) -> Focus {
        let (Some(changes), Some((from, to))) = (changes, span) else {
            return Focus::Unrecorded;
        };
        let Some(first) = changes.first() else {
            return Focus::Unrecorded;
        };
        let mut focused = changes
            .iter()
            .take_while(|change| change.at_ms <= from)
            .last()
            .unwrap_or(first)
            .focused;
        let mut at = from;
        let mut without = 0.0;
        for change in changes.iter().filter(|c| c.at_ms > from && c.at_ms < to) {
            if !focused {
                without += change.at_ms - at;
            }
            at = change.at_ms;
            focused = change.focused;
        }
        if !focused {
            without += to - at;
        }
        if without == 0.0 {
            Focus::Kept
        } else if changes.iter().any(|c| c.focused && c.at_ms <= to) {
            Focus::Lost(without)
        } else {
            Focus::Never
        }
    }
}

/// Seconds of the window by the sum of the frame intervals before them, with the median of each,
/// and the longest interval. None without a frame.
pub fn regime(frame_ms: &[f64]) -> Option<Regime> {
    let mut seconds: Vec<Vec<f64>> = Vec::new();
    let mut elapsed = 0.0;
    for &ms in frame_ms {
        let second = (elapsed / 1000.0) as usize;
        if seconds.len() <= second {
            seconds.resize_with(second + 1, Vec::new);
        }
        seconds[second].push(ms);
        elapsed += ms;
    }
    let longest_ms = frame_ms.iter().copied().max_by(f64::total_cmp)?;
    Some(Regime {
        seconds: seconds.len(),
        half_speed: seconds
            .iter()
            .filter(|second| percentile(second, 50.0).is_none_or(|ms| ms >= HALF_SPEED_MS))
            .count(),
        longest_ms,
    })
}

fn total_footprint(sample: &Sample) -> u64 {
    sample.app.footprint + sample.webkit.iter().map(|p| p.footprint).sum::<u64>()
}

fn verdict(target: Option<f64>, passes: impl FnOnce(f64) -> bool) -> Status {
    target.map_or(Status::Shown, |target| Status::judged(passes(target)))
}

fn below(target: Option<f64>, unit: &str) -> String {
    target.map_or("no target yet".into(), |target| {
        format!("< {target:.0} {unit}")
    })
}

fn shown(metric: &str, value: String, measured: String) -> Row {
    Row {
        metric: metric.into(),
        value: Some(value),
        target: "-".into(),
        status: Status::Shown,
        measured,
    }
}

pub fn build(inputs: Inputs) -> Report {
    let targets = inputs.run.pods.targets();
    judge(inputs, &targets)
}

fn judge(inputs: Inputs, targets: &Targets) -> Report {
    let Inputs {
        run,
        launch,
        webview,
        touches,
        memory,
        visible,
        idle,
        away,
        hidden,
        focus,
        churn,
        log,
        sessions,
        cases,
    } = inputs;
    let mut rows = Vec::new();

    rows.push(Row {
        metric: "First paint after the space connects".into(),
        value: Some(format!("{:.0} ms", webview.first_paint_ms)),
        target: below(targets.first_paint_ms.map(|ms| ms / 1000.0), "s"),
        status: verdict(targets.first_paint_ms, |target| {
            webview.first_paint_ms < target
        }),
        measured: format!(
            "the pod list opened in the bench's space → its first rows painted: what remains of the space's discovery, which starts as the space opens, and the list of {} pods",
            webview.rows
        ),
    });
    rows.push(shown(
        "Launch → first rows",
        format!("{:.0} ms", webview.first_rows_at - launch.spawned_at_ms),
        "`twigo-bench launch` about to start the app → the pod list's first rows painted, from launch.json and the driver's Unix ms: the app's start, its window, the space's discovery and the list (docs/bench.md)".into(),
    ));

    let (latencies, unjoined) = change_latencies(&webview.changes.painted, &log);
    let changes = Spread::of(&latencies);
    rows.push(Row {
        metric: "Change → painted cell, p95".into(),
        value: changes.as_ref().map(|s| format!("{:.1} ms", s.p95)),
        target: below(targets.change_p95_ms, "ms"),
        status: verdict(targets.change_p95_ms, |target| {
            changes.as_ref().is_some_and(|s| s.p95 < target)
        }),
        measured: format!(
            "the churn's patch sent → the new Restarts count painted, for rows on screen over {:.0} s, joined by pod and count through Unix ms; {}; {unjoined} paints not in the churn's log; {} offscreen, {} superseded, {} timed out",
            webview.changes.seconds,
            changes.as_ref().map_or("no samples".into(), spread_text),
            webview.changes.offscreen,
            webview.changes.superseded,
            webview.changes.timed_out,
        ),
    });
    let focus = Focus::over(
        focus.as_deref(),
        webview.changes.from.zip(webview.changes.to),
    );
    rows.push(match regime(&webview.changes.frame_ms) {
        Some(regime) => {
            let without = match focus {
                Focus::Lost(ms) => format!(", without the focus {:.1} s", ms / 1000.0),
                Focus::Kept => ", without the focus 0.0 s".into(),
                Focus::Never | Focus::Unrecorded => String::new(),
            };
            let held = match focus {
                Focus::Unrecorded => "the window's focus was not recorded".into(),
                Focus::Never => "the window never had the focus".into(),
                Focus::Kept => "the window kept the focus".into(),
                Focus::Lost(ms) => {
                    format!("the window lost the focus for {:.1} s of it", ms / 1000.0)
                }
            };
            let drew = match (regime.is_slow(), focus) {
                (false, _) => "the page drew at full speed",
                (true, Focus::Lost(_)) => {
                    "the page did not draw as it does at rest: re-run, and do not count this run"
                }
                (true, Focus::Kept) => {
                    "the page drew slowly with the focus kept: the app's own slow frames"
                }
                (true, Focus::Never | Focus::Unrecorded) => {
                    "the page did not draw as it does at rest, and the record cannot tell WebKit's nap from the app's own slow frames"
                }
            };
            shown(
                "  Frames of the change window",
                format!(
                    "{} of {} s at half speed, longest {:.0} ms{without}",
                    regime.half_speed, regime.seconds, regime.longest_ms
                ),
                format!(
                    "requestAnimationFrame intervals over the window of the row above; a second whose median interval is {HALF_SPEED_MS:.0} ms or more is half-speed drawing, and a gap of {NAP_MS:.0} ms or more is a nap (docs/bench.md); {held}; {drew}"
                ),
            )
        }
        None => shown(
            "  Frames of the change window",
            "-".into(),
            "no frame was drawn in the window".into(),
        ),
    });

    let scroll_fps = fps(&webview.scroll.frame_ms);
    let frame_p95 = percentile(&webview.scroll.frame_ms, 95.0).unwrap_or(f64::NAN);
    rows.push(Row {
        metric: "Scroll and sort: scroll".into(),
        value: Some(format!("{scroll_fps:.1} fps")),
        target: targets
            .scroll_fps
            .map_or("no target yet".into(), |target| format!("{target:.0} fps")),
        status: verdict(targets.scroll_fps, |target| {
            scroll_fps >= target * FPS_PASS_SHARE
        }),
        measured: format!(
            "requestAnimationFrame over {:.0} s of programmatic scroll at {:.0} px/s; frame p95 {frame_p95:.1} ms, display frame {:.1} ms; rows awaiting data in {} of {} frames",
            webview.scroll.seconds,
            webview.scroll.px_per_second,
            webview.refresh_ms,
            webview.scroll.blank_frames,
            webview.scroll.frame_ms.len(),
        ),
    });

    let sorts: Vec<f64> = webview.sort.iter().map(|s| s.ms).collect();
    let sort = Spread::of(&sorts);
    let columns: Vec<String> = webview
        .sort
        .iter()
        .map(|s| format!("{}{}", s.column, if s.descending { "↓" } else { "↑" }))
        .collect();
    rows.push(Row {
        metric: "Scroll and sort: sort".into(),
        value: sort.as_ref().map(|s| format!("p95 {:.1} ms", s.p95)),
        target: below(targets.sort_p95_ms, "ms"),
        status: verdict(targets.sort_p95_ms, |target| {
            sort.as_ref().is_some_and(|s| s.p95 < target)
        }),
        measured: format!(
            "header click → resorted rows painted, {}; {}",
            columns.join(" "),
            sort.as_ref().map_or("no samples".into(), spread_text),
        ),
    });

    let spread_row = |metric: &str, what: &str, samples: &[f64], error: &Option<String>| {
        let spread = Spread::of(samples);
        let taken = spread.as_ref().map_or("no samples".into(), spread_text);
        match error {
            Some(error) => Row {
                metric: metric.into(),
                value: Some("failed".into()),
                target: "-".into(),
                status: Status::Shown,
                measured: format!("{what}; failed: {error}; before it, {taken}"),
            },
            None => Row {
                metric: metric.into(),
                value: spread.map(|s| format!("p50 {:.1} ms", s.p50)),
                target: "-".into(),
                status: Status::Shown,
                measured: format!("{what}; {taken}"),
            },
        }
    };
    let touched = |metric: &str, what: &str, pick: fn(&Touches) -> (&[f64], &Option<String>)| {
        match &touches {
            Ok(touches) => {
                let (samples, error) = pick(touches);
                spread_row(metric, what, samples, error)
            }
            Err(why) => Row {
                metric: metric.into(),
                value: None,
                target: "-".into(),
                status: Status::Shown,
                measured: format!("not measured: {why}"),
            },
        }
    };
    rows.push(touched(
        "Key → painted: End",
        "`list.focusLast`, run as a command with the pod list focused → the last row, with the cursor, painted; pressed from the first row",
        |t| (&t.keys.last, &t.keys.last_error),
    ));
    rows.push(touched(
        "Key → painted: Home",
        "`list.focusFirst`, run as a command with the pod list focused → the first row, with the cursor, painted; pressed from the last row",
        |t| (&t.keys.first, &t.keys.first_error),
    ));
    rows.push(touched(
        "Filter → painted",
        "`list.find`'s field given a text of one namespace → the rows of the view that answers painted, after the change window",
        |t| (&t.filter.filter_ms, &t.filter.filter_error),
    ));
    rows.push(touched(
        "Filter cleared → painted",
        "the same field emptied → the whole list's rows painted",
        |t| (&t.filter.clear_ms, &t.filter.clear_error),
    ));

    let first = &memory[0];
    let core = median_mb(&memory, |s| s.app.footprint);
    rows.push(Row {
        metric: "Core footprint with the pod list open".into(),
        value: Some(format!("{core:.0} MB")),
        target: below(targets.core_footprint_mb, "MB"),
        status: verdict(targets.core_footprint_mb, |target| core < target),
        measured: format!(
            "physical footprint of {} (pid {}) under churn with the list open, its row store, query view and batcher included, the median of {} samples",
            first.app.name,
            first.app.pid,
            memory.len()
        ),
    });
    let core_rss = median_mb(&memory, |s| s.app.rss);
    rows.push(shown(
        "  Resident size",
        format!("{core_rss:.0} MB"),
        format!(
            "the same process's resident size, the median of {} samples; it adds clean pages of the binary, the frameworks and mapped files, which macOS takes back when it wants, so it swings between runs (docs/bench.md)",
            memory.len()
        ),
    ));

    let webkit_rss = median_mb(&memory, |s| budgeted(s, |p| p.rss));
    let webkit_footprint = median_mb(&memory, |s| budgeted(s, |p| p.footprint));
    let per_process = |bytes: fn(&Process) -> u64| -> Vec<String> {
        first
            .webkit
            .iter()
            .filter(|p| !is_gpu(p))
            .map(|p| {
                let value = median_mb(&memory, |s| {
                    s.webkit
                        .iter()
                        .filter(|q| q.name == p.name)
                        .map(bytes)
                        .sum()
                });
                format!(
                    "{} {value:.0} MB",
                    p.name.trim_start_matches(crate::process::WEBKIT_PREFIX),
                )
            })
            .collect()
    };
    rows.push(Row {
        metric: "Webview memory with the pod list open".into(),
        value: Some(format!("{webkit_rss:.0} MB")),
        target: below(targets.webview_mb, "MB"),
        status: verdict(targets.webview_mb, |target| webkit_rss < target),
        measured: format!(
            "resident size of the WebKit processes the app is responsible for but the GPU process ({}), under churn, the median of {} samples; {} other WebKit processes left out",
            per_process(|p| p.rss).join(", "),
            memory.len(),
            first.other_webkit.len(),
        ),
    });
    rows.push(shown(
        "  Physical footprint",
        format!("{webkit_footprint:.0} MB"),
        format!(
            "the same processes' physical footprint ({}), the median of {} samples; it leaves out pages WebKit reused and counts graphics that resident size does not, so it swings between runs (docs/bench.md)",
            per_process(|p| p.footprint).join(", "),
            memory.len(),
        ),
    ));

    let gpu = median_mb(&memory, |s| {
        s.webkit
            .iter()
            .filter(|p| is_gpu(p))
            .map(|p| p.footprint)
            .sum()
    });
    rows.push(shown(
        "  GPU process",
        format!("{gpu:.0} MB"),
        format!(
            "physical footprint of the app's WebKit GPU process, the median of {} samples; any page that repaints holds about 260 MB there, WebKit's pool of IOSurfaces, so it stays out of the budget (docs/bench.md)",
            memory.len()
        ),
    ));
    rows.push(shown(
        "Total memory with the pod list open",
        format!("{:.0} MB", median_mb(&memory, total_footprint)),
        format!(
            "physical footprint of the app plus every WebKit process it is responsible for, the GPU process included, the median of {} samples; nothing judges it (docs/bench.md)",
            memory.len()
        ),
    ));

    let (start, end) = &visible;
    let cpu = cpu_percent(start, end);
    rows.push(shown(
        "Visible CPU, 100 changes/s, window on screen",
        format!("{cpu:.2} %"),
        format!(
            "CPU time of the app and its {} WebKit processes over {:.0} s, as a share of one core; sorted by Restarts descending, the rows the churn changes on screen, while the driver sleeps; it swings between runs, so nothing judges it (docs/bench.md)",
            end.webkit.len(),
            (end.at_ms - start.at_ms) / 1000.0,
        ),
    ));

    let (start, end) = &idle;
    let cpu = cpu_percent(start, end);
    let margin_s = (away.at_ms + away.seconds * 1000.0 - end.at_ms) / 1000.0;
    rows.push(Row {
        metric: "Idle CPU, 100 changes/s, window hidden".into(),
        value: Some(format!("{cpu:.2} %")),
        target: below(targets.idle_cpu_percent, "%"),
        status: verdict(targets.idle_cpu_percent, |target| {
            cpu < target && margin_s > 0.0
        }),
        measured: format!(
            "CPU time of the app and its {} WebKit processes over {:.0} s, as a share of one core; document {}; hidden, the webview acknowledges no batch, so Rust coalesces the churn and sends nothing; {}",
            end.webkit.len(),
            (end.at_ms - start.at_ms) / 1000.0,
            hidden.map_or("visibility not reported".into(), |h| h.visibility),
            if margin_s > 0.0 {
                format!("the sample ended {margin_s:.1} s before the window was shown again")
            } else {
                format!(
                    "void, since the window was shown again {:.1} s before the sample ended",
                    -margin_s
                )
            },
        ),
    });

    if let Some(sessions) = &sessions {
        let baseline = Baseline {
            core_mb: core,
            webview_mb: webkit_rss,
        };
        rows.extend(sessions::rows(sessions, &baseline));
    }

    Report {
        run,
        rows,
        churn,
        cases: cases.iter().map(cases::report).collect(),
    }
}

fn thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

pub fn table(report: &Report) -> String {
    let mut out = String::new();
    let run = &report.run;
    let _ = write!(
        out,
        "{}, {}, {}, {} build, {}",
        run.date, run.machine, run.os, run.build, run.commit
    );
    if let Some(kubectl) = &run.kubectl {
        let _ = write!(out, ", kubectl {kubectl}");
    }
    let _ = writeln!(out);
    let fixture = &run.fixture;
    let _ = writeln!(
        out,
        "{} pods, {} namespaces, {} churned; {} deployments on {} nodes; the API server holds {:.2} GB resident and {:.0} MB in etcd",
        thousands(run.pods.into()),
        thousands(fixture.namespaces),
        thousands(fixture.hot),
        thousands(fixture.deployments),
        fixture.nodes,
        run.apiserver_resident_memory_bytes as f64 / 1e9,
        run.apiserver_storage_size_bytes as f64 / MB,
    );
    if let Some(churn) = &report.churn {
        let _ = writeln!(
            out,
            "Churn on kwok: {:.1} changes/s over {} pods for {:.0} s, {} errors{}",
            churn.changes_per_second,
            churn.pods,
            churn.seconds,
            churn.errors,
            churn
                .latency_ms
                .as_ref()
                .map_or(String::new(), |s| format!(", patch p95 {:.1} ms", s.p95)),
        );
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "| Metric | Value | Target | Status | What it measured |"
    );
    let _ = writeln!(out, "| --- | --- | --- | --- | --- |");
    for row in &report.rows {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} |",
            row.metric,
            row.value.as_deref().unwrap_or("-"),
            row.target,
            row.status.label(),
            row.measured
        );
    }
    if !report.cases.is_empty() {
        let _ = writeln!(out);
        out.push_str(&cases::table(&report.cases));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::Process;

    fn process(pid: i32, name: &str, rss: u64, footprint: u64, cpu_ns: u64) -> Process {
        Process {
            pid,
            responsible: 700,
            name: name.to_owned(),
            rss,
            footprint,
            cpu_ns,
        }
    }

    fn sample(at_ms: f64, app_cpu: u64, webkit: Vec<Process>) -> Sample {
        Sample {
            at_ms,
            app: process(700, "twigo", 90 * 1_000_000, 50 * 1_000_000, app_cpu),
            webkit,
            other_webkit: vec![process(501, "com.apple.WebKit.Networking", 1, 1, 1)],
        }
    }

    fn inputs(sort_ms: f64, frame_ms: f64, idle_ns: u64) -> Inputs {
        let webkit = |cpu| {
            vec![
                process(
                    701,
                    "com.apple.WebKit.WebContent",
                    200_000_000,
                    150_000_000,
                    cpu,
                ),
                process(
                    702,
                    "com.apple.WebKit.Networking",
                    20_000_000,
                    10_000_000,
                    cpu,
                ),
                process(703, "com.apple.WebKit.GPU", 30_000_000, 500_000_000, cpu),
            ]
        };
        let logged = |pod: &str, restarts, sent| Logged {
            pod: pod.into(),
            restarts,
            sent,
            error: None,
        };
        let paint = |pod: &str, restarts, at| Paint {
            pod: pod.into(),
            restarts,
            at,
        };
        Inputs {
            run: Run {
                date: "2026-11-01".into(),
                machine: "Apple M4 Max".into(),
                os: "macOS 27.0".into(),
                commit: "abc".into(),
                build: "release".into(),
                kubectl: Some("v1.34.1".into()),
                pods: Pods::K5,
                fixture: Fixture {
                    pods: 5000,
                    hot: 5000,
                    namespaces: 400,
                    deployments: 8,
                    nodes: 10,
                },
                apiserver_storage_size_bytes: 600_000_000,
                apiserver_resident_memory_bytes: 3_400_000_000,
            },
            launch: Launch {
                spawned_at_ms: 3_500.0,
            },
            webview: Webview {
                rows: 5000,
                refresh_ms: 16.7,
                first_paint_ms: 400.0,
                first_rows_at: 5_000.0,
                scroll: Scroll {
                    seconds: 5.0,
                    px_per_second: 4000.0,
                    frame_ms: vec![frame_ms; 300],
                    blank_frames: 0,
                },
                sort: vec![SortSample {
                    column: "Name".into(),
                    descending: false,
                    ms: sort_ms,
                }],
                changes: Changes {
                    seconds: 60.0,
                    from: Some(100_000.0),
                    to: Some(160_000.0),
                    painted: vec![
                        paint("bench-a", 1, 1_000.0),
                        paint("bench-a", 2, 1_100.0),
                        paint("bench-b", 1, 2_000.0),
                        paint("bench-c", 1, 3_000.0),
                    ],
                    offscreen: 0,
                    superseded: 0,
                    timed_out: 0,
                    frame_ms: vec![16.7; 3600],
                },
            },
            touches: Ok(Touches {
                keys: Keys {
                    last: vec![30.0, 10.0, 20.0],
                    first: vec![5.0],
                    last_error: None,
                    first_error: None,
                },
                filter: Filters {
                    filter_ms: vec![40.0, 60.0, 50.0],
                    clear_ms: vec![70.0],
                    filter_error: None,
                    clear_error: None,
                },
            }),
            memory: vec![sample(0.0, 0, webkit(0))],
            visible: (sample(0.0, 0, webkit(0)), sample(10_000.0, 0, webkit(0))),
            idle: (
                sample(0.0, 1_000, webkit(1_000)),
                sample(10_000.0, 1_000 + idle_ns, webkit(1_000)),
            ),
            away: Away {
                at_ms: -5_000.0,
                seconds: 45.0,
            },
            hidden: Some(Hidden {
                visibility: "hidden".into(),
            }),
            focus: None,
            churn: None,
            sessions: Some(sessions::fixture::inputs(300, 200)),
            cases: Vec::new(),
            log: vec![
                logged("bench-a", 1, 980.0),
                logged("bench-a", 2, 1_040.0),
                logged("bench-b", 1, 1_990.0),
                Logged {
                    error: Some("timed out".into()),
                    ..logged("bench-c", 1, 0.0)
                },
            ],
        }
    }

    const JUDGED: [&str; 7] = [
        "First paint after the space connects",
        "Change → painted cell, p95",
        "Scroll and sort: scroll",
        "Scroll and sort: sort",
        "Core footprint with the pod list open",
        "Webview memory with the pod list open",
        "Idle CPU, 100 changes/s, window hidden",
    ];

    fn row<'a>(report: &'a Report, metric: &str) -> &'a Row {
        report
            .rows
            .iter()
            .find(|row| row.metric.trim() == metric)
            .unwrap_or_else(|| panic!("no row {metric:?}"))
    }

    fn value<'a>(report: &'a Report, metric: &str) -> Option<&'a str> {
        row(report, metric).value.as_deref()
    }

    #[test]
    fn the_seven_metrics_are_judged_and_every_other_row_is_shown() {
        let report = build(inputs(20.0, 16.7, 1_000_000));
        for metric in JUDGED {
            assert_eq!(row(&report, metric).status, Status::Pass, "{metric}");
        }
        for row in &report.rows {
            if !JUDGED.contains(&row.metric.as_str()) {
                assert_eq!(row.status, Status::Shown, "{}", row.metric);
            }
        }
        assert_eq!(
            value(&report, "First paint after the space connects"),
            Some("400 ms")
        );
        assert_eq!(
            value(&report, "Core footprint with the pod list open"),
            Some("50 MB")
        );
        assert_eq!(value(&report, "Resident size"), Some("90 MB"));
        assert_eq!(
            value(&report, "Webview memory with the pod list open"),
            Some("220 MB")
        );
        assert_eq!(value(&report, "Physical footprint"), Some("160 MB"));
        assert_eq!(value(&report, "GPU process"), Some("500 MB"));
        assert_eq!(
            value(&report, "Idle CPU, 100 changes/s, window hidden"),
            Some("0.01 %")
        );
    }

    #[test]
    fn the_time_from_launch_to_the_first_rows_is_the_drivers_first_rows_less_the_spawn() {
        let report = build(inputs(20.0, 16.7, 0));
        assert_eq!(value(&report, "Launch → first rows"), Some("1500 ms"));
    }

    #[test]
    fn keys_and_filters_are_shown_by_their_median_and_their_slowest() {
        let report = build(inputs(20.0, 16.7, 0));
        assert_eq!(value(&report, "Key → painted: End"), Some("p50 20.0 ms"));
        assert!(
            row(&report, "Key → painted: End")
                .measured
                .contains("max 30.0 ms, n = 3"),
            "{}",
            row(&report, "Key → painted: End").measured
        );
        assert_eq!(value(&report, "Key → painted: Home"), Some("p50 5.0 ms"));
        assert_eq!(value(&report, "Filter → painted"), Some("p50 50.0 ms"));
        assert_eq!(
            value(&report, "Filter cleared → painted"),
            Some("p50 70.0 ms")
        );
    }

    #[test]
    fn a_key_or_a_filter_that_failed_is_told_in_its_row_and_no_other_row_changes() {
        let mut all = inputs(20.0, 16.7, 0);
        let touches = all.touches.as_mut().unwrap();
        touches.keys.last.clear();
        touches.keys.last_error = Some("list.focusLast is not enabled".into());
        touches.filter.clear_error = Some("no rows filtered by \"\"".into());
        let report = build(all);
        assert!(report.failed().is_empty());
        let end = row(&report, "Key → painted: End");
        assert_eq!(end.value.as_deref(), Some("failed"));
        assert!(
            end.measured
                .ends_with("failed: list.focusLast is not enabled; before it, no samples"),
            "{}",
            end.measured
        );
        let cleared = row(&report, "Filter cleared → painted");
        assert_eq!(cleared.value.as_deref(), Some("failed"));
        assert!(
            cleared.measured.contains("before it, p50 70.0 ms"),
            "{}",
            cleared.measured
        );
        assert_eq!(value(&report, "Key → painted: Home"), Some("p50 5.0 ms"));
        assert_eq!(value(&report, "Filter → painted"), Some("p50 50.0 ms"));
    }

    #[test]
    fn total_memory_is_the_apps_footprint_and_every_webkit_process_it_is_responsible_for() {
        let mut all = inputs(20.0, 16.7, 0);
        all.memory[0].other_webkit = vec![process(
            501,
            "com.apple.WebKit.WebContent",
            1,
            900_000_000,
            1,
        )];
        let report = build(all);
        assert_eq!(
            value(&report, "Total memory with the pod list open"),
            Some("710 MB"),
            "the app's 50 MB, and 150 MB, 10 MB and the GPU process's 500 MB of its WebKit processes"
        );
    }

    #[test]
    fn paints_join_the_churn_log_by_pod_and_count() {
        let inputs = inputs(20.0, 16.7, 0);
        let (latencies, unjoined) = change_latencies(&inputs.webview.changes.painted, &inputs.log);
        assert_eq!(latencies, [20.0, 60.0, 10.0]);
        assert_eq!(unjoined, 1, "a patch that failed sets no count");
        let report = build(inputs);
        let measured = &row(&report, "Change → painted cell, p95").measured;
        assert!(
            measured.contains("1 paints not in the churn's log"),
            "{measured}"
        );
    }

    fn slow() -> Inputs {
        let mut slow = inputs(80.0, 20.0, 300_000_000);
        slow.webview.first_paint_ms = 1_500.0;
        slow.log[0].sent = 0.0;
        slow.log[1].sent = 0.0;
        slow.log[2].sent = 0.0;
        slow
    }

    #[test]
    fn slow_paints_sorts_dropped_frames_and_a_busy_idle_fail() {
        assert_eq!(
            build(slow()).failed(),
            [
                "First paint after the space connects",
                "Change → painted cell, p95",
                "Scroll and sort: scroll",
                "Scroll and sort: sort",
                "Idle CPU, 100 changes/s, window hidden"
            ]
        );
    }

    #[test]
    fn a_run_is_judged_by_the_column_of_its_pod_count() {
        for pods in [Pods::K20, Pods::K50] {
            let mut run = slow();
            run.run.pods = pods;
            let report = build(run);
            assert!(report.failed().is_empty(), "{pods:?}");
            for metric in JUDGED {
                let row = row(&report, metric);
                assert_eq!(row.target, "no target yet", "{pods:?} {metric}");
                assert_eq!(row.status, Status::Shown, "{pods:?} {metric}");
            }
        }
        let report = build(slow());
        assert_eq!(row(&report, JUDGED[0]).target, "< 1 s");
        assert_eq!(row(&report, JUDGED[4]).target, "< 70 MB");
    }

    #[test]
    fn a_column_with_a_tighter_target_fails_the_value_that_the_looser_one_passes() {
        let tighter = Targets {
            core_footprint_mb: Some(40.0),
            ..Targets::NONE
        };
        assert!(build(inputs(20.0, 16.7, 0)).failed().is_empty());
        assert_eq!(
            judge(inputs(20.0, 16.7, 0), &tighter).failed(),
            ["Core footprint with the pod list open"]
        );
    }

    #[test]
    fn no_paint_to_join_fails_the_change_row() {
        let mut none = inputs(20.0, 16.7, 0);
        none.log.clear();
        let report = build(none);
        let change = row(&report, "Change → painted cell, p95");
        assert_eq!(change.status, Status::Fail);
        assert!(change.measured.contains("no samples"));
    }

    #[test]
    fn memory_is_the_median_of_its_samples() {
        let mut all = inputs(20.0, 16.7, 1_000_000);
        all.memory = [(100, 300), (500, 100), (200, 200)]
            .into_iter()
            .map(|(content, core)| {
                let mut s = sample(
                    0.0,
                    0,
                    vec![
                        process(
                            701,
                            "com.apple.WebKit.WebContent",
                            content * 1_000_000,
                            content * 2_000_000,
                            0,
                        ),
                        process(702, "com.apple.WebKit.GPU", 1, 10 * 1_000_000, 0),
                    ],
                );
                s.app.footprint = core * 1_000_000;
                s
            })
            .collect();
        let report = build(all);
        assert_eq!(
            value(&report, "Core footprint with the pod list open"),
            Some("200 MB")
        );
        assert_eq!(
            value(&report, "Webview memory with the pod list open"),
            Some("200 MB")
        );
        assert_eq!(value(&report, "Physical footprint"), Some("400 MB"));
        assert_eq!(value(&report, "GPU process"), Some("10 MB"));
        let rss = &row(&report, "Webview memory with the pod list open").measured;
        assert!(rss.contains("(WebContent 200 MB)"), "{rss}");
        let footprint = &row(&report, "Physical footprint").measured;
        assert!(footprint.contains("(WebContent 400 MB)"), "{footprint}");
    }

    fn with_webcontent(rss: u64, footprint: u64) -> Inputs {
        let mut all = inputs(20.0, 16.7, 1_000_000);
        all.memory = vec![sample(
            0.0,
            0,
            vec![process(
                701,
                "com.apple.WebKit.WebContent",
                rss * 1_000_000,
                footprint * 1_000_000,
                0,
            )],
        )];
        all
    }

    #[test]
    fn webview_memory_is_judged_by_resident_size_and_not_by_footprint() {
        assert!(build(with_webcontent(250, 900)).failed().is_empty());
        assert_eq!(
            build(with_webcontent(350, 100)).failed(),
            ["Webview memory with the pod list open"]
        );
    }

    #[test]
    fn core_memory_is_judged_by_footprint_and_not_by_resident_size() {
        let core = |rss: u64, footprint: u64| {
            let mut all = inputs(20.0, 16.7, 1_000_000);
            for s in &mut all.memory {
                s.app.rss = rss * 1_000_000;
                s.app.footprint = footprint * 1_000_000;
            }
            build(all)
        };
        assert!(core(200, 60).failed().is_empty());
        assert_eq!(
            core(100, 75).failed(),
            ["Core footprint with the pod list open"]
        );
    }

    #[test]
    fn idle_cpu_is_judged_at_two_percent() {
        assert!(build(inputs(20.0, 16.7, 150_000_000)).failed().is_empty());
        assert_eq!(
            build(inputs(20.0, 16.7, 250_000_000)).failed(),
            ["Idle CPU, 100 changes/s, window hidden"]
        );
    }

    #[test]
    fn an_idle_sample_that_the_window_came_back_in_is_void() {
        const IDLE: &str = "Idle CPU, 100 changes/s, window hidden";
        let mut back = inputs(20.0, 16.7, 1_000_000);
        back.away.at_ms = -35_001.0;
        let report = build(back);
        assert_eq!(report.failed(), [IDLE]);
        let measured = &row(&report, IDLE).measured;
        assert!(
            measured.contains("void, since the window was shown again 0.0 s before"),
            "{measured}"
        );
        let mut late = inputs(20.0, 16.7, 1_000_000);
        late.away.at_ms = -40_000.0;
        let report = build(late);
        assert_eq!(report.failed(), [IDLE]);
        let measured = &row(&report, IDLE).measured;
        assert!(
            measured.contains("void, since the window was shown again 5.0 s"),
            "{measured}"
        );
        let mut still_hidden = inputs(20.0, 16.7, 1_000_000);
        still_hidden.away.at_ms = -34_000.0;
        let report = build(still_hidden);
        assert!(report.failed().is_empty());
        let measured = &row(&report, IDLE).measured;
        assert!(
            measured.contains("the sample ended 1.0 s before the window was shown again"),
            "{measured}"
        );
    }

    #[test]
    fn visible_cpu_is_shown_and_never_judged() {
        let mut all = inputs(20.0, 16.7, 0);
        all.visible = (
            sample(0.0, 0, vec![]),
            sample(10_000.0, 9_000_000_000, vec![]),
        );
        let report = build(all);
        assert!(report.failed().is_empty());
        assert_eq!(
            value(&report, "Visible CPU, 100 changes/s, window on screen"),
            Some("90.00 %")
        );
    }

    #[test]
    fn cpu_counts_a_process_that_started_in_between_whole() {
        let start = sample(0.0, 0, vec![]);
        let end = sample(
            1_000.0,
            5_000_000,
            vec![process(701, "com.apple.WebKit.WebContent", 1, 1, 5_000_000)],
        );
        assert!((cpu_percent(&start, &end) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn the_frames_of_the_window_are_counted_by_second_and_a_long_gap_marks_the_run() {
        assert_eq!(
            regime(&[30.0; 100]),
            Some(Regime {
                seconds: 3,
                half_speed: 3,
                longest_ms: 30.0
            })
        );
        let mut frames = vec![16.7; 120];
        assert!(!regime(&frames).unwrap().is_slow());
        frames[60] = 150.0;
        let gap = regime(&frames).unwrap();
        assert_eq!(gap.half_speed, 0);
        assert!(gap.is_slow());
        assert_eq!(regime(&[]), None);

        let mut napped = inputs(20.0, 16.7, 0);
        napped.webview.changes.frame_ms = frames;
        let report = build(napped);
        let frames = row(&report, "Frames of the change window");
        assert!(frames.value.as_deref().unwrap().contains("longest 150 ms"));
        assert_eq!(frames.status, Status::Shown);
    }

    fn frames_with_focus(focus: Option<&[(f64, bool)]>, frame_ms: f64) -> (Option<String>, String) {
        let mut all = inputs(20.0, 16.7, 0);
        all.webview.changes.frame_ms = vec![frame_ms; 100];
        all.focus = focus.map(|changes| {
            changes
                .iter()
                .map(|&(at_ms, focused)| FocusChange { at_ms, focused })
                .collect()
        });
        let report = build(all);
        let row = row(&report, "Frames of the change window");
        (row.value.clone(), row.measured.clone())
    }

    #[test]
    fn slow_frames_are_a_nap_only_where_the_window_lost_the_focus_in_the_change_window() {
        let (value, measured) =
            frames_with_focus(Some(&[(90_000.0, true), (130_000.0, false)]), 150.0);
        assert!(
            value.unwrap().ends_with(", without the focus 30.0 s"),
            "{measured}"
        );
        assert!(measured.contains("the window lost the focus for 30.0 s of it"));
        assert!(
            measured.ends_with("re-run, and do not count this run"),
            "{measured}"
        );

        let (value, measured) = frames_with_focus(Some(&[(90_000.0, true)]), 150.0);
        assert!(value.unwrap().ends_with(", without the focus 0.0 s"));
        assert!(measured.contains("the window kept the focus"), "{measured}");
        assert!(
            measured.ends_with("the app's own slow frames"),
            "{measured}"
        );
        assert!(!measured.contains("re-run"), "{measured}");

        let (_, measured) = frames_with_focus(Some(&[(90_000.0, true)]), 16.7);
        assert!(
            measured.ends_with("the page drew at full speed"),
            "{measured}"
        );
    }

    #[test]
    fn a_run_whose_window_focus_was_not_recorded_is_not_guessed_at() {
        let (value, measured) = frames_with_focus(None, 150.0);
        assert!(!value.unwrap().contains("without the focus"));
        assert!(
            measured.contains("the window's focus was not recorded"),
            "{measured}"
        );
        assert!(!measured.contains("re-run"), "{measured}");
        assert!(measured.contains("cannot tell WebKit's nap"), "{measured}");
    }

    #[test]
    fn a_window_that_never_had_the_focus_lost_none() {
        let (_, measured) = frames_with_focus(Some(&[(90_000.0, false)]), 150.0);
        assert!(
            measured.contains("the window never had the focus"),
            "{measured}"
        );
        assert!(!measured.contains("re-run"), "{measured}");
    }

    #[test]
    fn the_time_without_the_focus_is_counted_from_the_state_at_the_start_of_the_window() {
        let change = |at_ms, focused| FocusChange { at_ms, focused };
        let over = |changes: &[FocusChange]| Focus::over(Some(changes), Some((100.0, 200.0)));
        assert_eq!(over(&[change(50.0, true)]), Focus::Kept);
        assert_eq!(over(&[change(50.0, false)]), Focus::Never);
        assert_eq!(
            over(&[change(10.0, true), change(50.0, false)]),
            Focus::Lost(100.0),
            "lost before the window began, and not got back"
        );
        assert_eq!(
            over(&[
                change(10.0, true),
                change(120.0, false),
                change(150.0, true),
                change(180.0, false),
                change(250.0, true),
            ]),
            Focus::Lost(50.0),
            "30 ms and 20 ms inside the window, and a change after it"
        );
        assert_eq!(over(&[change(250.0, false)]), Focus::Never);
        assert_eq!(Focus::over(None, Some((100.0, 200.0))), Focus::Unrecorded);
        assert_eq!(
            Focus::over(Some(&[change(1.0, true)]), None),
            Focus::Unrecorded
        );
    }

    fn put(dir: &Path, name: &str, value: serde_json::Value) {
        std::fs::write(dir.join(name), value.to_string()).unwrap();
    }

    fn run_dir(pods: u32, idle_ns: u64) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let at = |ms: f64, app_cpu: u64| serde_json::to_value(sample(ms, app_cpu, vec![])).unwrap();
        put(
            dir.path(),
            "run.json",
            serde_json::json!({
                "date": "2026-11-01", "machine": "Apple M4 Max", "os": "macOS 27.0",
                "commit": "abc", "build": "release", "pods": pods,
                "fixture": {
                    "pods": pods, "hot": 5000, "namespaces": 400, "deployments": 8, "nodes": 10,
                },
                "apiserver_storage_size_bytes": 600_000_000,
                "apiserver_resident_memory_bytes": 3_400_000_000_u64,
            }),
        );
        put(
            dir.path(),
            "launch.json",
            serde_json::json!({ "spawnedAtMs": 500.0 }),
        );
        put(
            dir.path(),
            "webview.json",
            serde_json::json!({
                "rows": pods, "refreshMs": 16.7, "firstPaintMs": 400.0, "firstRowsAt": 1000.0,
                "scroll": {
                    "seconds": 5.0, "pxPerSecond": 4000.0,
                    "frameMs": vec![16.7; 300], "blankFrames": 0,
                },
                "sort": [{ "column": "Name", "descending": false, "ms": 20.0 }],
                "changes": {
                    "seconds": 60.0,
                    "painted": [{ "pod": "bench-a", "restarts": 1, "at": 1000.0 }],
                    "offscreen": 0, "superseded": 0, "timedOut": 0,
                    "frameMs": vec![16.7; 3600],
                },
            }),
        );
        put(
            dir.path(),
            "touches.json",
            serde_json::json!({
                "keys": { "last": [30.0], "first": [20.0] },
                "filter": { "filterMs": [40.0], "clearMs": [50.0] },
            }),
        );
        put(dir.path(), "memory-1.json", at(0.0, 0));
        put(dir.path(), "visible-start.json", at(0.0, 0));
        put(dir.path(), "visible-end.json", at(10_000.0, 0));
        put(dir.path(), "idle-start.json", at(0.0, 0));
        put(dir.path(), "idle-end.json", at(10_000.0, idle_ns));
        put(
            dir.path(),
            "hidden.json",
            serde_json::json!({ "visibility": "hidden" }),
        );
        put(
            dir.path(),
            "idle.json",
            serde_json::json!({ "atMs": -5_000.0, "seconds": 45 }),
        );
        std::fs::write(
            dir.path().join("churn.jsonl"),
            r#"{"pod":"bench-a","restarts":1,"sent":980.0}"#,
        )
        .unwrap();
        dir
    }

    #[test]
    fn a_run_without_the_sessions_reports_and_judges_the_rows_it_has() {
        let dir = run_dir(5000, 1_000_000);
        let report = build(Inputs::read(dir.path()).unwrap());
        assert_eq!(report.run.kubectl, None);
        assert!(
            table(&report)
                .starts_with("2026-11-01, Apple M4 Max, macOS 27.0, release build, abc\n")
        );
        assert!(report.failed().is_empty());
        assert_eq!(row(&report, JUDGED[6]).status, Status::Pass);
        for metric in [
            "Core footprint, sessions open",
            "Gate, share of the core's CPU, steady phase",
        ] {
            let row = row(&report, metric);
            assert_eq!(row.value, None, "{metric}");
            assert_eq!(row.status, Status::Shown);
            assert!(
                row.measured.starts_with("not measured: "),
                "{metric}: {}",
                row.measured
            );
        }
        let busy = run_dir(5000, 250_000_000);
        assert_eq!(
            build(Inputs::read(busy.path()).unwrap()).failed(),
            ["Idle CPU, 100 changes/s, window hidden"]
        );
    }

    const TOUCHED: [&str; 4] = [
        "Key → painted: End",
        "Key → painted: Home",
        "Filter → painted",
        "Filter cleared → painted",
    ];

    #[test]
    fn keys_and_filter_that_were_never_written_are_told_so_and_no_judged_row_changes() {
        let dir = run_dir(5000, 1_000_000);
        let measured = |dir: &tempfile::TempDir| {
            let report = build(Inputs::read(dir.path()).unwrap());
            assert!(report.failed().is_empty());
            TOUCHED.map(|metric| row(&report, metric).measured.clone())
        };
        assert!(measured(&dir).iter().all(|text| text.contains("n = 1")));

        std::fs::remove_file(dir.path().join("touches.json")).unwrap();
        for text in measured(&dir) {
            assert_eq!(text, "not measured: there is no touches.json");
        }

        put(
            dir.path(),
            "touches-failure.json",
            serde_json::json!({ "message": "the app quit before writing touches.json" }),
        );
        for text in measured(&dir) {
            assert_eq!(
                text,
                "not measured: the app quit before writing touches.json"
            );
        }

        put(
            dir.path(),
            "touches.json",
            serde_json::json!({
                "keys": { "last": [30.0], "first": [20.0] },
                "filter": { "filterMs": [40.0], "clearMs": [50.0] },
            }),
        );
        assert!(measured(&dir).iter().all(|text| text.contains("n = 1")));
    }

    #[test]
    fn a_pod_count_without_a_column_is_refused() {
        assert!(Pods::try_from(7_000).unwrap_err().contains("7000"));
        let dir = run_dir(7000, 0);
        let error = Inputs::read(dir.path()).err().expect("a refused run");
        assert!(error.starts_with("run.json: "), "{error}");
    }

    #[test]
    fn the_sessions_and_the_gate_are_read_and_reported_only_at_5000_pods() {
        let report = |pods| build(Inputs::read(run_dir(pods, 0).path()).unwrap());
        let sessions = |report: &Report| {
            report
                .rows
                .iter()
                .any(|row| row.metric.trim() == "Core footprint, sessions open")
        };
        assert!(sessions(&report(5000)));
        assert!(!sessions(&report(20_000)));
        assert!(!sessions(&report(50_000)));
    }

    #[test]
    fn the_table_names_the_column_and_lists_every_row() {
        let report = build(inputs(30.0, 16.7, 0));
        let table = table(&report);
        for row in &report.rows {
            assert!(
                table.contains(&format!("| {} |", row.metric)),
                "{}",
                row.metric
            );
        }
        assert!(table.contains("| First paint after the space connects | 400 ms | < 1 s | pass |"));
        assert!(
            table.starts_with(
                "2026-11-01, Apple M4 Max, macOS 27.0, release build, abc, kubectl v1.34.1\n"
            ),
            "{table}"
        );
        assert!(
            table.contains("5,000 pods, 400 namespaces, 5,000 churned"),
            "{table}"
        );
    }

    fn case_dir(run: &Path, name: &str, unready: serde_json::Value, ready_ms: serde_json::Value) {
        let dir = run.join("cases").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let at = |ms: f64, app_cpu: u64| serde_json::to_value(sample(ms, app_cpu, vec![])).unwrap();
        put(
            &dir,
            "case.json",
            serde_json::json!({
                "name": name, "rows": 4000, "firstPaintMs": 900.0, "firstRowsAt": 8000.0,
                "readyMs": ready_ms,
                "parts": { "count": 300, "omitted": 100, "unready": unready },
                "filter": null,
            }),
        );
        put(
            &dir,
            "launch.json",
            serde_json::json!({ "spawnedAtMs": 5000.0 }),
        );
        put(&dir, "memory-1.json", at(0.0, 0));
        put(&dir, "visible-start.json", at(0.0, 0));
        put(&dir, "visible-end.json", at(20_000.0, 200_000_000));
        put(&dir, "idle-start.json", at(0.0, 0));
        put(&dir, "idle-end.json", at(30_000.0, 0));
        put(
            &dir,
            "connections.json",
            serde_json::json!({ "established": 1 }),
        );
        let metrics = |watches: u32| {
            format!(
                "apiserver_longrunning_requests{{component=\"apiserver\",group=\"\",resource=\"pods\",scope=\"namespace\",subresource=\"\",verb=\"WATCH\",version=\"v1\"}} {watches}\n\
                 apiserver_watch_list_duration_seconds_count{{group=\"\",resource=\"pods\",scope=\"namespace\",version=\"v1\"}} {watches}\n\
                 apiserver_watch_events_total{{group=\"\",resource=\"pods\",version=\"v1\"}} {}\n\
                 apiserver_watch_events_sizes_sum{{group=\"\",resource=\"pods\",version=\"v1\"}} {}\n",
                watches * 1000,
                watches * 2_500_000,
            )
        };
        std::fs::write(dir.join("apiserver-before.txt"), metrics(0)).unwrap();
        std::fs::write(dir.join("apiserver-after.txt"), metrics(24)).unwrap();
    }

    #[test]
    fn a_list_of_one_part_says_part_and_not_parts() {
        let dir = run_dir(50_000, 0);
        case_dir(
            dir.path(),
            "five",
            serde_json::json!({}),
            serde_json::json!(2900.0),
        );
        let case = dir.path().join("cases").join("five");
        let mut results: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(case.join("case.json")).unwrap())
                .unwrap();
        results["parts"]["count"] = 1.into();
        put(&case, "case.json", results);
        let table = table(&build(Inputs::read(dir.path()).unwrap()));
        assert!(table.contains("| Parts | 1 part, 100 omitted |"), "{table}");
    }

    #[test]
    fn a_case_that_failed_is_marked_failed_though_every_file_is_there() {
        let dir = run_dir(50_000, 0);
        case_dir(
            dir.path(),
            "reader-30",
            serde_json::json!({}),
            serde_json::json!(4200.0),
        );
        put(
            &dir.path().join("cases").join("reader-30"),
            "failure.json",
            serde_json::json!({ "message": "no hidden.json within 120 s" }),
        );
        let table = table(&build(Inputs::read(dir.path()).unwrap()));
        let line = |label: &str| {
            table
                .lines()
                .find(|line| line.starts_with(&format!("| {label} |")))
                .unwrap_or_else(|| panic!("no line {label:?} in {table}"))
        };
        assert_eq!(
            line("Rows"),
            "| Rows | not measured: the run stopped: no hidden.json within 120 s |"
        );
        assert_eq!(
            line("Idle CPU, window hidden"),
            "| Idle CPU, window hidden | - |"
        );
    }

    #[test]
    fn what_a_restarted_api_server_counted_is_not_compared_between_the_snapshots() {
        let dir = run_dir(50_000, 0);
        case_dir(
            dir.path(),
            "reader-30",
            serde_json::json!({}),
            serde_json::json!(4200.0),
        );
        let metrics = dir.path().join("cases").join("reader-30");
        for (file, started) in [
            ("apiserver-before.txt", 1.7e9),
            ("apiserver-after.txt", 1.8e9),
        ] {
            let mut text = std::fs::read_to_string(metrics.join(file)).unwrap();
            text.push_str(&format!("process_start_time_seconds {started:e}\n"));
            std::fs::write(metrics.join(file), text).unwrap();
        }
        let table = table(&build(Inputs::read(dir.path()).unwrap()));
        let line = |label: &str| {
            table
                .lines()
                .find(|line| line.starts_with(&format!("| {label} |")))
                .unwrap_or_else(|| panic!("no line {label:?} in {table}"))
        };
        for label in [
            "Pod WATCHes held, namespace scope",
            "Pod lists, cluster scope: streaming lists; paged LIST requests, one a page",
        ] {
            assert!(
                line(label).contains("not comparable: the API server restarted"),
                "{}",
                line(label)
            );
        }
        assert_eq!(
            line("Connections to the API server"),
            "| Connections to the API server | 1 |"
        );
    }

    #[test]
    fn the_cases_of_a_larger_run_are_shown_beside_the_rows_and_never_fail_it() {
        let dir = run_dir(50_000, 1_000_000);
        case_dir(
            dir.path(),
            "reader-300",
            serde_json::json!({ "queued": 276 }),
            serde_json::Value::Null,
        );
        case_dir(
            dir.path(),
            "reader-30",
            serde_json::json!({}),
            serde_json::json!(4200.0),
        );
        let stopped = dir.path().join("cases").join("five");
        std::fs::create_dir_all(&stopped).unwrap();
        put(
            &stopped,
            "failure.json",
            serde_json::json!({ "message": "no first rows" }),
        );
        let report = build(Inputs::read(dir.path()).unwrap());
        assert!(report.failed().is_empty());
        let names: Vec<&str> = report.cases.iter().map(|case| case.name).collect();
        assert_eq!(names, ["five", "reader-30", "reader-300"]);
        let table = table(&report);
        let (_, cases) = table.split_once("Cases, each").expect("a table of cases");
        let line = |metric: &str| {
            cases
                .lines()
                .find(|line| line.starts_with(&format!("| {metric} |")))
                .unwrap_or_else(|| panic!("no line {metric:?} in {cases}"))
        };
        assert_eq!(
            line("All parts ready"),
            "| All parts ready | - | 4.2 s | not within 120 s: 24 ready, 276 queued |"
        );
        assert_eq!(
            line("Pod WATCHes held, namespace scope"),
            "| Pod WATCHes held, namespace scope | - | 24 | 24 |"
        );
        for scope in ["namespace", "cluster"] {
            let lists = cases
                .lines()
                .find(|line| line.starts_with(&format!("| Pod lists, {scope} scope")))
                .unwrap_or_else(|| panic!("no row of {scope} lists in {cases}"));
            let streaming = if scope == "namespace" { 24 } else { 0 };
            assert!(
                lists.contains("streaming lists; paged LIST requests"),
                "{lists}"
            );
            assert!(
                lists.ends_with(&format!(
                    "| - | {streaming} streaming; 0 paged LIST requests, 0.0 MB after compression | {streaming} streaming; 0 paged LIST requests, 0.0 MB after compression |"
                )),
                "{lists}"
            );
        }
        let events = cases
            .lines()
            .find(|line| line.starts_with("| Pod events sent"))
            .expect("a row of pod events");
        assert!(
            events.ends_with(
                "| - | 24,000 events, 60.0 MB before compression | 24,000 events, 60.0 MB before compression |"
            ),
            "{events}"
        );
        assert_eq!(
            line("Launch → first rows"),
            "| Launch → first rows | - | 3000 ms | 3000 ms |"
        );
        assert_eq!(
            line("Core CPU at rest, window on screen"),
            "| Core CPU at rest, window on screen | - | 1.00 % | 1.00 % |"
        );
        assert_eq!(
            line("Rows"),
            "| Rows | not measured: the run stopped: no first rows | 4000 | 4000 |"
        );
    }
}
