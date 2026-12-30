use std::collections::HashMap;

use serde_json::{Value as Json, json};
use twigo_extension::{Body, Link, Page, Reader, Row, Severity, Value};

use crate::{read, widget, widget_file};

fn page(fields: &str, object: &Json) -> Page {
    widget(fields).page(
        object,
        &HashMap::new(),
        "2026-12-26T12:00:00Z".parse().unwrap(),
        Reader::Person,
    )
}

fn sentence(expression: &str, object: &Json) -> Page {
    page(
        &format!("overview:\n  sentence: |-\n    {expression}"),
        object,
    )
}

fn places(page: &Page) -> Vec<&str> {
    page.faults
        .iter()
        .filter_map(|fault| fault.at.as_deref())
        .collect()
}

fn values(page: &Page) -> Vec<&Value> {
    page.vitals.iter().map(|vital| &vital.value).collect()
}

fn row<const N: usize>(cells: [&str; N]) -> Row {
    Row {
        cells: texts(cells),
        actions: Vec::new(),
    }
}

fn texts<const N: usize>(texts: [&str; N]) -> Vec<Value> {
    texts.map(|text| Value::Text(text.to_owned())).to_vec()
}

#[test]
fn a_whole_number_of_an_object_is_an_int() {
    let page = sentence(
        "${object.spec.replicas - 1}",
        &json!({"spec": {"replicas": 3}}),
    );
    assert_eq!((page.sentence.as_deref(), page.faults), (Some("2"), vec![]));
}

#[test]
fn what_is_computed_reads_as_text() {
    let cases = [
        ("${3.0}", "3"),
        ("${2.5}", "2.5"),
        ("${18446744073709551615u}", "18446744073709551615"),
        ("${true}", "true"),
        ("a${null}b", "ab"),
        ("${object.?missing}|", "|"),
        ("${now}", "2026-12-26T12:00:00Z"),
        ("${duration('90s')}", "90s"),
        ("${optional.of('set')}", "set"),
        ("${lists.range(3).size()}", "3"),
    ];
    for (expression, shown) in cases {
        let page = sentence(expression, &json!({}));
        assert_eq!(page.faults, vec![], "{expression}");
        assert_eq!(page.sentence.as_deref(), Some(shown), "{expression}");
    }
    for expression in ["${b'a'}", "a ${[1]}", "${object}"] {
        let page = sentence(expression, &json!({}));
        assert_eq!(page.sentence, None, "{expression}");
        assert_eq!(places(&page), ["overview.sentence"], "{expression}");
    }
}

#[test]
fn what_fails_is_left_out_and_said_where_it_is() {
    let page = page(
        "overview:\n  vitals:\n    - { label: A, value: \"${object.missing}\" }\n    - { label: B, value: 2 }\n  findings:\n    - { when: \"${object.name}\", tone: warning, title: C }\n  sections:\n    - title: D\n      summary: \"${object.missing}\"\n      fields:\n        - { label: E, value: { code: \"${object.missing}\" } }\n        - { label: F, value: 1 }\n    - { title: G, fields: [{ label: H, value: \"${object.missing}\" }] }",
        &json!({"name": "a"}),
    );
    assert_eq!(values(&page), texts(["2"]).iter().collect::<Vec<_>>());
    assert_eq!(page.findings, []);
    let [section] = &page.sections[..] else {
        panic!("a section with no field left goes: {:?}", page.sections);
    };
    assert_eq!(section.summary, None);
    assert!(matches!(&section.body, Body::Fields(fields) if fields.len() == 1));
    assert_eq!(
        places(&page),
        [
            "overview.vitals[0].value",
            "overview.findings[0].when",
            "overview.sections[0].summary",
            "overview.sections[0].fields[0].value.code",
            "overview.sections[1].fields[0].value",
        ]
    );
}

