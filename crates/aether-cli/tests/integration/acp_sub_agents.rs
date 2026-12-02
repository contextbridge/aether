use aether_cli::acp::testing::{AcpTestHarness, FakeSubAgents};
use aether_core::events::{AgentEvent, StreamState, SubAgentProgressPayload, ToolEvent, TurnEvent, TurnOutcome};
use agent_client_protocol::schema::MaybeUndefined;
use agent_client_protocol::v2::schema::{
    self as acp, CancelSessionNotification, SessionId, SessionUpdate, StateUpdate, UpdateSessionNotification,
};
use foxfire_acp::testing::{
    announced, idle_notification, idle_state, running_notification, running_state, session_reference,
};
use llm::ToolCallRequest;
use llm::testing::{FakeLlmProvider, llm_response};

#[tokio::test(flavor = "current_thread")]
async fn sub_agents_are_announced_on_their_parent_and_report_on_their_own_session() {
    let notifications = spawn_sub_agents([
        sub_agent(started("Find the bug")),
        sub_agent(AgentEvent::text("reply", "Found it", StreamState::Complete)),
        sub_agent(AgentEvent::turn_ended(TurnOutcome::Completed)),
    ])
    .await;

    let reply = acp::AgentMessage::new("reply").content(vec!["Found it".into()]);
    let mut expected = spawned("parent", "spawn-call", "child", "Find the bug").to_vec();
    expected.extend([
        UpdateSessionNotification::new("child", SessionUpdate::AgentMessage(reply)),
        announced("parent", worker("child").state(idle_state(acp::StopReason::EndTurn))),
        idle_notification("child", Some(acp::StopReason::EndTurn)),
    ]);
    assert_eq!(notifications, expected);
}

