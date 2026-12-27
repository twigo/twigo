//! An extension over a cluster's own custom resource: the kind it places, its list's Health and
//! its object's page.
//!
//! TWIGO_TEST_KUBECONFIG=… cargo test -p twigo-core --features live --test live extensions:: -- --ignored

use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use k8s_openapi::api::core::v1::Namespace;
use k8s_openapi::apiextensions_apiserver::pkg::apis::apiextensions::v1::CustomResourceDefinition;
use kube::Api;
use kube::api::{ApiResource, DeleteParams, DynamicObject, PostParams};
use kube::core::GroupVersionKind;
use serde_json::json;
use tokio::sync::{mpsc, watch};
use twigo_core::testing::TestCore;
use twigo_env::{ShellEnv, Status};
use twigo_ipc::{
    Ack, Cell, CountKinds, CountedKind, ExtensionFile, FirstRows, Gvr, KindCount, ListQuery,
    ObjectParts, ObjectQuery, OpenObject, Span,
};
use twigo_kube::testing::unique;

const WAIT: Duration = Duration::from_secs(60);

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn an_extension_places_a_custom_kind_and_tells_its_health_and_page() {
    let twigo_kube::testing::Cluster {
        path,
        context,
        config,
        ..
    } = twigo_kube::testing::cluster().await;
    let admin = kube::Client::try_from(config).unwrap();
    let suffix = unique();
    let (group, namespace) = (format!("w{suffix}.example.com"), format!("ext-{suffix}"));
    let crd: CustomResourceDefinition = serde_json::from_value(json!({
        "metadata": { "name": format!("widgets.{group}") },
        "spec": {
            "group": group,
            "scope": "Namespaced",
            "names": { "plural": "widgets", "singular": "widget", "kind": "Widget" },
            "versions": [{
                "name": "v1",
                "served": true,
                "storage": true,
                "schema": { "openAPIV3Schema": {
                    "type": "object",
                    "x-kubernetes-preserve-unknown-fields": true,
                } },
                "additionalPrinterColumns": [
                    { "name": "Phase", "type": "string", "jsonPath": ".status.phase" },
                ],
            }],
        },
    }))
    .unwrap();
    let crds = Api::<CustomResourceDefinition>::all(admin.clone());
    crds.create(&PostParams::default(), &crd).await.unwrap();
    let namespaces = Api::<Namespace>::all(admin.clone());
    let created = serde_json::from_value(json!({ "metadata": { "name": namespace } })).unwrap();
    namespaces
        .create(&PostParams::default(), &created)
        .await
        .unwrap();
    let resource = ApiResource::from_gvk_with_plural(
        &GroupVersionKind::gvk(&group, "v1", "Widget"),
        "widgets",
    );
    let widgets = Api::<DynamicObject>::namespaced_with(admin.clone(), &namespace, &resource);
    let widget: DynamicObject = serde_json::from_value(json!({
        "apiVersion": format!("{group}/v1"),
        "kind": "Widget",
        "metadata": { "name": "w" },
        "status": { "phase": "Broken" },
    }))
    .unwrap();
    tokio::time::timeout(WAIT, async {
        while widgets
            .create(&PostParams::default(), &widget)
            .await
            .is_err()
        {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    })
    .await
    .expect("the CRD is served");

    let dir = tempfile::tempdir().unwrap();
    let test = TestCore::new(dir.path());
    let folder = test.config_dir().join("extensions/widgets");
    std::fs::create_dir_all(&folder).unwrap();
    let extension = format!(
        r#"title: Widgets
version: 0.1.0
twigo: ">=0.1"
summary: Widgets.
kinds:
  - group: {group}
    kind: Widget
    resource: widgets
    versions: [v1]
    place: {{ group: Widgets, title: Widgets }}
    health: "${{cells.Phase == 'Broken' ? 'failing' : 'healthy'}}"
    overview:
      sentence: "It is ${{object.status.phase}}"
"#
    );
    std::fs::write(folder.join("extension.yaml"), extension).unwrap();
    let (core, windows) = test.core();
    let space = core.state().open_space(&context).id;
    let env = ShellEnv::from_iter(Vec::<(OsString, OsString)>::new());
    let (_status, followed) = watch::channel(Status::Resolved(Arc::new(env)));
    let core = core.start_for_tests(followed, Some(path));
    let window = windows.open("main");

    let installed = core.follow_extensions(&window, |_| true).await.installed;
    let ExtensionFile::Used { kinds, .. } = &installed[0].file else {
        panic!("{installed:?}");
    };
    assert_eq!(kinds[0].place.as_ref().unwrap().title, "Widgets");
    let gvr = Gvr {
        group: group.clone(),
        version: "v1".to_owned(),
        resource: "widgets".to_owned(),
    };
    let counted = core
        .kinds_count(CountKinds {
            space: space.clone(),
            namespaces: vec![namespace.clone()],
            kinds: vec![CountedKind {
                gvr: gvr.clone(),
                namespaced: true,
            }],
        })
        .await
        .unwrap();
    assert_eq!(
        counted,
        [KindCount::Counted {
            count: 1,
            whole: false
        }]
    );

    let query = ListQuery {
        space: space.clone(),
        gvr: gvr.clone(),
        namespaced: true,
        namespaces: vec![namespace.clone()],
        label_selector: None,
        field_selector: None,
        owners: None,
        text: None,
        name_only: false,
        columns: None,
        sort: None,
        count_by: None,
        group_by: None,
        values: None,
        annotated: false,
    };
    let listed = core
        .list_query(FirstRows { query, rows: 10 })
        .await
        .unwrap();
    let at = listed
        .columns
        .iter()
        .position(|column| column.name == "Health")
        .expect("the rule tells a Health column");
    assert_eq!(listed.rows[0].cells[at], Cell::Text("failing".to_owned()));

    let object = ObjectQuery {
        space,
        gvr,
        namespaced: true,
        namespace: Some(namespace.clone()),
        name: "w".to_owned(),
    };
    let parts = ObjectParts {
        overview: true,
        manifest: false,
        events: false,
        related: false,
        usage: false,
        history: false,
    };
    let (sender, mut batches) = mpsc::unbounded_channel();
    let id = core
        .object_open(&window, OpenObject { object, parts }, move |batch| {
            sender.send(batch).is_ok()
        })
        .await
        .unwrap();
    let sentence = vec![Span::Text {
        text: "It is Broken".to_owned(),
    }];
    tokio::time::timeout(WAIT, async {
        loop {
            let batch = batches.recv().await.expect("the object is open");
            window.object_ack(Ack { id, seq: batch.seq }).unwrap();
            let said = batch.overview.map(|overview| overview.header.sentence);
            if said.as_ref() == Some(&sentence) {
                return;
            }
        }
    })
    .await
    .expect("the page says what the extension says");

    namespaces
        .delete(&namespace, &DeleteParams::default())
        .await
        .unwrap();
    crds.delete(&format!("widgets.{group}"), &DeleteParams::default())
        .await
        .unwrap();
}
