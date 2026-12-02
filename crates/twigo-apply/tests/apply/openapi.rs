use std::collections::BTreeSet;

use serde_json::{Value, json};
use twigo_apply::openapi::{Document, ListType};

const APPS: &[u8] = include_bytes!("../fixtures/openapi/apis-apps-v1.json");
const KWOK: &[u8] = include_bytes!("../fixtures/openapi/apis-kwok.x-k8s.io-v1alpha1.json");

fn apps() -> Document {
    Document::parse(APPS).unwrap()
}

fn kwok() -> Document {
    Document::parse(KWOK).unwrap()
}

fn keyed(keys: &[&str]) -> ListType {
    ListType::Map {
        keys: keys.iter().map(|key| (*key).to_owned()).collect(),
    }
}

#[test]
fn how_the_server_merges_the_fields_of_a_deployment() {
    let document = apps();
    let deployment = document.shape("apps", "v1", "Deployment").unwrap();
    let spec = deployment.field("spec").unwrap();
    let pod = spec.field("template").unwrap().field("spec").unwrap();

    let containers = pod.field("containers").unwrap();
    assert_eq!(containers.list(), keyed(&["name"]));
    let container = containers.items().unwrap();

    let ports = container.field("ports").unwrap();
    assert_eq!(ports.list(), keyed(&["containerPort", "protocol"]));
    let port = ports.items().unwrap();
    assert_eq!(
        port.field("protocol").unwrap().default(),
        Some(&json!("TCP"))
    );
    assert_eq!(
        port.field("containerPort").unwrap().default(),
        Some(&json!(0))
    );

    assert_eq!(container.field("args").unwrap().list(), ListType::Atomic);

    let metadata = deployment.field("metadata").unwrap();
    assert_eq!(metadata.field("finalizers").unwrap().list(), ListType::Set);
    assert_eq!(
        metadata.field("ownerReferences").unwrap().list(),
        keyed(&["uid"])
    );
    let labels = metadata.field("labels").unwrap();
    assert!(!labels.atomic_map());
    assert!(labels.field("app").is_some());

    assert!(spec.field("selector").unwrap().atomic_map());
    assert!(!spec.atomic_map());
    assert!(!spec.field("template").unwrap().atomic_map());
}

#[test]
fn a_typed_object_has_the_fields_it_declares_and_no_others() {
    let document = apps();
    let deployment = document.shape("apps", "v1", "Deployment").unwrap();
    let spec = deployment.field("spec").unwrap();

    assert!(spec.field("replicas").is_some());
    assert!(spec.field("replica").is_none());
    assert!(spec.field("replicas").unwrap().field("x").is_none());
    assert!(spec.field("replicas").unwrap().items().is_none());
    assert!(deployment.field("metadata").unwrap().items().is_none());
    assert!(document.shape("apps", "v1", "Nothing").is_none());
}

#[test]
fn how_the_server_merges_the_fields_of_a_custom_resource() {
    let document = kwok();
    let stage = document
        .shape("kwok.x-k8s.io", "v1alpha1", "Stage")
        .unwrap();
    let conditions = stage.field("status").unwrap().field("conditions").unwrap();
    assert_eq!(conditions.list(), keyed(&["type"]));
    assert!(conditions.items().unwrap().field("type").is_some());

    let metrics = document
        .shape("kwok.x-k8s.io", "v1alpha1", "Metric")
        .unwrap()
        .field("spec")
        .unwrap()
        .field("metrics")
        .unwrap()
        .items()
        .unwrap();
    assert_eq!(metrics.field("labels").unwrap().list(), keyed(&["name"]));
    assert_eq!(metrics.field("buckets").unwrap().list(), keyed(&["le"]));
}

fn parsed(document: &Document, group: &str, version: &str, kind: &str) -> Value {
    serde_json::from_str(&document.json_schema(group, version, kind).unwrap()).unwrap()
}

