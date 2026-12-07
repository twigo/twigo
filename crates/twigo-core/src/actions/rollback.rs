//! Rolls a Deployment, a StatefulSet or a DaemonSet back to one of its
//! revisions, as `kubectl rollout undo --to-revision` does.

use serde_json::Value;
use twigo_cache::object::ObjectDecoder;
use twigo_cache::once::{self, Here};
use twigo_cache::request::{Collection, Format, Selectors};
use twigo_describe::revisions;
use twigo_ipc::{
    CompareWorkloadRevisions, ComparedTemplates, ErrorCode, History, IpcError, PreviewId,
    ResourceRef, RollbackPreviewed, RollbackRequest, WorkloadRef,
};
use twigo_kinds::Scope;
use twigo_kube::client::Clients;

use super::{Target, decoded, get};
use crate::bus::{PlanCx, Planned};
use crate::{Core, Window};

/// A workload's revisions, read once with the UI's clients as the History
/// view follows them; a list the cluster refuses is the history's problem.
pub(crate) async fn revisions(core: &Core, request: WorkloadRef) -> Result<History, IpcError> {
    let WorkloadRef { space, target } = request;
    let target = workload(core, &space, target)?;
    let clients = core
        .clients(&target.context)
        .await
        .map_err(|error| IpcError::from(&error))?;
    let object = get(&clients, &target.path).await?;
    Ok(match listed(&clients, &object).await {
        Ok(objects) => History {
            revisions: revisions::revisions(&object, &objects),
            problem: None,
        },
        Err(problem) => History {
            revisions: Vec::new(),
            problem: Some(problem),
        },
    })
}

/// The workload a rollback acts on, of a kind that has revisions.
fn workload(core: &Core, space: &str, target: ResourceRef) -> Result<Target, IpcError> {
    let target = Target::of(core, space, target)?;
    if !target.is("apps", &["deployments", "statefulsets", "daemonsets"]) {
        return Err(IpcError::new(
            ErrorCode::ActionUnsupportedKind,
            "Twigo rolls back deployments, stateful sets and daemon sets",
        ));
    }
    Ok(target)
}

/// The objects a workload's revisions are among, read once.
async fn listed(clients: &Clients, workload: &Value) -> Result<Vec<Value>, IpcError> {
    let Some(need) = revisions::source(workload) else {
        return Ok(Vec::new());
    };
    let scope = need.namespace.map_or(Scope::Cluster, Scope::Namespace);
    let path = need.resource.path(&scope);
    let selectors = Selectors {
        field: need.field_selector,
        label: need.label_selector,
    };
    let collection = Collection {
        path: &path,
        format: Format::Object,
        selectors: &selectors,
    };
    let mut decoder = ObjectDecoder::new();
    let read = once::paged_in(clients, &collection, &mut decoder, usize::MAX, &Here).await?;
    read.items
        .iter()
        .map(|object| decoded(object.json.get()))
        .collect()
}

pub(crate) async fn compare(
    _: &Core,
    _: CompareWorkloadRevisions,
) -> Result<ComparedTemplates, IpcError> {
    Err(not_yet())
}

pub(crate) async fn preview(
    _: &Core,
    _: &Window,
    _: RollbackRequest,
) -> Result<RollbackPreviewed, IpcError> {
    Err(not_yet())
}

pub(crate) async fn plan(_: &mut PlanCx<'_>, _: String, _: PreviewId) -> Result<Planned, IpcError> {
    Err(not_yet())
}

// @todo: remove this answer once each function above reads revisions or rolls back.
fn not_yet() -> IpcError {
    IpcError::new(
        ErrorCode::ActionUnsupportedKind,
        "Twigo cannot roll back yet",
    )
}
