//! Replaces a workload's pods as `kubectl rollout restart` does (kubectl
//! v0.37.1, `pkg/polymorphichelpers/objectrestarter.go`): a strategic merge
//! patch that stamps `kubectl.kubernetes.io/restartedAt` on its pod
//! template, which its controller rolls out as its update strategy says. A
//! paused Deployment is refused, as kubectl refuses it. The plan lists the
//! pods that strategy replaces: none under `OnDelete`, and only those from
//! a StatefulSet's partition up.

use http::Method;
use jiff::Timestamp;
use serde_json::{Value, json};
use twigo_ipc::{ErrorCode, IpcError, ResourceRef};
use twigo_policy::friction::Risk;

use super::rollout::{Replacing, replacing};
use super::{
    AsOf, Check, STRATEGIC_MERGE_PATCH, Target, get, kind_words, same, sentence, write_as_of,
};
use crate::Core;
use crate::bus::{self, Acts, Finished, OnContext, PlanCx, Planned, RunCx};

const RESTARTED_AT: &str = "kubectl.kubernetes.io/restartedAt";

pub(crate) async fn restart(
    core: &Core,
    cx: &mut PlanCx<'_>,
    space: &str,
    target: ResourceRef,
) -> Result<Planned, IpcError> {
    let target = Target::of(core, space, target)?;
    if !target.is("apps", &["deployments", "statefulsets", "daemonsets"]) {
        return Err(IpcError::new(
            ErrorCode::ActionUnsupportedKind,
            "Twigo restarts deployments, stateful sets and daemon sets",
        ));
    }
    let attributes = target.attributes(Method::PATCH, None);
    let named = attributes.target();
    cx.authorize(
        &target.context,
        "restart",
        &named,
        std::slice::from_ref(&attributes),
    )?;
    let clients = cx.clients(&target.context).await?;
    let object = get(&clients, &target.path).await?;
    let kind = kind_words(object["kind"].as_str().unwrap_or_default());
    let what = format!("{kind} {}", target.name);
    if object["spec"]["paused"] == true {
        return Err(IpcError::new(
            ErrorCode::ActionPaused,
            format!("{what} is paused, so it cannot restart until its rollout resumes"),
        ));
    }
    let uid = object["metadata"]["uid"].as_str().unwrap_or_default();
    let Replacing {
        consequences,
        affected,
    } = replacing(&clients, &target, &object).await;
    let workload = format!("{}/{}", target.resource.name(), target.name);
    let kubectl = target.kubectl(&["rollout", "restart", &workload])?;
    let place = target.place();
    let context = target.context.clone();
    let done = format!("Restarted {what}");
    let run = target.clone();
    let uid = uid.to_owned();
    Ok(Planned {
        question: format!("Restart {what}{place} on {context}?"),
        confirm: format!("Restart {kind}"),
        destructive: false,
        doing: format!("Restarting {what}"),
        consequences,
        affected,
        command_line: Some(kubectl),
        command: "restart",
        target: named,
        acts: Acts::OnContext(Box::new(OnContext {
            writes: vec![attributes],
            context,
            space: Some(space.to_owned()),
            risk: Risk::Lasting,
            previewed: None,
            run: bus::Run::Sends(Box::new(move |cx| Box::pin(send(cx, run, uid, what, done)))),
        })),
    })
}

async fn send(
    cx: RunCx,
    target: Target,
    uid: String,
    what: String,
    done: String,
) -> Result<Finished, IpcError> {
    let clients = cx.clients("restarted nothing").await?;
    let now = Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let patch = json!({
        "spec": { "template": { "metadata": { "annotations": { RESTARTED_AT: now } } } }
    });
    let written = write_as_of(
        &clients,
        &target.path,
        &target.path,
        STRATEGIC_MERGE_PATCH,
        &patch,
        async |object: Value| {
            same(&object, &uid, &what, "restarted nothing")?;
            Ok(Check::Write(()))
        },
        IpcError::new(
            ErrorCode::ActionKeptChanging,
            format!(
                "{} kept changing, so Twigo restarted nothing",
                sentence(&what)
            ),
        ),
    )
    .await?;
    Ok(match written {
        AsOf::Written { .. } => Finished::Done(done),
        AsOf::Ended(finished) => finished,
    })
}
