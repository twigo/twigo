use std::convert::Infallible;
use std::future::ready;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use futures::channel::{mpsc, oneshot};
use futures::future::BoxFuture;
use futures::{FutureExt, StreamExt};
use http_body_util::Full;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Status;
use kube::api::TerminalSize;
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, SimplexStream, WriteHalf, split};
use tokio::time::advance;
use twigo_cache::fake::Fake as Cluster;
use twigo_cache::hub::{Hub, Subscription};
use twigo_cache::object::Object;
use twigo_ipc::{ErrorCode, ErrorKind, ShellEnd, ShellEvent, ShellMessage};
use twigo_kube::client::{Budgets, Class, Clients, Pipe};

use super::connect::{Connect, Connected};
use super::{Added, Join, Session, Spec};
use crate::flow::{FRAME_MAX, GATHER};
use crate::refused;

const KIB: usize = 1024;

fn clients(budgets: Budgets) -> Arc<Clients> {
    let service = tower::service_fn(|_| {
        ready(Ok::<_, Infallible>(http::Response::new(Full::new(
            Bytes::new(),
        ))))
    });
    Arc::new(Clients::over(Pipe::new(service), budgets))
}

struct Fake(Mutex<Option<Result<Connected, kube::Error>>>);

impl Connect for Fake {
    fn connect(&self, _spec: &Spec) -> BoxFuture<'static, Result<Connected, kube::Error>> {
        ready(self.0.lock().unwrap().take().expect("connected once")).boxed()
    }
}

struct Process {
    stdout: WriteHalf<SimplexStream>,
    stderr: WriteHalf<SimplexStream>,
    stdin: ReadHalf<SimplexStream>,
    resize: mpsc::Receiver<TerminalSize>,
    status: oneshot::Sender<Status>,
}

fn spec(tty: bool, stdin: bool) -> Spec {
    Spec {
        namespace: "ns".to_owned(),
        pod: "web-1".to_owned(),
        container: "app".to_owned(),
        join: Join::Exec(vec!["sh".to_owned()]),
        stdin,
        tty,
    }
}

fn simplex(size: usize) -> (ReadHalf<SimplexStream>, WriteHalf<SimplexStream>) {
    split(SimplexStream::new_unsplit(size))
}

fn connected(tty: bool) -> (Connected, Process) {
    let (stdout_rx, stdout) = simplex(FRAME_MAX);
    let (stderr_rx, stderr) = simplex(FRAME_MAX);
    let (stdin, stdin_tx) = simplex(FRAME_MAX);
    let (resize_tx, resize) = mpsc::channel(10);
    let (status, status_rx) = oneshot::channel();
    (
        Connected {
            stdout: stdout_rx,
            stderr: (!tty).then_some(stderr_rx),
            stdin: Some(stdin_tx),
            resize: Some(resize_tx),
            status: status_rx.map(Result::ok).boxed(),
            held: Box::new(()),
        },
        Process {
            stdout,
            stderr,
            stdin,
            resize,
            status,
        },
    )
}

struct Harness {
    session: Session,
    clients: Arc<Clients>,
    frames: Arc<Mutex<Vec<ShellMessage>>>,
    relock: Option<oneshot::Sender<()>>,
}

fn harness(spec: Spec, clients: Arc<Clients>, connect: Box<dyn Connect>) -> Harness {
    let (relock, relocked) = oneshot::channel();
    let session = Session::parked(
        Arc::clone(&clients),
        spec,
        relocked.map(|_| ShellEnd::Relocked).boxed(),
        None,
        connect,
    );
    Harness {
        session,
        clients,
        frames: Arc::default(),
        relock: Some(relock),
    }
}

fn parked(tty: bool, budgets: Budgets, to: Result<Connected, kube::Error>) -> Harness {
    harness(
        spec(tty, true),
        clients(budgets),
        Box::new(Fake(Mutex::new(Some(to)))),
    )
}

struct NeverConnects;

impl Connect for NeverConnects {
    fn connect(&self, _spec: &Spec) -> BoxFuture<'static, Result<Connected, kube::Error>> {
        futures::future::pending().boxed()
    }
}

async fn connecting() -> Harness {
    let harness = harness(
        spec(true, true),
        clients(Budgets::default()),
        Box::new(NeverConnects),
    );
    harness.open(80, 24);
    settle().await;
    assert_eq!(harness.events(), vec![ShellEvent::Connecting]);
    harness
}

async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

impl Harness {
    fn relock(&mut self) {
        self.relock.take().unwrap().send(()).unwrap();
    }

    fn open(&self, cols: u16, rows: u16) {
        let frames = Arc::clone(&self.frames);
        self.session
            .open(cols, rows, move |frame| {
                frames.lock().unwrap().push(frame);
                true
            })
            .unwrap();
    }

    /// The events so far, without the output.
    fn events(&self) -> Vec<ShellEvent> {
        self.frames
            .lock()
            .unwrap()
            .iter()
            .filter_map(|frame| match frame {
                ShellMessage::Event(event) => Some(event.clone()),
                ShellMessage::Output(_) => None,
            })
            .collect()
    }

    fn outputs(&self) -> Vec<Vec<u8>> {
        self.frames
            .lock()
            .unwrap()
            .iter()
            .filter_map(|frame| match frame {
                ShellMessage::Output(bytes) => Some(bytes.clone()),
                ShellMessage::Event(_) => None,
            })
            .collect()
    }

    fn sent(&self) -> usize {
        self.outputs().iter().map(Vec::len).sum()
    }

    fn ended(&self) -> Option<ShellEnd> {
        self.events().into_iter().find_map(|event| match event {
            ShellEvent::Ended { end } => Some(end),
            _ => None,
        })
    }

    fn held(&self) -> usize {
        self.clients.usage().borrow().sessions.held
    }
}

async fn running(tty: bool) -> (Harness, Process) {
    let (to, process) = connected(tty);
    let harness = parked(tty, Budgets::default(), Ok(to));
    harness.open(100, 40);
    settle().await;
    assert_eq!(
        harness.events(),
        vec![ShellEvent::Connecting, ShellEvent::Running]
    );
    (harness, process)
}

