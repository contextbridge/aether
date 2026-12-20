use aether_core::{
    core::agent,
    events::{AgentEvent, ToolEvent, TurnEvent, TurnOutcome},
    mcp::{ToolExposure, ToolFilter, ToolMatcher, mcp},
    testing::{TestScenario, test_agent},
};
use futures::StreamExt;
use llm::testing::{FakeLlmProvider, llm_response};
use llm::{ChatMessage, ContentBlock, Context, LlmResponse};
use mcp_utils::client::ElicitationSink;
use mcp_utils::gateway::ServerSpec;
use mcp_utils::model::{ElicitationCapability, UrlElicitationCapability};
use mcp_utils::testing::{FakeMcpServer, FakeTool, FakeToolResponse, Gate};
use std::error::Error;
use tokio::sync::mpsc;

#[tokio::test]
async fn an_agent_following_a_gateway_still_stops_once_its_input_closes() {
    let mcp =
        mcp("/workspace").with_servers(vec![ServerSpec::in_process("math", FakeMcpServer::new())]).spawn().unwrap();
    let (agent_tx, _agent_rx, handle) = agent(FakeLlmProvider::new(Vec::new())).mcp(mcp).spawn().await.unwrap();

    drop(agent_tx);

    handle.await_completion().await;
}

#[tokio::test]
async fn spawned_mcp_client_advertises_the_configured_elicitation_support() {
    let server = FakeMcpServer::new();
    let state = server.state();
    let (sink, _host) = mpsc::channel(1);
    let mcp = mcp("/workspace")
        .with_servers(vec![ServerSpec::in_process("capability-capture", server)])
        .with_elicitation(ElicitationSink::new(
            sink,
            ElicitationCapability::new().with_url(UrlElicitationCapability::new()),
        ))
        .spawn()
        .unwrap();

    mcp.ready().await;

    let capabilities = state.client_capabilities().expect("client capabilities were discovered");
    let elicitation = capabilities.elicitation.expect("elicitation is advertised");
    assert!(elicitation.form.is_none());
    assert!(elicitation.url.is_some());
}

#[tokio::test(start_paused = true)]
async fn the_agent_waits_only_for_model_tools_and_refreshes_them_between_turns() -> Result<(), Box<dyn Error>> {
    let started = tokio::time::Instant::now();
    let discovery = Gate::new();
    let call = Gate::new();
    let wait = FakeTool::new("wait").responds(FakeToolResponse::text("done").gated(call.clone()));
    let server = FakeMcpServer::math()
        .with_instructions("Use the math tools")
        .with_tool(wait)
        .with_tool_list_gate(discovery.clone());
    let (adding, clearing) = (server.state(), server.state());
    let partial = ToolExposure::Deferred(ToolFilter { allow: vec![ToolMatcher::name("divide_*")], deny: vec![] });
    let stalled = FakeMcpServer::math().with_tool_list_gate(Gate::new());
    let signed = llm_response().encrypted_reasoning("r_1", "signed").tool_call("c1", "dynamic__wait", &["{}"]).build();
    let result = test_agent()
        .without_mcp()
        .llm_responses(&[signed, response(), response(), response()])
        .scenario(
            TestScenario::new()
                .user_text("initially")
                .wait_for(|event| matches!(event, AgentEvent::Turn(TurnEvent::Started { .. })))
                .perform(move || discovery.open())
                .wait_for_turn_end()
                .perform(move || assert!(started.elapsed().is_zero()))
                .user_text("after adding a tool")
                .wait_for_turn_end()
                .perform(move || {
                    tokio::spawn(async move { clearing.clear_tools_and_notify().await });
                })
                .wait_for(
                    |e| matches!(e, AgentEvent::Tool(ToolEvent::DefinitionsUpdated { tools }) if tools.is_empty()),
                )
                .user_text("after clearing the tools")
                .wait_for_turn_end(),
        )
        .run_with_mcp(async |builder| {
            let catalog = builder
                .with_server(ServerSpec::in_process("dynamic", server), partial)
                .with_server(ServerSpec::in_process("stalled", stalled), ToolExposure::deferred_all())
                .spawn()
                .unwrap();
            let updating = catalog.clone();
            tokio::spawn(async move {
                call.reached().await;
                let mut changes = updating.changes();
                adding.add_tool_and_notify(FakeTool::new("added_later")).await;
                while !updating.tool_definitions().iter().any(|tool| tool.name == "dynamic__added_later") {
                    changes.next().await.unwrap();
                }
                call.open();
            });
            catalog
        })
        .await?;

    let [first, followup, next, cleared] = result.contexts.as_slice() else { panic!("expected four requests") };
    assert_eq!(tool_names(first), ["dynamic__add_numbers", "dynamic__wait"]);
    assert!(first.system_content().unwrap_or_default().contains("# Deferred MCP Tools"));
    assert!(first.system_content().unwrap_or_default().contains("Use the math tools"));
    assert_eq!(followup.tools(), first.tools());
    assert!(next.messages_for_summary().starts_with(&followup.messages_for_summary()));
    assert!(tool_names(next).contains(&"dynamic__added_later"));
    assert_eq!(cleared.tools().as_slice(), []);
    assert!(!cleared.system_content().unwrap_or_default().contains("Use the math tools"));
    assert!(cleared.system_content().unwrap_or_default().contains("# Deferred MCP Tools"));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn cancelling_while_mcp_connects_discards_only_that_prompt() -> Result<(), Box<dyn Error>> {
    let started = tokio::time::Instant::now();
    let result = test_agent()
        .mcp_server("ready", FakeMcpServer::math())
        .mcp_server("stuck", FakeMcpServer::math().with_tool_list_gate(Gate::new()))
        .llm_responses(&[response()])
        .scenario(
            TestScenario::new()
                .user_text("discard")
                .cancel()
                .wait_for(|e| matches!(e, AgentEvent::Turn(TurnEvent::UserMessageDiscarded { .. })))
                .wait_for(|e| matches!(e, AgentEvent::Turn(TurnEvent::Ended { outcome: TurnOutcome::Cancelled })))
                .user_text("keep")
                .wait_for_turn_end(),
        )
        .run_with_mcp(async |builder| builder.spawn().unwrap())
        .await?;

    let [context] = result.contexts.as_slice() else { panic!("expected only the second request") };
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(10));
    let history = context.messages_for_summary();
    assert!(
        matches!(history.as_slice(), [ChatMessage::User { content, .. }] if content == &[ContentBlock::text("keep")])
    );
    assert_eq!(tool_names(context), ["ready__add_numbers", "ready__divide_numbers"]);
    Ok(())
}

fn tool_names(context: &Context) -> Vec<&str> {
    context.tools().iter().map(|tool| tool.name.as_str()).collect()
}

fn response() -> Vec<LlmResponse> {
    llm_response().text(&["done"]).build()
}
