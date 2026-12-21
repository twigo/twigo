use std::time::{SystemTime, UNIX_EPOCH};

use k8s_openapi::api::core::v1::{Namespace, PodTemplate};
use kube::Api;
use kube::api::{DeleteParams, ListParams, PostParams};
use serde_json::json;
use twigo_cache::once::Here;
use twigo_cache::totals;
use twigo_ipc::{CountedKind, Gvr, KindCount};

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn a_kind_is_counted_in_one_namespace_and_in_all_by_a_list_of_one() {
    let clients = twigo_kube::testing::cluster().await.clients();
    let namespaces = Api::<Namespace>::all(clients.api.clone());
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let names = ["a", "b"].map(|name| format!("totals-{name}-{nanos}"));
    for (name, templates) in names.iter().zip([3, 2]) {
        let namespace = json!({ "metadata": { "name": name } });
        namespaces
            .create(
                &PostParams::default(),
                &serde_json::from_value(namespace).unwrap(),
            )
            .await
            .unwrap();
        let api = Api::<PodTemplate>::namespaced(clients.api.clone(), name);
        for at in 0..templates {
            let template = json!({
                "metadata": { "name": format!("template-{at}") },
                "template": { "spec": { "containers": [{ "name": "app", "image": "fake" }] } },
            });
            api.create(
                &PostParams::default(),
                &serde_json::from_value(template).unwrap(),
            )
            .await
            .unwrap();
        }
    }

    let kinds = [CountedKind {
        gvr: Gvr {
            group: String::new(),
            version: "v1".to_owned(),
            resource: "podtemplates".to_owned(),
        },
        namespaced: true,
    }];
    let counted = |count| KindCount::Counted {
        count,
        whole: false,
    };
    let one = totals::count(&clients, &kinds, &names[..1], &Here).await;
    assert_eq!(one, [counted(3)]);
    let both = totals::count(&clients, &kinds, &names, &Here).await;
    assert_eq!(both, [counted(5)]);
    let listed = Api::<PodTemplate>::all(clients.api.clone())
        .list(&ListParams::default())
        .await
        .unwrap()
        .items
        .len();
    let all = totals::count(&clients, &kinds, &[], &Here).await;
    assert_eq!(all, [counted(u32::try_from(listed).unwrap())]);

    for name in &names {
        namespaces
            .delete(name, &DeleteParams::default())
            .await
            .unwrap();
    }
}
