use std::io::{BufRead, BufReader, Read};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::time::Instant;

use super::*;

const BINARY: &str = env!("CARGO_BIN_EXE_twigo-devhost");

const KUBECONFIG: &str = "apiVersion: v1
kind: Config
clusters:
- name: kind-a
  cluster:
    server: https://127.0.0.1:6443
users:
- name: kind-a
  user:
    token: secret
contexts:
- name: kind-a
  context:
    cluster: kind-a
    user: kind-a
current-context: kind-a
";

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Running {
    fn start(dir: &Path, armed: Option<&str>) -> Self {
        for made in ["home", "tmp"] {
            std::fs::create_dir(dir.join(made)).unwrap();
        }
        std::fs::write(dir.join("kubeconfig"), KUBECONFIG).unwrap();
        let mut command = Command::new(BINARY);
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", dir.join("home"))
            .env("TMPDIR", dir.join("tmp"))
            .env("TWIGO_KUBECONFIG", dir.join("kubeconfig"))
            .env("TWIGO_DEVHOST_TOKEN", TOKEN)
            .env("TWIGO_DEVHOST_ORIGINS", ORIGIN)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if let Some(name) = armed {
            command.env("TWIGO_PANIC", name).stderr(Stdio::piped());
        }
        Self(command.spawn().unwrap())
    }

    /// Waits for the ready line, and gives the port in it and the rest of stdout.
    async fn listening(&mut self) -> (u16, BufReader<ChildStdout>) {
        let mut stdout = BufReader::new(self.0.stdout.take().unwrap());
        let (line, stdout) = tokio::task::spawn_blocking(move || {
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            (line, stdout)
        })
        .await
        .unwrap();
        let port = line
            .strip_prefix("twigo-devhost listening on ws://127.0.0.1:")
            .and_then(|rest| rest.strip_suffix('\n'))
            .and_then(|port| port.parse().ok())
            .unwrap_or_else(|| panic!("{line:?}"));
        (port, stdout)
    }

    fn signal(&self, signal: &str) {
        let pid = self.0.id().to_string();
        let sent = Command::new("kill").args([signal, &pid]).status().unwrap();
        assert!(sent.success());
    }

    fn ended(&mut self) -> ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "the host ends within 20 s");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn directories(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir.join("tmp"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn it_prints_where_it_listens_serves_there_and_ends_on_a_signal_or_a_closed_stdin_removing_its_directory()
 {
    for end in ["-INT", "-TERM", "-HUP", "stdin"] {
        let dir = tempfile::tempdir().unwrap();
        let mut host = Running::start(dir.path(), None);
        let (port, mut stdout) = host.listening().await;
        let [made] = &directories(dir.path())[..] else {
            panic!("one directory");
        };
        assert!(made.starts_with("twigo-devhost-"), "{made}");
        let mut page = Page::open(port).await;
        assert_eq!(
            page.answer(1, "state_load", Value::Null).await,
            json!({"id": 1, "ok": {"app": {}, "spaces": {}}})
        );

        match end {
            "stdin" => drop(host.0.stdin.take()),
            signal => host.signal(signal),
        }
        assert!(host.ended().success(), "{end}");
        let mut rest = String::new();
        stdout.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "", "{end}");
        assert!(directories(dir.path()).is_empty(), "{end}");
    }
}

#[test]
fn it_refuses_to_start_without_its_variables_and_says_which() {
    let output = Command::new(BINARY).env_clear().output().unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("TWIGO_KUBECONFIG, TWIGO_DEVHOST_TOKEN, TWIGO_DEVHOST_ORIGINS"),
        "{stderr}"
    );
}

#[test]
fn it_answers_dump_env_before_it_reads_its_variables() {
    let output = Command::new(BINARY)
        .env_clear()
        .env("TWIGO_SEEN", "yes")
        .args(["--dump-env", "<<", ">>"])
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("TWIGO_SEEN") && stdout.contains("yes"),
        "{stdout}"
    );
}

#[cfg(feature = "inject")]
#[test]
fn a_duty_that_keeps_panicking_ends_the_host_with_a_failure_that_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Running::start(dir.path(), Some("unlock expiry"));

    assert_eq!(host.ended().code(), Some(1));
    let mut stderr = String::new();
    host.0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    assert!(
        stderr.contains("twigo-devhost cannot go on: unlock expiry cannot go on"),
        "{stderr}"
    );
    assert!(directories(dir.path()).is_empty());
}
