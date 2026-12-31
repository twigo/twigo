//! What an extension says can be done with objects of its kind (ARCHITECTURE
//! 5.3, 5.4): the extension computes one patch or one new object for each, and
//! Twigo reads, dry-runs, asks, sends and follows.
//!
//! The dry run stands in the dialog that asks, so there is no preview beside
//! the plan: a changed input is a new plan. The run computes each write again,
//! from the object as it reads then and with the inputs, the lists, the person
//! and the time of the plan, and sends the plan's own, as of that read, only
//! where the two are the same and what a patch changes stands as it stood: a
//! status that moves on costs another try, and nothing goes out that the
//! dialog did not show.

use std::collections::HashMap;
use std::sync::Arc;

use futures::StreamExt;
use futures::stream;
use http::Method;
use jiff::Timestamp;
use k8s_openapi::api::authentication::v1::SelfSubjectReview;
use kube::Api;
use kube::api::PostParams;
use serde_json::{Value, json};
use twigo_apply::apply::FIELD_MANAGER;
use twigo_describe::Need;
use twigo_extension::{Action, Fault, Given, Kind, Needs, Sight, Unwritten, User, Write, Written};
use twigo_ipc::{
    ActionForm, ActionRef, ActionRequest, ActionWrites, Affected, DryRun, ErrorCode, IpcError,
    ObjectRef, PlanChange,
};
use twigo_kinds::{Resource, Scope};
use twigo_kube::client::Clients;
use twigo_policy::Attributes;
use twigo_policy::friction::Risk;
use twigo_redact::holds_helm_release;

use super::apply::{
    has_status, not_served, patch_line, served_as, served_kind, strict_refusal, strictly,
};
use super::{
    ATTEMPTS, MERGE_PATCH, Present, Target, counted, get, gone_already, kind_words, lost,
    object_ref, piped, place, present, send, sentence, shell_line, sides, uid, within, write,
};
use crate::bus::{self, Acts, OnContext, PlanCx, Planned};
use crate::{Core, Pool, objects};

mod lines;
mod run;
#[cfg(test)]
mod tests;

use run::Run;

/// The most objects a plan gives kubectl lines for: more than these nobody
/// pastes.
const LINES: usize = 5;

/// The groups whose objects grant rights, or have another server see and
/// answer what the cluster is asked: a write to one takes a typed name.
const GUARDED: [&str; 4] = [
    "rbac.authorization.k8s.io",
    "admissionregistration.k8s.io",
    "apiextensions.k8s.io",
    "apiregistration.k8s.io",
];

/// The objects whose writes are computed and sent at once: nothing bounds the
/// memory that one computation takes. The whole object waits its turn and not
/// its computation alone, or a busy one would change under each try.
const AT_ONCE: usize = 8;

/// The lists an expression sees beside an object, by the names it reads them
/// under.
type Lists = Vec<(String, Arc<Vec<Value>>)>;

/// An action with all that its expressions see beside an object and its
/// lists, which holds for the whole of a plan.
struct Act {
    kind: Arc<Kind>,
    /// Its place among the kind's actions.
    at: usize,
    given: Given,
    /// None where nothing in it names the person.
    user: Option<User>,
    now: Timestamp,
}

impl Act {
    fn action(&self) -> &Action {
        &self.kind.actions[self.at]
    }

    fn title(&self) -> &str {
        &self.action().title
    }

    /// `widget`.
    fn words(&self) -> String {
        kind_words(&self.kind.kind)
    }

    fn sight<'a>(&'a self, object: &'a Value, lists: &'a HashMap<&str, &[Value]>) -> Sight<'a> {
        Sight {
            object,
            lists,
            user: self.user.as_ref(),
            now: self.now,
        }
    }

    /// What it writes for `object`, off the async workers.
    async fn write(
        self: &Arc<Self>,
        object: &Arc<Value>,
        lists: &Arc<Lists>,
    ) -> Result<Write, Unwritten> {
        let (act, object, lists) = (Arc::clone(self), Arc::clone(object), Arc::clone(lists));
        twigo_panic::blocking(move || {
            let lists = by_name(&lists);
            let sight = act.sight(&object, &lists);
            act.kind.write(act.action(), &sight, &act.given)
        })
        .await
    }

    fn not_offered(&self, what: &str) -> String {
        format!("{}: not offered for {what} now", self.title())
    }

    fn failed(&self, what: &str, faults: &[impl ToString]) -> String {
        let faults: Vec<String> = faults.iter().map(ToString::to_string).collect();
        format!(
            "The {} extension failed on {what}: {}",
            self.kind.extension_title,
            faults.join("; ")
        )
    }

    /// Why there is no write for `what`.
    fn unwritten(&self, what: &str, why: &Unwritten) -> IpcError {
        match why {
            Unwritten::NotOffered => {
                IpcError::new(ErrorCode::ActionNotOffered, self.not_offered(what))
            }
            Unwritten::Unanswered { title, problem } => IpcError::new(
                ErrorCode::ActionUnanswered,
                match problem {
                    Some(problem) => format!("{title}: {problem}"),
                    None => format!("{title} has to hold something"),
                },
            ),
            Unwritten::Faults(faults) => {
                IpcError::new(ErrorCode::ExtensionsFailed, self.failed(what, faults))
            }
        }
    }
}

