#![allow(clippy::disallowed_methods)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use twigo_commands::{Answer, Caller, Filter, Host, Later, Outbox, Table};
use twigo_core::Window;
use twigo_core::testing::TestCore;
use twigo_ipc::{ErrorCode, Frame, IpcError, KeyboardLayout};
use twigo_log::{Facts, Log};

mod drafts;
mod grants;
mod settings;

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

#[derive(Default)]
struct Opened {
    urls: Vec<String>,
    revealed: Vec<PathBuf>,
    saves: Vec<(String, String, Filter)>,
}

struct TestHost {
    opened: Mutex<Opened>,
    save_to: Option<PathBuf>,
    fails: bool,
}

impl TestHost {
    fn new(save_to: Option<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            opened: Mutex::default(),
            save_to,
            fails: false,
        })
    }

    fn failing() -> Arc<Self> {
        Arc::new(Self {
            opened: Mutex::default(),
            save_to: None,
            fails: true,
        })
    }

    fn outcome(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if self.fails {
            Err("no browser".into())
        } else {
            Ok(())
        }
    }
}

impl Host for TestHost {
    fn save_path(&self, label: &str, name: String, filter: Filter) -> Later<Option<PathBuf>> {
        self.opened
            .lock()
            .unwrap()
            .saves
            .push((label.to_owned(), name, filter));
        let save_to = self.save_to.clone();
        Box::pin(async move { Ok(save_to) })
    }

    fn open_url(&self, url: &str) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.opened.lock().unwrap().urls.push(url.to_owned());
        self.outcome()
    }

    fn reveal(&self, path: &Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.opened.lock().unwrap().revealed.push(path.to_owned());
        self.outcome()
    }
}

struct TestCaller {
    page: Result<Arc<Window>, IpcError>,
    request: Value,
    frames: Arc<Mutex<Vec<Frame>>>,
    asked: Vec<&'static str>,
}

impl TestCaller {
    fn new(page: Result<Arc<Window>, IpcError>, request: Value) -> Self {
        Self {
            page,
            request,
            frames: Arc::default(),
            asked: Vec::new(),
        }
    }
}

impl Caller for TestCaller {
    fn page(&mut self) -> Result<Arc<Window>, IpcError> {
        self.asked.push("page");
        self.page.clone()
    }

    fn request(&mut self) -> Result<&Value, IpcError> {
        self.asked.push("request");
        Ok(&self.request)
    }

    fn channel(&mut self) -> Result<Outbox, IpcError> {
        self.asked.push("channel");
        let frames = Arc::clone(&self.frames);
        Ok(Box::new(move |frame| {
            frames.lock().unwrap().push(frame);
            true
        }))
    }
}

fn gone() -> IpcError {
    IpcError::new(ErrorCode::WindowGone, "the page has gone")
}

fn log(dir: &Path) -> Arc<Log> {
    let _ = twigo_log::capture();
    Arc::new(Log::start(dir, &Facts::detect("0.0.0", None, None)))
}

fn now(answer: Answer<Box<serde_json::value::RawValue>>) -> Result<Value, ErrorCode> {
    match answer {
        Answer::Now(answered) => answered
            .map(|json| serde_json::from_str(json.get()).unwrap())
            .map_err(|error| error.code),
        Answer::Later(_) => panic!("a command that answers later"),
    }
}

async fn later(answer: Answer<Box<serde_json::value::RawValue>>) -> Result<Value, IpcError> {
    match answer {
        Answer::Later(answered) => answered
            .await
            .map(|json| serde_json::from_str(json.get()).unwrap()),
        Answer::Now(_) => panic!("a command that answers now"),
    }
}

fn layout(id: &str) -> KeyboardLayout {
    KeyboardLayout {
        id: id.to_owned(),
        keys: BTreeMap::new(),
    }
}

