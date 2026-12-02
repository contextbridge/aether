use super::content::map_user_content_block;
use crate::acp::session::actor::SessionIo;
use aether_core::events::{
    AgentEvent, CompactionOutcome, ContextEvent, MessageEvent, ModelEvent, SubAgentProgressPayload, ToolEvent,
    TurnEvent, TurnOutcome, humanize_tool_name,
};
use agent_client_protocol::schema::MaybeUndefined;
use agent_client_protocol::v2::schema::{
    self as acp, ContentBlock, ContentChunk, IdleStateUpdate, MessageId, PlanEntry, PlanEntryPriority, PlanEntryStatus,
    RunningStateUpdate, SessionUpdate, StateUpdate, ToolCallContent, ToolCallStatus, ToolCallUpdate, ToolKind,
    UsageUpdate,
};
use foxfire_acp::aether::ContextClearedParams;
use foxfire_acp::display_meta::{PlanMetaStatus, ToolResultMeta};
use llm::{ToolCallError, ToolCallRequest, ToolCallResult};
use std::collections::HashMap;

const SUB_AGENT_TASK_MESSAGE_ID: &str = "task";

/// Retains child links when subsequent tool content snapshots replace the streamed reference.
#[derive(Default)]
pub(crate) struct EventProjection {
    children: HashMap<(acp::SessionId, acp::ToolCallId), Vec<acp::SessionId>>,
}

impl EventProjection {
    /// Sends updates in delivery order.
    pub(crate) fn project(&mut self, msg: &AgentEvent, mode: NotificationMode, io: &SessionIo) {
        if let Some(mut update) = map_agent_event_to_notification(msg, mode) {
            if let SessionUpdate::ToolCallUpdate(tool) = &mut update
                && let MaybeUndefined::Value(content) = &mut tool.content
                && let Some(children) = self.children.get(&(io.session_id().clone(), tool.tool_call_id.clone()))
            {
                content.extend(children.iter().cloned().map(|id| acp::SessionReference::new(id).into()));
            }
            io.send_update(update);
        }
        if let AgentEvent::Tool(ToolEvent::Result { result_meta, .. }) = msg
            && let Some(update) = try_extract_plan_notification(result_meta.as_ref())
        {
            io.send_update(update);
        }
        match (msg, mode) {
            (AgentEvent::Tool(ToolEvent::SubAgentProgress { request, payload }), _) => {
                self.project_sub_agent_event(request, payload, mode, io);
            }
            (AgentEvent::Context(ContextEvent::Cleared), NotificationMode::Live) => {
                io.send(ContextClearedParams { session_id: io.session_id().clone() });
            }
            _ => {}
        }
    }

    fn project_sub_agent_event(
        &mut self,
        request: &ToolCallRequest,
        payload: &SubAgentProgressPayload,
        mode: NotificationMode,
        parent: &SessionIo,
    ) {
        let child = parent.for_session(payload.session_id.as_str().into());
        match &payload.event {
            AgentEvent::Turn(TurnEvent::Started { content }) => {
                let cancellable = acp::SubagentSessionCapabilities::new().cancel(acp::SessionCancelCapabilities::new());
                let announcement = match mode {
                    NotificationMode::Live => sub_agent_announcement(payload).capabilities(cancellable),
                    NotificationMode::Replay => sub_agent_announcement(payload),
                };
                report_sub_agent_state(announcement, StateUpdate::Running(RunningStateUpdate::new()), parent, &child);
                let children =
                    self.children.entry((parent.session_id().clone(), request.id.as_str().into())).or_default();
                if !children.contains(child.session_id()) {
                    children.push(child.session_id().clone());
                    parent.send_update(SessionUpdate::ToolCallContentChunk(acp::ToolCallContentChunk::new(
                        request.id.clone(),
                        acp::SessionReference::new(child.session_id().clone()),
                    )));
                }
                child.send_update(SessionUpdate::SessionMessage(
                    acp::SessionMessage::new(SUB_AGENT_TASK_MESSAGE_ID)
                        .sender_session_id(parent.session_id().clone())
                        .recipient_session_id(child.session_id().clone())
                        .content(content.iter().map(map_user_content_block).collect::<Vec<_>>()),
                ));
            }
            AgentEvent::Turn(TurnEvent::Ended { outcome }) => {
                self.project(&payload.event, mode, &child);
                let idle = StateUpdate::Idle(IdleStateUpdate::new().stop_reason(stop_reason(outcome)));
                report_sub_agent_state(sub_agent_announcement(payload), idle, parent, &child);
            }
            event => self.project(event, mode, &child),
        }
    }
}

