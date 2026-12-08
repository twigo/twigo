use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::path::PathBuf;
use std::time::Instant;

use tokio::io::AsyncWriteExt;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use twigo_commands::{Filter, Later};
use twigo_core::Started;
use twigo_core::testing::TestCore;
use twigo_ipc::{Environment, KeyMapping, KeyboardLayout};
use twigo_keyboard::LayoutWatch;

use super::*;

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

fn layout(id: &str, keys: usize) -> KeyboardLayout {
    let mapping = KeyMapping {
        value: "a".into(),
        with_shift: "A".into(),
        with_alt_gr: "å".into(),
        with_shift_alt_gr: "Å".into(),
        with_command: None,
    };
    KeyboardLayout {
        id: id.into(),
        keys: (0..keys)
            .map(|key| (format!("Key{key:05}"), mapping.clone()))
            .collect::<BTreeMap<_, _>>(),
    }
}

async fn terminal(dir: &Path, program: &str) -> (Started, Windows) {
    let (core, windows) = TestCore::new(dir)
        .kubeconfig(KUBECONFIG)
        .mark("kind-a", Environment::Local)
        .started()
        .await;
    core.set_terminal_zdotdir(None);
    core.set_terminal_program("/bin/sh".into(), vec!["-c".into(), program.into()]);
    (core, windows)
}

async fn shell(page: &mut Page) {
    let created = json!({"context": "kind-a", "label": "Terminal 1"});
    let session = page.answer(1, "terminal_create", created).await;
    let opened = json!({"id": session["ok"]["id"], "cols": 80, "rows": 24});
    page.send(2, "shell_open", opened).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_is_answered_by_its_id_with_its_response_or_its_error() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let port = served(dir.path(), core, windows).await.port;
    let mut page = Page::open(port).await;

    let entry = json!({"space": null, "key": "kept", "value": "\"1\""});
    assert_eq!(
        page.answer(1, "state_set", json!([entry])).await,
        json!({"id": 1, "ok": null})
    );
    assert_eq!(
        page.answer(2, "state_load", Value::Null).await,
        json!({"id": 2, "ok": {"app": {"kept": "\"1\""}, "spaces": {}}})
    );
    let unknown = page.answer(7, "page_id", Value::Null).await;
    assert_eq!(unknown["id"], 7);
    assert_eq!(unknown["error"]["code"], "internal.request");
    let unreadable = page.answer(8, "state_set", json!({"key": "kept"})).await;
    assert_eq!(unreadable["error"]["code"], "internal.request");
}

