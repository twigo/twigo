//! kuberc's policy for a plugin, checked as client-go checks it right before
//! each run (`updateCommandAndCheckAllowlistLocked` in
//! `plugin/pkg/client/auth/exec/exec.go`, v0.37.2), in its words with the
//! kuberc's path.

use std::ffi::OsStr;
use std::path::Path;

use crate::kuberc::Policy;

use super::lookup::{self, NotFound, base};

/// Whether `policy` lets the plugin whose cleaned command is `command` run;
/// `found` is what Go's `exec.Command` found for it, and `path` the login
/// shell's `PATH`, which the allowlist's bare entries resolve on.
pub(super) fn check(
    policy: &Policy,
    command: &str,
    found: Result<&Path, &NotFound>,
    path: Option<&OsStr>,
) -> Result<(), String> {
    match policy {
        Policy::AllowAll => Ok(()),
        Policy::DenyAll { file } => Err(format!(
            "{}: plugin {command:?} not allowed: policy set to \"DenyAll\"",
            file.display()
        )),
        Policy::Allowlist { file, commands } => allowlisted(commands, command, found, path)
            .map_err(|error| format!("{}: {error}", file.display())),
        Policy::Unreadable { file, error } => Err(format!(
            "Twigo runs no credential plugin while the kuberc {} cannot be used: {error}",
            file.display()
        )),
    }
}

/// client-go's `checkAllowlistLocked`, where `cmd.Path` is the program
/// found, the one Go refused in a relative directory, else the command.
fn allowlisted(
    commands: &[String],
    command: &str,
    found: Result<&Path, &NotFound>,
    path: Option<&OsStr>,
) -> Result<(), String> {
    let listed = |program: &OsStr| commands.iter().any(|entry| OsStr::new(entry) == program);
    let cmd_path = match found {
        Ok(program) => program.as_os_str(),
        Err(error) => error.path(),
    };
    if listed(OsStr::new(command)) || listed(cmd_path) {
        return Ok(());
    }
    let cannot = |program: &OsStr, error: &NotFound| {
        format!(
            "plugin path {:?} cannot be resolved for credential plugin allowlist check: {error}",
            program.to_string_lossy()
        )
    };
    let resolved = if cmd_path == OsStr::new(command) {
        lookup::look_path(command, path).map_err(|error| cannot(cmd_path, &error))?
    } else {
        found.map_err(|error| cannot(cmd_path, error))?.to_owned()
    };
    if listed(resolved.as_os_str()) {
        return Ok(());
    }
    let name = base(resolved.as_os_str());
    let resolves = commands
        .iter()
        .filter(|entry| base(OsStr::new(entry)) == name)
        .any(|entry| {
            lookup::look_path(entry, path)
                .is_ok_and(|found| found.as_os_str() == resolved.as_os_str())
        });
    if resolves {
        return Ok(());
    }
    Err(format!(
        "plugin path {:?} is not permitted by the credential plugin allowlist",
        resolved.to_string_lossy()
    ))
}
