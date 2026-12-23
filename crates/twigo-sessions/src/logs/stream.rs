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
use std::time::Duration;

use backon::ExponentialBackoff;
use futures::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};
use kube::api::LogParams;
use serde_json::Value;
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, timeout_at};
use twigo_cache::hub::{Hub, Refusal, backoff};
use twigo_ipc::{ErrorCode, IpcError, LogSource, Since, StreamState};
use twigo_kube::client::{Clients, Waiting};
use twigo_kube::errors::{Class, classify};

use crate::logs::buffer::{Kind, Origin};
use crate::logs::level::level;
use crate::logs::{line, now};

use resume::{Admit, ReadFrom, Resume, SECOND, second};
pub use status::readable;
use status::{Status, is_over, restarts, second_of};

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

/// How long an instance that ended is asked for again once the kubelet said
/// that it cannot read it: its log may be gone, or its container runtime may
/// not answer for a moment.
const UNREAD: Duration = Duration::from_secs(30);

/// How long a read opened after such an answer goes on without another before
/// the stream says that it follows the log: the kubelet may say that it cannot
/// follow it after the lines it has.
const UNSAID: Duration = Duration::from_secs(1);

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
    /// instance's, or reached the first line that a reread found, so it is
    /// the same log.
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
    /// The latest of them, or only lines after it, which are its own or those
    /// of another that came and went since.
    Found,
    /// None of them, as it ended before their latest: they were a later
    /// instance's; or it is the log that they were read from.
    Lacked,
    /// It was not read, which says nothing of them.
    GaveUp,
}

/// What the reads of the instance under way got of its log.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Got {
    /// None of it, as while no read got through.
    Nothing,
    /// It up to a cut, a broken body, the kubelet's word that it cannot
    /// read it, or a reread that failed or got another log, which left the
    /// rest unread.
    Cut,
    /// It as far as the server gave it.
    Read,
}

/// The instance a follow's reads started on, as the status named it.
struct Reading {
    id: String,
    got: Got,
    /// The latest line the stream had as they started, another instance's.
    since: Option<i64>,
    /// Its last reread got a log without what came, as after a rotation,
    /// so the next reads it on as it is.
    rotated: bool,
    /// The last line that the kubelet gave as the previous instance's while
    /// the status still named this one: its own, or that of another that came
    /// and went since. The lines read since are a later instance's.
    own_last: Option<i64>,
}

impl Reading {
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
    /// The kubelet's error, that it could not read it.
    unreadable: Option<IpcError>,
}

impl Done {
    /// Tells the stream's state while the status names this instance: the
    /// kubelet's error if it could not read it, else Ended once the
    /// container runs no more, else Waiting; whether the container runs
    /// again.
    async fn tell(
        &self,
        status: &Status<'_>,
        pod: &Value,
        container: &str,
        events: &Events,
    ) -> bool {
        let exit_code = status
            .termination(&self.id)
            .and_then(|ended| ended["exitCode"].as_i64());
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
        events
            .send(Event::State(error.unwrap_or(StreamState::Waiting {
                reason: status.waiting(),
            })))
            .await;
        true
    }
}

