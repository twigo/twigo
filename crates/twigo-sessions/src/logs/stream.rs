//! A stream per pod's container: its log through the cluster's HTTP/2
//! client in the class of followed logs (ARCHITECTURE 3.2), reopened from
//! its latest line's second when the server ends it while the container
//! runs, its body breaks or its connection is retired, then each next
//! instance of the container, with an `Ended` entry between them.
//!
//! Which instance the kubelet reads follows the pod's status, as its
//! `validateContainerLogStatus` picks one (kubernetes v1.37.0,
//! `pkg/kubelet/kubelet_pods.go`): the running one, else the one that
//! ended last. It reads its own status, which the API server's follows a
//! moment later, so a reopened read may get a later instance's log, and
//! then the rest of the old one is the previous instance.

mod resume;
mod status;

use std::sync::Arc;

use backon::ExponentialBackoff;
use futures::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};
use kube::api::LogParams;
use serde_json::Value;
use tokio::sync::{mpsc, watch};
use twigo_cache::hub::{Hub, Refusal, backoff};
use twigo_ipc::{ErrorCode, IpcError, LogSource, Since, StreamState};
use twigo_kube::client::{Clients, Waiting};
use twigo_kube::errors::{Class, classify};

use crate::logs::buffer::{Kind, Origin};
use crate::logs::level::level;
use crate::logs::{line, now};

use resume::{Admit, ReadFrom, Resume};
pub use status::readable;
use status::{Status, restarts};

/// What a stream tells its session.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A line at its time, or an instance's end at a time after its last
    /// line.
    Entry {
        at: i64,
        kind: Kind,
    },
    State(StreamState),
    /// When the kubelet starts the instance of the last `Ended` again,
    /// which it tells only once its back-off's waiting state shows.
    Restarts {
        restarting: String,
    },
}

/// Where a stream tells its session what it has to say, through a channel
/// that holds as many events as the session has not taken: a stream that
/// told more waits, and with it its read.
pub struct Events {
    id: u64,
    sender: mpsc::Sender<(u64, Event)>,
}

impl Events {
    pub fn new(id: u64, sender: mpsc::Sender<(u64, Event)>) -> Self {
        Self { id, sender }
    }

    pub async fn send(&self, event: Event) {
        self.room().await.send(event);
    }

    /// Waits for room for one event, so that the line a stream took off its
    /// read is counted and sent, or left for a read that starts again.
    async fn room(&self) -> Room<'_> {
        Room {
            id: self.id,
            permit: self.sender.reserve().await.ok(),
        }
    }
}

/// Room for one event, none once the session has ended and its streams
/// with it.
struct Room<'a> {
    id: u64,
    permit: Option<mpsc::Permit<'a, (u64, Event)>>,
}

impl Room<'_> {
    fn send(self, event: Event) {
        if let Some(permit) = self.permit {
            permit.send((self.id, event));
        }
    }
}

/// The most bytes of a line a stream keeps, its time included: the kubelet
/// joins the pieces a container runtime splits a line into, and cuts none.
const LINE: usize = 64 << 10;

/// Where a stream reads.
#[derive(Clone)]
pub struct Stream {
    hub: Hub,
    context: String,
    namespace: String,
    /// The pod and container, which its entries carry.
    origin: Arc<Origin>,
    since: Since,
    previous: bool,
}

impl Stream {
    pub fn new(
        hub: Hub,
        context: &str,
        namespace: &str,
        origin: Arc<Origin>,
        source: &LogSource,
    ) -> Self {
        Self {
            hub,
            context: context.to_owned(),
            namespace: namespace.to_owned(),
            origin,
            since: source.since,
            previous: source.previous,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Read {
    /// `same` when it rereads the instance read before.
    Follow { same: bool },
    /// The kubelet's previous instance, to its end.
    Previous,
    /// The rest of the instance the resume's lines may have come from, as
    /// the kubelet's previous one.
    Rest,
}

/// How a read ended.
enum Outcome {
    /// The server ended the log, or a rest reached the later instance's
    /// first line; `fresh` if it sent lines this read had not had.
    Ended {
        fresh: bool,
    },
    /// The connection was retired or its clients abandoned under it.
    Cut,
    /// A reread of the instance read before got a log without the lines it
    /// had, whose first line came at `at`, or that ended before them: a
    /// later instance's, as the kubelet's status had moved on before the
    /// one the stream was told of, or its own rotated; or a rest ended
    /// before it gave the latest line read, so those were a later
    /// instance's.
    Moved {
        at: Option<i64>,
    },
    /// The body broke, which says nothing of the instance.
    Broken,
    Failed {
        error: IpcError,
        class: Class,
    },
    /// The kubelet could not read the instance's log and said why in the
    /// body, after the zero-byte write that sends its headers
    /// (`GetKubeletContainerLogs`, kubernetes v1.37.0), as when it has
    /// removed the container already.
    Unreadable(IpcError),
}

/// What the rest of an old instance's log held of the lines read.
enum Rest {
    /// The latest of them, or lines after it, so they were its.
    Found,
    /// None of them, as it ended before their latest: they were a later
    /// instance's.
    Lacked,
    /// It was not read, which says nothing of them.
    GaveUp,
}

/// What the reads of the instance under way got of its log.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Got {
    /// None of it, as while no read got through.
    Nothing,
    /// It up to a cut or a broken body, which left the rest unread.
    Cut,
    /// It as far as the server gave it.
    Read,
}

/// The instance a follow's reads started on, as the status named it.
struct Reading {
    id: String,
    got: Got,
    /// Its last reread got a log without what came, as after a rotation,
    /// so the next reads it on as it is.
    rotated: bool,
    /// Its own last line, once the kubelet gave its rest as the previous
    /// instance while the status still named it: the lines read since are
    /// a later instance's.
    own_last: Option<i64>,
}

impl Reading {
    fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            got: Got::Nothing,
            rotated: false,
            own_last: None,
        }
    }

    /// Where its `Ended` stands: after its own last line, else after the
    /// latest one read.
    fn last(&self, resume: &Resume) -> Option<i64> {
        self.own_last.or_else(|| resume.last_at())
    }
}

/// The last instance a follow was done with: read to its end, or ended
/// by [`Reader::finish`] once the status named another instance, or none,
/// with or without an `Ended`.
struct Done {
    id: String,
    /// Its `Ended` said its next start.
    told: bool,
    /// The kubelet's error, that it could not read it.
    unreadable: Option<IpcError>,
}

impl Done {
    /// Tells the stream's state while the status names this instance: the
    /// kubelet's error if it could not read it, else Ended once the
    /// container runs no more, else Waiting, with its next start once its
    /// back-off says it; whether the container runs again.
    async fn tell(
        &mut self,
        status: &Status<'_>,
        pod: &Value,
        container: &str,
        events: &Events,
    ) -> bool {
        let terminated = status.termination(&self.id);
        let exit_code = terminated.and_then(|ended| ended["exitCode"].as_i64());
        let error = self
            .unreadable
            .clone()
            .map(|error| StreamState::Error { error });
        if !restarts(pod, container, exit_code) {
            events
                .send(Event::State(error.unwrap_or(StreamState::Ended)))
                .await;
            return false;
        }
        if !self.told
            && let Some(terminated) = terminated
            && let Some(restarting) =
                status.restarting(terminated["finishedAt"].as_str().unwrap_or_default())
        {
            events.send(Event::Restarts { restarting }).await;
            self.told = true;
        }
        events
            .send(Event::State(error.unwrap_or(StreamState::Waiting {
                reason: status.waiting(),
            })))
            .await;
        true
    }
}

/// Reads the container's log, as the pod it is told of says, until it has
/// nothing more to read; once `pod` closes, as when the pod left, it makes
/// no new read, so it ends as soon as the read under way does, with the
/// Ended of an instance a cut left unread when the status says it ended.
pub async fn run(stream: Stream, mut pod: watch::Receiver<Arc<Value>>, events: &Events) {
    let mut reader = Reader {
        stream,
        backoff: backoff(),
        resume: Resume::default(),
        refusal: Refusal::default(),
    };
    if reader.stream.previous {
        reader.previous(&mut pod, events).await;
    } else {
        reader.follow(&mut pod, events).await;
    }
}

