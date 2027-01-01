use aether_cli::acp::testing::AcpTestHarness;
use agent_client_protocol::mcp_server::McpServer;
use agent_client_protocol::schema::MaybeUndefined;
use agent_client_protocol::v2::schema::{
    self as acp, CancelSessionNotification, McpServer as Declaration, McpServerAcp, ResumeSessionRequest, SessionId,
    SessionUpdate, StateUpdate, StopReason, ToolCallStatus,
};
use agent_client_protocol::{Agent, V2, v2};
use agent_client_protocol_rmcp::rmcp_3::McpServerExt;
use foxfire_acp::mcp_status::McpServerStatus;
use llm::testing::{FakeLlmProvider, llm_response};
use mcp_utils::gateway::ServerSpec;
use mcp_utils::testing::{FakeMcpServer, FakeTool, FakeToolResponse, Gate};
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Value, json};

#[tokio::test(flavor = "current_thread")]
async fn tool_progress_is_replaced_by_the_edit_result_with_its_image_and_patch() {
    let path = "/workspace/file.txt";
    let display =
        json!({"display": {"title": "Editing", "value": "file.txt"}, "locations": [{"path": path, "line": 4}]});
    let meta = json!({
        "display": {"title": "Edited", "value": "saved"}, "locations": [{"path": path, "line": 4}],
        "file_diff": {"path": path, "old_text": "before\n", "new_text": "after\n"}
    });
    let result = CallToolResult::success(vec![ContentBlock::text("done"), ContentBlock::image("aW1n", "image/png")])
        .with_meta(Some(serde_json::from_value(meta).unwrap()));
    let response = FakeToolResponse::new(result)
        .progress_message(1.0, display.to_string())
        .progress_message(2.0, json!({"display": {"title": "Editing", "value": ""}}).to_string())
        .progress_message(50.0, "not valid json")
        .progress(50.0, Some(100.0));
    let turn = tool_turn(response).await;
    assert_eq!(turn.plans, []);
    let [start, call, display, clear, unknown, progress, result] = turn.tools.as_slice() else {
        panic!("unexpected tool updates: {:?}", turn.tools)
    };
    assert!(turn.tools.iter().all(|u| u.tool_call_id.0.as_ref() == "edit"));
    assert_eq!(start.title.value().unwrap(), "Edit file");
    assert_eq!(start.name.value().unwrap(), "coding__edit_file");
    assert_eq!(start.status.value(), Some(&ToolCallStatus::InProgress));
    assert!(start.raw_input.is_undefined());
    assert_eq!(call.raw_input.value(), Some(&json!({"path": path})));
    for (update, title, value) in [(display, "Editing", "file.txt"), (result, "Edited", "saved")] {
        assert_eq!(update.title.value().unwrap(), title);
        assert_eq!(serde_json::to_value(update).unwrap()["_meta"], json!({"display_value": value}));
        assert_eq!(update.locations, MaybeUndefined::Value(vec![acp::ToolCallLocation::new(path).line(4)]));
    }
    assert_eq!(display.status.value(), Some(&ToolCallStatus::InProgress));
    assert!(display.content.is_undefined());
    assert!(clear.locations.is_undefined());
    assert_eq!(serde_json::to_value(clear).unwrap()["_meta"], json!({"display_value": null}));
    for (update, text) in [(unknown, "not valid json (50/?)"), (progress, "Progress: 50/100")] {
        assert_eq!(update.status.value(), Some(&ToolCallStatus::InProgress));
        assert_eq!(update.content, MaybeUndefined::Value(vec![text.into()]));
    }
    let mut tool = start.clone();
    for update in &turn.tools[1..] {
        tool.apply_update(update.clone());
        assert_eq!(tool.name.value().unwrap(), "coding__edit_file");
        if update == clear {
            assert!(!tool.meta.value().unwrap().contains_key("display_value"));
            assert_eq!(tool.locations, display.locations);
        }
    }
    assert_eq!(tool.status.value(), Some(&ToolCallStatus::Completed));
    assert_eq!(tool.meta.value().unwrap()["display_value"], "saved");
    assert_eq!(tool.content, result.content);
    let [text, image, acp::ToolCallContent::Diff(diff)] = tool.content.value().unwrap().as_slice() else {
        panic!("expected text, image and diff")
    };
    assert_eq!(text, &acp::ToolCallContent::from("done\n[image/png image attached]"));
    assert_eq!(
        serde_json::to_value(image).unwrap(),
        json!({
            "type": "content", "content": {"type": "image", "data": "aW1n", "mimeType": "image/png"}
        })
    );
    assert!(diff.patch.as_ref().unwrap().text.contains("-before\n+after\n"));
}