fn by_name(lists: &Lists) -> HashMap<&str, &[Value]> {
    lists
        .iter()
        .map(|(name, objects)| (name.as_str(), objects.as_slice()))
        .collect()
}

/// The action `of` names on `resource`, which has each input of `given`: that
/// of the extension's entry written for the version it is read at, or of
/// another, which then says nothing of it.
fn find(
    core: &Core,
    of: &ActionRef,
    resource: &Resource,
    given: &Given,
) -> Result<(Arc<Kind>, usize), IpcError> {
    let set = core.extensions.current();
    let found: Vec<(Arc<Kind>, usize)> = set
        .iter()
        .filter(|extension| extension.name == of.extension)
        .flat_map(|extension| &extension.kinds)
        .filter(|kind| kind.group == resource.group && kind.resource == resource.resource)
        .filter_map(|kind| {
            let named = |action: &Action| action.name == of.name;
            Some((Arc::clone(kind), kind.actions.iter().position(named)?))
        })
        .collect();
    let missing = |what: String| IpcError::new(ErrorCode::ExtensionsNotFound, what);
    let (kind, at) = found
        .iter()
        .find(|(kind, _)| kind.speaks(&resource.version))
        .or(found.first())
        .cloned()
        .ok_or_else(|| {
            missing(format!(
                "no extension {} in use has an action {} for {}",
                of.extension,
                of.name,
                resource.name()
            ))
        })?;
    let action = &kind.actions[at];
    match action.unknown(given) {
        Some(input) => Err(missing(format!("{} has no input {input}", action.title))),
        None => Ok((kind, at)),
    }
}

/// Why the action can be done with none of `targets`, whatever they hold.
fn unsuited(kind: &Kind, action: &Action, targets: &[Target]) -> Option<String> {
    let version = &targets[0].resource.version;
    if !kind.speaks(version) {
        return Some(format!(
            "The {} extension describes {} of this kind, not {version}",
            kind.extension_title,
            kind.versions.join(", ")
        ));
    }
    (targets.len() > 1 && !action.many).then(|| format!("{}: one object at a time", action.title))
}

/// The objects an action is asked for as they are now, with what its
/// expressions see of them.
struct Seen {
    act: Act,
    /// `widget web`, `3 widgets`.
    what: String,
    targets: Vec<Target>,
    objects: Vec<Arc<Value>>,
    lists: Vec<Arc<Lists>>,
    /// The names of those that are not there any more.
    gone: Vec<String>,
}

impl Seen {
    async fn read(
        clients: &Clients,
        (kind, at): (Arc<Kind>, usize),
        needs: &Needs,
        targets: Vec<Target>,
        given: Given,
    ) -> Result<Self, IpcError> {
        let (present, user) = futures::try_join!(present(clients, targets), async {
            if needs.user {
                person(clients).await.map(Some)
            } else {
                Ok(None)
            }
        })?;
        let Present {
            targets,
            objects,
            gone,
        } = present;
        let lists = lists(clients, needs, &objects).await?;
        let act = Act {
            kind,
            at,
            given,
            user,
            now: Timestamp::from_second(Timestamp::now().as_second())
                .expect("a time without its fraction is a time"),
        };
        Ok(Self {
            what: what(&targets, &act.words()),
            act,
            targets,
            objects: objects.into_iter().map(Arc::new).collect(),
            lists: lists.into_iter().map(Arc::new).collect(),
            gone,
        })
    }