struct Reader {
    stream: Stream,
    backoff: ExponentialBackoff,
    resume: Resume,
    refusal: Refusal,
}

impl Reader {
    async fn follow(&mut self, pod: &mut watch::Receiver<Arc<Value>>, events: &Events) {
        // Where a read starts while the resume holds no line.
        let mut from = ReadFrom::source(self.stream.since);
        let mut reading: Option<Reading> = None;
        let mut done: Option<Done> = None;
        loop {
            let current = Arc::clone(&pod.borrow_and_update());
            let status = Status::of(&current, &self.stream.origin.container);
            let instance = status.as_ref().and_then(Status::current).map(|(id, _)| id);
            if let Some(old) = reading.take_if(|reading| instance != Some(reading.id.as_str())) {
                done = Some(self.finish(old, status.as_ref(), from, pod, events).await);
                from = ReadFrom::Start;
                continue;
            }
            let Some(id) = instance else {
                events
                    .send(Event::State(StreamState::Waiting {
                        reason: status.as_ref().and_then(Status::waiting),
                    }))
                    .await;
                if pod.changed().await.is_err() {
                    return;
                }
                continue;
            };
            if let Some(done) = done.as_mut().filter(|done| done.id == id) {
                let status = status.expect("its instance came from it");
                if !done
                    .tell(&status, &current, &self.stream.origin.container, events)
                    .await
                    || pod.changed().await.is_err()
                {
                    return;
                }
                continue;
            }
            if gone(pod) {
                // Its reads got its log, whole or in part, and no new read
                // comes, so its end, once the status says it, follows them.
                if let Some(reading) = &reading
                    && reading.got != Got::Nothing
                    && let Some(status) = &status
                    && let Some(terminated) = status.termination(id)
                {
                    self.end(terminated, status, reading.last(&self.resume), events)
                        .await;
                }
                return;
            }
            // A reread of the instance checks that the kubelet still reads
            // it, unless the last found it did not and the status still
            // says it runs, as after its log was rotated, or the kubelet
            // gave its rest as the previous instance already.
            let same = reading.as_mut().is_some_and(|reading| {
                !std::mem::take(&mut reading.rotated) && reading.own_last.is_none()
            });
            reading.get_or_insert_with(|| Reading::new(id));
            let origin = Arc::clone(&self.stream.origin);
            let outcome = tokio::select! {
                outcome = self.read(Read::Follow { same }, from, None, events) => outcome,
                () = moved_off(pod, &origin.container, id) => Outcome::Cut,
            };
            if let Outcome::Ended { .. } | Outcome::Unreadable(_) = &outcome {
                let current = Arc::clone(&pod.borrow_and_update());
                let status = Status::of(&current, &self.stream.origin.container);
                if let Some(status) = &status
                    && let Some(terminated) = status.termination(id)
                {
                    let unreadable = match outcome {
                        Outcome::Unreadable(error) => {
                            events
                                .send(Event::State(StreamState::Error {
                                    error: error.clone(),
                                }))
                                .await;
                            Some(error)
                        }
                        _ => None,
                    };
                    let read = reading.take().expect("a read started on it");
                    let told = self
                        .end(terminated, status, read.last(&self.resume), events)
                        .await;
                    done = Some(Done {
                        id: read.id,
                        told,
                        unreadable,
                    });
                    from = ReadFrom::Start;
                    continue;
                }
            }
            let read = reading.as_mut().expect("a read started on it");
            match outcome {
                Outcome::Cut => read.got = Got::Cut,
                Outcome::Broken => {
                    read.got = Got::Cut;
                    self.pause(pod).await;
                }
                Outcome::Moved { at } => {
                    let rest = self.rest(id, from, at, pod, events).await;
                    read.got = Got::Read;
                    // The kubelet's previous instance held what came, so it
                    // reads a later one; else the log was rotated, and the
                    // previous instance is an older one, or none.
                    if let Rest::Found = rest {
                        read.own_last = self.resume.last_at();
                    } else {
                        read.rotated = true;
                    }
                    self.pause(pod).await;
                }
                Outcome::Ended { fresh } => {
                    // The status may not say yet that it ended; or the
                    // server ended the log of one that runs.
                    read.got = Got::Read;
                    if fresh {
                        self.backoff = backoff();
                    }
                    self.pause(pod).await;
                }
                Outcome::Failed { error, .. } | Outcome::Unreadable(error) => {
                    events
                        .send(Event::State(StreamState::Error { error }))
                        .await;
                    self.pause(pod).await;
                }
            }
        }
    }

    /// Ends the instance a follow read once the status names another, or
    /// none: after its rest, when a cut left it unread and the kubelet now
    /// reads it as the previous instance, with its `Ended` once the status
    /// says it ended.
    async fn finish(
        &mut self,
        old: Reading,
        status: Option<&Status<'_>>,
        from: ReadFrom,
        pod: &mut watch::Receiver<Arc<Value>>,
        events: &Events,
    ) -> Done {
        let mut told = false;
        if let Some(status) = status {
            // It ended and the next began while its read was cut: the
            // kubelet reads its rest as the previous instance.
            let rest = if old.got == Got::Cut
                && old.own_last.is_none()
                && status.previous() == Some(old.id.as_str())
            {
                Some(self.rest(&old.id, from, None, pod, events).await)
            } else {
                None
            };
            // A log that holds none of the lines read says they were a
            // later instance's, read on a stale status, so its Ended stands
            // at its finish alone; one not read says nothing of them.
            let last = match rest {
                Some(Rest::Lacked) => None,
                _ => old.last(&self.resume),
            };
            if let Some(terminated) = status.termination(&old.id) {
                told = self.end(terminated, status, last, events).await;
            }
        }
        Done {
            id: old.id,
            told,
            unreadable: None,
        }
    }

    /// Reads the rest of the instance `old` a read left, which the kubelet
    /// reads as the previous one once a later one runs, from `from` while
    /// the resume holds no line, up to `before`, the time of the later
    /// one's first line, and tries again while the cluster cannot be
    /// reached or takes no credential and the status names `old`, but not
    /// once the pod's channel closed. The lines it holds back, before the latest one read, it
    /// neither sends nor counts, so a rest that holds none of the lines
    /// read, or that it gives up, leaves the resume to the instance they
    /// came from.
    async fn rest(
        &mut self,
        old: &str,
        from: ReadFrom,
        before: Option<i64>,
        pod: &mut watch::Receiver<Arc<Value>>,
        events: &Events,
    ) -> Rest {
        loop {
            if gone(pod) {
                return Rest::GaveUp;
            }
            match self.read(Read::Rest, from, before, events).await {
                Outcome::Ended { .. } => return Rest::Found,
                Outcome::Moved { .. } => return Rest::Lacked,
                Outcome::Cut => {}
                Outcome::Broken => {
                    self.pause(pod).await;
                }
                // The kubelet's 400, that it has no previous instance, is
                // final.
                Outcome::Failed {
                    error,
                    class: Class::Transient | Class::Credential { .. },
                } => {
                    events
                        .send(Event::State(StreamState::Error { error }))
                        .await;
                    self.pause(pod).await;
                    let current = Arc::clone(&pod.borrow_and_update());
                    let status = Status::of(&current, &self.stream.origin.container);
                    if !status.is_some_and(|status| status.names(old)) {
                        return Rest::GaveUp;
                    }
                }
                _ => return Rest::GaveUp,
            }
        }
    }

