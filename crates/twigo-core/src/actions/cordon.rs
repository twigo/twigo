//! Marks a node unschedulable, or schedulable again, as `kubectl cordon`
//! and `kubectl uncordon` do (kubectl v0.37.1, `pkg/drain/cordon.go`): a
//! strategic merge patch of `spec.unschedulable`, which uncordon removes.
//! Either runs at once with an undo (ARCHITECTURE 6.4). The run reads the
//! node first and writes as of that read, so its undo puts back only what
//! its own write changed: a node someone cordoned meanwhile is cordoned
//! already, as kubectl says, and offers no undo.

use http::Method;
use serde_json::{Value, json};
use twigo_ipc::{ErrorCode, IpcError};
use twigo_kinds::NODES;
use twigo_policy::friction::Risk;

use super::undo::{Asks, Revert, Unchanged};
use super::{AsOf, Check, STRATEGIC_MERGE_PATCH, Target, get, same, write_as_of};
use crate::Core;
use crate::bus::{self, Acts, Finished, OnContext, PlanCx, Planned, RunCx};

pub(crate) fn node(context: String, name: String) -> Result<Target, IpcError> {
    Target::in_context(context, NODES.resource(), None, name)
}

/// What sets `spec.unschedulable` to `unschedulable`.
pub(crate) fn patch(unschedulable: bool) -> Value {
    let value = if unschedulable {
        Value::Bool(true)
    } else {
        Value::Null
    };
    json!({ "spec": { "unschedulable": value } })
}

/// Whether `node` is cordoned, or not, as `unschedulable` says.
fn is(node: &Value, unschedulable: bool) -> bool {
    node["spec"]["unschedulable"].as_bool().unwrap_or(false) == unschedulable
}

fn already(name: &str, unschedulable: bool) -> String {
    let already = if unschedulable {
        "cordoned already"
    } else {
        "not cordoned"
    };
    format!("Node {name} is {already}")
}

/// The words of a cordon, or of an uncordon.
struct Words {
    verb: &'static str,
    doing: &'static str,
    done: &'static str,
    /// As `changed since you …` reads.
    past: &'static str,
}

fn words(unschedulable: bool) -> Words {
    if unschedulable {
        Words {
            verb: "cordon",
            doing: "Cordoning",
            done: "Cordoned",
            past: "cordoned it",
        }
    } else {
        Words {
            verb: "uncordon",
            doing: "Uncordoning",
            done: "Uncordoned",
            past: "uncordoned it",
        }
    }
}

pub(crate) async fn cordon(
    core: &Core,
    cx: &mut PlanCx<'_>,
    space: &str,
    name: String,
    unschedulable: bool,
) -> Result<Planned, IpcError> {
    let target = node(core.context(space)?, name)?;
    let attributes = target.attributes(Method::PATCH, None);
    let named = attributes.target();
    let Words {
        verb, doing, done, ..
    } = words(unschedulable);
    cx.authorize(
        &target.context,
        verb,
        &named,
        std::slice::from_ref(&attributes),
    )?;
    let clients = cx.clients(&target.context).await?;
    let object = get(&clients, &target.path).await?;
    let name = &target.name;
    if is(&object, unschedulable) {
        return Err(IpcError::new(
            ErrorCode::ActionNoChange,
            already(name, unschedulable),
        ));
    }
    let context = target.context.clone();
    let consequence = if unschedulable {
        "No new pods are scheduled on it; those on it stay."
    } else {
        "New pods can be scheduled on it again."
    };
    let kubectl = target.kubectl(&[verb, name])?;
    let uid = object["metadata"]["uid"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let question = format!("{} node {name} on {context}?", super::sentence(verb));
    Ok(Planned {
        question,
        confirm: format!("{} node", super::sentence(verb)),
        destructive: false,
        doing: format!("{doing} node {name}"),
        consequences: vec![consequence.to_owned()],
        affected: Vec::new(),
        command_line: Some(kubectl),
        command: verb.into(),
        dry_run: None,
        target: named,
        acts: Acts::OnContext(Box::new(OnContext {
            writes: vec![attributes],
            context,
            space: Some(space.to_owned()),
            risk: Risk::Reversible,
            previewed: None,
            run: bus::Run::Sends(Box::new(move |cx| {
                Box::pin(send(cx, target, uid, unschedulable, format!("{done} node")))
            })),
        })),
    })
}

async fn send(
    cx: RunCx,
    target: Target,
    uid: String,
    unschedulable: bool,
    done: String,
) -> Result<Finished, IpcError> {
    let clients = cx.clients("changed nothing").await?;
    let name = target.name.clone();
    let written = write_as_of(
        &clients,
        &target.path,
        &target.path,
        STRATEGIC_MERGE_PATCH,
        &patch(unschedulable),
        async |node: Value| {
            same(&node, &uid, &format!("node {name}"), "changed nothing")?;
            Ok(if is(&node, unschedulable) {
                Check::End(Finished::Done(already(&name, unschedulable)))
            } else {
                Check::Write(())
            })
        },
        IpcError::new(
            ErrorCode::ActionKeptChanging,
            format!("Node {name} kept changing, so Twigo changed nothing"),
        ),
    )
    .await?;
    let written = match written {
        AsOf::Written { answer, .. } => answer,
        AsOf::Ended(finished) => return Ok(finished),
    };
    let text = format!("{done} {name}");
    let back = words(!unschedulable);
    let (Some(uid), Ok(kubectl)) = (
        written["metadata"]["uid"].as_str(),
        target.kubectl(&[back.verb, &name]),
    ) else {
        return Ok(Finished::Done(text));
    };
    let revert = Revert {
        subresource: None,
        content_type: STRATEGIC_MERGE_PATCH,
        patch: patch(!unschedulable),
        uid: uid.to_owned(),
        asks: Asks::Nothing,
        said: Vec::new(),
        unchanged: Unchanged::Flag {
            pointer: "/spec/unschedulable",
            set: unschedulable,
        },
        what: format!("node {name}"),
        past: words(unschedulable).past,
        question: format!(
            "{} node {name} on {}?",
            super::sentence(back.verb),
            target.context
        ),
        doing: format!("{} node {name}", back.doing),
        done: format!("{} node {name}", back.done),
        kubectl: Some(kubectl),
        target,
    };
    Ok(Finished::Undoable {
        text,
        revert: Box::new(revert),
    })
}
