//! An agent's `diff` (ARCHITECTURE 6.6): the change it proposes, dry-run by
//! the apply engine with its client's own clients, and kept as a draft for
//! the person where the server takes it. An update is a JSON Patch on the
//! object as `get` shows it, applied to the object as read, and refused where
//! it names a path that view masks, drops or cuts, so that nothing the agent
//! cannot read reaches its answer, nor the object it proposes. No text a
//! server or a webhook wrote reaches the agent: its answer holds field paths,
//! cut where they reach a path that view hides, cause types and field
//! managers, bounded, and a count of warnings.

mod paths;

use std::collections::HashSet;
use std::hash::Hash;
use std::io;
use std::sync::Arc;

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use jiff::Timestamp;
use json_patch::jsonptr::PointerBuf;
use json_patch::{
    AddOperation, CopyOperation, MoveOperation, PatchErrorKind, PatchOperation as Op,
    RemoveOperation, ReplaceOperation, TestOperation,
};
use serde_json::{Value, json};
use twigo_ipc::mcp::{
    DiffAction, DiffArgs, DiffOutcome, DiffResult, FIELD, InvalidField, NAME, NESTING, OPERATIONS,
    PatchOp, PatchOperation, VALUE,
};
use twigo_ipc::{
    ApplyConflict, Draft, DraftId, ErrorCode, Gvr, IpcError, OpenedEdit, RequestClass, ResourceRef,
};
use twigo_kinds::Scope;
use twigo_kube::client::Clients;
use twigo_redact::{for_agent, for_view, holds_helm_release, holds_tiller_release, masks};

use super::work::Masked;
use super::{Agent, Noted, Reach, cap, invalid, kinds, parsed, releases, scan, scope, secrets};
use crate::actions::{
    self, Failed, Found, Live, Preview, Previewing, Target, dry_run_edit, dry_run_probe,
    unsure_server,
};
use crate::drafts::Kept;
use paths::Hiding;

/// The most characters of a field manager an answer names, as Kubernetes
/// bounds one
/// ([validation.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apimachinery/pkg/apis/meta/v1/validation/validation.go#L211-L222)).
const MANAGER: usize = 128;

/// The most characters of a cause's type an answer names.
const CAUSE: usize = 64;

/// The most bytes of JSON an update's operations may make of the object, as
/// its read text and what each `add`, `replace` and `copy` puts in: what the
/// API server takes as a request's body, and lets a JSON patch's copies add
/// ([config.go](https://github.com/kubernetes/apiserver/blob/v0.37.2/pkg/server/config.go#L458-L474)).
const OBJECT: usize = 3 << 20;

/// The object a draft edits, as the window opens it, none for a new one,
/// and as the change leaves it.
type Made = (Option<OpenedEdit>, Value);

/// What an update reads and makes, as its client's job made it.
struct Patched {
    /// The object as read.
    read: Value,
    /// The object with the operations applied.
    patched: Value,
}

