use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tokio::sync::watch;
use twigo_cache::discovery::Followers;
use twigo_cache::fake::{Fake, Group};
use twigo_cache::hub::Hub;
use twigo_ipc::{
    Block, CompareRevisions, ComparedPart, ErrorCode, IpcError, OpenRelease, ReleaseParts,
    ReleaseRef, ViewState,
};
use twigo_kube::client::{Budgets, Clients};
use twigo_kube::discovery::Cache;

use super::*;
use crate::helm::fetch::{DECODE, secret_name};
use crate::helm::testing::{self, Shown, Watched};
use crate::served::Following;

const ALL: ReleaseParts = ReleaseParts {
    overview: true,
    values: true,
    manifest: true,
    history: true,
};

const OVERVIEW: ReleaseParts = ReleaseParts {
    overview: true,
    values: false,
    manifest: false,
    history: false,
};

struct Rig {
    fake: Fake,
    _hub: (Hub, Arc<Clients>),
    opened: Opened,
    watched: Watched,
}

impl Rig {
    async fn open(fake: Fake, revision: Option<u32>, parts: ReleaseParts) -> Self {
        let (hub, clients) = fake.hub(Budgets::default());
        Self::over(
            fake,
            (hub, clients),
            revision,
            parts,
            Box::pin(std::future::pending()),
        )
        .await
    }

    /// Opens the release with the fake's discovery, as the core follows it.
    async fn discovering(fake: Fake, parts: ReleaseParts, cache: &std::path::Path) -> Self {
        let (hub, clients) = fake.hub(Budgets::default());
        let followers = Followers::new(hub.clone(), Arc::new(Cache::new(cache)));
        let discovery = Box::pin(async move {
            followers
                .get("kind-test", async { watch::channel(None).1 })
                .await
                .follow()
        });
        Self::over(fake, (hub, clients), None, parts, discovery).await
    }

    async fn over(
        fake: Fake,
        (hub, clients): (Hub, Arc<Clients>),
        revision: Option<u32>,
        parts: ReleaseParts,
        discovery: Following,
    ) -> Self {
        let (watched, send) = Watched::new();
        let request = OpenRelease {
            release: release_ref(),
            revision,
            parts,
        };
        let opened = crate::helm::open(&hub, "kind-test".to_owned(), request, discovery, send)
            .await
            .unwrap();
        Self {
            fake,
            _hub: (hub, clients),
            opened,
            watched,
        }
    }

    async fn until(&mut self, what: &str, done: impl Fn(&Shown) -> bool) {
        let opened = &self.opened;
        self.watched.until(|seq| opened.ack(seq), what, done).await;
    }

    fn gets(&self, version: u32) -> usize {
        testing::gets(&self.fake, "a", "app", version)
    }

    async fn drain_for(&mut self, span: Duration) {
        let opened = &self.opened;
        self.watched.drain_for(|seq| opened.ack(seq), span).await;
    }
}

fn path(version: u32) -> String {
    testing::path("a", "app", version)
}

fn release_ref() -> ReleaseRef {
    ReleaseRef {
        space: "kind-test".to_owned(),
        namespace: "a".to_owned(),
        name: "app".to_owned(),
    }
}

fn revision(fake: &Fake, version: u32, status: &str) {
    testing::put(fake, &testing::release("a", "app", version, status), status);
}

fn notes(shown: &Shown) -> Option<&str> {
    shown.notes.as_ref().map(|notes| notes.text.as_str())
}

