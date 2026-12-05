//! What the person granted each MCP client (ARCHITECTURE 6.4, D15), in
//! `grants.json` in the app-data directory, beside `protection.json`. Only
//! Rust writes it, atomically and for the person alone, and only the
//! [`Steward`](crate::Steward) changes it: it makes a client, gives or
//! withdraws a grant, or forgets a client. A grant's last use is noted at
//! most once a minute, and written off the gate ([`Uses`]).
//!
//! A grant is a client's on one context: the cluster its clients reached as
//! it was given, the namespaces it reads, all or a list, and whether it reads
//! their pods' logs. The file reads closed, as the app starts: one that
//! cannot be read holds no grant and is never written, so every new client
//! and grant is refused until Twigo starts with a file it can read, and a
//! newer build's file outlives a downgrade.
//!
//! ```json
//! {
//!   "version": 1,
//!   "clients": {
//!     "0123456789abcdef0123456789abcdef": {
//!       "label": "Claude Code",
//!       "made": "2026-12-04T09:00:00Z",
//!       "contexts": {
//!         "prod-eu": {
//!           "cluster": "<64 hexadecimal digits>",
//!           "namespaces": { "only": ["shop"] },
//!           "logs": true,
//!           "used": "2026-12-04T09:30:00Z"
//!         }
//!       }
//!     }
//!   }
//! }
//! ```

use std::collections::BTreeMap;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use twigo_ipc::{ErrorCode, IpcError, Namespaces};
use twigo_log::{Repeats, problems};

use crate::file::unparsed;
use crate::{Attributes, ClientId, ClusterDigest};

/// Bumped when the file's shape changes.
const VERSION: u32 = 1;

/// How often a grant's last use is written at most, so that a busy agent
/// does not rewrite the file for each request.
const USE: SignedDuration = SignedDuration::from_mins(1);

/// Why the steward made no client and changed no grant, or, for a
/// withdrawal, why the file still names what it withdrew.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GrantRefused {
    #[error(
        "{0} cannot be read, so Twigo changes no grant until it starts again with one it can read"
    )]
    Unreadable(String),
    #[error("Twigo could not save {0} ({1})")]
    Unsaved(String, io::ErrorKind),
    #[error("Twigo made no MCP client {0}")]
    NoClient(ClientId),
}

type Clients = BTreeMap<ClientId, Client>;

/// A key nothing reads would be a grant that does not hold as written, so
/// an unknown one makes the file unreadable, as a value that does not read
/// does.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    clients: Clients,
}

/// The version alone, read first, so that a file of another version says
/// so rather than where its keys do not read.
#[derive(Deserialize)]
struct Version {
    version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Client {
    /// What the person named it.
    pub(crate) label: String,
    made: Timestamp,
    /// By the name of the context each is on.
    pub(crate) contexts: BTreeMap<String, Grant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    /// What the context's clients reached as it was given.
    pub(crate) cluster: ClusterDigest,
    pub(crate) namespaces: Namespaces,
    /// Whether it reads the pods' logs.
    pub(crate) logs: bool,
    /// When it last let a request through, as last written.
    used: Option<Timestamp>,
}

impl Client {
    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn made(&self) -> Timestamp {
        self.made
    }

    /// Its grants, by the name of the context each is on.
    pub fn contexts(&self) -> &BTreeMap<String, Grant> {
        &self.contexts
    }
}

impl Grant {
    /// What the context's clients reached as it was given: it holds while
    /// they reach the same.
    pub fn cluster(&self) -> ClusterDigest {
        self.cluster
    }

    pub fn namespaces(&self) -> &Namespaces {
        &self.namespaces
    }

    /// Whether it reads the pods' logs.
    pub fn logs(&self) -> bool {
        self.logs
    }

    /// When it last let a request through, as last written.
    pub fn used(&self) -> Option<Timestamp> {
        self.used
    }

