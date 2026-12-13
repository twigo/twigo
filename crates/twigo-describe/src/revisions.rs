//! A workload's revisions, as `kubectl rollout history` finds them (kubectl
//! v0.37.1, `pkg/polymorphichelpers/history.go`): the ReplicaSets a
//! Deployment controls, the ControllerRevisions a StatefulSet or a DaemonSet
//! controls, each with the pod template a rollback to it writes. Templates
//! stay raw JSON, so no field newer than Twigo's types is lost.

use serde_json::{Value, json};
use twigo_ipc::{Block, Revision, RevisionPods, Section, Value as Shown};
use twigo_kinds::{CONTROLLER_REVISIONS, REPLICA_SETS};

use crate::show::{code, plain, section};
use crate::{Need, text};

/// The label a Deployment's controller adds to the templates of its
/// ReplicaSets, which their comparison with its own template ignores.
pub const TEMPLATE_HASH: &str = "pod-template-hash";
/// The label a StatefulSet's and a DaemonSet's controllers give the pods of
/// a revision.
const REVISION_HASH: &str = "controller-revision-hash";
/// A ReplicaSet's revision number.
pub const REVISION: &str = "deployment.kubernetes.io/revision";
/// The numbers a rollback took a ReplicaSet's revision from, oldest first.
const REVISION_HISTORY: &str = "deployment.kubernetes.io/revision-history";
const CHANGE_CAUSE: &str = "kubernetes.io/change-cause";
/// What `kubectl rollout restart` stamps on a template.
const RESTARTED_AT: &str = "kubectl.kubernetes.io/restartedAt";
/// The directive a ControllerRevision's template carries, which the
/// strategic merge patch of a rollback reads as "replace".
const PATCH_DIRECTIVE: &str = "$patch";

/// A workload whose revisions Twigo reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Workload {
    Deployment,
    StatefulSet,
    DaemonSet,
}

impl Workload {
    pub fn of(object: &Value) -> Option<Self> {
        if twigo_kinds::group_version(object).0 != "apps" {
            return None;
        }
        match object["kind"].as_str()? {
            "Deployment" => Some(Workload::Deployment),
            "StatefulSet" => Some(Workload::StatefulSet),
            "DaemonSet" => Some(Workload::DaemonSet),
            _ => None,
        }
    }

    /// The resource of its revisions' objects.
    pub fn revisions(self) -> &'static twigo_kinds::Kind {
        match self {
            Workload::Deployment => &REPLICA_SETS,
            Workload::StatefulSet | Workload::DaemonSet => &CONTROLLER_REVISIONS,
        }
    }
}

/// What a workload's revisions are listed from: a Deployment's namespace's
/// ReplicaSets, as its Overview follows them, or the ControllerRevisions its
/// selector picks, as kubectl lists them; none for another kind.
pub fn source(workload: &Value) -> Option<Need> {
    let kind = Workload::of(workload)?;
    Some(Need {
        resource: kind.revisions().resource(),
        namespace: text(&workload["metadata"]["namespace"]),
        field_selector: None,
        label_selector: match kind {
            Workload::Deployment => None,
            Workload::StatefulSet | Workload::DaemonSet => {
                crate::show::selector(&workload["spec"]["selector"])
            }
        },
    })
}

/// The objects that `uid` controls, oldest first, by name between equals.
pub fn controlled<'a>(objects: &'a [Value], uid: &str) -> Vec<&'a Value> {
    let mut owned: Vec<&Value> = objects
        .iter()
        .filter(|object| controlled_by(object, uid))
        .collect();
    owned.sort_by(|a, b| {
        let key = |object: &&Value| {
            (
                object["metadata"]["creationTimestamp"]
                    .as_str()
                    .and_then(|at| at.parse::<jiff::Timestamp>().ok()),
                object["metadata"]["name"].as_str().map(str::to_owned),
            )
        };
        key(a).cmp(&key(b))
    });
    owned
}

/// Whether the object's controller owner reference names `uid`.
pub fn controlled_by(object: &Value, uid: &str) -> bool {
    object["metadata"]["ownerReferences"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|owner| owner["uid"] == uid && owner["controller"] == true)
}

