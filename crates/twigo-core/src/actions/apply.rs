//! Applies an edit (ARCHITECTURE 6.5): a preview builds the apply
//! configuration ([`twigo_apply::apply`]), dry-runs it and keeps what it
//! prepared in Rust for the page that asked; the plan of its id sends
//! exactly that, once.
//!
//! The configuration holds a Secret's real values, since Twigo may own keys
//! it applied before, so nothing built from it leaves Rust unmasked: both
//! sides of the diff go through [`for_view_as`], a ConfigMap's `release`
//! masked on both where the object opened, the edit, the live object or
//! the answer holds a Helm release, warnings and error text are scrubbed of
//! every value it knows, what the dry-run's answer adds included, whole
//! tokens only and none shorter than four characters, a plan names no value, and the `kubectl` line of a Secret,
//! or of a ConfigMap that holds a Helm release, carries no body, so it
//! stops being runnable at `-f -`, where the configuration would go on
//! stdin.
//!
//! A merge patch cannot address a list element, so a removal inside a list
//! sends the outermost list on its path whole, as it stands after the
//! apply, under the `resourceVersion` the apply returned.
//!
//! What an apply cannot express goes by one merge patch instead, carrying
//! the changes and the removals together, field manager `twigo-edit`
//! ([`Combined`]): a list's elements moved or one put before the end, a
//! duplicated key touched, or an edit whose apply or whose patch answers
//! `422` while its combined patch is clean, as the server validates either
//! with the old field still there.
//!
//! A `resourceVersion` moves on every status write, so for a resource with a
//! `status` subresource only [`comparable`] says an object changed: a preview
//! holds to the server's version when only what a status write moves has,
//! and does itself over when one lands between its read and any of its
//! dry-runs, that of the combined patch included. A
//! run that loses to one reads the object and sends again, unless
//! [`comparable_with_owners`] tells otherwise: a co-owner that arrived since
//! would make a removal silently not happen. The merge patch after an apply
//! compares with nothing: a `409` there is another write, often the
//! Deployment controller's revision annotation, and it rebuilds from what
//! the server holds now.

use std::sync::Arc;
use std::time::Duration;

use http::Method;
use http::header::WARNING;
use http_body_util::BodyExt;
use kube::Client;
use kube::api::{DeleteParams, Patch, PatchParams, Preconditions, PropagationPolicy};
use kube::client::Body;
use kube::core::{Request, Status};
use serde_json::{Value, json};
use twigo_apply::apply::{
    self, Combined, EDIT_FIELD_MANAGER, Edit, FIELD_MANAGER, Path, Refusal, comparable,
    comparable_with_owners, merge_patch, still_has, without,
};
use twigo_apply::openapi::{Document, Node};
use twigo_cache::once::Jobs;
use twigo_ipc::{
    Affected, ApplyConflict, ApplyPreviewed, ApplyRequest, ApplyStrategy, BlockReason, Discovered,
    DraftId, ErrorCode, IpcError, OpenedEdit, PreviewId, RequestClass, Resource as Served,
};
use twigo_kinds::{Resource, is_segment};
use twigo_kube::client::{Clients, Server};
use twigo_kube::discovery::Discovery;
use twigo_kube::errors;
use twigo_kube::openapi;
use twigo_policy::friction::Risk;
use twigo_policy::{Actor, Attributes, ClusterDigest, Connection, Proposal};
use twigo_redact::{
    Field, entries, for_view_as, holds_helm_release, is_mask, scrub, scrubbed, secret_values,
};

use super::dependents::{Deleted, dependents};
use super::{
    ATTEMPTS, Found, Here, Target, decoded, find, find_text, get, kind_words, lost, sentence,
    shell_line, write,
};
use crate::bus::{self, Acts, Finished, FromPreview, OnContext, PlanCx, Planned, Previewed, RunCx};
use crate::drafts::{self, Kept};
use crate::{Core, Window};

/// What a preview prepared, sent by the plan of its id.
pub(crate) struct Prepared {
    pub context: String,
    pub object: Previewed,
    pub writes: Vec<Attributes>,
    /// That of the clients the preview read with, which its plan runs on.
    pub connection: Option<Connection>,
    target: Target,
    /// `deployment web`.
    what: String,
    kubectl: String,
    step: Step,
    /// The agent's draft the edit applies, which its keeper names.
    proposed: Option<Proposal>,
}

impl Prepared {
    /// As the audit log names the command that sends it, and its object.
    pub(crate) fn audited(&self) -> (&'static str, String) {
        let command = match self.step {
            Step::Recreate(_) => "recreate",
            Step::Apply(_) | Step::Patch(_) => "apply",
        };
        let target = self
            .writes
            .first()
            .map_or_else(|| self.what.clone(), Attributes::target);
        (command, target)
    }
}

enum Step {
    Apply(Box<ApplyStep>),
    Patch(Box<PatchStep>),
    Recreate(Box<RecreateStep>),
}

struct ApplyStep {
    /// None when an apply would neither set nor give up anything.
    config: Option<Value>,
    force: bool,
    /// What the merge patch removes, by path.
    removals: Vec<Path>,
    /// The object as read, what the merge patch is made from when no apply
    /// goes first.
    live: Value,
    /// The `resourceVersion` the merge patch holds to when no apply goes
    /// first.
    lock: Option<String>,
    /// The object as [`comparable_with_owners`] reads it, for a resource
    /// with a `status` subresource: a run that lost to a write sends again
    /// only if it reads the same.
    comparable: Option<Arc<Value>>,
    /// Every value a Secret's edit could echo, to scrub from messages.
    secrets: Vec<String>,
}

/// The one merge patch of an edit no apply can express.
struct PatchStep {
    patch: Value,
    lock: Option<String>,
    comparable: Option<Arc<Value>>,
    secrets: Vec<String>,
}

struct RecreateStep {
    uid: String,
    /// The object as edited, without what the server made.
    body: Value,
}

/// Keeps what a preview prepared for the page that asked; only the try
/// that ends the preview calls it.
pub(crate) type Keep<'a> = &'a (dyn Fn(Prepared) -> Result<PreviewId, IpcError> + Send + Sync);

/// What a dry run found: what [`ApplyPreviewed`] tells the page, with the
/// fields a refusal of fields that cannot change names, and but for the ids
/// only a preview that keeps what it prepared has.
#[derive(Debug)]
pub(crate) enum Preview {
    Unchanged {
        ignored: Vec<String>,
    },
    Ready {
        id: Option<PreviewId>,
        live: Value,
        result: Value,
        warnings: Vec<String>,
        removals: Vec<String>,
        ignored: Vec<String>,
        strategy: ApplyStrategy,
    },
    Conflicts {
        conflicts: Vec<ApplyConflict>,
    },
    Stale {
        message: String,
        keepable: bool,
    },
    Immutable {
        message: String,
        paths: Vec<String>,
        recreate: Option<PreviewId>,
    },
}

impl Preview {
    /// What the page whose preview kept what it prepared hears.
    fn heard(self) -> ApplyPreviewed {
        match self {
            Self::Unchanged { ignored } => ApplyPreviewed::Unchanged { ignored },
            Self::Ready {
                id,
                live,
                result,
                warnings,
                removals,
                ignored,
                strategy,
            } => ApplyPreviewed::Ready {
                id: id.expect("a page's preview keeps what it prepared"),
                live,
                result,
                warnings,
                removals,
                ignored,
                strategy,
            },
            Self::Conflicts { conflicts } => ApplyPreviewed::Conflicts { conflicts },
            Self::Stale { message, keepable } => ApplyPreviewed::Stale { message, keepable },
            Self::Immutable {
                message, recreate, ..
            } => ApplyPreviewed::Immutable { message, recreate },
        }
    }
}

/// An edit to preview, and what its preview works with: the resources
/// discovery answered, and what keeps what the preview prepared for a plan,
/// none where no plan will take it.
pub(crate) struct Previewing<'a> {
    pub(crate) context: String,
    pub(crate) object: Previewed,
    pub(crate) resources: &'a [Served],
    /// The object it edits, and its target; none for a manifest.
    pub(crate) opened: Option<(Target, OpenedEdit)>,
    pub(crate) edited: Value,
    pub(crate) live: Live,
    pub(crate) force: bool,
    pub(crate) dropped: Vec<String>,
    pub(crate) keep: Option<Keep<'a>>,
}

/// How a preview comes by the object as the server holds it.
pub(crate) enum Live {
    /// It reads it, as a person's edit does; a manifest makes a new object
    /// where there is none.
    Read,
    /// It reads it, and a manifest must make a new object, as an agent's
    /// create must, which would otherwise apply over what its agent never
    /// read: the read that finds the object refuses the edit with
    /// `draft.exists`. Where none is found it dry-runs the apply the
    /// person's preview of the draft sends, whose answer stands, but that a
    /// dry-run create of the same object follows each answer the server
    /// gives that apply: where the server finds the object, it refuses the
    /// edit with `draft.exists`, whatever the apply answered, and where it
    /// fails otherwise, it refuses an answer that would keep a draft.
    New,
    /// As its caller read and checked it: an agent's update. As a person's
    /// edit does, it reads it again on a `Stale` answer of a kind with a
    /// status subresource, and goes on with that read only where a status
    /// write alone moved it since.
    Given(Value),
}

/// Why [`dry_run_edit`] answered no preview.
pub(crate) enum Failed {
    /// Its read of the object failed, which a caller may word apart from a
    /// dry run the server refused.
    Read(IpcError),
    /// Its read of the cluster's OpenAPI document failed, which a caller
    /// may word apart in the same way.
    Document(IpcError),
    Other(IpcError),
}

impl From<IpcError> for Failed {
    fn from(error: IpcError) -> Self {
        Self::Other(error)
    }
}

impl From<Failed> for IpcError {
    fn from(failed: Failed) -> Self {
        match failed {
            Failed::Read(error) | Failed::Document(error) | Failed::Other(error) => error,
        }
    }
}

/// A refusal by the server, sorted by what the person can do about it.
enum Refused {
    Conflicts(Vec<ApplyConflict>),
    Stale(String),
    /// Its message, and the fields its causes name.
    Immutable(String, Vec<String>),
    Other(IpcError),
}

impl Refused {
    /// A refusal of a dry-run, its text scrubbed of `secrets`.
    fn of(error: &kube::Error, secrets: &[String]) -> Self {
        let kube::Error::Api(status) = error else {
            return Self::Other(errors::request(error));
        };
        let message = scrub(&status.message, secrets);
        match status.code {
            409 => {
                let conflicts: Vec<ApplyConflict> = field_conflicts(status)
                    .map(|cause| ApplyConflict {
                        path: cause.field.clone(),
                        manager: conflict_manager(&cause.message),
                    })
                    .collect();
                if conflicts.is_empty() {
                    Self::Stale(message)
                } else {
                    Self::Conflicts(conflicts)
                }
            }
            422 if let Some(strict) = strict_refusal(&status.message) => Self::Other(
                IpcError::new(ErrorCode::ApplyInvalidEdit, scrub(strict, secrets)),
            ),
            422 if immutable(status) => Self::Immutable(
                message,
                causes(status).map(|cause| cause.field.clone()).collect(),
            ),
            500 if invalid_body(&status.message) => {
                Self::Other(IpcError::new(ErrorCode::ApplyInvalidEdit, message))
            }
            _ => Self::Other(scrubbed(errors::request(error), secrets)),
        }
    }
}

fn causes(status: &Status) -> impl Iterator<Item = &kube::core::response::StatusCause> {
    status
        .details
        .as_ref()
        .into_iter()
        .flat_map(|details| details.causes.iter())
}

fn field_conflicts(status: &Status) -> impl Iterator<Item = &kube::core::response::StatusCause> {
    causes(status).filter(|cause| cause.reason == "FieldManagerConflict")
}

/// `conflict with "kubectl-create" using apps/v1` names its manager in quotes.
fn conflict_manager(message: &str) -> String {
    message.split('"').nth(1).unwrap_or(message).to_owned()
}

/// Whether a `422` is about a field that cannot change: the wording of
/// [`ValidateImmutableField`], a Pod's and a StatefulSet's own, and a
/// Service's `may not change once set`, in the causes alone, as the message
/// also names the object. Any other is an ordinary error.
///
/// [`ValidateImmutableField`]: https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/apimachinery/pkg/api/validation/objectmeta.go#L37
fn immutable(status: &Status) -> bool {
    causes(status).any(|cause| {
        cause.message.contains("immutable")
            || cause.message.contains("may not change")
            || cause.message.contains("updates to statefulset spec")
    })
}

/// What a strict merge patch's `422` says of the fields it did not know: the
/// rest of it quotes the whole object, which holds a Secret's values and any
/// word of it would read as a field that cannot change (kind 1.37,
/// 2026-11-08).
fn strict_refusal(message: &str) -> Option<&str> {
    message
        .rfind("strict decoding error")
        .map(|at| &message[at..])
}

/// A body the server cannot read as the kind answers `500`: a field the
/// typed conversion does not know, or a value it cannot convert, which the
/// strict dry-run was asked to name (`failed to create typed patch object`,
/// `failed to convert new object`, kind 1.37, 2026-11-08).
fn invalid_body(message: &str) -> bool {
    message.starts_with("failed to create typed patch object")
        || message.starts_with("failed to convert new object")
}