    /// Whether it lets an agent read or dry-run `attributes` on the cluster
    /// it names: in a namespace it reads, or what is in none where it reads
    /// all, but for discovery, the server's version, its OpenAPI and the
    /// reviews of the person's own access, which every grant reads; a pod's
    /// logs only where it says so.
    pub fn covers(&self, attributes: &Attributes) -> bool {
        let reads_logs = attributes.subresource.as_deref() == Some("log");
        let scoped = match (&attributes.namespace, &attributes.resource) {
            (None, Some(_)) if reviews_own_access(&attributes.path) => true,
            (None, None) => describes_the_api(&attributes.path),
            (namespace, _) => self.namespaces.read(namespace.as_deref()),
        };
        scoped && (self.logs || !reads_logs)
    }
}

/// Whether `path` asks what the credential the request carries may do,
/// which creates nothing and tells of nobody else.
fn reviews_own_access(path: &str) -> bool {
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    matches!(
        parts.as_slice(),
        [
            "",
            "apis",
            "authorization.k8s.io",
            _,
            "selfsubjectaccessreviews" | "selfsubjectrulesreviews"
        ]
    )
}

/// Whether `path` reads what every grant on a context lets an agent read:
/// discovery, the server's version and its OpenAPI documents.
fn describes_the_api(path: &str) -> bool {
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    matches!(
        parts.as_slice(),
        ["", "api" | "apis"]
            | ["", "api" | "apis", _]
            | ["", "apis", _, _]
            | ["", "version"]
            | ["", "openapi", "v2"]
            | ["", "openapi", "v3", ..]
    )
}

/// The grants' file as the app read it as it started, which the policy
/// holds.
pub struct Grants {
    /// None for a policy that keeps them nowhere.
    path: Option<PathBuf>,
    /// None for a file that could not be read.
    read: Option<Clients>,
}

impl Grants {
    /// Reads the file at `path`: a missing one holds no grant.
    pub fn read(path: &Path) -> Self {
        let read = match std::fs::read(path) {
            Ok(bytes) => parse(&bytes),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Clients::new()),
            Err(error) => Err(error.kind().to_string()),
        };
        let read = read
            .inspect_err(|reason| {
                tracing::error!(path = %path.display(), %reason, "could not read the MCP clients' grants, so no agent reads through Twigo and no grant changes until it starts again");
                problems::report(IpcError::new(
                    ErrorCode::GrantsUnreadable,
                    "Twigo could not read grants.json, which holds the agents you connected and what each may read, so no agent reads through Twigo and no agent or grant can be added until you restore the file or move it aside and restart Twigo",
                ));
            })
            .ok();
        Self {
            path: Some(path.to_owned()),
            read,
        }
    }

    /// Keeps no grant anywhere: the tools' and tests' that own their
    /// clusters.
    #[cfg(any(test, feature = "test-util"))]
    pub(crate) fn nowhere() -> Self {
        Self {
            path: None,
            read: Some(Clients::new()),
        }
    }

    pub(crate) fn open(self) -> Held {
        Held {
            store: Arc::new(Store {
                path: self.path,
                written: Mutex::default(),
            }),
            unreadable: self.read.is_none(),
            clients: self.read.unwrap_or_default(),
            generation: 0,
            unwritten: false,
            changes: watch::Sender::new(0),
        }
    }
}

#[cfg(any(test, feature = "test-util"))]
impl Default for Grants {
    fn default() -> Self {
        Self::nowhere()
    }
}

/// The grants a policy holds, and where it keeps them.
pub(crate) struct Held {
    store: Arc<Store>,
    /// The file could not be read as the app started: it holds no grant,
    /// and nothing writes over it.
    unreadable: bool,
    clients: Clients,
    /// Moves with each change of `clients`, so that no write puts older
    /// ones over newer.
    generation: u64,
    /// Whether a grant's last use moved since the clients were last taken
    /// to be written.
    unwritten: bool,
    changes: watch::Sender<u64>,
}

/// Where the grants are kept.
struct Store {
    path: Option<PathBuf>,
    written: Mutex<Written>,
}

#[derive(Default)]
struct Written {
    /// [`Held::generation`] of the clients the file holds.
    generation: u64,
    /// The writes of a grant's last use that failed.
    stamps: Repeats,
}

/// The grants' last uses the file does not hold yet, with the clients as
/// they were when taken, to be written off the gate, where no decision
/// waits for the write.
pub struct Uses {
    store: Arc<Store>,
    clients: Clients,
    generation: u64,
}

impl Uses {
    /// Writes the clients as taken, unless the file holds newer ones.
    pub fn write(self) {
        let mut written = self.store.written.lock().expect("grants' file lock");
        if self.generation <= written.generation {
            return;
        }
        match self.store.write(&self.clients) {
            Ok(()) => {
                written.generation = self.generation;
                if let Some(count) = written.stamps.ended() {
                    tracing::warn!(count, "more writes of a grant's last use failed");
                }
            }
            Err(error) if written.stamps.failed() => {
                let path = self.store.file();
                tracing::warn!(%path, %error, "could not write a grant's last use");
            }
            Err(_) => {}
        }
    }
}

impl Store {
    fn write(&self, clients: &Clients) -> io::Result<()> {
        match &self.path {
            Some(path) => crate::private::keep(path, &json(clients)),
            None => Ok(()),
        }
    }