/// The pod template a rollback to `revision` writes: a ReplicaSet's without
/// its hash label, a ControllerRevision's without its `$patch`.
pub fn template(kind: Workload, revision: &Value) -> Option<Value> {
    let mut template = match kind {
        Workload::Deployment => revision["spec"]["template"].clone(),
        Workload::StatefulSet | Workload::DaemonSet => revision["data"]["spec"]["template"].clone(),
    };
    let fields = template.as_object_mut()?;
    fields.remove(PATCH_DIRECTIVE);
    without_label(&mut template, TEMPLATE_HASH);
    Some(template)
}

/// A revision's number: a ReplicaSet without one is 0, as kubectl reads it,
/// and one kubectl cannot parse has none.
pub fn number(kind: Workload, revision: &Value) -> Option<u64> {
    match kind {
        Workload::Deployment => match &revision["metadata"]["annotations"][REVISION] {
            Value::Null => Some(0),
            value => value.as_str()?.parse().ok(),
        },
        Workload::StatefulSet | Workload::DaemonSet => revision["revision"].as_u64(),
    }
}

/// The revision whose pods the controller of `workload` keeps once a
/// rollback leaves its template `after`, as the server answers it
/// (kubernetes v1.37.3): of all its revisions in `objects`, not only the one
/// the rollback named. A Deployment's is the oldest ReplicaSet whose
/// template is that one, as `FindNewReplicaSet` takes it
/// (`pkg/controller/deployment/util/deployment_util.go`), an older twin
/// included (kubernetes#40415). A StatefulSet's or a DaemonSet's is the
/// highest-numbered ControllerRevision whose data is what the controller
/// writes for that template, as it compares the two byte for byte and takes
/// the last it finds (`pkg/controller/statefulset/stateful_set_control.go`,
/// `getStatefulSetRevisions` through `FindEqualRevisions`, and
/// `pkg/controller/daemon/update.go`, `Match` and `dedupCurHistories`): a
/// null field or one defaulted since, which a revision an older release
/// wrote holds or lacks, has it write another revision, and replace every
/// pod, but for a StatefulSet's latest revision, which its controller reuses
/// from Kubernetes 1.34.2 where it matches semantically
/// (`setMatchesLatestExistingRevision`, gate
/// `StatefulSetSemanticRevisionComparison`), while Twigo lists its pods all
/// the same.
pub fn kept<'a>(
    kind: Workload,
    workload: &Value,
    objects: &'a [Value],
    after: &Value,
) -> Option<&'a Value> {
    let uid = workload["metadata"]["uid"].as_str().unwrap_or_default();
    let mut controlled = controlled(objects, uid).into_iter();
    if kind == Workload::Deployment {
        return controlled.find(|replica_set| {
            template(kind, replica_set).is_some_and(|own| same_template(&own, after))
        });
    }
    let mut written = after.as_object().cloned().unwrap_or_default();
    written.insert(PATCH_DIRECTIVE.to_owned(), json!("replace"));
    let written = json!({ "spec": { "template": written } });
    controlled
        .filter(|revision| revision["data"] == written)
        .max_by_key(|revision| number(kind, revision))
}

/// The label selector of a workload's pods, as apimachinery formats one.
pub fn pods_selector(workload: &Value) -> Option<String> {
    crate::show::selector(&workload["spec"]["selector"])
}

/// The label the controller gives the pods that run `revision`, and its
/// value, none where the revision has none (kubernetes v1.37.3): a
/// ReplicaSet's `pod-template-hash` (`pkg/controller/deployment/sync.go`,
/// `getNewReplicaSet`), a StatefulSet's ControllerRevision's name in
/// `controller-revision-hash` (`pkg/controller/statefulset`,
/// `newVersionedStatefulSetPod`), and a DaemonSet's ControllerRevision's own
/// `controller-revision-hash` (`pkg/controller/daemon/daemon_controller.go`,
/// `syncDaemonSet`, `util.CreatePodTemplate`).
pub fn pods_label(kind: Workload, revision: &Value) -> Option<(&'static str, &str)> {
    let metadata = &revision["metadata"];
    let (key, value) = match kind {
        Workload::Deployment => (TEMPLATE_HASH, &metadata["labels"][TEMPLATE_HASH]),
        Workload::StatefulSet => (REVISION_HASH, &metadata["name"]),
        Workload::DaemonSet => (REVISION_HASH, &metadata["labels"][REVISION_HASH]),
    };
    Some((key, value.as_str()?))
}