/// Adds what a dry-run's answer holds, known only after it: a warning may
/// echo a value the edit never named, as `stringData`'s in `data`.
fn add_answered(secrets: &mut Vec<String>, answer: &Value) {
    if secrets.is_empty() {
        return;
    }
    secrets.extend(secret_values(&[answer]));
    secrets.sort();
    secrets.dedup();
    secrets.sort_by_key(|value| std::cmp::Reverse(value.len()));
}

/// Refuses a value of a Secret, or the `release` of a ConfigMap that holds
/// a Helm release, that still reads as a mask but is not the one it was
/// opened with, as `<12 bytes>` would be written.
fn refuse_masks(secret: bool, base: Option<&Value>, edited: &Value) -> Result<(), IpcError> {
    let release = holds_helm_release(edited) || base.is_some_and(holds_helm_release);
    if !secret && !release {
        return Ok(());
    }
    for entry in entries(edited) {
        if release && (entry.field != Field::Data || entry.key != "release") {
            continue;
        }
        let opened = base.and_then(|base| base[entry.field.name()].get(entry.key));
        if entry.value.as_str().is_some_and(is_mask) && opened != Some(entry.value) {
            let key = entry.key;
            return Err(IpcError::new(
                ErrorCode::ApplyMaskedValue,
                format!(
                    "{key} still holds a masked value, so Twigo would write the mask: give it a value"
                ),
            ));
        }
    }
    Ok(())
}

/// Refuses an edit that names another object than its target.
fn same_object(target: &Target, live: &Value, edited: &Value) -> Result<(), IpcError> {
    let refused = |what: &str, named: &Value, target: String| {
        IpcError::new(
            ErrorCode::ApplyWrongTarget,
            format!("the edit names {what} {named}, but it is an edit of {target}"),
        )
    };
    for field in ["apiVersion", "kind"] {
        if edited[field] != live[field] {
            return Err(refused(field, &edited[field], live[field].to_string()));
        }
    }
    if edited["metadata"]["name"] != json!(target.name) {
        return Err(refused(
            "name",
            &edited["metadata"]["name"],
            target.name.clone(),
        ));
    }
    if edited["metadata"]["namespace"].as_str() != target.namespace.as_deref() {
        return Err(refused(
            "namespace",
            &edited["metadata"]["namespace"],
            target.namespace.clone().unwrap_or_default(),
        ));
    }
    Ok(())
}

/// The resource of a manifest, by its apiVersion and kind.
fn manifest_target(
    context: String,
    resources: &[Served],
    edited: &Value,
) -> Result<(Target, bool), IpcError> {
    let api_version = edited["apiVersion"].as_str().unwrap_or_default();
    let (group, version) = api_version.rsplit_once('/').unwrap_or(("", api_version));
    let kind = edited["kind"].as_str().unwrap_or_default();
    let resource = served(resources, None, edited).ok_or_else(|| {
        IpcError::new(
            ErrorCode::ApplyKindNotServed,
            format!("the cluster serves no {kind} in {api_version}"),
        )
    })?;
    let name = edited["metadata"]["name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| IpcError::new(ErrorCode::ApplyNoObject, "the manifest names no object"))?
        .to_owned();
    let namespace = edited["metadata"]["namespace"]
        .as_str()
        .filter(|namespace| !namespace.is_empty())
        .map(str::to_owned);
    if resource.namespaced && namespace.is_none() {
        return Err(IpcError::new(
            ErrorCode::ApplyNoNamespace,
            format!("the manifest names no namespace for {kind} {name}: add metadata.namespace"),
        ));
    }
    fit("name", &name)?;
    if let Some(namespace) = namespace.as_deref().filter(|_| resource.namespaced) {
        fit("namespace", namespace)?;
    }
    let target = Target::in_context(
        context,
        Resource {
            group: group.to_owned(),
            version: version.to_owned(),
            resource: resource.gvr.resource.clone(),
            namespaced: resource.namespaced,
        },
        namespace,
        name,
    )?;
    Ok((target, has_status(resource)))
}

fn fit(what: &str, name: &str) -> Result<(), IpcError> {
    if is_segment(name) {
        return Ok(());
    }
    Err(IpcError::new(
        ErrorCode::ApplyInvalidName,
        format!("the manifest's {what} {name:?} can be no name in a request's path"),
    ))
}

/// The target of an edit, and whether its resource has a status subresource, once the checks of
/// `preview` that precede its dry-run have passed, in its order: the target, `previewable`, and
/// the masks.
async fn checked_target<P>(
    context: String,
    resources: &[Served],
    opened: Option<(Target, &Value)>,
    edited: &Value,
    previewable: impl AsyncFnOnce(&Target) -> Result<P, IpcError>,
) -> Result<(Target, bool, P), IpcError> {
    let base = opened.as_ref().map(|(_, base)| *base);
    let (target, status) = match opened {
        Some((target, _)) => {
            let status = served(resources, Some(&target), edited).is_some_and(has_status);
            (target, status)
        }
        None => manifest_target(context, resources, edited)?,
    };
    let previewing = previewable(&target).await?;
    refuse_masks(target.is_secret(), base, edited)?;
    Ok((target, status, previewing))
}

/// What `resources` serve of the object `opened` names, or else of the
/// manifest's apiVersion and kind.
fn served<'a>(
    resources: &'a [Served],
    opened: Option<&Target>,
    edited: &Value,
) -> Option<&'a Served> {
    match opened {
        Some(target) => resources.iter().find(|resource| {
            resource.gvr.group == target.resource.group
                && resource.gvr.resource == target.resource.resource
        }),
        None => {
            let api_version = edited["apiVersion"].as_str().unwrap_or_default();
            let group = api_version.rsplit_once('/').map_or("", |(group, _)| group);
            let kind = edited["kind"].as_str().unwrap_or_default();
            resources
                .iter()
                .find(|resource| resource.gvr.group == group && resource.kind == kind)
        }
    }
}

fn has_status(resource: &Served) -> bool {
    resource
        .subresources
        .iter()
        .any(|subresource| subresource == "status")
}

/// The URL of the collection `target` lives in.
fn collection(target: &Target) -> &str {
    target
        .path
        .rsplit_once('/')
        .map_or(target.path.as_str(), |(collection, _)| collection)
}

fn built(error: kube::core::request::Error) -> IpcError {
    IpcError::new(ErrorCode::InternalRequest, error.to_string())
}

fn apply_request(
    target: &Target,
    config: &Value,
    force: bool,
    dry_run: bool,
) -> Result<http::Request<Vec<u8>>, IpcError> {
    let mut params = PatchParams::apply(FIELD_MANAGER).validation_strict();
    params.force = force;
    params.dry_run = dry_run;
    Request::new(collection(target))
        .patch(&target.name, &params, &Patch::Apply(config))
        .map_err(built)
}

fn merge_request(
    target: &Target,
    patch: &Value,
    dry_run: bool,
    manager: &str,
) -> Result<http::Request<Vec<u8>>, IpcError> {
    let params = PatchParams {
        dry_run,
        field_manager: Some(manager.to_owned()),
        ..PatchParams::default()
    };
    Request::new(collection(target))
        .patch(&target.name, &params, &Patch::Merge(patch))
        .map_err(built)
}

/// A create of `body` in `target`'s collection by Twigo's field manager,
/// validated strictly, as a dry run where `dry_run` says.
fn create_request(target: &Target, body: &Value, dry_run: bool) -> http::Request<Vec<u8>> {
    let dry_run = if dry_run { "dryRun=All&" } else { "" };
    let path = format!(
        "{}?{dry_run}fieldManager={FIELD_MANAGER}&fieldValidation=Strict",
        collection(target)
    );
    write(Method::POST, &path, "application/json", body)
}

/// The one merge patch of an edit, validated as strictly as an apply is:
/// the server's default would lose a typo with only a warning.
fn combined_request(
    target: &Target,
    patch: &Value,
    dry_run: bool,
) -> Result<http::Request<Vec<u8>>, IpcError> {
    let params = PatchParams {
        dry_run,
        field_manager: Some(EDIT_FIELD_MANAGER.to_owned()),
        ..PatchParams::default()
    }
    .validation_strict();
    Request::new(collection(target))
        .patch(&target.name, &params, &Patch::Merge(patch))
        .map_err(built)
}

/// An answer's object and warnings, or the server's refusal, through
/// `Client::send`, as kube-rs drops the `Warning` headers.
pub(crate) async fn send(
    client: &Client,
    request: http::Request<Vec<u8>>,
) -> Result<(Value, Vec<String>), kube::Error> {
    send_in(client, request, &Here).await
}

/// [`send`] with the answer read as a job of `jobs`.
async fn send_in(
    client: &Client,
    request: http::Request<Vec<u8>>,
    jobs: &impl Jobs,
) -> Result<(Value, Vec<String>), kube::Error> {
    let response = client.send(request.map(Body::from)).await?;
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await?.to_bytes();
    jobs.run(move || {
        if !parts.status.is_success() {
            return Err(errors::refused(parts.status, &bytes));
        }
        let warnings = parts
            .headers
            .get_all(WARNING)
            .iter()
            .filter_map(|header| warning_text(header.to_str().ok()?))
            .collect();
        let object = serde_json::from_slice(&bytes).map_err(kube::Error::SerdeError)?;
        Ok((object, warnings))
    })
    .await
}

/// The text of a `Warning` header: `299 - "text"`.
fn warning_text(header: &str) -> Option<String> {
    let text = header.splitn(3, ' ').nth(2)?;
    let quoted = text.trim().strip_prefix('"')?.strip_suffix('"')?;
    Some(quoted.replace("\\\"", "\"").replace("\\\\", "\\"))
}

/// `patch` held to `resource_version`, when there is one.
fn locked(patch: &Value, resource_version: Option<&str>) -> Value {
    let mut patch = patch.clone();
    if let Some(version) = resource_version {
        patch["metadata"]["resourceVersion"] = json!(version);
    }
    patch
}

/// The `resourceVersion` an edit holds to: the one it was opened at, or the
/// server's when only what a status write moves has changed since, for a
/// resource with a `status` subresource. "Keep mine" compares what it locked
/// to, as its `base` differs from the object by design. A Secret has no such
/// subresource, and its masked view cannot tell a changed value of the same
/// size, so it stays strict.
fn held_lock(opened: &OpenedEdit, live: Option<&Value>, status_subresource: bool) -> String {
    let locked = opened.locked.as_ref().unwrap_or(&opened.base);
    match live.and_then(|live| Some((live, resource_version(live)?))) {
        Some((live, version))
            if status_subresource
                && version != opened.lock
                && comparable(locked) == comparable(live) =>
        {
            version.to_owned()
        }
        _ => opened.lock.clone(),
    }
}

/// Sends a write held to `lock`. A `409` that is no field conflict means it
/// lost to another write: when [`comparable_with_owners`] says the object
/// reads the same, it sends again on the new version, up to [`ATTEMPTS`]
/// times; otherwise, the object gone included, that `409` stands.
async fn send_held(
    clients: &Clients,
    target: &Target,
    comparable_to: Option<&Value>,
    mut lock: Option<String>,
    request: impl Fn(Option<&str>) -> Result<http::Request<Vec<u8>>, IpcError>,
) -> Result<Result<(Value, Vec<String>), kube::Error>, IpcError> {
    let mut last = None;
    for attempt in 0..ATTEMPTS {
        match send(&clients.api, request(lock.as_deref())?).await {
            Err(kube::Error::Api(status))
                if status.code == 409 && field_conflicts(&status).next().is_none() =>
            {
                let Some(expected) = comparable_to else {
                    return Ok(Err(kube::Error::Api(status)));
                };
                let now = match find(clients, &target.path).await? {
                    Found::Object(now) => now,
                    Found::Missing(_) => return Ok(Err(kube::Error::Api(status))),
                };
                if comparable_with_owners(&now) != *expected {
                    return Ok(Err(kube::Error::Api(status)));
                }
                lock = resource_version(&now).map(str::to_owned);
                last = Some(status);
                lost(attempt).await;
            }
            sent => return Ok(sent),
        }
    }
    Ok(Err(kube::Error::Api(
        last.expect("every try that goes on loses to a write"),
    )))
}

fn resource_version(object: &Value) -> Option<&str> {
    object["metadata"]["resourceVersion"].as_str()
}

/// The two sides of the diff, each as the view shows it, without what would
/// only be noise; where `release` or either side says the object holds a
/// Helm release, both show its `release` as a size.
pub(crate) fn sides(live: Value, result: Value, release: bool) -> (Value, Value) {
    let release = release || holds_helm_release(&live) || holds_helm_release(&result);
    let side = |object: Value| {
        if object.is_null() {
            return object;
        }
        let mut object = for_view_as(object, release);
        if let Some(metadata) = object["metadata"].as_object_mut() {
            metadata.remove("resourceVersion");
            metadata.remove("generation");
        }
        object
    };
    (side(live), side(result))
}