impl Agent {
    /// What a `diff` answers: its dry run's outcome, the draft it keeps
    /// noted for the call's audit line.
    pub(super) async fn diffed(
        &self,
        mut args: DiffArgs,
        noted: &mut Noted,
    ) -> Result<Value, IpcError> {
        let manifest = args.manifest.take().map(Value::Object);
        let sizes = bounded(&args, manifest.as_ref())?;
        let reach = self.reach(&args.context, noted).await?;
        let client = self
            .client
            .expect("a call that reached a context is of a connected client");
        if manifest.as_ref().is_some_and(holds_release) {
            return Err(secret());
        }
        let mut resources = kinds::served(&self.core, &reach.clients).await?;
        let (context, action) = (args.context.clone(), args.action);
        let (live, (opened, edited)) = match (action, manifest) {
            (DiffAction::Create, Some(manifest)) => (Live::New, (None, manifest)),
            (DiffAction::Create, None) => {
                return Err(invalid("a create takes `manifest`, the whole object"));
            }
            (DiffAction::Update, _) => {
                let (read, made) = self.updated(&reach, &resources, args, sizes, noted).await?;
                (Live::Given(read), made)
            }
        };
        let releases = releases::served().gvr;
        resources.retain(|resource| resource.gvr != releases);
        let (opened, edited) = (opened.map(Arc::new), Arc::new(edited));
        let target = opened
            .as_ref()
            .map(|opened| Target::in_ref(context.clone(), opened.target.clone()))
            .transpose()?;
        let clients = &reach.clients;
        let mut resolved = None;
        let what = what(&edited);
        let previewed = dry_run_edit(
            &self.core,
            Previewing {
                context: context.clone(),
                resources: &resources,
                opened: target.zip(opened.clone()),
                edited: Arc::clone(&edited),
                live,
                force: false,
                dropped: Vec::new(),
                keep: None,
            },
            self,
            async |target| {
                resolved = Some(target.clone());
                drafting(clients, target).await
            },
        )
        .await;
        let outcome = match previewed {
            Ok(preview) => answered(preview, action)?,
            Err(Failed::Other(error)) if error.code == ErrorCode::ServerInvalid => {
                Outcome::Invalid(Box::new(error))
            }
            Err(failed) => return Err(worded(failed, action, &what)),
        };
        let (kept_opened, kept_edited) = (
            opened.map(Arc::unwrap_or_clone),
            Arc::unwrap_or_clone(edited),
        );
        let draft = matches!(outcome, Outcome::Changed(_) | Outcome::Conflicts(_))
            .then(|| DraftId::new(random()));
        let header = reach.header.clone();
        let narrow_with = match action {
            DiffAction::Create => "manifest",
            DiffAction::Update => "patch",
        };
        let (answer, found, kept_edited) = self
            .work(noted, move |masked| {
                let outcome = match (outcome, draft) {
                    (Outcome::Changed(answer), Some(id)) => changed(*answer, id, masked)?,
                    (Outcome::Conflicts(conflicts), Some(id)) => DiffOutcome::Conflicts {
                        conflicts,
                        draft: id,
                    },
                    (Outcome::Invalid(error), None) => DiffOutcome::Invalid {
                        causes: refused_fields(*error, masked),
                    },
                    (Outcome::Done(outcome), None) => outcome,
                    _ => unreachable!("a draft is minted for each outcome that keeps one"),
                };
                let outcome = seen(outcome, &kept_edited);
                let found = found(&outcome);
                let result = cap::json(DiffResult { header, outcome });
                cap::whole(masked, result, &[narrow_with])
                    .map(|answer| (answer, found, kept_edited))
            })
            .await?;
        if let Some(id) = draft {
            let target = resolved.expect("a dry run goes with the clients of its target");
            let resource = target.resource;
            let kept = Kept {
                draft: Draft {
                    id,
                    label: noted.label.clone().unwrap_or_default(),
                    context: context.clone(),
                    action,
                    gvr: Gvr {
                        group: resource.group,
                        version: resource.version,
                        resource: resource.resource,
                    },
                    namespace: target.namespace,
                    name: target.name,
                    at: Timestamp::now().as_millisecond(),
                },
                client,
                cluster: clients.cluster().digest(),
                opened: kept_opened,
                edited: kept_edited,
            };
            let reaches = self
                .core
                .clients(&context)
                .await
                .ok()
                .map(|clients| clients.cluster().digest());
            if !self.core.agents.drafted(kept, reaches) {
                return Err(IpcError::new(
                    ErrorCode::DraftGone,
                    "the person withdrew this agent's grant or forgot this agent, Twigo could not read the grants, or the context came to reach another cluster or none, as when the kubeconfig no longer names it, while Twigo dry-ran the change, so Twigo keeps no draft of it",
                ));
            }
        }
        noted.diff = Some(found);
        noted.draft = draft;
        Ok(answer)
    }

