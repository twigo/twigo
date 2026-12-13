//! The writes of the last hour that the managedFields of a list's objects remember (ARCHITECTURE
//! 3.3), read once from a Metadata list for the home's What changed: each entry keeps its manager,
//! its operation, its time and whether its fields hold `spec.template`, and the fields themselves,
//! which are most of the list's bytes, are skipped as they are read. Nothing is kept of an object
//! that was not written in the hour.

use std::borrow::Cow;
use std::fmt;

use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
use twigo_kinds::managed::{Operation, Write};

use crate::decode::{Decode, DecodeError, Event, ListMeta, Page, nullable};
use crate::meta::{StrIs, timestamp};

/// How far back a write counts, from the moment the page it was read from arrived.
pub const HOUR: SignedDuration = SignedDuration::from_hours(1);

/// An object written in the last hour, with its writes: those of a status subresource are left
/// out, being what a controller reports of what it saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub namespace: Option<Box<str>>,
    pub name: Box<str>,
    pub uid: Box<str>,
    pub writes: Vec<Write>,
}

/// Decodes the lists of one read of a collection: it keeps the objects written in the last hour,
/// and no watch follows it.
#[derive(Debug, Default)]
pub struct WriteDecoder;

#[derive(Deserialize)]
struct RawList<'a> {
    #[serde(borrow)]
    kind: Option<Cow<'a, str>>,
    #[serde(default)]
    metadata: ListMeta,
    #[serde(default, borrow, deserialize_with = "nullable")]
    items: Vec<RawObject<'a>>,
}

#[derive(Deserialize)]
struct RawObject<'a> {
    #[serde(default, borrow)]
    metadata: RawMeta<'a>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMeta<'a> {
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
    #[serde(borrow)]
    namespace: Option<Cow<'a, str>>,
    #[serde(borrow)]
    uid: Option<Cow<'a, str>>,
    #[serde(default, borrow, deserialize_with = "nullable")]
    managed_fields: Vec<RawEntry<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawEntry<'a> {
    #[serde(borrow)]
    manager: Option<Cow<'a, str>>,
    #[serde(borrow)]
    operation: Option<Cow<'a, str>>,
    #[serde(borrow)]
    subresource: Option<Cow<'a, str>>,
    #[serde(default, deserialize_with = "timestamp")]
    time: Option<Timestamp>,
    #[serde(default, deserialize_with = "owns_template")]
    fields_v1: bool,
}

impl RawEntry<'_> {
    /// The write it says, if it is of the last hour from `since` and not a status write.
    fn write(self, since: Timestamp) -> Option<Write> {
        let operation = match self.operation.as_deref()? {
            "Apply" => Operation::Apply,
            "Update" => Operation::Update,
            _ => return None,
        };
        let subresource = self.subresource.filter(|name| !name.is_empty());
        let write = Write {
            manager: self.manager.filter(|name| !name.is_empty())?.into_owned(),
            operation,
            subresource: subresource.map(Cow::into_owned),
            time: self.time.filter(|time| *time >= since),
            template: self.fields_v1,
        };
        (write.time.is_some() && !write.is_status()).then_some(write)
    }
}