/// The object a preview of this request is of.
pub(crate) fn previewed(context: &str, opened: Option<&OpenedEdit>, edited: &Value) -> Previewed {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    match opened {
        Some(opened) => Previewed {
            context: context.to_owned(),
            group: opened.target.gvr.group.clone(),
            kind: text(&opened.base["kind"]),
            namespace: opened.target.namespace.clone(),
            name: opened.target.name.clone(),
        },
        None => {
            let api_version = edited["apiVersion"].as_str().unwrap_or_default();
            Previewed {
                context: context.to_owned(),
                group: api_version
                    .rsplit_once('/')
                    .map_or("", |(group, _)| group)
                    .to_owned(),
                kind: text(&edited["kind"]),
                namespace: edited["metadata"]["namespace"].as_str().map(str::to_owned),
                name: text(&edited["metadata"]["name"]),
            }
        }
    }
}

/// Whether a value holds a null at any depth.
fn holds_null(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Object(map) => map.values().any(holds_null),
        Value::Array(items) => items.iter().any(holds_null),
        _ => false,
    }
}

/// The answer to an edit that sends a list whole that the server holds
/// otherwise: keeping the edit sends it whole again, so only a reload answers.
fn lists_moved(paths: &[String]) -> Preview {
    Preview::Stale {
        message: format!(
            "{} changed on the server since this edit was opened, and the edit sends it whole, so keeping yours would revert that change",
            paths.join(", ")
        ),
        keepable: false,
    }
}

/// The refusal of an edit that sends whole what holds a number too large for
/// the webview: a reload would show the same rounded number, so it offers none.
fn inexact(paths: &[String]) -> IpcError {
    IpcError::new(
        ErrorCode::ApplyIntegerTooLarge,
        format!(
            "{} holds an integer too large for this editor to carry exactly, and this edit sends it whole, so it would change: make this edit with kubectl, which can carry it",
            paths.join(", ")
        ),
    )
}

/// Builds and dry-runs an edit of the page's, and keeps what it prepared for
/// the plan ([`dry_run_edit`]).
pub(crate) async fn preview(
    core: &Core,
    window: &Window,
    request: ApplyRequest,
) -> Result<ApplyPreviewed, IpcError> {
    let ApplyRequest {
        space,
        opened,
        edited,
        force,
        drop: dropped,
        draft,
    } = request;
    let context = core.context(&space)?;
    let object = previewed(&context, opened.as_ref(), &edited);
    let started = core.bus.start_preview(window, &object);
    let opened_target = opened
        .as_ref()
        .map(|opened| Target::in_ref(context.clone(), opened.target.clone()))
        .transpose()?;
    let clients = core
        .clients(&context)
        .await
        .map_err(|error| IpcError::from(&error))?;
    let reaches = clients.cluster().digest();
    let proposed = draft
        .map(|id| {
            proposal(
                core.draft(id),
                id,
                &context,
                reaches,
                opened.as_ref(),
                &edited,
            )
        })
        .transpose()?;
    let mut follower = core.followed(&context).await.follow();
    let followed = loop {
        match follower.next().await {
            Some(Discovered::Ready { resources, .. }) => break Some(resources),
            Some(Discovered::Failed { .. }) => break None,
            Some(Discovered::Pending { .. }) => {}
            None => return Err(IpcError::panicked("following this context's resources")),
        }
    };
    // The follower fetches a while after a CRD changes, or each minute for one who may not list
    // CRDs, and answers a failed credential until it fetches again: the server is asked anew.
    let resources = match followed {
        Some(resources) if served(&resources, opened_target.as_ref(), &edited).is_some() => {
            resources
        }
        _ => Discovery::refresh(&clients.api, None)
            .await
            .map_err(|error| IpcError::from(&error))?
            .expect("discovery asked with no cached answer is answered")
            .resources(),
    };

    let keep = |mut prepared: Prepared| {
        prepared.proposed = proposed.clone();
        core.bus.keep_preview(window, started, prepared)
    };
    let preview = dry_run_edit(
        core,
        Previewing {
            context,
            object,
            resources: &resources,
            opened: opened_target.zip(opened),
            edited,
            live: Live::Read,
            force,
            dropped,
            keep: Some(&keep),
        },
        &Here,
        async |target| previewing(core, &clients, target).await,
    )
    .await?;
    Ok(preview.heard())
}

/// The origin of an edit that applies the agent's draft `id`, `kept` while
/// Twigo keeps it, refused where the draft ended, or is of another context
/// than `context` or of another object than the edit's: for an update its
/// target, for a new object the manifest's group, kind, namespace and name;
/// and as ended where it was made on another cluster than the context
/// `reaches` now, as the core ends such a draft. The person changed it where
/// the object they send is not the draft's as values.
fn proposal(
    kept: Option<Kept>,
    id: DraftId,
    context: &str,
    reaches: ClusterDigest,
    opened: Option<&OpenedEdit>,
    edited: &Value,
) -> Result<Proposal, IpcError> {
    let kept = kept.ok_or_else(drafts::gone)?;
    let same = kept.draft.context == context
        && match (&kept.opened, opened) {
            (Some(drafted), Some(opened)) => drafted.target == opened.target,
            (None, None) => named(&kept.edited) == named(edited),
            _ => false,
        };
    if !same {
        return Err(IpcError::new(
            ErrorCode::DraftWrongTarget,
            "the agent's draft this edit names is of another context or object than the edit",
        ));
    }
    if kept.cluster != reaches {
        return Err(drafts::gone());
    }
    Ok(Proposal {
        client: kept.client,
        label: kept.draft.label,
        draft: id,
        changed: *edited != kept.edited,
    })
}

/// A manifest's group, kind, namespace and name.
fn named(manifest: &Value) -> (&str, [&Value; 3]) {
    let (group, _) = twigo_kinds::group_version(manifest);
    let metadata = &manifest["metadata"];
    (
        group,
        [&manifest["kind"], &metadata["namespace"], &metadata["name"]],
    )
}

/// Builds and dry-runs `previewing`'s edit with the clients `previewable`
/// gives for its target, which refuses one it may not dry-run, and keeps
/// what it prepared with its keeper. The object is read again and the
/// whole done over when a status write alone landed between the read and the
/// dry-run, up to [`ATTEMPTS`] times. What it makes of what it reads, each
/// answer's decode, the build and both sides of the diff, runs as a job of
/// `jobs`.
pub(crate) async fn dry_run_edit(
    core: &Core,
    previewing: Previewing<'_>,
    jobs: &impl Jobs,
    previewable: impl AsyncFnOnce(&Target) -> Result<Arc<Clients>, IpcError>,
) -> Result<Preview, Failed> {
    let Previewing {
        context,
        object,
        resources,
        opened,
        edited,
        live,
        force,
        dropped,
        keep,
    } = previewing;
    let (target, status_subresource, clients) = checked_target(
        context.clone(),
        resources,
        opened
            .as_ref()
            .map(|(target, opened)| (target.clone(), &opened.base)),
        &edited,
        previewable,
    )
    .await?;
    let opened = opened.map(|(_, opened)| Arc::new(opened));
    let dropped = Arc::new(dropped);

    let secret = target.is_secret();
    let schema = if opened.is_some() || !dropped.is_empty() || holds_null(&edited) {
        let Resource { group, version, .. } = &target.resource;
        let document = openapi::load(&clients.api, &core.openapi, group, version)
            .await
            .map_err(|error| Failed::Document(IpcError::from(&error)))?;
        let schema = Arc::new(Schema {
            document,
            group: group.clone(),
            version: version.clone(),
            kind: edited["kind"].as_str().unwrap_or_default().to_owned(),
        });
        let shaped = Arc::clone(&schema);
        if !jobs.run(move || shaped.root().is_some()).await {
            return Err(IpcError::new(
                ErrorCode::OpenapiNoKind,
                format!(
                    "the cluster's OpenAPI for {group}/{version} has no kind {}",
                    schema.kind
                ),
            )
            .into());
        }
        Some(schema)
    } else {
        None
    };
    let edited = Arc::new(edited);

    let creates = matches!(live, Live::New);
    let mut live = match live {
        Live::Given(read) => Some(Arc::new(read)),
        Live::Read | Live::New => match find_text(&clients, &target.path)
            .await
            .map_err(Failed::Read)?
        {
            Found::Object(_) if creates => return Err(exists().into()),
            Found::Object(text) => Some(Arc::new(jobs.run(move || decoded(&text)).await?)),
            Found::Missing(_) if opened.is_none() => None,
            Found::Missing(gone) => return Err(Failed::Read(gone)),
        },
    };
    let mut attempt = 0;
    loop {
        let tried = {
            let (target, opened, live, edited, schema, dropped) = (
                target.clone(),
                opened.clone(),
                live.clone(),
                Arc::clone(&edited),
                schema.clone(),
                Arc::clone(&dropped),
            );
            jobs.run(move || {
                tried(
                    &target,
                    opened.as_deref(),
                    live.as_deref(),
                    &edited,
                    schema.as_deref(),
                    status_subresource,
                    &dropped,
                )
            })
            .await?
        };
        let ToSend {
            config,
            removals,
            ignored,
            combined,
            lock,
            secrets,
            release,
            comparable_to,
            holds_what_it_read,
        } = match tried {
            Tried::Send(to_send) => *to_send,
            Tried::Answered(answer) => return Ok(answer),
        };
        let answer = dry_run(
            Try {
                clients: &clients,
                jobs,
                target: &target,
                object: &object,
                edited: &edited,
                live: live.as_ref(),
                ignored,
                release,
                bodiless: secret || release,
                comparable_to,
                lock,
                creates,
                keep,
            },
            config,
            removals,
            combined,
            force,
            secrets,
        )
        .await?;
        if let (Preview::Stale { .. }, Some(read)) = (&answer, &live)
            && status_subresource
            && holds_what_it_read
            && attempt + 1 < ATTEMPTS
        {
            lost(attempt).await;
            if let Some(now) = read_again(&clients, jobs, &target, read)
                .await
                .map_err(Failed::Read)?
            {
                live = Some(Arc::new(now));
                attempt += 1;
                continue;
            }
        }
        return Ok(answer);
    }
}

/// A kind's schema in its group/version's OpenAPI document.
struct Schema {
    document: Document,
    group: String,
    version: String,
    kind: String,
}

impl Schema {
    /// A cursor at the kind's root, or none where the document has no such
    /// kind.
    fn root(&self) -> Option<Node<'_>> {
        self.document.shape(&self.group, &self.version, &self.kind)
    }
}

/// What one try of an edit makes of the object as read.
enum Tried {
    /// What it dry-runs.
    Send(Box<ToSend>),
    /// The answer of an edit that has nothing to dry-run, or cannot.
    Answered(Preview),
}

/// What one try of an edit dry-runs, and what its answer is read with.
struct ToSend {
    config: Option<Value>,
    removals: Vec<Path>,
    ignored: Vec<String>,
    combined: Combined,
    lock: Option<String>,
    /// Every value of a Secret the edit, what it sends or the live object
    /// holds, to scrub from messages.
    secrets: Vec<String>,
    release: bool,
    comparable_to: Option<Arc<Value>>,
    /// Whether the lock is the `resourceVersion` of the object as read.
    holds_what_it_read: bool,
}

/// What one try of an edit dry-runs, built from the object as read, `live`,
/// or none where it makes one.
fn tried(
    target: &Target,
    opened: Option<&OpenedEdit>,
    live: Option<&Value>,
    edited: &Value,
    schema: Option<&Schema>,
    status_subresource: bool,
    dropped: &[String],
) -> Result<Tried, IpcError> {
    if let (Some(_), Some(live)) = (opened, live) {
        same_object(target, live, edited)?;
    }
    let lock = opened.map(|opened| held_lock(opened, live, status_subresource));
    let root = schema.and_then(Schema::root);
    let (config, removals, ignored, combined) = match (opened, live) {
        (Some(opened), Some(live)) => {
            let built = match apply::build(Edit {
                live,
                base: &opened.base,
                edited,
                root: root.expect("loaded for an edit of an object"),
                status_subresource,
                lock: lock.as_deref().unwrap_or_default(),
                dropped,
            }) {
                Ok(built) => built,
                Err(Refusal::ListsMoved(paths)) => return Ok(Tried::Answered(lists_moved(&paths))),
                Err(Refusal::Inexact(paths)) => return Err(inexact(&paths)),
                Err(Refusal::Foreign(foreign)) => {
                    return Err(IpcError::new(
                        ErrorCode::ApplyOtherVersion,
                        format!(
                            "Twigo applied this object at {}, and {} of what it owns there does not exist at {}: open it at that version to change it, or nothing Twigo owns is lost",
                            foreign.version,
                            foreign.paths.join(", "),
                            target.resource.version,
                        ),
                    ));
                }
            };
            if built.unchanged() {
                return Ok(Tried::Answered(Preview::Unchanged {
                    ignored: built.ignored,
                }));
            }
            (built.config, built.removals, built.ignored, built.combined)
        }
        _ => {
            let (config, ignored) = apply::manifest(edited, status_subresource, root, dropped);
            if config.is_none() {
                return Ok(Tried::Answered(Preview::Unchanged { ignored }));
            }
            (config, Vec::new(), ignored, Combined::None)
        }
    };

    let mut objects = vec![edited];
    objects.extend(&config);
    objects.extend(live);
    let secrets = secret_values(&objects);
    let release = holds_helm_release(edited)
        || opened.is_some_and(|opened| holds_helm_release(&opened.base))
        || live.is_some_and(holds_helm_release);
    let holds_what_it_read = lock.is_some() && lock.as_deref() == live.and_then(resource_version);
    Ok(Tried::Send(Box::new(ToSend {
        config,
        removals,
        ignored,
        combined,
        lock,
        secrets,
        release,
        comparable_to: live
            .filter(|_| status_subresource)
            .map(|live| Arc::new(comparable_with_owners(live))),
        holds_what_it_read,
    })))
}

