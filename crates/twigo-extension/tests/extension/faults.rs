use crate::{file, read, widget_file};

#[test]
fn a_fault_says_where_it_is_and_what_is_wrong() {
    let cases = [
        (
            widget_file("health: ok"),
            "kinds[0].health",
            "\"ok\" is not failing, pending, healthy or finished",
        ),
        (
            widget_file("health: \"${object.status}\""),
            "kinds[0].health",
            "`object` is not seen here",
        ),
        (
            widget_file("overview:\n  sentence: \"${cells.Name}\""),
            "kinds[0].overview.sentence",
            "`cells` is not seen here",
        ),
        (
            widget_file("overview:\n  sentence: \"at ${item}\""),
            "kinds[0].overview.sentence",
            "`item` is not seen here",
        ),
        (
            widget_file("overview:\n  sentence: \"${objects.name}\""),
            "kinds[0].overview.sentence",
            "there is no `objects`",
        ),
        (
            widget_file("overview:\n  sentence: \"${object.name.shout()}\""),
            "kinds[0].overview.sentence",
            "there is no function `shout`",
        ),
        (
            widget_file("overview:\n  sentence: \"${frobnicate(object)}\""),
            "kinds[0].overview.sentence",
            "there is no function `frobnicate`",
        ),
        (
            widget_file("overview:\n  sentence: \"${[1].map(x, x + y)}\""),
            "kinds[0].overview.sentence",
            "there is no `y`",
        ),
        (
            widget_file("overview:\n  sentence: \"${vars.nope}\""),
            "kinds[0].overview.sentence",
            "there is no variable `nope`",
        ),
        (
            widget_file("overview:\n  sentence: \"${vars.size()}\""),
            "kinds[0].overview.sentence",
            "a variable is read by its name, as `vars.<name>`",
        ),
        (
            widget_file("overview:\n  sentence: \"${lists.gadgets}\""),
            "kinds[0].overview.sentence",
            "`reads` has no `gadgets`",
        ),
        (
            widget_file("overview:\n  sentence: \"${lists['gadgets']}\""),
            "kinds[0].overview.sentence",
            "`reads` has no `gadgets`",
        ),
        (
            widget_file("overview:\n  sentence: \"a ${object\""),
            "kinds[0].overview.sentence",
            "has a `${` that is not closed",
        ),
        (
            widget_file("variables:\n  a: \"${vars.b}\"\n  b: \"${vars.a}\"\n  c: \"${vars.a}\""),
            "kinds[0].variables",
            "go round in a circle: a → b → a",
        ),
        (
            widget_file("variables:\n  a: { b: [\"${vars.a}\"] }"),
            "kinds[0].variables",
            "go round in a circle: a → a",
        ),
        (
            widget_file("variables:\n  a: [{ when: true, b: 1 }]"),
            "kinds[0].variables.a[0].when",
            "is written as one `${…}`",
        ),
        (
            widget_file(
                "overview:\n  vitals:\n    - { when: \"yes ${object.a}\", label: A, value: 1 }",
            ),
            "kinds[0].overview.vitals[0].when",
            "is written as one `${…}`",
        ),
        (
            widget_file("overview:\n  findings:\n    - { tone: success, title: A }"),
            "kinds[0].overview.findings[0].tone",
            "\"success\" is not warning or danger",
        ),
        (
            widget_file("overview:\n  vitals:\n    - { label: A, value: { text: a, tone: loud } }"),
            "kinds[0].overview.vitals[0].value.tone",
            "\"loud\" is not neutral, success, warning or danger",
        ),
        (
            widget_file("overview:\n  vitals:\n    - { label: A, value: { time: yesterday } }"),
            "kinds[0].overview.vitals[0].value",
            "\"yesterday\" is not an RFC 3339 time",
        ),
        (
            widget_file("overview:\n  sections:\n    - { title: A }"),
            "kinds[0].overview.sections[0]",
            "has `fields` or a `table`, one of the two",
        ),
        (
            widget_file(
                "overview:\n  sections:\n    - { title: A, fields: [], table: { columns: [], rows: [] } }",
            ),
            "kinds[0].overview.sections[0]",
            "has `fields` or a `table`, one of the two",
        ),
        (
            widget_file(
                "overview:\n  sections:\n    - { title: A, table: { columns: [A, B], rows: [{ cells: [1] }] } }",
            ),
            "kinds[0].overview.sections[0].table.rows[0].cells",
            "1 cells for 2 columns",
        ),
        (
            file("- { group: \"\", kind: Secret, resource: secrets, versions: [v1] }"),
            "kinds[0]",
            "no extension sees a Secret",
        ),
        (
            widget_file("reads:\n  keys: { group: \"\", version: v1, resource: secrets }"),
            "kinds[0].reads.keys",
            "no extension sees a Secret",
        ),
        (
            widget_file("owns:\n  - { group: apps/v1, kind: Deployment }"),
            "kinds[0].owns[0].group",
            "is not an API group, which is written without its version",
        ),
        (
            widget_file(
                "owns:\n  - { group: apps, kind: Deployment }\n  - { group: \"\", kind: secrets.v1 }",
            ),
            "kinds[0].owns[1].kind",
            "is not a kind",
        ),
        (
            widget_file("reads:\n  keys: { group: \"\", version: v1, resource: pods/../secrets }"),
            "kinds[0].reads.keys.resource",
            "is not a resource, which is a plural in lower case",
        ),
        (
            widget_file("reads:\n  keys: { group: .., version: v1, resource: gadgets }"),
            "kinds[0].reads.keys.group",
            "is not an API group, which is written without its version",
        ),
        (
            widget_file("reads:\n  keys: { group: \"\", version: v1/, resource: gadgets }"),
            "kinds[0].reads.keys.version",
            "is not a version",
        ),
        (
            file(
                "- { group: example.com, kind: Widget, resource: widgets, versions: [v1] }\n- { group: example.com, kind: Widget, resource: widgets, versions: [v2] }",
            ),
            "kinds[1]",
            "another entry speaks of this kind",
        ),
        (
            file(
                "- { group: example.com, kind: Widget, resource: widgets, versions: [v1] }\n- { group: example.com, kind: Widget, resource: gadgets, versions: [v1] }",
            ),
            "kinds[1]",
            "another entry speaks of this kind",
        ),
        (
            widget_file("").replace("example.com\n", "example.com/v1\n"),
            "kinds[0].group",
            "is not an API group, which is written without its version",
        ),
        (
            widget_file("").replace("resource: widgets", "resource: Widgets"),
            "kinds[0].resource",
            "is not a resource, which is a plural in lower case",
        ),
        (
            widget_file("").replace("kind: Widget", "kind: widgets.example.com"),
            "kinds[0].kind",
            "is not a kind",
        ),
        (
            widget_file("").replace("[v1]", "[]"),
            "kinds[0].versions",
            "names no version",
        ),
        (
            widget_file("").replace("[v1]", "[v1, example.com/v2]"),
            "kinds[0].versions[1]",
            "is not a version",
        ),
        (
            widget_file("variables:\n  my-var: 1"),
            "kinds[0].variables.my-var",
            "is not a name that `vars.<name>` can read",
        ),
        (
            widget_file("variables:\n  1a: 1"),
            "kinds[0].variables.1a",
            "is not a name that `vars.<name>` can read",
        ),
        (
            widget_file("variables:\n  true: 1"),
            "kinds[0].variables.true",
            "is not a name that `vars.<name>` can read",
        ),
        (
            widget_file("overview:\n  sentence: \"${Widget{a: 1}.a}\""),
            "kinds[0].overview.sentence",
            "there is no type `Widget`",
        ),
        (
            widget_file("variables:\n  a: 1\noverview:\n  sentence: \"${.vars.a}\""),
            "kinds[0].overview.sentence",
            "there is no `.vars`",
        ),
        (
            widget_file("variables:\n  a: 1\noverview:\n  sentence: \"${vars.?a.orValue(0)}\""),
            "kinds[0].overview.sentence",
            "a variable is read by its name, as `vars.<name>`",
        ),
        (
            widget_file("").replace("kinds:", "homepage: http://example.com\nkinds:"),
            "homepage",
            "is not an https address",
        ),
        (
            widget_file("").replace("0.1.0", "one"),
            "version",
            "is not a version by semver: unexpected character 'o' while parsing major version number",
        ),
        (
            widget_file("").replace("\">=0.1\"", "\"0.1\""),
            "twigo",
            "is written as `>=` and a version, such as \">=0.1\"",
        ),
        (
            widget_file("").replace("\">=0.1\"", "\">=0.1, <2\""),
            "twigo",
            "is written as `>=` and a version, such as \">=0.1\"",
        ),
    ];
    for (yaml, at, message) in cases {
        let fault = read(&yaml).expect_err(&yaml);
        assert_eq!(
            (fault.at.as_deref(), fault.message.as_str()),
            (Some(at), message),
            "{yaml}"
        );
    }
}