#[test]
fn a_place_that_fails_for_each_element_is_said_once() {
    let page = page(
        "overview:\n  sections:\n    - title: A\n      table:\n        columns: [Name, B]\n        rows:\n          - each: \"${object.items}\"\n            cells: [\"${item.name}\", \"${item.missing}\"]\n          - cells: [kept, 1]",
        &json!({"items": [{"name": "a"}, {"name": "b"}]}),
    );
    let Body::Table(table) = &page.sections[0].body else {
        panic!("{page:?}");
    };
    assert_eq!(table.rows, [row(["kept", "1"])]);
    assert_eq!(
        places(&page),
        ["overview.sections[0].table.rows[0].cells[1]"]
    );
}

#[test]
fn rows_may_come_from_one_expression() {
    let page = page(
        "overview:\n  sections:\n    - title: A\n      table:\n        columns: [Name, Count]\n        rows: \"${object.items}\"\n    - title: B\n      table:\n        columns: [Name]\n        rows: \"${object.missing}\"",
        &json!({"items": [["a", 1], ["short"], ["b", 2]]}),
    );
    let [section] = page.sections.as_slice() else {
        panic!("{page:?}");
    };
    let Body::Table(table) = &section.body else {
        panic!("{page:?}");
    };
    assert_eq!(table.rows, [row(["a", "1"]), row(["b", "2"])]);
    assert_eq!(
        places(&page),
        [
            "overview.sections[0].table.rows",
            "overview.sections[1].table.rows"
        ]
    );
}

#[test]
fn a_variable_that_fails_is_said_once_where_it_is_written() {
    let page = page(
        "variables:\n  unused: \"${object.other}\"\n  broken: \"${object.missing}\"\n  built: [\"${vars.broken}\"]\noverview:\n  sentence: \"${vars.built[0]}\"\n  vitals:\n    - { label: A, value: \"${vars.broken}\" }\n    - { label: B, value: 1 }",
        &json!({}),
    );
    assert_eq!(page.sentence, None);
    assert_eq!(values(&page), texts(["1"]).iter().collect::<Vec<_>>());
    assert_eq!(places(&page), ["variables.broken"]);
}

#[test]
fn a_variable_that_fails_fails_only_what_reads_it() {
    let fields = "variables:\n  phase: \"${object.status.phase}\"\noverview:\n  sentence: \"${has(object.status) ? vars.phase : 'not reported yet'}\"";
    let unread = page(fields, &json!({}));
    assert_eq!(
        (unread.sentence.as_deref(), unread.faults),
        (Some("not reported yet"), vec![])
    );
    assert_eq!(
        places(&page(fields, &json!({"status": {}}))),
        ["variables.phase"]
    );
}

#[test]
fn a_finding_stays_without_the_parts_that_fail() {
    let page = page(
        "overview:\n  vitals:\n    - { label: A, value: 1, note: \"${object.missing}\" }\n  findings:\n    - { tone: danger, title: The node is lost, message: \"${object.missing}\", explains: [Ready, \"${object.missing}\"] }",
        &json!({}),
    );
    let [finding] = page.findings.as_slice() else {
        panic!("{page:?}");
    };
    assert_eq!(finding.title, "The node is lost");
    assert_eq!(finding.message, None);
    assert_eq!(finding.explains, ["Ready"]);
    assert_eq!(page.vitals.len(), 1);
    assert_eq!(
        places(&page),
        [
            "overview.vitals[0].note",
            "overview.findings[0].message",
            "overview.findings[0].explains[1]"
        ]
    );
}

#[test]
fn a_time_is_said_as_rfc_3339_however_it_was_written() {
    for written in [
        "2026-12-26T12:00:00Z",
        "2026-12-26T14:00:00+02",
        "20261226T120000Z",
    ] {
        let page = page(
            "overview:\n  vitals:\n    - { label: A, value: { time: \"${object.at}\" } }",
            &json!({"at": written}),
        );
        let time = "2026-12-26T12:00:00Z".to_owned();
        assert_eq!(values(&page), [&Value::Time { time }], "{written}");
    }
}

#[test]
fn a_faults_message_is_one_short_line() {
    let page = sentence("${object + 1}", &json!({"text": "a line\n".repeat(1000)}));
    let message = &page.faults[0].message;
    assert!(
        message.starts_with("Unsupported binary operator"),
        "{message}"
    );
    assert!(message.chars().count() <= 301 && !message.contains('\n'));
}

