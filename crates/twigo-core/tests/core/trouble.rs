//! The side bar's count of each connected space's failing pods, read from a
//! script that answers each namespace's pods as a Table without objects and
//! notes when each read came.
//!
//! cargo test -p twigo-core --test core trouble::

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::sync::mpsc;
use tokio::time::Instant;
use twigo_cache::fake::Fake;
use twigo_cache::hub::{Query, RowFormat};
use twigo_cache::request::Selectors;
use twigo_core::testing::{self, Script, TestCore};
use twigo_core::{Started, Window, Windows};
use twigo_ipc::{
    CountKinds, CountedKind, ErrorCode, Gvr, KindCount, SpaceScope, SpaceTrouble, Trouble,
    TroubleQuery, TroubleUntil, ViewState,
};

/// What each namespace's pods answer: their statuses, or a status code.
#[derive(Clone)]
enum Pods {
    Statuses(Vec<&'static str>),
    Refused(u16),
}

#[derive(Clone, Default)]
struct Server {
    pods: Arc<Mutex<HashMap<String, Pods>>>,
    /// Each read of a namespace's pods, and when it came.
    reads: Arc<Mutex<Vec<(Instant, String)>>>,
}

const PODS: &str = "/pods?includeObject=None&limit=500";

impl Server {
    fn answer(&self, namespace: &str, pods: Pods) {
        self.pods.lock().unwrap().insert(namespace.to_owned(), pods);
    }

