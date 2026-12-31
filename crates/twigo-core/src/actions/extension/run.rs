//! Sends the writes that a plan showed, and follows what they were written to
//! until the extension says how it ended.

use std::collections::{BTreeMap, HashMap};
use std::future::ready;
use std::iter;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};

use futures::StreamExt;
use futures::future::join_all;
use futures::stream;
use serde_json::Value;
use tokio::sync::Semaphore;
use twigo_cache::hub::Hub;
use twigo_extension::{Progress as Going, UNSORTED, Unwritten};
use twigo_ipc::{ActionWrites, ErrorCode, IpcError};
use twigo_kube::client::Clients;

use super::super::{
    AsOf, Check, Found, Target, counted, find, get, kind_words, same, sentence, write_as_of,
};
use super::{AT_ONCE, Act, Each, Goes, kept_changing, not_taken, replaced, strictly};
use crate::bus::{Finished, Progress, RunCx};

/// Taken for each look at how a followed object goes: all are followed at
/// once, and nothing bounds the memory that one look takes.
pub(super) static LOOKS: Semaphore = Semaphore::const_new(AT_ONCE);

pub(super) struct Run {
    pub hub: Hub,
    pub act: Arc<Act>,
    pub goes: Goes,
    /// `widget web`, `3 widgets`.
    pub what: String,
    pub each: Vec<Each>,
}

/// A write the server took.
struct Sent<'a> {
    each: &'a Each,
    /// The object it was computed from.
    object: Arc<Value>,
    /// The object it changed or made, as the server answered.
    answer: Arc<Value>,
}

/// How an object that was written to goes on.
enum State {
    /// As the extension says, where it says anything.
    Under(Option<String>),
    /// The extension cannot say how it goes, which ends nothing.
    Untold(String),
    Finished,
    Badly(IpcError),
    /// Twigo cannot read it any more.
    Unseen,
}

impl Run {
    pub(super) async fn run(self, cx: RunCx) -> Result<Finished, IpcError> {
        let clients = cx.clients(self.goes.nothing()).await?;
        let (taken, mut failed) = self.send_all(&clients, &cx.progress).await;
        let wrote = self.wrote(taken.len(), taken.first());
        if taken.len() + failed.len() < self.each.len() {
            return Ok(self.stopped(&format!("; it {wrote}"), &failed));
        }
        if taken.is_empty() || !self.act.action().follows() {
            return self.finished(wrote, &failed);
        }
        let told = Told {
            run: &self,
            progress: &cx.progress,
            states: Mutex::new(taken.iter().map(|_| State::Under(None)).collect()),
            said: Mutex::default(),
        };
        let following = taken.iter().enumerate().map(|(at, sent)| {
            let (run, told, clients) = (&self, &told, &clients);
            async move {
                run.follow(clients, sent, |state| told.hear(at, state))
                    .await
            }
        });
        let stopped = tokio::select! {
            _ = join_all(following) => false,
            () = cx.progress.stopped() => true,
        };
        let states = told
            .states
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        let (mut finished, mut unseen, mut left) = (0, 0, 0);
        for (sent, state) in taken.iter().zip(states) {
            match state {
                State::Finished => finished += 1,
                State::Unseen => unseen += 1,
                State::Badly(error) => failed.push((sent.each, error)),
                State::Under(_) | State::Untold(_) => left += 1,
            }
        }
        if stopped {
            let left = match self.each.len() {
                1 => self.named(1, taken.first()),
                _ => counted(left, &self.noun()),
            };
            return Ok(self.stopped(&format!(" following {left}; what was sent stands"), &failed));
        }
        let only = taken.first();
        let text = match (self.each.len(), unseen) {
            (1, 1) => format!(
                "{} {}; Twigo cannot follow it",
                self.sent(),
                self.named(1, only)
            ),
            (_, 0) => format!("{} finished", self.named(finished, only)),
            _ => format!(
                "{} finished; Twigo cannot follow {unseen} that it {}",
                self.named(finished, only),
                self.sent()
            ),
        };
        self.finished(text, &failed)
    }

