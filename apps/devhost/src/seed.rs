//! The seed: a directory whose tree the host copies into its own before the
//! core reads the files there, so that a run starts from the state they hold.

use std::path::Path;

use walkdir::WalkDir;

use crate::start::SEED;

/// Copies the tree of `seed`, files and directories, into `into`, and says
/// what stops it: a seed that is not there, a symbolic link or any other
/// entry that is neither file nor directory, or a file that cannot be read.
/// The seed itself is only read.
pub fn plant(seed: &Path, into: &Path) -> Result<(), String> {
    let shown = seed.display();
    match std::fs::metadata(seed) {
        Ok(found) if found.is_dir() => {}
        Ok(_) => return Err(format!("{SEED} names {shown}, which is not a directory")),
        Err(error) => {
            return Err(format!(
                "{SEED} names {shown}, which cannot be read: {error}"
            ));
        }
    }
    for entry in WalkDir::new(seed) {
        let entry = entry.map_err(|error| format!("{SEED} cannot be read: {error}"))?;
        let from = entry.path();
        let relative = from
            .strip_prefix(seed)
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
