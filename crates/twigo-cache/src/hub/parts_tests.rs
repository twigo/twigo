use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use http::StatusCode;
use tokio::time::{Instant, sleep};
use twigo_ipc::{ErrorCode, Part, PartState, Parts, ViewState};
use twigo_kube::client::Budgets;
use twigo_kube::errors::Class;

use super::subscription::status;
use super::tests::{
    budget, forbidden, names, namespace, pods, query, reach, ready, requests_queued, settle, until,
    waits_on,
};
use super::*;
use crate::cluster::{REFUSED_FOR, RESOLVED_FOR};
use crate::fake::{Fake, switching};
use crate::store::RowKey;
use crate::table::Column;
use crate::upstream::Look;

fn namespace_part(name: &str, state: ViewState, shown: bool) -> PartState {
    PartState {
        part: Part::Namespace {
            name: name.to_owned(),
        },
        state,
        shown,
    }
}

fn pods_in(fake: &Fake, namespaces: &[&str]) {
    for namespace in namespaces {
        fake.add("pods", Some(namespace), &format!("p-{namespace}"));
    }
}

#[derive(Default)]
struct Mirror {
    rows: HashMap<RowKey, String>,
    status: Option<ViewState>,
    parts: Option<Parts>,
    columns: Option<Arc<[Column]>>,
}

impl Mirror {
    fn read(&mut self, subscription: &Subscription<Row>) {
        let named = |row: &Arc<Row>| (RowKey::of(&row.meta), row.meta.name.to_string());
        let shown = subscription.drain_shown(false);
        match shown.delta {
            Delta::Reset { rows, columns } => {
                self.rows = rows.iter().map(named).collect();
                self.columns = columns.or(self.columns.take());
            }
            Delta::Changed { upserted, removed } => {
                self.rows.extend(upserted.iter().map(named));
                for key in removed {
                    self.rows.remove(&key);
                }
            }
        }
        self.status = Some(shown.status);
        self.parts = Some(shown.parts);
    }

    fn names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.rows.values().map(String::as_str).collect();
        names.sort_unstable();
        names
    }

    fn unready(&self) -> &[PartState] {
        &self.parts.as_ref().expect("a read").unready
    }
}

async fn until_shown(
    subscription: &mut Subscription<Row>,
    mirror: &mut Mirror,
    wanted: impl Fn(&Mirror) -> bool,
) {
    reach(subscription, |subscription| {
        mirror.read(subscription);
        wanted(mirror)
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_refused_part_says_so_while_its_retry_waits_for_a_watch() {
    let fake = Fake::default();
    fake.state()
        .forbidden
        .insert("/api/v1/namespaces/a/pods".to_owned());
    let (hub, _clients) = fake.hub(budget(1));
    let mut a = hub.rows(query(&["a"])).await.unwrap();
    until(&mut a, |state| *state == forbidden()).await;
    let mut b = hub.rows(query(&["b"])).await.unwrap();
    ready(&mut b).await;

    sleep(Duration::from_secs(30)).await;
    assert_eq!(a.state(), forbidden(), "its retries wait behind b's watch");
}

#[tokio::test(start_paused = true)]
async fn one_forbidden_namespace_of_five_shows_the_rows_of_the_four() {
    let fake = Fake::default();
    pods_in(&fake, &["a", "b", "c", "d", "e"]);
    fake.state()
        .forbidden
        .insert("/api/v1/namespaces/c/pods".to_owned());
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&["a", "b", "c", "d", "e"])).await.unwrap();
    let mut mirror = Mirror::default();

    until_shown(&mut list, &mut mirror, |m| m.names().len() == 4).await;
    assert_eq!(mirror.names(), ["p-a", "p-b", "p-d", "p-e"]);
    assert_eq!(mirror.status, Some(ViewState::Ready));
    assert_eq!(
        mirror.parts,
        Some(Parts {
            count: 5,
            omitted: 0,
            unready: vec![namespace_part("c", forbidden(), false)],
        })
    );

    fake.state().forbidden.clear();
    until_shown(&mut list, &mut mirror, |m| m.names().len() == 5).await;
    assert_eq!(mirror.status, Some(ViewState::Ready));
    assert_eq!(mirror.unready(), [], "ready the moment its rows join");
}

#[tokio::test(start_paused = true)]
async fn over_the_budget_one_part_waits_and_joins_when_a_lingering_upstream_makes_way() {
    let fake = Fake::default();
    pods_in(&fake, &["a", "b", "c", "x"]);
    let (hub, _clients) = fake.hub(budget(3));
    let mut other = hub.rows(query(&["x"])).await.unwrap();
    ready(&mut other).await;
    let mut list = hub.rows(query(&["a", "b", "c"])).await.unwrap();
    let mut mirror = Mirror::default();

    until_shown(&mut list, &mut mirror, |m| m.names().len() == 2).await;
    assert_eq!(mirror.status, Some(ViewState::Ready));
    let [waiting] = mirror.unready() else {
        panic!("one part waits: {:?}", mirror.unready());
    };
    assert_eq!((&waiting.state, waiting.shown), (&ViewState::Queued, false));
    assert_eq!(mirror.parts.as_ref().unwrap().count, 3);

    drop(other);
    until_shown(&mut list, &mut mirror, |m| m.names().len() == 3).await;
    assert_eq!(mirror.names(), ["p-a", "p-b", "p-c"]);
    assert_eq!(mirror.status, Some(ViewState::Ready));
    assert_eq!(mirror.unready(), []);
}

#[tokio::test(start_paused = true)]
async fn when_the_watches_end_every_row_stays_and_the_part_that_waits_is_stale() {
    let fake = Fake::default();
    pods_in(&fake, &["a", "b", "c"]);
    let (hub, _clients) = fake.hub(budget(2));
    let mut list = hub.rows(query(&["a", "b", "c"])).await.unwrap();
    let mut mirror = Mirror::default();
    until_shown(&mut list, &mut mirror, |m| m.names().len() == 2).await;

    fake.end_watches();
    until_shown(&mut list, &mut mirror, |m| {
        m.names().len() == 3 && m.unready().len() == 1
    })
    .await;
    let [waiting] = mirror.unready() else {
        unreachable!("one waits");
    };
    assert_eq!((&waiting.state, waiting.shown), (&ViewState::Queued, true));
    assert_eq!(mirror.status, Some(ViewState::Stale { cause: None }));
}

#[tokio::test(start_paused = true)]
async fn a_part_still_syncing_adds_no_rows_until_it_has_listed() {
    let fake = Fake::default();
    pods_in(&fake, &["a", "b"]);
    fake.add("pods", Some("c"), "p-c1");
    fake.add("pods", Some("c"), "p-c2");
    fake.state()
        .hold_paths
        .insert("/api/v1/namespaces/c/pods".to_owned());
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&["a", "b", "c"])).await.unwrap();
    let mut mirror = Mirror::default();
    until_shown(&mut list, &mut mirror, |m| m.names().len() == 2).await;
    assert_eq!(
        mirror.unready(),
        [namespace_part(
            "c",
            ViewState::Connecting { cause: None },
            false
        )]
    );

    fake.stream_initial();
    let syncing = ViewState::Syncing { loaded: 2 };
    until_shown(&mut list, &mut mirror, |m| {
        m.unready() == [namespace_part("c", syncing.clone(), false)]
    })
    .await;
    assert_eq!(mirror.names(), ["p-a", "p-b"], "two of c's rows are held");
    assert_eq!(mirror.status, Some(ViewState::Ready));

    fake.release_initial();
    until_shown(&mut list, &mut mirror, |m| m.names().len() == 4).await;
    assert_eq!(mirror.status, Some(ViewState::Ready));
    assert_eq!(mirror.unready(), []);
}

#[tokio::test(start_paused = true)]
async fn a_first_list_that_broke_off_on_a_transient_error_says_connecting() {
    let fake = Fake::default();
    pods_in(&fake, &["a"]);
    fake.state().unavailable = 1;
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&["a"])).await.unwrap();
    let mut mirror = Mirror::default();

    until_shown(&mut list, &mut mirror, |m| {
        matches!(m.unready(), [part] if matches!(part.state, ViewState::Stale { .. }) && !part.shown)
    })
    .await;
    let status = mirror.status.clone().expect("a batch came");
    assert!(matches!(status, ViewState::Connecting { .. }), "{status:?}");
    assert_eq!(waits_on(&status), Some(ErrorCode::ServerUnavailable));

    until_shown(&mut list, &mut mirror, |m| m.names() == ["p-a"]).await;
    assert_eq!(mirror.status, Some(ViewState::Ready));
}

