use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::watch;
use twigo_env::{Failure, Reason, ShellEnv, Status};

use super::*;
use crate::helm::testing::Over;
use crate::testing::{TestCore, until};
use crate::windows::{Unfollow, WindowId};
use twigo_ipc::{
    Ack, BlockReason, Environment, ErrorKind, FirstRows, Friction, ListedRows, Mode, ModeSource,
    SetView, SetWindow, Sort, ViewState,
};

fn env(kubeconfig: &Path) -> Arc<ShellEnv> {
    Arc::new(ShellEnv::from_iter([(
        OsString::from("KUBECONFIG"),
        kubeconfig.as_os_str().to_owned(),
    )]))
}

/// A follower's sink, and what it got.
fn sink<T: Send + 'static>() -> (
    impl FnMut(T) -> bool + Send + 'static,
    tokio::sync::mpsc::UnboundedReceiver<T>,
) {
    let (sent, got) = tokio::sync::mpsc::unbounded_channel();
    (move |value| sent.send(value).is_ok(), got)
}

async fn names(core: &Core, wanted: &[&str]) {
    let mut contexts = core.catalog.subscribe();
    let read = tokio::time::timeout(
        Duration::from_secs(5),
        contexts.wait_for(|listed| {
            listed.as_ref().is_some_and(|listed| {
                listed
                    .iter()
                    .map(|c| c.name.as_str())
                    .eq(wanted.iter().copied())
            })
        }),
    )
    .await;
    assert!(read.is_ok(), "the catalog never listed {wanted:?}");
}

#[tokio::test]
async fn a_test_s_core_fails_the_test_on_a_panic_nobody_armed() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = TestCore::new(dir.path()).core();
    let (_status, followed) = watch::channel(Status::Resolving);
    let started = core.start_for_tests(followed, None);
    core.reporter.panicked("state writer");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let dropped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(started)));
    assert!(dropped.is_err(), "the drop fails the test");
}

#[tokio::test]
async fn the_catalog_follows_the_login_shell_and_tells_the_store() {
    let dir = tempfile::tempdir().unwrap();
    let process = dir.path().join("process");
    let shell = dir.path().join("shell");
    std::fs::write(
        &process,
        "contexts: [{ name: kind-process, context: { cluster: c } }]",
    )
    .unwrap();
    std::fs::write(
        &shell,
        "contexts: [{ name: kind-shell, context: { cluster: c } }]",
    )
    .unwrap();
    let state_file = dir.path().join("state.json");
    let (core, _) = TestCore::new(dir.path()).core();
    core.state.open_space("kind-process");
    let (status, followed) = watch::channel(Status::Resolving);
    let _duties = core.start_for_tests(followed, None);

    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        core.catalog.subscribe().borrow().is_none(),
        "nothing before the shell answers"
    );

    status.send_replace(Status::Failed {
        env: env(&process),
        failure: Arc::new(Failure {
            shell: "/bin/zsh".into(),
            reason: Reason::Timeout,
            output: String::new(),
        }),
    });
    names(&core, &["kind-process"]).await;

    status.send_replace(Status::Resolving);
    status.send_replace(Status::Resolved(env(&shell)));
    names(&core, &["kind-shell"]).await;

    core.state.flush().unwrap();
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    let space = &saved["spaces"][0];
    assert_eq!(space["id"], "kind-process");
    assert!(space["missing_since"].is_string(), "{space}");
}