#[test]
fn a_command_the_table_does_not_have_answers_internal_request() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows) = TestCore::new(dir.path()).core();
    let table = Table::new(core, log(dir.path()), TestHost::new(None));
    let mut caller = TestCaller::new(Err(gone()), Value::Null);

    assert_eq!(
        now(table.call("page_id", "main", &mut caller)),
        Err(ErrorCode::InternalRequest)
    );
    assert!(caller.asked.is_empty());
}

#[test]
fn a_command_bound_to_no_page_runs_without_one_and_one_bound_to_a_gone_page_answers_why() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows) = TestCore::new(dir.path()).core();
    let table = Table::new(core, log(dir.path()), TestHost::new(None));

    let mut unbound = TestCaller::new(Err(gone()), Value::Null);
    assert_eq!(
        now(table.call("spaces_list", "main", &mut unbound)),
        Ok(json!([]))
    );
    assert_eq!(unbound.asked, ["request"]);

    let mut bound = TestCaller::new(Err(gone()), json!({"id": 1, "seq": 1}));
    assert_eq!(
        now(table.call("list_ack", "main", &mut bound)),
        Err(ErrorCode::WindowGone)
    );
    assert_eq!(bound.asked, ["page"]);
}

#[test]
fn a_request_the_command_cannot_read_answers_internal_request_and_runs_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows) = TestCore::new(dir.path()).core();
    let table = Table::new(core, log(dir.path()), TestHost::new(None));

    let mut unreadable = TestCaller::new(Err(gone()), json!({"key": "kept", "value": 1}));
    assert_eq!(
        now(table.call("state_set", "main", &mut unreadable)),
        Err(ErrorCode::InternalRequest)
    );
    let mut load = TestCaller::new(Err(gone()), Value::Null);
    assert_eq!(
        now(table.call("state_load", "main", &mut load)),
        Ok(json!({"app": {}, "spaces": {}}))
    );
}

#[test]
fn a_watch_answers_now_and_sends_each_change_through_its_channel_as_json() {
    let dir = tempfile::tempdir().unwrap();
    let (watch, publish) = twigo_keyboard::LayoutWatch::publishing(layout("us"));
    let (core, windows) = TestCore::new(dir.path()).keyboard(watch).core();
    let table = Table::new(core, log(dir.path()), TestHost::new(None));
    let mut caller = TestCaller::new(Ok(windows.open("main")), Value::Null);

    let answered = now(table.call("keyboard_layout_watch", "main", &mut caller));
    publish(layout("de"));
    publish(layout("fr"));

    assert_eq!(answered.unwrap()["id"], "us");
    assert_eq!(caller.asked, ["page", "request", "channel"]);
    let sent = caller.frames.lock().unwrap().clone();
    let ids: Vec<Value> = sent
        .iter()
        .map(|frame| match frame {
            Frame::Json(json) => serde_json::from_str::<Value>(json).unwrap()["id"].clone(),
            Frame::Raw(_) => panic!("a layout is JSON"),
        })
        .collect();
    assert_eq!(ids, [json!("de"), json!("fr")]);
}

#[tokio::test]
async fn a_command_answered_later_that_panics_answers_internal_panic() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows) = TestCore::new(dir.path()).core();
    let table = Table::new(core, log(dir.path()), TestHost::new(None));
    twigo_panic::inject::arm("command", 1);

    let mut caller = TestCaller::new(Err(gone()), Value::Null);
    let panicked = later(table.call("report_problem", "main", &mut caller)).await;
    let answered = later(table.call("report_problem", "main", &mut caller)).await;

    assert_eq!(panicked.unwrap_err().code, ErrorCode::InternalPanic);
    assert!(answered.unwrap()["log"].is_string());
}