async fn write(process: &mut Process, data: &[u8]) {
    process.stdout.write_all(data).await.unwrap();
    settle().await;
}

fn status(json: &str) -> Status {
    serde_json::from_str(json).unwrap()
}

const MS: Duration = Duration::from_millis(1);

const SUCCESS: &str = r#"{"status":"Success"}"#;
const EXIT_3: &str = r#"{"status":"Failure","reason":"NonZeroExitCode","details":{"causes":[{"reason":"ExitCode","message":"3"}]}}"#;
const NO_SHELL: &str = r#"{"status":"Failure","reason":"InternalError","code":500,"message":"Internal error occurred: exec: \"bash\": executable file not found in $PATH"}"#;

#[tokio::test(start_paused = true)]
async fn output_after_a_quiet_moment_goes_out_at_once() {
    let (harness, mut process) = running(true).await;
    write(&mut process, b"prompt$ ").await;
    assert_eq!(harness.outputs(), vec![b"prompt$ ".to_vec()]);
    advance(GATHER).await;
    write(&mut process, b"e").await;
    assert_eq!(harness.outputs(), vec![b"prompt$ ".to_vec(), b"e".to_vec()]);
}

#[tokio::test(start_paused = true)]
async fn output_soon_after_a_frame_gathers_into_one_frame() {
    let (harness, mut process) = running(true).await;
    write(&mut process, b"a").await;
    write(&mut process, b"b").await;
    write(&mut process, b"c").await;
    assert_eq!(harness.outputs(), vec![b"a".to_vec()]);
    advance(GATHER - MS).await;
    settle().await;
    assert_eq!(harness.outputs(), vec![b"a".to_vec()]);
    advance(MS * 2).await;
    settle().await;
    assert_eq!(harness.outputs(), vec![b"a".to_vec(), b"bc".to_vec()]);
}

#[tokio::test(start_paused = true)]
async fn an_ack_lets_no_output_out_before_its_time() {
    let (harness, mut process) = running(true).await;
    write(&mut process, b"a").await;
    harness.session.ack(1);
    settle().await;
    write(&mut process, b"b").await;
    assert_eq!(harness.outputs(), vec![b"a".to_vec()]);
    advance(GATHER + MS).await;
    settle().await;
    assert_eq!(harness.outputs(), vec![b"a".to_vec(), b"b".to_vec()]);
}

#[tokio::test(start_paused = true)]
async fn an_ack_for_more_than_was_sent_is_clamped() {
    let (harness, mut process) = running(true).await;
    write(&mut process, b"a").await;
    harness.session.ack(u32::MAX);
    settle().await;
    advance(GATHER + MS).await;
    write(&mut process, b"b").await;
    assert_eq!(harness.outputs(), vec![b"a".to_vec(), b"b".to_vec()]);
}

#[tokio::test(start_paused = true)]
async fn a_frame_is_at_most_64_kib() {
    let (harness, process) = running(true).await;
    let mut stdout = process.stdout;
    tokio::spawn(async move { stdout.write_all(&vec![1; 200 * KIB]).await.unwrap() });
    settle().await;
    advance(GATHER + MS).await;
    settle().await;
    assert_eq!(harness.sent(), 200 * KIB);
    assert!(
        harness
            .outputs()
            .iter()
            .all(|frame| !frame.is_empty() && frame.len() <= FRAME_MAX)
    );
}

struct Flood {
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
    written: Arc<AtomicUsize>,
}

impl Flood {
    fn abort(self) {
        self.task.abort();
    }

    async fn stop_and_close(self) {
        self.stop.send(()).unwrap();
        self.task.await.unwrap();
    }
}

async fn stopped_at_high_water() -> (Harness, Process, Flood) {
    let (harness, mut process) = running(true).await;
    let (_, placeholder) = simplex(1);
    let mut stdout = std::mem::replace(&mut process.stdout, placeholder);
    let (stop, stopped) = oneshot::channel::<()>();
    let written = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&written);
    let task = tokio::spawn(async move {
        let flood = async {
            loop {
                if stdout.write_all(&[7; 32 * KIB]).await.is_err() {
                    return;
                }
                counted.fetch_add(32 * KIB, Ordering::Relaxed);
                tokio::task::yield_now().await;
            }
        };
        tokio::select! {
            _ = stopped => {}
            () = flood => {}
        }
        let _ = stdout.shutdown().await;
    });
    let flood = Flood {
        stop,
        task,
        written,
    };
    for _ in 0..60 {
        settle().await;
        advance(GATHER + MS).await;
    }
    settle().await;
    (harness, process, flood)
}

#[tokio::test(start_paused = true)]
async fn the_reader_stops_at_256_kib_unacknowledged() {
    let (harness, _process, flood) = stopped_at_high_water().await;
    let sent = harness.sent();
    assert!(
        (256 * KIB..=(256 + 64) * KIB).contains(&sent),
        "sent {sent}"
    );
    for _ in 0..200 {
        settle().await;
        advance(GATHER + MS).await;
    }
    assert_eq!(harness.sent(), sent, "stopped");
    flood.abort();
}

#[tokio::test(start_paused = true)]
async fn the_reader_starts_again_below_64_kib() {
    let (harness, _process, flood) = stopped_at_high_water().await;
    let sent = harness.sent();
    let acked = u32::try_from(sent - 65 * KIB).unwrap();
    harness.session.ack(acked);
    for _ in 0..20 {
        settle().await;
        advance(GATHER + MS).await;
    }
    assert_eq!(harness.sent(), sent, "65 KiB unacknowledged is not below");
    harness.session.ack(u32::try_from(2 * KIB).unwrap());
    for _ in 0..20 {
        settle().await;
        advance(GATHER + MS).await;
    }
    assert!(harness.sent() > sent, "resumes below the low mark");
    flood.abort();
}

