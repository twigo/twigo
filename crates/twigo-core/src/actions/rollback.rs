//! Rolls a Deployment, a StatefulSet or a DaemonSet back to one of its
//! revisions, as `kubectl rollout undo --to-revision` does (kubectl
//! v0.37.3, `pkg/polymorphichelpers/rollback.go`): a Deployment's template
//! becomes its ReplicaSet's, without the hash label, and its annotations
//! the ReplicaSet's but for six kubectl keeps; a StatefulSet or a DaemonSet
//! takes its ControllerRevision's `data`, a strategic merge patch that
//! replaces its template. A revision is named by its object, as a rollback
//! gives the revision it returns to the next number.

use std::collections::HashSet;
use std::sync::Arc;

use http::Method;
use serde_json::{Map, Value, json};
use twigo_cache::meta::MetaDecoder;
use twigo_cache::object::ObjectDecoder;
use twigo_cache::once::{self, Here};
use twigo_cache::request::{Collection, Format, Selectors};
use twigo_describe::revisions::{self, Workload};
use twigo_ipc::{
    Affected, CompareWorkloadRevisions, ComparedTemplates, ErrorCode, History, IpcError, PreviewId,
    ResourceRef, RollbackPreviewed, RollbackRequest, WorkloadRef,
};
use twigo_kinds::{PODS, REVISION, Scope};
use twigo_kube::client::Clients;
use twigo_policy::friction::Risk;
use twigo_policy::{Attributes, Connection};

use super::rollout::{Replacing, replacing};
use super::undo::{Asks, Revert, Unchanged};
use super::{
    ATTEMPTS, AsOf, Check, Found, STRATEGIC_MERGE_PATCH, Target, decoded, find, get, kind_words,
    lost, previewing, same, send, sentence, sides, write, write_as_of,
};
use crate::bus::{self, Acts, Finished, FromPreview, OnContext, PlanCx, Planned, Previewed, RunCx};
use crate::{Core, Window};

/// What `kubectl apply` keeps of what it applied, which kubectl's rollback
/// leaves as it is.
const LAST_APPLIED: &str = "kubectl.kubernetes.io/last-applied-configuration";

/// The annotations a Deployment keeps through kubectl's rollback, which
/// copies the rest from the ReplicaSet (`annotationsToSkip`).
const KEPT: [&str; 9] = [
    LAST_APPLIED,
    REVISION,
    "deployment.kubernetes.io/revision-history",
    "deployment.kubernetes.io/desired-replicas",
    "deployment.kubernetes.io/max-replicas",
    "deprecated.deployment.rollback.to",
    "scheduling.k8s.io/workload-name",
    "scheduling.k8s.io/group-template-name",
    "scheduling.k8s.io/parent-compositepodgroup",
];

/// What a rollback's preview prepared, sent by the plan of its id.
pub(crate) struct Prepared {
    pub context: String,
    pub writes: Vec<Attributes>,
    /// That of the clients the preview read with, which its plan runs on.
    pub connection: Option<Connection>,
    target: Target,
    kind: Workload,
    /// `deployment web`.
    what: String,
    /// The workload's uid and generation as the dry run found them, which
    /// the run holds to.
    uid: String,
    generation: i64,
    /// The revision it rolls back to.
    revision: Chosen,
    patch: Value,
    /// The template the dry run answered, which the controller finds its
    /// revision by.
    template: Value,
    /// The revision the workload ran at the preview, which its undo rolls
    /// back to; none where none was.
    former: Option<Box<Former>>,
}

impl Prepared {
    /// As the audit log names the command that sends it, and its object.
    pub(crate) fn audited(&self) -> (&'static str, String) {
        let target = self
            .writes
            .first()
            .map_or_else(|| self.what.clone(), Attributes::target);
        ("rollback", target)
    }
}

/// The revision a workload ran before a rollback, which its undo rolls
/// back to: by its object's name, held to its uid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Former {
    kind: Workload,
    name: String,
    uid: String,
    /// Its number as the undo's plan read it, which its kubectl line names;
    /// the preview's until then.
    number: u64,
    /// The workload's template as the rollback's preview read it, which the
    /// undo writes back and its controller finds this revision by.
    template: Value,
    /// The workload's annotations as the rollback's preview read them, which
    /// the undo is held to.
    annotations: Value,
}

/// A revision, by its object.
#[derive(Debug, Clone)]
struct Chosen {
    name: String,
    uid: String,
    number: u64,
}

