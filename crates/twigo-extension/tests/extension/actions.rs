use std::collections::HashMap;

use serde_json::{Value as Json, json};
use twigo_extension::{
    Action, Body, Extension, Form, Given, Kind, Progress, Reader, Sight, Unwritten, User, Write,
    Written,
};
use twigo_ipc::{ActionWrites, FormField, FormInput};

use crate::{folders, widget};

/// A kind with each thing an action can have.
const SYNCED: &str = r#"
variables:
  running: "${object.?status.operationState.phase.orValue('') == 'Running'}"
actions:
  - name: sync
    title: Sync
    icon: sync
    pinned: true
    when: "${!vars.running}"
    note: "${object.spec.?automatic.orValue(false) ? 'Automatic sync goes on after it.' : ''}"
    inputs:
      - { name: revision, title: Revision, text: "${object.spec.revision}" }
      - name: scope
        title: Objects
        choice:
          options: [{ value: all, text: All }, { value: some, text: Choose }]
          default: all
      - name: objects
        title: Which
        when: "${inputs.scope == 'some'}"
        required: true
        choices:
          options: "${object.status.resources.map(r, {'value': {'kind': r.kind, 'name': r.name}, 'text': r.name, 'detail': r.kind})}"
      - { name: prune, title: Prune, flag: false }
    destructive: "${inputs.prune}"
    patch:
      operation:
        initiatedBy: { username: "${user.username}" }
        sync:
          revision: "${inputs.revision}"
          prune: "${inputs.prune}"
          resources: "${inputs.objects.size() > 0 ? inputs.objects : null}"
        retry: { limit: "${object.spec.retries + 1}" }
    follow:
      running: "${object.?status.operationState.message.orValue('')}"
      done: "${!has(object.operation) && object.status.operationState.phase == 'Succeeded'}"
      failed: "${object.?status.operationState.phase.orValue('') == 'Failed' ? object.status.operationState.message : ''}"
  - name: stop
    title: Stop Sync
    when: "${vars.running}"
    patch: { status: { operationState: { phase: Terminating } } }
  - name: backup
    title: Back Up
    many: true
    create:
      apiVersion: backups.example.com/v1
      kind: WidgetBackup
      metadata: { generateName: "${object.metadata.name}-" }
      spec: { widget: "${object.metadata.name}", at: "${now}" }
    follow:
      done: "${created.?status.phase.orValue('') == 'Done'}"
overview:
  sections:
    - title: History
      table:
        columns: [Revision]
        rows:
          - each: "${object.status.history}"
            cells: ["${item.revision}"]
            actions:
              - { action: sync, title: Sync to This, inputs: { revision: "${item.revision}" } }
              - { action: stop }
"#;

fn object() -> Json {
    json!({
        "apiVersion": "example.com/v1",
        "kind": "Widget",
        "metadata": {"name": "web", "namespace": "shop"},
        "spec": {"revision": "main", "retries": 4, "automatic": true},
        "status": {
            "resources": [{"kind": "Gadget", "name": "a"}, {"kind": "Gear", "name": "b"}],
            "history": [{"revision": "v1"}, {"revision": 2}],
        },
    })
}

fn user() -> User {
    User {
        username: "ann".to_owned(),
        groups: vec!["ops".to_owned()],
    }
}

