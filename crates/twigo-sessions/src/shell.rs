//! A shell in a container, or an attach to its main process (ARCHITECTURE
//! 4.6). The core keeps a session parked for the plan that made it, and
//! starting it holds one place of the cluster's sessions for its whole life
//! (3.2), which a debug container's holds while parked too. The session's
//! output comes in frames, sized for the terminal by what it has
//! acknowledged.

mod connect;
mod debug;
mod ending;

use std::sync::{Arc, Mutex};

use bytes::Bytes;
use futures::future::BoxFuture;
use futures::{FutureExt, Stream, StreamExt};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Status;
use tokio::io::{AsyncWriteExt, SimplexStream, WriteHalf};
use tokio::sync::watch;
use tokio_util::io::ReaderStream;
use tokio_util::task::AbortOnDropHandle;
use twigo_ipc::{ErrorCode, IpcError, ShellEnd, ShellEvent, ShellMessage};
use twigo_kube::client::{Clients, Waiting};
use twigo_panic::contain;

use crate::console::{Ask, Commands, Handle, Heard, Out, Source, pump};
use crate::flow::FRAME_MAX;
use crate::refused;
use connect::{Connect, Connected, Kube};
pub use debug::{Added, HELD};
use ending::ending;

/// `sh` exists wherever a shell can run at all; a person's `exit 1` can never
/// start a second shell, as it would after a retry on failure, because `exec`
/// replaces this one.
pub const SHELL: [&str; 3] = [
    "sh",
    "-c",
    "export TERM=xterm-256color; command -v bash >/dev/null && exec bash || exec sh",
];

/// What it runs in the container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Join {
    Exec(Vec<String>),
    Attach,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub namespace: String,
    pub pod: String,
    pub container: String,
    pub join: Join,
    pub stdin: bool,
    pub tty: bool,
}

impl Spec {
    /// A shell in the container, on a terminal.
    pub fn shell(namespace: String, pod: String, container: String) -> Self {
        Self {
            namespace,
            pod,
            container,
            join: Join::Exec(SHELL.map(str::to_owned).into()),
            stdin: true,
            tty: true,
        }
    }
}

/// A session: parked until [`Session::open`], ended by its process, by the
/// context turning read-only or the connection going, and for good when
/// dropped.
pub struct Session {
    parked: Mutex<Option<Parked>>,
    _task: Mutex<Option<AbortOnDropHandle<()>>>,
    handle: Handle,
}

struct Parked {
    clients: Arc<Clients>,
    connect: Box<dyn Connect>,
    spec: Spec,
    ends: BoxFuture<'static, ShellEnd>,
    debug: Option<Added>,
    commands: Commands,
}

impl Session {
    /// Holds a session to start on `clients`. `ends` says how it ends once
    /// its context no longer lets it run.
    pub fn park(clients: Arc<Clients>, spec: Spec, ends: BoxFuture<'static, ShellEnd>) -> Self {
        let connect = Box::new(Kube(clients.sessions.clone()));
        Self::parked(clients, spec, ends, None, connect)
    }

    /// [`Session::park`] for a shell in a debug container that runs
    /// [`HELD`]: it starts once the kubelet has started the container, which
    /// ends with it.
    pub fn debug(
        clients: Arc<Clients>,
        spec: Spec,
        ends: BoxFuture<'static, ShellEnd>,
        added: Added,
    ) -> Self {
        let connect = Box::new(Kube(clients.sessions.clone()));
        Self::parked(clients, spec, ends, Some(added), connect)
    }

    fn parked(
        clients: Arc<Clients>,
        spec: Spec,
        ends: BoxFuture<'static, ShellEnd>,
        debug: Option<Added>,
        connect: Box<dyn Connect>,
    ) -> Self {
        let (handle, commands) = Handle::new();
        Self {
            parked: Mutex::new(Some(Parked {
                clients,
                connect,
                spec,
                ends,
                debug,
                commands,
            })),
            _task: Mutex::default(),
            handle,
        }
    }

