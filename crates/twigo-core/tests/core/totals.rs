//! The counts of a space's kinds, over the cache's fake.
//!
//! cargo test -p twigo-core --test core totals::

use twigo_core::testing::{self, Cluster};
use twigo_ipc::{CountKinds, CountedKind, ErrorCode, Gvr, KindCount};

fn configmaps(space: &str, namespaces: &[&str]) -> CountKinds {
    CountKinds {
        space: space.to_owned(),
        namespaces: namespaces.iter().map(|name| (*name).to_owned()).collect(),
        kinds: vec![CountedKind {
            gvr: Gvr {
                group: String::new(),
                version: "v1".to_owned(),
                resource: "configmaps".to_owned(),
            },
            namespaced: true,
        }],
    }
}

#[tokio::test]
async fn the_first_count_of_a_space_waits_for_the_clients_of_its_context() {
    let cluster = Cluster::default();
    for (namespace, name) in [("a", "one"), ("a", "two"), ("b", "one")] {
        cluster.fake.add("configmaps", Some(namespace), name);
    }
    let data = tempfile::tempdir().unwrap();
    let (core, _) = cluster
        .core(&testing::kubeconfig(&[], None), data.path())
        .await;
    let unopened = core.kinds_count(configmaps("kind-a", &[])).await;
    assert_eq!(unopened.unwrap_err().code, ErrorCode::SpaceNotFound);

    core.space_open("kind-a").await.unwrap();
    let counted = |count| KindCount::Counted {
        count,
        whole: false,
    };
    let counts = core.kinds_count(configmaps("kind-a", &["a"])).await;
    assert_eq!(counts.unwrap(), [counted(2)]);
    let counts = core.kinds_count(configmaps("kind-a", &[])).await;
    assert_eq!(counts.unwrap(), [counted(3)]);
}
