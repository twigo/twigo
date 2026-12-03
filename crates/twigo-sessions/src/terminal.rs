//! A terminal on this machine (ARCHITECTURE 4.6): a program on a pty of its
//! own, parked until it is opened with the terminal's size. Its output goes
//! out by the same flow as a shell's in a pod, in the same frames; it ends
//! when the program exits, with what the pty still held, and dropping it
//! hangs up whatever runs on it.

mod hangup;
mod spawn;
#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nix::errno::Errno;
use nix::sys::signal::Signal;
use pty_process::{Pty, Size};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};
use twigo_ipc::{ErrorCode, IpcError, ShellEnd, ShellEvent, ShellMessage};
use twigo_log::Repeats;
use twigo_panic::contain;

use crate::console::{Ask, Commands, Handle, Heard, Out, Source, pump};
use crate::flow::FRAME_MAX;
use hangup::{Hangup, Then};

/// How long output may still come once the program exited, from a job that
/// holds the pty; VS Code waits 200 ms for it.
const DRAIN: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// The whole environment: nothing comes from Twigo's own.
    pub env: Vec<(OsString, OsString)>,
    pub cwd: PathBuf,
}

/// A terminal: parked until [`Terminal::open`], ended by its program, and
/// hung up when dropped.
pub struct Terminal {
    parked: Mutex<Option<Parked>>,
    running: Mutex<Option<Running>>,
    handle: Handle,
}

struct Parked {
    spec: Spec,
    commands: Commands,
}

struct Running {
    task: JoinHandle<()>,
    hangup: Arc<Hangup>,
}

impl Terminal {
    pub fn park(spec: Spec) -> Self {
        let (handle, commands) = Handle::new();
        Self {
            parked: Mutex::new(Some(Parked { spec, commands })),
            running: Mutex::default(),
            handle,
        }
    }

    /// Starts the program with the terminal's size, which says `Running`, or
    /// ends `Failed` in words when it cannot start. Needs the runtime, as it
    /// spawns.
    pub fn open(
        &self,
        cols: u16,
        rows: u16,
        mut send: impl FnMut(ShellMessage) -> bool + Send + 'static,
    ) -> Result<(), IpcError> {
        let parked = self.parked.lock().expect("terminal lock").take();
        let Some(Parked { spec, commands }) = parked else {
            return Err(IpcError::new(
                ErrorCode::SessionStarted,
                "this terminal has started already",
            ));
        };
        self.handle.resize(cols, rows);
        let spawned = match spawn::spawn(&spec, Size::new(rows, cols)) {
            Ok(spawned) => spawned,
            Err(error) => {
                let error = IpcError::new(
                    ErrorCode::TerminalStartFailed,
                    format!("could not start {}: {error}", spec.program.display()),
                );
                send(ShellMessage::Event(ShellEvent::Ended {
                    end: ShellEnd::Failed { error },
                }));
                return Ok(());
            }
        };
        let spawn::Spawned { pty, slave, hangup } = spawned;
        let hangup = Arc::new(hangup);
        #[expect(
            clippy::disallowed_methods,
            reason = "an item: the pump runs under contain; a panic hangs the program up and ends the terminal `Failed`"
        )]
        let task = tokio::spawn({
            let hangup = Arc::clone(&hangup);
            async move {
                if !send(ShellMessage::Event(ShellEvent::Running)) {
                    return;
                }
                let source = Local::new(pty, slave, &hangup);
                if contain(
                    "terminal",
                    pump(source, commands, std::future::pending(), &mut send),
                )
                .await
                .is_err()
                {
                    hangup.hang_up(Then::Kill);
                    send(ShellMessage::Event(ShellEvent::Ended {
                        end: ShellEnd::Failed {
                            error: IpcError::panicked("this terminal"),
                        },
                    }));
                }
            }
        });
        *self.running.lock().expect("terminal lock") = Some(Running { task, hangup });
        Ok(())
    }

    /// Queues what the person typed, waiting while it is full, so a paste
    /// never outruns the program. Nothing is sent once it has ended.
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

    /// Hangs up at once and kills nothing later, as the app quits: the
    /// process ends before a kill would come.
    pub fn hang_up(&self) {
        if let Some(running) = &*self.running.lock().expect("terminal lock") {
            running.hangup.hang_up(Then::Quit);
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let running = self.running.get_mut().expect("terminal lock").take();
        if let Some(Running { task, hangup }) = running {
            hangup.hang_up(Then::Kill);
            task.abort();
        }
    }
}

/// The failures of a session after the first of each kind, said when it ends.
#[derive(Default)]
struct Failures {
    writes: Repeats,
    resizes: Repeats,
}

