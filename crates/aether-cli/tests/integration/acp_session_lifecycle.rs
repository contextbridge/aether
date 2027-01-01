use aether_cli::acp::testing::AcpTestHarness;
use agent_client_protocol::Error;
use agent_client_protocol::schema::MaybeUndefined;
use agent_client_protocol::v2::schema::{
    AbsolutePath, CloseSessionRequest, CloseSessionResponse, ContentBlock, ListSessionsRequest, ListSessionsResponse,
    NewSessionRequest, ResumeSessionRequest, SessionUpdate, StateUpdate, StopReason, ToolCallStatus, ToolKind,
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use llm::testing::{FakeLlmProvider, llm_response};
use mcp_utils::gateway::ServerSpec;
use mcp_utils::testing::{FakeMcpServer, FakeTool, FakeToolResponse};
use mcp_utils::tool_kind::tool_kind_meta;
use serde_json::json;
use std::fmt::Debug;
use std::future::Future;
use std::sync::Arc;
use tokio::sync::Notify;

#[tokio::test(flavor = "current_thread")]
async fn list_sessions_paginates_sorted_results() {
    AcpTestHarness::run(|harness| async move {
        for index in 0..51 {
            harness
                .transcript(&format!("session-{index:02}"))
                .created_at(&format!("2026-05-{:02}T00:00:00Z", index + 1))
                .save();
        }

        let first = list(&harness, ListSessionsRequest::new()).await;
        assert_eq!(first.sessions.len(), 50);
        assert_eq!(first.sessions[0].session_id.0.as_ref(), "session-50");
        let cursor = first.next_cursor.expect("first page has a cursor");

        let second = list(&harness, ListSessionsRequest::new().cursor(cursor)).await;
        assert_eq!(second.sessions.len(), 1);
        assert_eq!(second.sessions[0].session_id.0.as_ref(), "session-00");
        assert!(second.next_cursor.is_none());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn malformed_and_stale_list_cursors_are_rejected() {
    AcpTestHarness::run(|harness| async move {
        let malformed =
            harness.client_cx.send_request(ListSessionsRequest::new().cursor("not-base64")).block_task().await;
        assert!(malformed.is_err());

        harness.transcript("present").save();
        let stale = URL_SAFE_NO_PAD.encode(
            serde_json::json!({
                "created_at": "2026-05-01T00:00:00Z",
                "session_id": "deleted"
            })
            .to_string(),
        );
        let result = harness.client_cx.send_request(ListSessionsRequest::new().cursor(stale)).block_task().await;
        assert!(result.is_err());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn terminal_list_cursor_returns_an_empty_page() {
    AcpTestHarness::run(|harness| async move {
        harness.transcript("last").save();
        let cursor = URL_SAFE_NO_PAD.encode(
            serde_json::json!({
                "created_at": "2026-05-01T00:00:00Z",
                "session_id": "last"
            })
            .to_string(),
        );
        let response = list(&harness, ListSessionsRequest::new().cursor(cursor)).await;
        assert_eq!(response.sessions.len(), 0);
        assert!(response.next_cursor.is_none());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn close_removes_idle_session_but_preserves_persisted_log() {
    AcpTestHarness::run(|harness| async move {
        let id = harness.transcript("idle").prompt("persisted prompt").save();
        harness.resume(&id).await;
        let events = harness.stored_events(&id);
        close(&harness, CloseSessionRequest::new(id.clone())).await.expect("close succeeds");

        let stored = list(&harness, ListSessionsRequest::new()).await;
        assert_eq!(stored.sessions.len(), 1);
        assert_eq!(stored.sessions[0].session_id, id);
        assert_eq!(harness.stored_events(&id), events);
        let prompt = harness.prompt(&id, "after close").await;
        assert!(prompt.is_err(), "a closed session must no longer accept prompts");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn close_cancels_prompt_before_returning() {
    AcpTestHarness::run(|mut harness| async move {
        let release = Arc::new(Notify::new());
        let llm =
            FakeLlmProvider::new(vec![llm_response().text(&["hello"]).build()]).pause_turn_after(0, 1, release.clone());
        let session_id = harness.session("prompting-session", llm).insert().await;

        harness.prompt(&session_id, "hi").await.expect("prompt accepted");
        loop {
            let notification = harness.peer.next_session_notification().await;
            if let SessionUpdate::AgentMessageChunk(chunk) = notification.update
                && let ContentBlock::Text(text) = chunk.content
                && text.text.contains("hello")
            {
                break;
            }
        }
        close(&harness, CloseSessionRequest::new(session_id.clone())).await.expect("close succeeds");
        harness.expect_idle(&session_id, StopReason::Cancelled).await;
        drop(release);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn mcp_tool_kind_is_reported_live_and_replayed_without_the_server() {
    AcpTestHarness::run(|mut harness| async move {
        let provider = FakeLlmProvider::new(vec![
            llm_response().tool_call("probe-call", "custom__probe", &["{}"]).build(),
            llm_response().text(&["done"]).build(),
        ]);
        let tool = FakeTool::new("probe").meta(tool_kind_meta(ToolKind::Search)).responds(FakeToolResponse::text("ok"));
        let server = ServerSpec::in_process("custom", FakeMcpServer::new().with_tool(tool));
        let id = harness.session("tool-kinds", provider).mcp_server(server).insert().await;

        harness.prompt(&id, "try the tool").await.expect("prompt accepted");
        let live = harness
            .updates_until(&id, |update| matches!(update, SessionUpdate::StateUpdate(StateUpdate::Idle(_))))
            .await;
        assert_eq!(first_tool_kind(&live), Some(&ToolKind::Search));

        close(&harness, CloseSessionRequest::new(id.clone())).await.expect("close original runtime");
        harness.resume_with_replay(&id).await;
        let replay = harness.updates_until(&id, |update| matches!(update, SessionUpdate::AgentMessage(_))).await;
        assert_eq!(first_tool_kind(&replay), Some(&ToolKind::Search));
        harness.shutdown().await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn resume_replays_persisted_transcript_over_the_server_connection() {
    AcpTestHarness::run(|mut harness| async move {
        let session_id = "replay-session";
        let arguments = json!({ "command": "python3 - <<'PY'\nprint('hi')\nPY" });
        let id = harness
            .transcript(session_id)
            .prompt("prior user")
            .tool("bash", "coding__bash", &arguments.to_string(), "hi")
            .reply("prior assistant")
            .save();
        harness.resume_with_replay(&id).await;

        let SessionUpdate::UserMessage(user) = next_history(&mut harness).await else { panic!("user history first") };
        assert!(matches!(&user.content.value().unwrap()[0], ContentBlock::Text(text) if text.text == "prior user"));
        let SessionUpdate::ToolCallUpdate(mut tool) = next_history(&mut harness).await else {
            panic!("tool call next")
        };
        let SessionUpdate::ToolCallUpdate(result) = next_history(&mut harness).await else {
            panic!("tool result next")
        };
        tool.apply_update(result);
        assert_eq!(tool.raw_input, MaybeUndefined::Value(arguments), "the resumed tool keeps its complete input");
        assert_eq!(tool.title.value().map(String::as_str), Some("Bash"));
        assert_eq!(tool.status, MaybeUndefined::Value(ToolCallStatus::Completed));
        assert!(tool.kind.is_undefined(), "a stored call without kind has the client default");
        let SessionUpdate::AgentMessage(agent) = next_history(&mut harness).await else { panic!("agent history last") };
        assert!(
            matches!(&agent.content.value().unwrap()[0], ContentBlock::Text(text) if text.text == "prior assistant")
        );
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn resume_restores_transcript_without_replay_and_replaces_active_session() {
    AcpTestHarness::run(|mut harness| async move {
        let active = harness.switching().start().await;
        let session_id = harness.transcript("different-saved-session").prompt("prior user").reply("prior assistant").save();
        harness.expect_available_commands(&["plan"], &[]).await;
        harness.resume(&session_id).await;

        let prompt = harness.prompt(&session_id, "next prompt").await.expect("prompt on resumed session succeeds");
        loop {
            let notification = harness.peer.next_session_notification().await;
            match notification.update {
                SessionUpdate::UserMessage(message) => {
                    assert_eq!(message.message_id, prompt.message_id);
                    assert!(matches!(&message.content.value().unwrap()[0], ContentBlock::Text(text) if text.text == "next prompt"));
                    break;
                }
                SessionUpdate::AgentMessage(_) => panic!("plain resume replayed history"),
                _ => {}
            }
        }
        harness.expect_idle(&session_id, StopReason::EndTurn).await;
        harness.resume_agent().assert_saw(&["prior user", "prior assistant", "next prompt"]);
        active.planner().assert_never_ran();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn commands_are_advertised_while_another_mcp_server_is_still_connecting() {
    AcpTestHarness::run(|mut harness| async move {
        harness.add_stalled_mcp_server();
        let session = harness.switching().start().await;

        let advertises_plan = |update: &SessionUpdate| {
            matches!(update, SessionUpdate::AvailableCommandsUpdate(commands)
                if commands.available_commands.iter().any(|command| command.name() == "plan"))
        };
        harness.updates_until(session.session_id(), advertises_plan).await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn resume_and_close_reject_unknown_sessions() {
    AcpTestHarness::run(|harness| async move {
        let resume = harness
            .client_cx
            .send_request(ResumeSessionRequest::new("missing", AbsolutePath::new("/tmp")))
            .block_task()
            .await;
        assert!(resume.is_err());

        let close = close(&harness, CloseSessionRequest::new("missing")).await;
        assert!(close.is_err());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn disconnect_during_startup_leaves_no_detached_runtime() {
    AcpTestHarness::run(|mut harness| async move {
        harness.transcript("active").save();
        let mut pending = harness.pause_next_runtime();
        let resume =
            harness.client_cx.send_request(ResumeSessionRequest::new("active", AbsolutePath::new("/tmp"))).block_task();
        pending.wait_until_started().await;
        {
            let disconnect = harness.disconnect();
            tokio::pin!(disconnect);
            assert!(futures::poll!(&mut disconnect).is_pending());
            assert!(resume.await.is_err());
            disconnect.await;
        }
        assert_eq!(harness.live_runtime_count(), 0);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn concurrent_new_sessions_leave_one_live_session() {
    AcpTestHarness::run(|harness| async move {
        let new_session =
            || harness.client_cx.send_request(NewSessionRequest::new(AbsolutePath::new("/tmp"))).block_task();

        let results = start_twice_concurrently(&harness, new_session).await;

        assert!(results.iter().all(Result::is_ok), "{results:?}");
        assert_eq!(harness.live_runtime_count(), 1);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn new_session_startup_failure_reports_its_cause() {
    AcpTestHarness::run(|harness| async move {
        let mut startup = harness.pause_next_runtime();
        let new_session =
            harness.client_cx.send_request(NewSessionRequest::new(AbsolutePath::new("/tmp"))).block_task();
        startup.wait_until_started().await;
        startup.finish(false);

        let error = new_session.await.expect_err("startup failure rejects the session");
        let data = error.data.expect("error carries the startup failure").to_string();
        assert!(data.contains("injected startup failure"), "{data}");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn concurrent_resumes_of_one_session_share_one_actor() {
    AcpTestHarness::run(|harness| async move {
        harness.transcript("stored").save();
        let resume = || {
            harness.client_cx.send_request(ResumeSessionRequest::new("stored", AbsolutePath::new("/tmp"))).block_task()
        };

        let results = start_twice_concurrently(&harness, resume).await;

        assert!(results.iter().all(Result::is_ok), "{results:?}");
        assert_eq!(harness.live_runtime_count(), 1);
    })
    .await;
}

async fn start_twice_concurrently<T: Debug, U: Future<Output = Result<T, Error>>>(
    harness: &AcpTestHarness,
    start: impl Fn() -> U,
) -> [Result<T, Error>; 2] {
    let mut startup = harness.pause_next_runtime();
    let first = start();
    startup.wait_until_started().await;
    let second = start();
    let _ = list(harness, ListSessionsRequest::new()).await;
    startup.finish(true);
    let (first, second) = tokio::join!(first, second);
    [first, second]
}

fn first_tool_kind(updates: &[SessionUpdate]) -> Option<&ToolKind> {
    updates
        .iter()
        .find_map(|update| match update {
            SessionUpdate::ToolCallUpdate(tool) => Some(tool),
            _ => None,
        })
        .expect("expected a tool call update")
        .kind
        .value()
}

async fn next_history(harness: &mut AcpTestHarness) -> SessionUpdate {
    loop {
        let update = harness.peer.next_session_notification().await.update;
        if matches!(
            update,
            SessionUpdate::UserMessage(_) | SessionUpdate::AgentMessage(_) | SessionUpdate::ToolCallUpdate(_)
        ) {
            return update;
        }
    }
}

async fn list(harness: &AcpTestHarness, request: ListSessionsRequest) -> ListSessionsResponse {
    harness.client_cx.send_request(request).block_task().await.expect("list succeeds")
}

async fn close(harness: &AcpTestHarness, request: CloseSessionRequest) -> Result<CloseSessionResponse, Error> {
    harness.client_cx.send_request(request).block_task().await
}
