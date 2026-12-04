//! Helm releases as a kind an MCP client lists, gets and asks `access`
//! about, `releases.helm.sh` as the window names them: read from the
//! Secrets Helm keeps them in with the client's own clients, which let each
//! read of them through once the grant covers it, and answered masked as the
//! release's editor masks them.

use std::collections::BTreeMap;

use futures::{StreamExt, TryStreamExt, stream};
use serde_json::{Value, json};
use twigo_cache::meta::MetaDecoder;
use twigo_cache::once;
use twigo_cache::request::{Collection, Format, Selectors};
use twigo_helm::{Placed, Stored, Summary};
use twigo_ipc::mcp::{AccessCheck, ListRow};
use twigo_ipc::{Access, ErrorCode, IpcError, Resource};
use twigo_kinds::{SECRETS, Scope};

use super::{Agent, Reach, invalid};
use crate::helm::fetch::{self, AT_ONCE, Failed};
use crate::helm::{OWNER, UNREADABLE, releases};

/// As a release's object names its kind.
const KIND: &str = "Release";

/// A release's columns, in the order of its cells.
pub(super) const COLUMNS: [&str; 6] = [
    "Revision",
    "Status",
    "Chart",
    "Chart Version",
    "App Version",
    "Updated",
];

/// The kind as the kinds a context serves list it.
pub(super) fn served() -> Resource {
    Resource {
        gvr: releases(),
        kind: KIND.to_owned(),
        singular: "release".to_owned(),
        short_names: Vec::new(),
        namespaced: true,
        subresources: Vec::new(),
    }
}

/// Whether `resource` is the Helm releases.
pub(super) fn are(resource: &twigo_kinds::Resource) -> bool {
    let releases = releases();
    resource.group == releases.group && resource.resource == releases.resource
}

/// What a call that reads no release answers when asked about one.
pub(super) fn refused(tool: &str) -> IpcError {
    invalid(format!(
        "{tool} reads no Helm release: list and get read them"
    ))
}

/// What `check` of the releases asks of RBAC: the `list` and `get` of
/// Secrets in its namespace, by which the core reads releases.
pub(super) fn needs(check: &AccessCheck) -> Result<Vec<Access>, IpcError> {
    if !matches!(check.verb.as_str(), "get" | "list") {
        return Err(invalid(
            "an agent only gets and lists Helm releases: ask access about get or list",
        ));
    }
    if check.name.is_some() || check.subresource.is_some() {
        return Err(invalid(
            "reading a Helm release lists and gets the Secrets of its namespace, which access \
             asks about with no name or subresource",
        ));
    }
    let secrets = SECRETS.resource();
    Ok(["list", "get"]
        .map(|verb| Access {
            verb: verb.to_owned(),
            group: secrets.group.clone(),
            resource: secrets.resource.clone(),
            subresource: None,
            name: None,
        })
        .into())
}

/// The newest revision of a release: its Secret's name and the revision
/// its labels say, none where they say none.
struct Newest {
    secret: String,
    revision: Option<u32>,
}

impl Agent {
    /// The releases in `scopes`, the first `limit` by namespace and name,
    /// each as its newest revision says it, and whether more were left.
    pub(super) async fn releases(
        &self,
        reach: &Reach,
        scopes: &[Scope],
        limit: usize,
    ) -> Result<(Vec<ListRow>, bool), IpcError> {
        let mut newest = BTreeMap::new();
        for scope in scopes {
            for (namespace, name, revision) in self.stored(reach, scope, None).await? {
                let key = (namespace, name.release);
                let wanted = Newest {
                    secret: name.secret,
                    revision,
                };
                match newest.get(&key) {
                    Some(Newest { revision: held, .. }) if *held >= revision => {}
                    _ => {
                        newest.insert(key, wanted);
                    }
                }
            }
        }
        let cut = newest.len() > limit;
        let rows = stream::iter(newest.into_iter().take(limit))
            .map(|((namespace, release), newest)| async move {
                let summary = self
                    .revision(reach, &namespace, &newest.secret, twigo_helm::summary)
                    .await?;
                Ok::<_, IpcError>(ListRow {
                    namespace: Some(namespace),
                    name: release,
                    cells: cells(newest.revision, summary.as_ref()),
                    object: None,
                })
            })
            .buffered(AT_ONCE)
            .try_collect()
            .await?;
        Ok((rows, cut))
    }