    fn script(&self, holds: impl Fn(&str) -> bool + Send + Sync + 'static) -> Script {
        let server = self.clone();
        Script::holding(
            move |line, _| {
                if line == "GET /version" {
                    return (200, r#"{"gitVersion": "v1.37.0"}"#.to_owned());
                }
                let Some(namespace) = line
                    .strip_prefix("GET /api/v1/namespaces/")
                    .and_then(|rest| rest.strip_suffix(PODS))
                else {
                    return (404, String::new());
                };
                server
                    .reads
                    .lock()
                    .unwrap()
                    .push((Instant::now(), namespace.to_owned()));
                match server.pods.lock().unwrap().get(namespace).cloned() {
                    Some(Pods::Statuses(statuses)) => (200, table(&statuses)),
                    Some(Pods::Refused(code)) => (code, refusal(code)),
                    None => (404, refusal(404)),
                }
            },
            holds,
        )
    }

    fn reads(&self) -> Vec<(Instant, String)> {
        self.reads.lock().unwrap().clone()
    }

    fn of(&self, namespace: &str) -> Vec<Instant> {
        self.reads()
            .into_iter()
            .filter(|(_, read)| read == namespace)
            .map(|(at, _)| at)
            .collect()
    }
}

fn table(statuses: &[&str]) -> String {
    let rows: Vec<String> = statuses
        .iter()
        .enumerate()
        .map(|(at, status)| {
            format!(r#"{{"cells": ["p{at}", "0/1", "{status}", "0", "1m"], "object": null}}"#)
        })
        .collect();
    format!(
        r#"{{"kind": "Table", "apiVersion": "meta.k8s.io/v1", "metadata": {{"resourceVersion": "1"}},
        "columnDefinitions": [{{"name": "Name", "type": "string"}}, {{"name": "Ready", "type": "string"}},
        {{"name": "Status", "type": "string"}}, {{"name": "Restarts", "type": "string"}}, {{"name": "Age", "type": "string"}}],
        "rows": [{}]}}"#,
        rows.join(",")
    )
}

fn refusal(code: u16) -> String {
    format!(r#"{{"kind": "Status", "apiVersion": "v1", "status": "Failure", "code": {code}}}"#)
}

async fn core(kubeconfig: &str, data: &Path, script: &Script) -> (Started, Windows) {
    let (core, windows) = TestCore::new(data)
        .kubeconfig(kubeconfig)
        .serving(script.pipe())
        .start();
    core.catalog().contexts().await;
    (core, windows)
}

fn query(active: Option<&str>, spaces: &[(&str, &str)]) -> TroubleQuery {
    TroubleQuery {
        active: active.map(str::to_owned),
        spaces: spaces
            .iter()
            .map(|(space, namespace)| SpaceScope {
                space: (*space).to_owned(),
                namespaces: vec![(*namespace).to_owned()],
            })
            .collect(),
    }
}

async fn follow(
    core: &Started,
    window: &Window,
    query: TroubleQuery,
) -> mpsc::UnboundedReceiver<Vec<SpaceTrouble>> {
    let (send, sent) = mpsc::unbounded_channel();
    core.follow_trouble(window, query, move |troubles| send.send(troubles).is_ok())
        .await;
    sent
}

fn counted(space: &str, failing: u32) -> SpaceTrouble {
    SpaceTrouble {
        space: space.to_owned(),
        trouble: Trouble::Counted {
            failing,
            refused: Vec::new(),
        },
    }
}

fn failed(troubles: &[SpaceTrouble], space: &str) -> Option<(ErrorCode, TroubleUntil)> {
    troubles
        .iter()
        .find(|trouble| trouble.space == space)
        .and_then(|trouble| match &trouble.trouble {
            Trouble::Failed { error, until } => Some((error.code, *until)),
            Trouble::Counted { .. } | Trouble::TooManyNamespaces { .. } => None,
        })
}

fn code(troubles: &[SpaceTrouble], space: &str) -> Option<ErrorCode> {
    failed(troubles, space).map(|(code, _)| code)
}

#[tokio::test(start_paused = true)]
async fn a_space_with_clients_is_read_once_a_minute_whatever_pages_follow_and_one_without_never() {
    let server = Server::default();
    server.answer(
        "a",
        Pods::Statuses(vec!["CrashLoopBackOff", "Running", "Error"]),
    );
    server.answer("b", Pods::Statuses(vec!["ImagePullBackOff"]));
    let script = server.script(|_| false);
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = core(&testing::kubeconfig(&[], None), data.path(), &script).await;
    for context in ["kind-a", "kind-b"] {
        core.space_open(context).await.unwrap();
    }
    core.cluster_version("kind-a").await.unwrap();
    let spaces = [("kind-a", "a"), ("kind-b", "b")];
    let main = windows.open("main");
    let mut sent = follow(&core, &main, query(Some("kind-a"), &spaces)).await;
    assert_eq!(testing::next(&mut sent).await, [counted("kind-a", 2)]);

    let second = windows.open("second");
    let mut also = follow(&core, &second, query(None, &spaces)).await;
    assert_eq!(testing::next(&mut also).await, [counted("kind-a", 2)]);
    assert_eq!(server.of("a").len(), 1, "the second page reads nothing");

    server.answer("a", Pods::Statuses(vec!["Running"]));
    tokio::time::sleep(Duration::from_secs(150)).await;
    assert_eq!(testing::next(&mut sent).await, [counted("kind-a", 0)]);
    let reads = server.of("a");
    assert_eq!(reads.len(), 3, "{reads:?}");
    assert!(
        reads
            .windows(2)
            .all(|two| two[1] - two[0] >= Duration::from_secs(60))
    );
    assert!(server.of("b").is_empty(), "no clients, no read");

    core.cluster_version("kind-b").await.unwrap();
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(server.of("b").len(), 1);

    windows.end("main");
    windows.end("second");
    let before = server.reads().len();
    tokio::time::sleep(Duration::from_secs(300)).await;
    assert_eq!(
        server.reads().len(),
        before,
        "a page that ended reads nothing"
    );
}

#[tokio::test(start_paused = true)]
async fn two_spaces_are_never_read_at_once_whatever_pages_follow_them() {
    let server = Server::default();
    server.answer("a", Pods::Statuses(vec!["Error"]));
    server.answer("b", Pods::Statuses(vec!["Error"]));
    let script = server.script(|line| line.starts_with("GET /api/v1/namespaces/a/"));
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = core(&testing::kubeconfig(&[], None), data.path(), &script).await;
    for context in ["kind-a", "kind-b"] {
        core.space_open(context).await.unwrap();
        core.cluster_version(context).await.unwrap();
    }
    let arrived = |namespace: &str| {
        let path = format!("GET /api/v1/namespaces/{namespace}{PODS}");
        script.lines().contains(&path)
    };
    let main = windows.open("main");
    let mut both = follow(
        &core,
        &main,
        query(None, &[("kind-a", "a"), ("kind-b", "b")]),
    )
    .await;
    testing::until("the read of a arrives", || arrived("a")).await;
    let second = windows.open("second");
    let mut b = follow(&core, &second, query(None, &[("kind-b", "b")])).await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(!arrived("b"), "b waits for a's read");

    script.release();
    assert_eq!(testing::next(&mut b).await, [counted("kind-b", 1)]);
    assert_eq!(
        testing::next(&mut both).await,
        [counted("kind-a", 1), counted("kind-b", 1)]
    );
    assert_eq!(server.of("b").len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_cluster_that_does_not_answer_holds_up_no_other_count_as_the_page_follows_anew() {
    let server = Server::default();
    server.answer("b", Pods::Statuses(vec!["Error"]));
    let script = server.script(|line| line.starts_with("GET /api/v1/namespaces/a/"));
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = core(&testing::kubeconfig(&[], None), data.path(), &script).await;
    for context in ["kind-a", "kind-b"] {
        core.space_open(context).await.unwrap();
        core.cluster_version(context).await.unwrap();
    }
    let main = windows.open("main");
    let spaces = [("kind-a", "a"), ("kind-b", "b")];
    for _ in 0..30 {
        let _sent = follow(&core, &main, query(None, &spaces)).await;
        tokio::time::sleep(Duration::from_secs(11)).await;
    }
    assert_eq!(server.of("b").len(), 5, "once a minute, from the second on");
}

#[tokio::test(start_paused = true)]
async fn a_401_stops_a_space_until_it_is_active_again_and_a_403_stops_it_for_its_clients() {
    let server = Server::default();
    server.answer("a", Pods::Refused(401));
    server.answer("b", Pods::Refused(403));
    let script = server.script(|_| false);
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = core(&testing::kubeconfig(&[], None), data.path(), &script).await;
    for context in ["kind-a", "kind-b"] {
        core.space_open(context).await.unwrap();
        core.cluster_version(context).await.unwrap();
    }
    let spaces = [("kind-a", "a"), ("kind-b", "b")];
    let main = windows.open("main");
    let mut sent = follow(&core, &main, query(None, &spaces)).await;
    let first = testing::next(&mut sent).await;
    assert_eq!(
        failed(&first, "kind-a"),
        Some((ErrorCode::ServerUnauthorized, TroubleUntil::Opened))
    );
    assert_eq!(
        failed(&first, "kind-b"),
        Some((ErrorCode::ServerForbidden, TroubleUntil::NewClients))
    );

    server.answer("a", Pods::Statuses(vec!["Error"]));
    server.answer("b", Pods::Statuses(vec!["Error"]));
    tokio::time::sleep(Duration::from_secs(180)).await;
    assert_eq!(server.of("a").len(), 1);
    assert_eq!(server.of("b").len(), 1);

    let mut sent = follow(&core, &main, query(Some("kind-a"), &spaces)).await;
    let held = testing::next(&mut sent).await;
    assert_eq!(
        failed(&held, "kind-a"),
        Some((ErrorCode::ServerUnauthorized, TroubleUntil::NextRead))
    );
    assert_eq!(
        failed(&held, "kind-b"),
        Some((ErrorCode::ServerForbidden, TroubleUntil::NewClients))
    );
    let read = testing::next(&mut sent).await;
    assert_eq!(read[0], counted("kind-a", 1));
    assert_eq!(code(&read, "kind-b"), Some(ErrorCode::ServerForbidden));
    let mut sent = follow(&core, &main, query(Some("kind-b"), &spaces)).await;
    testing::next(&mut sent).await;
    tokio::time::sleep(Duration::from_secs(180)).await;
    assert_eq!(
        server.of("b").len(),
        1,
        "a 403 holds while the clients last"
    );
}

#[tokio::test(start_paused = true)]
async fn the_active_space_is_read_again_a_minute_after_a_401() {
    let server = Server::default();
    server.answer("a", Pods::Refused(401));
    let script = server.script(|_| false);
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = core(&testing::kubeconfig(&[], None), data.path(), &script).await;
    core.space_open("kind-a").await.unwrap();
    core.cluster_version("kind-a").await.unwrap();
    let main = windows.open("main");
    let mut sent = follow(&core, &main, query(Some("kind-a"), &[("kind-a", "a")])).await;
    let first = testing::next(&mut sent).await;
    assert_eq!(
        failed(&first, "kind-a"),
        Some((ErrorCode::ServerUnauthorized, TroubleUntil::NextRead))
    );

    server.answer("a", Pods::Statuses(vec!["Error"]));
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(testing::next(&mut sent).await, [counted("kind-a", 1)]);
    let reads = server.of("a");
    assert_eq!(reads.len(), 2);
    assert!(reads[1] - reads[0] >= Duration::from_secs(60));
}

#[tokio::test(start_paused = true)]
async fn a_space_opened_while_the_round_reads_is_worded_for_the_active_space_before_the_round_ends()
{
    let server = Server::default();
    server.answer("a", Pods::Refused(401));
    server.answer("b", Pods::Statuses(vec!["Error"]));
    let reading = Arc::new(AtomicBool::new(false));
    let script = server.script({
        let reading = Arc::clone(&reading);
        move |line| reading.load(Ordering::SeqCst) && line.starts_with("GET /api/v1/namespaces/b/")
    });
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = core(&testing::kubeconfig(&[], None), data.path(), &script).await;
    for context in ["kind-a", "kind-b"] {
        core.space_open(context).await.unwrap();
        core.cluster_version(context).await.unwrap();
    }
    let spaces = [("kind-a", "a"), ("kind-b", "b")];
    let main = windows.open("main");
    let mut sent = follow(&core, &main, query(None, &spaces)).await;
    let first = testing::next(&mut sent).await;
    assert_eq!(
        failed(&first, "kind-a"),
        Some((ErrorCode::ServerUnauthorized, TroubleUntil::Opened))
    );

    windows.end("main");
    reading.store(true, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(61)).await;
    server.answer("a", Pods::Statuses(vec!["Error"]));
    let second = windows.open("second");
    let mut sent = follow(&core, &second, query(Some("kind-a"), &spaces)).await;
    let at_once = testing::next(&mut sent).await;
    assert_eq!(
        failed(&at_once, "kind-a"),
        Some((ErrorCode::ServerUnauthorized, TroubleUntil::NextRead)),
        "opened, its stop no longer holds"
    );
    assert_eq!(at_once[1], counted("kind-b", 1));

    script.release();
    assert_eq!(
        testing::next(&mut sent).await,
        [counted("kind-a", 1), counted("kind-b", 1)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_namespace_whose_pods_are_refused_is_named_and_the_others_are_counted_each_minute() {
    let server = Server::default();
    server.answer("a", Pods::Statuses(vec!["Error", "Running"]));
    server.answer("b", Pods::Refused(403));
    server.answer("c", Pods::Statuses(vec!["CrashLoopBackOff"]));
    let script = server.script(|_| false);
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = core(&testing::kubeconfig(&[], None), data.path(), &script).await;
    core.space_open("kind-a").await.unwrap();
    core.cluster_version("kind-a").await.unwrap();
    let main = windows.open("main");
    let scope = |namespaces: &[&str]| TroubleQuery {
        active: None,
        spaces: vec![SpaceScope {
            space: "kind-a".to_owned(),
            namespaces: namespaces.iter().map(|name| (*name).to_owned()).collect(),
        }],
    };
    let mut sent = follow(&core, &main, scope(&["a", "b", "c"])).await;
    assert_eq!(
        testing::next(&mut sent).await,
        [SpaceTrouble {
            space: "kind-a".to_owned(),
            trouble: Trouble::Counted {
                failing: 2,
                refused: vec!["b".to_owned()],
            },
        }]
    );

    server.answer("b", Pods::Statuses(vec!["Error"]));
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(testing::next(&mut sent).await, [counted("kind-a", 3)]);
    assert_eq!(server.of("b").len(), 2, "a namespace refused stops nothing");

    server.answer("a", Pods::Refused(403));
    server.answer("b", Pods::Refused(403));
    server.answer("c", Pods::Refused(403));
    tokio::time::sleep(Duration::from_secs(61)).await;
    let refused = testing::next(&mut sent).await;
    assert_eq!(code(&refused, "kind-a"), Some(ErrorCode::ServerForbidden));
    server.answer("a", Pods::Statuses(vec!["Error"]));
    tokio::time::sleep(Duration::from_secs(180)).await;
    assert_eq!(
        server.of("a").len(),
        3,
        "every namespace refused stops it while the clients last"
    );
}

#[tokio::test]
async fn a_count_runs_no_credential_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("plugin");
    std::fs::write(
        &plugin,
        format!(
            "#!/bin/sh\necho run >> '{}'\nprintf '{{\"apiVersion\":\"client.authentication.k8s.io/v1\",\"kind\":\"ExecCredential\",\"status\":{{\"token\":\"t\",\"expirationTimestamp\":\"2020-01-01T00:00:00Z\"}}}}'\n",
            dir.path().join("runs").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&plugin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let runs = || {
        std::fs::read_to_string(dir.path().join("runs"))
            .map(|runs| runs.lines().count())
            .unwrap_or(0)
    };
    let server = Server::default();
    server.answer("a", Pods::Statuses(vec!["Error"]));
    let script = server.script(|_| false);
    let data = tempfile::tempdir().unwrap();
    let kubeconfig = testing::kubeconfig(&[], Some(&plugin));
    let (core, windows) = core(&kubeconfig, data.path(), &script).await;
    core.space_open("kind-p").await.unwrap();
    let review = core.review().await;
    core.trust_plugins(vec![review.plugins[0].plugin.digest.clone()])
        .unwrap();
    windows.focus("main", true);
    core.cluster_version("kind-p").await.unwrap();
    assert_eq!(runs(), 1);

    let main = windows.open("main");
    let mut sent = follow(&core, &main, query(Some("kind-p"), &[("kind-p", "a")])).await;
    let troubles = testing::next(&mut sent).await;
    assert_eq!(
        code(&troubles, "kind-p"),
        Some(ErrorCode::CredentialsNotKept)
    );
    let of_kinds = CountKinds {
        space: "kind-p".to_owned(),
        namespaces: vec!["a".to_owned()],
        kinds: vec![CountedKind {
            gvr: Gvr {
                group: String::new(),
                version: "v1".to_owned(),
                resource: "pods".to_owned(),
            },
            namespaced: true,
        }],
    };
    assert_eq!(
        core.kinds_count(of_kinds).await.unwrap(),
        [KindCount::Unknown]
    );
    assert_eq!(runs(), 1, "the expired credential is not got again");
    assert!(server.reads().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_space_naming_more_than_thirty_namespaces_is_not_read_and_says_how_many() {
    let server = Server::default();
    let script = server.script(|_| false);
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = core(&testing::kubeconfig(&[], None), data.path(), &script).await;
    core.space_open("kind-a").await.unwrap();
    core.cluster_version("kind-a").await.unwrap();
    let main = windows.open("main");
    let named = |count: usize| TroubleQuery {
        active: None,
        spaces: vec![SpaceScope {
            space: "kind-a".to_owned(),
            namespaces: (0..count).map(|at| format!("ns-{at:02}")).collect(),
        }],
    };
    let mut sent = follow(&core, &main, named(31)).await;
    assert_eq!(
        testing::next(&mut sent).await,
        [SpaceTrouble {
            space: "kind-a".to_owned(),
            trouble: Trouble::TooManyNamespaces {
                namespaces: 31,
                limit: 30,
                allowed: false,
            },
        }]
    );
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert!(server.reads().is_empty(), "none of the 31 was read");
}

#[tokio::test(start_paused = true)]
async fn a_space_of_all_namespaces_refused_cluster_wide_is_counted_by_the_namespaces_the_hub_resolved()
 {
    let cluster = testing::Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    fake.state().forbidden.insert("/api/v1/pods".to_owned());
    for name in ["a", "b", "c"] {
        fake.add("namespaces", None, name);
        fake.put(
            "",
            "pods",
            Some(name),
            json!({
                "apiVersion": "v1",
                "kind": "Pod",
                "metadata": { "name": "p", "namespace": name, "uid": format!("uid-{name}") },
                "status": { "printed": "Error" },
            }),
        );
    }
    for name in ["a", "b"] {
        fake.allow(Some(name), "list", "pods");
    }
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = cluster
        .core(&testing::kubeconfig(&[], None), data.path())
        .await;
    core.space_open("kind-a").await.unwrap();
    core.cluster_version("kind-a").await.unwrap();
    let main = windows.open("main");
    let everywhere = TroubleQuery {
        active: None,
        spaces: vec![SpaceScope {
            space: "kind-a".to_owned(),
            namespaces: Vec::new(),
        }],
    };
    let mut sent = follow(&core, &main, everywhere).await;
    let refused = testing::next(&mut sent).await;
    assert_eq!(code(&refused, "kind-a"), Some(ErrorCode::ServerForbidden));

    let list = core
        .hub()
        .rows(Query {
            context: "kind-a".to_owned(),
            resource: twigo_kinds::PODS.resource(),
            format: RowFormat::Table,
            namespaces: Vec::new(),
            selectors: Selectors::default(),
        })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(testing::next(&mut sent).await, [counted("kind-a", 2)]);
    drop(list);
}

fn pods(fake: &Fake, namespace: &str, statuses: &[&str]) {
    for (at, status) in statuses.iter().enumerate() {
        fake.put(
            "",
            "pods",
            Some(namespace),
            json!({
                "apiVersion": "v1",
                "kind": "Pod",
                "metadata": { "name": format!("p{at}"), "namespace": namespace, "uid": format!("uid-{namespace}-{at}") },
                "status": { "printed": status },
            }),
        );
    }
}

fn pods_in(context: &str, namespaces: &[&str]) -> Query {
    Query {
        context: context.to_owned(),
        resource: twigo_kinds::PODS.resource(),
        format: RowFormat::Table,
        namespaces: namespaces.iter().map(|name| (*name).to_owned()).collect(),
        selectors: Selectors::default(),
    }
}

fn reads(fake: &Fake) -> Vec<String> {
    fake.state()
        .requests
        .iter()
        .map(|(_, uri)| uri.clone())
        .filter(|uri| uri.contains("includeObject=None"))
        .collect()
}

fn scoped(spaces: &[(&str, &[&str])]) -> TroubleQuery {
    TroubleQuery {
        active: None,
        spaces: spaces
            .iter()
            .map(|(space, namespaces)| SpaceScope {
                space: (*space).to_owned(),
                namespaces: namespaces.iter().map(|name| (*name).to_owned()).collect(),
            })
            .collect(),
    }
}

async fn connected(cluster: &testing::Cluster, data: &Path) -> (Started, Windows) {
    let (core, windows) = cluster.core(&testing::kubeconfig(&[], None), data).await;
    for context in ["kind-a", "kind-b"] {
        core.space_open(context).await.unwrap();
        core.cluster_version(context).await.unwrap();
    }
    (core, windows)
}

#[tokio::test(start_paused = true)]
async fn a_space_whose_pods_the_hub_holds_listed_is_counted_from_them_as_a_read_counts_them() {
    let cluster = testing::Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    pods(
        fake,
        "a",
        &["CrashLoopBackOff", "Running", "Error", "Pending"],
    );
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = connected(&cluster, data.path()).await;
    let mut list = core.hub().rows(pods_in("kind-a", &["a"])).await.unwrap();
    list.whole().await.unwrap();

    let main = windows.open("main");
    let spaces = [("kind-a", "a"), ("kind-b", "a")];
    let mut sent = follow(&core, &main, query(Some("kind-a"), &spaces)).await;
    assert_eq!(
        testing::next(&mut sent).await,
        [counted("kind-a", 2), counted("kind-b", 2)]
    );
    assert_eq!(
        reads(fake),
        ["/api/v1/namespaces/a/pods?includeObject=None&limit=500"],
        "only kind-b's pods are read"
    );
}

#[tokio::test(start_paused = true)]
async fn a_space_whose_pods_the_hub_holds_but_has_not_listed_is_read() {
    let cluster = testing::Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    pods(fake, "a", &["Error", "Running"]);
    fake.state().hold_initial = true;
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = connected(&cluster, data.path()).await;
    let list = core.hub().rows(pods_in("kind-a", &["a"])).await.unwrap();
    testing::until("the list of a's pods is held", || fake.watching() == 1).await;
    fake.stream_initial();
    testing::until("its rows come", || !list.items().is_empty()).await;
    assert!(!list.listed());

    let main = windows.open("main");
    let mut sent = follow(&core, &main, query(Some("kind-a"), &[("kind-a", "a")])).await;
    assert_eq!(testing::next(&mut sent).await, [counted("kind-a", 1)]);
    assert_eq!(reads(fake).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_space_of_several_namespaces_reads_only_those_whose_pods_the_hub_does_not_hold() {
    let cluster = testing::Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    pods(fake, "a", &["Error", "Running"]);
    pods(fake, "b", &["ImagePullBackOff", "Error"]);
    pods(fake, "c", &["CrashLoopBackOff", "Completed"]);
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = connected(&cluster, data.path()).await;
    let mut list = core
        .hub()
        .rows(pods_in("kind-a", &["a", "c"]))
        .await
        .unwrap();
    list.whole().await.unwrap();

    let main = windows.open("main");
    let mut sent = follow(&core, &main, scoped(&[("kind-a", &["a", "b", "c"])])).await;
    assert_eq!(testing::next(&mut sent).await, [counted("kind-a", 4)]);
    assert_eq!(
        reads(fake),
        ["/api/v1/namespaces/b/pods?includeObject=None&limit=500"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_cluster_wide_upstream_the_hub_holds_counts_a_space_of_every_namespace_and_one_of_a_named_namespace()
 {
    let cluster = testing::Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    fake.allow(None, "list", "pods");
    pods(fake, "a", &["Error", "Running"]);
    pods(fake, "b", &["ImagePullBackOff", "Error"]);
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = connected(&cluster, data.path()).await;
    let mut lists = Vec::new();
    for context in ["kind-a", "kind-b"] {
        let mut list = core.hub().rows(pods_in(context, &[])).await.unwrap();
        list.whole().await.unwrap();
        lists.push(list);
    }

    let main = windows.open("main");
    let mut sent = follow(&core, &main, scoped(&[("kind-a", &[]), ("kind-b", &["b"])])).await;
    assert_eq!(
        testing::next(&mut sent).await,
        [counted("kind-a", 3), counted("kind-b", 2)]
    );
    assert!(reads(fake).is_empty(), "{:?}", reads(fake));
}

#[tokio::test(start_paused = true)]
async fn a_count_from_the_hub_keeps_no_upstream_past_its_linger() {
    let cluster = testing::Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    pods(fake, "a", &["Error"]);
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = connected(&cluster, data.path()).await;
    let mut list = core.hub().rows(pods_in("kind-a", &["a"])).await.unwrap();
    list.whole().await.unwrap();
    drop(list);
    tokio::time::sleep(Duration::from_secs(30)).await;

    let main = windows.open("main");
    let mut sent = follow(&core, &main, query(Some("kind-a"), &[("kind-a", "a")])).await;
    assert_eq!(testing::next(&mut sent).await, [counted("kind-a", 1)]);
    assert!(
        reads(fake).is_empty(),
        "counted from the lingering upstream"
    );

    tokio::time::sleep(Duration::from_secs(31)).await;
    assert_eq!(core.hub().upstreams("pods"), 0);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(reads(fake).len(), 1, "read once nothing holds them");
    assert_eq!(core.hub().upstreams("pods"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_space_stopped_by_a_403_is_counted_from_the_hub_where_it_holds_the_whole_scope_and_stays_stopped_where_it_holds_a_part()
 {
    let cluster = testing::Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    pods(fake, "a", &["Error"]);
    pods(fake, "b", &["Error"]);
    for name in ["a", "b"] {
        fake.state()
            .forbidden
            .insert(format!("/api/v1/namespaces/{name}/pods"));
    }
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = connected(&cluster, data.path()).await;
    let main = windows.open("main");
    let spaces = scoped(&[("kind-a", &["a"]), ("kind-b", &["a", "b"])]);
    let mut sent = follow(&core, &main, spaces).await;
    let refused = testing::next(&mut sent).await;
    for space in ["kind-a", "kind-b"] {
        assert_eq!(
            failed(&refused, space),
            Some((ErrorCode::ServerForbidden, TroubleUntil::NewClients))
        );
    }
    assert_eq!(reads(fake).len(), 3);

    fake.state().forbidden.remove("/api/v1/namespaces/a/pods");
    let mut lists = Vec::new();
    for context in ["kind-a", "kind-b"] {
        let mut list = core.hub().rows(pods_in(context, &["a"])).await.unwrap();
        list.whole().await.unwrap();
        lists.push(list);
    }
    tokio::time::sleep(Duration::from_secs(61)).await;
    let counted_now = testing::next(&mut sent).await;
    assert_eq!(counted_now[0], counted("kind-a", 1));
    assert_eq!(
        failed(&counted_now, "kind-b"),
        Some((ErrorCode::ServerForbidden, TroubleUntil::NewClients))
    );
    assert_eq!(reads(fake).len(), 3, "{:?}", reads(fake));
}

#[tokio::test(start_paused = true)]
async fn an_upstream_that_is_stale_is_read_and_not_counted_from() {
    let cluster = testing::Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    pods(fake, "a", &["Error"]);
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = connected(&cluster, data.path()).await;
    let mut list = core.hub().rows(pods_in("kind-a", &["a"])).await.unwrap();
    list.whole().await.unwrap();
    fake.state().watch_fails = true;
    fake.end_watches();
    testing::until("the upstream is stale", || {
        matches!(list.state(), ViewState::Stale { .. })
    })
    .await;
    pods(fake, "a", &["Error", "Error"]);

    let main = windows.open("main");
    let spaces = [("kind-a", "a"), ("kind-b", "a")];
    let mut sent = follow(&core, &main, query(Some("kind-a"), &spaces)).await;
    assert_eq!(
        testing::next(&mut sent).await,
        [counted("kind-a", 2), counted("kind-b", 2)]
    );
    assert_eq!(reads(fake).len(), 2, "{:?}", reads(fake));
}

#[tokio::test(start_paused = true)]
async fn an_upstream_that_is_relisting_is_read_and_not_counted_from() {
    let cluster = testing::Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    pods(fake, "a", &["Error"]);
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = connected(&cluster, data.path()).await;
    let mut list = core.hub().rows(pods_in("kind-a", &["a"])).await.unwrap();
    list.whole().await.unwrap();
    fake.end_watches();
    pods(fake, "a", &["Error", "Error"]);
    fake.state().hold_initial = true;
    fake.compact();
    testing::until("the upstream relists", || {
        list.state() == ViewState::Relisting
    })
    .await;

    let main = windows.open("main");
    let spaces = [("kind-a", "a"), ("kind-b", "a")];
    let mut sent = follow(&core, &main, query(Some("kind-a"), &spaces)).await;
    assert_eq!(
        testing::next(&mut sent).await,
        [counted("kind-a", 2), counted("kind-b", 2)]
    );
    assert_eq!(reads(fake).len(), 2, "{:?}", reads(fake));
}

#[tokio::test(start_paused = true)]
async fn an_upstream_refused_after_it_listed_is_read_and_not_counted_from() {
    let cluster = testing::Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    pods(fake, "a", &["Error"]);
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = connected(&cluster, data.path()).await;
    let mut list = core.hub().rows(pods_in("kind-a", &["a"])).await.unwrap();
    list.whole().await.unwrap();
    fake.state()
        .forbidden
        .insert("/api/v1/namespaces/a/pods".to_owned());
    fake.end_watches();
    testing::until("the upstream is refused", || {
        matches!(list.state(), ViewState::Forbidden { .. })
    })
    .await;
    assert!(list.listed());

    let main = windows.open("main");
    let mut sent = follow(&core, &main, query(Some("kind-a"), &[("kind-a", "a")])).await;
    assert_eq!(
        failed(&testing::next(&mut sent).await, "kind-a"),
        Some((ErrorCode::ServerForbidden, TroubleUntil::NewClients))
    );
    assert_eq!(reads(fake).len(), 1, "{:?}", reads(fake));
}

#[tokio::test(start_paused = true)]
async fn a_space_counted_out_of_its_stop_by_the_hub_is_read_once_the_hub_lets_go() {
    let cluster = testing::Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    pods(fake, "a", &["Error"]);
    fake.state()
        .forbidden
        .insert("/api/v1/namespaces/a/pods".to_owned());
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = connected(&cluster, data.path()).await;
    let main = windows.open("main");
    let mut sent = follow(&core, &main, scoped(&[("kind-a", &["a"])])).await;
    assert_eq!(
        failed(&testing::next(&mut sent).await, "kind-a"),
        Some((ErrorCode::ServerForbidden, TroubleUntil::NewClients))
    );
    assert_eq!(reads(fake).len(), 1);

    fake.state().forbidden.remove("/api/v1/namespaces/a/pods");
    let mut list = core.hub().rows(pods_in("kind-a", &["a"])).await.unwrap();
    list.whole().await.unwrap();
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(testing::next(&mut sent).await, [counted("kind-a", 1)]);
    assert_eq!(reads(fake).len(), 1);

    drop(list);
    pods(fake, "a", &["Running"]);
    tokio::time::sleep(Duration::from_secs(200)).await;
    assert_eq!(core.hub().upstreams("pods"), 0);
    assert_eq!(testing::next(&mut sent).await, [counted("kind-a", 0)]);
    assert!(reads(fake).len() >= 2, "{:?}", reads(fake));
}

#[tokio::test(start_paused = true)]
async fn a_403_in_every_part_the_hub_does_not_hold_names_them_beside_its_count_and_stops_nothing() {
    let cluster = testing::Cluster::default();
    let fake = &cluster.fake;
    fake.print_pods();
    pods(fake, "a", &["Error"]);
    pods(fake, "b", &["Error"]);
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = connected(&cluster, data.path()).await;
    let mut list = core.hub().rows(pods_in("kind-a", &["a"])).await.unwrap();
    list.whole().await.unwrap();
    fake.state()
        .forbidden
        .insert("/api/v1/namespaces/b/pods".to_owned());

    let main = windows.open("main");
    let mut sent = follow(&core, &main, scoped(&[("kind-a", &["a", "b"])])).await;
    assert_eq!(
        testing::next(&mut sent).await,
        [SpaceTrouble {
            space: "kind-a".to_owned(),
            trouble: Trouble::Counted {
                failing: 1,
                refused: vec!["b".to_owned()],
            },
        }]
    );
    assert_eq!(reads(fake).len(), 1);
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(reads(fake).len(), 2, "{:?}", reads(fake));
}

#[tokio::test(start_paused = true)]
async fn a_round_that_finds_what_the_immediate_answer_said_sends_nothing() {
    let server = Server::default();
    server.answer("a", Pods::Statuses(vec!["Error"]));
    server.answer("b", Pods::Statuses(vec!["Error"]));
    let script = server.script(|_| false);
    let data = tempfile::tempdir().unwrap();
    let (core, windows) = core(&testing::kubeconfig(&[], None), data.path(), &script).await;
    for context in ["kind-a", "kind-b"] {
        core.space_open(context).await.unwrap();
        core.cluster_version(context).await.unwrap();
    }
    let spaces = [("kind-a", "a"), ("kind-b", "b")];
    let main = windows.open("main");
    let mut sent = follow(&core, &main, query(Some("kind-a"), &spaces)).await;
    testing::next(&mut sent).await;

    let mut sent = follow(&core, &main, query(Some("kind-b"), &spaces)).await;
    assert_eq!(
        testing::next(&mut sent).await,
        [counted("kind-a", 1), counted("kind-b", 1)]
    );
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(sent.try_recv().is_err());
    assert_eq!(server.of("a").len(), 1);
}
