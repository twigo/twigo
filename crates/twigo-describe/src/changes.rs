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

use jiff::Timestamp;
use serde_json::{Value, json};
use twigo_ipc::{Block, ObjectEvent, Section, Value as Shown};
use twigo_kinds::EVENTS;

use crate::events::{event, newest_first};
use crate::revisions::normalised;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Apply,
    Update,
}

/// One write the API server remembers of an object: an entry of its managedFields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Write {
    pub manager: String,
    pub operation: Operation,
    /// `status` for what a controller reports, none for the object itself.
    pub subresource: Option<String>,
    /// RFC 3339, when the manager last changed a field it owns.
    pub time: Option<String>,
    /// It owns a field of `spec.template`.
    pub template: bool,
}

impl Write {
    /// An entry of `metadata.managedFields` as the API server writes it.
    pub fn read(entry: &Value) -> Option<Self> {
        let operation = match entry["operation"].as_str()? {
            "Apply" => Operation::Apply,
            "Update" => Operation::Update,
            _ => return None,
        };
        Some(Self {
            manager: text(&entry["manager"])?,
            operation,
            subresource: text(&entry["subresource"]),
            time: text(&entry["time"]),
            template: entry["fieldsV1"]["f:spec"]["f:template"].is_object(),
        })
    }

    fn status(&self) -> bool {
        self.subresource.as_deref() == Some("status")
    }

    fn moment(&self) -> Option<Timestamp> {
        self.time.as_deref()?.parse().ok()
    }
}

/// The writes of `object` that are no status write, newest first, each with its entry's fields.
fn entries(object: &Value) -> Vec<(Write, &Value)> {
    let mut entries: Vec<(Write, &Value)> = object["metadata"]["managedFields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| Some((Write::read(entry)?, &entry["fieldsV1"])))
        .filter(|(write, _)| !write.status())
        .collect();
    entries.sort_by_key(|(write, _)| Reverse(write.moment()));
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

/// One step down a pod template: a field, or the item of a list that a name tells apart.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Field(String),
    Item(String),
}

impl Step {
    /// The key a manager's fields hold it under (`fieldsV1`).
    fn key(&self) -> String {
        match self {
            Step::Field(name) => format!("f:{name}"),
            Step::Item(name) => format!("k:{}", json!({ "name": name })),
        }
    }
}

enum What {
    Added,
    Removed,
    /// With the values of an image, which the section says.
    Changed(Option<(String, String)>),
}

/// A field of the pod template that differs between two revisions.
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
                Step::Item(name) => {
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
/// [`normalised`]: containers, variables and volumes by their names, any other list whole.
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
        (Value::Array(old), Value::Array(new)) => match (named(old), named(new)) {
            (Some(old), Some(new)) => {
                let names = old.iter().map(|(name, _)| *name).chain(
                    new.iter()
                        .map(|(name, _)| *name)
                        .filter(|name| item(&old, name).is_none()),
                );
                for name in names {
                    member(
                        item(&old, name),
                        item(&new, name),
                        Step::Item(name.to_owned()),
                        at,
                        found,
                    );
                }
            }
            _ if old != new => found.push(Change {
                steps: at.clone(),
                what: What::Changed(None),
            }),
            _ => {}
        },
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

/// The two references of a container's image that changed.
fn image(at: &[Step], old: &Value, new: &Value) -> Option<(String, String)> {
    matches!(at.last(), Some(Step::Field(name)) if name == "image")
        .then(|| Some((old.as_str()?.to_owned(), new.as_str()?.to_owned())))
        .flatten()
}

fn item<'a>(items: &[(&str, &'a Value)], name: &str) -> Option<&'a Value> {
    items
        .iter()
        .find(|(other, _)| *other == name)
        .map(|(_, value)| *value)
}

/// A list whose items an unrepeated name tells apart, by that name.
fn named(items: &[Value]) -> Option<Vec<(&str, &Value)>> {
    let named: Vec<(&str, &Value)> = items
        .iter()
        .map(|item| Some((item["name"].as_str()?, item)))
        .collect::<Option<_>>()?;
    let unique = named
        .iter()
        .enumerate()
        .all(|(at, (name, _))| named[..at].iter().all(|(other, _)| other != name));
    unique.then_some(named)
}

/// Whether a manager's fields hold the field of the template at `steps`.
fn owns(fields: &Value, steps: &[Step]) -> bool {
    steps
        .iter()
        .fold(&fields["f:spec"]["f:template"], |at, step| {
            &at[step.key().as_str()]
        })
        .is_object()
}

/// Who wrote the fields that changed: the newest manager that owns one, none where none does or
/// where the entry is of updates the API server merged.
fn writer(object: &Value, changed: &[Change]) -> Option<String> {
    let (write, _) = entries(object)
        .into_iter()
        .find(|(_, fields)| changed.iter().any(|change| owns(fields, &change.steps)))?;
    (write.manager != ANCIENT).then_some(write.manager)
}

