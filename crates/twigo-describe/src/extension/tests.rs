use std::sync::Arc;

use semver::Version;
use serde_json::{Value, json};
use twigo_extension::{Extension, Extensions};
use twigo_ipc::{
    Block, Condition, EventList, Finding, Fold, ObjectRef, Overview, Section, Span, Tone,
    Value as Shown, Vital,
};

use crate::{Fact, Found, Input, Printed, describe, needs};

fn extension(name: &str, title: &str, kinds: &str) -> Arc<Extension> {
    let indented: String = kinds.lines().map(|line| format!("  {line}\n")).collect();
    let file = format!(
        "title: {title}\nversion: 0.1.0\ntwigo: \">=0.1\"\nsummary: {title}.\nkinds:\n{indented}"
    );
    let read = Extension::read(name, &file, &Version::new(0, 1, 0));
    Arc::new(read.unwrap_or_else(|fault| panic!("{fault}")))
}

fn widgets() -> Arc<Extension> {
    extension(
        "widgets",
        "Widgets",
        r#"- group: example.com
  kind: Widget
  resource: widgets
  versions: [v1]
  conditions:
    states: [Scaling]
    badWhenTrue: [Degraded]
  reads:
    gadgets: { group: example.com, version: v1, resource: gadgets }
  overview:
    sentence: "A widget of ${object.spec.replicas}"
    vitals:
      - { label: Gadgets, value: "${lists.gadgets.size()}", note: "of ${object.spec.replicas}" }
    findings:
      - tone: warning
        title: Gadgets are missing
        detail: since long
        message: "${object.status.conditions[0].message}"
        explains: [Ready]
      - tone: danger
        title: "${object.status.missing}"
    sections:
      - title: Gadgets, ready!
        summary: "${lists.gadgets.size()}"
        table:
          columns: [Name, State]
          rows:
            - each: "${lists.gadgets}"
              cells:
                - { link: { group: example.com, kind: Gadget, name: "${item.metadata.name}" } }
                - { text: "${item.state}", tone: success }
      - title: More
        tone: danger
        fields:
          - { label: Since, value: { time: "${object.metadata.creationTimestamp}" } }
          - { label: Image, value: { code: "img:1" } }
          - { label: Now, value: "${string(now)}" }"#,
    )
}

fn widget(version: &str) -> Value {
    json!({
        "apiVersion": format!("example.com/{version}"),
        "kind": "Widget",
        "metadata": {
            "name": "w",
            "namespace": "a",
            "uid": "w-uid",
            "creationTimestamp": "2026-12-01T10:00:00Z",
        },
        "spec": {"replicas": 3},
        "status": {"phase": "Running", "conditions": [
            {"type": "Ready", "status": "False", "message": "gadgets missing"},
            {"type": "Scaling", "status": "False"},
            {"type": "Degraded", "status": "True"},
        ]},
    })
}

fn gadgets(object: &Value, set: &Extensions) -> Vec<Fact> {
    let [need] = &needs(object, set)[..] else {
        panic!("one list");
    };
    vec![Fact {
        need: need.clone(),
        found: Found::Listed {
            objects: Arc::new(vec![json!({"metadata": {"name": "g1"}, "state": "ok"})]),
        },
    }]
}

fn page(object: &Value, facts: &[Fact], set: &Extensions) -> Overview {
    describe(Input {
        object,
        printed: &[Printed {
            column: "Ready".to_owned(),
            value: "False".to_owned(),
        }],
        events: &EventList::default(),
        facts,
        pods: &[],
        pods_unread: None,
        extensions: set,
        now: "2026-12-26T12:00:00Z".parse().unwrap(),
    })
}

fn ids(overview: &Overview) -> Vec<&str> {
    overview
        .sections
        .iter()
        .map(|section| section.id.as_str())
        .collect()
}

fn of<'a>(overview: &'a Overview, id: &str) -> &'a Section {
    overview
        .sections
        .iter()
        .find(|section| section.id == id)
        .unwrap_or_else(|| panic!("no {id} among {:?}", ids(overview)))
}

