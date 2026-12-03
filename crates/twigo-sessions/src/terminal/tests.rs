use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::sys::signal::{Signal, kill};
use nix::unistd::{Pid, getpgid};
use tempfile::TempDir;
use tokio::sync::mpsc;
use twigo_ipc::{ErrorCode, ShellEnd, ShellEvent, ShellMessage};

use super::{Failures, Spec, Terminal};

const WAIT: Duration = Duration::from_secs(10);

fn spec(dir: &Path, args: &[&str]) -> Spec {
    Spec {
        program: PathBuf::from("/bin/sh"),
        args: args.iter().map(OsString::from).collect(),
        env: [
            ("PATH", "/usr/bin:/bin"),
            ("TERM", "xterm-256color"),
            ("PS1", "$ "),
        ]
        .into_iter()
        .map(|(name, value)| (name.into(), value.into()))
        .chain([("HOME".into(), dir.into())])
        .collect(),
        cwd: dir.to_owned(),
    }
}

fn script(dir: &Path, script: &str) -> Spec {
    spec(dir, &["-c", script])
}

fn interactive(dir: &Path) -> Spec {
    spec(dir, &["-i"])
}

struct Opened {
    terminal: Terminal,
    frames: mpsc::UnboundedReceiver<ShellMessage>,
    output: Vec<u8>,
}

impl Opened {
    fn new(spec: Spec) -> Self {
        let terminal = Terminal::park(spec);
        let (frames, received) = mpsc::unbounded_channel();
        terminal
            .open(80, 24, move |frame| frames.send(frame).is_ok())
            .unwrap();
        Self {
            terminal,
            frames: received,
            output: Vec::new(),
        }
    }

