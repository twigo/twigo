//! The bench harness's tools (ARCHITECTURE 3.8), run by `bench/harness.sh`:
//!
//! - `twigo-bench fixture apply|check --kubeconfig PATH --pods 5000|20000|50000` brings a kwok
//!   cluster to the fixture's shape, or checks that it has exactly that, and prints its counts as
//!   one JSON line.
//! - `twigo-bench churn [--kubeconfig PATH] [--rate 100] [--seconds S] [--bare] --log FILE`
//!   restarts the pods labelled `bench.twigo.io/churn=true` after a crash, or bumps their counts
//!   alone with `--bare`, until S seconds pass or SIGINT, logs each change as a JSON line, and
//!   prints a summary. The kubeconfig defaults to `TWIGO_TEST_KUBECONFIG`.
//! - `twigo-bench launch <program> [args…]` becomes the program, responsible for itself, so
//!   that its WebKit processes are told apart from those of the terminal it was started from,
//!   after it writes the time into `$TWIGO_BENCH/launch.json`.
//! - `twigo-bench sample <pid>` prints the memory and CPU time of the app and of the WebKit
//!   processes it is responsible for (macOS).
//! - `twigo-bench report <dir>` prints the table of ARCHITECTURE 3.8's metrics for the run's pod
//!   count, judged at 5,000 pods and shown at 20,000 and 50,000, with the rows of M2's sessions at
//!   5,000 and the table of the cases at the larger sizes, writes `report.json`, and fails when a
//!   judged metric misses its target.
#![expect(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "the bench's stdout and stderr are its interface"
)]
#![allow(
    clippy::disallowed_methods,
    reason = "a bench tool, not part of the app"
)]

mod churn;
mod cluster;
mod fixture;
mod process;
mod report;
mod sessions;
mod stats;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str =
    "usage: twigo-bench fixture apply|check --kubeconfig PATH --pods 5000|20000|50000
       twigo-bench churn [--kubeconfig PATH] [--rate N] [--seconds S] [--bare] --log FILE
       twigo-bench launch <program> [args...]
       twigo-bench sample <pid>
       twigo-bench report <dir>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("fixture") => fixture(&args[1..]),
        Some("churn") => churn(&args[1..]),
        Some("launch") => launch(&args[1..]),
        Some("sample") => sample(&args[1..]),
        Some("report") => report(&args[1..]),
        _ => Err(USAGE.to_owned()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn fixture(args: &[String]) -> Result<(), String> {
    let [command, flags @ ..] = args else {
        return Err(USAGE.to_owned());
    };
    let (mut kubeconfig, mut pods) = (None, None);
    let mut flags = flags.iter();
    while let Some(flag) = flags.next() {
        let value = flags.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--kubeconfig" => kubeconfig = Some(PathBuf::from(value)),
            "--pods" => pods = Some(value.parse::<u32>().map_err(|_| USAGE)?),
            _ => return Err(USAGE.to_owned()),
        }
    }
    let options = fixture::Options {
        kubeconfig: kubeconfig.ok_or(USAGE)?,
        pods: pods.ok_or(USAGE)?,
    };
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let summary = match command.as_str() {
        "apply" => runtime.block_on(fixture::apply(&options))?,
        "check" => runtime.block_on(fixture::check(&options))?,
        _ => return Err(USAGE.to_owned()),
    };
    println!(
        "{}",
        serde_json::to_string(&summary).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn churn(args: &[String]) -> Result<(), String> {
    let (mut kubeconfig, mut rate, mut seconds, mut log) = (None, 100.0, None, None);
    let mut bare = false;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        if flag == "--bare" {
            bare = true;
            continue;
        }
        let value = args.next().ok_or(USAGE)?;
        let number = || value.parse::<f64>().ok().filter(|n| *n > 0.0).ok_or(USAGE);
        match flag.as_str() {
            "--kubeconfig" => kubeconfig = Some(PathBuf::from(value)),
            "--rate" => rate = number()?,
            "--seconds" => seconds = Some(number()?),
            "--log" => log = Some(PathBuf::from(value)),
            _ => return Err(USAGE.to_owned()),
        }
    }
    let options = churn::Options {
        kubeconfig: churn::kubeconfig(kubeconfig.as_deref())?,
        rate,
        seconds,
        log: log.ok_or(USAGE)?,
        bare,
    };
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let summary = runtime.block_on(churn::run(options))?;
    println!(
        "{}",
        serde_json::to_string(&summary).map_err(|e| e.to_string())?
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn sample(args: &[String]) -> Result<(), String> {
    use std::time::{SystemTime, UNIX_EPOCH};

    let [pid] = args else {
        return Err(USAGE.to_owned());
    };
    let pid: i32 = pid.parse().map_err(|_| USAGE)?;
    let at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after 1970")
        .as_secs_f64()
        * 1000.0;
    let sample = process::attribute(process::processes()?, pid, at_ms)?;
    println!(
        "{}",
        serde_json::to_string(&sample).map_err(|e| e.to_string())?
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn launch(args: &[String]) -> Result<(), String> {
    let [program, args @ ..] = args else {
        return Err(USAGE.to_owned());
    };
    Err(process::launch(program, args))
}

#[cfg(not(target_os = "macos"))]
fn launch(_: &[String]) -> Result<(), String> {
    Err("launch exists for macOS's responsible processes only".to_owned())
}

#[cfg(not(target_os = "macos"))]
fn sample(_: &[String]) -> Result<(), String> {
    Err("the sampler reads macOS processes only".to_owned())
}

fn report(args: &[String]) -> Result<(), String> {
    let [dir] = args else {
        return Err(USAGE.to_owned());
    };
    let dir = Path::new(dir);
    let report = report::build(report::Inputs::read(dir)?);
    let json = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("report.json"), json).map_err(|e| e.to_string())?;
    print!("{}", report::table(&report));
    match report.failed().as_slice() {
        [] => Ok(()),
        failed => Err(format!("over their targets: {}", failed.join(", "))),
    }
}
