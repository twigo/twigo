//! What an agent opens in Twigo's window (ARCHITECTURE 4.3, 6.4): the editor
//! address that shows it, written as the table of kinds writes one
//! (`packages/kube/src/uri.ts`), which `packages/protocol/src/address-cases.json`
//! holds both to, and what the editor reads, which the agent's grant must
//! cover.

use std::collections::BTreeSet;
use std::fmt;

use http::Method;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use twigo_ipc::{BlockReason, Blocked, Gvr, IpcError};
use twigo_kinds::{Resource, Scope, segment};
use twigo_policy::{Attributes, ClientId};

use crate::Core;

/// What `encodeURIComponent` keeps as it is, as the webview writes each part
/// of an address's path with it.
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

/// What an agent opens in Twigo's window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// One object, in no namespace where `namespace` is none.
    Object {
        gvr: Gvr,
        namespace: Option<String>,
        name: String,
    },
    /// A kind's table.
    List { gvr: Gvr, filters: Filters },
    /// The logs of a pod, or of a workload's pods.
    Logs {
        gvr: Gvr,
        namespace: String,
        name: String,
    },
    /// One Helm release, at `revision`, else its latest.
    Helm {
        namespace: String,
        name: String,
        revision: Option<u32>,
    },
    /// The Helm releases, as a table.
    HelmList(Filters),
}

/// What a table shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filters {
    /// Every namespace where empty.
    pub namespaces: BTreeSet<String>,
    /// The rows whose text holds it.
    pub text: Option<String>,
    /// A label selector, as kubectl's `-l`.
    pub labels: Option<String>,
    pub health: Option<Health>,
}

/// The rows of a table a health filter keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Ok,
    Warn,
    Error,
}

/// What became of what an agent opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// A page of Twigo's window opens it.
    Opened,
    /// No page of Twigo's window heard it.
    NoWindow,
}

impl fmt::Display for Opened {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Opened::Opened => "opened",
            Opened::NoWindow => "no Twigo window is open",
        })
    }
}

impl Core {
    /// Opens what the MCP client `client` read on `context` in Twigo's
    /// window, in the context's space, which it opens if the person has none:
    /// in the page that had the focus last, else in one other page. Refused
    /// as a read of the client's would be where its grant does not cover
    /// what the editor reads, so an agent learns by it nothing it may not
    /// read.
    pub async fn agent_open(
        &self,
        client: ClientId,
        context: &str,
        target: &Target,
    ) -> Result<Opened, IpcError> {
        let reads = target.reads()?;
        let access = self.policy.access(context);
        let refused = |attributes: &Attributes| {
            IpcError::from(Blocked {
                context: context.to_owned(),
                mode: access.mode,
                source: access.source.clone(),
                class: attributes.class,
                reason: BlockReason::NoGrant,
                verb: attributes.verb.clone(),
                target: attributes.target(),
            })
        };
        let grant = self
            .policy
            .clients()
            .ok()
            .and_then(|mut clients| clients.remove(&client))
            .and_then(|held| held.contexts().get(context).cloned());
        let reached = match grant {
            Some(_) => {
                let clients = self.clients(context).await;
                Some(
                    clients
                        .map_err(|error| IpcError::from(&error))?
                        .cluster()
                        .digest(),
                )
            }
            None => None,
        };
        let Some(grant) = grant.filter(|grant| Some(grant.cluster()) == reached) else {
            self.agent_asked(client, context);
            return Err(refused(&reads[0]));
        };
        if let Some(outside) = reads.iter().find(|read| !grant.covers(read)) {
            return Err(refused(outside));
        }
        let space = self.space_open(context).await?;
        let address = target.address(&space.id);
        let focused = self.pages.focused();
        Ok(if self.agents.open(focused.as_ref(), space, address) {
            Opened::Opened
        } else {
            Opened::NoWindow
        })
    }
}

/// The Helm releases, as the window names them as a kind.
fn releases() -> Gvr {
    Gvr {
        group: "helm.sh".to_owned(),
        version: "v1".to_owned(),
        resource: "releases".to_owned(),
    }
}