fn findings(overview: &Overview) -> Vec<&Finding> {
    let Some(Section { blocks, .. }) = overview.sections.first() else {
        return Vec::new();
    };
    match &blocks[0] {
        Block::Diagnostics { findings } => findings.iter().collect(),
        _ => Vec::new(),
    }
}

fn titles(overview: &Overview) -> Vec<&str> {
    findings(overview)
        .iter()
        .map(|finding| finding.title.as_str())
        .collect()
}

fn text(text: &str) -> Vec<Span> {
    vec![Span::Text {
        text: text.to_owned(),
    }]
}

fn fields(section: &Section) -> Vec<(&str, &Shown)> {
    section
        .blocks
        .iter()
        .flat_map(|block| match block {
            Block::Fields { fields } => fields.as_slice(),
            _ => &[],
        })
        .map(|field| (field.label.as_str(), &field.value))
        .collect()
}

fn plain(text: &str) -> Shown {
    Shown::Text {
        text: text.to_owned(),
    }
}

#[test]
fn a_kind_without_a_describer_takes_the_extensions_page_first() {
    let set = Extensions::new([widgets()]);
    let object = widget("v1");
    let overview = page(&object, &gadgets(&object, &set), &set);

    assert_eq!(
        ids(&overview),
        [
            "core.diagnostics",
            "widgets.gadgets-ready",
            "widgets.more",
            "core.conditions",
            "core.spec",
            "core.status",
            "core.events",
            "core.metadata",
        ],
        "no printed Summary"
    );
    assert_eq!(overview.header.sentence, text("A widget of 3"));
    assert_eq!(
        overview.header.vitals,
        [Vital {
            label: "Gadgets".to_owned(),
            value: plain("1"),
            note: text("of 3"),
        }]
    );
    let [missing, fault] = &findings(&overview)[..] else {
        panic!("two findings: {:?}", titles(&overview));
    };
    assert_eq!(
        **missing,
        Finding {
            tone: Tone::Warning,
            title: "Gadgets are missing".to_owned(),
            detail: text("since long"),
            message: Some("gadgets missing".to_owned()),
            logs: None,
        }
    );
    assert_eq!(
        (fault.tone, fault.title.as_str(), fault.message.as_deref()),
        (
            Tone::Warning,
            "The Widgets extension failed on this object",
            Some("overview.findings[1].title: No such key: missing"),
        )
    );

    let table = of(&overview, "widgets.gadgets-ready");
    assert_eq!(
        (table.title.as_str(), &table.summary, table.fold),
        ("Gadgets, ready!", &text("1"), Fold::Open)
    );
    assert_eq!(
        table.blocks,
        [Block::Table {
            columns: vec!["Name".to_owned(), "State".to_owned()],
            rows: vec![vec![
                Shown::Link {
                    target: ObjectRef {
                        group: "example.com".to_owned(),
                        version: String::new(),
                        kind: "Gadget".to_owned(),
                        namespace: Some("a".to_owned()),
                        name: "g1".to_owned(),
                    },
                    text: "g1".to_owned(),
                },
                Shown::Toned {
                    text: "ok".to_owned(),
                    tone: Tone::Success,
                },
            ]],
        }]
    );
    let more = of(&overview, "widgets.more");
    assert_eq!((more.tone, more.fold), (Some(Tone::Danger), Fold::Folded));
    assert_eq!(
        fields(more),
        [
            (
                "Since",
                &Shown::Time {
                    at: "2026-12-01T10:00:00Z".to_owned()
                }
            ),
            (
                "Image",
                &Shown::Code {
                    text: "img:1".to_owned()
                }
            ),
            ("Now", &plain("2026-12-26T12:00:00Z")),
        ]
    );

    let Block::Conditions { conditions } = &of(&overview, "core.conditions").blocks[0] else {
        panic!("the conditions");
    };
    let read: Vec<(&str, Tone, bool)> = conditions
        .iter()
        .map(
            |Condition {
                 kind,
                 tone,
                 explained,
                 ..
             }| (kind.as_str(), *tone, *explained),
        )
        .collect();
    assert_eq!(
        read,
        [
            ("Ready", Tone::Warning, true),
            ("Scaling", Tone::Neutral, false),
            ("Degraded", Tone::Danger, false),
        ]
    );
}