    fn file(&self) -> String {
        self.path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default()
    }
}

impl Held {
    /// Ticks at every change of what [`Held::clients`] answers: a client made
    /// or forgotten, a grant given or withdrawn, or a grant's last use.
    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn changed(&mut self) {
        self.generation += 1;
        self.changes.send_modify(|count| *count += 1);
    }

    /// Whether `client`'s grant on `context` covers `attributes`, of
    /// clients that reach `cluster`, none where that is not known.
    pub(crate) fn covers(
        &self,
        client: ClientId,
        context: &str,
        cluster: Option<ClusterDigest>,
        attributes: &Attributes,
    ) -> bool {
        self.clients
            .get(&client)
            .and_then(|made| made.contexts.get(context))
            .is_some_and(|grant| Some(grant.cluster) == cluster && grant.covers(attributes))
    }

    /// Every client and its grants; refused where the file could not be
    /// read, which holds none.
    pub(crate) fn clients(&self) -> Result<BTreeMap<ClientId, Client>, GrantRefused> {
        self.writable()?;
        Ok(self.clients.clone())
    }

    /// `client` and its grants, none where Twigo made no such client;
    /// refused where the file could not be read, which holds none.
    pub(crate) fn client(&self, client: ClientId) -> Result<Option<Client>, GrantRefused> {
        self.writable()?;
        Ok(self.clients.get(&client).cloned())
    }

    /// Notes that `client`'s grant on `context` let a request through at
    /// `now`, where the use it noted last is [`USE`] old, for [`Held::uses`]
    /// to write.
    pub(crate) fn used(&mut self, client: ClientId, context: &str, now: Timestamp) {
        let grant = self
            .clients
            .get_mut(&client)
            .and_then(|made| made.contexts.get_mut(context));
        let Some(grant) = grant else {
            return;
        };
        if grant
            .used
            .is_some_and(|used| now.duration_since(used) < USE)
        {
            return;
        }
        grant.used = Some(now);
        self.unwritten = true;
        self.changed();
    }

    /// The last uses noted since the clients were last taken to be written,
    /// none where there are none.
    pub(crate) fn uses(&mut self) -> Option<Uses> {
        if !std::mem::take(&mut self.unwritten) {
            return None;
        }
        Some(Uses {
            store: Arc::clone(&self.store),
            clients: self.clients.clone(),
            generation: self.generation,
        })
    }

    /// Makes a client the person named `label`, at `made`, once the file
    /// holds it.
    pub(crate) fn make(&mut self, label: &str, made: Timestamp) -> Result<ClientId, GrantRefused> {
        let client = ClientId::mint();
        let mut next = self.clients.clone();
        let contexts = BTreeMap::new();
        let label = label.to_owned();
        next.insert(
            client,
            Client {
                label,
                made,
                contexts,
            },
        );
        self.save(&next, self.generation + 1)?;
        self.clients = next;
        self.changed();
        Ok(client)
    }

    /// Gives `client` a grant on `context`, in place of one it had there,
    /// once the file holds it; says the client's label and the grant.
    pub(crate) fn give(
        &mut self,
        client: ClientId,
        context: &str,
        cluster: ClusterDigest,
        namespaces: Namespaces,
        logs: bool,
    ) -> Result<(String, Grant), GrantRefused> {
        self.writable()?;
        let mut next = self.clients.clone();
        let made = next
            .get_mut(&client)
            .ok_or(GrantRefused::NoClient(client))?;
        let grant = Grant {
            cluster,
            namespaces,
            logs,
            used: None,
        };
        made.contexts.insert(context.to_owned(), grant.clone());
        let label = made.label.clone();
        self.save(&next, self.generation + 1)?;
        self.clients = next;
        self.changed();
        Ok((label, grant))
    }

    /// Withdraws `client`'s grant on `context` at once, before any save;
    /// says the client's label and the grant, none where it had none.
    pub(crate) fn withdraw(&mut self, client: ClientId, context: &str) -> Option<(String, Grant)> {
        let made = self.clients.get_mut(&client)?;
        let grant = made.contexts.remove(context)?;
        let label = made.label.clone();
        self.changed();
        Some((label, grant))
    }

    /// Forgets `client` at once, its grants with it, before any save; says
    /// what it was, none where there was no such client.
    pub(crate) fn forget(&mut self, client: ClientId) -> Option<Client> {
        let forgotten = self.clients.remove(&client)?;
        self.changed();
        Some(forgotten)
    }

    /// Writes what it holds, as a withdrawal or a client forgotten left it.
    pub(crate) fn save_held(&self) -> Result<(), GrantRefused> {
        self.save(&self.clients, self.generation)
    }