#[tokio::test(start_paused = true)]
async fn input_passes_while_output_is_stopped_and_output_starts_again_as_acks_come() {
    let (harness, mut process, flood) = stopped_at_high_water().await;
    let sent = harness.sent();
    harness.session.input(vec![3]).await;
    settle().await;
    let mut interrupt = [0_u8; 1];
    tokio::time::timeout(
        Duration::from_secs(1),
        process.stdin.read_exact(&mut interrupt),
    )
    .await
    .expect("input reaches the process while the reader is stopped")
    .unwrap();
    assert_eq!(interrupt, [3]);

    harness.session.ack(u32::try_from(sent).unwrap());
    for _ in 0..20 {
        settle().await;
        advance(GATHER + MS).await;
    }
    assert!(harness.sent() > sent, "acks start the reader again");
    flood.abort();
}

#[tokio::test(start_paused = true)]
async fn input_is_delivered_in_order_and_a_large_paste_does_not_stall_output() {
    let (harness, mut process) = running(true).await;
    harness.session.input(b"one".to_vec()).await;
    harness.session.input(b"two".to_vec()).await;
    settle().await;
    let mut got = [0_u8; 6];
    process.stdin.read_exact(&mut got).await.unwrap();
    assert_eq!(&got, b"onetwo");

    harness.session.input(vec![b'x'; 3 * FRAME_MAX]).await;
    settle().await;
    write(&mut process, b"echo").await;
    assert_eq!(harness.outputs(), vec![b"echo".to_vec()]);
    let mut buffer = vec![0; 3 * FRAME_MAX];
    process.stdin.read_exact(&mut buffer).await.unwrap();
    assert!(buffer.iter().all(|byte| *byte == b'x'));
}

#[tokio::test(start_paused = true)]
async fn all_the_output_goes_before_the_end() {
    let (harness, mut process) = running(true).await;
    write(&mut process, b"first").await;
    write(&mut process, b"gathered").await;
    process.status.send(status(EXIT_3)).unwrap();
    settle().await;
    assert_eq!(harness.ended(), None, "the output has not ended yet");
    process.stdout.write_all(b" last").await.unwrap();
    process.stdout.shutdown().await.unwrap();
    settle().await;
    let frames = harness.frames.lock().unwrap().clone();
    assert_eq!(
        frames.last(),
        Some(&ShellMessage::Event(ShellEvent::Ended {
            end: ShellEnd::Exited { code: 3 }
        }))
    );
    let output: Vec<u8> = harness.outputs().concat();
    assert_eq!(output, b"firstgathered last");
    drop(process.stderr);
}

#[tokio::test(start_paused = true)]
async fn its_end_with_the_reader_stopped_drains_the_rest_without_waiting_for_acks() {
    let (harness, process, flood) = stopped_at_high_water().await;
    let sent = harness.sent();
    process.status.send(status(EXIT_3)).unwrap();
    flood.stop_and_close().await;
    settle().await;
    assert_eq!(harness.ended(), Some(ShellEnd::Exited { code: 3 }));
    assert!(harness.sent() > sent, "what the pipe held went out first");
    let frames = harness.frames.lock().unwrap();
    assert!(matches!(
        frames.last(),
        Some(ShellMessage::Event(ShellEvent::Ended { .. }))
    ));
}

#[tokio::test(start_paused = true)]
async fn a_shell_that_panics_ends_failed_and_is_not_started_again() {
    twigo_panic::inject::arm("pod shell", 1);
    let harness = connecting_with_a_process().await;
    let Some(ShellEnd::Failed { error }) = harness.ended() else {
        panic!("not a failure: {:?}", harness.events());
    };
    assert_eq!(error.code, ErrorCode::InternalPanic);
    assert_eq!(harness.events().len(), 1, "nothing before its end");
    assert_eq!(harness.held(), 0, "its place in the budget is free");
}

async fn connecting_with_a_process() -> Harness {
    let (to, _process) = connected(true);
    let harness = parked(true, Budgets::default(), Ok(to));
    harness.open(100, 40);
    settle().await;
    harness
}

#[tokio::test(start_paused = true)]
async fn an_attach_that_ends_with_success_is_detached_and_a_shell_that_does_exited_0() {
    for (join, expected) in [
        (Join::Attach, ShellEnd::Detached),
        (
            Join::Exec(vec!["sh".to_owned()]),
            ShellEnd::Exited { code: 0 },
        ),
    ] {
        let (to, mut process) = connected(true);
        let harness = harness(
            Spec {
                join,
                ..spec(true, true)
            },
            clients(Budgets::default()),
            Box::new(Fake(Mutex::new(Some(Ok(to))))),
        );
        harness.open(80, 24);
        settle().await;
        process.status.send(status(SUCCESS)).unwrap();
        process.stdout.shutdown().await.unwrap();
        settle().await;
        assert_eq!(harness.ended(), Some(expected));
    }
}

#[tokio::test(start_paused = true)]
async fn a_failure_with_nothing_printed_is_no_shell_and_the_message_is_the_runtimes() {
    let (harness, mut process) = running(true).await;
    process.status.send(status(NO_SHELL)).unwrap();
    process.stdout.shutdown().await.unwrap();
    settle().await;
    assert_eq!(
        harness.ended(),
        Some(ShellEnd::NoShell {
            message: status(NO_SHELL).message.unwrap()
        })
    );
}

#[tokio::test(start_paused = true)]
async fn the_sender_dropped_with_the_pipes_left_open_ends_as_lost_with_no_hang() {
    let (harness, mut process) = running(true).await;
    write(&mut process, b"left over").await;
    drop(process.status);
    settle().await;
    assert_eq!(harness.ended(), Some(ShellEnd::ConnectionLost));
    assert_eq!(harness.outputs().concat(), b"left over");
}

