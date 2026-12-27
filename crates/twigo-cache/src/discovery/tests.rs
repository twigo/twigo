use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::{Instant, sleep, timeout};
use twigo_ipc::{Discovered, ErrorCode, ErrorKind, IpcError};
use twigo_kube::client::{Budgets, Clients};
use twigo_kube::discovery::Cache;
use twigo_kube::errors::Class;
use twigo_kube::kubeconfig::Fingerprint;

use super::*;
use crate::cluster::REFUSED_FOR;
use crate::fake::{Fake, Group, fingerprint};
use crate::hub::{Connect, ConnectError};

const CRDS: &str = "/apis/apiextensions.k8s.io/v1/customresourcedefinitions";
const APISERVICES: &str = "/apis/apiregistration.k8s.io/v1/apiservices";

fn fake() -> Fake {
    let fake = Fake::default();
    fake.state().serve("", "namespaces", "Namespace");
    fake
}

async fn follower(fake: &Fake, cache: &Path) -> Follower {
    over(fake.hub(Budgets::default()).0, cache).await
}

async fn over(hub: Hub, cache: &Path) -> Follower {
    edited_over(hub, cache, watch::channel(None).1).await
}

async fn edited_over(
    hub: Hub,
    cache: &Path,
    entry: watch::Receiver<Option<Fingerprint>>,
) -> Follower {
    Follower::new(
        hub,
        Arc::new(Cache::new(cache)),
        "kind-test".to_owned(),
        entry,
    )
    .await
}

async fn next(follower: &mut Follower) -> Discovered {
    let answered = async {
        loop {
            match follower.next().await {
                Discovered::Pending { .. } => {}
                answer => return answer,
            }
        }
    };
    timeout(Duration::from_secs(600), answered)
        .await
        .expect("discovery within ten minutes")
}

fn names(discovered: &Discovered) -> Vec<&str> {
    match discovered {
        Discovered::Ready { resources, .. } => resources
            .iter()
            .map(|resource| resource.gvr.resource.as_str())
            .collect(),
        Discovered::Failed { error } => panic!("discovery failed: {error:?}"),
        Discovered::Pending { cluster } => panic!("discovery pending on {cluster}"),
    }
}

fn failure(discovered: &Discovered) -> ErrorKind {
    match discovered {
        Discovered::Failed { error } => error.kind,
        Discovered::Ready { resources, .. } => panic!("discovery answered {resources:?}"),
        Discovered::Pending { cluster } => panic!("discovery pending on {cluster}"),
    }
}

fn asked(fake: &Fake, path: &str) -> usize {
    fake.state()
        .requests
        .iter()
        .filter(|(_, request)| request == path)
        .count()
}

#[tokio::test(start_paused = true)]
async fn a_second_start_revalidates_the_cached_discovery_with_304() {
    let fake = fake();
    fake.state().serve("example.com", "widgets", "Widget");
    let cache = tempfile::tempdir().unwrap();
    let mut first = follower(&fake, cache.path()).await;
    assert_eq!(names(&next(&mut first).await), ["namespaces", "widgets"]);
    assert_eq!(fake.state().not_modified, 0);
    drop(first);

    let mut second = follower(&fake, cache.path()).await;
    assert_eq!(names(&next(&mut second).await), ["namespaces", "widgets"]);
    assert_eq!(fake.state().not_modified, 2);
}

#[tokio::test(start_paused = true)]
async fn a_server_that_is_down_as_the_api_server_starts_keeps_the_kinds_it_was_known_by() {
    let fake = fake();
    fake.state().serve("example.com", "widgets", "Widget");
    let cache = tempfile::tempdir().unwrap();
    let mut before = follower(&fake, cache.path()).await;
    assert_eq!(names(&next(&mut before).await), ["namespaces", "widgets"]);
    drop(before);

    let unheard = |version: &str| Group {
        version: version.to_owned(),
        stale: true,
        resources: Vec::new(),
        verbs: Vec::new(),
    };
    fake.state()
        .served
        .insert("example.com".to_owned(), unheard("v1"));
    for _ in 0..2 {
        let mut after = follower(&fake, cache.path()).await;
        assert_eq!(names(&next(&mut after).await), ["namespaces", "widgets"]);
    }

    fake.state().served.remove("example.com");
    let mut gone = follower(&fake, cache.path()).await;
    assert_eq!(names(&next(&mut gone).await), ["namespaces"]);
}

