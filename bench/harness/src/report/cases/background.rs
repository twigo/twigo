//! The case `background`: a second context of the cluster opened as a space and left in the
//! background while the first space's home shows, the window hidden
//! (`apps/desktop/bench/background.ts`).

use std::path::Path;

use serde::Deserialize;

use super::{PODS, compared, core_percent, lists, megabytes, read, text};
use crate::process::Sample;

pub const LABELS: [&str; 3] = [
    "Background space's home painted",
    "Pod lists over the hidden window, whoever asked",
    "Core CPU over the hidden window",
];

/// `case.json` of `background`, which the driver writes.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Results {
    home_ms: f64,
}

pub struct Background {
    results: Results,
    /// The samples of the core's CPU at the start and the end of the hidden window.
    idle: (Sample, Sample),
    /// The API server's `/metrics` at the same two moments.
    apiserver: (String, String),
}

impl Background {
    pub fn read(dir: &Path) -> Result<Self, String> {
        Ok(Background {
            results: read(dir, "case.json")?,
            idle: (read(dir, "idle-start.json")?, read(dir, "idle-end.json")?),
            apiserver: (
                text(dir, "apiserver-idle-start.txt")?,
                text(dir, "apiserver-idle-end.txt")?,
            ),
        })
    }
}

pub fn values(case: &Background) -> Vec<String> {
    let Background {
        results,
        idle,
        apiserver,
    } = case;
    let seconds = (idle.1.at_ms - idle.0.at_ms) / 1000.0;
    let lists = lists(apiserver, &PODS, None);
    vec![
        format!("{:.0} ms", results.home_ms),
        compared(
            apiserver,
            format!(
                "{:.0} paged LIST {} in {seconds:.0} s, {:.1} a minute, {} after compression; {:.0} streaming; counted for every client of the API server, whose metrics do not say who asked",
                lists.paged,
                if lists.paged == 1.0 {
                    "request"
                } else {
                    "requests"
                },
                lists.paged / seconds * 60.0,
                megabytes(lists.paged_bytes),
                lists.streaming,
            ),
        ),
        format!(
            "{:.2} % over {seconds:.0} s",
            core_percent(&idle.0, &idle.1)
        ),
    ]
}