    /// The object an update of `args` edits as read, which its dry run takes
    /// as the object ([`Live::Given`]), and as the window would open it and as
    /// its operations, whose values are `sizes` bytes as JSON, leave it, as
    /// the window would show it, made as the client's job; refused where it
    /// is a Secret, it or what the operations make of it holds a Helm release,
    /// or the operations name a path the agent reads masked, or not at all.
    async fn updated(
        &self,
        reach: &Reach,
        served: &[twigo_ipc::Resource],
        args: DiffArgs,
        sizes: Vec<usize>,
        noted: &mut Noted,
    ) -> Result<(Value, Made), IpcError> {
        let DiffArgs {
            kind,
            namespace,
            name,
            patch: operations,
            ..
        } = args;
        let (Some(kind), Some(name)) = (kind, name) else {
            return Err(invalid("an update takes `kind`, `name` and `patch`"));
        };
        if operations.is_empty() {
            return Err(invalid("an update takes `kind`, `name` and `patch`"));
        }
        let kinds::Served { resource, kind } = kinds::pick(served, &kind)?;
        if releases::are(&resource) {
            return Err(invalid("`diff` changes no Helm release"));
        }
        if secrets(&resource) {
            return Err(secret());
        }
        let namespace = match scope(&resource, namespace.as_deref())? {
            Scope::Namespace(namespace) => Some(namespace),
            Scope::Cluster => None,
        };
        let path = resource.object_path(namespace.as_deref(), &name)?;
        let text = match actions::find_text(&reach.clients, &path).await {
            Ok(Found::Object(text)) => text,
            Ok(Found::Missing(error)) => return Err(error),
            Err(error) if error.code == ErrorCode::ServerForbidden => {
                return Err(unreadable(&named(&kind, &name)));
            }
            Err(error) => return Err(error),
        };
        let target = ResourceRef {
            gvr: Gvr {
                group: resource.group.clone(),
                version: resource.version.clone(),
                resource: resource.resource.clone(),
            },
            namespaced: resource.namespaced,
            namespace,
            name,
        };
        self.work(noted, move |_| {
            let Patched { read, patched } = patch(&text, operations, &sizes)?;
            let opened = OpenedEdit {
                target,
                lock: read["metadata"]["resourceVersion"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                base: for_view(read.clone()),
                locked: None,
            };
            Ok((read, (Some(opened), for_view(patched))))
        })
        .await
    }
}

/// What a dry run found, before a draft is kept of it.
enum Outcome {
    Changed(Box<Changed>),
    Conflicts(Vec<ApplyConflict>),
    /// The server's refusal of fields it found invalid.
    Invalid(Box<IpcError>),
    /// An answer that keeps no draft.
    Done(DiffOutcome),
}

/// Both sides of a change the server took, as the window shows them.
struct Changed {
    action: DiffAction,
    live: Value,
    result: Value,
    ignored: Vec<String>,
    strategy: twigo_ipc::ApplyStrategy,
    warnings: usize,
}

/// What `preview` answers the agent.
fn answered(preview: Preview, action: DiffAction) -> Result<Outcome, IpcError> {
    Ok(match preview {
        Preview::Unchanged { ignored } => Outcome::Done(DiffOutcome::Unchanged { ignored }),
        Preview::Ready {
            live,
            result,
            warnings,
            ignored,
            strategy,
            ..
        } => {
            if holds_release(&live) || holds_release(&result) {
                return Err(secret());
            }
            let changed = Changed {
                action,
                live,
                result,
                ignored,
                strategy,
                warnings: warnings.len(),
            };
            Outcome::Changed(Box::new(changed))
        }
        Preview::Conflicts { conflicts } => Outcome::Conflicts(conflicts),
        Preview::Stale { .. } => {
            return Err(IpcError::new(
                ErrorCode::ActionObjectChanged,
                "the object changed on the server while Twigo dry-ran this change: call `diff` again",
            ));
        }
        Preview::Immutable { paths, .. } => Outcome::Done(DiffOutcome::Immutable { paths }),
    })
}

/// The answer of a change the server took: the operations from the live
/// object to the dry run's result, each as `get` shows it, a new object's
/// from `{}`, with the masks they hold counted in `masked`; refused where the
/// result shows what the live object's view hides.
fn changed(answer: Changed, draft: DraftId, masked: &mut usize) -> Result<DiffOutcome, IpcError> {
    let Changed {
        action,
        live,
        result,
        ignored,
        strategy,
        warnings,
    } = answer;
    let (live, hidden) = if live.is_null() {
        (json!({}), Vec::new())
    } else {
        let shown = view(live.clone());
        let hidden = hidden(&live, &shown);
        (shown, hidden)
    };
    let result = if hidden.is_empty() {
        view(result)
    } else {
        let shown = view(result.clone());
        if unmasks(&hidden, &result, &shown) {
            return Err(unmasked());
        }
        shown
    };
    let changes = json_patch::diff(&live, &result)
        .0
        .into_iter()
        .map(|operation| {
            let operation = wire(operation);
            *masked += operation.value.as_ref().map_or(0, masks);
            operation
        })
        .collect();
    Ok(DiffOutcome::Changed {
        action,
        changes,
        ignored,
        strategy,
        warnings: u32::try_from(warnings).unwrap_or(u32::MAX),
        draft,
    })
}

/// `operation` as the agent reads it, its fields moved.
fn wire(operation: Op) -> PatchOperation {
    let (op, path, from, value) = match operation {
        Op::Add(add) => (PatchOp::Add, add.path, None, Some(add.value)),
        Op::Remove(remove) => (PatchOp::Remove, remove.path, None, None),
        Op::Replace(replace) => (PatchOp::Replace, replace.path, None, Some(replace.value)),
        Op::Move(moved) => (PatchOp::Move, moved.path, Some(moved.from), None),
        Op::Copy(copy) => (PatchOp::Copy, copy.path, Some(copy.from), None),
        Op::Test(test) => (PatchOp::Test, test.path, None, Some(test.value)),
    };
    PatchOperation {
        op,
        path: path.as_str().to_owned(),
        from: from.map(|from| from.as_str().to_owned()),
        value,
    }
}

/// The fields a server's refusal of the change names, each with its
/// cause's type, made as the call's job, whose [`Masked`] only it holds.
fn refused_fields(error: IpcError, _: &Masked) -> Vec<InvalidField> {
    error
        .server
        .into_iter()
        .flat_map(|status| status.causes)
        .map(|cause| InvalidField {
            path: cause.field,
            cause: cause.reason,
        })
        .collect()
}

/// `outcome` as the agent reads it: each path its conflicts, its invalid
/// fields or its immutable ones name cut where it reaches a path the
/// agent's view of `edited` hides ([`Hiding::path`]), which holds each one
/// its view of the object as read hides, as [`patch`] refuses operations
/// that move, remove or show one; each text cut to its bound, and each
/// conflict, field or path named once.
fn seen(outcome: DiffOutcome, edited: &Value) -> DiffOutcome {
    let hiding = || Hiding::new(edited, hidden(edited, &view(edited.clone())));
    let shown = |hiding: &Hiding<'_>, path: &str| printable(&hiding.path(path), FIELD);
    match outcome {
        DiffOutcome::Conflicts { conflicts, draft } => {
            let hiding = hiding();
            let conflicts = conflicts.into_iter().map(|conflict| ApplyConflict {
                path: shown(&hiding, &conflict.path),
                manager: printable(&conflict.manager, MANAGER),
            });
            DiffOutcome::Conflicts {
                conflicts: once(conflicts),
                draft,
            }
        }
        DiffOutcome::Invalid { causes } => {
            let hiding = hiding();
            let causes = causes.into_iter().map(|cause| InvalidField {
                path: shown(&hiding, &cause.path),
                cause: printable(&cause.cause, CAUSE),
            });
            DiffOutcome::Invalid {
                causes: once(causes),
            }
        }
        DiffOutcome::Immutable { paths } => {
            let hiding = hiding();
            let paths = paths.iter().map(|path| shown(&hiding, path));
            DiffOutcome::Immutable { paths: once(paths) }
        }
        outcome => outcome,
    }
}

/// `items` in their order, each once.
fn once<T: Eq + Hash + Clone>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(item.clone()))
        .collect()
}