/// Whether two pod templates make the same pods: a Deployment's hash label
/// aside, as its controller compares them (`EqualIgnoreHash`), and a null
/// field as a missing one, as a ControllerRevision written before kubernetes
/// 1.34 holds `creationTimestamp: null` where the object since holds none.
/// A StatefulSet's and a DaemonSet's controllers find a revision by its
/// bytes instead, as [`kept`] says.
pub fn same_template(a: &Value, b: &Value) -> bool {
    normalised(a) == normalised(b)
}

/// `template` as [`same_template`] compares it, so that a diff of two shows
/// only what it counts.
pub fn normalised(template: &Value) -> Value {
    let mut template = without_nulls(template.clone());
    without_label(&mut template, TEMPLATE_HASH);
    template
}

fn without_nulls(value: Value) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(key, value)| (key, without_nulls(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(without_nulls).collect()),
        value => value,
    }
}

/// Removes a label, and the labels with it once none is left.
fn without_label(template: &mut Value, key: &str) {
    without_entry(template, "labels", key);
}

fn without_entry(template: &mut Value, map: &str, key: &str) {
    let Some(metadata) = template["metadata"].as_object_mut() else {
        return;
    };
    if let Some(entries) = metadata.get_mut(map).and_then(Value::as_object_mut) {
        entries.remove(key);
        if entries.is_empty() {
            metadata.remove(map);
        }
    }
}

/// The images of a pod spec's containers, init containers first, in its
/// order.
pub fn images(spec: &Value) -> Vec<String> {
    ["initContainers", "containers"]
        .iter()
        .flat_map(|key| spec[*key].as_array().into_iter().flatten())
        .filter_map(|container| container["image"].as_str().map(str::to_owned))
        .collect()
}

/// The revisions of `workload` among `objects`, newest first.
pub fn revisions(workload: &Value, objects: &[Value]) -> Vec<Revision> {
    let Some(kind) = Workload::of(workload) else {
        return Vec::new();
    };
    let uid = workload["metadata"]["uid"].as_str().unwrap_or_default();
    let mut listed: Vec<(&Value, u64, Value)> = controlled(objects, uid)
        .into_iter()
        .rev()
        .filter_map(|object| Some((object, number(kind, object)?, template(kind, object)?)))
        .collect();
    listed.sort_by_key(|(_, number, _)| std::cmp::Reverse(*number));
    let current = current(kind, workload, &listed);
    listed
        .iter()
        .enumerate()
        .map(|(at, (object, number, template))| {
            let metadata = &object["metadata"];
            let older = listed.get(at + 1).map(|(_, _, older)| older);
            Revision {
                name: text(&metadata["name"]).unwrap_or_default(),
                uid: text(&metadata["uid"]).unwrap_or_default(),
                number: *number,
                earlier: earlier(kind, object),
                created: text(&metadata["creationTimestamp"]).unwrap_or_default(),
                images: images(&template["spec"]),
                restart: older.is_some_and(|older| restarted(template, older)),
                cause: text(&metadata["annotations"][CHANGE_CAUSE]),
                current: current == Some(at),
                pods: pods(kind, workload, object),
            }
        })
        .collect()
}

