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
