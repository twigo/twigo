//! The api client against an HTTP/2 server written frame by frame: a
//! request the server never processed goes again; a retired
//! connection takes no new request; a cold client opens one connection; a
//! watch connection carries what its SETTINGS allow, and one that fails its
//! watches before it answers any is a failed dial, in whichever order the
//! runtime's workers take them.

use std::collections::BTreeSet;
use std::time::Duration;

use futures::future::join_all;
use http::{Request, Response, StatusCode};
use kube::client::Body;
use tokio::time::Instant;
use twigo_kube::client::Clients;

use crate::frames::{
    ENHANCE_YOUR_CALM, NO_ERROR, Refusal, Server, clients, closing, get, holding, holding_first,
    serve, serve_each, watch,
};

async fn watching(clients: &Clients) -> Result<Response<Body>, kube::Error> {
    let request = Request::get("/api/v1/configmaps?watch=true")
        .body(Body::from(Vec::new()))
        .unwrap();
    clients.api.send(request).await
}

async fn watches(clients: &Clients, count: usize) -> Vec<Response<Body>> {
    join_all((0..count).map(|_| watching(clients)))
        .await
        .into_iter()
        .map(Result::unwrap)
        .collect()
}

fn connections(server: &Server) -> BTreeSet<usize> {
    let answered = server.answered.lock().unwrap();
    answered.iter().map(|(connection, _)| *connection).collect()
}

#[tokio::test]
async fn the_limit_a_settings_frame_advertises_is_read() {
    let server = holding(Some(3)).await;
    let clients = clients(&server);
    let _watches = watches(&clients, 7).await;
    assert_eq!(connections(&server).len(), 4, "two watches on each");
    assert_eq!(clients.usage().borrow().room, 2);
}

#[tokio::test]
async fn a_server_that_advertises_no_limit_takes_every_watch_on_one_connection() {
    let server = holding(None).await;
    let clients = clients(&server);
    let _watches = watches(&clients, 50).await;
    assert_eq!(connections(&server).len(), 1);
    assert_eq!(server.answered.lock().unwrap().len(), 50);
}

#[tokio::test]
async fn a_watch_refused_by_a_goaway_goes_on_a_new_connection() {
    let server = serve(Some(Refusal::GoAway {
        code: NO_ERROR,
        after: 1,
        watch: true,
    }))
    .await;
    let clients = clients(&server);
    let mut held = watches(&clients, 1).await;
    held.extend(watches(&clients, 1).await);
    held.extend(watches(&clients, 1).await);
    assert_eq!(*server.answered.lock().unwrap(), [(0, 1), (1, 1), (1, 3)]);
    assert_eq!(clients.connections().dialled(), 2);
}

#[tokio::test]
async fn a_watch_that_waited_for_a_dial_looks_for_room_before_the_dials_window() {
    let server = holding_first(2).await;
    let clients = clients(&server);
    let first = watching(&clients).await.unwrap();
    let dialling = tokio::spawn({
        let clients = clients.clone();
        async move { watching(&clients).await }
    });
    let reached = async {
        while server.held.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), reached)
        .await
        .expect("the dial reaches the server");
    let waiting = tokio::spawn({
        let clients = clients.clone();
        async move { watching(&clients).await }
    });
    let mut usage = clients.usage();
    let admitted = usage.wait_for(|usage| usage.watches.held == 3);
    tokio::time::timeout(Duration::from_secs(5), admitted)
        .await
        .expect("the next watch waits for the dial")
        .unwrap();

    drop(first);
    server.held.lock().unwrap().clear();
    let both = async { (dialling.await.unwrap(), waiting.await.unwrap()) };
    let (dialled, waited) = tokio::time::timeout(Duration::from_secs(5), both)
        .await
        .expect("both come back");
    dialled.expect_err("its dial fails");
    waited.expect("the first connection has room again");
    assert_eq!(*server.answered.lock().unwrap(), [(0, 1), (0, 3)]);
}