fn references(schema: &Value, found: &mut BTreeSet<String>) {
    match schema {
        Value::Object(object) => {
            for (keyword, value) in object {
                match (keyword.as_str(), value) {
                    ("$ref", Value::String(reference)) => {
                        found.insert(reference.clone());
                    }
                    ("properties", Value::Object(properties)) => {
                        properties
                            .values()
                            .for_each(|property| references(property, found));
                    }
                    ("default" | "enum", _) => {}
                    _ => references(value, found),
                }
            }
        }
        Value::Array(members) => members.iter().for_each(|member| references(member, found)),
        _ => {}
    }
}

#[test]
fn a_kind_is_the_root_with_the_definitions_it_reaches() {
    let document = apps();
    let schema = parsed(&document, "apps", "v1", "Deployment");

    assert_eq!(schema["$schema"], "http://json-schema.org/draft-07/schema#");
    assert_eq!(schema["type"], "object");
    assert_eq!(
        schema["properties"]["apiVersion"]["enum"],
        json!(["apps/v1"])
    );
    assert_eq!(schema["properties"]["kind"]["enum"], json!(["Deployment"]));
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(
        schema["properties"]["spec"]["$ref"],
        "#/definitions/io.k8s.api.apps.v1.DeploymentSpec"
    );
    assert_eq!(schema["properties"]["spec"]["default"], json!({}));
    assert!(
        schema["properties"]["spec"]["description"]
            .as_str()
            .unwrap()
            .contains("desired behavior")
    );
    assert!(schema["properties"]["spec"].get("allOf").is_none());

    let mut reached = BTreeSet::new();
    references(&schema["properties"], &mut reached);
    let definitions = schema["definitions"].as_object().unwrap();
    for definition in definitions.values() {
        references(definition, &mut reached);
    }
    let defined: BTreeSet<String> = definitions
        .keys()
        .map(|name| format!("#/definitions/{name}"))
        .collect();
    assert_eq!(reached, defined);
    assert!(definitions.len() < 166);
    assert!(!definitions.contains_key("io.k8s.api.apps.v1.DaemonSet"));
    assert!(!schema.to_string().contains("#/components"));
    assert!(!schema.to_string().contains("x-kubernetes-"));
}

#[test]
fn the_editor_never_shows_managed_fields() {
    let document = apps();
    let schema = parsed(&document, "apps", "v1", "Deployment");
    let meta = &schema["definitions"]["io.k8s.apimachinery.pkg.apis.meta.v1.ObjectMeta"];
    assert!(meta["properties"].get("managedFields").is_none());
    assert!(meta["properties"].get("labels").is_some());
    assert!(
        !schema["definitions"]
            .as_object()
            .unwrap()
            .contains_key("io.k8s.apimachinery.pkg.apis.meta.v1.ManagedFieldsEntry")
    );
}

#[test]
fn int_or_string_is_the_two_types_json_schema_has() {
    let document = apps();
    let schema = parsed(&document, "apps", "v1", "Deployment");
    let surge = &schema["definitions"]["io.k8s.api.apps.v1.RollingUpdateDeployment"]["properties"]
        ["maxSurge"];
    assert_eq!(
        surge["$ref"],
        "#/definitions/io.k8s.apimachinery.pkg.util.intstr.IntOrString"
    );
    assert_eq!(
        schema["definitions"]["io.k8s.apimachinery.pkg.util.intstr.IntOrString"]["oneOf"],
        json!([{ "type": "integer" }, { "type": "string" }])
    );

    let document = kwok();
    let usage = parsed(&document, "kwok.x-k8s.io", "v1alpha1", "ResourceUsage");
    let value = &usage["properties"]["spec"]["properties"]["usages"]["items"]["properties"]["usage"]
        ["additionalProperties"]["properties"]["value"];
    assert_eq!(
        value["anyOf"],
        json!([{ "type": "integer" }, { "type": "string" }])
    );
    assert!(value.get("x-kubernetes-int-or-string").is_none());
}