    /// What the action asks for them, off the async workers.
    async fn form(self) -> (Self, twigo_extension::Form) {
        twigo_panic::blocking(move || {
            let form = {
                let lists: Vec<_> = self.lists.iter().map(|lists| by_name(lists)).collect();
                let sights: Vec<Sight<'_>> = self
                    .objects
                    .iter()
                    .zip(&lists)
                    .map(|(object, lists)| self.act.sight(object, lists))
                    .collect();
                self.act
                    .kind
                    .form(self.act.action(), &sights, &self.act.given)
            };
            (self, form)
        })
        .await
    }

    /// What failed in the extension on them, each with the object's name where
    /// there are several.
    fn faults(&self, faults: &[(usize, Fault)]) -> Vec<String> {
        faults
            .iter()
            .map(|(at, fault)| match self.targets.as_slice() {
                [_] => fault.to_string(),
                several => format!("{}: {fault}", several[*at].name),
            })
            .collect()
    }
}

/// `widget web`, `3 widgets`.
fn what(targets: &[Target], words: &str) -> String {
    match targets {
        [only] => format!("{words} {}", only.name),
        several => counted(several.len(), words),
    }
}

/// `Sync: widget web in shop on dev`, with what is `made` for it, if that is to be said.
fn question(title: &str, targets: &[Target], words: &str, made: &str) -> String {
    let context = &targets[0].context;
    let (what, place) = (what(targets, words), place(targets));
    format!("{title}: {what}{place}{made} on {context}")
}

/// Who the API server says the person is.
async fn person(clients: &Clients) -> Result<User, IpcError> {
    let reviews = Api::<SelfSubjectReview>::all(clients.api.clone());
    let answer = reviews
        .create(&PostParams::default(), &SelfSubjectReview::default())
        .await
        .map_err(|error| twigo_kube::errors::request(&error))?;
    let user = answer.status.and_then(|status| status.user_info);
    let user = user.unwrap_or_default();
    Ok(User {
        username: user.username.ok_or_else(|| {
            IpcError::new(
                ErrorCode::AnswerUndecodable,
                "the server's review of who you are names nobody",
            )
        })?,
        groups: user.groups.unwrap_or_default(),
    })
}

/// The lists `needs` names for each of `objects`, each read once.
async fn lists(
    clients: &Clients,
    needs: &Needs,
    objects: &[Value],
) -> Result<Vec<Lists>, IpcError> {
    let mut asked: Vec<Need> = Vec::new();
    for object in objects {
        for read in &needs.reads {
            let need = twigo_describe::read_need(read, object);
            if !asked.contains(&need) {
                asked.push(need);
            }
        }
    }
    let mut found: HashMap<Need, Arc<Vec<Value>>> = HashMap::new();
    for (need, read) in objects::read_needs(clients, asked, &Pool).await {
        let read = read?;
        let listed = twigo_panic::blocking(move || objects::by_name(objects::values(read))).await;
        found.insert(need, Arc::new(listed));
    }
    Ok(objects
        .iter()
        .map(|object| {
            needs
                .reads
                .iter()
                .map(|read| {
                    let need = twigo_describe::read_need(read, object);
                    (read.name.clone(), Arc::clone(&found[&need]))
                })
                .collect()
        })
        .collect())
}

/// What the action asks before it is planned, for the values given so far. It
/// reads the objects and the lists that the form's expressions use, and
/// computes no write.
pub(crate) async fn form(core: &Core, request: ActionRequest) -> Result<ActionForm, IpcError> {
    let ActionRequest {
        space,
        of,
        targets,
        inputs,
    } = request;
    let targets = Target::several(core, &space, targets, "change")?;
    let context = targets[0].context.clone();
    let (kind, at) = find(core, &of, &targets[0].resource, &inputs)?;
    let action = &kind.actions[at];
    let question = question(&action.title, &targets, &kind_words(&kind.kind), "");
    let blank = |refused| ActionForm {
        question,
        refused,
        inputs: Vec::new(),
        faults: Vec::new(),
        ready: false,
    };
    if let Some(refused) = unsuited(&kind, action, &targets) {
        return Ok(blank(Some(refused)));
    }
    let read = |clients: Arc<Clients>| {
        let (found, targets, inputs) = ((Arc::clone(&kind), at), targets.clone(), inputs.clone());
        async move { Seen::read(&clients, found, &action.form_needs, targets, inputs).await }
    };
    let (seen, form) = core.hub.over(&context, read).await??.form().await;
    let offered = form.offered.contains(&true) || !form.faults.is_empty();
    Ok(ActionForm {
        inputs: form.inputs,
        faults: seen.faults(&form.faults),
        ready: form.ready,
        ..blank((!offered).then(|| seen.act.not_offered(&seen.what)))
    })
}