#[tokio::test(start_paused = true)]
async fn a_status_that_never_comes_still_sends_what_the_pipe_held_while_the_reader_was_stopped() {
    let (harness, mut process) = running(true).await;
    let output: Vec<u8> = (0..5 * FRAME_MAX)
        .map(|at| u8::try_from(at % 251).unwrap())
        .collect();
    let (acked, held) = output.split_at(4 * FRAME_MAX);
    for block in acked.chunks(FRAME_MAX) {
        write(&mut process, block).await;
    }
    assert_eq!(harness.sent(), 4 * FRAME_MAX, "the reader has stopped");
    write(&mut process, held).await;
    assert_eq!(harness.sent(), 4 * FRAME_MAX, "the pipe holds the rest");

    drop(process.status);
    settle().await;
    assert_eq!(harness.ended(), Some(ShellEnd::ConnectionLost));
    assert_eq!(harness.sent(), output.len());
    assert!(harness.outputs().concat() == output, "in order, unchanged");
}

#[tokio::test(start_paused = true)]
async fn a_failure_after_output_is_a_lost_connection_with_the_output_before_it() {
    let (harness, mut process) = running(true).await;
    write(&mut process, b"bash: command not found\n").await;
    process.status.send(status(NO_SHELL)).unwrap();
    process.stdout.shutdown().await.unwrap();
    settle().await;
    assert_eq!(harness.ended(), Some(ShellEnd::ConnectionLost));
    assert_eq!(harness.outputs().concat(), b"bash: command not found\n");
}

#[tokio::test(start_paused = true)]
async fn the_output_of_a_session_without_a_tty_is_stdout_and_stderr_together() {
    let (harness, mut process) = running(false).await;
    process.stderr.write_all(b"oops").await.unwrap();
    settle().await;
    assert_eq!(harness.outputs(), vec![b"oops".to_vec()]);
    process.status.send(status(EXIT_3)).unwrap();
    process.stdout.shutdown().await.unwrap();
    process.stderr.shutdown().await.unwrap();
    settle().await;
    assert_eq!(harness.ended(), Some(ShellEnd::Exited { code: 3 }));
}

#[tokio::test(start_paused = true)]
async fn a_wake_ends_the_session_as_lost_with_what_had_gathered() {
    let (harness, mut process) = running(true).await;
    write(&mut process, b"a").await;
    write(&mut process, b"gathered").await;
    harness.clients.connections().wake();
    settle().await;
    assert_eq!(harness.ended(), Some(ShellEnd::ConnectionLost));
    assert_eq!(harness.outputs().concat(), b"agathered");
}

#[tokio::test(start_paused = true)]
async fn a_wake_ends_a_session_still_connecting_as_lost() {
    let harness = connecting().await;
    harness.clients.connections().wake();
    settle().await;
    assert_eq!(harness.ended(), Some(ShellEnd::ConnectionLost));
}

async fn cut_short_at_high_water(cut: impl FnOnce(&mut Harness)) -> (Harness, usize) {
    let (mut harness, _process, flood) = stopped_at_high_water().await;
    let written = flood.written.load(Ordering::Relaxed);
    cut(&mut harness);
    settle().await;
    flood.abort();
    (harness, written)
}

#[tokio::test(start_paused = true)]
async fn a_relock_sends_what_had_gathered_and_not_what_the_pipe_still_held() {
    let (harness, written) = cut_short_at_high_water(Harness::relock).await;
    assert_eq!(harness.ended(), Some(ShellEnd::Relocked));
    assert!(
        written > harness.sent(),
        "{written} written, {} sent",
        harness.sent()
    );
}

#[tokio::test(start_paused = true)]
async fn a_wake_sends_what_had_gathered_and_not_what_the_pipe_still_held() {
    let (harness, written) =
        cut_short_at_high_water(|harness| harness.clients.connections().wake()).await;
    assert_eq!(harness.ended(), Some(ShellEnd::ConnectionLost));
    assert!(
        written > harness.sent(),
        "{written} written, {} sent",
        harness.sent()
    );
}

#[tokio::test(start_paused = true)]
async fn a_new_certificate_leaves_a_running_session_alone() {
    let (harness, mut process) = running(true).await;
    harness.clients.connections().retire();
    settle().await;
    assert_eq!(harness.ended(), None);
    write(&mut process, b"still here").await;
    assert_eq!(harness.outputs().concat(), b"still here");
}

#[tokio::test(start_paused = true)]
async fn a_new_certificate_leaves_a_session_still_connecting_alone() {
    let harness = connecting().await;
    harness.clients.connections().retire();
    settle().await;
    assert_eq!(harness.events(), vec![ShellEvent::Connecting]);
}

#[tokio::test(start_paused = true)]
async fn abandoned_clients_end_the_session_as_lost() {
    let (harness, _process) = running(true).await;
    harness.clients.connections().abandon();
    settle().await;
    assert_eq!(harness.ended(), Some(ShellEnd::ConnectionLost));
}

#[tokio::test(start_paused = true)]
async fn clients_abandoned_before_it_starts_end_it_as_lost_without_connecting() {
    let (to, _process) = connected(true);
    let harness = parked(true, Budgets::default(), Ok(to));
    harness.clients.connections().abandon();
    harness.open(80, 24);
    settle().await;
    assert_eq!(harness.ended(), Some(ShellEnd::ConnectionLost));
    assert_eq!(
        harness.events(),
        vec![ShellEvent::Ended {
            end: ShellEnd::ConnectionLost
        }]
    );
}

#[tokio::test(start_paused = true)]
async fn a_relock_ends_the_session_visibly() {
    let (mut harness, _process) = running(true).await;
    harness.relock();
    settle().await;
    assert_eq!(harness.ended(), Some(ShellEnd::Relocked));
}

#[tokio::test(start_paused = true)]
async fn a_relock_before_it_starts_ends_it_without_connecting() {
    let (to, _process) = connected(true);
    let mut harness = parked(true, Budgets::default(), Ok(to));
    harness.relock();
    harness.open(80, 24);
    settle().await;
    assert_eq!(
        harness.events(),
        vec![ShellEvent::Ended {
            end: ShellEnd::Relocked
        }]
    );
}

#[tokio::test(start_paused = true)]
async fn dropping_the_session_releases_its_permit_at_once() {
    let (harness, process) = running(true).await;
    assert_eq!(harness.held(), 1);
    let usage = harness.clients.usage();
    let Harness { session, .. } = harness;
    drop(session);
    settle().await;
    assert_eq!(usage.borrow().sessions.held, 0);
    drop(process.stdout);
}

