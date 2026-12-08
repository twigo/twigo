use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use super::*;

const BETA: &str = "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\n";

impl Policy {
    pub(crate) fn read(location: &Location) -> Self {
        match location.file() {
            Some(file) => Self::of(location, file, load(file)),
            None => Self::AllowAll,
        }
    }
}

fn shell(vars: &[(&str, &str)]) -> ShellEnv {
    vars.iter()
        .map(|(name, value)| (OsString::from(name), OsString::from(value)))
        .collect()
}

fn read(text: &str) -> Policy {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("kuberc");
    std::fs::write(&file, text).unwrap();
    Policy::read(&Location::Explicit(file))
}

fn unusable(text: &str) -> Unusable {
    match read(text) {
        Policy::Unreadable { error, .. } => error,
        policy => panic!("{text:?} reads as {policy:?}"),
    }
}

fn commands(text: &str) -> Vec<String> {
    match read(text) {
        Policy::Allowlist { commands, .. } => commands,
        policy => panic!("{text:?} reads as {policy:?}"),
    }
}

#[test]
fn the_file_is_where_kubectl_in_the_login_shell_finds_it() {
    let home =
        |vars: &[(&str, &str)]| Location::of(&shell(&[&[("HOME", "/home/me")], vars].concat()));
    let default = Location::Default(PathBuf::from("/home/me/.kube/kuberc"));
    assert_eq!(home(&[]), default);
    assert_eq!(home(&[("KUBERC", "")]), default);
    assert_eq!(home(&[("KUBECTL_KUBERC", "true")]), default);
    assert_eq!(
        home(&[("KUBERC", "/etc/kuberc")]),
        Location::Explicit(PathBuf::from("/etc/kuberc"))
    );
    assert_eq!(
        home(&[("KUBERC", "kuberc")]),
        Location::Explicit(std::env::current_dir().unwrap().join("kuberc"))
    );
    for off in [
        &[("KUBERC", "off")][..],
        &[("KUBECTL_KUBERC", "false")],
        &[("KUBECTL_KUBERC", "False")],
        &[("KUBECTL_KUBERC", "false"), ("KUBERC", "/etc/kuberc")],
    ] {
        assert_eq!(home(off), Location::Off, "{off:?}");
    }
    assert_eq!(
        home(&[("KUBERC", "OFF")]),
        Location::Explicit(std::env::current_dir().unwrap().join("OFF"))
    );
    assert_eq!(Location::of(&shell(&[])), Location::Off);
}

#[test]
fn a_file_that_is_not_there_allows_unless_kuberc_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("kuberc");
    assert_eq!(
        Policy::read(&Location::Default(file.clone())),
        Policy::AllowAll
    );
    assert_eq!(Policy::read(&Location::Off), Policy::AllowAll);
    assert_eq!(
        Policy::read(&Location::Explicit(file.clone())),
        Policy::Unreadable {
            file: file.clone(),
            error: Unusable::Missing
        }
    );

    std::os::unix::fs::symlink(dir.path().join("gone"), &file).unwrap();
    assert!(matches!(
        Policy::read(&Location::Default(file.clone())),
        Policy::Unreadable {
            error: Unusable::Unread(_),
            ..
        }
    ));
}

#[test]
fn a_file_that_cannot_be_read_denies() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("kuberc");
    std::fs::write(&file, format!("{BETA}credentialPluginPolicy: AllowAll\n")).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(
        Policy::read(&Location::Default(file.clone())),
        Policy::Unreadable {
            file,
            error: Unusable::Unread(io::ErrorKind::PermissionDenied)
        }
    );
}

