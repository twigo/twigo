//! The kubeconfig source of the catalog (ARCHITECTURE 5.5): the files kubectl
//! reads, merged by its rules, with each context's `twigo` extension and
//! fingerprint.

mod entries;
mod fingerprint;
mod reach;
#[cfg(test)]
mod tests;
mod watch;
pub(crate) mod write;

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kube::config::{Kubeconfig, KubeconfigError, NamedAuthInfo, NamedCluster, NamedContext};
use serde::Deserialize;
use twigo_ipc::{CatalogFailure, ContextColor, Environment, ErrorCode, IpcError};

use crate::credentials::{Exec, ExecError, OidcEntry, OidcError, token_or_basic};

pub use entries::{Appended, Names, Outcome, Written, append};
pub use fingerprint::Fingerprint;
pub use reach::Reach;
pub use watch::Watch;
pub use write::WriteError;

/// The name of the kubeconfig extension Twigo reads and never writes.
const EXTENSION: &str = "twigo";

/// The files contexts come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sources {
    files: Vec<PathBuf>,
    /// Only `kind-*` and `kwok-*` contexts count.
    test_only: bool,
    /// The home directory, which a context's source names as `~`.
    home: Option<PathBuf>,
}

impl Sources {
    /// kubectl's files: those `KUBECONFIG` lists when it is set and not
    /// empty, else `~/.kube/config`, as client-go's loading rules read them.
    /// A relative path is taken from the current directory, as kubectl
    /// takes it.
    pub fn kubectl(kubeconfig: Option<&OsStr>, home: Option<&Path>) -> Self {
        let files = match kubeconfig.filter(|list| !list.is_empty()) {
            Some(list) => {
                let mut files: Vec<PathBuf> = Vec::new();
                for file in std::env::split_paths(list) {
                    if file.as_os_str().is_empty() {
                        continue;
                    }
                    let file = absolute(file);
                    if !files.contains(&file) {
                        files.push(file);
                    }
                }
                files
            }
            None => home
                .map(|home| home.join(".kube").join("config"))
                .into_iter()
                .collect(),
        };
        Self {
            files,
            test_only: false,
            home: home.map(Path::to_path_buf),
        }
    }

    /// One file, and only its `kind-*` and `kwok-*` contexts: the mode
    /// development, tests and the bench run in, so that nothing they start
    /// reads another cluster.
    pub fn explicit(file: PathBuf) -> Self {
        Self {
            files: vec![absolute(file)],
            test_only: true,
            home: None,
        }
    }

    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// The file kubectl writes new entries to: the only one, else the first
    /// that exists, else the last ([`GetDefaultFilename`]).
    ///
    /// [`GetDefaultFilename`]: https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/client-go/tools/clientcmd/config.go#L112-L134
    pub fn target(&self) -> Option<&Path> {
        match self.files.as_slice() {
            [] => None,
            [only] => Some(only),
            files => files.iter().find(|file| file.exists()).or(files.last()),
        }
        .map(PathBuf::as_path)
    }

    /// Reads and merges the files. A missing file is skipped, as kubectl
    /// skips it; one that cannot be read or parsed is skipped and reported.
    pub fn load(&self) -> Catalog {
        let mut merged = Kubeconfig::default();
        let mut failures = Vec::new();
        // The file each user entry comes from: the first that names it, as
        // kubectl's merge keeps it, and where its refreshed tokens go.
        let mut origins: HashMap<String, PathBuf> = HashMap::new();
        // The file each context comes from, by the same rule.
        let mut sources: HashMap<String, String> = HashMap::new();
        for file in &self.files {
            let config = match Kubeconfig::read_from(file) {
                Ok(config) => config,
                Err(KubeconfigError::ReadConfig(error, _))
                    if error.kind() == ErrorKind::NotFound =>
                {
                    continue;
                }
                Err(error) => {
                    failures.push(self.failure(file, &error));
                    continue;
                }
            };
            let users: Vec<String> = config.auth_infos.iter().map(|u| u.name.clone()).collect();
            let contexts: Vec<String> = config.contexts.iter().map(|c| c.name.clone()).collect();
            merged = match merged.clone().merge(config) {
                Ok(next) => {
                    for user in users {
                        origins.entry(user).or_insert_with(|| file.clone());
                    }
                    for context in contexts {
                        sources.entry(context).or_insert_with(|| self.named(file));
                    }
                    next
                }
                Err(error) => {
                    failures.push(self.failure(file, &error));
                    continue;
                }
            };
        }
        let contexts = merged
            .contexts
            .iter()
            .filter(|named| !self.test_only || is_test_context(&named.name))
            .map(|named| {
                let source = sources[&named.name].clone();
                Context::new(named, &merged, &origins, source)
            })
            .collect();
        Catalog { contexts, failures }
    }

