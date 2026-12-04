//! Records the resources the webview's tests read from a kind or kwok
//! cluster's discovery, as `resources_watch` answers them.
//!
//! TWIGO_TEST_KUBECONFIG=… cargo run -p twigo-kube --example record_discovery
#![expect(clippy::print_stdout, reason = "an example's output is its result")]

use std::path::Path;

use twigo_kube::discovery::Discovery;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let clients = twigo_kube::testing::cluster().await.clients();
    let discovery = Discovery::refresh(&clients.api, None)
        .await
        .unwrap()
        .expect("a first refresh answers");
    let json = serde_json::to_string_pretty(&discovery.resources()).expect("resources serialize");
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/protocol/src/testing/fixtures/resources.json");
    std::fs::write(&file, json + "\n").expect("write the resources");
    println!("{}", file.display());
}