pub(crate) fn stop_reason(outcome: &TurnOutcome) -> acp::StopReason {
    match outcome {
        TurnOutcome::Completed => acp::StopReason::EndTurn,
        TurnOutcome::Failed { error, .. } => {
            acp::ErrorStopReason::new().error(acp::Error::internal_error().data(error.clone())).into()
        }
        TurnOutcome::Cancelled => acp::StopReason::Cancelled,
    }
}

/// Replace the session's itemized plan with the tool result's plan snapshot.
pub(crate) fn try_extract_plan_notification(result_meta: Option<&ToolResultMeta>) -> Option<SessionUpdate> {
    let plan_meta = result_meta?.plan.as_ref()?;
    let entries = plan_meta
        .entries
        .iter()
        .map(|e| PlanEntry::new(e.content.clone(), PlanEntryPriority::Medium, plan_status_to_acp(e.status)))
        .collect();
    Some(SessionUpdate::PlanUpdate(acp::PlanUpdate::new(acp::PlanUpdateContent::items("aether-plan", entries))))
}

#[derive(Clone, Copy)]
pub(crate) enum NotificationMode {
    Live,
    Replay,
}

pub(crate) fn map_agent_event_to_notification(msg: &AgentEvent, mode: NotificationMode) -> Option<SessionUpdate> {
    match msg {
        AgentEvent::Context(ContextEvent::UsageUpdated { usage, estimated_usd }) => {
            map_context_usage_to_notification(usage, *estimated_usd)
        }

        AgentEvent::Message(MessageEvent::Text { message_id, chunk, is_complete }) => {
            map_message_to_notification(MessageKind::Text, message_id, chunk, *is_complete, mode)
        }

        AgentEvent::Message(MessageEvent::Thought { message_id, chunk, is_complete }) => {
            map_message_to_notification(MessageKind::Thought, message_id, chunk, *is_complete, mode)
        }

        AgentEvent::Tool(ToolEvent::InputStarted { id, name, kind }) => {
            Some(SessionUpdate::ToolCallUpdate(tool_call_upsert(id, name, kind.as_ref())))
        }

        AgentEvent::Tool(ToolEvent::Call { request, kind }) => {
            Some(map_tool_call_to_notification(request, kind.as_ref()))
        }

        AgentEvent::Tool(
            ToolEvent::Result { result, result_meta, .. } | ToolEvent::TaskCompleted { result, result_meta, .. },
        ) => Some(map_tool_result_to_notification(result, result_meta.as_ref())),

        AgentEvent::Tool(ToolEvent::Error { error, .. } | ToolEvent::TaskFailed { error, .. }) => {
            Some(map_tool_error_to_notification(error))
        }

        AgentEvent::Tool(ToolEvent::TaskCreated { request, status_message, .. }) => {
            Some(SessionUpdate::ToolCallUpdate(
                ToolCallUpdate::new(request.id.clone())
                    .status(ToolCallStatus::Pending)
                    .title(status_message.as_deref().unwrap_or("Background task")),
            ))
        }

        AgentEvent::Tool(ToolEvent::TaskCancelled { request, .. }) => Some(SessionUpdate::ToolCallUpdate(
            ToolCallUpdate::new(request.id.clone())
                .status(ToolCallStatus::Cancelled)
                .content(vec!["The background task was cancelled and will not produce a result.".into()]),
        )),

        AgentEvent::Tool(ToolEvent::TaskStatus { request, status, status_message, .. }) => {
            Some(SessionUpdate::ToolCallUpdate(
                ToolCallUpdate::new(request.id.clone())
                    .status(task_status_to_acp(status))
                    .title(status_message.as_deref().unwrap_or(status)),
            ))
        }

        AgentEvent::Tool(ToolEvent::Progress { request, progress, total, message }) => {
            Some(map_tool_progress_to_notification(request, *progress, *total, message.as_deref()))
        }

        AgentEvent::Tool(ToolEvent::DisplayUpdate { request, meta }) => {
            Some(map_display_update_to_notification(request, meta))
        }

        AgentEvent::Context(ContextEvent::CompactionStarted { compaction_id, .. }) => {
            Some(SessionUpdate::CompactionUpdate(
                acp::CompactionUpdate::new(compaction_id.as_str()).status(acp::CompactionStatus::InProgress),
            ))
        }
        AgentEvent::Context(ContextEvent::CompactionResult { compaction_id, summary, .. }) => {
            Some(SessionUpdate::CompactionUpdate(
                acp::CompactionUpdate::new(compaction_id.as_str())
                    .status(acp::CompactionStatus::Completed)
                    .summary(vec![ContentBlock::from(summary.clone())]),
            ))
        }
        AgentEvent::Context(ContextEvent::CompactionEnded { compaction_id, outcome }) => match outcome {
            CompactionOutcome::Completed => None,
            CompactionOutcome::Failed { error } => Some(SessionUpdate::CompactionUpdate(
                acp::CompactionUpdate::new(compaction_id.as_str())
                    .status(acp::CompactionStatus::Failed)
                    .error(error.clone()),
            )),
            CompactionOutcome::Cancelled => Some(SessionUpdate::CompactionUpdate(
                acp::CompactionUpdate::new(compaction_id.as_str()).status(acp::CompactionStatus::Cancelled),
            )),
        },
        AgentEvent::Turn(TurnEvent::Ended { outcome: TurnOutcome::Failed { message_id, error } }) => {
            Some(SessionUpdate::AgentMessage(
                acp::AgentMessage::new(MessageId::new(message_id.as_str()))
                    .content(vec![ContentBlock::from(format!("Error: {error}"))]),
            ))
        }
        AgentEvent::Context(ContextEvent::Cleared | ContextEvent::ReplyRecorded { .. })
        | AgentEvent::Turn(
            TurnEvent::Started { .. }
            | TurnEvent::UserMessageInserted { .. }
            | TurnEvent::UserMessageDiscarded { .. }
            | TurnEvent::Ended { outcome: TurnOutcome::Completed | TurnOutcome::Cancelled }
            | TurnEvent::RetryScheduled { .. }
            | TurnEvent::LlmCallStarted { .. }
            | TurnEvent::LlmCallEnded { .. }
            | TurnEvent::AutoContinue { .. },
        )
        | AgentEvent::Tool(
            ToolEvent::InputDelta { .. } | ToolEvent::DefinitionsUpdated { .. } | ToolEvent::SubAgentProgress { .. },
        )
        | AgentEvent::Model(ModelEvent::Switched { .. })
        | AgentEvent::SessionUsage(_) => None,
    }
}

