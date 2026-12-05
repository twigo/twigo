//! Every text of an answer to an agent, which the cap's reads scan for
//! credentials (`twigo_redact::mask_credentials`, and `mask_header` in each
//! object) before they cut it. Each
//! part lists its fields whole, so a field added to an answer is a text to
//! scan or a value that holds none.

use serde_json::{Map, Value};
use twigo_ipc::ObjectEvent;
use twigo_ipc::mcp::{
    AccessAnswer, AccessCheck, AccessResult, ContextEntry, ContextsResult, DescribeResult, Event,
    EventsResult, GetResult, GrantEntry, GrantedNamespaces, Header, ListResult, ListRow, LogEntry,
    LogsResult, Regarding, SchemaField, SchemaResult, Truncated,
};

/// A part of an answer whose texts may quote a credential.
pub(super) trait Texts {
    /// Masks each credential its texts hold, and says how many.
    fn mask(&mut self) -> usize;
}

impl Texts for String {
    fn mask(&mut self) -> usize {
        twigo_redact::mask_credentials(self)
    }
}

impl<T: Texts> Texts for Option<T> {
    fn mask(&mut self) -> usize {
        self.as_mut().map_or(0, Texts::mask)
    }
}

impl<T: Texts> Texts for Vec<T> {
    fn mask(&mut self) -> usize {
        self.iter_mut().map(Texts::mask).sum()
    }
}

impl Texts for Value {
    fn mask(&mut self) -> usize {
        match self {
            Value::String(text) => text.mask(),
            Value::Array(items) => items.mask(),
            Value::Object(map) => map.mask(),
            Value::Null | Value::Bool(_) | Value::Number(_) => 0,
        }
    }
}

impl Texts for Map<String, Value> {
    fn mask(&mut self) -> usize {
        twigo_redact::mask_header(self) + self.values_mut().map(Texts::mask).sum::<usize>()
    }
}

impl Texts for Header {
    fn mask(&mut self) -> usize {
        let Header {
            context,
            environment: _,
            mode: _,
            cluster,
        } = self;
        context.mask() + cluster.mask()
    }
}

impl Texts for Truncated {
    fn mask(&mut self) -> usize {
        let Truncated {
            returned: _,
            narrow_with,
            cap: _,
        } = self;
        narrow_with.mask()
    }
}

impl Texts for ContextsResult {
    fn mask(&mut self) -> usize {
        let ContextsResult {
            contexts,
            truncated,
        } = self;
        contexts.mask() + truncated.mask()
    }
}

impl Texts for ContextEntry {
    fn mask(&mut self) -> usize {
        let ContextEntry {
            name,
            environment: _,
            mode: _,
            cluster,
            grant,
        } = self;
        name.mask() + cluster.mask() + grant.mask()
    }
}

impl Texts for GrantEntry {
    fn mask(&mut self) -> usize {
        let GrantEntry {
            namespaces,
            logs: _,
            moved: _,
        } = self;
        match namespaces {
            GrantedNamespaces::All => 0,
            GrantedNamespaces::Only(namespaces) => namespaces.mask(),
        }
    }
}

impl Texts for ListResult {
    fn mask(&mut self) -> usize {
        let ListResult {
            header,
            kind,
            columns,
            rows,
            truncated,
        } = self;
        header.mask() + kind.mask() + columns.mask() + rows.mask() + truncated.mask()
    }
}

impl Texts for ListRow {
    fn mask(&mut self) -> usize {
        let ListRow {
            namespace,
            name,
            cells,
            object,
        } = self;
        namespace.mask() + name.mask() + cells.mask() + object.mask()
    }
}

impl Texts for GetResult {
    fn mask(&mut self) -> usize {
        let GetResult { header, object } = self;
        header.mask() + object.mask()
    }
}

impl Texts for DescribeResult {
    fn mask(&mut self) -> usize {
        let DescribeResult { header, overview } = self;
        header.mask() + overview.mask()
    }
}

impl Texts for EventsResult {
    fn mask(&mut self) -> usize {
        let EventsResult {
            header,
            events,
            truncated,
        } = self;
        header.mask() + events.mask() + truncated.mask()
    }
}

impl Texts for Event {
    fn mask(&mut self) -> usize {
        let Event { regarding, event } = self;
        let Regarding {
            kind,
            namespace,
            name,
        } = regarding;
        let ObjectEvent {
            kind: type_,
            reason,
            message,
            source,
            count: _,
            first,
            last,
            field_path,
        } = event;
        kind.mask()
            + namespace.mask()
            + name.mask()
            + type_.mask()
            + reason.mask()
            + message.mask()
            + source.mask()
            + first.mask()
            + last.mask()
            + field_path.mask()
    }
}

impl Texts for LogsResult {
    fn mask(&mut self) -> usize {
        let LogsResult {
            header,
            entries,
            pods,
            pods_total: _,
            truncated: _,
        } = self;
        header.mask() + entries.mask() + pods.mask()
    }
}

impl Texts for LogEntry {
    fn mask(&mut self) -> usize {
        let LogEntry {
            at,
            pod,
            container,
            level: _,
            text,
        } = self;
        at.mask() + pod.mask() + container.mask() + text.mask()
    }
}

impl Texts for SchemaResult {
    fn mask(&mut self) -> usize {
        let SchemaResult {
            header,
            kind,
            api_version,
            path,
            r#type,
            definition,
            description,
            fields,
        } = self;
        header.mask()
            + kind.mask()
            + api_version.mask()
            + path.mask()
            + r#type.mask()
            + definition.mask()
            + description.mask()
            + fields.mask()
    }
}