#[tokio::test(start_paused = true)]
async fn a_cache_that_cannot_be_read_or_written_is_logged_by_the_servers_url_alone() {
    let fake = fake();
    let home = tempfile::tempdir().unwrap();
    let cache = home.path().join("a-file");
    std::fs::write(&cache, "").unwrap();
    let clients = fake.clients_reaching(
        Budgets::default(),
        "https://10.0.0.1:6443/ as api.internal trusting 0123456789abcdef0123456789abcdef",
    );
    let current = Arc::new(Mutex::new(Ok(clients)));
    let events = twigo_log::capture();
    let mut follower = over(Hub::new(swapping(&current)), &cache).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);

    let lines = events.lines();
    for message in [
        "could not read the cached discovery",
        "could not cache the discovery",
    ] {
        let line = lines
            .iter()
            .find(|line| line["fields"]["message"] == message)
            .unwrap_or_else(|| panic!("{message} in {lines:?}"));
        assert_eq!(line["fields"]["server"], "https://10.0.0.1:6443/", "{line}");
        assert!(line["fields"].get("cluster").is_none(), "{line}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_crd_shows_once_its_changes_settle() {
    let fake = fake();
    let cache = tempfile::tempdir().unwrap();
    let mut follower = follower(&fake, cache.path()).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);

    let start = Instant::now();
    fake.add_to(
        "apiextensions.k8s.io",
        "customresourcedefinitions",
        None,
        "gadgets.example.com",
    );
    fake.state().serve("example.com", "gadgets", "Gadget");
    assert_eq!(names(&next(&mut follower).await), ["namespaces", "gadgets"]);
    assert_eq!(start.elapsed(), SETTLE);
}

#[tokio::test(start_paused = true)]
async fn discovery_that_lags_its_crd_comes_with_a_recheck() {
    let fake = fake();
    let cache = tempfile::tempdir().unwrap();
    let mut follower = follower(&fake, cache.path()).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);

    let start = Instant::now();
    fake.add_to(
        "apiregistration.k8s.io",
        "apiservices",
        None,
        "v1.example.com",
    );
    tokio::spawn({
        let fake = fake.clone();
        async move {
            sleep(Duration::from_secs(1)).await;
            fake.state().serve("example.com", "gadgets", "Gadget");
        }
    });
    assert_eq!(names(&next(&mut follower).await), ["namespaces", "gadgets"]);
    assert_eq!(start.elapsed(), RECHECKS[0]);
}

#[tokio::test(start_paused = true)]
async fn one_who_may_not_list_crds_or_apiservices_polls_every_minute() {
    let fake = fake();
    fake.state()
        .forbidden
        .extend([CRDS, APISERVICES].map(str::to_owned));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = follower(&fake, cache.path()).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);

    let start = Instant::now();
    fake.state().serve("example.com", "gadgets", "Gadget");
    assert_eq!(names(&next(&mut follower).await), ["namespaces", "gadgets"]);
    assert_eq!(start.elapsed(), POLL);
}

#[tokio::test(start_paused = true)]
async fn a_failed_discovery_tries_again_after_the_longest_backoff() {
    let fake = fake();
    fake.state()
        .forbidden
        .extend(["/apis", CRDS, APISERVICES].map(str::to_owned));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = follower(&fake, cache.path()).await;
    assert_eq!(failure(&next(&mut follower).await), ErrorKind::Forbidden);

    let start = Instant::now();
    fake.state().forbidden.remove("/apis");
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);
    assert_eq!(start.elapsed(), RETRY_WITHIN);
}

