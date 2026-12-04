//! The seed: a directory whose tree the host copies into its own before the
//! core reads the files there, so that a run starts from the state they hold.

use std::path::Path;

use tokio_util::sync::CancellationToken;
use walkdir::WalkDir;

use crate::start::SEED;

/// Copies the tree of `seed`, files and directories, into `into`, and says
/// what stops it: a seed that is not there, a symbolic link inside it or any
/// other entry that is neither file nor directory, or a file that cannot be
/// read. The seed itself may be a link to a directory, which is taken as the
/// directory. The seed is only read, and must not change while it is copied:
/// an entry is checked by the type its directory listed, so a link put in its
/// place after that is followed. It returns at the first entry after `stop` is
/// cancelled, with what it copied so far and no error.
pub fn plant(seed: &Path, into: &Path, stop: &CancellationToken) -> Result<(), String> {
    let shown = seed.display();
    let root = std::fs::canonicalize(seed)
        .map_err(|error| format!("{SEED} names {shown}, which cannot be read: {error}"))?;
    if !root.is_dir() {
        return Err(format!("{SEED} names {shown}, which is not a directory"));
    }
    for entry in WalkDir::new(&root) {
        if stop.is_cancelled() {
            return Ok(());
        }
        let entry = entry.map_err(|error| format!("{SEED} cannot be read: {error}"))?;
        let from = entry.path();
        let relative = from
            .strip_prefix(&root)
            .expect("the walk's paths start with its root");
        let to = into.join(relative);
        let kind = entry.file_type();
        let copied = if kind.is_dir() {
            std::fs::create_dir_all(&to)
        } else if kind.is_file() {
            std::fs::copy(from, &to).map(drop)
        } else {
            return Err(format!(
                "{SEED} holds {}, which is neither a file nor a directory",
                from.display()
            ));
        };
        copied.map_err(|error| format!("{SEED} cannot copy {}: {error}", from.display()))?;
    }
    Ok(())
}