/// A kind whose one action has `fields`, beside its patch where it writes nothing itself.
fn action(fields: &str) -> String {
    let writes = fields.contains("patch:") || fields.contains("create:");
    let patch = if writes { "" } else { "\n    patch: { a: 1 }" };
    let fields = fields.replace('\n', "\n    ");
    widget_file(&format!(
        "variables:\n  v: 1\nactions:\n  - name: act\n    title: Act\n    {fields}{patch}"
    ))
}

fn inputs(inputs: &str) -> String {
    action(&format!("inputs:\n{inputs}"))
}

#[test]
fn a_fault_of_an_action_says_where_it_is_and_what_is_wrong() {
    const METADATA: &str =
        "a patch holds `labels` and `annotations` of `metadata`, and nothing else";
    let cases = [
        (
            action("").replace("name: act", "name: my-act"),
            "name",
            "is not a name, which is written as a variable's",
        ),
        (
            action("").replace("title: Act", "title: \"Act on ${object.metadata.name}\""),
            "title",
            "is the same for every object, so it holds no `${…}`",
        ),
        (
            action("icon: rocket"),
            "icon",
            "\"rocket\" is not sync, restart, back, stop, pause, resume, create, edit, approve, upgrade, archive or key",
        ),
        (
            action("when: \"${user.username == 'ann'}\""),
            "when",
            "`user` is not seen here",
        ),
        (
            action("when: \"${inputs.a}\"\ninputs:\n  - { name: a, title: A, flag: true }"),
            "when",
            "`inputs` is not seen here",
        ),
        (
            action("note: \"${inputs.a}\""),
            "note",
            "there is no input `a`",
        ),
        (
            action("note: \"${inputs}\""),
            "note",
            "an input is read by its name, as `inputs.<name>`",
        ),
        (
            action("destructive: always"),
            "destructive",
            "a string is not true or false",
        ),
        (
            action("patch: { a: 1 }\ncreate: { apiVersion: v1, kind: Pod, metadata: { name: a } }"),
            "",
            "has a `patch` or a `create`, one of the two",
        ),
        (
            action("patch: { apiVersion: v2 }"),
            "patch.apiVersion",
            "says which object it is, and a patch is of the object it is on",
        ),
        (
            action("patch: { status: { a: 1 }, spec: { a: 1 } }"),
            "patch.status",
            "is a write of its own, so nothing else stands beside it",
        ),
        (
            action("patch: { metadata: { labels: {}, ownerReferences: [] } }"),
            "patch.metadata.ownerReferences",
            METADATA,
        ),
        (
            action("patch: { metadata: { finalizers: [] } }"),
            "patch.metadata.finalizers",
            METADATA,
        ),
        (
            action("patch: { metadata: null }"),
            "patch.metadata",
            METADATA,
        ),
        (
            action("patch: { a: \"${created.metadata.name}\" }"),
            "patch.a",
            "`created` is not seen here",
        ),
        (
            action("follow: { done: \"${has(created.status)}\" }"),
            "follow.done",
            "`created` is not seen here",
        ),
        (
            action("follow: { done: finished }"),
            "follow.done",
            "is written as one `${…}`",
        ),
        (
            action("create: { apiVersion: v1, kind: Secret, metadata: { name: a } }"),
            "create",
            "no extension writes a Secret",
        ),
        (
            action("create: { apiVersion: v1, kind: \"${object.kind}\", metadata: { name: a } }"),
            "create.kind",
            "is written out, so that what an extension creates is known",
        ),
        (
            action("create: { apiVersion: v1/../x, kind: Pod, metadata: { name: a } }"),
            "create.apiVersion",
            "is not a version",
        ),
        (
            action("create: { apiVersion: v1, kind: Pod, metadata: { labels: {} } }"),
            "create.metadata",
            "has a `name` or a `generateName`",
        ),
        (
            inputs("  - { name: \"\", title: A, text: a }"),
            "inputs[0].name",
            "is not a name that `inputs.<name>` can read",
        ),
        (
            inputs("  - { name: a, title: A, text: a }\n  - { name: a, title: B, text: b }"),
            "inputs[1]",
            "another input has this name",
        ),
        (
            inputs("  - { name: a, title: A }"),
            "inputs[0]",
            "has one of `text`, `flag`, `choice` and `choices`",
        ),
        (
            inputs("  - { name: a, title: A, text: a, flag: true }"),
            "inputs[0]",
            "has one of `text`, `flag`, `choice` and `choices`",
        ),
        (
            inputs("  - { name: a, title: A, flag: true, required: true }"),
            "inputs[0].required",
            "is of a `text` and of `choices`, which can be left empty",
        ),
        (
            inputs(
                "  - { name: a, title: A, text: \"${inputs.b}\" }\n  - { name: b, title: B, text: b }",
            ),
            "inputs[0].text",
            "the input `b` comes later",
        ),
        (
            inputs("  - { name: a, title: A, text: \"${inputs.a}\" }"),
            "inputs[0].text",
            "the input `a` comes later",
        ),
        (
            inputs(
                "  - { name: a, title: A, choice: { options: [{ value: one, text: One }], default: two } }",
            ),
            "inputs[0].choice.default",
            "\"two\" is none of its options",
        ),
        (
            inputs(
                "  - { name: a, title: A, choices: { options: [{ value: one, text: One }], default: [one, two] } }",
            ),
            "inputs[0].choices.default",
            "\"two\" is none of its options",
        ),
        (
            inputs("  - { name: a, title: A, choices: { options: \"${object.a}\", default: x } }"),
            "inputs[0].choices.default",
            "a string is not a list",
        ),
        (
            inputs("  - { name: a, title: A, choice: { options: [{ value: null, text: X }] } }"),
            "inputs[0].choice.options[0].value",
            "null is what a choice holds where nothing is chosen",
        ),
    ];
    for (yaml, at, message) in cases {
        faulty(&yaml, at, message);
    }
}

