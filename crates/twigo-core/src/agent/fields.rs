//! An object cut to the parts an agent asks for by JSONPath (RFC 9535),
//! which keeps what tells the object apart.

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use serde_json_path::{JsonPath, PathElement};
use twigo_ipc::IpcError;
use twigo_ipc::mcp::{DEPTH, FIELD, FIELDS};

use super::invalid;

/// What every cut keeps.
const IDENTITY: [&str; 4] = [
    "$.apiVersion",
    "$.kind",
    "$.metadata.namespace",
    "$.metadata.name",
];

/// `fields` as JSONPath, each refused before it is parsed where it is longer
/// or nests deeper than its bounds, as the parser recurses at each bracket
/// and parenthesis.
pub(super) fn parse(fields: &[String]) -> Result<Vec<JsonPath>, IpcError> {
    if fields.len() > FIELDS {
        return Err(invalid(format!("ask for at most {FIELDS} fields")));
    }
    fields
        .iter()
        .map(|field| {
            if field.chars().count() > FIELD {
                return Err(invalid(format!("a field is at most {FIELD} characters")));
            }
            if depth(field) > DEPTH {
                return Err(invalid(format!(
                    "a field nests brackets and parentheses at most {DEPTH} deep"
                )));
            }
            JsonPath::parse(field)
                .map_err(|error| invalid(format!("{field} is no JSONPath: {error}")))
        })
        .collect()
}

/// How deep the brackets and parentheses of `field` nest outside its
/// string literals, whose escapes RFC 9535 writes with a backslash.
fn depth(field: &str) -> usize {
    let (mut depth, mut deepest, mut quote) = (0_usize, 0, None);
    let mut chars = field.chars();
    while let Some(next) = chars.next() {
        match (quote, next) {
            (Some(_), '\\') => {
                chars.next();
            }
            (Some(open), _) if next == open => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(next),
            (None, '(' | '[') => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            (None, ')' | ']') => depth = depth.saturating_sub(1),
            (None, _) => {}
        }
    }
    deepest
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

    fn parsed_on_a_worker_s_stack(fields: Vec<String>) -> Result<(), twigo_ipc::ErrorCode> {
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || parse(&fields).map(drop).map_err(|error| error.code))
            .unwrap()
            .join()
            .unwrap()
    }

    #[test]
    fn a_field_past_its_bounds_is_refused_before_it_is_parsed_on_a_worker_s_stack() {
        let one = |field: String| parsed_on_a_worker_s_stack(vec![field]);
        let refused = Err(twigo_ipc::ErrorCode::McpInvalidArgument);
        let nested = |depth: usize, level: &str| {
            format!("$[?{}@.a{}]", level.repeat(depth), "]".repeat(depth))
        };
        let parentheses =
            |depth: usize| format!("$[?{}@.a{}]", "(".repeat(depth), ")".repeat(depth));
        assert_eq!(one(parentheses(1_000)), refused);
        assert!(parentheses(250).len() <= FIELD);
        assert_eq!(one(parentheses(250)), refused);
        assert_eq!(one(nested(DEPTH - 1, "@[?")), Ok(()));
        assert_eq!(one(nested(DEPTH, "@[?")), refused);
        assert_eq!(one(nested(DEPTH, "@.b == ')]' && @[?")), refused);
        let quoted = "([".repeat(DEPTH);
        assert_eq!(one(format!("$.metadata.labels['{quoted}']")), Ok(()));
        assert_eq!(one(format!("$['\\'{quoted}', \"{quoted}\"]")), Ok(()));

        let prefix = "$.metadata.labels['";
        let long = |length: usize| format!("{prefix}{}']", "a".repeat(length - prefix.len() - 2));
        assert_eq!(one(long(FIELD)), Ok(()));
        assert_eq!(one(long(FIELD + 1)), refused);
        assert_eq!(
            parsed_on_a_worker_s_stack(vec!["$.a".to_owned(); FIELDS]),
            Ok(())
        );
        assert_eq!(
            parsed_on_a_worker_s_stack(vec!["$.a".to_owned(); FIELDS + 1]),
            refused
        );
    }
}