    /// What a file's failure says to the person: the file by its name, and
    /// why in words that quote nothing of it, since a parse error renders the
    /// lines around the fault, and names the value it found where it expected
    /// a variant, a token among them: a parse failure says its place only.
    fn failure(&self, file: &Path, error: &KubeconfigError) -> CatalogFailure {
        let (code, message) = match error {
            KubeconfigError::ReadConfig(error, _) => (
                ErrorCode::KubeconfigUnreadable,
                format!("The file cannot be read: {}", error.kind()),
            ),
            KubeconfigError::Parse(error) => (
                ErrorCode::KubeconfigUnparsable,
                match error.location() {
                    Some(at) => format!(
                        "The file cannot be parsed at line {}, column {}",
                        at.line(),
                        at.column()
                    ),
                    None => "The file cannot be parsed".to_owned(),
                },
            ),
            error => (
                ErrorCode::KubeconfigUnmergeable,
                format!("The file cannot be merged with the others: {error}"),
            ),
        };
        CatalogFailure {
            source: self.named(file),
            error: IpcError::new(code, message),
        }
    }

    /// A file as a person names it: under the home directory, from `~`.
    pub fn named(&self, file: &Path) -> String {
        named(self.home.as_deref(), file)
    }
}

/// A file as a person names it: under `home`, from `~`.
pub fn named(home: Option<&Path>, file: &Path) -> String {
    match home.map(|home| file.strip_prefix(home)) {
        Some(Ok(rest)) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(Ok(rest)) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        _ => file.display().to_string(),
    }
}

fn absolute(file: PathBuf) -> PathBuf {
    std::path::absolute(&file).unwrap_or(file)
}

/// Whether a context is kind's or kwok's, the only ones that tests, tools and
/// debug builds reach.
pub(crate) fn is_test_context(name: &str) -> bool {
    name.starts_with("kind-") || name.starts_with("kwok-")
}

/// The contexts of the merged kubeconfig, in its order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Catalog {
    pub contexts: Vec<Context>,
    /// Files that exist but could not be read or merged, whose contexts are
    /// missing, and files whose changes go unseen.
    pub failures: Vec<CatalogFailure>,
}

