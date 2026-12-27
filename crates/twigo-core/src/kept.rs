//! A file Twigo keeps for a person that may start anew when it cannot be
//! read, `state.json`, `trust.json` and `extensions.json` (ARCHITECTURE 4.8).

use std::path::Path;

use twigo_ipc::IpcError;
use twigo_log::problems;

/// Moves `path` aside as `<name>.unreadable` and lists `problem` for the
/// window; where the move fails, the next write replaces the file.
pub(crate) fn set_aside(path: &Path, reason: &dyn std::fmt::Display, problem: IpcError) {
    let aside = path.with_extension("json.unreadable");
    tracing::error!(path = %path.display(), %reason, "a file Twigo keeps cannot be read, so it moves to a file of its name with .unreadable");
    if let Err(error) = std::fs::rename(path, &aside) {
        tracing::error!(path = %path.display(), %error, "could not move the file aside");
    }
    problems::report(problem);
}
