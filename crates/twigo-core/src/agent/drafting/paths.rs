//! The field paths a server names in its answer to a dry run, as an agent
//! reads them: none goes further into what the agent's view of the object
//! hides than the path that view hides.

use serde_json::{Map, Value};

/// An object and the paths that the agent's view of it hides, against which
/// the paths a server names of it are read.
pub(super) struct Hiding<'a> {
    object: &'a Value,
    hidden: Vec<Vec<String>>,
}

impl<'a> Hiding<'a> {
    pub(super) fn new(object: &'a Value, hidden: Vec<Vec<String>>) -> Self {
        Self { object, hidden }
    }

    /// `path` as a server names a field of the object, Server-Side Apply's
    /// `.spec.containers[name="app"].image` or a validation's
    /// `spec.containers[0].image`, read step by step through the object, a
    /// name that does not part at each dot where the object holds a key with
    /// dots: cut after the first step that reaches a path the view hides,
    /// that step named by its key or index, never by the keys or the value
    /// of a list's item; and cut before a step that does not read as one
    /// where a path the view hides lies under the steps before it. A step
    /// the object does not hold reaches nothing it hides.
    pub(super) fn path(&self, path: &str) -> String {
        let mut value = self.object;
        let mut at: Vec<String> = Vec::new();
        let mut start = 0;
        while start < path.len() {
            let Some((mut end, step)) = step(path, start) else {
                if self.hidden.iter().any(|hidden| hidden.starts_with(&at)) {
                    return path[..start].to_owned();
                }
                return path.to_owned();
            };
            let reached = step.reach(value).or_else(|| match (&step, value) {
                (Step::Name(name), Value::Object(fields)) => {
                    let from = end - name.len();
                    let (key, found) = dotted(fields, &path[from..])?;
                    end = from + key.len();
                    Some((key.clone(), found))
                }
                _ => None,
            });
            let Some((token, found)) = reached else {
                return path.to_owned();
            };
            at.push(token);
            if self.hidden.iter().any(|hidden| at.starts_with(hidden)) {
                return match step {
                    Step::Name(_) | Step::Key(_) | Step::Index(_) => path[..end].to_owned(),
                    Step::Keys(_) | Step::Item(_) => {
                        format!("{}[{}]", &path[..start], at[at.len() - 1])
                    }
                };
            }
            value = found;
            start = end;
        }
        path.to_owned()
    }
}

/// The longest key of `fields` that holds a dot and that `rest` starts
/// with, up to the end of a step, and what it holds.
fn dotted<'v>(fields: &'v Map<String, Value>, rest: &str) -> Option<(&'v String, &'v Value)> {
    fields
        .iter()
        .filter(|(key, _)| {
            key.contains('.')
                && rest
                    .strip_prefix(key.as_str())
                    .is_some_and(|after| after.is_empty() || after.starts_with(['.', '[']))
        })
        .max_by_key(|(key, _)| key.len())
}

/// A step of a path.
enum Step {
    /// A field or a map's key after a dot, or first: `.name`, `name`.
    Name(String),
    /// A map's key in brackets: `[key]`.
    Key(String),
    /// A list's index, or a map's key of digits: `[0]`.
    Index(String),
    /// A list's item by its keys: `[name="app",port=80]`.
    Keys(Map<String, Value>),
    /// A list's item by its value: `[="value"]`.
    Item(Value),
}

impl Step {
    /// The key or index the step reaches in `value`, and what it holds there.
    fn reach<'v>(&self, value: &'v Value) -> Option<(String, &'v Value)> {
        let item = |items: &'v [Value], picks: &dyn Fn(&Value) -> bool| {
            let index = items.iter().position(picks)?;
            Some((index.to_string(), &items[index]))
        };
        match (self, value) {
            (Self::Name(key) | Self::Key(key) | Self::Index(key), Value::Object(fields)) => {
                fields.get(key).map(|found| (key.clone(), found))
            }
            (Self::Index(index), Value::Array(items)) => {
                let index: usize = index.parse().ok()?;
                items.get(index).map(|found| (index.to_string(), found))
            }
            (Self::Keys(keys), Value::Array(items)) => item(items, &|item| {
                keys.iter().all(|(key, value)| item.get(key) == Some(value))
            }),
            (Self::Item(wanted), Value::Array(items)) => item(items, &|item| item == wanted),
            _ => None,
        }
    }
}