fn given<const N: usize>(values: [(&str, Json); N]) -> Given {
    values
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

/// What `then` makes of what the action's expressions see of `object`.
fn seeing<T>(object: &Json, then: impl FnOnce(&Sight<'_>) -> T) -> T {
    seeing_at("2026-12-26T12:00:00Z", object, then)
}

fn seeing_at<T>(now: &str, object: &Json, then: impl FnOnce(&Sight<'_>) -> T) -> T {
    let (lists, user) = (HashMap::new(), user());
    then(&Sight {
        object,
        lists: &lists,
        user: Some(&user),
        now: now.parse().unwrap(),
    })
}

fn form(kind: &Kind, action: &str, objects: &[Json], given: &Given) -> Form {
    let (lists, user) = (HashMap::new(), user());
    let sights: Vec<Sight<'_>> = objects
        .iter()
        .map(|object| Sight {
            object,
            lists: &lists,
            user: Some(&user),
            now: "2026-12-26T12:00:00Z".parse().unwrap(),
        })
        .collect();
    kind.form(kind.action(action).unwrap(), &sights, given)
}

fn write(kind: &Kind, action: &str, object: &Json, given: &Given) -> Result<Write, Unwritten> {
    let action = kind.action(action).unwrap();
    seeing(object, |sight| kind.write(action, sight, given))
}

fn patch(kind: &Kind, object: &Json, given: &Given) -> Json {
    match write(kind, &kind.actions[0].name, object, given) {
        Ok(Write {
            body: Written::Patch(patch),
            ..
        }) => patch,
        other => panic!("{other:?}"),
    }
}

/// The patch of an action whose one field `a` is `value`.
fn patched(value: &str, object: &Json) -> Result<Json, Unwritten> {
    let kind = widget(&format!(
        "actions:\n  - name: act\n    title: Act\n    patch:\n      a: {value}"
    ));
    write(&kind, "act", object, &Given::new()).map(|write| match write.body {
        Written::Patch(patch) => patch["a"].clone(),
        Written::Create(object) => panic!("{object}"),
    })
}

fn failed(unwritten: Unwritten) -> (String, String) {
    match unwritten {
        Unwritten::Faults(faults) => {
            let fault = faults.into_iter().next().expect("it says what failed");
            (fault.at.expect("and where"), fault.message)
        }
        other => panic!("{other:?}"),
    }
}

fn names(form: &Form) -> Vec<&str> {
    form.inputs.iter().map(|input| &*input.name).collect()
}

fn input<'a>(form: &'a Form, name: &str) -> &'a FormInput {
    let input = form.inputs.iter().find(|input| input.name == name);
    input.unwrap_or_else(|| panic!("{form:?} asks no {name}"))
}

fn text(value: &str) -> FormField {
    FormField::Text {
        value: Some(value.to_owned()),
    }
}

#[test]
fn an_untouched_form_has_its_defaults_and_writes_them() {
    let kind = widget(SYNCED);
    let form = form(&kind, "sync", &[object()], &Given::new());
    assert_eq!(names(&form), ["revision", "scope", "prune"]);
    assert_eq!(input(&form, "revision").field, text("main"));
    assert!(form.ready, "{form:?}");

    let write = write(&kind, "sync", &object(), &Given::new()).unwrap();
    assert_eq!(
        write.body,
        Written::Patch(json!({"operation": {
            "initiatedBy": {"username": "ann"},
            "sync": {"revision": "main", "prune": false, "resources": null},
            "retry": {"limit": 5},
        }}))
    );
    assert_eq!(
        write.note.as_deref(),
        Some("Automatic sync goes on after it.")
    );
    assert!(!write.destructive);
}

#[test]
fn what_is_given_shows_what_depends_on_it_and_is_written() {
    let kind = widget(SYNCED);
    let some = given([("scope", json!("some")), ("prune", json!(true))]);
    let asked = form(&kind, "sync", &[object()], &some);
    assert_eq!(names(&asked), ["revision", "scope", "objects", "prune"]);
    assert!(!asked.ready, "a required list is empty");
    assert_eq!(
        write(&kind, "sync", &object(), &some),
        Err(Unwritten::Unanswered {
            title: "Which".to_owned(),
            problem: None
        })
    );

    let both = json!([{"name": "b", "kind": "Gear"}, {"name": "a", "kind": "Gadget"}]);
    let chosen = given([
        ("scope", json!("some")),
        ("objects", both),
        ("prune", json!(true)),
    ]);
    assert!(form(&kind, "sync", &[object()], &chosen).ready);
    let write = write(&kind, "sync", &object(), &chosen).unwrap();
    let Written::Patch(patch) = &write.body else {
        panic!("{write:?}");
    };
    assert_eq!(
        patch["operation"]["sync"]["resources"],
        json!([{"kind": "Gadget", "name": "a"}, {"kind": "Gear", "name": "b"}]),
        "in the options' order"
    );
    assert!(write.destructive);
}

#[test]
fn a_value_of_an_input_that_is_not_shown_does_not_count() {
    let kind = widget(SYNCED);
    let stale = given([("objects", json!([{"kind": "Gadget", "name": "gone"}]))]);
    let written = patch(&kind, &object(), &stale);
    assert_eq!(written["operation"]["sync"]["resources"], Json::Null);
}

#[test]
fn what_an_input_cannot_hold_is_said_on_it_and_not_written() {
    let kind = widget(SYNCED);
    let cases = [
        ("revision", json!(7), "takes a text"),
        ("prune", json!("yes"), "takes true or false"),
        ("scope", json!("none"), "\"none\" is none of its options"),
    ];
    for (name, value, problem) in cases {
        let given = given([(name, value)]);
        let form = form(&kind, "sync", &[object()], &given);
        assert_eq!(input(&form, name).problem.as_deref(), Some(problem));
        assert!(!form.ready);
        assert!(
            matches!(
                write(&kind, "sync", &object(), &given),
                Err(Unwritten::Unanswered { problem: Some(said), .. }) if said == problem
            ),
            "{name}"
        );
    }
    let gone = given([
        ("scope", json!("some")),
        ("objects", json!([{"kind": "Gadget", "name": "c"}])),
    ]);
    let form = form(&kind, "sync", &[object()], &gone);
    let objects = input(&form, "objects");
    assert!(
        objects
            .problem
            .as_ref()
            .unwrap()
            .contains("none of its options")
    );
    assert!(
        matches!(&objects.field, FormField::Choices { value: None, options } if options.len() == 2),
        "the options that are there stay: {objects:?}"
    );
}

#[test]
fn a_choice_without_a_default_has_to_be_made() {
    let kind = widget(
        "actions:\n  - name: act\n    title: Act\n    inputs:\n      - name: zone\n        title: Zone\n        choice: { options: \"${object.zones}\" }\n      - name: late\n        title: Late\n        when: \"${inputs.zone == 2}\"\n        text: x\n    patch: { zone: \"${inputs.zone}\" }",
    );
    let object = json!({"zones": [{"value": 1, "text": "one"}, {"value": 2, "text": "two"}]});
    let asked = form(&kind, "act", std::slice::from_ref(&object), &Given::new());
    assert_eq!(names(&asked), ["zone"]);
    assert!(input(&asked, "zone").required && !asked.ready);
    assert!(write(&kind, "act", &object, &Given::new()).is_err());

    let two = given([("zone", json!(2))]);
    assert_eq!(
        names(&form(&kind, "act", std::slice::from_ref(&object), &two)),
        ["zone", "late"]
    );
    assert_eq!(patch(&kind, &object, &two), json!({"zone": 2}));
}

#[test]
fn a_part_of_a_form_that_fails_is_said_and_nothing_is_written() {
    let kind = widget(SYNCED);
    let mut broken = object();
    broken["spec"].as_object_mut().unwrap().remove("revision");
    let shown = form(&kind, "sync", &[broken.clone()], &Given::new());
    let problem = input(&shown, "revision").problem.as_ref().unwrap();
    assert!(
        problem.starts_with("actions[0].inputs[0].text: No such key"),
        "{problem}"
    );
    assert!(!shown.ready);
    let filled = given([("revision", json!("v2"))]);
    assert!(form(&kind, "sync", &[broken.clone()], &filled).ready);
    assert!(write(&kind, "sync", &broken, &filled).is_ok());

    broken["status"]
        .as_object_mut()
        .unwrap()
        .remove("resources");
    let some = given([("scope", json!("some")), ("revision", json!("v2"))]);
    let shown = form(&kind, "sync", &[broken], &some);
    assert_eq!(names(&shown), ["revision", "scope", "prune"]);
    let (_, fault) = &shown.faults[0];
    assert_eq!(
        fault.at.as_deref(),
        Some("actions[0].inputs[2].choices.options")
    );
}

#[test]
fn a_default_that_is_not_shown_and_fails_fails_what_reads_it() {
    let kind = |patch: &str| {
        widget(&format!(
            "actions:\n  - name: act\n    title: Act\n    inputs:\n      - name: a\n        title: A\n        when: \"${{false}}\"\n        text: \"${{object.missing}}\"\n    patch: {{ b: \"{patch}\" }}"
        ))
    };
    assert_eq!(
        patch(
            &kind("${has(object.missing) ? inputs.a : 'none'}"),
            &json!({}),
            &Given::new()
        ),
        json!({"b": "none"})
    );
    let fault = write(&kind("${inputs.a}"), "act", &json!({}), &Given::new()).unwrap_err();
    assert_eq!(failed(fault).0, "actions[0].inputs[0].text");
}

#[test]
fn what_a_patch_holds_keeps_its_type() {
    let object = json!({"n": 3, "big": 18_446_744_073_709_551_615_u64, "f": 1.5, "m": {"b": [1, "x", null]}});
    let cases = [
        ("\"${object.n}\"", json!(3)),
        ("\"${object.n * 2}\"", json!(6)),
        ("\"${object.big}\"", json!(18_446_744_073_709_551_615_u64)),
        ("\"${object.f}\"", json!(1.5)),
        ("\"${object.m}\"", json!({"b": [1, "x", null]})),
        ("\"v${object.n}\"", json!("v3")),
        ("\"${object.?n}\"", json!(3)),
        ("\"${now}\"", json!("2026-12-26T12:00:00Z")),
        ("null", json!(null)),
        ("\"${null}\"", json!(null)),
        (
            "[{ each: \"${[1, 2]}\", n: \"${item}\" }]",
            json!([{"n": 1}, {"n": 2}]),
        ),
    ];
    for (value, written) in cases {
        assert_eq!(patched(value, &object).unwrap(), written, "{value}");
    }
}

#[test]
fn what_json_does_not_have_is_no_part_of_a_patch() {
    for value in [
        "\"${object.?missing}\"",
        "\"${{'a': object.?missing}}\"",
        "\"${b'a'}\"",
        "\"${0.0 / 0.0}\"",
        "\"${{1: 'a'}}\"",
        "\"${object.missing}\"",
    ] {
        let (at, _) = failed(patched(value, &json!({})).expect_err(value));
        assert!(at.starts_with("actions[0].patch"), "{value}: {at}");
    }
}

#[test]
fn a_computed_patch_is_held_to_the_metadata_it_may_change() {
    let kind = widget(
        "actions:\n  - name: act\n    title: Act\n    patch: { metadata: \"${object.next}\" }",
    );
    let labels = json!({"next": {"labels": {"a": "b"}, "annotations": null}});
    assert_eq!(
        patch(&kind, &labels, &Given::new()),
        json!({"metadata": labels["next"]})
    );
    for (next, at) in [
        (json!({"name": "other"}), "actions[0].patch.metadata.name"),
        (
            json!({"finalizers": []}),
            "actions[0].patch.metadata.finalizers",
        ),
        (json!(null), "actions[0].patch.metadata"),
    ] {
        let unwritten = write(&kind, "act", &json!({"next": next}), &Given::new());
        assert_eq!(failed(unwritten.unwrap_err()).0, at);
    }
}

#[test]
fn computed_metadata_of_a_new_object_is_held_to_what_written_one_is() {
    let kind = widget(
        "actions:\n  - name: act\n    title: Act\n    create: { apiVersion: v1, kind: Pod, metadata: \"${object.next}\" }",
    );
    let written = |next: &Json| write(&kind, "act", &json!({ "next": next }), &Given::new());
    let labels = json!({"a": "b"});
    for (next, metadata) in [
        (
            json!({"name": "a", "namespace": "shop", "labels": labels}),
            json!({"name": "a", "namespace": "shop", "labels": labels}),
        ),
        (
            json!({"name": "", "generateName": "a-", "namespace": null}),
            json!({"generateName": "a-"}),
        ),
    ] {
        let Written::Create(made) = written(&next).unwrap().body else {
            panic!("{next}");
        };
        assert_eq!(made["metadata"], metadata);
    }
    for (next, at) in [
        (json!("a"), "metadata"),
        (json!({"labels": labels}), "metadata"),
        (json!({"name": "", "generateName": null}), "metadata"),
        (json!({"name": "a/b"}), "metadata.name"),
        (json!({"name": 7}), "metadata.name"),
        (
            json!({"name": "a", "namespace": "n".repeat(64)}),
            "metadata.namespace",
        ),
        (json!({"name": "a", "generation": 7}), "metadata.generation"),
    ] {
        let (place, message) = failed(written(&next).expect_err(&next.to_string()));
        assert_eq!(place, format!("actions[0].create.{at}"), "{message}");
    }
}

#[test]
fn what_a_character_hides_is_shown_in_the_words_an_action_computes() {
    let kind = widget(
        r#"
actions:
  - name: act
    title: Act
    note: "${object.words}"
    inputs:
      - name: a
        title: A
        choice:
          options: "${[{'value': 1, 'text': object.words, 'detail': object.words}]}"
          default: 1
      - name: b
        title: B
        choice:
          options: [{ value: 1, text: "${object.words}", detail: "${object.words}" }]
          default: 1
    patch: { a: "${object.words}" }
    follow:
      running: "${object.words}"
      done: "${false}"
      failed: "${object.phase == 'Failed' ? object.words : ''}"
overview:
  sections:
    - title: History
      table:
        columns: [Revision]
        rows: [{ cells: [1], actions: [{ action: act, title: "${object.words}" }] }]
"#,
    );
    let object =
        |phase: &str| json!({"phase": phase, "words": "one\n\ttwo\u{202e}\u{1b}й\u{200b}"});
    let lines = "one\n\ttwo\\u{202e}\\u{1b}й\\u{200b}";
    let line = "one\\n\\ttwo\\u{202e}\\u{1b}й\\u{200b}";

    let going = object("Going");
    let write = write(&kind, "act", &going, &Given::new()).unwrap();
    assert_eq!(write.note.as_deref(), Some(lines));
    assert_eq!(
        write.body,
        Written::Patch(json!({"a": going["words"]})),
        "what is written stays as it is"
    );
    let form = form(&kind, "act", std::slice::from_ref(&going), &Given::new());
    for name in ["a", "b"] {
        let FormField::Choice { options, .. } = &input(&form, name).field else {
            panic!("{form:?}");
        };
        assert_eq!(options[0].text, line, "{name}");
        assert_eq!(options[0].detail.as_deref(), Some(line), "{name}");
    }
    let action = kind.action("act").unwrap();
    let progress = |object: &Json| {
        seeing(object, |sight| {
            kind.progress(action, sight, &write, None).unwrap()
        })
    };
    assert_eq!(progress(&going), Progress::Running(Some(line.to_owned())));
    assert_eq!(
        progress(&object("Failed")),
        Progress::Failed(lines.to_owned())
    );
    let now = "2026-12-26T12:00:00Z".parse().unwrap();
    let page = kind.page(&going, &HashMap::new(), now, Reader::Person);
    let Body::Table(table) = &page.sections[0].body else {
        panic!("{:?}", page.sections);
    };
    assert_eq!(table.rows[0].actions[0].title, line);
}

#[test]
fn an_input_has_at_most_five_thousand_options() {
    let count = |options: &str, object: &Json| {
        let kind = widget(&format!(
            "actions:\n  - name: act\n    title: Act\n    inputs: [{{ name: a, title: A, choice: {{ options: {options} }} }}]\n    patch: {{ a: 1 }}"
        ));
        let form = form(&kind, "act", std::slice::from_ref(object), &Given::new());
        let Some((_, fault)) = form.faults.first() else {
            return Ok(match &form.inputs[0].field {
                FormField::Choice { options, .. } => options.len(),
                other => panic!("{other:?}"),
            });
        };
        assert!(form.inputs.is_empty() && !form.ready);
        Err(fault.at.clone().unwrap())
    };
    let options = |count: usize| {
        let each = (0..count).map(|option| json!({"value": option, "text": "one"}));
        each.collect::<Json>()
    };
    let past = Err("actions[0].inputs[0].choice.options".to_owned());
    let computed = "\"${object.options}\"";
    assert_eq!(
        count(computed, &json!({"options": options(5000)})),
        Ok(5000)
    );
    assert_eq!(count(computed, &json!({"options": options(5001)})), past);
    assert_eq!(count(&options(5001).to_string(), &json!({})), past);
}

#[test]
fn an_action_says_what_it_writes_and_whether_it_has_a_form() {
    let kind = widget(SYNCED);
    let asks: Vec<bool> = kind.actions.iter().map(Action::asks).collect();
    assert_eq!(asks, [true, false, false]);
    let writes: Vec<&ActionWrites> = kind.actions.iter().map(|action| &action.writes).collect();
    assert_eq!(
        writes,
        [
            &ActionWrites::Object,
            &ActionWrites::Status,
            &ActionWrites::Create {
                group: "backups.example.com".to_owned(),
                version: "v1".to_owned(),
                kind: "WidgetBackup".to_owned(),
                elsewhere: false,
            }
        ]
    );
    let backup = write(&kind, "backup", &object(), &Given::new()).unwrap();
    assert_eq!(
        backup.body,
        Written::Create(json!({
            "apiVersion": "backups.example.com/v1",
            "kind": "WidgetBackup",
            "metadata": {"generateName": "web-"},
            "spec": {"widget": "web", "at": "2026-12-26T12:00:00Z"},
        }))
    );
}

#[test]
fn a_new_object_says_that_it_may_go_to_another_namespace() {
    for (metadata, may) in [
        ("{ name: b }", false),
        ("{ name: b, labels: { namespace: far } }", false),
        ("{ name: b, namespace: far }", true),
        ("{ name: b, namespace: \"${object.spec.to}\" }", true),
        ("\"${object.spec.metadata}\"", true),
    ] {
        let kind = widget(&format!(
            "actions: [{{ name: act, title: Act, create: {{ apiVersion: example.com/v1, kind: Backup, metadata: {metadata} }} }}]"
        ));
        let ActionWrites::Create { elsewhere, .. } = kind.actions[0].writes else {
            panic!("{kind:?}");
        };
        assert_eq!(elsewhere, may, "{metadata}");
    }
}

#[test]
fn an_action_reads_only_what_its_expressions_reach() {
    let kind = widget(
        "reads:\n  a: { group: example.com, version: v1, resource: as }\n  b: { group: example.com, version: v1, resource: bs }\n  c: { group: example.com, version: v1, resource: cs }\nvariables:\n  far: \"${lists.a.size()}\"\n  near: \"${vars.far}\"\nactions:\n  - name: one\n    title: One\n    inputs:\n      - { name: n, title: N, text: \"${lists.b.size()}\" }\n    patch: { n: \"${vars.near}\", by: \"${user.username}\", at: \"${now}\" }\n  - { name: two, title: Two, when: \"${has(lists.c)}\", patch: { n: 1 } }\n  - { name: all, title: All, patch: { n: \"${lists.size()}\" } }",
    );
    let reads = |needs: &twigo_extension::Needs| {
        let names: Vec<_> = needs.reads.iter().map(|read| read.name.clone()).collect();
        (names.join(""), needs.now, needs.user)
    };
    let one = kind.action("one").unwrap();
    assert_eq!(reads(&one.form_needs), ("b".to_owned(), false, false));
    assert_eq!(reads(&one.needs), ("ab".to_owned(), true, true));
    let two = kind.action("two").unwrap();
    assert_eq!(reads(&two.form_needs), ("c".to_owned(), false, false));
    let all = kind.action("all").unwrap();
    assert_eq!(reads(&all.needs), ("abc".to_owned(), false, false));
    assert_eq!(reads(&kind.page_needs), ("c".to_owned(), false, false));
}

#[test]
fn several_objects_are_asked_once() {
    let kind = widget(SYNCED);
    let mut other = object();
    other["spec"]["revision"] = json!("v2");
    let mut running = object();
    running["status"]["operationState"] = json!({"phase": "Running"});
    let objects = [object(), other.clone(), running];
    let asked = form(&kind, "sync", &objects, &Given::new());
    assert_eq!(asked.offered, [true, true, false]);
    let revision = input(&asked, "revision");
    assert_eq!(
        revision.field,
        FormField::Text { value: None },
        "each has its own"
    );
    assert!(!revision.required && asked.ready);

    let some = given([("scope", json!("some")), ("revision", json!("v3"))]);
    let both = form(&kind, "sync", &objects[..2], &some);
    assert_eq!(input(&both, "revision").field, text("v3"));
    assert!(matches!(
        &input(&both, "objects").field,
        FormField::Choices { options, .. } if options.len() == 2
    ));
}

#[test]
fn options_that_differ_between_the_objects_are_not_asked() {
    let kind = |default: &str| {
        widget(&format!(
            "actions:\n  - name: act\n    title: Act\n    inputs:\n      - name: to\n        title: To\n        choice:\n          options: \"${{object.options}}\"\n{default}    patch: {{ to: \"${{inputs.to}}\" }}"
        ))
    };
    let option = |value: &str| json!({"value": value, "text": value});
    let objects = [
        json!({"first": "a", "options": [option("a"), option("b")]}),
        json!({"first": "c", "options": [option("c"), option("b")]}),
    ];
    let b = given([("to", json!("b"))]);

    let kept = kind("          default: \"${object.first}\"\n");
    let asked = form(&kept, "act", &objects, &b);
    assert_eq!((names(&asked), asked.ready), (vec![], true));
    assert_eq!(asked.given, Given::new());
    let defaults = objects
        .each_ref()
        .map(|object| patch(&kept, object, &asked.given));
    assert_eq!(defaults, [json!({"to": "a"}), json!({"to": "c"})]);

    let asked = form(&kind(""), "act", &objects, &b);
    let to = input(&asked, "to");
    assert!(to.problem.is_some() && !asked.ready, "{asked:?}");
    assert!(matches!(&to.field, FormField::Choice { value: None, options } if options.is_empty()));
}

#[test]
fn a_followed_action_goes_on_until_it_says_how_it_ended() {
    let kind = widget(SYNCED);
    let action = kind.action("sync").unwrap();
    let write = write(&kind, "sync", &object(), &Given::new()).unwrap();
    let progress = |change: &dyn Fn(&mut Json)| {
        let mut object = object();
        change(&mut object);
        seeing(&object, |sight| kind.progress(action, sight, &write, None))
    };
    let state = |phase: &str| {
        let state = json!({"phase": phase, "message": format!("it says {phase}")});
        move |object: &mut Json| object["status"]["operationState"] = state.clone()
    };
    assert_eq!(
        progress(&|object| object["operation"] = json!({})),
        Ok(Progress::Running(None))
    );
    assert_eq!(
        progress(&state("Running")),
        Ok(Progress::Running(Some("it says Running".to_owned())))
    );
    assert_eq!(progress(&state("Succeeded")), Ok(Progress::Done));
    assert_eq!(
        progress(&state("Failed")),
        Ok(Progress::Failed("it says Failed".to_owned()))
    );
    let faults = progress(&|_| {}).unwrap_err();
    assert_eq!(faults[0].at.as_deref(), Some("actions[0].follow.done"));

    let backup = kind.action("backup").unwrap();
    let write = self::write(&kind, "backup", &object(), &Given::new()).unwrap();
    for (created, went) in [
        (json!({}), Progress::Running(None)),
        (json!({"status": {"phase": "Done"}}), Progress::Done),
    ] {
        let progress = seeing(&object(), |sight| {
            kind.progress(backup, sight, &write, Some(&created))
        });
        assert_eq!(progress, Ok(went));
    }
    let stop = kind.action("stop").unwrap();
    let progress = seeing(&object(), |sight| kind.progress(stop, sight, &write, None));
    assert_eq!(progress, Ok(Progress::Done), "nothing to follow");
}

#[test]
fn a_rollout_of_the_example_ends_with_its_own_condition_and_not_the_one_before() {
    let read = |file: &str| std::fs::read_to_string(folders().join("cluster-api").join(file));
    let extension = Extension::read("cluster-api", &read("extension.yaml").unwrap()).unwrap();
    let kind = extension
        .kinds
        .iter()
        .find(|kind| kind.kind == "MachineDeployment")
        .unwrap();
    let rollout = kind.action("rollout").unwrap();
    let example = read("examples/worker-group-available.yaml").unwrap();
    let mut object = serde_saphyr::from_str::<Json>(&example).unwrap()["object"].take();
    let after = "2026-12-26T20:00:00Z";
    let write = |object: &Json| {
        seeing_at(after, object, |sight| {
            kind.write(rollout, sight, &Given::new())
        })
    };
    let written = write(&object).unwrap();
    let progress = |object: &Json| {
        seeing_at(after, object, |sight| {
            kind.progress(rollout, sight, &written, None)
        })
    };
    object["spec"]["rollout"] = json!({ "after": after });
    let running = |text: &str| Ok(Progress::Running(Some(text.to_owned())));
    assert_eq!(
        progress(&object),
        running("Waiting for the rollout to start")
    );
    let mut went = |status: &str, at: &str, new: u32| {
        object["status"]["upToDateReplicas"] = json!(new);
        let conditions = object["status"]["conditions"].as_array_mut().unwrap();
        let rolling = conditions
            .iter_mut()
            .find(|condition| condition["type"] == "RollingOut")
            .unwrap();
        rolling["status"] = json!(status);
        rolling["lastTransitionTime"] = json!(at);
        let offered = write(&object).is_ok();
        assert_eq!(offered, status == "False", "one rollout at a time");
        progress(&object)
    };
    assert_eq!(
        went("True", "2026-12-26T20:00:09Z", 1),
        running("1 of 3 machines are new")
    );
    assert_eq!(went("False", "2026-12-26T20:04:00Z", 3), Ok(Progress::Done));
}

#[test]
fn a_page_says_which_actions_hold_and_its_rows_offer_those() {
    let kind = widget(SYNCED);
    let page = |object: &Json, reader| {
        let now = "2026-12-26T12:00:00Z".parse().unwrap();
        kind.page(object, &HashMap::new(), now, reader)
    };
    let shown = page(&object(), Reader::Person);
    assert_eq!(
        (&shown.actions[..], shown.faults),
        (&["sync".to_owned(), "backup".to_owned()][..], vec![])
    );
    let Body::Table(table) = &shown.sections[0].body else {
        panic!("{:?}", shown.sections);
    };
    let offered = |row: usize| {
        let actions = &table.rows[row].actions;
        assert_eq!(actions.len(), 1, "one that does not hold is not offered");
        (actions[0].title.as_str(), actions[0].inputs.clone())
    };
    assert_eq!(
        offered(0),
        ("Sync to This", given([("revision", json!("v1"))]))
    );
    assert_eq!(
        offered(1),
        ("Sync to This", given([("revision", json!("2"))]))
    );

    for reader in [Reader::Preview, Reader::Agent] {
        let shown = page(&object(), reader);
        assert_eq!(shown.actions, Vec::<String>::new());
        let Body::Table(table) = &shown.sections[0].body else {
            panic!("{:?}", shown.sections);
        };
        assert!(table.rows.iter().all(|row| row.actions.is_empty()));
    }
}
