//! What a panic of the core's threads and loops does, through `Core::start`.
//! Each test arms its names in its own runtime, and a thread checks the seam
//! in the runtime that started it, so the tests never spend each other's
//! arms.

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use twigo_core::Core;
use twigo_core::testing::{TestCore, next, until};
use twigo_env::{ShellEnv, Status};
use twigo_ipc::{Environment, StateEntry};
use twigo_panic::inject;

const ONE: &str = "
clusters: [{ name: c, cluster: { server: 'http://127.0.0.1:1' } }]
contexts: [{ name: kind-a, context: { cluster: c } }]
";
const TWO: &str = "
clusters: [{ name: c, cluster: { server: 'http://127.0.0.1:1' } }]
contexts: [{ name: kind-a, context: { cluster: c } }, { name: kind-b, context: { cluster: c } }]
";
const THREE: &str = "
clusters: [{ name: c, cluster: { server: 'http://127.0.0.1:1' } }]
contexts: [{ name: kind-a, context: { cluster: c } }, { name: kind-b, context: { cluster: c } }, { name: kind-c, context: { cluster: c } }]
";
const PLUGIN: &str = "
clusters: [{ name: c, cluster: { server: 'http://127.0.0.1:1' } }]
contexts: [{ name: kind-a, context: { cluster: c, user: u } }]
users: [{ name: u, user: { exec: { apiVersion: client.authentication.k8s.io/v1, interactiveMode: Never, command: /nowhere/plugin } } }]
";

fn write(dir: &Path, text: &str) {
    std::fs::write(dir.join("config"), text).unwrap();
}

fn core(dir: &Path) -> Arc<Core> {
    TestCore::new(dir).core().0
}

fn resolved() -> (watch::Sender<Status>, watch::Receiver<Status>) {
    watch::channel(Status::Resolved(Arc::new(ShellEnv::from_iter(
        std::iter::empty::<(OsString, OsString)>(),
    ))))
}

fn listed(core: &Core) -> usize {
    core.catalog()
        .subscribe()
        .borrow()
        .as_ref()
        .map_or(0, |contexts| contexts.iter().count())
}

fn kuberc(home: &Path, policy: &str) {
    let file = home.join(".kube").join("kuberc");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        file,
        format!(
            "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\ncredentialPluginPolicy: {policy}\n"
        ),
    )
    .unwrap();
}

fn at_home(home: &Path) -> (watch::Sender<Status>, watch::Receiver<Status>) {
    watch::channel(Status::Resolved(Arc::new(ShellEnv::from_iter([(
        OsString::from("HOME"),
        home.as_os_str().to_owned(),
    )]))))
}