/// The word of the audit line for what a dry run found.
fn found(outcome: &DiffOutcome) -> &'static str {
    match outcome {
        DiffOutcome::Changed { .. } => "changed",
        DiffOutcome::Conflicts { .. } => "conflicts",
        DiffOutcome::Unchanged { .. } => "unchanged",
        DiffOutcome::Invalid { .. } => "invalid",
        DiffOutcome::Immutable { .. } => "immutable",
    }
}

/// The clients an agent's dry run of `target` goes with: its own, whose gate
/// lets it out where the grant covers it; refused in Twigo's words, with no
/// request sent, where `target` is a Secret, however a manifest spells its
/// `apiVersion`, or the gate takes the dry run for a write, as its
/// group-version is served by another server, which may not honour a dry
/// run, or Twigo could not read who serves it.
async fn drafting(clients: &Clients, target: &Target) -> Result<Arc<Clients>, IpcError> {
    if target.is_secret() {
        return Err(secret());
    }
    let attributes = clients.attributes(&dry_run_probe(target)).await;
    if attributes.class != RequestClass::Write {
        return Ok(Arc::new(clients.clone()));
    }
    let why = unsure_server(clients, &target.resource);
    let refused = clients
        .gate()
        .weigh(&attributes)
        .expect_err("an agent's gate lets no write through");
    let mut refused = IpcError::from(*refused);
    refused.message = format!("{why}, so Twigo dry-runs no change of it for an agent");
    Err(refused)
}

/// An error of the engine in Twigo's words alone, as the agent reads it,
/// which name no more of what it sent than its kind and name, cut to their
/// bounds, nor any path of the object it may not read.
fn worded(failed: Failed, action: DiffAction, what: &str) -> IpcError {
    let error = match failed {
        Failed::Read(error) if error.code == ErrorCode::ServerForbidden => {
            return unreadable(what);
        }
        Failed::Document(error) if error.code == ErrorCode::ServerForbidden => {
            return IpcError::new(
                ErrorCode::DraftForbidden,
                format!(
                    "the server forbade reading the cluster's OpenAPI document with the person's credential, so Twigo cannot dry-run a change of {what}"
                ),
            );
        }
        Failed::Read(error) | Failed::Document(error) | Failed::Other(error) => error,
    };
    let message = match error.code {
        ErrorCode::ServerForbidden => {
            let verb = match action {
                DiffAction::Create => "create",
                DiffAction::Update => "patch",
            };
            return IpcError::new(
                ErrorCode::DraftForbidden,
                format!(
                    "the server forbade the dry run that would {verb} {what} there with the person's credential, as RBAC, an admission policy or a quota may, so Twigo cannot dry-run it"
                ),
            );
        }
        ErrorCode::DraftExists => format!(
            "{what} exists: propose an `update` of it, a JSON Patch on it as `get` shows it"
        ),
        ErrorCode::ApplyInvalidEdit => format!(
            "the server cannot read the change as {what}: it names a field the kind does not have, a value of another type, or one key of a list twice"
        ),
        ErrorCode::ApplyKindNotServed => {
            format!("the cluster serves no {what} at the manifest's apiVersion")
        }
        ErrorCode::ApplyNoNamespace => {
            format!("the manifest names no namespace for {what}: add metadata.namespace")
        }
        ErrorCode::ApplyInvalidName => {
            format!("the manifest's name or namespace of {what} can be no name in a request's path")
        }
        ErrorCode::ApplyWrongTarget => format!(
            "the change moves {what} to another apiVersion, kind, name or namespace: an update changes one object, and a create makes another"
        ),
        ErrorCode::ApplyMaskedValue => format!(
            "the change writes a value of {what} that reads as Twigo's mask of one, `<N bytes>`: give it a value"
        ),
        ErrorCode::ApplyIntegerTooLarge => format!(
            "{what} holds an integer too large for Twigo to carry exactly, so Twigo dry-runs no change of it"
        ),
        ErrorCode::ApplyOtherVersion => format!(
            "Twigo applied {what} at another version of its kind, so Twigo dry-runs no change of it for an agent"
        ),
        ErrorCode::OpenapiNoKind => {
            format!("the cluster's OpenAPI has no schema of {what} at the manifest's apiVersion")
        }
        _ => return error,
    };
    IpcError::new(error.code, message)
}

