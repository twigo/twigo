//! What an open pod or node uses (ARCHITECTURE 3.6, 4.3): the figures the
//! Metrics API gave for it, against what the pod's spec requests and limits,
//! or the node allocates.

use jiff::Timestamp;
use serde_json::Value;
use twigo_ipc::{ContainerUsage, Measure, MetricsState, Usage};
use twigo_kinds::quantity::Quantity;

const DECLARED: [&str; 3] = ["initContainers", "containers", "ephemeralContainers"];
const RUNNING: [&str; 3] = [
    "initContainerStatuses",
    "containerStatuses",
    "ephemeralContainerStatuses",
];

/// What the Metrics API measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    Pod,
    Node,
}

/// What the Metrics API measured of one pod or node, in nanocores and bytes.
#[derive(Debug, Clone)]
pub struct Figures<'a> {
    /// When it was measured.
    pub sampled: Option<Timestamp>,
    /// A pod's is the sum over its containers.
    pub cpu: i64,
    pub memory: i64,
    /// A pod's containers, none for a node.
    pub containers: Vec<Used<'a>>,
}

/// What one container of a pod used.
#[derive(Debug, Clone)]
pub struct Used<'a> {
    pub name: &'a str,
    pub cpu: i64,
    pub memory: i64,
}

/// A pod without figures uses nothing known, which is no zero.
pub fn usage(
    subject: Subject,
    object: &Value,
    figures: Option<&Figures<'_>>,
    state: MetricsState,
) -> Usage {
    let (cpu, memory, containers) = match subject {
        Subject::Pod => pod(object, figures, state == MetricsState::Ready),
        Subject::Node => node(object, figures),
    };
    Usage {
        state,
        waiting: false,
        sampled: figures
            .and_then(|figures| figures.sampled)
            .map(|sampled| sampled.to_string()),
        cpu,
        memory,
        containers,
    }
}

/// What an open object is told once its context stops serving its resource: no figures.
pub fn absent() -> Usage {
    Usage {
        state: MetricsState::Absent,
        waiting: false,
        sampled: None,
        cpu: Measure::default(),
        memory: Measure::default(),
        containers: Vec::new(),
    }
}

fn nanocores(quantity: Quantity) -> Option<i64> {
    i64::try_from(quantity.nano()).ok()
}

fn bytes(quantity: Quantity) -> Option<i64> {
    i64::try_from(quantity.value()).ok()
}

fn quantity(from: &Value, class: &str, resource: &str) -> Option<Quantity> {
    Quantity::parse(from[class][resource].as_str()?)
}

fn node(object: &Value, figures: Option<&Figures<'_>>) -> (Measure, Measure, Vec<ContainerUsage>) {
    let allocatable = |resource| quantity(&object["status"], "allocatable", resource);
    (
        Measure {
            used: figures.map(|figures| figures.cpu),
            allocatable: allocatable("cpu").and_then(nanocores),
            ..Measure::default()
        },
        Measure {
            used: figures.map(|figures| figures.memory),
            allocatable: allocatable("memory").and_then(bytes),
            ..Measure::default()
        },
        Vec::new(),
    )
}

fn declared(object: &Value) -> Vec<&Value> {
    DECLARED
        .iter()
        .flat_map(|list| object["spec"][list].as_array().into_iter().flatten())
        .collect()
}

/// The order the Metrics API lists a pod's containers in: the spec's, and those it lacks last, by name.
fn order(declared: &[&Value], name: &str) -> (usize, String) {
    let position = declared
        .iter()
        .position(|declared| declared["name"] == name)
        .unwrap_or(declared.len());
    (position, name.to_owned())
}

fn container(declared: &[&Value], name: &str, used: Option<(i64, i64)>) -> ContainerUsage {
    let from = declared.iter().find(|declared| declared["name"] == name);
    let measure = |used: Option<i64>, resource: &str, read: fn(Quantity) -> Option<i64>| Measure {
        used,
        request: from
            .and_then(|from| quantity(&from["resources"], "requests", resource))
            .and_then(read),
        limit: from
            .and_then(|from| quantity(&from["resources"], "limits", resource))
            .and_then(read),
        allocatable: None,
    };
    ContainerUsage {
        name: name.to_owned(),
        cpu: measure(used.map(|(cpu, _)| cpu), "cpu", nanocores),
        memory: measure(used.map(|(_, memory)| memory), "memory", bytes),
    }
}