    /// Reads the container's previous instance to its end.
    async fn previous(&mut self, pod: &mut watch::Receiver<Arc<Value>>, events: &Events) {
        let from = ReadFrom::source(self.stream.since);
        // The instance whose read a cut or a broken body left unfinished,
        // whose end the stream gives once its pod left, though the status
        // may name a later one as the previous by then; a reread of
        // another gets a log without its lines, and ends as moved.
        let mut unfinished: Option<String> = None;
        loop {
            let current = Arc::clone(&pod.borrow_and_update());
            let status = Status::of(&current, &self.stream.origin.container);
            let Some(id) = status.as_ref().and_then(Status::previous) else {
                events
                    .send(Event::State(StreamState::Error {
                        error: IpcError::new(
                            ErrorCode::LogsNoPrevious,
                            format!("{} has no previous instance", self.stream.origin.container),
                        ),
                    }))
                    .await;
                return;
            };
            if gone(pod) {
                if let Some(read) = &unfinished
                    && let Some(status) = &status
                    && let Some(terminated) = status.termination(read)
                {
                    self.end(terminated, status, self.resume.last_at(), events)
                        .await;
                }
                return;
            }
            let id = id.to_owned();
            match self.read(Read::Previous, from, None, events).await {
                Outcome::Cut => {
                    unfinished.get_or_insert(id);
                }
                Outcome::Broken => {
                    unfinished.get_or_insert(id);
                    self.pause(pod).await;
                }
                // It restarted meanwhile, so the instance read is no
                // longer the one the kubelet reads as the previous.
                Outcome::Moved { .. } => {
                    events.send(Event::State(StreamState::Ended)).await;
                    return;
                }
                outcome @ (Outcome::Ended { .. } | Outcome::Unreadable(_)) => {
                    let current = Arc::clone(&pod.borrow_and_update());
                    let status = Status::of(&current, &self.stream.origin.container);
                    if let Some(status) = &status
                        && let Some(terminated) = status.termination(&id)
                    {
                        self.end(terminated, status, self.resume.last_at(), events)
                            .await;
                    }
                    events
                        .send(Event::State(match outcome {
                            Outcome::Unreadable(error) => StreamState::Error { error },
                            _ => StreamState::Ended,
                        }))
                        .await;
                    return;
                }
                Outcome::Failed { error, .. } => {
                    events
                        .send(Event::State(StreamState::Error { error }))
                        .await;
                    self.pause(pod).await;
                }
            }
        }
    }

    /// Waits for the pod to change, or the backoff; after a read refused for
    /// its credential, as [`Refusal`] says and through the pod's changes, none
    /// of which brings another. Not at all once the pod's channel has closed,
    /// which the read loops then find gone.
    async fn pause(&mut self, pod: &mut watch::Receiver<Arc<Value>>) {
        if self.refusal.waits() {
            tokio::select! {
                () = self.refusal.wait() => {}
                () = left(pod) => {}
            }
            return;
        }
        let delay = self
            .backoff
            .next()
            .expect("the backoff has no maximum of attempts");
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            _ = pod.changed() => {}
        }
    }

    /// Reads the log from `from` while the resume holds no line, else
    /// from the latest line's second, to its end or up to a line at or
    /// after `before`.
    async fn read(
        &mut self,
        kind: Read,
        from: ReadFrom,
        before: Option<i64>,
        events: &Events,
    ) -> Outcome {
        let from = self.resume.start(kind, from);
        events.send(Event::State(StreamState::Connecting)).await;
        let clients = match self.stream.hub.clients(&self.stream.context).await {
            Ok(clients) => clients,
            Err(cause) => {
                let class = cause.class();
                let error = cause.into_error();
                return Outcome::Failed { error, class };
            }
        };
        let tried = self.refusal.next(&clients);
        let outcome = tokio::select! {
            biased;
            () = clients.connections().abandoned() => Outcome::Cut,
            outcome = self.read_over(&tried.clients, kind, from, before, events) => outcome,
        };
        let Outcome::Failed { error, class } = outcome else {
            return outcome;
        };
        let error = self.refusal.failed(tried, class, error);
        Outcome::Failed { error, class }
    }

    async fn read_over(
        &mut self,
        clients: &Clients,
        kind: Read,
        from: ReadFrom,
        before: Option<i64>,
        events: &Events,
    ) -> Outcome {
        let mut params = LogParams {
            container: Some(self.stream.origin.container.to_string()),
            follow: matches!(kind, Read::Follow { .. }),
            previous: !matches!(kind, Read::Follow { .. }),
            timestamps: true,
            ..LogParams::default()
        };
        match from {
            ReadFrom::Lines(lines) => params.tail_lines = Some(i64::from(lines)),
            ReadFrom::Start => {}
            ReadFrom::Time(at) => {
                params.since_time = jiff::Timestamp::from_nanosecond(i128::from(at)).ok();
            }
        }
        let path = format!("/api/v1/namespaces/{}/pods", self.stream.namespace);
        let mut request =
            match kube::core::Request::new(path).logs(&self.stream.origin.pod, &params) {
                Ok(request) => request,
                Err(error) => {
                    return Outcome::Failed {
                        error: IpcError::new(
                            ErrorCode::InternalRequest,
                            format!("could not build the log request: {error}"),
                        ),
                        class: Class::Refused,
                    };
                }
            };
        let (queued, mut waiting) = watch::channel(false);
        request.extensions_mut().insert(Waiting(Arc::new(move |is| {
            queued.send_replace(is);
        })));
        // Tells the queue's state until the request is sent, when the
        // client drops the extension.
        let queue = async {
            while waiting.changed().await.is_ok() {
                let state = if *waiting.borrow_and_update() {
                    StreamState::Queued
                } else {
                    StreamState::Connecting
                };
                events.send(Event::State(state)).await;
            }
            std::future::pending::<()>().await;
        };
        let mut queue = std::pin::pin!(queue);
        let mut retired = clients.connections().retired();
        retired.borrow_and_update();
        let opening = clients.api.request_stream(request);
        let mut opening = std::pin::pin!(opening);
        let opened = tokio::select! {
            opened = &mut opening => opened,
            () = &mut queue => unreachable!("it never ends"),
            _ = retired.changed() => return Outcome::Cut,
        };
        let lines = match opened {
            Ok(lines) => lines,
            Err(error) => {
                return Outcome::Failed {
                    error: twigo_kube::errors::request(&error),
                    class: classify(&error),
                };
            }
        };
        self.refusal = Refusal::default();
        events.send(Event::State(StreamState::Following)).await;
        let mut lines = std::pin::pin!(lines);
        let mut fresh = false;
        let mut buffer = Vec::new();
        let mut cut = false;
        loop {
            let read = tokio::select! {
                read = read_line(&mut lines, &mut buffer, &mut cut) => read,
                _ = retired.changed() => return Outcome::Cut,
            };
            match read {
                Ok(0) => break,
                Ok(_) => {}
                Err(_) => return Outcome::Broken,
            }
            let mut parsed = line::parse(&buffer);
            // With timestamps every line the container wrote has its time.
            let Some(at) = parsed.at else {
                return Outcome::Unreadable(IpcError::new(
                    ErrorCode::LogsStreamFailed,
                    parsed.text,
                ));
            };
            if before.is_some_and(|before| at >= before) {
                break;
            }
            let room = events.room().await;
            match self.resume.admit(at, &buffer) {
                Admit::New => fresh = true,
                Admit::Again | Admit::Held => continue,
                Admit::Moved => return Outcome::Moved { at: Some(at) },
            }
            let level = level(&parsed.text);
            if cut {
                parsed.text.push_str(&marker());
            }
            room.send(Event::Entry {
                at,
                kind: Kind::Line {
                    origin: Arc::clone(&self.stream.origin),
                    level,
                    text: parsed.text.into(),
                    styles: parsed.styles.into(),
                },
            });
        }
        if self.resume.lacks() {
            Outcome::Moved { at: None }
        } else {
            Outcome::Ended { fresh }
        }
    }
}

impl Reader {
    /// Sends the Ended entry of an instance whose last line came at
    /// `last`, and says whether it has its next start.
    async fn end(
        &self,
        terminated: &Value,
        status: &Status<'_>,
        last: Option<i64>,
        events: &Events,
    ) -> bool {
        let time = terminated["finishedAt"].as_str().unwrap_or_default();
        let finished = time
            .parse::<jiff::Timestamp>()
            .ok()
            .and_then(|at| i64::try_from(at.as_nanosecond()).ok());
        let at = match (finished, last) {
            (Some(finished), Some(last)) => finished.max(last),
            (finished, last) => finished.or(last).unwrap_or_else(now),
        };
        let restarting = status.restarting(time);
        let told = restarting.is_some();
        events
            .send(Event::Entry {
                at,
                kind: Kind::Ended {
                    origin: Arc::clone(&self.stream.origin),
                    time: time.into(),
                    exit_code: terminated["exitCode"]
                        .as_i64()
                        .and_then(|code| i32::try_from(code).ok()),
                    reason: terminated["reason"].as_str().map(Into::into),
                    restarting: restarting.map(Into::into),
                },
            })
            .await;
        told
    }
}