/// The server's `403` to the read of the object a draft changes, `what`.
fn unreadable(what: &str) -> IpcError {
    IpcError::new(
        ErrorCode::DraftForbidden,
        format!(
            "the server forbade reading {what} with the person's credential, so Twigo cannot dry-run a change of it"
        ),
    )
}

/// The object `edited` names, as an error says it.
fn what(edited: &Value) -> String {
    named(
        edited["kind"].as_str().unwrap_or_default(),
        edited["metadata"]["name"].as_str().unwrap_or_default(),
    )
}

/// The object of `kind` named `name`, as an error says it.
fn named(kind: &str, name: &str) -> String {
    format!("{} {}", printable(kind, NAME), printable(name, NAME))
}

/// Whether `object` is a ConfigMap that Helm 3 or Helm 2's Tiller keeps a
/// release in.
fn holds_release(object: &Value) -> bool {
    holds_helm_release(object) || holds_tiller_release(object)
}

fn secret() -> IpcError {
    IpcError::new(
        ErrorCode::DraftSecret,
        "Twigo keeps no draft of a Secret, or of a ConfigMap that holds a Helm release, whose values an agent never reads",
    )
}

/// `text` within `most` characters, of printable ASCII alone.
fn printable(text: &str, most: usize) -> String {
    text.chars()
        .filter(|character| matches!(character, ' '..='~'))
        .take(most)
        .collect()
}

fn random() -> [u8; 16] {
    let mut bits = [0; 16];
    SystemRandom::new()
        .fill(&mut bits)
        .expect("the OS's random source");
    bits
}

/// Refuses arguments past their bounds, `manifest` the create's, before
/// anything is parsed or sent; the size of each operation's value as JSON,
/// 0 for one with no value.
fn bounded(args: &DiffArgs, manifest: Option<&Value>) -> Result<Vec<usize>, IpcError> {
    let update = args.kind.is_some() || args.name.is_some() || args.namespace.is_some();
    match args.action {
        DiffAction::Create if update || !args.patch.is_empty() => {
            return Err(invalid("a create takes `manifest` alone"));
        }
        DiffAction::Update if manifest.is_some() => {
            return Err(invalid(
                "an update takes `kind`, `name` and `patch`, no `manifest`",
            ));
        }
        _ => {}
    }
    if args.patch.len() > OPERATIONS {
        return Err(invalid(format!("give at most {OPERATIONS} operations")));
    }
    if let Some(manifest) = manifest {
        fits("the manifest", manifest)?;
    }
    let mut sizes = Vec::with_capacity(args.patch.len());
    for (index, operation) in args.patch.iter().enumerate() {
        let long = [Some(&operation.path), operation.from.as_ref()]
            .into_iter()
            .flatten()
            .any(|pointer| pointer.chars().nth(FIELD).is_some());
        if long {
            return Err(invalid(format!(
                "operation {index} names a path of more than {FIELD} characters"
            )));
        }
        sizes.push(match &operation.value {
            Some(value) => fits(&format!("operation {index}'s value"), value)?,
            None => 0,
        });
    }
    Ok(sizes)
}

/// `value`'s size as JSON, refused past [`VALUE`] bytes or [`NESTING`] deep.
fn fits(what: &str, value: &Value) -> Result<usize, IpcError> {
    let size = sized(what, value)?;
    if deeper(value, NESTING) {
        return Err(invalid(format!(
            "{what} nests arrays and objects more than {NESTING} deep"
        )));
    }
    Ok(size)
}

