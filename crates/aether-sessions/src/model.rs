use aether_core::events::{AgentEvent, ContextEvent, LlmCallOutcome, MessageEvent, ModelEvent, ToolEvent, TurnEvent};
use agent_client_protocol::v2::schema as acp;
use foxfire_acp::content::map_content_blocks_to_text;
use llm::{ContentBlock, MessageId};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeta {
    pub session_id: String,
    pub cwd: PathBuf,
    pub model: String,
    #[serde(default)]
    pub selected_mode: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum UserEvent {
    Message {
        message_id: MessageId,
        content: Vec<ContentBlock>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        /// Missing blocks reuse the model content at the same position.
        display_content: Vec<Option<acp::ContentBlock>>,
    },
}

impl UserEvent {
    pub fn message(message_id: MessageId, content: Vec<ContentBlock>, display: &[acp::ContentBlock]) -> Self {
        let overrides: Vec<_> = display
            .iter()
            .enumerate()
            .map(|(index, block)| {
                let matches = content.get(index).is_some_and(|model| matches_content_block(model, block));
                (!matches).then(|| block.clone())
            })
            .collect();
        let display_content = if overrides.len() != content.len() || overrides.iter().any(Option::is_some) {
            overrides
        } else {
            Vec::new()
        };
        Self::Message { message_id, content, display_content }
    }

    pub fn display_blocks(&self) -> Vec<acp::ContentBlock> {
        match self {
            Self::Message { content, display_content, .. } if display_content.is_empty() => {
                content.iter().map(llm_to_acp_block).collect()
            }
            Self::Message { content, display_content, .. } => display_content
                .iter()
                .enumerate()
                .filter_map(|(index, block)| block.clone().or_else(|| content.get(index).map(llm_to_acp_block)))
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum SessionControlEvent {
    AgentSwitched { from: Option<String>, to: Option<String> },
    ModelSelected { model: String, reasoning_effort: Option<llm::ReasoningEffort> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
#[allow(clippy::large_enum_variant)]
pub enum SessionEvent {
    User(UserEvent),
    Agent(AgentEvent),
    Control(SessionControlEvent),
}

impl SessionEvent {
    pub fn content(&self) -> Option<String> {
        self.user_content().or_else(|| match self {
            Self::Agent(event) => event.content(),
            Self::User(_) | Self::Control(_) => None,
        })
    }

    pub fn user_content(&self) -> Option<String> {
        match self {
            Self::User(UserEvent::Message { content, display_content, .. }) => {
                let text = if display_content.is_empty() {
                    ContentBlock::join_text(content)
                } else {
                    display_content
                        .iter()
                        .enumerate()
                        .filter_map(|(index, block)| match block {
                            Some(acp::ContentBlock::Image(_) | acp::ContentBlock::Audio(_)) => None,
                            Some(block) => Some(map_content_blocks_to_text(std::slice::from_ref(block))),
                            None => match content.get(index) {
                                Some(ContentBlock::Text { text }) => Some(text.clone()),
                                _ => None,
                            },
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                (!text.is_empty()).then_some(text)
            }
            Self::Agent(_) | Self::Control(_) => None,
        }
    }

    pub fn is_persisted(&self) -> bool {
        match self {
            Self::User(_) | Self::Control(_) => true,
            Self::Agent(event) => is_persisted(event),
        }
    }
}

/// The most recent session-usage event, whose totals a resumed session continues from.
pub fn last_session_usage(events: &[SessionEvent]) -> Option<&llm::SessionUsageEvent> {
    events.iter().rev().find_map(|event| match event {
        SessionEvent::Agent(AgentEvent::SessionUsage(usage)) => Some(usage),
        _ => None,
    })
}

pub fn last_agent_from_events(initial: Option<String>, events: &[SessionEvent]) -> Option<String> {
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            SessionEvent::Control(SessionControlEvent::AgentSwitched { to, .. }) => Some(to.clone()),
            _ => None,
        })
        .unwrap_or(initial)
}

fn is_persisted(event: &AgentEvent) -> bool {
    match event {
        AgentEvent::Message(MessageEvent::Text { is_complete, .. } | MessageEvent::Thought { is_complete, .. }) => {
            *is_complete
        }
        AgentEvent::Tool(ToolEvent::SubAgentProgress { payload, .. }) => match &payload.event {
            AgentEvent::Turn(TurnEvent::Started { .. }) => true,
            event => is_persisted(event),
        },
        AgentEvent::Tool(
            ToolEvent::Call { .. }
            | ToolEvent::Result { .. }
            | ToolEvent::Error { .. }
            | ToolEvent::TaskCreated { .. }
            | ToolEvent::TaskCompleted { .. }
            | ToolEvent::TaskFailed { .. }
            | ToolEvent::TaskCancelled { .. },
        )
        | AgentEvent::Turn(
            TurnEvent::RetryScheduled { .. }
            | TurnEvent::AutoContinue { .. }
            | TurnEvent::Ended { .. }
            | TurnEvent::LlmCallEnded { outcome: LlmCallOutcome::Failed { .. }, .. },
        )
        | AgentEvent::Context(
            ContextEvent::CompactionStarted { .. }
            | ContextEvent::CompactionEnded { .. }
            | ContextEvent::CompactionResult { .. }
            | ContextEvent::UsageUpdated { .. }
            | ContextEvent::Cleared
            | ContextEvent::ReplyRecorded { .. },
        )
        | AgentEvent::Model(ModelEvent::Switched { .. })
        | AgentEvent::SessionUsage(_) => true,
        AgentEvent::Tool(
            ToolEvent::InputStarted { .. }
            | ToolEvent::InputDelta { .. }
            | ToolEvent::Progress { .. }
            | ToolEvent::DisplayUpdate { .. }
            | ToolEvent::TaskStatus { .. }
            | ToolEvent::DefinitionsUpdated { .. },
        )
        | AgentEvent::Turn(
            TurnEvent::Started { .. }
            | TurnEvent::UserMessageInserted { .. }
            | TurnEvent::UserMessageDiscarded { .. }
            | TurnEvent::LlmCallStarted { .. }
            | TurnEvent::LlmCallEnded { outcome: LlmCallOutcome::Completed { .. } | LlmCallOutcome::Cancelled, .. },
        ) => false,
    }
}

fn llm_to_acp_block(block: &ContentBlock) -> acp::ContentBlock {
    match block {
        ContentBlock::Text { text } => acp::ContentBlock::from(text.clone()),
        ContentBlock::Image { data, mime_type } => {
            acp::ContentBlock::Image(acp::ImageContent::new(data.clone(), mime_type.clone()))
        }
        ContentBlock::Audio { data, mime_type } => {
            acp::ContentBlock::Audio(acp::AudioContent::new(data.clone(), mime_type.clone()))
        }
    }
}

fn matches_content_block(content: &ContentBlock, display: &acp::ContentBlock) -> bool {
    match (content, display) {
        (ContentBlock::Text { text }, acp::ContentBlock::Text(display)) => {
            display.text == *text && display.annotations.is_none() && display.meta.is_none()
        }
        (ContentBlock::Image { data, mime_type }, acp::ContentBlock::Image(display)) => {
            display.data == *data
                && display.mime_type.as_ref() == mime_type
                && display.uri.is_none()
                && display.annotations.is_none()
                && display.meta.is_none()
        }
        (ContentBlock::Audio { data, mime_type }, acp::ContentBlock::Audio(display)) => {
            display.data == *data
                && display.mime_type.as_ref() == mime_type
                && display.annotations.is_none()
                && display.meta.is_none()
        }
        _ => false,
    }
}
