use schemars::{JsonSchema, schema_for};
use twigo_ipc::mcp::{
    AccessArgs, AccessResult, CHECKS, ContextsArgs, ContextsResult, DEPTH, DescribeArgs,
    DescribeResult, EventsArgs, EventsResult, FIELD, FIELDS, FILTER, GetArgs, GetResult, ListArgs,
    ListResult, LogsArgs, LogsResult, NAMESPACES, OpenArgs, OpenResult, REQUIREMENTS, SELECTOR,
    SchemaArgs, SchemaResult,
};

fn root<T: JsonSchema>() -> (String, serde_json::Value) {
    let schema = serde_json::to_value(schema_for!(T)).unwrap();
    (std::any::type_name::<T>().to_owned(), schema)
}

#[test]
fn each_tool_s_arguments_and_result_are_an_object_at_the_root() {
    let roots = [
        root::<ContextsArgs>(),
        root::<ContextsResult>(),
        root::<ListArgs>(),
        root::<ListResult>(),
        root::<GetArgs>(),
        root::<GetResult>(),
        root::<DescribeArgs>(),
        root::<DescribeResult>(),
        root::<EventsArgs>(),
        root::<EventsResult>(),
        root::<LogsArgs>(),
        root::<LogsResult>(),
        root::<SchemaArgs>(),
        root::<SchemaResult>(),
        root::<AccessArgs>(),
        root::<AccessResult>(),
        root::<OpenArgs>(),
        root::<OpenResult>(),
    ];
    for (name, schema) in roots {
        assert_eq!(schema["type"], "object", "{name}");
        for combined in ["anyOf", "oneOf", "allOf"] {
            assert!(
                schema.get(combined).is_none(),
                "{name} has {combined} at its root"
            );
        }
    }
}

#[test]
fn a_list_names_and_an_access_asks_a_bounded_number() {
    let list = serde_json::to_value(schema_for!(ListArgs)).unwrap();
    let access = serde_json::to_value(schema_for!(AccessArgs)).unwrap();
    assert_eq!(
        (
            &list["properties"]["namespaces"]["maxItems"],
            &access["properties"]["checks"]["maxItems"]
        ),
        (&NAMESPACES.into(), &CHECKS.into())
    );
}

#[test]
fn what_twigo_parses_of_an_agent_s_text_is_bounded_in_the_schema() {
    let get = serde_json::to_value(schema_for!(GetArgs)).unwrap();
    let logs = serde_json::to_value(schema_for!(LogsArgs)).unwrap();
    let open = serde_json::to_value(schema_for!(OpenArgs)).unwrap();
    let fields = &get["properties"]["fields"];
    assert_eq!(
        (
            &fields["maxItems"],
            &fields["items"]["maxLength"],
            &logs["properties"]["filter"]["maxLength"],
            &open["properties"]["text"]["maxLength"],
            &open["properties"]["namespaces"]["maxItems"],
            &open["properties"]["labelSelector"]["maxLength"],
        ),
        (
            &FIELDS.into(),
            &FIELD.into(),
            &FILTER.into(),
            &FILTER.into(),
            &NAMESPACES.into(),
            &SELECTOR.into(),
        )
    );
    let text = open["properties"]["text"]["description"]
        .as_str()
        .unwrap()
        .replace('\n', " ");
    assert!(text.contains("never a regex"), "{text}");
    let selector = open["properties"]["labelSelector"]["description"]
        .as_str()
        .unwrap()
        .replace('\n', " ");
    assert!(
        selector.contains(&format!("at most {REQUIREMENTS} requirements")),
        "{selector}"
    );
    let said = fields["description"].as_str().unwrap().replace('\n', " ");
    for bound in [
        "at most one of them holds a filter or a `..`, one of each",
        "never `@` alone",
        "no comma",
        &format!("at most {DEPTH} deep"),
    ] {
        assert!(said.contains(bound), "{bound}: {said}");
    }
}

#[test]
fn a_read_of_logs_keeps_1_to_1000_entries() {
    let schema = serde_json::to_value(schema_for!(LogsArgs)).unwrap();
    let limit = &schema["properties"]["limit"];
    assert_eq!(
        (&limit["minimum"], &limit["maximum"]),
        (&1.into(), &1000.into()),
        "{limit}"
    );
}