    /// Writes `clients`, of `generation`, which the policy holds only once
    /// the file holds them; never over a file that could not be read.
    fn save(&self, clients: &Clients, generation: u64) -> Result<(), GrantRefused> {
        self.writable()?;
        let mut written = self.store.written.lock().expect("grants' file lock");
        self.store.write(clients).map_err(|error| {
            let path = self.store.file();
            tracing::error!(%path, %error, "could not save the MCP clients' grants");
            GrantRefused::Unsaved(path, error.kind())
        })?;
        written.generation = generation;
        Ok(())
    }

    fn writable(&self) -> Result<(), GrantRefused> {
        match self.unreadable {
            true => Err(GrantRefused::Unreadable(self.store.file())),
            false => Ok(()),
        }
    }
}

fn parse(bytes: &[u8]) -> Result<Clients, String> {
    let unread = |error: serde_json::Error| unparsed(&error, "Twigo's grants file");
    let Version { version } = serde_json::from_slice(bytes).map_err(unread)?;
    if version != VERSION {
        return Err("it is of a version this Twigo does not know".to_owned());
    }
    let File { clients, .. } = serde_json::from_slice(bytes).map_err(unread)?;
    Ok(clients)
}

fn json(clients: &Clients) -> Vec<u8> {
    serde_json::to_vec_pretty(&File {
        version: VERSION,
        clients: clients.clone(),
    })
    .expect("maps of strings, digests and times serialize to JSON")
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEPT: &str = include_str!("../tests/kept/grants.json");

    #[test]
    fn the_kept_grants_read_to_their_clients_and_write_back_to_their_bytes() {
        let clients = parse(KEPT.as_bytes()).unwrap();
        let time = |text: &str| text.parse::<Timestamp>().unwrap();
        let claude: ClientId = "0123456789abcdef0123456789abcdef".parse().unwrap();
        let cursor: ClientId = "fedcba9876543210fedcba9876543210".parse().unwrap();
        assert_eq!(
            clients.keys().copied().collect::<Vec<_>>(),
            [claude, cursor]
        );

        let made = &clients[&claude];
        assert_eq!(made.label, "Claude Code");
        assert_eq!(made.made, time("2026-12-04T09:00:00Z"));
        let dev = Grant {
            cluster: ClusterDigest::of(
                "https://127.0.0.1:6443 trusting 00112233445566778899aabbccddeeff",
            ),
            namespaces: Namespaces::All,
            logs: true,
            used: Some(time("2026-12-04T09:30:00Z")),
        };
        let stage = Grant {
            cluster: ClusterDigest::of(
                "https://stage.example:443 as api.stage.example trusting the system's roots",
            ),
            namespaces: Namespaces::Only(["shop", "web"].map(str::to_owned).into()),
            logs: false,
            used: None,
        };
        let contexts = BTreeMap::from([
            ("kind-dev".to_owned(), dev),
            ("kind-stage".to_owned(), stage),
        ]);
        assert_eq!(made.contexts, contexts);
        let made = &clients[&cursor];
        assert_eq!(
            (made.label.as_str(), made.made, made.contexts.len()),
            ("Cursor", time("2026-12-04T10:00:00Z"), 0)
        );

        assert_eq!(String::from_utf8(json(&clients)).unwrap(), KEPT);
    }

    #[test]
    fn a_grant_s_use_is_noted_at_most_once_a_minute_and_written_by_what_takes_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grants.json");
        let mut held = Grants::read(&path).open();
        let start: Timestamp = "2026-12-04T09:00:00Z".parse().unwrap();
        let client = held.make("an agent", start).unwrap();
        held.give(
            client,
            "kind-a",
            ClusterDigest::of("a"),
            Namespaces::All,
            false,
        )
        .unwrap();
        let written = || {
            let clients = parse(&std::fs::read(&path).unwrap()).unwrap();
            clients[&client].contexts["kind-a"].used
        };
        let after = |seconds| {
            start
                .checked_add(SignedDuration::from_secs(seconds))
                .unwrap()
        };

        let mut used = |context, at| {
            held.used(client, context, at);
            held.uses()
        };

        assert_eq!(written(), None);
        let uses = used("kind-a", start).expect("a use to write");
        assert_eq!(written(), None, "noted, not written");
        uses.write();
        assert_eq!(written(), Some(start));
        assert!(used("kind-a", after(59)).is_none());
        used("kind-a", after(60)).unwrap().write();
        assert_eq!(written(), Some(after(60)));
        assert!(used("kind-b", after(200)).is_none());
    }
}