fn task_status_to_acp(status: &str) -> ToolCallStatus {
    match status {
        "working" => ToolCallStatus::InProgress,
        "completed" => ToolCallStatus::Completed,
        "failed" => ToolCallStatus::Failed,
        "cancelled" => ToolCallStatus::Cancelled,
        _ => ToolCallStatus::Pending,
    }
}

/// Convert internal plan status to ACP protocol status.
fn plan_status_to_acp(status: PlanMetaStatus) -> PlanEntryStatus {
    match status {
        PlanMetaStatus::InProgress => PlanEntryStatus::InProgress,
        PlanMetaStatus::Completed => PlanEntryStatus::Completed,
        PlanMetaStatus::Pending => PlanEntryStatus::Pending,
        PlanMetaStatus::Cancelled => PlanEntryStatus::Cancelled,
    }
}

#[derive(Clone, Copy)]
enum MessageKind {
    Text,
    Thought,
}

fn map_message_to_notification(
    kind: MessageKind,
    message_id: &llm::MessageId,
    chunk: &str,
    is_complete: bool,
    mode: NotificationMode,
) -> Option<SessionUpdate> {
    if matches!(mode, NotificationMode::Replay) && !is_complete {
        return None;
    }
    let content = ContentBlock::from(chunk);
    let update = match (kind, is_complete) {
        (MessageKind::Text, false) => {
            SessionUpdate::AgentMessageChunk(ContentChunk::new(content, MessageId::new(message_id.as_str())))
        }
        (MessageKind::Text, true) => SessionUpdate::AgentMessage(
            acp::AgentMessage::new(MessageId::new(message_id.as_str())).content(vec![content]),
        ),
        (MessageKind::Thought, false) => {
            SessionUpdate::AgentThoughtChunk(ContentChunk::new(content, thought_message_id(message_id)))
        }
        (MessageKind::Thought, true) => {
            SessionUpdate::AgentThought(acp::AgentThought::new(thought_message_id(message_id)).content(vec![content]))
        }
    };
    Some(update)
}

