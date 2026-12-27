use serde_json::{Value, json};
use twigo_ipc::{
    ExtensionPreview, Gvr, PreviewCounts, PreviewExtension, PreviewOf, PreviewRow, Printed,
    RowHealth,
};

use super::*;
use crate::testing::Cluster;

const GADGETS: &str =
    "    reads:\n      gadgets: { group: example.com, version: v1, resource: gadgets }\n";

fn widgets(says: &str) -> String {
    let health =
        "cells.Phase == 'Broken' ? 'failing' : cells.Phase == 'Waiting' ? 'pending' : 'healthy'";
    format!(
        "title: Widgets\nversion: 0.1.0\ntwigo: \">=0.1\"\nsummary: Widgets.\nkinds:\n  \
         - group: example.com\n    kind: Widget\n    resource: widgets\n    versions: [v1]\n    \
         place: {{ group: Widgets, title: Widgets }}\n    health: \"${{{health}}}\"\n{GADGETS}    \
         overview:\n      sentence: \"{says} ${{lists.gadgets.size()}} gadgets\"\n"
    )
}

fn object(kind: &str, namespace: &str, name: &str, phase: &str) -> Value {
    json!({
        "apiVersion": "example.com/v1",
        "kind": kind,
        "metadata": { "name": name, "namespace": namespace },
        "status": { "phase": phase },
    })
}

fn cluster(widgets: &[(&str, &str, &str)]) -> Cluster {
    let cluster = Cluster::default();
    cluster.fake.print(
        "example.com",
        "widgets",
        &[("Name", "string"), ("Phase", "string")],
        |object| {
            vec![
                object["metadata"]["name"].clone(),
                object["status"]["phase"].clone(),
            ]
        },
    );
    for &(namespace, name, phase) in widgets {
        let widget = object("Widget", namespace, name, phase);
        cluster
            .fake
            .put("example.com", "widgets", Some(namespace), widget);
    }
    for (namespace, name) in [("a", "one"), ("a", "two"), ("b", "one")] {
        let gadget = object("Gadget", namespace, name, "Running");
        cluster
            .fake
            .put("example.com", "gadgets", Some(namespace), gadget);
    }
    cluster
}

async fn opened(cluster: &Cluster, data: &Path) -> Started {
    let (core, _) = cluster.core(&testing::kubeconfig(&[], None), data).await;
    core.space_open("kind-a").await.unwrap();
    core
}

fn own(data: &Path, text: &str) {
    write(&data.join("settings/extensions/widgets"), FILE, text);
}

fn of(namespaces: &[&str]) -> Option<PreviewOf> {
    Some(PreviewOf {
        space: "kind-a".to_owned(),
        namespaces: namespaces.iter().map(|name| (*name).to_owned()).collect(),
        gvr: Gvr {
            group: "example.com".to_owned(),
            version: "v1".to_owned(),
            resource: "widgets".to_owned(),
        },
        namespaced: true,
    })
}

async fn preview(core: &Core, name: &str, of: Option<PreviewOf>) -> Option<ExtensionPreview> {
    let name = name.to_owned();
    let request = PreviewExtension { name, of };
    core.extension_preview(request).await.unwrap()
}

fn rows(preview: &ExtensionPreview) -> Vec<(String, Option<RowHealth>)> {
    let rows = preview.rows.iter();
    rows.map(|row| (row.name.clone(), row.health)).collect()
}

fn page(row: &PreviewRow) -> String {
    serde_json::to_string(&row.overview).unwrap()
}

fn phase(value: &str) -> Vec<Printed> {
    vec![Printed {
        column: "Phase".to_owned(),
        value: value.to_owned(),
    }]
}

const FAILING: Option<RowHealth> = Some(RowHealth::Failing);
const PENDING: Option<RowHealth> = Some(RowHealth::Pending);
const HEALTHY: Option<RowHealth> = Some(RowHealth::Healthy);

fn row(name: &str, health: Option<RowHealth>) -> (String, Option<RowHealth>) {
    (name.to_owned(), health)
}