    /// Starts it with the terminal's size. Needs the runtime, as it spawns
    /// its task.
    pub fn open(
        &self,
        cols: u16,
        rows: u16,
        send: impl FnMut(ShellMessage) -> bool + Send + 'static,
    ) -> Result<(), IpcError> {
        let parked = self.parked.lock().expect("shell lock").take();
        let Some(parked) = parked else {
            return Err(IpcError::new(
                ErrorCode::SessionStarted,
                "this shell has started already",
            ));
        };
        self.handle.resize(cols, rows);
        #[expect(
            clippy::disallowed_methods,
            reason = "an item: `serve` runs under contain; a panic ends the shell `Failed`, and dropping it aborts the task"
        )]
        let task = AbortOnDropHandle::new(tokio::spawn(serve(parked, send)));
        *self._task.lock().expect("shell lock") = Some(task);
        Ok(())
    }

    /// Queues what the person typed, waiting while it is full, so a paste
    /// never outruns the process. Nothing is sent once it has ended.
    pub fn input(&self, data: Vec<u8>) -> impl Future<Output = ()> + Send + use<> {
        self.handle.input(data)
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        self.handle.resize(cols, rows);
    }

    /// Counts what the terminal has parsed.
    pub fn ack(&self, bytes: u32) {
        self.handle.ack(bytes);
    }
}

/// Runs the session; if it panics, it ends `Failed`, and nothing starts it
/// again.
async fn serve(parked: Parked, mut send: impl FnMut(ShellMessage) -> bool + Send) {
    if contain("pod shell", run(parked, &mut send)).await.is_err() {
        send(ShellMessage::Event(ShellEvent::Ended {
            end: ShellEnd::Failed {
                error: IpcError::panicked("this shell"),
            },
        }));
    }
}

/// The session's life: in the queue, or waiting for its debug container if
/// it has one, whose place was taken before the container was added; then
/// connecting, then running; every step also ends as `ends` says or on the clients going, and once it connects, on a
/// change of the network under them. Its socket is on the sessions client,
/// whose connections are not tracked, so a retirement ends nothing: a new
/// certificate or a failed probe retires connections it never used.
async fn run(parked: Parked, mut send: impl FnMut(ShellMessage) -> bool + Send) {
    let Parked {
        clients,
        connect,
        spec,
        mut ends,
        debug,
        commands,
    } = parked;
    let mut abandoned = std::pin::pin!(clients.connections().abandoned());
    let mut network = clients.connections().network();
    macro_rules! end {
        ($end:expr) => {{
            send(ShellMessage::Event(ShellEvent::Ended { end: $end }));
            return;
        }};
    }
    let holding = debug.is_some().then(|| debug::holding(&spec));
    let _permit = if let Some(Added {
        mut pod,
        uid,
        place,
    }) = debug
    {
        let started = tokio::select! {
            biased;
            end = &mut ends => end!(end),
            () = &mut abandoned => end!(ShellEnd::ConnectionLost),
            started = debug::started(&mut pod, &uid, &spec, &mut send) => started,
        };
        match started {
            Some(Ok(())) => place,
            Some(Err(end)) => end!(end),
            None => return,
        }
    } else {
        let (queued, mut waiting) = watch::channel(false);
        let told = Waiting(Arc::new(move |is| {
            queued.send_replace(is);
        }));
        let admit = clients.admit_session(Some(&told));
        let mut admit = std::pin::pin!(admit);
        loop {
            tokio::select! {
                biased;
                end = &mut ends => end!(end),
                () = &mut abandoned => end!(ShellEnd::ConnectionLost),
                permit = &mut admit => break permit,
                Ok(()) = waiting.changed() => {
                    if *waiting.borrow_and_update()
                        && !send(ShellMessage::Event(ShellEvent::Queued))
                    {
                        return;
                    }
                }
            }
        }
    };
    if !send(ShellMessage::Event(ShellEvent::Connecting)) {
        return;
    }
    network.borrow_and_update();
    let connected = tokio::select! {
        biased;
        end = &mut ends => end!(end),
        () = &mut abandoned => end!(ShellEnd::ConnectionLost),
        _ = network.changed() => end!(ShellEnd::ConnectionLost),
        connected = async {
            let hold = match &holding {
                Some(main) => debug::hold(open(connect.as_ref(), &clients, main).await?).boxed(),
                None => std::future::pending().boxed(),
            };
            Ok((hold, open(connect.as_ref(), &clients, &spec).await?))
        } => connected,
    };
    let (hold, connected) = match connected {
        Ok(connected) => connected,
        Err(error) => end!(ShellEnd::Failed { error }),
    };
    if !send(ShellMessage::Event(ShellEvent::Running)) {
        return;
    }
    let (source, _held) = remote(connected, &spec);
    let cut = async move {
        tokio::select! {
            _ = network.changed() => ShellEnd::ConnectionLost,
            () = &mut abandoned => ShellEnd::ConnectionLost,
            end = &mut ends => end,
            never = hold => match never {},
        }
    };
    pump(source, commands, cut, send).await;
}

