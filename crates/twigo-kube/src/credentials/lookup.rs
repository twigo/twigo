//! How client-go finds the program of an exec plugin: Go's `filepath.Clean`
//! and `exec.LookPath` on Unix, at go1.26.10
//! (`internal/filepathlite/path.go`, `os/exec/lp_unix.go`); kubectl 1.37's
//! `go.mod` asks for Go 1.26.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use nix::errno::Errno;
use nix::fcntl::{AT_FDCWD, AtFlags};
use nix::unistd::{AccessFlags, faccessat};

/// Why `exec.LookPath` found no program, in its words (`exec.Error`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NotFound {
    name: String,
    reason: String,
    /// The program in a relative directory, which Go returns with the error.
    relative: Option<PathBuf>,
}

impl NotFound {
    /// The path Go's `exec.Command` leaves as `cmd.Path` for `name`.
    pub(super) fn path(&self) -> &OsStr {
        self.relative
            .as_deref()
            .map_or(OsStr::new(&self.name), Path::as_os_str)
    }
}

impl fmt::Display for NotFound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "exec: {:?}: {}", self.name, self.reason)
    }
}

/// The program `file` names: `file` itself where it has a slash, else the
/// first executable of that name in a directory of `path`, the login shell's
/// `PATH`, where an empty directory is the current one. A program found in
/// a relative directory is refused, as Go refuses it (`exec.ErrDot`).
pub(super) fn look_path(file: &str, path: Option<&OsStr>) -> Result<PathBuf, NotFound> {
    let refused = |reason: String| NotFound {
        name: file.to_owned(),
        reason,
        relative: None,
    };
    let not_found = || refused("executable file not found in $PATH".to_owned());
    if matches!(file, "" | "." | "..") {
        return Err(not_found());
    }
    if file.contains('/') {
        return match executable(Path::new(file)) {
            Ok(()) => Ok(PathBuf::from(file)),
            Err(reason) => Err(refused(reason)),
        };
    }
    let path = path.unwrap_or_default().as_bytes();
    if path.is_empty() {
        return Err(not_found());
    }
    for dir in path.split(|&byte| byte == b':') {
        let dir: &[u8] = if dir.is_empty() { b"." } else { dir };
        let joined = [dir, b"/", file.as_bytes()].concat();
        let program = PathBuf::from(OsString::from_vec(clean(&joined)));
        if executable(&program).is_ok() {
            if !program.is_absolute() {
                return Err(NotFound {
                    relative: Some(program),
                    ..refused(
                        "cannot run executable found relative to current directory".to_owned(),
                    )
                });
            }
            return Ok(program);
        }
    }
    Err(not_found())
}

/// Go's `findExecutable`: a file that is no directory and that the
/// effective user may execute, else why not.
fn executable(file: &Path) -> Result<(), String> {
    let found = std::fs::metadata(file).map_err(|error| {
        let words = match error.raw_os_error() {
            Some(errno) => words(Errno::from_raw(errno)),
            None => error.to_string(),
        };
        format!("stat {}: {words}", file.display())
    })?;
    if found.is_dir() {
        return Err(words(Errno::EISDIR));
    }
    match faccessat(AT_FDCWD, file, AccessFlags::X_OK, AtFlags::AT_EACCESS) {
        Ok(()) => Ok(()),
        // Go reads the mode where the call is not there or not let through.
        Err(Errno::ENOSYS | Errno::EPERM) if found.permissions().mode() & 0o111 != 0 => Ok(()),
        Err(Errno::ENOSYS | Errno::EPERM) => Err(words(Errno::EACCES)),
        Err(errno) => Err(words(errno)),
    }
}

/// An errno as Go words it: the C library's text, lower case first.
fn words(errno: Errno) -> String {
    let desc = errno.desc();
    let mut chars = desc.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_lowercase().chain(chars).collect()
    })
}

/// Go's `filepath.Base` on Unix: the last element, `.` for an empty path and
/// `/` for one of slashes alone.
pub(super) fn base(path: &OsStr) -> &OsStr {
    let path = path.as_bytes();
    if path.is_empty() {
        return OsStr::new(".");
    }
    let end = path.len() - path.iter().rev().take_while(|&&byte| byte == b'/').count();
    let path = &path[..end];
    if path.is_empty() {
        return OsStr::new("/");
    }
    let start = path
        .iter()
        .rposition(|&byte| byte == b'/')
        .map_or(0, |at| at + 1);
    OsStr::from_bytes(&path[start..])
}

/// Go's `filepath.Clean` on Unix: the shortest path that names the same
/// file by lexical processing alone.
pub(crate) fn clean(path: &[u8]) -> Vec<u8> {
    if path.is_empty() {
        return b".".to_vec();
    }
    let rooted = path[0] == b'/';
    let n = path.len();
    let mut out = Vec::with_capacity(n);
    let (mut r, mut dotdot) = (0, 0);
    if rooted {
        out.push(b'/');
        (r, dotdot) = (1, 1);
    }
    while r < n {
        let ends_at = |at: usize| at == n || path[at] == b'/';
        if path[r] == b'/' || (path[r] == b'.' && ends_at(r + 1)) {
            r += 1;
        } else if path[r] == b'.' && path[r + 1] == b'.' && ends_at(r + 2) {
            r += 2;
            if out.len() > dotdot {
                let mut w = out.len() - 1;
                while w > dotdot && out[w] != b'/' {
                    w -= 1;
                }
                out.truncate(w);
            } else if !rooted {
                if !out.is_empty() {
                    out.push(b'/');
                }
                out.extend_from_slice(b"..");
                dotdot = out.len();
            }
        } else {
            if (rooted && out.len() != 1) || (!rooted && !out.is_empty()) {
                out.push(b'/');
            }
            while r < n && path[r] != b'/' {
                out.push(path[r]);
                r += 1;
            }
        }
    }
    if out.is_empty() {
        out.push(b'.');
    }
    out
}