/// Where an action's writes go.
enum Goes {
    /// To the objects themselves, or to their status where the cluster serves
    /// it as a subresource.
    Patch { subresource: Option<&'static str> },
    /// To the collection of the kind it makes.
    Create(Resource),
}

impl Goes {
    async fn of(
        core: &Core,
        clients: &Clients,
        writes: &ActionWrites,
        resource: &Resource,
    ) -> Result<Self, IpcError> {
        Ok(match writes {
            ActionWrites::Object => Goes::Patch { subresource: None },
            ActionWrites::Status => {
                let served = crate::served::read(core, clients).await?;
                let subresource = served_as(&served, resource).is_some_and(has_status);
                Goes::Patch {
                    subresource: subresource.then_some("status"),
                }
            }
            ActionWrites::Create {
                group,
                version,
                kind,
                ..
            } => {
                let served = crate::served::read(core, clients).await?;
                let made = served_kind(&served, group, kind).ok_or_else(|| {
                    let api_version = format!("{group}/{version}");
                    not_served(kind, api_version.trim_start_matches('/'))
                })?;
                Goes::Create(Resource {
                    group: group.clone(),
                    version: version.clone(),
                    resource: made.gvr.resource.clone(),
                    namespaced: made.namespaced,
                })
            }
        })
    }

    /// What Twigo did where it sent nothing.
    fn nothing(&self) -> &'static str {
        match self {
            Goes::Patch { .. } => "changed nothing",
            Goes::Create(_) => "created nothing",
        }
    }

    /// The request that writes `written` for `target`: its method, its path
    /// and its body. A new object goes to its object's namespace where it
    /// names none.
    fn request(
        &self,
        target: &Target,
        written: &Written,
    ) -> Result<(Method, String, Value), IpcError> {
        match (self, written) {
            (Goes::Patch { subresource }, Written::Patch(patch)) => {
                Ok((Method::PATCH, target.subpath(*subresource), patch.clone()))
            }
            (Goes::Create(resource), Written::Create(made)) => {
                let mut made = made.clone();
                let scope = if resource.namespaced {
                    let own = made["metadata"]["namespace"].as_str().map(str::to_owned);
                    let namespace = own.or_else(|| target.namespace.clone()).ok_or_else(|| {
                        IpcError::new(
                            ErrorCode::ApplyNoNamespace,
                            format!(
                                "the new {} names no namespace, and {} is in none",
                                made["kind"].as_str().unwrap_or_default(),
                                target.name
                            ),
                        )
                    })?;
                    made["metadata"]["namespace"] = json!(namespace);
                    Scope::Namespace(namespace)
                } else {
                    if let Some(metadata) = made["metadata"].as_object_mut() {
                        metadata.remove("namespace");
                    }
                    Scope::Cluster
                };
                Ok((Method::POST, resource.path(&scope), made))
            }
            _ => unreachable!("an action either patches or creates"),
        }
    }
}

/// One write of a plan, with what its run holds it to.
struct Each {
    target: Target,
    /// `widget web`.
    what: String,
    /// The object's, as planned.
    uid: String,
    version: Value,
    lists: Arc<Lists>,
    write: Arc<Write>,
    method: Method,
    path: String,
    body: Value,
    /// What it writes over, as planned.
    replaced: Value,
}

impl Each {
    /// The namespace of what it writes.
    fn goes_to(&self, goes: &Goes) -> Option<&str> {
        match goes {
            Goes::Create(_) => self.body["metadata"]["namespace"].as_str(),
            Goes::Patch { .. } => self.target.namespace.as_deref(),
        }
    }

    fn attributes(&self) -> Attributes {
        Attributes::request(self.method.clone(), &self.path)
    }

    fn request(&self, dry_run: bool, body: &Value) -> http::Request<Vec<u8>> {
        let content_type = match self.write.body {
            Written::Patch(_) => MERGE_PATCH,
            Written::Create(_) => "application/json",
        };
        write(
            self.method.clone(),
            &strictly(&self.path, dry_run),
            content_type,
            body,
        )
    }

