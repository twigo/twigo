//! What an agent opens in Twigo's window (ARCHITECTURE 4.3, 6.4): what its
//! editor reads, which the agent's grant must cover, and the page told to
//! open it, which writes the editor's address.

use http::Request;
use twigo_ipc::{Gvr, IpcError, ListFilters, Opening};
use twigo_kinds::{Resource, Scope, segment};
use twigo_policy::Attributes;

use crate::Core;
use crate::helm::releases;

impl Core {
    /// Shows `opening` of `context` in Twigo's window for the agent of the
    /// client the person named `label`, in the context's space, which it
    /// opens if the person has none open: in the page that had the focus last,
    /// else in one other page; whether a page heard it. With no page to hear
    /// it nothing changes, no space opened.
    /// [`crate::Agent::open`] checks first that the agent's grant covers what
    /// the editor reads.
    pub(crate) async fn show(
        &self,
        context: &str,
        opening: &Opening,
        label: &str,
    ) -> Result<bool, IpcError> {
        self.listed(context).await?;
        let focused = self.pages.focused();
        let open = || {
            self.agents.open(focused.as_ref(), label, opening, || {
                self.state.open_space(context)
            })
        };
        Ok(self.opening_spaces(open).await)
    }
}

/// What the editor of `opening` reads, each as the request an agent's read
/// would send; refused where a name can be no part of a request's path.
pub(crate) fn reads(opening: &Opening) -> Result<Vec<Attributes>, IpcError> {
    Ok(match opening {
        Opening::Object {
            gvr,
            namespace,
            name,
        } => {
            let resource = Resource::new(gvr.clone(), namespace.is_some());
            vec![read_of(&resource.object_path(namespace.as_deref(), name)?)?]
        }
        Opening::List { gvr, filters } => tables(gvr, filters)?,
        Opening::Logs {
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
        Opening::Helm {
            namespace, name, ..
        } => {
            let resource = Resource::new(releases(), true);
            vec![read_of(&resource.object_path(Some(namespace), name)?)?]
        }
        Opening::HelmList(filters) => tables(&releases(), filters)?,
        // What the agent's own diff read, under the grant, to make it.
        Opening::Draft { .. } => Vec::new(),
    })
}

/// The lists a table of `gvr` reads: one in each of its namespaces, else one
/// of the whole cluster.
fn tables(gvr: &Gvr, filters: &ListFilters) -> Result<Vec<Attributes>, IpcError> {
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
