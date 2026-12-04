use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::time::Instant;

use super::*;

const BINARY: &str = env!("CARGO_BIN_EXE_twigo-devhost");

fn kubeconfig(contexts: &[&str]) -> String {
    let mut config = String::from("apiVersion: v1\nkind: Config\nclusters:\n");
    for name in contexts {
        config.push_str(&format!(
            "- name: {name}\n  cluster:\n    server: https://127.0.0.1:6443\n"
        ));
    }
    config.push_str("users:\n");
    for name in contexts {
        config.push_str(&format!("- name: {name}\n  user:\n    token: secret\n"));
    }
    config.push_str("contexts:\n");
    for name in contexts {
        config.push_str(&format!(
            "- name: {name}\n  context:\n    cluster: {name}\n    user: {name}\n"
        ));
    }
    config.push_str(&format!("current-context: {}\n", contexts[0]));
    config
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Running {
    fn start(dir: &Path, armed: Option<&str>) -> Self {
        let mut command = Self::command(dir);
        if let Some(name) = armed {
            command.env("TWIGO_PANIC", name).stderr(Stdio::piped());
        }
        Self(command.spawn().unwrap())
    }

    fn seeded(dir: &Path, seed: &Path) -> Self {
        let mut command = Self::command(dir);
        command
            .env("TWIGO_DEVHOST_SEED", seed)
            .stderr(Stdio::piped());
        Self(command.spawn().unwrap())
    }

    fn serving_mcp(dir: &Path, socket: &Path) -> Self {
        let mut command = Self::command(dir);
        command.env("TWIGO_DEVHOST_MCP", socket);
        Self(command.spawn().unwrap())
    }

    fn with_agents_home(dir: &Path, home: &Path) -> Self {
        let mut command = Self::command(dir);
        command
            .env("HOME", home)
            .env("XDG_RUNTIME_DIR", home.join("run"));
        Self(command.spawn().unwrap())
    }

    fn command(dir: &Path) -> Command {
        for made in ["home", "home/.kube", "tmp"] {
            std::fs::create_dir(dir.join(made)).unwrap();
        }
        let given = kubeconfig(&["kind-a", "prod-eu", "kwok-b"]);
        std::fs::write(dir.join("kubeconfig"), given).unwrap();
        let kept = kubeconfig(&["prod-home"]);
        std::fs::write(dir.join("home/.kube/config"), kept).unwrap();
        let mut command = Command::new(BINARY);
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", dir.join("home"))
            .env("TMPDIR", dir.join("tmp"))
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .env("TWIGO_KUBECONFIG", dir.join("kubeconfig"))
            .env("TWIGO_DEVHOST_TOKEN", TOKEN)
            .env("TWIGO_DEVHOST_ORIGIN", ORIGIN)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        command
    }

    /// Waits for the ready line, and gives the address in it and the rest of stdout.
    async fn listening(&mut self) -> (SocketAddr, BufReader<ChildStdout>) {
        let mut stdout = BufReader::new(self.0.stdout.take().unwrap());
        let (line, stdout) = tokio::task::spawn_blocking(move || {
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            (line, stdout)
        })
        .await
        .unwrap();
        let address = line
            .strip_prefix("twigo-devhost listening on ws://")
            .and_then(|rest| rest.strip_suffix('\n'))
            .and_then(|address| address.parse().ok())
            .unwrap_or_else(|| panic!("{line:?}"));
        (address, stdout)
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
        let (address, mut stdout) = host.listening().await;
        let [made] = &directories(dir.path())[..] else {
            panic!("one directory");
        };
        assert!(made.starts_with("twigo-devhost-"), "{made}");
        let mut page = Page::open(address.port()).await;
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

#[tokio::test(flavor = "multi_thread")]
async fn it_listens_on_loopback_only_and_says_where() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Running::start(dir.path(), None);

    let (address, _) = host.listening().await;

    assert_eq!(address.ip(), Ipv4Addr::LOCALHOST);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_serves_only_the_kind_and_kwok_contexts_of_the_kubeconfig_it_is_given() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Running::start(dir.path(), None);
    let (address, _) = host.listening().await;
    let mut page = Page::open(address.port()).await;

    page.send(1, "contexts_watch", Value::Null).await;
    let answer = loop {
        let frame = page.json().await;
        if frame["id"] == 1 {
            break frame;
        }
    };

    let names: Vec<&str> = answer["ok"]["contexts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|context| context["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["kind-a", "kwok-b"]);
}

#[test]
fn it_refuses_to_start_without_its_variables_and_says_which() {
    let output = Command::new(BINARY).env_clear().output().unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("TWIGO_KUBECONFIG, TWIGO_DEVHOST_TOKEN, TWIGO_DEVHOST_ORIGIN"),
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

#[tokio::test(flavor = "multi_thread")]
async fn it_serves_mcp_on_the_socket_it_is_given_and_answers_a_client_it_does_not_know_as_not_connected()
 {
    use rmcp::ServiceExt;
    use rmcp::model::{CallToolRequestParams, ContentBlock};

    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agents").join("mcp.sock");
    let mut host = Running::serving_mcp(dir.path(), &socket);
    host.listening().await;
    let deadline = Instant::now() + Duration::from_secs(20);
    while !socket.exists() {
        assert!(
            Instant::now() < deadline,
            "the socket is served within 20 s"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let client = "00000000000000000000000000000001".parse().unwrap();
    let (agent, shim) = tokio::io::duplex(1 << 16);
    let (input, output) = tokio::io::split(shim);
    tokio::spawn(async move { twigo_mcp::run(&socket, &client, input, output).await });
    let agent = ().serve(agent).await.unwrap();
    let told = agent
        .call_tool(CallToolRequestParams::new("contexts"))
        .await
        .unwrap();
    assert_eq!(told.is_error, Some(true));
    let [ContentBlock::Text(said)] = &told.content[..] else {
        panic!("one text block");
    };
    let said: Value = serde_json::from_str(&said.text).unwrap();
    assert_eq!(said["code"], "mcp.not-connected");
}

struct Shim(Child);

impl Drop for Shim {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Shim {
    fn start(words: &[String], home: &Path) -> Self {
        let child = Command::new(&words[0])
            .args(&words[1..])
            .env_clear()
            .env("HOME", home)
            .env("XDG_RUNTIME_DIR", home.join("run"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        Self(child)
    }

    fn ask(&mut self, lines: &[&str], answers: usize) -> Vec<Value> {
        let stdin = self.0.stdin.as_mut().unwrap();
        for line in lines {
            writeln!(stdin, "{line}").unwrap();
        }
        let stdout = self.0.stdout.as_mut().unwrap();
        let mut read = BufReader::new(stdout);
        (0..answers)
            .map(|_| {
                let mut line = String::new();
                read.read_line(&mut line).unwrap();
                serde_json::from_str(&line).unwrap_or_else(|_| panic!("a JSON line, not {line:?}"))
            })
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_snippet_it_gives_for_claude_code_runs_a_shim_that_reaches_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::Builder::new()
        .prefix("tw")
        .tempdir_in("/tmp")
        .unwrap();
    let mut host = Running::with_agents_home(dir.path(), home.path());
    let (address, _stdout) = host.listening().await;
    let deadline = Instant::now() + Duration::from_secs(20);
    while !walkdir::WalkDir::new(home.path())
        .into_iter()
        .filter_map(Result::ok)
        .any(|entry| entry.file_name() == "mcp.sock")
    {
        assert!(
            Instant::now() < deadline,
            "the socket is served within 20 s"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let mut page = Page::open(address.port()).await;
    let made = page
        .answer(1, "mcp_client_make", json!({"label": "Claude Code"}))
        .await;
    let snippet = made["ok"]["snippets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|snippet| snippet["agent"] == "Claude Code")
        .unwrap();
    let words = shlex::split(snippet["text"].as_str().unwrap()).unwrap();
    let launch = words.iter().position(|word| word == "--").unwrap() + 1;
    assert_eq!(
        words[launch],
        std::fs::canonicalize(BINARY).unwrap().to_str().unwrap()
    );

    let home = home.path().to_owned();
    let (initialized, called) = tokio::task::spawn_blocking(move || {
        let mut shim = Shim::start(&words[launch..], &home);
        let initialized = shim.ask(
            &[
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            ],
            1,
        );
        let called = shim.ask(
            &[r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"contexts","arguments":{}}}"#],
            1,
        );
        (initialized, called)
    })
    .await
    .unwrap();

    assert_eq!(initialized[0]["result"]["serverInfo"]["name"], "twigo");
    assert_eq!(called[0]["result"]["isError"], false, "{called:?}");
    let names: Vec<&str> = called[0]["result"]["structuredContent"]["contexts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|context| context["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["kind-a", "kwok-b"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_goes_on_without_mcp_where_its_socket_cannot_be_served_and_logs_it() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("mcp.sock");
    let mut host = Running::serving_mcp(dir.path(), &socket);
    let (address, _stdout) = host.listening().await;

    let mut page = Page::open(address.port()).await;
    assert_eq!(
        page.answer(1, "state_load", Value::Null).await,
        json!({"id": 1, "ok": {"app": {}, "spaces": {}}})
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    let said = loop {
        let log = directories(dir.path())
            .into_iter()
            .find_map(|made| {
                std::fs::read_to_string(dir.path().join("tmp").join(made).join("logs/twigo.log"))
                    .ok()
            })
            .unwrap_or_default();
        if log.contains("no MCP server") {
            break log;
        }
        assert!(Instant::now() < deadline, "the log says it within 20 s");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(!socket.exists(), "{said}");
}

fn seed(dir: &Path, files: &[(&str, &str)]) -> PathBuf {
    let seed = dir.join("seed");
    for (name, text) in files {
        let path = seed.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    seed
}

fn files(dir: &Path) -> BTreeMap<PathBuf, String> {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| {
            let text = std::fs::read_to_string(entry.path()).unwrap();
            (entry.path().strip_prefix(dir).unwrap().to_owned(), text)
        })
        .collect()
}

const SEED_FILES: usize = 4000;
const LARGE_SEED_FILES: usize = 10_000;
const POLICY: &str = r#"{"contexts": {"kind-*": "read-only", "kwok-*": "guarded"}}"#;
const STATE: &str = r#"{"version": 1, "app": {"seeded": "yes"}, "spaces": []}"#;

#[tokio::test(flavor = "multi_thread")]
async fn it_starts_from_a_seed_or_a_link_to_one_so_that_the_core_reads_its_policy_and_state() {
    let dir = tempfile::tempdir().unwrap();
    let seed = seed(
        dir.path(),
        &[("policy.json", POLICY), ("data/state.json", STATE)],
    );
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&seed, &link).unwrap();
    for named in [&seed, &link] {
        let work = tempfile::tempdir().unwrap();
        let mut host = Running::seeded(work.path(), named);
        let (address, _) = host.listening().await;
        let mut page = Page::open(address.port()).await;

        assert_eq!(
            page.answer(1, "state_load", Value::Null).await,
            json!({"id": 1, "ok": {"app": {"seeded": "\"yes\""}, "spaces": {}}}),
            "{}",
            named.display()
        );
        page.send(2, "contexts_watch", Value::Null).await;
        let answer = loop {
            let frame = page.json().await;
            if frame["id"] == 2 {
                break frame;
            }
        };
        let modes: Vec<(&str, &str, &str)> = answer["ok"]["contexts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|context| {
                let access = &context["access"];
                let source = &access["source"];
                (
                    context["name"].as_str().unwrap(),
                    access["mode"].as_str().unwrap(),
                    source["pattern"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            modes,
            [
                ("kind-a", "read-only", "kind-*"),
                ("kwok-b", "guarded", "kwok-*")
            ],
            "{}",
            named.display()
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_writes_to_its_own_copy_of_the_seed_and_leaves_the_seed_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let seed = seed(
        dir.path(),
        &[("policy.json", POLICY), ("data/state.json", STATE)],
    );
    let before = files(&seed);
    let mut host = Running::seeded(dir.path(), &seed);
    let (address, _) = host.listening().await;
    let [made] = &directories(dir.path())[..] else {
        panic!("one directory");
    };
    let copy = dir.path().join("tmp").join(made).join("data/state.json");
    let mut page = Page::open(address.port()).await;

    let entry = json!({"space": null, "key": "written", "value": "\"1\""});
    page.answer(1, "state_set", json!([entry])).await;
    let deadline = Instant::now() + Duration::from_secs(20);
    while !std::fs::read_to_string(&copy).is_ok_and(|text| text.contains("written")) {
        assert!(Instant::now() < deadline, "the host writes its copy");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(files(&seed), before);
    host.signal("-TERM");

    assert!(host.ended().success());
    assert_eq!(files(&seed), before);
}

#[test]
fn it_refuses_a_seed_that_is_missing_a_file_or_holds_a_symbolic_link_and_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let linked = seed(dir.path(), &[("data/state.json", STATE)]);
    std::os::unix::fs::symlink(
        linked.join("data/state.json"),
        linked.join("data/audit.jsonl"),
    )
    .unwrap();
    let missing = dir.path().join("missing");
    let file = dir.path().join("file");
    std::fs::write(&file, "").unwrap();
    for (seed, named) in [
        (&missing, missing.display().to_string()),
        (&file, file.display().to_string()),
        (&linked, "data/audit.jsonl".to_owned()),
    ] {
        let work = tempfile::tempdir().unwrap();
        let mut host = Running::seeded(work.path(), seed);

        assert_eq!(host.ended().code(), Some(2), "{named}");
        let mut stdout = String::new();
        host.0
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        let mut stderr = String::new();
        host.0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        assert_eq!(stdout, "", "{named}");
        assert!(stderr.contains("TWIGO_DEVHOST_SEED"), "{stderr}");
        assert!(stderr.contains(&named), "{stderr}");
        assert!(directories(work.path()).is_empty(), "{named}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_removes_its_directory_on_a_signal_that_comes_as_it_makes_it() {
    for signal in ["-INT", "-TERM", "-HUP"] {
        let dir = tempfile::tempdir().unwrap();
        let filler: Vec<(String, &str)> = (0..SEED_FILES)
            .map(|n| (format!("filler/{n}"), ""))
            .collect();
        let named: Vec<(&str, &str)> = filler
            .iter()
            .map(|(name, text)| (name.as_str(), *text))
            .collect();
        let seed = seed(dir.path(), &named);
        let mut host = Running::seeded(dir.path(), &seed);
        let deadline = Instant::now() + Duration::from_secs(20);
        while directories(dir.path()).is_empty() {
            assert!(Instant::now() < deadline, "the host makes its directory");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }

        host.signal(signal);

        assert!(host.ended().success(), "{signal}");
        assert!(directories(dir.path()).is_empty(), "{signal}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_stops_copying_its_seed_and_ends_without_listening_on_a_signal_or_a_closed_stdin() {
    let dir = tempfile::tempdir().unwrap();
    let filler: Vec<(String, &str)> = (0..LARGE_SEED_FILES)
        .map(|n| (format!("filler/{n}"), ""))
        .collect();
    let named: Vec<(&str, &str)> = filler
        .iter()
        .map(|(name, text)| (name.as_str(), *text))
        .collect();
    let seed = seed(dir.path(), &named);
    let whole = {
        let work = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let mut host = Running::seeded(work.path(), &seed);
        host.listening().await;
        started.elapsed()
    };
    for end in ["-INT", "-TERM", "-HUP", "stdin"] {
        let work = tempfile::tempdir().unwrap();
        let mut host = Running::seeded(work.path(), &seed);
        let deadline = Instant::now() + Duration::from_secs(20);
        while directories(work.path()).is_empty() {
            assert!(Instant::now() < deadline, "the host makes its directory");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }

        let asked = Instant::now();
        match end {
            "stdin" => drop(host.0.stdin.take()),
            signal => host.signal(signal),
        }

        assert!(host.ended().success(), "{end}");
        assert!(
            asked.elapsed() < whole / 2,
            "{end}: ended in {:?}, the copy takes {whole:?}",
            asked.elapsed()
        );
        let mut stdout = String::new();
        host.0
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        assert_eq!(stdout, "", "{end}");
        assert!(directories(work.path()).is_empty(), "{end}");
    }
}
