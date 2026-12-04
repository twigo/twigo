use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// Why a directory is no place for the socket.
#[derive(Debug, thiserror::Error)]
pub enum DirectoryError {
    #[error("could not be inspected: {0}")]
    Inspect(io::Error),
    #[error("is a symbolic link")]
    Symlink,
    #[error("is not a directory")]
    NotDirectory,
    #[error("belongs to user {owner}, not to the user of this process")]
    Owner { owner: u32 },
    #[error("is open to its group or to others (mode {mode:o})")]
    Open { mode: u32 },
}

/// Holds that `dir` is a directory of `user`'s that no one else can enter,
/// looked at without following a link.
pub fn verify(dir: &Path, user: u32) -> Result<(), DirectoryError> {
    let meta = fs::symlink_metadata(dir).map_err(DirectoryError::Inspect)?;
    if meta.file_type().is_symlink() {
        return Err(DirectoryError::Symlink);
    }
    if !meta.is_dir() {
        return Err(DirectoryError::NotDirectory);
    }
    if meta.uid() != user {
        return Err(DirectoryError::Owner { owner: meta.uid() });
    }
    if meta.mode() & 0o077 != 0 {
        return Err(DirectoryError::Open {
            mode: meta.mode() & 0o777,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    fn me() -> u32 {
        nix::unistd::Uid::effective().as_raw()
    }

    fn directory(mode: u32) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), Permissions::from_mode(mode)).unwrap();
        dir
    }

    #[test]
    fn a_private_directory_of_the_user_passes() {
        verify(directory(0o700).path(), me()).unwrap();
    }

    #[test]
    fn a_link_is_refused_though_it_leads_to_a_private_directory() {
        let target = directory(0o700);
        let home = directory(0o700);
        let link = home.path().join("link");
        symlink(target.path(), &link).unwrap();
        assert!(matches!(verify(&link, me()), Err(DirectoryError::Symlink)));
    }

    #[test]
    fn a_directory_open_to_the_group_or_to_others_is_refused() {
        for mode in [0o710, 0o750, 0o770, 0o701, 0o705, 0o755] {
            assert!(
                matches!(
                    verify(directory(mode).path(), me()),
                    Err(DirectoryError::Open { .. })
                ),
                "{mode:o}"
            );
        }
    }

    #[test]
    fn another_owner_is_refused() {
        let dir = directory(0o700);
        assert!(matches!(
            verify(dir.path(), me() + 1),
            Err(DirectoryError::Owner { owner }) if owner == me()
        ));
    }

    #[test]
    fn a_file_is_refused() {
        let dir = directory(0o700);
        let file = dir.path().join("file");
        fs::write(&file, b"").unwrap();
        assert!(matches!(
            verify(&file, me()),
            Err(DirectoryError::NotDirectory)
        ));
    }

    #[test]
    fn a_missing_directory_is_refused() {
        let dir = directory(0o700);
        assert!(matches!(
            verify(&dir.path().join("missing"), me()),
            Err(DirectoryError::Inspect(_))
        ));
    }
}