impl Target {
    /// Its editor's address in the space `space`.
    pub fn address(&self, space: &str) -> String {
        let (kind, path, query) = match self {
            Target::Object {
                gvr,
                namespace,
                name,
            } => {
                let mut path = vec![&*gvr.group, &gvr.version, &gvr.resource];
                path.extend(namespace.as_deref());
                path.push(name);
                ("object", path, Vec::new())
            }
            Target::List { gvr, filters } => {
                let path = [&*gvr.group, &gvr.version, &gvr.resource]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect();
                ("list", path, filters.query())
            }
            Target::Logs {
                gvr,
                namespace,
                name,
            } => (
                "logs",
                vec![&*gvr.group, &gvr.version, &gvr.resource, namespace, name],
                Vec::new(),
            ),
            Target::Helm {
                namespace,
                name,
                revision,
            } => (
                "helm",
                vec![&**namespace, name],
                revision
                    .iter()
                    .map(|revision| ("revision", revision.to_string()))
                    .collect(),
            ),
            Target::HelmList(filters) => ("helm-list", Vec::new(), filters.query()),
        };
        let path: Vec<String> = std::iter::once(kind)
            .chain(path)
            .map(|part| utf8_percent_encode(part, COMPONENT).to_string())
            .collect();
        let mut address = format!(
            "twigo://{}/{}",
            utf8_percent_encode(space, COMPONENT),
            path.join("/")
        );
        if !query.is_empty() {
            let mut search = form_urlencoded::Serializer::new(String::new());
            search.extend_pairs(query);
            address.push('?');
            address.push_str(&search.finish());
        }
        address
    }

    /// What its editor reads, each as the request an agent's read would
    /// send; refused where a name can be no part of a request's path.
    pub(crate) fn reads(&self) -> Result<Vec<Attributes>, IpcError> {
        let get = |path: String| Attributes::request(Method::GET, &path);
        Ok(match self {
            Target::Object {
                gvr,
                namespace,
                name,
            } => {
                let resource = Resource::new(gvr.clone(), namespace.is_some());
                vec![get(resource.object_path(namespace.as_deref(), name)?)]
            }
            Target::List { gvr, filters } => tables(gvr, filters)?,
            Target::Logs {
                gvr,
                namespace,
                name,
            } => {
                let object = Resource::new(gvr.clone(), true).object_path(Some(namespace), name)?;
                let logs = if gvr.group.is_empty() && gvr.resource == "pods" {
                    get(format!("{object}/log"))
                } else {
                    Attributes::action("get", "pods", Some("log"), Some(namespace), None)
                };
                vec![get(object), logs]
            }
            Target::Helm {
                namespace, name, ..
            } => {
                let resource = Resource::new(releases(), true);
                vec![get(resource.object_path(Some(namespace), name)?)]
            }
            Target::HelmList(filters) => tables(&releases(), filters)?,
        })
    }
}

/// The lists a table of `gvr` reads: one in each of its namespaces, else one
/// of the whole cluster.
fn tables(gvr: &Gvr, filters: &Filters) -> Result<Vec<Attributes>, IpcError> {
    let resource = Resource::new(gvr.clone(), true);
    resource.check()?;
    let scopes: Vec<Scope> = if filters.namespaces.is_empty() {
        vec![Scope::Cluster]
    } else {
        filters
            .namespaces
            .iter()
            .map(|namespace| {
                segment(namespace)?;
                Ok(Scope::Namespace(namespace.clone()))
            })
            .collect::<Result<_, IpcError>>()?
    };
    Ok(scopes
        .iter()
        .map(|scope| Attributes::request(Method::GET, &resource.path(scope)))
        .collect())
}

impl Filters {
    /// Its query, as the table of kinds writes a list's: `ns`, `q`, `l` and
    /// `h`, each only where it is set.
    fn query(&self) -> Vec<(&'static str, String)> {
        let mut query = Vec::new();
        if !self.namespaces.is_empty() {
            let names: Vec<&str> = self.namespaces.iter().map(String::as_str).collect();
            query.push(("ns", names.join(",")));
        }
        let text = [("q", &self.text), ("l", &self.labels)];
        for (key, value) in text {
            if let Some(value) = value.as_ref().filter(|value| !value.is_empty()) {
                query.push((key, value.clone()));
            }
        }
        if let Some(health) = self.health {
            let health = match health {
                Health::Ok => "ok",
                Health::Warn => "warn",
                Health::Error => "error",
            };
            query.push(("h", health.to_owned()));
        }
        query
    }
}