#[tokio::test]
async fn a_resolution_that_panics_leaves_twigo_s_own_environment_and_a_retry_resolves() {
    twigo_panic::inject::arm("shell environment", 1);
    let dir = tempfile::tempdir().unwrap();
    let own = dir.path().join("own");
    let shell = dir.path().join("shell");
    std::fs::write(
        &own,
        "contexts: [{ name: kind-own, context: { cluster: c } }]",
    )
    .unwrap();
    std::fs::write(
        &shell,
        "contexts: [{ name: kind-shell, context: { cluster: c } }]",
    )
    .unwrap();
    let login = dir.path().join("login");
    std::fs::write(
        &login,
        format!(
            "#!/bin/sh\ncase \"$4\" in *--dump-env*) exit 1 ;; esac\nexport KUBECONFIG='{}' HOME='{}'\neval \"$4\"\n",
            shell.display(),
            dir.path().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&login, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let own_env = ShellEnv::from_iter([
        (OsString::from("KUBECONFIG"), own.into_os_string()),
        (OsString::from("HOME"), dir.path().as_os_str().to_owned()),
    ]);
    let (core, windows) =
        Core::with_environment(dir.path(), twigo_env::Environment::new(login, own_env));
    let fatal = Arc::new(Mutex::new(Vec::new()));
    let duties = tokio::spawn(core.start(None, None, {
        let fatal = Arc::clone(&fatal);
        move |why| fatal.lock().unwrap().push(why)
    }));

    let page = windows.open("main");
    let (send, mut environment) = sink();
    let mut shown = core.follow_shell_environment(&page, send).await;
    let answered = async {
        loop {
            if shown != twigo_ipc::ShellEnvironment::Resolving {
                return shown;
            }
            shown = environment.recv().await.unwrap();
        }
    };
    let failed = tokio::time::timeout(Duration::from_secs(10), answered)
        .await
        .expect("an answer within ten seconds");
    let twigo_ipc::ShellEnvironment::Failed { reason, .. } = failed else {
        panic!("the resolution failed: {failed:?}");
    };
    assert_eq!(reason.code, ErrorCode::InternalPanic);
    names(&core, &["kind-own"]).await;

    core.retry_shell_environment().await;
    let resolved = core.follow_shell_environment(&page, |_| true).await;
    assert_eq!(resolved, twigo_ipc::ShellEnvironment::Resolved);
    names(&core, &["kind-shell"]).await;
    duties.abort();
    assert!(fatal.lock().unwrap().is_empty());
}

/// A kubeconfig whose contexts `kind-0` and on each run a plugin that notes
/// its run, then prints a token or, when `hangs`, never answers.
struct Plugins {
    dir: tempfile::TempDir,
}

impl Plugins {
    fn new(contexts: usize, hangs: bool) -> Self {
        let plugins = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let answer = if hangs {
            "exec /bin/sleep 1000"
        } else {
            r#"printf '{"status":{"token":"t"}}'"#
        };
        let script = plugins.dir.path().join("plugin");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho run >> '{}'\n{answer}\n",
                plugins.dir.path().join("runs").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        plugins.write(contexts, &[]);
        plugins
    }

    /// Every context's user runs the plugin with `args`; contexts on their
    /// own clusters, which refuse connections.
    fn write(&self, contexts: usize, args: &[&str]) {
        let mut config = String::from(
            "clusters: [{ name: c, cluster: { server: 'https://127.0.0.1:1' } }]\ncontexts:\n",
        );
        let mut users = String::from("users:\n");
        for i in 0..contexts {
            config.push_str(&format!(
                "- {{ name: kind-{i}, context: {{ cluster: c, user: u{i} }} }}\n"
            ));
            users.push_str(&format!(
                "- {{ name: u{i}, user: {{ exec: {{ apiVersion: client.authentication.k8s.io/v1, interactiveMode: Never, command: '{}', args: {args:?}, env: [{{ name: CONTEXT, value: '{i}' }}] }} }} }}\n",
                self.dir.path().join("plugin").display()
            ));
        }
        std::fs::write(self.kubeconfig(), config + &users).unwrap();
    }

    fn kubeconfig(&self) -> PathBuf {
        self.dir.path().join("config")
    }

    fn runs(&self) -> usize {
        std::fs::read_to_string(self.dir.path().join("runs"))
            .map(|runs| runs.lines().count())
            .unwrap_or(0)
    }

    /// A started core over the kubeconfig, and a page of its window.
    async fn core(&self) -> (Started, Arc<Window>, tempfile::TempDir) {
        let data = tempfile::tempdir().unwrap();
        let (core, windows) = TestCore::new(data.path()).core();
        let env = Arc::new(ShellEnv::from_iter(Vec::<(OsString, OsString)>::new()));
        let (_status, followed) = watch::channel(Status::Resolved(env));
        let explicit = self.kubeconfig();
        let core = core.start_for_tests(followed, Some(explicit));
        core.catalog.contexts().await;
        (core, windows.open("main"), data)
    }
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

#[tokio::test]
async fn an_untrusted_plugin_never_runs_and_a_changed_one_asks_again() {
    let plugins = Plugins::new(1, false);
    let (core, _window, _data) = plugins.core().await;
    core.set_focused(true);
    let refused = core.cluster_version("kind-0").await.unwrap_err();
    assert_eq!(
        refused.kind,
        twigo_ipc::ErrorKind::Unauthorized,
        "{refused:?}"
    );
    settle().await;
    assert_eq!(plugins.runs(), 0);

    let review = core.review().await;
    assert!(!review.reviewed);
    assert_eq!(review.plugins.len(), 1);
    assert_eq!(review.plugins[0].contexts, ["kind-0"]);
    core.trust_plugins(vec![review.plugins[0].plugin.digest.clone()])
        .unwrap();
    let unreachable = core.cluster_version("kind-0").await.unwrap_err();
    assert_eq!(
        unreachable.kind,
        twigo_ipc::ErrorKind::Unavailable,
        "{unreachable:?}"
    );
    assert_eq!(plugins.runs(), 1);

    let mut contexts = core.catalog.subscribe();
    plugins.write(1, &["--profile", "other"]);
    contexts.changed().await.unwrap();
    let refused = core.cluster_version("kind-0").await.unwrap_err();
    assert_eq!(
        refused.kind,
        twigo_ipc::ErrorKind::Unauthorized,
        "{refused:?}"
    );
    settle().await;
    assert_eq!(
        plugins.runs(),
        1,
        "a changed argument asks again before it runs"
    );
    let review = core.review().await;
    assert!(review.reviewed);
    assert_eq!(review.plugins.len(), 1);
}

#[tokio::test]
async fn the_audit_log_names_each_plugin_trusted_by_its_digest_and_program_alone() {
    let plugins = Plugins::new(1, false);
    plugins.write(1, &["--token", "s3cret"]);
    let (core, _window, data) = plugins.core().await;
    let digest = core.review().await.plugins[0].plugin.digest.clone();
    core.trust_plugins(vec![digest.clone()]).unwrap();
    core.trust_plugins(vec![digest.clone()]).unwrap();

    let text = std::fs::read_to_string(data.path().join("audit.jsonl")).unwrap();
    assert!(!text.contains("s3cret"), "{text}");
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 1, "trusted once: {lines:?}");
    assert_eq!(lines[0]["event"], "trusted");
    assert_eq!(lines[0]["digest"], digest);
    let program = plugins.dir.path().join("plugin");
    assert_eq!(lines[0]["program"], program.display().to_string());
}

#[tokio::test]
async fn the_line_of_a_plugin_trusted_keeps_its_bytes() {
    let plugins = Plugins::new(1, false);
    let (core, _window, data) = plugins.core().await;
    let digest = core.review().await.plugins[0].plugin.digest.clone();
    core.trust_plugins(vec![digest.clone()]).unwrap();

    let text = std::fs::read_to_string(data.path().join("audit.jsonl")).unwrap();
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            let (at, rest) = line.split_once(r#"","#).unwrap();
            assert!(at.starts_with(r#"{"at":""#), "{line}");
            format!("{{{rest}")
        })
        .collect();
    let program = plugins.dir.path().join("plugin").display().to_string();
    let program = serde_json::to_string(&program).unwrap();
    assert_eq!(
        lines,
        [format!(
            r#"{{"event":"trusted","digest":"{digest}","program":{program}}}"#
        )]
    );
}

#[tokio::test]
async fn twenty_five_plugins_that_never_answer_run_only_for_the_space_opened() {
    let plugins = Plugins::new(25, true);
    let (core, window, _data) = plugins.core().await;
    let review = core.review().await;
    assert_eq!(review.plugins.len(), 25, "each context's env differs");
    core.trust_plugins(
        review
            .plugins
            .into_iter()
            .map(|p| p.plugin.digest)
            .collect(),
    )
    .unwrap();
    core.set_focused(true);
    assert_eq!(core.catalog.contexts().await.iter().count(), 25);
    settle().await;
    assert_eq!(plugins.runs(), 0, "listing runs nothing");

    let opened = tokio::spawn({
        let core = Arc::clone(&core);
        async move { core.cluster_version("kind-7").await }
    });
    let (send, mut auth) = sink();
    let mut shown = core.follow_auth(&window, "kind-7".to_owned(), send).await;
    while !matches!(
        shown,
        twigo_ipc::ContextAuth::Plugin {
            status: twigo_ipc::PluginStatus::Running { .. },
            ..
        }
    ) {
        shown = auth.recv().await.unwrap();
    }
    until("the plugin of the space opened runs", || plugins.runs() > 0).await;
    settle().await;
    assert_eq!(plugins.runs(), 1);
    core.cancel_sign_in("kind-7").await.unwrap();
    let cancelled = opened.await.unwrap().unwrap_err();
    assert_eq!(
        cancelled.code,
        twigo_ipc::ErrorCode::CredentialsPluginCancelled,
        "{cancelled:?}"
    );
    let twigo_ipc::ContextAuth::Plugin {
        status: twigo_ipc::PluginStatus::Failed { error, .. },
        ..
    } = auth.recv().await.unwrap()
    else {
        panic!("the cancelled run shows as failed");
    };
    assert_eq!(
        error.code,
        twigo_ipc::ErrorCode::CredentialsPluginCancelled,
        "{error:?}"
    );
    assert_eq!(plugins.runs(), 1);
}

#[tokio::test]
async fn a_plugin_that_may_ask_waits_for_the_focus() {
    let plugins = Plugins::new(1, false);
    let (core, window, _data) = plugins.core().await;
    let review = core.review().await;
    core.trust_plugins(vec![review.plugins[0].plugin.digest.clone()])
        .unwrap();
    let (send, mut auth) = sink();
    let twigo_ipc::ContextAuth::Plugin { plugin, status } =
        core.follow_auth(&window, "kind-0".to_owned(), send).await
    else {
        panic!("a trusted plugin");
    };
    assert!(plugin.signs_in, "an unknown command may ask");
    assert_eq!(status, twigo_ipc::PluginStatus::Idle);
    let opened = tokio::spawn({
        let core = Arc::clone(&core);
        async move { core.cluster_version("kind-0").await }
    });
    let twigo_ipc::ContextAuth::Plugin { status, .. } = auth.recv().await.unwrap() else {
        panic!("a trusted plugin");
    };
    assert_eq!(status, twigo_ipc::PluginStatus::Waiting);
    assert_eq!(plugins.runs(), 0);
    core.set_focused(true);
    let unreachable = opened.await.unwrap().unwrap_err();
    assert_eq!(unreachable.kind, twigo_ipc::ErrorKind::Unavailable);
    assert_eq!(plugins.runs(), 1);
}

#[test]
fn only_https_and_http_to_this_computer_open() {
    assert!(openable_url("https://microsoft.com/devicelogin").is_ok());
    assert!(openable_url("http://127.0.0.1:53712/2c9b0d6e").is_ok());
    assert!(openable_url("http://localhost/callback").is_ok());
    assert!(openable_url("http://example.com/login").is_err());
    assert!(openable_url("http://localhost:1@example.com/").is_err());
    assert!(openable_url("file:///etc/passwd").is_err());
    assert!(openable_url("javascript:alert(1)").is_err());
}

#[tokio::test]
async fn a_credential_got_by_signing_in_outlives_a_reread_of_its_context() {
    let plugins = Plugins::new(1, false);
    let (core, window, _data) = plugins.core().await;
    let review = core.review().await;
    core.trust_plugins(vec![review.plugins[0].plugin.digest.clone()])
        .unwrap();
    let (send, mut auth) = sink();
    core.follow_auth(&window, "kind-0".to_owned(), send).await;
    core.sign_in("kind-0").await.unwrap();
    let ready = async {
        loop {
            if let twigo_ipc::ContextAuth::Plugin {
                status: twigo_ipc::PluginStatus::Ready { .. },
                ..
            } = auth.recv().await.unwrap()
            {
                break;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), ready)
        .await
        .expect("the follower sees the credential come");
    core.trust_plugins(vec!["another".to_owned()]).unwrap();
    let reread = tokio::time::timeout(Duration::from_millis(300), auth.recv()).await;
    assert!(
        reread.is_err(),
        "nothing changed for the context: {reread:?}"
    );
    let (send, _again) = sink();
    let twigo_ipc::ContextAuth::Plugin { status, .. } =
        core.follow_auth(&window, "kind-0".to_owned(), send).await
    else {
        panic!("a trusted plugin");
    };
    assert!(
        matches!(status, twigo_ipc::PluginStatus::Ready { .. }),
        "{status:?}"
    );
    assert_eq!(plugins.runs(), 1);
}

struct BareAws {
    dir: tempfile::TempDir,
    shell: watch::Sender<Status>,
    core: Started,
    window: Arc<Window>,
    _data: tempfile::TempDir,
}

impl BareAws {
    async fn start(dirs: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let kubeconfig = dir.path().join("config");
        std::fs::write(
            &kubeconfig,
            "clusters: [{ name: c, cluster: { server: 'https://127.0.0.1:1' } }]
contexts: [{ name: kind-0, context: { cluster: c, user: u } }]
users: [{ name: u, user: { exec: { apiVersion: client.authentication.k8s.io/v1, interactiveMode: Never, command: aws, installHint: brew install awscli } } }]
",
        )
        .unwrap();
        let data = tempfile::tempdir().unwrap();
        let (core, windows) = TestCore::new(data.path()).core();
        let (shell, followed) = watch::channel(Self::path(dir.path(), dirs));
        let core = core.start_for_tests(followed, Some(kubeconfig));
        core.catalog.contexts().await;
        Self {
            dir,
            shell,
            core,
            window: windows.open("main"),
            _data: data,
        }
    }

    fn path(at: &Path, dirs: &[&str]) -> Status {
        let path = std::env::join_paths(dirs.iter().map(|dir| at.join(dir))).unwrap();
        Status::Resolved(Arc::new(ShellEnv::from_iter([
            (OsString::from("PATH"), path),
            (OsString::from("HOME"), at.as_os_str().to_owned()),
        ])))
    }

    fn kuberc(&self, policy: &str) {
        let file = self.dir.path().join(".kube").join("kuberc");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            file,
            format!(
                "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\ncredentialPluginPolicy: {policy}\n"
            ),
        )
        .unwrap();
    }

    async fn next(
        auth: &mut tokio::sync::mpsc::UnboundedReceiver<twigo_ipc::ContextAuth>,
    ) -> twigo_ipc::ContextAuth {
        tokio::time::timeout(Duration::from_secs(10), auth.recv())
            .await
            .expect("the follower follows kuberc")
            .unwrap()
    }

    fn set_path(&self, dirs: &[&str]) {
        self.shell.send_replace(Self::path(self.dir.path(), dirs));
    }

    fn install(&self, dir: &str) -> PathBuf {
        let at = self.dir.path().join(dir);
        std::fs::create_dir_all(&at).unwrap();
        let program = at.join("aws");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\necho run >> '{}'\nprintf '{{\"status\":{{\"token\":\"t\"}}}}'\n",
                self.dir.path().join("runs").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        program
    }

    fn runs(&self) -> usize {
        std::fs::read_to_string(self.dir.path().join("runs"))
            .map(|runs| runs.lines().count())
            .unwrap_or(0)
    }
}

#[tokio::test]
async fn a_command_the_shell_s_path_does_not_find_is_missing_before_trust_is_asked() {
    let aws = BareAws::start(&["bin"]).await;
    assert!(aws.core.review().await.plugins.is_empty());
    let (send, mut auth) = sink();
    let twigo_ipc::ContextAuth::Missing {
        command,
        error,
        install_hint,
    } = aws
        .core
        .follow_auth(&aws.window, "kind-0".to_owned(), send)
        .await
    else {
        panic!("a command that is not found");
    };
    assert_eq!(command, "aws");
    assert_eq!(error.code, twigo_ipc::ErrorCode::CredentialsPluginMissing);
    assert_eq!(install_hint.as_deref(), Some("brew install awscli"));
    let refused = aws.core.cluster_version("kind-0").await.unwrap_err();
    assert_eq!(
        refused.code,
        twigo_ipc::ErrorCode::CredentialsPluginMissing,
        "{refused:?}"
    );

    let program = aws.install("bin");
    let found = tokio::time::timeout(Duration::from_secs(5), auth.recv())
        .await
        .expect("the follower looks again")
        .unwrap();
    let twigo_ipc::ContextAuth::Untrusted { plugin } = found else {
        panic!("an installed command asks to be trusted: {found:?}");
    };
    assert_eq!(plugin.program, program.display().to_string());
}

#[tokio::test]
async fn a_command_found_elsewhere_on_the_shell_s_path_asks_again_and_never_runs() {
    let aws = BareAws::start(&["trusted"]).await;
    let trusted = aws.install("trusted");
    let review = aws.core.review().await;
    assert_eq!(
        review.plugins[0].plugin.program,
        trusted.display().to_string()
    );
    aws.core
        .trust_plugins(vec![review.plugins[0].plugin.digest.clone()])
        .unwrap();
    let (send, mut auth) = sink();
    let shown = aws
        .core
        .follow_auth(&aws.window, "kind-0".to_owned(), send)
        .await;
    assert!(
        matches!(shown, twigo_ipc::ContextAuth::Plugin { .. }),
        "{shown:?}"
    );

    let other = aws.install("earlier");
    aws.set_path(&["earlier", "trusted"]);
    let asked = tokio::time::timeout(Duration::from_secs(5), auth.recv())
        .await
        .expect("the follower follows the login shell")
        .unwrap();
    let twigo_ipc::ContextAuth::Untrusted { plugin } = asked else {
        panic!("another program asks again: {asked:?}");
    };
    assert_eq!(plugin.program, other.display().to_string());
    aws.core.set_focused(true);
    let refused = aws.core.cluster_version("kind-0").await.unwrap_err();
    assert_eq!(
        refused.code,
        twigo_ipc::ErrorCode::CredentialsUntrusted,
        "{refused:?}"
    );
    settle().await;
    assert_eq!(aws.runs(), 0);
}

#[tokio::test]
async fn a_plugin_kuberc_denies_is_shown_apart_cannot_be_trusted_and_never_runs() {
    let aws = BareAws::start(&["bin"]).await;
    aws.install("bin");
    let (send, mut auth) = sink();
    let shown = aws
        .core
        .follow_auth(&aws.window, "kind-0".to_owned(), send)
        .await;
    let twigo_ipc::ContextAuth::Untrusted { plugin } = shown else {
        panic!("an untrusted plugin: {shown:?}");
    };
    aws.kuberc("DenyAll");
    let denied = BareAws::next(&mut auth).await;
    let twigo_ipc::ContextAuth::Denied { command, error } = denied else {
        panic!("a plugin kuberc denies: {denied:?}");
    };
    assert_eq!(command, "aws");
    assert_eq!(error.code, twigo_ipc::ErrorCode::CredentialsPluginDenied);

    let review = aws.core.review().await;
    assert!(review.plugins.is_empty());
    assert_eq!(
        review.denied,
        [twigo_ipc::DeniedPlugin {
            command: "aws".to_owned(),
            args: Vec::new(),
            contexts: vec!["kind-0".to_owned()],
            error,
        }]
    );
    let refused = aws.core.trust_plugins(vec![plugin.digest]).unwrap_err();
    assert_eq!(refused.code, twigo_ipc::ErrorCode::CredentialsPluginDenied);
    assert!(!aws.core.review().await.reviewed);
    aws.core.set_focused(true);
    let refused = aws.core.sign_in("kind-0").await.unwrap_err();
    assert_eq!(refused.code, twigo_ipc::ErrorCode::CredentialsPluginDenied);
    let refused = aws.core.cluster_version("kind-0").await.unwrap_err();
    assert_eq!(refused.code, twigo_ipc::ErrorCode::CredentialsPluginDenied);
    settle().await;
    assert_eq!(aws.runs(), 0);
}

#[tokio::test]
async fn a_denial_that_an_installed_program_lifts_is_looked_at_again() {
    let aws = BareAws::start(&["bin"]).await;
    let listed = aws.dir.path().join("bin").join("aws");
    aws.kuberc(&format!(
        "Allowlist\ncredentialPluginAllowlist: [{{command: '{}'}}]",
        listed.display()
    ));
    let (send, mut auth) = sink();
    let mut shown = aws
        .core
        .follow_auth(&aws.window, "kind-0".to_owned(), send)
        .await;
    while !matches!(shown, twigo_ipc::ContextAuth::Denied { .. }) {
        shown = BareAws::next(&mut auth).await;
    }
    aws.install("bin");
    let found = BareAws::next(&mut auth).await;
    let twigo_ipc::ContextAuth::Untrusted { plugin } = found else {
        panic!("an installed program the allowlist names asks to be trusted: {found:?}");
    };
    assert_eq!(plugin.program, listed.display().to_string());
}

#[tokio::test]
async fn a_policy_that_starts_denying_drops_the_kept_credential_at_once() {
    let aws = BareAws::start(&["bin"]).await;
    aws.install("bin");
    let review = aws.core.review().await;
    aws.core
        .trust_plugins(vec![review.plugins[0].plugin.digest.clone()])
        .unwrap();
    aws.core.set_focused(true);
    let _ = aws.core.cluster_version("kind-0").await;
    assert_eq!(aws.runs(), 1);
    let (send, mut auth) = sink();
    let shown = aws
        .core
        .follow_auth(&aws.window, "kind-0".to_owned(), send)
        .await;
    assert!(
        matches!(
            shown,
            twigo_ipc::ContextAuth::Plugin {
                status: twigo_ipc::PluginStatus::Ready { .. },
                ..
            }
        ),
        "{shown:?}"
    );

    aws.kuberc("DenyAll");
    let denied = BareAws::next(&mut auth).await;
    assert!(
        matches!(denied, twigo_ipc::ContextAuth::Denied { .. }),
        "{denied:?}"
    );
    aws.kuberc("AllowAll");
    let allowed = BareAws::next(&mut auth).await;
    assert!(
        matches!(
            allowed,
            twigo_ipc::ContextAuth::Plugin {
                status: twigo_ipc::PluginStatus::Idle,
                ..
            }
        ),
        "{allowed:?}"
    );
    assert_eq!(aws.runs(), 1);
}

fn pods(space: &str) -> ListQuery {
    ListQuery {
        space: space.to_owned(),
        gvr: twigo_ipc::Gvr {
            group: String::new(),
            version: "v1".to_owned(),
            resource: "pods".to_owned(),
        },
        namespaced: true,
        namespaces: Vec::new(),
        label_selector: None,
        field_selector: None,
        owners: None,
        text: None,
        name_only: false,
        columns: None,
        sort: None,
        count_by: None,
        group_by: None,
        values: None,
        annotated: false,
    }
}

#[tokio::test]
async fn a_window_reaches_only_its_own_lists_and_a_reload_drops_them() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let window = windows.open("main");
    let other = windows.open("other");
    let space = core.state.open_space("kind-test").id;
    let (sender, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let id = core
        .list_subscribe(&window, pods(&space), move |batch| {
            sender.send(batch).is_ok()
        })
        .await
        .unwrap();
    let rows = SetWindow {
        id,
        start: 0,
        end: 40,
        metrics: false,
        seen: true,
    };
    window.list_set_window(rows).unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), batches.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.status, ViewState::Connecting { cause: None });
    let ack = Ack { id, seq: first.seq };
    window.list_ack(ack).unwrap();
    for refused in [
        other.list_set_window(rows),
        other.list_ack(ack),
        other.list_unsubscribe(id),
    ] {
        assert_eq!(refused.unwrap_err().kind, ErrorKind::NotFound);
    }

    windows.open("main");
    assert_eq!(window.list_ack(ack).unwrap_err().kind, ErrorKind::NotFound);
    tokio::time::timeout(Duration::from_secs(5), async {
        while batches.recv().await.is_some() {}
    })
    .await
    .expect("the batcher ended with its window");
    let (sender, _batches) = tokio::sync::mpsc::unbounded_channel();
    let late = core.hub.rows(Query {
        context: "kind-test".to_owned(),
        resource: Resource {
            group: String::new(),
            version: "v1".to_owned(),
            resource: "pods".to_owned(),
            namespaced: true,
        },
        format: RowFormat::Table,
        namespaces: Vec::new(),
        selectors: Selectors::default(),
    });
    let late = Batcher::spawn(
        "list",
        late.await.unwrap(),
        Spec::new("kind-test", &pods(&space)).unwrap(),
        None,
        None,
        None,
        move |batch| sender.send(batch).is_ok(),
    );
    assert_eq!(
        window.keep(late).unwrap_err().kind,
        ErrorKind::Unavailable,
        "asked for before the reload, answered after"
    );
}

fn view_of(id: SubscriptionId, view: u32, text: Option<&str>) -> SetView {
    SetView {
        id,
        view,
        text: text.map(str::to_owned),
        columns: None,
        sort: Some(Sort {
            column: "Name".to_owned(),
            descending: true,
        }),
        count_by: None,
        group_by: None,
        values: None,
    }
}

#[tokio::test]
async fn a_view_change_reaches_its_own_list_and_a_regex_that_does_not_parse_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let window = windows.open("main");
    let other = windows.open("other");
    let space = core.state.open_space("kind-test").id;
    let (sender, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let id = core
        .list_subscribe(&window, pods(&space), move |batch| {
            sender.send(batch).is_ok()
        })
        .await
        .unwrap();
    window
        .list_set_window(SetWindow {
            id,
            start: 0,
            end: 40,
            metrics: false,
            seen: true,
        })
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), batches.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.view, 0);
    window.list_ack(Ack { id, seq: first.seq }).unwrap();

    assert_eq!(
        other.list_set_view(view_of(id, 1, None)).unwrap_err().kind,
        ErrorKind::NotFound,
        "a window reaches only its own lists"
    );
    let refused = window.list_set_view(view_of(id, 1, Some("/(/")));
    assert_eq!(refused.unwrap_err().kind, ErrorKind::InvalidInput);

    window.list_set_view(view_of(id, 2, Some("web"))).unwrap();
    let second = tokio::time::timeout(Duration::from_secs(5), batches.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (second.seq, second.view),
        (first.seq + 1, 2),
        "the refused change numbered nothing"
    );
}