#[tokio::test(start_paused = true)]
async fn discovery_whose_credential_failed_goes_on_once_the_cluster_takes_one() {
    fn fail(fake: &Fake, kind: ErrorKind, fails: bool) {
        let mut state = fake.state();
        if kind == ErrorKind::Timeout {
            state.plugin_timed_out = fails;
        } else {
            state.unauthorized = fails.then(|| "/apis".to_owned()).into_iter().collect();
        }
    }
    for kind in [ErrorKind::Unauthorized, ErrorKind::Timeout] {
        let fake = fake();
        fail(&fake, kind, true);
        let cache = tempfile::tempdir().unwrap();
        let mut follower = follower(&fake, cache.path()).await;
        assert_eq!(failure(&next(&mut follower).await), kind);
        assert!(
            timeout(Duration::from_secs(600), follower.next())
                .await
                .is_err(),
            "it says the failure once"
        );

        fail(&fake, kind, false);
        let start = Instant::now();
        assert_eq!(names(&next(&mut follower).await), ["namespaces"]);
        let most = 2 * REFUSED_FOR;
        assert!(start.elapsed() <= most, "{kind:?} {:?}", start.elapsed());
    }
}

#[tokio::test(start_paused = true)]
async fn a_server_out_of_reach_says_nothing_of_the_credential_it_rejected() {
    let fake = fake();
    fake.state().unauthorized.insert("/apis".to_owned());
    let (hub, clients) = fake.hub(Budgets::default());
    let cache = tempfile::tempdir().unwrap();
    let mut follower = over(hub, cache.path()).await;
    assert_eq!(failure(&next(&mut follower).await), ErrorKind::Unauthorized);

    fake.state().refused = true;
    clients.connections().retire();
    let said = timeout(Duration::from_secs(300), follower.next()).await;
    assert!(said.is_err(), "{said:?}");

    fake.state().refused = false;
    fake.state().unauthorized.clear();
    let start = Instant::now();
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);
    assert!(start.elapsed() <= RETRY_WITHIN, "{:?}", start.elapsed());
}

#[tokio::test(start_paused = true)]
async fn discovery_the_cluster_refuses_once_it_takes_the_credential_says_the_refusal() {
    let fake = fake();
    fake.state().unauthorized.insert("/apis".to_owned());
    let cache = tempfile::tempdir().unwrap();
    let mut follower = follower(&fake, cache.path()).await;
    assert_eq!(failure(&next(&mut follower).await), ErrorKind::Unauthorized);

    fake.state().unauthorized.clear();
    fake.state().forbidden.insert("/apis".to_owned());
    assert_eq!(failure(&next(&mut follower).await), ErrorKind::Forbidden);
}

#[tokio::test(start_paused = true)]
async fn other_clients_say_nothing_of_the_credential_of_those_before() {
    let fake = fake();
    fake.state().unauthorized.insert("/apis".to_owned());
    let current = Arc::new(Mutex::new(Ok(fake.clients(Budgets::default()))));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = over(Hub::new(swapping(&current)), cache.path()).await;
    assert_eq!(failure(&next(&mut follower).await), ErrorKind::Unauthorized);

    fake.state().refused = true;
    rebuild(&current, Ok(fake.clients(Budgets::default())));
    let first = timeout(Duration::from_secs(1), follower.next()).await;
    assert!(matches!(first, Ok(Discovered::Pending { .. })), "{first:?}");
    assert_eq!(failure(&next(&mut follower).await), ErrorKind::Unavailable);
}

#[tokio::test(start_paused = true)]
async fn replaced_clients_ask_again_at_once() {
    let fake = fake();
    let current = Arc::new(Mutex::new(Ok(fake.clients(Budgets::default()))));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = over(Hub::new(swapping(&current)), cache.path()).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);

    let start = Instant::now();
    fake.state().serve("example.com", "gadgets", "Gadget");
    rebuild(&current, Ok(fake.clients(Budgets::default())));
    assert_eq!(names(&next(&mut follower).await), ["namespaces", "gadgets"]);
    assert_eq!(start.elapsed(), Duration::ZERO);

    fake.state().unauthorized.insert("/apis".to_owned());
    rebuild(&current, Ok(fake.clients(Budgets::default())));
    assert!(
        timeout(Duration::from_secs(20), follower.next())
            .await
            .is_err(),
        "a failed credential keeps the resources it knew"
    );
    let start = Instant::now();
    fake.state().unauthorized.clear();
    fake.state().serve("example.com", "widgets", "Widget");
    rebuild(&current, Ok(fake.clients(Budgets::default())));
    assert_eq!(
        names(&next(&mut follower).await),
        ["namespaces", "gadgets", "widgets"]
    );
    assert_eq!(start.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn a_failed_refresh_keeps_the_resources_it_knew() {
    let fake = fake();
    let cache = tempfile::tempdir().unwrap();
    let mut follower = follower(&fake, cache.path()).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);

    let start = Instant::now();
    fake.state().forbidden.insert("/apis".to_owned());
    fake.state().serve("example.com", "gadgets", "Gadget");
    fake.add_to(
        "apiextensions.k8s.io",
        "customresourcedefinitions",
        None,
        "gadgets.example.com",
    );
    tokio::spawn({
        let fake = fake.clone();
        async move {
            sleep(Duration::from_secs(3)).await;
            fake.state().forbidden.clear();
        }
    });
    assert_eq!(names(&next(&mut follower).await), ["namespaces", "gadgets"]);
    assert_eq!(start.elapsed(), RECHECKS[0] + RETRY_WITHIN);
}