/// The clients a preview of `target` dry-runs with. The gate takes the dry
/// runs to a group-version that kube-apiserver does not serve itself, or
/// that Twigo could not read whether it does, for writes, since its server
/// may ignore `dryRun` and perform them, by the answer kept when each goes,
/// which may have lapsed or changed since the preview read it. Where the
/// mode lets the UI write, the bus makes the clients for that dry run
/// (`Bus::previewing`); where it does not, in `read-only` or a context
/// nobody marked, the preview is refused unless the answer says
/// kube-apiserver serves the group itself.
async fn previewing(
    core: &Core,
    clients: &Arc<Clients>,
    target: &Target,
) -> Result<Arc<Clients>, IpcError> {
    let probe = http::Request::patch(format!("{}?dryRun=All", target.path))
        .body(())
        .expect("an object's path makes a request");
    let attributes = clients.attributes(&probe).await;
    let write = Attributes::of(&probe);
    if write.class != RequestClass::Write {
        return Ok(Arc::clone(clients));
    }
    let Some(blocked) = core.policy.blocked(&target.context, &write, Actor::Ui) else {
        return Ok(Arc::new(core.bus.previewing(clients, &write)));
    };
    if attributes.class != RequestClass::Write {
        return Ok(Arc::clone(clients));
    }
    let Resource { group, version, .. } = &target.resource;
    let why = match clients.server(group, version).await {
        Some(Server::Aggregated) => format!(
            "{group}/{version} is served by another server than the cluster's API server, which may not honour a dry run"
        ),
        _ => format!(
            "Twigo could not read whether the cluster's API server serves {group}/{version} itself"
        ),
    };
    let context = &target.context;
    let message = match blocked.reason {
        BlockReason::Unmarked => format!(
            "{why}, so Twigo cannot preview this edit in {context} until someone says what it is"
        ),
        _ => format!(
            "{why}, so Twigo cannot preview this edit in {context}, which is {}",
            blocked.mode.name()
        ),
    };
    let mut refused = IpcError::new(ErrorCode::PolicyBlocked, message);
    refused.blocked = Some(blocked);
    Err(refused)
}

/// The object once more, decoded and compared as a job of `jobs`, when only
/// what a status write moves has changed since `read`; none when it changed,
/// or is gone, and the `Stale` answer stands.
async fn read_again(
    clients: &Clients,
    jobs: &impl Jobs,
    target: &Target,
    read: &Arc<Value>,
) -> Result<Option<Value>, IpcError> {
    let Found::Object(text) = find_text(clients, &target.path).await? else {
        return Ok(None);
    };
    let read = Arc::clone(read);
    jobs.run(move || {
        let now = decoded(&text)?;
        Ok((comparable(&now) == comparable(&read)).then_some(now))
    })
    .await
}

/// What one try of a preview works from.
struct Try<'a, J> {
    clients: &'a Clients,
    /// What runs the work of the try.
    jobs: &'a J,
    target: &'a Target,
    object: &'a Previewed,
    edited: &'a Arc<Value>,
    live: Option<&'a Arc<Value>>,
    ignored: Vec<String>,
    /// The object it opened, the edit or the live object holds a Helm
    /// release, which the diff's sides mask.
    release: bool,
    /// What it sends holds a Secret's values or a Helm release, which its
    /// kubectl line leaves out.
    bodiless: bool,
    comparable_to: Option<Arc<Value>>,
    lock: Option<String>,
    /// It makes an object that must not exist ([`Live::New`]): a dry-run
    /// create of what it sends follows each answer of its apply.
    creates: bool,
    keep: Option<Keep<'a>>,
}

impl<J: Jobs> Try<'_, J> {
    /// What a job that makes its answer takes of it.
    fn answering(&self) -> Answering {
        Answering {
            target: self.target.clone(),
            object: self.object.clone(),
            edited: Arc::clone(self.edited),
            live: self.live.cloned(),
            ignored: self.ignored.clone(),
            release: self.release,
            bodiless: self.bodiless,
            comparable_to: self.comparable_to.clone(),
            lock: self.lock.clone(),
            connection: self.clients.connection(),
            keeps: self.keep.is_some(),
        }
    }
}

/// What a job that makes the answer of a try takes of it.
struct Answering {
    target: Target,
    object: Previewed,
    edited: Arc<Value>,
    live: Option<Arc<Value>>,
    ignored: Vec<String>,
    release: bool,
    bodiless: bool,
    comparable_to: Option<Arc<Value>>,
    lock: Option<String>,
    connection: Option<Connection>,
    /// Whether the try keeps what it prepared, which is made only then.
    keeps: bool,
}

impl Answering {
    /// `deployment web`.
    fn what(&self) -> String {
        format!(
            "{} {}",
            kind_words(
                self.edited["kind"]
                    .as_str()
                    .unwrap_or(&self.target.resource.resource)
            ),
            self.target.name
        )
    }

    /// The live object as read, `null` for a new one.
    fn live(&self) -> Value {
        self.live.as_deref().cloned().unwrap_or(Value::Null)
    }
}

/// `preview`, with the id its keeper gives what it prepared where one keeps
/// it.
fn kept(
    keep: Option<Keep<'_>>,
    prepared: Option<Prepared>,
    mut preview: Preview,
) -> Result<Preview, IpcError> {
    if let (Some(keep), Some(prepared), Preview::Ready { id, .. }) = (keep, prepared, &mut preview)
    {
        *id = Some(keep(prepared)?);
    }
    Ok(preview)
}

/// Dry-runs what was built and keeps it for the plan when the server takes
/// it; a `Stale` answer is a `409` of its dry-run.
async fn dry_run(
    attempt: Try<'_, impl Jobs>,
    config: Option<Value>,
    removals: Vec<Path>,
    combined: Combined,
    force: bool,
    mut secrets: Vec<String>,
) -> Result<Preview, IpcError> {
    let Try {
        clients,
        jobs,
        target,
        live,
        ..
    } = attempt;
    if let Combined::Only(patch) = combined {
        let (patch, sent) = dry_run_patch(&attempt, patch).await;
        return match sent {
            Ok((object, told)) => {
                answer_patch(&attempt, &secrets, patch, &removals, object, told).await
            }
            Err(error) => answer_refused(error, secrets, &attempt).await,
        };
    }

    let mut warnings = Vec::new();
    let (config, answered) = match config {
        Some(config) => {
            let (target, creates) = (target.clone(), attempt.creates);
            let (config, request, create) = jobs
                .run(move || {
                    let request = apply_request(&target, &config, force, true);
                    let create = creates.then(|| create_request(&target, &config, true));
                    (config, request, create)
                })
                .await;
            let sent = send_in(&clients.api, request?, jobs).await;
            let unsure = match create {
                Some(create) if heard(&sent) => made_anew(clients, jobs, create).await?,
                _ => None,
            };
            let (object, told) = match (sent, unsure) {
                (Ok(_), Some(unsure)) => return Err(unsure),
                (Ok(answered), None) => answered,
                (Err(error), unsure) => {
                    let answer = match fell_back(&attempt, combined, &error, &secrets).await {
                        Some(answer) => answer,
                        None => answer_refused(error, secrets, &attempt).await,
                    };
                    return match (answer, unsure) {
                        (Ok(Preview::Conflicts { .. }), Some(unsure)) => Err(unsure),
                        (answer, _) => answer,
                    };
                }
            };
            warnings = told;
            add_answered(&mut secrets, &object);
            (Some(config), Some(object))
        }
        None => (None, None),
    };
    let removals: Vec<Path> = match &answered {
        Some(object) => removals
            .into_iter()
            .filter(|removal| still_has(object, removal))
            .collect(),
        None => removals,
    };
    if !removals.is_empty() {
        let request = {
            let (target, live, removals, lock) = (
                target.clone(),
                live.cloned(),
                removals.clone(),
                attempt.lock.clone(),
            );
            jobs.run(move || {
                let patch = merge_patch(live.as_deref().unwrap_or(&json!({})), &removals)
                    .expect("every removal was read in the live object");
                merge_request(
                    &target,
                    &locked(&patch, lock.as_deref()),
                    true,
                    FIELD_MANAGER,
                )
            })
            .await?
        };
        match send_in(&clients.api, request, jobs).await {
            Ok((object, told)) => {
                warnings.extend(told);
                add_answered(&mut secrets, &object);
            }
            Err(error) => {
                return match fell_back(&attempt, combined, &error, &secrets).await {
                    Some(answer) => answer,
                    None => answer_refused(error, secrets, &attempt).await,
                };
            }
        }
    }

    let answering = attempt.answering();
    let (prepared, preview) = jobs
        .run(move || {
            let empty = json!({});
            let live_or_empty = answering.live.as_deref().unwrap_or(&empty);
            let answered_or_live = answered.as_ref().unwrap_or(live_or_empty);
            let result = without(answered_or_live, &removals);
            let warnings: Vec<String> = warnings.iter().map(|text| scrub(text, &secrets)).collect();
            let shown: Vec<String> = removals.iter().map(ToString::to_string).collect();
            let target = &answering.target;
            let patch_for_line = merge_patch(answered_or_live, &removals).map(|patch| {
                locked(
                    &patch,
                    answering.lock.as_deref().filter(|_| config.is_none()),
                )
            });
            let line = apply_line(
                target,
                config.as_ref(),
                force,
                patch_for_line.as_ref(),
                &target.resource.name(),
                answering.bodiless,
            )?;
            let prepared = if answering.keeps {
                let mut writes = Vec::new();
                if config.is_some() {
                    writes.push(target.attributes(Method::PATCH, None));
                }
                if !removals.is_empty() {
                    writes.push(target.attributes(Method::PATCH, None));
                }
                Some(Prepared {
                    context: target.context.clone(),
                    object: answering.object.clone(),
                    writes,
                    connection: answering.connection,
                    kubectl: line,
                    what: answering.what(),
                    step: Step::Apply(Box::new(ApplyStep {
                        config,
                        force,
                        removals,
                        live: answering.live(),
                        lock: answering.lock.clone(),
                        comparable: answering.comparable_to.clone(),
                        secrets,
                    })),
                    target: target.clone(),
                    proposed: None,
                })
            } else {
                None
            };
            let (live, result) = sides(answering.live(), result, answering.release);
            Ok::<_, IpcError>((
                prepared,
                Preview::Ready {
                    id: None,
                    live,
                    result,
                    warnings,
                    removals: shown,
                    ignored: answering.ignored,
                    strategy: ApplyStrategy::ServerSideApply,
                },
            ))
        })
        .await?;
    kept(attempt.keep, prepared, preview)
}

/// The one merge patch in place of an apply or its patch that answered
/// `422`, as the server validates each with the old fields still there,
/// when its own dry-run is clean; a `409` of that dry-run answers as any
/// other's does, and otherwise that `422` stands.
async fn fell_back(
    attempt: &Try<'_, impl Jobs>,
    combined: Combined,
    error: &kube::Error,
    secrets: &[String],
) -> Option<Result<Preview, IpcError>> {
    let (Combined::Fallback { patch, removals }, kube::Error::Api(status)) = (combined, error)
    else {
        return None;
    };
    if status.code != 422 {
        return None;
    }
    let (patch, dry_run) = dry_run_patch(attempt, patch).await;
    let (object, told) = match dry_run {
        Ok(answered) => answered,
        Err(lost) if matches!(&lost, kube::Error::Api(status) if status.code == 409) => {
            return Some(answer_refused(lost, secrets.to_vec(), attempt).await);
        }
        Err(_) => return None,
    };
    Some(answer_patch(attempt, secrets, patch, &removals, object, told).await)
}

/// A refused dry-run as the webview hears it, its text scrubbed of
/// `secrets` as a job of the try's, preparing a recreate for a Pod or a Job
/// with a field that cannot change, when the edit can be created.
async fn answer_refused(
    error: kube::Error,
    secrets: Vec<String>,
    attempt: &Try<'_, impl Jobs>,
) -> Result<Preview, IpcError> {
    let refused = attempt
        .jobs
        .run(move || Refused::of(&error, &secrets))
        .await;
    let Try {
        clients,
        target,
        object,
        edited,
        live,
        keep,
        ..
    } = attempt;
    let live = live.map(|live| &**live);
    match refused {
        Refused::Conflicts(conflicts) => Ok(Preview::Conflicts { conflicts }),
        Refused::Stale(message) => Ok(Preview::Stale {
            message,
            keepable: true,
        }),
        Refused::Other(error) => Err(error),
        Refused::Immutable(message, paths) => {
            let job = target.is("batch", &["jobs"]);
            let pod = target.is("", &["pods"]);
            let (Some(live), Some(keep)) = (live.filter(|_| job || pod), keep) else {
                return Ok(Preview::Immutable {
                    message,
                    paths,
                    recreate: None,
                });
            };
            if let Some(owner) = pod.then(|| controller_owner(live)).flatten() {
                return Ok(Preview::Immutable {
                    message: format!(
                        "{message}. It belongs to {owner}, which would replace it: edit that instead"
                    ),
                    paths,
                    recreate: None,
                });
            }
            let prepared = recreation(target, object, edited, live, clients.connection(), job)?;
            if let Step::Recreate(step) = &prepared.step
                && let Err(refused) = can_create(clients, target, &step.body).await
            {
                return Ok(Preview::Immutable {
                    message: format!(
                        "{message}. Nor can it be created from this edit: {}",
                        refused.message
                    ),
                    paths,
                    recreate: None,
                });
            }
            Ok(Preview::Immutable {
                message,
                paths,
                recreate: Some(keep(prepared)?),
            })
        }
    }
}

