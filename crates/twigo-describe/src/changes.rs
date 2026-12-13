//! What changed in a workload (ARCHITECTURE 3.6): who wrote its pod template, from the
//! managedFields the API server keeps, and which fields of the template the revision it runs
//! changed against the one before it.
//!
//! managedFields hold one entry for each manager and operation, whose time moves with that
//! manager's latest change of its fields, so a manager's earlier writes are gone; past ten update
//! managers the oldest entries merge into `ancient-changes`
//! ([`fieldmanager.go`](https://github.com/kubernetes/apimachinery/blob/v0.37.3/pkg/util/managedfields/internal/fieldmanager.go#L32-L35),
//! [`capmanagers.go`](https://github.com/kubernetes/apimachinery/blob/v0.37.3/pkg/util/managedfields/internal/capmanagers.go#L36-L44)).

use std::cmp::Reverse;
use std::collections::HashSet;

use serde_json::Value;
use twigo_ipc::{Block, ObjectEvent, Section, Value as Shown};
use twigo_kinds::EVENTS;
use twigo_kinds::managed::Write;

use crate::events::{event, newest_first};
use crate::revisions::{normalised, rolled_back_to};
use crate::show::{Fields, REPLICA_SET, Summary, code, counted, list, object_ref, plain, section};
use crate::workloads::revision_of;
use crate::{Controlled, Found, Need, Unwell, text};

/// The manager the API server merges the oldest update entries into.
const ANCIENT: &str = "ancient-changes";

const FIELDS: usize = 6;
const WRITERS: usize = 3;
const RESTARTS: usize = 4;

/// What the section cannot tell: a manager's entry holds its last write only, and the API server
/// keeps an event an hour
/// ([`options.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controlplane/apiserver/options/options.go#L129)).
fn limits(events: bool) -> &'static str {
    if events {
        "Events live an hour; managedFields keep each manager's last write."
    } else {
        "managedFields keep each manager's last write."
    }
}

fn entries(object: &Value) -> Vec<(Write, &Value)> {
    let mut entries: Vec<(Write, &Value)> = object["metadata"]["managedFields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| Some((Write::read(entry)?, &entry["fieldsV1"])))
        .collect();
    entries.sort_by_key(|(write, _)| Reverse(write.time));
    entries
}

/// The writes that own a field of the template, newest first, those the API server merged left
/// out: their manager says nothing of who wrote.
fn template_writes(object: &Value) -> Vec<Write> {
    entries(object)
        .into_iter()
        .map(|(write, _)| write)
        .filter(|write| write.template && write.manager != ANCIENT)
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Field(String),
    /// An item of a list the API server keys, by its name here and by `key` in a manager's
    /// fields.
    Item {
        name: String,
        key: Value,
    },
}

impl Step {
    /// The key a manager's fields hold it under (`fieldsV1`).
    fn key(&self) -> String {
        match self {
            Step::Field(name) => format!("f:{name}"),
            Step::Item { key, .. } => format!("k:{key}"),
        }
    }
}

/// The fields that tell the items of a pod template's list apart to the API server, its
/// `listMapKey`s ([`types.go`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L3172-L3175),
/// [`:3241`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L3241-L3243),
/// [`:3247`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L3247-L3249),
/// [`:4519`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L4519-L4521),
/// [`:4583`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L4583-L4586)): a name
/// in the others.
/// None for the `listType=atomic` lists whose items carry a name, which a manager owns whole, at
/// the list's own path ([`sysctls`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L5180-L5181),
/// [`dnsConfig.options`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L5323-L5324),
/// [`httpHeaders`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L2850-L2851);
/// [`tofieldset.go`](https://github.com/kubernetes-sigs/structured-merge-diff/blob/v6.4.2/typed/tofieldset.go#L137-L140)).
fn map_keys(list: Option<&Step>) -> Option<&'static [&'static str]> {
    match list {
        Some(Step::Field(list)) => match list.as_str() {
            "ports" => Some(&["containerPort", "protocol"]),
            "volumeMounts" => Some(&["mountPath"]),
            "volumeDevices" => Some(&["devicePath"]),
            "hostAliases" => Some(&["ip"]),
            "topologySpreadConstraints" => Some(&["topologyKey", "whenUnsatisfiable"]),
            "sysctls" | "options" | "httpHeaders" => None,
            _ => Some(&["name"]),
        },
        _ => Some(&["name"]),
    }
}

enum What {
    Added,
    Removed,
    /// With the values of an image, which the section says.
    Changed(Option<(String, String)>),
}

struct Change {
    steps: Vec<Step>,
    what: What,
}

impl Change {
    /// `spec.template.spec.containers[api].image: api:3 → api:4`.
    fn said(&self) -> String {
        let mut path = "spec.template".to_owned();
        for step in &self.steps {
            match step {
                Step::Field(name) => {
                    path.push('.');
                    path.push_str(name);
                }
                Step::Item { name, .. } => {
                    path.push('[');
                    path.push_str(name);
                    path.push(']');
                }
            }
        }
        match &self.what {
            What::Added => format!("{path} (added)"),
            What::Removed => format!("{path} (removed)"),
            What::Changed(None) => path,
            What::Changed(Some((from, to))) => format!("{path}: {from} → {to}"),
        }
    }
}

/// The fields at which `new` differs from `old`, as two revisions' pod templates read after
/// [`normalised`]: the items of the lists the API server keys, by their name or else their keys'
/// values where those tell them apart, any other list whole.
fn changes(old: &Value, new: &Value) -> Vec<Change> {
    let mut found = Vec::new();
    compare(old, new, &mut Vec::new(), &mut found);
    found
}

fn compare(old: &Value, new: &Value, at: &mut Vec<Step>, found: &mut Vec<Change>) {
    match (old, new) {
        (Value::Object(old), Value::Object(new)) => {
            let keys = old
                .keys()
                .chain(new.keys().filter(|key| !old.contains_key(*key)));
            for key in keys {
                member(
                    old.get(key),
                    new.get(key),
                    Step::Field(key.clone()),
                    at,
                    found,
                );
            }
        }
        (Value::Array(old), Value::Array(new)) => {
            match map_keys(at.last()).and_then(|keys| named(old, new, keys)) {
                Some((old, new)) => {
                    let names = old.iter().map(|keyed| keyed.name.as_str()).chain(
                        new.iter()
                            .map(|keyed| keyed.name.as_str())
                            .filter(|name| item(&old, name).is_none()),
                    );
                    for name in names {
                        let (old, new) = (item(&old, name), item(&new, name));
                        let key = new.or(old).map(|keyed| keyed.key.clone());
                        member(
                            old.map(|keyed| keyed.item),
                            new.map(|keyed| keyed.item),
                            Step::Item {
                                name: name.to_owned(),
                                key: key.unwrap_or_default(),
                            },
                            at,
                            found,
                        );
                    }
                }
                None if old != new => found.push(Change {
                    steps: at.clone(),
                    what: What::Changed(None),
                }),
                None => {}
            }
        }
        (old, new) if old != new => found.push(Change {
            steps: at.clone(),
            what: What::Changed(image(at, old, new)),
        }),
        _ => {}
    }
}

fn member(
    old: Option<&Value>,
    new: Option<&Value>,
    step: Step,
    at: &mut Vec<Step>,
    found: &mut Vec<Change>,
) {
    at.push(step);
    match (old, new) {
        (Some(old), Some(new)) => compare(old, new, at, found),
        (None, Some(_)) => found.push(Change {
            steps: at.clone(),
            what: What::Added,
        }),
        (Some(_), None) => found.push(Change {
            steps: at.clone(),
            what: What::Removed,
        }),
        (None, None) => {}
    }
    at.pop();
}