    /// The release `name` of `namespace` as its newest revision holds it:
    /// its notes scrubbed of its Secrets' values and its own, its values
    /// with every string and number masked, and of its manifest only what
    /// it makes, each by its kind, namespace and name, and only where the
    /// grant reads, as a chart may render any value into any object; and how
    /// many values it masked. `served` says where each object lives.
    pub(super) async fn release(
        &self,
        reach: &Reach,
        served: &[Resource],
        namespace: &str,
        name: &str,
    ) -> Result<(Value, usize), IpcError> {
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(invalid(format!("{name} can be no Helm release's name")));
        }
        let scope = Scope::Namespace(namespace.to_owned());
        let newest = self
            .stored(reach, &scope, Some(name))
            .await?
            .into_iter()
            .max_by_key(|(_, _, revision)| *revision)
            .ok_or_else(|| {
                IpcError::new(
                    ErrorCode::ServerNotFound,
                    format!("Helm release {name} not found in {namespace}"),
                )
            })?;
        let (_, stored, _) = newest;
        let page = self
            .revision(reach, namespace, &stored.secret, twigo_helm::page)
            .await??;
        let summary = page.summary();
        let values: Value =
            serde_json::from_str(&page.values().user).expect("masked values are JSON");
        let objects: Vec<Value> = page
            .placed(served)
            .into_iter()
            .filter(|placed| reach.grant.namespaces().read(placed.namespace))
            .map(|Placed { head, namespace }| {
                json!({
                    "apiVersion": head.api_version,
                    "kind": head.kind,
                    "namespace": namespace,
                    "name": head.name,
                })
            })
            .collect();
        let object = json!({
            "apiVersion": format!("{}/{}", releases().group, releases().version),
            "kind": KIND,
            "metadata": {"name": name, "namespace": namespace},
            "revision": summary.revision(),
            "status": summary.status().word(),
            "chart": summary.chart_name(),
            "chartVersion": summary.chart_version(),
            "appVersion": summary.app_version(),
            "updated": summary.last_deployed().map(|at| at.to_string()),
            "notes": page.notes_without_values().text,
            "values": values,
            "objects": objects,
        });
        Ok((object, masks(&values)))
    }

    /// Each Secret Helm keeps a revision in, in `scope`, of the release
    /// `release` where given: its namespace, the release and Secret it
    /// names, and the revision its labels say. A Secret without Helm's
    /// labels is a release of its own, named as the Secret, as the
    /// window's list shows it.
    async fn stored(
        &self,
        reach: &Reach,
        scope: &Scope,
        release: Option<&str>,
    ) -> Result<Vec<(String, Named, Option<u32>)>, IpcError> {
        let secrets = SECRETS.resource();
        let path = secrets.path(scope);
        let clients = self.clients_for(reach, &secrets, &path)?;
        let label = match release {
            Some(release) => format!("{OWNER},name={release}"),
            None => OWNER.to_owned(),
        };
        let selectors = Selectors {
            field: None,
            label: Some(label),
        };
        let collection = Collection {
            path: &path,
            format: Format::Metadata,
            selectors: &selectors,
        };
        let read = once::paged(&clients, &collection, &mut MetaDecoder, usize::MAX).await?;
        Ok(read
            .items
            .into_iter()
            .map(|row| {
                let meta = row.meta;
                let secret = meta.name.to_string();
                let revision = meta
                    .label("version")
                    .and_then(|version| version.parse().ok());
                let release = match (meta.label("name"), revision) {
                    (Some(name), Some(_)) => name.to_owned(),
                    _ => secret.clone(),
                };
                let namespace = meta.namespace.as_deref().unwrap_or_default().to_owned();
                (namespace, Named { release, secret }, revision)
            })
            .collect())
    }

    /// The revision the Secret `secret` of `namespace` holds, read by
    /// `decode`; the reason it cannot be read where its Secret is gone or
    /// holds no release Twigo reads.
    async fn revision<T: Send + 'static>(
        &self,
        reach: &Reach,
        namespace: &str,
        secret: &str,
        decode: fn(&Stored<'_>) -> Result<T, IpcError>,
    ) -> Result<Result<T, IpcError>, IpcError> {
        let secrets = SECRETS.resource();
        let path = secrets.object_path(Some(namespace), secret)?;
        let clients = self.clients_for(reach, &secrets, &path)?;
        match fetch::decoded_with(&clients, namespace, secret, decode).await {
            Ok(read) => Ok(Ok(read)),
            Err(Failed::Read(error)) => Ok(Err(error)),
            Err(Failed::Request(error, _)) => Err(error),
        }
    }
}

/// What a Secret of a release names.
struct Named {
    release: String,
    secret: String,
}

/// A release's cells, in the order of [`COLUMNS`]: what its newest
/// revision says, else its revision and that it cannot be read.
fn cells(revision: Option<u32>, summary: Result<&Summary, &IpcError>) -> Vec<Value> {
    let Ok(summary) = summary else {
        let mut cells = vec![json!(revision), json!(UNREADABLE)];
        cells.resize(COLUMNS.len(), Value::Null);
        return cells;
    };
    vec![
        json!(summary.revision()),
        json!(summary.status().word()),
        json!(summary.chart_name()),
        json!(summary.chart_version()),
        json!(summary.app_version()),
        json!(summary.last_deployed().map(|at| at.to_string())),
    ]
}

/// How many masks `values` holds.
fn masks(values: &Value) -> usize {
    match values {
        Value::String(text) => usize::from(twigo_redact::is_mask(text)),
        Value::Array(items) => items.iter().map(masks).sum(),
        Value::Object(map) => map.values().map(masks).sum(),
        _ => 0,
    }
}
