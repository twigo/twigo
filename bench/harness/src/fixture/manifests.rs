//! The objects of a shape, as the bodies that are applied.

use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::core::v1::{Namespace, ServiceAccount};
use k8s_openapi::api::rbac::v1::{ClusterRole, ClusterRoleBinding, RoleBinding};
use kube::Resource;
use kube::api::ApiResource;
use serde_json::{Value, json};

use super::shape::{Shape, Tier, Workload, namespace_name};
use super::{CHURN_LABEL, FIXTURE_LABEL};

pub const READERS_NAMESPACE: &str = "bench-readers";
const NAMESPACES_ROLE: &str = "bench-readers-namespaces";
const COMPONENTS: [&str; 5] = ["api", "worker", "web", "cache", "queue"];
const PARTS: [&str; 4] = ["storefront", "billing", "search", "platform"];
const ENVS: [&str; 3] = ["prod", "staging", "dev"];

pub struct Object {
    pub resource: ApiResource,
    pub namespace: Option<String>,
    pub name: String,
    pub body: Value,
}

/// The objects of `shape`, in stages that are applied one after the other: the namespaces, then
/// what goes in them.
pub fn stages(shape: &Shape) -> [Vec<Object>; 2] {
    let namespaces = (0..super::shape::NAMESPACES)
        .map(|index| {
            let name = namespace_name(index);
            let labels =
                json!({ FIXTURE_LABEL: "true", "bench.twigo.io/tier": Tier::of(index).name() });
            object::<Namespace>(None, &name, json!({ "metadata": { "labels": labels } }))
        })
        .chain([object::<Namespace>(None, READERS_NAMESPACE, json!({}))])
        .collect();
    let mut inside: Vec<Object> = shape
        .readers
        .iter()
        .map(|reader| object::<ServiceAccount>(Some(READERS_NAMESPACE), &reader.name, json!({})))
        .collect();
    inside.push(object::<ClusterRole>(
        None,
        NAMESPACES_ROLE,
        json!({ "rules": [{ "apiGroups": [""], "resources": ["namespaces"], "verbs": ["get", "list", "watch"] }] }),
    ));
    inside.push(object::<ClusterRoleBinding>(
        None,
        NAMESPACES_ROLE,
        json!({
            "roleRef": { "apiGroup": "rbac.authorization.k8s.io", "kind": "ClusterRole", "name": NAMESPACES_ROLE },
            "subjects": shape.readers.iter().map(|reader| subject(&reader.name)).collect::<Vec<_>>(),
        }),
    ));
    let widest = shape
        .readers
        .last()
        .map_or(&[][..], |reader| &reader.namespaces);
    inside.extend(widest.iter().map(|&namespace| {
        let subjects: Vec<Value> = shape
            .readers
            .iter()
            .filter(|reader| reader.namespaces.contains(&namespace))
            .map(|reader| subject(&reader.name))
            .collect();
        object::<RoleBinding>(
            Some(&namespace_name(namespace)),
            "bench-readers",
            json!({
                "roleRef": { "apiGroup": "rbac.authorization.k8s.io", "kind": "ClusterRole", "name": "view" },
                "subjects": subjects,
            }),
        )
    }));
    inside.extend(shape.workloads.iter().map(deployment));
    [namespaces, inside]
}

fn subject(reader: &str) -> Value {
    json!({ "kind": "ServiceAccount", "name": reader, "namespace": READERS_NAMESPACE })
}

/// A Deployment whose template is the same at every size, so that resizing the cluster changes
/// replicas and nothing else, and no pod is replaced.
fn deployment(workload: &Workload) -> Object {
    let namespace = namespace_name(workload.namespace);
    let place = workload.ordinal;
    let mut labels = json!({
        "app.kubernetes.io/name": workload.name,
        "app.kubernetes.io/instance": namespace,
        "app.kubernetes.io/version": format!("1.{}.{}", place % 12, place % 5),
        "app.kubernetes.io/component": COMPONENTS[place % COMPONENTS.len()],
        "app.kubernetes.io/part-of": PARTS[place % PARTS.len()],
        "app.kubernetes.io/managed-by": "twigo-bench",
        "bench.twigo.io/tier": Tier::of(workload.namespace).name(),
        "team": format!("team-{}", place % 9),
        "env": ENVS[place % ENVS.len()],
        FIXTURE_LABEL: "true",
    });
    if workload.hot {
        labels[CHURN_LABEL] = json!("true");
    }
    object::<Deployment>(
        Some(&namespace),
        &workload.name,
        json!({
            "metadata": { "labels": { FIXTURE_LABEL: "true" } },
            "spec": {
                "replicas": workload.replicas,
                "selector": { "matchLabels": { "app.kubernetes.io/name": workload.name } },
                "template": {
                    "metadata": {
                        "labels": labels,
                        "annotations": {
                            "kwok.x-k8s.io/usage-cpu": format!("{}m", (place % 97 + 1) * 10),
                            "kwok.x-k8s.io/usage-memory": format!("{}Mi", (place * 7) % 211 + 16),
                        },
                    },
                    "spec": {
                        "nodeSelector": { "type": "kwok" },
                        "tolerations": [{ "key": "kwok.x-k8s.io/node", "operator": "Exists", "effect": "NoSchedule" }],
                        "containers": [{ "name": "app", "image": "fake-image" }],
                    },
                },
            },
        }),
    )
}

