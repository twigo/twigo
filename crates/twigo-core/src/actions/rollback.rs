//! Rolls a Deployment, a StatefulSet or a DaemonSet back to one of its
//! revisions, as `kubectl rollout undo --to-revision` does (kubectl
//! v0.37.3, `pkg/polymorphichelpers/rollback.go`): a Deployment's template
//! becomes its ReplicaSet's, without the hash label, and its annotations
//! the ReplicaSet's but for six kubectl keeps; a StatefulSet or a DaemonSet
//! takes its ControllerRevision's `data`, a strategic merge patch that
//! replaces its template. A revision is named by its object, as a rollback
//! gives the revision it returns to the next number.

use http::Method;
use serde_json::{Map, Value, json};
use twigo_cache::object::ObjectDecoder;
use twigo_cache::once::{self, Here};
use twigo_cache::request::{Collection, Format, Selectors};
use twigo_describe::revisions::{self, Workload};
use twigo_ipc::{
    CompareWorkloadRevisions, ComparedTemplates, ErrorCode, History, IpcError, PreviewId,
    ResourceRef, RollbackPreviewed, RollbackRequest, WorkloadRef,
};
use twigo_kinds::Scope;
use twigo_kube::client::Clients;
use twigo_policy::{Attributes, Connection};

use super::{
    ATTEMPTS, Found, STRATEGIC_MERGE_PATCH, Target, decoded, find, get, kind_words, lost,
    previewing, send, sentence, sides, write,
};
use crate::bus::{FromPreview, PlanCx, Planned, Previewed};
use crate::{Core, Window};

/// The annotations a Deployment keeps through kubectl's rollback, which
/// copies the rest from the ReplicaSet (`annotationsToSkip`).
const KEPT: [&str; 6] = [
    "kubectl.kubernetes.io/last-applied-configuration",
    "deployment.kubernetes.io/revision",
    "deployment.kubernetes.io/revision-history",
    "deployment.kubernetes.io/desired-replicas",
    "deployment.kubernetes.io/max-replicas",
    "deprecated.deployment.rollback.to",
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
    /// The revision the workload ran at the preview, which its undo rolls
    /// back to; none where none was.
    current: Option<Chosen>,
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
    let target = workload(core, &space, target)?;
    let clients = core
        .clients(&target.context)
        .await
        .map_err(|error| IpcError::from(&error))?;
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
/// workload controls it, their templates as a rollback to each writes them.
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
    let target = workload(core, &space, target)?;
    let clients = core
        .clients(&target.context)
        .await
        .map_err(|error| IpcError::from(&error))?;
    let object = get(&clients, &target.path).await?;
    let held = Held::of(&target, &object)?;
    let (from, to) =
        futures::try_join!(held.revision(&clients, &from), held.revision(&clients, &to))?;
    Ok(ComparedTemplates {
        from: from.template,
        to: to.template,
    })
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
/// revision's template already, as kubectl skips it. The workload is read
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
    let dry = previewing(core, &clients, &target).await?;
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
        let current = current(&clients, &live).await?;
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
            current,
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
/// template.
async fn current(clients: &Clients, workload: &Value) -> Result<Option<Chosen>, IpcError> {
    let objects = listed(clients, workload).await?;
    Ok(revisions::revisions(workload, &objects)
        .into_iter()
        .find(|revision| revision.current)
        .map(|revision| Chosen {
            name: revision.name,
            uid: revision.uid,
            number: revision.number,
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

pub(crate) async fn plan(_: &mut PlanCx<'_>, _: String, _: PreviewId) -> Result<Planned, IpcError> {
    Err(not_yet())
}

// @todo: remove this answer once each function above reads revisions or rolls back.
fn not_yet() -> IpcError {
    IpcError::new(
        ErrorCode::ActionUnsupportedKind,
        "Twigo cannot roll back yet",
    )
}