#[tokio::test]
async fn a_list_of_an_unknown_space_or_a_bad_selector_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let window = windows.open("main");
    let refused = core
        .list_subscribe(&window, pods("nowhere"), |_| true)
        .await;
    assert_eq!(refused.unwrap_err().kind, ErrorKind::NotFound);
    let space = core.state.open_space("kind-test").id;
    let mut bad = pods(&space);
    bad.label_selector = Some("app in web".to_owned());
    let refused = core.list_subscribe(&window, bad, |_| true).await;
    assert_eq!(refused.unwrap_err().kind, ErrorKind::InvalidInput);
}

fn pod(space: &str) -> twigo_ipc::OpenObject {
    twigo_ipc::OpenObject {
        object: twigo_ipc::ObjectQuery {
            space: space.to_owned(),
            gvr: twigo_ipc::Gvr {
                group: String::new(),
                version: "v1".to_owned(),
                resource: "pods".to_owned(),
            },
            namespaced: true,
            namespace: Some("default".to_owned()),
            name: "web".to_owned(),
        },
        parts: twigo_ipc::ObjectParts {
            overview: true,
            ..Default::default()
        },
    }
}

#[tokio::test]
async fn a_window_reaches_only_its_own_objects_and_a_reload_closes_them() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let window = windows.open("main");
    let other = windows.open("other");
    let space = core.state.open_space("kind-test").id;
    let (sender, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let id = core
        .object_open(&window, pod(&space), move |batch| {
            sender.send(batch).is_ok()
        })
        .await
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), batches.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.status, ViewState::Connecting { cause: None });
    assert!(!first.exists && first.overview.is_none());
    let ack = Ack { id, seq: first.seq };
    window.object_ack(ack).unwrap();
    let parts = twigo_ipc::SetParts {
        id,
        parts: twigo_ipc::ObjectParts::default(),
    };
    let values = twigo_ipc::GetValues {
        id,
        keys: vec!["mode".to_owned()],
    };
    assert_eq!(
        window.object_values(values.clone()).unwrap_err().kind,
        ErrorKind::NotFound,
        "nothing is listed yet"
    );
    for refused in [
        other.object_set_parts(parts),
        other.object_ack(ack),
        other.object_values(values).map(drop),
        other.object_close(id),
    ] {
        assert_eq!(refused.unwrap_err().kind, ErrorKind::NotFound);
    }

    windows.open("main");
    assert_eq!(
        window.object_ack(ack).unwrap_err().kind,
        ErrorKind::NotFound
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while batches.recv().await.is_some() {}
    })
    .await
    .expect("the object ended with its window");
}

fn attention(space: &str) -> twigo_ipc::SpaceScope {
    twigo_ipc::SpaceScope {
        space: space.to_owned(),
        namespaces: vec!["default".to_owned()],
    }
}

#[tokio::test]
async fn a_window_reaches_only_its_own_attention_and_a_reload_closes_it() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let window = windows.open("main");
    let other = windows.open("other");
    let space = core.state.open_space("kind-test").id;
    let (sender, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let id = core
        .attention_open(&window, attention(&space), move |batch| {
            sender.send(batch).is_ok()
        })
        .await
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), batches.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        first.attention.status,
        ViewState::Connecting { cause: None }
    );
    let ack = Ack { id, seq: first.seq };
    window.attention_ack(ack).unwrap();
    for refused in [other.attention_ack(ack), other.attention_close(id)] {
        assert_eq!(refused.unwrap_err().kind, ErrorKind::NotFound);
    }

    windows.open("main");
    assert_eq!(
        window.attention_ack(ack).unwrap_err().kind,
        ErrorKind::NotFound
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while batches.recv().await.is_some() {}
    })
    .await
    .expect("the attention ended with its window");
}

#[tokio::test]
async fn a_namespaced_object_without_a_namespace_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let window = windows.open("main");
    let space = core.state.open_space("kind-test").id;
    let mut nowhere = pod(&space);
    nowhere.object.namespace = None;
    let refused = core.object_open(&window, nowhere, |_| true).await;
    assert_eq!(
        refused.unwrap_err().code,
        twigo_ipc::ErrorCode::InternalRequest
    );
}

fn logs(space: &str, group: &str, resource: &str) -> twigo_ipc::OpenLogs {
    twigo_ipc::OpenLogs {
        target: twigo_ipc::LogTarget {
            space: space.to_owned(),
            gvr: twigo_ipc::Gvr {
                group: group.to_owned(),
                version: "v1".to_owned(),
                resource: resource.to_owned(),
            },
            namespace: "default".to_owned(),
            name: "web".to_owned(),
        },
        source: twigo_ipc::LogSource {
            containers: twigo_ipc::Containers::Default,
            pods: None,
            since: twigo_ipc::Since::Seconds { seconds: 900 },
            previous: false,
        },
        view: twigo_ipc::LogView {
            level: twigo_ipc::LevelFilter::All,
            filter: None,
            search: None,
            range: None,
        },
    }
}

#[tokio::test]
async fn a_window_reaches_only_its_own_logs_and_a_reload_closes_them() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let window = windows.open("main");
    let other = windows.open("other");
    let space = core.state.open_space("kind-test").id;
    let (sender, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let id = core
        .logs_open(&window, logs(&space, "", "pods"), move |batch| {
            sender.send(batch).is_ok()
        })
        .await
        .unwrap();
    let tail = twigo_ipc::SetLogWindow {
        id,
        window: twigo_ipc::LogWindow::Tail { count: 100 },
    };
    window.logs_set_window(tail).unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), batches.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.status, ViewState::Connecting { cause: None });
    assert_eq!(first.pods, Some(Vec::new()));
    assert_eq!(first.window.map(|window| window.entries.len()), Some(0));
    let ack = Ack { id, seq: first.seq };
    window.logs_ack(ack).unwrap();
    assert_eq!(window.logs_file_name(id).unwrap(), "web.log");
    let bad = twigo_ipc::SetLogView {
        id,
        view: twigo_ipc::LogView {
            filter: Some("/web-[/".to_owned()),
            ..logs(&space, "", "pods").view
        },
    };
    assert_eq!(
        window.logs_set_view(bad).unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    let file = dir.path().join("web.log");
    let download = twigo_ipc::DownloadLogs { id, filtered: true };
    window.logs_write(download, &file).await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"");
    for refused in [
        other.logs_set_window(tail),
        other.logs_ack(ack),
        other.logs_close(id),
    ] {
        assert_eq!(refused.unwrap_err().kind, ErrorKind::NotFound);
    }

    windows.open("main");
    assert_eq!(window.logs_ack(ack).unwrap_err().kind, ErrorKind::NotFound);
    tokio::time::timeout(Duration::from_secs(5), async {
        while batches.recv().await.is_some() {}
    })
    .await
    .expect("the session ended with its window");
}

#[tokio::test]
async fn a_command_from_the_page_before_a_reload_finds_it_gone_and_leaves_the_next_page_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (watch, publish) = twigo_keyboard::LayoutWatch::publishing(layout("us"));
    let (core, windows) = TestCore::new(dir.path()).keyboard(watch).core();
    let gone = ErrorCode::WindowGone;
    assert_eq!(windows.page_id("main").unwrap_err().code, gone);
    let first = windows.open("main");
    let before = windows.page_id("main").unwrap();
    assert!(Arc::ptr_eq(&windows.page("main", before).unwrap(), &first));

    let next = windows.open("main");
    let now = windows.page_id("main").unwrap();
    assert!(Arc::ptr_eq(&windows.page("main", now).unwrap(), &next));
    let (send, mut sent) = sink();
    let landed = windows
        .page("main", before)
        .and_then(|page| core.follow_keyboard(&page, send));
    assert_eq!(landed.unwrap_err().code, gone);
    publish(layout("ua"));
    assert!(sent.try_recv().is_err(), "nothing follows in the next page");

    windows.end("main");
    assert_eq!(windows.page("main", now).map(drop).unwrap_err().code, gone);
}

#[tokio::test]
async fn the_focus_stays_while_any_window_has_it_through_a_reload_until_its_window_closes() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let focused = || *core.focused.borrow();
    windows.open("main");
    windows.open("other");

    windows.focus("main", true);
    windows.focus("other", true);
    windows.focus("main", false);
    assert!(
        focused(),
        "the focus moved to the other before the main lost it"
    );
    windows.focus("other", false);
    windows.focus("main", true);
    assert!(
        focused(),
        "the main gained the focus after the other lost it"
    );

    windows.open("main");
    assert!(focused(), "a reload keeps the focus");
    windows.end("main");
    assert!(!focused(), "the window with the focus closed");
}