fn thought_message_id(message_id: &llm::MessageId) -> MessageId {
    MessageId::new(format!("{message_id}:thought"))
}

fn tool_call_upsert(id: &str, name: &str, kind: Option<&ToolKind>) -> ToolCallUpdate {
    ToolCallUpdate::new(id.to_string())
        .title(humanize_tool_name(name))
        .status(ToolCallStatus::InProgress)
        .name(name.to_string())
        .kind(kind.cloned().map_or(MaybeUndefined::Undefined, MaybeUndefined::Value))
}

fn map_tool_call_to_notification(request: &ToolCallRequest, kind: Option<&ToolKind>) -> SessionUpdate {
    let raw_input = MaybeUndefined::from(serde_json::from_str::<Option<serde_json::Value>>(&request.arguments).ok());
    SessionUpdate::ToolCallUpdate(tool_call_upsert(&request.id, &request.name, kind).raw_input(raw_input))
}

fn map_tool_result_to_notification(result: &ToolCallResult, result_meta: Option<&ToolResultMeta>) -> SessionUpdate {
    let mut content = vec![ToolCallContent::from(result.result.clone())];

    if let Some(rm) = result_meta
        && let Some(fd) = &rm.file_diff
        && let Some(diff) = super::diff::map_file_diff(fd)
    {
        content.push(diff.into());
    }

    let update = ToolCallUpdate::new(result.id.clone()).status(ToolCallStatus::Completed).content(content);

    SessionUpdate::ToolCallUpdate(match result_meta {
        Some(rm) => displayed(update, rm),
        None => update,
    })
}

fn map_tool_error_to_notification(error: &ToolCallError) -> SessionUpdate {
    SessionUpdate::ToolCallUpdate(
        ToolCallUpdate::new(error.id.clone()).status(ToolCallStatus::Failed).content(vec![error.error.clone().into()]),
    )
}

fn map_context_usage_to_notification(usage: &llm::ContextUsage, estimated_usd: llm::Usd) -> Option<SessionUpdate> {
    let context_limit = usage.context_limit?;
    let update = UsageUpdate::new(usage.input_tokens.into(), context_limit.into());
    let update =
        if estimated_usd.get() > 0.0 { update.cost(acp::Cost::new(estimated_usd.get(), "USD")) } else { update };
    Some(SessionUpdate::UsageUpdate(update))
}

fn map_tool_progress_to_notification(
    request: &ToolCallRequest,
    progress: f64,
    total: Option<f64>,
    message: Option<&str>,
) -> SessionUpdate {
    tracing::debug!("Tool progress: {message:?}");

    let total_str = total.map_or_else(|| "?".to_string(), |t| t.to_string());
    let progress_text = message
        .map_or_else(|| format!("Progress: {progress}/{total_str}"), |msg| format!("{msg} ({progress}/{total_str})"));

    SessionUpdate::ToolCallUpdate(
        ToolCallUpdate::new(request.id.clone()).status(ToolCallStatus::InProgress).content(vec![progress_text.into()]),
    )
}