impl Texts for SchemaField {
    fn mask(&mut self) -> usize {
        let SchemaField {
            name,
            r#type,
            definition,
            description,
            required: _,
            nested: _,
        } = self;
        name.mask() + r#type.mask() + definition.mask() + description.mask()
    }
}

impl Texts for AccessResult {
    fn mask(&mut self) -> usize {
        let AccessResult { header, checks } = self;
        header.mask() + checks.mask()
    }
}

impl Texts for AccessAnswer {
    fn mask(&mut self) -> usize {
        let AccessAnswer { check, answer: _ } = self;
        let AccessCheck {
            verb,
            kind,
            subresource,
            namespace,
            name,
        } = check;
        verb.mask() + kind.mask() + subresource.mask() + namespace.mask() + name.mask()
    }
}

#[cfg(test)]
mod tests {
    use serde::Serialize;
    use serde_json::json;
    use twigo_ipc::mcp::{Answer, LogBound};
    use twigo_ipc::{Level, Mode};

    use super::*;

    const KEY: &str = "AKIAIOSFODNN7EXAMPLE";

    fn key() -> String {
        KEY.to_owned()
    }

    fn header() -> Header {
        Header {
            context: key(),
            environment: None,
            mode: Mode::ReadOnly,
            cluster: key(),
        }
    }

    fn truncated() -> Option<Truncated> {
        Some(Truncated {
            returned: 1,
            narrow_with: vec![key()],
            cap: None,
        })
    }

    fn masked(mut answer: impl Texts + Serialize, texts: usize) {
        assert_eq!(answer.mask(), texts);
        let shown = serde_json::to_string(&answer).unwrap();
        assert!(!shown.contains(KEY), "{shown}");
        assert_eq!(shown.matches("<20 bytes>").count(), texts, "{shown}");
    }

    #[test]
    fn every_text_of_every_answer_is_scanned() {
        masked(
            ContextsResult {
                contexts: vec![ContextEntry {
                    name: key(),
                    environment: None,
                    mode: Mode::Guarded,
                    cluster: Some(key()),
                    grant: Some(GrantEntry {
                        namespaces: GrantedNamespaces::Only(vec![key()]),
                        logs: true,
                        moved: false,
                    }),
                }],
                truncated: truncated(),
            },
            4,
        );
        masked(
            ListResult {
                header: header(),
                kind: key(),
                columns: vec![key()],
                rows: vec![ListRow {
                    namespace: Some(key()),
                    name: key(),
                    cells: vec![json!(KEY), json!(1)],
                    object: Some(Map::from_iter([("k".to_owned(), json!({"a": [KEY]}))])),
                }],
                truncated: truncated(),
            },
            9,
        );
        masked(
            GetResult {
                header: header(),
                object: Map::from_iter([("k".to_owned(), json!(KEY))]),
            },
            3,
        );
        masked(
            DescribeResult {
                header: header(),
                overview: Map::from_iter([("k".to_owned(), json!([KEY, null, true]))]),
            },
            3,
        );
        masked(
            EventsResult {
                header: header(),
                events: vec![Event {
                    regarding: Regarding {
                        kind: key(),
                        namespace: Some(key()),
                        name: key(),
                    },
                    event: ObjectEvent {
                        kind: key(),
                        reason: key(),
                        message: key(),
                        source: key(),
                        count: 1,
                        first: Some(key()),
                        last: Some(key()),
                        field_path: Some(key()),
                    },
                }],
                truncated: truncated(),
            },
            13,
        );
        masked(
            LogsResult {
                header: header(),
                entries: vec![LogEntry {
                    at: key(),
                    pod: key(),
                    container: key(),
                    level: Some(Level::Warn),
                    text: key(),
                }],
                pods: vec![key()],
                pods_total: 1,
                truncated: vec![LogBound::Cap],
            },
            7,
        );
        masked(
            SchemaResult {
                header: header(),
                kind: key(),
                api_version: key(),
                path: key(),
                r#type: key(),
                definition: Some(key()),
                description: Some(key()),
                fields: vec![SchemaField {
                    name: key(),
                    r#type: key(),
                    definition: Some(key()),
                    description: Some(key()),
                    required: false,
                    nested: false,
                }],
            },
            12,
        );
        masked(
            AccessResult {
                header: header(),
                checks: vec![AccessAnswer {
                    check: AccessCheck {
                        verb: key(),
                        kind: key(),
                        subresource: Some(key()),
                        namespace: Some(key()),
                        name: Some(key()),
                    },
                    answer: Answer::Allowed,
                }],
            },
            7,
        );
    }

    #[test]
    fn a_header_s_value_beside_its_name_is_masked_in_any_object() {
        let headers = |value: &str| json!([{"name": "Authorization", "value": value}, {"name": "Accept", "value": "*/*"}]);
        let probe =
            |value: &str| json!({"livenessProbe": {"httpGet": {"httpHeaders": headers(value)}}});
        let mut got = GetResult {
            header: header(),
            object: Map::from_iter([(
                "spec".to_owned(),
                json!({"containers": [probe("Bearer t0k")]}),
            )]),
        };
        assert_eq!(got.mask(), 3);
        assert_eq!(got.object["spec"]["containers"][0], probe("<10 bytes>"));
    }
}