/// What owns a Pod as its controller, as a sentence names it.
fn controller_owner(live: &Value) -> Option<String> {
    let owners = live["metadata"]["ownerReferences"].as_array()?;
    let owner = owners.iter().find(|owner| owner["controller"] == true)?;
    Some(format!(
        "{} {}",
        kind_words(owner["kind"].as_str().unwrap_or_default()),
        owner["name"].as_str().unwrap_or_default()
    ))
}

/// Whether a create of `body` would be accepted, by the server's dry-run: a
/// valid body answers `409` AlreadyExists with the name taken, and an
/// invalid one `422` even so (kind 1.37, 2026-11-08). A namespace at its
/// quota refuses it, the old object still counting, so it gets no recreate:
/// a workload lost is worse than the person deleting and creating by hand.
async fn can_create(clients: &Clients, target: &Target, body: &Value) -> Result<(), IpcError> {
    match send(&clients.api, create_request(target, body, true)).await {
        Ok(_) => Ok(()),
        Err(error) if already_exists(&error) => Ok(()),
        Err(error) => Err(errors::request(&error)),
    }
}

/// Refuses with `draft.exists` a new object's edit where the server answers
/// the dry run of its `create` `409` AlreadyExists, as it does where it finds
/// the object as it would store it. Else it answers that dry run's failure,
/// which leaves unknown whether the object exists, or none where the server
/// would make the object. Sent after each answer of the apply's dry run, it
/// finds any object made before it, the one that apply answered over among
/// them, and one made after it was not there for that apply.
async fn made_anew(
    clients: &Clients,
    jobs: &impl Jobs,
    create: http::Request<Vec<u8>>,
) -> Result<Option<IpcError>, IpcError> {
    match send_in(&clients.api, create, jobs).await {
        Ok(_) => Ok(None),
        Err(error) if already_exists(&error) => Err(exists()),
        Err(error) => Ok(Some(errors::request(&error))),
    }
}

/// Whether the server answered what [`send_in`] sent, a refusal and a body
/// that does not decode among its answers: the gate's refusal and a request
/// lost on the way got none.
fn heard(sent: &Result<(Value, Vec<String>), kube::Error>) -> bool {
    sent.as_ref()
        .err()
        .is_none_or(|error| matches!(error, kube::Error::Api(_) | kube::Error::SerdeError(_)))
}

/// The server's refusal of a create, dry run or not, whose object it found.
fn already_exists(error: &kube::Error) -> bool {
    matches!(error, kube::Error::Api(status) if status.code == 409 && status.reason == "AlreadyExists")
}

fn exists() -> IpcError {
    IpcError::new(
        ErrorCode::DraftExists,
        "the object this edit would make exists",
    )
}

/// The delete and the create that replace a Pod or a Job whose edit the
/// server refused.
fn recreation(
    target: &Target,
    object: &Previewed,
    edited: &Value,
    live: &Value,
    connection: Option<Connection>,
    job: bool,
) -> Result<Prepared, IpcError> {
    let uid = live["metadata"]["uid"]
        .as_str()
        .ok_or_else(|| {
            IpcError::new(
                ErrorCode::AnswerUndecodable,
                format!("{} has no uid", target.name),
            )
        })?
        .to_owned();
    let body = apply::for_create(edited, job);
    let writes = vec![
        target.attributes(Method::DELETE, None),
        Attributes::request(Method::POST, collection(target)),
    ];
    let kind_name = target.resource.name();
    let delete = target.kubectl(&["delete", &kind_name, &target.name])?;
    let printf = shell_line(&["printf", "%s", &body.to_string()])?;
    let create = target.kubectl(&["create", "--field-manager", FIELD_MANAGER, "-f", "-"])?;
    Ok(Prepared {
        context: target.context.clone(),
        object: object.clone(),
        writes,
        connection,
        target: target.clone(),
        what: format!(
            "{} {}",
            kind_words(edited["kind"].as_str().unwrap_or(&target.resource.resource)),
            target.name
        ),
        kubectl: format!("{delete} && {printf} | {create}"),
        step: Step::Recreate(Box::new(RecreateStep { uid, body })),
        proposed: None,
    })
}

/// The kubectl line of an apply and its merge patch; a bodiless one stops
/// at `-f -`, where its body would go on stdin.
fn apply_line(
    target: &Target,
    config: Option<&Value>,
    force: bool,
    patch: Option<&Value>,
    kind_name: &str,
    bodiless: bool,
) -> Result<String, IpcError> {
    let mut lines = Vec::new();
    if let Some(config) = config {
        let manager = format!("--field-manager={FIELD_MANAGER}");
        let mut words = vec!["apply", "--server-side", &manager];
        if force {
            words.push("--force-conflicts");
        }
        words.extend(["-f", "-"]);
        let line = target.kubectl(&words)?;
        lines.push(if bodiless {
            line
        } else {
            format!(
                "{} | {line}",
                shell_line(&["printf", "%s", &config.to_string()])?
            )
        });
    }
    if let Some(patch) = patch {
        lines.push(patch_line(
            target,
            patch,
            kind_name,
            FIELD_MANAGER,
            bodiless,
        )?);
    }
    Ok(lines.join(" && "))
}

/// The `kubectl patch` line of a merge patch, as it is sent; a bodiless
/// one names no body, where a value would be.
fn patch_line(
    target: &Target,
    patch: &Value,
    kind_name: &str,
    manager: &str,
    bodiless: bool,
) -> Result<String, IpcError> {
    let manager = format!("--field-manager={manager}");
    let body = patch.to_string();
    let mut words = vec!["patch", kind_name, &target.name, "--type=merge", &manager];
    if !bodiless {
        words.extend(["-p", &body]);
    }
    target.kubectl(&words)
}

/// The dry-run of the one merge patch of an edit, with the patch it was
/// given back.
async fn dry_run_patch(
    attempt: &Try<'_, impl Jobs>,
    patch: Value,
) -> (Value, Result<(Value, Vec<String>), kube::Error>) {
    let (target, lock) = (attempt.target.clone(), attempt.lock.clone());
    let (patch, request) = attempt
        .jobs
        .run(move || {
            let request = combined_request(&target, &locked(&patch, lock.as_deref()), true)
                .expect("a merge patch is a body the server reads");
            (patch, request)
        })
        .await;
    let sent = send_in(&attempt.clients.api, request, attempt.jobs).await;
    (patch, sent)
}

/// What a preview that goes by one merge patch answers.
async fn answer_patch(
    attempt: &Try<'_, impl Jobs>,
    secrets: &[String],
    patch: Value,
    removals: &[Path],
    object: Value,
    told: Vec<String>,
) -> Result<Preview, IpcError> {
    let answering = attempt.answering();
    let mut secrets = secrets.to_vec();
    let removals: Vec<String> = removals.iter().map(ToString::to_string).collect();
    let (prepared, preview) = attempt
        .jobs
        .run(move || {
            add_answered(&mut secrets, &object);
            let warnings: Vec<String> = told.iter().map(|text| scrub(text, &secrets)).collect();
            let (live, result) = sides(answering.live(), object, answering.release);
            let target = &answering.target;
            let kubectl = patch_line(
                target,
                &locked(&patch, answering.lock.as_deref()),
                &target.resource.name(),
                EDIT_FIELD_MANAGER,
                answering.bodiless,
            )?;
            let prepared = if answering.keeps {
                Some(Prepared {
                    context: target.context.clone(),
                    object: answering.object.clone(),
                    writes: vec![target.attributes(Method::PATCH, None)],
                    connection: answering.connection,
                    target: target.clone(),
                    what: answering.what(),
                    kubectl,
                    step: Step::Patch(Box::new(PatchStep {
                        patch,
                        lock: answering.lock.clone(),
                        comparable: answering.comparable_to.clone(),
                        secrets,
                    })),
                    proposed: None,
                })
            } else {
                None
            };
            Ok::<_, IpcError>((
                prepared,
                Preview::Ready {
                    id: None,
                    live,
                    result,
                    warnings,
                    removals,
                    ignored: answering.ignored,
                    strategy: ApplyStrategy::MergePatch,
                },
            ))
        })
        .await?;
    kept(attempt.keep, prepared, preview)
}

/// The plan of a preview, by its id, which takes it.
pub(crate) async fn apply(
    cx: &mut PlanCx<'_>,
    space: String,
    preview: PreviewId,
) -> Result<Planned, IpcError> {
    let (prepared, started) = cx.take_preview(preview)?;
    let (command, audit_target) = prepared.audited();
    let Prepared {
        context,
        target,
        what,
        kubectl,
        writes,
        step,
        object,
        proposed,
        ..
    } = prepared;
    let preview_of = FromPreview {
        object,
        started,
        proposed,
    };
    let place = target.place();
    Ok(match step {
        Step::Apply(step) => {
            let consequences = if step.removals.is_empty() {
                Vec::new()
            } else {
                vec![format!(
                    "Then a merge patch removes {}.",
                    step.removals
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                )]
            };
            let run = Run {
                target,
                what: what.clone(),
                step,
            };
            Planned {
                question: format!("Apply your changes to {what}{place} on {context}?"),
                confirm: "Apply".to_owned(),
                destructive: false,
                consequences,
                affected: Vec::new(),
                command_line: Some(kubectl),
                doing: format!("Applying {what}"),
                command,
                target: audit_target,
                acts: Acts::OnContext(Box::new(OnContext {
                    writes,
                    context,
                    space: Some(space),
                    risk: Risk::Reviewed,
                    previewed: Some(preview_of),
                    run: bus::Run::Sends(Box::new(move |cx| Box::pin(run.run(cx)))),
                })),
            }
        }
        Step::Patch(step) => {
            let run = PatchRun {
                target,
                what: what.clone(),
                step,
            };
            Planned {
                question: format!("Apply your changes to {what}{place} on {context}?"),
                confirm: "Apply".to_owned(),
                destructive: false,
                consequences: vec![format!(
                    "An apply cannot express this edit, so it goes as one merge patch under field manager {EDIT_FIELD_MANAGER}, as kubectl edit would."
                )],
                affected: Vec::new(),
                command_line: Some(kubectl),
                doing: format!("Applying {what}"),
                command,
                target: audit_target,
                acts: Acts::OnContext(Box::new(OnContext {
                    writes,
                    context,
                    space: Some(space),
                    risk: Risk::Reviewed,
                    previewed: Some(preview_of),
                    run: bus::Run::Sends(Box::new(move |cx| Box::pin(run.run(cx)))),
                })),
            }
        }
        Step::Recreate(step) => {
            let clients = cx.clients(&context).await?;
            let following = dependents(
                &clients,
                &[Deleted {
                    group: &target.resource.group,
                    resource: &target.resource.resource,
                    namespace: target.namespace.as_deref().unwrap_or_default(),
                    uid: &step.uid,
                }],
            )
            .await;
            let mut consequences = vec![if target.is("batch", &["jobs"]) {
                "It goes with its pods, and a new one with a new uid runs from the start, whatever this one finished.".to_owned()
            } else {
                "It goes, and a new one with a new uid takes its place.".to_owned()
            }];
            consequences.extend(following.unknown);
            let affected = if following.objects.is_empty() {
                Vec::new()
            } else {
                vec![Affected {
                    title: "With it go".to_owned(),
                    objects: following.objects,
                }]
            };
            let run = Recreate {
                target,
                what: what.clone(),
                step,
            };
            Planned {
                question: format!(
                    "Delete {what}{place} on {context} and create it from your edit?"
                ),
                confirm: format!("Delete and recreate {what}"),
                destructive: true,
                consequences,
                affected,
                command_line: Some(kubectl),
                doing: format!("Recreating {what}"),
                command,
                target: audit_target,
                acts: Acts::OnContext(Box::new(OnContext {
                    writes,
                    context,
                    space: Some(space),
                    risk: Risk::Lasting,
                    previewed: Some(preview_of),
                    run: bus::Run::Sends(Box::new(move |cx| Box::pin(run.run(cx)))),
                })),
            }
        }
    })
}

struct Run {
    target: Target,
    what: String,
    step: Box<ApplyStep>,
}