/// `value`'s size as JSON, refused past [`VALUE`] bytes as soon as it
/// passes them.
fn sized(what: &str, value: &Value) -> Result<usize, IpcError> {
    let mut bytes = Bytes(0);
    match serde_json::to_writer(&mut bytes, value) {
        Ok(()) => Ok(bytes.0),
        Err(_) => Err(invalid(format!(
            "{what} is more than {} KiB as JSON",
            VALUE >> 10
        ))),
    }
}

/// Whether `value` nests arrays and objects more than `most` deep.
fn deeper(value: &Value, most: usize) -> bool {
    let inner: Box<dyn Iterator<Item = &Value>> = match value {
        Value::Array(items) => Box::new(items.iter()),
        Value::Object(fields) => Box::new(fields.values()),
        _ => return false,
    };
    most == 0 || inner.into_iter().any(|value| deeper(value, most - 1))
}

/// Counts the bytes written to it, and fails past [`VALUE`].
struct Bytes(usize);

impl io::Write for Bytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        if self.0 > VALUE {
            return Err(io::Error::other("past the bound"));
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The object `text` as read, and as `operations` leave it, applied to it as
/// read one at a time; refused where either holds a Helm release, where one
/// copies more than [`VALUE`] bytes as JSON, where they would make it more
/// than [`OBJECT`] bytes as JSON, before they do, where one names a path at
/// which the agent's view of it, as `get` answers it, differs from it, under
/// one or over one, a `test` and the `from` of a `move` or a `copy` too, or
/// inserts into or removes from a list that holds such a path, so that each
/// stays at its index and the paths read name what the operations reach, or
/// where they leave a value at such a path that the view of the object they
/// make shows, as a change of an embedded Secret's kind would. `sizes` are
/// those of the operations' values as JSON.
fn patch(
    text: &str,
    operations: Vec<PatchOperation>,
    sizes: &[usize],
) -> Result<Patched, IpcError> {
    let read = parsed(text)?;
    if holds_release(&read) {
        return Err(secret());
    }
    let hidden = hidden(&read, &view(read.clone()));
    let mut patch = Vec::with_capacity(operations.len());
    for (index, operation) in operations.into_iter().enumerate() {
        let parsed = parsed_operation(index, operation)?;
        let pointers = [
            Some((
                parsed.path(),
                !matches!(parsed, Op::Replace(_) | Op::Test(_)),
            )),
            from(&parsed).map(|from| (from, matches!(parsed, Op::Move(_)))),
        ];
        for (pointer, shifts) in pointers.into_iter().flatten() {
            let tokens: Vec<String> = pointer
                .tokens()
                .map(|token| token.decoded().into_owned())
                .collect();
            let near = |path: &Vec<String>| path.starts_with(&tokens) || tokens.starts_with(path);
            let shifted = shifts && shifts_hidden(&read, &tokens, &hidden);
            if shifted || hidden.iter().any(near) {
                return Err(IpcError::new(
                    ErrorCode::DraftMasked,
                    format!(
                        "operation {index} names a path where the object holds what this agent reads masked or not at all, a path under or over one, or an index of a list that holds one"
                    ),
                ));
            }
        }
        patch.push(parsed);
    }
    let mut patched = read.clone();
    let mut size = text.len();
    for (index, operation) in patch.iter().enumerate() {
        size += match operation {
            Op::Add(_) | Op::Replace(_) => sizes[index],
            Op::Copy(copy) => match copy.from.resolve(&patched) {
                Ok(source) => sized(&format!("what operation {index} copies"), source)?,
                Err(_) => 0,
            },
            Op::Remove(_) | Op::Move(_) | Op::Test(_) => 0,
        };
        if size > OBJECT {
            return Err(invalid(format!(
                "the operations up to operation {index} make an object of more than {} MiB as JSON, more than the API server takes",
                OBJECT >> 20
            )));
        }
        json_patch::patch(&mut patched, std::slice::from_ref(operation)).map_err(|error| {
            match error.kind {
                PatchErrorKind::TestFailed => IpcError::new(
                    ErrorCode::DraftTestFailed,
                    format!("operation {index} tests a value the object does not hold: read it again with `get`"),
                ),
                kind => IpcError::new(
                    ErrorCode::DraftInvalidPatch,
                    format!("operation {index} does not apply to the object as `get` shows it: {kind}"),
                ),
            }
        })?;
    }
    if holds_release(&patched) {
        return Err(secret());
    }
    if !hidden.is_empty() && unmasks(&hidden, &patched, &view(patched.clone())) {
        return Err(unmasked());
    }
    Ok(Patched { read, patched })
}

fn unmasked() -> IpcError {
    IpcError::new(
        ErrorCode::DraftMasked,
        "the change would show what this agent reads masked or not at all, in the object it makes",
    )
}

/// The paths, as their tokens, at which `view`, the agent's view of
/// `object` as `get` answers it ([`view`]), differs from it.
fn hidden(object: &Value, view: &Value) -> Vec<Vec<String>> {
    let mut hidden = Vec::new();
    differing(object, view, &mut Vec::new(), &mut hidden);
    hidden
}

/// `object` as `get` answers it: as an agent reads it, its credentials
/// masked.
fn view(object: Value) -> Value {
    let mut view = for_agent(object);
    scan::mask(&mut view);
    view
}

/// Whether `object` holds a value at one of the paths `hidden` that its
/// view, `view`, shows, as no path the view hides is that path or over it.
fn unmasks(hidden: &[Vec<String>], object: &Value, view: &Value) -> bool {
    let still = self::hidden(object, view);
    hidden
        .iter()
        .any(|path| at(object, path).is_some() && !still.iter().any(|kept| path.starts_with(kept)))
}

/// Whether `path` names an index of a list in `read` that holds one of the
/// paths `hidden`, past which an insert or a removal there would move it;
/// an append (`-`) moves nothing.
fn shifts_hidden(read: &Value, path: &[String], hidden: &[Vec<String>]) -> bool {
    let Some((index, list)) = path.split_last() else {
        return false;
    };
    index != "-"
        && matches!(at(read, list), Some(Value::Array(_)))
        && hidden
            .iter()
            .any(|path| path.len() > list.len() && path.starts_with(list))
}

/// The value at `path` in `value`.
fn at<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(value, |value, token| match value {
        Value::Object(fields) => fields.get(token),
        Value::Array(items) => items.get(token.parse::<usize>().ok()?),
        _ => None,
    })
}

