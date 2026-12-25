//! kubectl's kuberc, as far as it says which exec credential plugins may
//! run: where kubectl in the login shell finds it, and its policy, read as
//! kubectl 1.38 reads it (`k8s.io/kubectl/pkg/kuberc`) and validated as
//! client-go validates it (`ValidatePluginPolicy`), except that a file that
//! cannot be used denies every plugin (ARCHITECTURE 6.2).

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use tokio::time::Instant;
use twigo_env::ShellEnv;

#[cfg(test)]
mod tests;

const GROUP: &str = "kubectl.config.k8s.io";
/// How long the file reads the same before a looser policy is taken.
const SETTLE: Duration = Duration::from_millis(200);
/// How long no file is found before that is taken as a looser policy, so
/// that a writer that deletes the file and writes it again, as `stow -D` and
/// then `stow` do, loosens nothing meanwhile.
const MISSING: Duration = Duration::from_secs(2);

/// Where kubectl in the login shell reads its kuberc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    /// `KUBERC=off`, or no `HOME` to find the file in.
    Off,
    /// `$HOME/.kube/kuberc`, which need not exist.
    Default(PathBuf),
    /// The file `KUBERC` names, which must exist.
    Explicit(PathBuf),
}

impl Location {
    /// kubectl's order: `KUBERC=off` turns kuberc off, a `KUBERC` that is
    /// set names the file, and else it is the one in `HOME`. A relative path
    /// is taken from the current directory, as kubectl takes it.
    pub fn of(shell: &ShellEnv) -> Self {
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

    fn file(&self) -> Option<&Path> {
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
    /// A read of it has gone on for this long.
    Unanswered(Duration),
    /// A line anywhere in the file that starts with `---` and goes on with
    /// more than a comment. kubectl reads the documents one by one, each with
    /// the line that ends it, and stops at the first usable Preference, so
    /// such a line fails kubectl's read where it comes before that Preference
    /// or ends it, and is never read after that; Twigo denies wherever it is.
    Separator {
        line: usize,
    },
    /// No document is a Preference of `v1`, `v1beta1` or `v1alpha1` that
    /// decodes.
    NoPreference,
    /// The Preference's policy, in client-go's words.
    Invalid(String),
}

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("KUBERC names it, and it does not exist"),
            Self::Unread(kind) => write!(f, "it cannot be read: {kind}"),
            Self::Unanswered(after) => {
                write!(f, "a read of it has not answered in {} s", after.as_secs())
            }
            Self::Separator { line } => {
                write!(f, "line {line}: invalid YAML document separator")
            }
            Self::NoPreference => write!(
                f,
                "no document is a valid Preference of {GROUP}/v1, {GROUP}/v1beta1 or {GROUP}/v1alpha1"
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
            let preference: v1::Preference<v1beta1::AllowlistEntry> =
                serde_saphyr::from_slice_with_options(document, options).ok()?;
            preference.found(v1beta1::AllowlistEntry::command)
        }
        "/v1" => {
            let preference: v1::Preference<v1::AllowlistEntry> =
                serde_saphyr::from_slice_with_options(document, options).ok()?;
            preference.found(v1::AllowlistEntry::command)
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

/// The fields of a `v1` Preference, which are those of a `v1beta1` one but
/// for an allowlist's entries: those other than the policy's only for their
/// types, which decide whether the document is one.
mod v1 {
    use serde::Deserialize;

    use super::Found;

    #[derive(Deserialize)]
    pub(super) struct Preference<Entry> {
        #[serde(rename = "defaults")]
        _defaults: Option<Vec<Option<CommandDefaults>>>,
        #[serde(rename = "aliases")]
        _aliases: Option<Vec<Option<AliasOverride>>>,
        #[serde(rename = "credentialPluginPolicy")]
        policy: Option<String>,
        #[serde(rename = "credentialPluginAllowlist")]
        allowlist: Option<Vec<Option<Entry>>>,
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
    pub(super) struct AllowlistEntry {
        command: Option<String>,
    }

    impl AllowlistEntry {
        pub(super) fn command(self) -> Option<String> {
            Some(self.command.unwrap_or_default())
        }
    }

    impl<Entry: Default> Preference<Entry> {
        /// The conversion to kubectl's internal Preference, which fails
        /// where `command` finds none in an entry.
        pub(super) fn found(self, command: impl Fn(Entry) -> Option<String>) -> Option<Found> {
            let allowlist = match self.allowlist {
                Some(entries) => Some(
                    entries
                        .into_iter()
                        .map(|entry| command(entry.unwrap_or_default()))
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

mod v1beta1 {
    use serde::Deserialize;

    #[derive(Deserialize, Default)]
    pub(super) struct AllowlistEntry {
        name: Option<String>,
        command: Option<String>,
    }

    impl AllowlistEntry {
        /// None where its deprecated `name` differs from its `command`
        /// (`Convert_v1beta1_AllowlistEntry_To_config_AllowlistEntry`).
        pub(super) fn command(self) -> Option<String> {
            let name = self.name.unwrap_or_default();
            let command = self.command.unwrap_or_default();
            match (name.is_empty(), command.is_empty()) {
                (false, false) if name != command => None,
                (_, false) => Some(command),
                _ => Some(name),
            }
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

/// What a read of the kuberc's file found, and when it began and returned.
pub struct Loaded {
    file: io::Result<Option<Vec<u8>>>,
    began: Instant,
    returned: Instant,
}

impl Loaded {
    /// Reads `file`, for as long as its file system takes.
    pub fn read(file: &Path) -> Self {
        let began = Instant::now();
        let file = load(file);
        Self {
            file,
            began,
            returned: Instant::now(),
        }
    }
}

/// What a follower of the kuberc makes of each read, against the policy in
/// force: a policy that lets no plugin run that the one in force does not is
/// taken at once, and a looser one once the file has read the same for
/// 200 ms, or for 2 s where the read finds no file, since a write caught
/// halfway may read as a looser policy than the file will hold, and a file
/// deleted to be written again as none. The count starts when the first such
/// read has returned, and other bytes, or a read that is taken, start it
/// again. Only a first read while no policy is in force takes a file that is
/// not there at once.
pub struct Follower {
    location: Location,
    file: PathBuf,
    /// Whether no read has come yet.
    first: bool,
    /// The bytes of the looser read that waits, none for no file, and when
    /// the first read that found them returned.
    looser: Option<(Option<Vec<u8>>, Instant)>,
}

/// What a follower makes of a read.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    /// The policy to put in force.
    Taken(Policy),
    /// A looser policy, which it takes if a read that begins then finds the
    /// same.
    Again(Instant),
}

impl Follower {
    /// None where kuberc is off, which has no file to read.
    pub fn of(location: &Location) -> Option<Self> {
        Some(Self {
            location: location.clone(),
            file: location.file()?.to_owned(),
            first: true,
            looser: None,
        })
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    /// What it makes of a read that `loaded` this, while `in_force` is the
    /// policy in force.
    pub fn read(&mut self, loaded: Loaded, in_force: Option<&Policy>) -> Read {
        let first = std::mem::replace(&mut self.first, false);
        let none = matches!(loaded.file, Ok(None));
        let bytes = loaded.file.as_ref().ok().cloned().flatten();
        let policy = Policy::of(&self.location, &self.file, loaded.file);
        let started = first && none && in_force.is_none();
        if !started && policy.loosens(in_force) {
            let since = match &self.looser {
                Some((looser, since)) if *looser == bytes => *since,
                _ => {
                    self.looser = Some((bytes, loaded.returned));
                    loaded.returned
                }
            };
            let due = since + if none { MISSING } else { SETTLE };
            if due > loaded.began {
                return Read::Again(due);
            }
        }
        self.looser = None;
        Read::Taken(policy)
    }
}
