//! Meta-lite, the metadata every row keeps, and the decoder of Metadata
//! upstreams (ARCHITECTURE 3.3), which keep nothing else.

use std::fmt;
use std::sync::Arc;

use jiff::Timestamp;
use serde::Deserialize;
use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, Visitor};
use twigo_kinds::{REVISION, by_kind, split_api_version};

use crate::decode::{
    self, Decode, DecodeError, Event, EventKind, Kind, ListMeta, Page, RawEvent, nullable,
    peek_kind,
};
use crate::table::Row;

pub type Labels = Box<[(Box<str>, Box<str>)]>;

#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    pub name: Box<str>,
    pub namespace: Option<Box<str>>,
    /// None for objects the server builds without one, such as
    /// ComponentStatus. Shared with every key of the row (`RowKey`).
    pub uid: Option<Arc<str>>,
    pub resource_version: Box<str>,
    pub labels: Labels,
    pub owners: Box<[Owner]>,
    /// Unix milliseconds, as is `received`: `i64`s, not `Timestamp`s, to hold
    /// the size asserted below.
    pub created: Option<i64>,
    /// When the core received the cells that hold a duration, a list's
    /// response headers or a watch event's line, or the stamp the store kept
    /// for a row whose ages still read as they did (`printed::keeps_stamp`).
    /// Such a cell, `3 (5m ago)` among them, was true at that moment, which
    /// its age counts back from.
    pub received: i64,
    /// Where the generated part of the name starts, in UTF-16 units: after
    /// `generateName`, or at the `pod-template-hash` that ends it.
    pub generated: Option<u32>,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(
    size_of::<Meta>() == 128,
    "a field that grows Meta past 128 bytes moves a stored row's allocation to the next size class: 5,000 rows cost 160 KB more"
);

impl Meta {
    pub fn created_at(&self) -> Option<Timestamp> {
        self.created
            .and_then(|created| Timestamp::from_millisecond(created).ok())
    }

    pub fn label(&self, key: &str) -> Option<&str> {
        label(&self.labels, key)
    }
}

