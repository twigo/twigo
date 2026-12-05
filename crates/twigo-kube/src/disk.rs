//! What the caches keep in the app's cache directory.

use std::path::{Path, PathBuf};

/// The file in `dir` that holds `key`'s value, named by a digest of the key,
/// which may hold any character.
pub(crate) fn path(dir: &Path, key: &str) -> PathBuf {
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, key.as_bytes());
    let name: String = digest.as_ref()[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    dir.join(format!("{name}.json"))
}
