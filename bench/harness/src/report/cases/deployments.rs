//! The case `deployments`: the Deployments list of every namespace, opened as the admin, and held
//! until the upstreams of the home that showed first have lingered out, so that its memory and its
//! reads are the list's own (`apps/desktop/bench/case.ts`).

use twigo_kinds::{DEPLOYMENTS, PODS, REPLICA_SETS};

use super::{Listed, all_parts_ready, core_percent, cpu_percent, median_mb, requests};

pub const LABELS: [&str; 9] = [
    "Rows",
    "First paint",
    "All parts ready",
    "Core footprint, and resident size",
    "Pods: streaming lists; paged LIST requests; WATCHes held",
    "ReplicaSets: streaming lists; paged LIST requests; WATCHes held",
    "Deployments: streaming lists; paged LIST requests; WATCHes held",
    "Core CPU at rest, window on screen",
    "Idle CPU, window hidden",
];

pub fn values(case: &Listed) -> Vec<String> {
    let Listed {
        results,
        memory,
        visible,
        idle,
        apiserver,
        ..
    } = case;
    vec![
        results.rows.to_string(),
        format!("{:.0} ms", results.first_paint_ms),
        all_parts_ready(results),
        format!(
            "{:.0} MB footprint, {:.0} MB resident",
            median_mb(memory, |s| s.app.footprint),
            median_mb(memory, |s| s.app.rss)
        ),
        requests(apiserver, &PODS),
        requests(apiserver, &REPLICA_SETS),
        requests(apiserver, &DEPLOYMENTS),
        format!("{:.2} %", core_percent(&visible.0, &visible.1)),
        format!("{:.2} %", cpu_percent(&idle.0, &idle.1)),
    ]
}