#[tokio::test(flavor = "multi_thread")]
async fn commands_run_in_the_order_the_page_sent_them() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let port = served(dir.path(), core, windows).await.port;
    let mut page = Page::open(port).await;

    for id in 1..=4 {
        let entry = json!({"space": null, "key": "kept", "value": id.to_string()});
        page.send(id, "state_set", json!([entry])).await;
    }
    page.send(5, "state_load", Value::Null).await;

    for id in 1..=4 {
        assert_eq!(page.json().await, json!({"id": id, "ok": null}));
    }
    assert_eq!(page.json().await["ok"]["app"]["kept"], "4");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watch_answers_then_sends_each_change_in_order_and_ends_when_the_core_drops_its_sink() {
    let dir = tempfile::tempdir().unwrap();
    let (watch, publish) = LayoutWatch::publishing(layout("us", 1));
    let (core, windows) = TestCore::new(dir.path()).keyboard(watch).core();
    let port = served(dir.path(), core, windows).await.port;
    let mut page = Page::open(port).await;

    let answered = page.answer(1, "keyboard_layout_watch", Value::Null).await;
    publish(layout("de", 1));
    publish(layout("fr", 1));
    page.send(2, "keyboard_layout_watch", Value::Null).await;

    assert_eq!(answered["id"], 1);
    assert_eq!(answered["ok"]["id"], "us");
    for id in ["de", "fr"] {
        let message = page.json().await;
        assert_eq!(message["channel"], 1);
        assert_eq!(message["message"]["id"], id);
    }
    assert_eq!(page.json().await, json!({"channel": 1, "end": true}));
    assert_eq!(page.json().await["id"], 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_s_output_comes_in_binary_frames_led_by_its_channel() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = terminal(dir.path(), "printf hi").await;
    let port = served(dir.path(), Arc::clone(&core), windows).await.port;
    let mut page = Page::open(port).await;

    shell(&mut page).await;
    let (mut output, mut events, mut answered) = (Vec::new(), Vec::new(), None);
    loop {
        match page.next().await {
            Some(Ok(Message::Binary(bytes))) => {
                assert_eq!(bytes[..4], 2u32.to_be_bytes());
                output.extend_from_slice(&bytes[4..]);
            }
            Some(Ok(Message::Text(text))) => {
                let frame: Value = serde_json::from_str(&text).unwrap();
                if frame == json!({"channel": 2, "end": true}) {
                    break;
                }
                if frame["id"] == 2 {
                    answered = Some(frame);
                } else {
                    assert_eq!(frame["channel"], 2);
                    events.push(frame["message"]["state"].clone());
                }
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(output, b"hi");
    assert_eq!(events.last(), Some(&json!("ended")));
    assert_eq!(answered, Some(json!({"id": 2, "ok": null})));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_frame_the_host_cannot_read_closes_the_connection_with_1008_and_why() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let port = served(dir.path(), core, windows).await.port;
    let call = |id: u32| json!({"id": id, "command": "state_load"}).to_string();

    let unreadable = [
        vec![Message::text("state_load")],
        vec![Message::text(r#"{"id": -1, "command": "state_load"}"#)],
        vec![Message::binary(call(1))],
        vec![Message::text(call(2)), Message::text(call(2))],
        vec![Message::text(call(2)), Message::text(call(1))],
    ];
    for (case, frames) in unreadable.into_iter().enumerate() {
        let mut page = Page::open(port).await;
        for frame in frames {
            page.0.send(frame).await.unwrap();
        }
        let closed = loop {
            match page.next().await {
                Some(Ok(Message::Close(Some(frame)))) => break frame,
                Some(Ok(Message::Text(text))) if text.contains(r#""ok""#) => {}
                other => panic!("case {case}: {other:?}"),
            }
        };
        assert_eq!(closed.code, CloseCode::Policy, "case {case}");
        assert!(!closed.reason.is_empty(), "case {case}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_over_4_mib_or_not_utf_8_closes_the_connection_with_1008() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let port = served(dir.path(), core, windows).await.port;
    let mut over = vec![0x81, 0x80 | 127];
    over.extend_from_slice(&((4u64 << 20) + 1).to_be_bytes());
    over.extend_from_slice(&[0; 4]);
    let not_utf_8 = vec![0x81, 0x80 | 1, 0, 0, 0, 0, 0xff];

    for (case, raw) in [over, not_utf_8].into_iter().enumerate() {
        let mut page = Page::open(port).await;
        page.0.get_mut().write_all(&raw).await.unwrap();
        match page.next().await {
            Some(Ok(Message::Close(Some(frame)))) => {
                assert_eq!(frame.code, CloseCode::Policy, "case {case}");
            }
            other => panic!("case {case}: {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_connection_ends_its_page_and_so_its_items() {
    let dir = tempfile::tempdir().unwrap();
    let pid = dir.path().join("pid");
    let program = format!("echo $$ > {}; exec sleep 30", pid.display());
    let (core, windows) = terminal(dir.path(), &program).await;
    let port = served(dir.path(), Arc::clone(&core), windows).await.port;
    let mut page = Page::open(port).await;

    shell(&mut page).await;
    let pid = wait_for(|| {
        std::fs::read_to_string(&pid)
            .ok()
            .filter(|line| line.ends_with('\n'))
    })
    .trim()
    .to_owned();
    assert!(running(&pid));
    page.0.close(None).await.unwrap();

    wait_for(|| (!running(&pid)).then_some(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_has_the_focus_while_its_connection_lasts() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let port = served(dir.path(), Arc::clone(&core), windows).await.port;
    assert!(!core.focused());

    let mut page = Page::open(port).await;
    page.answer(1, "state_load", Value::Null).await;
    assert!(core.focused());
    page.0.close(None).await.unwrap();

    wait_for(|| (!core.focused()).then_some(()));
}

fn running(pid: &str) -> bool {
    let state = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&state.stdout);
    !state.trim().is_empty() && !state.starts_with('Z')
}

fn wait_for<T>(mut done: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(done) = done() {
            return done;
        }
        assert!(Instant::now() < deadline, "within 10 s");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_that_falls_behind_loses_its_connection_and_no_frame_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let (watch, publish) = LayoutWatch::publishing(layout("us", 1));
    let (core, windows) = TestCore::new(dir.path()).keyboard(watch).core();
    let port = served(dir.path(), core, windows).await.port;
    let mut page = Page::open(port).await;
    page.answer(1, "keyboard_layout_watch", Value::Null).await;

    let published = 160;
    tokio::task::spawn_blocking(move || {
        for layout in (0..published).map(|n| layout(&n.to_string(), 10_000)) {
            publish(layout);
        }
    })
    .await
    .unwrap();

    let mut received = 0;
    let closed = loop {
        match page.next().await {
            Some(Ok(Message::Text(text))) => {
                let message: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(message["message"]["id"], received.to_string());
                received += 1;
            }
            Some(Ok(Message::Close(frame))) => break frame.map(|frame| frame.code),
            None | Some(Err(_)) => break None,
            other => panic!("{other:?}"),
        }
    };
    assert!(received < published, "{received} of {published}");
    assert!(
        matches!(closed, None | Some(CloseCode::Policy)),
        "{closed:?}"
    );
}

struct Panicking;

impl Host for Panicking {
    fn save_path(&self, _: &str, _: String, _: Filter) -> Later<Option<PathBuf>> {
        unreachable!()
    }

    fn open_url(&self, _: &str) -> Result<(), Box<dyn StdError + Send + Sync>> {
        panic!("the host's bug")
    }

    fn reveal(&self, _: &Path) -> Result<(), Box<dyn StdError + Send + Sync>> {
        unreachable!()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_panics_as_it_answers_now_takes_the_fatal_path() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let served = served_by(dir.path(), core, windows, Arc::new(Panicking)).await;
    let mut page = Page::open(served.port).await;

    page.send(1, "url_open", json!("https://example.com")).await;

    assert!(matches!(
        page.next().await,
        None | Some(Err(_) | Ok(Message::Close(_)))
    ));
    assert_eq!(*served.fatal.lock().unwrap(), ["a command panicked"]);
}

struct Observing(Arc<Mutex<Vec<bool>>>);

impl Host for Observing {
    fn save_path(&self, _: &str, _: String, _: Filter) -> Later<Option<PathBuf>> {
        unreachable!()
    }

    fn open_url(&self, _: &str) -> Result<(), Box<dyn StdError + Send + Sync>> {
        self.0
            .lock()
            .unwrap()
            .push(tokio::runtime::Handle::try_current().is_ok());
        Ok(())
    }

    fn reveal(&self, _: &Path) -> Result<(), Box<dyn StdError + Send + Sync>> {
        unreachable!()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_answers_now_runs_where_no_runtime_is_entered_as_in_the_app() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let entered = Arc::new(Mutex::new(Vec::new()));
    let host = Arc::new(Observing(Arc::clone(&entered)));
    let served = served_by(dir.path(), core, windows, host).await;
    let mut page = Page::open(served.port).await;

    let answered = page
        .answer(1, "url_open", json!("https://example.com"))
        .await;

    assert_eq!(answered, json!({"id": 1, "ok": null}));
    assert_eq!(*entered.lock().unwrap(), [false]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_save_goes_to_the_downloads_folder_and_answers_its_path() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let port = served(dir.path(), core, windows).await.port;
    let mut page = Page::open(port).await;

    let saved = page
        .answer(1, "report_save", json!({"text": "the report"}))
        .await;

    let path = PathBuf::from(saved["ok"].as_str().unwrap());
    assert_eq!(path.parent(), Some(dir.path().join("downloads").as_path()));
    let name = path.file_name().unwrap().to_str().unwrap();
    assert!(
        name.starts_with("twigo-report-") && name.ends_with(".txt"),
        "{name}"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "the report");
}