fn image(at: &[Step], old: &Value, new: &Value) -> Option<(String, String)> {
    matches!(at.last(), Some(Step::Field(name)) if name == "image")
        .then(|| Some((old.as_str()?.to_owned(), new.as_str()?.to_owned())))
        .flatten()
}

/// An item of a list with a label unique in it, and the key the API server tells it by.
struct Keyed<'a> {
    name: String,
    item: &'a Value,
    key: Value,
}

fn item<'a, 'b>(items: &'b [Keyed<'a>], name: &str) -> Option<&'b Keyed<'a>> {
    items.iter().find(|keyed| keyed.name == name)
}

/// Two versions of a list whose items have a value in each of `keys`, which the API server keys
/// them by, each item labelled so that no list repeats a label: by its name, an item with no name
/// by those values (`8080/TCP` for a port), or where names repeat, every item by those values
/// (`/etc/a.conf` for a mount); none where those repeat too.
fn named<'a>(
    old: &'a [Value],
    new: &'a [Value],
    keys: &[&str],
) -> Option<(Vec<Keyed<'a>>, Vec<Keyed<'a>>)> {
    [true, false]
        .into_iter()
        .find_map(|by_name| Some((labelled(old, keys, by_name)?, labelled(new, keys, by_name)?)))
}

fn labelled<'a>(items: &'a [Value], keys: &[&str], by_name: bool) -> Option<Vec<Keyed<'a>>> {
    let named: Vec<Keyed<'a>> = items
        .iter()
        .map(|item| {
            let key: serde_json::Map<String, Value> = keys
                .iter()
                .map(|key| Some(((*key).to_owned(), item.get(*key)?.clone())))
                .collect::<Option<_>>()?;
            let name = match item["name"].as_str().filter(|_| by_name) {
                Some(name) => name.to_owned(),
                None => keys
                    .iter()
                    .map(|key| match &item[*key] {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join("/"),
            };
            Some(Keyed {
                name,
                item,
                key: Value::Object(key),
            })
        })
        .collect::<Option<_>>()?;
    let unique = named
        .iter()
        .enumerate()
        .all(|(at, keyed)| named[..at].iter().all(|other| other.name != keyed.name));
    unique.then_some(named)
}

/// The maps and structs of a pod template the API server holds atomic, which a manager owns
/// whole at the field's own path, so it wrote each key that changed in one: `nodeSelector`
/// ([`types.go`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L4437-L4438)),
/// a variable's selectors ([`:2694`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L2694),
/// [`:2721`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L2721),
/// [`:2731`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L2731),
/// [`:2744`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L2744),
/// [`:2757`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L2757)), a node
/// affinity's selector and term ([`:3993`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L3993),
/// [`:4003`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L4003)), a label
/// selector ([`meta/v1`](https://github.com/kubernetes/apimachinery/blob/v0.37.3/pkg/apis/meta/v1/types.go#L1338))
/// a volume's secret reference ([`:7850`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L7850)),
/// and an ephemeral volume's claim template's `selector`, a label selector, and `dataSource`
/// ([`:7880`](https://github.com/kubernetes/api/blob/v0.37.3/core/v1/types.go#L7880)).
/// An empty set at another field is a map or struct a manager wrote empty, which another may fill.
const ATOMIC: &[&str] = &[
    "nodeSelector",
    "fieldRef",
    "resourceFieldRef",
    "configMapKeyRef",
    "secretKeyRef",
    "fileKeyRef",
    "requiredDuringSchedulingIgnoredDuringExecution",
    "preference",
    "labelSelector",
    "namespaceSelector",
    "secretRef",
    "nodePublishSecretRef",
    "selector",
    "dataSource",
];

fn owns(fields: &Value, steps: &[Step]) -> bool {
    let mut at = &fields["f:spec"]["f:template"];
    for step in steps {
        at = &at[step.key().as_str()];
        let whole = match step {
            Step::Field(name) => ATOMIC.contains(&name.as_str()) && at.is_object(),
            // A keyed item's set holds its keys beside `.` unless the item is atomic, as an
            // eviction responder is, and nothing is written beneath it
            // (https://github.com/kubernetes-sigs/structured-merge-diff/blob/v6.4.2/typed/tofieldset.go#L178-L181).
            Step::Item { .. } => at.as_object().is_some_and(serde_json::Map::is_empty),
        };
        if whole {
            return true;
        }
    }
    at.is_object()
}

/// Who wrote the fields that changed: the newest manager that owns one, none where none does or
/// where the entry is of updates the API server merged.
fn writer(object: &Value, changed: &[Change]) -> Option<Write> {
    let (write, _) = entries(object)
        .into_iter()
        .find(|(_, fields)| changed.iter().any(|change| owns(fields, &change.steps)))?;
    (write.manager != ANCIENT).then_some(write)
}

pub(crate) struct Revision<'a> {
    number: u64,
    new: &'a Value,
    previous: Option<&'a Value>,
    changed: Vec<Change>,
    write: Option<Write>,
}

