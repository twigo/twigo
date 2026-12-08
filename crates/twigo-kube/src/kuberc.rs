//! kubectl's kuberc, as far as it says which exec credential plugins may
//! run: where kubectl in the login shell finds it, and its policy, read as
//! kubectl 1.37 reads it (`k8s.io/kubectl/pkg/kuberc`) and validated as
//! client-go validates it (`ValidatePluginPolicy`), except that a file that
//! cannot be used denies every plugin (ARCHITECTURE 6.2).

use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use tokio::time::Instant;
use twigo_env::ShellEnv;

use crate::files::{self, Read, Watch};

#[cfg(test)]
mod tests;

const GROUP: &str = "kubectl.config.k8s.io";
/// How long after a read first found a looser policy a read that finds the
/// same bytes again takes it.
const SETTLE: Duration = Duration::from_millis(200);
/// How long after a read found no file, or could not read it, a looser read
/// is taken, so that a writer that deletes the file and writes it again,
/// as `stow -D` and then `stow` do, loosens nothing meanwhile.
const MISSING: Duration = Duration::from_secs(2);

/// Where kubectl in the login shell reads its kuberc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    /// `KUBECTL_KUBERC=false` or `KUBERC=off`, or no `HOME` to find the
    /// file in.
    Off,
    /// `$HOME/.kube/kuberc`, which need not exist.
    Default(PathBuf),
    /// The file `KUBERC` names, which must exist.
    Explicit(PathBuf),
}

impl Location {
    /// kubectl's order: `KUBECTL_KUBERC=false` turns kuberc off, as
    /// `KUBERC=off` does, a `KUBERC` that is set names the file, and else it
    /// is the one in `HOME`. A relative path is taken from the current
    /// directory, as kubectl takes it.
    pub fn of(shell: &ShellEnv) -> Self {
        let gate = shell.get("KUBECTL_KUBERC").and_then(OsStr::to_str);
        if gate.is_some_and(|gate| gate.to_lowercase() == "false") {
            return Self::Off;
        }
        match shell.get("KUBERC").filter(|named| !named.is_empty()) {
            Some(named) if named == "off" => Self::Off,
            Some(named) => {
                Self::Explicit(std::path::absolute(named).unwrap_or_else(|_| named.into()))
            }
            None => match shell.get("HOME").filter(|home| !home.is_empty()) {
                Some(home) => Self::Default(Path::new(home).join(".kube").join("kuberc")),
                None => Self::Off,
            },
        }
    }

    pub fn file(&self) -> Option<&Path> {
        match self {
            Self::Off => None,
            Self::Default(file) | Self::Explicit(file) => Some(file),
        }
    }
}

/// Which exec plugins may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Policy {
    AllowAll,
    DenyAll {
        file: PathBuf,
    },
    /// The plugins whose command, or the program it resolves to, is one of
    /// `commands` or what one of them resolves to.
    Allowlist {
        file: PathBuf,
        commands: Vec<String>,
    },
    /// The file cannot be used, so no plugin runs.
    Unreadable {
        file: PathBuf,
        error: Unusable,
    },
}

/// Why a kuberc cannot be used, by location where it is a fault of its
/// text, which may hold anything a person wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unusable {
    /// `KUBERC` names a file that is not there.
    Missing,
    Unread(io::ErrorKind),
    /// A line anywhere in the file that starts with `---` and goes on with
    /// more than a comment. kubectl reads the documents one by one, each with
    /// the line that ends it, and stops at the first usable Preference, so
    /// such a line fails kubectl's read where it comes before that Preference
    /// or ends it, and is never read after that; Twigo denies wherever it is.
    Separator {
        line: usize,
    },
    /// No document is a Preference of `v1alpha1` or `v1beta1` that decodes.
    NoPreference,
    /// The Preference's policy, in client-go's words.
    Invalid(String),
}

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("KUBERC names it, and it does not exist"),
            Self::Unread(kind) => write!(f, "it cannot be read: {kind}"),
            Self::Separator { line } => {
                write!(f, "line {line}: invalid YAML document separator")
            }
            Self::NoPreference => write!(
                f,
                "no document is a valid Preference of {GROUP}/v1alpha1 or {GROUP}/v1beta1"
            ),
            Self::Invalid(error) => f.write_str(error),
        }
    }
}