    /// `changed`.
    fn sent(&self) -> &'static str {
        match self.goes {
            Goes::Patch { .. } => "changed",
            Goes::Create(_) => "created",
        }
    }

    /// What the server took, as [`Run::named`] names it: `changed 2 of 3
    /// widgets`.
    fn wrote(&self, count: usize, only: Option<&Sent<'_>>) -> String {
        format!("{} {}", self.sent(), self.named(count, only))
    }

    /// The words of the kind it writes: `widget`.
    fn noun(&self) -> String {
        match &self.act.action().writes {
            ActionWrites::Object | ActionWrites::Status => self.act.words(),
            ActionWrites::Create { kind, .. } => kind_words(kind),
        }
    }

    /// `count` of what it writes, by its name where it is one write, which is
    /// `only`: `widget web`, `2 of 3 widgets`.
    fn named(&self, count: usize, only: Option<&Sent<'_>>) -> String {
        let noun = self.noun();
        match (self.each.len(), only) {
            (1, Some(sent)) => {
                let name = sent.answer["metadata"]["name"].as_str();
                format!("{noun} {}", name.unwrap_or_default())
            }
            (total, _) if count == total => counted(total, &noun),
            (total, _) => format!("{count} of {}", counted(total, &noun)),
        }
    }

    /// The end of a run that was stopped, which `told` goes on to say.
    fn stopped(&self, told: &str, failed: &[(&Each, IpcError)]) -> Finished {
        Finished::Stopped {
            text: format!("{}: stopped{told}", self.act.title()),
            failed: (failed.iter())
                .map(|(each, error)| named(each, error))
                .collect(),
        }
    }

    /// The end of the run, which `told` says, with each failure where there
    /// are several objects, and the failure alone where there is one.
    fn finished(&self, told: String, failed: &[(&Each, IpcError)]) -> Result<Finished, IpcError> {
        let told = format!("{}: {told}", self.act.title());
        match failed {
            [] => Ok(Finished::Done(told)),
            [(_, error)] if self.each.len() == 1 => Err(error.clone()),
            [(_, first), ..] => Err(IpcError::new(
                first.code,
                failed.iter().fold(told, |told, (each, error)| {
                    format!("{told}; {}", named(each, error).message)
                }),
            )),
        }
    }

    /// Sends the plan's writes, and of several tells after each answer how far
    /// it has come: those the server took, and those that failed, both in the
    /// plan's order. A stop keeps back what has not gone out, which is in
    /// neither, and lets the rest answer, so the run knows what stands.
    async fn send_all<'a>(
        &'a self,
        clients: &Clients,
        progress: &Progress,
    ) -> (Vec<Sent<'a>>, Vec<(&'a Each, IpcError)>) {
        let mut rest = self.each.iter().enumerate();
        let sends = iter::from_fn(|| {
            let (at, each) = rest.next().filter(|_| !progress.stopping())?;
            Some(async move { Some((at, self.send(clients, progress, each).await?)) })
        });
        let mut answers = stream::iter(sends)
            .buffer_unordered(AT_ONCE)
            .filter_map(ready);
        let (mut taken, mut failed) = (BTreeMap::new(), BTreeMap::new());
        while taken.len() + failed.len() < self.each.len() {
            if self.each.len() > 1 {
                let title = self.act.title();
                let wrote = self.wrote(taken.len(), None);
                progress.sending(match failed.len() {
                    0 => format!("{title}: {wrote}"),
                    failed => format!("{title}: {wrote}; {failed} failed"),
                });
            }
            match answers.next().await {
                Some((at, Ok(sent))) => {
                    taken.insert(at, sent);
                }
                Some((at, Err(error))) => {
                    failed.insert(at, (&self.each[at], error));
                }
                None => break,
            }
        }
        (
            taken.into_values().collect(),
            failed.into_values().collect(),
        )
    }

    /// Sends the plan's write for one object; none where a stop kept it from
    /// going out, whatever came of its read.
    async fn send<'a>(
        &self,
        clients: &Clients,
        progress: &Progress,
        each: &'a Each,
    ) -> Option<Result<Sent<'a>, IpcError>> {
        let went = AtomicBool::new(false);
        let goes = || {
            let goes = !progress.stopping();
            went.fetch_or(goes, Relaxed);
            goes
        };
        match self.write(clients, each, goes).await {
            Err(_) if progress.stopping() && !went.load(Relaxed) => None,
            sent => sent.transpose(),
        }
    }

    /// Writes one object as of a read of it that comes to the plan's write;
    /// none where `goes`, asked right before each try, holds it back.
    async fn write<'a>(
        &self,
        clients: &Clients,
        each: &'a Each,
        goes: impl Fn() -> bool,
    ) -> Result<Option<Sent<'a>>, IpcError> {
        let (answer, object) = match self.goes {
            Goes::Patch { .. } => {
                let path = strictly(&each.path, false);
                let written = write_as_of(
                    clients,
                    &each.target.path,
                    &path,
                    super::MERGE_PATCH,
                    &each.body,
                    async |object| {
                        let object = self.held(each, object).await?;
                        Ok(match goes() {
                            true => Check::Write(object),
                            false => Check::End(()),
                        })
                    },
                    kept_changing(&each.what),
                );
                match written.await? {
                    AsOf::Written { answer, kept } => (answer, kept),
                    AsOf::Ended(()) => return Ok(None),
                }
            }
            Goes::Create(_) => {
                let object = self.held(each, get(clients, &each.target.path).await?);
                let object = object.await?;
                if !goes() {
                    return Ok(None);
                }
                let answer = clients.api.request(each.request(false, &each.body)).await;
                let refused = |error| not_taken(self.act.title(), &error);
                (answer.map_err(refused)?, object)
            }
        };
        Ok(Some(Sent {
            each,
            object,
            answer: Arc::new(answer),
        }))
    }

    /// The object as the run read it, refused where it is not the plan's, or
    /// where the action would not write now what the plan showed, over what it
    /// showed.
    async fn held(&self, each: &Each, object: Value) -> Result<Arc<Value>, IpcError> {
        let nothing = self.goes.nothing();
        same(&object, &each.uid, &each.what, nothing)?;
        let object = Arc::new(object);
        let planned = &each.write;
        let why = match self.act.write(&object, &each.lists).await {
            Ok(write) if !write.is_as(planned) => {
                if object["metadata"]["resourceVersion"] == each.version {
                    let title = &self.act.kind.extension_title;
                    return Err(IpcError::new(
                        ErrorCode::ExtensionsFailed,
                        format!(
                            "The {title} extension failed on {}, so Twigo {nothing}: what it writes {UNSORTED}",
                            each.what
                        ),
                    ));
                }
                "the write would be another now".to_owned()
            }
            Ok(write) if replaced(&object, &write.body) != each.replaced => {
                "what the write replaces is another now".to_owned()
            }
            Ok(_) => return Ok(object),
            Err(Unwritten::NotOffered) => "the action is not offered for it now".to_owned(),
            Err(why) => self.act.unwritten("it", &why).message,
        };
        Err(IpcError::new(
            ErrorCode::ActionObjectChanged,
            format!(
                "{} changed since Twigo asked, so it {nothing}: {why}",
                sentence(&each.what)
            ),
        ))
    }

    /// Follows what was written to until the extension says how it ended,
    /// telling `tell` how it goes. What the server answered is looked at first,
    /// and then only what is as new: a list the hub holds already may be older
    /// than the write.
    async fn follow(&self, clients: &Clients, sent: &Sent<'_>, tell: impl Fn(State)) {
        let Some(target) = self.followed(sent) else {
            return tell(State::Unseen);
        };
        let metadata = |field: &str| sent.answer["metadata"][field].as_str().unwrap_or_default();
        let (uid, written) = (metadata("uid"), metadata("resourceVersion"));
        if self.look(sent, Arc::clone(&sent.answer), &tell).await {
            return;
        }
        let followed = self.hub.object(
            &target.context,
            target.resource.clone(),
            target.namespace.clone(),
            &target.name,
        );
        let Ok(mut followed) = followed else {
            return tell(State::Unseen);
        };
        if followed.whole().await.is_err() {
            return tell(State::Unseen);
        }
        let (mut reached, mut last) = (false, written.to_owned());
        loop {
            // First, since a list that starts over stops being whole before its rows go.
            let held = followed.items();
            if !followed.listed_in(clients.cluster()) {
                return tell(State::Unseen);
            }
            let now = held
                .iter()
                .find(|object| object.meta.uid.as_deref() == Some(uid));
            if let Some(now) = now {
                let version = &*now.meta.resource_version;
                reached = reached || is_since(version, written);
                if reached && last != version {
                    version.clone_into(&mut last);
                    let json = now.json.clone();
                    let read = twigo_panic::blocking(move || serde_json::from_str(json.get()));
                    let Ok(now) = read.await else {
                        return tell(State::Unseen);
                    };
                    if self.look(sent, Arc::new(now), &tell).await {
                        return;
                    }
                }
            } else {
                match find(clients, &target.path).await {
                    Ok(Found::Object(now)) if now["metadata"]["uid"] == uid => {}
                    Ok(_) => {
                        let gone = "it is gone, so Twigo cannot tell how it ended";
                        return tell(self.badly(ErrorCode::TargetGone, gone));
                    }
                    Err(_) => return tell(State::Unseen),
                }
            }
            followed.changed().await;
        }
    }

    /// The object to follow: the one that was changed or made.
    fn followed(&self, sent: &Sent<'_>) -> Option<Target> {
        let planned = &sent.each.target;
        let Goes::Create(resource) = &self.goes else {
            return Some(planned.clone());
        };
        let metadata = &sent.answer["metadata"];
        Target::in_context(
            planned.context.clone(),
            resource.clone(),
            metadata["namespace"].as_str().map(str::to_owned),
            metadata["name"].as_str()?.to_owned(),
        )
        .ok()
    }

    /// Asks the extension how it goes by the followed object as it is `now`,
    /// and whether that is how it ended.
    async fn look(&self, sent: &Sent<'_>, now: Arc<Value>, tell: &impl Fn(State)) -> bool {
        let (act, object) = (Arc::clone(&self.act), Arc::clone(&sent.object));
        let write = Arc::clone(&sent.each.write);
        let creates = matches!(self.goes, Goes::Create(_));
        let turn = LOOKS.acquire().await.expect("nothing closes it");
        let going = twigo_panic::blocking(move || {
            let _turn = turn;
            // No follow reads one, since they stay as the plan read them.
            let lists = HashMap::new();
            let (object, created) = if creates {
                (&object, Some(&*now))
            } else {
                (&now, None)
            };
            let sight = act.sight(object, &lists);
            act.kind.progress(act.action(), &sight, &write, created)
        })
        .await;
        let (state, ended) = match going {
            Ok(Going::Running(text)) => (State::Under(text), false),
            Ok(Going::Done) => (State::Finished, true),
            Ok(Going::Failed(text)) => (self.badly(ErrorCode::ActionEndedBadly, &text), true),
            Err(faults) => (
                State::Untold(self.act.failed("how it goes", &faults)),
                false,
            ),
        };
        tell(state);
        ended
    }

    /// The end of one that went wrong, said of the one object: of several, the
    /// end of the run names it.
    fn badly(&self, code: ErrorCode, why: &str) -> State {
        State::Badly(IpcError::new(
            code,
            match self.each.len() {
                1 => self.said(why),
                _ => why.to_owned(),
            },
        ))
    }

    /// `Sync: widget web: 1 of 2`, so that two runs at once tell apart.
    fn said(&self, text: &str) -> String {
        format!("{}: {}: {text}", self.act.title(), self.what)
    }
}