#[test]
fn a_variable_nested_too_deep_is_a_fault() {
    let nested = |inner: &str| format!("\"${{{}{inner}{}}}\"", "[".repeat(90), "]".repeat(90));
    let chain: String = (1..28)
        .map(|n| format!("\n  v{n}: {}", nested(&format!("vars.v{}", n - 1))))
        .collect();
    let page = page(
        &format!(
            "variables:\n  v0: {}{chain}\noverview:\n  sentence: \"${{vars.v27.size()}}\"",
            nested("1")
        ),
        &json!({}),
    );
    assert_eq!(places(&page), ["variables.v2"]);
}

#[test]
fn variables_use_each_other_in_any_order() {
    let page = page(
        "variables:\n  c: \"${vars.b + vars.a}\"\n  b: \"${vars.a * 10}\"\n  a: \"${object.n}\"\n  d: { sum: \"${vars.c}\", list: [{ each: \"${[1, 2, 3]}\", when: \"${item != 2}\", n: \"${item}\" }] }\noverview:\n  sentence: \"${vars.d.sum} ${vars.d.list.map(e, e.n)[1]}\"",
        &json!({"n": 2}),
    );
    assert_eq!(
        (page.sentence.as_deref(), page.faults),
        (Some("22 3"), vec![])
    );
}

#[test]
fn a_chain_of_variables_needs_no_stack_of_its_length() {
    let chain: String = (1..500)
        .map(|n| format!("\n  v{n}: \"${{vars.v{}}}\"", n - 1))
        .collect();
    let kind = widget(&format!(
        "variables:\n  v0: \"${{1}}\"{chain}\noverview:\n  sentence: \"${{vars.v499}}\""
    ));
    let page = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn_scoped(scope, || {
                let now = "2026-12-26T12:00:00Z".parse().unwrap();
                kind.page(&json!({}), &HashMap::new(), now, Reader::Person)
            })
            .unwrap()
            .join()
            .unwrap()
    });
    assert_eq!((page.sentence.as_deref(), page.faults), (Some("1"), vec![]));
}

#[test]
fn a_comprehension_may_bind_the_name_an_each_gives() {
    let page = page(
        "overview:\n  vitals:\n    - { each: \"${[1]}\", label: A, value: \"${[5].map(item, item)[0] + item}\" }",
        &json!({}),
    );
    assert_eq!(values(&page), texts(["6"]).iter().collect::<Vec<_>>());
}

#[test]
fn a_link_takes_the_objects_namespace_and_reads_as_the_name() {
    let fields = "overview:\n  vitals:\n    - { label: A, value: { link: { kind: ConfigMap, name: \"${object.spec.map}\" } } }\n    - { label: B, value: { link: { group: example.com, kind: Gadget, namespace: other, name: g }, text: the gadget } }\n    - { label: C, value: \"${{'link': {'kind': 'Pod', 'name': 'p', 'namespace': ''}}}\" }";
    let page = page(
        fields,
        &json!({"metadata": {"namespace": "demo"}, "spec": {"map": "settings"}}),
    );
    let link = |group: &str, kind: &str, namespace: &str, name: &str, text: &str| Value::Link {
        link: Link {
            group: group.to_owned(),
            kind: kind.to_owned(),
            namespace: Some(namespace.to_owned()),
            name: name.to_owned(),
        },
        text: text.to_owned(),
    };
    assert_eq!(
        values(&page),
        [
            &link("", "ConfigMap", "demo", "settings", "settings"),
            &link("example.com", "Gadget", "other", "g", "the gadget"),
            &link("", "Pod", "demo", "p", "p"),
        ]
    );
}

#[test]
fn a_map_that_is_no_value_is_a_fault() {
    let cases = [
        "{'text': 'a'}",
        "{'time': 'now'}",
        "{'link': {'kind': 'Pod'}}",
        "{'link': {'kind': 'Pod', 'name': 'p', 'version': 'v1'}}",
        "{'code': 'a', 'tone': 'danger'}",
        "[1]",
    ];
    for map in cases {
        let page = page(
            &format!("overview:\n  vitals:\n    - label: A\n      value: |-\n        ${{{map}}}"),
            &json!({}),
        );
        assert_eq!(page.vitals, [], "{map}");
        assert_eq!(places(&page), ["overview.vitals[0].value"], "{map}");
    }
}

