use twigo_core::testing;

#[tokio::test]
async fn the_version_says_a_stream_asks_create_by_the_release_a_server_emulates() {
    let cluster = testing::Cluster::default();
    let data = tempfile::tempdir().unwrap();
    let (core, _windows) = cluster
        .core(&testing::kubeconfig(&[], None), data.path())
        .await;
    cluster.fake.state().git_version = Some("v1.35.0".to_owned());

    let plain = core.cluster_version("kind-a").await.unwrap();
    assert_eq!(plain.git_version, "v1.35.0");
    assert!(plain.stream_needs_create);

    cluster.fake.state().emulating = Some((1, 34));
    let emulating = core.cluster_version("kind-a").await.unwrap();
    assert_eq!(emulating.git_version, "v1.35.0");
    assert!(!emulating.stream_needs_create);
}
