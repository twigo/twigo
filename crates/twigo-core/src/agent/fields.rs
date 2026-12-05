//! An object cut to the parts an agent asks for by JSONPath (RFC 9535),
//! which keeps what tells the object apart.

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use serde_json_path::{JsonPath, PathElement};
use twigo_ipc::IpcError;
use twigo_ipc::mcp::{DEPTH, FIELD, FIELDS};

use super::invalid;

/// RFC 9535's blank space, which serde_json_path 0.7.2 reads before a
/// segment as nom's `multispace0`.
const BLANK: [char; 4] = [' ', '\t', '\n', '\r'];

/// What every cut keeps.
const IDENTITY: [&str; 4] = [
    "$.apiVersion",
    "$.kind",
    "$.metadata.namespace",
    "$.metadata.name",
];

/// `fields` as JSONPath, each refused before it is parsed where it is longer
/// or nests deeper than its bounds, as the parser recurses at each bracket
/// and parenthesis, or says what would cost more than a walk of the object
/// for each part of it ([`Shape`]); and all of them where more than one
/// walks the object at each node, by a filter or a `..`.
pub(super) fn parse(fields: &[String]) -> Result<Vec<JsonPath>, IpcError> {
    if fields.len() > FIELDS {
        return Err(invalid(format!("ask for at most {FIELDS} fields")));
    }
    let mut walking = 0;
    for field in fields {
        if field.chars().count() > FIELD {
            return Err(invalid(format!("a field is at most {FIELD} characters")));
        }
        let shape = Shape::of(field);
        shape.bounded()?;
        walking += usize::from(shape.filters + shape.descendants > 0);
    }
    if walking > 1 {
        return Err(invalid(
            "at most one field of a call holds a filter `[?…]` or a `..`",
        ));
    }
    fields
        .iter()
        .map(|field| {
            JsonPath::parse(field)
                .map_err(|error| invalid(format!("{field} is no JSONPath: {error}")))
        })
        .collect()
}

/// What a field says outside its string literals, whose escapes RFC 9535
/// writes with a backslash. Within its bounds a field costs about a walk of
/// the object for each of its parts: no comma joins selectors, so none yields
/// a node twice; one `..` walks the object once; and one filter tests each
/// node once, with queries of paths below that node, as none starts from the
/// root and none is `@` alone, whose comparison reads each node's whole
/// subtree at every node.
#[derive(Default)]
struct Shape {
    /// How deep its brackets and parentheses nest.
    depth: usize,
    filters: usize,
    descendants: usize,
    /// Each `$` past the first character, a query of a filter from the root.
    roots: usize,
    /// Each `@` that no segment follows, past the blanks RFC 9535 allows
    /// before one, a query of the node itself.
    alone: usize,
    commas: usize,
}

impl Shape {
    fn of(field: &str) -> Self {
        let mut shape = Shape::default();
        let (mut depth, mut quote, mut dot) = (0_usize, None, false);
        let mut chars = field.char_indices();
        while let Some((at, next)) = chars.next() {
            let after_dot = std::mem::take(&mut dot);
            match (quote, next) {
                (Some(_), '\\') => {
                    chars.next();
                }
                (Some(open), _) if next == open => quote = None,
                (Some(_), _) => {}
                (None, '\'' | '"') => quote = Some(next),
                (None, '(' | '[') => {
                    depth += 1;
                    shape.depth = shape.depth.max(depth);
                }
                (None, ')' | ']') => depth = depth.saturating_sub(1),
                (None, '.') if after_dot => shape.descendants += 1,
                (None, '.') => dot = true,
                (None, '?') => shape.filters += 1,
                (None, '$') if at > 0 => shape.roots += 1,
                (None, '@')
                    if !field[at + 1..]
                        .trim_start_matches(BLANK)
                        .starts_with(['.', '[']) =>
                {
                    shape.alone += 1
                }
                (None, ',') => shape.commas += 1,
                (None, _) => {}
            }
        }
        shape
    }