#[tokio::test]
async fn a_command_answered_later_that_fails_leaves_one_line_with_its_code_and_none_of_its_words() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows) = TestCore::new(dir.path()).kubeconfig(KUBECONFIG).start();
    let table = Table::new(Arc::clone(&core), log(dir.path()), TestHost::new(None));
    let events = twigo_log::capture();

    let mut unlisted = TestCaller::new(Err(gone()), json!("hunter2"));
    let refused = later(table.call("space_open", "main", &mut unlisted)).await;
    let mut listed = TestCaller::new(Err(gone()), json!("kind-a"));
    let opened = later(table.call("space_open", "main", &mut listed)).await;

    assert_eq!(refused.unwrap_err().code, ErrorCode::ContextNotListed);
    assert_eq!(opened.unwrap()["contexts"], json!(["kind-a"]));
    let lines: Vec<Value> = events
        .lines()
        .into_iter()
        .filter(|event| event["target"] == "twigo_commands")
        .collect();
    let [event] = &lines[..] else {
        panic!("one event for one error: {lines:?}");
    };
    assert_eq!(event["fields"]["code"], "context.not-listed");
    assert!(!event.to_string().contains("hunter2"), "{event}");
}

#[test]
fn a_link_the_core_refuses_never_reaches_the_host_and_one_it_takes_does_as_checked() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows) = TestCore::new(dir.path()).core();
    let host = TestHost::new(None);
    let table = Table::new(core, log(dir.path()), host.clone());

    let mut refused = TestCaller::new(Err(gone()), json!("file:///etc/passwd"));
    assert_eq!(
        now(table.call("url_open", "main", &mut refused)),
        Err(ErrorCode::LinkRefused)
    );
    let mut taken = TestCaller::new(Err(gone()), json!("https://kubernetes.io/docs/"));
    assert_eq!(
        now(table.call("url_open", "main", &mut taken)),
        Ok(Value::Null)
    );

    assert_eq!(
        host.opened.lock().unwrap().urls,
        ["https://kubernetes.io/docs/"]
    );
}

#[test]
fn a_link_or_a_file_the_host_cannot_show_answers_its_own_code() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows) = TestCore::new(dir.path()).core();
    let host = TestHost::failing();
    let log = log(dir.path());
    let table = Table::new(core, Arc::clone(&log), host.clone());

    let mut link = TestCaller::new(Err(gone()), json!("https://kubernetes.io/"));
    assert_eq!(
        now(table.call("url_open", "main", &mut link)),
        Err(ErrorCode::LinkOpenFailed)
    );
    let mut reveal = TestCaller::new(Err(gone()), Value::Null);
    assert_eq!(
        now(table.call("log_reveal", "main", &mut reveal)),
        Err(ErrorCode::FileUnrevealed)
    );

    assert_eq!(host.opened.lock().unwrap().revealed, [log.path()]);
}

#[tokio::test]
async fn a_report_is_saved_where_the_person_chose_and_nowhere_when_they_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _windows) = TestCore::new(dir.path()).core();
    let chosen = dir.path().join("chosen.txt");
    let host = TestHost::new(Some(chosen.clone()));
    let table = Table::new(Arc::clone(&core), log(dir.path()), host.clone());
    let cancelling = Table::new(core, log(dir.path()), TestHost::new(None));

    let mut save = TestCaller::new(Err(gone()), json!({"text": "the report"}));
    let saved = later(table.call("report_save", "window-2", &mut save)).await;
    let mut cancel = TestCaller::new(Err(gone()), json!({"text": "another"}));
    let cancelled = later(cancelling.call("report_save", "main", &mut cancel)).await;

    assert_eq!(saved.unwrap(), json!(chosen.display().to_string()));
    assert_eq!(std::fs::read_to_string(&chosen).unwrap(), "the report");
    assert_eq!(cancelled.unwrap(), Value::Null);
    let saves = &host.opened.lock().unwrap().saves;
    let [(label, name, filter)] = &saves[..] else {
        panic!("one save: {saves:?}");
    };
    assert_eq!(label, "window-2");
    assert!(
        name.starts_with("twigo-report-") && name.ends_with(".txt"),
        "{name}"
    );
    assert_eq!(filter.extensions, ["txt"]);
}