impl Policy {
    /// The policy of what a read of `file` found.
    fn of(location: &Location, file: &Path, read: io::Result<Option<Vec<u8>>>) -> Self {
        let unreadable = |error| Self::Unreadable {
            file: file.to_owned(),
            error,
        };
        let bytes = match read {
            Ok(Some(bytes)) => bytes,
            Ok(None) if matches!(location, Location::Explicit(_)) => {
                return unreadable(Unusable::Missing);
            }
            Ok(None) => return Self::AllowAll,
            Err(error) => return unreadable(Unusable::Unread(error.kind())),
        };
        match preference(&bytes).and_then(|found| found.map(|found| found.policy(file)).transpose())
        {
            Ok(None) => Self::AllowAll,
            Ok(Some(policy)) => policy,
            Err(error) => unreadable(error),
        }
    }

    /// Whether it lets a plugin run that `held` does not, or any plugin
    /// where none is held.
    fn loosens(&self, held: Option<&Self>) -> bool {
        match (self, held) {
            (Self::DenyAll { .. } | Self::Unreadable { .. }, _) => false,
            (_, None | Some(Self::DenyAll { .. } | Self::Unreadable { .. })) => true,
            (_, Some(Self::AllowAll)) => false,
            (Self::AllowAll, Some(Self::Allowlist { .. })) => true,
            (Self::Allowlist { commands, .. }, Some(Self::Allowlist { commands: held, .. })) => {
                commands.iter().any(|command| !held.contains(command))
            }
        }
    }
}