/// Holds the fault of the kind's one action to its place in it and its message.
fn faulty(yaml: &str, at: &str, message: &str) {
    let fault = read(yaml).expect_err(yaml);
    let place = match at {
        "" => "kinds[0].actions[0]".to_owned(),
        at => format!("kinds[0].actions[0].{at}"),
    };
    assert_eq!(
        (fault.at.as_deref(), fault.message.as_str()),
        (Some(&*place), message),
        "{yaml}"
    );
}

#[test]
fn a_title_is_a_few_words_that_all_show_and_not_the_dialogs_own() {
    let long = "a".repeat(61);
    let says = |title: &str| {
        let title = serde_json::to_string(title).unwrap();
        let act = action("").replace("title: Act", &format!("title: {title}"));
        let input = inputs(&format!("  - {{ name: a, title: {title}, flag: true }}"));
        let option = inputs(&format!(
            "  - {{ name: a, title: A, choice: {{ options: [{{ value: 1, text: {title} }}] }} }}"
        ));
        let row = widget_file(&format!(
            "actions: [{{ name: act, title: Act, patch: {{ a: 1 }} }}]\noverview: {{ sections: [{{ title: A, table: {{ columns: [B], rows: [{{ cells: [1], actions: [{{ action: act, title: {title} }}] }}] }} }}] }}"
        ));
        [
            (act, "actions[0].title"),
            (input, "actions[0].inputs[0].title"),
            (option, "actions[0].inputs[0].choice.options[0].text"),
            (row, "overview.sections[0].table.rows[0].actions[0].title"),
        ]
    };
    for (title, message) in [
        ("", "is empty"),
        (" ", "is empty"),
        (
            "Sync\u{202e}",
            "holds `\\u{202e}`, a character that does not show",
        ),
        (
            "Sy\u{200b}nc",
            "holds `\\u{200b}`, a character that does not show",
        ),
        ("Sync\nnow", "holds `\\n`, a character that does not show"),
        (&long, "is longer than 60 characters"),
        (
            "\u{2800}",
            "holds `\\u{2800}`, a character that does not show",
        ),
        ("Cancel", "is what the dialog's other button says"),
        ("Cancel…", "is what the dialog's other button says"),
        ("Cancel …", "is what the dialog's other button says"),
        ("CANCEL ", "is what the dialog's other button says"),
    ] {
        for (yaml, at) in says(title) {
            let fault = read(&yaml).expect_err(&yaml);
            assert_eq!(
                fault.to_string(),
                format!("kinds[0].{at}: {message}"),
                "{yaml}"
            );
        }
    }
    for title in ["Cancel the Rollout", "Zurücksetzen auf „main“", &long[1..]] {
        for (yaml, _) in says(title) {
            read(&yaml).unwrap_or_else(|fault| panic!("{fault}\n{yaml}"));
        }
    }
}

