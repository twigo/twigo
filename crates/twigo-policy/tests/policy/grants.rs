use std::path::Path;
use std::sync::Arc;

use http::Request;
use twigo_ipc::{BlockReason, Mode, Namespaces};
use twigo_policy::{
    Actor, Attributes, Audit, ClientId, ClusterDigest, GrantRefused, Grants, Metadata, Policy,
    PolicyFile, Protection, Steward,
};

use super::gate::{Answer, through};

const KEPT: &str = include_str!("../kept/grants.json");
const CLAUDE: &str = "0123456789abcdef0123456789abcdef";
const DEV: &str = "https://127.0.0.1:6443 trusting 00112233445566778899aabbccddeeff";
const PODS: &str = "/api/v1/namespaces/a/pods";

fn opened(path: &Path, audit: Audit) -> Arc<Policy> {
    let (policy, _) = Policy::new(
        PolicyFile::default(),
        |_| Some(Metadata::default()),
        Protection::default(),
        Grants::read(path),
        audit,
    );
    policy.set_mode("kind-dev", Some(Mode::ReadWrite)).unwrap();
    policy
}

fn only(namespaces: &[&str]) -> Namespaces {
    Namespaces::Only(
        namespaces
            .iter()
            .map(|namespace| (*namespace).to_owned())
            .collect(),
    )
}

/// What the gate of `client`'s clients of `context`, which reach `cluster`,
/// does with a GET of `uri`.
async fn read(
    policy: &Arc<Policy>,
    client: ClientId,
    context: &str,
    cluster: &str,
    uri: &str,
) -> Option<BlockReason> {
    let gate = policy
        .gate(context, Actor::Mcp(client))
        .reaching(ClusterDigest::of(cluster));
    let (answer, reached, reason) = through(&gate, Request::get(uri).body(()).unwrap()).await;
    assert_eq!(reached, usize::from(answer == Answer::Pass), "{uri}");
    reason
}