#[test]
fn a_described_kinds_page_takes_what_extensions_add_after_its_own() {
    let mesh = extension(
        "mesh",
        "Mesh",
        r#"- group: ""
  kind: Pod
  resource: pods
  versions: [v1]
  overview:
    sentence: In the mesh
    vitals:
      - { label: Proxy, value: injected }
    findings:
      - { tone: danger, title: The proxy is not ready }
    sections:
      - { title: Proxy, fields: [{ label: Version, value: "1" }] }"#,
    );
    let pod = json!({
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": {"name": "p", "namespace": "a", "uid": "p-uid"},
        "spec": {
            "containers": [{"name": "app", "image": "app:1"}],
            "volumes": [{"name": "data", "emptyDir": {}}],
        },
        "status": {"phase": "Pending", "conditions": [
            {"type": "PodScheduled", "status": "False", "reason": "Unschedulable", "message": "no nodes"},
        ]},
    });
    let bare = page(&pod, &[], &Extensions::default());
    let overview = page(&pod, &[], &Extensions::new([mesh]));

    let mut expected = ids(&bare);
    let at = expected.len() - 1;
    assert_eq!(expected[at], "core.metadata");
    expected.insert(at, "mesh.proxy");
    assert_eq!(ids(&overview), expected);
    let own = titles(&bare);
    assert!(!own.is_empty());
    assert_eq!(
        titles(&overview),
        [own.as_slice(), &["The proxy is not ready"]].concat()
    );
    assert_eq!(
        overview.header.sentence, bare.header.sentence,
        "Twigo's where it has one"
    );
    assert_eq!(overview.header.vitals.last().unwrap().label, "Proxy");
    assert_eq!(of(&overview, "core.diagnostics").tone, Some(Tone::Danger));
}

#[test]
fn extensions_that_speak_of_one_kind_add_up_and_the_first_by_name_says_the_sentence() {
    let says = |name: &str, sentence: &str| {
        extension(
            name,
            name,
            &format!(
                "- group: example.com\n  kind: Widget\n  resource: widgets\n  versions: [v1]\n  overview:\n    sentence: {sentence}\n    findings:\n      - {{ tone: warning, title: {sentence} }}\n    sections:\n      - {{ title: Same, fields: [{{ label: A, value: 1 }}] }}\n      - {{ title: same, fields: [{{ label: A, value: 1 }}] }}"
            ),
        )
    };
    let set = Extensions::new([says("zeta", "Last"), says("alpha", "First")]);
    let overview = page(&widget("v1"), &[], &set);
    assert_eq!(
        overview.header.sentence,
        text("First"),
        "it stays beside findings"
    );
    assert_eq!(titles(&overview), ["First", "Last"]);
    assert_eq!(
        ids(&overview)[1..5],
        ["alpha.same", "alpha.same-2", "zeta.same", "zeta.same-2"]
    );
}

#[test]
fn a_list_still_to_come_holds_the_page_of_its_kind_and_one_refused_is_empty_and_said() {
    let set = Extensions::new([widgets()]);
    let object = widget("v1");
    let waiting = page(&object, &[], &set);
    assert_eq!(waiting.header.vitals, []);
    assert!(titles(&waiting).is_empty());
    assert!(!ids(&waiting).iter().any(|id| id.starts_with("widgets.")));
    let Block::Conditions { conditions } = &of(&waiting, "core.conditions").blocks[0] else {
        panic!("the conditions");
    };
    assert_eq!(
        conditions[1].tone,
        Tone::Neutral,
        "a state whatever is read"
    );

    let mut refused = gadgets(&object, &set);
    refused[0].found = Found::Unavailable {
        message: "gadgets.example.com is forbidden".to_owned(),
    };
    let overview = page(&object, &refused, &set);
    assert_eq!(overview.header.vitals[0].value, plain("0"));
    let could_not: Vec<(&str, Option<&str>)> = findings(&overview)
        .iter()
        .filter(|finding| finding.title.contains("could not read"))
        .map(|finding| (finding.title.as_str(), finding.message.as_deref()))
        .collect();
    assert_eq!(
        could_not,
        [(
            "The Widgets extension could not read gadgets.example.com",
            Some("gadgets.example.com is forbidden")
        )]
    );
}

