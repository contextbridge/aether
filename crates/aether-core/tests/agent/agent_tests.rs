use aether_core::events::{LlmCallOutcome, MessageEvent, ToolEvent, TurnEvent};
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use aether_core::{
    events::{AgentEvent, ContextEvent, TurnOutcome},
    testing::{TestScenario, agent_event, content_events, test_agent},
};
use llm::testing::{assistant_message, llm_response};
use llm::{ChatMessage, ContentBlock, MessageId, StopReason};
use mcp_utils::testing::{FakeMcpServer, FakeTool, FakeToolResponse};
use serde_json::json;
use tokio::sync::Notify;

fn completed_message_ids(events: &[AgentEvent]) -> Vec<MessageId> {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::Message(MessageEvent::Text { message_id, is_complete: true, .. }) => Some(message_id.clone()),
            _ => None,
        })
        .collect()
}

fn split_json_in_half(input: &str) -> (&str, &str) {
    let split = input.char_indices().nth(input.len() / 2).map_or(1, |(idx, _)| idx).max(1).min(input.len() - 1);
    input.split_at(split)
}

#[tokio::test]
async fn test_text_message() -> Result<(), Box<dyn Error>> {
    let chunks = ["Hello", "user"];
    let llm_responses = [llm_response().text(&chunks).build()];
    let messages = test_agent().llm_responses(&llm_responses).user_text("hi").run().await?;
    let ids = completed_message_ids(&messages);
    let mut expected_messages = agent_event(&ids[0]).text(&chunks).build();
    expected_messages.push(AgentEvent::turn_ended(TurnOutcome::Completed));
    assert_eq!(content_events(messages), expected_messages);
    Ok(())
}

#[tokio::test]
async fn test_llm_call_lifecycle_reports_model_and_usage() -> Result<(), Box<dyn Error>> {
    let model: llm::LlmModel = "codex:gpt-5.5".parse()?;
    let events = test_agent()
        .model(model.clone())
        .llm_responses(&[llm_response().text(&["hi"]).usage(120, 7).build()])
        .user_text("hello")
        .run()
        .await?;

    let started = events
        .iter()
        .find_map(|event| match event {
            AgentEvent::Turn(TurnEvent::LlmCallStarted { model: identity, attempt, .. }) => {
                Some((identity.provider.clone(), identity.model_id.clone(), *attempt))
            }
            _ => None,
        })
        .expect("LlmCallStarted should be emitted");
    assert_eq!(started.0.as_deref(), Some(model.provider()));
    assert_eq!(started.1.as_deref(), Some(model.model_id().as_ref()));
    assert_eq!(started.2, 0, "initial call should be attempt 0");

    let usage = events
        .iter()
        .find_map(|event| match event {
            AgentEvent::Turn(TurnEvent::LlmCallEnded { outcome: LlmCallOutcome::Completed { usage, .. }, .. }) => {
                *usage
            }
            _ => None,
        })
        .expect("completed LLM call should carry usage");
    assert_eq!(usage.input_tokens.get(), 120);
    assert_eq!(usage.output_tokens.get(), 7);

    Ok(())
}

#[tokio::test]
async fn test_single_tool_call() -> Result<(), Box<dyn Error>> {
    let tool_request = json!({ "a": 3, "b": 5 });
    let tool_result = json!({ "sum": 8 });
    let (t1_id, t1_name) = ("call_1", "test__add_numbers");
    let chunks = ["The", " sum", " is", " 8"];

    let llm_responses = [
        llm_response().tool_call(t1_id, t1_name, &[&tool_request.to_string()]).build(),
        llm_response().text(&chunks).build(),
    ];

    let messages = test_agent().llm_responses(&llm_responses).user_text("3+5 = ?").run().await?;
    let ids = completed_message_ids(&messages);
    assert_ne!(ids[0], ids[1]);
    let expected_messages = {
        let mut messages = Vec::new();
        messages.extend(agent_event(&ids[0]).tool_call(t1_id, t1_name, &tool_request, &tool_result).build());

        messages.extend(agent_event(&ids[1]).text(&chunks).build());
        messages.push(AgentEvent::turn_ended(TurnOutcome::Completed));
        messages
    };

    assert_eq!(content_events(messages), expected_messages);
    Ok(())
}