#[tokio::test]
async fn a_grants_file_that_cannot_be_read_holds_no_grant_and_takes_no_change() {
    let claude: ClientId = CLAUDE.parse().unwrap();
    let cases: [(&str, Option<String>); 5] = [
        ("an I/O error", None),
        ("not JSON", Some(KEPT.replacen('}', "", 1))),
        (
            "an unknown key",
            Some(KEPT.replacen(r#""version": 1,"#, r#""version": 1, "other": {},"#, 1)),
        ),
        (
            "a bad value",
            Some(KEPT.replacen(r#""logs": false"#, r#""logs": "no""#, 1)),
        ),
        (
            "an unknown version",
            Some(KEPT.replacen(r#""version": 1"#, r#""version": 2"#, 1)),
        ),
    ];
    for (case, text) in cases {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grants.json");
        match &text {
            Some(text) => std::fs::write(&path, text).unwrap(),
            None => std::fs::create_dir(&path).unwrap(),
        }
        let policy = opened(&path, Audit::off());
        let steward = Steward::of(&policy);

        let got = read(&policy, claude, "kind-dev", DEV, PODS).await;
        assert_eq!(got, Some(BlockReason::NoGrant), "{case}");
        let unreadable = |refused| matches!(refused, Err(GrantRefused::Unreadable(_)));
        assert!(unreadable(policy.clients().map(|_| ())), "{case}");
        assert!(
            unreadable(steward.make_client("another").map(|_| ())),
            "{case}"
        );
        let given = steward.give(
            claude,
            "kind-dev",
            ClusterDigest::of(DEV),
            Namespaces::All,
            true,
        );
        assert!(unreadable(given), "{case}");
        assert_eq!(
            read(&policy, claude, "kind-dev", DEV, PODS).await,
            Some(BlockReason::NoGrant),
            "{case}"
        );
        steward.withdraw(claude, "kind-dev").unwrap();
        steward.forget_client(claude).unwrap();

        match text {
            Some(text) => assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "{case}"),
            None => assert!(path.is_dir(), "{case}"),
        }
    }
}

#[tokio::test]
async fn the_kept_grants_hold_after_a_start_and_a_missing_file_is_written_by_the_first_client() {
    let dir = tempfile::tempdir().unwrap();
    let kept = dir.path().join("kept.json");
    std::fs::write(&kept, KEPT).unwrap();
    let policy = opened(&kept, Audit::off());
    let claude: ClientId = CLAUDE.parse().unwrap();
    assert_eq!(read(&policy, claude, "kind-dev", DEV, PODS).await, None);

    let path = dir.path().join("nested").join("grants.json");
    let policy = opened(&path, Audit::off());
    assert!(!path.exists());
    let client = Steward::of(&policy).make_client("an agent").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    Steward::of(&policy)
        .give(
            client,
            "kind-dev",
            ClusterDigest::of(DEV),
            only(&["a"]),
            false,
        )
        .unwrap();

    let reopened = opened(&path, Audit::off());
    assert_eq!(read(&reopened, client, "kind-dev", DEV, PODS).await, None);
    let elsewhere = "/api/v1/namespaces/b/pods";
    let got = read(&reopened, client, "kind-dev", DEV, elsewhere).await;
    assert_eq!(got, Some(BlockReason::NoGrant));
}

#[tokio::test]
async fn a_grant_replaces_the_one_before_and_a_withdrawal_or_a_forgotten_client_ends_it_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("grants.json");
    let policy = opened(&path, Audit::off());
    let steward = Steward::of(&policy);
    let client = steward.make_client("an agent").unwrap();
    let in_b = "/api/v1/namespaces/b/pods";
    let give = |namespaces| {
        steward.give(
            client,
            "kind-dev",
            ClusterDigest::of(DEV),
            namespaces,
            false,
        )
    };

    give(only(&["a"])).unwrap();
    give(only(&["b"])).unwrap();
    assert_eq!(
        read(&policy, client, "kind-dev", DEV, PODS).await,
        Some(BlockReason::NoGrant)
    );
    let clients = policy.clients().unwrap();
    let listed = &clients[&client];
    assert_eq!(listed.label(), "an agent");
    let grants: Vec<_> = listed
        .contexts()
        .iter()
        .map(|(context, grant)| {
            let shape = (grant.cluster(), grant.namespaces().clone(), grant.logs());
            (context.as_str(), shape)
        })
        .collect();
    assert_eq!(
        grants,
        [("kind-dev", (ClusterDigest::of(DEV), only(&["b"]), false))]
    );
    assert_eq!(read(&policy, client, "kind-dev", DEV, in_b).await, None);

    steward.withdraw(client, "kind-dev").unwrap();
    assert_eq!(
        read(&policy, client, "kind-dev", DEV, in_b).await,
        Some(BlockReason::NoGrant)
    );

    give(only(&["b"])).unwrap();
    steward.forget_client(client).unwrap();
    assert!(policy.clients().unwrap().is_empty());
    assert_eq!(
        read(&policy, client, "kind-dev", DEV, in_b).await,
        Some(BlockReason::NoGrant)
    );
    assert_eq!(give(Namespaces::All), Err(GrantRefused::NoClient(client)));
    let reopened = opened(&path, Audit::off());
    assert_eq!(
        read(&reopened, client, "kind-dev", DEV, in_b).await,
        Some(BlockReason::NoGrant)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_grant_that_cannot_be_saved_is_refused_and_a_withdrawal_that_cannot_holds_anyway() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let kept = dir.path().join("kept");
    std::fs::create_dir(&kept).unwrap();
    let path = kept.join("grants.json");
    let policy = opened(&path, Audit::off());
    let steward = Steward::of(&policy);
    let client = steward.make_client("an agent").unwrap();
    let cluster = ClusterDigest::of(DEV);
    steward
        .give(client, "kind-dev", cluster, Namespaces::All, false)
        .unwrap();
    let saved = std::fs::read(&path).unwrap();

    std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o500)).unwrap();
    let made = steward.make_client("another");
    let given = steward.give(client, "kind-stage", cluster, Namespaces::All, false);
    let withdrawn = steward.withdraw(client, "kind-dev");
    std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o700)).unwrap();

    for refused in [made.map(|_| ()), given, withdrawn] {
        assert!(
            matches!(refused, Err(GrantRefused::Unsaved(..))),
            "{refused:?}"
        );
    }
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    for context in ["kind-dev", "kind-stage"] {
        let got = read(&policy, client, context, DEV, PODS).await;
        assert_eq!(got, Some(BlockReason::NoGrant), "{context}");
    }
    let reopened = opened(&path, Audit::off());
    assert_eq!(read(&reopened, client, "kind-dev", DEV, PODS).await, None);

    steward
        .give(client, "kind-stage", cluster, Namespaces::All, false)
        .unwrap();
    let file: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let clients = file["clients"].as_object().unwrap();
    assert_eq!(clients.keys().collect::<Vec<_>>(), [&client.to_string()]);
    let contexts = clients[&client.to_string()]["contexts"]
        .as_object()
        .unwrap();
    assert_eq!(contexts.keys().collect::<Vec<_>>(), ["kind-stage"]);
}

#[tokio::test]
async fn the_gate_notes_a_grant_s_use_once_it_lets_a_read_out_and_not_again_within_a_minute() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("grants.json");
    let policy = opened(&path, Audit::off());
    let steward = Steward::of(&policy);
    let client = steward.make_client("an agent").unwrap();
    steward
        .give(
            client,
            "kind-dev",
            ClusterDigest::of(DEV),
            only(&["a"]),
            false,
        )
        .unwrap();
    let used = || {
        let file: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        file["clients"][client.to_string()]["contexts"]["kind-dev"]["used"].clone()
    };

    let refused = read(
        &policy,
        client,
        "kind-dev",
        DEV,
        "/api/v1/namespaces/b/pods",
    )
    .await;
    assert_eq!(refused, Some(BlockReason::NoGrant));
    assert!(policy.uses().is_none());
    assert_eq!(read(&policy, client, "kind-dev", DEV, PODS).await, None);
    assert_eq!(used(), serde_json::Value::Null, "the gate writes nothing");
    policy.uses().expect("a use to write").write();
    let first = used();
    assert!(first.is_string(), "{first}");
    assert_eq!(read(&policy, client, "kind-dev", DEV, PODS).await, None);
    assert!(policy.uses().is_none());
}

