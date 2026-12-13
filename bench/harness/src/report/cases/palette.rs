//! The case `palette`: ⌘P opened on the space's home, the first open of the launch and again 5 s
//! after (`apps/desktop/bench/palette.ts`).

use std::path::Path;

use serde::Deserialize;
use twigo_kinds::{DEPLOYMENTS, PODS, REPLICA_SETS};

use super::{read, requests, text};

pub const LABELS: [&str; 5] = [
    "⌘P cold → first rows painted",
    "⌘P warm → first rows painted",
    "Pods: streaming lists; paged LIST requests; WATCHes held",
    "ReplicaSets: streaming lists; paged LIST requests; WATCHes held",
    "Deployments: streaming lists; paged LIST requests; WATCHes held",
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Opening {
    first_rows_ms: f64,
    rows: u32,
}

/// `case.json` of `palette`, which the driver writes.
#[derive(Deserialize)]
struct Results {
    cold: Opening,
    warm: Opening,
}

pub struct Palette {
    results: Results,
    /// The API server's `/metrics` when the driver wrote `steady.json`, before the first open, and
    /// when it wrote `visible.json`, after the second.
    apiserver: (String, String),
}

impl Palette {
    pub fn read(dir: &Path) -> Result<Self, String> {
        Ok(Palette {
            results: read(dir, "case.json")?,
            apiserver: (
                text(dir, "apiserver-steady.txt")?,
                text(dir, "apiserver-after.txt")?,
            ),
        })
    }
}

fn opened(opening: &Opening) -> String {
    format!(
        "{:.0} ms, {} {}",
        opening.first_rows_ms,
        opening.rows,
        if opening.rows == 1 { "row" } else { "rows" }
    )
}

pub fn values(case: &Palette) -> Vec<String> {
    let Palette { results, apiserver } = case;
    vec![
        opened(&results.cold),
        opened(&results.warm),
        requests(apiserver, &PODS),
        requests(apiserver, &REPLICA_SETS),
        requests(apiserver, &DEPLOYMENTS),
    ]
}
