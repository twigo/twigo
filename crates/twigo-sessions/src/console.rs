//! What a shell in a pod and a terminal on this machine share (ARCHITECTURE
//! 4.6): the handle the webview types, resizes and acknowledges through, and
//! the pump that runs a process's output out by [`Flow`] while input, resizes
//! and acknowledgements stay live.

use std::io;
use std::pin::pin;

use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep_until};
use twigo_ipc::{ShellEnd, ShellEvent};

use crate::flow::Flow;

const INPUT_QUEUE: usize = 32;

/// What a session sends its window.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    Output(Vec<u8>),
    Event(ShellEvent),
}

/// What the webview tells a console.
pub(crate) struct Handle {
    input: mpsc::Sender<Vec<u8>>,
    acks: watch::Sender<u64>,
    size: watch::Sender<(u16, u16)>,
}

/// What a console is told by the webview.
pub(crate) struct Commands {
    input: mpsc::Receiver<Vec<u8>>,
    acks: watch::Receiver<u64>,
    size: watch::Receiver<(u16, u16)>,
}

impl Handle {
    pub(crate) fn new() -> (Self, Commands) {
        let (input, input_rx) = mpsc::channel(INPUT_QUEUE);
        let (acks, acks_rx) = watch::channel(0);
        let (size, size_rx) = watch::channel((0, 0));
        (
            Self { input, acks, size },
            Commands {
                input: input_rx,
                acks: acks_rx,
                size: size_rx,
            },
        )
    }

    pub(crate) fn input(&self, data: Vec<u8>) -> impl Future<Output = ()> + Send + use<> {
        let input = self.input.clone();
        async move {
            let _ = input.send(data).await;
        }
    }

    pub(crate) fn resize(&self, cols: u16, rows: u16) {
        self.size.send_replace((cols, rows));
    }

    pub(crate) fn ack(&self, bytes: u32) {
        self.acks
            .send_modify(|total| *total = total.saturating_add(u64::from(bytes)));
    }
}

/// What the pump asks of its source for one turn.
pub(crate) struct Ask<'a> {
    /// The output may be read: the webview has parsed enough of what was
    /// sent.
    pub read: bool,
    /// What the person typed and the source has not taken yet.
    pub write: &'a [u8],
    /// The size to set.
    pub resize: Option<(u16, u16)>,
}

/// What a source answers.
pub(crate) enum Heard<'a, O> {
    Output(&'a [u8]),
    /// How much of what was asked to write it took, or why it took none.
    Wrote(io::Result<usize>),
    Resized,
    /// Nothing more comes out of the process: it ended, or it printed its
    /// last.
    Over(O),
}

/// A process behind a console: it prints, takes what is typed and a size, and
/// ends.
pub(crate) trait Source: Send {
    /// What it says once the process is over.
    type Over: Send;

    /// What happens next, among what `ask` allows. The pump drops it whenever
    /// something else is ready first, so it holds nothing it has not
    /// answered.
    fn next<'a>(&'a mut self, ask: Ask<'_>) -> impl Future<Output = Heard<'a, Self::Over>> + Send;

    /// After `Over`: what the process still holds goes out through `out`,
    /// gathered output flushed, and the answer is how the session ended; none
    /// once the window has gone.
    fn finish<F: FnMut(Frame) -> bool + Send>(
        self,
        over: Self::Over,
        out: &mut Out<F>,
    ) -> impl Future<Output = Option<ShellEnd>> + Send;
}

/// A console's output on its way to the window: what has gathered and what
/// the webview has parsed of it.
pub(crate) struct Out<F> {
    flow: Flow,
    acks: watch::Receiver<u64>,
    seen_acks: u64,
    send: F,
}

impl<F: FnMut(Frame) -> bool> Out<F> {
    fn new(mut acks: watch::Receiver<u64>, send: F) -> Self {
        let seen_acks = *acks.borrow_and_update();
        Self {
            flow: Flow::default(),
            acks,
            seen_acks,
            send,
        }
    }

    pub(crate) fn reading(&mut self) -> bool {
        self.flow.reading()
    }

    /// Sends what was read, as flow allows; none once the window has gone.
    pub(crate) fn read(&mut self, bytes: &[u8]) -> Option<()> {
        let frames = self.flow.read(bytes, Instant::now());
        self.output(frames)
    }

    /// Sends what has gathered; none once the window has gone.
    pub(crate) fn flush(&mut self) -> Option<()> {
        let frame = self.flow.flush(Instant::now());
        self.output(frame)
    }

    /// Waits for the webview's next acknowledgement or for what has gathered
    /// to be due, and acts on it; none once the window or the handle has gone.
    pub(crate) async fn settle(&mut self) -> Option<()> {
        let due = self.flow.due();
        tokio::select! {
            changed = self.acks.changed() => {
                if changed.is_err() {
                    return None;
                }
                let total = *self.acks.borrow_and_update();
                self.flow.ack(total - self.seen_acks);
                self.seen_acks = total;
                Some(())
            }
            () = sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => self.flush(),
        }
    }

    fn output(&mut self, frames: impl IntoIterator<Item = Vec<u8>>) -> Option<()> {
        for frame in frames {
            if !(self.send)(Frame::Output(frame)) {
                return None;
            }
        }
        Some(())
    }

    fn end(&mut self, end: ShellEnd) {
        (self.send)(Frame::Event(ShellEvent::Ended { end }));
    }
}

/// Runs a process until it ends or is ended: output goes out by [`Flow`], and
/// everything else stays live while output is stopped, which blocks kube's
/// whole loop until the reader drains it. `cut` ends it from outside, at
/// once, with what had gathered flushed.
pub(crate) async fn pump<S: Source>(
    source: S,
    commands: Commands,
    cut: impl Future<Output = ShellEnd> + Send,
    send: impl FnMut(Frame) -> bool + Send,
) {
    let Commands { input, acks, size } = commands;
    let mut out = Out::new(acks, send);
    if let Some(end) = drive(source, input, size, cut, &mut out).await {
        out.end(end);
    }
}

async fn drive<S: Source, F: FnMut(Frame) -> bool + Send>(
    mut source: S,
    mut input: mpsc::Receiver<Vec<u8>>,
    mut size: watch::Receiver<(u16, u16)>,
    cut: impl Future<Output = ShellEnd>,
    out: &mut Out<F>,
) -> Option<ShellEnd> {
    let mut cut = pin!(cut);
    let mut writing: Vec<u8> = Vec::new();
    let mut resize = Some(*size.borrow_and_update());
    let over = loop {
        let read = out.reading();
        tokio::select! {
            heard = source.next(Ask { read, write: &writing, resize }) => match heard {
                Heard::Output(bytes) => out.read(bytes)?,
                Heard::Wrote(Ok(n)) => { writing.drain(..n); }
                Heard::Wrote(Err(_)) => writing.clear(),
                Heard::Resized => resize = None,
                Heard::Over(over) => break over,
            },
            settled = out.settle() => settled?,
            data = input.recv(), if writing.is_empty() => match data {
                Some(data) => writing = data,
                None => return None,
            },
            changed = size.changed() => {
                if changed.is_err() {
                    return None;
                }
                resize = Some(*size.borrow_and_update());
            }
            end = &mut cut => {
                out.flush()?;
                return Some(end);
            }
        }
    };
    source.finish(over, out).await
}