#[tokio::test]
async fn weighing_a_read_decides_as_the_gate_with_no_audit_line_and_no_use_noted() {
    let dir = tempfile::tempdir().unwrap();
    let audit = dir.path().join("audit.jsonl");
    let policy = opened(&dir.path().join("grants.json"), Audit::open(&audit));
    let steward = Steward::of(&policy);
    let client = steward.make_client("an agent").unwrap();
    steward
        .give(
            client,
            "kind-dev",
            ClusterDigest::of(DEV),
            only(&["a"]),
            false,
        )
        .unwrap();
    let gate = policy
        .gate("kind-dev", Actor::Mcp(client))
        .reaching(ClusterDigest::of(DEV));
    let weighed = |uri: &str| {
        let read = Attributes::of(&Request::get(uri).body(()).unwrap());
        gate.weigh(&read).map_err(|refused| refused.reason)
    };
    let lines = || std::fs::read_to_string(&audit).unwrap().lines().count();
    let before = lines();

    assert_eq!(weighed(PODS), Ok(Mode::ReadWrite));
    let elsewhere = "/api/v1/namespaces/b/pods";
    assert_eq!(weighed(elsewhere), Err(BlockReason::NoGrant));
    let other = policy
        .gate("kind-dev", Actor::Mcp(client))
        .reaching(ClusterDigest::of("elsewhere"));
    let pods = Attributes::of(&Request::get(PODS).body(()).unwrap());
    let refused = other.weigh(&pods).map_err(|refused| refused.reason);
    assert_eq!(refused, Err(BlockReason::NoGrant));
    assert_eq!(lines(), before, "no audit line");
    assert!(policy.uses().is_none(), "no use noted");

    let got = read(&policy, client, "kind-dev", DEV, elsewhere).await;
    assert_eq!(got, Some(BlockReason::NoGrant));
    assert_eq!(lines(), before + 1, "the gate's line of its refusal");
    assert_eq!(read(&policy, client, "kind-dev", DEV, PODS).await, None);
    assert!(policy.uses().is_some(), "the gate's use");
}