#[test]
fn the_policy_is_validated_in_client_go_s_words() {
    for (policy, error) in [
        (
            "credentialPluginPolicy: Allowlist\n",
            "credential plugin policy set to \"Allowlist\", but allowlist is unspecified",
        ),
        (
            "credentialPluginPolicy: Allowlist\ncredentialPluginAllowlist: null\n",
            "credential plugin policy set to \"Allowlist\", but allowlist is unspecified",
        ),
        (
            "credentialPluginPolicy: Allowlist\ncredentialPluginAllowlist: []\n",
            "credential plugin policy set to \"Allowlist\", but allowlist is empty; use \"DenyAll\" policy instead",
        ),
        (
            "credentialPluginPolicy: Allowlist\ncredentialPluginAllowlist: [{command: aws}, {}]\n",
            "misconfigured credential plugin allowlist: empty allowlist entry #2",
        ),
        (
            "credentialPluginPolicy: Allowlist\ncredentialPluginAllowlist: [null]\n",
            "misconfigured credential plugin allowlist: empty allowlist entry #1",
        ),
        (
            "credentialPluginPolicy: Allowlist\ncredentialPluginAllowlist: [{command: /usr/local/bin/../bin/aws}]\n",
            "non-normalized file path: \"/usr/local/bin/../bin/aws\" vs \"/usr/local/bin/aws\"",
        ),
        (
            "credentialPluginPolicy: Allowlist\ncredentialPluginAllowlist: [{command: ./aws}]\n",
            "non-normalized file path: \"./aws\" vs \"aws\"",
        ),
        (
            "credentialPluginPolicy: DenyAll\ncredentialPluginAllowlist: []\n",
            "misconfigured credential plugin allowlist: plugin policy is \"DenyAll\" but allowlist is non-nil",
        ),
        (
            "credentialPluginAllowlist: [{command: aws}]\n",
            "misconfigured credential plugin allowlist: plugin policy is \"\" but allowlist is non-nil",
        ),
        (
            "credentialPluginPolicy: denyall\n",
            "unknown plugin policy: \"denyall\"",
        ),
    ] {
        assert_eq!(
            unusable(&format!("{BETA}{policy}")),
            Unusable::Invalid(error.to_owned()),
            "{policy}"
        );
    }
}

#[test]
fn a_valid_policy_reads_as_itself() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("kuberc");
    let policy = |text: &str| {
        std::fs::write(&file, format!("{BETA}{text}")).unwrap();
        Policy::read(&Location::Explicit(file.clone()))
    };
    assert_eq!(policy(""), Policy::AllowAll);
    assert_eq!(
        policy("credentialPluginPolicy: AllowAll\n"),
        Policy::AllowAll
    );
    assert_eq!(
        policy("credentialPluginPolicy: DenyAll\n"),
        Policy::DenyAll { file: file.clone() }
    );
    assert_eq!(
        policy(
            "credentialPluginPolicy: Allowlist\ncredentialPluginAllowlist:\n- command: aws\n- command: /opt/bin/tsh\n"
        ),
        Policy::Allowlist {
            file: file.clone(),
            commands: vec!["aws".to_owned(), "/opt/bin/tsh".to_owned()]
        }
    );
}

#[test]
fn an_entry_s_deprecated_name_stands_for_its_command_and_one_that_differs_skips_the_document() {
    let allowlist = |entries: &str| {
        format!("{BETA}credentialPluginPolicy: Allowlist\ncredentialPluginAllowlist: [{entries}]\n")
    };
    assert_eq!(commands(&allowlist("{name: aws}")), ["aws"]);
    assert_eq!(commands(&allowlist("{name: aws, command: aws}")), ["aws"]);
    assert_eq!(commands(&allowlist("{name: '', command: aws}")), ["aws"]);
    assert_eq!(
        unusable(&allowlist("{name: aws, command: tsh}")),
        Unusable::NoPreference
    );
    assert_eq!(
        commands(&format!(
            "{}---\n{BETA}credentialPluginPolicy: Allowlist\ncredentialPluginAllowlist: [{{command: tsh}}]\n",
            allowlist("{name: aws, command: tsh}")
        )),
        ["tsh"]
    );
}

