use std::time::{Duration, SystemTime, UNIX_EPOCH};

use http::{Request, Version};
use k8s_openapi::api::core::v1::Namespace;
use kube::api::{DeleteParams, PostParams};
use kube::{Api, Client};
use serde_json::json;
use twigo_cache::request::{self, Collection, WatchFrom};

async fn api() -> (Client, u16) {
    let twigo_kube::testing::Cluster { config, .. } = twigo_kube::testing::cluster().await;
    let port = config.cluster_url.port_u16().expect("an explicit API port");
    (twigo_kube::testing::clients(&config).api, port)
}

fn connections(port: u16) -> usize {
    let output = std::process::Command::new("lsof")
        .args([
            "-nP",
            "-a",
            "-p",
            &std::process::id().to_string(),
            &format!("-iTCP:{port}"),
            "-sTCP:ESTABLISHED",
            "-Fn",
        ])
        .output()
        .expect("lsof");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.starts_with('n'))
        .count()
}

async fn namespace(client: &Client, prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let name = format!("{prefix}-{nanos}");
    let namespace: Namespace =
        serde_json::from_value(json!({ "metadata": { "name": name } })).unwrap();
    Api::<Namespace>::all(client.clone())
        .create(&PostParams::default(), &namespace)
        .await
        .unwrap();
    name
}

async fn delete_namespace(client: &Client, name: &str) {
    Api::<Namespace>::all(client.clone())
        .delete(name, &DeleteParams::default())
        .await
        .unwrap();
}

async fn version(client: &Client) -> Version {
    let request = Request::get("/version").body(Vec::new()).unwrap();
    client
        .send(request.map(Into::into))
        .await
        .unwrap()
        .version()
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn watches_past_a_connections_streams_take_another_and_a_request_answers() {
    let (api, port) = api().await;
    let ns = namespace(&api, "streams").await;
    let path = format!("/api/v1/namespaces/{ns}/pods");
    let opened = tokio::time::timeout(Duration::from_secs(30), async {
        let mut watches = Vec::new();
        for _ in 0..100 {
            let watch = request::watch(
                &Collection::table(&path),
                WatchFrom::ResourceVersion("0"),
                120,
            )
            .unwrap();
            watches.push(api.request_stream(watch).await.unwrap());
        }
        watches
    });
    let mut watches = opened.await.expect("100 watches open within 30 s");
    assert_eq!(
        connections(port),
        3,
        "the api connection, and watch connections of 99 and 1; lsof counts the whole process, so this binary holds one test"
    );
    let answered = tokio::time::timeout(Duration::from_secs(5), version(&api)).await;
    assert_eq!(answered.expect("a GET answers meanwhile"), Version::HTTP_2);

    watches.pop();
    tokio::time::timeout(Duration::from_secs(10), async {
        while connections(port) > 2 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the watch connection that carries no watch closes");

    drop(watches);
    delete_namespace(&api, &ns).await;
}