/// The instance whose `Ended` a stream gave last.
struct Ended {
    id: String,
    given: Instant,
    /// Where it stands, before which no later instance's does.
    at: i64,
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
        unread: false,
        ended: None,
        older: None,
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
    /// The stream's error is the kubelet's, that it cannot read the log,
    /// which it is asked for again.
    unread: bool,
    ended: Option<Ended>,
    /// The instance that the status named before the latest one read, as it
    /// does again once the container runtime has lost that one.
    older: Option<String>,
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
            let instance = status
                .as_ref()
                .and_then(Status::current)
                .map(|(id, _)| id)
                .filter(|id| self.older.as_deref() != Some(*id));
            if let Some(old) = reading.take_if(|reading| instance != Some(reading.id.as_str())) {
                done = Some(self.finish(old, status.as_ref(), from, pod, events).await);
                from = ReadFrom::Start;
                continue;
            }
            let Some(id) = instance else {
                if is_over(&current) {
                    events.send(Event::State(StreamState::Ended)).await;
                    return;
                }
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
            if let Some(done) = done.as_ref().filter(|done| done.id == id) {
                let status = status.expect("its instance came from it");
                self.end(id, &status, self.resume.last_at(), events).await;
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
                {
                    self.end(id, status, reading.last(&self.resume), events)
                        .await;
                }
                return;
            }
            // Another came and went since the one done last.
            if reading.is_none()
                && let Some(done) = &mut done
                && let Some(status) = &status
                && let Some(missed) = status.previous()
                && missed != id
                && missed != done.id
                && self.older.as_deref() != Some(missed)
            {
                let missed = self.start(missed, Some(status));
                *done = self.finish(missed, Some(status), from, pod, events).await;
                continue;
            }
            // Once a read of the instance was answered, a reread checks by
            // the latest lines, its own or the last one's before it, that the
            // kubelet still reads it, unless the last found it did not and the
            // status still says it runs, as after its log was rotated, or the
            // kubelet gave its rest as the previous instance already.
            let read = reading.get_or_insert_with(|| self.start(id, status.as_ref()));
            let same = !std::mem::take(&mut read.rotated)
                && read.own_last.is_none()
                && read.got != Got::Nothing;
            let origin = Arc::clone(&self.stream.origin);
            let outcome = tokio::select! {
                outcome = self.read(Read::Follow { same }, from, None, events) => outcome,
                () = moved_off(pod, &origin.container, id) => Outcome::Cut,
            };
            let mut unreadable = None;
            if let Outcome::Unreadable(error) = &outcome {
                read.got = Got::Cut;
                self.unread = true;
                unreadable = Some(error.clone());
                let error = error.clone();
                events
                    .send(Event::State(StreamState::Error { error }))
                    .await;
            }
            if let Outcome::Ended { .. } | Outcome::Unreadable(_) = &outcome {
                let current = Arc::clone(&pod.borrow_and_update());
                let status = Status::of(&current, &self.stream.origin.container);
                if let Some(status) = &status
                    && status.termination(id).is_some()
                {
                    self.end(id, status, read.last(&self.resume), events).await;
                    if unreadable.is_none() || !self.asks(id) {
                        done = Some(Done {
                            id: id.to_owned(),
                            unreadable,
                        });
                        reading = None;
                        from = ReadFrom::Start;
                        continue;
                    }
                }
            }
            match outcome {
                Outcome::Cut => read.got = Got::Cut,
                Outcome::Broken => {
                    read.got = Got::Cut;
                    self.pause(pod).await;
                }
                Outcome::Moved { at } => {
                    let rest = self.rest(id, from, at, pod, events).await;
                    read.got = Got::Cut;
                    // The kubelet's previous instance went on from what came
                    // of this one, so it reads a later one; else it still
                    // reads this one, whose log was rotated, has its first
                    // line, or lacks the last one's lines of that second.
                    if let Rest::Found = rest
                        && self.resume.last_at() != read.since
                    {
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
                Outcome::Failed { error, .. } => {
                    if read.got == Got::Read {
                        read.got = Got::Cut;
                    }
                    events
                        .send(Event::State(StreamState::Error { error }))
                        .await;
                    self.pause(pod).await;
                }
                Outcome::Unreadable(_) => self.pause(pod).await,
            }
        }
    }

    fn start(&mut self, id: &str, status: Option<&Status<'_>>) -> Reading {
        self.older = status
            .and_then(Status::previous)
            .filter(|older| *older != id)
            .map(str::to_owned);
        Reading {
            id: id.to_owned(),
            got: Got::Nothing,
            since: self.resume.last_at(),
            rotated: false,
            own_last: None,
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
        // The next one's lines may come in the second it ended in.
        self.unread = false;
        if let Some(status) = status {
            // It ended and the next began while its read was cut, or before
            // one was answered: the kubelet reads its rest as the previous
            // instance.
            let rest = if old.got != Got::Read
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
            self.end(&old.id, status, last, events).await;
        }
        Done {
            id: old.id,
            unreadable: None,
        }
    }

    /// Reads the rest of the instance `old` a read left, which the kubelet
    /// reads as the previous one once a later one runs, from `from` while
    /// the resume holds no line, up to `before`, the time of the later
    /// one's first line, and tries again while the cluster cannot be
    /// reached or takes no credential and the status names `old`, but not
    /// once the pod's channel closed. Where the status does not say yet that
    /// another came and went since, it is that one's log. The lines it holds
    /// back, before the latest one read, it neither sends nor counts, so a
    /// rest that ends before that one, or that it gives up, leaves the resume
    /// to the instance they came from.
    async fn rest(
        &mut self,
        old: &str,
        from: ReadFrom,
        before: Option<i64>,
        pod: &mut watch::Receiver<Arc<Value>>,
        events: &Events,
    ) -> Rest {
        loop {
            let current = Arc::clone(&pod.borrow());
            let status = Status::of(&current, &self.stream.origin.container);
            if gone(pod) || !status.is_some_and(|status| status.names(old)) {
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
                {
                    self.end(read, status, self.resume.last_at(), events).await;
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
                    self.unread = matches!(outcome, Outcome::Unreadable(_));
                    let current = Arc::clone(&pod.borrow_and_update());
                    if let Some(status) = Status::of(&current, &self.stream.origin.container) {
                        self.end(&id, &status, self.resume.last_at(), events).await;
                    }
                    let Outcome::Unreadable(error) = outcome else {
                        events.send(Event::State(StreamState::Ended)).await;
                        return;
                    };
                    events
                        .send(Event::State(StreamState::Error { error }))
                        .await;
                    if !self.asks(&id) {
                        return;
                    }
                    self.pause(pod).await;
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
        if !self.unread {
            events.send(Event::State(StreamState::Following)).await;
        }
        let unsaid = Instant::now() + UNSAID;
        let mut lines = std::pin::pin!(lines);
        let mut fresh = false;
        let mut buffer = Vec::new();
        let mut cut = false;
        loop {
            if self.unread {
                if let Ok(Err(_)) = timeout_at(unsaid, lines.fill_buf()).await {
                    return Outcome::Broken;
                }
                if Instant::now() >= unsaid {
                    self.unread = false;
                    events.send(Event::State(StreamState::Following)).await;
                }
            }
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
            match before {
                // In a back-off the kubelet reads one instance as both.
                Some(before) if at == before => return Outcome::Moved { at: Some(at) },
                Some(before) if at > before => break,
                _ => {}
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
        self.unread = false;
        if self.resume.lacks() {
            Outcome::Moved { at: None }
        } else {
            Outcome::Ended { fresh }
        }
    }
}

impl Reader {
    /// Gives the `Ended` of the instance `id` once the status says that it
    /// ended, after its last line, at `last`, and after the end given last;
    /// once it was given, only its next start, which the status may say later.
    /// A status that names later ones alone says no more than that it ended
    /// before the one that the kubelet reads began.
    async fn end(&mut self, id: &str, status: &Status<'_>, last: Option<i64>, events: &Events) {
        let terminated = status.termination(id);
        if terminated.is_none() && status.names(id) {
            return;
        }
        let says = |what: &str| terminated.and_then(|terminated| terminated[what].as_str());
        let finished = says("finishedAt");
        let restarting = finished.and_then(|finished| status.restarting(finished));
        if self.ended.as_ref().is_some_and(|ended| ended.id == id) {
            if let Some(restarting) = restarting {
                events.send(Event::Restarts { restarting }).await;
            }
            return;
        }
        let next = status.next(id, self.older.as_deref());
        let time = if terminated.is_some() { finished } else { next };
        let time = time.unwrap_or_default();
        let mut by = second_of(time);
        // A line past the second the next one began in is not its.
        let next = next.and_then(second_of);
        let own = last.filter(|at| next.is_none_or(|next| second(*at) <= next));
        if self.unread || next > by || (terminated.is_some() && own != last) {
            // The next one began after that second, or its own last line may
            // come yet or be any of that second's.
            by = by.map(|at| at + SECOND - 1);
        }
        let at = by.max(own).unwrap_or_else(now);
        let at = self.ended.as_ref().map_or(at, |ended| at.max(ended.at));
        self.ended = Some(Ended {
            id: id.to_owned(),
            given: Instant::now(),
            at,
        });
        events
            .send(Event::Entry {
                at,
                kind: Kind::Ended {
                    origin: Arc::clone(&self.stream.origin),
                    time: time.into(),
                    exit_code: terminated
                        .and_then(|terminated| terminated["exitCode"].as_i64())
                        .and_then(|code| i32::try_from(code).ok()),
                    reason: says("reason").map(Into::into),
                    restarting: restarting.map(Into::into),
                },
            })
            .await;
    }

    /// Whether the instance `id`, which the kubelet could not read, is asked
    /// for again: for a while after its `Ended`.
    fn asks(&self, id: &str) -> bool {
        self.ended
            .as_ref()
            .is_none_or(|ended| ended.id != id || ended.given.elapsed() < UNREAD)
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
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use serde_json::json;
    use tokio::time::Instant;
    use tokio_util::task::AbortOnDropHandle;
    use twigo_cache::hub::{Connect, ConnectError, RETRY_WITHIN};
    use twigo_ipc::ErrorKind;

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

        fn timed(&self) -> Vec<(i64, String)> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .filter_map(|event| match event {
                    Event::Entry {
                        at,
                        kind: Kind::Line { text, .. },
                    } => Some((*at, text.to_string())),
                    Event::Entry {
                        at,
                        kind: Kind::Ended { .. },
                    } => Some((*at, "ended".to_owned())),
                    _ => None,
                })
                .collect()
        }

        /// The lines and ends it sent, as `text` and `ended`.
        fn entries(&self) -> Vec<String> {
            self.timed().into_iter().map(|(_, entry)| entry).collect()
        }

        fn placed(&self) -> Vec<String> {
            let mut timed = self.timed();
            timed.sort_by_key(|(at, _)| *at);
            timed.into_iter().map(|(_, entry)| entry).collect()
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

        /// The exit codes its Ended entries give, as they stand in time.
        fn codes(&self) -> Vec<Option<i32>> {
            let events = self.events.lock().unwrap();
            let ended = |event: &Event| match event {
                Event::Entry {
                    at,
                    kind: Kind::Ended { exit_code, .. },
                } => Some((*at, *exit_code)),
                _ => None,
            };
            let mut ends: Vec<_> = events.iter().filter_map(ended).collect();
            ends.sort_by_key(|(at, _)| *at);
            ends.into_iter().map(|(_, code)| code).collect()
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

    /// When the instance began and crashed.
    fn lived(instance: &str) -> [String; 2] {
        let seconds = match instance {
            "web-a" => [0, 5],
            "web-b" => [5, 12],
            _ => [20, 30],
        };
        seconds.map(|after| rfc3339(T0 + after * SECOND))
    }

    fn crashed(instance: &str) -> Value {
        let [began, finished] = lived(instance);
        json!({ "terminated": {
            "containerID": instance, "exitCode": 1, "reason": "Error",
            "startedAt": began, "finishedAt": finished,
        } })
    }

    /// `web-1` with `instance` running after `previous` crashed.
    fn restarted(instance: &str, previous: &str) -> Value {
        let [began, _] = lived(instance);
        let mut pod = web(
            json!({ "running": { "startedAt": began } }),
            crashed(previous),
        );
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
            let since = Instant::now();
            fake.serve("web-1", "web", Some("web-c"), Some("web-b"));
            numbered(&fake, "web-c", 21..=21);
            followed.tell(restarted("web-c", "web-b"));
            followed.until("the latest instance", has("web-c 21")).await;
            assert!(since.elapsed() <= Duration::from_secs(60));
            assert_eq!(
                followed.entries(),
                [
                    "web-a 1", "web-a 2", "web-a 3", "ended", "web-b 11", "web-b 12", "ended",
                    "web-c 21"
                ]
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
            [
                "web-a 1",
                "web-a 2",
                "web-a crash",
                "ended",
                "ended",
                "web-c 21"
            ]
        );
        assert_eq!(followed.ends(), [LATE, T0 + 13 * SECOND - 1]);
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
        assert_eq!(followed.ends(), [T0 + 5 * SECOND, T0 + 12 * SECOND]);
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
            json!({ "terminated": { "containerID": "web-b", "exitCode": 2, "reason": "OOMKilled", "startedAt": "2026-11-03T10:00:05Z", "finishedAt": "2026-11-03T10:00:30Z" } }),
        );
        pod["status"]["containerStatuses"][0]["containerID"] = json!("web-b");
        pod
    }

    #[tokio::test(start_paused = true)]
    async fn a_left_pods_previous_read_cut_after_a_restart_gives_no_other_instances_code() {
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
        assert_eq!(followed.entries(), OLD);
        assert_eq!(followed.codes(), [None]);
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

    #[tokio::test(start_paused = true)]
    async fn a_log_opened_in_a_back_off_is_read_though_its_first_read_fails() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-b"), None);
        numbered(&fake, "web-b", 6..=7);
        fake.stop("web-1", "web", "web-b");
        fake.fail_follow("web-1", "web");
        let followed = Followed::new(&fake, web_b_in_back_off(), false);
        followed.until("its end", has("ended")).await;
        assert_eq!(followed.entries(), ["web-b 6", "web-b 7", "ended"]);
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

    fn followings(followed: &Followed) -> usize {
        let following = Event::State(StreamState::Following);
        let events = followed.events.lock().unwrap();
        events.iter().filter(|event| **event == following).count()
    }

    fn unreadable(followed: &Followed) -> bool {
        matches!(
            followed.state(),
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
        assert!(unreadable(&followed), "{:?}", followed.state());

        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        numbered(&fake, "web-b", 11..=11);
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the new instance", has("web-b 11")).await;
        assert_eq!(followed.state(), Some(StreamState::Following));
    }

    #[tokio::test(start_paused = true)]
    async fn an_instance_read_only_once_the_next_runs_stands_before_it() {
        let fake = Fake::default();
        numbered(&fake, "web-a", 1..=2);
        fake.write("web-1", "web", "web-a", T0 + 5 * SECOND + 1, "web-a 5");
        fake.stop("web-1", "web", "web-a");
        fake.serve("web-1", "web", Some("web-a"), None);
        fake.remove("web-1", "web", "web-a");
        let followed = Followed::new(&fake, web(crashed("web-a"), json!({})), false);
        followed.until("its end", has("ended")).await;

        fake.restore("web-1", "web", "web-a");
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        numbered(&fake, "web-b", 11..=11);
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the new instance", has("web-b 11")).await;
        assert_eq!(
            followed.placed(),
            ["web-a 1", "web-a 2", "web-a 5", "ended", "web-b 11"]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_unread_instances_end_stands_before_the_next_ones_lines_of_its_second() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        fake.remove("web-1", "web", "web-a");
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("the error", unreadable).await;

        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        fake.write("web-1", "web", "web-b", T0 + 5 * SECOND + 1, "web-b 5");
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the new instance", has("web-b 5")).await;
        assert_eq!(followed.placed(), ["ended", "web-b 5"]);
    }

    fn removed(fake: &Fake, previous: bool) -> Followed {
        numbered(fake, "web-a", 1..=2);
        fake.stop("web-1", "web", "web-a");
        fake.remove("web-1", "web", "web-a");
        let pod = if previous {
            fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
            restarted("web-b", "web-a")
        } else {
            fake.serve("web-1", "web", Some("web-a"), None);
            let mut pod = web(crashed("web-a"), json!({}));
            pod["spec"]["restartPolicy"] = json!("Never");
            pod
        };
        Followed::new(fake, pod, previous)
    }

    #[tokio::test(start_paused = true)]
    async fn an_ended_instance_the_kubelet_cannot_read_for_a_moment_is_read_once_it_can() {
        for previous in [false, true] {
            let fake = Fake::default();
            let started = Instant::now();
            let followed = removed(&fake, previous);
            fake.write("web-1", "web", "web-a", T0 + 5 * SECOND + 1, "web-a 5");
            followed.until("its end", has("ended")).await;
            assert!(started.elapsed() < Duration::from_secs(1));
            tokio::time::sleep(Duration::from_secs(20)).await;
            assert!(unreadable(&followed), "{:?}", followed.state());
            assert_eq!(followings(&followed), 1);

            fake.restore("web-1", "web", "web-a");
            followed.until("finished", Followed::finished).await;
            assert_eq!(
                followed.placed(),
                ["web-a 1", "web-a 2", "web-a 5", "ended"]
            );
            assert_eq!(followings(&followed), 1);
            assert_eq!(followed.state(), Some(StreamState::Ended));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_body_that_breaks_before_its_first_line_ends_no_unread_log() {
        for previous in [false, true] {
            let fake = Fake::default();
            let followed = removed(&fake, previous);
            followed.until("its end", has("ended")).await;
            fake.restore("web-1", "web", "web-a");
            fake.break_after("web-1", "web", 0);
            followed.until("finished", Followed::finished).await;
            assert_eq!(followed.placed(), ["web-a 1", "web-a 2", "ended"]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_ended_instance_the_kubelet_cannot_read_is_given_up_with_its_error_after_a_while() {
        for previous in [false, true] {
            let fake = Fake::default();
            let started = Instant::now();
            let followed = removed(&fake, previous);
            followed.until("finished", Followed::finished).await;
            let after = started.elapsed().as_secs();
            assert!((30..=35).contains(&after), "{after} s");
            assert_eq!(followed.entries(), ["ended"]);
            assert!(unreadable(&followed), "{:?}", followed.state());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_left_pods_instance_the_kubelet_cannot_read_ends_once() {
        for previous in [false, true] {
            let fake = Fake::default();
            let mut followed = removed(&fake, previous);
            followed.until("its end", has("ended")).await;
            let left = Instant::now();
            followed.leave();
            followed.until("finished", Followed::finished).await;
            assert!(left.elapsed() < Duration::from_secs(1));
            assert_eq!(followed.entries(), ["ended"]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_running_instance_the_kubelet_cannot_read_for_a_moment_is_followed_though_it_is_silent()
     {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        fake.remove("web-1", "web", "web-a");
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("the error", unreadable).await;
        fake.restore("web-1", "web", "web-a");
        followed
            .until("the follow", |followed| {
                followed.state() == Some(StreamState::Following)
            })
            .await;
        assert_eq!(fake.follows(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn an_error_the_kubelet_says_after_the_lines_stands_until_a_read_goes_on_without_it() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        let says = "failed to create fsnotify watcher: too many open files";
        fake.says("web-1", "web", Some(says));
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("the error", unreadable).await;
        for n in 1..=10 {
            numbered(&fake, "web-a", n..=n);
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        assert!(has("web-a 9")(&followed), "{:?}", followed.entries());
        assert_eq!(followings(&followed), 1);

        fake.says("web-1", "web", None);
        followed.until("the last line", has("web-a 10")).await;
        followed
            .until("the follow", |followed| followings(followed) == 2)
            .await;
        assert_eq!(followed.entries().len(), 10);
    }

    const THREE: [&str; 7] = [
        "web-a 1", "web-a 2", "ended", "web-b 6", "web-b 7", "ended", "web-c 21",
    ];

    /// web-a wrote two lines and ended, and web-b, which has written none yet, is followed.
    async fn silent_after_a_restart(fake: &Fake) -> Followed {
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(fake, "web-a", 1..=2);
        let followed = Followed::new(fake, web(running(), json!({})), false);
        followed.until("the first instance", has("web-a 2")).await;
        fake.stop("web-1", "web", "web-a");
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        followed.tell(restarted("web-b", "web-a"));
        followed
            .until("the second is followed", |_| fake.follows() == 1)
            .await;
        followed
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_instance_whose_read_broke_is_read_to_its_end_before_the_next() {
        let fake = Fake::default();
        let followed = silent_after_a_restart(&fake).await;
        fake.break_follows("web-1", "web");
        numbered(&fake, "web-b", 6..=7);
        fake.stop("web-1", "web", "web-b");
        fake.serve("web-1", "web", Some("web-c"), Some("web-b"));
        numbered(&fake, "web-c", 21..=21);
        followed.until("the third instance", has("web-c 21")).await;
        followed.tell(restarted("web-c", "web-b"));
        followed.until("its end", both_ended).await;
        assert_eq!(followed.placed(), THREE);
    }

    #[tokio::test(start_paused = true)]
    async fn an_instance_a_reread_only_told_from_the_last_is_read_to_its_end_before_the_next() {
        let fake = Fake::default();
        let followed = silent_after_a_restart(&fake).await;
        fake.strand("web-1", "web");
        numbered(&fake, "web-b", 6..=7);
        followed.cut();
        asked_for_the_previous(&fake, &followed).await;
        fake.stop("web-1", "web", "web-b");
        fake.serve("web-1", "web", Some("web-c"), Some("web-b"));
        numbered(&fake, "web-c", 21..=21);
        followed.tell(restarted("web-c", "web-b"));
        followed.until("the third instance", has("web-c 21")).await;
        assert_eq!(followed.placed(), THREE);
    }

    #[tokio::test(start_paused = true)]
    async fn what_an_instance_wrote_since_its_log_ended_is_read_where_a_reread_failed() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(&fake, "web-a", 1..=2);
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("two lines", has("web-a 2")).await;
        fake.fail_follow("web-1", "web");
        fake.stop("web-1", "web", "web-a");
        followed
            .until("the failure", failed(ErrorKind::Unavailable))
            .await;
        numbered(&fake, "web-a", 3..=4);
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        numbered(&fake, "web-b", 11..=11);
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the new instance", has("web-b 11")).await;
        assert_eq!(
            followed.placed(),
            [
                "web-a 1", "web-a 2", "web-a 3", "web-a 4", "ended", "web-b 11"
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_instance_whose_first_read_failed_is_read_as_another_than_the_last() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(&fake, "web-a", 1..=2);
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("the first instance", has("web-a 2")).await;
        followed.tell(web(crashed("web-a"), json!({})));
        fake.stop("web-1", "web", "web-a");
        followed.until("its end", has("ended")).await;
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        numbered(&fake, "web-b", 11..=11);
        fake.fail_follow("web-1", "web");
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the new instance", has("web-b 11")).await;
        assert_eq!(fake.reads().len(), 3);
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
    async fn a_change_of_the_pod_asks_for_no_refused_log() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        fake.reject("web-1", "web");
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed
            .until("the refusal", failed(ErrorKind::Unauthorized))
            .await;
        for version in 1..=20 {
            let mut pod = web(running(), json!({}));
            pod["metadata"]["resourceVersion"] = json!(version.to_string());
            followed.tell(pod);
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert_eq!(fake.reads().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn an_instance_that_ended_before_its_refused_log_was_read_is_read_before_the_next() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(&fake, "web-a", 1..=2);
        fake.reject("web-1", "web");
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed
            .until("the refusal", failed(ErrorKind::Unauthorized))
            .await;
        fake.stop("web-1", "web", "web-a");
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        numbered(&fake, "web-b", 11..=11);
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the new instance", has("web-b 11")).await;
        assert_eq!(
            followed.placed(),
            ["web-a 1", "web-a 2", "ended", "web-b 11"]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_instance_the_status_names_no_more_ended_before_lines_read_on_a_stale_status() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-b"), None);
        fake.write("web-1", "web", "web-b", LATE, "web-b 5");
        numbered(&fake, "web-b", 6..=6);
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("a later one's lines", has("web-b 6")).await;
        fake.stop("web-1", "web", "web-b");
        followed.tell(web_b_in_back_off());
        followed.until("both ends", both_ended).await;
        assert_eq!(followed.placed(), ["ended", "web-b 5", "web-b 6", "ended"]);
        assert_eq!(followed.codes(), [None, Some(2)]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_instance_the_status_names_no_more_ended_after_its_lines_of_the_second_the_next_began()
     {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        fake.write("web-1", "web", "web-a", LATE, "web-a 5");
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed.until("its line", has("web-a 5")).await;
        fake.stop("web-1", "web", "web-a");
        fake.serve("web-1", "web", Some("web-b"), None);
        fake.write("web-1", "web", "web-b", LATE + MS, "web-b 5");
        fake.stop("web-1", "web", "web-b");
        followed.tell(web_b_in_back_off());
        followed.until("the next one's line", has("web-b 5")).await;
        assert_eq!(followed.placed()[..3], ["web-a 5", "ended", "web-b 5"]);
    }

    /// web-a wrote two lines, and its log is refused.
    async fn refused_after_two_lines(fake: &Fake) -> Followed {
        fake.serve("web-1", "web", Some("web-a"), None);
        numbered(fake, "web-a", 1..=2);
        let followed = Followed::new(fake, web(running(), json!({})), false);
        followed.until("two lines", has("web-a 2")).await;
        fake.reject("web-1", "web");
        fake.strand("web-1", "web");
        followed.cut();
        followed
            .until("the refusal", failed(ErrorKind::Unauthorized))
            .await;
        followed
    }

    async fn asked_for_the_previous(fake: &Fake, followed: &Followed) {
        followed
            .until("the previous instance is asked for", |_| {
                fake.reads().last().unwrap().1.contains_key("previous")
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_instance_that_came_and_went_while_the_log_was_refused_stands_between_the_others() {
        for told_late in [false, true] {
            let fake = Fake::default();
            let followed = refused_after_two_lines(&fake).await;
            fake.serve("web-1", "web", Some("web-c"), Some("web-b"));
            numbered(&fake, "web-b", 6..=6);
            let crash = T0 + 12 * SECOND + 400 * MS;
            fake.write("web-1", "web", "web-b", crash, "web-b crash");
            fake.stop("web-1", "web", "web-b");
            numbered(&fake, "web-c", 21..=21);
            if told_late {
                followed.until("the third instance", has("web-c 21")).await;
                assert_eq!(
                    followed.entries(),
                    ["web-a 1", "web-a 2", "web-b 6", "web-b crash", "web-c 21"]
                );
            }
            followed.tell(restarted("web-c", "web-b"));
            followed.until("both ends", both_ended).await;
            followed.until("the third instance", has("web-c 21")).await;
            assert_eq!(
                followed.placed(),
                [
                    "web-a 1",
                    "web-a 2",
                    "ended",
                    "web-b 6",
                    "web-b crash",
                    "ended",
                    "web-c 21"
                ]
            );
            assert_eq!(followed.codes(), [None, Some(1)]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_instance_in_its_back_off_ends_after_what_it_wrote_since_a_cut() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        fake.write("web-1", "web", "web-a", T0 + 5 * SECOND, "web-a crash");
        let followed = Followed::new(&fake, web(running(), json!({})), false);
        followed
            .until("the first instance", has("web-a crash"))
            .await;
        fake.stop("web-1", "web", "web-a");
        fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
        fake.write("web-1", "web", "web-b", LATE, "web-b start");
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the second", has("web-b start")).await;

        fake.strand("web-1", "web");
        let crash = T0 + 30 * SECOND + 400 * MS;
        fake.write("web-1", "web", "web-b", crash, "web-b crash");
        fake.stop("web-1", "web", "web-b");
        fake.serve("web-1", "web", Some("web-b"), Some("web-b"));
        followed.cut();
        followed.tell(web_b_in_back_off());
        followed.until("both ends", both_ended).await;
        assert_eq!(
            followed.placed(),
            [
                "web-a crash",
                "ended",
                "web-b start",
                "web-b crash",
                "ended"
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_instance_of_a_moment_ends_after_the_one_before_it() {
        let fake = Fake::default();
        let followed = refused_after_two_lines(&fake).await;
        fake.serve("web-1", "web", Some("web-c"), Some("web-b"));
        fake.write("web-1", "web", "web-b", LATE, "web-b crash");
        fake.stop("web-1", "web", "web-b");
        numbered(&fake, "web-c", 21..=21);
        followed.until("the third instance", has("web-c 21")).await;
        let mut pod = restarted("web-c", "web-b");
        let status = &mut pod["status"]["containerStatuses"][0];
        status["lastState"]["terminated"]["finishedAt"] = json!(rfc3339(T0 + 5 * SECOND));
        followed.tell(pod);
        followed.until("both ends", both_ended).await;
        assert_eq!(followed.codes(), [None, Some(1)]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_instance_the_runtime_lost_ends_after_the_one_before_it() {
        let fake = Fake::default();
        let followed = silent_after_a_restart(&fake).await;
        fake.serve("web-1", "web", Some("web-a"), None);
        fake.stop("web-1", "web", "web-b");
        let waiting = json!({ "waiting": { "reason": "ContainerCreating" } });
        followed.tell(web(waiting, crashed("web-a")));
        followed.until("both ends", both_ended).await;
        assert_eq!(followed.codes(), [Some(1), None]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_done_pod_ends_the_stream_of_an_instance_the_runtime_lost() {
        let lost = json!({ "terminated": {
            "exitCode": 137, "reason": "ContainerStatusUnknown",
            "startedAt": null, "finishedAt": null,
        } });
        for last in [json!({}), crashed("web-a")] {
            let fake = Fake::default();
            fake.serve("web-1", "web", Some("web-b"), None);
            numbered(&fake, "web-b", 6..=7);
            let mut pod = restarted("web-b", "web-a");
            pod["status"]["containerStatuses"][0]["lastState"] = last.clone();
            let followed = Followed::new(&fake, pod, false);
            followed.until("its lines", has("web-b 7")).await;
            fake.stop("web-1", "web", "web-b");
            let mut pod = web(lost.clone(), last);
            pod["status"]["phase"] = json!("Failed");
            followed.tell(pod);
            followed.until("finished", Followed::finished).await;
            assert_eq!(followed.entries(), ["web-b 6", "web-b 7", "ended"]);
            assert_eq!(followed.state(), Some(StreamState::Ended));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_instance_whose_log_was_rotated_before_it_crashed_is_read_to_its_end() {
        for fails in [false, true] {
            let fake = Fake::default();
            let followed = refused_after_two_lines(&fake).await;
            fake.rotate("web-1", "web", "web-a");
            numbered(&fake, "web-a", 4..=5);
            fake.stop("web-1", "web", "web-a");
            fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
            numbered(&fake, "web-b", 11..=11);
            if fails {
                fake.fail_previous("web-1", "web");
            }
            asked_for_the_previous(&fake, &followed).await;
            let told = Instant::now();
            followed.tell(restarted("web-b", "web-a"));
            followed.until("the new instance", has("web-b 11")).await;
            assert!(told.elapsed() < Duration::from_secs(10));
            assert_eq!(
                followed.entries(),
                [
                    "web-a 1", "web-a 2", "web-a 4", "web-a 5", "ended", "web-b 11"
                ]
            );
            assert_eq!(followed.codes(), [Some(1)]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_instance_older_than_one_the_runtime_lost_is_not_read_after_it() {
        for waits in [false, true] {
            let fake = Fake::default();
            fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
            numbered(&fake, "web-a", 1..=2);
            fake.stop("web-1", "web", "web-a");
            numbered(&fake, "web-b", 6..=7);
            let followed = Followed::new(&fake, restarted("web-b", "web-a"), false);
            followed.until("its lines", has("web-b 7")).await;
            fake.stop("web-1", "web", "web-b");
            if waits {
                fake.serve("web-1", "web", Some("web-a"), None);
                let waiting = json!({ "waiting": { "reason": "ContainerCreating" } });
                followed.tell(web(waiting, crashed("web-a")));
                followed.until("its end", has("ended")).await;
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            fake.serve("web-1", "web", Some("web-c"), Some("web-a"));
            numbered(&fake, "web-c", 21..=21);
            followed.tell(restarted("web-c", "web-a"));
            followed.until("the third instance", has("web-c 21")).await;
            assert_eq!(
                followed.placed(),
                ["web-b 6", "web-b 7", "ended", "web-c 21"]
            );
            assert_eq!(followed.codes(), [None]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_instance_that_could_not_start_stands_after_the_one_before_it() {
        let [_, finished] = lived("web-b");
        let not_started = json!({ "terminated": {
            "containerID": "web-b", "exitCode": 128, "reason": "StartError",
            "startedAt": "1970-01-01T00:00:00Z", "finishedAt": finished,
        } });
        for third in [false, true] {
            let fake = Fake::default();
            let followed = refused_after_two_lines(&fake).await;
            let mut pod = web(
                json!({ "waiting": { "reason": "CrashLoopBackOff" } }),
                json!({}),
            );
            if third {
                fake.serve("web-1", "web", Some("web-c"), Some("web-b"));
                numbered(&fake, "web-c", 21..=21);
                pod = restarted("web-c", "web-b");
            } else {
                fake.serve("web-1", "web", Some("web-b"), Some("web-a"));
            }
            fake.stop("web-1", "web", "web-b");
            pod["status"]["containerStatuses"][0]["lastState"] = not_started.clone();
            followed.tell(pod);
            followed.until("both ends", both_ended).await;
            assert_eq!(
                followed.placed()[..4],
                ["web-a 1", "web-a 2", "ended", "ended"]
            );
            assert_eq!(followed.codes(), [None, Some(128)]);
            assert_eq!(followed.ends()[0], T0 + 12 * SECOND);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_later_instances_lines_read_as_the_old_ones_stand_after_its_end() {
        let fake = Fake::default();
        let followed = cut_after_a_late_last_line(&fake).await;
        fake.remove("web-1", "web", "web-a");
        numbered(&fake, "web-b", 11..=11);
        followed.until("the new instance", has("web-b 11")).await;
        followed.tell(restarted("web-b", "web-a"));
        followed.until("the old one's end", has("ended")).await;
        assert_eq!(
            followed.placed(),
            ["web-a 1", "web-a 2", "web-a crash", "ended", "web-b 11"]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_pod_that_leaves_ends_the_wait_of_its_refused_stream() {
        let fake = Fake::default();
        let mut followed = refused_after_two_lines(&fake).await;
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
    async fn a_refused_log_whose_clients_went_and_cannot_be_had_waits_between_its_tries() {
        let fake = Fake::default();
        fake.serve("web-1", "web", Some("web-a"), None);
        fake.reject("web-1", "web");
        let clients = Arc::new(fake.clients());
        let tries = Arc::new(AtomicUsize::new(0));
        let connect: Connect = {
            let (clients, tries) = (Arc::clone(&clients), Arc::clone(&tries));
            Arc::new(move |_context| {
                let tried = tries.fetch_add(1, Ordering::Relaxed);
                let had = if tried == 0 {
                    Ok(Arc::clone(&clients))
                } else {
                    let error = IpcError::new(ErrorCode::CredentialsUntrusted, "not trusted yet");
                    let class = Class::Credential { unanswered: false };
                    Err(ConnectError::new(error, class))
                };
                Box::pin(async move {
                    assert!(tried < 1_000, "it asks without a pause");
                    had
                })
            })
        };
        let pod = web(running(), json!({}));
        let over = Arc::clone(&clients);
        let followed = Followed::through(Hub::new(connect), over, pod, Since::Start, false);
        followed
            .until("the refusal", failed(ErrorKind::Unauthorized))
            .await;
        clients.connections().abandon();
        tokio::time::sleep(Duration::from_secs(60)).await;
        let tries = tries.load(Ordering::Relaxed);
        assert!((10..200).contains(&tries), "{tries} tries in a minute");
        assert!(!followed.finished());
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
