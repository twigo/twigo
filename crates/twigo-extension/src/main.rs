//! The checker, `twigo-extension check [--update] <folder>…`, and the writer of the store's index,
//! `twigo-extension index <root> [--after <index.json>]`.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use twigo_extension::check;

const USAGE: &str = "usage: twigo-extension check [--update] <folder>…
       twigo-extension index <root> [--after <index.json>]";

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) | Err(_) => ExitCode::FAILURE,
    }
}

/// Whether what was asked holds. An error is the output's own.
fn run() -> io::Result<bool> {
    let mut arguments = std::env::args_os().skip(1);
    let command = arguments.next();
    let arguments: Vec<OsString> = arguments.collect();
    match command.as_ref().and_then(|command| command.to_str()) {
        Some("check") => {
            let (update, folders): (Vec<_>, Vec<_>) = arguments
                .into_iter()
                .partition(|argument| argument == "--update");
            if folders.is_empty() {
                return usage();
            }
            check(!update.is_empty(), folders.into_iter().map(PathBuf::from))
        }
        Some("index") => match &arguments[..] {
            [root] => index(Path::new(root), None),
            [root, flag, after] if flag == "--after" => {
                index(Path::new(root), Some(Path::new(after)))
            }
            _ => usage(),
        },
        _ => usage(),
    }
}

fn usage() -> io::Result<bool> {
    writeln!(io::stderr().lock(), "{USAGE}")?;
    Ok(false)
}

fn check(update: bool, folders: impl Iterator<Item = PathBuf>) -> io::Result<bool> {
    let mut out = io::stdout().lock();
    let mut held = true;
    for folder in folders {
        let failures = check::folder(&folder, update);
        if failures.is_empty() {
            writeln!(out, "{}: ok", folder.display())?;
        }
        for failure in &failures {
            writeln!(out, "{}: {failure}", folder.display())?;
        }
        held &= failures.is_empty();
    }
    Ok(held)
}

/// Writes the index on stdout, and on stderr what keeps it from being written.
fn index(root: &Path, after: Option<&Path>) -> io::Result<bool> {
    match check::index(root, after) {
        Ok(index) => {
            let mut out = io::stdout().lock();
            serde_json::to_writer(&mut out, &index)?;
            writeln!(out)?;
            Ok(true)
        }
        Err(failures) => {
            let mut out = io::stderr().lock();
            for failure in failures {
                writeln!(out, "{failure}")?;
            }
            Ok(false)
        }
    }
}