impl Run {
    async fn run(self, cx: RunCx) -> Result<Finished, IpcError> {
        let clients = cx.clients("applied nothing").await?;
        let step = &self.step;
        let what = &self.what;
        let target = &self.target;
        let (object, lock, applied) = match &step.config {
            Some(config) => {
                let sent = send_held(
                    &clients,
                    target,
                    step.comparable.as_deref(),
                    step.lock.clone(),
                    |lock| apply_request(target, &locked(config, lock), step.force, false),
                )
                .await?;
                match sent {
                    Ok((object, _)) => {
                        let version = resource_version(&object).map(str::to_owned);
                        (object, version, true)
                    }
                    Err(kube::Error::Api(status)) if status.code == 409 => {
                        return Err(IpcError::new(
                            ErrorCode::ActionObjectChanged,
                            format!(
                                "{} changed since the diff, so Twigo applied nothing: {}",
                                sentence(what),
                                scrub(&status.message, &step.secrets)
                            ),
                        ));
                    }
                    Err(error) => {
                        return Err(scrubbed(errors::request(&error), &step.secrets));
                    }
                }
            }
            None => (step.live.clone(), step.lock.clone(), false),
        };
        if step.removals.is_empty() {
            return Ok(Finished::Done(format!("Applied {what}")));
        }
        if applied {
            let patch_of = |object: &Value| merge_patch(object, &step.removals);
            let removed = removals_text(&step.removals);
            return match remove_after_apply(&clients, target, object, patch_of).await {
                Ok(()) => Ok(Finished::Done(format!(
                    "Applied {what} and removed {removed}"
                ))),
                Err(failed) => Err(failed_after_apply(what, &removed, &step.secrets, failed)),
            };
        }
        let Some(patch) = merge_patch(&object, &step.removals) else {
            return Ok(Finished::Done(format!("Applied {what}")));
        };
        let sent = send_held(&clients, target, step.comparable.as_deref(), lock, |lock| {
            merge_request(target, &locked(&patch, lock), false, FIELD_MANAGER)
        })
        .await?;
        match sent {
            Ok(_) => Ok(Finished::Done(format!(
                "Removed {} from {what}",
                removals_text(&step.removals)
            ))),
            Err(kube::Error::Api(status)) if status.code == 409 => Err(IpcError::new(
                ErrorCode::ActionObjectChanged,
                format!(
                    "{} changed since the diff, so Twigo removed nothing: {}",
                    sentence(what),
                    scrub(&status.message, &step.secrets)
                ),
            )),
            Err(error) => {
                let failed = scrubbed(errors::request(&error), &step.secrets);
                Err(IpcError::new(
                    failed.code,
                    format!(
                        "The merge patch that removes {} from {what} failed: {}",
                        removals_text(&step.removals),
                        failed.message
                    ),
                ))
            }
        }
    }
}

/// Sends the merge patch after an apply, made by `patch_of` from `object`,
/// which the apply answered. A `409` is another write that came between,
/// such as the Deployment controller's revision annotation, so it reads
/// again, rebuilds from what the server holds now, and sends on that
/// version, up to [`ATTEMPTS`] times: a removal is idempotent, and the lock
/// keeps a rebuilt list from clobbering anyone. An object replaced meanwhile,
/// by its uid, is not patched.
async fn remove_after_apply(
    clients: &Clients,
    target: &Target,
    mut object: Value,
    patch_of: impl Fn(&Value) -> Option<Value>,
) -> Result<(), IpcError> {
    let uid = object["metadata"]["uid"].clone();
    let mut last = None;
    for attempt in 0..ATTEMPTS {
        let Some(patch) = patch_of(&object) else {
            return Ok(());
        };
        let held = locked(&patch, resource_version(&object));
        let request = merge_request(target, &held, false, FIELD_MANAGER)?;
        match send(&clients.api, request).await {
            Ok(_) => return Ok(()),
            Err(kube::Error::Api(status)) if status.code == 409 => {
                last = Some(status);
                lost(attempt).await;
                object = get(clients, &target.path).await?;
                if object["metadata"]["uid"] != uid {
                    return Err(IpcError::new(
                        ErrorCode::ActionObjectChanged,
                        "the object was replaced since the apply, so Twigo patched nothing",
                    ));
                }
            }
            Err(error) => return Err(errors::request(&error)),
        }
    }
    Err(errors::request(&kube::Error::Api(
        last.expect("every try that goes on loses to a write"),
    )))
}

struct PatchRun {
    target: Target,
    what: String,
    step: Box<PatchStep>,
}

impl PatchRun {
    async fn run(self, cx: RunCx) -> Result<Finished, IpcError> {
        let clients = cx.clients("applied nothing").await?;
        let step = &self.step;
        let what = &self.what;
        let target = &self.target;
        let sent = send_held(
            &clients,
            target,
            step.comparable.as_deref(),
            step.lock.clone(),
            |lock| combined_request(target, &locked(&step.patch, lock), false),
        )
        .await?;
        match sent {
            Ok(_) => Ok(Finished::Done(format!("Applied {what}"))),
            Err(kube::Error::Api(status)) if status.code == 409 => Err(IpcError::new(
                ErrorCode::ActionObjectChanged,
                format!(
                    "{} changed since the diff, so Twigo applied nothing: {}",
                    sentence(what),
                    scrub(&status.message, &step.secrets)
                ),
            )),
            Err(error) => Err(scrubbed(errors::request(&error), &step.secrets)),
        }
    }
}

/// What the person hears when anything fails after the apply went: it did,
/// whatever failed since.
fn failed_after_apply(what: &str, removed: &str, secrets: &[String], failed: IpcError) -> IpcError {
    let failed = scrubbed(failed, secrets);
    IpcError::new(
        failed.code,
        format!(
            "Applied {what}, but the merge patch that removes {removed} failed, so those fields are still there: {}",
            failed.message
        ),
    )
}

