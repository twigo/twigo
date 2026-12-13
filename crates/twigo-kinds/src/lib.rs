//! What Twigo knows of Kubernetes' resources whatever the cluster: the
//! kinds it names, what their controllers make and how their pods are
//! reached, a resource and the paths of its collections and objects, what a
//! pod's status says, what a managedFields entry says of a write, and
//! resource quantities. Pure, as `twigo-describe` is: no I/O, and no tokio.

pub mod managed;
pub mod pod;
pub mod quantity;
mod resource;

use serde_json::Value;

pub use resource::{Resource, Scope, is_segment, segment};

/// The group and version of an object's `apiVersion`, the core group empty.
pub fn group_version(object: &Value) -> (&str, &str) {
    split_api_version(object["apiVersion"].as_str().unwrap_or_default())
}

/// The group and version of an `apiVersion`, the core group empty.
pub fn split_api_version(api_version: &str) -> (&str, &str) {
    api_version.split_once('/').unwrap_or(("", api_version))
}

/// A kind as the API serves it, and what its controller makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Kind {
    /// Empty for the core group.
    pub group: &'static str,
    pub version: &'static str,
    /// Its resource, such as `pods`.
    pub plural: &'static str,
    pub kind: &'static str,
    pub namespaced: bool,
    /// What its controller makes in its namespace, owner references
    /// pointing back at it.
    pub makes: &'static [Kind],
    /// What its controller makes that is its own only once its retention
    /// policy deletes them with it: a StatefulSet's claims, which the
    /// Related tab leaves out and a delete counts.
    pub retention: &'static [Kind],
}

/// How the pods of a kind are reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// The target is the pod.
    Pod,
    /// Its pods are the ones it controls.
    Owns,
    /// Its pods are those of the objects of this kind it controls.
    Through(&'static Kind),
}

impl Kind {
    pub fn resource(&self) -> Resource {
        Resource {
            group: self.group.to_owned(),
            version: self.version.to_owned(),
            resource: self.plural.to_owned(),
            namespaced: self.namespaced,
        }
    }

    /// How its pods are reached, from what it makes; None for a kind that
    /// makes no pods, not even through what it makes.
    pub fn reach(&self) -> Option<Reach> {
        if *self == PODS {
            Some(Reach::Pod)
        } else if self.makes.contains(&PODS) {
            Some(Reach::Owns)
        } else {
            self.makes
                .iter()
                .find(|made| made.makes.contains(&PODS))
                .map(Reach::Through)
        }
    }

    /// What goes with an object of it that is deleted, as far as its
    /// controller made it: what it makes, then what its retention policy
    /// deletes with it.
    pub fn deleted_with(&self) -> impl Iterator<Item = &'static Kind> + use<> {
        self.makes.iter().chain(self.retention)
    }

    /// Whether a Deployment's controller numbers it, in the annotation [`REVISION`]: a
    /// Deployment's ReplicaSets.
    pub fn numbered(&self) -> bool {
        DEPLOYMENTS.makes.contains(self)
    }
}

/// The annotation a Deployment's controller numbers its ReplicaSets' revisions by.
pub const REVISION: &str = "deployment.kubernetes.io/revision";