#[tokio::test]
async fn a_page_that_ended_keeps_no_follower() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let first = windows.open("main");
    windows.open("main");
    let (approvals, asked) = tokio::sync::mpsc::unbounded_channel();
    core.follow_approvals(&first, move |event| approvals.send(event).is_ok());
    let (offers, offered) = tokio::sync::mpsc::unbounded_channel();
    let waiting = core.follow_kubeconfig_offers(&first, move |event| offers.send(event).is_ok());
    let (forwards, forwarded) = tokio::sync::mpsc::unbounded_channel();
    let listed = core.follow_forwards(&first, move |event| forwards.send(event).is_ok());
    assert!(waiting.is_empty() && listed.is_empty());
    assert!(asked.is_closed() && asked.is_empty());
    assert!(offered.is_closed() && offered.is_empty());
    assert!(forwarded.is_closed() && forwarded.is_empty());
}

fn keeps_the_later_follow<E: Send + 'static>(
    windows: &Windows,
    kind: Follows,
    later_first: bool,
    register: impl Fn(&WindowId, Box<dyn FnMut(E) -> bool + Send>) -> Option<Unfollow>,
) {
    let page = windows.open("main");
    let (mut sinks, mut unfollows) = (Vec::new(), Vec::new());
    for _ in 0..2 {
        let (sent, got) = tokio::sync::mpsc::unbounded_channel();
        let send = Box::new(move |event| sent.send(event).is_ok());
        unfollows.push(register(page.id(), send).unwrap());
        sinks.push(got);
    }
    if later_first {
        unfollows.reverse();
    }
    for unfollow in unfollows {
        page.follow(kind, unfollow);
    }
    let (earlier, later) = (&sinks[0], &sinks[1]);
    let case = format!("{kind:?}, the later follow's slot filled first: {later_first}");
    assert!(earlier.is_closed(), "the earlier follower stayed: {case}");
    assert!(!later.is_closed(), "the page follows nothing: {case}");
    windows.end("main");
    assert!(later.is_closed(), "the end kept the follower: {case}");
}

#[test]
fn the_later_of_two_follows_of_a_kind_is_the_one_its_page_keeps_whatever_order_their_steps_come_in()
{
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    for later_first in [true, false] {
        keeps_the_later_follow(&windows, Follows::Approvals, later_first, |window, send| {
            core.approvals.follow(window, send)
        });
        keeps_the_later_follow(&windows, Follows::Offers, later_first, |window, send| {
            core.terminals.offers.follow(window, send).1
        });
        keeps_the_later_follow(&windows, Follows::Forwards, later_first, |window, send| {
            core.forwards.follow(window, send).1
        });
    }
}

async fn ends<T>(sent: &mut tokio::sync::mpsc::UnboundedReceiver<T>) -> bool {
    let closing = async { while sent.recv().await.is_some() {} };
    tokio::time::timeout(Duration::from_secs(5), closing)
        .await
        .is_ok()
}

#[tokio::test]
async fn the_later_follow_of_a_value_is_the_one_its_page_keeps_though_the_earlier_answers_last() {
    use std::pin::Pin;

    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).kubeconfig(UNREACHABLE).core();
    let (contexts, auth) = (windows.open("contexts"), windows.open("auth"));
    let context = || "kind-local".to_owned();
    let (earlier_contexts, mut earlier_contexts_sees) = sink();
    let (earlier_auth, mut earlier_auth_sees) = sink();
    let (later_contexts, mut later_contexts_sees) = sink();
    let (later_auth, mut later_auth_sees) = sink();
    let mut follows: Vec<Pin<Box<dyn Future<Output = ()> + '_>>> = vec![
        Box::pin(async {
            core.follow_contexts(&contexts, earlier_contexts).await;
        }),
        Box::pin(async {
            core.follow_auth(&auth, context(), earlier_auth).await;
        }),
        Box::pin(async {
            core.follow_contexts(&contexts, later_contexts).await;
        }),
        Box::pin(async {
            core.follow_auth(&auth, context(), later_auth).await;
        }),
    ];
    std::future::poll_fn(|cx| {
        for follow in &mut follows {
            assert!(
                follow.as_mut().poll(cx).is_pending(),
                "waits for the catalog"
            );
        }
        std::task::Poll::Ready(())
    })
    .await;
    core.catalog.follow(crate::catalog::sources(
        Some(dir.path().join("config")),
        None,
        None,
    ));
    for follow in follows.iter_mut().rev() {
        follow.as_mut().await;
    }

    assert!(ends(&mut earlier_contexts_sees).await);
    assert!(ends(&mut earlier_auth_sees).await);
    assert!(!later_contexts_sees.is_closed() && !later_auth_sees.is_closed());
    windows.end("contexts");
    windows.end("auth");
    assert!(ends(&mut later_contexts_sees).await);
    assert!(ends(&mut later_auth_sees).await);
}

#[test]
fn nothing_is_told_to_a_page_that_ended() {
    let pages = crate::windows::Pages::default();
    let (ended, open) = (pages.page(), pages.page());
    let (sent, told) = std::sync::mpsc::channel();
    let follower = |name: &'static str| {
        let sent = sent.clone();
        Box::new(move |event| sent.send((name, event)).is_ok())
    };
    let mut one = crate::windows::Followers::default();
    one.insert(ended.id(), follower("ended"));
    let mut all = crate::windows::Followers::default();
    all.insert(ended.id(), follower("ended"));
    all.insert(open.id(), follower("open"));
    ended.end();
    assert!(!one.tell(ended.id(), 1));
    all.tell_all(&2);
    assert_eq!(told.try_iter().collect::<Vec<_>>(), [("open", 2)]);
}

#[tokio::test]
async fn an_id_of_another_kind_is_not_found_and_no_page_reuses_an_id() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let space = core.state.open_space("kind-test").id;
    let window = windows.open("main");
    let list = core
        .list_subscribe(&window, pods(&space), |_| true)
        .await
        .unwrap();
    let object = core
        .object_open(&window, pod(&space), |_| true)
        .await
        .unwrap();
    let attended = core
        .attention_open(&window, attention(&space), |_| true)
        .await
        .unwrap();
    assert_ne!(list, object);
    assert_ne!(list, attended);
    let not_found = twigo_ipc::ErrorCode::SubscriptionNotFound;
    let refused = window.object_ack(Ack { id: list, seq: 1 }).unwrap_err();
    assert_eq!(refused.code, not_found);
    assert_eq!(window.object_close(list).unwrap_err().code, not_found);
    assert_eq!(window.list_unsubscribe(object).unwrap_err().code, not_found);
    assert_eq!(window.attention_close(object).unwrap_err().code, not_found);
    assert_eq!(window.object_close(attended).unwrap_err().code, not_found);
    window.list_unsubscribe(list).unwrap();
    window.object_close(object).unwrap();
    window.attention_close(attended).unwrap();

    let reloaded = windows.open("main");
    let next = core
        .list_subscribe(&reloaded, pods(&space), |_| true)
        .await
        .unwrap();
    assert!(![list, object].contains(&next), "{next:?}");
}

#[tokio::test]
async fn a_page_s_end_ends_every_item_and_follower_it_holds() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let space = core.state.open_space("kind-test").id;
    let window = windows.open("main");
    let mut sent = Vec::new();
    core.list_subscribe(&window, pods(&space), follow(&mut sent))
        .await
        .unwrap();
    core.object_open(&window, pod(&space), follow(&mut sent))
        .await
        .unwrap();
    core.attention_open(&window, attention(&space), follow(&mut sent))
        .await
        .unwrap();
    core.logs_open(&window, logs(&space, "", "pods"), follow(&mut sent))
        .await
        .unwrap();
    let release = twigo_ipc::OpenRelease {
        release: twigo_ipc::ReleaseRef {
            space: space.clone(),
            namespace: "default".to_owned(),
            name: "web".to_owned(),
        },
        revision: None,
        parts: twigo_ipc::ReleaseParts::default(),
    };
    core.helm_release_open(&window, release, follow(&mut sent))
        .await
        .unwrap();
    core.follow_approvals(&window, follow(&mut sent));
    core.follow_kubeconfig_offers(&window, follow(&mut sent));
    core.follow_forwards(&window, follow(&mut sent));

    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(sent.iter().all(|sent_to| !sent_to.is_closed()));
    windows.end("main");
    for mut sent_to in sent {
        tokio::time::timeout(Duration::from_secs(5), async {
            while sent_to.recv().await.is_some() {}
        })
        .await
        .expect("the item or follower ended with its page");
    }
    let late = core.list_subscribe(&window, pods(&space), |_| true).await;
    assert_eq!(
        late.unwrap_err().code,
        twigo_ipc::ErrorCode::WindowGone,
        "kept after the end"
    );
}

fn layout(id: &str) -> twigo_ipc::KeyboardLayout {
    twigo_ipc::KeyboardLayout {
        id: id.to_owned(),
        keys: std::collections::BTreeMap::new(),
    }
}

/// A sink that says only that it was sent to, into a receiver of `sent`
/// that closes as the sink goes.
fn follow<T: 'static>(
    sent: &mut Vec<tokio::sync::mpsc::UnboundedReceiver<()>>,
) -> impl FnMut(T) -> bool + Send + 'static {
    let (sender, sent_to) = tokio::sync::mpsc::unbounded_channel();
    sent.push(sent_to);
    move |_| sender.send(()).is_ok()
}

/// Follows each value a page follows of the app on `window`, each into a
/// receiver that closes as its follower goes.
async fn follow_every_value(
    core: &Arc<Core>,
    window: &Window,
    space: &str,
) -> Vec<tokio::sync::mpsc::UnboundedReceiver<()>> {
    let mut sent = Vec::new();
    core.follow_contexts(window, follow(&mut sent)).await;
    core.follow_problems(window, follow(&mut sent)).await;
    core.follow_auth(window, "kind-local".to_owned(), follow(&mut sent))
        .await;
    core.follow_resources(window, space, follow(&mut sent))
        .await;
    core.follow_shell_environment(window, follow(&mut sent))
        .await;
    core.follow_keyboard(window, follow(&mut sent)).unwrap();
    sent
}

async fn closed(sent: Vec<tokio::sync::mpsc::UnboundedReceiver<()>>, what: &str) {
    for (kind, mut sent_to) in sent.into_iter().enumerate() {
        tokio::time::timeout(Duration::from_secs(5), async {
            while sent_to.recv().await.is_some() {}
        })
        .await
        .unwrap_or_else(|_| panic!("follower {kind} {what}"));
    }
}

#[tokio::test]
async fn a_page_s_follower_of_a_value_replaces_the_one_before_and_goes_with_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let (watch, _publish) = twigo_keyboard::LayoutWatch::publishing(layout("us"));
    let (core, windows) = TestCore::new(dir.path())
        .kubeconfig(UNREACHABLE)
        .keyboard(watch)
        .start();
    core.catalog.contexts().await;
    let space = core.state.open_space("kind-local").id;
    let window = windows.open("main");

    let replaced = follow_every_value(&core, &window, &space).await;
    let kept = follow_every_value(&core, &window, &space).await;
    closed(replaced, "went as the next of its kind came").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(kept.iter().all(|sent_to| !sent_to.is_closed()));
    windows.end("main");
    closed(kept, "went with its page").await;
}

#[tokio::test]
async fn a_page_that_ended_keeps_no_follower_of_a_value() {
    let dir = tempfile::tempdir().unwrap();
    let (watch, _publish) = twigo_keyboard::LayoutWatch::publishing(layout("us"));
    let (core, windows) = TestCore::new(dir.path())
        .kubeconfig(UNREACHABLE)
        .keyboard(watch)
        .start();
    core.catalog.contexts().await;
    let space = core.state.open_space("kind-local").id;
    let ended = windows.open("main");
    windows.open("main");

    let followers = follow_every_value(&core, &ended, &space).await;
    closed(followers, "stayed on a page that had ended").await;
}

fn refusing<T: 'static>(
    sent: &mut Vec<tokio::sync::mpsc::UnboundedReceiver<()>>,
) -> impl FnMut(T) -> bool + Send + 'static {
    let (sender, sent_to) = tokio::sync::mpsc::unbounded_channel();
    sent.push(sent_to);
    move |_| {
        let _ = sender.send(());
        false
    }
}

#[tokio::test]
async fn a_follower_whose_sink_refuses_a_send_sends_no_more() {
    let dir = tempfile::tempdir().unwrap();
    let (watch, publish) = twigo_keyboard::LayoutWatch::publishing(layout("us"));
    let (core, windows) = TestCore::new(dir.path())
        .kubeconfig(UNREACHABLE)
        .keyboard(watch)
        .start();
    core.catalog.contexts().await;
    let space = core.state.open_space("kind-local").id;
    let window = windows.open("main");
    let mut sent = Vec::new();
    core.follow_contexts(&window, refusing(&mut sent)).await;
    core.follow_problems(&window, refusing(&mut sent)).await;
    core.follow_auth(&window, "kind-new".to_owned(), refusing(&mut sent))
        .await;
    core.follow_resources(&window, &space, refusing(&mut sent))
        .await;
    core.follow_shell_environment(&window, refusing(&mut sent))
        .await;
    core.follow_keyboard(&window, refusing(&mut sent)).unwrap();

    mark_local(&core);
    twigo_log::problems::report(IpcError::new(
        ErrorCode::KeyboardUnavailable,
        "a problem of this test",
    ));
    let added = format!("{UNREACHABLE}- name: kind-new\n  context: {{ cluster: c, user: u }}\n");
    std::fs::write(dir.path().join("config.new"), added).unwrap();
    std::fs::rename(dir.path().join("config.new"), dir.path().join("config")).unwrap();
    core.environment.panicked();
    publish(layout("ua"));

    for (kind, mut sent_to) in sent.into_iter().enumerate() {
        let sends = tokio::time::timeout(Duration::from_secs(5), async {
            let mut sends = 0;
            while sent_to.recv().await.is_some() {
                sends += 1;
            }
            sends
        })
        .await
        .unwrap_or_else(|_| panic!("follower {kind} went on after its sink refused a send"));
        assert_eq!(sends, 1, "follower {kind}");
    }
    twigo_log::problems::clear(ErrorCode::KeyboardUnavailable);
}

