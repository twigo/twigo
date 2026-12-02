//! What a logs session follows (ARCHITECTURE 4.6): a pod, or the pods a
//! workload controls, a Deployment's through its ReplicaSets and a
//! CronJob's through its Jobs.

use twigo_ipc::{ErrorCode, IpcError, LogTarget};
use twigo_kinds::{Kind, Resource};

use crate::pods::Target;

/// Refuses the kinds that have no pods of their own to follow: a logs tab
/// follows every kind whose pods are reached.
pub fn target(target: &LogTarget) -> Result<Target, IpcError> {
    let gvr = &target.gvr;
    let resource = Resource::new(gvr.clone(), true);
    let reach = twigo_kinds::by_plural(&gvr.group, &gvr.resource)
        .and_then(Kind::reach)
        .ok_or_else(|| {
            IpcError::new(
                ErrorCode::LogsUnsupportedTarget,
                format!(
                    "{} has no logs: a logs tab follows a pod, or the pods of a workload",
                    resource.name()
                ),
            )
        })?;
    if target.namespace.is_empty() {
        return Err(IpcError::new(
            ErrorCode::InternalRequest,
            format!("{} names no namespace", target.name),
        ));
    }
    Ok(Target::new(
        reach,
        resource,
        target.namespace.clone(),
        target.name.clone(),
    ))
}

#[cfg(test)]
mod tests {
    use twigo_ipc::Gvr;
    use twigo_kinds::{
        CRON_JOBS, DAEMON_SETS, DEPLOYMENTS, JOBS, PODS, REPLICA_SETS, STATEFUL_SETS,
    };

    use super::*;

    fn target(group: &str, resource: &str) -> Result<Target, IpcError> {
        super::target(&LogTarget {
            space: "kind-test".to_owned(),
            gvr: Gvr {
                group: group.to_owned(),
                version: "v1".to_owned(),
                resource: resource.to_owned(),
            },
            namespace: "shop".to_owned(),
            name: "api".to_owned(),
        })
    }

    #[test]
    fn a_pod_or_a_workload_has_logs() {
        for kind in [
            PODS,
            DEPLOYMENTS,
            REPLICA_SETS,
            STATEFUL_SETS,
            DAEMON_SETS,
            JOBS,
            CRON_JOBS,
        ] {
            assert!(target(kind.group, kind.plural).is_ok(), "{}", kind.plural);
        }
        let refused = target("", "services").unwrap_err();
        assert_eq!(refused.code, ErrorCode::LogsUnsupportedTarget);
        assert!(target("apps", "pods").is_err());
    }

    #[test]
    fn a_target_without_a_namespace_is_refused() {
        let refused = super::target(&LogTarget {
            space: "kind-test".to_owned(),
            gvr: Gvr {
                group: String::new(),
                version: "v1".to_owned(),
                resource: "pods".to_owned(),
            },
            namespace: String::new(),
            name: "api".to_owned(),
        })
        .unwrap_err();
        assert_eq!(refused.code, ErrorCode::InternalRequest);
    }
}