/// The revisions of `workload` among `objects` as an agent's `describe`
/// says them, which the object page's History view shows instead: each
/// one's number, creation, images and change-cause, and the one it runs;
/// nothing else of objects no mask has read. None where it has none.
pub fn agents_section(workload: &Value, objects: &[Value]) -> Option<Section> {
    let rows: Vec<Vec<Shown>> = revisions(workload, objects)
        .into_iter()
        .map(|revision| {
            vec![
                plain(revision.number.to_string()),
                Shown::Time {
                    at: revision.created,
                },
                code(revision.images.join(", ")),
                plain(revision.cause.unwrap_or_default()),
                plain(if revision.current { "current" } else { "" }),
            ]
        })
        .collect();
    if rows.is_empty() {
        return None;
    }
    let columns = ["Revision", "Created", "Images", "Change-cause", "Current"];
    Some(section(
        "core.revisions",
        "Revisions",
        vec![Block::Table {
            columns: columns.map(str::to_owned).to_vec(),
            rows,
        }],
    ))
}

/// Which of `listed`, newest first, the workload runs, among those whose
/// template is its own: a Deployment's oldest ReplicaSet, as its controller
/// finds its new ReplicaSet; a StatefulSet's update revision, else its newest
/// ControllerRevision, as its status lags its template until its controller
/// syncs; a DaemonSet's newest ControllerRevision. None where no revision's
/// template is its own, as before its controller made one.
fn current(kind: Workload, workload: &Value, listed: &[(&Value, u64, Value)]) -> Option<usize> {
    let live = &workload["spec"]["template"];
    let mut same = listed
        .iter()
        .enumerate()
        .filter(|(_, (_, _, template))| same_template(template, live));
    match kind {
        Workload::Deployment => same
            .min_by_key(|(_, (object, _, _))| created(object))
            .map(|(at, _)| at),
        Workload::StatefulSet => {
            let update = &workload["status"]["updateRevision"];
            let same: Vec<_> = same.collect();
            same.iter()
                .find(|(_, (object, _, _))| object["metadata"]["name"] == *update)
                .or(same.first())
                .map(|(at, _)| *at)
        }
        Workload::DaemonSet => same.next().map(|(at, _)| at),
    }
}

fn created(object: &Value) -> (Option<jiff::Timestamp>, Option<&str>) {
    let metadata = &object["metadata"];
    (
        metadata["creationTimestamp"]
            .as_str()
            .and_then(|at| at.parse().ok()),
        metadata["name"].as_str(),
    )
}

/// The numbers a ReplicaSet's revision had before rollbacks renumbered it,
/// oldest first; those that do not parse left out.
fn earlier(kind: Workload, revision: &Value) -> Vec<u64> {
    if kind != Workload::Deployment {
        return Vec::new();
    }
    revision["metadata"]["annotations"][REVISION_HISTORY]
        .as_str()
        .into_iter()
        .flat_map(|numbers| numbers.split(','))
        .filter_map(|number| number.trim().parse().ok())
        .collect()
}

/// Whether a rollback took the ReplicaSet back into use, so that its revision has had other
/// numbers and its creation says nothing of when it became the Deployment's again
/// ([`deployment_util.go`](https://github.com/kubernetes/kubernetes/blob/v1.37.3/pkg/controller/deployment/util/deployment_util.go#L264-L287)).
pub(crate) fn rolled_back_to(replica_set: &Value) -> bool {
    !earlier(Workload::Deployment, replica_set).is_empty()
}

/// Whether `newer` differs from `older` only by when it was restarted.
fn restarted(newer: &Value, older: &Value) -> bool {
    let at = |template: &Value| template["metadata"]["annotations"][RESTARTED_AT].clone();
    if at(newer).is_null() || at(newer) == at(older) {
        return false;
    }
    let unstamped = |template: &Value| {
        let mut template = template.clone();
        without_entry(&mut template, "annotations", RESTARTED_AT);
        template
    };
    same_template(&unstamped(newer), &unstamped(older))
}