/// The kuberc's bytes, none where there is no file.
fn load(file: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !dangles(file) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether `file` is a link whose end is not there: a kuberc that exists
/// but cannot be read.
fn dangles(file: &Path) -> bool {
    std::fs::symlink_metadata(file).is_ok_and(|found| found.is_symlink())
}

/// The policy fields of the first Preference, none where the file holds no
/// document but blank ones, as kubectl's `decodePreference` finds them.
fn preference(bytes: &[u8]) -> Result<Option<Found>, Unusable> {
    let mut attempted = false;
    for document in documents(bytes)? {
        if document.trim_ascii().is_empty() {
            continue;
        }
        attempted = true;
        if let Some(found) = decode(document) {
            return Ok(Some(found));
        }
    }
    if attempted {
        Err(Unusable::NoPreference)
    } else {
        Ok(None)
    }
}

/// The documents of `bytes` as apimachinery's `YAMLReader` splits them: at
/// each line that starts with `---`, which may go on with blanks and a
/// comment alone.
fn documents(bytes: &[u8]) -> Result<Vec<&[u8]>, Unusable> {
    let mut documents = Vec::new();
    let mut start = 0;
    let mut at = 0;
    for (index, line) in bytes.split_inclusive(|&byte| byte == b'\n').enumerate() {
        if let Some(rest) = line.strip_prefix(b"---") {
            let rest = rest.trim_ascii();
            if !rest.is_empty() && rest[0] != b'#' {
                return Err(Unusable::Separator { line: index + 1 });
            }
            if at > start {
                documents.push(&bytes[start..at]);
                start = at + line.len();
            }
        }
        at += line.len();
    }
    if at > start {
        documents.push(&bytes[start..at]);
    }
    Ok(documents)
}

/// The policy of a document that is a Preference, decoded as client-go's
/// lenient decoder does: fields it does not know are ignored, the last of
/// a repeated key wins, and a value of the wrong type skips the document.
fn decode(document: &[u8]) -> Option<Found> {
    let options = serde_saphyr::options! {
        duplicate_keys: serde_saphyr::DuplicateKeyPolicy::LastWins,
        no_schema: true,
        with_snippet: false,
    };
    let read = |document| serde_saphyr::from_slice_with_options::<Head>(document, options.clone());
    let head = read(document).ok()?;
    if head.kind.as_deref() != Some("Preference") {
        return None;
    }
    match head.api_version?.strip_prefix(GROUP)? {
        "/v1alpha1" => {
            serde_saphyr::from_slice_with_options::<v1alpha1::Preference>(document, options)
                .ok()?;
            Some(Found::default())
        }
        "/v1beta1" => {
            let preference: v1beta1::Preference =
                serde_saphyr::from_slice_with_options(document, options).ok()?;
            preference.found()
        }
        _ => None,
    }
}

#[derive(Deserialize)]
struct Head {
    #[serde(rename = "apiVersion")]
    api_version: Option<String>,
    kind: Option<String>,
}

/// The policy fields of a Preference converted to kubectl's internal one:
/// an allowlist that is not there stays none.
#[derive(Debug, Default)]
struct Found {
    policy: String,
    allowlist: Option<Vec<String>>,
}

impl Found {
    /// client-go's `ValidatePluginPolicy`, in its words.
    fn policy(self, file: &Path) -> Result<Policy, Unusable> {
        let invalid = |error: String| Err(Unusable::Invalid(error));
        let file = file.to_owned();
        match self.policy.as_str() {
            "" | "AllowAll" | "DenyAll" if self.allowlist.is_some() => invalid(format!(
                "misconfigured credential plugin allowlist: plugin policy is {:?} but allowlist is non-nil",
                self.policy
            )),
            "" | "AllowAll" => Ok(Policy::AllowAll),
            "DenyAll" => Ok(Policy::DenyAll { file }),
            "Allowlist" => {
                let Some(commands) = self.allowlist else {
                    return invalid(
                        "credential plugin policy set to \"Allowlist\", but allowlist is unspecified"
                            .to_owned(),
                    );
                };
                if commands.is_empty() {
                    return invalid(
                        "credential plugin policy set to \"Allowlist\", but allowlist is empty; use \"DenyAll\" policy instead"
                            .to_owned(),
                    );
                }
                for (index, command) in commands.iter().enumerate() {
                    if command.is_empty() {
                        return invalid(format!(
                            "misconfigured credential plugin allowlist: empty allowlist entry #{}",
                            index + 1
                        ));
                    }
                    let cleaned = String::from_utf8(crate::credentials::clean(command.as_bytes()))
                        .expect("cleaning a UTF-8 path keeps it UTF-8");
                    if cleaned != *command {
                        return invalid(format!(
                            "non-normalized file path: {command:?} vs {cleaned:?}"
                        ));
                    }
                }
                Ok(Policy::Allowlist { file, commands })
            }
            unknown => invalid(format!("unknown plugin policy: {unknown:?}")),
        }
    }
}

/// The fields of a `v1beta1` Preference: those other than the policy's only
/// for their types, which decide whether the document is one.
mod v1beta1 {
    use serde::Deserialize;

    use super::Found;

    #[derive(Deserialize)]
    pub(super) struct Preference {
        #[serde(rename = "defaults")]
        _defaults: Option<Vec<Option<CommandDefaults>>>,
        #[serde(rename = "aliases")]
        _aliases: Option<Vec<Option<AliasOverride>>>,
        #[serde(rename = "credentialPluginPolicy")]
        policy: Option<String>,
        #[serde(rename = "credentialPluginAllowlist")]
        allowlist: Option<Vec<Option<AllowlistEntry>>>,
    }

    #[derive(Deserialize)]
    struct CommandDefaults {
        #[serde(rename = "command")]
        _command: Option<String>,
        #[serde(rename = "options")]
        _options: Option<Vec<Option<CommandOptionDefault>>>,
    }

    #[derive(Deserialize)]
    struct AliasOverride {
        #[serde(rename = "name")]
        _name: Option<String>,
        #[serde(rename = "command")]
        _command: Option<String>,
        #[serde(rename = "prependArgs")]
        _prepend_args: Option<Vec<Option<String>>>,
        #[serde(rename = "appendArgs")]
        _append_args: Option<Vec<Option<String>>>,
        #[serde(rename = "options")]
        _options: Option<Vec<Option<CommandOptionDefault>>>,
    }

    #[derive(Deserialize)]
    struct CommandOptionDefault {
        #[serde(rename = "name")]
        _name: Option<String>,
        #[serde(rename = "default")]
        _default: Option<String>,
    }

    #[derive(Deserialize, Default)]
    struct AllowlistEntry {
        name: Option<String>,
        command: Option<String>,
    }

    impl Preference {
        /// The conversion to kubectl's internal Preference, which fails
        /// for an entry whose deprecated `name` differs from its `command`
        /// (`Convert_v1beta1_AllowlistEntry_To_config_AllowlistEntry`).
        pub(super) fn found(self) -> Option<Found> {
            let allowlist = match self.allowlist {
                Some(entries) => Some(
                    entries
                        .into_iter()
                        .map(|entry| {
                            let entry = entry.unwrap_or_default();
                            let name = entry.name.unwrap_or_default();
                            let command = entry.command.unwrap_or_default();
                            match (name.is_empty(), command.is_empty()) {
                                (false, false) if name != command => None,
                                (_, false) => Some(command),
                                _ => Some(name),
                            }
                        })
                        .collect::<Option<Vec<_>>>()?,
                ),
                None => None,
            };
            Some(Found {
                policy: self.policy.unwrap_or_default(),
                allowlist,
            })
        }
    }
}

/// The fields of a `v1alpha1` Preference, which has no policy: only for
/// their types, which decide whether the document is one.
mod v1alpha1 {
    use serde::Deserialize;

    #[derive(Deserialize)]
    pub(super) struct Preference {
        #[serde(rename = "overrides")]
        _overrides: Option<Vec<Option<CommandDefaults>>>,
        #[serde(rename = "aliases")]
        _aliases: Option<Vec<Option<AliasOverride>>>,
    }

    #[derive(Deserialize)]
    struct CommandDefaults {
        #[serde(rename = "command")]
        _command: Option<String>,
        #[serde(rename = "flags")]
        _flags: Option<Vec<Option<CommandOptionDefault>>>,
    }

    #[derive(Deserialize)]
    struct AliasOverride {
        #[serde(rename = "name")]
        _name: Option<String>,
        #[serde(rename = "command")]
        _command: Option<String>,
        #[serde(rename = "prependArgs")]
        _prepend_args: Option<Vec<Option<String>>>,
        #[serde(rename = "appendArgs")]
        _append_args: Option<Vec<Option<String>>>,
        #[serde(rename = "flags")]
        _flags: Option<Vec<Option<CommandOptionDefault>>>,
    }

    #[derive(Deserialize)]
    struct CommandOptionDefault {
        #[serde(rename = "name")]
        _name: Option<String>,
        #[serde(rename = "default")]
        _default: Option<String>,
    }
}

/// Follows the kuberc at `location`: calls `publish` with its policy as it
/// reads it, and again after each change, none where kuberc is off.
/// `on_panic` is called from the watch's thread if it panics.
pub fn follow(
    location: &Location,
    publish: impl Fn(Policy) + Send + 'static,
    on_panic: impl FnOnce() + Send + 'static,
) -> Result<Option<Watch>, files::Error> {
    let Some(mut follower) = Follower::of(location) else {
        publish(Policy::AllowAll);
        return Ok(None);
    };
    let mut unseen: Vec<(PathBuf, String)> = Vec::new();
    let (watch, _) = Watch::start(
        "kuberc watch",
        vec![follower.file.clone()],
        move |reading| {
            if reading.unseen != unseen {
                for (path, why) in reading.unseen {
                    tracing::error!(path = %path.display(), why, "Twigo cannot watch the directory of the kuberc, so it sees no change to it");
                }
                unseen = reading.unseen.to_vec();
            }
            follower.read(&publish)
        },
        on_panic,
    )?;
    Ok(Some(watch))
}

/// What a follower of the kuberc makes of each read: a policy that lets no
/// plugin run that the one it last published does not is published at once,
/// and a looser one, or a first that lets any run, only once a read at least
/// 200 ms after the first that found the same bytes finds them again, and no
/// sooner than 2 s after a read found no file or could not read it, since a
/// write caught halfway may read as a looser policy than the file will hold,
/// and a file deleted to be written again as none.
pub struct Follower {
    location: Location,
    file: PathBuf,
    held: Option<Policy>,
    /// The bytes of the looser read that waits, none for no file, and when
    /// a read first found them.
    looser: Option<(Option<Vec<u8>>, Instant)>,
    /// When a read first found no file, or could not read it, since a read
    /// that found the file was published.
    missing: Option<Instant>,
}

impl Follower {
    /// None where kuberc is off, which has no file to read.
    pub fn of(location: &Location) -> Option<Self> {
        Some(Self {
            location: location.clone(),
            file: location.file()?.to_owned(),
            held: None,
            looser: None,
            missing: None,
        })
    }

    /// Reads the file and calls `publish` with its policy where it may.
    pub fn read(&mut self, publish: impl Fn(Policy)) -> Read {
        let now = Instant::now();
        let read = load(&self.file);
        let bytes = read.as_ref().ok().cloned().flatten();
        let found = bytes.is_some();
        if !found {
            self.missing.get_or_insert(now);
        }
        let policy = Policy::of(&self.location, &self.file, read);
        if policy.loosens(self.held.as_ref()) {
            let since = match &self.looser {
                Some((looser, since)) if *looser == bytes => *since,
                _ => {
                    self.looser = Some((bytes, now));
                    now
                }
            };
            let due = self
                .missing
                .map_or(since, |missing| missing + MISSING)
                .max(since + SETTLE);
            if due > now {
                return Read::Torn(due - now);
            }
        }
        self.looser = None;
        if found {
            self.missing = None;
        }
        self.held = Some(policy.clone());
        publish(policy);
        Read::Taken
    }
}
