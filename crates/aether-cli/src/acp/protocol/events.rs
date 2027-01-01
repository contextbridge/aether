use super::content::map_user_content_block;
use crate::acp::session::actor::SessionIo;
use aether_core::events::{
    AgentEvent, CompactionId, CompactionOutcome, ContextEvent, MessageEvent, ModelEvent, SubAgentProgressPayload,
    ToolEvent, TurnEvent, TurnOutcome, humanize_tool_name,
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

const SUB_AGENT_TASK_MESSAGE_ID: &str = "task";

/// Sends updates in delivery order.
pub(crate) fn project_agent_event(msg: &AgentEvent, mode: NotificationMode, io: &SessionIo) {
    if let Some(update) = map_agent_event_to_notification(msg, mode) {
        io.send_update(update);
    }
    if let AgentEvent::Tool(ToolEvent::Result { result_meta, .. }) = msg
        && let Some(update) = try_extract_plan_notification(result_meta.as_ref())
    {
        io.send_update(update);
    }
    match (msg, mode) {
        (AgentEvent::Tool(ToolEvent::SubAgentProgress { request, payload }), _) => {
            project_sub_agent_event(request, payload, mode, io);
        }
        (AgentEvent::Context(ContextEvent::Cleared), NotificationMode::Live) => {
            io.send(ContextClearedParams { session_id: io.session_id().clone() });
        }
        _ => {}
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
            Some(SessionUpdate::CompactionUpdate(compaction_update(compaction_id, acp::CompactionStatus::InProgress)))
        }
        AgentEvent::Context(ContextEvent::CompactionResult { compaction_id, summary, .. }) => {
            Some(SessionUpdate::CompactionUpdate(
                compaction_update(compaction_id, acp::CompactionStatus::Completed)
                    .summary(vec![ContentBlock::from(summary.clone())]),
            ))
        }
        AgentEvent::Context(ContextEvent::CompactionEnded { compaction_id, outcome }) => match outcome {
            CompactionOutcome::Completed => None,
            CompactionOutcome::Failed { error } => Some(SessionUpdate::CompactionUpdate(
                compaction_update(compaction_id, acp::CompactionStatus::Failed).error(error.clone()),
            )),
            CompactionOutcome::Cancelled => Some(SessionUpdate::CompactionUpdate(compaction_update(
                compaction_id,
                acp::CompactionStatus::Cancelled,
            ))),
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
    content.extend(result.media.iter().map(map_user_content_block).map(ToolCallContent::from));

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

fn compaction_update(compaction_id: &CompactionId, status: acp::CompactionStatus) -> acp::CompactionUpdate {
    acp::CompactionUpdate::new(compaction_id.as_str()).status(status)
}

fn map_context_usage_to_notification(usage: &llm::ContextUsage, estimated_usd: llm::Usd) -> Option<SessionUpdate> {
    let context_limit = usage.context_limit?;
    let update = UsageUpdate::new().used(u64::from(usage.input_tokens)).size(u64::from(context_limit));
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

fn project_sub_agent_event(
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
            parent.send_update(SessionUpdate::ToolCallContentChunk(acp::ToolCallContentChunk::new(
                request.id.clone(),
                acp::SessionReference::new(child.session_id().clone()),
            )));
            child.send_update(SessionUpdate::SessionMessage(
                acp::SessionMessage::new(SUB_AGENT_TASK_MESSAGE_ID)
                    .sender_session_id(parent.session_id().clone())
                    .recipient_session_id(child.session_id().clone())
                    .content(content.iter().map(map_user_content_block).collect::<Vec<_>>()),
            ));
        }
        AgentEvent::Turn(TurnEvent::Ended { outcome }) => {
            project_agent_event(&payload.event, mode, &child);
            let idle = StateUpdate::Idle(IdleStateUpdate::new().stop_reason(stop_reason(outcome)));
            report_sub_agent_state(sub_agent_announcement(payload), idle, parent, &child);
        }
        event => project_agent_event(event, mode, &child),
    }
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