async fn open(
    connect: &dyn Connect,
    clients: &Clients,
    spec: &Spec,
) -> Result<Connected, IpcError> {
    match connect.connect(spec).await {
        Ok(connected) => Ok(connected),
        Err(error) => {
            let subresource = match spec.join {
                Join::Exec(_) => "exec",
                Join::Attach => "attach",
            };
            Err(refused::diagnose(clients, &spec.namespace, &spec.pod, subresource, &error).await)
        }
    }
}

/// The stdout and stderr of a process as one stream of chunks.
fn output(
    stdout: tokio::io::ReadHalf<SimplexStream>,
    stderr: Option<tokio::io::ReadHalf<SimplexStream>>,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send + Unpin {
    let stdout = ReaderStream::with_capacity(stdout, FRAME_MAX);
    match stderr {
        Some(stderr) => {
            futures::stream::select(stdout, ReaderStream::with_capacity(stderr, FRAME_MAX))
                .left_stream()
        }
        None => stdout.right_stream(),
    }
}

async fn write_some(
    stdin: &mut Option<WriteHalf<SimplexStream>>,
    data: &[u8],
) -> std::io::Result<usize> {
    match stdin {
        Some(stdin) => stdin.write(data).await,
        None => Ok(data.len()),
    }
}

type Resize = futures::channel::mpsc::Sender<kube::api::TerminalSize>;

async fn set_size(resize: &mut Option<Resize>, size: Option<(u16, u16)>) {
    if let (Some(resize), Some((width, height))) = (resize.as_mut(), size) {
        let size = kube::api::TerminalSize { width, height };
        let _ = futures::SinkExt::send(resize, size).await;
    }
}

/// A connected process, as the console reads it.
struct Remote<O> {
    output: O,
    stdin: Option<WriteHalf<SimplexStream>>,
    resize: Option<Resize>,
    status: BoxFuture<'static, Option<Status>>,
    /// The chunk last read, which the console takes by reference.
    chunk: Bytes,
    printed: bool,
    /// It ran our command rather than joined a container's main process.
    shell: bool,
}

/// The source for `connected`, and what keeps the process alive.
fn remote(
    connected: Connected,
    spec: &Spec,
) -> (
    Remote<impl Stream<Item = std::io::Result<Bytes>> + Send + Unpin>,
    Box<dyn Send>,
) {
    let Connected {
        stdout,
        stderr,
        stdin,
        resize,
        status,
        held,
    } = connected;
    let source = Remote {
        output: output(stdout, stderr),
        stdin,
        resize: resize.filter(|_| spec.tty),
        status,
        chunk: Bytes::new(),
        printed: false,
        shell: matches!(spec.join, Join::Exec(_)),
    };
    (source, held)
}

impl<O: Stream<Item = std::io::Result<Bytes>> + Send + Unpin> Source for Remote<O> {
    /// The status, once it came before the end of the output.
    type Over = Option<Option<Status>>;

    async fn next(&mut self, ask: Ask<'_>) -> Heard<'_, Self::Over> {
        // So a quiet process holds no buffer.
        self.chunk = Bytes::new();
        tokio::select! {
            chunk = self.output.next(), if ask.read => match chunk {
                Some(Ok(bytes)) => {
                    self.printed |= !bytes.is_empty();
                    self.chunk = bytes;
                    Heard::Output(&self.chunk)
                }
                Some(Err(_)) | None => Heard::Over(None),
            },
            status = &mut self.status => Heard::Over(Some(status)),
            written = write_some(&mut self.stdin, ask.write), if !ask.write.is_empty() => {
                if written.is_err() {
                    self.stdin = None;
                }
                Heard::Wrote(written)
            }
            () = set_size(&mut self.resize, ask.resize), if ask.resize.is_some() => Heard::Resized,
        }
    }

    async fn finish<F: FnMut(ShellMessage) -> bool + Send>(
        mut self,
        over: Self::Over,
        out: &mut Out<F>,
    ) -> Option<ShellEnd> {
        // A status comes before the end of the output, and its absence after it
        // or never: kube drops its writers without closing them on an error.
        let status = match over {
            Some(status) => status,
            None => self.status.await,
        };
        let complete = status.is_some();
        loop {
            let chunk = if complete {
                self.output.next().await
            } else {
                match self.output.next().now_or_never() {
                    Some(chunk) => chunk,
                    None => break,
                }
            };
            match chunk {
                Some(Ok(bytes)) => {
                    self.printed |= !bytes.is_empty();
                    out.read(&bytes)?;
                }
                Some(Err(_)) | None => break,
            }
        }
        out.flush()?;
        Some(ending(status.as_ref(), self.printed, self.shell))
    }
}

#[cfg(test)]
mod tests;