/// A workload's revisions, read once with the UI's clients as the History
/// view follows them; a list the cluster refuses is the history's problem.
pub(crate) async fn revisions(core: &Core, request: WorkloadRef) -> Result<History, IpcError> {
    let WorkloadRef { space, target } = request;
    let target = &workload(core, &space, target)?;
    let read = |clients: Arc<Clients>| async move {
        let object = get(&clients, &target.path).await?;
        Ok(match listed(&clients, &object).await {
            Ok(objects) => History {
                revisions: revisions::revisions(&object, &objects),
                problem: None,
            },
            Err(problem) => History {
                revisions: Vec::new(),
                problem: Some(problem),
            },
        })
    };
    core.hub.over(&target.context, read).await?
}

/// The workload a rollback acts on, of a kind that has revisions.
fn workload(core: &Core, space: &str, target: ResourceRef) -> Result<Target, IpcError> {
    let target = Target::of(core, space, target)?;
    if !target.is("apps", &["deployments", "statefulsets", "daemonsets"]) {
        return Err(IpcError::new(
            ErrorCode::ActionUnsupportedKind,
            "Twigo rolls back deployments, stateful sets and daemon sets",
        ));
    }
    Ok(target)
}

/// The objects a workload's revisions are among, read once.
async fn listed(clients: &Clients, workload: &Value) -> Result<Vec<Value>, IpcError> {
    let Some(need) = revisions::source(workload) else {
        return Ok(Vec::new());
    };
    let scope = need.namespace.map_or(Scope::Cluster, Scope::Namespace);
    let path = need.resource.path(&scope);
    let selectors = Selectors {
        field: need.field_selector,
        label: need.label_selector,
    };
    let collection = Collection {
        path: &path,
        format: Format::Object,
        selectors: &selectors,
    };
    let mut decoder = ObjectDecoder::new();
    let read = once::paged_in(clients, &collection, &mut decoder, usize::MAX, &Here).await?;
    read.items
        .iter()
        .map(|object| decoded(object.json.get()))
        .collect()
}

/// Two revisions of a workload, each read once and refused unless the
/// workload controls it, their templates as a rollback to each writes them,
/// normalised as their equality is.
pub(crate) async fn compare(
    core: &Core,
    request: CompareWorkloadRevisions,
) -> Result<ComparedTemplates, IpcError> {
    let CompareWorkloadRevisions {
        space,
        target,
        from,
        to,
    } = request;
    let (target, from, to) = (&workload(core, &space, target)?, &from, &to);
    let read = |clients: Arc<Clients>| async move {
        let object = get(&clients, &target.path).await?;
        let held = Held::of(target, &object)?;
        let (from, to) =
            futures::try_join!(held.revision(&clients, from), held.revision(&clients, to))?;
        Ok(ComparedTemplates {
            from: revisions::normalised(&from.template),
            to: revisions::normalised(&to.template),
        })
    };
    core.hub.over(&target.context, read).await?
}

/// A workload as a rollback holds it, to read its revisions by name.
struct Held<'a> {
    target: &'a Target,
    kind: Workload,
    uid: String,
    /// `deployment web`.
    what: String,
}

