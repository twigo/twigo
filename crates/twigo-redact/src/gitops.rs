//! The Helm values that a GitOps controller's object holds, as an MCP
//! client reads them: a Flux `HelmRelease`'s `spec.values`, an Argo CD
//! `Application`'s or `ApplicationSet`'s `helm` of each source, its status's
//! copies included, and the `spec.valuesContent` and `spec.set` of the
//! `HelmChart` of k3s's and RKE2's helm-controller and the
//! `spec.valuesContent` of its `HelmChartConfig`
//! ([types.go](https://github.com/k3s-io/helm-controller/blob/v0.16.5/pkg/apis/helm.cattle.io/v1/types.go#L21-L65)).
//! The person's own editor shows them as stored.

use serde_json::{Map, Value};

use super::{drop_last_applied, mask};

/// Masks the Helm values `object` holds, where it is a Flux `HelmRelease`,
/// an Argo CD `Application` or `ApplicationSet`, or a helm-controller
/// `HelmChart` or `HelmChartConfig`, every string and number as a release's
/// values are masked, and drops its last-applied annotation, which holds
/// them again; how many values it masked. Any other object stays as it is.
pub(crate) fn mask_values(object: &mut Value) -> usize {
    let group = object["apiVersion"]
        .as_str()
        .and_then(|version| version.split_once('/'))
        .map(|(group, _)| group);
    let masked = match (group, object["kind"].as_str()) {
        (Some("helm.toolkit.fluxcd.io"), Some("HelmRelease")) => spec(object, &["values"]),
        (Some("argoproj.io"), Some("Application" | "ApplicationSet")) => sources(object),
        (Some("helm.cattle.io"), Some("HelmChart")) => spec(object, &["valuesContent", "set"]),
        (Some("helm.cattle.io"), Some("HelmChartConfig")) => spec(object, &["valuesContent"]),
        _ => return 0,
    };
    drop_last_applied(object);
    masked
}

/// Masks each of `fields` of `object`'s `spec` that it holds.
fn spec(object: &mut Value, fields: &[&str]) -> usize {
    let Some(spec) = object.get_mut("spec") else {
        return 0;
    };
    let mut masked = 0;
    for field in fields {
        if let Some(values) = spec.get_mut(*field) {
            masked += leaves(values);
        }
    }
    masked
}

/// Masks each `helm` of an Argo CD source under `value`.
fn sources(value: &mut Value) -> usize {
    match value {
        Value::Object(map) => map
            .iter_mut()
            .map(|(key, value)| match (key.as_str(), value) {
                ("helm", Value::Object(helm)) => helm_values(helm),
                (_, value) => sources(value),
            })
            .sum(),
        Value::Array(items) => items.iter_mut().map(sources).sum(),
        _ => 0,
    }
}

/// An Argo CD source's Helm values: its `values` text, its
/// `valuesObject` and the `value` of each of its `parameters`.
fn helm_values(helm: &mut Map<String, Value>) -> usize {
    let mut masked = 0;
    for field in ["values", "valuesObject"] {
        if let Some(values) = helm.get_mut(field) {
            masked += leaves(values);
        }
    }
    if let Some(Value::Array(parameters)) = helm.get_mut("parameters") {
        for parameter in parameters {
            if let Some(value) = parameter.get_mut("value") {
                masked += leaves(value);
            }
        }
    }
    masked
}

/// Each string and number under `value` replaced by its size.
fn leaves(value: &mut Value) -> usize {
    let bytes = match value {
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
    use crate::LAST_APPLIED;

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
        assert_eq!(mask_values(&mut release), 3);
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
        assert_eq!(mask_values(&mut shown), 16);
        assert_eq!(shown, application(&masked));

        let mut set = json!({
            "apiVersion": "argoproj.io/v1alpha1",
            "kind": "ApplicationSet",
            "spec": { "template": { "spec": { "source": source(&helm) } } },
        });
        assert_eq!(mask_values(&mut set), 4);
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
        assert_eq!(mask_values(&mut chart), 3);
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
        assert_eq!(mask_values(&mut config), 1);
        assert_eq!(
            config["spec"],
            json!({ "valuesContent": "<19 bytes>", "failurePolicy": "abort" })
        );
    }

    #[test]
    fn an_object_of_any_shape_is_masked_without_a_panic_and_gains_no_field() {
        let kinds = [
            ("helm.toolkit.fluxcd.io/v2", "HelmRelease"),
            ("argoproj.io/v1alpha1", "Application"),
            ("helm.cattle.io/v1", "HelmChart"),
            ("helm.cattle.io/v1", "HelmChartConfig"),
        ];
        let specs = [
            json!("values"),
            json!(["values"]),
            json!(7),
            Value::Null,
            json!({}),
            json!({ "source": { "helm": { "parameters": ["values", 7, null] } } }),
        ];
        for (api_version, kind) in kinds {
            for spec in &specs {
                let object = json!({ "apiVersion": api_version, "kind": kind, "metadata": "none", "spec": spec });
                let mut shown = object.clone();
                assert_eq!(mask_values(&mut shown), 0, "{kind} {spec}");
                assert_eq!(shown, object, "{kind} {spec}");
            }
        }
    }

    #[test]
    fn values_of_any_other_object_stay_as_they_are() {
        for (api_version, kind) in [
            ("example.com/v1", "HelmRelease"),
            ("example.com/v1", "HelmChart"),
            ("argoproj.io/v1alpha1", "AppProject"),
            ("v1", "ConfigMap"),
        ] {
            let object = json!({
                "apiVersion": api_version,
                "kind": kind,
                "metadata": { "annotations": { LAST_APPLIED: "{}" } },
                "spec": { "values": { "mode": "fast" }, "valuesContent": "mode: fast", "source": { "helm": { "values": "mode: fast" } } },
            });
            let mut shown = object.clone();
            assert_eq!(mask_values(&mut shown), 0);
            assert_eq!(shown, object);
        }
    }
}