#[test]
fn a_follow_waits_for_nothing_that_the_plan_read_once() {
    let follow = |fields: &str| {
        action(&format!("follow: {{ {fields} }}")).replace(
            "variables:",
            "reads: { gadgets: { group: example.com, version: v1, resource: gadgets } }\n    variables:\n      far: \"${lists.gadgets.size()}\"\n      near: \"${vars.far + 1}\"",
        )
    };
    const NEVER: &str = "reads `lists.gadgets`, which stays as the plan read it";
    for (fields, at) in [
        ("done: \"${lists.gadgets.size() == 0}\"", "follow.done"),
        ("done: \"${vars.near == 1}\"", "follow.done"),
        (
            "done: \"${true}\", running: \"${vars.far} of 3\"",
            "follow.running",
        ),
        (
            "done: \"${true}\", failed: \"${lists.size() > 1 ? 'x' : ''}\"",
            "follow.failed",
        ),
    ] {
        faulty(&follow(fields), at, NEVER);
    }
    read(&follow("done: \"${vars.v == 1}\"")).unwrap();
}

#[test]
fn a_patch_that_can_change_nothing_is_a_fault() {
    for patch in [
        "{}",
        "{ metadata: {} }",
        "{ metadata: { labels: {}, annotations: {} } }",
        "{ status: {} }",
    ] {
        faulty(
            &action(&format!("patch: {patch}")),
            "patch",
            "changes nothing",
        );
    }
    for patch in [
        "{ spec: { auto: {} } }",
        "{ metadata: { labels: { a: null } } }",
        "{ metadata: \"${object.next}\" }",
    ] {
        let yaml = action(&format!("patch: {patch}"));
        read(&yaml).unwrap_or_else(|fault| panic!("{fault}\n{yaml}"));
    }
}