impl<'a> Revision<'a> {
    pub(crate) fn of(object: &Value, owned: &[&'a Value], new: &'a Value) -> Option<Self> {
        let number = revision_of(new)?;
        let previous = owned
            .iter()
            .filter_map(|replica_set| Some((revision_of(replica_set)?, *replica_set)))
            .filter(|(revision, _)| *revision < number)
            .max_by_key(|(revision, _)| *revision)
            .map(|(_, replica_set)| replica_set);
        let changed = previous
            .map(|previous| {
                changes(
                    &normalised(&previous["spec"]["template"]),
                    &normalised(&new["spec"]["template"]),
                )
            })
            .unwrap_or_default();
        let write = match previous {
            Some(_) => writer(object, &changed),
            None => template_writes(object).into_iter().next(),
        };
        Some(Self {
            number,
            new,
            previous,
            changed,
            write,
        })
    }

    /// When it became the revision the Deployment runs: its ReplicaSet's creation, or, where a
    /// rollback took an older ReplicaSet back into use, when its template was written, none where
    /// no manager is known to have.
    pub(crate) fn made(&self) -> Option<String> {
        if rolled_back_to(self.new) {
            self.write.as_ref()?.time.map(|time| time.to_string())
        } else {
            text(&self.new["metadata"]["creationTimestamp"])
        }
    }
}

/// A Deployment's What changed: the revision it runs, when it was made, who wrote the fields that
/// differ from the revision before it, and those fields. Where it runs no revision its
/// ReplicaSets show, it says who wrote its template.
pub(crate) fn deployment(
    object: &Value,
    revision: Option<&Revision<'_>>,
    back_off: Option<BackOff>,
) -> Option<Section> {
    let Some(revision) = revision else {
        return writers(object);
    };
    let Revision {
        number,
        new,
        previous,
        changed,
        ..
    } = revision;
    let made = revision.made();
    let by = revision.write.as_ref().map(|write| write.manager.clone());
    let mut facts = Fields::default();
    facts.add("Revision", plain(number.to_string()));
    facts.maybe("When", made.clone().map(|at| Shown::Time { at }));
    facts.add(
        "Written by",
        plain(by.clone().unwrap_or_else(|| "not known".to_owned())),
    );
    facts.maybe("Changed", list(said(changed)));
    let mut rest = Fields::default();
    let limits = limits(back_off.as_ref().is_some_and(|back_off| back_off.events));
    rest.maybe("BackOff", back_off.map(|back_off| back_off.said));
    rest.add("Limits", plain(limits));
    let namespace = text(&object["metadata"]["namespace"]);
    let named = |replica_set: &Value| {
        object_ref(
            REPLICA_SET,
            namespace.as_deref(),
            replica_set["metadata"]["name"].as_str().unwrap_or_default(),
        )
    };
    let mut blocks = vec![Block::Fields { fields: facts.0 }];
    blocks.extend(previous.map(|previous| Block::Revisions {
        current: named(new),
        previous: named(previous),
    }));
    blocks.push(Block::Fields { fields: rest.0 });
    let mut summary = Summary::default().part(format!("revision {number}"));
    if let Some(at) = made {
        summary = summary.ago("", at);
    }
    Some(Section {
        summary: summary.part(by.unwrap_or_default()).done(),
        ..section("core.changes", "What changed", blocks)
    })
}

/// The events of a Deployment's pods that say a container backs off, which the kubelet reports on
/// the pod, never on the Deployment ([`event.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/kubelet/events/event.go#L27)):
/// the events of its namespace by their reason.
pub(crate) fn back_off_need(object: &Value) -> Option<Need> {
    Some(Need {
        resource: EVENTS.resource(),
        namespace: Some(text(&object["metadata"]["namespace"])?),
        field_selector: Some("reason=BackOff".to_owned()),
        label_selector: None,
    })
}

/// What a Deployment's page says of its pods' BackOff events, and whether it read them.
pub(crate) struct BackOff {
    said: Shown,
    events: bool,
}

/// What the BackOff events of a Deployment's pods say: how many there are, of how many pods, and
/// when the last came; where none is left, how often its pods that fail or wait restarted; where
/// they cannot be read, that, with the same restarts.
/// Nothing while the events are not listed, and where its pods are not known.
pub(crate) fn back_off(
    events: Option<&Found>,
    owned: &[&Value],
    pods: &[Controlled],
) -> Option<BackOff> {
    let controlled: Vec<&Controlled> = owned
        .iter()
        .filter_map(|replica_set| replica_set["metadata"]["uid"].as_str())
        .flat_map(|uid| pods.iter().filter(move |pods| pods.controller == uid))
        .collect();
    let unwell: Vec<&Unwell> = controlled.iter().flat_map(|pods| &pods.pods).collect();
    let ours: HashSet<&str> = unwell
        .iter()
        .map(|pod| pod.uid.as_str())
        .chain(
            controlled
                .iter()
                .flat_map(|pods| pods.well.iter().map(String::as_str)),
        )
        .collect();
    if ours.is_empty() {
        return None;
    }
    let (listed, refusal): (&[Value], Option<&str>) = match events? {
        Found::Listed { objects } => (objects, None),
        Found::Unavailable { message } => (&[], Some(message)),
    };
    let mut told: Vec<ObjectEvent> = Vec::new();
    let mut of: HashSet<&str> = HashSet::new();
    for object in listed {
        let uid = object["regarding"]["uid"]
            .as_str()
            .filter(|uid| ours.contains(uid));
        if let Some(uid) = uid {
            told.push(event(object));
            of.insert(uid);
        }
    }
    newest_first(&mut told);
    if let Some(newest) = told.first() {
        let count: u64 = told.iter().map(|event| u64::from(event.count)).sum();
        let summary = Summary::default()
            .part(format!("×{count}"))
            .part(counted(of.len(), "pod"));
        let summary = match &newest.last {
            Some(at) => summary.ago("last ", at.clone()),
            None => summary,
        };
        return Some(BackOff {
            said: Shown::Spans {
                spans: summary.done(),
            },
            events: true,
        });
    }
    let mut restarts: Vec<u32> = unwell
        .iter()
        .map(|pod| pod.restarts)
        .filter(|restarts| *restarts > 0)
        .collect();
    restarts.sort_unstable_by(|a, b| b.cmp(a));
    let said = restarted(&restarts);
    match (refusal, said) {
        (Some(message), Some(said)) => Some(BackOff {
            said: plain(format!("events not read: {message} · {said}")),
            events: false,
        }),
        (Some(message), None) if !unwell.is_empty() => Some(BackOff {
            said: plain(format!("events not read: {message}")),
            events: false,
        }),
        (Some(_), None) => None,
        (None, said) => Some(BackOff {
            said: plain(format!("none left · {}", said?)),
            events: true,
        }),
    }
}

/// `2 pods restarted 12 and 9 times`, the counts most first.
fn restarted(counts: &[u32]) -> Option<String> {
    let (most, _) = counts.split_first()?;
    let pods = counted(counts.len(), "pod");
    Some(match counts {
        [only] => format!(
            "{pods} restarted {}",
            if *only == 1 {
                "1 time".to_owned()
            } else {
                format!("{only} times")
            }
        ),
        [init @ .., last] if counts.len() <= RESTARTS => format!(
            "{pods} restarted {} and {last} times",
            init.iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => format!("{pods} restarted up to {most} times"),
    })
}

fn said(changed: &[Change]) -> Vec<Shown> {
    let mut said: Vec<Shown> = changed
        .iter()
        .take(FIELDS)
        .map(|change| code(change.said()))
        .collect();
    if changed.len() > FIELDS {
        said.push(plain(format!("and {} more", changed.len() - FIELDS)));
    }
    said
}

/// A workload with no revisions to compare says who wrote its template, newest first.
pub(crate) fn writers(object: &Value) -> Option<Section> {
    let writes = template_writes(object);
    let newest = writes.first()?;
    let said = |write: &Write| {
        let summary = Summary::default().part(&write.manager);
        match write.time {
            Some(at) => summary.ago("", at.to_string()),
            None => summary,
        }
        .done()
    };
    let mut rows = Fields::default();
    rows.maybe(
        "Written by",
        list(
            writes
                .iter()
                .take(WRITERS)
                .map(|write| Shown::Spans { spans: said(write) })
                .collect(),
        ),
    );
    rows.add("Limits", plain(limits(false)));
    Some(Section {
        summary: said(newest),
        ..section(
            "core.changes",
            "What changed",
            vec![Block::Fields { fields: rows.0 }],
        )
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn deployment(
        object: &Value,
        owned: &[&Value],
        new: Option<&Value>,
        back_off: Option<BackOff>,
    ) -> Option<Section> {
        super::deployment(
            object,
            new.and_then(|new| Revision::of(object, owned, new))
                .as_ref(),
            back_off,
        )
    }

    fn image_fields() -> Value {
        json!({ "f:spec": { "f:template": { "f:spec": { "f:containers": {
            "k:{\"name\":\"api\"}": { ".": {}, "f:image": {} }
        } } } } })
    }

    fn entry(
        manager: &str,
        operation: &str,
        subresource: Option<&str>,
        time: &str,
        fields: Value,
    ) -> Value {
        let mut entry = json!({
            "manager": manager,
            "operation": operation,
            "apiVersion": "apps/v1",
            "time": time,
            "fieldsType": "FieldsV1",
            "fieldsV1": fields,
        });
        if let Some(subresource) = subresource {
            entry["subresource"] = json!(subresource);
        }
        entry
    }

    fn template(image: &str) -> Value {
        json!({
            "metadata": { "labels": { "app": "api" } },
            "spec": { "containers": [{ "name": "api", "image": image }] }
        })
    }

    fn replica_set(revision: &str, template: Value) -> Value {
        json!({
            "metadata": {
                "name": format!("api-{revision}"),
                "creationTimestamp": format!("2026-12-01T0{revision}:00:00Z"),
                "annotations": { "deployment.kubernetes.io/revision": revision },
            },
            "spec": { "template": template }
        })
    }

    fn written(managed: Vec<Value>) -> Section {
        let object = json!({
            "metadata": { "name": "api", "managedFields": managed },
            "spec": { "template": template("api:4") }
        });
        let (old, new) = (
            replica_set("3", template("api:3")),
            replica_set("4", template("api:4")),
        );
        deployment(&object, &[&old, &new], Some(&new), None).unwrap()
    }

    fn row<'a>(section: &'a Section, label: &str) -> Option<&'a Shown> {
        section
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Fields { fields } => Some(fields),
                _ => None,
            })
            .flatten()
            .find(|field| field.label == label)
            .map(|field| &field.value)
    }