fn object<K: Resource<DynamicType = ()>>(
    namespace: Option<&str>,
    name: &str,
    mut fields: Value,
) -> Object {
    let resource = ApiResource::erase::<K>(&());
    fields["apiVersion"] = json!(resource.api_version);
    fields["kind"] = json!(resource.kind);
    fields["metadata"]["name"] = json!(name);
    if let Some(namespace) = namespace {
        fields["metadata"]["namespace"] = json!(namespace);
    }
    Object {
        resource,
        namespace: namespace.map(str::to_owned),
        name: name.to_owned(),
        body: fields,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};

    use super::*;

    fn deployments(pods: u32) -> BTreeMap<(String, String), Object> {
        let [_, inside] = stages(&Shape::new(pods).unwrap());
        inside
            .into_iter()
            .filter(|object| object.resource.kind == "Deployment")
            .map(|object| {
                (
                    (object.namespace.clone().unwrap(), object.name.clone()),
                    object,
                )
            })
            .collect()
    }

    #[test]
    fn resizing_leaves_every_template_and_selector_as_it_was() {
        let (small, large) = (deployments(20_000), deployments(50_000));
        assert!(small.len() > 5_000);
        for (key, object) in &small {
            let other = &large[key];
            assert_eq!(
                object.body["spec"]["template"], other.body["spec"]["template"],
                "{key:?}"
            );
            assert_eq!(
                object.body["spec"]["selector"],
                other.body["spec"]["selector"]
            );
        }
    }

    #[test]
    fn every_pod_carries_the_fixture_label_and_the_hot_ones_the_churn_label() {
        for ((_, name), object) in deployments(50_000) {
            let labels = &object.body["spec"]["template"]["metadata"]["labels"];
            assert_eq!(labels[FIXTURE_LABEL], "true", "{name}");
            assert_eq!(
                labels[CHURN_LABEL] == "true",
                name.starts_with("hot-"),
                "{name}"
            );
        }
    }

    #[test]
    fn a_selector_matches_its_template_and_the_container_is_app() {
        for (_, object) in deployments(50_000) {
            let spec = &object.body["spec"];
            let labels = &spec["template"]["metadata"]["labels"];
            for (key, value) in spec["selector"]["matchLabels"].as_object().unwrap() {
                assert_eq!(&labels[key], value);
            }
            assert_eq!(spec["template"]["spec"]["containers"][0]["name"], "app");
            assert_eq!(spec["template"]["spec"]["nodeSelector"]["type"], "kwok");
        }
    }

    #[test]
    fn selectors_do_not_overlap_within_a_namespace() {
        let mut seen = HashSet::new();
        for ((namespace, _), object) in deployments(50_000) {
            let selector = object.body["spec"]["selector"]["matchLabels"].to_string();
            assert!(seen.insert((namespace, selector)));
        }
    }

    #[test]
    fn deployments_differ_in_the_usage_their_pods_report() {
        let usage: HashSet<String> = deployments(50_000)
            .values()
            .map(|object| object.body["spec"]["template"]["metadata"]["annotations"].to_string())
            .collect();
        assert!(usage.len() > 500, "{} distinct", usage.len());
    }

    #[test]
    fn the_namespaces_are_400_and_the_readers_one_more() {
        let [namespaces, _] = stages(&Shape::new(5_000).unwrap());
        let names: Vec<&str> = namespaces
            .iter()
            .map(|object| object.name.as_str())
            .collect();
        assert_eq!(names.len(), 401);
        assert_eq!(names[0], "scale-000");
        assert_eq!(names[399], "scale-399");
        assert_eq!(names[400], "bench-readers");
    }

    #[test]
    fn a_role_binding_names_the_readers_whose_set_holds_its_namespace() {
        let shape = Shape::new(5_000).unwrap();
        let [_, inside] = stages(&shape);
        let bindings: Vec<&Object> = inside
            .iter()
            .filter(|o| o.resource.kind == "RoleBinding")
            .collect();
        assert_eq!(bindings.len(), 300);
        for binding in bindings {
            let namespace = binding.namespace.as_deref().unwrap();
            let named: Vec<&str> = binding.body["subjects"]
                .as_array()
                .unwrap()
                .iter()
                .map(|subject| subject["name"].as_str().unwrap())
                .collect();
            let holding: Vec<&str> = shape
                .readers
                .iter()
                .filter(|reader| {
                    reader
                        .namespaces
                        .iter()
                        .any(|&ns| namespace_name(ns) == namespace)
                })
                .map(|reader| reader.name.as_str())
                .collect();
            assert_eq!(named, holding, "{namespace}");
            assert_eq!(binding.body["roleRef"]["name"], "view");
        }
    }
}