fn ingress() -> Value {
    json!({
        "apiVersion": "networking.k8s.io/v1",
        "kind": "Ingress",
        "metadata": {"name": "web", "namespace": "a", "uid": "web-uid"},
        "spec": {},
    })
}

fn gateway(version: &str) -> Arc<Extension> {
    extension(
        "gateway",
        "Gateway",
        &format!(
            "- group: networking.k8s.io\n  kind: Ingress\n  resource: ingresses\n  versions: [{version}]\n  reads:\n    services: {{ group: \"\", version: v1, resource: services }}\n    classes: {{ group: networking.k8s.io, version: v1, resource: ingressclasses, namespaced: false }}\n  overview:\n    sentence: \"${{lists.services.size()}} services\""
        ),
    )
}

#[test]
fn a_list_that_the_describer_reads_is_needed_once() {
    let object = ingress();
    let own = needs(&object, &Extensions::default());
    let with = needs(&object, &Extensions::new([gateway("v1")]));
    assert_eq!(own.len(), 2);
    assert_eq!(with[..2], own[..]);
    let added: Vec<(&str, Option<&str>)> = with[2..]
        .iter()
        .map(|need| (need.resource.resource.as_str(), need.namespace.as_deref()))
        .collect();
    assert_eq!(added, [("ingressclasses", None)]);
}

#[test]
fn a_version_the_kind_was_not_written_for_takes_nothing_but_what_says_so() {
    let set = Extensions::new([widgets()]);
    let object = widget("v2");
    assert!(needs(&object, &set).is_empty());
    let overview = page(&object, &[], &set);
    assert_eq!(
        fields(of(&overview, "core.summary")),
        [
            ("Ready", &plain("False")),
            ("Extension", &plain("Widgets describes v1 of this kind")),
        ]
    );
    assert!(overview.header.sentence.is_empty());
    let Block::Conditions { conditions } = &of(&overview, "core.conditions").blocks[0] else {
        panic!("the conditions");
    };
    assert_eq!(
        conditions[1].tone,
        Tone::Warning,
        "its states are not taken"
    );

    let described = page(&ingress(), &[], &Extensions::new([gateway("v1beta1")]));
    let said = plain("Gateway describes v1beta1 of this kind");
    assert!(fields(of(&described, "core.metadata")).contains(&("Extension", &said)));
}

#[test]
fn an_expression_sees_the_release_that_helm_keeps_in_a_config_map_as_its_size() {
    let set = Extensions::new([extension(
        "releases",
        "Releases",
        r#"- group: ""
  kind: ConfigMap
  resource: configmaps
  versions: [v1]
  reads:
    maps: { group: "", version: v1, resource: configmaps }
  overview:
    sentence: "${object.data.release} ${lists.maps[0].data.release} ${lists.maps[1].data.release}""#,
    )]);
    let map = |name: &str, labels: Value| {
        json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {"name": name, "namespace": "a", "labels": labels},
            "data": {"release": "CANARY"},
        })
    };
    let release = map("sh.helm.release.v1.web.v1", json!({"owner": "helm"}));
    let [need] = &needs(&release, &set)[..] else {
        panic!("one list");
    };
    let facts = [Fact {
        need: need.clone(),
        found: Found::Listed {
            objects: Arc::new(vec![release.clone(), map("other", json!({}))]),
        },
    }];
    assert_eq!(
        page(&release, &facts, &set).header.sentence,
        text("<6 bytes> <6 bytes> CANARY")
    );
}
