//! The store of extensions (ARCHITECTURE 5.3): those its index offers, read at most once an
//! hour, and `extensions.json`, those the person installed, each with its text, logo and examples
//! as the index gave them.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use http::Uri;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use tokio::time::Instant;
use twigo_extension::Extension;
use twigo_extension::index::{Entry, Index};
use twigo_ipc::{ErrorCode, IpcError};
use twigo_kube::client::ProxyEnv;
use twigo_kube::client::https::{self, HttpsError};
use twigo_log::Repeats;

use super::Given;

const INDEX: &str = "https://twigo.github.io/extensions/index.json";

/// How long a read of the index holds.
const FRESH: Duration = Duration::from_secs(60 * 60);

/// Bumped when the file's shape changes; a file of another version is set aside, and nothing of
/// the store is installed.
const VERSION: u32 = 1;

/// An extension the person installed.
#[derive(Clone)]
pub(super) struct Installed {
    pub(super) entry: Arc<Entry>,
    pub(super) given: Given,
}

/// An extension of the index that this Twigo can read.
pub(super) struct Offer {
    pub(super) entry: Arc<Entry>,
    pub(super) extension: Arc<Extension>,
}

#[derive(Serialize, Deserialize)]
struct Kept<E> {
    version: u32,
    extensions: Vec<E>,
}

/// What `extensions.json` holds, by name; nothing where there is none.
pub(super) fn installed(path: &Path) -> BTreeMap<String, Installed> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return BTreeMap::new(),
        Err(error) => return set_aside(path, &error),
    };
    let kept = match serde_json::from_slice::<Kept<Entry>>(&bytes) {
        Ok(kept) if kept.version == VERSION => kept,
        Ok(kept) => return set_aside(path, &format!("version {}", kept.version)),
        Err(error) => return set_aside(path, &error),
    };
    kept.extensions
        .into_iter()
        .map(|entry| {
            let name = entry.name.clone();
            let given = Extension::read(&name, &entry.extension).map(Arc::new);
            if let Err(fault) = &given {
                tracing::warn!(object = %name, at = fault.at.as_deref(), "refused an installed extension");
            }
            let entry = Arc::new(entry);
            (name, Installed { entry, given })
        })
        .collect()
}

/// Writes `installed` whole; what could not be written is not installed.
pub(super) fn save(path: &Path, installed: &BTreeMap<String, Installed>) -> Result<(), IpcError> {
    let json = serde_json::to_vec_pretty(&Kept {
        version: VERSION,
        extensions: installed.values().map(|held| &*held.entry).collect(),
    })
    .expect("the installed extensions serialize");
    twigo_policy::write_private(path, &json).map_err(|error| {
        tracing::error!(path = %path.display(), %error, "could not save the installed extensions");
        IpcError::new(
            ErrorCode::ExtensionsUnsaved,
            format!("Twigo could not save the installed extensions: {error}"),
        )
    })
}

fn set_aside(path: &Path, reason: &dyn std::fmt::Display) -> BTreeMap<String, Installed> {
    crate::kept::set_aside(
        path,
        reason,
        IpcError::new(
            ErrorCode::ExtensionsSetAside,
            "Twigo could not read the list of extensions you installed, so none of them is in use: install them again",
        ),
    );
    BTreeMap::new()
}

/// Where the index is read from, and when it last was.
#[derive(Default)]
pub(super) struct Reader {
    /// In place of [`INDEX`], in development and in tests.
    url: OnceLock<String>,
    /// Held across a read, so that a second caller waits for it and finds it fresh.
    last: Mutex<Last>,
}

#[derive(Default)]
struct Last {
    at: Option<Instant>,
    failures: Repeats,
}

impl Reader {
    pub(super) fn replace(&self, url: String) {
        self.url
            .set(url)
            .expect("the index's address is replaced once");
    }

    /// Hands `offer` the extensions of the index, unless it was read within the hour.
    pub(super) async fn read(
        &self,
        env: &ProxyEnv,
        offer: impl FnOnce(BTreeMap<String, Offer>),
    ) -> Result<(), IpcError> {
        let mut last = self.last.lock().await;
        if last.at.is_some_and(|at| at.elapsed() < FRESH) {
            return Ok(());
        }
        let url = self.url.get().map_or(INDEX, String::as_str);
        match offers(url, env).await {
            Ok(offered) => {
                offer(offered);
                last.at = Some(Instant::now());
                if let Some(followed) = last.failures.ended() {
                    tracing::info!(url, followed, "the store of extensions is read again");
                }
                Ok(())
            }
            Err(why) => {
                if last.failures.failed() {
                    tracing::warn!(url, why, "could not read the store of extensions");
                }
                Err(IpcError::new(
                    ErrorCode::ExtensionsUnreachable,
                    format!("Twigo could not read the store of extensions: {why}"),
                ))
            }
        }
    }
}

/// The extensions of the index at `url`, or why there are none, in words that a person can act on
/// and a log may hold.
async fn offers(url: &str, env: &ProxyEnv) -> Result<BTreeMap<String, Offer>, String> {
    let uri: Uri = url.parse().map_err(|_| format!("{url} is not a URL"))?;
    let body = https::get(&uri, env).await.map_err(|error| match error {
        // Its own words quote the login shell's variable, password and all.
        HttpsError::Proxy(_) => "the proxy your login shell names cannot be used".to_owned(),
        error => error.to_string(),
    })?;
    twigo_panic::blocking(move || offered(&body)).await
}

fn offered(body: &[u8]) -> Result<BTreeMap<String, Offer>, String> {
    let index: Index = serde_json::from_slice(body).map_err(|error| {
        format!(
            "it answered with no index that this Twigo reads (line {}, column {})",
            error.line(),
            error.column()
        )
    })?;
    let offers = index.extensions.into_iter().filter_map(|entry| {
        match Extension::read(&entry.name, &entry.extension) {
            Ok(extension) => {
                let offer = Offer {
                    extension: Arc::new(extension),
                    entry: Arc::new(entry),
                };
                Some((offer.entry.name.clone(), offer))
            }
            Err(fault) => {
                tracing::debug!(object = %entry.name, at = fault.at.as_deref(), "an extension of the store needs a newer Twigo");
                None
            }
        }
    });
    Ok(offers.collect())
}