#[tokio::test]
async fn a_use_taken_before_a_withdrawal_never_writes_the_grant_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("grants.json");
    let policy = opened(&path, Audit::off());
    let steward = Steward::of(&policy);
    let client = steward.make_client("an agent").unwrap();
    let cluster = ClusterDigest::of(DEV);
    steward
        .give(client, "kind-dev", cluster, Namespaces::All, false)
        .unwrap();

    assert_eq!(read(&policy, client, "kind-dev", DEV, PODS).await, None);
    let uses = policy.uses().expect("a use to write");
    steward.withdraw(client, "kind-dev").unwrap();
    uses.write();
    let reopened = opened(&path, Audit::off());
    assert_eq!(
        read(&reopened, client, "kind-dev", DEV, PODS).await,
        Some(BlockReason::NoGrant)
    );
}

#[tokio::test]
async fn the_grants_tick_at_each_change_of_a_client_a_grant_or_its_last_use_and_at_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let policy = opened(&dir.path().join("grants.json"), Audit::off());
    let steward = Steward::of(&policy);
    let mut changes = policy.grant_changes();
    let mut ticked = move || {
        let ticked = changes.has_changed().unwrap();
        changes.mark_unchanged();
        ticked
    };
    let unknown: ClientId = CLAUDE.parse().unwrap();
    let cluster = ClusterDigest::of(DEV);

    let client = steward.make_client("an agent").unwrap();
    assert!(ticked(), "made");
    let given = steward.give(unknown, "kind-dev", cluster, Namespaces::All, false);
    assert_eq!(given, Err(GrantRefused::NoClient(unknown)));
    assert!(!ticked(), "refused");
    steward
        .give(client, "kind-dev", cluster, only(&["a"]), false)
        .unwrap();
    assert!(ticked(), "given");
    let elsewhere = "/api/v1/namespaces/b/pods";
    let got = read(&policy, client, "kind-dev", DEV, elsewhere).await;
    assert_eq!(got, Some(BlockReason::NoGrant));
    assert!(!ticked(), "a read refused");
    assert_eq!(read(&policy, client, "kind-dev", DEV, PODS).await, None);
    assert!(ticked(), "its first use");
    assert_eq!(read(&policy, client, "kind-dev", DEV, PODS).await, None);
    assert!(!ticked(), "a use within a minute");
    steward.withdraw(client, "kind-dev").unwrap();
    assert!(ticked(), "withdrawn");
    steward.withdraw(client, "kind-dev").unwrap();
    assert!(!ticked(), "nothing to withdraw");
    steward.forget_client(client).unwrap();
    assert!(ticked(), "forgotten");
    steward.forget_client(client).unwrap();
    assert!(!ticked(), "nothing to forget");
}

#[test]
fn the_audit_log_records_each_client_made_or_forgotten_and_each_grant_given_or_withdrawn() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("audit.jsonl");
    let policy = opened(&dir.path().join("grants.json"), Audit::open(&path));
    let steward = Steward::of(&policy);
    let client = steward.make_client("Claude Code").unwrap();
    let cluster = ClusterDigest::of(DEV);
    steward
        .give(client, "kind-dev", cluster, only(&["a", "b"]), true)
        .unwrap();
    steward
        .give(client, "kind-stage", cluster, Namespaces::All, false)
        .unwrap();
    steward.withdraw(client, "kind-dev").unwrap();
    steward.withdraw(client, "kind-dev").unwrap();
    steward.forget_client(client).unwrap();

    let lines: Vec<serde_json::Value> = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| {
            let mut line: serde_json::Value = serde_json::from_str(line).unwrap();
            assert!(line["at"].is_string(), "{line}");
            line.as_object_mut().unwrap().remove("at");
            line
        })
        .collect();
    let (id, digest) = (client.to_string(), cluster.to_string());
    let dev = serde_json::json!({
        "context": "kind-dev", "cluster": digest, "namespaces": {"only": ["a", "b"]}, "logs": true,
    });
    let stage = serde_json::json!({
        "context": "kind-stage", "cluster": digest, "namespaces": "all", "logs": false,
    });
    let line = |change: &str, grant: &serde_json::Value| {
        let mut line = serde_json::json!({
            "event": "grant", "client": id, "label": "Claude Code", "change": change,
        });
        line.as_object_mut()
            .unwrap()
            .extend(grant.as_object().unwrap().clone());
        line
    };
    assert_eq!(
        lines,
        [
            line("clientMade", &serde_json::json!({})),
            line("given", &dev),
            line("given", &stage),
            line("withdrawn", &dev),
            line("clientForgotten", &serde_json::json!({"grants": [stage]})),
        ]
    );
}