fn map_display_update_to_notification(request: &ToolCallRequest, meta: &ToolResultMeta) -> SessionUpdate {
    let update = ToolCallUpdate::new(request.id.clone()).status(ToolCallStatus::InProgress).name(request.name.clone());

    SessionUpdate::ToolCallUpdate(displayed(update, meta))
}

fn displayed(update: ToolCallUpdate, meta: &ToolResultMeta) -> ToolCallUpdate {
    let update = update.title(meta.display.title.clone()).meta(tool_display_meta(&meta.display.value));
    if meta.locations.is_empty() {
        return update;
    }
    update.locations(
        meta.locations
            .iter()
            .map(|location| acp::ToolCallLocation::new(location.path.as_str()).line(location.line))
            .collect::<Vec<_>>(),
    )
}

fn tool_display_meta(value: &str) -> serde_json::Map<String, serde_json::Value> {
    let value = if value.is_empty() { serde_json::Value::Null } else { value.into() };
    serde_json::Map::from_iter([("display_value".to_string(), value)])
}

fn sub_agent_announcement(payload: &SubAgentProgressPayload) -> acp::SubagentUpdate {
    acp::SubagentUpdate::new(payload.session_id.as_str()).title(payload.agent_name.clone())
}

fn report_sub_agent_state(
    announcement: acp::SubagentUpdate,
    state: StateUpdate,
    parent: &SessionIo,
    child: &SessionIo,
) {
    parent.send_update(SessionUpdate::SubagentUpdate(announcement.state(state.clone())));
    child.send_update(SessionUpdate::StateUpdate(state));
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v2::schema::TextContent;
    use agent_client_protocol::{Client, JsonRpcNotification};
    use foxfire_acp::display_meta::{PlanMeta, PlanMetaEntry, ToolDisplayMeta, ToolLocation};
    use llm::ContextUsage;
    use serde_json::json;
    use tokio::sync::mpsc::unbounded_channel;

    fn forwarded<T: JsonRpcNotification + Send + 'static>(events: &[AgentEvent]) -> T {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(
            tokio::task::LocalSet::new().run_until(async {
                let (tx, mut rx) = unbounded_channel();
                let client = Client.v2().on_receive_notification(
                    async move |notification: T, _cx| {
                        tx.send(notification).ok();
                        Ok(())
                    },
                    agent_client_protocol::on_receive_notification!(),
                );
                let agent = agent_client_protocol::Agent.v2().on_receive_request(
                    async |_: acp::InitializeRequest, responder, _cx| {
                        responder.respond(foxfire_acp::testing::initialize_response())
                    },
                    agent_client_protocol::on_receive_request!(),
                );
                let pair = foxfire_acp::testing::connect_pair(agent, client).await;
                pair.client.send_request(foxfire_acp::testing::initialize_request()).block_task().await.unwrap();
                let link = crate::acp::protocol::mcp_transport::ClientLink::new(pair.agent, Vec::new(), false);
                let io = SessionIo::new(Some(link), "session".into()).0;
                let mut projection = EventProjection::default();
                for event in events {
                    projection.project(event, NotificationMode::Live, &io);
                }
                rx.recv().await.unwrap()
            }),
        )
    }

    #[test]
    fn tool_input_start_announces_the_tool_and_deltas_are_not_forwarded() {
        let started = mapped_tool(&AgentEvent::Tool(ToolEvent::InputStarted {
            id: "call_1".into(),
            name: "coding__read_file".into(),
            kind: None,
        }));
        assert_eq!(started.title, MaybeUndefined::Value("Read file".into()));
        assert_eq!(started.name.value().map(String::as_str), Some("coding__read_file"));
        assert_eq!(started.status, MaybeUndefined::Value(ToolCallStatus::InProgress));
        assert!(started.raw_input.is_undefined());

        let delta = AgentEvent::Tool(ToolEvent::InputDelta { id: "call_1".into(), chunk: "{".into() });
        assert!(map_agent_event_to_session_notification(&delta).is_none());
    }

    #[test]
    fn task_lifecycle_events_map_to_acp_tool_status() {
        let status = |status: &str| {
            AgentEvent::Tool(ToolEvent::TaskStatus {
                request: request("{}"),
                task_id: "task-1".into(),
                status: status.into(),
                status_message: None,
            })
        };
        let cancelled = AgentEvent::Tool(ToolEvent::TaskCancelled { request: request("{}"), task_id: "task-1".into() });
        let cases = [
            (status("working"), ToolCallStatus::InProgress),
            (status("input_required"), ToolCallStatus::Pending),
            (status("completed"), ToolCallStatus::Completed),
            (status("failed"), ToolCallStatus::Failed),
            (status("cancelled"), ToolCallStatus::Cancelled),
            (cancelled, ToolCallStatus::Cancelled),
        ];
        for (event, expected) in cases {
            assert_eq!(mapped_tool(&event).status, MaybeUndefined::Value(expected), "{event:?}");
        }
    }

    #[test]
    fn context_usage_maps_to_native_acp_usage_update() {
        let event = AgentEvent::Context(ContextEvent::UsageUpdated {
            usage: ContextUsage {
                input_tokens: 75_000.into(),
                context_limit: Some(100_000.into()),
                ..ContextUsage::default()
            },
            estimated_usd: llm::Usd::ZERO,
        });

        let Some(SessionUpdate::UsageUpdate(update)) = map_agent_event_to_session_notification(&event) else {
            panic!("expected usage update");
        };
        assert_eq!((update.used, update.size), (75_000, 100_000));
    }

    #[test]
    fn context_cleared_is_forwarded_as_an_agent_notification() {
        let cleared: ContextClearedParams = forwarded(&[AgentEvent::Context(ContextEvent::Cleared)]);
        assert_eq!(cleared.session_id.0.as_ref(), "session");
    }

    #[test]
    fn tool_progress_replaces_content_with_progress_text() {
        for (total, message, expected) in
            [(None, Some("not valid json"), "not valid json (50/?)"), (Some(100.0), None, "Progress: 50/100")]
        {
            let progress = AgentEvent::Tool(ToolEvent::Progress {
                request: request("{}"),
                progress: 50.0,
                total,
                message: message.map(str::to_string),
            });
            let tool = mapped_tool(&progress);
            assert_eq!(tool.status, MaybeUndefined::Value(ToolCallStatus::InProgress));
            assert_eq!(tool.content, MaybeUndefined::Value(vec![ToolCallContent::from(expected)]));
        }
    }

    #[test]
    fn test_plan_notification_none_when_no_plan_or_no_meta() {
        let meta: ToolResultMeta = ToolDisplayMeta::new("Read file", "main.rs").into();
        assert!(try_extract_plan_notification(Some(&meta)).is_none());
        assert!(try_extract_plan_notification(None).is_none());
    }

    #[test]
    fn display_metadata_sets_native_title_and_flat_display_value() {
        let meta = || ToolResultMeta::from(ToolDisplayMeta::new("Read file", "main.rs"));
        let display = mapped_tool(&AgentEvent::Tool(ToolEvent::DisplayUpdate { request: request("{}"), meta: meta() }));
        let result = mapped_tool(&result_event(Some(meta())));
        for tool in [&display, &result] {
            assert_eq!(tool.title, MaybeUndefined::Value("Read file".into()));
            assert_eq!(serde_json::to_value(tool).unwrap()["_meta"], json!({"display_value": "main.rs"}));
        }
        assert_eq!(display.status, MaybeUndefined::Value(ToolCallStatus::InProgress));
        assert!(display.content.is_undefined(), "display updates carry no progress text");
        assert_eq!(result.status, MaybeUndefined::Value(ToolCallStatus::Completed));

        let plain = mapped_tool(&AgentEvent::tool_result("call_1", "external__some_tool", "{}", "ok"));
        assert!(plain.title.is_undefined());
        assert!(plain.meta.is_undefined());
    }

    #[test]
    fn tool_locations_become_acp_locations_and_updates_without_any_keep_the_earlier_ones() {
        let located = || {
            ToolResultMeta::from(ToolDisplayMeta::new("Read file", "main.rs"))
                .located(ToolLocation::new("/repo/src/main.rs", Some(4)))
        };
        let display =
            mapped_tool(&AgentEvent::Tool(ToolEvent::DisplayUpdate { request: request("{}"), meta: located() }));
        let result = mapped_tool(&result_event(Some(located())));
        for tool in [&display, &result] {
            assert_eq!(
                tool.locations,
                MaybeUndefined::Value(vec![acp::ToolCallLocation::new("/repo/src/main.rs").line(4)])
            );
        }

        let unlocated = mapped_tool(&result_event(Some(ToolDisplayMeta::new("Read file", "main.rs").into())));
        assert!(unlocated.locations.is_undefined());
    }

    #[test]
    fn tool_upserts_preserve_omitted_null_and_replacement_fields() {
        let mut tool = mapped_tool(&call("{\"path\":\"a\"}"));
        assert_eq!(tool.tool_call_id.0.as_ref(), "tool");
        assert_eq!(tool.status, MaybeUndefined::Value(ToolCallStatus::InProgress));
        assert_eq!(tool.title.value().map(String::as_str), Some("Read file"));
        assert_eq!(tool.raw_input, MaybeUndefined::Value(json!({"path": "a"})));
        let omitted = mapped_tool(&call("invalid json"));
        assert!(omitted.raw_input.is_undefined());
        assert!(serde_json::to_value(&omitted).unwrap().get("rawInput").is_none());
        tool.apply_update(omitted);
        assert_eq!(tool.raw_input, MaybeUndefined::Value(json!({"path": "a"})));

        let clear = mapped_tool(&call("null"));
        assert!(clear.raw_input.is_null());
        assert_eq!(serde_json::to_value(&clear).unwrap()["rawInput"], json!(null));
        tool.apply_update(clear);
        assert!(tool.raw_input.is_null());
        tool.apply_update(mapped_tool(&call("{\"other\":1}")));
        assert_eq!(tool.raw_input, MaybeUndefined::Value(json!({"other": 1})));
        assert_eq!(tool.name.value().map(String::as_str), Some("coding__read_file"));

        let progress = AgentEvent::Tool(ToolEvent::Progress {
            request: request("{}"),
            progress: 1.0,
            total: Some(2.0),
            message: None,
        });
        tool.apply_update(mapped_tool(&progress));
        let result = mapped_tool(&result_event(None));
        let expected = result.content.clone();
        tool.apply_update(result);
        assert_eq!(tool.content, expected, "result content replaces rather than appends progress");
        assert_eq!(tool.content.value().unwrap().len(), 1);
    }

    #[test]
    fn metadata_replacements_preserve_tool_identity_and_clear_old_display_values() {
        let mut tool = mapped_tool(&call("{}"));
        for value in ["a.rs", ""] {
            tool.apply_update(mapped_tool(&AgentEvent::Tool(ToolEvent::DisplayUpdate {
                request: request("{}"),
                meta: ToolDisplayMeta::new("Read", value).into(),
            })));
            assert_eq!(tool.name.value().map(String::as_str), Some("coding__read_file"));
            assert_eq!(
                tool.meta.value().unwrap().get("display_value").cloned(),
                if value.is_empty() { None } else { Some(json!(value)) }
            );
        }
        tool.apply_update(mapped_tool(&result_event(Some(ToolDisplayMeta::new("Read", "done").into()))));
        assert_eq!(tool.name.value().map(String::as_str), Some("coding__read_file"));
        assert_eq!(tool.meta.value().unwrap()["display_value"], "done");
    }

    #[test]
    fn live_chunks_append_and_replayed_messages_replace_under_stable_ids() {
        for (thought, wire_id) in [(false, "message"), (true, "message:thought")] {
            let mut text = String::new();
            for chunk in ["hello", " world"] {
                let event = message(thought, chunk, false);
                assert!(map_agent_event_to_notification(&event, NotificationMode::Replay).is_none());
                let update = map_agent_event_to_session_notification(&event).unwrap();
                let chunk = match update {
                    SessionUpdate::AgentMessageChunk(c) | SessionUpdate::AgentThoughtChunk(c) => c,
                    other => panic!("expected chunk: {other:?}"),
                };
                assert_eq!(chunk.message_id, MessageId::new(wire_id));
                let ContentBlock::Text(content) = chunk.content else { panic!("expected text") };
                text.push_str(&content.text);
            }
            let complete = message(thought, "hello world", true);
            let live = map_agent_event_to_session_notification(&complete).unwrap();
            let replay = map_agent_event_to_notification(&complete, NotificationMode::Replay).unwrap();
            assert_eq!(live, replay);
            let (id, content) = match replay {
                SessionUpdate::AgentMessage(m) => (m.message_id, m.content),
                SessionUpdate::AgentThought(m) => (m.message_id, m.content),
                other => panic!("expected snapshot: {other:?}"),
            };
            assert_eq!(id, MessageId::new(wire_id));
            assert_eq!(content, MaybeUndefined::Value(vec![ContentBlock::Text(TextContent::new(text))]));
        }
    }

    #[test]
    fn plan_snapshots_replace_entries_with_a_fixed_session_scoped_id() {
        let statuses =
            [PlanMetaStatus::Pending, PlanMetaStatus::InProgress, PlanMetaStatus::Completed, PlanMetaStatus::Cancelled];
        let mut id = None;
        for _ in 0..2 {
            for entries in [
                statuses.iter().map(|status| PlanMetaEntry { content: "task".into(), status: *status }).collect(),
                vec![],
            ] {
                let meta = ToolResultMeta::with_plan(ToolDisplayMeta::new("Todo", ""), PlanMeta { entries });
                let notification = try_extract_plan_notification(Some(&meta)).unwrap();
                let SessionUpdate::PlanUpdate(update) = notification else { panic!("expected plan update") };
                let acp::PlanUpdateContent::Items(plan) = update.plan else { panic!("expected items") };
                assert_eq!(id.get_or_insert(plan.plan_id.clone()), &plan.plan_id);
                let wire = serde_json::to_value(&plan).unwrap();
                if plan.entries.is_empty() {
                    assert_eq!(wire["entries"], json!([]));
                } else {
                    assert_eq!(
                        wire["entries"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|entry| entry["status"].as_str().unwrap())
                            .collect::<Vec<_>>(),
                        ["pending", "in_progress", "completed", "cancelled"]
                    );
                }
            }
        }
    }

    fn request(arguments: &str) -> ToolCallRequest {
        ToolCallRequest { id: "tool".into(), name: "coding__read_file".into(), arguments: arguments.into() }
    }

    fn call(arguments: &str) -> AgentEvent {
        AgentEvent::tool_call("tool", "coding__read_file", arguments)
    }

    fn result_event(result_meta: Option<ToolResultMeta>) -> AgentEvent {
        AgentEvent::Tool(ToolEvent::Result {
            result: ToolCallResult {
                id: "tool".into(),
                name: "coding__read_file".into(),
                arguments: "{}".into(),
                result: "done".into(),
            },
            result_meta,
        })
    }

    fn map_agent_event_to_session_notification(event: &AgentEvent) -> Option<SessionUpdate> {
        map_agent_event_to_notification(event, NotificationMode::Live)
    }

    fn mapped_tool(event: &AgentEvent) -> ToolCallUpdate {
        let notification = map_agent_event_to_session_notification(event).unwrap();
        assert_eq!(serde_json::to_value(&notification).unwrap()["sessionUpdate"], "tool_call_update");
        let SessionUpdate::ToolCallUpdate(tool) = notification else { panic!("expected tool upsert") };
        tool
    }

    fn message(thought: bool, chunk: &str, is_complete: bool) -> AgentEvent {
        AgentEvent::Message(if thought {
            MessageEvent::Thought { message_id: "message".into(), chunk: chunk.into(), is_complete }
        } else {
            MessageEvent::Text { message_id: "message".into(), chunk: chunk.into(), is_complete }
        })
    }
}
