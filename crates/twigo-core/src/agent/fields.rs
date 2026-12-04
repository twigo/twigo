//! An object cut to the parts an agent asks for by JSONPath (RFC 9535),
//! which keeps what tells the object apart.

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use serde_json_path::{JsonPath, PathElement};
use twigo_ipc::IpcError;

use super::invalid;

/// What every cut keeps.
const IDENTITY: [&str; 4] = [
    "$.apiVersion",
    "$.kind",
    "$.metadata.namespace",
    "$.metadata.name",
];

pub(super) fn parse(fields: &[String]) -> Result<Vec<JsonPath>, IpcError> {
    fields
        .iter()
        .map(|field| {
            JsonPath::parse(field)
                .map_err(|error| invalid(format!("{field} is no JSONPath: {error}")))
        })
        .collect()
}

/// `object` with only what `fields` select and its identity, each array
/// keeping the elements selected in their order; the whole object when no
/// field is asked for.
pub(super) fn cut(object: Value, fields: &[JsonPath]) -> Value {
    if fields.is_empty() {
        return object;
    }
    let identity = IDENTITY.map(|path| JsonPath::parse(path).expect("a JSONPath"));
    let mut kept = Kept::Some(BTreeMap::new());
    for path in identity.iter().chain(fields) {
        for node in path.query_located(&object) {
            kept.insert(node.location().iter().map(Step::of));
        }
    }
    kept.apply(&object)
}

/// The parts of a value that a cut keeps.
enum Kept {
    Whole,
    Some(BTreeMap<Step, Kept>),
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Name(String),
    Index(usize),
}

impl Step {
    fn of(element: &PathElement<'_>) -> Self {
        match element {
            PathElement::Name(name) => Step::Name((*name).to_owned()),
            PathElement::Index(index) => Step::Index(*index),
        }
    }
}

impl Kept {
    fn insert(&mut self, mut path: impl Iterator<Item = Step>) {
        let Kept::Some(children) = self else {
            return;
        };
        let Some(step) = path.next() else {
            *self = Kept::Whole;
            return;
        };
        children
            .entry(step)
            .or_insert_with(|| Kept::Some(BTreeMap::new()))
            .insert(path);
    }

    fn apply(&self, value: &Value) -> Value {
        let Kept::Some(children) = self else {
            return value.clone();
        };
        match value {
            Value::Object(object) => Value::Object(
                children
                    .iter()
                    .filter_map(|(step, kept)| match step {
                        Step::Name(name) => Some((name.clone(), kept.apply(object.get(name)?))),
                        Step::Index(_) => None,
                    })
                    .collect::<Map<String, Value>>(),
            ),
            Value::Array(items) => Value::Array(
                children
                    .iter()
                    .filter_map(|(step, kept)| match step {
                        Step::Index(index) => Some(kept.apply(items.get(*index)?)),
                        Step::Name(_) => None,
                    })
                    .collect(),
            ),
            _ => value.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn deployment() -> Value {
        json!({
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "metadata": {"name": "web", "namespace": "a", "labels": {"app": "web"}},
            "spec": {
                "replicas": 2,
                "template": {"spec": {"containers": [
                    {"name": "app", "image": "app:1", "ports": [{"containerPort": 80}]},
                    {"name": "side", "image": "side:2"},
                ]}},
            },
        })
    }

    fn fields(paths: &[&str]) -> Vec<JsonPath> {
        parse(
            &paths
                .iter()
                .map(|&path| path.to_owned())
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }

    #[test]
    fn a_cut_keeps_what_its_fields_select_and_the_identity() {
        let images = cut(
            deployment(),
            &fields(&[
                "$.spec.template.spec.containers[*].image",
                "$.spec.replicas",
            ]),
        );
        assert_eq!(
            images,
            json!({
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "metadata": {"name": "web", "namespace": "a"},
                "spec": {
                    "replicas": 2,
                    "template": {"spec": {"containers": [{"image": "app:1"}, {"image": "side:2"}]}},
                },
            })
        );
        let second = cut(
            deployment(),
            &fields(&["$.spec.template.spec.containers[1]"]),
        );
        assert_eq!(
            second["spec"]["template"]["spec"]["containers"],
            json!([{"name": "side", "image": "side:2"}])
        );
        let whole = cut(deployment(), &fields(&["$.metadata", "$.metadata.labels"]));
        assert_eq!(whole["metadata"], deployment()["metadata"]);
        assert_eq!(cut(deployment(), &[]), deployment());
    }

    #[test]
    fn a_field_that_is_no_json_path_is_refused() {
        let refused = parse(&["spec.replicas".to_owned()]).unwrap_err();
        assert_eq!(refused.code, twigo_ipc::ErrorCode::McpInvalidArgument);
    }
}