/// A revision's pods where a status says them: a ReplicaSet's own; a
/// StatefulSet's while its current and update revisions are one, as its
/// status counts its ready pods for all its revisions together.
fn pods(kind: Workload, workload: &Value, revision: &Value) -> Option<RevisionPods> {
    let count = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
    let read = |value: &Value| count(value.as_u64().unwrap_or(0));
    match kind {
        Workload::Deployment => Some(RevisionPods {
            ready: read(&revision["status"]["readyReplicas"]),
            desired: read(&revision["spec"]["replicas"]),
        }),
        Workload::StatefulSet => {
            let status = &workload["status"];
            let name = &revision["metadata"]["name"];
            (status["currentRevision"] == *name && status["updateRevision"] == *name).then(|| {
                RevisionPods {
                    ready: read(&status["readyReplicas"]),
                    desired: count(workload["spec"]["replicas"].as_u64().unwrap_or(1)),
                }
            })
        }
        Workload::DaemonSet => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn template(image: &str) -> Value {
        json!({
            "metadata": { "labels": { "app": "web" } },
            "spec": { "containers": [{ "name": "web", "image": image }] }
        })
    }

    fn replica_set(name: &str, number: &str, created: &str, template: Value) -> Value {
        json!({
            "apiVersion": "apps/v1",
            "kind": "ReplicaSet",
            "metadata": {
                "name": name,
                "uid": format!("{name}-uid"),
                "creationTimestamp": created,
                "annotations": { REVISION: number },
                "ownerReferences": [{ "uid": "web-uid", "controller": true }]
            },
            "spec": { "replicas": 0, "template": template },
            "status": { "readyReplicas": 0 }
        })
    }

    fn hashed(mut template: Value, hash: &str) -> Value {
        template["metadata"]["labels"][TEMPLATE_HASH] = json!(hash);
        template
    }

    fn deployment(template: Value) -> Value {
        json!({
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "metadata": { "name": "web", "namespace": "default", "uid": "web-uid" },
            "spec": { "template": template }
        })
    }

    fn controller_revision(name: &str, number: u64, template: Value) -> Value {
        let mut data = template;
        data[PATCH_DIRECTIVE] = json!("replace");
        json!({
            "apiVersion": "apps/v1",
            "kind": "ControllerRevision",
            "metadata": {
                "name": name,
                "uid": format!("{name}-uid"),
                "creationTimestamp": "2026-12-01T10:00:00Z",
                "ownerReferences": [{ "uid": "web-uid", "controller": true }]
            },
            "revision": number,
            "data": { "spec": { "template": data } }
        })
    }

    #[test]
    fn a_deployment_s_revisions_come_newest_first_with_the_current_one_marked() {
        let mut renumbered = replica_set(
            "web-2",
            "4",
            "2026-12-01T11:00:00Z",
            hashed(template("web:2"), "b"),
        );
        renumbered["metadata"]["annotations"][REVISION_HISTORY] = json!("2");
        let objects = [
            replica_set(
                "web-1",
                "1",
                "2026-12-01T10:00:00Z",
                hashed(template("web:1"), "a"),
            ),
            replica_set(
                "web-3",
                "3",
                "2026-12-01T12:00:00Z",
                hashed(template("web:3"), "c"),
            ),
            renumbered,
            replica_set(
                "web-x",
                "x",
                "2026-12-01T13:00:00Z",
                hashed(template("web:x"), "d"),
            ),
        ];
        let revisions = revisions(&deployment(template("web:2")), &objects);
        let read: Vec<_> = revisions
            .iter()
            .map(|revision| (revision.name.as_str(), revision.number, revision.current))
            .collect();
        assert_eq!(
            read,
            [("web-2", 4, true), ("web-3", 3, false), ("web-1", 1, false)]
        );
        assert_eq!(revisions[0].earlier, [2]);
        assert_eq!(revisions[0].images, ["web:2"]);
        assert_eq!(
            revisions[0].pods,
            Some(RevisionPods {
                ready: 0,
                desired: 0
            })
        );
    }

    #[test]
    fn a_replica_set_without_a_number_is_revision_0() {
        let mut unnumbered = replica_set("web-0", "0", "2026-12-01T10:00:00Z", template("web:0"));
        unnumbered["metadata"]["annotations"] = json!({});
        assert_eq!(number(Workload::Deployment, &unnumbered), Some(0));
    }

    #[test]
    fn a_controller_revision_written_before_1_34_is_the_live_template_it_holds() {
        let mut stored = template("web:1");
        stored["metadata"]["creationTimestamp"] = Value::Null;
        let daemon_set = json!({
            "apiVersion": "apps/v1",
            "kind": "DaemonSet",
            "metadata": { "name": "web", "namespace": "default", "uid": "web-uid" },
            "spec": { "template": template("web:1") }
        });
        let objects = [
            controller_revision("web-a", 1, stored),
            controller_revision("web-b", 2, template("web:2")),
        ];
        let revisions = revisions(&daemon_set, &objects);
        let current: Vec<_> = revisions
            .iter()
            .filter(|revision| revision.current)
            .map(|revision| revision.name.as_str())
            .collect();
        assert_eq!(current, ["web-a"]);
        assert_eq!(
            super::template(Workload::DaemonSet, &objects[0]).unwrap()["$patch"],
            Value::Null
        );
    }

    #[test]
    fn a_stateful_set_runs_the_revision_of_its_template_its_update_revision_first() {
        let stateful_set = |image: &str, update: &str| {
            json!({
                "apiVersion": "apps/v1",
                "kind": "StatefulSet",
                "metadata": { "name": "web", "namespace": "default", "uid": "web-uid" },
                "spec": { "replicas": 3, "template": template(image) },
                "status": { "currentRevision": update, "updateRevision": update, "readyReplicas": 2 }
            })
        };
        let objects = [
            controller_revision("web-a", 1, template("web:1")),
            controller_revision("web-b", 2, template("web:2")),
            controller_revision("web-c", 3, template("web:1")),
        ];
        let current = |stateful_set: &Value| -> Vec<String> {
            revisions(stateful_set, &objects)
                .into_iter()
                .filter(|revision| revision.current)
                .map(|revision| revision.name)
                .collect()
        };
        let synced = stateful_set("web:2", "web-b");
        assert_eq!(current(&synced), ["web-b"]);
        assert_eq!(current(&stateful_set("web:1", "web-a")), ["web-a"]);
        assert_eq!(current(&stateful_set("web:1", "web-b")), ["web-c"]);
        assert_eq!(
            current(&stateful_set("web:3", "web-b")),
            Vec::<String>::new()
        );

        let revisions = revisions(&synced, &objects);
        assert_eq!(
            revisions[1].pods,
            Some(RevisionPods {
                ready: 2,
                desired: 3
            })
        );
        assert_eq!(revisions[0].pods, None);
    }

    #[test]
    fn a_revision_s_pods_carry_the_label_its_controller_gives_them() {
        let mut replica_set =
            replica_set("web-5d8f", "1", "2026-12-01T10:00:00Z", template("web:1"));
        replica_set["metadata"]["labels"] = json!({ "app": "web", TEMPLATE_HASH: "5d8f" });
        let mut controller_revision = controller_revision("web-6b8c", 1, template("web:1"));
        controller_revision["metadata"]["labels"] = json!({ "app": "web", REVISION_HASH: "6b8c" });
        assert_eq!(
            [
                pods_label(Workload::Deployment, &replica_set),
                pods_label(Workload::StatefulSet, &controller_revision),
                pods_label(Workload::DaemonSet, &controller_revision),
            ],
            [
                Some((TEMPLATE_HASH, "5d8f")),
                Some((REVISION_HASH, "web-6b8c")),
                Some((REVISION_HASH, "6b8c")),
            ]
        );
        controller_revision["metadata"]["labels"] = json!({ "app": "web" });
        assert_eq!(pods_label(Workload::DaemonSet, &controller_revision), None);
    }

    #[test]
    fn the_controller_revision_kept_is_the_highest_numbered_whose_data_its_controller_writes() {
        let mut stored = template("web:1");
        stored["metadata"]["creationTimestamp"] = Value::Null;
        let workload = json!({ "metadata": { "uid": "web-uid" } });
        let objects = [
            controller_revision("web-a", 1, stored.clone()),
            controller_revision("web-b", 2, template("web:2")),
            controller_revision("web-c", 3, template("web:1")),
            controller_revision("web-d", 4, template("web:2")),
        ];
        for kind in [Workload::StatefulSet, Workload::DaemonSet] {
            let kept = |after: &Value| {
                kept(kind, &workload, &objects, after).map(|kept| kept["metadata"]["name"].clone())
            };
            assert_eq!(kept(&template("web:1")), Some(json!("web-c")), "{kind:?}");
            assert_eq!(kept(&stored), Some(json!("web-a")), "{kind:?}");
            assert_eq!(kept(&template("web:2")), Some(json!("web-d")), "{kind:?}");
            assert_eq!(kept(&template("web:3")), None, "{kind:?}");
        }
    }

    #[test]
    fn a_deployment_keeps_the_oldest_replica_set_of_the_template() {
        let objects = [
            replica_set(
                "web-3",
                "3",
                "2026-12-01T12:00:00Z",
                hashed(template("web:1"), "c"),
            ),
            replica_set(
                "web-1",
                "1",
                "2026-12-01T10:00:00Z",
                hashed(template("web:1"), "a"),
            ),
            replica_set(
                "web-2",
                "2",
                "2026-12-01T11:00:00Z",
                hashed(template("web:2"), "b"),
            ),
        ];
        let kept = kept(
            Workload::Deployment,
            &deployment(template("web:2")),
            &objects,
            &template("web:1"),
        );
        assert_eq!(
            kept.map(|kept| &kept["metadata"]["name"]),
            Some(&json!("web-1"))
        );
    }

    #[test]
    fn a_revision_that_only_restarted_says_so() {
        let mut restarted = template("web:1");
        restarted["metadata"]["annotations"] = json!({ RESTARTED_AT: "2026-12-01T12:00:00Z" });
        let mut again = template("web:1");
        again["metadata"]["annotations"] = json!({ RESTARTED_AT: "2026-12-01T13:00:00Z" });
        let objects = [
            replica_set("web-1", "1", "2026-12-01T10:00:00Z", template("web:1")),
            replica_set("web-2", "2", "2026-12-01T12:00:00Z", restarted),
            replica_set("web-3", "3", "2026-12-01T13:00:00Z", again),
            replica_set("web-4", "4", "2026-12-01T14:00:00Z", template("web:2")),
        ];
        let read: Vec<_> = revisions(&deployment(template("web:2")), &objects)
            .iter()
            .map(|revision| (revision.number, revision.restart))
            .collect();
        assert_eq!(read, [(4, false), (3, true), (2, true), (1, false)]);
    }

    #[test]
    fn a_revision_of_another_owner_is_not_the_workload_s() {
        let mut other = replica_set("other-1", "1", "2026-12-01T10:00:00Z", template("web:1"));
        other["metadata"]["ownerReferences"][0]["uid"] = json!("other-uid");
        assert!(revisions(&deployment(template("web:1")), &[other]).is_empty());
    }

    #[test]
    fn an_agent_reads_a_revision_s_number_creation_images_cause_and_whether_it_runs() {
        let mut first = replica_set("web-1", "1", "2026-12-01T10:00:00Z", template("web:1"));
        let annotations = &mut first["metadata"]["annotations"];
        annotations[CHANGE_CAUSE] = json!("first");
        annotations["kapp.k14s.io/original"] = json!("{\"password\":\"hunter2\"}");
        let second = replica_set("web-2", "2", "2026-12-01T11:00:00Z", template("web:2"));
        let section = agents_section(&deployment(template("web:2")), &[first, second]).unwrap();
        let Block::Table { columns, rows } = &section.blocks[0] else {
            panic!("{section:?}");
        };
        assert_eq!(
            columns,
            &["Revision", "Created", "Images", "Change-cause", "Current"]
        );
        let time = |at: &str| Shown::Time { at: at.to_owned() };
        assert_eq!(
            rows,
            &[
                vec![
                    plain("2"),
                    time("2026-12-01T11:00:00Z"),
                    code("web:2"),
                    plain(""),
                    plain("current"),
                ],
                vec![
                    plain("1"),
                    time("2026-12-01T10:00:00Z"),
                    code("web:1"),
                    plain("first"),
                    plain(""),
                ],
            ]
        );
        assert_eq!(agents_section(&deployment(template("web:2")), &[]), None);
    }
}
