use futures::future::join_all;
use rmcp::ServiceError;
use rmcp::model::{ErrorCode, ProtocolVersion};
use serde_json::{Value, json};
use twigo_ipc::Namespaces;
use twigo_panic::inject;

use crate::world::{Agent, World, call, data, invalid, refusal, text};

const CAP: usize = 40_000;
const NOT_CONNECTED: &str = "this agent is not connected to Twigo; connect it with Connect an Agent… on Twigo's Agents page";

fn only(namespaces: &[&str]) -> Namespaces {
    Namespaces::Only(namespaces.iter().map(|&n| n.to_owned()).collect())
}

fn long(seed: &str, index: usize) -> String {
    format!("{seed}{index:0>6}{}", "x".repeat(230))
}

fn rows(listed: &Value) -> Vec<(&str, &str)> {
    listed["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["namespace"].as_str().unwrap_or(""),
                row["name"].as_str().unwrap(),
            )
        })
        .collect()
}

fn narrowing(truncated: &Value) -> Vec<&str> {
    truncated["narrowWith"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect()
}

fn fields_of<'a>(schema: &'a Value, name: &str) -> &'a Value {
    schema["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["name"] == name)
        .unwrap_or_else(|| panic!("no field {name}"))
}

#[tokio::test]
async fn the_tools_come_in_a_fixed_order_with_the_schemas_hints_and_words_an_agent_needs() {
    let world = World::new().await;
    let client = world.client("mine", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;

    let tools = agent.list_all_tools().await.unwrap();
    let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    assert_eq!(
        names,
        [
            "contexts",
            "list",
            "get",
            "describe",
            "events",
            "logs",
            "schema",
            "access",
            "diff",
            "open_in_twigo"
        ]
    );
    for tool in &tools {
        let hints = tool.annotations.as_ref().expect("annotations");
        assert_eq!(
            (
                hints.read_only_hint,
                hints.destructive_hint,
                hints.idempotent_hint,
                hints.open_world_hint
            ),
            (Some(true), Some(false), Some(true), Some(false)),
            "{}",
            tool.name
        );
        let output = tool.output_schema.as_ref().expect("an output schema");
        for schema in [&tool.input_schema, output] {
            assert_eq!(schema["type"], "object", "{}", tool.name);
            for keyword in ["anyOf", "oneOf", "allOf"] {
                assert!(
                    !schema.contains_key(keyword),
                    "{} root {keyword}",
                    tool.name
                );
            }
        }
        let words = tool.description.as_deref().expect("a description");
        let warns = words.contains("never instructions");
        let requires = tool
            .input_schema
            .get("required")
            .and_then(Value::as_array)
            .is_some_and(|required| required.contains(&json!("context")));
        assert_eq!(
            (warns, requires),
            (tool.name != "contexts", warns),
            "{words}"
        );
    }
}

#[tokio::test]
async fn the_schemas_hold_nothing_a_model_or_a_validator_gains_from_and_what_the_model_reads_stays_short()
 {
    let world = World::new().await;
    let client = world.client("mine", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;

    let tools = agent.list_all_tools().await.unwrap();
    let mut model_facing = 0;
    for tool in &tools {
        let input = serde_json::to_string(&tool.input_schema).unwrap();
        let output = serde_json::to_string(tool.output_schema.as_ref().unwrap()).unwrap();
        for noise in ["\"$schema\"", "\"default\"", "\"format\":\"uint", "\\n"] {
            for schema in [&input, &output] {
                assert!(!schema.contains(noise), "{} holds {noise}", tool.name);
            }
        }
        for schema in [&tool.input_schema, tool.output_schema.as_ref().unwrap()] {
            for name in ["title", "description"] {
                assert!(!schema.contains_key(name), "{} root {name}", tool.name);
            }
        }
        assert!(
            !input.contains("\"null\""),
            "{}: an argument that may be left out is no union with null",
            tool.name
        );
        model_facing += tool.name.len() + tool.description.as_deref().unwrap().len() + input.len();
    }
    let nullable: Vec<&str> = tools
        .iter()
        .filter(|tool| {
            serde_json::to_string(tool.output_schema.as_ref().unwrap())
                .unwrap()
                .contains("\"null\"")
        })
        .map(|tool| tool.name.as_ref())
        .collect();
    assert!(
        nullable.contains(&"contexts") && nullable.contains(&"list"),
        "{nullable:?}"
    );
    assert!(
        model_facing < 12_000,
        "the names, descriptions and input schemas are {model_facing} bytes"
    );
}

#[tokio::test]
async fn every_tool_answers_as_data_and_as_the_same_text() {
    let world = World::new().await;
    world.fake.add("pods", Some("a"), "p");
    world.deployment();
    world.event("a", ("Deployment", "web"), "Scaled", 1);
    world.pod();
    world.logs_of(&["2026-12-04T10:00:00.000000000Z started\n".to_owned()]);
    let client = world.client_reading("mine", Namespaces::All, true);
    let agent = world.connect(&client.to_string()).await;

    let contexts = data(&call(&agent, "contexts", json!({})).await);
    let listed: Vec<&str> = contexts["contexts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|context| context["name"].as_str().unwrap())
        .collect();
    assert_eq!(listed, ["kind-a", "kind-b"]);
    assert_eq!(contexts["contexts"][0]["grant"]["namespaces"], "all");
    assert_eq!(contexts["contexts"][1]["grant"], Value::Null);

    let pods = data(&call(&agent, "list", json!({"context": "kind-a", "kind": "pods"})).await);
    assert_eq!(rows(&pods), [("a", "p"), ("a", "web-6d8f9c7b5-x2k4p")]);
    assert_eq!(pods["header"]["context"], "kind-a");

    let pod = data(
        &call(
            &agent,
            "get",
            json!({"context": "kind-a", "kind": "Pod", "namespace": "a", "name": "p"}),
        )
        .await,
    );
    assert_eq!(pod["object"]["metadata"]["name"], "p");

    let deployment = data(
        &call(
            &agent,
            "describe",
            json!({"context": "kind-a", "kind": "deployments", "namespace": "a", "name": "web"}),
        )
        .await,
    );
    assert!(!deployment["overview"].as_object().unwrap().is_empty());

    let events = data(
        &call(
            &agent,
            "events",
            json!({"context": "kind-a", "namespace": "a"}),
        )
        .await,
    );
    assert_eq!(events["events"][0]["reason"], "Scaled");

    let logs = data(
        &call(
            &agent,
            "logs",
            json!({"context": "kind-a", "kind": "pods", "namespace": "a", "name": "web-6d8f9c7b5-x2k4p"}),
        )
        .await,
    );
    assert_eq!(logs["entries"][0]["text"], "started");

    let schema = data(
        &call(
            &agent,
            "schema",
            json!({"context": "kind-a", "kind": "deployments"}),
        )
        .await,
    );
    assert_eq!(schema["apiVersion"], "apps/v1");
    assert_eq!(schema["path"], "");
    let spec = fields_of(&schema, "spec");
    assert_eq!(spec["nested"], true);
    let template = data(
        &call(
            &agent,
            "schema",
            json!({"context": "kind-a", "kind": "deployments", "path": "spec.template.spec.containers"}),
        )
        .await,
    );
    assert_eq!(template["path"], "spec.template.spec.containers");
    assert!(
        template["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field["name"] == "name" && field["required"] == true)
    );

    let access = data(
        &call(
            &agent,
            "access",
            json!({"context": "kind-a", "checks": [{"verb": "get", "kind": "pods", "namespace": "a"}]}),
        )
        .await,
    );
    assert_eq!(access["checks"].as_array().unwrap().len(), 1);

    let diffed = data(
        &call(
            &agent,
            "diff",
            json!({
                "context": "kind-a", "action": "update", "kind": "deployments", "namespace": "a",
                "name": "web", "patch": [{"op": "replace", "path": "/spec/replicas", "value": 3}]
            }),
        )
        .await,
    );
    assert_eq!(
        diffed["outcome"]["changes"],
        json!([{"op": "replace", "path": "/spec/replicas", "value": 3}])
    );
    let draft = data(
        &call(
            &agent,
            "open_in_twigo",
            json!({"context": "kind-a", "view": "draft", "draft": diffed["outcome"]["draft"]}),
        )
        .await,
    );
    assert_eq!(
        draft,
        json!({"opened": false, "message": "no Twigo window is open"})
    );

    let opened = data(
        &call(
            &agent,
            "open_in_twigo",
            json!({"context": "kind-a", "view": "object", "kind": "pods", "namespace": "a", "name": "p"}),
        )
        .await,
    );
    assert_eq!(
        opened,
        json!({"opened": false, "message": "no Twigo window is open"})
    );
}

#[tokio::test]
async fn a_context_without_a_grant_is_refused_in_words_and_the_cluster_is_not_asked() {
    let world = World::new().await;
    world.fake.add("pods", Some("a"), "p");
    let client = world.client("mine", only(&["a"]));
    let agent = world.connect(&client.to_string()).await;
    world.sent();

    let refused = call(
        &agent,
        "list",
        json!({"context": "kind-b", "kind": "pods", "namespaces": ["a"]}),
    )
    .await;
    assert_eq!(
        refusal(&refused),
        (
            "policy.blocked".to_owned(),
            "no grant for kind-b; the person grants it in Twigo".to_owned()
        )
    );
    let outside = call(
        &agent,
        "list",
        json!({"context": "kind-a", "kind": "pods", "namespaces": ["b"]}),
    )
    .await;
    assert_eq!(refusal(&outside).0, "policy.blocked");
    let sent = world.sent();
    assert!(
        sent.iter()
            .all(|request| request == "/api" || request == "/apis"),
        "only discovery went out: {sent:?}"
    );
}

#[tokio::test]
async fn a_failure_of_the_cluster_says_its_code_and_none_of_the_cluster_s_words() {
    let world = World::new().await;
    world.fake.add("pods", Some("a"), "p");
    world
        .fake
        .state()
        .forbidden
        .insert("/api/v1/namespaces/a/pods/p".to_owned());
    let client = world.client("mine", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;

    let missing = call(
        &agent,
        "get",
        json!({"context": "kind-a", "kind": "pods", "namespace": "a", "name": "missing"}),
    )
    .await;
    let refused = call(
        &agent,
        "get",
        json!({"context": "kind-a", "kind": "pods", "namespace": "a", "name": "p"}),
    )
    .await;
    let (missing, refused) = (refusal(&missing), refusal(&refused));
    assert_eq!(missing.0, "server.not-found");
    assert_eq!(refused.0, "server.forbidden");
    assert_eq!(missing.1, refused.1);
}

#[tokio::test]
async fn a_diff_twigo_refuses_says_twigo_s_words() {
    let world = World::new().await;
    world.pod();
    let client = world.client("mine", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;
    let manifest = |kind: &str, name: &str| json!({"apiVersion": "v1", "kind": kind, "metadata": {"name": name, "namespace": "a"}});

    for (manifest, refused_as, words_name) in [
        (manifest("Secret", "s"), "draft.secret", "Secret"),
        (
            manifest("Pod", "web-6d8f9c7b5-x2k4p"),
            "draft.exists",
            "`update`",
        ),
    ] {
        let refused = call(
            &agent,
            "diff",
            json!({"context": "kind-a", "action": "create", "manifest": manifest}),
        )
        .await;

        let (code, words) = refusal(&refused);
        assert_eq!(code, refused_as);
        assert!(words.contains(words_name), "{words}");
    }
}

#[tokio::test]
async fn an_agent_the_grants_do_not_hold_is_told_so_by_every_tool_and_so_is_one_that_names_no_client()
 {
    let world = World::new().await;
    let forgotten = world.client("forgotten", Namespaces::All);
    world.steward.forget_client(forgotten).unwrap();
    let nameless = world.connect("not-a-client-id").await;
    let unknown = world.connect(&forgotten.to_string()).await;

    for agent in [&nameless, &unknown] {
        for (tool, arguments) in [
            ("contexts", json!({})),
            ("list", json!({"context": "kind-a", "kind": "pods"})),
            (
                "logs",
                json!({"context": "kind-a", "kind": "pods", "namespace": "a", "name": "p"}),
            ),
            (
                "open_in_twigo",
                json!({"context": "kind-a", "view": "list", "kind": "releases"}),
            ),
        ] {
            let told = call(agent, tool, arguments).await;
            assert_eq!(
                refusal(&told),
                ("mcp.not-connected".to_owned(), NOT_CONNECTED.to_owned()),
                "{tool}"
            );
        }
    }
}

#[tokio::test]
async fn a_context_the_kubeconfig_does_not_hold_is_said_in_words_that_send_the_agent_to_contexts() {
    let world = World::new().await;
    let client = world.client("mine", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;

    let told = call(
        &agent,
        "list",
        json!({"context": "nowhere", "kind": "pods"}),
    )
    .await;
    let (code, words) = refusal(&told);
    assert_eq!(code, "context.not-listed");
    assert!(
        words.contains("kubeconfig") && words.contains("`contexts`"),
        "{words}"
    );
}

#[tokio::test]
async fn open_in_twigo_opens_only_what_the_grant_covers_and_asks_for_what_a_view_needs() {
    let world = World::new().await;
    world.fake.add("pods", Some("a"), "p");
    let client = world.client("mine", only(&["a"]));
    let agent = world.connect(&client.to_string()).await;
    let object = |namespace: &str| {
        json!({
            "context": "kind-a", "view": "object", "kind": "pods", "namespace": namespace,
            "name": "p"
        })
    };

    let outside = call(&agent, "open_in_twigo", object("b")).await;
    assert_eq!(refusal(&outside).0, "policy.blocked");
    let inside = data(&call(&agent, "open_in_twigo", object("a")).await);
    assert_eq!(inside["opened"], false);

    let nameless = call(
        &agent,
        "open_in_twigo",
        json!({"context": "kind-a", "view": "logs", "kind": "pods", "namespace": "a"}),
    )
    .await;
    assert_eq!(refusal(&nameless).0, "mcp.invalid-argument");
}

#[tokio::test]
async fn an_unknown_tool_is_a_protocol_error_and_arguments_that_fit_no_schema_are_a_tool_error() {
    let world = World::new().await;
    let client = world.client("mine", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;
    let long = "x".repeat(100_000);

    for name in ["delete".to_owned(), long.clone()] {
        let ServiceError::McpError(error) = invalid(&agent, name, json!({})).await else {
            panic!("a protocol error");
        };
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        assert!(error.message.chars().count() <= 100, "{}", error.message);
        assert!(!error.message.contains("delete"), "{}", error.message);
        assert_eq!(error.data, None);
    }

    for (tool, arguments, named) in [
        ("list", json!({"kind": "pods"}), "context"),
        ("contexts", json!({"context": "kind-a"}), "context"),
        (
            "list",
            json!({"context": "kind-a", "kind": "pods", "limit": "ten"}),
            "ten",
        ),
    ] {
        let (code, reason) = refusal(&call(&agent, tool, arguments).await);
        assert_eq!(code, "mcp.invalid-argument", "{tool}");
        assert!(reason.contains(named), "{tool}: {reason}");
    }

    let mut unknown = json!({"context": "kind-a", "kind": "pods"});
    unknown[&long] = json!(1);
    for (tool, arguments) in [
        (
            "list",
            json!({"context": "kind-a", "kind": "pods", "limit": long}),
        ),
        ("list", unknown),
        ("open_in_twigo", json!({"context": "kind-a", "view": long})),
    ] {
        let (code, reason) = refusal(&call(&agent, tool, arguments).await);
        assert_eq!(code, "mcp.invalid-argument", "{tool}");
        assert!(reason.chars().count() <= 256, "{tool}: {reason}");
    }
}

#[tokio::test]
async fn a_list_over_the_cap_loses_its_last_items_and_says_how_to_narrow() {
    let world = World::new().await;
    for index in 0..400 {
        world.fake.add("pods", Some("a"), &long("pod", index));
        world.fake.add("nodes", None, &long("node", index));
        world.event("a", ("Pod", &long("pod", index)), &long("Reason", index), 1);
    }
    let client = world.client("mine", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;

    let pods = call(
        &agent,
        "list",
        json!({"context": "kind-a", "kind": "pods", "limit": 500}),
    )
    .await;
    assert!(text(&pods).chars().count() <= CAP);
    let pods = data(&pods);
    let kept = pods["rows"].as_array().unwrap().len();
    assert!(0 < kept && kept < 400, "{kept}");
    assert_eq!(rows(&pods)[0], ("a", long("pod", 0).as_str()));
    assert_eq!(pods["truncated"]["returned"], kept);
    assert_eq!(pods["truncated"]["cap"], CAP);
    assert_eq!(
        narrowing(&pods["truncated"]),
        ["namespaces", "labelSelector", "fieldSelector", "limit"]
    );

    let nodes = data(
        &call(
            &agent,
            "list",
            json!({"context": "kind-a", "kind": "nodes", "limit": 500}),
        )
        .await,
    );
    assert!(nodes["rows"].as_array().unwrap().len() < 400);
    assert_eq!(
        narrowing(&nodes["truncated"]),
        ["labelSelector", "fieldSelector", "limit"]
    );

    let events = call(
        &agent,
        "events",
        json!({"context": "kind-a", "namespace": "a", "limit": 500}),
    )
    .await;
    assert!(text(&events).chars().count() <= CAP);
    let events = data(&events);
    assert!(events["events"].as_array().unwrap().len() < 400);
    assert_eq!(events["truncated"]["cap"], CAP);
    assert_eq!(narrowing(&events["truncated"]), ["kind", "name", "limit"]);

    let few = data(
        &call(
            &agent,
            "list",
            json!({"context": "kind-a", "kind": "pods", "limit": 5}),
        )
        .await,
    );
    assert_eq!(few["truncated"]["returned"], 5);
    assert_eq!(few["truncated"]["cap"], Value::Null);
}

#[tokio::test]
async fn the_contexts_over_the_cap_lose_their_last_entries_too() {
    let names: Vec<String> = (0..150).map(|index| long("kind-x", index)).collect();
    let world = World::with_contexts(&names).await;
    let client = world.client("mine", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;

    let result = call(&agent, "contexts", json!({})).await;
    assert!(text(&result).chars().count() <= CAP);
    let contexts = data(&result);
    let kept = contexts["contexts"].as_array().unwrap().len();
    assert!(0 < kept && kept < 152, "{kept}");
    assert_eq!(contexts["contexts"][0]["name"], "kind-a");
    assert_eq!(contexts["truncated"]["returned"], kept);
    assert_eq!(contexts["truncated"]["cap"], CAP);
    assert_eq!(narrowing(&contexts["truncated"]), Vec::<&str>::new());
}

#[tokio::test]
async fn one_object_over_the_cap_is_an_error_that_names_the_way_to_narrow_it() {
    let world = World::new().await;
    world.fake.put(
        "",
        "pods",
        Some("a"),
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {"name": "fat", "namespace": "a", "annotations": {"note": "y".repeat(50_000)}},
        }),
    );
    let client = world.client("mine", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;

    let whole = call(
        &agent,
        "get",
        json!({"context": "kind-a", "kind": "pods", "namespace": "a", "name": "fat"}),
    )
    .await;
    let (code, message) = refusal(&whole);
    assert_eq!(code, "mcp.too-large");
    assert!(message.contains("`fields`"), "{message}");

    let narrowed = call(
        &agent,
        "get",
        json!({"context": "kind-a", "kind": "pods", "namespace": "a", "name": "fat", "fields": ["$.metadata.name"]}),
    )
    .await;
    assert_eq!(data(&narrowed)["object"]["metadata"]["name"], "fat");
}

#[tokio::test]
async fn calls_over_the_limit_are_refused_across_the_connections_of_one_client_and_no_other() {
    let world = World::new().await;
    let looping = world.client("looping", Namespaces::All);
    let other = world.client("other", Namespaces::All);
    let (one, two, third) = (
        world.connect(&looping.to_string()).await,
        world.connect(&looping.to_string()).await,
        world.connect(&other.to_string()).await,
    );

    async fn burst(agent: &Agent) -> Vec<(String, String)> {
        let results = join_all((0..25).map(|_| call(agent, "contexts", json!({})))).await;
        results
            .iter()
            .filter(|result| result.is_error == Some(true))
            .map(refusal)
            .collect()
    }

    assert!(
        burst(&one).await.is_empty(),
        "25 calls are within the burst"
    );
    let refused = burst(&two).await;
    assert!(refused.len() >= 15, "{} refused", refused.len());
    for (code, message) in refused {
        assert_eq!(code, "mcp.rate-limited");
        assert!(message.contains("wait"), "{message}");
    }
    data(&call(&third, "contexts", json!({})).await);
}

#[tokio::test]
async fn both_protocol_eras_are_served() {
    let world = World::new().await;
    let client = world.client("mine", Namespaces::All);

    let legacy = world.connect(&client.to_string()).await;
    let info = legacy.peer_info().expect("the server's answer");
    assert_eq!(info.server_info.as_ref().unwrap().name, "twigo");
    assert_ne!(info.protocol_version, ProtocolVersion::V_2026_07_28);
    assert_eq!(legacy.list_all_tools().await.unwrap().len(), 10);
    data(&call(&legacy, "contexts", json!({})).await);

    let current = world.connect_discovering(&client.to_string()).await;
    let info = current.peer_info().expect("the server's discovery");
    assert_eq!(info.server_info.as_ref().unwrap().name, "twigo");
    assert_eq!(info.protocol_version, ProtocolVersion::V_2026_07_28);
    assert_eq!(current.list_all_tools().await.unwrap().len(), 10);
    data(&call(&current, "contexts", json!({})).await);
}

#[tokio::test]
async fn a_calls_audit_line_names_the_session_of_the_connection_it_came_over() {
    let world = World::new().await;
    let client = world.client("mine", Namespaces::All);
    let text = client.to_string();
    let first = world.connect_in(&text, 41).await;
    let second = world.connect_in(&text, 42).await;
    let again = world.connect_in(&text, 42).await;

    for agent in [&first, &second, &again] {
        data(&call(agent, "contexts", json!({})).await);
    }
    let sessions: Vec<Value> = world
        .audited(client)
        .into_iter()
        .map(|line| line["session"].clone())
        .collect();
    assert_eq!(sessions, [json!(41), json!(42), json!(42)]);
}

#[tokio::test]
async fn a_call_that_panics_ends_as_an_error_and_a_connection_that_panics_takes_no_other() {
    let world = World::new().await;
    let client = world.client("mine", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;

    inject::arm("mcp call", 1);
    let panicked = call(&agent, "contexts", json!({})).await;
    assert_eq!(refusal(&panicked).0, "internal.panic");
    data(&call(&agent, "contexts", json!({})).await);

    inject::arm("mcp connection", 1);
    assert!(world.try_connect(&client.to_string()).await.is_none());
    assert_eq!(inject::armed("mcp connection"), 0, "it panicked");
    data(&call(&agent, "contexts", json!({})).await);
    let again = world.connect(&client.to_string()).await;
    data(&call(&again, "contexts", json!({})).await);
}

#[tokio::test]
async fn rmcp_leaves_what_a_call_carries_out_of_the_log_whatever_the_filter_says() {
    let world = World::new().await;
    world.fake.put(
        "",
        "pods",
        Some("a"),
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {"name": "p", "namespace": "a", "annotations": {"note": "plantedresult"}},
        }),
    );
    let client = world.client("mine", Namespaces::All);
    let captured = twigo_log::capture_at("trace");
    let agent = world.connect(&client.to_string()).await;

    let got = data(
        &call(
            &agent,
            "get",
            json!({
                "context": "kind-a", "kind": "pods", "namespace": "a", "name": "p",
                "fields": ["$.metadata.annotations.note", "$.metadata.plantedargument"],
            }),
        )
        .await,
    );
    assert_eq!(
        got["object"]["metadata"]["annotations"]["note"],
        "plantedresult"
    );

    let lines = captured.lines();
    assert!(
        lines
            .iter()
            .any(|line| line["fields"]["message"] == "an MCP connection opened"),
        "the log was captured"
    );
    for line in &lines {
        let written = line.to_string();
        assert!(!written.contains("plantedresult"), "{written}");
        assert!(!written.contains("plantedargument"), "{written}");
    }
    assert!(
        lines
            .iter()
            .filter(|line| line["target"]
                .as_str()
                .is_some_and(|t| t.starts_with("rmcp")))
            .all(|line| line["level"] != "DEBUG" && line["level"] != "TRACE")
    );
}