pub const PODS: Kind = Kind {
    group: "",
    version: "v1",
    plural: "pods",
    kind: "Pod",
    namespaced: true,
    makes: &[],
    retention: &[],
};
pub const SERVICES: Kind = Kind {
    group: "",
    version: "v1",
    plural: "services",
    kind: "Service",
    namespaced: true,
    makes: &[ENDPOINT_SLICES],
    retention: &[],
};
pub const DEPLOYMENTS: Kind = Kind {
    group: "apps",
    version: "v1",
    plural: "deployments",
    kind: "Deployment",
    namespaced: true,
    makes: &[REPLICA_SETS],
    retention: &[],
};
pub const REPLICA_SETS: Kind = Kind {
    group: "apps",
    version: "v1",
    plural: "replicasets",
    kind: "ReplicaSet",
    namespaced: true,
    makes: &[PODS],
    retention: &[],
};
pub const STATEFUL_SETS: Kind = Kind {
    group: "apps",
    version: "v1",
    plural: "statefulsets",
    kind: "StatefulSet",
    namespaced: true,
    makes: &[PODS, CONTROLLER_REVISIONS],
    retention: &[PERSISTENT_VOLUME_CLAIMS],
};
pub const DAEMON_SETS: Kind = Kind {
    group: "apps",
    version: "v1",
    plural: "daemonsets",
    kind: "DaemonSet",
    namespaced: true,
    makes: &[PODS, CONTROLLER_REVISIONS],
    retention: &[],
};
pub const JOBS: Kind = Kind {
    group: "batch",
    version: "v1",
    plural: "jobs",
    kind: "Job",
    namespaced: true,
    makes: &[PODS],
    retention: &[],
};
pub const CRON_JOBS: Kind = Kind {
    group: "batch",
    version: "v1",
    plural: "cronjobs",
    kind: "CronJob",
    namespaced: true,
    makes: &[JOBS],
    retention: &[],
};
pub const CONTROLLER_REVISIONS: Kind = Kind {
    group: "apps",
    version: "v1",
    plural: "controllerrevisions",
    kind: "ControllerRevision",
    namespaced: true,
    makes: &[],
    retention: &[],
};
pub const PERSISTENT_VOLUME_CLAIMS: Kind = Kind {
    group: "",
    version: "v1",
    plural: "persistentvolumeclaims",
    kind: "PersistentVolumeClaim",
    namespaced: true,
    makes: &[],
    retention: &[],
};
pub const ENDPOINT_SLICES: Kind = Kind {
    group: "discovery.k8s.io",
    version: "v1",
    plural: "endpointslices",
    kind: "EndpointSlice",
    namespaced: true,
    makes: &[],
    retention: &[],
};
pub const NODES: Kind = Kind {
    group: "",
    version: "v1",
    plural: "nodes",
    kind: "Node",
    namespaced: false,
    makes: &[],
    retention: &[],
};
pub const NAMESPACES: Kind = Kind {
    group: "",
    version: "v1",
    plural: "namespaces",
    kind: "Namespace",
    namespaced: false,
    makes: &[],
    retention: &[],
};
pub const SECRETS: Kind = Kind {
    group: "",
    version: "v1",
    plural: "secrets",
    kind: "Secret",
    namespaced: true,
    makes: &[],
    retention: &[],
};
pub const EVENTS: Kind = Kind {
    group: "events.k8s.io",
    version: "v1",
    plural: "events",
    kind: "Event",
    namespaced: true,
    makes: &[],
    retention: &[],
};
pub const LEASES: Kind = Kind {
    group: "coordination.k8s.io",
    version: "v1",
    plural: "leases",
    kind: "Lease",
    namespaced: true,
    makes: &[],
    retention: &[],
};
pub const RESOURCE_SLICES: Kind = Kind {
    group: "resource.k8s.io",
    version: "v1",
    plural: "resourceslices",
    kind: "ResourceSlice",
    namespaced: false,
    makes: &[],
    retention: &[],
};
pub const CUSTOM_RESOURCE_DEFINITIONS: Kind = Kind {
    group: "apiextensions.k8s.io",
    version: "v1",
    plural: "customresourcedefinitions",
    kind: "CustomResourceDefinition",
    namespaced: false,
    makes: &[],
    retention: &[],
};
pub const API_SERVICES: Kind = Kind {
    group: "apiregistration.k8s.io",
    version: "v1",
    plural: "apiservices",
    kind: "APIService",
    namespaced: false,
    makes: &[],
    retention: &[],
};

pub const KINDS: &[Kind] = &[
    PODS,
    SERVICES,
    DEPLOYMENTS,
    REPLICA_SETS,
    STATEFUL_SETS,
    DAEMON_SETS,
    JOBS,
    CRON_JOBS,
    CONTROLLER_REVISIONS,
    PERSISTENT_VOLUME_CLAIMS,
    ENDPOINT_SLICES,
    NODES,
    NAMESPACES,
    SECRETS,
    EVENTS,
    LEASES,
    RESOURCE_SLICES,
    CUSTOM_RESOURCE_DEFINITIONS,
    API_SERVICES,
];

/// The kind of `group`'s resource `plural`.
pub fn by_plural(group: &str, plural: &str) -> Option<&'static Kind> {
    KINDS
        .iter()
        .find(|kind| kind.group == group && kind.plural == plural)
}

