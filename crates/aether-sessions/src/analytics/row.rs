use super::clamp_i64;
use crate::{SessionControlEvent, SessionEvent, UserEvent};
use aether_core::events::{AgentEvent, ContextEvent, MessageEvent, ModelEvent, ToolEvent, TurnEvent, TurnOutcome};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EventRow {
    pub session_id: String,
    pub event_index: i64,
    pub line_number: i64,
    pub turn_index: Option<i64>,
    pub content: Option<String>,
    pub content_len: i64,
    pub raw_json: String,
    pub projection: EventProjection,
}

pub(crate) fn event_row(
    session_id: &str,
    event_index: i64,
    line_number: i64,
    turn_index: Option<i64>,
    event: &SessionEvent,
    raw_json: String,
) -> EventRow {
    let content = event.content();
    let content_len = content.as_ref().map_or(0, |content| clamp_i64(content.chars().count()));

    EventRow {
        session_id: session_id.to_string(),
        event_index,
        line_number,
        turn_index,
        content,
        content_len,
        raw_json,
        projection: EventProjection::from(event),
    }
}

/// Tool calls are logged before their arguments finish streaming, so fill empty
/// call arguments from the matching result or error.
pub(crate) fn backfill_tool_arguments(rows: &mut [EventRow]) {
    let mut later_arguments = HashMap::new();
    for row in rows.iter_mut().rev() {
        let projection = &mut row.projection;
        let Some(id) = projection.tool_call_id.clone() else { continue };
        let is_call = projection.event_type == "tool_call";
        match projection.tool_arguments.clone().filter(|args| !args.is_empty()) {
            Some(args) if !is_call => {
                later_arguments.insert(id, args);
            }
            Some(_) => {
                later_arguments.remove(&id);
            }
            None if is_call => projection.tool_arguments = later_arguments.remove(&id),
            None => projection.tool_arguments = later_arguments.get(&id).cloned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct EventProjection {
    pub kind: &'static str,
    pub event_type: &'static str,
    pub outcome: Option<&'static str>,
    pub tool_call_id: Option<String>,
    pub tool_name: Option<String>,
    pub tool_arguments: Option<String>,
    pub model_name: Option<String>,
    pub message_id: Option<String>,
    pub usage_ratio: Option<f64>,
    pub context_limit: Option<i64>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub cache_creation_tokens: Option<i64>,
    pub reasoning_tokens: Option<i64>,
    pub total_input_tokens: Option<i64>,
    pub total_output_tokens: Option<i64>,
    pub total_cache_read_tokens: Option<i64>,
    pub total_cache_creation_tokens: Option<i64>,
    pub total_reasoning_tokens: Option<i64>,
    pub usage_sequence: Option<i64>,
    pub agent_id: Option<String>,
    pub parent_agent_id: Option<String>,
    pub sub_agent_session_id: Option<String>,
    pub agent_name: Option<String>,
    pub call_purpose: Option<String>,
    pub provider: Option<String>,
    pub estimated_cost_usd: Option<f64>,
    pub total_estimated_cost_usd: Option<f64>,
    pub unpriced_calls: Option<i64>,
}

impl From<&SessionEvent> for EventProjection {
    fn from(event: &SessionEvent) -> Self {
        match event {
            SessionEvent::User(UserEvent::Message { message_id, .. }) => {
                Self { message_id: Some(message_id.to_string()), ..Self::new("user", "user_message") }
            }
            SessionEvent::Control(SessionControlEvent::AgentSwitched { .. }) => Self::new("control", "agent_switched"),
            SessionEvent::Control(SessionControlEvent::ModelSelected { .. }) => Self::new("control", "model_selected"),
            SessionEvent::Agent(event) => Self::from(event),
        }
    }
}

impl From<&AgentEvent> for EventProjection {
    fn from(event: &AgentEvent) -> Self {
        match event {
            AgentEvent::Message(MessageEvent::Text { message_id, .. }) => {
                Self { message_id: Some(message_id.to_string()), ..Self::new("agent", "message_text") }
            }
            AgentEvent::Message(MessageEvent::Thought { message_id, .. }) => {
                Self { message_id: Some(message_id.to_string()), ..Self::new("agent", "message_thought") }
            }
            AgentEvent::Tool(event) => Self::from_tool(event),
            AgentEvent::Turn(event) => Self::from_turn(event),
            AgentEvent::Context(event) => Self::from_context(event),
            AgentEvent::Model(ModelEvent::Switched { new, .. }) => {
                Self { model_name: Some(new.clone()), ..Self::new("agent", "model_switched") }
            }
            AgentEvent::SessionUsage(usage) => Self::from_session_usage(usage),
        }
    }
}

impl EventProjection {
    fn new(kind: &'static str, event_type: &'static str) -> Self {
        Self { kind, event_type, ..Self::default() }
    }

    fn from_tool(event: &ToolEvent) -> Self {
        match event {
            ToolEvent::Call { request, .. } => Self::for_tool_request("tool_call", request, None),
            ToolEvent::Result { result, .. } => Self {
                tool_call_id: Some(result.id.clone()),
                tool_name: Some(result.name.clone()),
                tool_arguments: Some(result.arguments.clone()),
                ..Self::new("agent", "tool_result")
            },
            ToolEvent::Error { error } => Self {
                tool_call_id: Some(error.id.clone()),
                tool_name: Some(error.name.clone()),
                tool_arguments: error.arguments.clone(),
                outcome: Some("failed"),
                ..Self::new("agent", "tool_error")
            },
            ToolEvent::TaskCreated { request, .. } => Self::for_tool_request("tool_deferred", request, None),
            ToolEvent::TaskStatus { request, .. } => Self::for_tool_request("tool_task_status", request, None),
            ToolEvent::TaskCompleted { request, .. } => {
                Self::for_tool_request("tool_task_completed", request, Some("completed"))
            }
            ToolEvent::TaskFailed { request, .. } => {
                Self::for_tool_request("tool_task_failed", request, Some("failed"))
            }
            ToolEvent::TaskCancelled { request, .. } => {
                Self::for_tool_request("tool_task_cancelled", request, Some("cancelled"))
            }
            ToolEvent::InputStarted { .. } => Self::new("agent", "tool_input_started"),
            ToolEvent::InputDelta { .. } => Self::new("agent", "tool_input_delta"),
            ToolEvent::Progress { .. } => Self::new("agent", "tool_progress"),
            ToolEvent::SubAgentProgress { .. } => Self::new("agent", "sub_agent_progress"),
            ToolEvent::DisplayUpdate { .. } => Self::new("agent", "tool_display_update"),
            ToolEvent::DefinitionsUpdated { .. } => Self::new("agent", "tool_definitions_updated"),
        }
    }

    fn from_turn(event: &TurnEvent) -> Self {
        match event {
            TurnEvent::Started { .. } => Self::new("agent", "turn_started"),
            TurnEvent::UserMessageInserted { .. } => Self::new("agent", "user_message_inserted"),
            TurnEvent::UserMessageDiscarded { .. } => Self::new("agent", "user_message_discarded"),
            TurnEvent::RetryScheduled { .. } => Self::new("agent", "retry_scheduled"),
            TurnEvent::LlmCallStarted { model, display_name, .. } => Self {
                model_name: model.model_id.clone().or_else(|| Some(display_name.clone())),
                ..Self::new("agent", "llm_call_started")
            },
            TurnEvent::LlmCallEnded { outcome, .. } => Self {
                outcome: Some(match outcome {
                    aether_core::events::LlmCallOutcome::Completed { .. } => "completed",
                    aether_core::events::LlmCallOutcome::Failed { .. } => "failed",
                    aether_core::events::LlmCallOutcome::Cancelled => "cancelled",
                }),
                ..Self::new("agent", "llm_call_ended")
            },
            TurnEvent::AutoContinue { .. } => Self::new("agent", "auto_continue"),
            TurnEvent::Ended { outcome } => Self {
                outcome: Some(match outcome {
                    TurnOutcome::Completed => "completed",
                    TurnOutcome::Cancelled => "cancelled",
                    TurnOutcome::Failed { .. } => "failed",
                }),
                ..Self::new("agent", "turn_ended")
            },
        }
    }

    fn from_session_usage(usage: &llm::SessionUsageEvent) -> Self {
        let totals = &usage.totals;
        Self {
            usage_sequence: Some(clamp_i64(usage.sequence)),
            agent_id: Some(usage.source.agent_id.clone()),
            parent_agent_id: usage.source.parent_agent_id.clone(),
            sub_agent_session_id: usage.source.sub_agent_session_id.clone(),
            agent_name: Some(usage.source.agent_name.clone()),
            call_purpose: Some(usage.purpose.as_str().to_string()),
            provider: usage.model.provider.clone(),
            model_name: usage.model.model_id.clone(),
            input_tokens: Some(clamp_i64(usage.tokens.input_tokens)),
            output_tokens: Some(clamp_i64(usage.tokens.output_tokens)),
            cache_read_tokens: usage.tokens.cache_read_tokens.map(clamp_i64),
            cache_creation_tokens: usage.tokens.cache_creation_tokens.map(clamp_i64),
            reasoning_tokens: usage.tokens.reasoning_tokens.map(clamp_i64),
            total_input_tokens: Some(clamp_i64(totals.tokens.input_tokens)),
            total_output_tokens: Some(clamp_i64(totals.tokens.output_tokens)),
            total_cache_read_tokens: totals.tokens.cache_read_tokens.map(clamp_i64),
            total_cache_creation_tokens: totals.tokens.cache_creation_tokens.map(clamp_i64),
            total_reasoning_tokens: totals.tokens.reasoning_tokens.map(clamp_i64),
            estimated_cost_usd: usage.estimated_cost.map(|cost| cost.total_usd.get()),
            total_estimated_cost_usd: Some(totals.estimated_usd.get()),
            unpriced_calls: Some(clamp_i64(totals.unpriced_calls)),
            ..Self::new("agent", "session_usage")
        }
    }

    fn from_context(event: &ContextEvent) -> Self {
        match event {
            ContextEvent::CompactionStarted { .. } => Self::new("agent", "context_compaction_started"),
            ContextEvent::CompactionEnded { outcome, .. } => Self {
                outcome: Some(match outcome {
                    aether_core::events::CompactionOutcome::Completed => "completed",
                    aether_core::events::CompactionOutcome::Failed { .. } => "failed",
                    aether_core::events::CompactionOutcome::Cancelled => "cancelled",
                }),
                ..Self::new("agent", "context_compaction_ended")
            },
            ContextEvent::CompactionResult { message_id, .. } => {
                Self { message_id: Some(message_id.to_string()), ..Self::new("agent", "context_compaction_result") }
            }
            ContextEvent::UsageUpdated { usage, .. } => Self {
                usage_ratio: usage.usage_ratio,
                context_limit: usage.context_limit.map(clamp_i64),
                input_tokens: Some(clamp_i64(usage.input_tokens)),
                ..Self::new("agent", "context_usage")
            },
            ContextEvent::Cleared => Self::new("agent", "context_cleared"),
            ContextEvent::ReplyRecorded { message } => Self {
                message_id: message.message_id().map(|id| id.to_string()),
                ..Self::new("agent", "context_reply_recorded")
            },
        }
    }

    fn for_tool_request(
        event_type: &'static str,
        request: &llm::ToolCallRequest,
        outcome: Option<&'static str>,
    ) -> Self {
        Self {
            tool_call_id: Some(request.id.clone()),
            tool_name: Some(request.name.clone()),
            tool_arguments: Some(request.arguments.clone()),
            outcome,
            ..Self::new("agent", event_type)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use llm::{ContextUsage, LlmCallPurpose};

    #[test]
    fn typed_projection_covers_retry_cancellation_model_and_usage() {
        let retry = SessionEvent::Agent(AgentEvent::Turn(TurnEvent::RetryScheduled {
            purpose: LlmCallPurpose::Chat,
            attempt: 1,
            max_attempts: 3,
            delay_ms: 10,
        }));
        let cancelled = SessionEvent::Agent(AgentEvent::Turn(TurnEvent::Ended { outcome: TurnOutcome::Cancelled }));
        let switched = SessionEvent::Agent(AgentEvent::Model(ModelEvent::Switched {
            previous: "old".to_string(),
            new: "new".to_string(),
        }));
        let usage = SessionEvent::Agent(AgentEvent::Context(ContextEvent::UsageUpdated {
            estimated_usd: llm::Usd::ZERO,
            usage: ContextUsage { usage_ratio: Some(0.9), ..ContextUsage::default() },
        }));
        let compaction_ended = SessionEvent::Agent(AgentEvent::Context(ContextEvent::CompactionEnded {
            compaction_id: "compaction".into(),
            outcome: aether_core::events::CompactionOutcome::Completed,
        }));

        assert_eq!(EventProjection::from(&retry).event_type, "retry_scheduled");
        assert_eq!(EventProjection::from(&cancelled).outcome, Some("cancelled"));
        assert_eq!(EventProjection::from(&switched).model_name.as_deref(), Some("new"));
        assert_eq!(EventProjection::from(&usage).usage_ratio, Some(0.9));
        assert_eq!(EventProjection::from(&compaction_ended).event_type, "context_compaction_ended");
        assert_eq!(EventProjection::from(&compaction_ended).outcome, Some("completed"));
    }
}
