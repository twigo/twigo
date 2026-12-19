use futures::future::join_all;
use rmcp::model::{
    CallToolRequest, CallToolRequestParams, ClientRequest, CustomRequest, ProtocolVersion,
    RequestMetaObject,
};
use rmcp::service::PeerRequestOptions;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, split};
use twigo_ipc::Namespaces;

use crate::world::{World, call, invalid, refusal, until};

fn outcomes(lines: &[Value]) -> Vec<Value> {
    lines
        .iter()
        .map(|line| {
            json!([
                line["client"],
                line["label"],
                line["tool"],
                line["outcome"],
                line["code"],
                line["context"]
            ])
        })
        .collect()
}

#[tokio::test]
async fn each_call_the_server_refuses_before_the_core_is_a_line_of_the_audit_log_naming_its_context()
 {
    let world = World::new().await;
    let client = world.client("looping", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;
    let stranger = world.connect("not-a-client-id").await;
    let read = || json!({"context": "kind-a", "kind": "pods"});

    let nameless = call(&agent, "list", json!({"kind": "pods"})).await;
    assert_eq!(refusal(&nameless).0, "mcp.invalid-argument");
    let wrong = call(&agent, "list", json!({"context": "kind-a"})).await;
    assert_eq!(refusal(&wrong).0, "mcp.invalid-argument");
    let unknown = call(&stranger, "list", read()).await;
    assert_eq!(refusal(&unknown).0, "mcp.not-connected");
    invalid(&agent, "delete", json!({"context": "kind-a"})).await;
    let results = join_all((0..40).map(|_| call(&agent, "list", read()))).await;
    let limited = results
        .iter()
        .filter(|result| result.is_error == Some(true))
        .count();
    assert!(limited > 0, "the burst went over the limit");

    let lines: Vec<Value> = world
        .mcp_lines()
        .into_iter()
        .filter(|line| line["client"] == json!(client) || line.get("client").is_none())
        .collect();
    let refused = |tool: &str, code: &str, context: Value| {
        json!([client, "looping", tool, "failed", code, context])
    };
    let mut expected = vec![
        refused("list", "mcp.invalid-argument", Value::Null),
        refused("list", "mcp.invalid-argument", json!("kind-a")),
        json!([null, null, "list", "failed", "mcp.not-connected", "kind-a"]),
        refused("delete", "mcp.invalid-argument", json!("kind-a")),
    ];
    expected.extend(std::iter::repeat_n(
        refused("list", "mcp.rate-limited", json!("kind-a")),
        limited,
    ));
    let mut audited = outcomes(&lines);
    audited.retain(|line| line[3] != "answered");
    assert_eq!(audited, expected);
    assert_eq!(lines.len(), 4 + 40, "one line a call");
    assert!(
        lines.iter().all(|line| line["session"].is_u64()),
        "{lines:?}"
    );
}

#[tokio::test]
async fn a_call_rmcp_refuses_before_the_tool_is_reached_is_a_line_of_the_audit_log_as_any_other() {
    let world = World::new().await;
    let client = world.client("odd", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;

    let mut meta = RequestMetaObject::default();
    meta.set_protocol_version(ProtocolVersion::V_2026_07_28);
    let Value::Object(read) = json!({"context": "kind-a", "kind": "pods"}) else {
        panic!("arguments are an object");
    };
    let mut params = CallToolRequestParams::new("list").with_arguments(read);
    params.meta = Some(meta);
    agent.call_tool(params).await.unwrap_err();
    for shapeless in [
        json!({"arguments": 5}),
        json!({"name": "list", "arguments": {"context": "kind-a"}, "requestState": null}),
    ] {
        let shapeless = CustomRequest::new("tools/call", Some(shapeless));
        agent
            .peer()
            .send_request(ClientRequest::CustomRequest(shapeless))
            .await
            .unwrap_err();
    }
    call(&agent, "contexts", json!({})).await;

    assert_eq!(
        outcomes(&world.audited(client)),
        [
            json!([
                client,
                "odd",
                "list",
                "failed",
                "mcp.invalid-argument",
                "kind-a"
            ]),
            json!([client, "odd", "", "failed", "mcp.invalid-argument", null]),
            json!([
                client,
                "odd",
                "list",
                "failed",
                "mcp.invalid-argument",
                "kind-a"
            ]),
            json!([client, "odd", "contexts", "answered", null, null]),
        ]
    );
}

#[tokio::test]
async fn before_a_session_starts_a_call_leaves_a_line_only_where_its_params_fit_none() {
    let world = World::new().await;
    let client = world.client("early", Namespaces::All);
    let (read, mut write) = split(world.wire(&client.to_string(), 1));
    let mut answers = BufReader::new(read).lines();

    for params in [
        json!({"name": "list", "arguments": {"context": "kind-a", "kind": "pods"}}),
        json!({"name": "contexts", "arguments": null}),
    ] {
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params});
        write
            .write_all(format!("{call}\n").as_bytes())
            .await
            .unwrap();
        let answer = answers.next_line().await.unwrap().unwrap();
        assert!(answer.contains("\"error\""), "{answer}");
    }

    assert_eq!(
        outcomes(&world.audited(client)),
        [json!([
            client,
            "early",
            "contexts",
            "failed",
            "mcp.invalid-argument",
            null
        ])]
    );
}