#[test]
fn the_first_preference_among_the_documents_is_taken() {
    let deny = format!("{BETA}credentialPluginPolicy: DenyAll\n");
    let allow = format!("{BETA}credentialPluginPolicy: AllowAll\n");
    assert!(matches!(
        read(&format!("{deny}---\n{allow}")),
        Policy::DenyAll { .. }
    ));
    assert_eq!(read(&format!("{allow}---\n{deny}")), Policy::AllowAll);
    for skipped in [
        "apiVersion: kubectl.config.k8s.io/v1\nkind: Preference\ncredentialPluginPolicy: AllowAll\n",
        "apiVersion: kubectl.config.k8s.io/v1beta2\nkind: Preference\n",
        "apiVersion: v1\nkind: ConfigMap\n",
        "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preferences\n",
        "kind: Preference\n",
        "apiVersion: kubectl.config.k8s.io/v1beta1\n",
        "# a comment alone\n",
        "[a, list]\n",
        "credentialPluginPolicy: AllowAll\n",
        "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\naliases: {name: k}\n",
        "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\ncredentialPluginPolicy: 1\n",
        "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\ncredentialPluginPolicy: [AllowAll]\n",
        "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\ndefaults: [{command: get, options: [{name: output, default: true}]}]\n",
        "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\naliases: [{name: getn, command: get, prependArgs: nodes}]\n",
        "apiVersion: kubectl.config.k8s.io/v1alpha1\nkind: Preference\noverrides: {command: get}\n",
        "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\n: [\n",
    ] {
        assert_eq!(unusable(skipped), Unusable::NoPreference, "{skipped}");
        assert!(
            matches!(
                read(&format!("{skipped}---\n{deny}")),
                Policy::DenyAll { .. }
            ),
            "{skipped}"
        );
    }
}

#[test]
fn a_v1alpha1_preference_has_no_policy_and_allows() {
    assert_eq!(
        read(
            "apiVersion: kubectl.config.k8s.io/v1alpha1\nkind: Preference\noverrides:\n- command: get\n  flags: [{name: output, default: wide}]\ncredentialPluginPolicy: DenyAll\n---\napiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\ncredentialPluginPolicy: DenyAll\n"
        ),
        Policy::AllowAll
    );
}

#[test]
fn fields_other_than_the_policy_s_are_read_for_their_types_alone() {
    assert!(matches!(
        read(&format!(
            "{BETA}defaults:\n- command: get\n  options: [{{name: -o, default: wide}}]\naliases:\n- name: get-pods\n  command: get\n  prependArgs: [pods]\n  appendArgs: [null]\n- name: get-pods\n  command: nowhere\nunknown: {{any: [thing]}}\ncredentialPluginPolicy: AllowAll\ncredentialPluginPolicy: DenyAll\n"
        )),
        Policy::DenyAll { .. }
    ));
}

#[test]
fn the_documents_are_split_as_kubectl_splits_them() {
    let deny = "credentialPluginPolicy: DenyAll\n";
    assert!(matches!(
        read(&format!("---\n{BETA}{deny}")),
        Policy::DenyAll { .. }
    ));
    assert!(matches!(
        read(&format!("--- # first\n\n---\n{BETA}{deny}---\n")),
        Policy::DenyAll { .. }
    ));
    assert!(matches!(
        read(&format!("{BETA}{deny}--- \t\r\n")),
        Policy::DenyAll { .. }
    ));
    assert_eq!(
        unusable(&format!("{BETA}{deny}--- {BETA}")),
        Unusable::Separator { line: 4 }
    );
    assert_eq!(
        unusable(&format!("{BETA}{deny}----\n")),
        Unusable::Separator { line: 4 }
    );
    for blank in ["", "\n \n\t\n"] {
        assert_eq!(read(blank), Policy::AllowAll, "{blank:?}");
    }
    for separators in ["---\n", "---\n\n---\n", "--- # a comment\n"] {
        assert_eq!(
            unusable(separators),
            Unusable::NoPreference,
            "{separators:?}"
        );
    }
}

const DENY_ALL: &str = "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\naliases:\n- name: getn\n  command: get\n  prependArgs: [node]\ncredentialPluginPolicy: DenyAll\n";
const CUT: &str =
    "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\naliases:\n- name: ge";

