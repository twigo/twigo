//! The debug container a shell runs in (ARCHITECTURE 4.6): the wait until the
//! kubelet has started it, and the hold on its main process, which ends with
//! the session and the container with it.

use std::convert::Infallible;
use std::time::Duration;

use serde::Deserialize;
use tokio::io::AsyncWriteExt;
use twigo_cache::hub::Subscription;
use twigo_cache::object::Object;
use twigo_ipc::{ErrorCode, IpcError, ShellEnd, ShellEvent, ShellMessage, ViewState};
use twigo_kube::client::Permit;

use super::connect::Connected;
use super::ending::no_executable;
use super::{Join, Spec};

/// What its main process runs. It reads its stdin, which the session holds
/// by an attach, and prints nothing, so what is typed in the shells beside
/// it stays out of the pod's log, where `kubectl debug` leaves it. With
/// `stdinOnce` it ends as the attach does, and by itself when nobody took
/// hold of it in 30 s, as when the tab closed while the image was pulled; an
/// image with no `sleep` leaves it waiting then.
/// `$$$$` is the shell's `$$`: the kubelet reads `$$` as an escaped `$`. The
/// shell keeps its own stderr open, since containerd closes the stdin of an
/// attach once one of its outputs ends. The trap comes after the timer,
/// which would take it over and might outlive its own `kill`.
pub const HELD: [&str; 3] = [
    "sh",
    "-c",
    "(sleep 30 && kill $$$$) 2>/dev/null & w=$!; trap 'exit 0' TERM; read -r _ || exit 0; kill $w 2>/dev/null; while read -r _; do :; done",
];

/// How often the hold writes a line, so that no proxy on the way takes its
/// connection for an idle one.
const BEAT: Duration = Duration::from_secs(20);

/// A debug container that was added to a pod.
pub struct Added {
    pub pod: Subscription<Object>,
    /// The pod's, so that another of its name is not waited on.
    pub uid: String,
    /// The session's place among the cluster's.
    pub place: Permit,
}

/// The attach that holds the container of `spec`.
pub(super) fn holding(spec: &Spec) -> Spec {
    Spec {
        join: Join::Attach,
        tty: false,
        ..spec.clone()
    }
}

/// Keeps the main process waiting for as long as it is polled. An attach
/// that broke has ended the container, which the shell in it then says.
pub(super) async fn hold(connected: Connected) -> Infallible {
    let Connected {
        stdin, held: _held, ..
    } = connected;
    if let Some(mut stdin) = stdin {
        while stdin.write_all(b"\n").await.is_ok() {
            tokio::time::sleep(BEAT).await;
        }
    }
    std::future::pending().await
}

#[derive(Debug, PartialEq)]
enum Stage {
    Waiting {
        reason: Option<String>,
        message: Option<String>,
    },
    Running,
    Over(ShellEnd),
}

/// Waits until `container` of the pod runs, saying what it waits for as that
/// changes: how the session ends when it never will, and none once the
/// window has gone.
pub(super) async fn started(
    pod: &mut Subscription<Object>,
    uid: &str,
    spec: &Spec,
    send: &mut (impl FnMut(ShellMessage) -> bool + Send),
) -> Option<Result<(), ShellEnd>> {
    let mut told = None;
    loop {
        match stage(pod, uid, spec) {
            Stage::Running => return Some(Ok(())),
            Stage::Over(end) => return Some(Err(end)),
            Stage::Waiting { reason, message } => {
                let event = ShellEvent::Starting { reason, message };
                if told.as_ref() != Some(&event) {
                    if !send(ShellMessage::Event(event.clone())) {
                        return None;
                    }
                    told = Some(event);
                }
            }
        }
        pod.changed().await;
    }
}

fn stage(pod: &Subscription<Object>, uid: &str, spec: &Spec) -> Stage {
    let state = pod.state();
    if let Some(error) = state.refusal() {
        return over(error);
    }
    let ours = pod
        .items()
        .first()
        .and_then(|object| serde_json::from_str::<Pod>(object.json.get()).ok())
        .filter(|pod| pod.metadata.uid == uid);
    match ours {
        Some(pod) => read(pod.status, spec),
        None if state == ViewState::Ready => over(IpcError::new(
            ErrorCode::TargetGone,
            format!("pod {} is gone", spec.pod),
        )),
        None => Stage::Waiting {
            reason: None,
            message: None,
        },
    }
}

fn over(error: IpcError) -> Stage {
    Stage::Over(ShellEnd::Failed { error })
}

#[derive(Deserialize)]
struct Pod {
    metadata: Metadata,
    #[serde(default)]
    status: PodStatus,
}

#[derive(Deserialize)]
struct Metadata {
    uid: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PodStatus {
    phase: Option<String>,
    #[serde(default)]
    ephemeral_container_statuses: Vec<ContainerStatus>,
}

#[derive(Deserialize)]
struct ContainerStatus {
    name: String,
    #[serde(default)]
    state: State,
}

#[derive(Default, Deserialize)]
struct State {
    waiting: Option<Why>,
    running: Option<serde::de::IgnoredAny>,
    terminated: Option<Why>,
}

#[derive(Default, Deserialize)]
struct Why {
    reason: Option<String>,
    message: Option<String>,
}

fn read(status: PodStatus, spec: &Spec) -> Stage {
    let state = status
        .ephemeral_container_statuses
        .into_iter()
        .find(|container| container.name == spec.container)
        .map(|container| container.state)
        .unwrap_or_default();
    if state.running.is_some() {
        return Stage::Running;
    }
    let ended = state.terminated.is_some();
    let Why { reason, message } = state.terminated.or(state.waiting).unwrap_or_default();
    match message {
        Some(message) if no_executable(&message) => Stage::Over(ShellEnd::NoShell { message }),
        message if ended => {
            let said = [reason, message].into_iter().flatten();
            over(IpcError::new(
                ErrorCode::DebugContainerEnded,
                said.fold(
                    "The debug container ended before Twigo could use it".to_owned(),
                    |all, word| format!("{all}: {word}"),
                ),
            ))
        }
        _ if matches!(status.phase.as_deref(), Some("Succeeded" | "Failed")) => {
            over(IpcError::new(
                ErrorCode::ShellPodNotRunning,
                format!("Pod {} has finished", spec.pod),
            ))
        }
        message => Stage::Waiting { reason, message },
    }
}
