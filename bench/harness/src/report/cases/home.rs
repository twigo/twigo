//! The case `home`: the admin's space with nothing open but its home, held for 70 s
//! (`apps/desktop/bench/home.ts`).

use serde::Deserialize;
use twigo_kinds::{DEPLOYMENTS, NODES, PODS, REPLICA_SETS};

use super::{EVENTS, median_mb, read, read_memory, requests, text};
use crate::process::Sample;
use std::path::Path;

pub const LABELS: [&str; 7] = [
    "Space opened → Needs attention painted",
    "Core footprint, 45 to 60 s after the space opened",
    "Pods: streaming lists; paged LIST requests; WATCHes held",
    "ReplicaSets: streaming lists; paged LIST requests; WATCHes held",
    "Deployments: streaming lists; paged LIST requests; WATCHes held",
    "Nodes: streaming lists; paged LIST requests; WATCHes held",
    "Events: streaming lists; paged LIST requests; WATCHes held",
];

/// `case.json` of the home, which the driver writes.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Results {
    attention_ms: f64,
    items: u32,
}

pub struct Home {
    results: Results,
    memory: Vec<Sample>,
    /// The API server's `/metrics` before the app started and at the end of the 70 s.
    apiserver: (String, String),
}

impl Home {
    pub fn read(dir: &Path) -> Result<Self, String> {
        Ok(Home {
            results: read(dir, "case.json")?,
            memory: read_memory(dir)?,
            apiserver: (
                text(dir, "apiserver-before.txt")?,
                text(dir, "apiserver-after.txt")?,
            ),
        })
    }
}

pub fn values(case: &Home) -> Vec<String> {
    let Home {
        results,
        memory,
        apiserver,
    } = case;
    vec![
        format!(
            "{:.0} ms, {}",
            results.attention_ms,
            match results.items {
                0 => "its words that nothing needs attention".to_owned(),
                1 => "1 row".to_owned(),
                rows => format!("{rows} rows"),
            }
        ),
        format!("{:.0} MB", median_mb(memory, |s| s.app.footprint)),
        requests(apiserver, &PODS),
        requests(apiserver, &REPLICA_SETS),
        requests(apiserver, &DEPLOYMENTS),
        requests(apiserver, &NODES),
        requests(apiserver, &EVENTS),
    ]
}
