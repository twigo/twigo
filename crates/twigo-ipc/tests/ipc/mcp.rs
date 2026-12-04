use schemars::{JsonSchema, schema_for};
use twigo_ipc::mcp::{
    AccessArgs, AccessResult, ContextsArgs, ContextsResult, DescribeArgs, DescribeResult,
    EventsArgs, EventsResult, GetArgs, GetResult, ListArgs, ListResult, SchemaArgs, SchemaResult,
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
        root::<SchemaArgs>(),
        root::<SchemaResult>(),
        root::<AccessArgs>(),
        root::<AccessResult>(),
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