    async fn frame(&mut self) -> ShellMessage {
        tokio::time::timeout(WAIT, self.frames.recv())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "a frame within 10 s, after {:?}",
                    String::from_utf8_lossy(&self.output)
                )
            })
            .expect("the terminal sends until it ends")
    }

    async fn until(&mut self, wanted: &[u8]) {
        while !contains(&self.output, wanted) {
            match self.frame().await {
                ShellMessage::Output(bytes) => {
                    self.terminal.ack(bytes.len() as u32);
                    self.output.extend(bytes);
                }
                ShellMessage::Event(ShellEvent::Running) => {}
                ShellMessage::Event(event) => panic!(
                    "{event:?} before {:?} in {:?}",
                    String::from_utf8_lossy(wanted),
                    String::from_utf8_lossy(&self.output)
                ),
            }
        }
    }

    async fn end(&mut self) -> ShellEnd {
        loop {
            match self.frame().await {
                ShellMessage::Output(bytes) => {
                    self.terminal.ack(bytes.len() as u32);
                    self.output.extend(bytes);
                }
                ShellMessage::Event(ShellEvent::Ended { end }) => return end,
                ShellMessage::Event(_) => {}
            }
        }
    }

    async fn typed(&self, text: &str) {
        self.terminal.input(text.as_bytes().to_vec()).await;
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

async fn wait_for_pid(file: &Path) -> Pid {
    for _ in 0..500 {
        if let Ok(text) = std::fs::read_to_string(file)
            && let Ok(pid) = text.trim().parse()
        {
            return Pid::from_raw(pid);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no pid in {}", file.display());
}

async fn gone(pid: Pid, within: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < within {
        if kill(pid, None) == Err(Errno::ESRCH) || zombie(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

#[cfg(target_os = "linux")]
fn zombie(pid: Pid) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(") ")
            .is_some_and(|(_, rest)| rest.starts_with('Z'))
    })
}

#[cfg(target_os = "macos")]
fn zombie(pid: Pid) -> bool {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = size_of::<libc::proc_bsdinfo>() as i32;
    let read = unsafe {
        libc::proc_pidinfo(
            pid.as_raw(),
            libc::PROC_PIDTBSDINFO,
            0,
            (&raw mut info).cast(),
            size,
        )
    };
    read <= 0 && Errno::last() == Errno::ESRCH
}

#[tokio::test]
async fn it_runs_then_typed_input_reaches_the_shell_and_its_output_comes_back() {
    let dir = TempDir::new().unwrap();
    let mut opened = Opened::new(interactive(dir.path()));
    assert_eq!(
        opened.frame().await,
        ShellMessage::Event(ShellEvent::Running)
    );
    opened.typed("echo $((6 * 7))\n").await;
    opened.until(b"42\r\n").await;
    opened.typed("exit 3\n").await;
    assert_eq!(opened.end().await, ShellEnd::Exited { code: 3 });
}

#[tokio::test]
async fn a_shell_a_signal_ends_says_which() {
    let dir = TempDir::new().unwrap();
    let mut opened = Opened::new(interactive(dir.path()));
    opened.typed("kill -KILL $$\n").await;
    assert_eq!(
        opened.end().await,
        ShellEnd::Signaled {
            signal: "KILL".to_owned()
        }
    );
}

#[tokio::test]
async fn a_terminal_that_panics_ends_failed_and_kills_a_shell_that_ignores_the_hangup() {
    let dir = TempDir::new().unwrap();
    let terminal = Terminal::park(script(
        dir.path(),
        "trap '' HUP; echo $$ > shell.pid; echo output; exec sleep 1000",
    ));
    let (frames, mut received) = mpsc::unbounded_channel();
    terminal
        .open(80, 24, move |frame| {
            assert!(
                !matches!(frame, ShellMessage::Output(_)),
                "a consumer's bug"
            );
            frames.send(frame).is_ok()
        })
        .unwrap();
    let ended = tokio::time::timeout(WAIT, async {
        while let Some(frame) = received.recv().await {
            if let ShellMessage::Event(ShellEvent::Ended { end }) = frame {
                return end;
            }
        }
        panic!("no end");
    })
    .await
    .expect("an end within 10 s");
    let ShellEnd::Failed { error } = ended else {
        panic!("not a failure");
    };
    assert_eq!(error.code, ErrorCode::InternalPanic);
    let shell = wait_for_pid(&dir.path().join("shell.pid")).await;
    assert!(gone(shell, Duration::from_secs(6)).await);
}

#[tokio::test]
async fn a_program_that_cannot_start_ends_failed_in_words() {
    let dir = TempDir::new().unwrap();
    let mut spec = interactive(dir.path());
    spec.program = dir.path().join("missing");
    let mut opened = Opened::new(spec);
    let ShellMessage::Event(ShellEvent::Ended {
        end: ShellEnd::Failed { error },
    }) = opened.frame().await
    else {
        panic!("not a failure");
    };
    assert_eq!(error.code, ErrorCode::TerminalStartFailed);
}

#[tokio::test]
async fn a_resize_reaches_the_program() {
    let dir = TempDir::new().unwrap();
    let mut opened = Opened::new(script(
        dir.path(),
        "trap 'stty size' WINCH; echo ready; while :; do sleep 1 & wait $!; done",
    ));
    opened.until(b"ready\r\n").await;
    opened.terminal.resize(100, 40);
    opened.until(b"40 100\r\n").await;
}

#[tokio::test]
async fn a_full_screen_program_takes_the_alternate_screen_and_keys_and_leaves() {
    let dir = TempDir::new().unwrap();
    let mut opened = Opened::new(script(dir.path(), "exec vi"));
    opened.until(b"\x1b[?1049h").await;
    opened.typed("ihello from vi\x1b").await;
    opened.until(b"hello from vi").await;
    opened.typed(":q!\r").await;
    opened.until(b"\x1b[?1049l").await;
    assert_eq!(opened.end().await, ShellEnd::Exited { code: 0 });
}

#[tokio::test]
async fn closing_hangs_up_the_shell_and_its_foreground_job_at_once() {
    let dir = TempDir::new().unwrap();
    let opened = Opened::new(interactive(dir.path()));
    opened
        .typed("echo $$ > shell.pid; sh -c 'echo $$ > job.pid; exec sleep 1000'\n")
        .await;
    let shell = wait_for_pid(&dir.path().join("shell.pid")).await;
    let job = wait_for_pid(&dir.path().join("job.pid")).await;
    assert_eq!(
        getpgid(Some(job)),
        Ok(job),
        "the job leads a group of its own"
    );
    drop(opened);
    let within = Duration::from_secs(2);
    assert!(gone(shell, within).await, "the shell outlived its hangup");
    assert!(
        gone(job, within).await,
        "the foreground job outlived its hangup"
    );
}

#[tokio::test]
async fn the_foreground_job_of_a_shell_that_ignores_the_hangup_goes_at_once() {
    let dir = TempDir::new().unwrap();
    let opened = Opened::new(interactive(dir.path()));
    opened
        .typed(concat!(
            "trap '' HUP; ",
            r#"perl -e '$SIG{HUP} = "DEFAULT"; open my $f, ">", "job.pid"; print $f $$; close $f; exec "sleep", "1000"'"#,
            "\n",
        ))
        .await;
    let job = wait_for_pid(&dir.path().join("job.pid")).await;
    drop(opened);
    assert!(
        gone(job, Duration::from_secs(2)).await,
        "the job outlived its hangup"
    );
}

#[tokio::test]
async fn a_foreground_job_that_ignores_the_hangup_is_killed_3_s_later() {
    let dir = TempDir::new().unwrap();
    let opened = Opened::new(interactive(dir.path()));
    opened
        .typed("sh -c 'trap \"\" HUP; echo $$ > job.pid; exec sleep 1000'\n")
        .await;
    let job = wait_for_pid(&dir.path().join("job.pid")).await;
    let closed = Instant::now();
    drop(opened);
    assert!(
        !gone(job, Duration::from_millis(2500)).await,
        "killed before 3 s"
    );
    assert!(gone(job, Duration::from_secs(2)).await, "alive after 3 s");
    assert!(closed.elapsed() >= Duration::from_secs(3));
}

#[tokio::test]
async fn a_foreground_pipeline_whose_leader_has_gone_is_killed_3_s_later() {
    let dir = TempDir::new().unwrap();
    let opened = Opened::new(interactive(dir.path()));
    opened
        .typed(concat!(
            "trap '' HUP; true | ",
            r#"perl -e '$SIG{HUP} = "IGNORE"; open my $f, ">", "job.pid"; print $f $$; close $f; sleep 1000'"#,
            "\n",
        ))
        .await;
    let job = wait_for_pid(&dir.path().join("job.pid")).await;
    let group = getpgid(Some(job)).unwrap();
    assert_ne!(group, job, "perl does not lead its pipeline's group");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        kill(group, None),
        Err(Errno::ESRCH),
        "the leader was reaped"
    );
    drop(opened);
    let gone_early = gone(job, Duration::from_millis(2500)).await;
    let gone_later = gone(job, Duration::from_secs(2)).await;
    let _ = kill(job, Signal::SIGKILL);
    assert!(!gone_early, "killed before 3 s");
    assert!(gone_later, "the pipeline outlived the kill");
}

#[tokio::test]
async fn a_hangup_as_the_app_quits_reaches_both_groups_at_once_and_kills_nothing_later() {
    let dir = TempDir::new().unwrap();
    let opened = Opened::new(interactive(dir.path()));
    opened
        .typed(concat!(
            "echo $$ > shell.pid; trap '' HUP; ",
            r#"perl -e '$SIG{HUP} = "DEFAULT"; open my $f, ">", "job.pid"; print $f $$; close $f; exec "sleep", "1000"'"#,
            "\n",
        ))
        .await;
    let shell = wait_for_pid(&dir.path().join("shell.pid")).await;
    let job = wait_for_pid(&dir.path().join("job.pid")).await;
    opened.terminal.hang_up();
    let job_ended = gone(job, Duration::from_secs(2)).await;
    let shell_spared = !gone(shell, Duration::from_secs(4)).await;
    let _ = kill(shell, Signal::SIGKILL);
    assert!(job_ended, "the foreground job outlived the hangup");
    assert!(shell_spared, "killed after the hangup");
}

#[tokio::test]
async fn the_group_of_a_shell_that_ignores_the_hangup_is_killed_3_s_later() {
    let dir = TempDir::new().unwrap();
    let opened = Opened::new(script(
        dir.path(),
        "trap '' HUP; echo $$ > shell.pid; while :; do sleep 0.1; done",
    ));
    let shell = wait_for_pid(&dir.path().join("shell.pid")).await;
    drop(opened);
    assert!(
        !gone(shell, Duration::from_millis(2500)).await,
        "killed before 3 s"
    );
    assert!(gone(shell, Duration::from_secs(2)).await, "alive after 3 s");
}

#[tokio::test]
async fn a_terminal_closed_after_its_shell_ended_signals_nothing() {
    let dir = TempDir::new().unwrap();
    let mut opened = Opened::new(script(
        dir.path(),
        "trap '' HUP; echo $$ > shell.pid; sleep 1000 & echo $! > job.pid; exit 0",
    ));
    assert_eq!(opened.end().await, ShellEnd::Exited { code: 0 });
    let shell = wait_for_pid(&dir.path().join("shell.pid")).await;
    let job = wait_for_pid(&dir.path().join("job.pid")).await;
    assert_eq!(
        getpgid(Some(job)),
        Ok(shell),
        "the job is in the group that bears the shell's pid"
    );
    drop(opened);
    let spared = !gone(job, Duration::from_secs(4)).await;
    let _ = kill(job, Signal::SIGKILL);
    assert!(spared, "the group that bears the shell's pid was signalled");
}

#[tokio::test]
async fn a_job_left_writing_meets_a_closed_terminal_once_its_shell_ended() {
    let dir = TempDir::new().unwrap();
    let mut opened = Opened::new(script(
        dir.path(),
        "trap '' HUP; yes & echo $! > job.pid; exit 0",
    ));
    assert_eq!(opened.end().await, ShellEnd::Exited { code: 0 });
    let job = wait_for_pid(&dir.path().join("job.pid")).await;
    let ended = gone(job, Duration::from_secs(2)).await;
    let _ = kill(job, Signal::SIGKILL);
    assert!(ended, "the job still writes to the terminal");
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "writes /proc/sys/kernel/ns_last_pid, which needs CAP_SYS_ADMIN: crates/twigo-sessions/linux.sh runs it privileged"]
async fn a_terminal_closed_after_its_shell_ended_spares_whoever_has_its_pid_now() {
    let dir = TempDir::new().unwrap();
    let mut opened = Opened::new(script(dir.path(), "echo $$ > shell.pid; exit 0"));
    assert_eq!(opened.end().await, ShellEnd::Exited { code: 0 });
    let shell = wait_for_pid(&dir.path().join("shell.pid")).await;
    assert_eq!(kill(shell, None), Err(Errno::ESRCH), "reaped");
    let mut other = leading_a_group_as(shell);
    drop(opened);
    tokio::time::sleep(Duration::from_secs(4)).await;
    let ended = other.try_wait().unwrap();
    other.kill().unwrap();
    other.wait().unwrap();
    assert_eq!(ended, None, "the process that has the shell's pid now");
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "writes /proc/sys/kernel/ns_last_pid, which needs CAP_SYS_ADMIN: crates/twigo-sessions/linux.sh runs it privileged"]
async fn a_group_that_takes_the_foreground_job_s_id_within_the_grace_is_spared() {
    let dir = TempDir::new().unwrap();
    let opened = Opened::new(interactive(dir.path()));
    opened
        .typed(concat!(
            "trap '' HUP; ",
            r#"perl -e '$SIG{HUP} = "DEFAULT"; open my $f, ">", "job.pid"; print $f $$; close $f; exec "sleep", "1000"'"#,
            "\n",
        ))
        .await;
    let job = wait_for_pid(&dir.path().join("job.pid")).await;
    assert_eq!(getpgid(Some(job)), Ok(job), "the job leads its group");
    drop(opened);
    let start = Instant::now();
    while kill(job, None) != Err(Errno::ESRCH) {
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "the job was reaped"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let mut other = leading_a_group_as(job);
    tokio::time::sleep(Duration::from_secs(4)).await;
    let ended = other.try_wait().unwrap();
    other.kill().unwrap();
    other.wait().unwrap();
    assert_eq!(ended, None, "the group that has the job's id now");
}

/// A `sleep` that leads a process group of its own, given `pid` through
/// `ns_last_pid`.
#[cfg(target_os = "linux")]
fn leading_a_group_as(pid: Pid) -> std::process::Child {
    use std::os::unix::process::CommandExt;
    for _ in 0..50 {
        std::fs::write(
            "/proc/sys/kernel/ns_last_pid",
            (pid.as_raw() - 1).to_string(),
        )
        .unwrap();
        let mut child = std::process::Command::new("sleep")
            .arg("1000")
            .process_group(0)
            .spawn()
            .unwrap();
        if child.id() == pid.as_raw().unsigned_abs() {
            return child;
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }
    panic!("{pid} was not given to another process group");
}

#[test]
fn a_terminal_dropped_with_its_runtime_gone_hangs_up_its_foreground_job_at_once() {
    let dir = TempDir::new().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (opened, job) = runtime.block_on(async {
        let opened = Opened::new(interactive(dir.path()));
        opened
            .typed(concat!(
                "trap '' HUP; ",
                r#"perl -e '$SIG{HUP} = "DEFAULT"; open my $f, ">", "job.pid"; print $f $$; close $f; exec "sleep", "1000"'"#,
                "\n",
            ))
            .await;
        let job = wait_for_pid(&dir.path().join("job.pid")).await;
        (opened, job)
    });
    drop(runtime);
    drop(opened);
    let waiting = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    assert!(
        waiting.block_on(gone(job, Duration::from_secs(2))),
        "the job outlived its hangup"
    );
}

#[test]
fn a_terminal_dropped_with_its_runtime_gone_hangs_up_at_once_and_kills_nothing_later() {
    let dir = TempDir::new().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (opened, job) = runtime.block_on(async {
        let mut opened = Opened::new(script(
            dir.path(),
            "trap '' HUP; sh -c 'echo $$ > job.pid; exec sleep 1000' & echo started; wait",
        ));
        opened.until(b"started").await;
        let job = wait_for_pid(&dir.path().join("job.pid")).await;
        (opened, job)
    });
    drop(runtime);
    let closed = Instant::now();
    drop(opened);
    assert!(
        closed.elapsed() < Duration::from_millis(100),
        "the drop blocked"
    );
    let waiting = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let survived = !waiting.block_on(gone(job, Duration::from_secs(4)));
    assert!(survived, "killed with no runtime");
    kill(job, nix::sys::signal::Signal::SIGKILL).unwrap();
}

#[tokio::test]
async fn output_the_shell_left_unread_when_it_exited_arrives_once_acks_come() {
    let dir = TempDir::new().unwrap();
    let mut spec = spec(
        dir.path(),
        &[
            "-f",
            "-c",
            "head -c 262144 /dev/zero | tr '\\0' x; sleep 1; touch printing; printf '%0512d' 0",
        ],
    );
    spec.program = PathBuf::from("/bin/zsh");
    let mut opened = Opened::new(spec);
    let mut unacked = Vec::new();
    while unacked.iter().map(Vec::len).sum::<usize>() < 256 << 10 {
        match opened.frame().await {
            ShellMessage::Output(bytes) => unacked.push(bytes),
            ShellMessage::Event(ShellEvent::Running) => {}
            ShellMessage::Event(event) => panic!("{event:?} before 256 KiB"),
        }
    }
    while !dir.path().join("printing").exists() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let unread = if cfg!(target_os = "macos") { 1500 } else { 300 };
    tokio::time::sleep(Duration::from_millis(unread)).await;
    for bytes in unacked {
        opened.terminal.ack(bytes.len() as u32);
        opened.output.extend(bytes);
    }
    assert_eq!(opened.end().await, ShellEnd::Exited { code: 0 });
    let count = |byte| opened.output.iter().filter(|b| **b == byte).count();
    assert_eq!((count(b'x'), count(b'0')), (256 << 10, 512));
}

#[test]
fn a_shell_started_from_a_thread_that_blocks_sigint_still_takes_ctrl_c() {
    let dir = TempDir::new().unwrap();
    let spec = script(dir.path(), "echo ready; exec sleep 30");
    std::thread::spawn(move || {
        let mut blocked = nix::sys::signal::SigSet::empty();
        blocked.add(nix::sys::signal::Signal::SIGINT);
        blocked.thread_block().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut opened = Opened::new(spec);
            opened.until(b"ready\r\n").await;
            let typed = Instant::now();
            opened.typed("\x03").await;
            assert_eq!(
                opened.end().await,
                ShellEnd::Signaled {
                    signal: "INT".to_owned()
                }
            );
            assert!(typed.elapsed() < Duration::from_secs(1));
        });
    })
    .join()
    .unwrap();
}

/// A descriptor open on exec, numbered above the one `ls` opens to list
/// the descriptors, which takes the lowest free number.
fn leak() -> i32 {
    let leaked = unsafe { libc::fcntl(2, libc::F_DUPFD, 100) };
    assert!(leaked >= 100);
    leaked
}

#[tokio::test]
async fn a_descriptor_twigo_holds_open_on_exec_does_not_reach_the_shell() {
    let leaked = leak();
    let listing = if cfg!(target_os = "macos") {
        "ls /dev/fd"
    } else {
        "ls /proc/self/fd"
    };
    let dir = TempDir::new().unwrap();
    let mut opened = Opened::new(script(dir.path(), listing));
    assert_eq!(opened.end().await, ShellEnd::Exited { code: 0 });
    unsafe { libc::close(leaked) };
    let mut held: Vec<i32> = String::from_utf8_lossy(&opened.output)
        .split_whitespace()
        .map(|fd| fd.parse().unwrap())
        .collect();
    held.sort_unstable();
    assert!(held.starts_with(&[0, 1, 2]), "{held:?}");
    assert!(!held.contains(&leaked), "{leaked} in {held:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_terminal_starts_where_close_range_is_refused_and_holds_no_descriptor_of_twigo_s() {
    let leaked = leak();
    let dir = TempDir::new().unwrap();
    let spec = script(dir.path(), "ls /proc/self/fd");
    let held = std::thread::spawn(move || {
        refuse(libc::SYS_close_range, libc::ENOSYS);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut opened = Opened::new(spec);
            let end = opened.end().await;
            (end, String::from_utf8_lossy(&opened.output).into_owned())
        })
    })
    .join()
    .unwrap();
    unsafe { libc::close(leaked) };
    assert_eq!(held.0, ShellEnd::Exited { code: 0 }, "{}", held.1);
    let held: Vec<i32> = held
        .1
        .split_whitespace()
        .map(|fd| fd.parse().unwrap())
        .collect();
    assert!(!held.contains(&leaked), "{leaked} in {held:?}");
}

#[cfg(target_os = "linux")]
fn refuse(syscall: libc::c_long, errno: i32) {
    let statement = |code: u32, jt: u8, jf: u8, k: u32| libc::sock_filter {
        code: code as u16,
        jt,
        jf,
        k,
    };
    let mut filter = [
        statement(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 0, 0),
        statement(
            libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K,
            0,
            1,
            syscall as u32,
        ),
        statement(
            libc::BPF_RET | libc::BPF_K,
            0,
            0,
            libc::SECCOMP_RET_ERRNO | errno as u32,
        ),
        statement(libc::BPF_RET | libc::BPF_K, 0, 0, libc::SECCOMP_RET_ALLOW),
    ];
    let program = libc::sock_fprog {
        len: filter.len() as u16,
        filter: filter.as_mut_ptr(),
    };
    unsafe {
        assert_eq!(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0), 0);
        assert_eq!(
            libc::prctl(
                libc::PR_SET_SECCOMP,
                libc::SECCOMP_MODE_FILTER,
                &raw const program
            ),
            0
        );
    }
}