/// A failure that names its object, as one about the object itself does already.
fn named(each: &Each, error: &IpcError) -> IpcError {
    match error.code {
        ErrorCode::ActionObjectChanged | ErrorCode::ActionKeptChanging => error.clone(),
        code => IpcError::new(code, format!("{}: {}", each.what, error.message)),
    }
}

/// Whether an object of this resourceVersion holds the write that left it at
/// `written`: those of one resource are numbers that grow
/// ([`CompareResourceVersion`](https://github.com/kubernetes/apimachinery/blob/v0.37.3/pkg/util/resourceversion/resourceversion.go#L34-L70)),
/// and where a server makes others only the write's own says so.
pub(super) fn is_since(version: &str, written: &str) -> bool {
    match (version.parse::<u64>(), written.parse::<u64>()) {
        (Ok(version), Ok(written)) => version >= written,
        _ => version == written,
    }
}

/// What the window hears while a run follows: what the extension says of the
/// one object, or how many of several go on.
struct Told<'a> {
    run: &'a Run,
    progress: &'a Progress,
    states: Mutex<Vec<State>>,
    said: Mutex<String>,
}

impl Told<'_> {
    fn hear(&self, at: usize, state: State) {
        let mut states = self.states.lock().unwrap_or_else(PoisonError::into_inner);
        states[at] = state;
        let Some(text) = self.text(&states) else {
            return;
        };
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        if *said != text {
            self.progress.running(text.clone());
            *said = text;
        }
    }

    fn text(&self, states: &[State]) -> Option<String> {
        let run = self.run;
        let title = run.act.title();
        if run.each.len() == 1 {
            return match &states[0] {
                State::Under(Some(text)) => Some(run.said(text)),
                State::Untold(text) => Some(text.clone()),
                State::Under(None) => Some(format!("{title}: {}", run.what)),
                State::Finished | State::Badly(_) | State::Unseen => None,
            };
        }
        let left = states
            .iter()
            .filter(|state| matches!(state, State::Under(_) | State::Untold(_)))
            .count();
        let untold = states.iter().find_map(|state| match state {
            State::Untold(text) => Some(format!("; {text}")),
            _ => None,
        });
        (left > 0).then(|| {
            format!(
                "{title}: {left} of {} under way{}",
                counted(run.each.len(), &run.noun()),
                untold.unwrap_or_default()
            )
        })
    }
}