/// The containers that run by the pod's own status, in the order the Metrics API lists them. The
/// kubelet's resource metrics hold only running containers, so it lists these.
fn running<'a>(object: &'a Value, declared: &[&Value]) -> Vec<&'a str> {
    let mut running: Vec<&str> = RUNNING
        .iter()
        .flat_map(|list| object["status"][list].as_array().into_iter().flatten())
        .filter(|status| status["state"]["running"].is_object())
        .filter_map(|status| status["name"].as_str())
        .collect();
    running.sort_by_key(|name| order(declared, name));
    running
}

/// The pod's request and limit are sums only where every container counted in its usage has
/// one, since a sum over some would put the pod's whole usage against part of what it may use.
/// A ready usage lists every container that runs, with no figure for one the sample lacks, as
/// metrics-server leaves out a pod while any of its containers has no earlier point, one that
/// has just started or restarted (v0.9.1,
/// [`GetMetrics`](https://github.com/kubernetes-sigs/metrics-server/blob/v0.9.1/pkg/storage/pod.go#L65-L97)).
fn pod(
    object: &Value,
    figures: Option<&Figures<'_>>,
    ready: bool,
) -> (Measure, Measure, Vec<ContainerUsage>) {
    let declared = declared(object);
    let mut listed: Vec<(&str, Option<(i64, i64)>)> = figures
        .into_iter()
        .flat_map(|figures| &figures.containers)
        .map(|used| (used.name, Some((used.cpu, used.memory))))
        .collect();
    if ready {
        for name in running(object, &declared) {
            if !listed.iter().any(|(listed, _)| *listed == name) {
                listed.push((name, None));
            }
        }
    }
    listed.sort_by_key(|(name, _)| order(&declared, name));
    let containers: Vec<ContainerUsage> = listed
        .iter()
        .map(|(name, used)| container(&declared, name, *used))
        .collect();
    let Some(figures) = figures else {
        return (Measure::default(), Measure::default(), containers);
    };
    let total = |used: i64, pick: fn(&ContainerUsage) -> Measure| {
        let sum = |field: fn(&Measure) -> Option<i64>| {
            containers
                .iter()
                .filter(|container| pick(container).used.is_some())
                .try_fold(0i64, |sum, container| {
                    sum.checked_add(field(&pick(container))?)
                })
        };
        Measure {
            used: Some(used),
            request: sum(|measure| measure.request),
            limit: sum(|measure| measure.limit),
            allocatable: None,
        }
    };
    (
        total(figures.cpu, |container| container.cpu),
        total(figures.memory, |container| container.memory),
        containers,
    )
}

