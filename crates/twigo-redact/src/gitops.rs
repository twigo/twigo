//! The Helm values that a controller's object holds, as an MCP client reads
//! them. No list of kinds holds every controller, so an object of a group
//! that is not Kubernetes's own has each field named `values` or
//! `valuesContent` under its `spec` that holds an object or a text masked,
//! which reaches a Flux `HelmRelease`'s `spec.values`, the
//! `spec.valuesContent` of the `HelmChart` and `HelmChartConfig` of k3s's
//! and RKE2's helm-controller
//! ([types.go](https://github.com/k3s-io/helm-controller/blob/v0.16.5/pkg/apis/helm.cattle.io/v1/types.go#L21-L65)),
//! a Crossplane provider-helm `Release`'s `spec.forProvider.values`
//! ([types.go](https://github.com/crossplane-contrib/provider-helm/blob/v0.21.0/apis/release/v1beta1/types.go#L61-L74))
//! and the `helm.values` of a Rancher Fleet `Bundle` or `BundleDeployment`
//! ([bundledeployment_types.go](https://github.com/rancher/fleet/blob/v0.13.0/pkg/apis/fleet.cattle.io/v1alpha1/bundledeployment_types.go#L224-L236)).
//! [`KNOWN`] names what known controllers keep elsewhere. The person's own
//! editor shows them as stored.

use serde_json::Value;

use super::{group, is_mask, mask};

/// The names of the fields that hold Helm values in any controller's `spec`.
const VALUES: [&str; 2] = ["values", "valuesContent"];

/// Where the kinds of one group keep Helm values that [`named`] does not
/// reach, each as a path of field names, `*` for each item of a list.
struct Known {
    group: &'static str,
    kinds: &'static [&'static str],
    /// From the object's root.
    at: &'static [&'static [&'static str]],
    /// From each object named `helm` at any depth, its status's copies
    /// included.
    in_helm: &'static [&'static [&'static str]],
    /// From the object's root, a list of files, each with its `name` and
    /// its `content`, which is masked where [`values_file`] says that the
    /// file holds Helm values; empty where the kind has none.
    files: &'static [&'static str],
}

/// An Argo CD source's `helm` holds `values`, `valuesObject` and each
/// parameter's `value`, which the status copies; a helm-controller
/// `HelmChart` its `spec.set`; a Crossplane `Release` each `value` of
/// `spec.forProvider.set`; a Fleet `helm` its `templateValues`
/// (bundledeployment_types.go above), and a Fleet `Bundle` the files read
/// from its path in `spec.resources`, each by its `name` with its
/// `content`
/// ([bundle_types.go](https://github.com/rancher/fleet/blob/v0.13.0/pkg/apis/fleet.cattle.io/v1alpha1/bundle_types.go#L110-L162)),
/// while a `Content`, which Fleet's agents deploy from, holds all of them
/// in its `content`, as gzipped JSON
/// ([store.go](https://github.com/rancher/fleet/blob/v0.13.0/internal/manifest/store.go#L42-L64)),
/// and is masked whole; a Rancher `App`, which Rancher makes
/// of each Helm release, the release's notes as Helm rendered them
/// ([helm3.go](https://github.com/rancher/rancher/blob/v2.10.0/pkg/catalogv2/helm/helm3.go#L49-L54)),
/// which may print any value and are masked whole, as the App holds no
/// values to scrub them of, while the release itself gives them scrubbed;
/// and a Cluster API add-on provider's `HelmChartProxy` its
/// `spec.valuesTemplate`
/// ([helmchartproxy_types.go](https://github.com/kubernetes-sigs/cluster-api-addon-provider-helm/blob/v0.6.6/api/v1alpha1/helmchartproxy_types.go#L74-L77)).
const KNOWN: [Known; 8] = [
    Known {
        group: "argoproj.io",
        kinds: &["Application", "ApplicationSet"],
        at: &[],
        in_helm: &[
            &["values"],
            &["valuesObject"],
            &["parameters", "*", "value"],
        ],
        files: &[],
    },
    Known {
        group: "helm.cattle.io",
        kinds: &["HelmChart"],
        at: &[&["spec", "set"]],
        in_helm: &[],
        files: &[],
    },
    Known {
        group: "helm.crossplane.io",
        kinds: &["Release"],
        at: &[&["spec", "forProvider", "set", "*", "value"]],
        in_helm: &[],
        files: &[],
    },
    Known {
        group: "fleet.cattle.io",
        kinds: &["Bundle"],
        at: &[],
        in_helm: &[&["templateValues"]],
        files: &["spec", "resources"],
    },
    Known {
        group: "fleet.cattle.io",
        kinds: &["BundleDeployment"],
        at: &[],
        in_helm: &[&["templateValues"]],
        files: &[],
    },
    Known {
        group: "fleet.cattle.io",
        kinds: &["Content"],
        at: &[&["content"]],
        in_helm: &[],
        files: &[],
    },
    Known {
        group: "catalog.cattle.io",
        kinds: &["App"],
        at: &[&["spec", "info", "notes"]],
        in_helm: &[],
        files: &[],
    },
    Known {
        group: "addons.cluster.x-k8s.io",
        kinds: &["HelmChartProxy"],
        at: &[&["spec", "valuesTemplate"]],
        in_helm: &[],
        files: &[],
    },
];