#[tokio::test(flavor = "current_thread")]
async fn tool_results_replace_the_session_plan_including_an_empty_snapshot() {
    let statuses = ["pending", "in_progress", "completed", "cancelled"];
    let entries: Vec<_> = statuses.iter().map(|status| json!({"content": "task", "status": status})).collect();
    let responses = [entries, vec![]].map(|entries| {
        let meta = json!({"display": {"title": "Todo", "value": ""}, "plan": {"entries": entries}});
        CallToolResult::success(vec![ContentBlock::text("ok")]).with_meta(Some(serde_json::from_value(meta).unwrap()))
    });
    AcpTestHarness::run(|mut harness| async move {
        let server = FakeMcpServer::new()
            .with_tool(FakeTool::new("todo").responds(responses[0].clone()))
            .with_tool(FakeTool::new("clear").responds(responses[1].clone()));
        let provider = FakeLlmProvider::new(vec![
            llm_response().tool_call("todo", "tasks__todo", &["{}"]).build(),
            llm_response().tool_call("clear", "tasks__clear", &["{}"]).build(),
            llm_response().text(&["done"]).build(),
        ]);
        let id = harness.session("plan", provider).mcp_server(ServerSpec::in_process("tasks", server)).insert().await;
        harness.prompt(&id, "update the plan").await.unwrap();
        let turn = ToolTurn::capture(&mut harness, &id).await;
        let [plan, cleared] = turn.plans.as_slice() else { panic!("expected two plan snapshots") };
        assert_eq!(plan.plan_id, cleared.plan_id);
        assert_eq!(cleared.entries, []);
        let wire = serde_json::to_value(plan).unwrap();
        assert_eq!(
            wire["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| entry["status"].as_str().unwrap())
                .collect::<Vec<_>>(),
            statuses
        );
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn replayed_tool_inputs_distinguish_omission_null_and_replacement() {
    AcpTestHarness::run(|mut harness| async move {
        let mut transcript = harness.transcript("inputs").prompt("read");
        for input in [r#"{"path":"a"}"#, "invalid json", "null", r#"{"other":1}"#] {
            transcript = transcript.tool("tool", "coding__read_file", input, "ok");
        }
        let id = transcript.reply("done").save();
        harness.resume_with_replay(&id).await;
        let updates = harness.updates_until(&id, |u| matches!(u, SessionUpdate::AgentMessage(_))).await;
        let mut tool = acp::ToolCallUpdate::new("tool");
        let mut inputs = Vec::new();
        for update in updates {
            let SessionUpdate::ToolCallUpdate(update) = update else { continue };
            let wire = serde_json::to_value(SessionUpdate::ToolCallUpdate(update.clone())).unwrap();
            if update.status.value() == Some(&ToolCallStatus::Completed) {
                assert!(update.title.is_undefined() && update.meta.is_undefined());
                continue;
            }
            assert_eq!(wire["sessionUpdate"], "tool_call_update");
            assert_eq!(update.title.value().unwrap(), "Read file");
            inputs.push(wire.get("rawInput").cloned());
            tool.apply_update(update);
            assert_eq!(tool.name.value().unwrap(), "coding__read_file");
            if inputs.len() == 2 {
                assert_eq!(tool.raw_input.value(), Some(&json!({"path": "a"})));
            }
            if inputs.len() == 3 {
                assert!(tool.raw_input.is_null());
            }
        }
        assert_eq!(inputs, [Some(json!({"path": "a"})), None, Some(Value::Null), Some(json!({"other": 1}))]);
        assert_eq!(tool.raw_input.value(), Some(&json!({"other": 1})));
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn cancelling_the_turn_drops_the_remote_call() {
    AcpTestHarness::run(|mut harness| async move {
        let gate = Gate::new();
        let server = probe_server(FakeToolResponse::text("never returned").gated(gate.clone()));
        let id = open(&harness, server, 1).await;
        harness.prompt(&id, "try the tool").await.unwrap();
        gate.reached().await;
        harness.client_cx.send_notification(CancelSessionNotification::new(id.clone())).unwrap();
        harness.expect_idle(&id, StopReason::Cancelled).await;
        gate.drained().await;
        harness.shutdown().await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn resume_rediscovers_and_subscribes_to_the_replacement_server() {
    AcpTestHarness::run(|mut harness| async move {
        let original = probe_server(FakeToolResponse::text("first"));
        let replacement = probe_server(FakeToolResponse::text("second")).with_tool(FakeTool::new("extra"));
        let id = open(&harness, original.clone(), 2).await;
        assert_eq!(next_connected_count(&mut harness).await, 1);
        call_probe(&mut harness, &id).await;
        client(&harness)
            .resume_session(id.clone(), "/tmp")
            .with_mcp_server(host(replacement.clone()))
            .unwrap()
            .start_session()
            .block_task()
            .await
            .unwrap();
        harness.updates_until(&id, is_idle).await;
        assert_eq!(next_connected_count(&mut harness).await, 2, "resume advertised the previous server's tools");
        replacement.state().add_tool_and_notify(FakeTool::new("later")).await;
        while next_connected_count(&mut harness).await != 3 {}
        call_probe(&mut harness, &id).await;
        assert_eq!(original.state().calls_for("probe").len(), 1);
        assert_eq!(replacement.state().calls_for("probe").len(), 1);
        harness.shutdown().await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn resume_preserves_the_prompt_prefix_until_rediscovery_finishes() {
    AcpTestHarness::run(|mut harness| async move {
        let original = McpServerAcp::new("client", "original");
        let server = probe_server(FakeToolResponse::text("done")).with_instructions("Use the probe");
        let provider = probe_turns(3);
        let contexts = provider.captured_contexts();
        let id = harness.session("cache", provider).client_mcp_server(original.clone(), server.clone()).insert().await;
        assert_eq!(next_connected_count(&mut harness).await, 1);
        call_probe(&mut harness, &id).await;
        let gate = Gate::new();
        server.with_tool_list_gate(gate.clone());

        let status = resume_with_binding(&mut harness, &id, original).await;
        assert_eq!(status, McpServerStatus::Connected { tool_count: 1 });
        call_probe(&mut harness, &id).await;

        let replacement = McpServerAcp::new("client", "replacement");
        assert_eq!(resume_with_binding(&mut harness, &id, replacement).await, McpServerStatus::Connecting);
        gate.reached().await;
        call_probe(&mut harness, &id).await;
        assert_shared_prompt_cache_key(&contexts.lock().unwrap());

        gate.open();
        harness.shutdown().await;
    })
    .await;
}

#[derive(Default)]
struct ToolTurn {
    tools: Vec<acp::ToolCallUpdate>,
    plans: Vec<acp::PlanItems>,
}

impl ToolTurn {
    async fn capture(harness: &mut AcpTestHarness, id: &SessionId) -> Self {
        let mut turn = Self::default();
        for update in harness.updates_until(id, is_idle).await {
            match update {
                SessionUpdate::ToolCallUpdate(tool) => turn.tools.push(tool),
                SessionUpdate::PlanUpdate(update) => {
                    let acp::PlanUpdateContent::Items(plan) = update.plan else { panic!("expected plan items") };
                    turn.plans.push(plan);
                }
                _ => {}
            }
        }
        turn
    }
}

async fn tool_turn(response: FakeToolResponse) -> ToolTurn {
    AcpTestHarness::run(|mut harness| async move {
        let server = FakeMcpServer::new().with_tool(FakeTool::new("edit_file").responds(response));
        let provider = FakeLlmProvider::new(vec![
            llm_response().tool_call("edit", "coding__edit_file", &["{", r#""path":"/workspace/file.txt"}"#]).build(),
            llm_response().text(&["done"]).build(),
        ]);
        let id = harness.session("edit", provider).mcp_server(ServerSpec::in_process("coding", server)).insert().await;
        harness.prompt(&id, "edit").await.unwrap();
        ToolTurn::capture(&mut harness, &id).await
    })
    .await
}

fn assert_shared_prompt_cache_key(requests: &[llm::Context]) {
    let key = requests.first().expect("expected provider requests").prompt_cache_key().expect("cacheable prefix");
    for request in requests {
        assert_eq!(request.prompt_cache_key(), Some(key), "resume changed the provider's prompt cache key");
    }
}

async fn resume_with_binding(harness: &mut AcpTestHarness, id: &SessionId, binding: McpServerAcp) -> McpServerStatus {
    let request = ResumeSessionRequest::new(id.clone(), "/tmp").mcp_servers(vec![Declaration::Acp(binding)]);
    client(harness).send_request(request).block_task().await.expect("resume probe session");
    harness.updates_until(id, is_idle).await;
    next_client_status(harness).await
}

async fn next_client_status(harness: &mut AcpTestHarness) -> McpServerStatus {
    harness.next_mcp_server_statuses().await.into_iter().find(|s| s.name == "client").expect("client MCP server").status
}

async fn next_connected_count(harness: &mut AcpTestHarness) -> usize {
    loop {
        match next_client_status(harness).await {
            McpServerStatus::Connecting => {}
            McpServerStatus::Connected { tool_count } => return tool_count,
            status => panic!("expected a connected client MCP server, got {status:?}"),
        }
    }
}

async fn call_probe(harness: &mut AcpTestHarness, id: &SessionId) {
    harness.prompt(id, "try the tool").await.unwrap();
    let turn = ToolTurn::capture(harness, id).await;
    assert_eq!(turn.plans, []);
    assert!(turn.tools.iter().any(|tool| tool.status.value() == Some(&ToolCallStatus::Completed)));
}

async fn open(harness: &AcpTestHarness, server: FakeMcpServer, turns: usize) -> SessionId {
    harness.script_llm(probe_turns(turns));
    client(harness)
        .build_session("/tmp")
        .with_mcp_server(host(server))
        .unwrap()
        .start_session()
        .block_task()
        .await
        .unwrap()
        .session
        .session_id()
        .clone()
}

fn probe_turns(turns: usize) -> FakeLlmProvider {
    let turn = [
        llm_response().tool_call("probe-call", "client__probe", &["{}"]).build(),
        llm_response().text(&["done"]).build(),
    ];
    FakeLlmProvider::new(turn.iter().cycle().take(turns * turn.len()).cloned().collect())
}

fn probe_server(response: FakeToolResponse) -> FakeMcpServer {
    FakeMcpServer::new().with_tool(FakeTool::new("probe").responds(response))
}
fn host(server: FakeMcpServer) -> McpServer<Agent> {
    McpServer::from_rmcp("client", move || server.clone())
}
fn client(harness: &AcpTestHarness) -> v2::ConnectionTo<Agent> {
    harness.client_cx.clone().into_protocol::<V2>().unwrap()
}
fn is_idle(update: &SessionUpdate) -> bool {
    matches!(update, SessionUpdate::StateUpdate(StateUpdate::Idle(_)))
}
