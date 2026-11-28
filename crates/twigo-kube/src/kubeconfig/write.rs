//! Writing a user's kubeconfig as kubectl lets another writer in: under its
//! `<file>.lock`, and by a rename, so no reader ever sees half a file.
//!
//! client-go's `ModifyConfig` creates `<file>.lock` with `O_EXCL` before it
//! writes ([`lockFile`]), and gives up at once if the lock exists; Twigo
//! waits a moment for it, and never removes a lock it did not create.
//!
//! [`lockFile`]: https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/client-go/tools/clientcmd/loader.go#L472-L489

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use atomic_write_file::AtomicWriteFile;
use yaml_edit::YamlError;

/// kubectl holds its lock for one write.
const LOCK_TRIES: u32 = 10;
const LOCK_PAUSE: Duration = Duration::from_millis(50);

/// The most links one path may pass, Linux's `MAXSYMLINKS`: more is a loop.
const LINKS: usize = 40;

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("{0} is held by another writer")]
    Locked(PathBuf),
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("the file does not parse{}", at(.line, .column))]
    Parse {
        line: Option<usize>,
        column: Option<usize>,
    },
    #[error("the file holds no mapping")]
    NoMapping,
}

fn at(line: &Option<usize>, column: &Option<usize>) -> String {
    match (line, column) {
        (Some(line), Some(column)) => format!(" at line {line}, column {column}"),
        _ => String::new(),
    }
}

impl From<YamlError> for WriteError {
    /// By where the fault is, never what yaml-edit says of it: its message
    /// can quote the text around the fault, a token among it.
    fn from(error: YamlError) -> Self {
        let (line, column) = match error {
            YamlError::Parse { line, column, .. } => (line, column),
            _ => (None, None),
        };
        Self::Parse { line, column }
    }
}

/// Replaces `target` whole, keeping its mode and, where the process may, its
/// owner, or at 0600 for a target that does not exist. `target` is the file
/// a link names, since the rename would replace the link.
pub(crate) fn replace(target: &Path, text: &str) -> Result<(), WriteError> {
    let mut options = AtomicWriteFile::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    twigo_policy::write_whole(options.open(target)?, text.as_bytes())?;
    Ok(())
}

/// The path the links from `path` end at, each read against the directory
/// that holds it; `path` itself where it is no link.
pub(crate) fn linked_end(path: &Path) -> io::Result<PathBuf> {
    let mut end = path.to_owned();
    for _ in 0..=LINKS {
        if !fs::symlink_metadata(&end).is_ok_and(|found| found.is_symlink()) {
            return Ok(end);
        }
        let next = fs::read_link(&end)?;
        end = end.parent().unwrap_or(Path::new("")).join(next);
    }
    Err(nix::errno::Errno::ELOOP.into())
}

/// kubectl's `<file>.lock`, removed on drop.
pub(crate) struct Lock(PathBuf);

impl Lock {
    pub(crate) fn take(file: &Path) -> Result<Self, WriteError> {
        let mut name = file.as_os_str().to_owned();
        name.push(".lock");
        let path = PathBuf::from(name);
        for _ in 0..LOCK_TRIES {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    std::thread::sleep(LOCK_PAUSE);
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(WriteError::Locked(path))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.0) {
            tracing::warn!(path = %self.0.display(), %error, "could not remove the lock file");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr as _;

    use yaml_edit::YamlFile;

    use super::*;

    #[test]
    fn a_file_keeps_its_mode_and_its_group() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("config");
        fs::write(&target, "apiVersion: v1\n").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
        let made = fs::metadata(&target).unwrap().gid();
        let groups = std::process::Command::new("id")
            .arg("-G")
            .output()
            .unwrap()
            .stdout;
        let group = String::from_utf8(groups)
            .unwrap()
            .split_whitespace()
            .filter_map(|gid| gid.parse::<u32>().ok())
            .find(|&gid| gid != made && std::os::unix::fs::chown(&target, None, Some(gid)).is_ok())
            .expect("a second group of the user that runs the tests");

        replace(&target, "apiVersion: v1\nkind: Config\n").unwrap();
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            "apiVersion: v1\nkind: Config\n"
        );
        let metadata = fs::metadata(&target).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, 0o640);
        assert_eq!(metadata.gid(), group);
    }

    #[test]
    fn a_file_that_does_not_parse_is_named_by_its_place_and_not_by_the_text_around_it() {
        let text = "a: 1\n--- \nb\n... token-SECRET\n";
        let error = YamlFile::from_str(text).unwrap_err();
        assert!(error.to_string().contains("token-SECRET"), "{error}");
        assert_eq!(
            WriteError::from(error).to_string(),
            "the file does not parse at line 4, column 5"
        );
    }
}