#[tokio::test(start_paused = true)]
async fn an_open_release_shows_its_latest_revision_fetched_once_and_each_part_asked() {
    let fake = Fake::default();
    revision(&fake, 1, "superseded");
    revision(&fake, 2, "deployed");
    let mut rig = Rig::open(fake, None, OVERVIEW).await;
    rig.until("the overview", |shown| shown.overview.is_some())
        .await;

    let shown = &rig.watched.shown;
    assert_eq!((shown.revision, shown.latest), (Some(2), Some(2)));
    assert_eq!(
        shown.printed(),
        [
            "Name=app",
            "Revision=2",
            "Status=deployed",
            "Chart=demo-1.2.0",
            "App Version=2.0",
            "Problem=",
        ]
    );
    assert_eq!(notes(shown), Some("Revision 2 of app"));
    assert!(shown.values.is_none() && shown.manifest.is_none() && shown.history.is_none());
    assert_eq!((rig.gets(2), rig.gets(1)), (1, 0));

    rig.opened.set_view(None, ALL);
    rig.until("the values and the manifest", |shown| {
        shown.values.is_some() && shown.manifest.is_some()
    })
    .await;
    let values = rig.watched.shown.values.as_ref().unwrap();
    assert_eq!(values.user, r#"{"image":"<6 bytes>"}"#);
    assert!(
        rig.watched
            .shown
            .manifest
            .as_ref()
            .unwrap()
            .text
            .contains("kind: ConfigMap")
    );
    assert_eq!(rig.gets(2), 1, "the page is held while the editor is open");
    let shown = rig.opened.shown().expect("a page is held");
    assert_eq!(shown.revision, 2);
}

#[tokio::test(start_paused = true)]
async fn a_part_shown_again_goes_again() {
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    let mut rig = Rig::open(fake, None, ALL).await;
    rig.until("the values", |shown| shown.values.is_some())
        .await;
    rig.opened.set_view(
        None,
        ReleaseParts {
            overview: false,
            values: false,
            manifest: false,
            history: false,
        },
    );
    rig.drain_for(Duration::from_secs(1)).await;
    let before = rig.watched.sent.len();

    rig.opened.set_view(None, ALL);
    rig.drain_for(Duration::from_secs(1)).await;
    let again = &rig.watched.sent[before..];
    assert!(
        again.iter().any(|batch| batch.values.is_some())
            && again.iter().any(|batch| batch.manifest.is_some())
            && again.iter().any(|batch| batch.history.is_some())
            && again.iter().any(|batch| batch.overview.is_some()),
        "{again:?}"
    );
}

fn placed(shown: &Shown) -> Vec<(String, String)> {
    let Some(overview) = &shown.overview else {
        return Vec::new();
    };
    let objects = overview
        .sections
        .iter()
        .find(|section| section.id == "helm.objects");
    let Some(Block::Table { rows, .. }) = objects.and_then(|section| section.blocks.first()) else {
        return Vec::new();
    };
    rows.iter()
        .map(|row| match (&row.cells[1], &row.cells[2]) {
            (twigo_ipc::Value::Link { text, .. }, twigo_ipc::Value::Text { text: namespace }) => {
                (text.clone(), namespace.clone())
            }
            other => panic!("a link and a text: {other:?}"),
        })
        .collect()
}

fn group(resources: &[(&str, &str)]) -> Group {
    Group {
        version: "v1".to_owned(),
        stale: false,
        resources: resources
            .iter()
            .map(|(resource, kind)| ((*resource).to_owned(), (*kind).to_owned(), true))
            .collect(),
        verbs: vec!["get", "list", "watch"],
    }
}

#[tokio::test(start_paused = true)]
async fn the_overview_places_a_custom_resource_once_the_space_s_discovery_serves_its_kind() {
    let fake = Fake::default();
    fake.state()
        .served
        .insert(String::new(), group(&[("configmaps", "ConfigMap")]));
    let mut release = testing::release("a", "app", 1, "deployed");
    release["manifest"] = json!(
        release["manifest"].as_str().unwrap().to_owned()
            + "---\n# Source: demo/templates/monitor.yaml\napiVersion: monitoring.coreos.com/v1\nkind: ServiceMonitor\nmetadata:\n  name: app\n"
    );
    testing::put(&fake, &release, "deployed");
    let cache = tempfile::tempdir().unwrap();
    let mut rig = Rig::discovering(fake.clone(), OVERVIEW, cache.path()).await;
    let pair = |name: &str, namespace: &str| (name.to_owned(), namespace.to_owned());
    rig.until("the ConfigMap in the release's namespace", |shown| {
        placed(shown) == [pair("app", "a"), pair("app", "")]
    })
    .await;

    fake.state().served.insert(
        "monitoring.coreos.com".to_owned(),
        group(&[("servicemonitors", "ServiceMonitor")]),
    );
    fake.put(
        "apiextensions.k8s.io",
        "customresourcedefinitions",
        None,
        json!({
            "kind": "CustomResourceDefinition",
            "apiVersion": "apiextensions.k8s.io/v1",
            "metadata": { "name": "servicemonitors.monitoring.coreos.com", "uid": "crd" },
        }),
    );
    rig.until("the ServiceMonitor in the release's namespace", |shown| {
        placed(shown) == [pair("app", "a"), pair("app", "a")]
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_open_release_follows_the_latest_revision_unless_one_is_pinned() {
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    let mut rig = Rig::open(fake, None, OVERVIEW).await;
    rig.until("revision 1", |shown| {
        notes(shown) == Some("Revision 1 of app")
    })
    .await;

    revision(&rig.fake, 2, "deployed");
    rig.until("revision 2", |shown| {
        notes(shown) == Some("Revision 2 of app")
    })
    .await;
    assert_eq!(rig.watched.shown.revision, Some(2));

    rig.opened.set_view(Some(1), OVERVIEW);
    rig.until("revision 1 pinned", |shown| {
        notes(shown) == Some("Revision 1 of app")
    })
    .await;
    revision(&rig.fake, 3, "deployed");
    rig.until("the latest", |shown| shown.latest == Some(3))
        .await;
    rig.until("the row's cells", |shown| {
        shown.printed().contains(&"Revision=3".to_owned())
    })
    .await;
    assert_eq!(rig.watched.shown.revision, Some(1));
    assert_eq!(notes(&rig.watched.shown), Some("Revision 1 of app"));
}

#[tokio::test(start_paused = true)]
async fn previous_is_the_highest_revision_helm_keeps_below_the_one_shown() {
    let fake = Fake::default();
    revision(&fake, 2, "superseded");
    revision(&fake, 4, "deployed");
    let mut rig = Rig::open(fake, None, OVERVIEW).await;
    rig.until("revision 4", |shown| shown.overview.is_some())
        .await;
    let shown = &rig.watched.shown;
    assert_eq!((shown.revision, shown.previous), (Some(4), Some(2)));

    rig.opened.set_view(Some(2), OVERVIEW);
    rig.until("revision 2", |shown| {
        notes(shown) == Some("Revision 2 of app")
    })
    .await;
    assert_eq!(rig.watched.shown.previous, None);

    rig.opened.set_view(Some(4), OVERVIEW);
    rig.until("revision 4", |shown| {
        notes(shown) == Some("Revision 4 of app")
    })
    .await;
    rig.fake
        .delete("secrets", Some("a"), &secret_name("app", 4));
    rig.until("revision 4 gone", |shown| shown.problem.is_some())
        .await;
    let shown = &rig.watched.shown;
    assert_eq!(
        shown.problem.as_ref().unwrap().code,
        ErrorCode::HelmRevisionGone
    );
    assert_eq!(
        (shown.revision, shown.latest, shown.previous),
        (Some(4), Some(2), None),
        "nothing to compare a revision Helm no longer keeps with"
    );
}

#[tokio::test(start_paused = true)]
async fn a_page_asked_before_another_revision_is_pinned_never_shows() {
    let fake = Fake::default();
    revision(&fake, 1, "superseded");
    revision(&fake, 2, "deployed");
    fake.state().gets_take = Duration::from_secs(1);
    let mut rig = Rig::open(fake, None, OVERVIEW).await;
    while rig.fake.state().gets_overlap == 0 {
        rig.drain_for(Duration::from_millis(10)).await;
    }

    rig.opened.set_view(Some(1), OVERVIEW);
    rig.until("revision 1", |shown| {
        notes(shown) == Some("Revision 1 of app")
    })
    .await;
    rig.drain_for(Duration::from_secs(2)).await;
    let said: Vec<_> = rig
        .watched
        .sent
        .iter()
        .filter_map(|batch| batch.revision)
        .collect();
    assert!(!said.contains(&2), "{said:?}");
}

#[tokio::test(start_paused = true)]
async fn a_pinned_revision_that_helm_prunes_says_so() {
    let fake = Fake::default();
    revision(&fake, 1, "superseded");
    revision(&fake, 2, "deployed");
    let mut rig = Rig::open(fake, Some(1), OVERVIEW).await;
    rig.until("revision 1", |shown| {
        notes(shown) == Some("Revision 1 of app")
    })
    .await;

    rig.fake
        .delete("secrets", Some("a"), &secret_name("app", 1));
    rig.until("a problem", |shown| shown.problem.is_some())
        .await;
    let shown = &rig.watched.shown;
    assert_eq!(
        shown.problem.as_ref().unwrap().code,
        ErrorCode::HelmRevisionGone
    );
    assert!(shown.exists);
    assert_eq!(shown.revision, Some(1));
    assert!(rig.opened.shown().is_none(), "its page is dropped");

    rig.opened.set_view(None, OVERVIEW);
    rig.until("the latest", |shown| {
        shown.problem.is_none() && notes(shown) == Some("Revision 2 of app")
    })
    .await;
    assert_eq!(rig.watched.shown.revision, Some(2));
}

#[tokio::test(start_paused = true)]
async fn an_uninstall_that_keeps_no_history_ends_the_release() {
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    let mut rig = Rig::open(fake, None, OVERVIEW).await;
    rig.until("the overview", |shown| shown.overview.is_some())
        .await;

    rig.fake
        .delete("secrets", Some("a"), &secret_name("app", 1));
    rig.until("no revision", |shown| !shown.exists).await;
    let shown = &rig.watched.shown;
    assert_eq!((shown.revision, shown.latest), (None, None));
    assert_eq!(shown.status, Some(ViewState::Ready));
    assert!(rig.opened.shown().is_none());
}

#[tokio::test(start_paused = true)]
async fn a_release_that_cannot_be_read_says_its_code_and_shows_no_part() {
    let fake = Fake::default();
    let gzip = STANDARD
        .decode(testing::encoded(&testing::release(
            "a", "app", 1, "deployed",
        )))
        .unwrap();
    let cut = STANDARD.encode(&gzip[..gzip.len() / 2]);
    testing::put_payload(&fake, "a", "app", 1, "deployed", cut.as_bytes());
    let mut rig = Rig::open(fake, None, ALL).await;
    rig.until("a problem and the history", |shown| {
        shown.problem.is_some()
            && shown
                .history
                .as_ref()
                .is_some_and(|lines| lines[0].problem.is_some())
    })
    .await;

    let shown = &rig.watched.shown;
    assert_eq!(
        shown.problem.as_ref().unwrap().code,
        ErrorCode::HelmTruncated
    );
    assert_eq!(shown.revision, Some(1));
    assert!(shown.overview.is_none() && shown.values.is_none() && shown.manifest.is_none());
    let line = &shown.history.as_ref().unwrap()[0];
    assert_eq!(line.status, "unreadable", "as the list's row says it");
    assert_eq!(
        line.problem.as_ref().unwrap().code,
        ErrorCode::HelmTruncated
    );
}

/// A revision whose manifest holds a Secret with `password`, and whose
/// description quotes it, as a failed upgrade's can.
fn with_secret(version: u32, status: &str, password: &str) -> Value {
    let mut release = testing::release("a", "app", version, status);
    let manifest = release["manifest"].as_str().unwrap().to_owned()
        + &format!(
            "---\n# Source: demo/templates/secret.yaml\napiVersion: v1\nkind: Secret\nmetadata:\n  name: app\nstringData:\n  password: {password}\n"
        );
    release["manifest"] = json!(manifest);
    release["info"]["description"] = json!(format!("Upgrade failed: it quoted {password}"));
    release
}

#[tokio::test(start_paused = true)]
async fn history_decodes_each_revision_once_while_shown_and_scrubs_its_description() {
    let fake = Fake::default();
    testing::put(
        &fake,
        &with_secret(1, "superseded", "first-pass"),
        "superseded",
    );
    testing::put(
        &fake,
        &with_secret(2, "deployed", "second-pass"),
        "deployed",
    );
    let parts = ReleaseParts {
        history: true,
        ..OVERVIEW
    };
    let mut rig = Rig::open(fake, None, parts).await;
    let decoded = |count: usize| {
        move |shown: &Shown| {
            shown.history.as_ref().is_some_and(|lines| {
                lines.len() == count && lines.iter().all(|line| line.chart.is_some())
            })
        }
    };
    rig.until("two lines", decoded(2)).await;

    let lines = rig.watched.shown.history.clone().unwrap();
    assert_eq!(
        lines.iter().map(|line| line.revision).collect::<Vec<_>>(),
        [2, 1]
    );
    let first = lines[1].description.as_ref().unwrap();
    assert!(first.hidden);
    assert!(!first.text.contains("first-pass"), "{}", first.text);
    assert_eq!(lines[1].chart.as_deref(), Some("demo-1.1.0"));
    assert_eq!(
        (rig.gets(1), rig.gets(2)),
        (1, 1),
        "the shown page makes its line"
    );

    testing::put(
        &rig.fake,
        &with_secret(3, "deployed", "third-pass"),
        "deployed",
    );
    rig.until("three lines", decoded(3)).await;
    assert_eq!((rig.gets(1), rig.gets(2), rig.gets(3)), (1, 1, 1));
}

#[tokio::test(start_paused = true)]
async fn requests_that_fail_are_said_while_they_do_and_the_revisions_shown_once_they_answer() {
    let fake = Fake::default();
    revision(&fake, 1, "superseded");
    revision(&fake, 2, "deployed");
    let paths = [1, 2].map(path);
    fake.state().forbidden.extend(paths.clone());
    let mut rig = Rig::open(fake, None, ALL).await;
    let refused = |problem: Option<&IpcError>| {
        problem.is_some_and(|problem| problem.code == ErrorCode::ServerForbidden)
    };
    rig.until("the refusals", |shown| {
        refused(shown.problem.as_ref())
            && shown
                .history
                .as_ref()
                .is_some_and(|lines| refused(lines[1].problem.as_ref()))
    })
    .await;
    assert_eq!(rig.watched.shown.revision, Some(2));
    assert!(rig.opened.shown().is_none());
    let lines = rig.watched.shown.history.as_ref().unwrap();
    assert_eq!(
        lines[1].status, "superseded",
        "a request's failure keeps the label's"
    );

    for path in &paths {
        rig.fake.state().forbidden.remove(path);
    }
    rig.until("the revision and its history", |shown| {
        shown.overview.is_some()
            && shown.history.as_ref().is_some_and(|lines| {
                lines.len() == 2 && lines.iter().all(|line| line.chart.is_some())
            })
    })
    .await;
    assert!(rig.watched.shown.problem.is_none());
    assert_eq!(notes(&rig.watched.shown), Some("Revision 2 of app"));
}

#[tokio::test(start_paused = true)]
async fn a_relist_asks_a_failed_revision_again_at_once() {
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    let path = path(1);
    fake.state().no_endpoints.insert(path.clone());
    let mut rig = Rig::open(fake, None, OVERVIEW).await;
    rig.until("the failure", |shown| shown.problem.is_some())
        .await;
    while rig.gets(1) < 4 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;

    rig.fake.state().no_endpoints.remove(&path);
    testing::put(
        &rig.fake,
        &testing::release("b", "elsewhere", 1, "deployed"),
        "deployed",
    );
    rig.fake.compact();
    rig.fake.end_watches();
    let relisted = tokio::time::Instant::now();
    rig.until("the overview", |shown| shown.overview.is_some())
        .await;
    assert!(
        relisted.elapsed() < Duration::from_secs(1),
        "asked again {:?} after the relist, where its fourth failure waits at least 2.5 s",
        relisted.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn a_release_whose_credentials_are_rejected_keeps_what_it_shows_and_says_only_that_it_is_old()
{
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    let mut rig = Rig::open(fake, None, OVERVIEW).await;
    rig.until("the overview", |shown| shown.overview.is_some())
        .await;

    rig.fake.state().unauthorized_watches = true;
    rig.fake.end_watches();
    let rejected = ViewState::Stale {
        cause: ViewState::Unauthorized.refusal(),
    };
    rig.until("the refusal", |shown| {
        shown.status.as_ref() == Some(&rejected)
    })
    .await;
    let shown = &rig.watched.shown;
    assert!(shown.exists && shown.problem.is_none());
    assert_eq!(notes(shown), Some("Revision 1 of app"));

    rig.fake.state().unauthorized_watches = false;
    rig.until("ready", |shown| shown.status == Some(ViewState::Ready))
        .await;
    assert_eq!(rig.gets(1), 1);
}

#[tokio::test(start_paused = true)]
async fn an_overview_waits_through_a_status_change_for_the_page_it_brings() {
    let fake = Fake::default();
    revision(&fake, 1, "pending-install");
    let mut rig = Rig::open(fake, None, OVERVIEW).await;
    rig.until("the overview", |shown| {
        shown
            .overview
            .as_ref()
            .is_some_and(|overview| !overview.header.sentence.is_empty())
    })
    .await;

    rig.fake.state().gets_take = Duration::from_secs(1);
    revision(&rig.fake, 1, "deployed");
    let written = tokio::time::Instant::now();
    let opened = &rig.opened;
    let overview = loop {
        let batch = rig.watched.next(|seq| opened.ack(seq)).await;
        if let Some(overview) = batch.overview {
            break overview;
        }
    };
    assert!(written.elapsed() >= Duration::from_secs(1));
    let printed: Vec<String> = overview
        .header
        .printed
        .iter()
        .map(|cell| format!("{}={}", cell.column, cell.value))
        .collect();
    assert!(
        printed.contains(&"Status=deployed".to_owned())
            && printed.contains(&"Chart=demo-1.1.0".to_owned()),
        "{printed:?}"
    );
    assert!(overview.header.sentence.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_history_line_keeps_its_chart_through_a_status_change() {
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    revision(&fake, 2, "pending-upgrade");
    let parts = ReleaseParts {
        history: true,
        ..OVERVIEW
    };
    let mut rig = Rig::open(fake, None, parts).await;
    rig.until("both lines", |shown| {
        shown
            .history
            .as_ref()
            .is_some_and(|lines| lines.len() == 2 && lines.iter().all(|line| line.chart.is_some()))
    })
    .await;

    rig.fake.state().gets_take = Duration::from_secs(1);
    revision(&rig.fake, 1, "superseded");
    let opened = &rig.opened;
    let mut blank = Vec::new();
    loop {
        let batch = rig.watched.next(|seq| opened.ack(seq)).await;
        let Some(lines) = &batch.history else {
            continue;
        };
        let first = &lines[1];
        if first.chart.is_none() {
            blank.push(first.clone());
        } else if first.status == "superseded" {
            break;
        }
    }
    assert!(blank.is_empty(), "{blank:?}");
}

#[tokio::test(start_paused = true)]
async fn a_pinned_revision_s_overview_waits_for_the_newest_s_header_and_asks_it_again() {
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    let mut rig = Rig::open(fake, Some(1), OVERVIEW).await;
    rig.until("the overview", |shown| shown.overview.is_some())
        .await;

    rig.fake.state().gets_take = Duration::from_secs(1);
    revision(&rig.fake, 2, "deployed");
    let blank = rig.overviews_until("Revision=2", "Chart=demo-1.2.0").await;
    assert!(blank.is_empty(), "{blank:?}");

    let path = path(3);
    rig.fake.state().forbidden.insert(path.clone());
    revision(&rig.fake, 3, "deployed");
    rig.until("the refusal", |shown| {
        shown
            .printed()
            .contains(&format!("Problem={}", ErrorCode::ServerForbidden.wire()))
    })
    .await;
    rig.fake.state().forbidden.remove(&path);
    rig.until("the newest's chart", |shown| {
        shown.printed().contains(&"Chart=demo-1.3.0".to_owned())
    })
    .await;
    assert_eq!(rig.watched.shown.revision, Some(1));
}

impl Rig {
    /// The headers of the overviews sent until one holds `shown` and
    /// `chart`, that lacked `chart`.
    async fn overviews_until(&mut self, shown: &str, chart: &str) -> Vec<Vec<String>> {
        let opened = &self.opened;
        let mut blank = Vec::new();
        loop {
            let batch = self.watched.next(|seq| opened.ack(seq)).await;
            let Some(overview) = &batch.overview else {
                continue;
            };
            let printed: Vec<String> = overview
                .header
                .printed
                .iter()
                .map(|cell| format!("{}={}", cell.column, cell.value))
                .collect();
            if !printed.iter().any(|cell| cell == chart) {
                blank.push(printed);
            } else if printed.iter().any(|cell| cell == shown) {
                return blank;
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_open_release_that_panics_ends_with_a_batch_that_says_so() {
    twigo_panic::inject::arm(ITEM, 1);
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    let mut rig = Rig::open(fake, None, OVERVIEW).await;
    let opened = &rig.opened;
    let last = rig.watched.next(|seq| opened.ack(seq)).await;
    let ViewState::Error { error } = &last.status else {
        panic!("the release failed: {:?}", last.status);
    };
    assert_eq!(error.code, ErrorCode::InternalPanic);
    assert!(last.overview.is_none() && last.history.is_none());
}

#[tokio::test(start_paused = true)]
async fn an_open_release_that_panics_later_ends_with_the_revisions_its_last_batch_named() {
    let fake = Fake::default();
    revision(&fake, 1, "superseded");
    revision(&fake, 2, "deployed");
    let (hub, clients) = fake.hub(Budgets::default());
    let discovery = Box::pin(async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        panic!("a discovery bug")
    });
    let mut rig = Rig::over(fake, (hub, clients), None, OVERVIEW, discovery).await;
    rig.until("the overview", |shown| shown.overview.is_some())
        .await;
    let opened = &rig.opened;
    let last = loop {
        let batch = rig.watched.next(|seq| opened.ack(seq)).await;
        if matches!(batch.status, ViewState::Error { .. }) {
            break batch;
        }
    };
    let sent = &rig.watched.sent[rig.watched.sent.len() - 2];
    assert_eq!(last.seq, sent.seq + 1);
    assert_eq!((last.exists, last.revision), (true, Some(2)));
    assert_eq!((last.latest, last.previous), (Some(2), Some(1)));
    assert!(rig.opened.shown().is_none(), "no Reveal reads its page");
}

#[tokio::test(start_paused = true)]
async fn a_release_whose_discovery_follower_panicked_goes_on() {
    twigo_panic::inject::arm("discovery follower", 1);
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    let cache = tempfile::tempdir().unwrap();
    let mut rig = Rig::discovering(fake, OVERVIEW, cache.path()).await;
    rig.until("the overview", |shown| shown.overview.is_some())
        .await;
    rig.drain_for(Duration::from_secs(5)).await;

    revision(&rig.fake, 2, "deployed");
    rig.until("revision 2", |shown| shown.revision == Some(2))
        .await;
    assert_eq!(rig.watched.shown.status, Some(ViewState::Ready));
}

#[tokio::test(start_paused = true)]
async fn a_decode_that_panics_marks_the_revision_and_the_editor_goes_on() {
    twigo_panic::inject::arm(DECODE, 1);
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    let mut rig = Rig::open(fake, None, OVERVIEW).await;
    rig.until("a problem", |shown| shown.problem.is_some())
        .await;
    assert_eq!(
        rig.watched.shown.problem.as_ref().unwrap().code,
        ErrorCode::InternalPanic
    );

    revision(&rig.fake, 2, "deployed");
    rig.until("revision 2", |shown| shown.overview.is_some())
        .await;
    assert_eq!(rig.watched.shown.status, Some(ViewState::Ready));
}

#[tokio::test(start_paused = true)]
async fn two_revisions_compare_from_left_to_right_and_one_helm_does_not_keep_says_so() {
    let fake = Fake::default();
    revision(&fake, 1, "superseded");
    revision(&fake, 2, "deployed");
    let (hub, _clients) = fake.hub(Budgets::default());
    let compare = |part, from, to| {
        let hub = hub.clone();
        async move {
            let request = CompareRevisions {
                release: release_ref(),
                from,
                to,
                part,
            };
            crate::helm::compare(&hub, "kind-test", request).await
        }
    };

    let manifest = compare(ComparedPart::Manifest, 1, 2).await.unwrap();
    assert!(
        manifest.from.contains("revision: \"1\"") && manifest.to.contains("revision: \"2\""),
        "from is the left side and to the right"
    );

    let gone = compare(ComparedPart::Values, 1, 7).await.unwrap_err();
    assert_eq!(gone.code, ErrorCode::HelmRevisionGone);
    tokio::time::sleep(Duration::from_millis(1)).await;
}

#[tokio::test(start_paused = true)]
async fn a_failing_page_is_asked_again_with_growing_pauses_and_a_refused_one_as_the_hub_asks() {
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    fake.state().no_endpoints.insert(path(1));
    let mut rig = Rig::open(fake, None, OVERVIEW).await;
    rig.until("the failure", |shown| shown.problem.is_some())
        .await;

    rig.drain_for(Duration::from_secs(150)).await;
    let down = rig.gets(1);
    assert!(
        (25..=64).contains(&down),
        "{down} GETs in 150 s, where pauses of 0.5 s growing to 2.5-5 s give 26 to 62"
    );

    rig.fake.state().no_endpoints.remove(&path(1));
    rig.fake.state().forbidden.insert(path(1));
    rig.drain_for(Duration::from_secs(150)).await;
    let refused = rig.gets(1) - down;
    assert!(
        (3..=6).contains(&refused),
        "{refused} GETs in 150 s, where pauses of 30-60 s after the first refusal give 3 to 5"
    );
    assert_eq!(
        rig.watched.shown.problem.as_ref().unwrap().code,
        ErrorCode::ServerForbidden
    );
}

#[tokio::test(start_paused = true)]
async fn a_failing_history_line_and_a_pinned_editor_s_newest_are_asked_again_with_growing_pauses() {
    let fake = Fake::default();
    revision(&fake, 1, "superseded");
    revision(&fake, 2, "deployed");
    fake.state().no_endpoints.insert(path(1));
    let parts = ReleaseParts {
        history: true,
        ..OVERVIEW
    };
    let mut rig = Rig::open(fake, None, parts).await;
    rig.until("line 1's failure", |shown| {
        shown
            .history
            .as_ref()
            .is_some_and(|lines| lines.len() == 2 && lines[1].problem.is_some())
    })
    .await;
    rig.drain_for(Duration::from_secs(150)).await;
    let line = rig.gets(1);

    let fake = Fake::default();
    revision(&fake, 1, "superseded");
    revision(&fake, 2, "deployed");
    fake.state().no_endpoints.insert(path(2));
    let mut rig = Rig::open(fake, Some(1), OVERVIEW).await;
    let failing = format!("Problem={}", ErrorCode::ServerUnavailable.wire());
    rig.until("the newest's failure", |shown| {
        shown.printed().contains(&failing)
    })
    .await;
    rig.drain_for(Duration::from_secs(150)).await;
    let newest = rig.gets(2);

    for (what, gets) in [("History's line", line), ("the newest", newest)] {
        assert!(
            (25..=64).contains(&gets),
            "{gets} GETs of {what} in 150 s, where pauses of 0.5 s growing to 2.5-5 s give 26 to 62"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_relist_asks_history_s_failed_lines_and_a_pinned_editor_s_newest_again_at_once() {
    let fake = Fake::default();
    revision(&fake, 1, "superseded");
    revision(&fake, 2, "deployed");
    fake.state().forbidden.insert(path(2));
    let parts = ReleaseParts {
        history: true,
        ..OVERVIEW
    };
    let mut rig = Rig::open(fake, Some(1), parts).await;
    let refused = format!("Problem={}", ErrorCode::ServerForbidden.wire());
    rig.until("both refusals", |shown| {
        shown.printed().contains(&refused)
            && shown
                .history
                .as_ref()
                .is_some_and(|lines| lines[0].problem.is_some())
    })
    .await;
    rig.drain_for(Duration::from_secs(1)).await;

    rig.fake.state().forbidden.remove(&path(2));
    testing::put(
        &rig.fake,
        &testing::release("b", "elsewhere", 1, "deployed"),
        "deployed",
    );
    rig.fake.compact();
    rig.fake.end_watches();
    let relisted = tokio::time::Instant::now();
    rig.until("the newest's header and line", |shown| {
        shown.printed().contains(&"Chart=demo-1.2.0".to_owned())
            && shown
                .history
                .as_ref()
                .is_some_and(|lines| lines[0].chart.is_some())
    })
    .await;
    assert!(
        relisted.elapsed() < Duration::from_secs(1),
        "asked again {:?} after the relist, where a refusal waits 30 s",
        relisted.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn a_pinned_header_s_failure_shows_only_on_the_version_of_the_secret_it_was_for() {
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    revision(&fake, 2, "deployed");
    let mut rig = Rig::open(fake, Some(1), OVERVIEW).await;
    rig.until("the newest's chart", |shown| {
        shown.printed().contains(&"Chart=demo-1.2.0".to_owned())
    })
    .await;
    let refused = format!("Problem={}", ErrorCode::ServerForbidden.wire());

    rig.fake.state().forbidden.insert(path(3));
    revision(&rig.fake, 3, "pending-upgrade");
    rig.until("the refusal", |shown| shown.printed().contains(&refused))
        .await;
    rig.fake
        .delete("secrets", Some("a"), &secret_name("app", 3));
    rig.until("revision 2 again", |shown| {
        let printed = shown.printed();
        ["Revision=2", "Chart=demo-1.2.0", "Problem="]
            .iter()
            .all(|cell| printed.contains(&(*cell).to_owned()))
    })
    .await;

    rig.fake.state().forbidden.insert(path(4));
    revision(&rig.fake, 4, "pending-upgrade");
    rig.until("the refusal", |shown| shown.printed().contains(&refused))
        .await;
    rig.fake.state().forbidden.remove(&path(4));
    rig.fake.state().gets_take = Duration::from_secs(1);
    revision(&rig.fake, 4, "deployed");
    let blank = rig
        .overviews_until("Status=deployed", "Chart=demo-1.4.0")
        .await;
    let stale: Vec<_> = blank
        .iter()
        .filter(|printed| printed.contains(&refused))
        .collect();
    assert!(stale.is_empty(), "{stale:?}");
    assert_eq!(rig.watched.shown.revision, Some(1));
}

#[tokio::test(start_paused = true)]
async fn the_shown_revision_s_and_a_history_line_s_failure_shows_only_on_the_version_of_the_secret_it_was_for()
 {
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    revision(&fake, 2, "pending-upgrade");
    let mut rig = Rig::open(fake, None, ALL).await;
    rig.until("both lines", |shown| {
        shown.overview.is_some()
            && shown.history.as_ref().is_some_and(|lines| {
                lines.len() == 2 && lines.iter().all(|line| line.chart.is_some())
            })
    })
    .await;
    let line_1 = |shown: &Shown| shown.history.as_ref().unwrap()[1].clone();

    rig.fake.state().forbidden.extend([path(1), path(2)]);
    revision(&rig.fake, 1, "superseded");
    revision(&rig.fake, 2, "failed");
    rig.until("both refusals", |shown| {
        shown.problem.is_some() && line_1(shown).problem.is_some()
    })
    .await;
    assert!(rig.opened.shown().is_none());

    rig.fake.state().forbidden.remove(&path(2));
    rig.fake.state().gets_take = Duration::from_secs(2);
    revision(&rig.fake, 1, "superseded");
    revision(&rig.fake, 2, "failed");
    let start = rig.watched.sent.len();
    rig.drain_for(Duration::from_millis(1500)).await;
    let said: Vec<_> = rig.watched.sent[start..]
        .iter()
        .filter_map(|batch| batch.problem.as_ref().map(|problem| problem.code))
        .collect();
    assert!(said.is_empty(), "the first rewrite's refusal: {said:?}");
    assert!(
        rig.opened.shown().is_some(),
        "the page of an earlier version of the same Secret is shown again"
    );
    let line = line_1(&rig.watched.shown);
    assert_eq!(
        (
            line.status.as_str(),
            line.problem.map(|problem| problem.code)
        ),
        ("superseded", None)
    );

    rig.until("the new page and line 1's own refusal", |shown| {
        shown.printed().contains(&"Status=failed".to_owned()) && line_1(shown).problem.is_some()
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_pin_to_the_page_shown_while_a_newer_one_is_fetched_keeps_it() {
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    let mut rig = Rig::open(fake, None, OVERVIEW).await;
    rig.until("revision 1", |shown| {
        notes(shown) == Some("Revision 1 of app")
    })
    .await;

    rig.fake.state().gets_take = Duration::from_secs(1);
    revision(&rig.fake, 2, "deployed");
    let opened = &rig.opened;
    let unacked = loop {
        let batch = rig.watched.next(|_| {}).await;
        if batch.latest == Some(2) {
            break batch.seq;
        }
        opened.ack(batch.seq);
    };
    while rig.fake.state().gets_overlap == 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    rig.opened.set_view(Some(1), OVERVIEW);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let from = rig.watched.sent.len();
    rig.opened.ack(unacked);
    rig.drain_for(Duration::from_secs(3)).await;
    let said: Vec<_> = rig.watched.sent[from..]
        .iter()
        .map(|batch| batch.revision)
        .collect();
    assert!(!said.contains(&Some(2)), "{said:?}");
    assert_eq!(rig.opened.shown().map(|page| page.revision), Some(1));
    assert_eq!(rig.gets(1), 1);
}

#[tokio::test(start_paused = true)]
async fn a_reinstalled_revision_s_line_never_shows_the_old_install() {
    let fake = Fake::default();
    revision(&fake, 1, "deployed");
    let mut rig = Rig::open(fake, None, ALL).await;
    let line_1 = |shown: &Shown| {
        shown
            .history
            .as_ref()
            .and_then(|lines| lines.iter().find(|line| line.revision == 1).cloned())
    };
    rig.until("line 1", |shown| {
        line_1(shown).is_some_and(|line| line.chart.as_deref() == Some("demo-1.1.0"))
    })
    .await;

    rig.fake.state().gets_take = Duration::from_secs(1);
    let mut again = testing::release("a", "app", 1, "pending-install");
    again["chart"]["metadata"]["version"] = json!("9.9.9");
    testing::reinstall(&rig.fake, &again, "pending-install");
    let mut wrong = Vec::new();
    for _ in 0..300 {
        rig.drain_for(Duration::from_millis(10)).await;
        if let Some(line) = line_1(&rig.watched.shown)
            && line.status == "pending-install"
            && line.chart.as_deref() == Some("demo-1.1.0")
        {
            wrong.push(line.chart.clone());
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
    assert_eq!(
        line_1(&rig.watched.shown).and_then(|line| line.chart),
        Some("demo-9.9.9".to_owned())
    );
}