#[test]
fn a_tone_may_be_nothing_on_a_section() {
    let fields = "overview:\n  sections:\n    - { title: A, tone: \"${object.n > 1 ? 'danger' : ''}\", fields: [{ label: B, value: 1 }] }";
    for (n, tone) in [(1, None), (2, Some(Severity::Danger))] {
        let page = page(fields, &json!({"n": n}));
        assert_eq!((page.sections[0].tone, page.faults), (tone, vec![]));
    }
}

#[test]
fn a_page_out_of_time_stops_and_says_so_once() {
    let page = page(
        "overview:\n  sentence: \"${lists.range(99999).all(i, !object.blob.contains('b'))}\"\n  vitals:\n    - { label: A, value: \"${object.missing}\" }\n    - { label: B, value: 1 }",
        &json!({"blob": "a".repeat(1 << 20)}),
    );
    assert_eq!(places(&page), ["overview.sentence"]);
    assert_eq!(
        page.faults[0].message,
        "stopped: the 100 ms for this ran out"
    );
    assert_eq!(values(&page), texts(["1"]).iter().collect::<Vec<_>>());
}

#[test]
fn a_call_that_took_the_time_is_out_of_it() {
    let page = sentence("${lists.range(20000).distinct().size()}", &json!({}));
    assert_eq!(page.sentence, None);
    assert_eq!(
        page.faults[0].message,
        "stopped: the 100 ms for this ran out"
    );
}

#[test]
fn an_each_ends_with_the_time() {
    let page = page(
        "overview:\n  vitals:\n    - { each: \"${lists.range(1000000)}\", when: \"${item < 0}\", label: A, value: 1 }",
        &json!({}),
    );
    assert_eq!(places(&page).len(), 1);
}

#[test]
fn what_reads_the_time_is_computed_again() {
    let timed = widget("variables:\n  age: \"${now}\"\noverview:\n  sentence: \"${vars.age}\"");
    let still = widget("overview:\n  sentence: \"${object.metadata.name}\"");
    assert!(timed.page_needs.now);
    assert!(!still.page_needs.now);
}

#[test]
fn a_list_that_was_not_read_is_empty() {
    let kind = widget(
        "reads:\n  gadgets: { group: example.com, version: v1, resource: gadgets }\noverview:\n  sentence: \"${lists.gadgets.size()}\"",
    );
    let now = "2026-12-26T12:00:00Z".parse().unwrap();
    let gadgets = [json!({}), json!({})];
    let mut lists = HashMap::new();
    assert_eq!(
        kind.page(&json!({}), &lists, now, Reader::Person)
            .sentence
            .as_deref(),
        Some("0")
    );
    lists.insert("gadgets", gadgets.as_slice());
    assert_eq!(
        kind.page(&json!({}), &lists, now, Reader::Person)
            .sentence
            .as_deref(),
        Some("2")
    );
}

#[test]
fn an_expression_nested_deep_fits_a_threads_stack() {
    let nested = format!("${{{}object.n{}}}", "(".repeat(60), ")".repeat(60));
    let page = sentence(&nested, &json!({"n": 7}));
    assert_eq!((page.sentence.as_deref(), page.faults), (Some("7"), vec![]));
}

#[test]
fn an_expression_may_be_a_block_that_ends_with_a_line_break() {
    let page = page(
        "overview:\n  vitals:\n    - when: >\n        ${object.n == 2}\n      each: |\n        ${[object.n]}\n      label: A\n      value: \"${item}\"\n  sections:\n    - title: B\n      table:\n        columns: [C]\n        rows: >\n          ${[[object.n]]}",
        &json!({"n": 2}),
    );
    assert_eq!(page.faults, vec![]);
    assert_eq!(values(&page), [&Value::Text("2".to_owned())]);
    assert_eq!(page.sections.len(), 1);
}

#[test]
fn a_kind_may_be_written_with_a_hyphen() {
    read(&widget_file("").replace("kind: Widget", "kind: My-Widget")).unwrap();
}