/// Whether an entry's `fieldsV1` holds `f:spec` holding `f:template`, with every other field
/// skipped without being kept.
fn owns_template<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    struct Fields;
    struct Spec;

    impl<'de> Visitor<'de> for Fields {
        type Value = bool;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a set of fields")
        }

        fn visit_unit<E>(self) -> Result<bool, E> {
            Ok(false)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<bool, A::Error> {
            let mut template = false;
            while let Some(spec) = map.next_key_seed(StrIs("f:spec"))? {
                if spec {
                    template |= map.next_value_seed(Spec)?;
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            Ok(template)
        }
    }

    impl<'de> serde::de::DeserializeSeed<'de> for Spec {
        type Value = bool;

        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<bool, D::Error> {
            deserializer.deserialize_any(self)
        }
    }

    impl<'de> Visitor<'de> for Spec {
        type Value = bool;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a set of fields")
        }

        fn visit_unit<E>(self) -> Result<bool, E> {
            Ok(false)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<bool, A::Error> {
            let mut template = false;
            while let Some(found) = map.next_key_seed(StrIs("f:template"))? {
                template |= found;
                map.next_value::<IgnoredAny>()?;
            }
            Ok(template)
        }
    }

    deserializer.deserialize_any(Fields)
}

impl Decode for WriteDecoder {
    type Item = Written;

    fn decode_list(
        &mut self,
        body: &[u8],
        received: Timestamp,
    ) -> Result<Page<Written>, DecodeError> {
        let list: RawList<'_> = serde_json::from_slice(body)?;
        match list.kind.as_deref() {
            Some(kind @ ("Status" | "Table")) => {
                return Err(DecodeError::UnexpectedKind(kind.into()));
            }
            Some(_) => {}
            None => return Err(DecodeError::Missing("kind")),
        }
        let since = received.checked_sub(HOUR).unwrap_or(Timestamp::MIN);
        let mut items = Vec::new();
        for RawObject { metadata } in list.items {
            let writes: Vec<Write> = metadata
                .managed_fields
                .into_iter()
                .filter_map(|entry| entry.write(since))
                .collect();
            if writes.is_empty() {
                continue;
            }
            items.push(Written {
                namespace: metadata
                    .namespace
                    .map(|namespace| namespace.as_ref().into()),
                name: metadata
                    .name
                    .ok_or(DecodeError::Missing("metadata.name"))?
                    .as_ref()
                    .into(),
                uid: metadata
                    .uid
                    .ok_or(DecodeError::Missing("metadata.uid"))?
                    .as_ref()
                    .into(),
                writes,
            });
        }
        Ok(list.metadata.into_page(items))
    }

    /// A read of writes is a list read once, which no watch follows.
    fn decode_event(&mut self, _: &[u8], _: Timestamp) -> Result<Event<Written>, DecodeError> {
        Err(DecodeError::UnexpectedKind("WatchEvent".into()))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use twigo_kube::client::Budgets;

    use super::*;
    use crate::fake::Fake;
    use crate::once::{self, Here};
    use crate::request::{Collection, Format, Selectors};

    const NOW: &str = "2026-12-12T12:00:00Z";

    fn now() -> Timestamp {
        NOW.parse().unwrap()
    }

    fn entry(manager: &str, operation: &str, subresource: Option<&str>, time: &str) -> Value {
        let mut entry = json!({
            "manager": manager,
            "operation": operation,
            "apiVersion": "apps/v1",
            "time": time,
            "fieldsType": "FieldsV1",
            "fieldsV1": { "f:spec": { "f:replicas": {} } },
        });
        if let Some(subresource) = subresource {
            entry["subresource"] = json!(subresource);
        }
        entry
    }

    fn template(mut entry: Value) -> Value {
        entry["fieldsV1"] = json!({
            "f:metadata": { "f:labels": { "f:app": {} } },
            "f:spec": { "f:template": { "f:spec": { "f:containers": {
                "k:{\"name\":\"api\"}": { ".": {}, "f:image": {}, "f:name": {} }
            } } } },
        });
        entry
    }

    fn object(name: &str, entries: Vec<Value>) -> Value {
        json!({
            "metadata": {
                "name": name,
                "namespace": "payments",
                "uid": format!("uid-{name}"),
                "managedFields": entries,
            },
        })
    }

    fn list(kind: &str, items: Vec<Value>, continued: Option<&str>) -> Vec<u8> {
        let mut metadata = json!({ "resourceVersion": "7" });
        if let Some(token) = continued {
            metadata["continue"] = json!(token);
        }
        serde_json::to_vec(&json!({
            "kind": kind,
            "apiVersion": "meta.k8s.io/v1",
            "metadata": metadata,
            "items": items,
        }))
        .unwrap()
    }

    fn decode(items: Vec<Value>) -> Vec<Written> {
        let body = list("PartialObjectMetadataList", items, None);
        WriteDecoder.decode_list(&body, now()).unwrap().items
    }

    #[test]
    fn an_object_keeps_each_entrys_manager_operation_subresource_and_time_and_whether_it_owns_the_template()
     {
        let written = decode(vec![object(
            "checkout-api",
            vec![
                template(entry(
                    "kubectl-client-side-apply",
                    "Update",
                    None,
                    "2026-12-12T11:50:00Z",
                )),
                entry("kubectl", "Update", Some("scale"), "2026-12-12T11:55:00Z"),
                entry("ci-deploy", "Apply", None, "2026-12-12T11:59:00Z"),
            ],
        )]);
        assert_eq!(
            written,
            [Written {
                namespace: Some("payments".into()),
                name: "checkout-api".into(),
                uid: "uid-checkout-api".into(),
                writes: vec![
                    Write {
                        manager: "kubectl-client-side-apply".to_owned(),
                        operation: Operation::Update,
                        subresource: None,
                        time: Some("2026-12-12T11:50:00Z".parse().unwrap()),
                        template: true,
                    },
                    Write {
                        manager: "kubectl".to_owned(),
                        operation: Operation::Update,
                        subresource: Some("scale".to_owned()),
                        time: Some("2026-12-12T11:55:00Z".parse().unwrap()),
                        template: false,
                    },
                    Write {
                        manager: "ci-deploy".to_owned(),
                        operation: Operation::Apply,
                        subresource: None,
                        time: Some("2026-12-12T11:59:00Z".parse().unwrap()),
                        template: false,
                    },
                ],
            }]
        );
    }

    #[test]
    fn only_a_spec_that_holds_the_template_owns_it() {
        let owning = |fields: Value| {
            let mut write = entry("a", "Update", None, "2026-12-12T11:50:00Z");
            write["fieldsV1"] = fields;
            decode(vec![object("api", vec![write])])[0].writes[0].template
        };
        assert!(owning(json!({ "f:spec": { "f:template": {} } })));
        assert!(owning(
            json!({ "f:status": { "f:a": {} }, "f:spec": { "f:replicas": {}, "f:template": { "f:x": {} } } })
        ));
        assert!(!owning(json!({ "f:spec": { "f:replicas": {} } })));
        assert!(!owning(json!({ "f:metadata": { "f:template": {} } })));
        assert!(!owning(json!({ "f:status": { "f:template": {} } })));
        assert!(!owning(json!({})));
        assert!(!owning(Value::Null));
    }

    #[test]
    fn writes_through_the_status_subresource_are_left_out_and_so_is_an_object_with_nothing_else() {
        let written = decode(vec![
            object(
                "api",
                vec![
                    entry(
                        "kube-controller-manager",
                        "Update",
                        Some("status"),
                        "2026-12-12T11:59:00Z",
                    ),
                    entry("kubectl", "Update", None, "2026-12-12T11:58:00Z"),
                ],
            ),
            object(
                "web",
                vec![entry(
                    "kube-controller-manager",
                    "Update",
                    Some("status"),
                    "2026-12-12T11:59:00Z",
                )],
            ),
        ]);
        assert_eq!(written.len(), 1);
        assert_eq!(&*written[0].name, "api");
        let managers: Vec<&str> = written[0]
            .writes
            .iter()
            .map(|write| write.manager.as_str())
            .collect();
        assert_eq!(managers, ["kubectl"]);
    }

    #[test]
    fn a_write_is_kept_from_the_hour_before_the_page_arrived_on() {
        let written = decode(vec![
            object(
                "old",
                vec![entry("kubectl", "Update", None, "2026-12-12T10:59:59Z")],
            ),
            object(
                "edge",
                vec![entry("kubectl", "Update", None, "2026-12-12T11:00:00Z")],
            ),
            object(
                "mixed",
                vec![
                    entry("helm", "Update", None, "2026-12-12T09:00:00Z"),
                    entry("ci-deploy", "Apply", None, "2026-12-12T11:30:00Z"),
                ],
            ),
        ]);
        let found: Vec<(&str, Vec<&str>)> = written
            .iter()
            .map(|object| {
                (
                    &*object.name,
                    object
                        .writes
                        .iter()
                        .map(|write| write.manager.as_str())
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [("edge", vec!["kubectl"]), ("mixed", vec!["ci-deploy"])]
        );
    }

    #[test]
    fn an_entry_of_another_operation_without_a_manager_or_without_a_time_is_no_write() {
        let mut nameless = entry("x", "Update", None, "2026-12-12T11:50:00Z");
        nameless.as_object_mut().unwrap().remove("manager");
        let mut untimed = entry("x", "Update", None, "2026-12-12T11:50:00Z");
        untimed.as_object_mut().unwrap().remove("time");
        let mut null_time = entry("x", "Update", None, "2026-12-12T11:50:00Z");
        null_time["time"] = Value::Null;
        let written = decode(vec![object(
            "api",
            vec![
                entry("x", "Patch", None, "2026-12-12T11:50:00Z"),
                nameless,
                untimed,
                null_time,
            ],
        )]);
        assert!(written.is_empty());
    }

    #[test]
    fn a_page_keeps_its_continue_token_and_resource_version() {
        let body = list(
            "PartialObjectMetadataList",
            vec![object(
                "api",
                vec![entry("kubectl", "Update", None, "2026-12-12T11:50:00Z")],
            )],
            Some("next"),
        );
        let page = WriteDecoder.decode_list(&body, now()).unwrap();
        assert_eq!(page.continue_token.as_deref(), Some("next"));
        assert_eq!(&*page.resource_version, "7");
        assert_eq!(page.items.len(), 1);
    }

    #[test]
    fn a_server_that_sends_no_metadata_is_read_from_the_metadata_of_its_objects() {
        let mut full = object(
            "api",
            vec![entry("kubectl", "Update", None, "2026-12-12T11:50:00Z")],
        );
        full["spec"] = json!({ "replicas": 3, "template": { "spec": { "containers": [] } } });
        full["status"] = json!({ "readyReplicas": 3 });
        let body = list("DeploymentList", vec![full], None);
        let page = WriteDecoder.decode_list(&body, now()).unwrap();
        assert_eq!(page.items.len(), 1);
    }

    #[test]
    fn a_status_or_a_table_or_a_body_with_no_kind_is_no_list_of_objects() {
        for kind in ["Status", "Table"] {
            let body = list(kind, Vec::new(), None);
            assert!(matches!(
                WriteDecoder.decode_list(&body, now()),
                Err(DecodeError::UnexpectedKind(found)) if &*found == kind
            ));
        }
        assert!(matches!(
            WriteDecoder.decode_list(br#"{"items": []}"#, now()),
            Err(DecodeError::Missing("kind"))
        ));
    }

    #[test]
    fn an_object_with_a_write_and_no_name_or_uid_fails_the_page() {
        let mut nameless = object(
            "api",
            vec![entry("kubectl", "Update", None, "2026-12-12T11:50:00Z")],
        );
        nameless["metadata"].as_object_mut().unwrap().remove("name");
        let body = list("PartialObjectMetadataList", vec![nameless], None);
        assert!(matches!(
            WriteDecoder.decode_list(&body, now()),
            Err(DecodeError::Missing("metadata.name"))
        ));
    }

    #[tokio::test]
    async fn a_read_of_deployments_asks_for_their_metadata_in_pages_and_keeps_the_writes_of_the_hour()
     {
        let fake = Fake::default();
        let clients = fake.clients(Budgets::default());
        let recent = (Timestamp::now() - SignedDuration::from_mins(5)).to_string();
        let old = (Timestamp::now() - SignedDuration::from_hours(3)).to_string();
        for (name, time) in [("api", &recent), ("web", &old)] {
            fake.put(
                "apps",
                "deployments",
                Some("payments"),
                object(name, vec![entry("kubectl", "Update", None, time)]),
            );
        }
        let collection = Collection {
            path: "/apis/apps/v1/deployments",
            format: Format::Metadata,
            selectors: Selectors::NONE,
        };
        let read = once::paged_in(&clients, &collection, &mut WriteDecoder, usize::MAX, &Here)
            .await
            .unwrap();
        assert!(!read.cut);
        let names: Vec<&str> = read.items.iter().map(|object| &*object.name).collect();
        assert_eq!(names, ["api"]);
        let sent: Vec<String> = fake
            .state()
            .requests
            .iter()
            .map(|(_, uri)| uri.clone())
            .collect();
        assert_eq!(sent, ["/apis/apps/v1/deployments?limit=500"]);
    }
}