/// What a pod or a node is told before the request that serves it has answered once: no figure,
/// and for a pod the containers that run by its own status, in the order the Metrics API lists
/// them, each against its request and limit (ARCHITECTURE 3.6).
pub fn waiting(subject: Subject, object: &Value) -> Usage {
    let containers = match subject {
        Subject::Pod => {
            let declared = declared(object);
            running(object, &declared)
                .into_iter()
                .map(|name| container(&declared, name, None))
                .collect()
        }
        Subject::Node => Vec::new(),
    };
    Usage {
        state: MetricsState::Ready,
        waiting: true,
        sampled: None,
        cpu: Measure::default(),
        memory: Measure::default(),
        containers,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sample<'a>(containers: &[(&'a str, i64, i64)]) -> Figures<'a> {
        Figures {
            sampled: Some("2026-11-13T16:19:28Z".parse().unwrap()),
            cpu: containers.iter().map(|(_, cpu, _)| cpu).sum(),
            memory: containers.iter().map(|(_, _, memory)| memory).sum(),
            containers: containers
                .iter()
                .map(|&(name, cpu, memory)| Used { name, cpu, memory })
                .collect(),
        }
    }

    fn pod_of(spec: serde_json::Value) -> Value {
        json!({ "kind": "Pod", "metadata": { "name": "p" }, "spec": spec })
    }

    #[test]
    fn a_pod_is_its_containers_in_its_own_order_against_what_each_may_use() {
        let pod = pod_of(json!({
            "initContainers": [{
                "name": "sidecar",
                "restartPolicy": "Always",
                "resources": { "requests": { "cpu": "100m", "memory": "64Mi" }, "limits": { "cpu": "200m", "memory": "128Mi" } },
            }],
            "containers": [
                { "name": "web", "resources": { "requests": { "cpu": "1", "memory": "1Gi" }, "limits": { "cpu": "2", "memory": "2Gi" } } },
                { "name": "worker", "resources": { "requests": { "cpu": "500m", "memory": "512Mi" }, "limits": { "cpu": "1", "memory": "1Gi" } } },
            ],
        }));
        let sampled = sample(&[
            ("worker", 3_000_000, 5),
            ("web", 40_000_000, 7),
            ("sidecar", 1, 2),
        ]);
        let usage = usage(Subject::Pod, &pod, Some(&sampled), MetricsState::Ready);
        let names: Vec<&str> = usage.containers.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            ["sidecar", "web", "worker"],
            "the pod's order, sidecars among them"
        );
        assert_eq!(usage.sampled.as_deref(), Some("2026-11-13T16:19:28Z"));
        assert_eq!(
            usage.cpu,
            Measure {
                used: Some(43_000_001),
                request: Some(1_600_000_000),
                limit: Some(3_200_000_000),
                allocatable: None,
            },
            "the sum of the sampled containers, against the sum of theirs"
        );
        assert_eq!(usage.memory.request, Some((64 + 1024 + 512) * 1024 * 1024));
        assert_eq!(usage.containers[1].cpu.request, Some(1_000_000_000));
        assert_eq!(
            usage.containers[1].memory.limit,
            Some(2 * 1024 * 1024 * 1024)
        );
    }

    #[test]
    fn a_pod_with_one_container_lacking_a_limit_has_no_pod_limit() {
        let pod = pod_of(json!({
            "containers": [
                { "name": "a", "resources": { "requests": { "cpu": "1" }, "limits": { "cpu": "2" } } },
                { "name": "b", "resources": { "requests": { "cpu": "1" } } },
            ],
        }));
        let sampled = sample(&[("a", 10, 1), ("b", 20, 1)]);
        let usage = usage(Subject::Pod, &pod, Some(&sampled), MetricsState::Ready);
        assert_eq!(usage.cpu.used, Some(30));
        assert_eq!(usage.cpu.request, Some(2_000_000_000));
        assert_eq!(usage.cpu.limit, None, "a limit that only some have");
        assert_eq!(usage.containers[0].cpu.limit, Some(2_000_000_000));
        assert_eq!(usage.containers[1].cpu.limit, None);
        assert_eq!(usage.memory.request, None, "none has a memory request");
    }

    #[test]
    fn only_the_containers_with_a_sample_count_and_those_the_spec_lacks_come_last() {
        let pod = pod_of(json!({
            "containers": [
                { "name": "a", "resources": { "requests": { "cpu": "1" } } },
                { "name": "idle", "resources": { "requests": { "cpu": "1" } } },
            ],
        }));
        let sampled = sample(&[("ephemeral-debug", 5, 5), ("a", 10, 1)]);
        let usage = usage(Subject::Pod, &pod, Some(&sampled), MetricsState::Ready);
        let names: Vec<&str> = usage.containers.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["a", "ephemeral-debug"]);
        assert_eq!(usage.cpu.used, Some(15), "every sampled container is used");
        assert_eq!(usage.cpu.request, None, "one of them has none");
    }

    #[test]
    fn a_pod_without_a_sample_uses_nothing_known() {
        let pod = pod_of(
            json!({ "containers": [{ "name": "a", "resources": { "requests": { "cpu": "1" } } }] }),
        );
        let usage = usage(Subject::Pod, &pod, None, MetricsState::Ready);
        assert_eq!(usage.state, MetricsState::Ready);
        assert_eq!(usage.sampled, None);
        assert_eq!(usage.cpu, Measure::default());
        assert_eq!(usage.memory, Measure::default());
        assert!(usage.containers.is_empty());
    }

    fn running_pod() -> Value {
        json!({
            "kind": "Pod",
            "metadata": { "name": "p" },
            "spec": { "containers": [
                { "name": "web", "resources": { "requests": { "cpu": "1" }, "limits": { "cpu": "2" } } },
                { "name": "worker", "resources": { "requests": { "cpu": "500m" }, "limits": { "cpu": "1" } } },
                { "name": "idle", "resources": { "requests": { "cpu": "1" } } },
            ] },
            "status": { "containerStatuses": [
                { "name": "worker", "state": { "running": {} } },
                { "name": "web", "state": { "running": {} } },
                { "name": "idle", "state": { "waiting": { "reason": "CrashLoopBackOff" } } },
            ] },
        })
    }

    #[test]
    fn an_answer_without_the_pod_still_lists_the_containers_that_run() {
        let pod = running_pod();
        let usage = usage(Subject::Pod, &pod, None, MetricsState::Ready);
        let rows: Vec<(&str, Option<i64>, Option<i64>)> = usage
            .containers
            .iter()
            .map(|c| (c.name.as_str(), c.cpu.used, c.cpu.request))
            .collect();
        assert_eq!(
            rows,
            [
                ("web", None, Some(1_000_000_000)),
                ("worker", None, Some(500_000_000))
            ],
            "the pod's order, each against its request, none with a figure"
        );
        assert_eq!(usage.cpu, Measure::default());
        assert!(!usage.waiting);
        for state in [
            MetricsState::Unavailable,
            MetricsState::Forbidden,
            MetricsState::Absent,
        ] {
            assert!(
                super::usage(Subject::Pod, &pod, None, state)
                    .containers
                    .is_empty(),
                "{state:?} says no rows"
            );
        }
    }

    #[test]
    fn an_answer_that_lacks_a_running_container_lists_it_without_a_figure() {
        let pod = running_pod();
        let sampled = sample(&[("worker", 3_000_000, 5)]);
        let usage = usage(Subject::Pod, &pod, Some(&sampled), MetricsState::Ready);
        let rows: Vec<(&str, Option<i64>)> = usage
            .containers
            .iter()
            .map(|c| (c.name.as_str(), c.cpu.used))
            .collect();
        assert_eq!(rows, [("web", None), ("worker", Some(3_000_000))]);
        assert_eq!(
            usage.cpu,
            Measure {
                used: Some(3_000_000),
                request: Some(500_000_000),
                limit: Some(1_000_000_000),
                allocatable: None,
            },
            "the pod's figures count the containers that were sampled"
        );
    }

    #[test]
    fn a_node_uses_what_it_allocates_of() {
        let node = json!({
            "kind": "Node",
            "status": { "allocatable": { "cpu": "16", "memory": "16355060Ki" } },
        });
        let sampled = sample(&[]);
        let usage = usage(
            Subject::Node,
            &node,
            Some(&Figures {
                cpu: 277_147_502,
                memory: 2_569_932_800,
                ..sampled
            }),
            MetricsState::Unavailable,
        );
        assert_eq!(usage.state, MetricsState::Unavailable);
        assert_eq!(
            usage.cpu,
            Measure {
                used: Some(277_147_502),
                request: None,
                limit: None,
                allocatable: Some(16_000_000_000),
            }
        );
        assert_eq!(usage.memory.allocatable, Some(16_355_060 * 1024));
        assert!(usage.containers.is_empty());
        let none = super::usage(Subject::Node, &node, None, MetricsState::Ready);
        assert_eq!(none.cpu.used, None);
        assert_eq!(
            none.cpu.allocatable,
            Some(16_000_000_000),
            "known without a sample"
        );
    }
}