#[tokio::test]
async fn every_reasoning_block_of_a_reply_is_replayed_in_order() -> Result<(), Box<dyn Error>> {
    let llm_responses = [
        llm_response()
            .reasoning(&["Plan"])
            .encrypted_reasoning("r_1", "first-blob")
            .text(&["Adding"])
            .reasoning(&["Check"])
            .encrypted_reasoning("r_2", "second-blob")
            .tool_call("call_1", "test__add_numbers", &[r#"{"a":3,"b":5}"#])
            .build(),
        llm_response().text(&["8"]).build(),
    ];

    let model = "anthropic:claude-opus-4-6";
    let result = test_agent()
        .model(model.parse()?)
        .llm_responses(&llm_responses)
        .user_text("3+5 = ?")
        .run_with_context()
        .await?;

    let replayed =
        result.contexts[1].messages().iter().find(|message| matches!(message, ChatMessage::Assistant { .. }));
    let Some(ChatMessage::Assistant { model: author, content, .. }) = replayed else {
        panic!("expected the reply in the next request: {:?}", result.contexts[1].messages());
    };
    let expected = assistant_message()
        .reasoning("Plan")
        .encrypted_reasoning("r_1", "first-blob")
        .text("Adding")
        .reasoning("Check")
        .encrypted_reasoning("r_2", "second-blob")
        .tool_call("call_1", "test__add_numbers", r#"{"a":3,"b":5}"#)
        .build_reply();
    assert_eq!(content, &expected);
    assert_eq!(author.as_ref().map(ToString::to_string).as_deref(), Some(model));
    let recorded = result.messages.iter().find_map(|event| match event {
        AgentEvent::Context(ContextEvent::ReplyRecorded { message }) => Some(message),
        _ => None,
    });
    assert_eq!(recorded, replayed, "the recorded reply is the one replayed");
    Ok(())
}

#[tokio::test]
async fn failed_mcp_command_submission_completes_the_tool_with_an_error() -> Result<(), Box<dyn Error>> {
    let tool_request = json!({ "a": 3, "b": 5 });
    let llm_responses = [
        llm_response().tool_call("call_1", "test__missing_tool", &[&tool_request.to_string()]).build(),
        llm_response().text(&["recovered"]).build(),
    ];

    let messages = test_agent().llm_responses(&llm_responses).user_text("3+5 = ?").run().await?;

    assert!(messages.iter().any(|event| {
        matches!(
            event,
            AgentEvent::Tool(ToolEvent::Error { error })
                if error.id == "call_1" && error.error.contains("Tool not found: test__missing_tool")
        )
    }));
    assert!(matches!(messages.last(), Some(AgentEvent::Turn(TurnEvent::Ended { .. }))));
    Ok(())
}

#[tokio::test]
async fn malformed_tool_arguments_fail_the_tool_without_reaching_the_server() -> Result<(), Box<dyn Error>> {
    let server = FakeMcpServer::math();
    let state = server.state();
    let llm_responses = [
        llm_response().tool_call("call_1", "test__add_numbers", &["{not json"]).build(),
        llm_response().text(&["recovered"]).build(),
    ];

    let messages = test_agent().mcp_server("test", server).llm_responses(&llm_responses).user_text("add").run().await?;

    assert!(messages.iter().any(|event| {
        matches!(
            event,
            AgentEvent::Tool(ToolEvent::Error { error })
                if error.id == "call_1" && error.error.starts_with("Invalid tool arguments")
        )
    }));
    assert!(state.calls_for("add_numbers").is_empty());
    assert!(matches!(messages.last(), Some(AgentEvent::Turn(TurnEvent::Ended { .. }))));
    Ok(())
}

#[tokio::test]
async fn streamed_tool_input_is_followed_by_the_complete_call() -> Result<(), Box<dyn Error>> {
    let tool_request = json!({ "a": 3, "b": 5 });
    let request_json = tool_request.to_string();
    let (arg_chunk_1, arg_chunk_2) = split_json_in_half(&request_json);
    let llm_responses = [
        llm_response().tool_call("call_1", "test__add_numbers", &[arg_chunk_1, arg_chunk_2]).build(),
        llm_response().text(&["done"]).build(),
    ];

    let messages = test_agent().llm_responses(&llm_responses).user_text("3+5 = ?").run().await?;

    let tool_input: Vec<&ToolEvent> = messages
        .iter()
        .filter_map(|message| match message {
            AgentEvent::Tool(
                event @ (ToolEvent::InputStarted { .. } | ToolEvent::InputDelta { .. } | ToolEvent::Call { .. }),
            ) => Some(event),
            _ => None,
        })
        .collect();
    assert_eq!(
        tool_input,
        [
            &ToolEvent::InputStarted { id: "call_1".into(), name: "test__add_numbers".into(), kind: None },
            &ToolEvent::InputDelta { id: "call_1".into(), chunk: arg_chunk_1.into() },
            &ToolEvent::InputDelta { id: "call_1".into(), chunk: arg_chunk_2.into() },
            &ToolEvent::Call {
                request: llm::ToolCallRequest {
                    id: "call_1".into(),
                    name: "test__add_numbers".into(),
                    arguments: request_json.clone(),
                },
                kind: None,
            },
        ]
    );

    assert!(messages.iter().any(|message| {
        matches!(
            message,
            AgentEvent::Tool(ToolEvent::Result { result, .. })
                if result.id == "call_1" && result.result.contains("sum")
        )
    }));

    Ok(())
}

#[tokio::test]
async fn test_tool_call_failure() -> Result<(), Box<dyn Error>> {
    let tool_request = json!({ "a": 10, "b": 0 });
    let chunks = ["I", " apologize", ",", " but", " division", " by", " zero", " is", " not", " allowed", "."];

    let llm_responses = [
        llm_response().tool_call("call_1", "test__divide_numbers", &[&tool_request.to_string()]).build(),
        llm_response().text(&chunks).build(),
    ];

    let messages = test_agent().llm_responses(&llm_responses).user_text("10 / 0 = ?").run().await?;
    let ids = completed_message_ids(&messages);
    let expected_messages = {
        let mut messages = Vec::new();
        messages.extend(
            agent_event(&ids[0])
                .tool_call_with_error("call_1", "test__divide_numbers", &tool_request, "Division by zero")
                .build(),
        );

        messages.extend(agent_event(&ids[1]).text(&chunks).build());
        messages.push(AgentEvent::turn_ended(TurnOutcome::Completed));
        messages
    };

    assert_eq!(content_events(messages), expected_messages);
    Ok(())
}

#[tokio::test]
async fn test_cancellation() -> Result<(), Box<dyn Error>> {
    let chunks = [
        "This",
        " is",
        " a",
        " long",
        " response",
        " to",
        " ensure",
        " cancellation",
        " happens",
        " during",
        " processing",
    ];

    let llm_responses = [llm_response().text(&chunks).build()];
    let release = Arc::new(Notify::new());
    let messages = test_agent()
        .llm_responses(&llm_responses)
        .pause_turn_after(0, 1, Arc::clone(&release))
        .scenario(
            TestScenario::new()
                .user_text("hi")
                .wait_for(|event| {
                    matches!(event, AgentEvent::Message(MessageEvent::Text { chunk, is_complete: false, .. }) if chunk == "This")
                })
                .cancel()
                .wait_for_turn_end()
                .perform(move || {
                    // Let the fake provider finish its blocked stream after the agent drops it.
                    release.notify_one();
                }),
        )
        .run()
        .await?;

    let text_chunks_received =
        messages.iter().filter(|m| matches!(m, AgentEvent::Message(MessageEvent::Text { .. }))).count();

    assert!(
        messages.iter().any(|m| matches!(m.turn_outcome(), Some(TurnOutcome::Cancelled))),
        "Expected the turn to end as cancelled"
    );

    // The fake LLM pauses after the first chunk, so cancellation must stop
    // processing before the remaining response is emitted.
    assert!(
        text_chunks_received < chunks.len(),
        "Expected cancellation to stop processing before all {} chunks were sent, but received {}",
        chunks.len(),
        text_chunks_received
    );

    Ok(())
}

#[tokio::test(start_paused = true)]
async fn test_tool_timeout() -> Result<(), Box<dyn Error>> {
    let llm_responses =
        [llm_response().tool_call("call_1", "test__slow", &["{}"]).build(), llm_response().text(&["done"]).build()];

    let messages = test_agent()
        .mcp_server("test", FakeMcpServer::new().with_tool(FakeTool::new("slow").responds(FakeToolResponse::pending())))
        .llm_responses(&llm_responses)
        .user_text("run slow tool")
        .tool_timeout(Duration::from_millis(500))
        .run()
        .await?;

    let has_tool_error = messages.iter().any(|m| {
        matches!(
            m,
            AgentEvent::Tool(ToolEvent::Error { error, .. }) if error.error.contains("timeout")
        )
    });

    assert!(has_tool_error, "Expected a ToolError with timeout message, got: {messages:?}");

    Ok(())
}

#[tokio::test]
async fn test_simple_message_content() -> Result<(), Box<dyn Error>> {
    let chunks = ["Hello"];
    let llm_responses = [llm_response().text(&chunks).build()];

    let result =
        test_agent().llm_responses(&llm_responses).user_text("Just a simple message").run_with_context().await?;

    let contexts = result.contexts;
    let first_context = &contexts[0];
    let messages = first_context.messages();

    let user_message =
        messages.iter().find(|m| matches!(m, ChatMessage::User { .. })).expect("Expected a user message");

    let ChatMessage::User { content, .. } = user_message else {
        panic!("Expected User message");
    };

    // Content should be exactly the user's message
    assert_eq!(content, &vec![ContentBlock::text("Just a simple message")]);

    Ok(())
}

#[tokio::test]
async fn test_auto_continue_not_triggered_for_end_turn() -> Result<(), Box<dyn Error>> {
    let chunks = ["I have completed the task."];
    let llm_responses = [llm_response().text(&chunks).build()];

    let messages =
        test_agent().llm_responses(&llm_responses).user_text("do something").max_auto_continues(3).run().await?;

    let attempts = auto_continue_attempts(&messages);
    assert!(attempts.is_empty(), "Expected no AutoContinue messages for normal end-turn completion, got {attempts:?}");

    assert!(matches!(messages.last().and_then(AgentEvent::turn_outcome), Some(TurnOutcome::Completed)));

    Ok(())
}

#[tokio::test]
async fn test_auto_continue_not_triggered_for_opening_message() -> Result<(), Box<dyn Error>> {
    let chunks = ["Hey there!", " How can I help?"];

    let llm_responses = [llm_response().text(&chunks).build()];

    let messages = test_agent().llm_responses(&llm_responses).user_text("hello").max_auto_continues(3).run().await?;

    let attempts = auto_continue_attempts(&messages);
    assert!(
        attempts.is_empty(),
        "Expected no AutoContinue messages for opening message without tool calls, got {attempts:?}"
    );

    assert!(matches!(messages.last().and_then(AgentEvent::turn_outcome), Some(TurnOutcome::Completed)));

    Ok(())
}

#[tokio::test]
async fn test_auto_continue_triggers_on_length_stop_reason() -> Result<(), Box<dyn Error>> {
    let tool_request = json!({ "a": 2, "b": 3 });
    let llm_responses = [
        llm_response().tool_call("call_1", "test__add_numbers", &[&tool_request.to_string()]).build(),
        llm_response().text(&["I'm thinking about the problem..."]).build_with_stop_reason(StopReason::Length),
        llm_response().text(&["Let me continue..."]).build_with_stop_reason(StopReason::Length),
        llm_response().text(&["Done!"]).build(),
    ];

    let messages =
        test_agent().llm_responses(&llm_responses).user_text("do something").max_auto_continues(5).run().await?;

    assert_eq!(auto_continue_attempts(&messages), vec![(1, 5), (2, 5)]);

    Ok(())
}

#[tokio::test]
async fn test_auto_continue_triggers_on_empty_length_stop_reason() -> Result<(), Box<dyn Error>> {
    let llm_responses = [
        llm_response().build_with_stop_reason(StopReason::Length),
        llm_response().text(&["Recovered after compaction"]).build(),
    ];

    let messages =
        test_agent().llm_responses(&llm_responses).user_text("do something").max_auto_continues(3).run().await?;

    assert_eq!(
        auto_continue_attempts(&messages),
        vec![(1, 3)],
        "Expected AutoContinue after an empty length stop, got {messages:?}"
    );

    assert!(
        messages.iter().any(|m| matches!(
            m,
            AgentEvent::Message(MessageEvent::Text { chunk, .. }) if chunk == "Recovered after compaction"
        )),
        "Expected follow-up response after empty length stop, got {messages:?}"
    );

    assert!(matches!(messages.last().and_then(AgentEvent::turn_outcome), Some(TurnOutcome::Completed)));

    Ok(())
}

#[tokio::test]
async fn test_auto_continue_respects_max_limit() -> Result<(), Box<dyn Error>> {
    let tool_request = json!({ "a": 2, "b": 3 });

    let llm_responses = [
        llm_response().tool_call("call_1", "test__add_numbers", &[&tool_request.to_string()]).build(),
        llm_response().text(&["Thinking..."]).build_with_stop_reason(StopReason::Length),
        llm_response().text(&["Still thinking..."]).build_with_stop_reason(StopReason::Length),
        llm_response().text(&["More thinking..."]).build_with_stop_reason(StopReason::Length),
    ];

    let messages =
        test_agent().llm_responses(&llm_responses).user_text("do something").max_auto_continues(2).run().await?;

    assert_eq!(
        auto_continue_attempts(&messages),
        vec![(1, 2), (2, 2)],
        "Expected 2 AutoContinue messages (max limit), got {messages:?}"
    );

    assert!(
        matches!(messages.last().and_then(AgentEvent::turn_outcome), Some(TurnOutcome::Completed)),
        "Expected the turn to complete after hitting max_auto_continues"
    );

    Ok(())
}

#[tokio::test]
async fn test_auto_continue_disabled_with_zero() -> Result<(), Box<dyn Error>> {
    let tool_request = json!({ "a": 2, "b": 3 });

    let llm_responses = [
        llm_response().tool_call("call_1", "test__add_numbers", &[&tool_request.to_string()]).build(),
        llm_response().text(&["No completion signal here"]).build_with_stop_reason(StopReason::Length),
    ];

    let messages =
        test_agent().llm_responses(&llm_responses).user_text("do something").max_auto_continues(0).run().await?;

    let attempts = auto_continue_attempts(&messages);
    assert!(attempts.is_empty(), "Expected no AutoContinue messages when max_auto_continues=0, got {attempts:?}");

    assert!(matches!(messages.last().and_then(AgentEvent::turn_outcome), Some(TurnOutcome::Completed)));

    Ok(())
}

/// `(attempt, max_attempts)` for every auto-continue the agent emitted, in order.
fn auto_continue_attempts(events: &[AgentEvent]) -> Vec<(u32, u32)> {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::Turn(TurnEvent::AutoContinue { attempt, max_attempts, .. }) => Some((*attempt, *max_attempts)),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn test_reasoning_content_is_saved_in_context_after_tool_call() -> Result<(), Box<dyn Error>> {
    let tool_request = json!({ "a": 2, "b": 3 });

    let llm_responses = [
        llm_response()
            .reasoning(&["internal plan"])
            .tool_call("call_1", "test__add_numbers", &[&tool_request.to_string()])
            .build(),
        llm_response().text(&["Done"]).build(),
    ];

    let result = test_agent().llm_responses(&llm_responses).user_text("do something").run_with_context().await?;

    let contexts = result.contexts;
    let second_context = contexts.get(1).expect("expected second LLM request context");

    let assistant_with_tool_call = second_context.messages().iter().find_map(|message| match message {
        ChatMessage::Assistant { content, .. } if content.tool_calls().next().is_some() => Some(content),
        _ => None,
    });

    let Some(content) = assistant_with_tool_call else {
        panic!("expected assistant message with tool call");
    };

    assert_eq!(content.reasoning(), "internal plan");

    Ok(())
}

#[tokio::test]
async fn test_reasoning_chunks_emit_thought_messages() -> Result<(), Box<dyn Error>> {
    let llm_responses = [llm_response().reasoning(&["internal plan"]).text(&["Done"]).build()];

    let messages = test_agent().llm_responses(&llm_responses).user_text("do something").run().await?;

    assert!(
        messages.iter().any(|m| matches!(
            m,
            AgentEvent::Message(MessageEvent::Thought { chunk, .. }) if chunk == "internal plan"
        )),
        "Expected at least one Thought message from reasoning chunks, got: {messages:?}"
    );
    assert!(
        messages.iter().any(|m| matches!(m, AgentEvent::Turn(TurnEvent::Ended { .. }))),
        "Expected the turn to end"
    );

    Ok(())
}