    fn by(section: &Section) -> String {
        match row(section, "Written by") {
            Some(Shown::Text { text }) => text.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_changed_field_is_written_by_the_newest_manager_that_owns_it() {
        let section = written(vec![
            entry(
                "kubectl-client-side-apply",
                "Update",
                None,
                "2026-12-01T10:00:00Z",
                image_fields(),
            ),
            entry(
                "ci-deploy",
                "Apply",
                None,
                "2026-12-01T11:00:00Z",
                json!({ "f:spec": { "f:replicas": {} } }),
            ),
            entry(
                "kube-controller-manager",
                "Update",
                Some("status"),
                "2026-12-01T12:00:00Z",
                image_fields(),
            ),
        ]);
        assert_eq!(by(&section), "kubectl-client-side-apply");
        let shared = written(vec![
            entry(
                "kubectl-client-side-apply",
                "Update",
                None,
                "2026-12-01T10:00:00Z",
                image_fields(),
            ),
            entry(
                "ci-deploy",
                "Apply",
                None,
                "2026-12-01T11:00:00Z",
                image_fields(),
            ),
        ]);
        assert_eq!(by(&shared), "ci-deploy");
    }

    fn rolled_back(managed: Vec<Value>) -> Section {
        let object = json!({
            "metadata": { "name": "api", "managedFields": managed },
            "spec": { "template": template("api:3") }
        });
        let (old, mut reused) = (
            replica_set("4", template("api:4")),
            replica_set("3", template("api:3")),
        );
        reused["metadata"]["annotations"]["deployment.kubernetes.io/revision"] = json!("5");
        reused["metadata"]["annotations"]["deployment.kubernetes.io/revision-history"] = json!("3");
        deployment(&object, &[&old, &reused], Some(&reused), None).unwrap()
    }

    fn when(section: &Section) -> Option<&str> {
        match row(section, "When") {
            Some(Shown::Time { at }) => Some(at),
            None => None,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_revision_that_reuses_an_older_replica_set_was_made_current_when_its_template_was_written()
    {
        let section = rolled_back(vec![entry(
            "kubectl-rollout",
            "Update",
            None,
            "2026-12-05T10:00:00Z",
            image_fields(),
        )]);
        assert_eq!(when(&section), Some("2026-12-05T10:00:00Z"));
        assert_eq!(by(&section), "kubectl-rollout");
        let unknown = rolled_back(vec![entry(
            "ancient-changes",
            "Update",
            None,
            "2026-12-05T10:00:00Z",
            image_fields(),
        )]);
        assert_eq!(
            when(&unknown),
            None,
            "the ReplicaSet's creation says nothing of when it became current again"
        );
        assert_eq!(text_of(&unknown.summary), "revision 5");
        let made = written(vec![entry(
            "ci-deploy",
            "Update",
            None,
            "2026-12-05T10:00:00Z",
            image_fields(),
        )]);
        assert_eq!(
            when(&made),
            Some("2026-12-01T04:00:00Z"),
            "a ReplicaSet made for the revision marks it, whatever its writer did later"
        );
    }

    #[test]
    fn nobody_is_named_where_no_manager_owns_a_changed_field_or_the_entry_was_merged() {
        let nobody = written(vec![entry(
            "ci-deploy",
            "Apply",
            None,
            "2026-12-01T11:00:00Z",
            json!({ "f:spec": { "f:replicas": {} } }),
        )]);
        assert_eq!(by(&nobody), "not known");
        let ancient = written(vec![
            entry(
                "ancient-changes",
                "Update",
                None,
                "2026-12-01T10:00:00Z",
                image_fields(),
            ),
            entry(
                "ci-deploy",
                "Apply",
                None,
                "2026-12-01T11:00:00Z",
                json!({ "f:spec": { "f:replicas": {} } }),
            ),
        ]);
        assert_eq!(by(&ancient), "not known");
        assert_eq!(text_of(&ancient.summary), "revision 4 · <ago>");
    }

    fn text_of(spans: &[twigo_ipc::Span]) -> String {
        spans
            .iter()
            .map(|span| match span {
                twigo_ipc::Span::Text { text } => text.clone(),
                _ => "<ago>".to_owned(),
            })
            .collect()
    }

    fn said(old: &Value, new: &Value) -> Vec<String> {
        changes(&normalised(old), &normalised(new))
            .iter()
            .map(Change::said)
            .collect()
    }

    #[test]
    fn the_changed_fields_are_paths_with_containers_and_variables_by_name() {
        let old = json!({
            "metadata": { "labels": { "app": "api", "pod-template-hash": "a" }, "annotations": null },
            "spec": { "containers": [
                { "name": "api", "image": "reg/api:3", "ports": [{ "containerPort": 80 }], "env": [
                    { "name": "MODE", "value": "fast" }, { "name": "OLD", "value": "1" }
                ] },
            ] }
        });
        let new = json!({
            "metadata": { "labels": { "app": "api", "pod-template-hash": "b", "tier": "back" } },
            "spec": { "containers": [
                { "name": "api", "image": "reg/api:4", "ports": [{ "containerPort": 81 }], "env": [
                    { "name": "MODE", "value": "slow" }, { "name": "NEW", "value": "1" }
                ] },
                { "name": "sidecar", "image": "reg/side:1" },
            ] }
        });
        assert_eq!(
            said(&old, &new),
            [
                "spec.template.metadata.labels.tier (added)",
                "spec.template.spec.containers[api].env[MODE].value",
                "spec.template.spec.containers[api].env[OLD] (removed)",
                "spec.template.spec.containers[api].env[NEW] (added)",
                "spec.template.spec.containers[api].image: reg/api:3 → reg/api:4",
                "spec.template.spec.containers[api].ports",
                "spec.template.spec.containers[sidecar] (added)",
            ]
        );
    }

    #[test]
    fn two_templates_that_differ_by_their_hash_label_or_a_null_are_the_same() {
        let old = json!({ "metadata": { "labels": { "pod-template-hash": "a" } }, "spec": { "hostname": null } });
        let new = json!({ "metadata": { "labels": { "pod-template-hash": "b" } }, "spec": {} });
        assert!(said(&old, &new).is_empty());
    }

    #[test]
    fn a_list_whose_names_repeat_is_told_apart_by_its_keys_and_else_compared_whole() {
        let mount = |path: &str| {
            json!({ "spec": { "containers": [{ "name": "api", "volumeMounts": [
            { "name": "data", "mountPath": "/a" }, { "name": "data", "mountPath": path }
        ] }] } })
        };
        assert_eq!(
            said(&mount("/b"), &mount("/c")),
            [
                "spec.template.spec.containers[api].volumeMounts[/b] (removed)",
                "spec.template.spec.containers[api].volumeMounts[/c] (added)",
            ]
        );
        let once = json!({ "spec": { "containers": [{ "name": "api", "volumeMounts": [
            { "name": "data", "mountPath": "/a" }
        ] }] } });
        assert_eq!(
            said(&once, &mount("/b")),
            ["spec.template.spec.containers[api].volumeMounts[/b] (added)"]
        );
        let env = |value: &str| {
            json!({ "spec": { "containers": [{ "name": "api", "env": [
            { "name": "MODE", "value": "a" }, { "name": "MODE", "value": value }
        ] }] } })
        };
        assert_eq!(
            said(&env("b"), &env("c")),
            ["spec.template.spec.containers[api].env"]
        );
    }

    #[test]
    fn a_manager_owns_a_field_the_way_its_fields_name_it() {
        let path = [
            Step::Field("spec".to_owned()),
            Step::Field("containers".to_owned()),
            Step::Item {
                name: "api".to_owned(),
                key: json!({ "name": "api" }),
            },
            Step::Field("image".to_owned()),
        ];
        assert!(owns(&image_fields(), &path));
        assert!(!owns(
            &image_fields(),
            &path[..3]
                .iter()
                .cloned()
                .chain([Step::Field("env".to_owned())])
                .collect::<Vec<_>>()
        ));
        assert!(!owns(&json!({}), &path));
    }

    fn ephemeral(claim_spec: Value) -> Value {
        json!({
            "metadata": { "labels": { "app": "api" } },
            "spec": {
                "containers": [{ "name": "api", "image": "api:1" }],
                "volumes": [{
                    "name": "data",
                    "ephemeral": { "volumeClaimTemplate": { "spec": claim_spec } }
                }]
            }
        })
    }

    fn claim_fields(field: &str) -> Value {
        json!({ "f:spec": { "f:template": { "f:spec": { "f:volumes": {
            "k:{\"name\":\"data\"}": { ".": {}, "f:name": {}, "f:ephemeral": {
                "f:volumeClaimTemplate": { "f:spec": { field: {} } }
            } }
        } } } } })
    }

    fn written_between(old: Value, new: Value, managed: Vec<Value>) -> Section {
        let object = json!({
            "metadata": { "name": "api", "managedFields": managed },
            "spec": { "template": new.clone() }
        });
        let (old, new) = (replica_set("3", old), replica_set("4", new));
        deployment(&object, &[&old, &new], Some(&new), None).unwrap()
    }

    #[test]
    fn the_manager_that_owns_an_ephemeral_claims_data_source_wrote_its_change() {
        let source = |name: &str| {
            ephemeral(json!({
                "accessModes": ["ReadWriteOnce"],
                "dataSource": { "apiGroup": "snapshot.storage.k8s.io", "kind": "VolumeSnapshot", "name": name }
            }))
        };
        let section = written_between(
            source("snap-1"),
            source("snap-2"),
            vec![
                entry(
                    "helm",
                    "Apply",
                    None,
                    "2026-12-01T10:00:00Z",
                    claim_fields("f:dataSource"),
                ),
                entry(
                    "other",
                    "Update",
                    None,
                    "2026-12-01T11:00:00Z",
                    json!({ "f:spec": { "f:template": { "f:spec": { "f:containers": {
                        "k:{\"name\":\"api\"}": { ".": {}, "f:image": {} }
                    } } } } }),
                ),
            ],
        );
        assert_eq!(by(&section), "helm");
    }

    #[test]
    fn the_manager_that_owns_an_ephemeral_claims_selector_wrote_its_change() {
        let selector = |tier: &str| {
            ephemeral(json!({
                "accessModes": ["ReadWriteOnce"],
                "selector": { "matchLabels": { "tier": tier } }
            }))
        };
        let section = written_between(
            selector("a"),
            selector("b"),
            vec![entry(
                "helm",
                "Apply",
                None,
                "2026-12-01T10:00:00Z",
                claim_fields("f:selector"),
            )],
        );
        assert_eq!(by(&section), "helm");
    }

    #[test]
    fn the_manager_that_owns_an_atomic_item_of_a_keyed_list_wrote_what_changed_in_it() {
        let responder = |priority: u32| {
            json!({
                "metadata": { "labels": { "app": "api" } },
                "spec": {
                    "containers": [{ "name": "api", "image": "api:1" }],
                    "evictionResponders": [{ "name": "acme.io/r", "priority": priority }]
                }
            })
        };
        let section = written_between(
            responder(1000),
            responder(10000),
            vec![entry(
                "helm",
                "Apply",
                None,
                "2026-12-01T10:00:00Z",
                json!({ "f:spec": { "f:template": { "f:spec": { "f:evictionResponders": {
                    "k:{\"name\":\"acme.io/r\"}": {}
                } } } } }),
            )],
        );
        assert_eq!(by(&section), "helm");
    }

    #[test]
    fn a_manager_that_owns_an_atomic_struct_owns_each_field_that_changed_in_it() {
        let path = [
            Step::Field("spec".to_owned()),
            Step::Field("containers".to_owned()),
            Step::Item {
                name: "api".to_owned(),
                key: json!({ "name": "api" }),
            },
            Step::Field("env".to_owned()),
            Step::Item {
                name: "TOKEN".to_owned(),
                key: json!({ "name": "TOKEN" }),
            },
            Step::Field("valueFrom".to_owned()),
            Step::Field("secretKeyRef".to_owned()),
            Step::Field("key".to_owned()),
        ];
        let fields = json!({ "f:spec": { "f:template": { "f:spec": { "f:containers": {
            "k:{\"name\":\"api\"}": { "f:env": { "k:{\"name\":\"TOKEN\"}": {
                ".": {}, "f:name": {}, "f:valueFrom": { "f:secretKeyRef": {} }
            } } }
        } } } } });
        assert!(owns(&fields, &path));
    }

    #[test]
    fn a_manager_that_wrote_a_map_empty_does_not_own_what_another_wrote_in_it() {
        let path = [
            Step::Field("spec".to_owned()),
            Step::Field("containers".to_owned()),
            Step::Item {
                name: "api".to_owned(),
                key: json!({ "name": "api" }),
            },
            Step::Field("resources".to_owned()),
            Step::Field("limits".to_owned()),
            Step::Field("cpu".to_owned()),
        ];
        let empty = json!({ "f:spec": { "f:template": { "f:spec": { "f:containers": {
            "k:{\"name\":\"api\"}": { ".": {}, "f:resources": {} }
        } } } } });
        let filled = json!({ "f:spec": { "f:template": { "f:spec": { "f:containers": {
            "k:{\"name\":\"api\"}": { "f:resources": { "f:limits": { ".": {}, "f:cpu": {} } } }
        } } } } });
        assert!(!owns(&empty, &path));
        assert!(owns(&filled, &path));
    }

    #[test]
    fn a_manager_that_owns_an_atomic_map_owns_each_key_that_changed_in_it() {
        let fields = json!({ "f:spec": { "f:template": { "f:spec": { "f:nodeSelector": {} } } } });
        let key = |key: &str| {
            [
                Step::Field("spec".to_owned()),
                Step::Field("nodeSelector".to_owned()),
                Step::Field(key.to_owned()),
            ]
        };
        assert!(owns(&fields, &key("type")));
        assert!(owns(&fields, &key("kubernetes.io/hostname")));
        assert!(!owns(
            &fields,
            &[
                Step::Field("spec".to_owned()),
                Step::Field("tolerations".to_owned())
            ]
        ));
    }

    #[test]
    fn the_section_lists_the_first_changed_fields_and_counts_the_rest() {
        let many = |image: &str| {
            let env: Vec<Value> = (0..8)
                .map(|at| json!({ "name": format!("V{at}"), "value": image }))
                .collect();
            json!({ "spec": { "containers": [{ "name": "api", "env": env }] } })
        };
        let object = json!({ "metadata": { "name": "api" }, "spec": { "template": many("b") } });
        let (old, new) = (replica_set("3", many("a")), replica_set("4", many("b")));
        let section = deployment(&object, &[&old, &new], Some(&new), None).unwrap();
        let Some(Shown::List { items }) = row(&section, "Changed") else {
            panic!("{:?}", row(&section, "Changed"));
        };
        assert_eq!(items.len(), FIELDS + 1);
        assert_eq!(items[FIELDS], plain("and 2 more"));
    }

    fn named_block(name: &str) -> twigo_ipc::ObjectRef {
        object_ref(REPLICA_SET, Some("payments"), name)
    }

    #[test]
    fn the_section_names_the_two_replica_sets_the_page_offers_to_compare_and_to_roll_back_to() {
        let object = json!({
            "metadata": { "name": "api", "namespace": "payments" },
            "spec": { "template": template("api:4") }
        });
        let (old, new) = (
            replica_set("3", template("api:3")),
            replica_set("4", template("api:4")),
        );
        let section = deployment(&object, &[&old, &new], Some(&new), None).unwrap();
        assert_eq!(
            section
                .blocks
                .iter()
                .map(|block| match block {
                    Block::Fields { .. } => "fields",
                    Block::Revisions { .. } => "revisions",
                    _ => "other",
                })
                .collect::<Vec<_>>(),
            ["fields", "revisions", "fields"]
        );
        assert_eq!(
            section.blocks[1],
            Block::Revisions {
                current: named_block("api-4"),
                previous: named_block("api-3"),
            }
        );
        let first = deployment(&object, &[&new], Some(&new), None).unwrap();
        assert!(
            first
                .blocks
                .iter()
                .all(|block| matches!(block, Block::Fields { .. })),
            "a first revision has none to compare or to roll back to"
        );
    }

    #[test]
    fn a_first_revision_has_no_fields_to_compare_and_names_who_wrote_the_template() {
        let object = json!({
            "metadata": {
                "name": "api",
                "managedFields": [entry("kubectl-client-side-apply", "Update", None, "2026-12-01T10:00:00Z", image_fields())]
            },
            "spec": { "template": template("api:1") }
        });
        let first = replica_set("1", template("api:1"));
        let section = deployment(&object, &[&first], Some(&first), None).unwrap();
        assert_eq!(by(&section), "kubectl-client-side-apply");
        assert!(row(&section, "Changed").is_none());
    }

    #[test]
    fn a_port_a_mount_and_a_device_are_owned_by_the_keys_the_api_server_gives_them() {
        let template = |list: &str, item: &Value| json!({ "spec": { "containers": [{ "name": "api", list: [item] }] } });
        for (list, old, new, key, field, changed) in [
            (
                "ports",
                json!({ "name": "http", "containerPort": 8080, "protocol": "TCP" }),
                json!({ "name": "http", "containerPort": 8081, "protocol": "TCP" }),
                r#"k:{"containerPort":8081,"protocol":"TCP"}"#,
                "f:containerPort",
                "spec.template.spec.containers[api].ports[http].containerPort",
            ),
            (
                "volumeMounts",
                json!({ "name": "settings", "mountPath": "/etc/web", "readOnly": false }),
                json!({ "name": "settings", "mountPath": "/etc/web", "readOnly": true }),
                r#"k:{"mountPath":"/etc/web"}"#,
                "f:readOnly",
                "spec.template.spec.containers[api].volumeMounts[settings].readOnly",
            ),
            (
                "volumeDevices",
                json!({ "name": "data", "devicePath": "/dev/a" }),
                json!({ "name": "data", "devicePath": "/dev/b" }),
                r#"k:{"devicePath":"/dev/b"}"#,
                "f:devicePath",
                "spec.template.spec.containers[api].volumeDevices[data].devicePath",
            ),
        ] {
            let mut owned = json!({ "f:spec": { "f:template": { "f:spec": { "f:containers": {
                "k:{\"name\":\"api\"}": { ".": {} }
            } } } } });
            owned["f:spec"]["f:template"]["f:spec"]["f:containers"]["k:{\"name\":\"api\"}"]
                [format!("f:{list}")] = json!({ key: { ".": {}, field: {} } });
            let object = json!({
                "metadata": { "name": "api", "managedFields": [
                    entry("ci-deploy", "Apply", None, "2026-12-01T11:00:00Z", owned)
                ] },
                "spec": { "template": template(list, &new) }
            });
            let (before, after) = (
                replica_set("3", template(list, &old)),
                replica_set("4", template(list, &new)),
            );
            let section = deployment(&object, &[&before, &after], Some(&after), None).unwrap();
            assert_eq!(by(&section), "ci-deploy", "{list}");
            assert_eq!(row(&section, "Changed"), Some(&code(changed)), "{list}");
        }
    }

    #[test]
    fn an_item_of_a_keyed_list_with_no_name_or_a_repeated_one_is_owned_and_said_by_its_keys() {
        let container = |ports: Value| json!({ "containers": [{ "name": "api", "ports": ports }] });
        let in_container = |owned: Value| json!({ "f:containers": { "k:{\"name\":\"api\"}": { "f:ports": owned } } });
        for (old, new, ours, theirs, changed) in [
            (
                json!({ "topologySpreadConstraints": [
                    { "topologyKey": "zone", "whenUnsatisfiable": "DoNotSchedule", "maxSkew": 1 },
                    { "topologyKey": "host", "whenUnsatisfiable": "ScheduleAnyway", "maxSkew": 1 },
                ] }),
                json!({ "topologySpreadConstraints": [
                    { "topologyKey": "zone", "whenUnsatisfiable": "DoNotSchedule", "maxSkew": 2 },
                    { "topologyKey": "host", "whenUnsatisfiable": "ScheduleAnyway", "maxSkew": 1 },
                ] }),
                json!({ "f:topologySpreadConstraints": {
                    r#"k:{"topologyKey":"zone","whenUnsatisfiable":"DoNotSchedule"}"#: { ".": {}, "f:maxSkew": {} }
                } }),
                json!({ "f:topologySpreadConstraints": {
                    r#"k:{"topologyKey":"host","whenUnsatisfiable":"ScheduleAnyway"}"#: { ".": {}, "f:maxSkew": {} }
                } }),
                "spec.template.spec.topologySpreadConstraints[zone/DoNotSchedule].maxSkew",
            ),
            (
                json!({ "hostAliases": [
                    { "ip": "10.0.0.1", "hostnames": ["db"] },
                    { "ip": "10.0.0.2", "hostnames": ["cache"] },
                ] }),
                json!({ "hostAliases": [
                    { "ip": "10.0.0.1", "hostnames": ["db", "db-primary"] },
                    { "ip": "10.0.0.2", "hostnames": ["cache"] },
                ] }),
                json!({ "f:hostAliases": {
                    r#"k:{"ip":"10.0.0.1"}"#: { ".": {}, "f:hostnames": {} }
                } }),
                json!({ "f:hostAliases": {
                    r#"k:{"ip":"10.0.0.2"}"#: { ".": {}, "f:hostnames": {} }
                } }),
                "spec.template.spec.hostAliases[10.0.0.1].hostnames",
            ),
            (
                container(json!([
                    { "containerPort": 8080, "protocol": "TCP", "hostPort": 18080 },
                    { "containerPort": 9090, "protocol": "TCP" },
                ])),
                container(json!([
                    { "containerPort": 8080, "protocol": "TCP", "hostPort": 28080 },
                    { "containerPort": 9090, "protocol": "TCP" },
                ])),
                in_container(json!({
                    r#"k:{"containerPort":8080,"protocol":"TCP"}"#: { ".": {}, "f:hostPort": {} }
                })),
                in_container(json!({
                    r#"k:{"containerPort":9090,"protocol":"TCP"}"#: { ".": {}, "f:containerPort": {} }
                })),
                "spec.template.spec.containers[api].ports[8080/TCP].hostPort",
            ),
            (
                json!({ "containers": [{ "name": "api", "volumeMounts": [
                    { "name": "config", "mountPath": "/etc/a.conf", "subPath": "a.conf" },
                    { "name": "config", "mountPath": "/etc/b.conf", "subPath": "b.conf" },
                ] }] }),
                json!({ "containers": [{ "name": "api", "volumeMounts": [
                    { "name": "config", "mountPath": "/etc/a.conf", "subPath": "a-v2.conf" },
                    { "name": "config", "mountPath": "/etc/b.conf", "subPath": "b.conf" },
                ] }] }),
                json!({ "f:containers": { "k:{\"name\":\"api\"}": { "f:volumeMounts": {
                    r#"k:{"mountPath":"/etc/a.conf"}"#: { ".": {}, "f:subPath": {} }
                } } } }),
                json!({ "f:containers": { "k:{\"name\":\"api\"}": { "f:volumeMounts": {
                    r#"k:{"mountPath":"/etc/b.conf"}"#: { ".": {}, "f:subPath": {} }
                } } } }),
                "spec.template.spec.containers[api].volumeMounts[/etc/a.conf].subPath",
            ),
        ] {
            let template = |spec: &Value| json!({ "spec": spec });
            let owning =
                |fields: Value| json!({ "f:spec": { "f:template": { "f:spec": fields } } });
            let object = json!({
                "metadata": { "name": "api", "managedFields": [
                    entry("ci-deploy", "Apply", None, "2026-12-01T10:00:00Z", owning(ours)),
                    entry("other-tool", "Update", None, "2026-12-01T11:00:00Z", owning(theirs)),
                ] },
                "spec": { "template": template(&new) }
            });
            let (before, after) = (
                replica_set("3", template(&old)),
                replica_set("4", template(&new)),
            );
            let section = deployment(&object, &[&before, &after], Some(&after), None).unwrap();
            assert_eq!(by(&section), "ci-deploy", "{changed}");
            assert_eq!(row(&section, "Changed"), Some(&code(changed)), "{changed}");
        }
    }

    #[test]
    fn an_atomic_list_of_named_items_is_owned_whole_and_changed_whole() {
        for (spec, old, new, owned, changed) in [
            (
                "securityContext",
                json!({ "sysctls": [{ "name": "net.core.somaxconn", "value": "1024" }] }),
                json!({ "sysctls": [{ "name": "net.core.somaxconn", "value": "4096" }] }),
                json!({ "f:securityContext": { "f:sysctls": {} } }),
                "spec.template.spec.securityContext.sysctls",
            ),
            (
                "dnsConfig",
                json!({ "options": [{ "name": "ndots", "value": "2" }] }),
                json!({ "options": [{ "name": "ndots", "value": "5" }] }),
                json!({ "f:dnsConfig": { "f:options": {} } }),
                "spec.template.spec.dnsConfig.options",
            ),
        ] {
            let template = |value: &Value| json!({ "spec": { spec: value } });
            let object = json!({
                "metadata": { "name": "api", "managedFields": [entry(
                    "ci-deploy",
                    "Apply",
                    None,
                    "2026-12-01T11:00:00Z",
                    json!({ "f:spec": { "f:template": { "f:spec": owned } } }),
                )] },
                "spec": { "template": template(&new) }
            });
            let (before, after) = (
                replica_set("3", template(&old)),
                replica_set("4", template(&new)),
            );
            let section = deployment(&object, &[&before, &after], Some(&after), None).unwrap();
            assert_eq!(by(&section), "ci-deploy", "{spec}");
            assert_eq!(row(&section, "Changed"), Some(&code(changed)), "{spec}");
        }
    }

    #[test]
    fn the_headers_of_a_probe_are_owned_whole_and_changed_whole() {
        let probe = |value: &str| {
            json!({ "spec": { "containers": [{
                "name": "api",
                "livenessProbe": { "httpGet": {
                    "path": "/healthz",
                    "httpHeaders": [{ "name": "X-Probe", "value": value }]
                } }
            }] } })
        };
        let object = json!({
            "metadata": { "name": "api", "managedFields": [entry(
                "ci-deploy",
                "Apply",
                None,
                "2026-12-01T11:00:00Z",
                json!({ "f:spec": { "f:template": { "f:spec": { "f:containers": {
                    "k:{\"name\":\"api\"}": { "f:livenessProbe": { "f:httpGet": { "f:httpHeaders": {} } } }
                } } } } }),
            )] },
            "spec": { "template": probe("b") }
        });
        let (before, after) = (replica_set("3", probe("a")), replica_set("4", probe("b")));
        let section = deployment(&object, &[&before, &after], Some(&after), None).unwrap();
        assert_eq!(by(&section), "ci-deploy");
        assert_eq!(
            row(&section, "Changed"),
            Some(&code(
                "spec.template.spec.containers[api].livenessProbe.httpGet.httpHeaders"
            ))
        );
    }

    #[test]
    fn a_workload_with_no_revision_says_its_writers_newest_first_without_the_merged_and_the_status()
    {
        let owning = json!({ "f:spec": { "f:template": {} } });
        let other = json!({ "f:spec": { "f:replicas": {} } });
        let object = json!({
            "metadata": { "managedFields": [
                entry("old-hand", "Update", None, "2026-12-01T09:00:00Z", owning.clone()),
                entry("ancient-changes", "Update", None, "2026-12-01T13:00:00Z", owning.clone()),
                entry("scaler", "Update", None, "2026-12-01T12:00:00Z", other),
                entry("controller", "Update", Some("status"), "2026-12-01T14:00:00Z", owning.clone()),
                entry("ci-deploy", "Apply", None, "2026-12-01T11:00:00Z", owning.clone()),
                entry("kubectl-client-side-apply", "Update", None, "2026-12-01T10:00:00Z", owning.clone()),
                entry("helm", "Update", None, "2026-12-01T08:00:00Z", owning),
            ] }
        });
        let section = writers(&object).unwrap();
        let Some(Shown::List { items }) = row(&section, "Written by") else {
            panic!("{:?}", row(&section, "Written by"));
        };
        let managers: Vec<&str> = items
            .iter()
            .map(|item| match item {
                Shown::Spans { spans } => match &spans[0] {
                    twigo_ipc::Span::Text { text } => text.as_str(),
                    other => panic!("{other:?}"),
                },
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            managers,
            [
                "ci-deploy · ",
                "kubectl-client-side-apply · ",
                "old-hand · "
            ]
        );
        assert_eq!(text_of(&section.summary), "ci-deploy · <ago>");
        assert!(writers(&json!({ "metadata": {} })).is_none());
    }

    fn pods_of(controller: &str, restarts: &[u32]) -> Controlled {
        Controlled {
            controller: controller.to_owned(),
            failing: u32::try_from(restarts.len()).unwrap(),
            waiting: 0,
            status: None,
            well: Vec::new(),
            pods: restarts
                .iter()
                .enumerate()
                .map(|(at, restarts)| Unwell {
                    uid: format!("{controller}-pod-{at}"),
                    restarts: *restarts,
                })
                .collect(),
        }
    }

    fn back_off_event(pod: &str, count: u64, last: &str) -> Value {
        json!({
            "reason": "BackOff",
            "type": "Warning",
            "regarding": { "kind": "Pod", "uid": pod },
            "series": { "count": count, "lastObservedTime": last },
            "eventTime": "2026-12-01T10:00:00.000000Z",
        })
    }

    fn back_off_of(events: Option<Found>, pods: &[Controlled]) -> Option<String> {
        let (old, new) = (
            replica_set("3", template("a")),
            replica_set("4", template("b")),
        );
        let (mut old, mut new) = (old, new);
        old["metadata"]["uid"] = json!("rs-3");
        new["metadata"]["uid"] = json!("rs-4");
        back_off(events.as_ref(), &[&old, &new], pods).map(|back_off| match back_off.said {
            Shown::Text { text } => text,
            Shown::Spans { spans } => spans
                .iter()
                .map(|span| match span {
                    twigo_ipc::Span::Text { text } => text.as_str(),
                    twigo_ipc::Span::Ago { at } | twigo_ipc::Span::Until { at } => at.as_str(),
                })
                .collect(),
            other => panic!("{other:?}"),
        })
    }

    fn listed(objects: Vec<Value>) -> Option<Found> {
        Some(Found::Listed { objects })
    }

    #[test]
    fn the_back_off_events_of_the_pods_that_fail_are_counted_with_their_pods_and_the_last_time() {
        let events = listed(vec![
            back_off_event("rs-4-pod-0", 7, "2026-12-01T10:12:00.000000Z"),
            back_off_event("rs-4-pod-1", 5, "2026-12-01T10:11:00.000000Z"),
            back_off_event("rs-3-pod-0", 40, "2026-12-01T10:13:00.000000Z"),
            back_off_event("somebody-else", 99, "2026-12-01T10:14:00.000000Z"),
        ]);
        let pods = [
            pods_of("rs-4", &[12, 9]),
            pods_of("rs-3", &[1]),
            pods_of("other", &[3]),
        ];
        assert_eq!(
            back_off_of(events, &pods).as_deref(),
            Some("×52 · 3 pods · last 2026-12-01T10:13:00.000000Z"),
            "the pods of its ReplicaSets, whichever revision, and no other's"
        );
    }

    #[test]
    fn where_no_back_off_event_is_left_the_restarts_of_the_pods_that_fail_say_how_often() {
        let pods = |restarts: &[u32]| [pods_of("rs-4", restarts)];
        assert_eq!(
            back_off_of(listed(vec![]), &pods(&[9, 12])).as_deref(),
            Some("none left · 2 pods restarted 12 and 9 times")
        );
        assert_eq!(
            back_off_of(listed(vec![]), &pods(&[1])).as_deref(),
            Some("none left · 1 pod restarted 1 time")
        );
        assert_eq!(
            back_off_of(listed(vec![]), &pods(&[2, 0, 7])).as_deref(),
            Some("none left · 2 pods restarted 7 and 2 times"),
            "a pod that never restarted is none of them"
        );
        assert_eq!(
            back_off_of(listed(vec![]), &pods(&[1, 2, 3, 4, 5])).as_deref(),
            Some("none left · 5 pods restarted up to 5 times")
        );
        assert_eq!(back_off_of(listed(vec![]), &pods(&[0, 0])), None);
    }

    #[test]
    fn events_that_cannot_be_read_are_said_so_beside_the_restarts_and_never_none_left() {
        let refused = || {
            Some(Found::Unavailable {
                message: "no".to_owned(),
            })
        };
        let pods = |restarts: &[u32]| [pods_of("rs-4", restarts)];
        assert_eq!(
            back_off_of(refused(), &pods(&[9, 12])).as_deref(),
            Some("events not read: no · 2 pods restarted 12 and 9 times")
        );
        assert_eq!(
            back_off_of(refused(), &pods(&[0, 0])).as_deref(),
            Some("events not read: no")
        );
        assert_eq!(back_off_of(refused(), &[]), None);
    }

    #[test]
    fn the_events_of_the_pods_that_run_are_counted_and_a_refusal_is_said_only_beside_a_pod_that_fails()
     {
        let mut running = pods_of("rs-4", &[]);
        running.well = vec!["rs-4-pod-9".to_owned()];
        assert_eq!(
            back_off_of(
                listed(vec![back_off_event(
                    "rs-4-pod-9",
                    3,
                    "2026-12-01T10:12:00.000000Z"
                )]),
                &[running.clone()]
            )
            .as_deref(),
            Some("×3 · 1 pod · last 2026-12-01T10:12:00.000000Z")
        );
        let refused = Some(Found::Unavailable {
            message: "no".to_owned(),
        });
        assert_eq!(back_off_of(refused, &[running]), None);
    }

    #[test]
    fn nothing_is_said_of_back_offs_before_the_events_are_listed_or_where_no_pod_is_known() {
        let pods = [pods_of("rs-4", &[12])];
        assert_eq!(back_off_of(None, &pods), None);
        assert_eq!(back_off_of(listed(vec![]), &[]), None);
        assert_eq!(back_off_of(listed(vec![]), &[pods_of("rs-4", &[])]), None);
    }

    #[test]
    fn the_events_of_a_namespace_by_their_reason_are_what_a_deployment_needs() {
        let need = back_off_need(&json!({ "metadata": { "namespace": "payments" } })).unwrap();
        assert_eq!(
            (
                need.resource.group.as_str(),
                need.resource.resource.as_str(),
                need.namespace.as_deref(),
                need.field_selector.as_deref()
            ),
            (
                "events.k8s.io",
                "events",
                Some("payments"),
                Some("reason=BackOff")
            )
        );
        assert!(back_off_need(&json!({ "metadata": {} })).is_none());
    }

    #[test]
    fn the_limits_name_events_only_where_the_section_says_back_offs() {
        let object =
            json!({ "metadata": { "name": "api" }, "spec": { "template": template("api:4") } });
        let (old, new) = (
            replica_set("3", template("api:3")),
            replica_set("4", template("api:4")),
        );
        let limits = |back_off: Option<BackOff>| {
            let section = deployment(&object, &[&old, &new], Some(&new), back_off).unwrap();
            match row(&section, "Limits") {
                Some(Shown::Text { text }) => text.clone(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(
            limits(None),
            "managedFields keep each manager's last write."
        );
        assert_eq!(
            limits(Some(BackOff {
                said: plain("none left"),
                events: true
            })),
            "Events live an hour; managedFields keep each manager's last write."
        );
        assert_eq!(
            limits(Some(BackOff {
                said: plain("events not read"),
                events: false
            })),
            "managedFields keep each manager's last write."
        );
    }
}