/// What `sent` gets next, and nothing after it for a while.
async fn once<T: std::fmt::Debug>(sent: &mut tokio::sync::mpsc::UnboundedReceiver<T>) -> T {
    let next = tokio::time::timeout(Duration::from_secs(5), sent.recv())
        .await
        .expect("sent within five seconds")
        .unwrap();
    let again = tokio::time::timeout(Duration::from_millis(300), sent.recv()).await;
    assert!(again.is_err(), "sent once: {again:?}");
    next
}

#[tokio::test]
async fn the_contexts_come_again_once_for_a_change_of_what_one_lets_through_or_of_the_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let (core, window) = running(dir.path(), UNREACHABLE);
    let (send, mut sent) = sink();
    let first = core.follow_contexts(&window, send).await;
    assert_eq!(first.contexts.len(), 4);

    mark_local(&core);
    let marked = once(&mut sent).await;
    let local = marked.contexts.iter().find(|c| c.name == "kind-local");
    assert_eq!(local.unwrap().access.environment, Some(Environment::Local));

    let edited = UNREACHABLE.replace(
        "  context: { cluster: c, user: u }",
        "  context: { cluster: c, user: u, namespace: team }",
    );
    let (mut catalog, mut access) = (core.catalog.subscribe(), core.policy.changes());
    catalog.borrow_and_update();
    access.borrow_and_update();
    let config = dir.path().join("config");
    std::fs::write(&config, &edited).unwrap();
    core.catalog
        .follow(catalog::sources(Some(config), None, None));
    assert!(
        catalog.has_changed().unwrap() && access.has_changed().unwrap(),
        "the edit ticks both before the follower runs"
    );
    let listed = once(&mut sent).await;
    let unmarked = listed.contexts.iter().find(|c| c.name == "kind-unmarked");
    assert_eq!(unmarked.unwrap().namespace.as_deref(), Some("team"));

    let twice = format!("{edited}- name: kind-local\n  context: {{ cluster: c, user: u }}\n");
    std::fs::write(dir.path().join("config.new"), twice).unwrap();
    std::fs::rename(dir.path().join("config.new"), dir.path().join("config")).unwrap();
    let listed = once(&mut sent).await;
    assert_eq!(listed.contexts.len(), 5, "{listed:?}");
}

#[tokio::test]
async fn a_kuberc_that_cannot_be_used_is_a_problem_until_it_can() {
    let home = tempfile::tempdir().unwrap();
    let kuberc = home.path().join(".kube").join("kuberc");
    std::fs::create_dir_all(kuberc.parent().unwrap()).unwrap();
    let preference = "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\n";
    std::fs::write(
        &kuberc,
        format!("{preference}credentialPluginPolicy: Deny\n"),
    )
    .unwrap();
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(data.path()).core();
    let (_shell, followed) = watch::channel(Status::Resolved(Arc::new(ShellEnv::from_iter([(
        OsString::from("HOME"),
        home.path().as_os_str().to_owned(),
    )]))));
    let core = core.start_for_tests(followed, None);
    let window = windows.open("main");
    let (send, mut sent) = sink();
    let mut problems = core.follow_problems(&window, send).await;
    let listed = |problems: &[IpcError]| {
        problems
            .iter()
            .filter(|problem| problem.code == ErrorCode::KubercUnreadable)
            .map(|problem| problem.message.clone())
            .find(|told| told.contains(&kuberc.display().to_string()))
    };
    let mut until = async |told: bool| {
        while listed(&problems).is_some() != told {
            problems = tokio::time::timeout(Duration::from_secs(10), sent.recv())
                .await
                .expect("the list changes")
                .unwrap();
        }
        listed(&problems)
    };
    let told = until(true).await.unwrap();
    assert!(told.contains("unknown plugin policy: \"Deny\""), "{told}");

    std::fs::write(
        &kuberc,
        format!("{preference}credentialPluginPolicy: DenyAll\n"),
    )
    .unwrap();
    until(false).await;
}

#[tokio::test]
async fn a_page_follows_twigo_s_own_problems_and_a_space_s_resources() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let window = windows.open("main");
    let problem = IpcError::new(ErrorCode::KeyboardNotFound, "a problem of this test");
    let (send, mut sent) = sink();
    let before = core.follow_problems(&window, send).await;
    assert!(!before.contains(&problem));
    twigo_log::problems::report(problem.clone());
    let told = async { while !sent.recv().await.unwrap().contains(&problem) {} };
    tokio::time::timeout(Duration::from_secs(5), told)
        .await
        .expect("the follower sends the list with it");
    twigo_log::problems::clear(ErrorCode::KeyboardNotFound);

    let (send, mut sent) = sink();
    core.follow_resources(&window, "nowhere", send).await;
    let Some(twigo_ipc::Discovered::Failed { error }) = sent.recv().await else {
        panic!("a space it does not have fails");
    };
    assert_eq!(error.code, ErrorCode::SpaceNotFound);
}

#[tokio::test]
async fn a_page_follows_the_keyboard_layout_and_a_watch_that_did_not_start_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let (watch, publish) = twigo_keyboard::LayoutWatch::publishing(layout("us"));
    let (core, windows) = TestCore::new(dir.path()).keyboard(watch).core();
    let (send, mut sent) = sink();
    let first = core.follow_keyboard(&windows.open("main"), send).unwrap();
    assert_eq!(first.id, "us");
    publish(layout("ua"));
    assert_eq!(sent.try_recv().unwrap().id, "ua");

    let other = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(other.path()).core();
    let refused = core
        .follow_keyboard(&windows.open("main"), |_| true)
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::KeyboardUnavailable);
}

#[tokio::test]
async fn logs_of_a_kind_without_pods_or_an_unknown_space_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let window = windows.open("main");
    let refused = core
        .logs_open(&window, logs("nowhere", "", "pods"), |_| true)
        .await;
    assert_eq!(refused.unwrap_err().kind, ErrorKind::NotFound);
    let space = core.state.open_space("kind-test").id;
    let refused = core
        .logs_open(&window, logs(&space, "", "services"), |_| true)
        .await;
    assert_eq!(refused.unwrap_err().kind, ErrorKind::InvalidInput);
    let deployment = core
        .logs_open(&window, logs(&space, "apps", "deployments"), |_| true)
        .await;
    assert!(deployment.is_ok(), "{deployment:?}");
}

/// A running core over the kubeconfig `text`, whose cluster nothing listens
/// on, so a request that reaches the network fails as unavailable.
fn running(dir: &Path, text: &str) -> (Started, Arc<Window>) {
    let (core, windows) = TestCore::new(dir).kubeconfig(text).start();
    (core, windows.open("main"))
}

const UNREACHABLE: &str = "
clusters: [{ name: c, cluster: { server: 'http://127.0.0.1:1' } }]
users: [{ name: u, user: {} }]
contexts:
- name: kind-local
  context:
    cluster: c
    user: u
    extensions: [{ name: twigo, extension: { environment: local } }]
- name: kind-unmarked
  context: { cluster: c, user: u }
- name: kind-locked
  context:
    cluster: c
    user: u
    extensions: [{ name: twigo, extension: { readOnly: true } }]
- name: kind-prod
  context:
    cluster: c
    user: u
    extensions: [{ name: twigo, extension: { environment: production } }]
";

const CONFIGMAPS: &str = "/api/v1/namespaces/a/configmaps";

fn configmap() -> http::Request<Vec<u8>> {
    http::Request::post(CONFIGMAPS).body(Vec::new()).unwrap()
}

async fn writing(core: &Core, context: &str) -> Clients {
    let clients = core.clients(context).await.unwrap();
    twigo_kube::testing::planned(&clients, &core.policy, &[("POST", CONFIGMAPS)])
}

async fn create_a_configmap(core: &Core, context: &str) -> IpcError {
    let clients = writing(core, context).await;
    let error = clients.api.request_text(configmap()).await.unwrap_err();
    twigo_kube::errors::request(&error)
}

async fn protect(core: &Core, window: &Window, request: PlanRequest) -> Result<(), IpcError> {
    let plan = core.command_plan(window, request).await?;
    let typed = match plan.friction {
        Friction::Typed { text } => Some(text),
        _ => None,
    };
    let execute = Execute {
        plan: plan.id,
        typed,
    };
    core.command_execute(window, execute, |_| true).await
}

fn access(core: &Core, context: &str) -> twigo_ipc::ContextAccess {
    let contexts = core.catalog.current().unwrap().ipc(&core.policy);
    let found = contexts.contexts.into_iter().find(|c| c.name == context);
    found.unwrap().access
}

/// Marks kind-local Local, as a person would: its kubeconfig's `local` is
/// no mark.
fn mark_local(core: &Core) {
    core.policy
        .set_environment("kind-local", Some(Environment::Local))
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn the_namespaces_of_a_cluster_that_refuses_the_connection_say_so() {
    let fake = twigo_cache::fake::Fake::default();
    fake.state().refused = true;
    let (hub, _clients) = fake.hub(twigo_kube::client::Budgets::default());

    let state = hub.namespaces("kind-local").await.unwrap_err();
    let error = namespaces_unavailable(state);
    assert_eq!(error.code, twigo_ipc::ErrorCode::ConnectRefused);
}

#[tokio::test]
async fn a_context_s_mode_comes_from_its_kubeconfig_and_reaches_its_clients() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = running(dir.path(), UNREACHABLE);
    core.catalog.contexts().await;

    assert_eq!(access(&core, "kind-locked").mode, Mode::ReadOnly);
    assert_eq!(access(&core, "kind-locked").source, ModeSource::Kubeconfig);
    let prod = access(&core, "kind-prod");
    assert_eq!(prod.mode, Mode::ReadOnly);
    assert_eq!(prod.environment, Some(Environment::Production));

    for context in ["kind-unmarked", "kind-local"] {
        let unmarked = access(&core, context);
        assert_eq!(unmarked.mode, Mode::Guarded, "{context}");
        assert_eq!(unmarked.source, ModeSource::Unmarked, "{context}");
        assert_eq!(unmarked.environment, None, "{context}");
        let blocked = create_a_configmap(&core, context).await;
        assert_eq!(blocked.blocked.unwrap().reason, BlockReason::Unmarked);
    }
    for context in ["kind-locked", "kind-prod"] {
        let blocked = create_a_configmap(&core, context).await;
        assert_eq!(blocked.kind, ErrorKind::Permissions, "{context}");
    }

    mark_local(&core);
    let open = create_a_configmap(&core, "kind-local").await;
    assert_eq!(open.kind, ErrorKind::Unavailable, "it reached the network");
}

#[tokio::test]
async fn an_edit_of_a_kubeconfig_only_tightens_and_the_log_records_what_it_changed() {
    let dir = tempfile::tempdir().unwrap();
    let (core, window) = running(dir.path(), UNREACHABLE);
    core.catalog.contexts().await;
    let mut contexts = core.catalog.subscribe();
    contexts.borrow_and_update();
    let edited = UNREACHABLE
        .replace("environment: production", "environment: development")
        .replace(
            "- name: kind-unmarked\n  context: { cluster: c, user: u }",
            "- name: kind-unmarked\n  context: { cluster: c, user: u, extensions: [{ name: twigo, extension: { environment: development } }] }",
        );
    assert_eq!(edited.matches("environment: development").count(), 2);
    std::fs::write(dir.path().join("config"), edited).unwrap();
    tokio::time::timeout(Duration::from_secs(5), contexts.changed())
        .await
        .expect("the catalog reads the edit")
        .unwrap();

    for context in ["kind-prod", "kind-unmarked"] {
        let unmarked = access(&core, context);
        assert_eq!(unmarked.mode, Mode::Guarded, "{context}");
        assert_eq!(unmarked.source, ModeSource::Unmarked, "{context}");
        assert_eq!(unmarked.environment, None, "{context}");
        let blocked = create_a_configmap(&core, context).await;
        assert_eq!(blocked.blocked.unwrap().reason, BlockReason::Unmarked);
    }
    protect(
        &core,
        &window,
        PlanRequest::SetMode {
            context: "kind-prod".to_owned(),
            mode: Some(Mode::ReadOnly),
        },
    )
    .await
    .unwrap();

    let logged = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    let lines: Vec<serde_json::Value> = logged
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|line: &serde_json::Value| line["event"] != "request")
        .collect();
    assert_eq!(lines.len(), 2, "{logged}");
    let edit = &lines[0];
    assert_eq!(edit["event"], "catalog");
    assert_eq!(edit["context"], "kind-prod");
    assert_eq!(edit["before"]["mode"], "read-only");
    assert_eq!(
        edit["before"]["source"],
        serde_json::json!({ "kind": "environment", "environment": "production" })
    );
    assert_eq!(edit["after"]["mode"], "guarded");
    assert_eq!(edit["after"]["source"]["kind"], "unmarked");
    assert_eq!(lines[1]["event"], "protection");
}