#[tokio::test(start_paused = true)]
async fn a_refused_start_fails_rather_than_trust_the_cache() {
    let fake = fake();
    fake.state().serve("example.com", "widgets", "Widget");
    let cache = tempfile::tempdir().unwrap();
    let mut first = follower(&fake, cache.path()).await;
    assert_eq!(names(&next(&mut first).await), ["namespaces", "widgets"]);
    drop(first);

    fake.state().forbidden.insert("/apis".to_owned());
    let mut second = follower(&fake, cache.path()).await;
    assert_eq!(failure(&next(&mut second).await), ErrorKind::Forbidden);
}

#[tokio::test(start_paused = true)]
async fn clients_that_cannot_be_built_fail_rather_than_show_the_last_server() {
    let fake = fake();
    let current = Arc::new(Mutex::new(Ok(fake.clients(Budgets::default()))));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = over(Hub::new(swapping(&current)), cache.path()).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);

    rebuild(
        &current,
        Err(ConnectError::new(
            IpcError::new(ErrorCode::ConnectOther, "no such file: ca.pem".to_owned()),
            Class::Refused,
        )),
    );
    assert_eq!(failure(&next(&mut follower).await), ErrorKind::Unavailable);
}

type Current = Arc<Mutex<Result<Arc<Clients>, ConnectError>>>;

fn swapping(current: &Current) -> Connect {
    let current = Arc::clone(current);
    Arc::new(move |_context| {
        let clients = current.lock().unwrap().clone();
        Box::pin(async move { clients })
    })
}

fn rebuild(current: &Current, next: Result<Arc<Clients>, ConnectError>) {
    let replaced = std::mem::replace(&mut *current.lock().unwrap(), next);
    if let Ok(replaced) = replaced {
        replaced.connections().abandon();
    }
}

#[tokio::test(start_paused = true)]
async fn a_follower_whose_credential_failed_restarts_as_its_kubeconfig_entry_changes() {
    let fake = fake();
    fake.state()
        .unauthorized
        .extend(["/apis", CRDS, APISERVICES].map(str::to_owned));
    let (edit, entry) = watch::channel(Some(fingerprint("https://a.example:6443")));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = edited_over(fake.hub(Budgets::default()).0, cache.path(), entry).await;
    assert_eq!(failure(&next(&mut follower).await), ErrorKind::Unauthorized);

    fake.state().unauthorized.clear();
    let start = Instant::now();
    edit.send_replace(Some(fingerprint("https://b.example:6443")));
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);
    assert_eq!(start.elapsed(), Duration::ZERO);

    let start = Instant::now();
    fake.state().serve("example.com", "gadgets", "Gadget");
    fake.add_to(
        "apiextensions.k8s.io",
        "customresourcedefinitions",
        None,
        "gadgets.example.com",
    );
    assert_eq!(names(&next(&mut follower).await), ["namespaces", "gadgets"]);
    assert!(start.elapsed() <= RECHECKS[1], "{:?}", start.elapsed());
}

