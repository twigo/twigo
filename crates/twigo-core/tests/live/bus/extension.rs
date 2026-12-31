//! What an extension says can be done with a custom resource, one that has a
//! `status` subresource and one that has none: the dry run its plan shows, the
//! write, its kubectl line, characters that do not show among what it writes,
//! and the follow, whose controller is the test.

use std::path::Path;

use k8s_openapi::apiextensions_apiserver::pkg::apis::apiextensions::v1::CustomResourceDefinition;
use kube::Api;
use kube::api::{DeleteParams, PostParams};
use serde_json::{Value, json};
use twigo_core::{Core, Window};
use twigo_ipc::{
    ActionRef, ActionRequest, ErrorCode, IpcError, LineMark, OperationEvent, Plan, PlanRequest,
};
use twigo_kube::testing::unique;

use super::apply::{merge_patch, post, read};
use super::{Cluster, core, eventually, kubectl, line, reference, run};

const KIND: &str = r#"- group: GROUP
  kind: KIND
  resource: PLURAL
  versions: [v1]
  actions:
    - name: grow
      title: Grow
      patch: { spec: { size: "${object.spec.size + 1}", by: "${user.username}\u202e\U000e0001" } }
      follow:
        done: "${object.?status.size.orValue(0) == object.spec.size}"
    - name: stop
      title: Stop
      patch: { status: { phase: Stopping } }
      follow:
        running: "Phase ${object.status.phase}"
        done: "${object.status.phase == 'Stopped'}"
    - name: backup
      title: Back Up
      create:
        apiVersion: GROUP/v1
        kind: Backup
        metadata: { generateName: "${object.metadata.name}-" }
        spec: { size: "${object.spec.size}", by: "\u202e\U000e0001" }
      follow:
        done: "${created.?status.phase.orValue('') == 'Done'}"
        failed: "${created.?status.phase.orValue('') == 'Failed' ? 'no room' : ''}"
    - name: colour
      title: Colour
      patch: { spec: { colour: red } }
    - name: odd
      title: Odd
      create:
        apiVersion: GROUP/v1
        kind: Backup
        metadata: { name: odd }
        spec: { colour: red }
    - name: bad
      title: Bad
      patch: { spec: { size: many } }
"#;

fn crd(group: &str, plural: &str, kind: &str, status: bool) -> CustomResourceDefinition {
    let mut version = json!({
        "name": "v1",
        "served": true,
        "storage": true,
        "schema": { "openAPIV3Schema": {
            "type": "object",
            "properties": {
                "spec": {
                    "type": "object",
                    "properties": { "size": { "type": "integer" }, "by": { "type": "string" } },
                },
                "status": {
                    "type": "object",
                    "properties": { "size": { "type": "integer" }, "phase": { "type": "string" } },
                },
            },
        } },
    });
    if status {
        version["subresources"] = json!({ "status": {} });
    }
    serde_json::from_value(json!({
        "metadata": { "name": format!("{plural}.{group}") },
        "spec": {
            "group": group,
            "scope": "Namespaced",
            "names": { "plural": plural, "singular": kind.to_lowercase(), "kind": kind },
            "versions": [version],
        },
    }))
    .unwrap()
}

struct Asking<'a> {
    core: &'a Core,
    window: &'a Window,
    space: &'a str,
    group: &'a str,
    namespace: &'a str,
}

impl Asking<'_> {
    async fn plan(&self, plural: &str, action: &str) -> Result<Plan, IpcError> {
        let request = PlanRequest::Extension(ActionRequest {
            space: self.space.to_owned(),
            of: ActionRef {
                extension: "widgets".to_owned(),
                name: action.to_owned(),
            },
            targets: vec![reference(
                self.group,
                "v1",
                plural,
                Some(self.namespace),
                "w",
            )],
            inputs: std::collections::BTreeMap::new(),
        });
        self.core.command_plan(self.window, request).await
    }

    /// Runs `plan` beside `controller`, to its end.
    async fn run(&self, plan: &Plan, controller: impl Future<Output = ()>) -> OperationEvent {
        let ran = run(self.core, self.window, plan, None);
        let (events, ()) = tokio::join!(ran, controller);
        events.unwrap().pop().expect("an end")
    }
}