#[tokio::test]
async fn the_preview_is_the_first_few_objects_the_worst_first_each_with_its_page() {
    let cluster = cluster(&[
        ("a", "fine1", "Running"),
        ("b", "broken", "Broken"),
        ("a", "waiting", "Waiting"),
        ("a", "torn", "Broken"),
        ("b", "fine0", "Running"),
        ("a", "fine3", "Running"),
        ("a", "fine2", "Running"),
        ("b", "fine4", "Running"),
    ]);
    let data = tempfile::tempdir().unwrap();
    own(data.path(), &widgets("It has"));
    let core = opened(&cluster, data.path()).await;
    cluster.sent();

    let seen = preview(&core, "widgets", of(&[])).await.unwrap();

    assert!(seen.yours);
    let counts = PreviewCounts {
        failing: 2,
        pending: 1,
    };
    assert_eq!((seen.total, seen.counts), (8, Some(counts)));
    assert_eq!(
        rows(&seen),
        [
            row("torn", FAILING),
            row("broken", FAILING),
            row("waiting", PENDING),
            row("fine1", HEALTHY),
            row("fine2", HEALTHY),
            row("fine3", HEALTHY),
        ]
    );
    assert!(page(&seen.rows[0]).contains("It has 2 gadgets"));
    assert!(page(&seen.rows[1]).contains("It has 1 gadgets"));
    let printed = &seen.rows[0].overview.header.printed;
    assert!(printed.contains(&phase("Broken")[0]), "{printed:?}");
    let gadgets = cluster.sent();
    let gadgets = gadgets.iter().filter(|uri| uri.contains("/gadgets"));
    assert_eq!(gadgets.count(), 2, "one read for each namespace");
}

#[tokio::test]
async fn counts_come_only_where_every_object_was_read() {
    let names: Vec<String> = (0..150).map(|number| format!("w{number:03}")).collect();
    let many: Vec<_> = names.iter().map(|name| ("a", &**name, "Broken")).collect();
    let cluster = cluster(&many);
    let data = tempfile::tempdir().unwrap();
    own(data.path(), &widgets("It has"));
    let core = opened(&cluster, data.path()).await;

    let seen = preview(&core, "widgets", of(&[])).await.unwrap();
    assert_eq!((seen.total, seen.counts, seen.rows.len()), (150, None, 6));

    let unsaid = "/apis/example.com/v1/widgets".to_owned();
    cluster.fake.state().remaining_unsaid.insert(unsaid);
    let seen = preview(&core, "widgets", of(&[])).await.unwrap();
    assert_eq!((seen.total, seen.counts), (100, None), "what was read");
}

#[tokio::test]
async fn each_namespace_of_the_space_is_read_and_no_other() {
    let cluster = cluster(&[
        ("a", "torn", "Broken"),
        ("b", "other", "Broken"),
        ("c", "waiting", "Waiting"),
    ]);
    let data = tempfile::tempdir().unwrap();
    own(data.path(), &widgets("It has"));
    let core = opened(&cluster, data.path()).await;

    let seen = preview(&core, "widgets", of(&["c", "a"])).await.unwrap();

    let counts = PreviewCounts {
        failing: 1,
        pending: 1,
    };
    assert_eq!((seen.total, seen.counts), (2, Some(counts)));
    assert_eq!(rows(&seen), [row("torn", FAILING), row("waiting", PENDING)]);
}

fn installed_with_examples(data: &Path) {
    let gadget = json!({ "metadata": { "name": "one", "namespace": "demo" } });
    let entry: Entry = serde_json::from_value(json!({
        "name": "widgets",
        "extension": widgets("It has"),
        "icon": null,
        "examples": [
            {
                "object": object("Widget", "demo", "sound", "Running"),
                "cells": { "Name": "sound", "Phase": "Running", "Age": "3d" },
                "lists": { "gadgets": [] },
                "now": "2026-01-02T03:04:05Z",
            },
            { "object": object("Gadget", "demo", "one", "Broken") },
            {
                "object": object("Widget", "demo", "torn", "Broken"),
                "cells": { "Name": "torn", "Phase": "Broken", "Age": "3d" },
                "lists": { "gadgets": [gadget, gadget] },
            },
        ],
    }))
    .unwrap();
    let installed = Installed {
        given: Extension::read("widgets", &entry.extension).map(Arc::new),
        entry: Arc::new(entry),
    };
    let held = BTreeMap::from([("widgets".to_owned(), installed)]);
    store::save(&data.join("extensions.json"), &held).unwrap();
}