#[test]
fn a_key_is_written_out() {
    for (fields, at) in [
        ("patch: { \"${object.a}\": 1 }", "patch.${object.a}"),
        (
            "patch: { spec: { \"a-${object.a}\": 1 } }",
            "patch.spec.a-${object.a}",
        ),
    ] {
        faulty(&action(fields), at, "is a key, which holds no `${…}`");
    }
}

#[test]
fn a_new_object_has_a_name_and_only_the_metadata_that_is_an_authors() {
    const FIELDS: &str = "is none of `name`, `generateName`, `namespace`, `labels`, `annotations`, `finalizers` and `ownerReferences`, which a new object's `metadata` holds";
    const NAME: &str = "is no name that an object can have";
    const NAMESPACE: &str =
        "is no namespace's name, which has at most 63 letters in lower case, digits and `-`";
    let create = |metadata: &str| {
        action(&format!(
            "create: {{ apiVersion: v1, kind: Pod, metadata: {metadata} }}"
        ))
    };
    let long = format!("{{ name: a, namespace: {} }}", "n".repeat(64));
    for (metadata, at, message) in [
        ("{ name: \"\" }", "name", NAME),
        ("{ name: null, generateName: a- }", "name", NAME),
        ("{ name: a/b }", "name", NAME),
        ("{ name: 7 }", "name", NAME),
        ("{ generateName: a% }", "generateName", NAME),
        ("{ name: a, namespace: null }", "namespace", NAMESPACE),
        ("{ name: a, namespace: Shop }", "namespace", NAMESPACE),
        (&long, "namespace", NAMESPACE),
        ("{ name: a, uid: \"1\" }", "uid", FIELDS),
        ("{ name: a, managedFields: [] }", "managedFields", FIELDS),
    ] {
        faulty(&create(metadata), &format!("create.metadata.{at}"), message);
    }
    faulty(
        &create("a"),
        "create.metadata",
        "has a `name` or a `generateName`",
    );
    for metadata in [
        "\"${object.next}\"",
        "{ name: \"${object.a}\", namespace: \"${object.b}\" }",
        "{ generateName: \"system:a.\", ownerReferences: [], labels: {} }",
    ] {
        let yaml = create(metadata);
        read(&yaml).unwrap_or_else(|fault| panic!("{fault}\n{yaml}"));
    }
}

#[test]
fn two_actions_of_a_kind_have_two_names() {
    let twice = widget_file(
        "actions:\n  - { name: a, title: A, patch: { a: 1 } }\n  - { name: a, title: B, patch: { a: 1 } }",
    );
    let fault = read(&twice).unwrap_err();
    assert_eq!(
        fault.to_string(),
        "kinds[0].actions[1]: another action has this name"
    );
}