#[tokio::test(flavor = "current_thread")]
async fn a_failed_sub_agent_goes_idle_with_an_error() {
    let failed = TurnOutcome::Failed { message_id: "m".into(), error: "boom".into() };

    let notifications = spawn_sub_agents([sub_agent(AgentEvent::turn_ended(failed))]).await;

    let error = acp::StopReason::Error(acp::ErrorStopReason::new().error(acp::Error::internal_error().data("boom")));
    let message = acp::AgentMessage::new("m").content(vec!["Error: boom".into()]);
    assert_eq!(
        notifications,
        [
            UpdateSessionNotification::new("child", SessionUpdate::AgentMessage(message)),
            announced("parent", worker("child").state(idle_state(error.clone()))),
            idle_notification("child", Some(error)),
        ]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn sub_agent_tool_calls_report_on_the_sub_agent_session() {
    let call = ToolCallRequest { id: "grep-call".into(), name: "coding__grep".into(), arguments: "{}".into() };

    let notifications =
        spawn_sub_agents([sub_agent(AgentEvent::Tool(ToolEvent::Call { request: call, kind: None }))]).await;

    let tool_calls: Vec<_> = notifications
        .iter()
        .filter_map(|notification| match &notification.update {
            SessionUpdate::ToolCallUpdate(update) => {
                Some((notification.session_id.0.as_ref(), update.tool_call_id.0.as_ref()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(tool_calls, [("child", "grep-call")]);
}

#[tokio::test(flavor = "current_thread")]
async fn nested_sub_agents_are_announced_on_the_sub_agent_that_spawned_them() {
    let grandchild = SubAgentProgressPayload {
        session_id: "grandchild".into(),
        agent_name: "worker".into(),
        event: started("Dig deeper"),
    };
    let nested = AgentEvent::Tool(ToolEvent::SubAgentProgress {
        request: ToolCallRequest { id: "child-spawn".into(), name: FakeSubAgents::TOOL.into(), arguments: "{}".into() },
        payload: Box::new(grandchild),
    });

    let notifications = spawn_sub_agents([sub_agent(nested)]).await;

    assert_eq!(notifications, spawned("child", "child-spawn", "grandchild", "Dig deeper"));
}

#[tokio::test(flavor = "current_thread")]
async fn replaying_a_session_restores_its_sub_agents_from_the_log() {
    let sub_agents = FakeSubAgents::new([
        sub_agent(started("Find the bug")),
        sub_agent(AgentEvent::text("reply", "Fou", StreamState::Partial)),
        sub_agent(AgentEvent::text("reply", "Found it", StreamState::Complete)),
        sub_agent(AgentEvent::turn_ended(TurnOutcome::Completed)),
    ]);

    let (live, replayed) = AcpTestHarness::run(|mut harness| async move {
        let parent = delegate(&mut harness, &sub_agents).await;
        let live = sub_agent_notifications(&mut harness, &parent).await;
        harness.resume_with_replay(&parent).await;
        (live, sub_agent_notifications(&mut harness, &parent).await)
    })
    .await;

    let not_cancellable = |mut notification: UpdateSessionNotification| {
        if let SessionUpdate::SubagentUpdate(update) = &mut notification.update {
            update.capabilities = MaybeUndefined::Undefined;
        }
        notification
    };
    let streamed =
        |notification: &UpdateSessionNotification| matches!(notification.update, SessionUpdate::AgentMessageChunk(_));
    let expected: Vec<_> =
        live.into_iter().filter(|notification| !streamed(notification)).map(not_cancellable).collect();
    assert_eq!(replayed, expected, "a replayed sub-agent is no longer live, so it cannot be cancelled");
}

#[tokio::test(flavor = "current_thread")]
async fn cancelling_a_sub_agent_session_cancels_the_live_sub_agent() {
    AcpTestHarness::run(|harness| async move {
        let sub_agent = harness.start_sub_agent();

        harness.client_cx.send_notification(CancelSessionNotification::new(sub_agent.id())).unwrap();

        sub_agent.cancelled().await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn completed_spawn_calls_keep_their_child_references_live_and_on_replay() {
    AcpTestHarness::run(|mut harness| async move {
        let children =
            FakeSubAgents::new([sub_agent(started("Look")), sub_agent(AgentEvent::turn_ended(TurnOutcome::Completed))]);
        let parent = delegate(&mut harness, &children).await;
        for replay in [false, true] {
            if replay {
                harness.resume_with_replay(&parent).await;
            }
            let updates =
                harness.updates_until(&parent, |u| matches!(u, SessionUpdate::StateUpdate(StateUpdate::Idle(_)))).await;
            let mut call = acp::ToolCallUpdate::new("spawn-call");
            for update in updates {
                match update {
                    SessionUpdate::ToolCallUpdate(patch) if patch.tool_call_id == call.tool_call_id => {
                        call.apply_update(patch);
                    }
                    SessionUpdate::ToolCallContentChunk(chunk) if chunk.tool_call_id == call.tool_call_id => {
                        let mut content = call.content.value().cloned().unwrap_or_default();
                        content.push(chunk.content);
                        call = call.content(content);
                    }
                    _ => {}
                }
            }
            assert_eq!(call.status.value(), Some(&acp::ToolCallStatus::Completed));
            assert!(
                call.content.value().unwrap().contains(&acp::SessionReference::new("child").into()),
                "missing child in {call:?}"
            );
        }
    })
    .await;
}

async fn spawn_sub_agents(
    progress: impl IntoIterator<Item = SubAgentProgressPayload>,
) -> Vec<UpdateSessionNotification> {
    let sub_agents = FakeSubAgents::new(progress);
    AcpTestHarness::run(|mut harness| async move {
        let parent = delegate(&mut harness, &sub_agents).await;
        sub_agent_notifications(&mut harness, &parent).await
    })
    .await
}

async fn delegate(harness: &mut AcpTestHarness, sub_agents: &FakeSubAgents) -> SessionId {
    let provider = FakeLlmProvider::new(vec![
        llm_response().tool_call("spawn-call", FakeSubAgents::TOOL, &["{}"]).build(),
        llm_response().text(&["done"]).build(),
    ]);
    let parent = harness.session("parent", provider).sub_agents(sub_agents).insert().await;
    harness.prompt(&parent, "delegate").await.expect("the prompt is accepted");
    parent
}

async fn sub_agent_notifications(harness: &mut AcpTestHarness, parent: &SessionId) -> Vec<UpdateSessionNotification> {
    let mut notifications = Vec::new();
    loop {
        let notification = harness.peer.next_session_notification().await;
        let on_parent = notification.session_id == *parent;
        if on_parent && matches!(notification.update, SessionUpdate::StateUpdate(StateUpdate::Idle(_))) {
            return notifications;
        }
        let announces_sub_agent = matches!(
            &notification.update,
            SessionUpdate::SubagentUpdate(_)
                | SessionUpdate::ToolCallContentChunk(acp::ToolCallContentChunk {
                    content: acp::ToolCallContent::Session(_),
                    ..
                })
        );
        if !on_parent || announces_sub_agent {
            notifications.push(notification);
        }
    }
}

fn sub_agent(event: AgentEvent) -> SubAgentProgressPayload {
    SubAgentProgressPayload { session_id: "child".into(), agent_name: "worker".into(), event }
}

fn started(task: &str) -> AgentEvent {
    AgentEvent::Turn(TurnEvent::Started { content: vec![llm::ContentBlock::text(task)] })
}

fn worker(session: &str) -> acp::SubagentUpdate {
    acp::SubagentUpdate::new(session).title("worker")
}

fn spawned(parent: &str, tool_call_id: &str, child: &str, task: &str) -> [UpdateSessionNotification; 4] {
    let cancellable = acp::SubagentSessionCapabilities::new().cancel(acp::SessionCancelCapabilities::new());
    let message = acp::SessionMessage::new("task")
        .sender_session_id(SessionId::new(parent))
        .recipient_session_id(SessionId::new(child))
        .content(vec![task.into()]);
    [
        announced(parent, worker(child).capabilities(cancellable).state(running_state())),
        running_notification(child),
        session_reference(parent, tool_call_id, child),
        UpdateSessionNotification::new(child, SessionUpdate::SessionMessage(message)),
    ]
}