#[tokio::test]
async fn every_text_an_agent_sends_is_cut_to_its_bound_in_its_audit_line() {
    let world = World::new().await;
    let client = world.client("long", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;
    let big = "é".repeat(1 << 19);
    let cut = |most: usize| json!(format!("{}…", "é".repeat(most - 1)));
    let object = json!({"context": big, "kind": big, "namespace": big, "name": big});
    let with = |more: Value| {
        let mut arguments = object.clone();
        arguments
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        arguments
    };

    for (tool, arguments) in [
        (
            "list",
            json!({"context": big, "kind": big, "namespaces": [big], "labelSelector": big, "fieldSelector": big}),
        ),
        ("get", with(json!({"fields": [big]}))),
        ("describe", object.clone()),
        ("events", object.clone()),
        (
            "logs",
            with(json!({"container": big, "sinceTime": big, "filter": big})),
        ),
        ("schema", json!({"context": big, "kind": big, "path": big})),
        (
            "access",
            json!({"context": big, "checks": [{"verb": big, "kind": big, "subresource": big, "namespace": big, "name": big}]}),
        ),
        ("diff", with(json!({"action": "update", "patch": []}))),
        (
            "open_in_twigo",
            with(json!({"view": "object", "namespaces": [big], "text": big, "labelSelector": big})),
        ),
    ] {
        let answered = call(&agent, tool, arguments).await;
        assert_eq!(refusal(&answered).0, "mcp.invalid-argument", "{tool}");
    }
    invalid(&agent, big.clone(), json!({"context": big})).await;
    invalid(&agent, "é".repeat(64), json!({})).await;
    let wrong = call(&agent, "list", json!({"context": big, "kind": 1})).await;
    assert_eq!(refusal(&wrong).0, "mcp.invalid-argument");

    let lines = world.audited(client);
    for line in &lines {
        let written = line.to_string();
        assert!(written.len() < 3 << 10, "{} bytes", written.len());
    }
    let object = json!([{"kind": cut(253), "namespace": cut(63), "name": cut(253)}]);
    let named: Vec<Value> = lines
        .iter()
        .map(|line| json!([line["tool"], line["context"], line["targets"]]))
        .collect();
    assert_eq!(
        named,
        [
            json!(["list", cut(253), [{"kind": cut(253), "namespace": cut(63)}]]),
            json!(["get", cut(253), object]),
            json!(["describe", cut(253), object]),
            json!(["events", cut(253), object]),
            json!(["logs", cut(253), object]),
            json!(["schema", cut(253), [{"kind": cut(253)}]]),
            json!([
                "access",
                cut(253),
                [{"verb": cut(64), "kind": cut(253), "subresource": cut(64), "namespace": cut(63), "name": cut(253)}],
            ]),
            json!(["diff", cut(253), object]),
            json!(["open_in_twigo", cut(253), object]),
            json!([cut(64), cut(253), null]),
            json!(["é".repeat(64), null, null]),
            json!(["list", cut(253), null]),
        ]
    );
}

#[tokio::test]
async fn a_request_the_gate_stops_names_the_namespace_and_name_an_agent_sent_up_to_their_bounds() {
    let world = World::new().await;
    let client = world.client("long", Namespaces::Only(["a".to_owned()].into()));
    let agent = world.connect(&client.to_string()).await;
    let namespace = "n".repeat(64);
    let name = "p".repeat(254);
    let get = |namespace: &str, name: &str| json!({"context": "kind-a", "kind": "pods", "namespace": namespace, "name": name});

    let read = call(&agent, "get", get(&namespace[..63], &name[..253])).await;
    let past = [
        call(&agent, "get", get(&namespace, "p")).await,
        call(&agent, "get", get("a", &name)).await,
    ];

    assert_eq!(refusal(&read).0, "policy.blocked");
    for refused in &past {
        assert_eq!(refusal(refused).0, "mcp.invalid-argument");
    }
    let targets: Vec<Value> = world
        .lines("request")
        .iter()
        .filter(|line| line["client"] == json!(client))
        .map(|line| line["target"].clone())
        .collect();
    assert_eq!(
        targets,
        [json!(format!(
            "pods/{} in {}",
            &name[..253],
            &namespace[..63]
        ))]
    );
}

#[tokio::test]
async fn a_call_cancelled_before_it_is_polled_is_a_line_of_the_audit_log_as_any_other() {
    const PAIRS: usize = 24;
    let world = World::new().await;
    let client = world.client("quick", Namespaces::All);
    let agent = world.connect(&client.to_string()).await;

    for _ in 0..PAIRS {
        let request = ClientRequest::CallToolRequest(CallToolRequest::new(
            CallToolRequestParams::new("contexts"),
        ));
        let sent = agent
            .peer()
            .send_cancellable_request(request, PeerRequestOptions::no_options())
            .await
            .unwrap();
        sent.cancel(None).await.unwrap();
    }

    until("a line for each call", || {
        world.audited(client).len() == PAIRS
    })
    .await;
}
