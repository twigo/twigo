//! Every text of an answer to an agent, which the cap scans for
//! credentials (`twigo_redact::mask_credentials`, and `mask_header` in each
//! object) before it cuts the answer: the answer is JSON, so each string in
//! it is one, whatever field holds it.

use serde_json::Value;

/// Masks each credential the texts of `value` hold, and says how many.
pub(super) fn mask(value: &mut Value) -> usize {
    match value {
        Value::String(text) => twigo_redact::mask_credentials(text),
        Value::Array(items) => items.iter_mut().map(mask).sum(),
        Value::Object(map) => {
            twigo_redact::mask_header(map) + map.values_mut().map(mask).sum::<usize>()
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde::Serialize;
    use serde_json::{Map, json};
    use twigo_ipc::mcp::{
        AccessAnswer, AccessCheck, AccessResult, Answer, ContextEntry, ContextsResult,
        DescribeResult, Event, EventsResult, GetResult, GrantEntry, Header, ListResult, ListRow,
        LogBound, LogEntry, LogsResult, Regarding, SchemaField, SchemaResult, Truncated,
    };
    use twigo_ipc::{Level, Mode, Namespaces, ObjectEvent};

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

    fn masked(answer: impl Serialize, texts: usize) {
        let mut answer = serde_json::to_value(answer).unwrap();
        assert_eq!(mask(&mut answer), texts);
        let shown = answer.to_string();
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
                        namespaces: Namespaces::Only(BTreeSet::from([key()])),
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
        let mut got = serde_json::to_value(GetResult {
            header: header(),
            object: Map::from_iter([(
                "spec".to_owned(),
                json!({"containers": [probe("Bearer t0k")]}),
            )]),
        })
        .unwrap();
        assert_eq!(mask(&mut got), 3);
        assert_eq!(got["object"]["spec"]["containers"][0], probe("<10 bytes>"));
    }
}