    /// The kubectl line that sends what it sends.
    fn kubectl(&self, goes: &Goes) -> Result<String, IpcError> {
        match goes {
            Goes::Patch { subresource } => patch_line(
                &self.target,
                &self.target.resource.name(),
                *subresource,
                FIELD_MANAGER,
                Some(&self.body),
            ),
            Goes::Create(_) => {
                let context = &self.target.context;
                let words = ["kubectl", "--context", context, "create"];
                let words = [&words[..], &["--field-manager", FIELD_MANAGER, "-f", "-"]].concat();
                piped(&self.body, &shell_line(&words)?)
            }
        }
    }
}

/// What a write of `object` replaces: at each path of a patch what stands
/// there, and null where nothing does, or for a parent that the patch makes. A
/// new object replaces nothing.
fn replaced(object: &Value, written: &Written) -> Value {
    fn under(held: &Value, patch: &Value) -> Value {
        match (held, patch) {
            (Value::Object(held), Value::Object(patch)) => patch
                .iter()
                .map(|(key, patch)| {
                    let held = held.get(key).unwrap_or(&Value::Null);
                    (key.clone(), under(held, patch))
                })
                .collect(),
            _ => held.clone(),
        }
    }
    match written {
        Written::Patch(patch) => under(object, patch),
        Written::Create(_) => Value::Null,
    }
}

/// What a dry run found of one object.
struct Weighed {
    each: Each,
    object: ObjectRef,
    change: PlanChange,
    warnings: Vec<String>,
}