impl<'a> Held<'a> {
    fn of(target: &'a Target, object: &Value) -> Result<Self, IpcError> {
        let kind = Workload::of(object).ok_or_else(|| {
            IpcError::new(
                ErrorCode::AnswerUndecodable,
                "the server answered another kind than the one asked for",
            )
        })?;
        Ok(Self {
            target,
            kind,
            uid: object["metadata"]["uid"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            what: format!(
                "{} {}",
                kind_words(object["kind"].as_str().unwrap_or_default()),
                target.name
            ),
        })
    }

    /// The revision `name`, gone unless the workload still controls it.
    async fn revision(&self, clients: &Clients, name: &str) -> Result<Read, IpcError> {
        let resource = self.kind.revisions().resource();
        let path = resource.object_path(self.target.namespace.as_deref(), name)?;
        let gone = || {
            IpcError::new(
                ErrorCode::ActionRevisionGone,
                format!("{} no longer has the revision {name}", sentence(&self.what)),
            )
        };
        let object = match find(clients, &path).await? {
            Found::Object(object) if revisions::controlled_by(&object, &self.uid) => object,
            _ => return Err(gone()),
        };
        let (Some(number), Some(template)) = (
            revisions::number(self.kind, &object),
            revisions::template(self.kind, &object),
        ) else {
            return Err(gone());
        };
        Ok(Read {
            name: name.to_owned(),
            number,
            template,
            object,
        })
    }

    /// The revision `name` read again, refused unless it is still the object
    /// of `uid` and, where `number` is given, still of that number, which a
    /// kubectl line names; `sent` says what Twigo did then.
    async fn again(
        &self,
        clients: &Clients,
        name: &str,
        uid: &str,
        number: Option<u64>,
        sent: &str,
    ) -> Result<Read, IpcError> {
        let read = self.revision(clients, name).await?;
        if read.chosen().uid != uid {
            return Err(IpcError::new(
                ErrorCode::ActionRevisionGone,
                format!(
                    "The revision {name} of {} was made anew since, so {sent}",
                    self.what
                ),
            ));
        }
        if let Some(number) = number
            && read.number != number
        {
            return Err(IpcError::new(
                ErrorCode::ActionObjectChanged,
                format!(
                    "Revision {number} of {} is revision {} now, so {sent}",
                    self.what, read.number
                ),
            ));
        }
        Ok(read)
    }
}

/// A revision as read.
struct Read {
    name: String,
    number: u64,
    template: Value,
    object: Value,
}

impl Read {
    fn chosen(&self) -> Chosen {
        Chosen {
            name: self.name.clone(),
            uid: self.object["metadata"]["uid"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            number: self.number,
        }
    }
}

/// Dry-runs the rollback of a workload to the revision the request names,
/// with kubectl's request, and keeps what it prepared for the page; it
/// answers `Unchanged` and sends nothing where the workload runs that
/// revision's template already, as kubectl skips it, and `Unchanged` too
/// where the dry run leaves the workload as it is. The workload is read
/// again and the whole done over when a write landed between the read and
/// the dry run, up to [`ATTEMPTS`] times.
pub(crate) async fn preview(
    core: &Core,
    window: &Window,
    request: RollbackRequest,
) -> Result<RollbackPreviewed, IpcError> {
    let RollbackRequest {
        space,
        target,
        revision,
    } = request;
    let target = workload(core, &space, target)?;
    let object = Previewed {
        context: target.context.clone(),
        group: target.resource.group.clone(),
        kind: twigo_kinds::by_plural(&target.resource.group, &target.resource.resource)
            .map_or_else(String::new, |kind| kind.kind.to_owned()),
        namespace: target.namespace.clone(),
        name: target.name.clone(),
    };
    let started = core.bus.start_preview(window, &object);
    let clients = core
        .clients(&target.context)
        .await
        .map_err(|error| IpcError::from(&error))?;
    let dry = previewing(core, &clients, &target, "rollback").await?;
    let mut what = String::new();
    for attempt in 0..ATTEMPTS {
        let live = get(&clients, &target.path).await?;
        let held = Held::of(&target, &live)?;
        what.clone_from(&held.what);
        if held.kind == Workload::Deployment && live["spec"]["paused"] == true {
            return Err(IpcError::new(
                ErrorCode::ActionPaused,
                format!(
                    "{} is paused, so it cannot roll back until its rollout resumes",
                    sentence(&held.what)
                ),
            ));
        }
        let read = held.revision(&clients, &revision).await?;
        if revisions::same_template(&read.template, &live["spec"]["template"]) {
            return Ok(RollbackPreviewed::Unchanged {
                number: read.number,
            });
        }
        let former = former(&clients, held.kind, &live).await?;
        let patch = patch(held.kind, &live, &read);
        let mut locked = patch.clone();
        locked["metadata"]["resourceVersion"] = live["metadata"]["resourceVersion"].clone();
        let request = write(
            Method::PATCH,
            &format!("{}?dryRun=All", target.path),
            STRATEGIC_MERGE_PATCH,
            &locked,
        );
        let (result, warnings) = match send(&dry.api, request).await {
            Ok(answered) => answered,
            Err(kube::Error::Api(status)) if status.code == 409 => {
                lost(attempt).await;
                continue;
            }
            Err(error) => return Err(twigo_kube::errors::request(&error)),
        };
        let annotations = |object: &Value| object["metadata"]["annotations"].clone();
        if result["spec"]["template"] == live["spec"]["template"]
            && (held.kind != Workload::Deployment || annotations(&result) == annotations(&live))
        {
            return Ok(RollbackPreviewed::Unchanged {
                number: read.number,
            });
        }
        let number = read.number;
        let prepared = Prepared {
            context: target.context.clone(),
            writes: vec![target.attributes(Method::PATCH, None)],
            connection: clients.connection(),
            target: target.clone(),
            kind: held.kind,
            what: held.what.clone(),
            uid: held.uid.clone(),
            generation: live["metadata"]["generation"].as_i64().unwrap_or_default(),
            revision: read.chosen(),
            patch,
            template: result["spec"]["template"].clone(),
            former,
        };
        let from = FromPreview {
            object,
            started,
            proposed: None,
        };
        let id = core.bus.keep_preview(window, from, prepared)?;
        let (live, result) = sides(live, result, false);
        return Ok(RollbackPreviewed::Ready {
            id,
            number,
            live,
            result,
            warnings,
        });
    }
    Err(IpcError::new(
        ErrorCode::ActionKeptChanging,
        format!(
            "{} kept changing, so Twigo could not preview its rollback",
            sentence(&what)
        ),
    ))
}

/// The revision a workload runs, where one of its revisions is its
/// template, as the undo of a rollback from there returns to it.
async fn former(
    clients: &Clients,
    kind: Workload,
    workload: &Value,
) -> Result<Option<Box<Former>>, IpcError> {
    let objects = listed(clients, workload).await?;
    Ok(revisions::revisions(workload, &objects)
        .into_iter()
        .find(|revision| revision.current)
        .map(|revision| {
            Box::new(Former {
                kind,
                name: revision.name,
                uid: revision.uid,
                number: revision.number,
                template: workload["spec"]["template"].clone(),
                annotations: workload["metadata"]["annotations"].clone(),
            })
        }))
}

/// kubectl's request for a rollback to `read`, as one object, so a run can
/// hold it to what it read: a Deployment's template replaced by the
/// revision's, and each of its annotations set as the ReplicaSet's or
/// removed where the ReplicaSet lacks it, but for those kubectl keeps,
/// which stay as they are when it is written; a ControllerRevision's
/// `data` as stored, which replaces the template.
fn patch(kind: Workload, live: &Value, read: &Read) -> Value {
    if kind != Workload::Deployment {
        return read.object["data"].clone();
    }
    let mut template = read.template.clone();
    template["$patch"] = json!("replace");
    let kept = |key: &String| KEPT.contains(&key.as_str());
    let mut annotations: Map<String, Value> = read.object["metadata"]["annotations"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| !kept(key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    for key in live["metadata"]["annotations"]
        .as_object()
        .into_iter()
        .flat_map(|annotations| annotations.keys())
    {
        if !kept(key) && !annotations.contains_key(key) {
            annotations.insert(key.clone(), Value::Null);
        }
    }
    json!({
        "metadata": { "annotations": annotations },
        "spec": { "template": template },
    })
}

/// The plan of a rollback's preview, by its id, which takes it: the pods
/// its template replaces, and what will not go as the person may expect.
pub(crate) async fn plan(
    cx: &mut PlanCx<'_>,
    space: String,
    preview: PreviewId,
) -> Result<Planned, IpcError> {
    let (prepared, from) = cx.take_rollback(preview)?;
    let target = prepared.target.clone();
    let clients = cx.clients(&target.context).await?;
    if clients.connection() != prepared.connection {
        return Err(IpcError::new(
            ErrorCode::ActionClusterChanged,
            format!(
                "{} names another cluster now than the one previewed, so preview the rollback again",
                target.context
            ),
        ));
    }
    let object = get(&clients, &target.path).await?;
    as_previewed(&object, &prepared.uid, prepared.generation, &prepared.what)?;
    let held = Held {
        target: &target,
        kind: prepared.kind,
        uid: prepared.uid.clone(),
        what: prepared.what.clone(),
    };
    held.revision(&clients, &prepared.revision.name).await?;
    let objects = listed(&clients, &object).await?;
    let kept = revisions::kept(prepared.kind, &object, &objects, &prepared.template);
    let number = prepared.revision.number;
    let (consequences, affected) =
        said(&clients, &target, prepared.kind, &object, kept, number).await;
    let kubectl = line(&target, &object, &objects, number)?;
    let what = &prepared.what;
    let place = target.place();
    let context = &target.context;
    let (command, audited) = prepared.audited();
    Ok(Planned {
        question: format!("Roll back {what} to revision {number}{place} on {context}?"),
        confirm: "Roll Back".to_owned(),
        destructive: false,
        doing: format!("Rolling back {what} to revision {number}"),
        consequences,
        affected,
        command_line: kubectl,
        command: command.into(),
        dry_run: None,
        target: audited,
        acts: Acts::OnContext(Box::new(OnContext {
            writes: prepared.writes.clone(),
            context: context.clone(),
            space: Some(space),
            risk: Risk::Reviewed,
            previewed: Some(from),
            run: bus::Run::Sends(Box::new(move |cx| Box::pin(run(cx, prepared)))),
        })),
    })
}

/// Sends what the preview prepared as of a read of the workload, once the
/// revision is still the workload's under the number its plan named; the
/// write is refused once the workload was replaced or its generation moved
/// since.
async fn run(cx: RunCx, prepared: Prepared) -> Result<Finished, IpcError> {
    let clients = cx.clients("rolled back nothing").await?;
    let Prepared {
        target,
        kind,
        what,
        uid,
        generation,
        revision,
        patch,
        former,
        ..
    } = prepared;
    let held = Held {
        target: &target,
        kind,
        uid: uid.clone(),
        what: what.clone(),
    };
    held.again(
        &clients,
        &revision.name,
        &revision.uid,
        Some(revision.number),
        "Twigo rolled back nothing",
    )
    .await?;
    let written = write_as_of(
        &clients,
        &target.path,
        &target.path,
        STRATEGIC_MERGE_PATCH,
        &patch,
        async |object: Value| {
            as_previewed(&object, &uid, generation, &what)?;
            Ok(Check::Write(()))
        },
        IpcError::new(
            ErrorCode::ActionKeptChanging,
            format!(
                "{} kept changing, so Twigo rolled back nothing",
                sentence(&what)
            ),
        ),
    )
    .await?;
    let answer = match written {
        AsOf::Written { answer, .. } => answer,
        AsOf::Ended(finished) => return Ok(finished),
    };
    let done = format!("Rolled back {what} to revision {}", revision.number);
    // The controller writes the revision's number through `/status`, which
    // leaves the generation as this write answered it.
    let (Some(former), Some(generation)) = (former, answer["metadata"]["generation"].as_i64())
    else {
        return Ok(Finished::Done(done));
    };
    let revert = Revert {
        target,
        subresource: None,
        content_type: STRATEGIC_MERGE_PATCH,
        // The undo's plan makes the patch, its words and its line from the
        // revision as it reads it then.
        patch: Value::Null,
        uid,
        unchanged: Unchanged::Generation(generation),
        asks: Asks::Rollback(former),
        said: Vec::new(),
        what,
        past: "rolled it back",
        question: String::new(),
        doing: String::new(),
        done: String::new(),
        kubectl: None,
    };
    Ok(Finished::Undoable {
        text: done,
        revert: Box::new(revert),
    })
}

/// The undo's plan of a rollback: the revision the workload ran before,
/// read again, so no undo runs where it is gone; the patch that rolls back
/// to it from `object`, kubectl's line with its number now, and what a
/// rollback's plan says of it. Its diff is the rollback's the other way,
/// which the person has just seen, unless it leaves a Deployment other
/// annotations than the preview read: then it asks as a lasting change
/// does, and says which.
pub(crate) async fn undoing(
    clients: &Clients,
    revert: &mut Revert,
    former: &Former,
    object: &Value,
) -> Result<(Risk, Vec<String>, Vec<Affected>), IpcError> {
    let held = Held {
        target: &revert.target,
        kind: former.kind,
        uid: revert.uid.clone(),
        what: revert.what.clone(),
    };
    let read = held
        .again(
            clients,
            &former.name,
            &former.uid,
            None,
            "it cannot be undone",
        )
        .await?;
    let target = &revert.target;
    let objects = listed(clients, object).await?;
    let kept = revisions::kept(former.kind, object, &objects, &former.template);
    let number = read.number;
    let (mut consequences, affected) =
        said(clients, target, former.kind, object, kept, number).await;
    let kubectl = line(target, object, &objects, number)?;
    let (what, place, context) = (&revert.what, target.place(), &target.context);
    revert.question = format!("Roll back {what} to revision {number}{place} on {context}?");
    revert.doing = format!("Rolling back {what} to revision {number}");
    revert.done = format!("Rolled back {what} to revision {number}");
    revert.kubectl = kubectl;
    revert.patch = patch(former.kind, object, &read);
    revert.asks = Asks::Rollback(Box::new(Former {
        number,
        ..former.clone()
    }));
    let risk = match unseen(&former.annotations, object, &revert.patch, number) {
        Some(said) => {
            consequences.insert(0, said);
            Risk::Lasting
        }
        None => Risk::Reviewed,
    };
    Ok((risk, consequences, affected))
}

/// kubectl's line for a rollback of `object` to its revision `number`, none
/// where kubectl would take another of its revisions among `objects` for it:
/// `--to-revision 0` is the one before the newest, and of two revisions of
/// one number kubectl takes the first it lists (kubectl v0.37.3,
/// `pkg/polymorphichelpers/rollback.go`, `deploymentRevision` and
/// `findHistory`).
fn line(
    target: &Target,
    object: &Value,
    objects: &[Value],
    number: u64,
) -> Result<Option<String>, IpcError> {
    if number == 0 {
        return Ok(None);
    }
    let numbered = revisions::revisions(object, objects)
        .iter()
        .filter(|revision| revision.number == number)
        .count();
    if numbered > 1 {
        return Ok(None);
    }
    let workload = format!("{}/{}", target.resource.name(), target.name);
    target
        .kubectl(&[
            "rollout",
            "undo",
            &workload,
            "--to-revision",
            &number.to_string(),
        ])
        .map(Some)
}

/// Refuses the run of an undo once the revision its plan rolls back to is
/// gone, no longer the workload's, or numbered otherwise than its kubectl
/// line names, as a rollback's run does.
pub(crate) async fn unmoved(
    clients: &Clients,
    revert: &Revert,
    former: &Former,
) -> Result<(), IpcError> {
    let held = Held {
        target: &revert.target,
        kind: former.kind,
        uid: revert.uid.clone(),
        what: revert.what.clone(),
    };
    held.again(
        clients,
        &former.name,
        &former.uid,
        Some(former.number),
        "Twigo put nothing back",
    )
    .await?;
    Ok(())
}

/// What the annotations `patch` leaves `object` differ in from `before`, but
/// for those kubectl keeps, as a sentence; none where they are the same or
/// `patch` leaves them be. A Deployment's controller copies its annotations
/// onto its new ReplicaSet and never takes one off, so the revision an undo
/// returns to may hold annotations the Deployment lost before the rollback,
/// which no diff showed.
fn unseen(before: &Value, object: &Value, patch: &Value, number: u64) -> Option<String> {
    let set = patch["metadata"]["annotations"].as_object()?;
    let mut after = object["metadata"]["annotations"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    for (key, value) in set {
        if value.is_null() {
            after.remove(key);
        } else {
            after.insert(key.clone(), value.clone());
        }
    }
    let before = before.as_object().cloned().unwrap_or_default();
    let shown = |key: &&String| !KEPT.contains(&key.as_str());
    let brought: Vec<&str> = after
        .keys()
        .filter(shown)
        .filter(|key| !before.contains_key(*key))
        .map(String::as_str)
        .collect();
    let removed: Vec<&str> = before
        .keys()
        .filter(shown)
        .filter(|key| !after.contains_key(*key))
        .map(String::as_str)
        .collect();
    let changed: Vec<&str> = after
        .iter()
        .filter(|(key, value)| shown(key) && before.get(*key).is_some_and(|was| was != *value))
        .map(|(key, _)| key.as_str())
        .collect();
    let parts: Vec<String> = [
        ("brings back", brought),
        ("removes", removed),
        ("changes", changed),
    ]
    .into_iter()
    .filter(|(_, keys)| !keys.is_empty())
    .map(|(does, keys)| format!("{does} {}", keys.join(", ")))
    .collect();
    let said = match parts.as_slice() {
        [] => return None,
        [only] => only.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    Some(format!(
        "Its annotations become revision {number}'s, not those it had before the rollback: it {said}."
    ))
}

/// What a rollback of `object` to its revision `number`, a rollback's or
/// its undo's, does that one may not expect, and the pods it replaces, but
/// for those of the revision its controller keeps, `kept`: what its update
/// strategy does to them, a StatefulSet that waits on a pod that is not
/// ready, an owner that puts its template back, and a last-applied
/// configuration it leaves.
async fn said(
    clients: &Clients,
    target: &Target,
    kind: Workload,
    object: &Value,
    kept: Option<&Value>,
    number: u64,
) -> (Vec<String>, Vec<Affected>) {
    let replacing = replacing(clients, target, object).await;
    let replaced = replaced(clients, target, kind, object, kept).await;
    let (mut consequences, affected) = narrowed(replacing, replaced, number);
    consequences.extend(waiting(kind, object));
    consequences.extend(owners(object));
    if !object["metadata"]["annotations"][LAST_APPLIED].is_null() {
        consequences.push(format!(
            "It was applied with kubectl apply, and the rollback leaves its {LAST_APPLIED} as it is, which the next kubectl apply compares with: apply the earlier configuration file instead to keep the two together."
        ));
    }
    (consequences, affected)
}

/// What `replacing` says a rollback to its revision `number` does, its pods
/// narrowed to those one read of the workload's pods, `replaced`, names,
/// and its words to that list: none is replaced where the walk found pods,
/// read all it needed and left none. Where that read failed, the walk's
/// pods stay listed, the safe side in a confirmation, with a sentence that
/// some may stay, unless the walk found none, whose failure to list them it
/// says already.
fn narrowed(
    mut replacing: Replacing,
    replaced: Result<HashSet<String>, IpcError>,
    number: u64,
) -> (Vec<String>, Vec<Affected>) {
    let Some(pods) = &mut replacing.pods else {
        return replacing.told();
    };
    match replaced {
        Ok(replaced) => {
            let found = !pods.is_empty();
            pods.retain(|pod| replaced.contains(&pod.name));
            if found && pods.is_empty() && replacing.unknown.is_empty() {
                replacing.said = format!(
                    "None of its pods is replaced: those it would replace run revision {number}'s template already."
                );
            }
        }
        Err(_) if !pods.is_empty() => replacing.unknown.push(format!(
            "Some of the pods it lists may run revision {number}'s template already and stay: Twigo could not read which revision each runs."
        )),
        Err(_) => {}
    }
    replacing.told()
}

/// The pods of `object` a rollback replaces, as one read finds them: all
/// its selector picks but those of the revision its controller keeps,
/// `kept`, by the label it gives them. A pod the walk of what the workload
/// owns found and this read does not went meanwhile.
async fn replaced(
    clients: &Clients,
    target: &Target,
    kind: Workload,
    object: &Value,
    kept: Option<&Value>,
) -> Result<HashSet<String>, IpcError> {
    let namespace = target.namespace.clone().unwrap_or_default();
    let path = PODS.resource().path(&Scope::Namespace(namespace));
    let selectors = Selectors {
        field: None,
        label: revisions::pods_selector(object),
    };
    let collection = Collection {
        path: &path,
        format: Format::Metadata,
        selectors: &selectors,
    };
    let read = once::paged_in(clients, &collection, &mut MetaDecoder, usize::MAX, &Here).await?;
    let runs = kept.and_then(|kept| revisions::pods_label(kind, kept));
    Ok(read
        .items
        .into_iter()
        .filter(|row| !runs.is_some_and(|(key, value)| row.meta.label(key) == Some(value)))
        .map(|row| row.meta.name.into())
        .collect())
}

/// Refuses `object` once it is not the workload the preview read: another
/// object of its name, or one whose generation moved since.
fn as_previewed(object: &Value, uid: &str, generation: i64, what: &str) -> Result<(), IpcError> {
    same(object, uid, what, "rolled back nothing")?;
    if object["metadata"]["generation"].as_i64() != Some(generation) {
        return Err(IpcError::new(
            ErrorCode::ActionObjectChanged,
            format!(
                "{} changed since the preview, so Twigo rolled back nothing",
                sentence(what)
            ),
        ));
    }
    Ok(())
}

/// That a StatefulSet that starts its pods in order waits on those that are
/// not ready: the docs' forced rollback, which takes deleting the pods
/// the broken template made
/// (<https://kubernetes.io/docs/concepts/workloads/controllers/statefulset/#forced-rollback>).
fn waiting(kind: Workload, object: &Value) -> Option<String> {
    let spec = &object["spec"];
    let ordered = spec["podManagementPolicy"]
        .as_str()
        .unwrap_or("OrderedReady")
        == "OrderedReady";
    let rolling = spec["updateStrategy"]["type"]
        .as_str()
        .unwrap_or("RollingUpdate")
        == "RollingUpdate";
    if kind != Workload::StatefulSet || !ordered || !rolling {
        return None;
    }
    let desired = spec["replicas"].as_u64().unwrap_or(1);
    let ready = object["status"]["readyReplicas"].as_u64().unwrap_or(0);
    let unready = desired.saturating_sub(ready);
    let are = if unready == 1 { "is" } else { "are" };
    (unready > 0).then(|| {
        format!(
            "{unready} of its pods {are} not ready, and it replaces its pods in order, each once the one before is ready: delete those its broken template made, or the rollback waits on them."
        )
    })
}

/// Who puts the workload's template back, by the marks its owner leaves on
/// it: Argo CD's tracking annotation (argo-cd v3.6.4,
/// `common/common.go`, its default tracking), the labels of Flux's
/// kustomize-controller and helm-controller (fluxcd/pkg `ssa/v0.83.0`,
/// `manager.go`; helm-controller v1.7.2,
/// `internal/postrender/common_renderer.go`) and Helm's annotations
/// (helm v4.3.3, `pkg/action/validate.go`).
fn owners(object: &Value) -> Vec<String> {
    let labels = &object["metadata"]["labels"];
    let annotations = &object["metadata"]["annotations"];
    let mut said = Vec::new();
    if let Some(tracking) = annotations["argocd.argoproj.io/tracking-id"].as_str() {
        let application = tracking.split(':').next().unwrap_or(tracking);
        said.push(format!(
            "Argo CD's application {application} tracks it: its next sync, or its self-heal, puts back the template its source holds."
        ));
    }
    let flux = |group: &str| {
        let name = labels[format!("{group}/name")].as_str()?;
        let namespace = labels[format!("{group}/namespace")].as_str()?;
        Some((name.to_owned(), namespace.to_owned()))
    };
    if let Some((name, namespace)) = flux("kustomize.toolkit.fluxcd.io") {
        said.push(format!(
            "Flux's Kustomization {name} in {namespace} applies it: its next reconciliation puts back the template its source holds."
        ));
    }
    if let Some((name, namespace)) = flux("helm.toolkit.fluxcd.io") {
        said.push(format!(
            "Flux's HelmRelease {name} in {namespace} installs it: its next upgrade puts back the template its chart renders."
        ));
    } else if let (Some(release), Some(namespace)) = (
        annotations["meta.helm.sh/release-name"].as_str(),
        annotations["meta.helm.sh/release-namespace"].as_str(),
    ) {
        said.push(format!(
            "Helm's release {release} in {namespace} installs it: its next upgrade puts back the template its chart renders."
        ));
    }
    said
}

#[cfg(test)]
mod tests {
    use twigo_ipc::ObjectRef;

    use super::*;

    const IN_TURN: &str = "Its pods are replaced in turn, as its update strategy says.";

    fn walked(pods: &[&str], unknown: &[&str]) -> Replacing {
        Replacing {
            said: IN_TURN.to_owned(),
            pods: Some(
                pods.iter()
                    .map(|name| ObjectRef {
                        group: String::new(),
                        version: "v1".to_owned(),
                        kind: "Pod".to_owned(),
                        namespace: Some("a".to_owned()),
                        name: (*name).to_owned(),
                    })
                    .collect(),
            ),
            unknown: unknown.iter().map(|said| (*said).to_owned()).collect(),
        }
    }

    fn told(
        replacing: Replacing,
        replaced: Result<HashSet<String>, IpcError>,
    ) -> (Vec<String>, Vec<String>) {
        let (said, affected) = narrowed(replacing, replaced, 3);
        let listed = affected
            .into_iter()
            .flat_map(|affected| affected.objects)
            .map(|pod| pod.name)
            .collect();
        (said, listed)
    }

    fn only(names: &[&str]) -> Result<HashSet<String>, IpcError> {
        Ok(names.iter().map(|name| (*name).to_owned()).collect())
    }

    fn refused() -> Result<HashSet<String>, IpcError> {
        Err(IpcError::new(
            ErrorCode::ServerForbidden,
            "pods is forbidden",
        ))
    }

    #[test]
    fn a_rollback_says_none_of_its_pods_is_replaced_only_where_it_read_each() {
        let none = "None of its pods is replaced: those it would replace run revision 3's template already.";
        let unlisted = "Twigo cannot list replica sets in a, so it cannot say which go with it.";
        let cases = [
            (
                walked(&["web-0", "web-1"], &[]),
                only(&["web-1"]),
                vec![IN_TURN],
                vec!["web-1"],
            ),
            (
                walked(&["web-0", "web-1"], &[]),
                only(&[]),
                vec![none],
                vec![],
            ),
            (walked(&[], &[]), only(&[]), vec![IN_TURN], vec![]),
            (
                walked(&[], &[unlisted]),
                only(&[]),
                vec![IN_TURN, unlisted],
                vec![],
            ),
            (
                walked(&["web-0"], &[unlisted]),
                only(&[]),
                vec![IN_TURN, unlisted],
                vec![],
            ),
        ];
        for (replacing, replaced, said, listed) in cases {
            assert_eq!(told(replacing, replaced), (owned(&said), owned(&listed)));
        }
    }

    #[test]
    fn a_rollback_whose_pods_it_cannot_read_again_lists_the_walk_s_and_says_so_once() {
        let unread = "Some of the pods it lists may run revision 3's template already and stay: Twigo could not read which revision each runs.";
        let unlisted = "Twigo cannot list pods in a, so it cannot say which go with it.";
        assert_eq!(
            told(walked(&["web-0", "web-1"], &[]), refused()),
            (owned(&[IN_TURN, unread]), owned(&["web-0", "web-1"]))
        );
        assert_eq!(
            told(walked(&[], &[unlisted]), refused()),
            (owned(&[IN_TURN, unlisted]), Vec::new())
        );
    }

    #[test]
    fn a_rollback_leaves_a_deployment_the_workload_it_is_scheduled_with() {
        let live = json!({ "metadata": { "annotations": {
            "scheduling.k8s.io/workload-name": "now",
            "scheduling.k8s.io/group-template-name": "web",
            "example.com/added": "yes",
        } } });
        let read = Read {
            name: "api-1".to_owned(),
            number: 1,
            template: json!({ "spec": {} }),
            object: json!({ "metadata": { "annotations": {
                "scheduling.k8s.io/workload-name": "then",
                "scheduling.k8s.io/parent-compositepodgroup": "then",
                "example.com/cause": "first",
            } } }),
        };
        assert_eq!(
            patch(Workload::Deployment, &live, &read)["metadata"]["annotations"],
            json!({ "example.com/cause": "first", "example.com/added": null })
        );
    }

    fn owned(said: &[&str]) -> Vec<String> {
        said.iter().map(|said| (*said).to_owned()).collect()
    }
}