pub(crate) fn label<'a>(labels: &'a Labels, key: &str) -> Option<&'a str> {
    labels
        .iter()
        .find(|(found, _)| &**found == key)
        .map(|(_, value)| &**value)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Owner {
    kind: OwnerKind,
    pub name: Box<str>,
    pub uid: Box<str>,
    pub controller: bool,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(
    size_of::<Owner>() == 56,
    "a field that grows Owner past 56 bytes costs every owner reference of every stored row"
);

/// The kind a reference names: one twigo-kinds knows, which costs no allocation, or the
/// reference's `apiVersion` and `kind` as it spells them.
#[derive(Debug, Clone, PartialEq)]
enum OwnerKind {
    Known(&'static twigo_kinds::Kind),
    Other(Box<Spelled>),
}

#[derive(Debug, Clone, PartialEq)]
struct Spelled {
    api_version: Box<str>,
    kind: Box<str>,
}

impl Owner {
    pub fn new(
        api_version: Box<str>,
        kind: Box<str>,
        name: Box<str>,
        uid: Box<str>,
        controller: bool,
    ) -> Self {
        let kind = match by_kind(split_api_version(&api_version).0, &kind) {
            Some(known) => OwnerKind::Known(known),
            None => OwnerKind::Other(Box::new(Spelled { api_version, kind })),
        };
        Self {
            kind,
            name,
            uid,
            controller,
        }
    }

    /// The kind of twigo-kinds that the reference names, found by its group and kind.
    pub fn known(&self) -> Option<&'static twigo_kinds::Kind> {
        match &self.kind {
            OwnerKind::Known(known) => Some(known),
            OwnerKind::Other(_) => None,
        }
    }

    pub fn group_version(&self) -> (&str, &str) {
        match &self.kind {
            OwnerKind::Known(known) => (known.group, known.version),
            OwnerKind::Other(spelled) => split_api_version(&spelled.api_version),
        }
    }

    pub fn kind(&self) -> &str {
        match &self.kind {
            OwnerKind::Known(known) => known.kind,
            OwnerKind::Other(spelled) => &spelled.kind,
        }
    }
}

/// Decodes `PartialObjectMetadata` lists and events into rows without
/// cells, and the full objects of a server that sends no metadata.
#[derive(Debug, Default)]
pub struct MetaDecoder;

impl Decode for MetaDecoder {
    type Item = Row;

    fn decode_list(&mut self, body: &[u8], received: Timestamp) -> Result<Page, DecodeError> {
        match peek_kind(body)? {
            Kind::Status => Err(DecodeError::UnexpectedKind("Status".into())),
            Kind::Table => Err(DecodeError::UnexpectedKind("Table".into())),
            Kind::Other(_) => {
                let list: RawList = serde_json::from_slice(body)?;
                let rows = list
                    .items
                    .into_iter()
                    .map(|item| item.metadata.into_meta(received).map(Row::without_cells))
                    .collect::<Result<_, _>>()?;
                Ok(list.metadata.into_page(rows))
            }
        }
    }

    fn decode_event(&mut self, line: &[u8], received: Timestamp) -> Result<Event, DecodeError> {
        let event: RawEvent<'_> = serde_json::from_slice(line)?;
        let body = event.object.get().as_bytes();
        match peek_kind(body)? {
            Kind::Status => Ok(Event::Error(decode::status(body)?)),
            Kind::Table => Err(DecodeError::UnexpectedKind("Table".into())),
            Kind::Other(kind) => {
                let object: RawObject = serde_json::from_slice(body)?;
                object
                    .metadata
                    .into_event(event.kind, &kind, received, Row::without_cells)
            }
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct RawList {
    #[serde(default)]
    pub metadata: ListMeta,
    #[serde(default, deserialize_with = "nullable")]
    pub items: Vec<RawObject>,
}

#[derive(Default, Deserialize)]
pub(crate) struct RawObject {
    #[serde(default)]
    pub metadata: RawMeta,
}

/// Object metadata as a row keeps it. Fields it does not name, managedFields
/// and annotations' values among them, are skipped without being allocated.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RawMeta {
    name: Option<Box<str>>,
    generate_name: Option<Box<str>>,
    namespace: Option<Box<str>>,
    uid: Option<Box<str>>,
    pub resource_version: Option<Box<str>>,
    #[serde(default, deserialize_with = "labels")]
    labels: Labels,
    #[serde(default, deserialize_with = "nullable")]
    owner_references: Vec<RawOwner>,
    #[serde(default, deserialize_with = "timestamp")]
    creation_timestamp: Option<Timestamp>,
    #[serde(default, deserialize_with = "annotations")]
    pub annotations: Annotations,
}

/// The annotations a row reads: whether it ends a streaming list, and its revision, which only a
/// numbered kind's Table decoder keeps.
#[derive(Default)]
pub(crate) struct Annotations {
    pub initial_events_end: bool,
    pub revision: Option<u64>,
}

impl RawMeta {
    pub fn into_meta(self, received: Timestamp) -> Result<Meta, DecodeError> {
        let name = self.name.ok_or(DecodeError::Missing("metadata.name"))?;
        let generated = generated(&name, self.generate_name.as_deref(), |key| {
            label(&self.labels, key)
        });
        Ok(Meta {
            name,
            namespace: self.namespace,
            uid: self.uid.map(Arc::from),
            resource_version: self.resource_version.unwrap_or_default(),
            labels: self.labels,
            owners: self.owner_references.into_iter().map(Owner::from).collect(),
            created: self
                .creation_timestamp
                .map(|created| created.as_millisecond()),
            received: received.as_millisecond(),
            generated,
        })
    }

    /// The event of an object of `object_kind`, not a Table, built by `item`
    /// from its metadata.
    pub fn into_event<T>(
        self,
        kind: EventKind,
        object_kind: &str,
        received: Timestamp,
        item: impl FnOnce(Meta) -> T,
    ) -> Result<Event<T>, DecodeError> {
        match kind {
            EventKind::Bookmark => Ok(Event::Bookmark {
                resource_version: decode::non_empty(self.resource_version)?,
                initial_events_end: self.annotations.initial_events_end,
            }),
            EventKind::Added | EventKind::Modified => {
                self.into_meta(received).map(item).map(Event::Upsert)
            }
            EventKind::Deleted => self.into_meta(received).map(item).map(Event::Delete),
            EventKind::Error => Err(DecodeError::UnexpectedKind(object_kind.into())),
        }
    }
}

/// The characters the API server appends to a `generateName`, and the
/// longest part of it that it keeps (`randomLength` and
/// `MaxGeneratedNameLength` in k8s.io/apiserver v0.37.1,
/// pkg/storage/names/generate.go).
const GENERATED_LENGTH: usize = 5;
const KEPT_BASE: usize = 58;

pub(crate) const POD_TEMPLATE_HASH: &str = "pod-template-hash";
/// The StatefulSet controller sets it to the name it gives the pod
/// (`updateIdentity` in kubernetes v1.37.1,
/// pkg/controller/statefulset/stateful_set_utils.go).
const STATEFUL_SET_POD_NAME: &str = "statefulset.kubernetes.io/pod-name";

/// Where the generated part of `name` starts, in UTF-16 units as the
/// webview indexes text: after what the API server kept of
/// `generate_name` when it appended its characters to it, or at the
/// `pod-template-hash` within it, since a Deployment generates its
/// ReplicaSet's name. A StatefulSet's pod has its set's name and a dash as
/// `generate_name` too (`GetPodFromTemplate` in kubernetes v1.37.1,
/// pkg/controller/controller_utils.go), but its controller names it with
/// an ordinal, which can be five digits long.
fn generated<'a>(
    name: &str,
    generate_name: Option<&str>,
    label: impl Fn(&str) -> Option<&'a str>,
) -> Option<u32> {
    let base = generate_name.filter(|base| !base.is_empty())?;
    if label(STATEFUL_SET_POD_NAME) == Some(name) {
        return None;
    }
    let kept = if base.len() > KEPT_BASE {
        base.get(..KEPT_BASE)?
    } else {
        base
    };
    let suffix = name.strip_prefix(kept)?;
    if suffix.chars().count() != GENERATED_LENGTH {
        return None;
    }
    let start = label(POD_TEMPLATE_HASH)
        .filter(|hash| !hash.is_empty())
        .and_then(|hash| {
            base.strip_suffix('-')?
                .strip_suffix(hash)?
                .strip_suffix('-')
        })
        .map_or(kept.len(), |before| kept.len().min(before.len() + 1));
    u32::try_from(name[..start].encode_utf16().count()).ok()
}

/// Where the generated part of the name of an object, given by its
/// `metadata`, starts: what a row of the list says in [`Meta::generated`].
pub fn generated_in(metadata: &serde_json::Value) -> Option<u32> {
    generated(
        metadata["name"].as_str()?,
        metadata["generateName"].as_str(),
        |key| metadata["labels"][key].as_str(),
    )
}

#[derive(Deserialize)]
struct RawOwner {
    #[serde(rename = "apiVersion")]
    api_version: Box<str>,
    kind: Box<str>,
    name: Box<str>,
    uid: Box<str>,
    #[serde(default)]
    controller: Option<bool>,
}

impl From<RawOwner> for Owner {
    fn from(raw: RawOwner) -> Self {
        Owner::new(
            raw.api_version,
            raw.kind,
            raw.name,
            raw.uid,
            raw.controller.unwrap_or(false),
        )
    }
}

fn labels<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Labels, D::Error> {
    struct LabelsVisitor;

    impl<'de> Visitor<'de> for LabelsVisitor {
        type Value = Labels;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a label map")
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(Box::default())
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut labels = Vec::with_capacity(map.size_hint().unwrap_or(0));
            while let Some(label) = map.next_entry::<Box<str>, Box<str>>()? {
                labels.push(label);
            }
            Ok(labels.into_boxed_slice())
        }
    }

    deserializer.deserialize_any(LabelsVisitor)
}

pub(crate) fn timestamp<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Timestamp>, D::Error> {
    struct TimestampVisitor;

    impl<'de> Visitor<'de> for TimestampVisitor {
        type Value = Option<Timestamp>;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("an RFC 3339 timestamp")
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
            v.parse().map(Some).map_err(E::custom)
        }
    }

    deserializer.deserialize_any(TimestampVisitor)
}