/// The plan of an action: what the server says each write would come to,
/// dry-run as of the object it was computed from.
pub(crate) async fn extension(
    core: &Core,
    cx: &mut PlanCx<'_>,
    request: ActionRequest,
) -> Result<Planned, IpcError> {
    let ActionRequest {
        space,
        of,
        targets,
        inputs,
    } = request;
    let targets = Target::several(core, &space, targets, "change")?;
    let context = targets[0].context.clone();
    let resource = targets[0].resource.clone();
    let (kind, at) = find(core, &of, &resource, &inputs)?;
    let action = &kind.actions[at];
    if let Some(refused) = unsuited(&kind, action, &targets) {
        return Err(IpcError::new(ErrorCode::ActionNotOffered, refused));
    }
    let command = format!("{}/{}", kind.extension, action.name);
    let named = audited(&targets, &action.writes);
    // Discovery alone says what the requests are, and the policy weighs these
    // alike.
    let writes: Vec<Attributes> = targets
        .iter()
        .map(|target| match &action.writes {
            ActionWrites::Object => target.attributes(Method::PATCH, None),
            ActionWrites::Status => target.attributes(Method::PATCH, Some("status")),
            ActionWrites::Create { kind, .. } => {
                Attributes::action("create", kind, None, target.namespace.as_deref(), None)
            }
        })
        .collect();
    cx.authorize(&context, &command, &named, &writes)?;
    let clients = cx.clients(&context).await?;
    let goes = Goes::of(core, &clients, &action.writes, &resource).await?;
    let read = Seen::read(
        &clients,
        (Arc::clone(&kind), at),
        &action.needs,
        targets,
        inputs,
    );
    let (seen, form) = read.await?.form().await;
    if !form.faults.is_empty() {
        let said = seen.act.failed(&seen.what, &seen.faults(&form.faults));
        return Err(IpcError::new(ErrorCode::ExtensionsFailed, said));
    }
    if !form.offered.contains(&true) {
        return Err(IpcError::new(
            ErrorCode::ActionNotOffered,
            seen.act.not_offered(&seen.what),
        ));
    }
    let Seen {
        act,
        what: asked,
        targets,
        objects,
        lists,
        gone,
    } = seen;
    let act = Arc::new(Act {
        given: form.given,
        ..act
    });

    let several = targets.len() > 1;
    let mut unsuited = Vec::new();
    let mut weighing = Vec::new();
    for (((target, object), lists), offered) in targets
        .into_iter()
        .zip(objects)
        .zip(lists)
        .zip(form.offered)
    {
        if offered {
            weighing.push(weigh(cx, &clients, &act, &goes, target, object, lists));
        } else {
            unsuited.push(object_ref(&object));
        }
    }
    let weighed: Vec<_> = stream::iter(weighing).buffered(AT_ONCE).collect().await;
    let (mut each, mut unchanged) = (Vec::new(), Vec::new());
    let mut dry_run = DryRun {
        changes: Vec::new(),
        warnings: Vec::new(),
    };
    for weighed in weighed {
        let weighed = weighed.map_err(|(what, error)| match several {
            true => IpcError::new(
                error.code,
                format!("{}: {}", sentence(&what), error.message),
            ),
            false => error,
        })?;
        if weighed.change.lines.is_empty() {
            unchanged.push(weighed.object);
            continue;
        }
        for warning in weighed.warnings {
            if !dry_run.warnings.contains(&warning) {
                dry_run.warnings.push(warning);
            }
        }
        dry_run.changes.push(weighed.change);
        each.push(weighed.each);
    }
    if each.is_empty() {
        return Err(IpcError::new(
            ErrorCode::ActionNoChange,
            format!("{}: nothing would change in {asked}", act.title()),
        ));
    }

    let targets: Vec<Target> = each.iter().map(|each| each.target.clone()).collect();
    let (title, words) = (act.title().to_owned(), act.words());
    let what = what(&targets, &words);
    // Said once one new object does not go where the object it is for is.
    let apart = |each: &Each| each.goes_to(&goes) != each.target.namespace.as_deref();
    let elsewhere = if each.iter().any(apart) {
        within(each.iter().filter_map(|each| each.goes_to(&goes)))
    } else {
        String::new()
    };
    let mut consequences = notes(&act.kind.extension_title, &each);
    consequences.extend(gone_already(&gone));
    let left_out = [
        ("Left out: not offered for them now", unsuited),
        ("Left out: nothing in them would change", unchanged),
    ];
    let command_line = if each.len() > LINES {
        None
    } else {
        let lines = each.iter().map(|each| each.kubectl(&goes));
        Some(lines.collect::<Result<Vec<_>, _>>()?.join("; "))
    };
    let written = match &action.writes {
        ActionWrites::Object | ActionWrites::Status => &resource.group,
        ActionWrites::Create { group, .. } => group,
    };
    let destructive =
        GUARDED.contains(&written.as_str()) || each.iter().any(|each| each.write.destructive);
    let made = match &action.writes {
        ActionWrites::Create { kind, .. } if !elsewhere.is_empty() => {
            format!(", a new {kind}{elsewhere}")
        }
        _ => String::new(),
    };
    Ok(Planned {
        question: question(&title, &targets, &words, &made),
        confirm: title.clone(),
        doing: format!("{title}: {what}"),
        destructive,
        consequences,
        affected: left_out
            .into_iter()
            .filter(|(_, objects)| !objects.is_empty())
            .map(|(title, objects)| Affected {
                title: title.to_owned(),
                objects,
            })
            .collect(),
        command_line,
        command: command.into(),
        dry_run: Some(dry_run),
        target: audited(&targets, &action.writes) + &elsewhere,
        acts: Acts::OnContext(Box::new(OnContext {
            writes: each.iter().map(Each::attributes).collect(),
            context: context.clone(),
            space: Some(space),
            risk: if !destructive {
                Risk::Extension
            } else if targets.len() > 1 {
                Risk::Wide { name: context }
            } else {
                Risk::Wide {
                    name: targets[0].name.clone(),
                }
            },
            previewed: None,
            run: {
                let run = Run {
                    hub: core.hub.clone(),
                    act,
                    goes,
                    what,
                    each,
                };
                bus::Run::Sends(Box::new(move |cx| Box::pin(run.run(cx))))
            },
        })),
    })
}

/// The objects as the audit log names them, with the kind an action makes for
/// them.
fn audited(targets: &[Target], writes: &ActionWrites) -> String {
    let objects = match targets {
        [only] => only.attributes(Method::PATCH, None).target(),
        several => {
            let count = counted(several.len(), &several[0].resource.resource);
            format!("{count}{}", place(several))
        }
    };
    match writes {
        ActionWrites::Object | ActionWrites::Status => objects,
        ActionWrites::Create { kind, .. } => format!("{objects}, a new {kind}"),
    }
}

/// What the author says of the writes, signed, since the rest of a plan's
/// words are Twigo's: once where it is the same for all, else of each object
/// that has a note, by name.
fn notes(extension: &str, each: &[Each]) -> Vec<String> {
    let alike = (each.iter()).all(|other| other.write.note == each[0].write.note);
    let noted =
        (each.iter()).filter_map(|each| Some((&each.target.name, each.write.note.as_deref()?)));
    if alike {
        noted
            .take(1)
            .map(|(_, note)| format!("{extension} extension: {note}"))
            .collect()
    } else {
        noted
            .map(|(name, note)| format!("{extension} extension, {name}: {note}"))
            .collect()
    }
}