/// `operation` as json-patch reads it, its value moved, or why it is no
/// operation of RFC 6902.
fn parsed_operation(index: usize, operation: PatchOperation) -> Result<Op, IpcError> {
    let PatchOperation {
        op,
        path,
        from,
        value,
    } = operation;
    let needs = |what: &str| invalid(format!("operation {index} needs {what}"));
    let pointer = |text: String| {
        PointerBuf::parse(text).map_err(|_| {
            invalid(format!(
                "operation {index} names a path that is no JSON Pointer (RFC 6901)"
            ))
        })
    };
    let given = || value.ok_or_else(|| needs("`value`"));
    let source = || from.ok_or_else(|| needs("`from`")).and_then(pointer);
    Ok(match op {
        PatchOp::Add => Op::Add(AddOperation {
            value: given()?,
            path: pointer(path)?,
        }),
        PatchOp::Replace => Op::Replace(ReplaceOperation {
            value: given()?,
            path: pointer(path)?,
        }),
        PatchOp::Test => Op::Test(TestOperation {
            value: given()?,
            path: pointer(path)?,
        }),
        PatchOp::Move => Op::Move(MoveOperation {
            from: source()?,
            path: pointer(path)?,
        }),
        PatchOp::Copy => Op::Copy(CopyOperation {
            from: source()?,
            path: pointer(path)?,
        }),
        PatchOp::Remove => Op::Remove(RemoveOperation {
            path: pointer(path)?,
        }),
    })
}

fn from(operation: &Op) -> Option<&json_patch::jsonptr::Pointer> {
    match operation {
        Op::Move(operation) => Some(&operation.from),
        Op::Copy(operation) => Some(&operation.from),
        _ => None,
    }
}