/// Masks the Helm values that `object`, of a group that is not Kubernetes's
/// own, holds, every string and number as a release's values are masked;
/// how many values it masked. A value that already reads as a mask stays as
/// it is and is not counted again.
pub(crate) fn mask_values(object: &mut Value) -> usize {
    let group = group(object);
    let kind = object["kind"].as_str();
    let known = KNOWN.iter().find(|known| {
        group == Some(known.group) && kind.is_some_and(|kind| known.kinds.contains(&kind))
    });
    let mut masked = 0;
    if let Some(known) = known {
        for path in known.at {
            masked += at(object, path);
        }
        masked += helms(object, known.in_helm);
        masked += files(object, known.files);
    }
    if let Some(spec) = object.get_mut("spec") {
        masked += named(spec);
    }
    masked
}

/// Masks each field named as [`VALUES`] are under `value` that holds an
/// object or a text, so that a list of a selector's values stays.
fn named(value: &mut Value) -> usize {
    match value {
        Value::Object(map) => map
            .iter_mut()
            .map(|(key, value)| match value {
                Value::Object(_) | Value::String(_) if VALUES.contains(&key.as_str()) => {
                    leaves(value)
                }
                value => named(value),
            })
            .sum(),
        Value::Array(items) => items.iter_mut().map(named).sum(),
        _ => 0,
    }
}

/// Masks the content of each file that holds Helm values in the list that
/// `path` reaches from `object`.
fn files(object: &mut Value, path: &[&str]) -> usize {
    if path.is_empty() {
        return 0;
    }
    let Some(Value::Array(files)) = path
        .iter()
        .try_fold(object, |value, step| value.get_mut(step))
    else {
        return 0;
    };
    files
        .iter_mut()
        .filter(|file| file["name"].as_str().is_some_and(values_file))
        .map(|file| at(file, &["content"]))
        .sum()
}

/// Whether a file a Fleet bundle carries, named by its path in the bundle,
/// holds Helm values: a `values.yaml`, which Helm reads as the values of the
/// chart whose directory holds it
/// ([load.go](https://github.com/helm/helm/blob/v3.18.4/pkg/chart/loader/load.go#L105-L109)),
/// a subchart's under `charts/` among them
/// ([load.go](https://github.com/helm/helm/blob/v3.18.4/pkg/chart/loader/load.go#L146-L153)),
/// once Fleet makes the files under the chart's directory the chart's
/// ([helm.go](https://github.com/rancher/fleet/blob/v0.13.0/internal/helmdeployer/render/helm.go#L58-L71)),
/// and a `fleet.yaml` or `fleet.yml`, which holds `helm.values`
/// ([fleetyaml.go](https://github.com/rancher/fleet/blob/v0.13.0/internal/fleetyaml/fleetyaml.go#L11-L41)).
/// Fleet leaves only the bundle's own `fleet.yaml` and the files its
/// `helm.valuesFiles` names out of its files, having read their values
/// into `helm.values`
/// ([resources.go](https://github.com/rancher/fleet/blob/v0.13.0/internal/bundlereader/resources.go#L93-L113)).
fn values_file(name: &str) -> bool {
    let file = name.rsplit('/').next().unwrap_or(name);
    matches!(file, "values.yaml" | "fleet.yaml" | "fleet.yml")
}