/// Dry-runs what the action writes for one object, as of the read it was
/// computed from: one that lost to another write reads the object and computes
/// it again, up to [`ATTEMPTS`] times. An error comes with the object's words.
async fn weigh(
    cx: &PlanCx<'_>,
    clients: &Clients,
    act: &Arc<Act>,
    goes: &Goes,
    target: Target,
    mut object: Arc<Value>,
    lists: Arc<Lists>,
) -> Result<Weighed, (String, IpcError)> {
    let what = format!("{} {}", act.words(), target.name);
    let refused = |error: IpcError| (what.clone(), error);
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            object = Arc::new(get(clients, &target.path).await.map_err(refused)?);
        }
        let write = act.write(&object, &lists).await;
        let write = write.map_err(|why| refused(act.unwritten(&what, &why)))?;
        let (method, path, body) = goes.request(&target, &write.body).map_err(refused)?;
        let each = Each {
            what: what.clone(),
            uid: uid(&object, &target.name).map_err(refused)?,
            version: object["metadata"]["resourceVersion"].clone(),
            target: target.clone(),
            lists: Arc::clone(&lists),
            replaced: replaced(&object, &write.body),
            write: Arc::new(write),
            method,
            path,
            body,
        };
        let patches = matches!(goes, Goes::Patch { .. });
        let mut sent = each.body.clone();
        if patches {
            sent["metadata"]["resourceVersion"] = object["metadata"]["resourceVersion"].clone();
        }
        let request = each.request(true, &sent);
        let dry = cx.previewing(clients, &Attributes::of(&request));
        let (result, warnings) = match send(&dry.api, request).await {
            Ok(answered) => answered,
            Err(kube::Error::Api(status)) if patches && status.code == 409 => {
                lost(attempt).await;
                continue;
            }
            Err(error) => return Err(refused(not_taken(act.title(), &error))),
        };
        if (patches && holds_helm_release(&object)) || holds_helm_release(&result) {
            return Err(refused(IpcError::new(
                ErrorCode::ActionUnsupportedKind,
                "Twigo shows a Helm release only by its size, so no extension's action writes one",
            )));
        }
        let live = Arc::clone(&object);
        let (each, change) = twigo_panic::blocking(move || {
            let change = change(&each, patches.then_some(&*live), result);
            (each, change)
        })
        .await;
        return Ok(Weighed {
            each,
            object: object_ref(&object),
            change,
            warnings,
        });
    }
    Err(refused(kept_changing(&what)))
}

fn kept_changing(what: &str) -> IpcError {
    IpcError::new(
        ErrorCode::ActionKeptChanging,
        format!("{} kept changing, so Twigo wrote nothing", sentence(what)),
    )
}

/// The server's refusal of a write. What it says of a field it does not know
/// ends a message that quotes the whole object.
fn not_taken(title: &str, error: &kube::Error) -> IpcError {
    if let kube::Error::Api(status) = error
        && let Some(strict) = strict_refusal(&status.message)
    {
        return IpcError::new(
            ErrorCode::ApplyInvalidEdit,
            format!("{title}: the server takes no such object: {strict}"),
        );
    }
    twigo_kube::errors::request(error)
}

/// What a write comes to, from the object as it is, none for a new one, to
/// what the server answered, each as a view shows it.
fn change(each: &Each, live: Option<&Value>, mut result: Value) -> PlanChange {
    let creates = live.is_none();
    if creates && let Some(metadata) = result["metadata"].as_object_mut() {
        // The server makes these anew when it is sent.
        metadata.remove("uid");
        metadata.remove("creationTimestamp");
        if each.body["metadata"].get("name").is_none() {
            metadata.remove("name");
        }
    }
    let named = |object: &Value| {
        let mut named = object_ref(object);
        if let (true, Some(start)) = (
            named.name.is_empty(),
            object["metadata"]["generateName"].as_str(),
        ) {
            start.clone_into(&mut named.name);
        }
        named
    };
    let object = named(live.unwrap_or(&result));
    let (live, result) = sides(live.cloned().unwrap_or_default(), result, false);
    PlanChange {
        object,
        creates,
        lines: lines::changed(&live, &result),
    }
}