#[tokio::test(start_paused = true)]
async fn dropping_a_session_still_connecting_releases_its_permit_at_once() {
    let clients = clients(Budgets::default());
    let usage = clients.usage();
    let session = Session::parked(
        clients,
        spec(true, true),
        futures::future::pending().boxed(),
        None,
        Box::new(NeverConnects),
    );
    session.open(80, 24, |_| true).unwrap();
    settle().await;
    assert_eq!(usage.borrow().sessions.held, 1);
    drop(session);
    settle().await;
    assert_eq!(usage.borrow().sessions.held, 0);
}

#[tokio::test(start_paused = true)]
async fn the_permit_is_held_until_the_session_ends_not_just_until_it_connects() {
    let (harness, mut process) = running(true).await;
    write(&mut process, b"x").await;
    assert_eq!(harness.held(), 1);
    process.status.send(status(EXIT_3)).unwrap();
    process.stdout.shutdown().await.unwrap();
    settle().await;
    assert_eq!(harness.held(), 0);
}

#[tokio::test(start_paused = true)]
async fn over_the_budget_it_says_queued_then_connecting_once_a_place_frees() {
    let budgets = Budgets {
        sessions: 1,
        ..Budgets::default()
    };
    let (first_to, _first_process) = connected(true);
    let first = parked(true, budgets, Ok(first_to));
    let first_clients = Arc::clone(&first.clients);
    first.open(80, 24);
    settle().await;

    let (second_to, _second_process) = connected(true);
    let (relock, relocked) = oneshot::channel::<()>();
    let second = Session::parked(
        first_clients,
        spec(true, true),
        relocked.map(|_| ShellEnd::Relocked).boxed(),
        None,
        Box::new(Fake(Mutex::new(Some(Ok(second_to))))),
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sent = Arc::clone(&events);
    second
        .open(80, 24, move |frame| {
            if let ShellMessage::Event(event) = frame {
                sent.lock().unwrap().push(event);
            }
            true
        })
        .unwrap();
    settle().await;
    assert_eq!(*events.lock().unwrap(), vec![ShellEvent::Queued]);

    drop(first.session);
    settle().await;
    assert_eq!(
        *events.lock().unwrap(),
        vec![
            ShellEvent::Queued,
            ShellEvent::Connecting,
            ShellEvent::Running
        ]
    );
    drop((relock, second));
}

async fn queued() -> (Harness, Harness, Process) {
    let budgets = Budgets {
        sessions: 1,
        ..Budgets::default()
    };
    let (first_to, first_process) = connected(true);
    let first = parked(true, budgets, Ok(first_to));
    first.open(80, 24);
    settle().await;
    let (second_to, _second_process) = connected(true);
    let second = harness(
        spec(true, true),
        Arc::clone(&first.clients),
        Box::new(Fake(Mutex::new(Some(Ok(second_to))))),
    );
    second.open(80, 24);
    settle().await;
    assert_eq!(second.events(), vec![ShellEvent::Queued]);
    (first, second, first_process)
}

#[tokio::test(start_paused = true)]
async fn a_wake_while_queued_leaves_the_session_to_connect_when_a_place_frees() {
    let budgets = Budgets {
        sessions: 1,
        ..Budgets::default()
    };
    let (to, _process) = connected(true);
    let harness = parked(true, budgets, Ok(to));
    let place = harness.clients.admit_session(None).await;
    harness.open(80, 24);
    settle().await;
    assert_eq!(harness.events(), vec![ShellEvent::Queued]);

    harness.clients.connections().wake();
    drop(place);
    settle().await;
    assert_eq!(
        harness.events(),
        vec![
            ShellEvent::Queued,
            ShellEvent::Connecting,
            ShellEvent::Running
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_relock_ends_a_queued_session_without_its_getting_a_place() {
    let (first, mut second, _process) = queued().await;
    second.relock();
    settle().await;
    assert_eq!(
        second.events(),
        vec![
            ShellEvent::Queued,
            ShellEvent::Ended {
                end: ShellEnd::Relocked
            }
        ]
    );
    assert_eq!(first.held(), 1, "the first one keeps its place");
    assert_eq!(first.ended(), None);
}

#[tokio::test(start_paused = true)]
async fn abandoned_clients_end_a_queued_session_without_its_getting_a_place() {
    let (first, second, _process) = queued().await;
    first.clients.connections().abandon();
    settle().await;
    assert_eq!(
        second.events(),
        vec![
            ShellEvent::Queued,
            ShellEvent::Ended {
                end: ShellEnd::ConnectionLost
            }
        ]
    );
    assert_eq!(
        second.held(),
        0,
        "the place the first one left is not taken"
    );
}

#[tokio::test(start_paused = true)]
async fn a_relock_ends_a_session_still_connecting() {
    let mut harness = connecting().await;
    harness.relock();
    settle().await;
    assert_eq!(
        harness.events(),
        vec![
            ShellEvent::Connecting,
            ShellEvent::Ended {
                end: ShellEnd::Relocked
            }
        ]
    );
    assert_eq!(harness.held(), 0);
}

#[tokio::test(start_paused = true)]
async fn abandoned_clients_end_a_session_still_connecting() {
    let harness = connecting().await;
    harness.clients.connections().abandon();
    settle().await;
    assert_eq!(
        harness.events(),
        vec![
            ShellEvent::Connecting,
            ShellEvent::Ended {
                end: ShellEnd::ConnectionLost
            }
        ]
    );
    assert_eq!(harness.held(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_refusal_from_the_connection_reads_as_its_error() {
    let refused = kube::Error::Api(
        kube::core::Status::failure("pods \"p\" is forbidden", "Forbidden")
            .with_code(403)
            .boxed(),
    );
    let harness = parked(true, Budgets::default(), Err(refused));
    harness.open(80, 24);
    settle().await;
    let Some(ShellEnd::Failed { error }) = harness.ended() else {
        panic!("{:?}", harness.events());
    };
    assert_eq!(error.code, ErrorCode::ServerForbidden);
    assert_eq!(harness.held(), 0);
}

fn refusal(code: u16) -> kube::Error {
    kube::Error::Api(
        kube::core::Status::failure("pods \"web-1\" is forbidden: ", "Forbidden")
            .with_code(code)
            .boxed(),
    )
}

fn refused_on(cluster: &Cluster, join: Join, refusal: kube::Error) -> Harness {
    let harness = harness(
        Spec {
            join,
            ..spec(true, true)
        },
        cluster.clients(Budgets::default()),
        Box::new(Fake(Mutex::new(Some(Err(refusal))))),
    );
    harness.open(80, 24);
    harness
}

fn failed(harness: &Harness) -> twigo_ipc::IpcError {
    let Some(ShellEnd::Failed { error }) = harness.ended() else {
        panic!("{:?}", harness.events());
    };
    error
}

async fn refused_as(
    join: Join,
    refusal: kube::Error,
    release: &str,
    emulating: Option<(u32, u32)>,
    grants: &[(&str, &str, &str)],
) -> (twigo_ipc::IpcError, usize) {
    let cluster = Cluster::default();
    cluster.state().git_version = Some(release.to_owned());
    cluster.state().emulating = emulating;
    for (verb, subresource, pod) in grants {
        cluster.allow_on(Some("ns"), verb, "pods", subresource, Some(pod));
    }
    let harness = refused_on(&cluster, join, refusal);
    settle().await;
    (failed(&harness), cluster.count("selfsubjectaccessreviews"))
}

#[tokio::test(start_paused = true)]
async fn a_403_says_which_verb_the_person_lacks_on_the_subresource_of_the_pod_it_opened() {
    for (join, subresource, other) in [
        (Join::Exec(vec!["sh".to_owned()]), "exec", "attach"),
        (Join::Attach, "attach", "exec"),
    ] {
        let get = ("get", subresource, "web-1");
        let create = ("create", subresource, "web-1");
        for (release, grants, code) in [
            ("v1.37.0", vec![], ErrorCode::StreamGetRefused),
            ("v1.37.0", vec![create], ErrorCode::StreamGetRefused),
            ("v1.37.0", vec![get], ErrorCode::StreamCreateRefused),
            ("v1.35.0", vec![get], ErrorCode::StreamCreateRefused),
            ("v1.37.0", vec![get, create], ErrorCode::ServerForbidden),
            ("v1.34.11", vec![], ErrorCode::StreamGetRefused),
            ("v1.34.11", vec![create], ErrorCode::StreamGetRefused),
            ("v1.34.11", vec![get], ErrorCode::ServerForbidden),
            (
                "v1.37.0",
                vec![("get", other, "web-1"), ("create", other, "web-1")],
                ErrorCode::StreamGetRefused,
            ),
            (
                "v1.37.0",
                vec![
                    ("get", subresource, "web-2"),
                    ("create", subresource, "web-2"),
                ],
                ErrorCode::StreamGetRefused,
            ),
        ] {
            let (error, _) = refused_as(join.clone(), refusal(403), release, None, &grants).await;
            let said = format!("{join:?} {release} {grants:?}");
            assert_eq!(error.code, code, "{said}");
            assert_eq!(error.kind, ErrorKind::Forbidden, "{said}");
            assert_eq!(
                error.server.map(|server| server.reason).as_deref(),
                Some("Forbidden"),
                "{said}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_403_follows_the_release_the_server_emulates_not_its_binary() {
    let get = ("get", "exec", "web-1");
    let create = ("create", "exec", "web-1");
    for (release, emulating, grants, code) in [
        ("v1.35.0", (1, 34), vec![get], ErrorCode::ServerForbidden),
        (
            "v1.35.0",
            (1, 34),
            vec![create],
            ErrorCode::StreamGetRefused,
        ),
        (
            "v1.37.0",
            (1, 35),
            vec![get],
            ErrorCode::StreamCreateRefused,
        ),
    ] {
        let join = Join::Exec(vec!["sh".to_owned()]);
        let (error, _) = refused_as(join, refusal(403), release, Some(emulating), &grants).await;
        assert_eq!(error.code, code, "{release} {emulating:?} {grants:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_403_whose_review_fails_stays_the_servers() {
    let cluster = Cluster::default();
    cluster.state().reviews_fail.insert(
        Some("ns".to_owned()),
        http::StatusCode::INTERNAL_SERVER_ERROR,
    );
    let harness = refused_on(&cluster, Join::Attach, refusal(403));
    settle().await;
    assert_eq!(failed(&harness).code, ErrorCode::ServerForbidden);
    assert_eq!(cluster.count("selfsubjectaccessreviews"), 1);
}

#[tokio::test(start_paused = true)]
async fn a_403_stays_the_servers_where_the_release_cannot_be_read() {
    let cluster = Cluster::default();
    cluster.allow_on(Some("ns"), "get", "pods", "attach", Some("web-1"));
    cluster.state().dead = true;
    let harness = refused_on(&cluster, Join::Attach, refusal(403));
    settle().await;
    assert_eq!(failed(&harness).code, ErrorCode::ServerForbidden);
}

#[tokio::test(start_paused = true)]
async fn a_diagnosis_that_outlasts_its_limit_leaves_the_servers_refusal() {
    let hangs: [fn(&Cluster); 2] = [
        |cluster| cluster.state().reviews_take = Duration::from_secs(86_400),
        |cluster| {
            cluster.allow_on(Some("ns"), "get", "pods", "attach", Some("web-1"));
            cluster.state().version_body_hangs = true;
        },
    ];
    for (hang, which) in hangs.into_iter().zip(["a review", "the release"]) {
        let cluster = Cluster::default();
        hang(&cluster);
        let harness = refused_on(&cluster, Join::Attach, refusal(403));
        settle().await;
        advance(refused::LIMIT - Duration::from_millis(1)).await;
        settle().await;
        assert_eq!(harness.ended(), None, "{which}");
        advance(Duration::from_millis(1)).await;
        settle().await;
        assert_eq!(failed(&harness).code, ErrorCode::ServerForbidden, "{which}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_refusal_that_is_no_403_asks_no_review() {
    let (error, reviews) = refused_as(Join::Attach, refusal(404), "v1.37.0", None, &[]).await;
    assert_eq!(error.code, ErrorCode::ServerNotFound);
    assert_eq!(reviews, 0);
}

#[tokio::test(start_paused = true)]
async fn the_size_goes_through_once_the_process_exists_and_after_that_every_change() {
    let (to, mut process) = connected(true);
    let harness = parked(true, Budgets::default(), Ok(to));
    harness.open(100, 40);
    harness.session.resize(120, 50);
    settle().await;
    let size = process.resize.next().await.unwrap();
    assert_eq!((size.width, size.height), (120, 50));
    harness.session.resize(80, 24);
    settle().await;
    let size = process.resize.next().await.unwrap();
    assert_eq!((size.width, size.height), (80, 24));
}

#[tokio::test(start_paused = true)]
async fn a_session_without_a_tty_ignores_resizes() {
    let (harness, mut process) = running(false).await;
    harness.session.resize(80, 24);
    settle().await;
    assert!(process.resize.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn input_of_a_session_whose_process_takes_none_is_dropped() {
    let (to, process) = connected(true);
    let Connected {
        stdout,
        stderr,
        resize,
        status,
        held,
        ..
    } = to;
    let harness = parked(
        true,
        Budgets::default(),
        Ok(Connected {
            stdout,
            stderr,
            stdin: None,
            resize,
            status,
            held,
        }),
    );
    harness.open(80, 24);
    settle().await;
    harness.session.input(b"nowhere".to_vec()).await;
    settle().await;
    assert_eq!(
        harness.events(),
        vec![ShellEvent::Connecting, ShellEvent::Running]
    );
    drop(process.stdout);
}

#[tokio::test(start_paused = true)]
async fn a_session_starts_once() {
    let (harness, _process) = running(true).await;
    let again = harness.session.open(80, 24, |_| true).unwrap_err();
    assert_eq!(again.kind, ErrorKind::Conflict);
}

#[tokio::test(start_paused = true)]
async fn a_window_gone_ends_the_session() {
    let (to, _process) = connected(true);
    let harness = parked(true, Budgets::default(), Ok(to));
    harness
        .session
        .open(80, 24, |frame| !matches!(frame, ShellMessage::Event(_)))
        .unwrap();
    settle().await;
    assert_eq!(harness.held(), 0);
}

/// Hands out the hold's connection, then the shell's, and keeps what each
/// was asked for.
struct Both {
    asked: Arc<Mutex<Vec<Spec>>>,
    connections: Mutex<Vec<Connected>>,
}

impl Connect for Both {
    fn connect(&self, spec: &Spec) -> BoxFuture<'static, Result<Connected, kube::Error>> {
        self.asked.lock().unwrap().push(spec.clone());
        ready(Ok(self.connections.lock().unwrap().remove(0))).boxed()
    }
}

const DEBUGGER: &str = "debugger-x7k2p";
const UID: &str = "6f1d";

struct Debugging {
    harness: Harness,
    cluster: Cluster,
    _hub: Hub,
    asked: Arc<Mutex<Vec<Spec>>>,
    hold: Process,
    /// Ends once the hold's connection is dropped.
    held: oneshot::Receiver<()>,
    shell: Process,
}

fn put(cluster: &Cluster, status: serde_json::Value) {
    put_as(cluster, UID, status);
}

fn put_as(cluster: &Cluster, uid: &str, status: serde_json::Value) {
    cluster.put(
        "",
        "pods",
        Some("ns"),
        serde_json::json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": { "name": "web-1", "namespace": "ns", "uid": uid },
            "status": status,
        }),
    );
}

fn debugger(state: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "phase": "Running",
        "ephemeralContainerStatuses": [
            { "name": "debugger-older", "state": { "running": {} } },
            { "name": DEBUGGER, "state": state },
        ],
    })
}

fn watched(hub: &Hub) -> Subscription<Object> {
    let resource = twigo_kinds::PODS.resource();
    hub.object("kind-a", resource, Some("ns".to_owned()), "web-1")
        .unwrap()
}

fn debugging(cluster: Cluster) -> Debugging {
    let (hub, clients) = cluster.hub(Budgets::default());
    debugging_on(cluster, hub, clients)
}

fn debugging_on(cluster: Cluster, hub: Hub, clients: Arc<Clients>) -> Debugging {
    let pod = watched(&hub);
    let (relock, relocked) = oneshot::channel();
    let (mut to_hold, hold) = connected(false);
    let (holds, held) = oneshot::channel::<()>();
    to_hold.held = Box::new(holds);
    let (to_shell, shell) = connected(true);
    let asked = Arc::default();
    let session = Session::parked(
        Arc::clone(&clients),
        Spec::shell("ns".to_owned(), "web-1".to_owned(), DEBUGGER.to_owned()),
        relocked.map(|_| ShellEnd::Relocked).boxed(),
        Some(Added {
            pod,
            uid: UID.to_owned(),
            place: clients.try_admit(Class::Session).unwrap(),
        }),
        Box::new(Both {
            asked: Arc::clone(&asked),
            connections: Mutex::new(vec![to_hold, to_shell]),
        }),
    );
    let harness = Harness {
        session,
        clients,
        frames: Arc::default(),
        relock: Some(relock),
    };
    harness.open(80, 24);
    Debugging {
        harness,
        cluster,
        _hub: hub,
        asked,
        hold,
        held,
        shell,
    }
}

/// Lets the cluster's changes reach the session.
async fn told() {
    tokio::time::sleep(Duration::from_secs(1)).await;
    settle().await;
}

fn starting(reason: Option<&str>, message: Option<&str>) -> ShellEvent {
    ShellEvent::Starting {
        reason: reason.map(str::to_owned),
        message: message.map(str::to_owned),
    }
}

#[tokio::test(start_paused = true)]
async fn a_debug_container_s_shell_says_what_it_waits_for_and_opens_once_it_is_held() {
    let cluster = Cluster::default();
    put(&cluster, serde_json::json!({ "phase": "Running" }));
    let mut debugging = debugging(cluster);
    told().await;
    let pulling =
        serde_json::json!({ "waiting": { "reason": "ErrImagePull", "message": "no such host" } });
    put(&debugging.cluster, debugger(pulling.clone()));
    told().await;
    put(&debugging.cluster, debugger(pulling));
    told().await;
    assert_eq!(*debugging.asked.lock().unwrap(), Vec::new());

    put(
        &debugging.cluster,
        debugger(serde_json::json!({ "running": {} })),
    );
    told().await;
    assert_eq!(
        debugging.harness.events(),
        vec![
            starting(None, None),
            starting(Some("ErrImagePull"), Some("no such host")),
            ShellEvent::Connecting,
            ShellEvent::Running,
        ]
    );
    let asked = debugging.asked.lock().unwrap().clone();
    let shell = Spec::shell("ns".to_owned(), "web-1".to_owned(), DEBUGGER.to_owned());
    let hold = Spec {
        join: Join::Attach,
        tty: false,
        ..shell.clone()
    };
    assert_eq!(asked, vec![hold, shell]);

    write(&mut debugging.shell, b"/ # ").await;
    assert_eq!(debugging.harness.outputs(), vec![b"/ # ".to_vec()]);
}

#[tokio::test(start_paused = true)]
async fn a_debug_container_is_held_by_a_line_now_and_then_for_as_long_as_its_shell_lasts() {
    let cluster = Cluster::default();
    put(&cluster, debugger(serde_json::json!({ "running": {} })));
    let mut debugging = debugging(cluster);
    told().await;
    let mut lines = [0; 8];
    assert_eq!(debugging.hold.stdin.read(&mut lines).await.unwrap(), 1);
    assert_eq!(&lines[..1], b"\n");
    tokio::time::sleep(Duration::from_secs(45)).await;
    settle().await;
    assert_eq!(debugging.hold.stdin.read(&mut lines).await.unwrap(), 2);

    assert_eq!(debugging.held.try_recv(), Ok(None));

    debugging.shell.status.send(status(SUCCESS)).unwrap();
    debugging.shell.stdout.shutdown().await.unwrap();
    settle().await;
    assert_eq!(
        debugging.harness.ended(),
        Some(ShellEnd::Exited { code: 0 })
    );
    assert_eq!(debugging.held.try_recv(), Err(oneshot::Canceled));
}

#[tokio::test(start_paused = true)]
async fn a_debug_container_that_will_never_run_ends_its_shell_with_why() {
    let code = |end: Option<ShellEnd>| match end {
        Some(ShellEnd::Failed { error }) => error.code,
        other => panic!("{other:?}"),
    };
    let ending = async |status: serde_json::Value| {
        let cluster = Cluster::default();
        put(&cluster, status);
        let debugging = debugging(cluster);
        told().await;
        assert_eq!(*debugging.asked.lock().unwrap(), Vec::new());
        debugging.harness.ended()
    };
    let missing = r#"exec: "sh": executable file not found in $PATH"#;
    for state in ["terminated", "waiting"] {
        let no_shell = serde_json::json!({ state: { "message": missing } });
        assert_eq!(
            ending(debugger(no_shell)).await,
            Some(ShellEnd::NoShell {
                message: missing.to_owned()
            }),
            "{state}"
        );
    }
    let left = serde_json::json!({ "terminated": { "exitCode": 0, "reason": "Completed" } });
    assert_eq!(
        code(ending(debugger(left)).await),
        ErrorCode::DebugContainerEnded
    );
    assert_eq!(
        code(ending(serde_json::json!({ "phase": "Failed" })).await),
        ErrorCode::ShellPodNotRunning
    );

    for replaced in [false, true] {
        let cluster = Cluster::default();
        put(&cluster, serde_json::json!({ "phase": "Running" }));
        let debugging = debugging(cluster);
        told().await;
        debugging.cluster.delete("pods", Some("ns"), "web-1");
        if replaced {
            put_as(
                &debugging.cluster,
                "8c2e",
                serde_json::json!({ "phase": "Running" }),
            );
        }
        told().await;
        assert_eq!(code(debugging.harness.ended()), ErrorCode::TargetGone);
        assert_eq!(debugging.harness.held(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn an_older_pod_of_the_name_is_waited_past_while_its_watch_lags() {
    let cluster = Cluster::default();
    put_as(&cluster, "8c2e", serde_json::json!({ "phase": "Running" }));
    let (hub, clients) = cluster.hub(Budgets::default());
    let _details = watched(&hub);
    told().await;
    cluster.state().unavailable = usize::MAX;
    cluster.end_watches();
    told().await;
    cluster.delete("pods", Some("ns"), "web-1");
    put(&cluster, serde_json::json!({ "phase": "Running" }));

    let debugging = debugging_on(cluster, hub, clients);
    told().await;
    assert_eq!(debugging.harness.events(), vec![starting(None, None)]);
    debugging.cluster.state().unavailable = 0;
    put(
        &debugging.cluster,
        debugger(serde_json::json!({ "running": {} })),
    );
    tokio::time::sleep(Duration::from_secs(60)).await;
    settle().await;
    assert_eq!(
        debugging.harness.events().last(),
        Some(&ShellEvent::Running)
    );
}

#[tokio::test(start_paused = true)]
async fn a_relock_ends_the_wait_for_a_debug_container() {
    let cluster = Cluster::default();
    put(&cluster, serde_json::json!({ "phase": "Running" }));
    let mut debugging = debugging(cluster);
    told().await;
    debugging.harness.relock();
    settle().await;
    assert_eq!(debugging.harness.ended(), Some(ShellEnd::Relocked));
    assert_eq!(*debugging.asked.lock().unwrap(), Vec::new());
    assert_eq!(debugging.harness.held(), 0);
}