#[tokio::test]
async fn the_examples_stand_in_where_no_object_is_at_hand() {
    let data = tempfile::tempdir().unwrap();
    installed_with_examples(data.path());
    let empty = cluster(&[]);
    let core = opened(&empty, data.path()).await;

    let seen = preview(&core, "widgets", None).await.unwrap();

    assert!(!seen.yours);
    assert_eq!((seen.total, seen.counts), (2, None));
    assert_eq!(rows(&seen), [row("torn", FAILING), row("sound", HEALTHY)]);
    assert!(page(&seen.rows[0]).contains("It has 2 gadgets"));
    assert!(page(&seen.rows[1]).contains("It has 0 gadgets"));
    assert_eq!(seen.rows[1].overview.header.printed, phase("Running"));

    let without = preview(&core, "widgets", of(&[])).await;
    assert_eq!(without.as_ref(), Some(&seen), "no object");
    empty.fake.put(
        "example.com",
        "widgets",
        Some("a"),
        object("Widget", "a", "w", "Broken"),
    );
    assert!(preview(&core, "widgets", of(&[])).await.unwrap().yours);
    let path = "/apis/example.com/v1/widgets".to_owned();
    empty.fake.state().forbidden.insert(path);
    let refused = preview(&core, "widgets", of(&[])).await;
    assert_eq!(refused.as_ref(), Some(&seen), "a read refused");
    let mut unopened = of(&[]);
    unopened.as_mut().unwrap().space = "kind-b".to_owned();
    let unopened = preview(&core, "widgets", unopened).await;
    assert_eq!(unopened, Some(seen), "a space not open");
}

fn offer(name: &str, says: &str) -> Entry {
    Entry {
        name: name.to_owned(),
        extension: widgets(says),
        icon: None,
        examples: Vec::new(),
    }
}

#[tokio::test]
async fn the_offered_extension_is_previewed_in_place_of_the_installed_one() {
    let cluster = cluster(&[("a", "torn", "Broken")]);
    let data = tempfile::tempdir().unwrap();
    installed_with_examples(data.path());
    let served = Served::start(&[offer("widgets", "Now it has"), offer("gizmos", "Gizmos:")]).await;
    let core = opened(&cluster, data.path()).await;
    core.set_extensions_index(served.url.clone());
    core.extensions_refresh().await.unwrap();

    let newer = preview(&core, "widgets", of(&[])).await.unwrap();
    assert!(page(&newer.rows[0]).contains("Now it has 2 gadgets"));
    assert!(!page(&newer.rows[0]).contains("\"It has"));
    let added = preview(&core, "gizmos", of(&[])).await.unwrap();
    assert!(page(&added.rows[0]).contains("Gizmos: 2 gadgets"));
    assert_eq!(preview(&core, "gizmos", None).await, None, "no example");
}

#[tokio::test]
async fn a_folder_of_the_person_s_is_previewed_in_place_of_the_offered_extension() {
    let cluster = cluster(&[("a", "torn", "Broken")]);
    let data = tempfile::tempdir().unwrap();
    own(data.path(), &widgets("Mine has"));
    let served = Served::start(&[offer("widgets", "The store's has")]).await;
    let core = opened(&cluster, data.path()).await;
    core.set_extensions_index(served.url.clone());
    core.extensions_refresh().await.unwrap();
    assert_eq!(offered(&core), named(&[("widgets", "0.1.0")]));

    let seen = preview(&core, "widgets", of(&[])).await.unwrap();
    assert!(page(&seen.rows[0]).contains("Mine has 2 gadgets"));
}

#[tokio::test]
async fn there_is_no_preview_without_a_place_and_none_of_an_unknown_name() {
    let cluster = cluster(&[("a", "torn", "Broken")]);
    let data = tempfile::tempdir().unwrap();
    own(
        data.path(),
        &widgets("It has").replace("    place: { group: Widgets, title: Widgets }\n", ""),
    );
    let core = opened(&cluster, data.path()).await;

    assert_eq!(preview(&core, "widgets", of(&[])).await, None);
    let request = PreviewExtension {
        name: "cogs".to_owned(),
        of: None,
    };
    let unknown = core.extension_preview(request).await.unwrap_err();
    assert_eq!(unknown.code, ErrorCode::ExtensionsNotFound);
}