#[tokio::test(start_paused = true)]
async fn clients_refused_for_an_untrusted_plugin_come_once_it_is_trusted_and_at_once_when_asked() {
    let fake = fake();
    let current = Arc::new(Mutex::new(Err(untrusted())));
    let (edit, entry) = watch::channel(Some(fingerprint("https://a.example:6443")));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = edited_over(Hub::new(swapping(&current)), cache.path(), entry).await;
    assert_eq!(failure(&next(&mut follower).await), ErrorKind::Unauthorized);

    let start = Instant::now();
    rebuild(&current, Ok(fake.clients(Budgets::default())));
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);
    assert!(start.elapsed() <= RETRY_WITHIN, "{:?}", start.elapsed());

    let edits = || {
        edit.send_replace(Some(fingerprint("https://a.example:6443/other")));
    };
    let retry = follower.retry();
    let asks: [&dyn Fn(); 2] = [&edits, &|| retry.ask()];
    for ask in asks {
        rebuild(&current, Err(untrusted()));
        assert_eq!(failure(&next(&mut follower).await), ErrorKind::Unauthorized);
        let start = Instant::now();
        rebuild(&current, Ok(fake.clients(Budgets::default())));
        ask();
        let named = follower.next().await;
        assert!(matches!(named, Discovered::Pending { .. }), "{named:?}");
        assert_eq!(names(&next(&mut follower).await), ["namespaces"]);
        assert_eq!(start.elapsed(), Duration::ZERO);
    }
}

fn untrusted() -> ConnectError {
    ConnectError::new(
        IpcError::new(
            ErrorCode::CredentialsUntrusted,
            "Twigo runs aws only once you trust it".to_owned(),
        ),
        Class::Credential { unanswered: false },
    )
}

#[tokio::test(start_paused = true)]
async fn a_change_that_lags_keeps_its_rechecks_across_a_restart() {
    let fake = fake();
    let (edit, entry) = watch::channel(Some(fingerprint("https://a.example:6443")));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = edited_over(fake.hub(Budgets::default()).0, cache.path(), entry).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);

    let start = Instant::now();
    fake.add_to(
        "apiextensions.k8s.io",
        "customresourcedefinitions",
        None,
        "gadgets.example.com",
    );
    tokio::spawn({
        let fake = fake.clone();
        async move {
            sleep(Duration::from_millis(300)).await;
            edit.send_replace(Some(fingerprint("https://a.example:6443/kubens")));
            sleep(Duration::from_millis(700)).await;
            fake.state().serve("example.com", "gadgets", "Gadget");
        }
    });
    assert_eq!(names(&next(&mut follower).await), ["namespaces", "gadgets"]);
    assert_eq!(start.elapsed(), RECHECKS[0]);
}

#[tokio::test(start_paused = true)]
async fn a_cluster_recreated_at_the_same_address_shows_nothing_of_the_old_one() {
    let old = fake();
    old.state().serve("example.com", "widgets", "Widget");
    let current = Arc::new(Mutex::new(Ok(old.clients_reaching(
        Budgets::default(),
        "https://192.168.49.2:8443 trusting ca-1",
    ))));
    let (edit, entry) = watch::channel(Some(fingerprint("https://192.168.49.2:8443")));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = edited_over(Hub::new(swapping(&current)), cache.path(), entry).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces", "widgets"]);

    let booting = fake();
    booting.state().unavailable = usize::MAX;
    rebuild(
        &current,
        Ok(booting.clients_reaching(
            Budgets::default(),
            "https://192.168.49.2:8443 trusting ca-2",
        )),
    );
    edit.send_replace(Some(fingerprint("https://192.168.49.2:8443/recreated")));
    assert_eq!(failure(&next(&mut follower).await), ErrorKind::Unavailable);
}

#[tokio::test(start_paused = true)]
async fn a_change_untold_at_a_restart_still_gets_its_rechecks() {
    let fake = fake();
    let (edit, entry) = watch::channel(Some(fingerprint("https://a.example:6443")));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = edited_over(fake.hub(Budgets::default()).0, cache.path(), entry).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);
    assert!(
        timeout(Duration::from_secs(11), follower.next())
            .await
            .is_err()
    );

    let start = Instant::now();
    fake.add_to(
        "apiextensions.k8s.io",
        "customresourcedefinitions",
        None,
        "gadgets.example.com",
    );
    sleep(Duration::from_millis(200)).await;
    edit.send_replace(Some(fingerprint("https://a.example:6443/kubens")));
    tokio::spawn({
        let fake = fake.clone();
        async move {
            sleep(Duration::from_secs(1)).await;
            fake.state().serve("example.com", "gadgets", "Gadget");
        }
    });
    assert_eq!(names(&next(&mut follower).await), ["namespaces", "gadgets"]);
    assert_eq!(start.elapsed(), Duration::from_millis(200) + RECHECKS[0]);
}