#[test]
fn ptys_opened_from_many_threads_at_once_all_open() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let failed: usize = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..32)
            .map(|_| {
                scope.spawn(|| {
                    let _runtime = runtime.enter();
                    (0..100).filter(|_| super::spawn::open().is_err()).count()
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .sum()
    });
    assert_eq!(failed, 0);
}

#[test]
fn a_write_or_a_resize_that_fails_after_one_that_worked_starts_a_run_of_its_own() {
    let logged = twigo_log::capture();
    let mut failures = Failures::default();
    let broken = || Err(std::io::ErrorKind::BrokenPipe.into());
    failures.write(&broken());
    failures.write(&broken());
    failures.write(&Ok(1));
    failures.write(&broken());
    failures.resize(&Err::<(), _>("gone"));
    failures.resize(&Err::<(), _>("gone"));
    failures.resize(&Ok::<_, &str>(()));
    failures.resize(&Err::<(), _>("gone"));
    drop(failures);

    let told: Vec<_> = logged
        .lines()
        .iter()
        .map(|line| {
            (
                line["fields"]["message"].as_str().unwrap().to_owned(),
                line["fields"]["count"].as_u64(),
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            ("could not write to a terminal".to_owned(), None),
            ("more writes to a terminal failed".to_owned(), Some(1)),
            ("could not write to a terminal".to_owned(), None),
            ("could not resize a terminal".to_owned(), None),
            ("more resizes of a terminal failed".to_owned(), Some(1)),
            ("could not resize a terminal".to_owned(), None),
        ]
    );
}