async fn denied(core: &Core, what: &str, denies: bool) {
    let waited = tokio::time::timeout(Duration::from_secs(10), async {
        while core.review().await.denied.is_empty() == denies {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    waited
        .await
        .unwrap_or_else(|_| panic!("not within ten seconds: {what}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kubeconfig_watch_that_panics_is_followed_again() {
    inject::arm("kubeconfig watch", 1);
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), ONE);
    let (_status, followed) = resolved();
    let core = core(dir.path()).start_for_tests(followed, Some(dir.path().join("config")));
    core.catalog().contexts().await;
    assert_eq!(listed(&core), 1);

    write(dir.path(), TWO);
    until("the supervisor follows the files again", || {
        listed(&core) == 2
    })
    .await;
    assert_eq!(inject::armed("kubeconfig watch"), 0, "it panicked");

    write(dir.path(), THREE);
    until("the new watch", || listed(&core) == 3).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_settings_watch_that_panics_is_followed_again() {
    inject::arm("settings watch", 1);
    let dir = tempfile::tempdir().unwrap();
    let test = TestCore::new(dir.path()).settings(r#"{"list.flash": false}"#);
    let file = test.config_dir().join("settings.json");
    let (core, windows) = test.start();
    let window = windows.open("main");
    let (sent, mut settings) = mpsc::unbounded_channel();
    let first = core
        .follow_settings(&window, move |read| sent.send(read).is_ok())
        .await;
    assert!(!first.list_flash);

    std::fs::write(&file, r#"{"list.flash": true}"#).unwrap();
    assert!(
        next(&mut settings).await.list_flash,
        "the watch started again reads the file"
    );
    assert_eq!(inject::armed("settings watch"), 0, "it panicked");

    std::fs::write(&file, r#"{"list.flash": false}"#).unwrap();
    assert!(!next(&mut settings).await.list_flash, "the new watch");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_extensions_watch_that_panics_is_followed_again() {
    inject::arm("extensions watch", 1);
    let dir = tempfile::tempdir().unwrap();
    let test = TestCore::new(dir.path());
    let folder = test.config_dir().join("extensions/widgets");
    let (core, windows) = test.start();
    let window = windows.open("main");
    let (sent, mut extensions) = mpsc::unbounded_channel();
    let first = core
        .follow_extensions(&window, move |read| sent.send(read).is_ok())
        .await;
    assert!(first.installed.is_empty());

    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("extension.yaml"), "title: Widgets").unwrap();
    assert_eq!(
        next(&mut extensions).await.installed.len(),
        1,
        "the watch started again reads the folder"
    );
    assert_eq!(inject::armed("extensions watch"), 0, "it panicked");

    std::fs::remove_dir_all(&folder).unwrap();
    assert!(
        next(&mut extensions).await.installed.is_empty(),
        "the new watch"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kuberc_watch_that_panics_is_followed_again() {
    inject::arm("kuberc watch", 2);
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), PLUGIN);
    kuberc(dir.path(), "DenyAll");
    let (_status, followed) = at_home(dir.path());
    let core = core(dir.path()).start_for_tests(followed, Some(dir.path().join("config")));
    denied(&core, "the first read", true).await;

    kuberc(dir.path(), "AllowAll");
    denied(&core, "the kuberc read again", false).await;
    until("the watch panicked", || inject::armed("kuberc watch") < 2).await;

    let longer_than_the_debounce = Duration::from_secs(1);
    let seen = async {
        while inject::armed("kuberc watch") > 0 {
            kuberc(dir.path(), "DenyAll");
            tokio::time::sleep(longer_than_the_debounce).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), seen)
        .await
        .expect("the watch started again sees a change");
    denied(&core, "the change", true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kuberc_duty_that_panics_starts_again_and_follows_the_kuberc() {
    inject::arm("kuberc", 1);
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), PLUGIN);
    kuberc(dir.path(), "DenyAll");
    let (_status, followed) = at_home(dir.path());
    let core = core(dir.path()).start_for_tests(followed, Some(dir.path().join("config")));
    denied(&core, "the duty started again reads the kuberc", true).await;
    assert_eq!(inject::armed("kuberc"), 0, "it panicked");

    kuberc(dir.path(), "AllowAll");
    denied(&core, "a change reaches the policy", false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_state_writer_whose_write_panics_goes_on_and_writes_with_the_next_change() {
    inject::arm("state writer", 1);
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), ONE);
    let (_status, followed) = resolved();
    let core = core(dir.path()).start_for_tests(followed, Some(dir.path().join("config")));
    let entry = |key: &str| StateEntry {
        space: None,
        key: key.to_owned(),
        value: Some("1".to_owned()),
    };
    core.state_set(vec![entry("first")]).unwrap();
    until("a write panicked", || inject::armed("state writer") == 0).await;
    core.state_set(vec![entry("second")]).unwrap();
    let file = dir.path().join("state.json");
    until("the next write", || {
        std::fs::read_to_string(&file)
            .is_ok_and(|text| text.contains("first") && text.contains("second"))
    })
    .await;
}

#[tokio::test]
async fn a_policy_proxy_whose_accept_loop_panics_takes_the_fatal_path_at_once() {
    inject::arm("policy proxy", 1);
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), ONE);
    let (core, windows) = TestCore::new(dir.path()).core();
    let window = windows.open("main");
    let (told, mut fatal) = mpsc::unbounded_channel();
    let (_status, followed) = resolved();
    let supervising = tokio::spawn(core.start_following(
        followed,
        Some(dir.path().join("config")),
        move |why| told.send(why).unwrap(),
    ));
    core.catalog().contexts().await;
    core.policy()
        .set_environment("kind-a", Some(Environment::Local))
        .unwrap();
    let _process = core
        .proxy_process_for_tests("Terminal 1", &window, "kind-a")
        .await
        .unwrap();

    let why = tokio::time::timeout(Duration::from_secs(5), fatal.recv())
        .await
        .expect("the fatal path within five seconds")
        .unwrap();
    assert_eq!(why.duty, "policy proxy");
    supervising.abort();
}