impl Failures {
    /// Says how a write went: the first failure of a run when it happens, and
    /// how many followed it once a write works again.
    fn write(&mut self, written: &std::io::Result<usize>) {
        match written {
            Ok(_) => self.writes_ended(),
            Err(error) if self.writes.failed() => {
                tracing::warn!(%error, "could not write to a terminal");
            }
            Err(_) => {}
        }
    }

    fn writes_ended(&mut self) {
        if let Some(count) = self.writes.ended() {
            tracing::warn!(count, "more writes to a terminal failed");
        }
    }

    /// Says how a resize went, as [`Failures::write`] does for a write.
    fn resize<T>(&mut self, resized: &Result<T, impl std::fmt::Display>) {
        match resized {
            Ok(_) => self.resizes_ended(),
            Err(error) if self.resizes.failed() => {
                tracing::warn!(%error, "could not resize a terminal");
            }
            Err(_) => {}
        }
    }

    fn resizes_ended(&mut self) {
        if let Some(count) = self.resizes.ended() {
            tracing::warn!(count, "more resizes of a terminal failed");
        }
    }
}

impl Drop for Failures {
    fn drop(&mut self) {
        self.writes_ended();
        self.resizes_ended();
    }
}

/// A program on a pty, as the console reads it.
struct Local<'a> {
    pty: Pty,
    slave: OwnedFd,
    hangup: &'a Hangup,
    buffer: Vec<u8>,
    failures: Failures,
    /// Twigo holds a slave of its own, so the end of the output is the exit,
    /// never a read's end.
    readable: bool,
}

impl<'a> Local<'a> {
    fn new(pty: Pty, slave: OwnedFd, hangup: &'a Hangup) -> Self {
        Self {
            pty,
            slave,
            hangup,
            buffer: vec![0; FRAME_MAX],
            failures: Failures::default(),
            readable: true,
        }
    }
}

impl Source for Local<'_> {
    type Over = std::io::Result<ExitStatus>;

    async fn next(&mut self, ask: Ask<'_>) -> Heard<'_, Self::Over> {
        let (mut reader, mut writer) = self.pty.split();
        if let Some((cols, rows)) = ask.resize {
            self.failures.resize(&writer.resize(Size::new(rows, cols)));
            return Heard::Resized;
        }
        loop {
            tokio::select! {
                read = reader.read(&mut self.buffer), if ask.read && self.readable => match read {
                    Ok(n) if n > 0 => return Heard::Output(&self.buffer[..n]),
                    _ => self.readable = false,
                },
                exited = self.hangup.exit() => return Heard::Over(exited),
                written = writer.write(ask.write), if !ask.write.is_empty() => {
                    self.failures.write(&written);
                    return Heard::Wrote(written);
                }
            }
        }
    }

    /// What the pty still holds goes out, as flow allows, until a read would
    /// block or [`DRAIN`] after the exit; Twigo's side of the pty closes, so a
    /// job left writing meets a closed terminal, and the end comes last.
    async fn finish<F: FnMut(ShellMessage) -> bool + Send>(
        mut self,
        exited: Self::Over,
        out: &mut Out<F>,
    ) -> Option<ShellEnd> {
        let end = match exited {
            Ok(status) => ending(status),
            Err(error) => ShellEnd::Failed {
                error: IpcError::new(
                    ErrorCode::TerminalWaitFailed,
                    format!("could not learn how the shell ended: {error}"),
                ),
            },
        };

        let deadline = Instant::now() + DRAIN;
        while self.readable && Instant::now() < deadline {
            if out.reading() {
                match nix::unistd::read(self.pty.as_fd(), &mut self.buffer) {
                    Ok(n) if n > 0 => out.read(&self.buffer[..n])?,
                    Err(Errno::EINTR) => {}
                    // EAGAIN once it has given all that was written.
                    _ => break,
                }
                continue;
            }
            tokio::select! {
                settled = out.settle() => settled?,
                () = sleep_until(deadline) => break,
            }
        }
        out.flush()?;
        drop((self.pty, self.slave));
        Some(end)
    }
}

fn ending(status: ExitStatus) -> ShellEnd {
    match status.code() {
        Some(code) => ShellEnd::Exited { code },
        None => ShellEnd::Signaled {
            signal: name(
                status
                    .signal()
                    .expect("a status from wait is an exit or a signal"),
            ),
        },
    }
}

/// A signal as `kill -l` names it, `KILL`; by its number where Twigo knows
/// no name, as for Linux's real-time signals.
fn name(signal: i32) -> String {
    match Signal::try_from(signal) {
        Ok(signal) => signal.as_str().trim_start_matches("SIG").to_owned(),
        Err(_) => signal.to_string(),
    }
}
