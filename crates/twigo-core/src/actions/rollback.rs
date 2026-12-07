//! Rolls a Deployment, a StatefulSet or a DaemonSet back to one of its
//! revisions, as `kubectl rollout undo --to-revision` does.

use twigo_ipc::{
    CompareWorkloadRevisions, ComparedTemplates, ErrorCode, History, IpcError, PreviewId,
    RollbackPreviewed, RollbackRequest, WorkloadRef,
};

use crate::bus::{PlanCx, Planned};
use crate::{Core, Window};

pub(crate) async fn revisions(_: &Core, _: WorkloadRef) -> Result<History, IpcError> {
    Err(not_yet())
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
