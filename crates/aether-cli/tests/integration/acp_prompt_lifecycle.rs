use crate::TestResult;
use aether_cli::acp::testing::{AcpTestHarness, FakeBackgroundTask};
use aether_sessions::{SessionEvent, UserEvent};
use agent_client_protocol::ErrorCode;
use agent_client_protocol::schema::MaybeUndefined;
use agent_client_protocol::v2::schema::{
    self as acp, CancelSessionNotification, CloseSessionRequest, ContentBlock, Cost, ImageContent, ListSessionsRequest,
    MessageId, PromptRequest, PromptResponse, ResourceLink, SessionId, SessionUpdate, StateUpdate, StopReason,
    UsageUpdate,
};
use foxfire_acp::mcp_status::{McpServerStatus, McpServerStatusEntry};
use llm::LlmResponse;
use llm::testing::{FakeLlmProvider, llm_response, priced_model};
use std::sync::Arc;
use tokio::sync::Notify;

#[tokio::test(flavor = "current_thread")]
async fn resource_link_survives_live_echo_and_replay() -> TestResult {
    AcpTestHarness::run(|mut harness| async move {
        let provider = FakeLlmProvider::new(vec![llm_response().text(&["reply"]).build()]);
        let id = harness.session("attachment", provider).model("anthropic:claude-sonnet-4-6").insert().await;
        let link = ContentBlock::ResourceLink(
            ResourceLink::new("photo.png", "file:///uploads/123").mime_type("image/png").size(4096_u64),
        );
        let image = ContentBlock::Image(ImageContent::new("A".repeat(40 * 1024), "image/png"));
        let blocks = vec![link, image];
        let response =
            harness.client_cx.send_request(PromptRequest::new(id.clone(), blocks.clone())).block_task().await?;
        let live = harness.updates_until(&id, is_idle).await;
        assert_eq!(stored_prompts(&harness, &id), ["[Resource: file:///uploads/123]"]);

        harness.client_cx.send_request(CloseSessionRequest::new(id.clone())).block_task().await?;
        let listed = harness.client_cx.send_request(ListSessionsRequest::new()).block_task().await?;
        assert_eq!(listed.sessions[0].title.as_deref(), Some("[Resource: file:///uploads/123]"));
        harness.resume_with_replay(&id).await;
        let replay = harness.updates_until(&id, |update| matches!(update, SessionUpdate::AgentMessage(_))).await;

        for updates in [live, replay] {
            let Some(SessionUpdate::UserMessage(message)) =
                updates.iter().find(|update| is_user_message(update, &response.message_id))
            else {
                panic!("missing user message: {updates:?}");
            };
            assert_eq!(message.content.value().unwrap(), &blocks);
        }
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn media_prompts_stream_text_and_thoughts_once_and_replay_only_stable_snapshots() {
    AcpTestHarness::run(|mut harness| async move {
        let resource =
            ContentBlock::Resource(acp::EmbeddedResource::new(acp::EmbeddedResourceResource::TextResourceContents(
                acp::TextResourceContents::new("contents", "file://source"),
            )));
        for (name, model, media, expected) in [
            (
                "image",
                "anthropic:claude-sonnet-4-6",
                ContentBlock::Image(ImageContent::new("aW1n", "image/png")),
                llm::ContentBlock::image("aW1n", "image/png"),
            ),
            (
                "audio",
                "bedrock:mistral.voxtral-small-24b-2507",
                ContentBlock::Audio(acp::AudioContent::new("YXVkaW8=", "audio/wav")),
                llm::ContentBlock::Audio { data: "YXVkaW8=".into(), mime_type: "audio/wav".into() },
            ),
        ] {
            let provider = FakeLlmProvider::new(vec![
                llm_response().reasoning(&["think", " first"]).text(&["hello", " world"]).build(),
            ]);
            let id = harness.session(name, provider).model(model).insert().await;
            let blocks = vec![ContentBlock::from("hello"), media, resource.clone()];
            let response = harness
                .client_cx
                .send_request(PromptRequest::new(id.clone(), blocks.clone()))
                .block_task()
                .await
                .unwrap();
            let live = harness.updates_until(&id, is_idle).await;
            let events = harness.stored_events(&id);
            let Some(SessionEvent::User(UserEvent::Message { content, .. })) =
                events.iter().find(|event| matches!(event, SessionEvent::User(_)))
            else {
                panic!("missing stored prompt")
            };
            assert_eq!(
                content,
                &[
                    llm::ContentBlock::text("hello"),
                    expected,
                    llm::ContentBlock::text("<file uri=\"file://source\">\ncontents\n</file>")
                ]
            );

            let Some(SessionUpdate::AgentMessage(reply)) =
                live.iter().find(|u| matches!(u, SessionUpdate::AgentMessage(_)))
            else {
                panic!("missing reply")
            };
            let thought_id = MessageId::new(format!("{}:thought", reply.message_id.0));
            let snapshots = [
                SessionUpdate::UserMessage(
                    acp::UserMessage::new(response.message_id)
                        .content(foxfire_acp::content::display_content_blocks(&blocks)),
                ),
                SessionUpdate::AgentMessage(
                    acp::AgentMessage::new(reply.message_id.clone()).content(vec!["hello world".into()]),
                ),
                SessionUpdate::AgentThought(
                    acp::AgentThought::new(thought_id.clone()).content(vec!["think first".into()]),
                ),
            ];
            let thought = |text: &str| {
                SessionUpdate::AgentThoughtChunk(acp::ContentChunk::new(ContentBlock::from(text), thought_id.clone()))
            };
            let reply_id = reply.message_id.clone();
            let text = |text: &str| {
                SessionUpdate::AgentMessageChunk(acp::ContentChunk::new(ContentBlock::from(text), reply_id.clone()))
            };
            assert_eq!(
                message_updates(live),
                [
                    snapshots[0].clone(),
                    thought("think"),
                    thought(" first"),
                    text("hello"),
                    text(" world"),
                    snapshots[1].clone(),
                    snapshots[2].clone(),
                ]
            );
            for _ in 0..2 {
                harness.resume_with_replay(&id).await;
                assert_eq!(message_updates(harness.updates_until(&id, is_idle).await), snapshots);
            }
        }
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn replay_restores_mixed_media_without_exposing_agent_switches() {
    AcpTestHarness::run(|mut harness| async move {
        let id = harness
            .transcript("mixed")
            .user(vec![
                llm::ContentBlock::text("hello"),
                llm::ContentBlock::image("aW1n", "image/png"),
                llm::ContentBlock::Audio { data: "YXVkaW8=".into(), mime_type: "audio/wav".into() },
            ])
            .switch("Planner", "Coder")
            .reply("reply")
            .save();
        harness.switching().resume(id.clone()).await;
        harness.resume_with_replay(&id).await;
        let updates = message_updates(harness.updates_until(&id, is_idle).await);
        let [SessionUpdate::UserMessage(user), SessionUpdate::AgentMessage(reply)] = updates.as_slice() else {
            panic!("unexpected replay: {updates:?}")
        };
        assert_eq!(
            user.content.value().unwrap(),
            &[
                ContentBlock::from("hello"),
                ContentBlock::Image(ImageContent::new("aW1n", "image/png")),
                ContentBlock::Audio(acp::AudioContent::new("YXVkaW8=", "audio/wav")),
            ]
        );
        assert_eq!(reply.content.value().unwrap(), &[ContentBlock::from("reply")]);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn replay_collapses_compactions_at_their_original_position() {
    use aether_core::events::{CompactionOutcome, ContextEvent};
    AcpTestHarness::run(|mut harness| async move {
        let start = |id: &str| ContextEvent::CompactionStarted { compaction_id: id.into(), message_count: 2 };
        let id = harness
            .transcript("compact")
            .context(start("finished"))
            .prompt("next")
            .context(ContextEvent::CompactionResult {
                compaction_id: "finished".into(),
                message_id: "summary".into(),
                summary: "earlier".into(),
                messages_removed: 2,
            })
            .context(ContextEvent::CompactionEnded {
                compaction_id: "finished".into(),
                outcome: CompactionOutcome::Completed,
            })
            .context(start("unfinished"))
            .save();
        harness.resume(&id).await;
        harness.resume_with_replay(&id).await;
        let mut updates = harness.updates_until(&id, is_idle).await;
        updates.retain(|u| matches!(u, SessionUpdate::CompactionUpdate(_) | SessionUpdate::UserMessage(_)));
        let [SessionUpdate::CompactionUpdate(done), SessionUpdate::UserMessage(_)] = updates.as_slice() else {
            panic!("unexpected replay: {updates:?}")
        };
        assert_eq!(done.status, MaybeUndefined::Value(acp::CompactionStatus::Completed));
        assert_eq!(done.summary.value().unwrap(), &[ContentBlock::from("earlier")]);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn cancel_during_mcp_prompt_expansion_does_not_wait_for_the_server() {
    AcpTestHarness::run(|mut harness| async move {
        let expansion = harness.pause_prompt_expansion();
        let session = harness.switching().start().await;
        let id = session.session_id().clone();
        let prompt = harness.prompt(&id, "/plan");
        expansion.reached().await;
        harness.client_cx.send_notification(CancelSessionNotification::new(id.clone())).unwrap();
        let error = prompt.await.expect_err("a prompt cancelled before insertion errors");
        assert_eq!(error.code, ErrorCode::REQUEST_CANCELLED);
        session.planner().assert_never_ran();
        harness.shutdown().await;
        assert_eq!(harness.live_runtime_count(), 0);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn cancel_during_prompt_expansion_reports_no_turn() -> TestResult {
    AcpTestHarness::run(|mut harness| async move {
        let expansion = harness.pause_prompt_expansion();
        let session = harness.switching().start().await;
        let id = session.session_id().clone();
        let prompt = harness.prompt(&id, "/plan");
        expansion.reached().await;
        harness.client_cx.send_notification(CancelSessionNotification::new(id.clone()))?;
        prompt.await.expect_err("a prompt cancelled before insertion errors");

        harness.prompt(&id, "hello").await?;
        let updates = harness.updates_until(&id, is_running).await;
        assert!(!updates.iter().any(is_idle), "no idle is reported for a turn that never ran: {updates:?}");
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn cancel_sent_before_acceptance_is_not_lost() {
    AcpTestHarness::run(|mut harness| async move {
        let release = Arc::new(Notify::new());
        let provider =
            FakeLlmProvider::new(vec![llm_response().text(&["reply"]).build()]).pause_turn_after(0, 1, release);
        let id = harness.session("early-cancel", provider).insert().await;
        let prompt = harness.prompt(&id, "hi");
        harness.client_cx.send_notification(CancelSessionNotification::new(id.clone())).unwrap();
        match prompt.await {
            Ok(_) => harness.expect_idle(&id, StopReason::Cancelled).await,
            Err(error) => assert_eq!(error.code, ErrorCode::REQUEST_CANCELLED),
        }
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn usage_updates_report_the_context_window_and_the_session_cost_once_a_call_is_priced() {
    AcpTestHarness::run(|mut harness| async move {
        let reply = || vec![llm_response().usage(1_000, 500).text(&["reply"]).build()];
        let priced = FakeLlmProvider::new(reply()).with_model(priced_model()).with_context_window(Some(100_000));
        let unpriced = FakeLlmProvider::new(reply()).with_context_window(Some(100_000));
        let priced = harness.session("priced", priced).insert().await;
        let priced = last_usage(&mut harness, &priced).await;
        let unpriced = harness.session("unpriced", unpriced).insert().await;
        let unpriced = last_usage(&mut harness, &unpriced).await;

        assert_eq!(priced.used, MaybeUndefined::Value(1_000));
        assert_eq!(priced.size, MaybeUndefined::Value(100_000));
        let MaybeUndefined::Value(Cost { amount, currency, .. }) = priced.cost else {
            panic!("a priced session reports its cost: {priced:?}");
        };
        assert!(amount > 0.0 && currency == "USD", "{amount} {currency}");
        assert_eq!(unpriced.cost, MaybeUndefined::Undefined, "an unpriced session leaves the cost out");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn provider_failure_after_acceptance_reports_error_and_idle() {
    AcpTestHarness::run(|mut harness| async move {
        let id = harness.session("failure", failing_provider()).insert().await;
        harness.prompt(&id, "hi").await.unwrap();
        let updates = harness.updates_until(&id, is_idle).await;
        assert!(updates.iter().any(|update| agent_message_contains(update, "provider failed")), "{updates:?}");
        assert!(matches!(idle_stop_reason(&updates), Some(StopReason::Error(_))), "{updates:?}");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn failed_turn_is_reported_once_under_a_stable_id_and_kept_out_of_resumed_history() {
    AcpTestHarness::run(|mut harness| async move {
        let id = harness.session("failed-turn", failing_provider()).insert().await;

        harness.prompt(&id, "hi").await.unwrap();
        let live = error_message_ids(&mut harness, &id).await;
        assert_eq!(live.len(), 1, "live turn reports the failure once");

        harness.client_cx.send_request(CloseSessionRequest::new(id.clone())).block_task().await.unwrap();
        harness.resume_with_replay(&id).await;
        harness.prompt(&id, "again").await.unwrap();
        let replayed = error_message_ids(&mut harness, &id).await;
        assert_eq!(replayed, live, "replay reports the failure once, under its live id");

        harness.resume_agent().assert_saw_exactly(&["hi", "again"]);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn unknown_session_is_rejected_before_acceptance() {
    AcpTestHarness::run(|harness| async move {
        assert!(harness.prompt(&"missing".into(), "hi").await.is_err());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn acceptance_precedes_streaming_and_idle_completes_the_turn() {
    AcpTestHarness::run(|mut harness| async move {
        let release = Arc::new(Notify::new());
        let provider =
            FakeLlmProvider::new(vec![llm_response().text(&["hello"]).build()]).pause_turn_after(0, 1, release.clone());
        let id = harness.session("lifecycle", provider).insert().await;
        harness.client_cx.send_notification(CancelSessionNotification::new(id.clone())).unwrap();
        let response = harness.prompt(&id, "hi").await.unwrap();
        assert_eq!(serde_json::to_value(&response).unwrap(), serde_json::json!({"messageId": response.message_id}));
        let mut lifecycle = Vec::new();
        while lifecycle.len() < 2 {
            match harness.peer.next_session_notification().await.update {
                update if is_running(&update) => lifecycle.push("running"),
                SessionUpdate::UserMessage(message) => {
                    assert_eq!(message.message_id, response.message_id);
                    lifecycle.push("user_message");
                }
                SessionUpdate::AvailableCommandsUpdate(_) | SessionUpdate::ConfigOptionUpdate(_) => {}
                update => panic!("unexpected update before user acknowledgement: {update:?}"),
            }
        }
        assert_eq!(lifecycle, ["running", "user_message"]);
        release.notify_one();
        let mut streamed_message = None;
        loop {
            match harness.peer.next_session_notification().await.update {
                SessionUpdate::AgentMessageChunk(chunk) => {
                    assert!(matches!(chunk.content, ContentBlock::Text(text) if text.text == "hello"));
                    streamed_message = Some(chunk.message_id);
                }
                SessionUpdate::AgentMessage(message) => assert_eq!(Some(message.message_id), streamed_message),
                SessionUpdate::StateUpdate(StateUpdate::Idle(idle)) => {
                    assert!(streamed_message.is_some(), "streaming must precede idle");
                    assert_eq!(idle.stop_reason, Some(StopReason::EndTurn));
                    break;
                }
                _ => {}
            }
        }
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn mcp_status_is_reported_only_when_a_tool_refresh_changes_it() -> TestResult {
    AcpTestHarness::run(|mut harness| async move {
        let task = FakeBackgroundTask::new();
        let id = SessionId::new("mcp-status-refresh");
        harness.session(id, background_task_provider()).background_task(&task).insert().await;
        let initial = tasks_tool_count(&harness.next_mcp_server_statuses().await).expect("tasks server is connected");

        task.announce_unchanged_tools().await;
        task.add_tool("extra").await;

        assert_eq!(tasks_tool_count(&harness.next_mcp_server_statuses().await), Some(initial + 1));
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn background_task_outcome_turn_is_framed_by_running_and_idle() -> TestResult {
    AcpTestHarness::run(|mut harness| async move {
        let task = FakeBackgroundTask::new();
        let id = SessionId::new("task-outcome");
        harness.session(id.clone(), background_task_provider()).background_task(&task).insert().await;
        start_background_task(&mut harness, &id).await?;

        task.complete("task output");
        let updates = harness.updates_until(&id, |update| matches!(update, SessionUpdate::AgentMessage(_))).await;
        assert!(updates.iter().any(is_running), "task outcome turn must report running before replying: {updates:?}");
        harness.expect_idle(&id, StopReason::EndTurn).await;
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn prompt_during_background_task_outcome_turn_is_inserted_after_its_reply() -> TestResult {
    AcpTestHarness::run(|mut harness| async move {
        let task = FakeBackgroundTask::new();
        let release = Arc::new(Notify::new());
        let provider = background_task_provider().pause_turn_after(2, 1, release.clone());
        let id = SessionId::new("task-outcome-prompt");
        harness.session(id.clone(), provider).background_task(&task).insert().await;
        start_background_task(&mut harness, &id).await?;

        task.complete("task output");
        let updates = harness.updates_until(&id, |update| matches!(update, SessionUpdate::AgentMessageChunk(_))).await;
        assert!(updates.iter().any(is_running), "task outcome turn must report running before replying: {updates:?}");
        let mut delivered = harness.watch_agent_prompts();
        let prompt = harness.prompt(&id, "second");
        delivered.changed().await?;
        release.notify_one();
        let prompt = prompt.await?;

        let updates = harness.updates_until(&id, |update| is_agent_message(update, "prompt handled")).await;
        assert_inserted_within_turn_after(&updates, "task handled", &prompt.message_id);
        harness.expect_idle(&id, StopReason::EndTurn).await;
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn prompt_prepared_during_background_task_outcome_turn_is_inserted_after_its_reply() -> TestResult {
    AcpTestHarness::run(|mut harness| async move {
        let expansion = harness.pause_prompt_expansion();
        let task = FakeBackgroundTask::new();
        let release = Arc::new(Notify::new());
        let provider = background_task_provider().pause_turn_after(2, 1, release.clone());
        let id = SessionId::new("task-outcome-preparing");
        harness.session(id.clone(), provider).background_task(&task).insert().await;
        start_background_task(&mut harness, &id).await?;
        let prompt = harness.prompt(&id, "/plan");
        expansion.reached().await;

        task.complete("task output");
        let updates = harness.updates_until(&id, |update| matches!(update, SessionUpdate::AgentMessageChunk(_))).await;
        assert!(updates.iter().any(is_running), "task outcome turn must report running before replying: {updates:?}");
        let mut delivered = harness.watch_agent_prompts();
        expansion.open();
        delivered.changed().await?;
        release.notify_one();
        let prompt = prompt.await?;

        let updates = harness.updates_until(&id, |update| is_agent_message(update, "prompt handled")).await;
        assert_inserted_within_turn_after(&updates, "task handled", &prompt.message_id);
        harness.expect_idle(&id, StopReason::EndTurn).await;
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn prompt_sent_while_running_is_inserted_after_the_current_reply() -> TestResult {
    AcpTestHarness::run(|mut harness| async move {
        let id = SessionId::new("queued-prompt");
        let (second, updates) = queue_prompt_behind_running_reply(&mut harness, &id).await?;

        assert_inserted_within_turn_after(&updates, "first reply", &second.message_id);
        harness.expect_idle(&id, StopReason::EndTurn).await;
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn queued_prompt_is_resumed_where_it_was_inserted() -> TestResult {
    AcpTestHarness::run(|mut harness| async move {
        let id = SessionId::new("queued-prompt-resume");
        queue_prompt_behind_running_reply(&mut harness, &id).await?;
        harness.expect_idle(&id, StopReason::EndTurn).await;

        harness.client_cx.send_request(CloseSessionRequest::new(id.clone())).block_task().await?;
        harness.resume(&id).await;
        harness.prompt(&id, "third").await?;
        harness.expect_idle(&id, StopReason::EndTurn).await;

        harness.resume_agent().assert_saw_exactly(&["first", "first reply", "second", "second reply", "third"]);
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn prompts_sent_together_are_inserted_in_submission_order() -> TestResult {
    AcpTestHarness::run(|mut harness| async move {
        let expansion = harness.pause_prompt_expansion();
        let session = harness.switching().start().await;
        let id = session.session_id().clone();
        let slow = harness.prompt(&id, "/plan");
        expansion.reached().await;
        let fast = harness.prompt(&id, "right after");
        expansion.open();

        let slow = slow.await?;
        let fast = fast.await?;
        let updates = harness.updates_until(&id, |update| is_user_message(update, &fast.message_id)).await;
        assert!(
            updates.iter().any(|update| is_user_message(update, &slow.message_id)),
            "the slow prompt is inserted before the fast one: {updates:?}"
        );
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn cancel_rejects_a_prompt_queued_behind_the_running_reply() -> TestResult {
    AcpTestHarness::run(|mut harness| async move {
        let id = SessionId::new("cancelled-queue");
        let (_release, second) = queue_prompt_behind_paused_reply(&mut harness, &id, &[]).await?;
        harness.client_cx.send_notification(CancelSessionNotification::new(id.clone()))?;

        let error = second.await.expect_err("a discarded prompt is rejected");
        assert_eq!(error.code, ErrorCode::REQUEST_CANCELLED);
        let updates = harness.updates_until(&id, is_idle).await;
        assert!(
            !updates.iter().any(|update| matches!(update, SessionUpdate::UserMessage(_))),
            "a discarded prompt is never shown as inserted: {updates:?}"
        );
        assert_eq!(idle_stop_reason(&updates), Some(&StopReason::Cancelled));
        assert_eq!(stored_prompts(&harness, &id), ["first"]);
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn prompt_sent_after_cancel_starts_a_new_turn() -> TestResult {
    AcpTestHarness::run(|mut harness| async move {
        let id = SessionId::new("prompt-after-cancel");
        let (_release, second) = queue_prompt_behind_paused_reply(&mut harness, &id, &["third reply"]).await?;
        harness.client_cx.send_notification(CancelSessionNotification::new(id.clone()))?;
        let third = harness.prompt(&id, "third");

        let error = second.await.expect_err("a discarded prompt is rejected");
        assert_eq!(error.code, ErrorCode::REQUEST_CANCELLED);
        let third = third.await?;
        let updates = harness.updates_until(&id, |update| is_agent_message(update, "third reply")).await;
        assert!(updates.iter().any(|update| is_user_message(update, &third.message_id)), "{updates:?}");
        harness.expect_idle(&id, StopReason::EndTurn).await;
        Ok(())
    })
    .await
}

fn tasks_tool_count(statuses: &[McpServerStatusEntry]) -> Option<usize> {
    statuses.iter().find(|entry| entry.name == "tasks").and_then(|entry| match entry.status {
        McpServerStatus::Connected { tool_count } => Some(tool_count),
        _ => None,
    })
}

fn background_task_provider() -> FakeLlmProvider {
    FakeLlmProvider::new(vec![
        llm_response().tool_call("start-call", FakeBackgroundTask::TOOL, &["{}"]).build(),
        llm_response().text(&["started"]).build(),
        llm_response().text(&["task handled"]).build(),
        llm_response().text(&["prompt handled"]).build(),
    ])
}

async fn queue_prompt_behind_running_reply(
    harness: &mut AcpTestHarness,
    id: &SessionId,
) -> TestResult<(PromptResponse, Vec<SessionUpdate>)> {
    let (release, second) = queue_prompt_behind_paused_reply(harness, id, &["second reply"]).await?;
    release.notify_one();
    let second = second.await?;
    let updates = harness.updates_until(id, |update| is_agent_message(update, "second reply")).await;
    Ok((second, updates))
}

async fn queue_prompt_behind_paused_reply(
    harness: &mut AcpTestHarness,
    id: &SessionId,
    later_replies: &[&str],
) -> TestResult<(Arc<Notify>, impl Future<Output = Result<PromptResponse, agent_client_protocol::Error>> + use<>)> {
    let release = Arc::new(Notify::new());
    let mut turns = vec![llm_response().text(&["first", " reply"]).build()];
    turns.extend(later_replies.iter().map(|reply| llm_response().text(&[reply]).build()));
    let provider = FakeLlmProvider::new(turns).pause_turn_after(0, 1, release.clone());
    harness.session(id.clone(), provider).insert().await;
    harness.prompt(id, "first").await?;
    harness.updates_until(id, |update| matches!(update, SessionUpdate::AgentMessageChunk(_))).await;

    let mut delivered = harness.watch_agent_prompts();
    let second = harness.prompt(id, "second");
    delivered.changed().await?;
    Ok((release, second))
}

fn assert_inserted_within_turn_after(updates: &[SessionUpdate], reply: &str, prompt: &MessageId) {
    assert!(
        position(updates, |update| is_agent_message(update, reply)) < position(updates, |u| is_user_message(u, prompt)),
        "the prompt is inserted after the reply it queued behind: {updates:?}"
    );
    assert!(
        !updates.iter().any(|update| matches!(update, SessionUpdate::StateUpdate(_))),
        "the prompt joins the turn already running: {updates:?}"
    );
}

fn position(updates: &[SessionUpdate], predicate: impl Fn(&SessionUpdate) -> bool) -> usize {
    updates.iter().position(predicate).unwrap_or_else(|| panic!("expected a matching update in {updates:?}"))
}

fn message_updates(updates: Vec<SessionUpdate>) -> Vec<SessionUpdate> {
    updates
        .into_iter()
        .filter(|u| {
            matches!(
                u,
                SessionUpdate::UserMessage(_)
                    | SessionUpdate::AgentMessage(_)
                    | SessionUpdate::AgentThought(_)
                    | SessionUpdate::AgentMessageChunk(_)
                    | SessionUpdate::AgentThoughtChunk(_)
            )
        })
        .collect()
}

fn is_agent_message(update: &SessionUpdate, text: &str) -> bool {
    agent_message_matches(update, |message| message == text)
}

fn agent_message_contains(update: &SessionUpdate, text: &str) -> bool {
    agent_message_matches(update, |message| message.contains(text))
}

fn agent_message_matches(update: &SessionUpdate, matches_text: impl Fn(&str) -> bool) -> bool {
    matches!(update, SessionUpdate::AgentMessage(message) if message.content.value().into_iter().flatten().any(
        |block| matches!(block, ContentBlock::Text(block) if matches_text(&block.text)),
    ))
}

fn idle_stop_reason(updates: &[SessionUpdate]) -> Option<&StopReason> {
    let Some(SessionUpdate::StateUpdate(StateUpdate::Idle(idle))) = updates.last() else {
        panic!("expected the turn to end idle: {updates:?}");
    };
    idle.stop_reason.as_ref()
}

fn is_user_message(update: &SessionUpdate, id: &MessageId) -> bool {
    matches!(update, SessionUpdate::UserMessage(message) if message.message_id == *id)
}

async fn start_background_task(harness: &mut AcpTestHarness, id: &SessionId) -> TestResult {
    harness.prompt(id, "start a task").await?;
    harness.expect_idle(id, StopReason::EndTurn).await;
    Ok(())
}

async fn last_usage(harness: &mut AcpTestHarness, id: &SessionId) -> UsageUpdate {
    harness.prompt(id, "hi").await.unwrap();
    let updates = harness.updates_until(id, is_idle).await;
    let mut usage = updates.into_iter().filter_map(|update| match update {
        SessionUpdate::UsageUpdate(usage) => Some(usage),
        _ => None,
    });
    usage.next_back().expect("the turn reports its usage")
}

fn is_running(update: &SessionUpdate) -> bool {
    matches!(update, SessionUpdate::StateUpdate(StateUpdate::Running(_)))
}

fn is_idle(update: &SessionUpdate) -> bool {
    matches!(update, SessionUpdate::StateUpdate(StateUpdate::Idle(_)))
}

fn stored_prompts(harness: &AcpTestHarness, id: &SessionId) -> Vec<String> {
    harness
        .stored_events(id)
        .into_iter()
        .filter_map(|event| match event {
            SessionEvent::User(UserEvent::Message { content, .. }) => Some(llm::ContentBlock::join_text(&content)),
            _ => None,
        })
        .collect()
}

async fn error_message_ids(harness: &mut AcpTestHarness, id: &SessionId) -> Vec<MessageId> {
    let updates = harness.updates_until(id, is_idle).await;
    updates
        .into_iter()
        .filter(|update| agent_message_contains(update, "provider failed"))
        .filter_map(|update| match update {
            SessionUpdate::AgentMessage(message) => Some(message.message_id),
            _ => None,
        })
        .collect()
}

fn failing_provider() -> FakeLlmProvider {
    FakeLlmProvider::new(vec![vec![LlmResponse::Error { message: "provider failed".into() }]])
}
