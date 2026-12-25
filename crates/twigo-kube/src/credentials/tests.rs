//! Fake plugins: `/bin/sh` scripts that count their runs in a file and
//! print an `ExecCredential`.

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use jiff::{SignedDuration, Timestamp};
use kube::config::Kubeconfig;
use secrecy::ExposeSecret;
use tempfile::TempDir;
use tokio::sync::watch;
use twigo_env::ShellEnv;

use super::*;
use crate::kuberc::{Location, Policy};

const V1: &str = "client.authentication.k8s.io/v1";

struct Plugins {
    dir: TempDir,
}

impl Plugins {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().expect("a directory"),
        }
    }

    /// A script that notes each run, then runs `body`.
    fn script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        let runs = self.runs_file();
        std::fs::write(
            &path,
            format!("#!/bin/sh\necho run >> '{}'\n{body}\n", runs.display()),
        )
        .expect("a script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        path
    }

    fn runs_file(&self) -> PathBuf {
        self.dir.path().join("runs")
    }

    fn runs(&self) -> usize {
        std::fs::read_to_string(self.runs_file())
            .map(|runs| runs.lines().count())
            .unwrap_or(0)
    }

    /// Waits until the scripts have started `runs` times in all.
    async fn until_runs(&self, runs: usize) {
        let started = async {
            while self.runs() < runs {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), started)
            .await
            .expect("the plugin starts within five seconds");
    }

    fn token(&self, name: &str, token: &str, expires: Option<Timestamp>) -> PathBuf {
        let expiry = expires
            .map(|at| format!(r#","expirationTimestamp":"{at}""#))
            .unwrap_or_default();
        self.script(
            name,
            &format!(
                r#"printf '%s' '{{"apiVersion":"{V1}","kind":"ExecCredential","status":{{"token":"{token}"{expiry}}}}}'"#
            ),
        )
    }
}

/// The exec plugin of a kubeconfig whose only user runs `command`.
fn exec_of(user: &str) -> Result<Option<Exec>, ExecError> {
    let config = Kubeconfig::from_yaml(&format!(
        "
clusters:
- name: c
  cluster:
    server: https://c.example:6443
    certificate-authority-data: Q0EK
    extensions:
    - name: client.authentication.k8s.io/exec
      extension: {{ audience: twigo }}
users:
- name: u
  user:
{user}
"
    ))
    .expect("a kubeconfig");
    Exec::of(
        "u",
        config.auth_infos[0].auth_info.as_ref().unwrap(),
        config.clusters[0].cluster.as_ref().unwrap(),
    )
}

fn exec(command: &Path, extra: &str) -> Exec {
    exec_of(&format!(
        "    exec:\n      apiVersion: {V1}\n      interactiveMode: Never\n      command: '{}'\n{extra}",
        command.display()
    ))
    .expect("a valid exec entry")
    .expect("an exec entry")
}

fn plugin(command: &Path, extra: &str) -> Plugin {
    exec(command, extra)
        .resolve(&ShellEnv::from_process())
        .expect("a path resolves to itself")
}

fn shell(vars: &[(&str, &str)]) -> ShellEnv {
    vars.iter()
        .map(|(name, value)| (OsString::from(name), OsString::from(value)))
        .collect()
}

fn env(vars: &[(&str, &str)]) -> watch::Receiver<Option<Arc<ShellEnv>>> {
    let mut env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    env.extend(vars.iter().map(|(name, value)| (name.into(), value.into())));
    watch::channel(Some(Arc::new(env.into_iter().collect()))).1
}

fn policy(policy: Policy) -> watch::Receiver<Option<Arc<Policy>>> {
    watch::channel(Some(Arc::new(policy))).1
}

fn allow_all() -> watch::Receiver<Option<Arc<Policy>>> {
    policy(Policy::AllowAll)
}

fn focused(focused: bool) -> watch::Receiver<bool> {
    watch::channel(focused).1
}

fn registry() -> Registry {
    Registry::new(env(&[]), allow_all(), focused(true), Timeouts::default())
}

fn token(credential: &Credential) -> &str {
    credential.token.as_ref().unwrap().expose_secret()
}

#[test]
fn entries_are_checked_as_client_go_checks_them() {
    let entry = |body: &str| exec_of(&format!("    exec:\n{body}"));
    assert_eq!(
        entry(&format!("      apiVersion: {V1}\n      command: aws")),
        Err(ExecError::MissingMode("u".to_owned())),
        "v1 has no default mode"
    );
    let beta = entry("      apiVersion: client.authentication.k8s.io/v1beta1\n      command: aws")
        .unwrap()
        .unwrap();
    assert_eq!(beta.mode(), Mode::IfAvailable);
    assert_eq!(
        entry("      apiVersion: client.authentication.k8s.io/v1alpha1\n      command: aws"),
        Err(ExecError::InvalidApiVersion(
            "client.authentication.k8s.io/v1alpha1".to_owned()
        ))
    );
    assert_eq!(
        entry(&format!(
            "      apiVersion: {V1}\n      interactiveMode: Never"
        )),
        Err(ExecError::MissingCommand("u".to_owned()))
    );
    assert_eq!(
        entry(&format!(
            "      apiVersion: {V1}\n      interactiveMode: Never\n      command: aws\n      env: [{{ value: x }}]"
        )),
        Err(ExecError::UnnamedEnv("u".to_owned()))
    );
}

#[test]
fn a_token_or_a_certificate_in_the_entry_wins_over_its_plugin() {
    let plugin = format!("    exec: {{ apiVersion: {V1}, interactiveMode: Never, command: aws }}");
    assert!(exec_of(&plugin).unwrap().is_some());
    assert_eq!(exec_of(&format!("{plugin}\n    token: t")), Ok(None));
    assert!(
        exec_of(&format!("{plugin}\n    token: ''"))
            .unwrap()
            .is_some(),
        "an empty token is no token"
    );
    assert_eq!(exec_of(&format!("{plugin}\n    username: admin")), Ok(None));
    assert_eq!(
        exec_of(&format!(
            "{plugin}\n    client-certificate-data: Yw==\n    client-key-data: aw=="
        )),
        Ok(None)
    );
    assert!(
        exec_of(&format!("{plugin}\n    client-certificate-data: Yw=="))
            .unwrap()
            .is_some(),
        "a certificate without its key is no client certificate"
    );
}

#[test]
fn the_exec_info_carries_the_cluster_only_when_asked() {
    let info = |extra: &str| -> serde_json::Value {
        let exec = exec(Path::new("/bin/true"), extra);
        serde_json::from_str(&exec.info()).unwrap()
    };
    assert_eq!(
        info(""),
        serde_json::json!({"kind": "ExecCredential", "apiVersion": V1, "spec": {"interactive": false}})
    );
    assert_eq!(
        info("      provideClusterInfo: true\n")["spec"]["cluster"],
        serde_json::json!({
            "server": "https://c.example:6443",
            "certificate-authority-data": "Q0EK",
            "config": {"audience": "twigo"},
        })
    );
}

#[test]
fn trust_follows_the_command_its_arguments_and_its_environment() {
    let digest = |extra: &str| plugin(Path::new("/usr/local/bin/aws"), extra).trust_digest();
    let plain = digest("");
    assert_eq!(plain, digest("      installHint: brew install awscli\n"));
    assert_ne!(plain, digest("      args: [eks, get-token]\n"));
    assert_ne!(
        plain,
        digest("      env: [{ name: AWS_PROFILE, value: prod }]\n")
    );
    assert_ne!(plain, plugin(Path::new("/opt/aws"), "").trust_digest());

    let plugins = Plugins::new();
    let (first, second) = (plugins.dir.path().join("a"), plugins.dir.path().join("b"));
    for dir in [&first, &second] {
        std::fs::create_dir(dir).unwrap();
        plugins.token(
            &format!("{}/aws", dir.file_name().unwrap().to_str().unwrap()),
            "t",
            None,
        );
    }
    let found_in = |dir: &Path| {
        exec(Path::new("aws"), "")
            .resolve(&shell(&[("PATH", dir.to_str().unwrap())]))
            .unwrap()
            .trust_digest()
    };
    assert_ne!(found_in(&first), found_in(&second));
}

#[test]
fn output_is_read_by_client_go_s_rules() {
    let parse = |text: &str| output::parse(text.as_bytes(), ApiVersion::V1);
    let json = parse(&format!(
        r#"{{"apiVersion":"{V1}","kind":"ExecCredential","status":{{"token":"t","expirationTimestamp":"2030-01-02T03:04:05.678Z"}}}}"#
    ))
    .unwrap();
    assert_eq!(token(&json), "t");
    assert_eq!(
        json.expires(),
        Some("2030-01-02T03:04:05.678Z".parse().unwrap())
    );
    let yaml = parse(&format!(
        "apiVersion: {V1}\nstatus:\n  token: first\n  extra: ignored\n  token: y\n"
    ))
    .unwrap();
    assert_eq!(token(&yaml), "y", "the last of a repeated key");
    assert!(
        parse(r#"{"status":{"token":"t"}}"#).is_ok(),
        "no apiVersion"
    );

    assert_eq!(
        parse(r#"{"apiVersion":"client.authentication.k8s.io/v1beta1","status":{"token":"t"}}"#)
            .unwrap_err(),
        OutputError::ApiVersion {
            configured: V1,
            returned: "client.authentication.k8s.io/v1beta1".to_owned(),
        }
    );
    assert_eq!(
        parse(r#"{"kind":"ExecCredential"}"#).unwrap_err(),
        OutputError::NoStatus
    );
    assert_eq!(
        parse(r#"{"status":{"token":""}}"#).unwrap_err(),
        OutputError::Empty
    );
    assert_eq!(
        parse(r#"{"status":{"clientKeyData":"k"}}"#).unwrap_err(),
        OutputError::HalfPair
    );
    assert!(matches!(
        parse(r#"{"status":{"token":"t","expirationTimestamp":"tomorrow"}}"#),
        Err(OutputError::Expiry(_))
    ));
    let Err(OutputError::Decode(message)) =
        parse("status:\n  token: s3cr3t-token\n  expirationTimestamp: [1, 2]\n")
    else {
        panic!("broken output does not decode");
    };
    assert!(!message.contains("s3cr3t"), "{message}");
}

#[test]
fn a_certificate_and_its_key_come_as_pem() {
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec!["twigo".to_owned()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    let text = serde_json::json!({
        "status": {"clientCertificateData": cert.pem(), "clientKeyData": key.serialize_pem(), "token": "both"},
    })
    .to_string();
    let credential = output::parse(text.as_bytes(), ApiVersion::V1).unwrap();
    let identity = credential.identity.as_ref().unwrap();
    assert_eq!(identity.chain, [cert.der().clone()]);
    assert_eq!(
        token(&credential),
        "both",
        "a token and a certificate together"
    );
}

#[tokio::test]
async fn the_plugin_gets_the_shell_environment_its_entry_s_and_no_input() {
    let plugins = Plugins::new();
    let script = plugins.script(
        "plugin",
        r#"read line && exit 9
case "$KUBERNETES_EXEC_INFO" in *'"interactive":false'*) ;; *) exit 8 ;; esac
printf '{"status":{"token":"%s-%s"}}' "$FROM_SHELL" "$OVERRIDDEN""#,
    );
    let registry = Registry::new(
        env(&[("FROM_SHELL", "shell"), ("OVERRIDDEN", "shell")]),
        allow_all(),
        focused(true),
        Timeouts::default(),
    );
    let source = registry.source(plugin(
        &script,
        "      env: [{ name: OVERRIDDEN, value: entry }]\n",
    ));
    assert_eq!(token(&source.credential().await.unwrap()), "shell-entry");
}

#[tokio::test]
async fn a_bare_command_is_found_on_the_shell_s_path() {
    let plugins = Plugins::new();
    plugins.token("only-in-shell-path", "found", None);
    let path = format!(
        "{}:{}",
        plugins.dir.path().display(),
        std::env::var("PATH").unwrap()
    );
    let shell = shell(&[("PATH", &path)]);
    let registry = Registry::new(
        env(&[("PATH", &path)]),
        allow_all(),
        focused(true),
        Timeouts::default(),
    );
    let found = exec(Path::new("only-in-shell-path"), "")
        .resolve(&shell)
        .unwrap();
    assert_eq!(
        found.program(),
        plugins.dir.path().join("only-in-shell-path")
    );
    let source = registry.source(found);
    assert_eq!(token(&source.credential().await.unwrap()), "found");

    let missing = exec(Path::new("twigo-no-such-plugin"), "");
    assert_eq!(
        missing.resolve(&shell).unwrap_err(),
        RunError::NotFound("twigo-no-such-plugin".to_owned())
    );
    assert!(missing.on_path());
}

#[tokio::test]
async fn the_plugin_runs_the_program_the_shell_s_path_finds_as_its_command() {
    let plugins = Plugins::new();
    let on_shell = plugins.dir.path().join("shell");
    let on_entry = plugins.dir.path().join("entry");
    std::fs::create_dir(&on_shell).unwrap();
    std::fs::create_dir(&on_entry).unwrap();
    std::os::unix::fs::symlink("/bin/sh", on_shell.join("company-auth")).unwrap();
    plugins.token("entry/company-auth", "entry", None);
    let entry = exec(
        Path::new("company-auth"),
        &format!(
            "      args:\n      - -c\n      - printf '{{\"status\":{{\"token\":\"%s\"}}}}' \"$0\"\n      env: [{{ name: PATH, value: '{}' }}]\n",
            on_entry.display()
        ),
    );
    let path = on_shell.to_str().unwrap();
    let plugin = entry.resolve(&shell(&[("PATH", path)])).unwrap();
    assert_eq!(plugin.program(), on_shell.join("company-auth"));
    let registry = Registry::new(
        env(&[("PATH", path)]),
        allow_all(),
        focused(true),
        Timeouts::default(),
    );
    let source = registry.source(plugin);
    assert_eq!(token(&source.credential().await.unwrap()), "company-auth");
    assert_eq!(plugins.runs(), 0);

    assert_eq!(
        entry.resolve(&shell(&[])).unwrap_err(),
        RunError::NotFound("company-auth".to_owned()),
        "the entry's PATH is not searched"
    );
}

#[test]
fn a_command_is_found_as_go_s_look_path_finds_it() {
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("tool");
    std::fs::write(&tool, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.path().join("plain"), "").unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    let path = |dirs: &[&str]| OsString::from(dirs.join(":"));
    let found = |file: &str, dirs: &[&str]| lookup::look_path(file, Some(&path(dirs)));
    let at = dir.path().to_str().unwrap();

    assert_eq!(found("tool", &["/nowhere", at]).unwrap(), tool);
    assert_eq!(
        found(tool.to_str().unwrap(), &[]).unwrap(),
        tool,
        "a path is not looked up"
    );
    for missing in ["plain", "sub", "", ".", ".."] {
        assert!(found(missing, &[at]).is_err(), "{missing:?}");
    }
    assert!(lookup::look_path("tool", None).is_err());

    let cwd = std::env::current_dir().unwrap();
    let relative = format!(
        "{}{}",
        "../".repeat(cwd.components().count() - 1),
        dir.path().strip_prefix("/").unwrap().display()
    );
    let refused = found("tool", &[&relative, at]).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "exec: \"tool\": cannot run executable found relative to current directory"
    );
}

#[test]
fn a_path_is_cleaned_as_go_cleans_it() {
    for (path, cleaned) in [
        ("", "."),
        (".", "."),
        ("..", ".."),
        ("abc/", "abc"),
        ("../../abc", "../../abc"),
        ("/", "/"),
        ("//abc//", "/abc"),
        ("abc/./def", "abc/def"),
        ("abc/def/../ghi/../jkl", "abc/jkl"),
        ("abc/def/../..", "."),
        ("/abc/def/../../..", "/"),
        ("abc/def/../../../ghi/jkl/../../../mno", "../../mno"),
        ("/../abc", "/abc"),
        ("abc/../../././../def", "../../def"),
    ] {
        assert_eq!(
            String::from_utf8(lookup::clean(path.as_bytes())).unwrap(),
            cleaned,
            "{path:?}"
        );
    }
}

#[tokio::test]
async fn concurrent_first_requests_share_one_run() {
    let plugins = Plugins::new();
    let script = plugins.script(
        "slow",
        r#"sleep 0.3; printf '{"status":{"token":"shared"}}'"#,
    );
    let source = registry().source(plugin(&script, ""));
    let credentials = join_all((0..10).map(|_| source.credential())).await;
    assert!(
        credentials
            .iter()
            .all(|c| token(c.as_ref().unwrap()) == "shared")
    );
    assert_eq!(plugins.runs(), 1);

    let failing = plugins.script("failing", "sleep 0.3; echo 'no such profile' >&2; exit 3");
    let source = registry().source(plugin(&failing, ""));
    let failures = join_all((0..10).map(|_| source.credential())).await;
    assert!(failures.iter().all(Result::is_err));
    assert_eq!(plugins.runs(), 2, "waiters share a failure too");
    assert_eq!(
        *source.status().borrow(),
        Status::Failed {
            error: RunError::Exit {
                command: failing.display().to_string(),
                status: "exit code 3".to_owned(),
            },
            output: "no such profile\n".to_owned(),
        }
    );
}

#[tokio::test]
async fn contexts_naming_the_same_plugin_share_its_credential() {
    let plugins = Plugins::new();
    let script = plugins.token("shared", "one", None);
    let registry = registry();
    let a = registry.source(plugin(&script, ""));
    let b = registry.source(plugin(&script, ""));
    a.credential().await.unwrap();
    b.credential().await.unwrap();
    assert_eq!(plugins.runs(), 1);
    let other = registry.source(plugin(&script, "      args: [other]\n"));
    other.credential().await.unwrap();
    assert_eq!(plugins.runs(), 2);
}

#[tokio::test]
async fn a_credential_is_kept_until_a_minute_before_it_expires_or_till_it_expires_if_it_came_later()
{
    let plugins = Plugins::new();
    let lasting = plugins.token(
        "lasting",
        "t",
        Some(Timestamp::now() + SignedDuration::from_hours(1)),
    );
    let source = registry().source(plugin(&lasting, ""));
    source.credential().await.unwrap();
    source.credential().await.unwrap();
    assert_eq!(plugins.runs(), 1);
    assert!(matches!(
        *source.status().borrow(),
        Status::Ready { expires: Some(_) }
    ));

    let ending = plugins.token(
        "ending",
        "t",
        Some(Timestamp::now() + SignedDuration::from_secs(50)),
    );
    let source = registry().source(plugin(&ending, ""));
    source.credential().await.unwrap();
    source.credential().await.unwrap();
    assert_eq!(plugins.runs(), 2);

    let nearly = plugins.token(
        "nearly",
        "t",
        Some(Timestamp::now() + SignedDuration::from_secs(62)),
    );
    let source = registry().source(plugin(&nearly, ""));
    source.credential().await.unwrap();
    source.credential().await.unwrap();
    assert_eq!(plugins.runs(), 3);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    source.credential().await.unwrap();
    assert_eq!(plugins.runs(), 4);
}

#[tokio::test]
async fn a_rejected_credential_is_dropped_unless_already_replaced() {
    let plugins = Plugins::new();
    let script = plugins.token("plugin", "t", None);
    let source = registry().source(plugin(&script, ""));
    let first = source.credential().await.unwrap();
    source.reject(&first);
    assert_eq!(*source.status().borrow(), Status::Idle);
    let second = source.credential().await.unwrap();
    assert_eq!(plugins.runs(), 2);
    source.reject(&first);
    assert!(Arc::ptr_eq(&second, &source.credential().await.unwrap()));
    assert_eq!(plugins.runs(), 2);
}

#[tokio::test]
async fn a_plugin_that_needs_a_terminal_never_runs() {
    let plugins = Plugins::new();
    let script = plugins.token("terminal", "t", None);
    let always = exec_of(&format!(
        "    exec: {{ apiVersion: {V1}, interactiveMode: Always, command: '{}' }}",
        script.display()
    ))
    .unwrap()
    .unwrap();
    let source = registry().source(always.resolve(&ShellEnv::from_process()).unwrap());
    assert_eq!(
        source.credential().await.unwrap_err(),
        CredentialError::Run(RunError::NeedsTerminal)
    );
    assert_eq!(plugins.runs(), 0);
}

#[tokio::test]
async fn endless_output_is_cut_off() {
    let plugins = Plugins::new();
    let script = plugins.script("chatty", "exec yes");
    let source = registry().source(plugin(&script, ""));
    assert_eq!(
        source.credential().await.unwrap_err(),
        CredentialError::Run(RunError::TooMuchOutput(script.display().to_string()))
    );
}

/// The script's background child notes its pid, so the test can see the
/// whole group go.
fn hanging(plugins: &Plugins) -> PathBuf {
    let pid = plugins.dir.path().join("child");
    plugins.script(
        "hanging",
        &format!("sleep 1000 & echo $! > '{}'; wait", pid.display()),
    )
}

/// Waits for the pid the script's child noted.
async fn child(plugins: &Plugins) -> nix::unistd::Pid {
    loop {
        if let Ok(pid) = std::fs::read_to_string(plugins.dir.path().join("child"))
            && let Ok(pid) = pid.trim().parse()
        {
            return nix::unistd::Pid::from_raw(pid);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Whether `pid` ends within a second: the kernel reaps an orphan's
/// zombie a moment after it dies.
async fn gone(pid: nix::unistd::Pid) -> bool {
    for _ in 0..100 {
        if nix::sys::signal::kill(pid, None) == Err(nix::errno::Errno::ESRCH) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

#[tokio::test]
async fn a_plugin_that_never_answers_is_killed_with_its_group_at_the_timeout() {
    let plugins = Plugins::new();
    let script = hanging(&plugins);
    let timeout = Duration::from_secs(1);
    let timeouts = Timeouts {
        unattended: Duration::from_secs(60),
        sign_in: timeout,
    };
    let source =
        Registry::new(env(&[]), allow_all(), focused(true), timeouts).source(plugin(&script, ""));
    let waiting = tokio::spawn({
        let source = Arc::clone(&source);
        async move { source.credential().await }
    });
    let pid = child(&plugins).await;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("the run ends")
            .unwrap()
            .unwrap_err(),
        CredentialError::Run(RunError::Timeout {
            command: script.display().to_string(),
            after: timeout,
        })
    );
    assert!(gone(pid).await);
}

#[tokio::test]
async fn a_cancel_ends_the_run() {
    let plugins = Plugins::new();
    let script = hanging(&plugins);
    let source = registry().source(plugin(&script, ""));
    let waiting = tokio::spawn({
        let source = Arc::clone(&source);
        async move { source.credential().await }
    });
    let pid = child(&plugins).await;
    source.cancel();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("the run ends")
            .unwrap()
            .unwrap_err(),
        CredentialError::Run(RunError::Cancelled(script.display().to_string()))
    );
    assert!(gone(pid).await);
}

#[test]
fn only_plugins_known_never_to_ask_run_unattended() {
    let asks = |command: &str, args: &[&str], env: &[(&str, &str)]| {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let env: Vec<(String, String)> = env
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        sign_in::needs(command, &args, &env)
    };
    assert!(!asks(
        "/usr/local/bin/aws",
        &[
            "--region",
            "eu-west-1",
            "eks",
            "get-token",
            "--cluster-name",
            "prod"
        ],
        &[]
    ));
    assert!(asks("aws", &["sso", "login"], &[]));
    assert!(!asks(
        "aws-iam-authenticator",
        &["token", "-i", "prod"],
        &[]
    ));
    assert!(!asks("gke-gcloud-auth-plugin", &[], &[]));
    assert!(!asks(
        "doctl",
        &[
            "kubernetes",
            "cluster",
            "kubeconfig",
            "exec-credential",
            "--version=v1beta1",
            "id"
        ],
        &[]
    ));
    assert!(asks(
        "doctl",
        &[
            "kubernetes",
            "cluster",
            "kubeconfig",
            "exec-credential",
            "--sso-issuer-url=https://sso",
            "id"
        ],
        &[]
    ));
    assert!(!asks(
        "oci",
        &["ce", "cluster", "generate-token", "--cluster-id", "x"],
        &[]
    ));
    assert!(!asks("pinniped", &["login", "static", "--token=t"], &[]));
    assert!(asks(
        "pinniped",
        &["login", "oidc", "--issuer=https://id"],
        &[]
    ));
    assert!(asks(
        "tsh",
        &["kube", "credentials", "--kube-cluster=prod"],
        &[]
    ));

    let azure = ["get-token", "--server-id", "6dae42f8"];
    assert!(asks("kubelogin", &azure, &[]), "devicecode by default");
    assert!(asks(
        "kubelogin",
        &[&azure[..], &["--login", "interactive"]].concat(),
        &[]
    ));
    assert!(!asks(
        "kubelogin",
        &[&azure[..], &["-l", "azurecli"]].concat(),
        &[]
    ));
    assert!(!asks(
        "kubelogin",
        &[&azure[..], &["--login=workloadidentity"]].concat(),
        &[]
    ));
    assert!(
        asks(
            "kubelogin",
            &[&azure[..], &["--login", "spn"]].concat(),
            &[("AAD_LOGIN_METHOD", "devicecode")]
        ),
        "the environment wins over the flag"
    );
    assert!(!asks(
        "kubelogin",
        &[
            &azure[..],
            &["--login", "spn", "--disable-environment-override"]
        ]
        .concat(),
        &[("AAD_LOGIN_METHOD", "devicecode")]
    ));

    let issuer = [
        "get-token",
        "--oidc-issuer-url=https://id",
        "--oidc-client-id=twigo",
    ];
    assert!(asks(
        "kubectl",
        &[&["oidc-login"][..], &issuer[..]].concat(),
        &[]
    ));
    assert!(
        asks("kubelogin", &issuer, &[]),
        "int128's kubelogin, by its issuer"
    );
    assert!(!asks(
        "kubectl-oidc_login",
        &[&issuer[..], &["--grant-type=client-credentials"]].concat(),
        &[]
    ));
    assert!(asks(
        "kubectl-oidc_login",
        &[
            &issuer[..],
            &["--grant-type", "password", "--username", "u"]
        ]
        .concat(),
        &[]
    ));
    assert!(!asks(
        "kubectl-oidc_login",
        &[
            &issuer[..],
            &[
                "--grant-type",
                "password",
                "--username",
                "u",
                "--password",
                "p"
            ]
        ]
        .concat(),
        &[]
    ));

    assert!(
        asks("/opt/company/k8s-token", &[], &[]),
        "an unknown command may ask"
    );
}

fn unattended(plugins: &Plugins, body: &str) -> PathBuf {
    plugins.script("gke-gcloud-auth-plugin", body)
}

#[tokio::test]
async fn a_plugin_that_may_ask_runs_only_while_the_window_has_the_focus() {
    let plugins = Plugins::new();
    let script = plugins.token("company-login", "t", None);
    let (focus, focused) = watch::channel(false);
    let source = Registry::new(env(&[]), allow_all(), focused, Timeouts::default())
        .source(plugin(&script, ""));
    assert!(source.plugin().exec().sign_in());
    let waiting = tokio::spawn({
        let source = Arc::clone(&source);
        async move { source.credential().await }
    });
    let mut status = source.status();
    status
        .wait_for(|status| *status == Status::Waiting)
        .await
        .unwrap();
    assert_eq!(plugins.runs(), 0);
    focus.send_replace(true);
    assert_eq!(token(&waiting.await.unwrap().unwrap()), "t");
    assert_eq!(plugins.runs(), 1);

    let script = unattended(&plugins, r#"printf '{"status":{"token":"u"}}'"#);
    let source = Registry::new(
        env(&[]),
        allow_all(),
        watch::channel(false).1,
        Timeouts::default(),
    )
    .source(plugin(&script, ""));
    assert_eq!(
        token(&source.credential().await.unwrap()),
        "u",
        "focus or not"
    );
}

/// What a request that never waits gets, within a second.
async fn now(source: &Arc<Source>) -> Result<Arc<Credential>, CredentialError> {
    tokio::time::timeout(Duration::from_secs(1), source.credential_now())
        .await
        .expect("the request does not wait")
}

#[tokio::test]
async fn a_request_that_never_waits_gets_only_the_kept_credential_of_a_plugin_that_may_ask() {
    let plugins = Plugins::new();
    let script = plugins.token("company-login", "t", None);
    let (focus, focused) = watch::channel(false);
    let source = Registry::new(env(&[]), allow_all(), focused, Timeouts::default())
        .source(plugin(&script, ""));
    for focused in [false, true] {
        focus.send_replace(focused);
        assert_eq!(
            now(&source).await.unwrap_err(),
            CredentialError::SignInNeeded
        );
        assert_eq!(*source.status().borrow(), Status::Idle);
        assert_eq!(plugins.runs(), 0);
    }
    source.credential().await.unwrap();
    assert_eq!(token(&now(&source).await.unwrap()), "t");
    assert_eq!(plugins.runs(), 1);

    let script = hanging(&plugins);
    let source = registry().source(plugin(&script, ""));
    let signing_in = source.sign_in().unwrap();
    child(&plugins).await;
    assert_eq!(
        now(&source).await.unwrap_err(),
        CredentialError::SignInNeeded,
        "a sign-in under way"
    );
    source.cancel();
    signing_in.await.unwrap_err();

    let script = unattended(&plugins, r#"printf '{"status":{"token":"u"}}'"#);
    let source = Registry::new(
        env(&[]),
        allow_all(),
        watch::channel(false).1,
        Timeouts::default(),
    )
    .source(plugin(&script, ""));
    assert_eq!(token(&now(&source).await.unwrap()), "u");
}

#[tokio::test]
async fn after_a_failed_sign_in_the_plugin_waits_to_be_asked_again() {
    let plugins = Plugins::new();
    let script = plugins.script("company-login", "echo 'denied' >&2; exit 1");
    let source = registry().source(plugin(&script, ""));
    let failed = RunError::Exit {
        command: script.display().to_string(),
        status: "exit code 1".to_owned(),
    };
    assert_eq!(
        source.credential().await.unwrap_err(),
        CredentialError::Run(failed.clone())
    );
    assert_eq!(
        source.credential().await.unwrap_err(),
        CredentialError::SignInFailed(failed)
    );
    assert_eq!(plugins.runs(), 1);
    source.sign_in();
    let mut status = source.status();
    status
        .wait_for(|status| matches!(status, Status::Failed { .. }))
        .await
        .unwrap();
    assert_eq!(plugins.runs(), 2);

    let script = unattended(&plugins, "exit 1");
    let source = registry().source(plugin(&script, ""));
    assert!(source.credential().await.is_err());
    assert!(source.credential().await.is_err());
    assert_eq!(plugins.runs(), 4, "an unattended plugin runs again at once");
}

#[tokio::test]
async fn an_unattended_plugin_that_failed_runs_again_with_its_failure_shown() {
    let plugins = Plugins::new();
    let fixed = plugins.dir.path().join("fixed");
    let script = unattended(
        &plugins,
        &format!(
            r#"if [ -e '{}' ]; then printf '{{"status":{{"token":"fixed"}}}}'; exit; fi
echo 'run aws sso login' >&2; sleep 2; exit 1"#,
            fixed.display()
        ),
    );
    let source = registry().source(plugin(&script, ""));
    assert!(source.credential().await.is_err());
    let failed = source.status().borrow().clone();
    assert!(matches!(&failed, Status::Failed { output, .. } if output == "run aws sso login\n"));

    let again = tokio::spawn({
        let source = Arc::clone(&source);
        async move { source.credential().await }
    });
    plugins.until_runs(2).await;
    assert_eq!(*source.status().borrow(), failed, "the fix stays on screen");
    assert!(again.await.unwrap().is_err());
    assert_eq!(*source.status().borrow(), failed);

    let asked = tokio::spawn({
        let source = Arc::clone(&source);
        async move { source.credential().await }
    });
    plugins.until_runs(3).await;
    assert!(source.sign_in().is_none(), "a run that a request started");
    let mut status = source.status();
    let shown = status.wait_for(
        |status| matches!(status, Status::Running { output, .. } if output == "run aws sso login\n"),
    );
    tokio::time::timeout(Duration::from_secs(2), shown)
        .await
        .expect("asking shows the run under way, with what it prints")
        .unwrap();
    assert!(asked.await.unwrap().is_err());
    assert_eq!(plugins.runs(), 3, "asking joined the run");

    std::fs::write(&fixed, "").unwrap();
    assert_eq!(token(&source.credential().await.unwrap()), "fixed");
    assert!(matches!(*source.status().borrow(), Status::Ready { .. }));
}

#[tokio::test]
async fn a_helper_left_holding_stderr_does_not_hold_the_credential() {
    let plugins = Plugins::new();
    let survived = plugins.dir.path().join("survived");
    let script = plugins.script(
        "helper",
        &format!(
            r#"(sleep 0.5; echo late >&2 && touch '{}') >/dev/null &
printf '{{"status":{{"token":"done"}}}}'"#,
            survived.display()
        ),
    );
    let timeouts = Timeouts {
        unattended: Duration::from_secs(2),
        sign_in: Duration::from_secs(2),
    };
    let source =
        Registry::new(env(&[]), allow_all(), focused(true), timeouts).source(plugin(&script, ""));
    assert_eq!(token(&source.credential().await.unwrap()), "done");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(survived.exists(), "the helper's late write met a reader");
}

#[tokio::test]
async fn the_output_keeps_its_start_and_its_end() {
    let plugins = Plugins::new();
    let script = plugins.script(
        "verbose",
        r#"echo 'enter the code F3JQ7K9PL' >&2
i=0; while [ $i -lt 400 ]; do echo 'progress ................................................' >&2; i=$((i+1)); done
echo 'the last word' >&2
exit 1"#,
    );
    let source = registry().source(plugin(&script, ""));
    assert!(source.credential().await.is_err());
    let Status::Failed { output, .. } = source.status().borrow().clone() else {
        panic!("the run failed");
    };
    assert!(
        output.starts_with("enter the code F3JQ7K9PL\n"),
        "{output:.60}"
    );
    assert!(output.contains("\n…\n"));
    assert!(output.ends_with("the last word\n"));
    assert!(output.len() < 17 << 10);
}

#[test]
fn the_login_shell_s_environment_can_make_a_plugin_ask() {
    let azure = exec(
        Path::new("kubelogin"),
        "      args: [get-token, --server-id, x, --login, azurecli]\n",
    );
    assert!(!azure.signs_in_with(&shell(&[])));
    assert!(azure.signs_in_with(&shell(&[("AAD_LOGIN_METHOD", "devicecode")])));
}

#[tokio::test]
async fn the_plugins_under_way_die_with_the_app() {
    let plugins = Plugins::new();
    let script = hanging(&plugins);
    let registry = registry();
    let source = registry.source(plugin(&script, ""));
    let waiting = tokio::spawn({
        let source = Arc::clone(&source);
        async move { source.credential().await }
    });
    let pid = child(&plugins).await;
    registry.shutdown();
    assert!(gone(pid).await);
    let ended = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("the run ends")
        .unwrap();
    assert!(ended.is_err());
}

#[tokio::test]
async fn a_rejection_leaves_a_run_under_way_on_screen() {
    let plugins = Plugins::new();
    let script = plugins.script(
        "second-hangs",
        &format!(
            r#"[ "$(wc -l < '{}')" -gt 1 ] && {{ echo 'enter the code ABC' >&2; exec sleep 1000; }}
printf '{{"status":{{"token":"first"}}}}'"#,
            plugins.runs_file().display()
        ),
    );
    let source = registry().source(plugin(&script, ""));
    let first = source.credential().await.unwrap();
    source.sign_in();
    let mut status = source.status();
    status
        .wait_for(|status| matches!(status, Status::Running { output, .. } if !output.is_empty()))
        .await
        .unwrap();
    source.reject(&first);
    assert!(matches!(*source.status().borrow(), Status::Running { .. }));
    source.cancel();
}

#[test]
fn the_client_s_id_and_secret_are_escaped_as_go_s_query_escape_does() {
    assert_eq!(
        oidc::escape("a~b*c d+e/f:g!h'i(j)k"),
        "a~b%2Ac+d%2Be%2Ff%3Ag%21h%27i%28j%29k"
    );
}

#[tokio::test]
async fn an_expiry_at_the_start_of_time_neither_panics_nor_is_kept() {
    let plugins = Plugins::new();
    let ancient = plugins.token(
        "ancient",
        "t",
        Some(Timestamp::MIN + SignedDuration::from_secs(30)),
    );
    let source = registry().source(plugin(&ancient, ""));
    for _ in 0..2 {
        tokio::time::timeout(Duration::from_secs(5), source.credential())
            .await
            .expect("an answer")
            .unwrap();
    }
    assert_eq!(plugins.runs(), 2);
}

#[tokio::test]
async fn a_sign_in_tells_the_outcome_of_the_run_it_starts_and_of_no_other() {
    let plugins = Plugins::new();
    let script = unattended(&plugins, r#"sleep 1; printf '{"status":{"token":"t"}}'"#);
    let source = registry().source(plugin(&script, ""));
    let asked = tokio::spawn({
        let source = Arc::clone(&source);
        async move { source.credential().await }
    });
    plugins.until_runs(1).await;
    assert!(source.sign_in().is_none(), "a run that a request started");
    assert_eq!(token(&asked.await.unwrap().unwrap()), "t");

    let signed_in = source.sign_in().expect("the run it starts");
    assert_eq!(token(&signed_in.await.unwrap()), "t");
    assert_eq!(plugins.runs(), 2);
}

#[tokio::test]
async fn a_run_that_panicked_fails_as_any_run_does_and_the_next_one_runs_the_plugin() {
    let plugins = Plugins::new();
    let script = unattended(&plugins, r#"printf '{"status":{"token":"u"}}'"#);
    let source = registry().source(plugin(&script, ""));
    twigo_panic::inject::arm("credential run", 1);
    let panicked = RunError::Panicked(script.display().to_string());
    assert_eq!(
        source.credential().await.unwrap_err(),
        CredentialError::Run(panicked.clone())
    );
    assert!(
        matches!(&*source.status().borrow(), Status::Failed { error, .. } if *error == panicked)
    );
    assert_eq!(
        crate::errors::plugin(&panicked).code,
        twigo_ipc::ErrorCode::InternalPanic
    );
    assert_eq!(token(&source.credential().await.unwrap()), "u");

    let script = plugins.token("company-login", "t", None);
    let source = registry().source(plugin(&script, ""));
    twigo_panic::inject::arm("credential run", 1);
    let panicked = RunError::Panicked(script.display().to_string());
    assert_eq!(
        source.credential().await.unwrap_err(),
        CredentialError::Run(panicked.clone())
    );
    assert_eq!(
        source.credential().await.unwrap_err(),
        CredentialError::SignInFailed(panicked)
    );
    let signed_in = source.sign_in().expect("a run of its own");
    assert_eq!(token(&signed_in.await.unwrap()), "t");
    assert_eq!(plugins.runs(), 2);
}

#[tokio::test]
async fn a_run_that_panicked_under_the_source_s_lock_fails_and_the_next_request_runs_the_plugin() {
    let plugins = Plugins::new();
    let script = unattended(
        &plugins,
        r#"echo 'signing in' >&2; printf '{"status":{"token":"u"}}'"#,
    );
    let registry = registry();
    let source = registry.source(plugin(&script, ""));
    twigo_panic::inject::arm("credential output", 1);
    let panicked = RunError::Panicked(script.display().to_string());
    assert_eq!(
        source.credential().await.unwrap_err(),
        CredentialError::Run(panicked.clone())
    );
    assert!(
        matches!(&*source.status().borrow(), Status::Failed { error, .. } if *error == panicked)
    );

    assert_eq!(token(&source.credential().await.unwrap()), "u");
    assert_eq!(plugins.runs(), 2);
    registry.shutdown();
}

const DENY_ALL: &str = "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\ncredentialPluginPolicy: DenyAll\n";

fn kuberc(home: &Path, text: &str) -> PathBuf {
    let file = home.join(".kube").join("kuberc");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, text).unwrap();
    file
}

fn read(vars: &[(&str, &str)]) -> watch::Receiver<Option<Arc<Policy>>> {
    policy(Policy::read(&Location::of(&shell(vars))))
}

fn deny_all() -> Option<Arc<Policy>> {
    Some(Arc::new(Policy::DenyAll {
        file: PathBuf::from("/home/kuberc"),
    }))
}

#[tokio::test]
async fn a_plugin_kuberc_denies_never_runs() {
    let plugins = Plugins::new();
    let script = plugins.token("company-login", "t", None);
    let file = kuberc(plugins.dir.path(), DENY_ALL);
    let home = plugins.dir.path().to_str().unwrap();
    let source = Registry::new(
        env(&[]),
        read(&[("HOME", home)]),
        focused(true),
        Timeouts::default(),
    )
    .source(plugin(&script, ""));
    let denied = RunError::Denied(format!(
        "{}: plugin {:?} not allowed: policy set to \"DenyAll\"",
        file.display(),
        script.display().to_string()
    ));
    assert_eq!(
        source.credential().await.unwrap_err(),
        CredentialError::Run(denied.clone())
    );
    let signed_in = source.sign_in().expect("a run of its own");
    assert_eq!(signed_in.await.unwrap_err(), denied);
    assert_eq!(plugins.runs(), 0);
}

#[tokio::test]
async fn a_kuberc_that_cannot_be_used_denies_every_plugin() {
    let plugins = Plugins::new();
    let script = plugins.token("aws", "t", None);
    let file = kuberc(plugins.dir.path(), "credentialPluginPolicy: [\n");
    let home = plugins.dir.path().to_str().unwrap();
    let source = Registry::new(
        env(&[]),
        read(&[("HOME", home)]),
        focused(true),
        Timeouts::default(),
    )
    .source(plugin(&script, ""));
    let error = source.credential().await.unwrap_err();
    let CredentialError::Run(RunError::Denied(words)) = &error else {
        panic!("denied: {error:?}");
    };
    assert!(
        words.starts_with(&format!(
            "Twigo runs no credential plugin while the kuberc {} cannot be used: ",
            file.display()
        )),
        "{words}"
    );
    assert_eq!(plugins.runs(), 0);
}

#[tokio::test]
async fn kuberc_binds_only_where_kubectl_in_the_login_shell_reads_it() {
    let plugins = Plugins::new();
    let script = plugins.token("aws", "t", None);
    let denying = plugins.dir.path().join("denying");
    let file = kuberc(&denying, DENY_ALL);
    let empty = plugins.dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let (denying, file, empty) = (
        denying.to_str().unwrap(),
        file.to_str().unwrap(),
        empty.to_str().unwrap(),
    );
    let ran = |vars: &[(&str, &str)]| {
        Registry::new(env(&[]), read(vars), focused(true), Timeouts::default())
            .source(plugin(&script, ""))
    };
    for vars in [
        &[("HOME", denying)][..],
        &[("HOME", empty), ("KUBERC", file)],
    ] {
        assert!(
            matches!(
                ran(vars).credential().await,
                Err(CredentialError::Run(RunError::Denied(_)))
            ),
            "{vars:?}"
        );
    }
    for vars in [
        &[("HOME", empty)][..],
        &[("HOME", denying), ("KUBERC", "off")],
    ] {
        let credential = ran(vars).credential().await;
        assert_eq!(token(&credential.unwrap()), "t", "{vars:?}");
    }
    assert_eq!(plugins.runs(), 2);
}

#[test]
fn the_allowlist_matches_as_client_go_matches() {
    let plugins = Plugins::new();
    let dir = plugins.dir.path();
    for name in ["first", "second", "third"] {
        std::fs::create_dir(dir.join(name)).unwrap();
    }
    let first = plugins.token("first/tool", "t", None);
    let second = plugins.token("second/tool", "t", None);
    plugins.token("third/tool", "t", None);
    let up = std::env::current_dir().unwrap().components().count() - 1;
    let relative = format!(
        "{}{}",
        "../".repeat(up),
        dir.join("third").strip_prefix("/").unwrap().display()
    );
    let gone = dir.join("gone").join("tool");
    let path = format!(
        "{}:{}",
        dir.join("first").display(),
        dir.join("second").display()
    );
    let (on_path, on_relative) = (shell(&[("PATH", &path)]), shell(&[("PATH", &relative)]));
    let (first, second, gone) = (
        first.to_str().unwrap(),
        second.to_str().unwrap(),
        gone.to_str().unwrap(),
    );
    let unclean = format!("{}/second/../first/tool", dir.display());
    let check = |command: &str, commands: &[&str], shell: &ShellEnv| {
        let policy = Policy::Allowlist {
            file: PathBuf::from("/home/kuberc"),
            commands: commands.iter().map(|&entry| entry.to_owned()).collect(),
        };
        exec(Path::new(command), "")
            .check(&policy, shell)
            .map(|plugin| plugin.program().to_owned())
    };
    let denied = |words: String| Err(RunError::Denied(format!("/home/kuberc: {words}")));
    let not_permitted = |program: &str| {
        denied(format!(
            "plugin path {program:?} is not permitted by the credential plugin allowlist"
        ))
    };
    let table = [
        (first, vec![first], Ok(PathBuf::from(first))),
        (first, vec!["tool"], Ok(PathBuf::from(first))),
        ("tool", vec![first], Ok(PathBuf::from(first))),
        ("tool", vec!["tool"], Ok(PathBuf::from(first))),
        (&unclean, vec![first], Ok(PathBuf::from(first))),
        ("tool", vec![second], not_permitted(first)),
        (second, vec!["tool"], not_permitted(second)),
        (first, vec!["other", "second/tool"], not_permitted(first)),
        (
            "nope",
            vec![first],
            denied(
                "plugin path \"nope\" cannot be resolved for credential plugin allowlist check: exec: \"nope\": executable file not found in $PATH".to_owned(),
            ),
        ),
        (
            gone,
            vec!["tool"],
            denied(format!(
                "plugin path {gone:?} cannot be resolved for credential plugin allowlist check: exec: {gone:?}: stat {gone}: no such file or directory"
            )),
        ),
        ("nope", vec!["nope"], Err(RunError::NotFound("nope".to_owned()))),
    ];
    for (command, commands, checked) in table {
        assert_eq!(
            check(command, &commands, &on_path),
            checked,
            "{command} against {commands:?}"
        );
    }
    assert_eq!(
        check("tool", &["tool"], &on_relative),
        Err(RunError::NotFound("tool".to_owned()))
    );
    assert_eq!(
        check("tool", &[first], &on_relative),
        denied(format!(
            "plugin path {:?} cannot be resolved for credential plugin allowlist check: exec: \"tool\": cannot run executable found relative to current directory",
            format!("{relative}/tool")
        ))
    );
}

#[tokio::test]
async fn a_policy_that_starts_denying_drops_the_kept_credential() {
    let plugins = Plugins::new();
    let script = plugins.token("aws", "t", None);
    let (policy, policies) = watch::channel(Some(Arc::new(Policy::AllowAll)));
    let registry = Registry::new(env(&[]), policies, focused(true), Timeouts::default());
    let source = registry.source(plugin(&script, ""));
    source.credential().await.unwrap();
    policy.send_replace(deny_all());
    assert!(matches!(
        source.credential().await,
        Err(CredentialError::Run(RunError::Denied(_)))
    ));
    policy.send_replace(Some(Arc::new(Policy::AllowAll)));
    source.credential().await.unwrap();
    assert_eq!(plugins.runs(), 2);

    policy.send_replace(deny_all());
    registry.enforce();
    assert_eq!(*source.status().borrow(), Status::Idle);
    policy.send_replace(Some(Arc::new(Policy::AllowAll)));
    source.credential().await.unwrap();
    assert_eq!(plugins.runs(), 3);
}

#[tokio::test]
async fn a_request_that_never_waits_gets_no_credential_kuberc_denies() {
    let plugins = Plugins::new();
    let script = plugins.token("company-login", "t", None);
    let (policy, policies) = watch::channel(Some(Arc::new(Policy::AllowAll)));
    let source = Registry::new(env(&[]), policies, focused(true), Timeouts::default())
        .source(plugin(&script, ""));
    source.credential().await.unwrap();
    policy.send_replace(deny_all());
    assert!(matches!(
        now(&source).await,
        Err(CredentialError::Run(RunError::Denied(_)))
    ));
}

#[tokio::test]
async fn a_denied_sign_in_holds_nothing_once_kuberc_allows_it() {
    let plugins = Plugins::new();
    let script = plugins.token("company-login", "t", None);
    let (policy, policies) = watch::channel(deny_all());
    let source = Registry::new(env(&[]), policies, focused(true), Timeouts::default())
        .source(plugin(&script, ""));
    let signed_in = source.sign_in().expect("a run of its own");
    assert!(matches!(signed_in.await, Err(RunError::Denied(_))));
    policy.send_replace(Some(Arc::new(Policy::AllowAll)));
    assert_eq!(token(&source.credential().await.unwrap()), "t");
    assert_eq!(plugins.runs(), 1);
}