#[tokio::test(start_paused = true)]
async fn an_edit_that_keeps_the_cluster_keeps_its_list_through_an_outage() {
    let up = fake();
    up.state().serve("example.com", "widgets", "Widget");
    let cluster = "https://a.example:6443 trusting ca-1";
    let current = Arc::new(Mutex::new(Ok(
        up.clients_reaching(Budgets::default(), cluster)
    )));
    let (edit, entry) = watch::channel(Some(fingerprint("https://a.example:6443")));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = edited_over(Hub::new(swapping(&current)), cache.path(), entry).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces", "widgets"]);

    let down = fake();
    down.state().unavailable = usize::MAX;
    rebuild(
        &current,
        Ok(down.clients_reaching(Budgets::default(), cluster)),
    );
    edit.send_replace(Some(fingerprint("https://a.example:6443/kubens")));
    assert!(
        timeout(Duration::from_secs(60), follower.next())
            .await
            .is_err()
    );
    assert!(asked(&down, "/apis") > 0);
}

#[tokio::test(start_paused = true)]
async fn a_new_follower_rechecks_what_its_predecessor_saw() {
    let fake = fake();
    let (hub, _) = fake.hub(Budgets::default());
    let cache = tempfile::tempdir().unwrap();
    let mut first = over(hub.clone(), cache.path()).await;
    assert_eq!(names(&next(&mut first).await), ["namespaces"]);
    fake.add_to(
        "apiextensions.k8s.io",
        "customresourcedefinitions",
        None,
        "gadgets.example.com",
    );
    assert!(
        timeout(Duration::from_millis(200), first.next())
            .await
            .is_err()
    );
    drop(first);

    let start = Instant::now();
    let mut second = over(hub, cache.path()).await;
    assert_eq!(names(&next(&mut second).await), ["namespaces"]);
    tokio::spawn({
        let fake = fake.clone();
        async move {
            sleep(Duration::from_secs(1)).await;
            fake.state().serve("example.com", "gadgets", "Gadget");
        }
    });
    assert_eq!(names(&next(&mut second).await), ["namespaces", "gadgets"]);
    assert_eq!(start.elapsed(), RECHECKS[0]);
}

#[tokio::test(start_paused = true)]
async fn steady_changes_put_discovery_off_by_the_first_recheck_at_most() {
    let fake = fake();
    let cache = tempfile::tempdir().unwrap();
    let mut follower = follower(&fake, cache.path()).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);
    assert!(
        timeout(Duration::from_secs(11), follower.next())
            .await
            .is_err()
    );

    let start = Instant::now();
    fake.state().serve("example.com", "gadgets", "Gadget");
    let churn = tokio::spawn({
        let fake = fake.clone();
        async move {
            loop {
                fake.add_to(
                    "apiextensions.k8s.io",
                    "customresourcedefinitions",
                    None,
                    "gadgets.example.com",
                );
                sleep(Duration::from_millis(400)).await;
            }
        }
    });
    assert_eq!(names(&next(&mut follower).await), ["namespaces", "gadgets"]);
    assert_eq!(start.elapsed(), RECHECKS[0]);
    churn.abort();
}

