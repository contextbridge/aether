use aether_cli::acp::testing::AcpTestHarness;
use agent_client_protocol::mcp_server::McpServer;
use agent_client_protocol::v2::schema::{
    CancelSessionNotification, McpServer as Declaration, McpServerAcp, ResumeSessionRequest, SessionId, SessionUpdate,
    StateUpdate, StopReason, ToolCallStatus,
};
use agent_client_protocol::{Agent, RunWithConnectionTo, V2, v2};
use agent_client_protocol_rmcp::rmcp_3::{McpServerExt, tool_fn};
use foxfire_acp::mcp_status::McpServerStatus;
use llm::testing::{FakeLlmProvider, llm_response};
use mcp_utils::testing::{FakeMcpServer, FakeTool, FakeToolResponse, Gate};
use std::sync::{Arc, Mutex};

#[tokio::test(flavor = "current_thread")]
async fn remote_calls_name_the_session_and_tool_call_they_serve() {
    AcpTestHarness::run(|mut harness| async move {
        let attributions = Arc::new(Mutex::new(Vec::new()));
        let recorded = attributions.clone();
        let server = McpServer::builder("client")
            .tool_fn(
                "probe",
                "Records who called it",
                async move |_: serde_json::Map<String, serde_json::Value>, cx| {
                    let session = cx.session_id().map(|id| id.0.to_string());
                    recorded.lock().unwrap().push((session, cx.tool_call_id().map(|id| id.0.to_string())));
                    Ok("done".to_string())
                },
                tool_fn!(),
            )
            .build();
        let id = open(&harness, server, 1).await;
        call_probe(&mut harness, &id).await;
        let expected = (Some(id.0.to_string()), Some("probe-call".to_string()));
        assert_eq!(*attributions.lock().unwrap(), [expected]);
        harness.shutdown().await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn cancelling_the_turn_drops_the_remote_call() {
    AcpTestHarness::run(|mut harness| async move {
        let gate = Gate::new();
        let server = probe_server(FakeToolResponse::text("never returned").gated(gate.clone()));
        let id = open(&harness, host(server), 1).await;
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
        let id = open(&harness, host(original.clone()), 2).await;
        call_probe(&mut harness, &id).await;
        harness.disconnect().await;
        harness.reconnect().await;
        client(&harness)
            .resume_session(id.clone(), "/tmp")
            .with_mcp_server(host(replacement.clone()))
            .unwrap()
            .start_session()
            .block_task()
            .await
            .unwrap();
        harness.updates_until(&id, is_idle).await;
        assert_eq!(next_connected_count(&mut harness).await, 2, "resume advertised the previous client's tools");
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
    assert!(harness.updates_until(id, is_idle).await.iter().any(
        |u| matches!(u, SessionUpdate::ToolCallUpdate(t) if t.status.value() == Some(&ToolCallStatus::Completed))
    ));
}

async fn open(
    harness: &AcpTestHarness,
    server: McpServer<Agent, impl RunWithConnectionTo<Agent> + 'static>,
    turns: usize,
) -> SessionId {
    harness.script_llm(probe_turns(turns));
    client(harness)
        .build_session("/tmp")
        .with_mcp_server(server)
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