async fn watchers_for_3s(clients: &Clients, apart: Duration) -> u64 {
    let until = Instant::now() + Duration::from_secs(3);
    let watchers = (0..20).map(|watcher| {
        let clients = clients.clone();
        tokio::spawn(async move {
            tokio::time::sleep(apart * watcher).await;
            while Instant::now() < until {
                watching(&clients).await.expect_err("nothing answers");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        })
    });
    for watcher in join_all(watchers).await {
        watcher.unwrap();
    }
    clients.connections().dialled()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn watchers_of_a_server_that_processes_no_stream_dial_it_about_once_a_window() {
    let server = serve_each(Refusal::Unprocessed).await;
    let dialled = watchers_for_3s(&clients(&server), Duration::from_millis(25)).await;
    assert!(
        dialled <= 8,
        "{dialled} connections in 3 s, 6 at one a window"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn watchers_of_a_server_that_closes_each_connection_dial_it_about_once_a_window() {
    let server = serve_each(Refusal::Close).await;
    let dialled = watchers_for_3s(&clients(&server), Duration::ZERO).await;
    assert!(
        dialled <= 8,
        "{dialled} connections in 3 s, 6 at one a window"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn over_http1_a_watch_right_after_an_answer_that_closed_its_connection_is_answered() {
    let server = closing(StatusCode::TOO_MANY_REQUESTS).await;
    for _ in 0..20 {
        let clients = clients(&server);
        let second = tokio::spawn(async move {
            drop(watching(&clients).await.unwrap());
            watching(&clients).await.map(|answered| answered.status())
        });
        assert_eq!(
            second.await.unwrap().unwrap(),
            StatusCode::TOO_MANY_REQUESTS
        );
    }
}

#[tokio::test]
async fn a_stream_above_a_graceful_goaway_goes_again_on_a_new_connection() {
    let server = serve(Some(Refusal::GoAway {
        code: NO_ERROR,
        after: 1,
        watch: false,
    }))
    .await;
    let clients = clients(&server);
    assert_eq!(get(&clients, "/first").await.unwrap(), "ok");
    assert_eq!(get(&clients, "/second").await.unwrap(), "ok");
    assert_eq!(*server.answered.lock().unwrap(), [(0, 1), (1, 1)]);
    assert_eq!(clients.connections().dialled(), 2);
}

#[tokio::test]
async fn retries_after_a_goaway_open_one_connection() {
    let server = serve(Some(Refusal::GoAway {
        code: NO_ERROR,
        after: 10,
        watch: true,
    }))
    .await;
    let clients = clients(&server);
    let _watch = watch(&clients).await;
    let answers = join_all((0..10).map(|_| get(&clients, "/again"))).await;
    assert!(answers.iter().all(Result::is_ok));
    assert_eq!(server.answered.lock().unwrap().len(), 11);
    assert_eq!(clients.connections().dialled(), 2);
}

#[tokio::test]
async fn requests_that_go_together_outlast_a_server_that_closes_each_connection() {
    let server = serve_each(Refusal::GoAway {
        code: NO_ERROR,
        after: 1,
        watch: false,
    })
    .await;
    let clients = clients(&server);
    let answers = join_all((0..4).map(|_| get(&clients, "/again"))).await;
    assert!(answers.iter().all(Result::is_ok), "{answers:?}");
    assert_eq!(connections(&server).len(), 4, "each answers one");
}

#[tokio::test]
async fn a_refused_stream_goes_again_on_the_same_connection() {
    let server = serve(Some(Refusal::Reset)).await;
    let clients = clients(&server);
    assert_eq!(get(&clients, "/first").await.unwrap(), "ok");
    assert_eq!(get(&clients, "/second").await.unwrap(), "ok");
    assert_eq!(*server.answered.lock().unwrap(), [(0, 1), (0, 5)]);
    assert_eq!(clients.connections().dialled(), 1);
}

#[tokio::test]
async fn a_stream_above_a_goaway_with_an_error_goes_again_too() {
    let server = serve(Some(Refusal::GoAway {
        code: ENHANCE_YOUR_CALM,
        after: 1,
        watch: false,
    }))
    .await;
    let clients = clients(&server);
    assert_eq!(get(&clients, "/first").await.unwrap(), "ok");
    assert_eq!(get(&clients, "/second").await.unwrap(), "ok");
    assert_eq!(*server.answered.lock().unwrap(), [(0, 1), (1, 1)]);
}

#[tokio::test]
async fn a_request_the_server_may_have_processed_fails() {
    let server = serve(Some(Refusal::Drop {
        code: ENHANCE_YOUR_CALM,
    }))
    .await;
    let clients = clients(&server);
    get(&clients, "/first")
        .await
        .expect_err("its stream is the last the GOAWAY names");
    assert_eq!(clients.connections().dialled(), 1);
}

#[tokio::test]
async fn a_connection_retired_during_its_first_request_takes_no_other() {
    let server = serve(Some(Refusal::Delay(Duration::from_secs(1)))).await;
    let clients = clients(&server);
    let second = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        clients.connections().retire();
        get(&clients, "/second").await
    };
    let (first, second) = tokio::join!(get(&clients, "/first"), second);
    assert_eq!(
        (first.unwrap(), second.unwrap()),
        ("ok".into(), "ok".into())
    );
    let answered = server.answered.lock().unwrap().clone();
    assert!(answered.contains(&(1, 1)), "{answered:?}");
}

#[tokio::test]
async fn concurrent_first_requests_open_one_connection() {
    let server = serve(None).await;
    let clients = clients(&server);
    let answers = join_all((0..10).map(|_| get(&clients, "/again"))).await;
    assert!(
        answers
            .iter()
            .all(|answer| answer.as_deref().is_ok_and(|text| text == "ok"))
    );
    assert_eq!(clients.connections().dialled(), 1);
}

#[tokio::test]
async fn a_retired_connection_takes_no_new_request_and_closes_when_idle() {
    let server = serve(None).await;
    let clients = clients(&server);
    let retired = clients.connections().retired();
    assert_eq!(get(&clients, "/first").await.unwrap(), "ok");

    clients.connections().retire();
    assert!(retired.has_changed().unwrap());
    let answers = join_all((0..10).map(|_| get(&clients, "/again"))).await;
    assert!(answers.iter().all(Result::is_ok));
    assert_eq!(clients.connections().dialled(), 2);
    assert!(
        server.answered.lock().unwrap()[1..]
            .iter()
            .all(|(connection, _)| *connection == 1)
    );

    tokio::time::timeout(Duration::from_secs(5), async {
        while clients.connections().open() > 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the retired connection closes once nothing uses it");
}

#[tokio::test]
#[ignore = "takes 35 s, for the 30 s ping interval"]
async fn an_idle_connection_is_pinged() {
    let server = serve(None).await;
    let clients = clients(&server);
    assert_eq!(get(&clients, "/first").await.unwrap(), "ok");
    tokio::time::sleep(Duration::from_secs(35)).await;
    assert!(server.pings.load(std::sync::atomic::Ordering::SeqCst) >= 1);
    assert_eq!(get(&clients, "/again").await.unwrap(), "ok");
    assert_eq!(clients.connections().dialled(), 1);
}

#[tokio::test]
async fn requests_that_waited_for_a_failed_first_connection_go_at_once() {
    // Accepts and never answers, so every TLS handshake runs into the
    // connect timeout.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let mut held = Vec::new();
        loop {
            held.push(listener.accept().await.unwrap());
        }
    });
    let mut config = kube::Config::new(format!("https://localhost:{port}").parse().unwrap());
    config.connect_timeout = Some(Duration::from_secs(1));
    let clients = twigo_kube::client::Clients::new(
        &config,
        twigo_kube::client::Gate::unrestricted(),
        Default::default(),
    )
    .unwrap();

    let started = std::time::Instant::now();
    let answers = join_all((0..5).map(|_| get(&clients, "/version"))).await;
    assert!(answers.iter().all(Result::is_err));
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}: one dial after another",
        started.elapsed()
    );
}

/// A request that comes while the first connection is past TLS but not yet
/// in hyper-util's pool would dial a connection of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_during_the_first_handshake_keeps_to_one_connection() {
    for _ in 0..50 {
        let server = serve(None).await;
        let clients = std::sync::Arc::new(clients(&server));
        let early = {
            let clients = std::sync::Arc::clone(&clients);
            tokio::spawn(async move {
                while clients.connections().open() == 0 {
                    tokio::task::yield_now().await;
                }
                get(&clients, "/early").await
            })
        };
        assert!(get(&clients, "/first").await.is_ok());
        assert!(early.await.unwrap().is_ok());
        assert_eq!(clients.connections().dialled(), 1);
    }
}