/// Adds to `hidden` each path, as its tokens, where `view` differs from
/// `object`: a field one has and the other lacks, a value that differs, or
/// a list whose length differs, whose indices then mean other items.
fn differing(object: &Value, view: &Value, at: &mut Vec<String>, hidden: &mut Vec<Vec<String>>) {
    match (object, view) {
        (Value::Object(object), Value::Object(view)) => {
            for key in object
                .keys()
                .chain(view.keys().filter(|key| !object.contains_key(*key)))
            {
                at.push(key.clone());
                match (object.get(key), view.get(key)) {
                    (Some(object), Some(view)) => differing(object, view, at, hidden),
                    _ => hidden.push(at.clone()),
                }
                at.pop();
            }
        }
        (Value::Array(object), Value::Array(view)) if object.len() == view.len() => {
            for (index, (object, view)) in object.iter().zip(view).enumerate() {
                at.push(index.to_string());
                differing(object, view, at, hidden);
                at.pop();
            }
        }
        _ if object == view => {}
        _ => hidden.push(at.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_nested_past_the_bound_is_refused() {
        let mut value = json!(1);
        for _ in 0..NESTING {
            value = json!([value]);
        }
        assert!(!deeper(&value, NESTING));
        assert!(deeper(&json!([value]), NESTING));
    }

    #[test]
    fn a_text_is_cut_to_printable_ascii() {
        assert_eq!(printable("a\u{1b}[31mb\nc é", 4), "a[31");
        assert_eq!(printable("f:spec\u{0}", FIELD), "f:spec");
    }

    #[test]
    fn a_dry_run_that_holds_a_helm_release_on_either_side_is_refused() {
        let plain = json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {"name": "web.v1"},
            "data": {"release": "H4sIAAAA"},
        });
        let labelled = |labels: Value| {
            let mut labelled = plain.clone();
            labelled["metadata"]["labels"] = labels;
            labelled
        };
        let answer = |live: &Value, result: &Value| {
            answered(
                Preview::Ready {
                    id: None,
                    live: live.clone(),
                    result: result.clone(),
                    warnings: Vec::new(),
                    removals: Vec::new(),
                    ignored: Vec::new(),
                    strategy: twigo_ipc::ApplyStrategy::ServerSideApply,
                },
                DiffAction::Update,
            )
            .err()
            .map(|refused| refused.code)
        };

        for release in [
            labelled(json!({"owner": "helm"})),
            labelled(json!({"OWNER": "TILLER"})),
        ] {
            assert_eq!(answer(&plain, &release), Some(ErrorCode::DraftSecret));
            assert_eq!(answer(&release, &plain), Some(ErrorCode::DraftSecret));
        }
        assert_eq!(answer(&plain, &labelled(json!({"tier": "db"}))), None);
    }

    #[test]
    fn a_result_that_shows_what_the_live_object_hides_is_refused() {
        let live = json!({
            "apiVersion": "kwok.x-k8s.io/v1alpha1",
            "kind": "Stage",
            "metadata": {"name": "db"},
            "spec": {"objects": [{"apiVersion": "v1", "kind": "Secret", "data": {"password": "c2VjcmV0"}}]},
        });
        let mut result = live.clone();
        result["spec"]["objects"][0]["kind"] = json!("ConfigMap");
        let answer = |result: Value| {
            changed(
                Changed {
                    action: DiffAction::Update,
                    live: live.clone(),
                    result,
                    ignored: Vec::new(),
                    strategy: twigo_ipc::ApplyStrategy::ServerSideApply,
                    warnings: 0,
                },
                DraftId::new([1; 16]),
                &mut 0,
            )
        };

        assert_eq!(answer(result).unwrap_err().code, ErrorCode::DraftMasked);
        let mut labelled = live.clone();
        labelled["metadata"]["labels"]["tier"] = json!("db");
        assert!(answer(labelled).is_ok());
    }

    #[test]
    fn an_operation_reads_as_json_patch_reads_it_and_is_refused_without_what_its_op_needs() {
        let operation = |op, path: &str, from: Option<&str>, value: Option<Value>| PatchOperation {
            op,
            path: path.to_owned(),
            from: from.map(str::to_owned),
            value,
        };
        for (operation, reads) in [
            (
                operation(PatchOp::Add, "/a/0", None, Some(json!({"b": 1}))),
                true,
            ),
            (
                operation(PatchOp::Replace, "/a~1b", None, Some(json!("c"))),
                true,
            ),
            (operation(PatchOp::Test, "", None, Some(Value::Null)), true),
            (operation(PatchOp::Move, "/a", Some("/b"), None), true),
            (operation(PatchOp::Copy, "/a", Some("/b/-"), None), true),
            (operation(PatchOp::Remove, "/a", None, Some(json!(1))), true),
            (operation(PatchOp::Add, "/a", None, None), false),
            (operation(PatchOp::Move, "/a", None, None), false),
            (
                operation(PatchOp::Replace, "a", None, Some(json!(1))),
                false,
            ),
            (operation(PatchOp::Copy, "/a", Some("b"), None), false),
            (operation(PatchOp::Remove, "/a~2", None, None), false),
        ] {
            let sent = serde_json::to_value(&operation).unwrap();
            match parsed_operation(0, operation) {
                Ok(parsed) => {
                    assert!(reads, "{sent}");
                    assert_eq!(parsed, serde_json::from_value::<Op>(sent).unwrap());
                }
                Err(refused) => {
                    assert!(!reads, "{sent}");
                    assert_eq!(refused.code, ErrorCode::McpInvalidArgument);
                }
            }
        }
    }

    #[test]
    fn a_list_whose_length_differs_is_hidden_whole() {
        let mut hidden = Vec::new();
        differing(
            &json!({"a": [1, 2], "b": {"c": "x", "d": 1}}),
            &json!({"a": [1], "b": {"c": "<1 bytes>", "d": 1}}),
            &mut Vec::new(),
            &mut hidden,
        );
        assert_eq!(
            hidden,
            [vec!["a".to_owned()], vec!["b".to_owned(), "c".to_owned()]]
        );
    }
}