/// A Deployment's What changed: the revision it runs, when its ReplicaSet was made, who wrote the
/// fields that differ from the revision before it, and those fields. Where it runs no revision
/// its ReplicaSets show, it says who wrote its template.
pub(crate) fn deployment(
    object: &Value,
    owned: &[&Value],
    new: Option<&Value>,
    back_off: Option<Shown>,
) -> Option<Section> {
    let Some((new, number)) = new.and_then(|new| Some((new, revision_of(new)?))) else {
        return writers(object);
    };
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
    let by = match previous {
        Some(_) => writer(object, &changed),
        None => template_writes(object)
            .into_iter()
            .next()
            .map(|write| write.manager),
    };
    let created = text(&new["metadata"]["creationTimestamp"]);
    let mut facts = Fields::default();
    facts.add("Revision", plain(number.to_string()));
    facts.maybe("When", created.clone().map(|at| Shown::Time { at }));
    facts.add(
        "Written by",
        plain(by.clone().unwrap_or_else(|| "not known".to_owned())),
    );
    facts.maybe("Changed", list(said(&changed)));
    let mut rest = Fields::default();
    let limits = limits(back_off.is_some());
    rest.maybe("BackOff", back_off);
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
    if let Some(at) = created {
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

/// What the BackOff events of a Deployment's pods that fail or wait say: how many there are, of
/// how many pods, and when the last came; where none is left, how often those pods restarted.
/// Nothing while the events are not listed, and where none of its pods fails or waits.
pub(crate) fn back_off(
    events: Option<&Found>,
    owned: &[&Value],
    pods: &[Controlled],
) -> Option<Shown> {
    let unwell: Vec<&Unwell> = owned
        .iter()
        .filter_map(|replica_set| replica_set["metadata"]["uid"].as_str())
        .flat_map(|uid| pods.iter().filter(move |pods| pods.controller == uid))
        .flat_map(|pods| &pods.pods)
        .collect();
    if unwell.is_empty() {
        return None;
    }
    let listed: &[Value] = match events? {
        Found::Listed { objects } => objects,
        Found::Unavailable { .. } => &[],
    };
    let mut told: Vec<ObjectEvent> = Vec::new();
    let mut of: HashSet<&str> = HashSet::new();
    for object in listed {
        let uid = object["regarding"]["uid"]
            .as_str()
            .filter(|uid| unwell.iter().any(|pod| pod.uid == *uid));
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
        return Some(Shown::Spans {
            spans: summary.done(),
        });
    }
    let mut restarts: Vec<u32> = unwell
        .iter()
        .map(|pod| pod.restarts)
        .filter(|restarts| *restarts > 0)
        .collect();
    restarts.sort_unstable_by(|a, b| b.cmp(a));
    restarted(&restarts).map(|said| plain(format!("none left · {said}")))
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

/// The changed fields as the section lists them, the first few and how many more there are.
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

/// What changed of a workload that has no revisions to compare: who wrote its template, the
/// newest writers first and when each did.
pub(crate) fn writers(object: &Value) -> Option<Section> {
    let writes = template_writes(object);
    let newest = writes.first()?;
    let said = |write: &Write| {
        let summary = Summary::default().part(&write.manager);
        match &write.time {
            Some(at) => summary.ago("", at.clone()),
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
    use super::*;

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
    fn a_list_whose_names_repeat_is_compared_whole() {
        let mount = |path: &str| {
            json!({ "spec": { "containers": [{ "name": "api", "volumeMounts": [
            { "name": "data", "mountPath": "/a" }, { "name": "data", "mountPath": path }
        ] }] } })
        };
        assert_eq!(
            said(&mount("/b"), &mount("/c")),
            ["spec.template.spec.containers[api].volumeMounts"]
        );
    }

    #[test]
    fn a_manager_owns_a_field_the_way_its_fields_name_it() {
        let path = [
            Step::Field("spec".to_owned()),
            Step::Field("containers".to_owned()),
            Step::Item("api".to_owned()),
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
        back_off(events.as_ref(), &[&old, &new], pods).map(|said| match said {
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
        for events in [
            listed(vec![]),
            Some(Found::Unavailable {
                message: "no".to_owned(),
            }),
        ] {
            assert_eq!(
                back_off_of(events.clone(), &pods(&[9, 12])).as_deref(),
                Some("none left · 2 pods restarted 12 and 9 times")
            );
            assert_eq!(
                back_off_of(events.clone(), &pods(&[1])).as_deref(),
                Some("none left · 1 pod restarted 1 time")
            );
            assert_eq!(
                back_off_of(events.clone(), &pods(&[2, 0, 7])).as_deref(),
                Some("none left · 2 pods restarted 7 and 2 times"),
                "a pod that never restarted is none of them"
            );
            assert_eq!(
                back_off_of(events.clone(), &pods(&[1, 2, 3, 4, 5])).as_deref(),
                Some("none left · 5 pods restarted up to 5 times")
            );
            assert_eq!(back_off_of(events, &pods(&[0, 0])), None);
        }
    }

    #[test]
    fn nothing_is_said_of_back_offs_before_the_events_are_listed_or_where_no_pod_fails() {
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
        let limits = |back_off: Option<Shown>| {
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
            limits(Some(plain("none left"))),
            "Events live an hour; managedFields keep each manager's last write."
        );
    }

    #[test]
    fn an_entry_is_a_write_with_what_it_owns() {
        let write = Write::read(&entry(
            "ci-deploy",
            "Apply",
            None,
            "2026-12-01T11:00:00Z",
            image_fields(),
        ))
        .unwrap();
        assert_eq!(
            write,
            Write {
                manager: "ci-deploy".to_owned(),
                operation: Operation::Apply,
                subresource: None,
                time: Some("2026-12-01T11:00:00Z".to_owned()),
                template: true,
            }
        );
        assert!(
            Write::read(&entry(
                "x",
                "Patch",
                None,
                "2026-12-01T11:00:00Z",
                json!({})
            ))
            .is_none()
        );
        assert!(
            !Write::read(&entry(
                "x",
                "Update",
                Some("status"),
                "2026-12-01T11:00:00Z",
                json!({ "f:status": {} })
            ))
            .unwrap()
            .template
        );
    }
}