fn removals_text(removals: &[Path]) -> String {
    removals
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

struct Recreate {
    target: Target,
    what: String,
    step: Box<RecreateStep>,
}

impl Recreate {
    async fn run(self, cx: RunCx) -> Result<Finished, IpcError> {
        let clients = cx.clients("deleted nothing").await?;
        let progress = &cx.progress;
        let (target, what, step) = (&self.target, &self.what, &self.step);
        if let Err(refused) = can_create(&clients, target, &step.body).await {
            return Err(IpcError::new(
                refused.code,
                format!(
                    "{} cannot be created from your edit, so Twigo deleted nothing: {}",
                    sentence(what),
                    refused.message
                ),
            ));
        }
        let options = DeleteParams {
            propagation_policy: Some(PropagationPolicy::Background),
            preconditions: Some(Preconditions {
                uid: Some(step.uid.clone()),
                resource_version: None,
            }),
            ..DeleteParams::default()
        };
        let request = write(
            Method::DELETE,
            &target.path,
            "application/json",
            &serde_json::to_value(&options).expect("delete options serialize"),
        );
        match clients.api.request_text(request).await {
            Ok(_) => {}
            Err(kube::Error::Api(status)) if status.code == 404 => {}
            Err(kube::Error::Api(status)) if status.code == 409 => {
                return Err(IpcError::new(
                    ErrorCode::ActionObjectChanged,
                    format!(
                        "{} was replaced since the diff, so Twigo deleted nothing",
                        sentence(what)
                    ),
                ));
            }
            Err(error) => return Err(errors::request(&error)),
        }
        progress.running(format!("Waiting for {what} to go"));
        loop {
            match find(&clients, &target.path).await {
                Ok(Found::Missing(_)) => break,
                Err(error) => {
                    return Err(IpcError::new(
                        error.code,
                        format!(
                            "Deleted {what}, but Twigo cannot tell whether it is gone, so it created nothing: {}",
                            error.message
                        ),
                    ));
                }
                Ok(Found::Object(object))
                    if object["metadata"]["uid"].as_str() != Some(step.uid.as_str()) =>
                {
                    break;
                }
                Ok(Found::Object(_)) => {}
            }
            tokio::select! {
                () = progress.stopped() => {
                    return Ok(Finished::stopped(format!(
                        "Stopped waiting for {what}, which is still being deleted, and created nothing"
                    )));
                }
                () = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
        }
        progress.running(format!("Creating {what}"));
        let request = create_request(target, &step.body, false);
        match clients.api.request_text(request).await {
            Ok(_) => Ok(Finished::Done(format!("Recreated {what}"))),
            Err(error) => {
                let failed = errors::request(&error);
                Err(IpcError::new(
                    failed.code,
                    format!(
                        "Deleted {what}, but creating it from your edit failed: {}",
                        failed.message
                    ),
                ))
            }
        }
    }
}

#[cfg(test)]
impl Prepared {
    /// Something kept for a preview of `object`, which sends nothing.
    pub(crate) fn of(object: Previewed) -> Self {
        Self {
            context: object.context.clone(),
            writes: Vec::new(),
            connection: None,
            target: Target::in_context(
                object.context.clone(),
                Resource {
                    group: object.group.clone(),
                    version: "v1".to_owned(),
                    resource: "configmaps".to_owned(),
                    namespaced: false,
                },
                None,
                object.name.clone(),
            )
            .unwrap(),
            what: "config map".to_owned(),
            kubectl: String::new(),
            step: Step::Patch(Box::new(PatchStep {
                patch: Value::Null,
                lock: None,
                comparable: None,
                secrets: Vec::new(),
            })),
            object,
            proposed: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use bytes::Bytes;
    use http_body_util::Full;
    use serde_json::json;
    use twigo_ipc::mcp::DiffAction;
    use twigo_ipc::{Draft, ErrorKind, Gvr, ResourceRef};
    use twigo_kube::client::{Budgets, Pipe};
    use twigo_redact::HIDDEN;

    use super::*;

    /// What a scripted server was asked: each request's method and its body.
    type Seen = Arc<Mutex<Vec<(Method, Value)>>>;

    fn scripted(answers: Vec<(u16, Value)>) -> (Clients, Seen) {
        let answers = Arc::new(Mutex::new(answers.into_iter()));
        let seen = Seen::default();
        let recorded = Arc::clone(&seen);
        let service = tower::service_fn(move |request: http::Request<Body>| {
            let answers = Arc::clone(&answers);
            let seen = Arc::clone(&recorded);
            async move {
                let (parts, body) = request.into_parts();
                let bytes = body.collect().await.unwrap().to_bytes();
                let sent = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                seen.lock().unwrap().push((parts.method, sent));
                let (code, answer) = answers.lock().unwrap().next().expect("a scripted answer");
                let response = http::Response::builder()
                    .status(code)
                    .header("content-type", "application/json")
                    .body(Full::new(Bytes::from(answer.to_string())))
                    .unwrap();
                Ok::<_, tower::BoxError>(response)
            }
        });
        (Clients::over(Pipe::new(service), Budgets::default()), seen)
    }

    fn lost_to_a_write() -> (u16, Value) {
        (
            409,
            json!({
                "kind": "Status",
                "apiVersion": "v1",
                "status": "Failure",
                "reason": "Conflict",
                "code": 409,
                "message": "the object has been modified",
            }),
        )
    }

    fn holding(version: &str, args: Value) -> Value {
        json!({ "metadata": { "resourceVersion": version }, "spec": { "args": args } })
    }

    fn whole_args(object: &Value) -> Option<Value> {
        Some(json!({ "spec": { "args": object["spec"]["args"] } }))
    }

    #[tokio::test]
    async fn a_write_between_the_apply_and_its_patch_is_read_and_the_patch_rebuilt_on_it() {
        let target = deployment_target();
        let answer = holding("2", json!(["a", "gone"]));
        let now = holding("3", json!(["a", "gone", "added"]));
        let (clients, seen) = scripted(vec![
            lost_to_a_write(),
            (200, now.clone()),
            (200, now.clone()),
        ]);
        remove_after_apply(&clients, &target, answer, whole_args)
            .await
            .unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(
            seen.iter()
                .map(|(method, _)| method.clone())
                .collect::<Vec<_>>(),
            [Method::PATCH, Method::GET, Method::PATCH]
        );
        assert_eq!(
            seen[2].1,
            json!({
                "metadata": { "resourceVersion": "3" },
                "spec": { "args": ["a", "gone", "added"] },
            }),
            "it goes on what the server holds now, on that version"
        );
    }

    #[tokio::test]
    async fn a_removal_nothing_is_left_of_after_the_retry_sends_nothing_more() {
        let target = deployment_target();
        let (clients, seen) = scripted(vec![lost_to_a_write(), (200, holding("3", json!([])))]);
        let once_there = |object: &Value| {
            (object["metadata"]["resourceVersion"] == "2").then(|| whole_args(object).unwrap())
        };
        remove_after_apply(&clients, &target, holding("2", json!(["a"])), once_there)
            .await
            .unwrap();
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn losing_every_try_after_the_apply_says_it_went() {
        let target = deployment_target();
        let mut answers = Vec::new();
        for version in ["3", "4", "5", "6", "7"] {
            answers.push(lost_to_a_write());
            answers.push((200, holding(version, json!([]))));
        }
        let (clients, _seen) = scripted(answers);
        tokio::time::pause();
        let failed = remove_after_apply(&clients, &target, holding("2", json!([])), whole_args)
            .await
            .unwrap_err();
        assert_eq!(failed.kind, ErrorKind::Conflict, "{failed:?}");
    }

    #[tokio::test]
    async fn a_failed_read_inside_the_patch_s_retry_still_says_the_apply_went() {
        let target = deployment_target();
        let forbidden = (
            403,
            json!({
                "kind": "Status",
                "apiVersion": "v1",
                "status": "Failure",
                "reason": "Forbidden",
                "code": 403,
                "message": "deployments.apps \"web\" is forbidden: hunter2",
            }),
        );
        let (clients, _seen) = scripted(vec![lost_to_a_write(), forbidden]);
        let failed = remove_after_apply(&clients, &target, holding("2", json!([])), whole_args)
            .await
            .unwrap_err();
        let told = failed_after_apply(
            "deployment web",
            ".spec.args",
            &["hunter2".to_owned()],
            failed,
        );
        assert!(
            told.message.starts_with(
                "Applied deployment web, but the merge patch that removes .spec.args failed, so those fields are still there: "
            ),
            "{told:?}"
        );
        assert!(!told.message.contains("hunter2"), "{told:?}");
    }

    fn deployment_target() -> Target {
        Target::in_context(
            "kind-a".to_owned(),
            twigo_kinds::DEPLOYMENTS.resource(),
            Some("n".to_owned()),
            "web".to_owned(),
        )
        .unwrap()
    }

    #[test]
    fn a_draft_made_on_another_cluster_than_its_context_reaches_answers_as_ended() {
        let made_on = ClusterDigest::of("https://127.0.0.1:6443");
        let opened = OpenedEdit {
            target: ResourceRef {
                gvr: Gvr {
                    group: "apps".to_owned(),
                    version: "v1".to_owned(),
                    resource: "deployments".to_owned(),
                },
                namespaced: true,
                namespace: Some("n".to_owned()),
                name: "web".to_owned(),
            },
            lock: "1".to_owned(),
            base: json!({}),
            locked: None,
        };
        let id = DraftId::new([1; 16]);
        let kept = Kept {
            draft: Draft {
                id,
                client: String::new(),
                label: "mine".to_owned(),
                context: "kind-a".to_owned(),
                action: DiffAction::Update,
                gvr: opened.target.gvr.clone(),
                namespace: Some("n".to_owned()),
                name: "web".to_owned(),
                at: 0,
            },
            client: "01".repeat(16).parse().unwrap(),
            session: 1,
            cluster: made_on,
            opened: Some(opened.clone()),
            edited: json!({}),
        };
        let proposed = |reaches| {
            proposal(
                Some(kept.clone()),
                id,
                "kind-a",
                reaches,
                Some(&opened),
                &json!({}),
            )
            .map(|proposed| proposed.draft)
            .map_err(|refused| refused.code)
        };

        assert_eq!(proposed(made_on), Ok(id));
        assert_eq!(
            proposed(ClusterDigest::of("https://elsewhere.invalid:6443")),
            Err(ErrorCode::DraftGone)
        );
    }

    #[test]
    fn an_edit_that_names_another_object_is_refused() {
        let target = deployment_target();
        let live = json!({
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "metadata": { "name": "web", "namespace": "n" },
        });
        assert_eq!(same_object(&target, &live, &live), Ok(()));
        for (path, value) in [
            ("apiVersion", json!("apps/v2")),
            ("kind", json!("StatefulSet")),
        ] {
            let mut edited = live.clone();
            edited[path] = value;
            assert_eq!(
                same_object(&target, &live, &edited).unwrap_err().kind,
                ErrorKind::InvalidInput,
                "{path}"
            );
        }
        for (field, value) in [("name", json!("other")), ("namespace", json!("elsewhere"))] {
            let mut edited = live.clone();
            edited["metadata"][field] = value;
            assert_eq!(
                same_object(&target, &live, &edited).unwrap_err().kind,
                ErrorKind::InvalidInput,
                "{field}"
            );
        }
    }

    #[test]
    fn an_edit_holds_to_the_live_version_only_when_a_status_write_alone_moved_it() {
        let live = json!({
            "metadata": { "name": "web", "resourceVersion": "9", "generation": 2 },
            "spec": { "replicas": 1 },
            "status": { "replicas": 1 },
        });
        let opened = |base: Value, lock: &str| OpenedEdit {
            target: ResourceRef {
                gvr: twigo_ipc::Gvr {
                    group: "apps".to_owned(),
                    version: "v1".to_owned(),
                    resource: "deployments".to_owned(),
                },
                namespaced: true,
                namespace: Some("n".to_owned()),
                name: "web".to_owned(),
            },
            base,
            lock: lock.to_owned(),
            locked: None,
        };
        let mut same = live.clone();
        same["metadata"]["resourceVersion"] = json!("3");
        same["metadata"]["generation"] = json!(1);
        same["status"]["replicas"] = json!(0);
        assert_eq!(
            held_lock(&opened(same.clone(), "3"), Some(&live), true),
            "9"
        );
        assert_eq!(
            held_lock(&opened(same.clone(), "3"), Some(&live), false),
            "3",
            "a resource with no status subresource stays strict"
        );
        let mut changed = same.clone();
        changed["spec"]["replicas"] = json!(2);
        assert_eq!(held_lock(&opened(changed, "3"), Some(&live), true), "3");
        assert_eq!(
            held_lock(&opened(same.clone(), "9"), Some(&live), true),
            "9"
        );

        let mut base = same.clone();
        base["metadata"]["labels"] = json!({ "edited": "against an older one" });
        let mut kept = opened(base, "3");
        assert_eq!(
            held_lock(&kept, Some(&live), true),
            "3",
            "Keep mine's base differs from the object by design"
        );
        kept.locked = Some(same);
        assert_eq!(held_lock(&kept, Some(&live), true), "9");
        let mut moved = live.clone();
        moved["spec"]["replicas"] = json!(7);
        assert_eq!(held_lock(&kept, Some(&moved), true), "3");
    }

    #[test]
    fn a_warning_header_gives_its_text() {
        for (header, want) in [
            (r#"299 - "unknown field""#, Some("unknown field")),
            (r#"299 - "a \"quoted\" word""#, Some(r#"a "quoted" word"#)),
            ("not a warning", None),
        ] {
            assert_eq!(warning_text(header).as_deref(), want, "{header}");
        }
    }

    #[test]
    fn a_conflict_s_message_names_its_manager() {
        for (message, manager) in [
            (
                "conflict with \"kubectl-create\" using apps/v1",
                "kubectl-create",
            ),
            ("conflict with \"helm\"", "helm"),
            (
                "conflict with \"kube-controller-manager\" with subresource \"scale\"",
                "kube-controller-manager",
            ),
        ] {
            assert_eq!(conflict_manager(message), manager, "{message}");
        }
    }

    #[test]
    fn a_secret_s_refusal_keeps_its_causes_reason_and_field_but_never_their_message() {
        let quoted = r#"{\"data\":{\"bad\":\"@@@\"},\"stringData\":{\"k\":\"line1\\nsec\\\"ret\\u003ctag\\u003e\\u0026end\"},\"type\":\"Opaque\"}"#;
        let status = |message: String, cause: String| {
            serde_json::from_value::<Status>(json!({
                "status": "Failure",
                "reason": "Invalid",
                "code": 422,
                "message": message,
                "details": { "causes": [{
                    "reason": "FieldValueInvalid",
                    "message": cause,
                    "field": "patch",
                }] },
            }))
            .unwrap()
        };
        let refused = status(
            format!(
                r#""" is invalid: patch: Invalid value: "{quoted}": illegal base64 data at input byte 0"#
            ),
            format!(r#"Invalid value: "{quoted}": illegal base64 data at input byte 0"#),
        );
        let secrets = secret_values(&[&json!({
            "kind": "Secret",
            "data": { "bad": "@@@" },
            "stringData": { "k": "line1\nsec\"ret<tag>&end" },
        })]);
        let Refused::Other(error) = Refused::of(&kube::Error::Api(Box::new(refused)), &secrets)
        else {
            panic!("a 422 that no field names is an ordinary refusal");
        };
        assert_eq!(error.code, ErrorCode::ServerInvalid);
        let server = error.server.as_ref().expect("the server's status stays");
        assert_eq!(server.reason, "Invalid");
        assert_eq!(
            server.causes,
            [twigo_ipc::ServerCause {
                reason: "FieldValueInvalid".to_owned(),
                field: "patch".to_owned(),
                message: String::new(),
            }]
        );
        let sent = serde_json::to_string(&error).unwrap();
        assert!(!sent.contains("line1") && !sent.contains("u003c"), "{sent}");
    }

    #[test]
    fn a_refusal_of_a_config_map_that_holds_a_helm_release_loses_the_release() {
        let release =
            "H4sIAAAAAAAC/6pWSkksSVSyUlAqzs9NVUjOzytJzSvRSy9KTVWyUlBKzs8tKEotLs5MKVbSqgUEAAD//w==";
        let config_map = json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": { "name": "sh.helm.release.v1.app.v1", "labels": { "owner": "helm" } },
            "data": { "release": release },
        });
        let quoted = format!(
            r#"{{\"apiVersion\":\"v1\",\"data\":{{\"release\":\"{release}\",\"x\":5}},\"kind\":\"ConfigMap\"}}"#
        );
        let refused = serde_json::from_value::<Status>(json!({
            "status": "Failure",
            "reason": "Invalid",
            "code": 422,
            "message": format!(
                r#""" is invalid: patch: Invalid value: "{quoted}": json: cannot unmarshal number into Go struct field ConfigMap.data of type string"#
            ),
        }))
        .unwrap();
        let secrets = secret_values(&[&config_map]);
        let Refused::Other(error) = Refused::of(&kube::Error::Api(Box::new(refused)), &secrets)
        else {
            panic!("an ordinary refusal");
        };
        assert!(!error.message.contains("H4sI"), "{}", error.message);
    }

    #[test]
    fn what_a_dry_run_s_answer_holds_is_scrubbed_too() {
        let mut secrets =
            secret_values(&[&json!({ "kind": "Secret", "stringData": { "a": "first" } })]);
        let answer = json!({ "kind": "Secret", "data": { "token": "dHlwZWQ=", "a": "Zmlyc3Q=" } });
        add_answered(&mut secrets, &answer);
        assert_eq!(
            scrub("dHlwZWQ= or typed or first or Zmlyc3Q=", &secrets),
            format!("{HIDDEN} or {HIDDEN} or {HIDDEN} or {HIDDEN}")
        );
        let mut other_kinds = Vec::new();
        add_answered(&mut other_kinds, &answer);
        assert!(other_kinds.is_empty(), "only a Secret has values to hide");
    }

    #[test]
    fn a_pod_s_controller_is_read_from_its_owners() {
        let owned = |controller: bool| {
            json!({ "metadata": { "ownerReferences": [
                { "kind": "ReplicaSet", "name": "web-1", "controller": controller },
            ] } })
        };
        assert_eq!(
            controller_owner(&owned(true)).as_deref(),
            Some("replica set web-1")
        );
        assert_eq!(controller_owner(&owned(false)), None);
        assert_eq!(controller_owner(&json!({ "metadata": {} })), None);
    }

    #[derive(serde::Deserialize)]
    struct Cases {
        cases: Vec<Refusal>,
    }

    #[derive(serde::Deserialize)]
    struct Refusal {
        name: String,
        opened: Option<OpenedEdit>,
        edited: Value,
        error: Option<ErrorCode>,
    }

    async fn checked(
        resources: &[Served],
        opened: Option<&OpenedEdit>,
        edited: &Value,
    ) -> Result<(), IpcError> {
        let context = "kind-a".to_owned();
        let opened = opened
            .map(|opened| {
                Target::in_ref(context.clone(), opened.target.clone())
                    .map(|target| (target, &opened.base))
            })
            .transpose()?;
        checked_target(context, resources, opened, edited, async |_| Ok(()))
            .await
            .map(drop)
    }

    #[tokio::test]
    async fn a_preview_refuses_what_the_cases_say() {
        let resources: Vec<Served> = serde_json::from_str(include_str!(
            "../../../../packages/protocol/src/testing/fixtures/resources.json"
        ))
        .unwrap();
        let cases: Cases =
            serde_json::from_str(include_str!("../../tests/cases/apply-cases.json")).unwrap();
        let mut refused = Vec::new();
        for case in &cases.cases {
            let error = checked(&resources, case.opened.as_ref(), &case.edited)
                .await
                .err();
            refused.push((case.name.as_str(), error.map(|error| error.code)));
        }
        let wanted: Vec<(&str, Option<ErrorCode>)> = cases
            .cases
            .iter()
            .map(|case| (case.name.as_str(), case.error))
            .collect();
        assert_eq!(refused, wanted);
    }

    #[test]
    fn a_mask_is_refused_where_it_would_be_written_and_kept_where_it_was() {
        let base = json!({ "data": { "a": "<12 bytes>" } });
        let same = json!({ "data": { "a": "<12 bytes>" } });
        assert_eq!(refuse_masks(true, Some(&base), &same), Ok(()));
        let renamed = json!({ "data": { "b": "<12 bytes>" } });
        assert_eq!(
            refuse_masks(true, Some(&base), &renamed).unwrap_err().kind,
            ErrorKind::InvalidInput
        );
        let changed = json!({ "data": { "a": "<13 bytes>" } });
        assert!(refuse_masks(true, Some(&base), &changed).is_err());
        let written = json!({ "stringData": { "t": "<5 bytes>" } });
        assert!(refuse_masks(true, None, &written).is_err());
        let real = json!({ "data": { "a": "aHVudGVyMg==" } });
        assert_eq!(refuse_masks(true, Some(&base), &real), Ok(()));
    }

    #[test]
    fn both_sides_hide_a_helm_release_where_the_opened_live_edited_or_answered_object_holds_one() {
        const RELEASE: &str = "H4sIAAAAAAAC/release+of+app";
        let config_map = |owner: Option<&str>, release: bool| {
            let mut object = json!({
                "apiVersion": "v1",
                "kind": "ConfigMap",
                "metadata": {
                    "name": "sh.helm.release.v1.app.v1",
                    "labels": { "name": "app" },
                    "annotations": {
                        "kubectl.kubernetes.io/last-applied-configuration":
                            format!(r#"{{"data":{{"release":"{RELEASE}"}}}}"#),
                    },
                },
                "data": { "note": "kept" },
            });
            if let Some(owner) = owner {
                object["metadata"]["labels"]["owner"] = json!(owner);
            }
            if release {
                object["data"]["release"] = json!(RELEASE);
            }
            object
        };
        for (case, live, result, opened_or_edited, hidden) in [
            (
                "an edit that drops owner: helm and the release",
                config_map(Some("helm"), true),
                config_map(None, false),
                false,
                true,
            ),
            (
                "an edit that gives the object owner: helm",
                config_map(Some("someone"), true),
                config_map(Some("helm"), true),
                false,
                true,
            ),
            (
                "an object opened or edited as a release",
                config_map(None, true),
                config_map(None, true),
                true,
                true,
            ),
            (
                "an object that holds no release",
                config_map(None, true),
                config_map(None, true),
                false,
                false,
            ),
        ] {
            let (live, result) = sides(live, result, opened_or_edited);
            for side in [&live, &result] {
                assert_eq!(side.to_string().contains(RELEASE), !hidden, "{case}");
                assert_eq!(side["data"]["note"], "kept", "{case}");
            }
            if hidden {
                assert_eq!(
                    live["data"]["release"],
                    format!("<{} bytes>", RELEASE.len()),
                    "{case}"
                );
            }
        }
    }

    #[test]
    fn the_mask_of_a_helm_release_is_refused_where_it_would_be_written_and_no_other_value_is() {
        let config_map = |labels: Value, data: Value| {
            json!({
                "apiVersion": "v1",
                "kind": "ConfigMap",
                "metadata": { "name": "sh.helm.release.v1.app.v1", "labels": labels },
                "data": data,
            })
        };
        let helm = json!({ "owner": "helm" });
        let base = config_map(
            helm.clone(),
            json!({ "release": "<9 bytes>", "note": "<3 bytes>" }),
        );
        let same = config_map(
            helm.clone(),
            json!({ "release": "<9 bytes>", "note": "<4 bytes>" }),
        );
        assert_eq!(refuse_masks(false, Some(&base), &same), Ok(()));
        let another = config_map(helm.clone(), json!({ "release": "<10 bytes>" }));
        assert_eq!(
            refuse_masks(false, Some(&base), &another).unwrap_err().kind,
            ErrorKind::InvalidInput
        );
        let unlabelled = config_map(json!({}), json!({ "release": "<10 bytes>" }));
        assert!(refuse_masks(false, Some(&base), &unlabelled).is_err());
        let new = config_map(helm, json!({ "release": "<10 bytes>" }));
        assert!(refuse_masks(false, None, &new).is_err());
        let ordinary = config_map(json!({}), json!({ "release": "<10 bytes>" }));
        assert_eq!(refuse_masks(false, Some(&ordinary), &ordinary), Ok(()));
        assert_eq!(refuse_masks(false, None, &ordinary), Ok(()));
    }

    #[test]
    fn only_the_words_of_an_immutable_field_make_an_immutable_refusal() {
        let refused = |message: &str, cause: &str| {
            let status: Status = serde_json::from_value(json!({
                "status": "Failure",
                "reason": "Invalid",
                "code": 422,
                "message": message,
                "details": { "causes": [{ "message": cause }] },
            }))
            .unwrap();
            immutable(&status)
        };
        assert!(refused(
            "Deployment \"web\" is invalid",
            "Invalid value: {...}: field is immutable"
        ));
        assert!(refused(
            "Pod \"p\" is invalid",
            "Forbidden: pod updates may not change fields other than x"
        ));
        assert!(refused(
            "Service \"s\" is invalid",
            "Invalid value: may not change once set"
        ));
        assert!(!refused(
            "Deployment \"immutable-web\" is invalid",
            "Invalid value: -1: must be greater than or equal to 0"
        ));
    }

    #[test]
    fn a_strict_refusal_says_only_what_it_did_not_know() {
        let quoted = r#"{\"immutable\":\"hunter2\",\"typo\":\"x\"}"#;
        let status = |message: String, cause: String| {
            serde_json::from_value::<Status>(json!({
                "status": "Failure",
                "reason": "Invalid",
                "code": 422,
                "message": message,
                "details": { "causes": [{ "message": cause, "field": "patch" }] },
            }))
            .unwrap()
        };
        let message = format!(
            r#" "" is invalid: patch: Invalid value: "{quoted}": strict decoding error: unknown field "typo""#
        );
        let refused = status(message.clone(), message);
        match Refused::of(
            &kube::Error::Api(Box::new(refused)),
            &["hunter2".to_owned()],
        ) {
            Refused::Other(error) => {
                assert_eq!(error.kind, ErrorKind::InvalidInput);
                assert_eq!(
                    error.message,
                    r#"strict decoding error: unknown field "typo""#
                );
            }
            _ => panic!("the word immutable in the object says nothing of a field"),
        }
    }

    #[test]
    fn the_one_merge_patch_asks_for_strict_validation_dry_run_and_real() {
        let target = deployment_target();
        for dry_run in [true, false] {
            let request = combined_request(&target, &json!({}), dry_run).unwrap();
            let query = request.uri().query().unwrap_or_default();
            assert!(query.contains("fieldValidation=Strict"), "{query}");
            assert!(query.contains("fieldManager=twigo-edit"), "{query}");
            assert_eq!(query.contains("dryRun=All"), dry_run, "{query}");
        }
    }

    fn not_found() -> (u16, Value) {
        (
            404,
            json!({
                "kind": "Status",
                "apiVersion": "v1",
                "status": "Failure",
                "reason": "NotFound",
                "code": 404,
                "message": "deployments.apps \"web\" not found",
            }),
        )
    }

    #[tokio::test]
    async fn a_run_that_lost_to_the_object_s_deletion_keeps_its_conflict() {
        let target = deployment_target();
        let (clients, seen) = scripted(vec![lost_to_a_write(), not_found()]);
        let expected = json!({});
        let sent = send_held(
            &clients,
            &target,
            Some(&expected),
            Some("2".to_owned()),
            |_| Ok(http::Request::get("/x").body(Vec::new()).unwrap()),
        )
        .await
        .unwrap();
        match sent {
            Err(kube::Error::Api(status)) => assert_eq!(status.code, 409),
            other => panic!("expected the conflict to stand, got {other:?}"),
        }
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_preview_that_lost_to_the_object_s_deletion_stays_stale() {
        let target = deployment_target();
        let (clients, _) = scripted(vec![not_found()]);
        assert_eq!(
            read_again(&clients, &Here, &target, &Arc::new(json!({})))
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn a_status_write_alone_is_read_again_and_anything_else_is_not() {
        let target = deployment_target();
        let read =
            Arc::new(json!({ "metadata": { "resourceVersion": "1" }, "spec": { "replicas": 1 } }));
        let mut moved = (*read).clone();
        moved["metadata"]["resourceVersion"] = json!("2");
        moved["status"] = json!({ "observed": 1 });
        let (clients, _) = scripted(vec![(200, moved.clone())]);
        assert_eq!(
            read_again(&clients, &Here, &target, &read).await.unwrap(),
            Some(moved)
        );
        let mut changed = (*read).clone();
        changed["spec"]["replicas"] = json!(2);
        let (clients, _) = scripted(vec![(200, changed)]);
        assert_eq!(
            read_again(&clients, &Here, &target, &read).await.unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn a_status_write_during_the_fallback_answers_as_any_preview_s_409() {
        let target = deployment_target();
        let (clients, _) = scripted(vec![lost_to_a_write()]);
        let object = Previewed {
            context: "kind-a".to_owned(),
            group: "apps".to_owned(),
            kind: "Deployment".to_owned(),
            namespace: Some("n".to_owned()),
            name: "web".to_owned(),
        };
        let edited = Arc::new(json!({}));
        let keep = |_: Prepared| -> Result<PreviewId, IpcError> {
            panic!("nothing is kept from a lost dry-run")
        };
        let attempt = Try {
            clients: &clients,
            jobs: &Here,
            target: &target,
            object: &object,
            edited: &edited,
            live: None,
            ignored: Vec::new(),
            release: false,
            bodiless: false,
            comparable_to: None,
            lock: Some("1".to_owned()),
            creates: false,
            keep: Some(&keep),
        };
        let combined = Combined::Fallback {
            patch: json!({ "spec": { "replicas": 2 } }),
            removals: Vec::new(),
        };
        let invalid = kube::Error::Api(Box::new(
            Status::failure("invalid", "Invalid").with_code(422),
        ));
        let answer = fell_back(&attempt, combined, &invalid, &[]).await;
        assert!(
            matches!(answer, Some(Ok(Preview::Stale { keepable: true, .. }))),
            "{answer:?}"
        );
    }

    #[tokio::test]
    async fn a_create_s_apply_the_server_answered_is_followed_by_its_create_and_one_lost_is_not() {
        let target = deployment_target();
        let object = Previewed {
            context: "kind-a".to_owned(),
            group: "apps".to_owned(),
            kind: "Deployment".to_owned(),
            namespace: Some("n".to_owned()),
            name: "web".to_owned(),
        };
        let edited = Arc::new(json!({}));
        let config = json!({"apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": "web", "namespace": "n"}});
        let refused =
            json!({"kind": "Status", "code": 500, "reason": "InternalError", "message": "x"});
        let (answering, asked) = scripted(vec![(500, refused), (201, config.clone())]);
        let served =
            |answer: fn(&Method) -> Result<http::Response<Full<Bytes>>, tower::BoxError>| {
                let seen = Seen::default();
                let recorded = Arc::clone(&seen);
                let service = tower::service_fn(move |request: http::Request<Body>| {
                    let method = request.method().clone();
                    recorded.lock().unwrap().push((method.clone(), Value::Null));
                    std::future::ready(answer(&method))
                });
                (Clients::over(Pipe::new(service), Budgets::default()), seen)
            };
        let (garbled, read) = served(|method| {
            let (code, body) = match *method {
                Method::PATCH => (200, "not JSON"),
                _ => (201, "{}"),
            };
            Ok(http::Response::builder()
                .status(code)
                .body(Full::new(Bytes::from_static(body.as_bytes())))
                .unwrap())
        });
        let (losing, tried) = served(|_| Err("lost".into()));

        for (clients, seen, sent, code) in [
            (
                &answering,
                &asked,
                vec![Method::PATCH, Method::POST],
                Some(ErrorCode::ServerUnavailable),
            ),
            (
                &garbled,
                &read,
                vec![Method::PATCH, Method::POST],
                Some(ErrorCode::AnswerUndecodable),
            ),
            (&losing, &tried, vec![Method::PATCH], None),
        ] {
            let attempt = Try {
                clients,
                jobs: &Here,
                target: &target,
                object: &object,
                edited: &edited,
                live: None,
                ignored: Vec::new(),
                release: false,
                bodiless: false,
                comparable_to: None,
                lock: None,
                creates: true,
                keep: None,
            };
            let refused = dry_run(
                attempt,
                Some(config.clone()),
                Vec::new(),
                Combined::None,
                false,
                Vec::new(),
            )
            .await
            .unwrap_err();
            if let Some(code) = code {
                assert_eq!(refused.code, code, "{refused:?}");
            }
            let methods: Vec<Method> = seen
                .lock()
                .unwrap()
                .iter()
                .map(|(method, _)| method.clone())
                .collect();
            assert_eq!(methods, sent);
        }
    }

    #[test]
    fn an_integer_too_large_to_carry_is_refused_by_its_paths_and_sends_to_the_tool_that_can() {
        let error = inexact(&[".spec.a".to_owned(), ".spec.b".to_owned()]);
        assert_eq!(error.kind, ErrorKind::InvalidInput);
        assert!(
            error.message.starts_with(".spec.a, .spec.b holds"),
            "{}",
            error.message
        );
        assert!(error.message.contains("kubectl"), "{}", error.message);
        assert!(
            !error.message.to_lowercase().contains("reload"),
            "{}",
            error.message
        );
    }

    #[test]
    fn a_list_sent_whole_that_moved_cannot_be_kept() {
        match lists_moved(&[".spec.template.spec.containers".to_owned()]) {
            Preview::Stale { message, keepable } => {
                assert!(!keepable);
                assert!(message.starts_with(".spec.template.spec.containers changed"));
            }
            other => panic!("expected stale, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn an_object_replaced_since_the_apply_is_not_patched() {
        let target = deployment_target();
        let mut applied = holding("2", json!(["a", "gone"]));
        applied["metadata"]["uid"] = json!("old");
        let mut replaced = holding("9", json!(["a", "gone"]));
        replaced["metadata"]["uid"] = json!("new");
        let (clients, seen) = scripted(vec![lost_to_a_write(), (200, replaced)]);
        let failed = remove_after_apply(&clients, &target, applied, whole_args)
            .await
            .unwrap_err();
        assert_eq!(failed.kind, ErrorKind::Conflict, "{failed:?}");
        assert!(failed.message.contains("replaced"), "{failed:?}");
        let methods: Vec<Method> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|(method, _)| method.clone())
            .collect();
        assert_eq!(methods, [Method::PATCH, Method::GET]);
    }
}