#[test]
fn a_row_is_held_to_the_action_it_names() {
    let cases = [
        (
            "{ action: stop }",
            "action",
            "the kind has no action `stop`",
        ),
        (
            "{ action: act, inputs: { b: 1 } }",
            "inputs.b",
            "`act` has no such input",
        ),
        (
            "{ action: act, inputs: { prune: sure } }",
            "inputs.prune",
            "a string is not true or false",
        ),
        (
            "{ action: act, inputs: { to: c } }",
            "inputs.to",
            "\"c\" is none of its options",
        ),
        (
            "{ action: act, title: \"${user.username}\" }",
            "title",
            "`user` is not seen here",
        ),
    ];
    for (row, at, message) in cases {
        let yaml = widget_file(&format!(
            "actions:\n  - name: act\n    title: Act\n    inputs:\n      - {{ name: prune, title: Prune, flag: false }}\n      - {{ name: to, title: To, choice: {{ options: [{{ value: a, text: A }}, {{ value: b, text: B }}] }} }}\n    patch: {{ a: 1 }}\noverview:\n  sections:\n    - title: A\n      table:\n        columns: [B]\n        rows:\n          - cells: [1]\n            actions: [{row}]"
        ));
        let fault = read(&yaml).expect_err(&yaml);
        assert_eq!(
            (fault.at.as_deref(), fault.message.as_str()),
            (
                Some(&*format!(
                    "kinds[0].overview.sections[0].table.rows[0].actions[0].{at}"
                )),
                message
            ),
            "{yaml}"
        );
    }
}

#[test]
fn what_the_reader_of_yaml_says_is_placed_by_its_line() {
    let cases = [
        (
            widget_file("surprise: true"),
            "line 10",
            "unknown field `surprise`",
        ),
        (
            widget_file("kind: Widget"),
            "line 10",
            "duplicate mapping key `kind`",
        ),
        (
            widget_file("variables:\n  a: 1\n  a: 2"),
            "line 12",
            "duplicate mapping key `a`",
        ),
        (
            widget_file("overview:\n  vitals:\n    - { label: A, value: { text: a } }"),
            "line 12",
            "this map is not a value",
        ),
        (
            widget_file(
                "overview:\n  vitals:\n    - { label: A, value: { link: { version: v1, kind: B, name: b } } }",
            ),
            "line 12",
            "unknown field `version`",
        ),
        (widget_file("health: ["), "line 10", "expected string"),
    ];
    for (yaml, at, said) in cases {
        let fault = read(&yaml).expect_err(&yaml);
        assert_eq!(fault.at.as_deref(), Some(at), "{fault}\n{yaml}");
        assert!(fault.message.contains(said), "{fault}\n{yaml}");
        assert!(!fault.message.contains('\n'), "{fault}");
    }
}

#[test]
fn a_file_for_a_newer_twigo_says_only_which_it_needs() {
    for fields in ["", "surprise: \"${\""] {
        let yaml = widget_file(fields).replace("\">=0.1\"", "\">=99.4\"");
        let fault = read(&yaml).expect_err(&yaml);
        let this = env!("CARGO_PKG_VERSION");
        assert_eq!(
            fault.to_string(),
            format!("needs Twigo 99.4 or newer; this is {this}")
        );
    }
}

#[test]
fn what_an_expression_may_name_is_read() {
    let expressions = [
        "math.abs(-1)",
        "optional.of(1).value()",
        "base64.encode(b'a')",
        "lists.range(3).size()",
        "sets.contains([1], [1])",
        "strings.quote('a')",
        "type(object) == map",
        "[1, 2].map(cells, cells + 1)",
        "[1].all(item, item > 0)",
        "{'a': 1}.all(key, value, key != string(value))",
        "has(object.status)",
        "vars.a",
        "has(lists.gadgets)",
        "lists.?gadgets.hasValue()",
        "lists['gadgets']",
        "'}' + \"}\" + r'\\' + '''}''' + {'a': {'b': 1}}.a.b",
        "1 + // }\n    1",
    ];
    for expression in expressions {
        let fields = format!(
            "reads:\n  gadgets: {{ group: example.com, version: v1, resource: gadgets }}\nvariables:\n  a: 1\noverview:\n  sentence: |-\n    ${{{expression}}}"
        );
        read(&widget_file(&fields)).unwrap_or_else(|fault| panic!("{expression}: {fault}"));
    }
}