#[tokio::test]
async fn a_person_s_choice_changes_clients_already_built_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (core, window) = running(dir.path(), UNREACHABLE);
    core.catalog.contexts().await;
    mark_local(&core);
    let mut changes = core.policy.changes();

    let open = create_a_configmap(&core, "kind-local").await;
    assert_eq!(open.kind, ErrorKind::Unavailable);

    protect(
        &core,
        &window,
        PlanRequest::SetMode {
            context: "kind-local".to_owned(),
            mode: Some(Mode::ReadOnly),
        },
    )
    .await
    .unwrap();
    assert!(changes.has_changed().unwrap());
    changes.borrow_and_update();
    let blocked = create_a_configmap(&core, "kind-local").await;
    assert_eq!(blocked.kind, ErrorKind::Permissions);
    let user = ModeSource::User { overrides: None };
    assert_eq!(blocked.blocked.unwrap().source, user);

    protect(
        &core,
        &window,
        PlanRequest::SetEnvironment {
            context: "kind-locked".to_owned(),
            environment: Some(Environment::Staging),
        },
    )
    .await
    .unwrap();
    assert!(changes.has_changed().unwrap());

    core.state.flush().unwrap();
    let (reopened, _) = running(dir.path(), UNREACHABLE);
    reopened.catalog.contexts().await;
    assert_eq!(access(&reopened, "kind-local").mode, Mode::ReadOnly);
    assert_eq!(access(&reopened, "kind-local").source, user);
    assert_eq!(
        access(&reopened, "kind-locked").environment,
        Some(Environment::Staging)
    );
}

#[tokio::test]
async fn an_unlock_does_not_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (core, window) = running(dir.path(), UNREACHABLE);
    core.catalog.contexts().await;
    protect(
        &core,
        &window,
        PlanRequest::Unlock {
            context: "kind-locked".to_owned(),
        },
    )
    .await
    .unwrap();
    assert_eq!(access(&core, "kind-locked").mode, Mode::Guarded);
    let through = create_a_configmap(&core, "kind-locked").await;
    assert_eq!(through.kind, ErrorKind::Unavailable);

    core.state.flush().unwrap();
    let (reopened, _) = running(dir.path(), UNREACHABLE);
    reopened.catalog.contexts().await;
    assert_eq!(access(&reopened, "kind-locked").mode, Mode::ReadOnly);
}

#[tokio::test]
async fn a_policy_file_entry_refuses_a_mode_and_an_unlock_and_holds_its_mode_under_a_type() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("policy.json"),
        r#"{"contexts": {"kind-local": "read-only"}}"#,
    )
    .unwrap();
    let (core, window) = running(dir.path(), UNREACHABLE);
    core.catalog.contexts().await;

    let context = || "kind-local".to_owned();
    for request in [
        PlanRequest::SetMode {
            context: context(),
            mode: Some(Mode::ReadWrite),
        },
        PlanRequest::Unlock { context: context() },
    ] {
        let refused = core.command_plan(&window, request).await.unwrap_err();
        assert_eq!(refused.kind, ErrorKind::Permissions);
    }
    let development = PlanRequest::SetEnvironment {
        context: context(),
        environment: Some(Environment::Development),
    };
    protect(&core, &window, development).await.unwrap();
    let named = access(&core, "kind-local");
    assert_eq!(named.environment, Some(Environment::Development));
    assert_eq!(named.mode, Mode::ReadOnly);

    assert!(matches!(
        access(&core, "kind-local").source,
        ModeSource::PolicyFile {
            pattern: Some(_),
            ..
        }
    ));
    let blocked = create_a_configmap(&core, "kind-local").await;
    assert_eq!(blocked.kind, ErrorKind::Permissions);
}

#[tokio::test]
async fn under_a_policy_file_a_type_asks_for_the_name_where_a_set_of_locks_gone_shows_it_lowering_and_names_that_set()
 {
    let read_write = Some(", it will be read-write");
    let unlocked = Some(" and its kubeconfig's lock goes, it will be read-write");
    let guarded = Some(", it will be guarded");
    let files = [
        (
            r#"{"contexts": {"kind-*": "read-only"}}"#,
            vec![
                ("kind-local", Environment::Staging, false, guarded),
                ("kind-local", Environment::Development, true, read_write),
                ("kind-prod", Environment::Development, true, read_write),
                ("kind-locked", Environment::Development, true, unlocked),
                ("kind-unmarked", Environment::Production, false, None),
            ],
        ),
        (
            r#"{"contexts": {"kind-prod": "guarded", "kind-unmarked": "read-write", "kind-locked": "read-write"}}"#,
            vec![
                ("kind-prod", Environment::Staging, true, guarded),
                ("kind-unmarked", Environment::Development, true, read_write),
                ("kind-locked", Environment::Development, true, unlocked),
            ],
        ),
    ];
    for (entries, cases) in files {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.json");
        std::fs::write(&path, entries).unwrap();
        let (core, window) = running(dir.path(), UNREACHABLE);
        core.catalog.contexts().await;
        let file = path.display().to_string();
        for (context, environment, typed, then) in cases {
            let request = PlanRequest::SetEnvironment {
                context: context.to_owned(),
                environment: Some(environment),
            };
            let plan = core.command_plan(&window, request).await.unwrap();
            let friction = if typed {
                Friction::Typed {
                    text: context.to_owned(),
                }
            } else {
                Friction::AtOnce
            };
            assert_eq!(plan.friction, friction, "{context} as {environment:?}");
            let then = then.map(|then| format!("When {file} no longer sets its mode{then}."));
            assert_eq!(plan.consequences.get(1), then.as_ref(), "{context}");
            let held = access(&core, context).mode;
            let typed = match plan.friction {
                Friction::Typed { text } => Some(text),
                _ => None,
            };
            let execute = Execute {
                plan: plan.id,
                typed,
            };
            core.command_execute(&window, execute, |_| true)
                .await
                .unwrap();
            let named = access(&core, context);
            assert_eq!(named.environment, Some(environment), "{context}");
            assert_eq!(named.mode, held, "{context}");
        }
    }
}

#[tokio::test]
async fn clearing_a_choice_beneath_a_lock_asks_for_the_name_and_says_what_it_gives_once_the_lock_goes()
 {
    let dir = tempfile::tempdir().unwrap();
    let policy = dir.path().join("policy.json");
    std::fs::write(&policy, r#"{"contexts": {"kind-unmarked": "guarded"}}"#).unwrap();
    let (core, window) = running(dir.path(), UNREACHABLE);
    core.catalog.contexts().await;
    let file = policy.display().to_string();
    let cases = [
        (
            PlanRequest::SetMode {
                context: "kind-prod".to_owned(),
                mode: Some(Mode::Guarded),
            },
            PlanRequest::SetMode {
                context: "kind-prod".to_owned(),
                mode: None,
            },
            [
                "Every write, exec and shell is refused; reads, dry runs and port-forwards go on."
                    .to_owned(),
                "When its kubeconfig's type goes, its first write or exec asks what kind-prod is."
                    .to_owned(),
            ],
        ),
        (
            PlanRequest::SetEnvironment {
                context: "kind-unmarked".to_owned(),
                environment: Some(Environment::Staging),
            },
            PlanRequest::SetEnvironment {
                context: "kind-unmarked".to_owned(),
                environment: None,
            },
            [
                format!("It stays guarded by kind-unmarked in {file}."),
                format!(
                    "When {file} no longer sets its mode, its first write or exec asks what kind-unmarked is."
                ),
            ],
        ),
    ];
    for (chosen, cleared, said) in cases {
        protect(&core, &window, chosen).await.unwrap();
        let plan = core.command_plan(&window, cleared).await.unwrap();
        let typed = Friction::Typed {
            text: plan.context.clone().unwrap().name,
        };
        assert_eq!(plan.friction, typed);
        assert_eq!(plan.consequences, said);
    }
}

#[tokio::test]
async fn commands_refuse_a_context_no_source_lists() {
    let dir = tempfile::tempdir().unwrap();
    let (core, window) = running(dir.path(), UNREACHABLE);
    for request in [
        PlanRequest::SetMode {
            context: "kind-absent".to_owned(),
            mode: Some(Mode::ReadOnly),
        },
        PlanRequest::Unlock {
            context: "kind-absent".to_owned(),
        },
    ] {
        let absent = core.command_plan(&window, request).await.unwrap_err();
        assert_eq!(absent.kind, ErrorKind::NotFound);
    }
}

#[tokio::test]
async fn clients_already_built_stop_writing_once_no_source_lists_their_context() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = running(dir.path(), UNREACHABLE);
    core.catalog.contexts().await;
    mark_local(&core);
    let clients = writing(&core, "kind-local").await;
    let open = clients.api.request_text(configmap()).await.unwrap_err();
    assert_eq!(
        twigo_kube::errors::request(&open).kind,
        ErrorKind::Unavailable
    );

    std::fs::write(
        dir.path().join("config"),
        "
clusters: [{ name: c, cluster: { server: 'http://127.0.0.1:1' } }]
users: [{ name: u, user: {} }]
contexts: [{ name: kind-other, context: { cluster: c, user: u } }]
",
    )
    .unwrap();
    names(&core, &["kind-other"]).await;

    let error = clients.api.request_text(configmap()).await.unwrap_err();
    let error = twigo_kube::errors::request(&error);
    assert_eq!(error.kind, ErrorKind::Permissions);
    assert_eq!(error.blocked.unwrap().source, ModeSource::Unlisted);
}

#[tokio::test]
async fn a_wake_retires_the_connections_and_a_network_change_that_moved_no_route_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = running(dir.path(), UNREACHABLE);
    core.catalog.contexts().await;
    let clients = core.clients("kind-local").await.unwrap();
    let (retired, network) = (
        clients.connections().retired(),
        clients.connections().network(),
    );

    core.network_event(Event::NetworkChanged);
    assert!(!retired.has_changed().unwrap());
    assert!(!network.has_changed().unwrap());

    core.network_event(Event::Woke);
    assert!(retired.has_changed().unwrap());
    assert!(network.has_changed().unwrap());
}

static NETWORK_STARTS: AtomicUsize = AtomicUsize::new(0);

fn counted_network() -> twigo_netmon::Watch {
    NETWORK_STARTS.fetch_add(1, Ordering::SeqCst);
    twigo_netmon::Watch::start()
}

#[tokio::test]
async fn a_panic_of_the_network_events_ends_the_network_duty_and_it_starts_again() {
    twigo_panic::inject::arm("network events", 1);
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = TestCore::new(dir.path()).core();
    let (_status, followed) = watch::channel(Status::Resolving);
    let fatal = Arc::new(Mutex::new(Vec::new()));
    let supervisor = core.supervisor(followed, None, Some(counted_network), {
        let fatal = Arc::clone(&fatal);
        move |why| fatal.lock().unwrap().push(why.to_string())
    });
    let duties = tokio::spawn(core.supervise(supervisor));

    let restarted = tokio::time::timeout(Duration::from_secs(5), async {
        while NETWORK_STARTS.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    restarted
        .await
        .expect("the duty starts its watch again within five seconds");
    assert_eq!(twigo_panic::inject::armed("network events"), 0);
    assert!(
        fatal.lock().unwrap().is_empty(),
        "one panic is no fatal one"
    );
    duties.abort();
}

#[tokio::test]
async fn an_unlock_holds_only_for_the_cluster_it_was_given_on() {
    let dir = tempfile::tempdir().unwrap();
    let (core, window) = running(dir.path(), UNREACHABLE);
    core.catalog.contexts().await;
    protect(
        &core,
        &window,
        PlanRequest::Unlock {
            context: "kind-locked".to_owned(),
        },
    )
    .await
    .unwrap();
    assert_eq!(access(&core, "kind-locked").mode, Mode::Guarded);

    let mut contexts = core.catalog.subscribe();
    contexts.borrow_and_update();
    std::fs::write(
        dir.path().join("config"),
        UNREACHABLE.replace("127.0.0.1:1", "127.0.0.1:2"),
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), contexts.changed())
        .await
        .expect("the catalog reads the new server")
        .unwrap();
    let moved = access(&core, "kind-locked");
    assert_eq!(moved.mode, Mode::ReadOnly);
    assert_eq!(moved.unlocked_until, None);
}

#[tokio::test]
async fn clients_built_for_one_cluster_write_nothing_once_their_name_means_another() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _) = running(dir.path(), UNREACHABLE);
    core.catalog.contexts().await;
    mark_local(&core);
    let clients = writing(&core, "kind-local").await;
    let open = clients.api.request_text(configmap()).await.unwrap_err();
    assert_eq!(
        twigo_kube::errors::request(&open).kind,
        ErrorKind::Unavailable
    );

    let mut contexts = core.catalog.subscribe();
    contexts.borrow_and_update();
    std::fs::write(
        dir.path().join("config"),
        UNREACHABLE.replace("127.0.0.1:1", "127.0.0.1:2"),
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), contexts.changed())
        .await
        .expect("the catalog reads the new server")
        .unwrap();

    let held = clients.api.request_text(configmap()).await.unwrap_err();
    let held = twigo_kube::errors::request(&held);
    assert_eq!(held.kind, ErrorKind::Permissions);
    assert_eq!(held.blocked.unwrap().source, ModeSource::Moved);

    let rebuilt = create_a_configmap(&core, "kind-local").await;
    assert_eq!(
        rebuilt.kind,
        ErrorKind::Unavailable,
        "the new one's own mode"
    );
}