#[tokio::test(start_paused = true)]
async fn a_refused_connection_says_why_while_the_part_waits_and_a_list_that_recovers_drops_it() {
    let fake = Fake::default();
    pods_in(&fake, &["a"]);
    fake.state().refused = true;
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&["a"])).await.unwrap();
    let mut mirror = Mirror::default();

    until_shown(&mut list, &mut mirror, |m| {
        m.status.as_ref().and_then(waits_on) == Some(ErrorCode::ConnectRefused)
    })
    .await;
    assert!(matches!(mirror.status, Some(ViewState::Connecting { .. })));

    fake.state().refused = false;
    until_shown(&mut list, &mut mirror, |m| m.names() == ["p-a"]).await;
    assert_eq!(mirror.status, Some(ViewState::Ready));
}

#[tokio::test(start_paused = true)]
async fn a_shown_part_that_turns_forbidden_takes_its_rows_out() {
    let fake = Fake::default();
    pods_in(&fake, &["a", "b", "c"]);
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&["a", "b", "c"])).await.unwrap();
    let mut mirror = Mirror::default();
    until_shown(&mut list, &mut mirror, |m| m.names().len() == 3).await;

    fake.state()
        .forbidden
        .insert("/api/v1/namespaces/c/pods".to_owned());
    fake.end_watches();
    until_shown(&mut list, &mut mirror, |m| {
        m.unready() == [namespace_part("c", forbidden(), false)]
    })
    .await;
    assert_eq!(mirror.names(), ["p-a", "p-b"], "c's rows left with it");
    assert_eq!(mirror.status, Some(ViewState::Ready));
}

const PODS_A: &str = "/api/v1/namespaces/a/pods";

fn rejected() -> ViewState {
    ViewState::Stale {
        cause: ViewState::Unauthorized.refusal(),
    }
}

#[tokio::test(start_paused = true)]
async fn a_list_whose_credentials_are_rejected_keeps_its_rows_and_what_needs_whole_ones_is_refused()
{
    for relisting in [false, true] {
        let fake = Fake::default();
        pods_in(&fake, &["a"]);
        let (hub, _clients) = fake.hub(Budgets::default());
        let mut list = hub.rows(query(&["a"])).await.unwrap();
        let mut mirror = Mirror::default();
        until_shown(&mut list, &mut mirror, |m| m.names() == ["p-a"]).await;

        if relisting {
            fake.state().hold_initial = true;
            fake.end_watches();
            fake.add("pods", Some("a"), "p-late");
            fake.compact();
            until(&mut list, |state| *state == ViewState::Relisting).await;
        }
        fake.state().unauthorized.insert(PODS_A.to_owned());
        fake.end_watches();
        until(&mut list, |state| *state == ViewState::Unauthorized).await;
        mirror.read(&list);
        assert_eq!(mirror.names(), ["p-a"], "relisting: {relisting}");
        assert_eq!(mirror.status, Some(rejected()));
        assert_eq!(mirror.unready(), [namespace_part("a", rejected(), true)]);
        assert_eq!(list.whole().await.err(), Some(ViewState::Unauthorized));
    }
}

#[tokio::test(start_paused = true)]
async fn a_first_list_whose_credentials_are_rejected_shows_no_rows_and_says_unauthorized() {
    let fake = Fake::default();
    pods_in(&fake, &["a"]);
    fake.state().hold_initial = true;
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&["a"])).await.unwrap();
    settle().await;
    fake.stream_initial();
    until(&mut list, |state| {
        matches!(state, ViewState::Syncing { .. })
    })
    .await;

    fake.state().unauthorized.insert(PODS_A.to_owned());
    fake.end_watches();
    until(&mut list, |state| *state == ViewState::Unauthorized).await;
    let mut mirror = Mirror::default();
    mirror.read(&list);
    assert_eq!(mirror.names(), Vec::<&str>::new());
    assert_eq!(mirror.status, Some(ViewState::Unauthorized));
    assert_eq!(
        mirror.unready(),
        [namespace_part("a", ViewState::Unauthorized, false)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_part_whose_credentials_are_rejected_keeps_its_rows_beside_those_of_the_others() {
    let fake = Fake::default();
    pods_in(&fake, &["a", "b"]);
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&["a", "b"])).await.unwrap();
    let mut mirror = Mirror::default();
    until_shown(&mut list, &mut mirror, |m| m.names().len() == 2).await;

    fake.state().unauthorized.insert(PODS_A.to_owned());
    fake.end_watches();
    until_shown(&mut list, &mut mirror, |m| {
        m.unready() == [namespace_part("a", rejected(), true)]
    })
    .await;
    assert_eq!(mirror.names(), ["p-a", "p-b"]);
    assert_eq!(mirror.status, Some(rejected()));

    let mut wider = hub.rows(query(&["b", "c"])).await.unwrap();
    ready(&mut wider).await;
    fake.state()
        .unauthorized
        .insert("/api/v1/namespaces/d/pods".to_owned());
    let mut unread = hub.rows(query(&["b", "d"])).await.unwrap();
    let mut mirror = Mirror::default();
    until_shown(&mut unread, &mut mirror, |m| {
        m.unready() == [namespace_part("d", ViewState::Unauthorized, false)]
    })
    .await;
    assert_eq!(mirror.names(), ["p-b"]);
    assert_eq!(mirror.status, Some(ViewState::Ready));
}

#[tokio::test(start_paused = true)]
async fn rows_kept_over_rejected_credentials_go_once_the_context_reaches_another_cluster() {
    for (cluster, rows, says) in [
        ("one", vec!["p-a"], rejected()),
        ("another", vec![], ViewState::Unauthorized),
    ] {
        let fake = Fake::default();
        pods_in(&fake, &["a"]);
        let first = fake.clients_reaching(Budgets::default(), "one");
        let (hub, switch) = switching(&first, fake.clients_reaching(Budgets::default(), cluster));
        let mut list = hub.rows(query(&["a"])).await.unwrap();
        ready(&mut list).await;
        fake.state().unauthorized.insert(PODS_A.to_owned());
        fake.end_watches();
        until(&mut list, |state| *state == ViewState::Unauthorized).await;
        let sent = fake.count(PODS_A);

        switch();
        sleep(Duration::from_secs(1)).await;
        assert!(fake.count(PODS_A) > sent, "{cluster}: it asked anew");
        let mut mirror = Mirror::default();
        mirror.read(&list);
        assert_eq!(mirror.names(), rows, "{cluster}");
        assert_eq!(mirror.status, Some(says), "{cluster}");
    }
}

#[tokio::test(start_paused = true)]
async fn rows_kept_over_rejected_credentials_go_once_the_clients_cannot_be_had() {
    let fake = Fake::default();
    pods_in(&fake, &["a"]);
    let (hub, down, _tries, clients) = connecting(
        &fake,
        ConnectError::new(not_trusted(), Class::Credential { unanswered: false }),
    );
    down.store(false, Ordering::Relaxed);
    let mut list = hub.rows(query(&["a"])).await.unwrap();
    ready(&mut list).await;
    fake.state().unauthorized.insert(PODS_A.to_owned());
    fake.end_watches();
    until(&mut list, |state| *state == ViewState::Unauthorized).await;

    down.store(true, Ordering::Relaxed);
    clients.connections().abandon();
    let mut mirror = Mirror::default();
    until_shown(&mut list, &mut mirror, |m| {
        m.status
            == Some(ViewState::Error {
                error: not_trusted(),
            })
    })
    .await;
    assert_eq!(mirror.names(), Vec::<&str>::new());
}