impl Catalog {
    /// The catalog with a failure for each of `files`, whose changes go
    /// unseen for the reason it names.
    pub fn unwatched(mut self, sources: &Sources, files: &[(PathBuf, String)]) -> Self {
        for (file, why) in files {
            self.failures.push(CatalogFailure {
                source: sources.named(file),
                error: IpcError::new(
                    ErrorCode::KubeconfigUnwatched,
                    format!("Changes to the file go unseen: {why}"),
                ),
            });
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub name: String,
    pub color: Option<ContextColor>,
    /// The file that defines it, as a person names it: `~/.kube/config`.
    pub source: String,
    /// The URL of the cluster it reaches, without user info, query or
    /// fragment; none without a cluster entry or a server that parses.
    pub server: Option<String>,
    /// The namespace it names, which a new space of it starts on; none when
    /// it names none or an empty one.
    pub namespace: Option<String>,
    /// Where the context goes among the others, lowest first.
    pub order: Option<i64>,
    /// `twigo.readOnly` there and anything but `false`: a lock to
    /// `read-only`, which can only tighten its mode, so `false` says
    /// nothing.
    pub read_only: bool,
    pub environment: Option<Environment>,
    pub fingerprint: Fingerprint,
    /// Why no connection can be made, when the kubeconfig already says.
    pub problem: Option<Problem>,
    pub entries: Entries,
}

impl Context {
    fn new(
        named: &NamedContext,
        merged: &Kubeconfig,
        origins: &HashMap<String, PathBuf>,
        source: String,
    ) -> Self {
        let entry = named.context.as_ref();
        let cluster_name = entry.map(|context| context.cluster.as_str());
        let user_name = entry.and_then(|context| context.user.as_deref());
        let cluster = cluster_name.and_then(|name| merged.clusters.iter().find(|c| c.name == name));
        let user = user_name.and_then(|name| merged.auth_infos.iter().find(|u| u.name == name));
        let problem = match (cluster_name, cluster, user_name, user) {
            (None, ..) => Some(Problem::NoContext),
            (Some(name), None, ..) => Some(Problem::MissingCluster(name.to_owned())),
            (_, _, Some(name), None) => Some(Problem::MissingUser(name.to_owned())),
            _ => None,
        };
        let extension = Extension::of(named);
        Self {
            name: named.name.clone(),
            color: extension.color,
            source,
            server: cluster.and_then(server),
            namespace: entry
                .and_then(|context| context.namespace.clone())
                .filter(|namespace| !namespace.is_empty()),
            order: extension.order,
            read_only: extension.read_only,
            environment: extension.environment,
            fingerprint: Fingerprint::of(named, cluster, user),
            problem,
            entries: Entries::new(
                named,
                cluster,
                user,
                user_name.and_then(|name| origins.get(name)).cloned(),
            ),
        }
    }
}

/// A cluster entry's server as the webview may see it: only its scheme,
/// host and port, so no credential written into the URL goes along.
fn server(cluster: &NamedCluster) -> Option<String> {
    let uri: http::Uri = cluster.cluster.as_ref()?.server.as_deref()?.parse().ok()?;
    let scheme = uri.scheme_str()?;
    let authority = uri.authority()?;
    let port = authority
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    Some(format!("{scheme}://{}{port}", authority.host()))
}

/// A context's context, cluster and user entries, as a kubeconfig of their
/// own whose current context it is: what its clients are built from.
#[derive(Debug, Clone)]
pub struct Entries {
    config: Arc<Kubeconfig>,
    /// The file the user entry comes from.
    user_file: Option<PathBuf>,
}

impl Entries {
    fn new(
        named: &NamedContext,
        cluster: Option<&NamedCluster>,
        user: Option<&NamedAuthInfo>,
        user_file: Option<PathBuf>,
    ) -> Self {
        Self {
            config: Arc::new(Kubeconfig {
                current_context: Some(named.name.clone()),
                contexts: vec![named.clone()],
                clusters: cluster.into_iter().cloned().collect(),
                auth_infos: user.into_iter().cloned().collect(),
                ..Kubeconfig::default()
            }),
            user_file,
        }
    }

    pub fn kubeconfig(&self) -> Kubeconfig {
        Kubeconfig::clone(&self.config)
    }

    /// The names of the cluster and the user entries it points at.
    pub fn names(&self) -> (Option<&str>, Option<&str>) {
        let entry = self
            .config
            .contexts
            .first()
            .and_then(|named| named.context.as_ref());
        (
            entry.map(|entry| entry.cluster.as_str()),
            entry.and_then(|entry| entry.user.as_deref()),
        )
    }

    pub fn proxy_url(&self) -> Option<&str> {
        let cluster = self.config.clusters.first()?.cluster.as_ref()?;
        cluster.proxy_url.as_deref()
    }

    /// Whether the user entry names whom to act as (`as`, `as-uid`,
    /// `as-groups`, `as-user-extra`), which kube adds to every request as
    /// `Impersonate-*` headers.
    pub fn impersonates(&self) -> bool {
        let user = self.config.auth_infos.first();
        user.and_then(|user| user.auth_info.as_ref())
            .is_some_and(|info| {
                info.impersonate.is_some()
                    || info.impersonate_uid.is_some()
                    || info.impersonate_groups.is_some()
                    || info.impersonate_user_extra.is_some()
            })
    }

    /// The user entry's `auth-provider: oidc`, with its file of origin.
    pub fn oidc(&self) -> Option<Result<OidcUser, OidcError>> {
        let user = self.config.auth_infos.first()?;
        let info = user.auth_info.as_ref()?;
        let provider = info.auth_provider.as_ref()?;
        // A token or basic auth in the entry wins, as in client-go, and an
        // exec plugin beside it makes the entry one client-go refuses, as
        // `Exec::of` does.
        if provider.name != "oidc" || token_or_basic(info) || info.exec.is_some() {
            return None;
        }
        Some(OidcEntry::of(&provider.config).map(|entry| OidcUser {
            origin: self.user_file.clone(),
            user: user.name.clone(),
            entry,
        }))
    }

    /// The user entry's exec plugin, if it names one that the entry's other
    /// credentials do not override.
    pub fn exec(&self) -> Result<Option<Exec>, ExecError> {
        let Some(user) = self.config.auth_infos.first() else {
            return Ok(None);
        };
        let Some(auth) = &user.auth_info else {
            return Ok(None);
        };
        let cluster = self
            .config
            .clusters
            .first()
            .and_then(|named| named.cluster.clone())
            .unwrap_or_default();
        Exec::of(&user.name, auth, &cluster)
    }
}

/// A user entry's `auth-provider: oidc`.
pub struct OidcUser {
    /// The file the entry comes from, where refreshed tokens go.
    pub origin: Option<PathBuf>,
    pub user: String,
    pub entry: OidcEntry,
}

/// kube's kubeconfig types compare only in kube's own tests.
impl PartialEq for Entries {
    fn eq(&self, other: &Self) -> bool {
        self.user_file == other.user_file
            && (Arc::ptr_eq(&self.config, &other.config)
                || serde_json::to_value(&*self.config).ok()
                    == serde_json::to_value(&*other.config).ok())
    }
}

impl Eq for Entries {}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    #[error("the context entry is empty")]
    NoContext,
    #[error("no kubeconfig defines the cluster {0:?}")]
    MissingCluster(String),
    #[error("no kubeconfig defines the user {0:?}")]
    MissingUser(String),
}

impl From<&Problem> for IpcError {
    fn from(problem: &Problem) -> Self {
        let code = match problem {
            Problem::NoContext => ErrorCode::ContextEmpty,
            Problem::MissingCluster(_) => ErrorCode::ContextMissingCluster,
            Problem::MissingUser(_) => ErrorCode::ContextMissingUser,
        };
        IpcError::new(code, problem.to_string())
    }
}

/// The `twigo` extension of a context. Each field is read on its own, so a
/// value Twigo does not know drops only that field; but a `readOnly` that says
/// something else than false stays a lock, as somebody meant one.
#[derive(Default)]
struct Extension {
    color: Option<ContextColor>,
    order: Option<i64>,
    read_only: bool,
    environment: Option<Environment>,
}

impl Extension {
    fn of(named: &NamedContext) -> Self {
        let Some(value) = named
            .context
            .as_ref()
            .and_then(|context| context.extensions.as_ref())
            .and_then(|extensions| extensions.iter().find(|e| e.name == EXTENSION))
            .map(|extension| &extension.extension)
        else {
            return Self::default();
        };
        Self {
            color: field(value, "color"),
            order: field(value, "order"),
            read_only: value
                .get("readOnly")
                .is_some_and(|read_only| read_only.as_bool() != Some(false)),
            environment: environment(value),
        }
    }
}

/// The type in any case, as `Production` is how people write it.
fn environment(value: &serde_json::Value) -> Option<Environment> {
    let named = value.get("environment")?.as_str()?.to_ascii_lowercase();
    serde_json::from_value(named.into()).ok()
}

fn field<T: for<'de> Deserialize<'de>>(value: &serde_json::Value, name: &str) -> Option<T> {
    T::deserialize(value.get(name)?).ok()
}
