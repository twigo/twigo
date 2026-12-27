//! The checker: `twigo-extension check [--update] <folder>…`.

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use twigo_extension::check;

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) | Err(_) => ExitCode::FAILURE,
    }
}

/// Whether every folder holds. An error is the output's own.
fn run() -> io::Result<bool> {
    let mut arguments = std::env::args_os().skip(1);
    let command = arguments.next();
    let (update, folders): (Vec<_>, Vec<_>) =
        arguments.partition(|argument| argument == "--update");
    let mut out = io::stdout().lock();
    if command.is_none_or(|command| command != "check") || folders.is_empty() {
        writeln!(out, "usage: twigo-extension check [--update] <folder>…")?;
        return Ok(false);
    }
    let mut held = true;
    for folder in folders.into_iter().map(PathBuf::from) {
        let failures = check::folder(&folder, !update.is_empty());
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
