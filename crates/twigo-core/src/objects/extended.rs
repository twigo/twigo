//! What an open object says of the extensions in use as they change, over the fake API server.

use std::sync::Arc;
use std::time::Duration;

use semver::Version;
use serde_json::json;
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, timeout_at};
use twigo_cache::fake::Fake;
use twigo_extension::{Extension, Extensions};
use twigo_ipc::{Block, Overview, Span};
use twigo_kinds::Resource;
use twigo_kube::client::{Budgets, Clients};

use super::*;

const NAMESPACE: &str = "a";

const OVERVIEW: ObjectParts = ObjectParts {
    overview: true,
    manifest: false,
    events: false,
    related: false,
    usage: false,
    history: false,
};

fn extension(name: &str, kind: &str, sentence: &str) -> Arc<Extension> {
    let resource = format!("{}s", kind.to_lowercase());
    let file = format!(
        "title: {name}\nversion: 0.1.0\ntwigo: \">=0.1\"\nsummary: {name}.\nkinds:\n  - group: example.com\n    kind: {kind}\n    resource: {resource}\n    versions: [v1]\n    reads:\n      gadgets: {{ group: example.com, version: v1, resource: gadgets }}\n    overview:\n      sentence: \"{sentence}\"\n"
    );
    let read = Extension::read(name, &file, &Version::new(0, 1, 0));
    Arc::new(read.unwrap_or_else(|fault| panic!("{fault}")))
}

fn widgets(sentence: &str) -> Arc<Extension> {
    extension("widgets", "Widget", sentence)
}

fn put(fake: &Fake, resource: &str, kind: &str, name: &str) {
    fake.put(
        "example.com",
        resource,
        Some(NAMESPACE),
        json!({
            "apiVersion": "example.com/v1",
            "kind": kind,
            "metadata": { "name": name, "namespace": NAMESPACE, "uid": format!("uid-{name}") },
        }),
    );
}

fn said(overview: &Overview) -> String {
    let text = overview.header.sentence.iter().map(|span| match span {
        Span::Text { text } => text.as_str(),
        Span::Ago { .. } | Span::Until { .. } => "",
    });
    text.collect()
}

fn found(overview: &Overview) -> Vec<&str> {
    let findings = overview.sections.iter().flat_map(|section| &section.blocks);
    findings
        .filter_map(|block| match block {
            Block::Diagnostics { findings } => Some(findings),
            _ => None,
        })
        .flatten()
        .map(|finding| finding.title.as_str())
        .collect()
}

struct Page {
    fake: Fake,
    _clients: Arc<Clients>,
    set: watch::Sender<Arc<Extensions>>,
    opened: Opened,
    batches: mpsc::UnboundedReceiver<ObjectBatch>,
}

impl Page {
    fn open(extensions: Vec<Arc<Extension>>) -> Self {
        let fake = Fake::default();
        put(&fake, "widgets", "Widget", "w");
        put(&fake, "gadgets", "Gadget", "g1");
        let (hub, clients) = fake.hub(Budgets::default());
        let resource = Resource {
            group: "example.com".to_owned(),
            version: "v1".to_owned(),
            resource: "widgets".to_owned(),
            namespaced: true,
        };
        let object = hub
            .object("kind-test", resource, Some(NAMESPACE.to_owned()), "w")
            .unwrap();
        let set = watch::Sender::new(Arc::new(Extensions::new(extensions)));
        let (sender, batches) = mpsc::unbounded_channel();
        let opened = Opened::spawn(
            hub,
            Target {
                context: "kind-test".to_owned(),
                namespace: Some(NAMESPACE.to_owned()),
            },
            object,
            OVERVIEW,
            None,
            Lent {
                extensions: set.subscribe(),
                ..Lent::default()
            },
            move |batch| sender.send(batch).is_ok(),
        );
        Self {
            fake,
            _clients: clients,
            set,
            opened,
            batches,
        }
    }

    fn take(&self, extensions: Vec<Arc<Extension>>) {
        self.set.send_replace(Arc::new(Extensions::new(extensions)));
    }

    async fn next(&mut self, wait: Duration) -> Option<Overview> {
        let until = Instant::now() + wait;
        loop {
            let batch = timeout_at(until, self.batches.recv()).await.ok()?;
            let batch = batch.expect("the page runs");
            self.opened.ack(batch.seq);
            if batch.overview.is_some() {
                return batch.overview;
            }
        }
    }

    async fn until(&mut self, holds: impl Fn(&Overview) -> bool) -> Overview {
        let mut last = None;
        while let Some(overview) = self.next(Duration::from_secs(30)).await {
            if holds(&overview) {
                return overview;
            }
            last = Some(overview);
        }
        panic!("the page stays {last:#?}")
    }

    async fn settle(&mut self) {
        while self.next(Duration::from_secs(1)).await.is_some() {}
    }
}

#[tokio::test(start_paused = true)]
async fn an_open_object_says_what_the_set_in_use_says_of_its_kind() {
    let mut page = Page::open(Vec::new());
    assert_eq!(said(&page.until(|_| true).await), "");

    let counts = widgets("${lists.gadgets.size()} gadgets");
    page.take(vec![Arc::clone(&counts)]);
    page.until(|overview| said(overview) == "1 gadgets").await;
    put(&page.fake, "gadgets", "Gadget", "g2");
    page.until(|overview| said(overview) == "2 gadgets").await;
    page.settle().await;

    page.take(vec![counts, extension("gizmos", "Gizmo", "of a gizmo")]);
    let sent = page.next(Duration::from_secs(10)).await;
    assert!(sent.is_none(), "another kind's extension changes nothing");

    page.take(vec![widgets("gadgets: ${lists.gadgets.size()}")]);
    page.until(|overview| said(overview) == "gadgets: 2").await;

    let could_not = "The widgets extension could not say `overview.sentence`";
    page.take(vec![widgets("${object.spec.missing}")]);
    page.until(|overview| found(overview) == [could_not]).await;
    page.take(vec![widgets("${lists.gadgets.size()}")]);
    page.until(|overview| found(overview).is_empty()).await;
    page.take(vec![widgets("${lists.range(1000000).all(i, i >= 0)}")]);
    page.until(|overview| found(overview) == [could_not]).await;

    page.take(Vec::new());
    let gone = page.until(|overview| found(overview).is_empty()).await;
    assert_eq!(said(&gone), "");
}

#[tokio::test(start_paused = true)]
async fn a_page_that_reads_the_time_is_made_anew_each_minute() {
    let mut page = Page::open(vec![widgets("${string(now)}")]);
    page.settle().await;
    page.next(Duration::from_secs(90))
        .await
        .expect("a minute later");
    let made = Instant::now();
    page.next(Duration::from_secs(90)).await.expect("and again");
    assert_eq!(made.elapsed().as_secs(), 60);

    page.take(vec![widgets("still")]);
    page.until(|overview| said(overview) == "still").await;
    page.settle().await;
    let sent = page.next(Duration::from_secs(600)).await;
    assert!(sent.is_none(), "a page that reads no time is left alone");
}