fn allowlist(commands: &[&str]) -> String {
    format!(
        "{BETA}credentialPluginPolicy: Allowlist\ncredentialPluginAllowlist: [{}]\n",
        commands
            .iter()
            .map(|command| format!("{{command: {command}}}"))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

struct Reads {
    _dir: tempfile::TempDir,
    file: PathBuf,
    follower: Follower,
    published: std::cell::RefCell<Vec<Policy>>,
}

impl Reads {
    fn of(text: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("kuberc");
        std::fs::write(&file, text).unwrap();
        let follower = Follower::of(&Location::Default(file.clone())).unwrap();
        Self {
            _dir: dir,
            file,
            follower,
            published: Default::default(),
        }
    }

    fn read(&mut self, text: &str) -> Option<Policy> {
        std::fs::write(&self.file, text).unwrap();
        self.again()
    }

    fn again(&mut self) -> Option<Policy> {
        let published = &self.published;
        self.follower
            .read(|policy| published.borrow_mut().push(policy));
        self.published.borrow_mut().pop()
    }
}

async fn later(wait: Duration) {
    tokio::time::advance(wait).await;
}

#[tokio::test(start_paused = true)]
async fn a_read_that_loosens_the_policy_is_taken_only_once_it_reads_the_same_200_ms_later() {
    assert!(matches!(
        Policy::of(
            &Location::Default(PathBuf::from("kuberc")),
            Path::new("kuberc"),
            Ok(Some(CUT.as_bytes().to_vec()))
        ),
        Policy::AllowAll
    ));

    let mut reads = Reads::of(DENY_ALL);
    assert!(matches!(reads.read(DENY_ALL), Some(Policy::DenyAll { .. })));
    assert_eq!(reads.read(CUT), None, "a write caught halfway");
    later(SETTLE).await;
    assert!(
        matches!(reads.read(DENY_ALL), Some(Policy::DenyAll { .. })),
        "the write done"
    );
    assert_eq!(reads.read(CUT), None);
    later(Duration::from_millis(50)).await;
    assert_eq!(reads.read(CUT), None, "a writer that stops 50 ms");
    later(SETTLE - Duration::from_millis(51)).await;
    assert_eq!(reads.read(CUT), None);
    later(Duration::from_millis(1)).await;
    assert_eq!(reads.read(CUT), Some(Policy::AllowAll), "a file left so");

    let mut reads = Reads::of("");
    assert_eq!(reads.read(&allowlist(&["aws"])), None);
    later(SETTLE).await;
    assert!(reads.read(&allowlist(&["aws"])).is_some());
    assert_eq!(reads.read(&allowlist(&["aws", "tsh"])), None);
    later(SETTLE).await;
    assert!(matches!(
        reads.read(&allowlist(&["aws", "tsh"])),
        Some(Policy::Allowlist { .. })
    ));
    assert!(
        matches!(
            reads.read(&allowlist(&["tsh"])),
            Some(Policy::Allowlist { .. })
        ),
        "fewer commands"
    );
    assert_eq!(reads.read(""), None);
    assert_eq!(reads.read(&allowlist(&["aws"])), None, "other bytes");
    later(SETTLE).await;
    assert_eq!(reads.read(""), None, "the first read of these again");
    later(SETTLE).await;
    assert_eq!(reads.read(""), Some(Policy::AllowAll));
}

#[tokio::test(start_paused = true)]
async fn a_read_that_lets_run_what_an_unusable_file_denied_waits_to_be_read_again() {
    let unusable = format!("{BETA}credentialPluginPolicy: Allo");
    let mut reads = Reads::of(&unusable);
    assert!(matches!(
        reads.read(&unusable),
        Some(Policy::Unreadable { .. })
    ));
    let allow = format!("{BETA}credentialPluginPolicy: AllowAll\n");
    assert_eq!(reads.read(&allow), None);
    later(SETTLE).await;
    assert_eq!(reads.read(&allow), Some(Policy::AllowAll));
}

#[tokio::test(start_paused = true)]
async fn a_read_that_denies_more_or_cannot_be_used_is_taken_at_once() {
    let mut reads = Reads::of("");
    assert_eq!(reads.read(""), None);
    later(SETTLE).await;
    assert_eq!(reads.read(""), Some(Policy::AllowAll));
    for (text, denies) in [
        (&*allowlist(&["aws", "tsh"]), false),
        (&*allowlist(&["aws"]), false),
        (&*format!("{BETA}credentialPluginPolicy: Allo"), true),
        (DENY_ALL, true),
        (&*format!("{BETA}credentialPluginPolicy: Deny"), true),
    ] {
        let published = reads.read(text);
        assert!(published.is_some(), "{text:?}");
        assert_eq!(
            matches!(
                published,
                Some(Policy::DenyAll { .. } | Policy::Unreadable { .. })
            ),
            denies,
            "{text:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn the_first_read_lets_a_plugin_run_only_once_it_reads_the_same_again() {
    for text in [CUT, BETA, &*allowlist(&["aws"])] {
        let mut reads = Reads::of(text);
        assert_eq!(reads.read(text), None, "{text:?}");
        later(SETTLE).await;
        assert!(reads.read(text).is_some(), "{text:?}");
    }
    assert!(matches!(
        Reads::of(DENY_ALL).read(DENY_ALL),
        Some(Policy::DenyAll { .. })
    ));

    let dir = tempfile::tempdir().unwrap();
    let mut follower = Follower::of(&Location::Default(dir.path().join("kuberc"))).unwrap();
    let published = std::cell::RefCell::new(Vec::new());
    let again = follower.read(|policy| published.borrow_mut().push(policy));
    assert!(published.borrow().is_empty());
    assert_eq!(again, Read::Torn(MISSING));
}

#[tokio::test(start_paused = true)]
async fn a_file_deleted_allows_only_once_it_stays_away_2_s() {
    let mut reads = Reads::of(&allowlist(&["aws"]));
    assert_eq!(reads.again(), None);
    later(SETTLE).await;
    assert!(matches!(reads.again(), Some(Policy::Allowlist { .. })));

    std::fs::remove_file(&reads.file).unwrap();
    assert_eq!(reads.again(), None);
    later(MISSING / 2).await;
    assert_eq!(reads.read(""), None, "written again empty");
    later(MISSING / 2 - SETTLE / 2).await;
    assert_eq!(reads.again(), None, "2 s from the read that found no file");
    later(SETTLE / 2).await;
    assert_eq!(reads.again(), Some(Policy::AllowAll));

    assert!(matches!(
        reads.read(&allowlist(&["aws"])),
        Some(Policy::Allowlist { .. })
    ));
    std::fs::remove_file(&reads.file).unwrap();
    assert_eq!(reads.again(), None);
    later(MISSING - Duration::from_millis(1)).await;
    assert_eq!(reads.again(), None);
    later(Duration::from_millis(1)).await;
    assert_eq!(reads.again(), Some(Policy::AllowAll));
}

#[test]
fn a_write_caught_halfway_as_the_watch_starts_publishes_nothing_before_the_whole_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("kuberc");
    std::fs::write(&file, CUT).unwrap();
    let (sent, policies) = mpsc::channel();
    let _watch = follow(
        &Location::Default(file.clone()),
        move |policy| sent.send(policy).unwrap(),
        || {},
    )
    .unwrap()
    .unwrap();
    assert!(policies.try_recv().is_err());

    std::fs::write(&file, DENY_ALL).unwrap();
    assert_eq!(
        policies.recv_timeout(Duration::from_secs(10)).unwrap(),
        Policy::DenyAll { file }
    );
}

#[test]
fn a_change_to_the_file_is_followed_and_a_file_deleted_allows_only_once_it_stays_away() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("kuberc");
    std::fs::write(&file, format!("{BETA}credentialPluginPolicy: DenyAll\n")).unwrap();
    let (sent, policies) = mpsc::channel();
    let _watch = follow(
        &Location::Default(file.clone()),
        move |policy| sent.send(policy).unwrap(),
        || {},
    )
    .unwrap()
    .unwrap();
    let mut last = policies.try_recv().unwrap();
    assert_eq!(last, Policy::DenyAll { file: file.clone() });
    let mut changed = |within: Duration| loop {
        let next = policies.recv_timeout(within).ok()?;
        if next != last {
            last = next.clone();
            return Some(next);
        }
    };

    std::fs::write(
        &file,
        format!("{BETA}credentialPluginPolicy: Allowlist\ncredentialPluginAllowlist: [{{command: aws}}]\n"),
    )
    .unwrap();
    assert_eq!(
        changed(Duration::from_secs(10)),
        Some(Policy::Allowlist {
            file: file.clone(),
            commands: vec!["aws".to_owned()]
        })
    );

    std::fs::remove_file(&file).unwrap();
    assert_eq!(changed(Duration::from_millis(1500)), None);
    assert_eq!(changed(Duration::from_secs(10)), Some(Policy::AllowAll));
}

#[test]
fn kuberc_off_publishes_allow_all_and_watches_nothing() {
    let (sent, policies) = mpsc::channel();
    let watch = follow(
        &Location::Off,
        move |policy| sent.send(policy).unwrap(),
        || {},
    )
    .unwrap();
    assert!(watch.is_none());
    assert_eq!(policies.try_recv().unwrap(), Policy::AllowAll);
}