/// Masks what `path` reaches from `value`.
fn at(value: &mut Value, path: &[&str]) -> usize {
    let Some((step, rest)) = path.split_first() else {
        return leaves(value);
    };
    match (value, *step) {
        (Value::Array(items), "*") => items.iter_mut().map(|item| at(item, rest)).sum(),
        (Value::Object(map), name) => map.get_mut(name).map_or(0, |value| at(value, rest)),
        _ => 0,
    }
}

/// Masks what each of `paths` reaches from each object named `helm` under
/// `value`.
fn helms(value: &mut Value, paths: &[&[&str]]) -> usize {
    if paths.is_empty() {
        return 0;
    }
    match value {
        Value::Object(map) => map
            .iter_mut()
            .map(|(key, value)| {
                if key == "helm" && value.is_object() {
                    paths.iter().map(|path| at(value, path)).sum()
                } else {
                    helms(value, paths)
                }
            })
            .sum(),
        Value::Array(items) => items.iter_mut().map(|item| helms(item, paths)).sum(),
        _ => 0,
    }
}

/// Each string and number under `value` replaced by its size, but a text
/// that already reads as a mask.
fn leaves(value: &mut Value) -> usize {
    let bytes = match value {
        Value::String(text) if is_mask(text) => return 0,
        Value::String(text) => text.len(),
        Value::Number(number) => number.to_string().len(),
        Value::Array(items) => return items.iter_mut().map(leaves).sum(),
        Value::Object(map) => return map.values_mut().map(leaves).sum(),
        Value::Bool(_) | Value::Null => return 0,
    };
    *value = Value::String(mask(bytes as u64));
    1
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{LAST_APPLIED, mask_for_agent};

    #[test]
    fn a_flux_helm_release_s_values_are_masked_and_its_last_applied_dropped() {
        let mut release = json!({
            "apiVersion": "helm.toolkit.fluxcd.io/v2",
            "kind": "HelmRelease",
            "metadata": {
                "name": "db",
                "annotations": { LAST_APPLIED: "{\"spec\":{\"values\":{\"password\":\"hunter22\"}}}", "team": "data" },
            },
            "spec": {
                "interval": "5m",
                "chart": { "spec": { "chart": "postgresql", "version": "16.1.0" } },
                "values": { "auth": { "password": "hunter22", "port": 5432, "tls": false, "ca": null }, "hosts": ["db.local"] },
            },
        });
        assert_eq!(mask_for_agent(&mut release), 3);
        assert_eq!(
            release,
            json!({
                "apiVersion": "helm.toolkit.fluxcd.io/v2",
                "kind": "HelmRelease",
                "metadata": { "name": "db", "annotations": { "team": "data" } },
                "spec": {
                    "interval": "5m",
                    "chart": { "spec": { "chart": "postgresql", "version": "16.1.0" } },
                    "values": { "auth": { "password": "<8 bytes>", "port": "<4 bytes>", "tls": false, "ca": null }, "hosts": ["<8 bytes>"] },
                },
            })
        );
        assert_eq!(mask_for_agent(&mut release.clone()), 0);
    }

    #[test]
    fn an_argo_application_s_helm_values_are_masked_in_every_source_and_its_status() {
        let helm = json!({
            "releaseName": "db",
            "values": "password: hunter22\n",
            "valuesObject": { "password": "hunter22", "replicas": 2 },
            "parameters": [{ "name": "auth.password", "value": "hunter22", "forceString": true }],
            "valueFiles": ["values-prod.yaml"],
        });
        let masked = json!({
            "releaseName": "db",
            "values": "<19 bytes>",
            "valuesObject": { "password": "<8 bytes>", "replicas": "<1 bytes>" },
            "parameters": [{ "name": "auth.password", "value": "<8 bytes>", "forceString": true }],
            "valueFiles": ["values-prod.yaml"],
        });
        let source = |helm: &Value| json!({ "repoURL": "https://charts.example.com", "chart": "db", "helm": helm });
        let application = |helm: &Value| {
            json!({
                "apiVersion": "argoproj.io/v1alpha1",
                "kind": "Application",
                "metadata": { "name": "db", "labels": { "helm": "yes" } },
                "spec": { "source": source(helm), "sources": [source(helm), { "repoURL": "https://git.example.com", "ref": "values" }] },
                "status": {
                    "sync": { "comparedTo": { "source": source(helm) } },
                    "history": [{ "id": 1, "sources": [source(helm)] }],
                },
            })
        };
        let mut shown = application(&helm);
        assert_eq!(mask_for_agent(&mut shown), 16);
        assert_eq!(shown, application(&masked));

        let mut set = json!({
            "apiVersion": "argoproj.io/v1alpha1",
            "kind": "ApplicationSet",
            "spec": { "template": { "spec": { "source": source(&helm) } } },
        });
        assert_eq!(mask_for_agent(&mut set), 4);
        assert_eq!(set["spec"]["template"]["spec"]["source"]["helm"], masked);
    }

    #[test]
    fn a_helm_chart_s_and_its_config_s_values_are_masked() {
        let mut chart = json!({
            "apiVersion": "helm.cattle.io/v1",
            "kind": "HelmChart",
            "metadata": { "name": "db", "annotations": { LAST_APPLIED: "{\"spec\":{\"set\":{\"password\":\"hunter22\"}}}" } },
            "spec": {
                "chart": "postgresql",
                "repo": "https://charts.example.com",
                "valuesContent": "password: hunter22\n",
                "set": { "password": "hunter22", "replicas": 2 },
                "bootstrap": false,
            },
        });
        assert_eq!(mask_for_agent(&mut chart), 3);
        assert_eq!(
            chart,
            json!({
                "apiVersion": "helm.cattle.io/v1",
                "kind": "HelmChart",
                "metadata": { "name": "db", "annotations": {} },
                "spec": {
                    "chart": "postgresql",
                    "repo": "https://charts.example.com",
                    "valuesContent": "<19 bytes>",
                    "set": { "password": "<8 bytes>", "replicas": "<1 bytes>" },
                    "bootstrap": false,
                },
            })
        );
        let mut config = json!({
            "apiVersion": "helm.cattle.io/v1",
            "kind": "HelmChartConfig",
            "metadata": { "name": "rke2-ingress-nginx" },
            "spec": { "valuesContent": "password: hunter22\n", "failurePolicy": "abort" },
        });
        assert_eq!(mask_for_agent(&mut config), 1);
        assert_eq!(
            config["spec"],
            json!({ "valuesContent": "<19 bytes>", "failurePolicy": "abort" })
        );
    }

    #[test]
    fn the_helm_values_crossplane_fleet_rancher_and_cluster_api_keep_are_masked() {
        let cases = [
            (
                json!({
                    "apiVersion": "helm.crossplane.io/v1beta1",
                    "kind": "Release",
                    "spec": { "forProvider": {
                        "chart": { "name": "db", "version": "1.0.0" },
                        "namespace": "data",
                        "values": { "auth": { "password": "hunter22" } },
                        "set": [{ "name": "auth.password", "value": "hunter22" }, { "name": "tls", "valueFrom": { "secretKeyRef": { "name": "db", "key": "tls" } } }],
                    } },
                }),
                json!({ "forProvider": {
                    "chart": { "name": "db", "version": "1.0.0" },
                    "namespace": "data",
                    "values": { "auth": { "password": "<8 bytes>" } },
                    "set": [{ "name": "auth.password", "value": "<8 bytes>" }, { "name": "tls", "valueFrom": { "secretKeyRef": { "name": "db", "key": "tls" } } }],
                } }),
                2,
            ),
            (
                json!({
                    "apiVersion": "fleet.cattle.io/v1alpha1",
                    "kind": "BundleDeployment",
                    "spec": {
                        "options": { "helm": { "chart": "db", "values": { "password": "hunter22" }, "templateValues": { "user": "{{ .ClusterName }}" } } },
                        "stagedOptions": { "helm": { "chart": "db", "values": { "password": "hunter22" } } },
                        "deploymentID": "s-1:abc",
                    },
                }),
                json!({
                    "options": { "helm": { "chart": "db", "values": { "password": "<8 bytes>" }, "templateValues": { "user": "<18 bytes>" } } },
                    "stagedOptions": { "helm": { "chart": "db", "values": { "password": "<8 bytes>" } } },
                    "deploymentID": "s-1:abc",
                }),
                3,
            ),
            (
                json!({
                    "apiVersion": "fleet.cattle.io/v1alpha1",
                    "kind": "Bundle",
                    "spec": {
                        "helm": { "values": { "password": "hunter22" } },
                        "targets": [{ "clusterName": "eu", "helm": { "templateValues": { "password": "hunter22" } } }],
                    },
                }),
                json!({
                    "helm": { "values": { "password": "<8 bytes>" } },
                    "targets": [{ "clusterName": "eu", "helm": { "templateValues": { "password": "<8 bytes>" } } }],
                }),
                2,
            ),
            (
                json!({
                    "apiVersion": "catalog.cattle.io/v1",
                    "kind": "App",
                    "spec": { "name": "db", "version": 2, "info": { "status": "deployed", "notes": "Sign in with hunter22." } },
                }),
                json!({ "name": "db", "version": 2, "info": { "status": "deployed", "notes": "<22 bytes>" } }),
                1,
            ),
            (
                json!({
                    "apiVersion": "addons.cluster.x-k8s.io/v1alpha1",
                    "kind": "HelmChartProxy",
                    "spec": { "chartName": "db", "valuesTemplate": "password: hunter22\n" },
                }),
                json!({ "chartName": "db", "valuesTemplate": "<19 bytes>" }),
                1,
            ),
        ];
        for (mut object, spec, count) in cases {
            assert_eq!(mask_for_agent(&mut object), count, "{}", object["kind"]);
            assert_eq!(object["spec"], spec);
        }
    }

    #[test]
    fn the_values_files_a_fleet_bundle_carries_are_masked_and_its_content_whole() {
        let file = |name: &str, content: &str| json!({ "name": name, "content": content });
        let mut bundle = json!({
            "apiVersion": "fleet.cattle.io/v1alpha1",
            "kind": "Bundle",
            "spec": { "resources": [
                file("chart/Chart.yaml", "name: db\n"),
                file("chart/values.yaml", "password: hunter22\n"),
                file("chart/charts/cache/values.yaml", "password: hunter22\n"),
                { "name": ".chart/1a2b/db/values.yaml", "content": "H4sIAAAA", "encoding": "base64+gz" },
                file("chart/templates/values.yaml.tpl", "{{ .Values.password }}\n"),
                file("eu/fleet.yml", "helm:\n  values:\n    password: hunter22\n"),
                { "content": "password: hunter22\n" },
            ] },
        });
        assert_eq!(mask_for_agent(&mut bundle), 4);
        assert_eq!(
            bundle["spec"]["resources"],
            json!([
                file("chart/Chart.yaml", "name: db\n"),
                file("chart/values.yaml", "<19 bytes>"),
                file("chart/charts/cache/values.yaml", "<19 bytes>"),
                { "name": ".chart/1a2b/db/values.yaml", "content": "<8 bytes>", "encoding": "base64+gz" },
                file("chart/templates/values.yaml.tpl", "{{ .Values.password }}\n"),
                file("eu/fleet.yml", "<39 bytes>"),
                { "content": "password: hunter22\n" },
            ])
        );
        let mut content = json!({
            "apiVersion": "fleet.cattle.io/v1alpha1",
            "kind": "Content",
            "metadata": { "name": "s-1a2b" },
            "content": "H4sIAAAAAAAA/w==",
            "sha256sum": "1a2b",
        });
        assert_eq!(mask_for_agent(&mut content), 1);
        assert_eq!(
            content,
            json!({
                "apiVersion": "fleet.cattle.io/v1alpha1",
                "kind": "Content",
                "metadata": { "name": "s-1a2b" },
                "content": "<16 bytes>",
                "sha256sum": "1a2b",
            })
        );
    }

    #[test]
    fn any_other_controller_s_values_are_masked_where_they_hold_an_object_or_a_text() {
        let mut widget = json!({
            "apiVersion": "example.com/v1",
            "kind": "Widget",
            "metadata": { "name": "w", "annotations": { LAST_APPLIED: "{}", "team": "data" } },
            "spec": {
                "values": { "password": "hunter22" },
                "addons": [{ "name": "db", "valuesContent": "password: hunter22\n" }],
                "selector": { "matchExpressions": [{ "key": "tier", "operator": "In", "values": ["db"] }] },
                "limits": { "values": 3 },
            },
            "status": { "values": { "applied": "hunter22" } },
        });
        assert_eq!(mask_for_agent(&mut widget), 2);
        assert_eq!(
            widget,
            json!({
                "apiVersion": "example.com/v1",
                "kind": "Widget",
                "metadata": { "name": "w", "annotations": { "team": "data" } },
                "spec": {
                    "values": { "password": "<8 bytes>" },
                    "addons": [{ "name": "db", "valuesContent": "<19 bytes>" }],
                    "selector": { "matchExpressions": [{ "key": "tier", "operator": "In", "values": ["db"] }] },
                    "limits": { "values": 3 },
                },
                "status": { "values": { "applied": "hunter22" } },
            })
        );
        let mut plain = json!({
            "apiVersion": "addons.cluster.x-k8s.io/v1alpha1",
            "kind": "Cluster",
            "metadata": { "annotations": { LAST_APPLIED: "{}" } },
        });
        assert_eq!(mask_for_agent(&mut plain), 0);
        assert_eq!(plain["metadata"]["annotations"], json!({}));
    }

    #[test]
    fn an_object_of_any_shape_is_masked_without_a_panic_and_gains_no_field() {
        let kinds = [
            ("helm.toolkit.fluxcd.io/v2", "HelmRelease"),
            ("argoproj.io/v1alpha1", "Application"),
            ("helm.cattle.io/v1", "HelmChart"),
            ("helm.cattle.io/v1", "HelmChartConfig"),
            ("helm.crossplane.io/v1beta1", "Release"),
            ("fleet.cattle.io/v1alpha1", "BundleDeployment"),
            ("catalog.cattle.io/v1", "App"),
            ("addons.cluster.x-k8s.io/v1alpha1", "HelmChartProxy"),
            ("example.com/v1", "Widget"),
        ];
        let specs = [
            json!("values"),
            json!(["values"]),
            json!(7),
            Value::Null,
            json!({}),
            json!({ "source": { "helm": { "parameters": ["values", 7, null] } } }),
            json!({ "forProvider": { "set": "values" }, "info": ["notes"], "values": [7] }),
        ];
        for (api_version, kind) in kinds {
            for spec in &specs {
                let object = json!({ "apiVersion": api_version, "kind": kind, "metadata": "none", "spec": spec });
                let mut shown = object.clone();
                assert_eq!(mask_for_agent(&mut shown), 0, "{kind} {spec}");
                assert_eq!(shown, object, "{kind} {spec}");
            }
        }
    }
}
