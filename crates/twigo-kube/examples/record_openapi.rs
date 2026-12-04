//! Records what the OpenAPI tests read from a kind cluster that has kwok's
//! CRDs (`bench/cluster.sh`): the index and the documents of `apis/apps/v1`
//! and of kwok's group, as the server sent them, into
//! `crates/twigo-apply/tests/fixtures/openapi`.
//!
//! TWIGO_TEST_KUBECONFIG=… cargo run -p twigo-kube --example record_openapi
#![expect(clippy::print_stdout, reason = "an example's output is its result")]

use std::path::Path;

use http::Request;
use http_body_util::BodyExt;
use kube::Client;
use kube::client::Body;
use serde_json::Value;

const DOCUMENTS: [&str; 2] = ["apis/apps/v1", "apis/kwok.x-k8s.io/v1alpha1"];

async fn get(client: &Client, path: &str) -> Vec<u8> {
    let request = Request::get(path)
        .header("Accept", "application/json")
        .body(Body::from(Vec::new()))
        .unwrap();
    let response = client.send(request).await.unwrap();
    assert!(
        response.status().is_success(),
        "{path}: {}",
        response.status()
    );
    response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec()
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let clients = twigo_kube::testing::cluster().await.clients();

    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../twigo-apply/tests/fixtures/openapi");
    std::fs::create_dir_all(&fixtures).unwrap();
    let index = get(&clients.api, "/openapi/v3").await;
    std::fs::write(fixtures.join("index.json"), &index).unwrap();
    let listed: Value = serde_json::from_slice(&index).unwrap();
    for document in DOCUMENTS {
        let url = listed["paths"][document]["serverRelativeURL"]
            .as_str()
            .unwrap_or_else(|| panic!("the cluster serves no {document}"));
        let file = format!("{}.json", document.replace('/', "-"));
        std::fs::write(fixtures.join(&file), get(&clients.api, url).await).unwrap();
        println!("{}", fixtures.join(file).display());
    }
}