/// The kind `kind` of `group`.
pub fn by_kind(group: &str, kind: &str) -> Option<&'static Kind> {
    KINDS
        .iter()
        .find(|known| known.group == group && known.kind == kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    type Made = (&'static str, &'static str, &'static str, &'static str, bool);

    const POD: Made = ("", "v1", "pods", "Pod", true);
    const REPLICA_SET: Made = ("apps", "v1", "replicasets", "ReplicaSet", true);
    const REVISION: Made = (
        "apps",
        "v1",
        "controllerrevisions",
        "ControllerRevision",
        true,
    );
    const CLAIM: Made = (
        "",
        "v1",
        "persistentvolumeclaims",
        "PersistentVolumeClaim",
        true,
    );
    const JOB: Made = ("batch", "v1", "jobs", "Job", true);
    const SLICE: Made = (
        "discovery.k8s.io",
        "v1",
        "endpointslices",
        "EndpointSlice",
        true,
    );

    type Answered = (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static [Made],
        &'static [Made],
    );

    const ANSWERED: &[Answered] = &[
        ("", "pods", "Pod", "pod", &[], &[]),
        ("", "services", "Service", "", &[SLICE], &[SLICE]),
        (
            "apps",
            "deployments",
            "Deployment",
            "through apps v1 replicasets",
            &[REPLICA_SET],
            &[REPLICA_SET],
        ),
        ("apps", "replicasets", "ReplicaSet", "owns", &[POD], &[POD]),
        (
            "apps",
            "statefulsets",
            "StatefulSet",
            "owns",
            &[POD, REVISION],
            &[POD, REVISION, CLAIM],
        ),
        (
            "apps",
            "daemonsets",
            "DaemonSet",
            "owns",
            &[POD, REVISION],
            &[POD, REVISION],
        ),
        ("batch", "jobs", "Job", "owns", &[POD], &[POD]),
        (
            "batch",
            "cronjobs",
            "CronJob",
            "through batch v1 jobs",
            &[JOB],
            &[JOB],
        ),
        (
            "apps",
            "controllerrevisions",
            "ControllerRevision",
            "",
            &[],
            &[],
        ),
        (
            "",
            "persistentvolumeclaims",
            "PersistentVolumeClaim",
            "",
            &[],
            &[],
        ),
        (
            "discovery.k8s.io",
            "endpointslices",
            "EndpointSlice",
            "",
            &[],
            &[],
        ),
    ];

    fn answers(group: &str, plural: &str, kind: &str) -> (String, Vec<Made>, Vec<Made>) {
        let of_plural = by_plural(group, plural);
        let reach = match of_plural.and_then(Kind::reach) {
            None => String::new(),
            Some(Reach::Pod) => "pod".to_owned(),
            Some(Reach::Owns) => "owns".to_owned(),
            Some(Reach::Through(made)) => {
                format!("through {} {} {}", made.group, made.version, made.plural)
            }
        };
        let made = |kind: &Kind| {
            (
                kind.group,
                kind.version,
                kind.plural,
                kind.kind,
                kind.namespaced,
            )
        };
        let related = by_kind(group, kind)
            .map_or(&[][..], |known| known.makes)
            .iter()
            .map(made)
            .collect();
        let deleted = of_plural
            .into_iter()
            .flat_map(Kind::deleted_with)
            .map(made)
            .collect();
        (reach, related, deleted)
    }

    #[test]
    fn logs_forwards_the_related_tab_and_a_delete_answer_as_their_own_tables_did() {
        for &(group, plural, kind, reach, related, deleted) in ANSWERED {
            assert_eq!(
                by_plural(group, plural).map(|known| known.kind),
                Some(kind),
                "{plural}"
            );
            assert_eq!(
                answers(group, plural, kind),
                (reach.to_owned(), related.to_vec(), deleted.to_vec()),
                "{plural}"
            );
        }
        let unnamed = KINDS
            .iter()
            .map(|known| (known.group, known.plural, known.kind))
            .filter(|&(group, plural, _)| {
                !ANSWERED
                    .iter()
                    .any(|answered| answered.0 == group && answered.1 == plural)
            })
            .chain([
                ("", "configmaps", "ConfigMap"),
                ("apps", "pods", "Pod"),
                ("example.io", "widgets", "Widget"),
                ("example.io", "deployments", "Deployment"),
                ("example.io", "services", "Service"),
            ]);
        for (group, plural, kind) in unnamed {
            assert_eq!(
                answers(group, plural, kind),
                (String::new(), Vec::new(), Vec::new()),
                "{plural}"
            );
        }
    }

    #[test]
    fn only_what_a_deployment_makes_is_numbered() {
        let numbered: Vec<&str> = KINDS
            .iter()
            .filter(|known| known.numbered())
            .map(|known| known.kind)
            .collect();
        assert_eq!(numbered, ["ReplicaSet"]);
    }
}