#[tokio::test(start_paused = true)]
async fn the_cluster_comes_before_discovery_asks_it() {
    let fake = fake();
    let cache = tempfile::tempdir().unwrap();
    let mut follower = follower(&fake, cache.path()).await;
    assert_eq!(
        follower.next().await,
        Discovered::Pending {
            cluster: "https://fake.invalid/ trusting the system's roots".to_owned()
        }
    );
    assert_eq!(asked(&fake, "/apis"), 0);
    match follower.next().await {
        Discovered::Ready { cluster, .. } => {
            assert_eq!(cluster, "https://fake.invalid/ trusting the system's roots");
        }
        other => panic!("expected the resources, got {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn an_edit_that_moves_the_context_names_the_new_cluster_first() {
    let x = fake();
    let current = Arc::new(Mutex::new(Ok(
        x.clients_reaching(Budgets::default(), "https://x.example:6443 trusting ca-x")
    )));
    let (edit, entry) = watch::channel(Some(fingerprint("https://x.example:6443")));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = edited_over(Hub::new(swapping(&current)), cache.path(), entry).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);

    let y = fake();
    y.state().serve("example.com", "gadgets", "Gadget");
    rebuild(
        &current,
        Ok(y.clients_reaching(Budgets::default(), "https://y.example:6443 trusting ca-y")),
    );
    edit.send_replace(Some(fingerprint("https://y.example:6443")));
    assert_eq!(
        follower.next().await,
        Discovered::Pending {
            cluster: "https://y.example:6443 trusting ca-y".to_owned()
        }
    );
    assert_eq!(asked(&y, "/apis"), 0);
    assert_eq!(names(&next(&mut follower).await), ["namespaces", "gadgets"]);
}

#[tokio::test(start_paused = true)]
async fn an_edit_interrupts_a_request_that_hangs() {
    let x = fake();
    let current = Arc::new(Mutex::new(Ok(
        x.clients_reaching(Budgets::default(), "https://x.example:6443 trusting ca-x")
    )));
    let (edit, entry) = watch::channel(Some(fingerprint("https://x.example:6443")));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = edited_over(Hub::new(swapping(&current)), cache.path(), entry).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);

    let start = Instant::now();
    x.state().discovery_hangs = true;
    x.add_to(
        "apiextensions.k8s.io",
        "customresourcedefinitions",
        None,
        "gadgets.example.com",
    );
    let y = fake();
    let moved = async {
        sleep(Duration::from_secs(1)).await;
        rebuild(
            &current,
            Ok(y.clients_reaching(Budgets::default(), "https://y.example:6443 trusting ca-y")),
        );
        edit.send_replace(Some(fingerprint("https://y.example:6443")));
    };
    let (answer, ()) = tokio::join!(timeout(Duration::from_secs(600), follower.next()), moved);
    assert_eq!(
        answer.expect("an answer within ten minutes"),
        Discovered::Pending {
            cluster: "https://y.example:6443 trusting ca-y".to_owned()
        }
    );
    assert_eq!(start.elapsed(), Duration::from_secs(1));
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);
}

#[tokio::test(start_paused = true)]
async fn other_clients_interrupt_a_request_that_hangs() {
    let (x, y) = (fake(), fake());
    x.state().discovery_hangs = true;
    y.state().serve("example.com", "gadgets", "Gadget");
    let current = Arc::new(Mutex::new(Ok(x.clients(Budgets::default()))));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = over(Hub::new(swapping(&current)), cache.path()).await;

    let start = Instant::now();
    let replaced = async {
        sleep(Duration::from_secs(1)).await;
        rebuild(&current, Ok(y.clients(Budgets::default())));
    };
    let (answer, ()) = tokio::join!(next(&mut follower), replaced);
    assert_eq!(names(&answer), ["namespaces", "gadgets"]);
    assert_eq!(start.elapsed(), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn an_edit_that_drops_a_request_fetches_again_at_once() {
    let fake = fake();
    let (edit, entry) = watch::channel(Some(fingerprint("https://a.example:6443")));
    let cache = tempfile::tempdir().unwrap();
    let mut follower = edited_over(fake.hub(Budgets::default()).0, cache.path(), entry).await;
    assert_eq!(names(&next(&mut follower).await), ["namespaces"]);
    assert!(
        timeout(Duration::from_secs(11), follower.next())
            .await
            .is_err()
    );

    let start = Instant::now();
    fake.state().discovery_hangs = true;
    fake.add_to(
        "apiextensions.k8s.io",
        "customresourcedefinitions",
        None,
        "gadgets.example.com",
    );
    let edited = async {
        sleep(Duration::from_secs(1)).await;
        {
            let mut state = fake.state();
            state.discovery_hangs = false;
            state.serve("example.com", "gadgets", "Gadget");
        }
        edit.send_replace(Some(fingerprint("https://a.example:6443/kubens")));
    };
    let (answer, ()) = tokio::join!(next(&mut follower), edited);
    assert_eq!(names(&answer), ["namespaces", "gadgets"]);
    assert_eq!(start.elapsed(), Duration::from_secs(1));
}
