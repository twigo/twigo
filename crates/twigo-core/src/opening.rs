//! What an agent opens in Twigo's window (ARCHITECTURE 4.3, 6.4): the editor
//! address that shows it, written as the table of kinds writes one
//! (`packages/kube/src/uri.ts`), which `packages/protocol/src/address-cases.json`
//! holds both to, and what the editor reads, which the agent's grant must
//! cover.

use std::collections::BTreeSet;

use http::Request;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use twigo_ipc::mcp::Health;
use twigo_ipc::{Gvr, IpcError};
use twigo_kinds::{Resource, Scope, segment};
use twigo_policy::Attributes;

use crate::Core;
use crate::helm::releases;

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

impl Core {
    /// Shows `target` of `context` in Twigo's window for the agent of the
    /// client the person named `label`, in the context's space, which it
    /// opens if the person has none: in the page that had the focus last,
    /// else in one other page; whether a page heard it. With no page to hear
    /// it nothing changes, no space opened.
    /// [`crate::Agent::open`] checks first that the agent's grant covers what
    /// the editor reads.
    pub(crate) async fn show(
        &self,
        context: &str,
        target: &Target,
        label: &str,
    ) -> Result<bool, IpcError> {
        self.listed(context).await?;
        let focused = self.pages.focused();
        Ok(self.agents.open(focused.as_ref(), label, || {
            let space = self.state.open_space(context);
            let address = target.address(&space.id);
            (space, address)
        }))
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
        Ok(match self {
            Target::Object {
                gvr,
                namespace,
                name,
            } => {
                let resource = Resource::new(gvr.clone(), namespace.is_some());
                vec![read_of(&resource.object_path(namespace.as_deref(), name)?)?]
            }
            Target::List { gvr, filters } => tables(gvr, filters)?,
            Target::Logs {
                gvr,
                namespace,
                name,
            } => {
                let object = Resource::new(gvr.clone(), true).object_path(Some(namespace), name)?;
                let logs = if gvr.group.is_empty() && gvr.resource == "pods" {
                    read_of(&format!("{object}/log"))?
                } else {
                    Attributes::action("get", "pods", Some("log"), Some(namespace), None)
                };
                vec![read_of(&object)?, logs]
            }
            Target::Helm {
                namespace, name, ..
            } => {
                let resource = Resource::new(releases(), true);
                vec![read_of(&resource.object_path(Some(namespace), name)?)?]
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
    scopes
        .iter()
        .map(|scope| read_of(&resource.path(scope)))
        .collect()
}

/// A `get` of `path`, as the gate weighs it; refused, as `internal.request`,
/// where `path` is longer than a URI holds.
pub(crate) fn read_of(path: &str) -> Result<Attributes, IpcError> {
    Request::get(path)
        .body(())
        .map(|request| Attributes::of(&request))
        .map_err(|error| twigo_kube::errors::request(&kube::Error::HttpError(error)))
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