/// The step of `path` that starts at `start`, and where it ends; none where
/// what starts there reads as no step.
fn step(path: &str, start: usize) -> Option<(usize, Step)> {
    let rest = &path[start..];
    if let Some(inside) = rest.strip_prefix('[') {
        if let Some(value) = inside.strip_prefix('=') {
            let (value, used) = json(value)?;
            let end = start + 2 + used;
            return path[end..]
                .starts_with(']')
                .then_some((end + 1, Step::Item(value)));
        }
        if let Some((keys, used)) = keys(inside) {
            return Some((start + 1 + used, Step::Keys(keys)));
        }
        let close = inside.find(']')?;
        let key = inside[..close].to_owned();
        let step = if !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_digit()) {
            Step::Index(key)
        } else {
            Step::Key(key)
        };
        return Some((start + 1 + close + 1, step));
    }
    let skipped = match rest.strip_prefix('.') {
        Some(_) => 1,
        None if start == 0 => 0,
        None => return None,
    };
    let name = &rest[skipped..];
    let length = name.find(['.', '[']).unwrap_or(name.len());
    (length > 0).then(|| {
        (
            start + skipped + length,
            Step::Name(name[..length].to_owned()),
        )
    })
}

/// The keys of a list's item as Server-Side Apply names them, each a name,
/// `=` and a JSON value, `name="app",port=80]`, and the bytes they take with
/// the `]`.
fn keys(text: &str) -> Option<(Map<String, Value>, usize)> {
    let mut keys = Map::new();
    let mut at = 0;
    loop {
        let equals = text[at..].find('=')?;
        let name = &text[at..at + equals];
        if name.is_empty() || name.contains(['[', ']', ',']) {
            return None;
        }
        let (value, used) = json(&text[at + equals + 1..])?;
        keys.insert(name.to_owned(), value);
        at += equals + 1 + used;
        match text[at..].bytes().next()? {
            b',' => at += 1,
            b']' => return Some((keys, at + 1)),
            _ => return None,
        }
    }
}

/// The JSON value at the start of `text`, and the bytes it takes.
fn json(text: &str) -> Option<(Value, usize)> {
    let mut values = serde_json::Deserializer::from_str(text).into_iter::<Value>();
    let value = values.next()?.ok()?;
    Some((value, values.byte_offset()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn hidden(paths: &[&[&str]]) -> Vec<Vec<String>> {
        paths
            .iter()
            .map(|path| path.iter().map(|step| (*step).to_owned()).collect())
            .collect()
    }

    #[test]
    fn a_path_that_reaches_a_hidden_path_is_cut_there_and_names_no_item_by_its_values() {
        let object = json!({
            "metadata": {"annotations": {"kapp.k14s.io/original": "<9 bytes>"}, "labels": {"tier": "db"}},
            "spec": {
                "values": {"auth": {"password": "<8 bytes>"}, "ingress.class": {"key": "<6 bytes>"}},
                "manifest": {"kind": "Secret", "extra": {"copy": "s3cret"}},
                "containers": [{"name": "app", "env": [{"name": "TOKEN", "value": "<5 bytes>"}]}],
                "hosts": ["s3cret.example"],
            },
        });
        let hiding = Hiding::new(
            &object,
            hidden(&[
                &["metadata", "annotations", "kapp.k14s.io/original"],
                &["spec", "values", "auth", "password"],
                &["spec", "values", "ingress.class", "key"],
                &["spec", "manifest", "extra"],
                &["spec", "containers", "0", "env", "0", "value"],
                &["spec", "hosts", "0"],
            ]),
        );

        for (path, shown) in [
            (".spec.values.auth.password", ".spec.values.auth.password"),
            (
                ".spec.values.ingress.class.key.inner",
                ".spec.values.ingress.class.key",
            ),
            (".spec.manifest.extra.copy", ".spec.manifest.extra"),
            ("spec.manifest.extra[copy]", "spec.manifest.extra"),
            (
                r#".spec.containers[name="app"].env[name="TOKEN"].value"#,
                r#".spec.containers[name="app"].env[name="TOKEN"].value"#,
            ),
            (
                "spec.containers[0].env[0].value.inner",
                "spec.containers[0].env[0].value",
            ),
            (r#".spec.hosts[="s3cret.example"]"#, ".spec.hosts[0]"),
            (
                "metadata.annotations.kapp.k14s.io/original",
                "metadata.annotations.kapp.k14s.io/original",
            ),
            (
                "metadata.annotations[kapp.k14s.io/original]",
                "metadata.annotations[kapp.k14s.io/original]",
            ),
            (".spec.manifest.extra.!", ".spec.manifest.extra"),
            (".spec.manifest..extra", ".spec.manifest"),
            (".metadata.labels.tier", ".metadata.labels.tier"),
            ("spec.replicas", "spec.replicas"),
            (".spec.manifest.kind", ".spec.manifest.kind"),
        ] {
            assert_eq!(hiding.path(path), shown, "{path}");
        }
    }
}