fn kinds(document: &[u8], group: &str, version: &str) -> Vec<String> {
    let document: Value = serde_json::from_slice(document).unwrap();
    document["components"]["schemas"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(|schema| schema["x-kubernetes-group-version-kind"].as_array())
        .flatten()
        .filter(|entry| entry["group"] == group && entry["version"] == version)
        .map(|entry| entry["kind"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn every_kind_of_the_two_documents_is_a_draft_07_schema() {
    let apps_kinds = kinds(APPS, "apps", "v1");
    let kwok_kinds = kinds(KWOK, "kwok.x-k8s.io", "v1alpha1");
    assert_eq!((apps_kinds.len(), kwok_kinds.len()), (12, 24));
    for (document, group, version, kinds) in [
        (apps(), "apps", "v1", apps_kinds),
        (kwok(), "kwok.x-k8s.io", "v1alpha1", kwok_kinds),
    ] {
        for kind in kinds {
            let schema = parsed(&document, group, version, &kind);
            jsonschema::draft7::new(&schema).unwrap_or_else(|error| panic!("{kind}: {error}"));
            assert!(
                jsonschema::meta::is_valid(&schema),
                "{kind} breaks draft-07's meta-schema"
            );
        }
    }
}

fn deployment() -> Value {
    json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": { "name": "web", "labels": { "app": "web" } },
        "spec": {
            "replicas": 2,
            "selector": { "matchLabels": { "app": "web" } },
            "strategy": { "rollingUpdate": { "maxSurge": "25%", "maxUnavailable": 1 } },
            "template": {
                "metadata": { "labels": { "app": "web" } },
                "spec": {
                    "containers": [{
                        "name": "web",
                        "image": "nginx",
                        "ports": [{ "containerPort": 80 }],
                        "resources": { "limits": { "cpu": 1, "memory": "128Mi" } }
                    }]
                }
            }
        }
    })
}

#[test]
fn a_misspelled_field_is_what_the_schema_rejects() {
    let document = apps();
    let schema = parsed(&document, "apps", "v1", "Deployment");
    let validator = jsonschema::draft7::new(&schema).unwrap();

    assert!(
        validator.is_valid(&deployment()),
        "{:?}",
        validator.iter_errors(&deployment()).collect::<Vec<_>>()
    );

    let mut wrong = deployment();
    wrong["spec"]["replica"] = json!(3);
    assert!(!validator.is_valid(&wrong));

    let mut wrong = deployment();
    wrong["spec"]["template"]["spec"]["containers"][0]["imge"] = json!("nginx");
    assert!(!validator.is_valid(&wrong));

    let mut wrong = deployment();
    wrong["kind"] = json!("Pod");
    assert!(!validator.is_valid(&wrong));

    let mut wrong = deployment();
    wrong["apiVersion"] = json!("apps/v1beta1");
    assert!(!validator.is_valid(&wrong));

    let mut wrong = deployment();
    wrong["spec"]["replicas"] = json!("two");
    assert!(!validator.is_valid(&wrong));
}

#[test]
fn a_custom_resource_is_checked_by_its_own_schema() {
    let document = kwok();
    let schema = parsed(&document, "kwok.x-k8s.io", "v1alpha1", "ResourceUsage");
    let validator = jsonschema::draft7::new(&schema).unwrap();
    let usage = |value: Value| {
        json!({
            "apiVersion": "kwok.x-k8s.io/v1alpha1",
            "kind": "ResourceUsage",
            "metadata": { "name": "u" },
            "spec": { "usages": [{ "usage": { "cpu": { "value": value } } }] }
        })
    };
    assert!(validator.is_valid(&usage(json!("1Gi"))));
    assert!(validator.is_valid(&usage(json!(2))));
    assert!(!validator.is_valid(&usage(json!("lots"))));
    assert!(!validator.is_valid(&usage(json!(true))));

    let mut misspelled = usage(json!(1));
    misspelled["spec"]["usagess"] = json!([]);
    assert!(!validator.is_valid(&misspelled));
}