#[tokio::test(start_paused = true)]
async fn a_list_that_borrows_its_rows_keeps_them_while_the_credentials_are_rejected() {
    let fake = Fake::default();
    fake.allow(None, "list", "pods");
    pods_in(&fake, &["a", "z"]);
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut all = hub.rows(query(&[])).await.unwrap();
    ready(&mut all).await;
    let mut narrow = hub.rows(query(&["a"])).await.unwrap();
    fake.state().unauthorized.extend([
        "/api/v1/pods".to_owned(),
        "/api/v1/namespaces/a/pods".to_owned(),
    ]);
    fake.end_watches();
    until(&mut narrow, |state| *state == ViewState::Unauthorized).await;
    drop(all);
    sleep(LINGER * 3).await;
    let mut mirror = Mirror::default();
    mirror.read(&narrow);
    assert_eq!(mirror.names(), ["p-a"]);
    assert_eq!(mirror.status, Some(rejected()));

    fake.state().unauthorized.clear();
    until_shown(&mut narrow, &mut mirror, |m| {
        assert_eq!(m.names(), ["p-a"]);
        m.status == Some(ViewState::Ready) && hub.scopes() == [namespace("a")]
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_list_asked_again_says_its_credentials_are_rejected_until_the_cluster_answers() {
    let fake = Fake::default();
    pods_in(&fake, &["a"]);
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&["a"])).await.unwrap();
    ready(&mut list).await;
    fake.state().unauthorized.insert(PODS_A.to_owned());
    fake.end_watches();
    until(&mut list, |state| *state == ViewState::Unauthorized).await;

    fake.state().unauthorized_takes = Duration::from_secs(5);
    let mut mirror = Mirror::default();
    for asked in ["a new list", "the person", "both"] {
        let tries = fake.count(PODS_A);
        let _held = match asked {
            "the person" => None,
            _ => Some(hub.rows(query(&["a"])).await.unwrap()),
        };
        if asked != "a new list" {
            hub.retry_now("kind-test");
        }
        for second in 0..8 {
            mirror.read(&list);
            assert_eq!(mirror.status, Some(rejected()), "{asked}, {second} s");
            assert_eq!(mirror.names(), ["p-a"]);
            assert_ne!(list.state(), rejected(), "what acts hears no old refusal");
            sleep(Duration::from_secs(1)).await;
        }
        assert_eq!(fake.count(PODS_A) - tries, 1, "{asked}");
    }

    fake.state().unauthorized.clear();
    hub.retry_now("kind-test");
    ready(&mut list).await;
}

#[tokio::test(start_paused = true)]
async fn a_cluster_that_does_not_answer_leaves_its_refusal_standing_until_others_are_tried() {
    let fake = Fake::default();
    pods_in(&fake, &["a"]);
    let first = fake.clients_reaching(Budgets::default(), "one");
    let (hub, switch) = switching(&first, fake.clients_reaching(Budgets::default(), "one"));
    let mut list = hub.rows(query(&["a"])).await.unwrap();
    ready(&mut list).await;
    fake.state().unauthorized.insert(PODS_A.to_owned());
    fake.end_watches();
    until(&mut list, |state| *state == ViewState::Unauthorized).await;

    let unanswered = |state: &ViewState| {
        matches!(state, ViewState::Stale { cause: Some(cause) }
            if cause.code == ErrorCode::ConnectRefused)
    };
    fake.state().refused = true;
    first.connections().retire();
    hub.retry_now("kind-test");
    until(&mut list, unanswered).await;
    let mut mirror = Mirror::default();
    mirror.read(&list);
    assert_eq!(mirror.status, Some(rejected()));
    assert_eq!(mirror.names(), ["p-a"]);

    switch();
    until_shown(&mut list, &mut mirror, |m| {
        m.status.as_ref().is_some_and(unanswered)
    })
    .await;
    assert_eq!(mirror.names(), ["p-a"]);
}

#[tokio::test(start_paused = true)]
async fn the_person_waits_out_no_pause_of_a_list() {
    for namespaces in [&["a"][..], &[]] {
        let fake = Fake::default();
        fake.allow(None, "list", "pods");
        pods_in(&fake, &["a"]);
        fake.state().refused = true;
        let (hub, clients) = fake.hub(Budgets::default());
        let mut list = hub.rows(query(namespaces)).await.unwrap();
        sleep(Duration::from_secs(60)).await;
        let dialled = clients.connections().dialled();
        while clients.connections().dialled() == dialled {
            sleep(Duration::from_millis(10)).await;
        }
        fake.state().refused = false;
        let start = Instant::now();
        hub.retry_now("another");
        settle().await;
        assert!(
            !list.listed(),
            "{namespaces:?}: it asks for its own context"
        );
        hub.retry_now("kind-test");
        ready(&mut list).await;
        assert!(
            start.elapsed() < Duration::from_millis(100),
            "{namespaces:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn all_namespaces_show_the_rows_held_while_new_credentials_are_rejected_too() {
    for (cluster, shows) in [("one", vec!["p-a"]), ("another", vec![])] {
        let fake = Fake::default();
        fake.allow(None, "list", "pods");
        pods_in(&fake, &["a"]);
        let first = fake.clients_reaching(Budgets::default(), "one");
        let (hub, switch) = switching(&first, fake.clients_reaching(Budgets::default(), cluster));
        let mut held = hub.rows(query(&[])).await.unwrap();
        ready(&mut held).await;
        fake.state().unauthorized.insert("/api/v1/pods".to_owned());
        fake.state()
            .reviews_fail
            .insert(None, StatusCode::UNAUTHORIZED);
        switch();
        until(&mut held, |state| *state == ViewState::Unauthorized).await;

        let mut list = hub.rows(query(&[])).await.unwrap();
        until(&mut list, |state| *state == ViewState::Unauthorized).await;
        let mut mirror = Mirror::default();
        mirror.read(&list);
        assert_eq!(mirror.names(), shows, "{cluster}");

        fake.state().unauthorized.clear();
        fake.state().reviews_fail.clear();
        hub.retry_now("kind-test");
        until_shown(&mut list, &mut mirror, |m| {
            m.names() == ["p-a"] && m.status == Some(ViewState::Ready)
        })
        .await;
    }
}

#[tokio::test(start_paused = true)]
async fn all_namespaces_show_the_rows_held_without_waiting_for_a_review_of_rejected_credentials() {
    let fake = Fake::default();
    fake.allow(None, "list", "pods");
    pods_in(&fake, &["a"]);
    let first = fake.clients_reaching(Budgets::default(), "one");
    let (hub, switch) = switching(&first, fake.clients_reaching(Budgets::default(), "one"));
    let mut held = hub.rows(query(&[])).await.unwrap();
    ready(&mut held).await;
    switch();
    fake.state().unauthorized.insert("/api/v1/pods".to_owned());
    fake.end_watches();
    until(&mut held, |state| *state == ViewState::Unauthorized).await;

    fake.state().reviews_take = Duration::from_hours(1);
    let list = hub.rows(query(&[])).await.unwrap();
    settle().await;
    let mut mirror = Mirror::default();
    mirror.read(&list);
    assert_eq!(mirror.names(), ["p-a"]);
}

#[tokio::test(start_paused = true)]
async fn all_namespaces_that_showed_the_rows_held_come_to_those_another_user_may_list() {
    let failing = StatusCode::SERVICE_UNAVAILABLE;
    for meets in ["all well", "a refusal", "a failed review", "no namespaces"] {
        let fake = Fake::default();
        allowed_in_three(&fake);
        fake.allow(None, "list", "pods");
        let first = fake.clients_reaching(Budgets::default(), "one");
        let (hub, switch) = switching(&first, fake.clients_reaching(Budgets::default(), "one"));
        let mut held = hub.rows(query(&[])).await.unwrap();
        ready(&mut held).await;
        fake.state().unauthorized.insert("/api/v1/pods".to_owned());
        fake.end_watches();
        until(&mut held, |state| *state == ViewState::Unauthorized).await;

        fake.deny(None, "list", "pods");
        fake.state().unauthorized.clear();
        fake.state().forbidden.insert("/api/v1/pods".to_owned());
        match meets {
            "a refusal" => {
                let mut state = fake.state();
                state.reviews_fail.insert(None, StatusCode::UNAUTHORIZED);
                state.unauthorized.insert("/api/v1/pods".to_owned());
                state.forbidden.remove("/api/v1/pods");
            }
            "a failed review" => {
                fake.state().reviews_fail.insert(None, failing);
            }
            "no namespaces" => {
                let list = "/api/v1/namespaces".to_owned();
                fake.state().no_endpoints.insert(list);
            }
            _ => {}
        }
        switch();
        let mut list = hub.rows(query(&[])).await.unwrap();
        settle().await;
        fake.state().reviews_fail.clear();
        fake.state().no_endpoints.clear();
        fake.state().unauthorized.clear();
        fake.state().forbidden.insert("/api/v1/pods".to_owned());
        hub.retry_now("kind-test");
        let mut mirror = Mirror::default();
        until_shown(&mut list, &mut mirror, |m| {
            m.status == Some(ViewState::Ready) && m.names() == ["p-ns-05", "p-ns-18", "p-ns-31"]
        })
        .await;
        assert!(list.resolved(), "{meets}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_list_asked_again_reads_the_refusal_while_its_watch_waits_for_the_budget() {
    let fake = Fake::default();
    pods_in(&fake, &["a", "b"]);
    let (hub, _clients) = fake.hub(budget(1));
    let mut list = hub.rows(query(&["a"])).await.unwrap();
    ready(&mut list).await;
    fake.state().unauthorized.insert(PODS_A.to_owned());
    fake.end_watches();
    until(&mut list, |state| *state == ViewState::Unauthorized).await;
    let mut other = hub.rows(query(&["b"])).await.unwrap();
    ready(&mut other).await;

    hub.retry_now("kind-test");
    until(&mut list, |state| *state == ViewState::Queued).await;
    let mut mirror = Mirror::default();
    mirror.read(&list);
    assert_eq!(mirror.status, Some(rejected()));
}

#[tokio::test(start_paused = true)]
async fn all_namespaces_of_rejected_credentials_are_asked_at_once_for_the_person() {
    let fake = Fake::default();
    allowed_in_three(&fake);
    let (hub, _clients) = fake.hub(Budgets::default());
    fake.state()
        .reviews_fail
        .insert(None, StatusCode::UNAUTHORIZED);
    let mut list = hub.rows(query(&[])).await.unwrap();
    until(&mut list, |state| *state == ViewState::Unauthorized).await;
    fake.state().reviews_take = Duration::from_secs(1);
    hub.retry_now("kind-test");
    let asked = ViewState::Connecting { cause: None };
    until(&mut list, |state| *state == asked).await;
    until(&mut list, |state| *state == ViewState::Unauthorized).await;
    fake.state().reviews_take = Duration::ZERO;
    fake.state().reviews_fail.clear();

    let start = Instant::now();
    hub.retry_now("kind-test");
    ready(&mut list).await;
    assert!(
        start.elapsed() < Duration::from_millis(100),
        "{:?}",
        start.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn all_namespaces_show_the_rows_of_a_watch_that_outlives_its_credentials() {
    let fake = Fake::default();
    fake.allow(None, "list", "pods");
    pods_in(&fake, &["a"]);
    let first = fake.clients_reaching(Budgets::default(), "one");
    let (hub, switch) = switching(&first, fake.clients_reaching(Budgets::default(), "one"));
    let mut held = hub.rows(query(&[])).await.unwrap();
    ready(&mut held).await;
    switch();
    fake.state()
        .reviews_fail
        .insert(None, StatusCode::UNAUTHORIZED);
    settle().await;
    ready(&mut held).await;

    let mut list = hub.rows(query(&[])).await.unwrap();
    ready(&mut list).await;
    let mut mirror = Mirror::default();
    mirror.read(&list);
    assert_eq!(mirror.names(), ["p-a"]);
}

#[tokio::test(start_paused = true)]
async fn a_list_has_the_columns_of_a_part_that_has_not_listed_yet() {
    let fake = Fake::default();
    pods_in(&fake, &["a"]);
    fake.state()
        .hold_paths
        .insert("/api/v1/namespaces/a/pods".to_owned());
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut list = hub
        .rows(Query {
            format: RowFormat::Table,
            ..query(&["a"])
        })
        .await
        .unwrap();
    let mut mirror = Mirror::default();
    until_shown(&mut list, &mut mirror, |m| {
        m.unready()
            == [namespace_part(
                "a",
                ViewState::Connecting { cause: None },
                false,
            )]
    })
    .await;
    assert_eq!(mirror.columns, None);

    settle().await;
    fake.stream_initial();
    until_shown(&mut list, &mut mirror, |m| m.columns.is_some()).await;
    assert_eq!(mirror.names(), Vec::<&str>::new(), "its rows are held");
    let columns = mirror.columns.as_deref().unwrap();
    assert_eq!(
        columns
            .iter()
            .map(|column| &*column.name)
            .collect::<Vec<_>>(),
        ["Name", "Age"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_cluster_wide_part_whose_rewatch_waits_keeps_its_rows_and_is_stale() {
    let fake = Fake::default();
    fake.allow(None, "list", "pods");
    pods_in(&fake, &["a", "b", "z"]);
    let (hub, _clients) = fake.hub(budget(1));
    let mut list = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();
    until_shown(&mut list, &mut mirror, |m| m.names().len() == 3).await;
    assert_eq!(mirror.unready(), []);
    let mut waiting = hub
        .rows(Query {
            resource: Resource {
                resource: "configmaps".to_owned(),
                ..pods()
            },
            ..query(&["z"])
        })
        .await
        .unwrap();
    until(&mut waiting, |state| *state == ViewState::Queued).await;

    fake.end_watches();
    until_shown(&mut list, &mut mirror, |m| m.unready().len() == 1).await;
    assert_eq!(mirror.names(), ["p-a", "p-b", "p-z"]);
    assert_eq!(mirror.status, Some(ViewState::Stale { cause: None }));
    assert_eq!(
        mirror.unready(),
        [PartState {
            part: Part::Cluster,
            state: ViewState::Queued,
            shown: true,
        }]
    );
}

#[test]
fn a_list_says_the_state_of_its_rows_or_else_of_the_parts_still_on_their_way() {
    let syncing = ViewState::Syncing { loaded: 1 };
    let status = |looks: &[(ViewState, bool)]| {
        let looks = looks.iter().cloned().map(|(state, shown)| Look {
            state,
            shown,
            rejected: false,
        });
        status(&looks.collect::<Vec<_>>())
    };
    for (looks, says) in [
        (
            [
                (forbidden(), false),
                (ViewState::Connecting { cause: None }, false),
            ],
            ViewState::Connecting { cause: None },
        ),
        (
            [(forbidden(), false), (syncing.clone(), false)],
            syncing.clone(),
        ),
        (
            [(forbidden(), false), (ViewState::Unauthorized, false)],
            ViewState::Unauthorized,
        ),
        (
            [(ViewState::Ready, true), (ViewState::Queued, true)],
            ViewState::Stale { cause: None },
        ),
    ] {
        assert_eq!(status(&looks), says, "{looks:?}");
    }
    assert_eq!(status(&[(ViewState::Queued, false)]), ViewState::Queued);
    assert_eq!(
        status(&[(ViewState::Stale { cause: None }, false)]),
        ViewState::Connecting { cause: None }
    );
}

#[test]
fn a_list_is_settled_once_every_part_has_listed_or_been_refused() {
    let waiting = || ViewState::Connecting { cause: None };
    let stale = || ViewState::Stale { cause: None };
    let syncing = || ViewState::Syncing { loaded: 1 };
    let part = |state, shown| namespace_part("a", state, shown);
    for (status, unready, settled) in [
        (ViewState::Ready, vec![], true),
        (
            ViewState::Relisting,
            vec![part(ViewState::Relisting, true)],
            true,
        ),
        (stale(), vec![part(stale(), true)], true),
        (
            ViewState::Ready,
            vec![part(forbidden(), false), part(stale(), true)],
            true,
        ),
        (forbidden(), vec![part(waiting(), false)], true),
        (ViewState::Ready, vec![part(syncing(), false)], false),
        (waiting(), vec![], false),
        (syncing(), vec![], false),
    ] {
        let parts = Parts {
            count: 1,
            unready,
            omitted: 0,
        };
        let delta = Delta::Changed {
            upserted: Vec::<Arc<Row>>::new(),
            removed: Vec::new(),
        };
        let shown = Shown {
            delta,
            status,
            parts,
            rejected: false,
        };
        assert_eq!(
            shown.settled(),
            settled,
            "{:?} {:?}",
            shown.status,
            shown.parts
        );
    }
}

fn forty_namespaces(fake: &Fake) -> Vec<String> {
    let names: Vec<String> = (0..40).map(|n| format!("ns-{n:02}")).collect();
    for name in &names {
        fake.add("namespaces", None, name);
        pods_in(fake, &[name]);
    }
    names
}

fn asked_of(fake: &Fake, names: &[String]) -> Vec<String> {
    let asked = |name: &&String| fake.count(&format!("/api/v1/namespaces/{name}/pods")) > 0;
    names.iter().filter(asked).cloned().collect()
}

async fn resolved_to_two(fake: &Fake) -> Hub {
    forty_namespaces(fake);
    for name in ["ns-05", "ns-18"] {
        fake.allow(Some(name), "list", "pods");
    }
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut first = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();
    until_shown(&mut first, &mut mirror, |m| m.names().len() == 2).await;
    hub
}

#[tokio::test(start_paused = true)]
async fn thirty_namespaces_at_all_namespaces_hold_a_watch_each_with_none_queued() {
    let fake = Fake::default();
    let names = forty_namespaces(&fake);
    for name in &names[..30] {
        fake.allow(Some(name), "list", "pods");
    }
    let (hub, clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();

    until_shown(&mut list, &mut mirror, |m| m.names().len() == 30).await;
    assert_eq!(mirror.status, Some(ViewState::Ready));
    assert_eq!(mirror.unready(), [], "no part queued");
    let usage = *clients.usage().borrow();
    assert_eq!((usage.watches.held, usage.watches.queued), (30, 0));
}

#[tokio::test(start_paused = true)]
async fn parts_that_wait_for_a_request_slot_show_no_queued() {
    let fake = Fake::default();
    let names = forty_namespaces(&fake);
    for name in &names[..30] {
        fake.allow(Some(name), "list", "pods");
    }
    fake.state().hold_initial = true;
    let (hub, clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();

    requests_queued(&clients, 2).await;
    settle().await;
    mirror.read(&list);
    assert_eq!(clients.usage().borrow().requests.held, 28);
    assert_ne!(mirror.status, Some(ViewState::Queued));
    assert!(
        mirror
            .unready()
            .iter()
            .all(|part| part.state != ViewState::Queued),
        "{:?}",
        mirror.unready()
    );

    fake.release_initial();
    until_shown(&mut list, &mut mirror, |m| m.names().len() == 30).await;
    assert_eq!(mirror.status, Some(ViewState::Ready));
}

#[tokio::test(start_paused = true)]
async fn all_namespaces_of_a_person_who_may_list_pods_in_three_of_forty_read_three_parts() {
    let fake = Fake::default();
    let names = allowed_in_three(&fake);
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();

    until_shown(&mut list, &mut mirror, |m| m.names().len() == 3).await;
    assert_eq!(mirror.names(), ["p-ns-05", "p-ns-18", "p-ns-31"]);
    assert_eq!(mirror.status, Some(ViewState::Ready));
    assert_eq!(mirror.parts, Some(three_of_forty()));
    assert!(list.resolved());
    assert_eq!(
        asked_of(&fake, &names),
        ["ns-05", "ns-18", "ns-31"],
        "no list or watch of the 37"
    );
    assert_eq!(fake.count("/api/v1/pods"), 0, "none cluster-wide");
    assert_eq!(fake.count("selfsubjectaccessreviews"), 41, "1 and 40");
}

#[tokio::test(start_paused = true)]
async fn all_namespaces_of_a_person_who_may_list_pods_cluster_wide_is_one_part_after_one_review() {
    let fake = Fake::default();
    let names = forty_namespaces(&fake);
    fake.allow(None, "list", "pods");
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();

    until_shown(&mut list, &mut mirror, |m| m.names().len() == 40).await;
    assert_eq!(
        mirror.parts,
        Some(Parts {
            count: 1,
            omitted: 0,
            unready: Vec::new(),
        })
    );
    assert_eq!(hub.scopes(), [Scope::Cluster]);
    assert_eq!(fake.count("selfsubjectaccessreviews"), 1);
    assert_eq!(
        fake.count("/api/v1/namespaces?"),
        0,
        "no list of namespaces"
    );
    assert_eq!(asked_of(&fake, &names), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn all_namespaces_when_the_namespaces_are_refused_or_nothing_is_allowed_is_the_clusters_refusal()
 {
    let fake = Fake::default();
    forty_namespaces(&fake);
    fake.state().forbidden.insert("/api/v1/pods".to_owned());
    fake.state()
        .forbidden
        .insert("/api/v1/namespaces".to_owned());
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut refused = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();

    until_shown(&mut refused, &mut mirror, |m| m.status == Some(forbidden())).await;
    assert_eq!(
        mirror.parts,
        Some(Parts {
            count: 1,
            omitted: 0,
            unready: vec![PartState {
                part: Part::Cluster,
                state: forbidden(),
                shown: false,
            }],
        })
    );
    assert_eq!(
        fake.count("selfsubjectaccessreviews"),
        1,
        "no namespace asked"
    );

    assert!(!refused.resolved());
    assert_eq!(fake.count("/api/v1/namespaces?"), 1);

    sleep(REFUSED_FOR - Duration::from_secs(1)).await;
    let within = hub.rows(query(&[])).await.unwrap();
    assert_eq!(within.state(), forbidden(), "no wait for its refusal");
    sleep(Duration::from_secs(1)).await;
    assert_eq!(
        fake.count("/api/v1/namespaces?"),
        1,
        "a refusal kept for 30 s is read, not asked"
    );

    fake.state().forbidden.remove("/api/v1/namespaces");
    sleep(Duration::from_secs(2)).await;
    let mut none = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();
    until_shown(&mut none, &mut mirror, |m| m.status == Some(forbidden())).await;
    assert_eq!(fake.count("/api/v1/namespaces?"), 2, "asked again after");
    let kept = hub.rows(query(&[])).await.unwrap();
    sleep(Duration::from_secs(1)).await;
    assert_eq!(
        fake.count("/api/v1/namespaces?"),
        2,
        "no namespace allowed is kept the same"
    );
    drop(kept);
    assert_eq!(
        mirror.parts,
        Some(Parts {
            count: 1,
            omitted: 0,
            unready: vec![PartState {
                part: Part::Cluster,
                state: forbidden(),
                shown: false,
            }],
        }),
        "the 40 namespaces are no count of what a cluster part leaves out"
    );
    assert_eq!(mirror.names(), Vec::<&str>::new());
    assert!(!none.resolved(), "it reads the cluster, not parts");
}

#[tokio::test(start_paused = true)]
async fn what_all_namespaces_came_to_is_read_at_once_after_five_minutes_and_resolved_again_for_the_lists_after()
 {
    let fake = Fake::default();
    let hub = resolved_to_two(&fake).await;
    let (reviews, listed) = (
        fake.count("selfsubjectaccessreviews"),
        fake.count("/api/v1/namespaces?"),
    );

    fake.add("namespaces", None, "ns-40");
    fake.allow(Some("ns-40"), "list", "pods");
    pods_in(&fake, &["ns-40"]);
    sleep(RESOLVED_FOR - Duration::from_secs(1)).await;
    let mut within = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();
    until_shown(&mut within, &mut mirror, |m| m.names().len() == 2).await;
    assert_eq!(mirror.parts.as_ref().unwrap().omitted, 38);
    assert_eq!(fake.count("selfsubjectaccessreviews"), reviews);
    assert_eq!(fake.count("/api/v1/namespaces?"), listed, "it asks nothing");
    drop(within);

    sleep(Duration::from_secs(2)).await;
    fake.state().reviews_take = Duration::from_secs(1);
    let open = hub.rows(query(&[])).await.unwrap();
    let also = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();
    mirror.read(&open);
    let parts = mirror.parts.as_ref().unwrap();
    assert_eq!(
        (parts.count, parts.omitted),
        (2, 38),
        "the set is read at once, past its time"
    );

    sleep(Duration::from_secs(10)).await;
    assert_eq!(
        fake.count("/api/v1/namespaces?"),
        listed + 1,
        "resolved again once, for both"
    );
    mirror.read(&open);
    assert_eq!(
        mirror.parts.as_ref().unwrap().count,
        2,
        "it keeps its parts"
    );
    let later = hub.rows(query(&[])).await.unwrap();
    sleep(Duration::from_secs(1)).await;
    let mut mirror = Mirror::default();
    mirror.read(&later);
    assert_eq!(mirror.names(), ["p-ns-05", "p-ns-18", "p-ns-40"]);
    assert_eq!(mirror.parts.as_ref().unwrap().omitted, 38);
    drop(also);
}

#[tokio::test(start_paused = true)]
async fn a_set_read_past_five_minutes_is_forgotten_once_the_person_may_list_cluster_wide() {
    let fake = Fake::default();
    let hub = resolved_to_two(&fake).await;
    sleep(RESOLVED_FOR + Duration::from_secs(1)).await;
    fake.allow(None, "list", "pods");
    let stale = hub.rows(query(&[])).await.unwrap();
    assert!(stale.resolved(), "read at once, as it was");
    sleep(Duration::from_secs(5)).await;
    let later = hub.rows(query(&[])).await.unwrap();
    sleep(Duration::from_secs(1)).await;
    let mut mirror = Mirror::default();
    mirror.read(&later);
    assert_eq!(mirror.names().len(), 40);
    assert_eq!(
        mirror.parts,
        Some(Parts {
            count: 1,
            omitted: 0,
            unready: Vec::new(),
        })
    );
}

#[tokio::test(start_paused = true)]
async fn a_renewal_that_does_not_settle_keeps_the_set_and_the_next_list_resolves_it_again() {
    for failure in ["the cluster-wide review", "the namespaces", "one review"] {
        let fake = Fake::default();
        let hub = resolved_to_two(&fake).await;
        sleep(RESOLVED_FOR + Duration::from_secs(1)).await;
        match failure {
            "the cluster-wide review" => {
                let unavailable = StatusCode::SERVICE_UNAVAILABLE;
                fake.state().reviews_fail.insert(None, unavailable);
            }
            "the namespaces" => {
                let namespaces = "/api/v1/namespaces".to_owned();
                fake.state().no_endpoints.insert(namespaces);
            }
            _ => {
                let unavailable = StatusCode::SERVICE_UNAVAILABLE;
                let namespace = Some("ns-30".to_owned());
                fake.state().reviews_fail.insert(namespace, unavailable);
            }
        }
        let renewing = hub.rows(query(&[])).await.unwrap();
        sleep(Duration::from_secs(10)).await;
        let next = hub.rows(query(&[])).await.unwrap();
        let mut mirror = Mirror::default();
        mirror.read(&next);
        let parts = mirror.parts.as_ref().unwrap();
        assert_eq!(
            (parts.count, parts.omitted, next.resolved()),
            (2, 38, true),
            "{failure} failed, and the list starts with the set it had"
        );

        fake.state().reviews_fail.clear();
        fake.state().no_endpoints.clear();
        fake.add("namespaces", None, "ns-40");
        fake.allow(Some("ns-40"), "list", "pods");
        pods_in(&fake, &["ns-40"]);
        let resolving = hub.rows(query(&[])).await.unwrap();
        sleep(Duration::from_secs(10)).await;
        let mut later = hub.rows(query(&[])).await.unwrap();
        let mut mirror = Mirror::default();
        until_shown(&mut later, &mut mirror, |m| m.names().len() == 3).await;
        assert_eq!(
            mirror.names(),
            ["p-ns-05", "p-ns-18", "p-ns-40"],
            "{failure} answers again, and it is resolved anew"
        );
        assert_eq!(mirror.parts.as_ref().unwrap().omitted, 38);
        drop((renewing, resolving));
    }
}

#[tokio::test(start_paused = true)]
async fn a_renewal_that_panics_leaves_the_next_list_to_renew_the_set() {
    let fake = Fake::default();
    let hub = resolved_to_two(&fake).await;
    sleep(RESOLVED_FOR + Duration::from_secs(1)).await;
    twigo_panic::inject::arm("namespaces renewal", 1);
    let renewing = hub.rows(query(&[])).await.unwrap();
    sleep(Duration::from_secs(10)).await;
    assert_eq!(twigo_panic::inject::armed("namespaces renewal"), 0);

    fake.add("namespaces", None, "ns-40");
    fake.allow(Some("ns-40"), "list", "pods");
    pods_in(&fake, &["ns-40"]);
    let resolving = hub.rows(query(&[])).await.unwrap();
    sleep(Duration::from_secs(10)).await;
    let mut later = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();
    until_shown(&mut later, &mut mirror, |m| m.names().len() == 3).await;
    assert_eq!(mirror.names(), ["p-ns-05", "p-ns-18", "p-ns-40"]);
    assert_eq!(mirror.parts.as_ref().unwrap().omitted, 38);
    drop((renewing, resolving));
}

#[tokio::test(start_paused = true)]
async fn a_list_of_all_namespaces_whose_settling_panics_says_so_and_the_next_list_settles() {
    let fake = Fake::default();
    allowed_in_three(&fake);
    let clients = fake.clients(Budgets::default());
    let tries = Arc::new(AtomicUsize::new(0));
    let connect: Connect = {
        let (tries, clients) = (Arc::clone(&tries), Arc::clone(&clients));
        Arc::new(move |_context| {
            let first = tries.fetch_add(1, Ordering::Relaxed) == 0;
            let clients = Arc::clone(&clients);
            Box::pin(async move {
                if first {
                    sleep(Duration::from_secs(1)).await;
                    panic!("a settling's bug");
                }
                Ok(clients)
            })
        })
    };
    let hub = Hub::new(connect);
    let mut list = hub.rows(query(&[])).await.unwrap();
    assert_eq!(list.state(), ViewState::Connecting { cause: None });
    until(&mut list, |state| {
        matches!(state, ViewState::Error { error } if error.code == ErrorCode::InternalPanic)
    })
    .await;
    assert_eq!(hub.scopes(), [], "it reads nothing");

    let mut next = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();
    until_shown(&mut next, &mut mirror, |m| m.names().len() == 3).await;
    assert_eq!(mirror.parts, Some(three_of_forty()));
}

#[tokio::test(start_paused = true)]
async fn a_list_of_all_namespaces_whose_settling_panics_in_its_first_poll_opens_saying_so() {
    twigo_panic::inject::arm("list settle", 1);
    let fake = Fake::default();
    allowed_in_three(&fake);
    let (hub, _clients) = fake.hub(Budgets::default());
    let list = hub.rows(query(&[])).await.unwrap();
    assert!(
        matches!(list.state(), ViewState::Error { error } if error.code == ErrorCode::InternalPanic)
    );
    assert_eq!(hub.scopes(), [], "it reads nothing");
}

#[tokio::test(start_paused = true)]
async fn all_namespaces_say_connecting_until_their_reviews_are_in() {
    let fake = Fake::default();
    forty_namespaces(&fake);
    fake.allow(Some("ns-05"), "list", "pods");
    fake.state().reviews_take = Duration::from_secs(1);
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();

    assert_eq!(list.state(), ViewState::Connecting { cause: None });
    mirror.read(&list);
    assert_eq!(mirror.status, Some(ViewState::Connecting { cause: None }));
    assert_eq!(
        mirror.parts,
        Some(Parts {
            count: 1,
            omitted: 0,
            unready: Vec::new(),
        })
    );
    sleep(Duration::from_secs(3)).await;
    mirror.read(&list);
    assert_eq!(
        mirror.status,
        Some(ViewState::Connecting { cause: None }),
        "no refusal yet"
    );
    until_shown(&mut list, &mut mirror, |m| m.names().len() == 1).await;
    assert_eq!(mirror.status, Some(ViewState::Ready));
    assert_eq!(fake.count("selfsubjectaccessreviews"), 41);
    assert_eq!(fake.state().reviews_overlap, 8, "at most eight at a time");
}

#[tokio::test(start_paused = true)]
async fn a_list_of_all_namespaces_that_ends_while_its_reviews_are_in_flight_reads_nothing() {
    let fake = Fake::default();
    let names = forty_namespaces(&fake);
    fake.allow(Some("ns-05"), "list", "pods");
    fake.state().reviews_take = Duration::from_secs(1);
    let (hub, _clients) = fake.hub(Budgets::default());
    drop(hub.rows(query(&[])).await.unwrap());
    sleep(Duration::from_secs(60)).await;
    assert_eq!(asked_of(&fake, &names), Vec::<String>::new());
    assert_eq!(fake.count("/api/v1/pods"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_list_of_all_namespaces_is_whole_only_once_it_has_resolved_and_listed() {
    let fake = Fake::default();
    forty_namespaces(&fake);
    fake.allow(Some("ns-05"), "list", "pods");
    fake.state().reviews_take = Duration::from_secs(1);
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&[])).await.unwrap();

    let rows = tokio::time::timeout(Duration::from_secs(600), list.whole())
        .await
        .expect("no rows within ten minutes of the reviews")
        .unwrap();
    assert_eq!(rows.len(), 1);
}

fn allowed_in_three(fake: &Fake) -> Vec<String> {
    let names = forty_namespaces(fake);
    for name in ["ns-05", "ns-18", "ns-31"] {
        fake.allow(Some(name), "list", "pods");
    }
    names
}

fn three_of_forty() -> Parts {
    Parts {
        count: 3,
        omitted: 37,
        unready: Vec::new(),
    }
}

#[tokio::test(start_paused = true)]
async fn the_namespaces_a_resolution_kept_are_given_to_a_reader_that_sends_nothing() {
    let fake = Fake::default();
    allowed_in_three(&fake);
    let (hub, clients) = fake.hub(Budgets::default());
    let kept =
        |context: &str, resource: &Resource| hub.allowed_namespaces(context, &clients, resource);
    assert_eq!(kept("kind-test", &pods()), None, "nothing resolved yet");
    assert_eq!(fake.state().requests.len(), 0);

    let mut list = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();
    until_shown(&mut list, &mut mirror, |m| m.names().len() == 3).await;
    let sent = fake.state().requests.len();
    assert_eq!(
        kept("kind-test", &pods()),
        Some(vec![
            "ns-05".to_owned(),
            "ns-18".to_owned(),
            "ns-31".to_owned()
        ])
    );
    assert_eq!(kept("kind-other", &pods()), None);
    assert_eq!(
        kept("kind-test", &twigo_kinds::DEPLOYMENTS.resource()),
        None
    );
    assert_eq!(
        fake.state().requests.len(),
        sent,
        "it asked the cluster nothing"
    );

    sleep(RESOLVED_FOR + Duration::from_secs(1)).await;
    assert_eq!(
        kept("kind-test", &pods()).map(|allowed| allowed.len()),
        Some(3),
        "past its time it is still what was kept"
    );
}

#[tokio::test(start_paused = true)]
async fn a_person_who_may_list_pods_cluster_wide_or_nowhere_has_no_namespaces_kept() {
    for cluster_wide in [true, false] {
        let fake = Fake::default();
        forty_namespaces(&fake);
        if cluster_wide {
            fake.allow(None, "list", "pods");
        }
        let (hub, clients) = fake.hub(Budgets::default());
        let mut list = hub.rows(query(&[])).await.unwrap();
        let mut mirror = Mirror::default();
        until_shown(&mut list, &mut mirror, |m| m.names().len() == 40).await;
        assert_eq!(
            hub.allowed_namespaces("kind-test", &clients, &pods()),
            None,
            "cluster-wide {cluster_wide}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_review_the_cluster_refuses_leaves_all_namespaces_to_the_clusters_own_answer() {
    let fake = Fake::default();
    allowed_in_three(&fake);
    fake.state()
        .reviews_fail
        .insert(None, StatusCode::FORBIDDEN);
    fake.state().forbidden.insert("/api/v1/pods".to_owned());
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut list = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();

    until_shown(&mut list, &mut mirror, |m| m.status == Some(forbidden())).await;
    assert_eq!(
        mirror.parts,
        Some(Parts {
            count: 1,
            omitted: 0,
            unready: vec![PartState {
                part: Part::Cluster,
                state: forbidden(),
                shown: false,
            }],
        })
    );
    assert_eq!(hub.scopes(), [Scope::Cluster]);
    assert!(!list.resolved());
    assert_eq!(fake.count("selfsubjectaccessreviews"), 1);

    sleep(REFUSED_FOR - Duration::from_secs(1)).await;
    drop(hub.rows(query(&[])).await.unwrap());
    settle().await;
    assert_eq!(
        fake.count("selfsubjectaccessreviews"),
        1,
        "kept as long as a review's no"
    );
}

#[tokio::test(start_paused = true)]
async fn a_namespace_whose_review_does_not_answer_counts_as_allowed_and_the_next_list_asks_again() {
    let fake = Fake::default();
    forty_namespaces(&fake);
    for name in ["ns-05", "ns-31"] {
        fake.allow(Some(name), "list", "pods");
    }
    fake.state()
        .reviews_fail
        .insert(Some("ns-18".to_owned()), StatusCode::SERVICE_UNAVAILABLE);
    fake.state()
        .forbidden
        .insert("/api/v1/namespaces/ns-18/pods".to_owned());
    let (hub, _clients) = fake.hub(Budgets::default());
    let mut first = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();

    until_shown(&mut first, &mut mirror, |m| m.names().len() == 2).await;
    assert_eq!(
        mirror.parts,
        Some(Parts {
            count: 3,
            omitted: 37,
            unready: vec![namespace_part("ns-18", forbidden(), false)],
        }),
        "its part says its own state"
    );

    fake.state().reviews_fail.clear();
    let mut second = hub.rows(query(&[])).await.unwrap();
    let mut mirror = Mirror::default();
    until_shown(&mut second, &mut mirror, |m| {
        m.parts.as_ref().is_some_and(|parts| parts.count == 2)
    })
    .await;
    assert_eq!(
        mirror.parts,
        Some(Parts {
            count: 2,
            omitted: 38,
            unready: Vec::new(),
        }),
        "asked again, and the answer is the set"
    );
}

fn connecting(
    fake: &Fake,
    failure: ConnectError,
) -> (Hub, Arc<AtomicBool>, Arc<AtomicUsize>, Arc<Clients>) {
    let clients = fake.clients(Budgets::default());
    let down = Arc::new(AtomicBool::new(true));
    let tries = Arc::new(AtomicUsize::new(0));
    let connect: Connect = {
        let (down, tries, clients) = (Arc::clone(&down), Arc::clone(&tries), Arc::clone(&clients));
        Arc::new(move |_context| {
            tries.fetch_add(1, Ordering::Relaxed);
            let (clients, failure) = (Arc::clone(&clients), failure.clone());
            let down = down.load(Ordering::Relaxed);
            Box::pin(async move { if down { Err(failure) } else { Ok(clients) } })
        })
    };
    (Hub::new(connect), down, tries, clients)
}

#[tokio::test(start_paused = true)]
async fn all_namespaces_wait_for_what_does_not_answer_and_never_take_it_for_a_refusal() {
    let error = IpcError::new(
        ErrorCode::CredentialsPluginTimeout,
        "the credential plugin timed out",
    );
    for failing in ["the cluster-wide review", "the namespaces", "the clients"] {
        let says = |state: &ViewState| match failing {
            "the clients" => {
                *state
                    == ViewState::Error {
                        error: error.clone(),
                    }
            }
            _ => {
                matches!(state, ViewState::Connecting { .. })
                    && waits_on(state) == Some(ErrorCode::ServerUnavailable)
            }
        };
        let fake = Fake::default();
        allowed_in_three(&fake);
        let (hub, down, tries, _clients) = connecting(
            &fake,
            ConnectError::new(error.clone(), Class::Credential { unanswered: true }),
        );
        down.store(failing == "the clients", Ordering::Relaxed);
        match failing {
            "the cluster-wide review" => {
                let unavailable = StatusCode::SERVICE_UNAVAILABLE;
                fake.state().reviews_fail.insert(None, unavailable);
            }
            "the namespaces" => {
                let namespaces = "/api/v1/namespaces".to_owned();
                fake.state().no_endpoints.insert(namespaces);
            }
            _ => {}
        }
        let tried = || match failing {
            "the cluster-wide review" => fake.count("selfsubjectaccessreviews"),
            "the namespaces" => fake.count("/api/v1/namespaces?"),
            _ => tries.load(Ordering::Relaxed),
        };
        let mut list = hub.rows(query(&[])).await.unwrap();
        let mut mirror = Mirror::default();
        let first = list.state();
        let waiting_for_the_first_try = matches!(first, ViewState::Connecting { cause: None });
        assert!(
            says(&first) || waiting_for_the_first_try,
            "{failing}: {first:?}"
        );

        sleep(Duration::from_secs(60)).await;
        mirror.read(&list);
        let status = mirror.status.clone().expect("a batch came");
        assert!(says(&status), "{failing}: {status:?}");
        assert_eq!(
            hub.scopes(),
            [],
            "{failing}: no part, the cluster's included"
        );
        assert_eq!(fake.count("/api/v1/pods"), 0, "{failing}");
        assert!(tried() > 5, "{failing}: it asks again, with the backoff");

        down.store(false, Ordering::Relaxed);
        fake.state().reviews_fail.clear();
        fake.state().no_endpoints.clear();
        until_shown(&mut list, &mut mirror, |m| m.names().len() == 3).await;
        assert_eq!(mirror.parts, Some(three_of_forty()), "{failing}");
    }
}

#[tokio::test(start_paused = true)]
async fn all_namespaces_of_rejected_credentials_say_unauthorized_until_the_cluster_takes_them() {
    const REVIEW: &str = "selfsubjectaccessreviews";
    const NAMESPACES: &str = "/api/v1/namespaces?";
    for (rejected, once_a_try) in [
        ("the plugin", None),
        ("the cluster-wide review", Some(REVIEW)),
        ("the namespaces", Some(NAMESPACES)),
        ("a namespace's review", Some(NAMESPACES)),
    ] {
        let fake = Fake::default();
        allowed_in_three(&fake);
        fake.state().reviews_take = Duration::from_secs(1);
        let (hub, clients) = fake.hub(Budgets::default());
        {
            let mut state = fake.state();
            state.unauthorized.insert("/api/v1/pods".to_owned());
            match rejected {
                "the plugin" => state.plugin_timed_out = true,
                "the cluster-wide review" => {
                    state.reviews_fail.insert(None, StatusCode::UNAUTHORIZED);
                }
                "the namespaces" => {
                    state.unauthorized.insert("/api/v1/namespaces".to_owned());
                }
                _ => {
                    let namespace = Some("ns-18".to_owned());
                    state
                        .reviews_fail
                        .insert(namespace, StatusCode::UNAUTHORIZED);
                }
            }
        }
        let mut list = hub.rows(query(&[])).await.unwrap();
        until(&mut list, |state| *state == ViewState::Unauthorized).await;
        let sent = || fake.count(once_a_try.unwrap_or("/"));
        let before = sent();
        let changed = tokio::time::timeout(Duration::from_secs(600), list.changed()).await;
        assert!(changed.is_err(), "{rejected}: its tries say nothing else");
        let tries = sent() - before;
        let once_in_30_to_60_s = match once_a_try {
            Some(_) => 10..=20,
            None => 0..=0,
        };
        assert!(once_in_30_to_60_s.contains(&tries), "{rejected}: {tries}");
        assert_eq!(
            hub.scopes(),
            [],
            "{rejected}: no part, not even for the namespaces allowed"
        );
        let mut usage = clients.usage();
        let free = usage.wait_for(|usage| (usage.requests.held, usage.requests.queued) == (0, 0));
        let freed = tokio::time::timeout(Duration::from_secs(10), free)
            .await
            .is_ok();
        assert!(freed, "{rejected}: a try lets go of its slots");

        {
            let mut state = fake.state();
            state.plugin_timed_out = false;
            state.reviews_fail.clear();
            state.unauthorized.clear();
        }
        let mut mirror = Mirror::default();
        until_shown(&mut list, &mut mirror, |m| m.names().len() == 3).await;
        assert_eq!(mirror.parts, Some(three_of_forty()), "{rejected}");
    }
}

#[tokio::test(start_paused = true)]
async fn all_namespaces_of_rejected_credentials_are_asked_again_at_once_for_a_new_subscription() {
    let fake = Fake::default();
    allowed_in_three(&fake);
    let (hub, _clients) = fake.hub(Budgets::default());
    fake.state()
        .reviews_fail
        .insert(None, StatusCode::UNAUTHORIZED);
    let mut list = hub.rows(query(&[])).await.unwrap();
    until(&mut list, |state| *state == ViewState::Unauthorized).await;

    fake.state().reviews_fail.clear();
    let start = Instant::now();
    let mut again = hub.rows(query(&[])).await.unwrap();
    ready(&mut again).await;
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn a_list_that_is_gone_asks_nothing_more_with_the_credentials_the_cluster_rejected() {
    let fake = Fake::default();
    allowed_in_three(&fake);
    let (hub, _clients) = fake.hub(Budgets::default());
    fake.state().unauthorized.insert("/api/v1/pods".to_owned());
    fake.state()
        .reviews_fail
        .insert(None, StatusCode::UNAUTHORIZED);
    let mut list = hub.rows(query(&[])).await.unwrap();
    until(&mut list, |state| *state == ViewState::Unauthorized).await;
    drop(list);
    settle().await;
    let sent = fake.count("/");
    sleep(Duration::from_secs(300)).await;
    assert_eq!(fake.count("/"), sent);
}

fn not_trusted() -> IpcError {
    IpcError::new(
        ErrorCode::CredentialsUntrusted,
        "Twigo runs aws only once you trust it",
    )
}

fn why_clients_wait() -> [(ConnectError, IpcError); 2] {
    let invalid = IpcError::new(
        ErrorCode::ContextInvalid,
        "the certificate-authority file is gone",
    );
    [
        (
            ConnectError::new(not_trusted(), Class::Credential { unanswered: false }),
            not_trusted(),
        ),
        (ConnectError::new(invalid.clone(), Class::Refused), invalid),
    ]
}

#[tokio::test(start_paused = true)]
async fn a_list_whose_clients_cannot_be_had_says_why_as_an_error_and_connects_once_they_can() {
    for (cause, error) in why_clients_wait() {
        let fake = Fake::default();
        fake.add("pods", Some("a"), "p1");
        let (hub, down, tries, _clients) = connecting(&fake, cause);
        let mut pods = hub.rows(query(&["a"])).await.unwrap();
        let says = ViewState::Error { error };
        until(&mut pods, |state| *state == says).await;

        sleep(Duration::from_secs(60)).await;
        assert_eq!(pods.state(), says);
        let tried = tries.load(Ordering::Relaxed);
        assert!(
            tried > 5,
            "{says:?}: it asks again, with the backoff: {tried}"
        );

        down.store(false, Ordering::Relaxed);
        ready(&mut pods).await;
        assert_eq!(names(&pods), ["p1"], "{says:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_list_held_anew_while_its_clients_cannot_be_had_says_it_connects_and_tries_at_once() {
    for (cause, error) in why_clients_wait() {
        for listed in [false, true] {
            let fake = Fake::default();
            fake.add("pods", Some("a"), "p1");
            let (hub, down, _tries, _clients) = connecting(&fake, cause.clone());
            let says = ViewState::Error {
                error: error.clone(),
            };
            let mut first = hub.rows(query(&["a"])).await.unwrap();
            if listed {
                down.store(false, Ordering::Relaxed);
                ready(&mut first).await;
                down.store(true, Ordering::Relaxed);
                fake.end_watches();
            }
            until(&mut first, |state| *state == says).await;

            down.store(false, Ordering::Relaxed);
            let began = tokio::time::Instant::now();
            let mut second = hub.rows(query(&["a"])).await.unwrap();
            let connecting = if listed {
                ViewState::Stale { cause: None }
            } else {
                ViewState::Connecting { cause: None }
            };
            assert_eq!(second.state(), connecting, "{says:?}, listed: {listed}");
            ready(&mut second).await;
            assert!(
                began.elapsed() < Duration::from_millis(500),
                "{says:?}, listed: {listed}: it tried after {:?}, within the shortest backoff",
                began.elapsed()
            );
            assert_eq!(names(&second), ["p1"]);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn all_namespaces_whose_clients_cannot_be_had_say_why_as_an_error_and_come_once_they_can() {
    for (cause, error) in why_clients_wait() {
        let fake = Fake::default();
        allowed_in_three(&fake);
        let (hub, down, tries, _clients) = connecting(&fake, cause);
        let mut list = hub.rows(query(&[])).await.unwrap();
        let mut mirror = Mirror::default();
        let says = ViewState::Error { error };
        until_shown(&mut list, &mut mirror, |m| m.status.as_ref() == Some(&says)).await;

        sleep(Duration::from_secs(60)).await;
        mirror.read(&list);
        assert_eq!(mirror.status.as_ref(), Some(&says));
        assert_eq!(
            hub.namespaces("kind-test").await,
            Err(says.clone()),
            "the namespaces' own read says it too"
        );
        let tried = tries.load(Ordering::Relaxed);
        assert!(
            tried > 5,
            "{says:?}: it asks again, with the backoff: {tried}"
        );

        down.store(false, Ordering::Relaxed);
        until_shown(&mut list, &mut mirror, |m| m.names().len() == 3).await;
        assert_eq!(mirror.parts, Some(three_of_forty()), "{says:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_reader_of_a_list_with_no_part_sees_what_it_waits_on_change() {
    let fake = Fake::default();
    allowed_in_three(&fake);
    fake.state()
        .reviews_fail
        .insert(None, StatusCode::SERVICE_UNAVAILABLE);
    let error = IpcError::new(
        ErrorCode::CredentialsPluginTimeout,
        "the credential plugin timed out",
    );
    let (hub, down, ..) = connecting(
        &fake,
        ConnectError::new(error.clone(), Class::Credential { unanswered: true }),
    );
    down.store(false, Ordering::Relaxed);
    let mut list = hub.rows(query(&[])).await.unwrap();
    assert_eq!(list.state(), ViewState::Connecting { cause: None });

    down.store(true, Ordering::Relaxed);
    let says = ViewState::Error { error };
    until(&mut list, |state| *state == says).await;
}

#[tokio::test(start_paused = true)]
async fn all_namespaces_are_resolved_while_every_watch_is_taken() {
    let fake = Fake::default();
    forty_namespaces(&fake);
    fake.allow(Some("ns-05"), "list", "pods");
    let (hub, _clients) = fake.hub(budget(1));
    let mut other = hub.rows(query(&["ns-18"])).await.unwrap();
    ready(&mut other).await;
    let list = hub.rows(query(&[])).await.unwrap();

    sleep(Duration::from_secs(5)).await;
    let mut mirror = Mirror::default();
    mirror.read(&list);
    assert_eq!(mirror.status, Some(ViewState::Queued));
    assert_eq!(
        mirror.parts,
        Some(Parts {
            count: 1,
            omitted: 39,
            unready: vec![namespace_part("ns-05", ViewState::Queued, false)],
        }),
        "its part waits for a stream, the list does not wait to know it"
    );
}
