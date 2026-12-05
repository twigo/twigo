//! The one writer of a file for the person alone: the files Twigo keeps for
//! them and the caches, each of which names their clusters; and the end of
//! every whole write, the kubeconfig's too.

use std::io::{self, Write as _};
use std::path::Path;

use atomic_write_file::AtomicWriteFile;

/// Replaces `path` whole or not at all, readable by its owner only, in a
/// directory made where it is missing.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = AtomicWriteFile::options();
    #[cfg(unix)]
    {
        use atomic_write_file::unix::OpenOptionsExt as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        options.preserve_mode(false).mode(0o600);
    }
    write_whole(options.open(path)?, bytes)
}

/// [`write_private`] for a file whose content holds only once the file
/// holds it: a write that fails is read back, since its last step, the
/// directory's fsync, comes after the new file is in place, and passes where
/// the file reads as written.
pub(crate) fn keep(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let Err(error) = write_private(path, bytes) else {
        return Ok(());
    };
    if std::fs::read(path).is_ok_and(|held| held == bytes) {
        tracing::warn!(path = %path.display(), %error, "a save failed, but the file holds what it wrote");
        return Ok(());
    }
    Err(error)
}

/// Writes `bytes` to `file` and puts it in place of its path. A write or a
/// sync that fails leaves nothing beside it; a rename that fails, or the sync
/// `commit` makes again after this one passed, leaves the temporary file,
/// whose name atomic-write-file keeps to itself.
pub fn write_whole(mut file: AtomicWriteFile, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    // @todo: drop this sync once atomic-write-file's `commit` syncs before it marks the file
    // done: 0.3.1 marks it first, so a sync that fails there leaves the temporary file, which
    // the drop then no longer removes.
    file.sync_all()?;
    file.commit()
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::fd::AsRawFd as _;

    use super::*;

    #[test]
    fn a_sync_that_fails_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("config");
        std::fs::write(&target, "old").unwrap();
        let file = AtomicWriteFile::open(&target).unwrap();
        let null = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/null")
            .unwrap();
        assert_ne!(
            unsafe { libc::dup2(null.as_raw_fd(), file.as_raw_fd()) },
            -1
        );

        assert!(write_whole(file, b"token: SECRET").is_err());
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["config"]);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");
    }
}