/// Reads a line into `buffer`, as far as [`LINE`] bytes of it; `cut` says
/// that it went on, and the next read drops the rest first, up to its line
/// feed.
async fn read_line(
    lines: &mut (impl AsyncBufRead + Unpin),
    buffer: &mut Vec<u8>,
    cut: &mut bool,
) -> std::io::Result<usize> {
    loop {
        buffer.clear();
        let read = (&mut *lines)
            .take(LINE as u64 + 1)
            .read_until(b'\n', buffer)
            .await?;
        let whole = read <= LINE || buffer.ends_with(b"\n");
        if !whole {
            buffer.truncate(LINE);
        }
        if !std::mem::replace(cut, !whole) {
            return Ok(read);
        }
        if read == 0 {
            *cut = false;
            return Ok(0);
        }
    }
}

fn marker() -> String {
    format!("… [line cut at {} KiB]", LINE >> 10)
}

/// Whether the pod's channel has closed, as once the pod left. A read then
/// would find no pod, or another made again under its name, since the API
/// server looks the pod up by its name before it asks the kubelet
/// (kubernetes v1.37.0, `pkg/registry/core/pod/strategy.go`,
/// `LogLocation`).
fn gone(pod: &watch::Receiver<Arc<Value>>) -> bool {
    pod.has_changed().is_err()
}

async fn left(pod: &mut watch::Receiver<Arc<Value>>) {
    while pod.changed().await.is_ok() {}
}