    fn bounded(&self) -> Result<(), IpcError> {
        let refused = if self.depth > DEPTH {
            format!("a field nests brackets and parentheses at most {DEPTH} deep")
        } else if self.filters > 1 {
            "a field holds at most one filter `[?…]`".to_owned()
        } else if self.descendants > 1 {
            "a field holds at most one `..`".to_owned()
        } else if self.roots > 0 {
            "a field's filter reads from `@`, never from `$`".to_owned()
        } else if self.alone > 0 {
            "a field's filter reads paths below `@`, such as `@.name`, never `@` alone".to_owned()
        } else if self.commas > 0 {
            "a field selects one thing in each bracket, with no comma: ask for each in a field of \
             its own"
                .to_owned()
        } else {
            return Ok(());
        };
        Err(invalid(refused))
    }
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
        let one = |field: &str| parsed_on_a_worker_s_stack(vec![field.to_owned()]);
        let refused = Err(twigo_ipc::ErrorCode::McpInvalidArgument);
        let parentheses =
            |depth: usize| format!("$[?{}@.a{}]", "(".repeat(depth), ")".repeat(depth));
        assert_eq!(one(&parentheses(1_000)), refused);
        assert!(parentheses(250).len() <= FIELD);
        assert_eq!(one(&parentheses(250)), refused);
        assert_eq!(one(&parentheses(DEPTH - 1)), Ok(()));
        assert_eq!(one(&parentheses(DEPTH)), refused);
        let hidden = format!(
            "$[?@.b == '{}' && {}@.a{}]",
            ")".repeat(DEPTH),
            "(".repeat(DEPTH),
            ")".repeat(DEPTH)
        );
        assert_eq!(one(&hidden), refused);
        let quoted = "([".repeat(DEPTH);
        assert_eq!(
            one(&format!("$.metadata.labels['{quoted}?$..a..b,c']")),
            Ok(())
        );
        assert_eq!(one(&format!("$['\\'{quoted}']")), Ok(()));

        let prefix = "$.metadata.labels['";
        let long = |length: usize| format!("{prefix}{}']", "a".repeat(length - prefix.len() - 2));
        assert_eq!(one(&long(FIELD)), Ok(()));
        assert_eq!(one(&long(FIELD + 1)), refused);
        assert_eq!(
            parsed_on_a_worker_s_stack(vec!["$.a".to_owned(); FIELDS]),
            Ok(())
        );
        assert_eq!(
            parsed_on_a_worker_s_stack(vec!["$.a".to_owned(); FIELDS + 1]),
            refused
        );
    }

    #[test]
    fn a_field_says_nothing_whose_cost_grows_faster_than_the_object() {
        let one = |field: &str| parsed_on_a_worker_s_stack(vec![field.to_owned()]);
        let refused = Err(twigo_ipc::ErrorCode::McpInvalidArgument);
        for field in [
            "$..[?@.*.* || count(@.*) > 1]",
            "$.spec.containers[?@.name == 'app'].image",
            "$.items[?count(@..name) > 0].metadata",
            "$.a[-1:0:-1].b..*",
            "$.a[?@ .b == 1]",
            "$.a[?@ [\"b\"] == 1]",
            "$.a[?length(@ .b) > 1]",
            "$.a[?@\t\n.b]",
        ] {
            assert_eq!(one(field), Ok(()), "{field}");
        }
        for field in [
            "$.data[?$.data[?$.data[*]]]",
            "$.a[?@.b].c[?@.d]",
            "$..a..b",
            "$.items[?count(@..a) > count(@..b)]",
            "$.a[?count($.b) > 0]",
            "$[*,*][*,*]",
            "$..[?match(@, 'a')]",
            "$..[?@!=@||@!=@]",
            "$.args[?@ == 'x']",
            "$.a[?@ == 1]",
            "$.a[?length(@ ) > 1]",
            "$..[?value(@) == value(@.a)]",
            "$[?length(@)>1]",
        ] {
            assert_eq!(one(field), refused, "{field}");
        }
    }

    #[test]
    fn one_field_of_a_call_at_most_walks_the_object_at_each_node() {
        let refused = Err(twigo_ipc::ErrorCode::McpInvalidArgument);
        let plain = vec!["$.spec.*.*[0]".to_owned(); FIELDS - 1];
        for walking in ["$..[?@.a == @.a]", "$..name", "$.items[?@['a'][0]]"] {
            let mut fields = plain.clone();
            fields.push(walking.to_owned());
            assert_eq!(parsed_on_a_worker_s_stack(fields), Ok(()), "{walking}");
        }
        for second in ["$.a[?@.b]", "$..b", "$.c['@'][?@.d]"] {
            let fields = vec!["$..a".to_owned(), second.to_owned()];
            assert_eq!(parsed_on_a_worker_s_stack(fields), refused, "{second}");
        }
    }
}