const INITIAL_EVENTS_END: &str = "k8s.io/initial-events-end";

fn annotations<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Annotations, D::Error> {
    struct AnnotationsVisitor;

    impl<'de> Visitor<'de> for AnnotationsVisitor {
        type Value = Annotations;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("an annotation map")
        }

        fn visit_unit<E>(self) -> Result<Annotations, E> {
            Ok(Annotations::default())
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Annotations, A::Error> {
            let mut found = Annotations::default();
            while let Some(key) = map.next_key_seed(WantedKey)? {
                match key {
                    Wanted::InitialEventsEnd => {
                        found.initial_events_end = map.next_value_seed(StrIs("true"))?;
                    }
                    Wanted::Revision => found.revision = map.next_value_seed(Number)?,
                    Wanted::Other => {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
            }
            Ok(found)
        }
    }

    deserializer.deserialize_any(AnnotationsVisitor)
}

/// Which of the annotations a row reads a key is, told without allocating it.
#[derive(Clone, Copy)]
enum Wanted {
    InitialEventsEnd,
    Revision,
    Other,
}

struct WantedKey;

impl<'de> DeserializeSeed<'de> for WantedKey {
    type Value = Wanted;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Wanted, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for WantedKey {
    type Value = Wanted;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a string")
    }

    fn visit_str<E>(self, v: &str) -> Result<Wanted, E> {
        Ok(match v {
            INITIAL_EVENTS_END => Wanted::InitialEventsEnd,
            REVISION => Wanted::Revision,
            _ => Wanted::Other,
        })
    }
}

/// Compares a string with an expected value without allocating it.
pub(crate) struct StrIs(pub(crate) &'static str);

impl<'de> DeserializeSeed<'de> for StrIs {
    type Value = bool;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<bool, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for StrIs {
    type Value = bool;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a string")
    }

    fn visit_str<E>(self, v: &str) -> Result<bool, E> {
        Ok(v == self.0)
    }
}

/// A number written as a string; none where it is no number.
struct Number;

impl<'de> DeserializeSeed<'de> for Number {
    type Value = Option<u64>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Option<u64>, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for Number {
    type Value = Option<u64>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a string")
    }

    fn visit_str<E>(self, v: &str) -> Result<Option<u64>, E> {
        Ok(v.parse().ok())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn decoded(metadata: Value) -> Option<u32> {
        serde_json::from_value::<RawMeta>(metadata)
            .unwrap()
            .into_meta(Timestamp::UNIX_EPOCH)
            .unwrap()
            .generated
    }

    #[test]
    fn an_owner_reference_names_a_kind_twigo_knows_by_its_group_and_kind_or_keeps_its_spelling() {
        let metadata = json!({
            "name": "web-7f9c8d6b5",
            "ownerReferences": [
                { "apiVersion": "apps/v1", "kind": "Deployment", "name": "a", "uid": "1" },
                { "apiVersion": "argoproj.io/v1alpha1", "kind": "Rollout", "name": "b", "uid": "2" },
                { "apiVersion": "batch.volcano.sh/v1alpha1", "kind": "Job", "name": "c", "uid": "3" },
                { "apiVersion": "v1", "kind": "Node", "name": "d", "uid": "4" },
            ],
        });
        let owners = serde_json::from_value::<RawMeta>(metadata)
            .unwrap()
            .into_meta(Timestamp::UNIX_EPOCH)
            .unwrap()
            .owners;
        let read: Vec<_> = owners
            .iter()
            .map(|owner| (owner.known(), owner.group_version(), owner.kind()))
            .collect();
        assert_eq!(
            read,
            [
                (
                    Some(&twigo_kinds::DEPLOYMENTS),
                    ("apps", "v1"),
                    "Deployment"
                ),
                (None, ("argoproj.io", "v1alpha1"), "Rollout"),
                (None, ("batch.volcano.sh", "v1alpha1"), "Job"),
                (Some(&twigo_kinds::NODES), ("", "v1"), "Node"),
            ]
        );
    }

    #[test]
    fn a_deployment_pod_is_generated_from_its_template_hash() {
        let pod = json!({
            "name": "api-7f9c8d6b5-x2kq9",
            "generateName": "api-7f9c8d6b5-",
            "labels": { "app": "api", "pod-template-hash": "7f9c8d6b5" },
        });
        assert_eq!(decoded(pod), Some(4));
    }

    #[test]
    fn a_daemon_set_pod_is_generated_after_its_generate_name() {
        let pod = json!({
            "name": "agent-x7k2p",
            "generateName": "agent-",
            "labels": {
                "app": "agent",
                "controller-revision-hash": "6b8c7d9f4",
                "pod-template-generation": "1",
            },
        });
        assert_eq!(decoded(pod), Some(6));
    }

    #[test]
    fn a_stateful_set_pod_has_no_generated_part() {
        let pod = json!({
            "name": "db-0",
            "generateName": "db-",
            "labels": {
                "app": "db",
                "controller-revision-hash": "db-5d8f7c6b9",
                "statefulset.kubernetes.io/pod-name": "db-0",
            },
        });
        assert_eq!(decoded(pod), None);
    }

    #[test]
    fn a_stateful_set_pod_with_a_five_digit_ordinal_has_no_generated_part() {
        let pod = json!({
            "name": "db-24567",
            "generateName": "db-",
            "labels": { "statefulset.kubernetes.io/pod-name": "db-24567" },
        });
        assert_eq!(decoded(pod), None);
    }

    #[test]
    fn an_objects_own_metadata_says_it_as_its_row_does() {
        let deployment = json!({
            "name": "api-7f9c8d6b5-x2kq9",
            "generateName": "api-7f9c8d6b5-",
            "labels": { "app": "api", "pod-template-hash": "7f9c8d6b5" },
        });
        let stateful = json!({
            "name": "db-0",
            "generateName": "db-",
            "labels": { "statefulset.kubernetes.io/pod-name": "db-0" },
        });
        let bare = json!({ "name": "web" });
        for metadata in [deployment, stateful, bare] {
            assert_eq!(generated_in(&metadata), decoded(metadata.clone()));
        }
        assert_eq!(
            generated_in(&json!({ "name": "agent-x7k2p", "generateName": "agent-" })),
            Some(6)
        );
    }

    #[test]
    fn a_long_generate_name_is_cut_to_what_the_api_server_keeps() {
        let base = format!("{}-", "a".repeat(59));
        let pod = json!({ "name": format!("{}x2kq9", &base[..58]), "generateName": base });
        assert_eq!(decoded(pod), Some(58));
        let owner = "w".repeat(50);
        let hashed = json!({
            "name": format!("{owner}-7f9c8d6x2kq9"),
            "generateName": format!("{owner}-7f9c8d6b5-"),
            "labels": { "pod-template-hash": "7f9c8d6b5" },
        });
        assert_eq!(
            decoded(hashed),
            Some(51),
            "the hash starts inside what was kept"
        );
        let late = json!({
            "name": format!("{}x2kq9", "w".repeat(58)),
            "generateName": format!("{}-7f9c8d6b5-", "w".repeat(58)),
            "labels": { "pod-template-hash": "7f9c8d6b5" },
        });
        assert_eq!(decoded(late), Some(58), "the hash fell in what was cut");
        let accented = format!("{}-", "é".repeat(30));
        let bytes = json!({ "name": format!("{}x2kq9", "é".repeat(29)), "generateName": accented });
        assert_eq!(decoded(bytes), Some(29), "58 bytes, 29 UTF-16 units");
        let inside = json!({
            "name": format!("a{}x2kq9", "é".repeat(29)),
            "generateName": format!("a{accented}"),
        });
        assert_eq!(decoded(inside), None, "58 bytes end inside a character");
    }

    #[test]
    fn a_name_that_does_not_start_with_its_generate_name_has_none() {
        let other = json!({ "name": "web-x2kq9", "generateName": "api-" });
        assert_eq!(decoded(other), None);
        let base = format!("{}-", "a".repeat(59));
        let uncut = json!({ "name": format!("{base}x2kq9"), "generateName": base });
        assert_eq!(decoded(uncut), None, "the API server cuts the base to 58");
        assert_eq!(decoded(json!({ "name": "web-x2kq9" })), None);
        let hash = json!({
            "name": "api-x2kq9",
            "generateName": "api-",
            "labels": { "pod-template-hash": "7f9c8d6b5" },
        });
        assert_eq!(decoded(hash), Some(4), "a hash the base does not end with");
    }

    #[test]
    fn the_start_counts_utf16_units() {
        let role = json!({ "name": "rôle-x2kq9", "generateName": "rôle-" });
        assert_eq!(decoded(role), Some(5));
    }
}