/// Waits until the status names another instance of the container than
/// `id`, the one a read started for; never once the pod's channel has
/// closed, so a read under way ends by itself.
async fn moved_off(pod: &mut watch::Receiver<Arc<Value>>, container: &str, id: &str) {
    while pod.changed().await.is_ok() {
        let current = pod.borrow_and_update();
        if Status::of(&current, container).is_some_and(|status| status.moved_from(id)) {
            return;
        }
    }
    std::future::pending().await
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use serde_json::json;
    use tokio::time::Instant;
    use tokio_util::task::AbortOnDropHandle;
    use twigo_cache::hub::{Connect, ConnectError, RETRY_WITHIN};
    use twigo_ipc::ErrorKind;

    use super::resume::{SECOND, second};
    use super::*;
    use crate::logs::fake::{Fake, NAMESPACE};
    use crate::logs::view::rfc3339;

    /// 2026-11-03T10:00:00Z.
    const T0: i64 = 1_793_700_000 * SECOND;

    /// A stream of `web-1`'s container `web` over the fake, and what it said.
    struct Followed {
        events: Arc<Mutex<Vec<Event>>>,
        pod: watch::Sender<Arc<Value>>,
        clients: Arc<Clients>,
        task: AbortOnDropHandle<()>,
        _taking: AbortOnDropHandle<()>,
    }

    impl Followed {
        fn new(fake: &Fake, pod: Value, previous: bool) -> Self {
            Self::since(fake, pod, Since::Start, previous)
        }

        fn since(fake: &Fake, pod: Value, since: Since, previous: bool) -> Self {
            let (hub, clients) = fake.hub();
            Self::through(hub, clients, pod, since, previous)
        }

        fn through(
            hub: Hub,
            clients: Arc<Clients>,
            pod: Value,
            since: Since,
            previous: bool,
        ) -> Self {
            let stream = over(hub, since, previous);
            let (sender, receiver) = watch::channel(Arc::new(pod));
            let events = Arc::new(Mutex::new(Vec::new()));
            let sink = Arc::clone(&events);
            let (told, mut taken) = mpsc::channel(1_024);
            let taking = AbortOnDropHandle::new(tokio::spawn(async move {
                while let Some((_, event)) = taken.recv().await {
                    sink.lock().unwrap().push(event);
                }
            }));
            let task = AbortOnDropHandle::new(tokio::spawn(async move {
                run(stream, receiver, &Events::new(1, told)).await
            }));
            Self {
                events,
                pod: sender,
                clients,
                task,
                _taking: taking,
            }
        }

        fn tell(&self, pod: Value) {
            self.pod.send_replace(Arc::new(pod));
        }

        fn cut(&self) {
            self.clients.connections().retire();
        }

        fn leave(&mut self) {
            self.pod = watch::channel(Arc::new(Value::Null)).0;
        }

        /// The lines and ends it sent, as `text` and `ended`.
        fn entries(&self) -> Vec<String> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .filter_map(|event| match event {
                    Event::Entry {
                        kind: Kind::Line { text, .. },
                        ..
                    } => Some(text.to_string()),
                    Event::Entry {
                        kind: Kind::Ended { .. },
                        ..
                    } => Some("ended".to_owned()),
                    _ => None,
                })
                .collect()
        }

        /// When its Ended entries stand.
        fn ends(&self) -> Vec<i64> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .filter_map(|event| match event {
                    Event::Entry {
                        at,
                        kind: Kind::Ended { .. },
                    } => Some(*at),
                    _ => None,
                })
                .collect()
        }

        fn finished(&self) -> bool {
            self.task.is_finished()
        }

        async fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
            let reached = async {
                while !done(self) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(600), reached)
                .await
                .unwrap_or_else(|_| panic!("{what}; it said {:?}", self.events.lock().unwrap()));
        }
    }

    fn over(hub: Hub, since: Since, previous: bool) -> Stream {
        Stream {
            hub,
            context: "kind-test".to_owned(),
            namespace: NAMESPACE.to_owned(),
            origin: Arc::new(Origin {
                pod: "web-1".into(),
                container: "web".into(),
            }),
            since,
            previous,
        }
    }

    /// `web-1` with its container `web` in `state` as `web-a`, after `last`.
    fn web(state: Value, last: Value) -> Value {
        json!({
            "metadata": { "name": "web-1" },
            "spec": { "containers": [{ "name": "web" }] },
            "status": { "phase": "Running", "containerStatuses": [
                { "name": "web", "containerID": "web-a", "state": state, "lastState": last },
            ] },
        })
    }

    fn running() -> Value {
        json!({ "running": { "startedAt": "2026-11-03T10:00:00Z" } })
    }

    fn crashed(instance: &str) -> Value {
        json!({ "terminated": { "containerID": instance, "exitCode": 1, "reason": "Error", "finishedAt": "2026-11-03T10:00:05Z" } })
    }

    /// `web-1` with `instance` running after `previous` crashed.
    fn restarted(instance: &str, previous: &str) -> Value {
        let mut pod = web(running(), crashed(previous));
        pod["status"]["containerStatuses"][0]["containerID"] = json!(instance);
        pod
    }

    /// Lines `<instance> <n>`, each `n` seconds after T0.
    fn numbered(fake: &Fake, instance: &str, lines: std::ops::RangeInclusive<i64>) {
        for n in lines {
            let text = format!("{instance} {n}");
            fake.write("web-1", "web", instance, T0 + n * SECOND, &text);
        }
    }

    fn has(entry: &str) -> impl Fn(&Followed) -> bool {
        move |followed| followed.entries().iter().any(|each| each == entry)
    }

    fn failed(kind: ErrorKind) -> impl Fn(&Followed) -> bool {
        move |followed| matches!(followed.state(), Some(StreamState::Error { error }) if error.kind == kind)
    }

    /// web-a writes lines 1 to 3 into an open follow, whose connection
    /// then dies; meanwhile web-a writes 4 and 5 and crashes, and the
    /// kubelet starts web-b.
    async fn cut_before_a_restart(fake: &Fake) -> Followed {
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(fake, "web-a", 1..=3);
        let followed = Followed::new(fake, web(running(), json!({})), false);
        followed.until("three lines", has("web-a 3")).await;
        fake.strand("web-1", "web");
        followed.cut();
        numbered(fake, "web-a", 4..=5);
        fake.stop("web-1", "web", "web-a");
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        followed
    }

    async fn cut_across_a_restart(fake: &Fake) -> Followed {
        let followed = cut_before_a_restart(fake).await;
        numbered(fake, "web-b", 11..=12);
        followed
    }

    fn crashed_again(instance: &str, previous: &str) -> Value {
        let mut pod = web(crashed(instance), crashed(previous));
        pod["status"]["containerStatuses"][0]["containerID"] = json!(instance);
        pod
    }

    fn both_ended(followed: &Followed) -> bool {
        followed.ends().len() == 2
    }

    const ACROSS: [&str; 8] = [
        "web-a 1", "web-a 2", "web-a 3", "web-a 4", "web-a 5", "ended", "web-b 11", "web-b 12",
    ];

    #[tokio::test(start_paused = true)]
    async fn a_reopen_on_a_stale_status_reads_the_old_instance_to_its_end_and_the_new_one_once() {
        let fake = Fake::default();
        let followed = cut_across_a_restart(&fake).await;
        followed
            .until("the old instance's rest", has("web-a 5"))
            .await;
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the new instance", has("web-b 12")).await;
        assert_eq!(followed.entries(), ACROSS);
        assert_eq!(followed.ends(), [T0 + 5 * SECOND]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reopen_after_the_status_moved_on_reads_the_old_instance_to_its_end() {
        let fake = Fake::default();
        let followed = cut_across_a_restart(&fake).await;
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the new instance", has("web-b 12")).await;
        assert_eq!(followed.entries(), ACROSS);
        assert_eq!(followed.ends(), [T0 + 5 * SECOND]);
    }

    type Fails = fn(&Fake, &str, &str);

    #[tokio::test(start_paused = true)]
    async fn a_rest_the_kubelet_cannot_give_at_once_is_read_once_it_can() {
        for (fails, kind) in [
            (Fake::fail_previous as Fails, ErrorKind::Unavailable),
            (Fake::reject, ErrorKind::Unauthorized),
        ] {
            let fake = Fake::default();
            let followed = cut_across_a_restart(&fake).await;
            fails(&fake, "web-1", "web");
            followed.tell(restarted("web-b", "web-a"));
            followed.until("the error", failed(kind)).await;
            followed.until("the new instance", has("web-b 12")).await;
            assert_eq!(followed.entries(), ACROSS);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_rest_on_a_stale_status_is_read_once_the_kubelet_can_give_it() {
        let fake = Fake::default();
        let followed = cut_across_a_restart(&fake).await;
        fake.fail_previous("web-1", "web");
        followed
            .until("the old instance's rest", has("web-a 5"))
            .await;
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the new instance", has("web-b 12")).await;
        assert_eq!(followed.entries(), ACROSS);
    }

    #[tokio::test(start_paused = true)]
    async fn a_rest_the_kubelet_cannot_give_is_given_up_once_the_status_names_others() {
        for (fails, kind) in [
            (Fake::fail_previous as Fails, ErrorKind::Unavailable),
            (Fake::reject, ErrorKind::Unauthorized),
        ] {
            let fake = Fake::default();
            let followed = cut_across_a_restart(&fake).await;
            fails(&fake, "web-1", "web");
            followed.tell(restarted("web-b", "web-a"));
            followed.until("the error", failed(kind)).await;
            fake.serve("web-1", "web", Some("web-c"), Some("web-b"));
            numbered(&fake, "web-c", 21..=21);
            followed.tell(restarted("web-c", "web-b"));
            followed.until("the latest instance", has("web-c 21")).await;
            assert_eq!(
                followed.entries(),
                ["web-a 1", "web-a 2", "web-a 3", "ended", "web-c 21"]
            );
        }
    }

    const MS: i64 = 1_000_000;

    const LATE: i64 = T0 + 5 * SECOND + 500 * MS;

    async fn cut_after_a_late_last_line(fake: &Fake) -> Followed {
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(fake, "web-a", 1..=2);
        fake.write("web-1", "web", "web-a", LATE, "web-a crash");
        let followed = Followed::new(fake, web(running(), json!({})), false);
        followed.until("its last line", has("web-a crash")).await;
        fake.strand("web-1", "web");
        followed.cut();
        fake.stop("web-1", "web", "web-a");
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        followed
    }

    #[tokio::test(start_paused = true)]
    async fn an_old_instances_end_follows_its_last_line_when_its_rest_is_given_up() {
        let fake = Fake::default();
        let followed = cut_after_a_late_last_line(&fake).await;
        fake.fail_previous("web-1", "web");
        followed.tell(restarted("web-b", "web-a"));
        followed
            .until("the error", |followed| {
                matches!(followed.state(), Some(StreamState::Error { .. }))
            })
            .await;
        fake.serve("web-1", "web", Some("web-c"), Some("web-b"));
        numbered(&fake, "web-c", 21..=21);
        followed.tell(restarted("web-c", "web-b"));
        followed.until("the latest instance", has("web-c 21")).await;
        assert_eq!(
            followed.entries(),
            ["web-a 1", "web-a 2", "web-a crash", "ended", "web-c 21"]
        );
        assert_eq!(followed.ends(), [LATE]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_old_instances_end_follows_its_last_line_when_its_rest_is_unreadable() {
        let fake = Fake::default();
        let followed = cut_after_a_late_last_line(&fake).await;
        fake.remove("web-1", "web", "web-a");
        numbered(&fake, "web-b", 11..=11);
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the new instance", has("web-b 11")).await;
        assert_eq!(
            followed.entries(),
            ["web-a 1", "web-a 2", "web-a crash", "ended", "web-b 11"]
        );
        assert_eq!(followed.ends(), [LATE]);
    }

    #[tokio::test(start_paused = true)]
    async fn clients_abandoned_before_a_read_are_left_at_once() {
        let (former, next) = (Fake::default(), Fake::default());
        for (fake, text) in [(&former, "former"), (&next, "next")] {
            fake.serve("web-1", "web", Some("web-a"), None);
            fake.write("web-1", "web", "web-a", T0, text);
        }
        let abandoned = Arc::new(former.clients());
        abandoned.connections().abandon();
        let clients = Arc::new(next.clients());
        let connect: Connect = {
            let (abandoned, clients) = (Mutex::new(Some(abandoned)), Arc::clone(&clients));
            Arc::new(move |_context| {
                let first = abandoned.lock().unwrap().take();
                let clients = first.unwrap_or_else(|| Arc::clone(&clients));
                Box::pin(async move { Ok(clients) })
            })
        };
        let pod = web(running(), json!({}));
        let followed = Followed::through(Hub::new(connect), clients, pod, Since::Start, false);
        followed
            .until("a line", |followed| !followed.entries().is_empty())
            .await;
        assert_eq!(followed.entries(), ["next"]);
    }

    const OLD: [&str; 6] = [
        "web-a 1", "web-a 2", "web-a 3", "web-a 4", "web-a 5", "ended",
    ];

    #[tokio::test(start_paused = true)]
    async fn a_reread_on_a_stale_status_reads_the_old_instance_to_its_end_once_the_status_moves_on()
    {
        let fake = Fake::default();
        let followed = cut_before_a_restart(&fake).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the old instance's end", has("ended")).await;
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(followed.entries(), OLD);

        fake.stop("web-1", "web", "web-b");
        followed.tell(crashed_again("web-b", "web-a"));
        followed.until("the new instance's end", both_ended).await;
        assert_eq!(followed.entries()[..6], OLD);
        assert_eq!(followed.ends(), [T0 + 5 * SECOND, T0 + 5 * SECOND]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reread_whose_log_ends_before_the_lines_it_had_reads_the_old_instance_to_its_end() {
        let fake = Fake::default();
        let followed = cut_before_a_restart(&fake).await;
        fake.stop("web-1", "web", "web-b");
        followed
            .until("the old instance's rest", has("web-a 5"))
            .await;
        followed.tell(crashed_again("web-b", "web-a"));
        followed.until("both ends", both_ended).await;
        assert_eq!(followed.entries()[..6], OLD);
        assert_eq!(followed.entries().len(), 7);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_started_on_a_stale_status_ends_the_old_instance_when_it_finished() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        numbered(&fake, "web-a", 1..=5);
        fake.stop("web-1", "web", "web-a");
        numbered(&fake, "web-b", 11..=12);
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("web-b's lines", has("web-b 12")).await;
        followed.tell(restarted("web-b", "web-a"));
        tokio::time::sleep(Duration::from_secs(5)).await;
        numbered(&fake, "web-b", 13..=13);
        followed.until("web-b's next line", has("web-b 13")).await;
        assert_eq!(
            followed.entries(),
            ["web-b 11", "web-b 12", "ended", "web-b 13"]
        );
        assert_eq!(followed.ends(), [T0 + 5 * SECOND]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stale_start_shows_none_of_the_old_log_in_the_second_it_resumes_from() {
        let fake = Fake::default();
        let write = |instance, ms, text| fake.write("web-1", "web", instance, T0 + ms * MS, text);
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        write("web-a", 5_100, "web-a x");
        write("web-a", 5_200, "web-a y");
        fake.stop("web-1", "web", "web-a");
        write("web-b", 5_800, "web-b 1");
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("web-b's line", has("web-b 1")).await;
        fake.strand("web-1", "web");
        write("web-b", 5_700, "web-b late");
        followed.tell(restarted("web-b", "web-a"));
        tokio::time::sleep(Duration::from_secs(5)).await;
        write("web-b", 7_000, "web-b 2");
        followed.until("web-b's next line", has("web-b 2")).await;
        assert_eq!(
            followed.entries(),
            ["web-b 1", "ended", "web-b late", "web-b 2"]
        );
        assert_eq!(followed.ends(), [T0 + 5 * SECOND]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_rest_cut_while_it_held_lines_back_then_given_up_skips_none_of_the_later_instance() {
        let fake = Fake::default();
        let write = |instance, ms, text| fake.write("web-1", "web", instance, T0 + ms * MS, text);
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        write("web-a", 5_100, "web-a x");
        write("web-a", 5_200, "web-a y");
        fake.stop("web-1", "web", "web-a");
        write("web-b", 5_800, "web-b 1");
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("web-b's line", has("web-b 1")).await;
        fake.strand("web-1", "web");
        write("web-b", 5_700, "web-b late");
        fake.hold("web-1", "web");
        followed.tell(restarted("web-b", "web-a"));
        tokio::time::sleep(Duration::from_secs(1)).await;
        fake.remove("web-1", "web", "web-a");
        followed.cut();
        tokio::time::sleep(Duration::from_secs(5)).await;
        write("web-b", 7_000, "web-b 2");
        followed.until("web-b's next line", has("web-b 2")).await;
        assert_eq!(
            followed.entries(),
            ["web-b 1", "ended", "web-b late", "web-b 2"]
        );
        assert_eq!(followed.ends(), [T0 + 5_800 * MS]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_old_instances_end_follows_its_last_line_when_the_next_ones_came_first() {
        let fake = Fake::default();
        let followed = cut_across_a_restart(&fake).await;
        followed.until("web-b's lines", has("web-b 12")).await;
        tokio::time::sleep(Duration::from_secs(10)).await;
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the old instance's end", has("ended")).await;
        fake.stop("web-1", "web", "web-b");
        followed.tell(crashed_again("web-b", "web-a"));
        followed.until("both ends", both_ended).await;
        assert_eq!(
            followed.entries(),
            [
                "web-a 1", "web-a 2", "web-a 3", "web-a 4", "web-a 5", "web-b 11", "web-b 12",
                "ended", "ended"
            ]
        );
        assert_eq!(followed.ends(), [T0 + 5 * SECOND, T0 + 12 * SECOND]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_cut_before_any_line_reads_the_old_instance_from_the_sources_start() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        let old = second(now()) - 3600 * SECOND;
        for n in 1..=3 {
            fake.write(
                "web-1",
                "web",
                "web-a",
                old + n * SECOND,
                &format!("web-a old {n}"),
            );
        }
        let followed = Followed::since(
            &fake,
            web(running(), json!({})),
            Since::Seconds { seconds: 60 },
            false,
        );
        followed
            .until("following", |followed| {
                followed.state() == Some(StreamState::Following)
            })
            .await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        fake.write("web-1", "web", "web-b", second(now()), "web-b 1");
        followed.tell(restarted("web-b", "web-a"));
        followed.until("web-b's line", has("web-b 1")).await;
        assert_eq!(followed.entries(), ["ended", "web-b 1"]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_old_instances_end_follows_its_last_line_when_a_later_ones_log_ends_under_it() {
        let fake = Fake::default();
        let followed = cut_across_a_restart(&fake).await;
        followed.until("web-b's lines", has("web-b 12")).await;
        followed.tell(web(crashed("web-a"), json!({})));
        tokio::time::sleep(Duration::from_secs(1)).await;
        fake.stop("web-1", "web", "web-b");
        followed.until("web-a's end", has("ended")).await;
        assert_eq!(
            followed.entries(),
            [
                "web-a 1", "web-a 2", "web-a 3", "web-a 4", "web-a 5", "web-b 11", "web-b 12",
                "ended"
            ]
        );
        assert_eq!(followed.ends(), [T0 + 5 * SECOND]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reread_after_last_lines_read_from_inside_a_second_sends_none_of_them_again() {
        let fake = Fake::default();
        let write = |ms, text| fake.write("web-1", "web", "web-a", T0 + ms * MS, text);
        fake.serve("web-1", "web", Some("web-a"), None);
        write(5_100, "web-a 1");
        write(5_200, "web-a 2");
        write(5_300, "web-a 3");
        let followed = Followed::since(
            &fake,
            web(running(), json!({})),
            Since::Lines { lines: 2 },
            false,
        );
        followed.until("its last two lines", has("web-a 3")).await;
        fake.strand("web-1", "web");
        followed.cut();
        write(6_000, "web-a 4");
        followed.until("its next line", has("web-a 4")).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(followed.entries(), ["web-a 2", "web-a 3", "web-a 4"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reread_of_a_rotated_log_reads_on_as_the_same_instance() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(&fake, "web-a", 1..=3);
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("three lines", has("web-a 3")).await;
        fake.strand("web-1", "web");
        followed.cut();
        fake.rotate("web-1", "web", "web-a");
        numbered(&fake, "web-a", 4..=7);
        followed
            .until("the lines after the rotation", has("web-a 7"))
            .await;
        fake.stop("web-1", "web", "web-a");
        followed.tell(web(crashed("web-a"), json!({})));
        followed.until("its end", has("ended")).await;
        assert_eq!(followed.entries().len(), 8);
        assert_eq!(followed.ends(), [T0 + 7 * SECOND]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_left_pods_stream_ends_with_its_read_when_that_is_cut() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(&fake, "web-a", 1..=1);
        let mut followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("its line", has("web-a 1")).await;
        followed.leave();
        tokio::time::sleep(Duration::from_secs(1)).await;
        fake.strand("web-1", "web");
        followed.cut();
        numbered(&fake, "web-a", 2..=2);
        followed
            .until("its end", |followed| followed.task.is_finished())
            .await;
        assert_eq!(followed.entries(), ["web-a 1"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_left_pods_stream_reads_no_rest_once_the_status_moved_on() {
        let fake = Fake::default();
        let mut followed = cut_across_a_restart(&fake).await;
        followed.tell(restarted("web-b", "web-a"));
        followed.leave();
        followed
            .until("its end", |followed| followed.task.is_finished())
            .await;
        assert_eq!(
            followed.entries(),
            ["web-a 1", "web-a 2", "web-a 3", "ended"]
        );
        assert_eq!(followed.ends(), [T0 + 5 * SECOND]);
    }

    async fn left_after_its_instance_ended(end: impl FnOnce(&Fake, &Followed)) -> Followed {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(&fake, "web-a", 1..=2);
        let mut followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("its lines", has("web-a 2")).await;
        followed.tell(web(crashed("web-a"), json!({})));
        tokio::time::sleep(Duration::from_secs(1)).await;
        followed.leave();
        end(&fake, &followed);
        followed
            .until("its end", |followed| followed.task.is_finished())
            .await;
        followed
    }

    #[tokio::test(start_paused = true)]
    async fn a_left_pods_stream_cut_after_its_instance_ended_ends_it_from_the_status() {
        let followed = left_after_its_instance_ended(|fake, followed| {
            fake.strand("web-1", "web");
            followed.cut();
        })
        .await;
        assert_eq!(followed.entries(), ["web-a 1", "web-a 2", "ended"]);
        assert_eq!(followed.ends(), [T0 + 5 * SECOND]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_left_pods_stream_whose_body_broke_after_its_instance_ended_ends_it_from_the_status()
    {
        let followed =
            left_after_its_instance_ended(|fake, _| fake.break_follows("web-1", "web")).await;
        assert_eq!(followed.entries(), ["web-a 1", "web-a 2", "ended"]);
        assert_eq!(followed.ends(), [T0 + 5 * SECOND]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_left_pods_previous_instance_ends_with_its_read_when_that_is_cut() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        numbered(&fake, "web-a", 1..=5);
        fake.stop("web-1", "web", "web-a");
        fake.hold("web-1", "web");
        let mut followed = Followed::new(&fake, restarted("web-b", "web-a"), true);
        followed.until("its lines", has("web-a 5")).await;
        numbered(&fake, "web-a", 6..=6);
        followed.leave();
        followed.cut();
        followed
            .until("its end", |followed| followed.task.is_finished())
            .await;
        assert_eq!(followed.entries(), OLD);
    }

    #[tokio::test(start_paused = true)]
    async fn a_left_pods_stream_whose_reread_fails_after_a_cut_ends_its_instance_from_the_status() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(&fake, "web-a", 1..=2);
        let mut followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("its lines", has("web-a 2")).await;
        followed.tell(web(crashed("web-a"), json!({})));
        tokio::time::sleep(Duration::from_secs(1)).await;
        fake.fail_follow("web-1", "web");
        fake.strand("web-1", "web");
        followed.cut();
        followed
            .until("the error", |followed| {
                matches!(followed.state(), Some(StreamState::Error { .. }))
            })
            .await;
        followed.leave();
        followed
            .until("its end", |followed| followed.task.is_finished())
            .await;
        assert_eq!(followed.entries(), ["web-a 1", "web-a 2", "ended"]);
        assert_eq!(followed.ends(), [T0 + 5 * SECOND]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_left_pods_stream_read_to_its_end_ends_its_instance_from_the_status_told_last() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(&fake, "web-a", 1..=2);
        let mut followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("its lines", has("web-a 2")).await;
        fake.stop("web-1", "web", "web-a");
        tokio::time::sleep(Duration::from_millis(100)).await;
        followed.tell(web(crashed("web-a"), json!({})));
        followed.leave();
        followed
            .until("its end", |followed| followed.task.is_finished())
            .await;
        assert_eq!(followed.entries(), ["web-a 1", "web-a 2", "ended"]);
        assert_eq!(followed.ends(), [T0 + 5 * SECOND]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_left_pods_previous_read_whose_reread_fails_after_a_cut_ends_it_from_the_status() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        numbered(&fake, "web-a", 1..=5);
        fake.stop("web-1", "web", "web-a");
        fake.hold("web-1", "web");
        let mut followed = Followed::new(&fake, restarted("web-b", "web-a"), true);
        followed.until("its lines", has("web-a 5")).await;
        fake.fail_previous("web-1", "web");
        followed.cut();
        followed
            .until("the error", |followed| {
                matches!(followed.state(), Some(StreamState::Error { .. }))
            })
            .await;
        followed.leave();
        followed
            .until("its end", |followed| followed.task.is_finished())
            .await;
        assert_eq!(followed.entries(), OLD);
    }

    fn web_b_in_back_off() -> Value {
        let mut pod = web(
            json!({ "waiting": {
                "reason": "CrashLoopBackOff",
                "message": "back-off 10s restarting failed container=web pod=web-1_shop(uid)",
            } }),
            json!({ "terminated": { "containerID": "web-b", "exitCode": 2, "reason": "OOMKilled", "finishedAt": "2026-11-03T10:00:30Z" } }),
        );
        pod["status"]["containerStatuses"][0]["containerID"] = json!("web-b");
        pod
    }

    #[tokio::test(start_paused = true)]
    async fn a_left_pods_previous_read_cut_after_a_restart_gives_no_other_instances_end() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        numbered(&fake, "web-a", 1..=5);
        fake.stop("web-1", "web", "web-a");
        fake.hold("web-1", "web");
        let mut followed = Followed::new(&fake, restarted("web-b", "web-a"), true);
        followed.until("its lines", has("web-a 5")).await;
        followed.tell(web_b_in_back_off());
        tokio::time::sleep(Duration::from_secs(1)).await;
        followed.leave();
        followed.cut();
        followed
            .until("its end", |followed| followed.task.is_finished())
            .await;
        assert_eq!(followed.entries(), OLD[..5]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_left_pods_previous_instance_whose_body_broke_ends_it_from_the_status() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        numbered(&fake, "web-a", 1..=5);
        fake.stop("web-1", "web", "web-a");
        fake.break_after("web-1", "web", 3);
        let mut followed = Followed::new(&fake, restarted("web-b", "web-a"), true);
        followed.until("its lines", has("web-a 3")).await;
        followed.leave();
        followed
            .until("its end", |followed| followed.task.is_finished())
            .await;
        assert_eq!(
            followed.entries(),
            ["web-a 1", "web-a 2", "web-a 3", "ended"]
        );
        assert_eq!(followed.ends(), [T0 + 5 * SECOND]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_crash_loops_end_gets_its_next_start_once_the_kubelet_tells_it() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(&fake, "web-a", 1..=2);
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("two lines", has("web-a 2")).await;
        fake.stop("web-1", "web", "web-a");
        followed.tell(web(crashed("web-a"), json!({})));
        followed.until("its end", has("ended")).await;
        let backoff = json!({ "waiting": {
            "reason": "CrashLoopBackOff",
            "message": "back-off 10s restarting failed container=web pod=web-1_shop(uid)",
        } });
        followed.tell(web(backoff, crashed("web-a")));
        let restarts = Event::Restarts {
            restarting: "2026-11-03T10:00:15Z".to_owned(),
        };
        followed
            .until("its next start", |followed| {
                followed.events.lock().unwrap().contains(&restarts)
            })
            .await;
        let events = followed.events.lock().unwrap();
        let ended = events.iter().find_map(|event| match event {
            Event::Entry {
                kind: Kind::Ended { restarting, .. },
                ..
            } => Some(restarting),
            _ => None,
        });
        assert_eq!(ended, Some(&None));
    }

    impl Followed {
        fn state(&self) -> Option<StreamState> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find_map(|event| match event {
                    Event::State(state) => Some(state.clone()),
                    _ => None,
                })
        }
    }

    fn unreadable(state: Option<StreamState>) -> bool {
        matches!(
            state,
            Some(StreamState::Error { error }) if error.code == ErrorCode::LogsStreamFailed
        )
    }

    #[tokio::test(start_paused = true)]
    async fn the_kubelets_error_stays_while_the_next_instance_waits() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        fake.remove("web-1", "web", "web-a");
        let followed = Followed::new(&fake, web(crashed("web-a"), json!({})), false);
        followed.until("its end", has("ended")).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(unreadable(followed.state()), "{:?}", followed.state());

        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        numbered(&fake, "web-b", 11..=11);
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the new instance", has("web-b 11")).await;
        assert_eq!(followed.state(), Some(StreamState::Following));
    }

    #[tokio::test(start_paused = true)]
    async fn the_kubelets_error_stays_once_the_container_runs_no_more() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        fake.remove("web-1", "web", "web-a");
        let mut pod = web(crashed("web-a"), json!({}));
        pod["spec"]["restartPolicy"] = json!("Never");
        let followed = Followed::new(&fake, pod, false);
        followed.until("finished", Followed::finished).await;
        assert!(unreadable(followed.state()), "{:?}", followed.state());
    }

    #[tokio::test(start_paused = true)]
    async fn a_container_without_a_previous_instance_has_nothing_to_read() {
        let fake = Fake::default();
        let followed = Followed::new(&fake, web(running(), json!({})), true);
        followed.until("finished", Followed::finished).await;
        assert!(
            matches!(
                followed.state(),
                Some(StreamState::Error { error }) if error.code == ErrorCode::LogsNoPrevious
            ),
            "{:?}",
            followed.state()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_log_refused_for_its_credential_is_asked_for_again_within_a_minute() {
        for (previous, line) in [(false, "web-b 11"), (true, "web-a 1")] {
            let fake = Fake::default();
            fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
            numbered(&fake, "web-a", 1..=1);
            numbered(&fake, "web-b", 11..=11);
            fake.stop("web-1", "web", "web-a");
            fake.reject("web-1", "web");
            let followed = Followed::new(&fake, restarted("web-b", "web-a"), previous);
            followed
                .until("the refusal", failed(ErrorKind::Unauthorized))
                .await;
            let refused = Instant::now();
            followed.until("its line", has(line)).await;
            let after = refused.elapsed().as_secs();
            assert!((29..=60).contains(&after), "{after} s");
            assert_eq!(fake.reads().len(), 2);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_pod_that_leaves_ends_the_wait_of_its_refused_stream() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(&fake, "web-a", 1..=2);
        let mut followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("two lines", has("web-a 2")).await;
        fake.reject("web-1", "web");
        fake.strand("web-1", "web");
        followed.cut();
        followed
            .until("the refusal", failed(ErrorKind::Unauthorized))
            .await;
        followed.tell(web(crashed("web-a"), json!({})));
        let left = Instant::now();
        followed.leave();
        followed.until("finished", Followed::finished).await;
        assert!(left.elapsed() < Duration::from_secs(1));
        assert_eq!(followed.entries(), ["web-a 1", "web-a 2", "ended"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_log_whose_clients_could_not_be_had_is_read_once_they_are() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(&fake, "web-a", 1..=1);
        let clients = Arc::new(fake.clients());
        let trusted = Arc::new(AtomicBool::new(false));
        let connect: Connect = {
            let (clients, trusted) = (Arc::clone(&clients), Arc::clone(&trusted));
            Arc::new(move |_context| {
                let had = if trusted.load(Ordering::Relaxed) {
                    Ok(Arc::clone(&clients))
                } else {
                    let error = IpcError::new(ErrorCode::CredentialsUntrusted, "not trusted yet");
                    let class = Class::Credential { unanswered: false };
                    Err(ConnectError::new(error, class))
                };
                Box::pin(async move { had })
            })
        };
        let pod = web(running(), json!({}));
        let followed = Followed::through(Hub::new(connect), clients, pod, Since::Start, false);
        followed
            .until("the refusal", failed(ErrorKind::Unauthorized))
            .await;
        tokio::time::sleep(Duration::from_secs(60)).await;
        trusted.store(true, Ordering::Relaxed);
        let since = Instant::now();
        followed.until("its line", has("web-a 1")).await;
        assert!(since.elapsed() <= RETRY_WITHIN);
    }

    #[tokio::test(start_paused = true)]
    async fn a_broken_body_reads_on_to_the_end_of_a_crashed_instance() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(&fake, "web-a", 1..=3);
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed
            .until("three lines", |followed| followed.entries().len() == 3)
            .await;
        followed.tell(web(crashed("web-a"), json!({})));
        fake.break_follows("web-1", "web");
        numbered(&fake, "web-a", 4..=5);
        fake.stop("web-1", "web", "web-a");
        followed
            .until("its end", |followed| {
                followed.entries().contains(&"ended".to_owned())
            })
            .await;
        assert_eq!(
            followed.entries(),
            [
                "web-a 1", "web-a 2", "web-a 3", "web-a 4", "web-a 5", "ended"
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_broken_body_reads_a_previous_instance_to_its_end() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        numbered(&fake, "web-a", 1..=5);
        fake.stop("web-1", "web", "web-a");
        fake.break_after("web-1", "web", 3);
        let followed = Followed::new(&fake, restarted("web-b", "web-a"), true);
        followed.until("finished", Followed::finished).await;
        assert_eq!(
            followed.entries(),
            [
                "web-a 1", "web-a 2", "web-a 3", "web-a 4", "web-a 5", "ended"
            ]
        );
    }

    fn stamp(at: i64) -> String {
        format!("{} ", rfc3339(at))
    }

    #[tokio::test(start_paused = true)]
    async fn a_line_that_does_not_end_is_cut_at_its_bound_and_its_rest_dropped() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("it follows", |_| fake.follows() == 1).await;
        fake.append("web-1", "web", "web-a", stamp(T0).as_bytes());
        for _ in 0..32 {
            fake.append("web-1", "web", "web-a", &[b'x'; 32 << 10]);
        }
        followed
            .until("the cut line", |followed| followed.entries().len() == 1)
            .await;
        let text = followed.entries().remove(0);
        assert_eq!(
            text,
            format!("{}{}", "x".repeat(LINE - stamp(T0).len()), marker())
        );

        fake.append("web-1", "web", "web-a", b"xxx\n");
        fake.write("web-1", "web", "web-a", T0 + SECOND, "next");
        followed
            .until("the line after it", |followed| {
                followed.entries().len() == 2
            })
            .await;
        assert_eq!(followed.entries()[1], "next");
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_line_longer_than_the_bound_is_cut() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("it follows", |_| fake.follows() == 1).await;
        let at_the_bound = (T0, 0);
        let one_past = (T0 + SECOND, 1);
        for (at, over) in [at_the_bound, one_past] {
            let stamp = stamp(at);
            fake.append("web-1", "web", "web-a", stamp.as_bytes());
            fake.append(
                "web-1",
                "web",
                "web-a",
                &vec![b'x'; LINE - stamp.len() + over],
            );
            fake.append("web-1", "web", "web-a", b"\n");
        }
        fake.write("web-1", "web", "web-a", T0 + 2 * SECOND, "next");
        followed
            .until("three lines", |followed| followed.entries().len() == 3)
            .await;
        let kept = |at| "x".repeat(LINE - stamp(at).len());
        assert_eq!(
            followed.entries(),
            [
                kept(T0),
                format!("{}{}", kept(T0 + SECOND), marker()),
                "next".to_owned()
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_waits_on_its_read_while_the_session_takes_none_of_what_it_told() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(&fake, "web-a", 1..=100);
        let (hub, _clients) = fake.hub();
        let stream = over(hub, Since::Start, false);
        let (_pod, receiver) = watch::channel(Arc::new(web(running(), json!({}))));
        let (told, mut taken) = mpsc::channel(4);
        let task = tokio::spawn(async move { run(stream, receiver, &Events::new(1, told)).await });

        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(taken.len(), 4);
        assert!(!task.is_finished());

        let mut lines = Vec::new();
        while lines.len() < 100 {
            lines.extend(line_of(&mut taken).await);
            assert!(taken.len() <= 4);
        }
        let expected: Vec<String> = (1..=100).map(|n| format!("web-a {n}")).collect();
        assert_eq!(lines, expected);
        task.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn clients_replaced_while_the_session_is_slow_lose_no_line_and_repeat_none() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        let expected: Vec<String> = (1..=100).map(|n| n.to_string()).collect();
        for (n, text) in (1..).zip(&expected) {
            fake.write("web-1", "web", "web-a", T0 + n * SECOND / 7, text);
        }
        let last = Arc::new(Mutex::new(None));
        let connect: Connect = {
            let last = Arc::clone(&last);
            Arc::new(move |_context| {
                let clients = Arc::new(fake.clients());
                *last.lock().unwrap() = Some(Arc::clone(&clients));
                Box::pin(async move { Ok(clients) })
            })
        };
        let stream = over(Hub::new(connect), Since::Start, false);
        let (_pod, receiver) = watch::channel(Arc::new(web(running(), json!({}))));
        let (told, mut taken) = mpsc::channel(4);
        let task = tokio::spawn(async move { run(stream, receiver, &Events::new(1, told)).await });

        let mut lines = Vec::new();
        while lines.len() < 100 {
            let Some(line) = line_of(&mut taken).await else {
                continue;
            };
            lines.push(line);
            tokio::time::sleep(Duration::from_millis(1)).await;
            if let Some(clients) = last.lock().unwrap().take() {
                clients.connections().abandon();
            }
        }
        assert_eq!(lines, expected);
        task.abort();
    }

    async fn line_of(taken: &mut mpsc::Receiver<(u64, Event)>) -> Option<String> {
        let (_, event) = tokio::time::timeout(Duration::from_secs(60), taken.recv())
            .await
            .expect("the stream goes on")
            .expect("the stream is open");
        match event {
            Event::Entry {
                kind: Kind::Line { text, .. },
                ..
            } => Some(text.to_string()),
            _ => None,
        }
    }
}
