use schemars::{JsonSchema, schema_for};
use serde_json::json;
use twigo_ipc::DraftId;
use twigo_ipc::mcp::{
    AccessArgs, AccessResult, CHECKS, ContextsArgs, ContextsResult, DEPTH, DescribeArgs,
    DescribeResult, DiffArgs, DiffResult, EventsArgs, EventsResult, FIELD, FIELDS, FILTER, GetArgs,
    GetResult, ListArgs, ListResult, LogsArgs, LogsResult, NAME, NAMESPACE, NAMESPACES, OPERATIONS,
    OpenArgs, OpenResult, PatchOperation, REQUIREMENTS, SELECTOR, SchemaArgs, SchemaResult, TIME,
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
        root::<DiffArgs>(),
        root::<DiffResult>(),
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
fn every_kind_namespace_and_name_a_call_names_is_bounded_in_the_schema() {
    let mut bounds = Vec::new();
    for (tool, schema) in [
        root::<ListArgs>(),
        root::<GetArgs>(),
        root::<DescribeArgs>(),
        root::<EventsArgs>(),
        root::<LogsArgs>(),
        root::<SchemaArgs>(),
        root::<AccessArgs>(),
        root::<OpenArgs>(),
        root::<DiffArgs>(),
    ] {
        let defined = schema["$defs"]
            .as_object()
            .into_iter()
            .flat_map(|defs| defs.values());
        for object in std::iter::once(&schema).chain(defined) {
            for (field, property) in object["properties"].as_object().into_iter().flatten() {
                let (bound, most) = match field.as_str() {
                    "kind" | "name" => (&property["maxLength"], NAME),
                    "namespace" => (&property["maxLength"], NAMESPACE),
                    "namespaces" => (&property["items"]["maxLength"], NAMESPACE),
                    _ => continue,
                };
                bounds.push((format!("{tool} {field}"), bound.clone(), json!(most)));
            }
        }
    }
    assert_eq!(bounds.len(), 25);
    for (field, bound, most) in bounds {
        assert_eq!(bound, most, "{field}");
    }
}

#[test]
fn what_twigo_parses_of_an_agent_s_text_is_bounded_in_the_schema() {
    let get = serde_json::to_value(schema_for!(GetArgs)).unwrap();
    let logs = serde_json::to_value(schema_for!(LogsArgs)).unwrap();
    let schema = serde_json::to_value(schema_for!(SchemaArgs)).unwrap();
    let open = serde_json::to_value(schema_for!(OpenArgs)).unwrap();
    let diff = serde_json::to_value(schema_for!(DiffArgs)).unwrap();
    let operation = &diff["$defs"]["PatchOperation"]["properties"];
    assert_eq!(
        (
            &diff["properties"]["patch"]["maxItems"],
            &operation["path"]["maxLength"],
            &operation["from"]["maxLength"],
        ),
        (&OPERATIONS.into(), &FIELD.into(), &FIELD.into())
    );
    let fields = &get["properties"]["fields"];
    assert_eq!(
        (
            &fields["maxItems"],
            &fields["items"]["maxLength"],
            &logs["properties"]["filter"]["maxLength"],
            &logs["properties"]["sinceTime"]["maxLength"],
            &schema["properties"]["path"]["maxLength"],
            &open["properties"]["text"]["maxLength"],
            &open["properties"]["namespaces"]["maxItems"],
            &open["properties"]["labelSelector"]["maxLength"],
        ),
        (
            &FIELDS.into(),
            &FIELD.into(),
            &FILTER.into(),
            &TIME.into(),
            &FIELD.into(),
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

#[test]
fn an_operation_tells_a_value_of_null_from_none() {
    let read = |operation| serde_json::from_value::<PatchOperation>(operation).unwrap();
    let null = read(json!({"op": "add", "path": "/a", "value": null}));
    let none = read(json!({"op": "remove", "path": "/a"}));
    assert_eq!((null.value, none.value), (Some(json!(null)), None));
}

#[test]
fn a_draft_s_id_is_32_lowercase_hexadecimal_digits() {
    let id: DraftId = "0123456789abcdef0123456789abcdef".parse().unwrap();
    assert_eq!(
        serde_json::to_value(id).unwrap(),
        json!("0123456789abcdef0123456789abcdef")
    );
    for wrong in [
        "0123456789ABCDEF0123456789ABCDEF",
        "0123456789abcdef0123456789abcde",
        "0123456789abcdef0123456789abcdefa",
        "0123456789abcdef0123456789abcdeg",
    ] {
        assert!(wrong.parse::<DraftId>().is_err(), "{wrong}");
        assert!(
            serde_json::from_value::<DraftId>(json!(wrong)).is_err(),
            "{wrong}"
        );
    }
}