fn install(dir: &Path, group: &str) {
    let folder = dir.join("settings/extensions/widgets");
    std::fs::create_dir_all(&folder).unwrap();
    let kinds: String = [("Widget", "widgets"), ("Gadget", "gadgets")]
        .map(|(kind, plural)| {
            KIND.replace("GROUP", group)
                .replace("KIND", kind)
                .replace("PLURAL", plural)
        })
        .concat();
    let file = twigo_extension::testing::file("Widgets", kinds.trim_end());
    std::fs::write(folder.join("extension.yaml"), file).unwrap();
}

fn drawn(plan: &Plan) -> Vec<String> {
    let changes = &plan.dry_run.as_ref().expect("a dry run").changes;
    changes[0]
        .lines
        .iter()
        .map(|line| {
            let mark = match line.mark {
                LineMark::Kept => ' ',
                LineMark::Removed => '-',
                LineMark::Added => '+',
            };
            format!("{mark} {}", line.text)
        })
        .collect()
}

fn done(text: &str) -> OperationEvent {
    OperationEvent::Done {
        text: text.to_owned(),
        undo_until: None,
    }
}

#[tokio::test]
#[ignore = "needs TWIGO_TEST_KUBECONFIG"]
async fn an_extensions_action_writes_what_its_dialog_showed_as_its_kubectl_line_does() {
    let cluster = Cluster::connect().await;
    let admin = &cluster.admin;
    let group = format!("a{}.example.com", unique());
    let namespace = cluster.namespace("extension").await;
    let crds = Api::<CustomResourceDefinition>::all(admin.clone());
    for (plural, kind, status) in [
        ("widgets", "Widget", true),
        ("gadgets", "Gadget", false),
        ("backups", "Backup", false),
    ] {
        let crd = crd(&group, plural, kind, status);
        crds.create(&PostParams::default(), &crd).await.unwrap();
        let name = format!("{plural}.{group}");
        eventually("the CRD is served", async || {
            let crd = crds.get(&name).await.unwrap();
            let conditions = crd.status.and_then(|status| status.conditions);
            conditions
                .into_iter()
                .flatten()
                .any(|condition| condition.type_ == "Established" && condition.status == "True")
        })
        .await;
    }
    let base = format!("/apis/{group}/v1/namespaces/{namespace}");
    let object = |kind: &str| {
        json!({
            "apiVersion": format!("{group}/v1"),
            "kind": kind,
            "metadata": { "name": "w" },
            "spec": { "size": 1, "by": "nobody" },
        })
    };

    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), &group);
    let (core, windows, kubeconfig) = core(dir.path(), &cluster).await;
    let window = windows.open("main");
    let asking = Asking {
        core: &core,
        window: &window,
        space: &cluster.context,
        group: &group,
        namespace: &namespace,
    };

    for (plural, kind, subresource) in [("widgets", "Widget", true), ("gadgets", "Gadget", false)] {
        let path = format!("{base}/{plural}/w");
        let status = if subresource {
            format!("{path}/status")
        } else {
            path.clone()
        };
        let words = kind.to_lowercase();
        post(admin, &format!("{base}/{plural}"), &object(kind)).await;

        let before = read(admin, &path).await;
        let plan = asking.plan(plural, "grow").await.unwrap();
        assert_eq!(read(admin, &path).await, before, "a plan writes nothing");
        assert_eq!(
            drawn(&plan),
            [
                "  spec:",
                "-   by: nobody",
                "-   size: 1",
                "+   by: kubernetes-admin\\u{202e}\\u{e0001}",
                "+   size: 2"
            ]
        );
        kubectl(&plan, &kubeconfig);
        let by_kubectl = read(admin, &path).await["spec"].clone();
        let by = "kubernetes-admin\u{202e}\u{e0001}";
        assert_eq!(by_kubectl, json!({ "size": 2, "by": by }));
        merge_patch(admin, &path, &json!({ "spec": before["spec"] }), "other").await;

        let plan = asking.plan(plural, "grow").await.unwrap();
        let ended = asking
            .run(&plan, async {
                eventually("the size is written", async || {
                    read(admin, &path).await["spec"] == by_kubectl
                })
                .await;
                let seen = json!({ "status": { "size": 2 } });
                merge_patch(admin, &status, &seen, "controller").await;
            })
            .await;
        assert_eq!(ended, done(&format!("Grow: {words} w finished")));

        let plan = asking.plan(plural, "stop").await.unwrap();
        assert_eq!(read(admin, &path).await["status"], json!({ "size": 2 }));
        assert_eq!(drawn(&plan), ["  status:", "+   phase: Stopping"]);
        assert_eq!(line(&plan).contains("--subresource=status"), subresource);
        kubectl(&plan, &kubeconfig);
        let stopping = json!({ "size": 2, "phase": "Stopping" });
        assert_eq!(read(admin, &path).await["status"], stopping);
        let phase = |phase: &str| json!({ "status": { "phase": phase } });
        merge_patch(admin, &status, &phase("Running"), "controller").await;

        let plan = asking.plan(plural, "stop").await.unwrap();
        let ended = asking
            .run(&plan, async {
                eventually("the status is written", async || {
                    read(admin, &path).await["status"] == stopping
                })
                .await;
                merge_patch(admin, &status, &phase("Stopped"), "controller").await;
            })
            .await;
        assert_eq!(ended, done(&format!("Stop: {words} w finished")));

        for (action, code) in [
            ("colour", ErrorCode::ApplyInvalidEdit),
            ("odd", ErrorCode::ApplyInvalidEdit),
            ("bad", ErrorCode::ServerInvalid),
        ] {
            let refused = asking.plan(plural, action).await.unwrap_err();
            assert_eq!(refused.code, code, "{action}: {}", refused.message);
            if code == ErrorCode::ApplyInvalidEdit {
                assert!(refused.message.contains("colour"), "{}", refused.message);
                assert!(!refused.message.contains("nobody"), "{}", refused.message);
            }
        }
    }

    let backups = format!("{base}/backups");
    let made = async || {
        let list = read(admin, &backups).await;
        list["items"].as_array().unwrap().clone()
    };
    let plan = asking.plan("widgets", "backup").await.unwrap();
    assert_eq!(made().await, Vec::<Value>::new(), "a plan creates nothing");
    assert!(drawn(&plan).contains(&"+   size: 2".to_owned()));
    kubectl(&plan, &kubeconfig);
    let first = made().await.pop().expect("kubectl made one");
    assert_eq!(
        first["spec"],
        json!({ "size": 2, "by": "\u{202e}\u{e0001}" })
    );
    for (phase, failure) in [
        ("Done", None),
        ("Failed", Some(ErrorCode::ActionEndedBadly)),
    ] {
        let plan = asking.plan("widgets", "backup").await.unwrap();
        let before = made().await;
        let ended = asking
            .run(&plan, async {
                eventually("the backup is made", async || {
                    made().await.len() > before.len()
                })
                .await;
                let all = made().await;
                let new = all.iter().find(|made| !before.contains(made)).unwrap();
                assert_eq!(new["spec"], first["spec"]);
                let path = format!("{backups}/{}", new["metadata"]["name"].as_str().unwrap());
                let ended = json!({ "status": { "phase": phase } });
                merge_patch(admin, &path, &ended, "controller").await;
            })
            .await;
        match (ended, failure) {
            (OperationEvent::Done { text, .. }, None) => {
                assert!(text.starts_with("Back Up: backup w-"), "{text}");
            }
            (OperationEvent::Failed { error }, Some(code)) => assert_eq!(error.code, code),
            (ended, _) => panic!("{ended:?}"),
        }
    }

    cluster.delete(&namespace).await;
    for plural in ["widgets", "gadgets", "backups"] {
        crds.delete(&format!("{plural}.{group}"), &DeleteParams::default())
            .await
            .unwrap();
    }
}