fn after(fake: &twigo_cache::fake::Fake, delay: Duration, dir: &std::path::Path) -> Over {
    let clients = fake.clients(twigo_kube::client::Budgets::default());
    let connect: Connect = {
        let clients = Arc::clone(&clients);
        Arc::new(move |_context| {
            let clients = Arc::clone(&clients);
            Box::pin(async move {
                tokio::time::sleep(delay).await;
                Ok(clients)
            })
        })
    };
    Over::with(Hub::new(connect), clients, dir)
}

fn first_rows(served: &Over, namespaces: &[&str], rows: u32) -> FirstRows {
    let mut query = pods(&served.space);
    query.namespaces = namespaces.iter().map(|name| (*name).to_owned()).collect();
    FirstRows { query, rows }
}

fn pod_names(answer: &ListedRows) -> Vec<String> {
    let at = answer
        .columns
        .iter()
        .position(|column| column.name == "Name")
        .expect("a Name column");
    answer
        .rows
        .iter()
        .map(|row| match &row.cells[at] {
            twigo_ipc::Cell::Text(name) => name.clone(),
            other => panic!("a name that is {other:?}"),
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_one_shot_read_of_a_warm_upstream_answers_at_once_with_the_first_rows_in_order() {
    let fake = twigo_cache::fake::Fake::default();
    for name in ["p2", "p5", "p1", "p4", "p3"] {
        fake.add("pods", Some("a"), name);
    }
    let dir = tempfile::tempdir().unwrap();
    let served = Over::new(&fake, dir.path());
    let mut warm = served
        .core
        .hub
        .rows(rows_of(
            "kind-test".to_owned(),
            first_rows(&served, &["a"], 0).query,
        ))
        .await
        .unwrap();
    warm.whole().await.unwrap();

    let mut read = first_rows(&served, &["a"], 3);
    read.query.sort = Some(Sort {
        column: "Name".to_owned(),
        descending: true,
    });
    read.query.count_by = Some("Name".to_owned());
    let started = tokio::time::Instant::now();
    let answer = served.core.list_query(read.clone()).await.unwrap();
    assert_eq!(started.elapsed(), Duration::ZERO, "nothing was waited for");
    assert_eq!(pod_names(&answer), ["p5", "p4", "p3"]);
    assert_eq!(answer.total, 5, "the rows past the first three count");
    assert_eq!(answer.status, ViewState::Ready);
    assert!(answer.parts.unready.is_empty());
    assert_eq!(answer.counts.as_ref().map(Vec::len), Some(5));

    read.rows = 100;
    let all = served.core.list_query(read.clone()).await.unwrap();
    assert_eq!(pod_names(&all), ["p5", "p4", "p3", "p2", "p1"]);
    read.query.count_by = None;
    read.rows = 0;
    let none = served.core.list_query(read).await.unwrap();
    assert_eq!((none.rows.len(), none.total, none.counts), (0, 5, None));
}

#[tokio::test(start_paused = true)]
async fn a_one_shot_read_of_a_cold_upstream_lists_it_and_leaves_it_to_linger() {
    let fake = twigo_cache::fake::Fake::default();
    fake.add("pods", Some("b"), "p1");
    let dir = tempfile::tempdir().unwrap();
    let served = Over::new(&fake, dir.path());
    assert_eq!(fake.watching(), 0);

    let answer = served
        .core
        .list_query(first_rows(&served, &["b"], 10))
        .await
        .unwrap();
    assert_eq!(pod_names(&answer), ["p1"]);
    assert_eq!(answer.status, ViewState::Ready);
    assert_eq!(fake.watching(), 1, "the answer left its upstream open");

    tokio::time::sleep(twigo_cache::hub::LINGER - Duration::from_secs(1)).await;
    assert_eq!(fake.watching(), 1);
    let again = served
        .core
        .list_query(first_rows(&served, &["b"], 10))
        .await
        .unwrap();
    assert_eq!(pod_names(&again), ["p1"]);
    assert_eq!(
        fake.count("watch=true"),
        1,
        "the lingering upstream served it"
    );

    tokio::time::sleep(twigo_cache::hub::LINGER + Duration::from_secs(1)).await;
    assert_eq!(fake.watching(), 0, "no subscription outlived the answer");
}

#[tokio::test(start_paused = true)]
async fn a_one_shot_read_answers_a_refused_part_by_its_state_and_the_others_by_their_rows() {
    let fake = twigo_cache::fake::Fake::default();
    fake.add("pods", Some("a"), "p1");
    fake.add("pods", Some("b"), "p2");
    fake.state()
        .forbidden
        .insert("/api/v1/namespaces/b/pods".to_owned());
    let dir = tempfile::tempdir().unwrap();
    let served = Over::new(&fake, dir.path());

    let started = tokio::time::Instant::now();
    let mixed = served
        .core
        .list_query(first_rows(&served, &["a", "b"], 10))
        .await
        .unwrap();
    assert!(
        started.elapsed() < twigo_cache::once::SETTLE,
        "a refusal settles it"
    );
    assert_eq!(pod_names(&mixed), ["p1"]);
    assert_eq!(mixed.status, ViewState::Ready);
    let [refused] = &mixed.parts.unready[..] else {
        panic!("one part is not ready: {:?}", mixed.parts);
    };
    assert_eq!(
        (&refused.part, refused.shown),
        (
            &twigo_ipc::Part::Namespace {
                name: "b".to_owned()
            },
            false
        )
    );
    assert!(matches!(refused.state, ViewState::Forbidden { .. }));

    let started = tokio::time::Instant::now();
    let alone = served
        .core
        .list_query(first_rows(&served, &["b"], 10))
        .await
        .unwrap();
    assert!(started.elapsed() < twigo_cache::once::SETTLE);
    assert!(
        matches!(alone.status, ViewState::Forbidden { .. }),
        "{:?}",
        alone.status
    );
    assert_eq!((alone.rows.len(), alone.total), (0, 0));
}

#[tokio::test(start_paused = true)]
async fn a_one_shot_read_waits_three_seconds_for_a_part_and_answers_with_what_it_holds() {
    let fake = twigo_cache::fake::Fake::default();
    fake.add("pods", Some("a"), "p1");
    fake.add("pods", Some("b"), "p2");
    fake.state()
        .hold_paths
        .insert("/api/v1/namespaces/a/pods".to_owned());
    let dir = tempfile::tempdir().unwrap();
    let served = Over::new(&fake, dir.path());

    let started = tokio::time::Instant::now();
    let answer = served
        .core
        .list_query(first_rows(&served, &["a", "b"], 10))
        .await
        .unwrap();
    assert_eq!(started.elapsed(), twigo_cache::once::SETTLE);
    assert_eq!(
        pod_names(&answer),
        ["p2"],
        "the rows of the part that listed"
    );
    let [waiting] = &answer.parts.unready[..] else {
        panic!("one part is not ready: {:?}", answer.parts);
    };
    assert_eq!(
        (&waiting.part, waiting.shown),
        (
            &twigo_ipc::Part::Namespace {
                name: "a".to_owned()
            },
            false
        )
    );

    let started = tokio::time::Instant::now();
    let nothing = served
        .core
        .list_query(first_rows(&served, &["a"], 10))
        .await
        .unwrap();
    assert_eq!(started.elapsed(), twigo_cache::once::SETTLE);
    assert_eq!((nothing.rows.len(), nothing.columns.len()), (0, 0));
    assert_eq!(nothing.status, ViewState::Connecting { cause: None });
}

#[tokio::test(start_paused = true)]
async fn a_one_shot_read_whose_parts_list_one_after_another_answers_with_every_part_s_rows() {
    let fake = twigo_cache::fake::Fake::default();
    fake.add("pods", Some("a"), "p1");
    fake.add("pods", Some("b"), "p2");
    fake.state()
        .hold_paths
        .insert("/api/v1/namespaces/a/pods".to_owned());
    let dir = tempfile::tempdir().unwrap();
    let served = Over::new(&fake, dir.path());

    let started = tokio::time::Instant::now();
    let read = served.core.list_query(first_rows(&served, &["a", "b"], 10));
    let release = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        fake.release_initial();
    };
    let (answer, ()) = tokio::join!(read, release);
    let answer = answer.unwrap();
    assert_eq!(started.elapsed(), Duration::from_secs(1));
    assert_eq!(pod_names(&answer), ["p1", "p2"]);
    assert_eq!(answer.status, ViewState::Ready);
    assert!(answer.parts.unready.is_empty(), "{:?}", answer.parts);
}

#[tokio::test(start_paused = true)]
async fn a_one_shot_read_whose_clients_are_slow_to_come_answers_connecting_at_the_bound() {
    let five = ["a", "b", "c", "d", "e"];
    for named in [&five[..], &[]] {
        let fake = twigo_cache::fake::Fake::default();
        fake.add("pods", Some("a"), "p1");
        let dir = tempfile::tempdir().unwrap();
        let served = after(&fake, Duration::from_secs(20), dir.path());

        let started = tokio::time::Instant::now();
        let answer = served
            .core
            .list_query(first_rows(&served, named, 10))
            .await
            .unwrap();
        assert_eq!(started.elapsed(), twigo_cache::once::SETTLE, "{named:?}");
        assert_eq!(answer.status, ViewState::Connecting { cause: None });
        assert_eq!((answer.total, answer.rows.len()), (0, 0));
        assert_eq!(
            answer.parts,
            twigo_ipc::Parts {
                count: 1,
                unready: Vec::new(),
                omitted: 0
            },
            "{named:?}"
        );
    }
}

fn over_with_a_share_of_six(fake: &twigo_cache::fake::Fake, dir: &std::path::Path) -> Over {
    let (hub, clients) = fake.hub(twigo_kube::client::Budgets {
        watches: 24,
        ..Default::default()
    });
    Over::with(hub, clients, dir)
}

#[tokio::test(start_paused = true)]
async fn a_list_wider_than_its_share_sends_its_first_batch_before_its_review_answers() {
    let fake = twigo_cache::fake::Fake::default();
    fake.add("pods", Some("a"), "p1");
    fake.state().reviews_take = Duration::from_secs(60);
    let dir = tempfile::tempdir().unwrap();
    let served = over_with_a_share_of_six(&fake, dir.path());
    let mut query = pods(&served.space);
    query.namespaces = ["a", "b", "c", "d", "e", "f", "g"]
        .map(str::to_owned)
        .to_vec();

    let started = tokio::time::Instant::now();
    let (sender, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let id = served
        .core
        .list_subscribe(&served.window, query, move |batch| {
            sender.send(batch).is_ok()
        })
        .await
        .unwrap();
    served
        .window
        .list_set_window(SetWindow {
            id,
            start: 0,
            end: 40,
            metrics: false,
            seen: true,
        })
        .unwrap();
    let first = batches.recv().await.unwrap();
    assert_eq!(started.elapsed(), Duration::ZERO);
    assert_eq!(first.status, ViewState::Connecting { cause: None });
    assert_eq!(
        first.parts,
        Some(twigo_ipc::Parts {
            count: 1,
            unready: Vec::new(),
            omitted: 0
        })
    );

    served.window.list_ack(Ack { id, seq: first.seq }).unwrap();
    let ready = loop {
        let batch = batches.recv().await.unwrap();
        served.window.list_ack(Ack { id, seq: batch.seq }).unwrap();
        if batch.status == ViewState::Ready {
            break batch;
        }
    };
    assert_eq!(ready.total, 1);
    assert!(started.elapsed() >= Duration::from_secs(60));
}

#[tokio::test(start_paused = true)]
async fn a_one_shot_read_wider_than_its_share_waits_for_its_review_inside_the_bound() {
    let fake = twigo_cache::fake::Fake::default();
    fake.add("pods", Some("a"), "p1");
    fake.add("pods", Some("z"), "p2");
    fake.state().reviews_take = Duration::from_secs(1);
    let dir = tempfile::tempdir().unwrap();
    let served = over_with_a_share_of_six(&fake, dir.path());

    let started = tokio::time::Instant::now();
    let answer = served
        .core
        .list_query(first_rows(
            &served,
            &["a", "b", "c", "d", "e", "f", "g"],
            10,
        ))
        .await
        .unwrap();
    let waited = started.elapsed();
    assert!(
        (Duration::from_secs(1)..twigo_cache::once::SETTLE).contains(&waited),
        "{waited:?}"
    );
    assert_eq!(pod_names(&answer), ["p1"]);
    assert_eq!(answer.status, ViewState::Ready);
}

#[tokio::test(start_paused = true)]
async fn a_one_shot_read_with_no_metric_columns_sorts_by_a_metric_by_name() {
    let fake = twigo_cache::fake::Fake::default();
    fake.serve_metrics("v1beta1");
    for name in ["p2", "p3", "p1"] {
        fake.add("pods", Some("a"), name);
    }
    fake.pod_usage("a", "p3", &[("main", "900m", "1Gi")]);
    let dir = tempfile::tempdir().unwrap();
    let served = Over::new(&fake, dir.path());

    let mut read = first_rows(&served, &["a"], 10);
    read.query.sort = Some(Sort {
        column: "CPU".to_owned(),
        descending: true,
    });
    let answer = served.core.list_query(read).await.unwrap();
    assert!(
        answer
            .columns
            .iter()
            .all(|column| column.name != "CPU" && column.name != "Memory")
    );
    assert_eq!(pod_names(&answer), ["p1", "p2", "p3"]);
}

#[tokio::test(start_paused = true)]
async fn a_one_shot_read_refuses_an_unknown_space_and_a_bad_query_before_asking_the_cluster() {
    let fake = twigo_cache::fake::Fake::default();
    let dir = tempfile::tempdir().unwrap();
    let served = Over::new(&fake, dir.path());
    let unknown = FirstRows {
        query: pods("nowhere"),
        rows: 1,
    };
    let refused = served.core.list_query(unknown).await;
    assert_eq!(refused.unwrap_err().kind, ErrorKind::NotFound);
    let mut bad = first_rows(&served, &["a"], 1);
    bad.query.text = Some("/(/".to_owned());
    let refused = served.core.list_query(bad).await;
    assert_eq!(refused.unwrap_err().kind, ErrorKind::InvalidInput);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(fake.count("pods"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_one_shot_attention_whose_clients_are_slow_to_come_answers_connecting_at_the_bound() {
    let fake = twigo_cache::fake::Fake::default();
    let dir = tempfile::tempdir().unwrap();
    let served = after(&fake, Duration::from_secs(20), dir.path());

    let started = tokio::time::Instant::now();
    let answer = served
        .core
        .attention_query(attention(&served.space))
        .await
        .unwrap();
    assert_eq!(started.elapsed(), twigo_cache::once::SETTLE);
    assert_eq!(answer.status, ViewState::Connecting { cause: None });
    assert_eq!((answer.total, answer.causes.len()), (0, 0));
}

#[tokio::test(start_paused = true)]
async fn a_one_shot_attention_refuses_an_unknown_space_before_asking_the_cluster() {
    let fake = twigo_cache::fake::Fake::default();
    let dir = tempfile::tempdir().unwrap();
    let served = Over::new(&fake, dir.path());
    let refused = served.core.attention_query(attention("nowhere")).await;
    assert_eq!(refused.unwrap_err().kind, ErrorKind::NotFound);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(fake.count("pods"), 0);
}

#[tokio::test(start_paused = true)]
async fn an_annotated_list_of_pods_says_the_last_line_of_one_that_fails() {
    let fake = twigo_cache::fake::Fake::default();
    fake.print_pods();
    fake.log("2026-12-04T10:00:00Z panic: PAYMENTS_DB_URL is not set\n");
    fake.put(
        "",
        "pods",
        Some("a"),
        serde_json::json!({
            "kind": "Pod",
            "apiVersion": "v1",
            "metadata": { "name": "p1", "namespace": "a", "uid": "p1" },
            "status": {
                "printed": "CrashLoopBackOff",
                "restarts": "3",
                "containerStatuses": [{
                    "name": "api",
                    "restartCount": 3,
                    "state": { "waiting": { "reason": "CrashLoopBackOff" } },
                    "lastState": { "terminated": { "exitCode": 2, "reason": "Error" } },
                }],
            },
        }),
    );
    let dir = tempfile::tempdir().unwrap();
    let (hub, clients) = fake.hub(twigo_kube::client::Budgets::default());
    let served = Over::with(hub, clients, dir.path());
    let query = ListQuery {
        annotated: true,
        ..pods(&served.space)
    };

    let (sender, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let id = served
        .core
        .list_subscribe(&served.window, query, move |batch| {
            sender.send(batch).is_ok()
        })
        .await
        .unwrap();
    served
        .window
        .list_set_window(SetWindow {
            id,
            start: 0,
            end: 40,
            metrics: false,
            seen: true,
        })
        .unwrap();
    let why = tokio::time::timeout(Duration::from_secs(600), async {
        loop {
            let batch = batches.recv().await.unwrap();
            served.window.list_ack(Ack { id, seq: batch.seq }).unwrap();
            let read = batch.upserts.into_iter().find_map(|row| row.why?.said);
            if let Some(said) = read {
                break said;
            }
        }
    });
    assert_eq!(why.await.unwrap(), "panic: PAYMENTS_DB_URL is not set");
}

#[tokio::test(start_paused = true)]
async fn a_pods_list_and_its_owners_list_read_a_waiting_pod_that_changed_once_more() {
    let fake = twigo_cache::fake::Fake::default();
    fake.print_pods();
    fake.print_replica_sets();
    fake.put(
        "apps",
        "replicasets",
        Some("a"),
        serde_json::json!({
            "kind": "ReplicaSet", "apiVersion": "apps/v1",
            "metadata": { "name": "api", "namespace": "a", "uid": "rs-api" },
            "spec": { "replicas": 1 },
            "status": { "readyReplicas": 0 },
        }),
    );
    let pod = |message: &str| {
        fake.put(
            "",
            "pods",
            Some("a"),
            serde_json::json!({
                "kind": "Pod", "apiVersion": "v1",
                "metadata": {
                    "name": "api-1", "namespace": "a", "uid": "api-1",
                    "ownerReferences": [{
                        "apiVersion": "apps/v1", "kind": "ReplicaSet",
                        "name": "api", "uid": "rs-api", "controller": true,
                    }],
                },
                "status": {
                    "printed": "Pending",
                    "conditions": [
                        { "type": "PodScheduled", "status": "False", "message": message },
                    ],
                },
            }),
        );
    };
    pod("0/3 nodes are available: 3 Insufficient cpu.");
    let dir = tempfile::tempdir().unwrap();
    let (hub, clients) = fake.hub(twigo_kube::client::Budgets::default());
    let served = Over::with(hub, clients, dir.path());
    let (sender, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let mut ids = std::collections::HashMap::new();
    let mut said = std::collections::HashMap::new();
    for (group, resource) in [("", "pods"), ("apps", "replicasets")] {
        let mut query = ListQuery {
            annotated: true,
            ..pods(&served.space)
        };
        query.gvr.group = group.to_owned();
        query.gvr.resource = resource.to_owned();
        let sender = sender.clone();
        let id = served
            .core
            .list_subscribe(&served.window, query, move |batch| {
                sender.send((resource, batch)).is_ok()
            })
            .await
            .unwrap();
        served
            .window
            .list_set_window(SetWindow {
                id,
                start: 0,
                end: 40,
                metrics: false,
                seen: true,
            })
            .unwrap();
        ids.insert(resource, id);
    }
    let mut shown_for = async |time: Duration| {
        let until = tokio::time::Instant::now() + time;
        while let Ok(Some((resource, batch))) = tokio::time::timeout_at(until, batches.recv()).await
        {
            let id = ids[resource];
            served.window.list_ack(Ack { id, seq: batch.seq }).unwrap();
            for why in batch.upserts.into_iter().filter_map(|row| row.why) {
                if let Some(line) = why.said {
                    said.insert(resource, line);
                }
            }
        }
        said.clone()
    };
    shown_for(Duration::from_secs(2)).await;
    let reads = || fake.count("metadata.name%3Dapi-1");
    let first = reads();
    pod("0/4 nodes are available: 4 Insufficient memory.");
    let said = shown_for(Duration::from_secs(10)).await;
    for resource in ["pods", "replicasets"] {
        assert_eq!(
            said[resource], "0/4 nodes are available: 4 Insufficient memory.",
            "{resource}"
        );
    }
    shown_for(Duration::from_secs(600)).await;
    assert_eq!((first, reads() - first), (1, 1));
}

#[tokio::test(start_paused = true)]
async fn an_annotated_list_of_deployments_says_why_no_pod_of_one_could_be_made() {
    let fake = twigo_cache::fake::Fake::default();
    fake.print_pods();
    fake.print_replica_sets();
    fake.print(
        "apps",
        "deployments",
        &[("Name", "string"), ("Ready", "string")],
        |object| vec![object["metadata"]["name"].clone(), serde_json::json!("0/1")],
    );
    let object = |kind: &str, name: &str, uid: &str, owners: serde_json::Value| {
        serde_json::json!({
            "kind": kind, "apiVersion": "apps/v1",
            "metadata": { "name": name, "namespace": "a", "uid": uid, "ownerReferences": owners },
            "spec": { "replicas": 1 },
        })
    };
    let deployment = object("Deployment", "api", "d-api", serde_json::json!([]));
    fake.put("apps", "deployments", Some("a"), deployment);
    let owners = serde_json::json!([{
        "apiVersion": "apps/v1", "kind": "Deployment",
        "name": "api", "uid": "d-api", "controller": true,
    }]);
    let replica_set = object("ReplicaSet", "api-7f9", "rs-api", owners);
    fake.put("apps", "replicasets", Some("a"), replica_set);
    let refused = "Error creating: pods \"api-7f9-\" is forbidden: exceeded quota: compute";
    fake.put(
        "events.k8s.io",
        "events",
        Some("a"),
        serde_json::json!({
            "kind": "Event", "apiVersion": "events.k8s.io/v1",
            "metadata": { "name": "api-7f9.1", "namespace": "a" },
            "regarding": { "uid": "rs-api" },
            "type": "Warning",
            "reason": "FailedCreate",
            "note": refused,
        }),
    );
    let dir = tempfile::tempdir().unwrap();
    let (hub, clients) = fake.hub(twigo_kube::client::Budgets::default());
    let served = Over::with(hub, clients, dir.path());
    let mut query = ListQuery {
        annotated: true,
        ..pods(&served.space)
    };
    query.gvr.group = "apps".to_owned();
    query.gvr.resource = "deployments".to_owned();

    let (sender, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let id = served
        .core
        .list_subscribe(&served.window, query, move |batch| {
            sender.send(batch).is_ok()
        })
        .await
        .unwrap();
    served
        .window
        .list_set_window(SetWindow {
            id,
            start: 0,
            end: 40,
            metrics: false,
            seen: true,
        })
        .unwrap();
    let why = tokio::time::timeout(Duration::from_secs(600), async {
        loop {
            let batch = batches.recv().await.unwrap();
            served.window.list_ack(Ack { id, seq: batch.seq }).unwrap();
            let read = batch.upserts.into_iter().find_map(|row| row.why?.said);
            if let Some(said) = read {
                break said;
            }
        }
    });
    assert_eq!(why.await.unwrap(), refused);
}

#[tokio::test(start_paused = true)]
async fn a_list_that_nobody_sees_reads_nothing_of_why_its_pods_wait_until_it_is_seen() {
    let fake = twigo_cache::fake::Fake::default();
    fake.print_pods();
    for n in 0..10 {
        let name = format!("p{n}");
        fake.put(
            "",
            "pods",
            Some("a"),
            serde_json::json!({
                "kind": "Pod",
                "apiVersion": "v1",
                "metadata": { "name": name, "namespace": "a", "uid": name },
                "status": { "printed": "ContainerCreating" },
            }),
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let (hub, clients) = fake.hub(twigo_kube::client::Budgets::default());
    let served = Over::with(hub, clients, dir.path());
    let query = ListQuery {
        annotated: true,
        ..pods(&served.space)
    };
    let (sender, mut batches) = tokio::sync::mpsc::unbounded_channel();
    let id = served
        .core
        .list_subscribe(&served.window, query, move |batch| {
            sender.send(batch).is_ok()
        })
        .await
        .unwrap();
    let see = |seen| {
        served
            .window
            .list_set_window(SetWindow {
                id,
                start: 0,
                end: 40,
                metrics: false,
                seen,
            })
            .unwrap();
    };
    let mut pass = async |time: Duration| {
        let until = tokio::time::Instant::now() + time;
        while let Ok(Some(batch)) = tokio::time::timeout_at(until, batches.recv()).await {
            served.window.list_ack(Ack { id, seq: batch.seq }).unwrap();
        }
    };
    let reads = || fake.count("metadata.name%3Dp") + fake.count("/events");
    see(true);
    pass(Duration::from_secs(5)).await;
    see(false);
    pass(Duration::from_secs(5)).await;
    let hidden = reads();
    for _ in 0..120 {
        pass(Duration::from_secs(30)).await;
        fake.bookmark();
    }
    assert_eq!(reads(), hidden, "nobody looked for an hour");
    see(true);
    pass(Duration::from_secs(5)).await;
    assert!(reads() > hidden);
}
