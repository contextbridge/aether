use super::types::{
    ContentBlock as AnthropicContentBlock, ImageSource, Message, OutputConfig, Request, Role, Thinking,
    ThinkingDisplay, Tool, ToolResultContent,
};
use crate::assistant_reply::replays_encrypted_reasoning;
use crate::providers::turns::{Speaker, Turns};
use crate::reasoning::ReasoningControl;
use crate::{
    AssistantContent, AssistantReply, ChatMessage, ContentBlock, Context, EncryptedReasoningContent, LlmError,
    LlmModel, ReasoningEffort, Result, ToolDefinition, tool_result_media, tool_result_parts,
};
use tracing::debug;

/// Tokens requested when no `max_tokens` is set via `ModelSettings`. Anthropic requires
/// `max_tokens` on every request, so a value is always sent.
const DEFAULT_MAX_TOKENS: u32 = 16_384;

pub(crate) fn build_request(identity: Option<&LlmModel>, context: &Context) -> Result<Request> {
    let (mut system, mut turns) = map_messages(identity, context.messages())?;
    if let Some(block) = system.last_mut() {
        block.mark_cache_breakpoint();
    }
    if let Some(block) = turns.last_turn_mut().and_then(|blocks| blocks.last_mut()) {
        block.mark_cache_breakpoint();
    }
    let settings = context.model_settings();

    let mut request = Request {
        messages: turns.into_turns().map(|(speaker, content)| Message { role: role(speaker), content }).collect(),
        max_tokens: settings.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
        temperature: settings.temperature,
        top_p: settings.top_p,
        system: (!system.is_empty()).then_some(system),
        tools: (!context.tools().is_empty()).then(|| map_tools(context.tools())),
        thinking: None,
        output_config: None,
    };
    let control = identity.map_or_default(LlmModel::reasoning_control);
    apply_reasoning(&mut request, control, context.reasoning_effort());
    Ok(request)
}

fn map_messages(
    identity: Option<&LlmModel>,
    messages: &[ChatMessage],
) -> Result<(Vec<AnthropicContentBlock>, Turns<AnthropicContentBlock>)> {
    let mut system = Vec::new();
    let mut turns = Turns::default();

    for message in messages {
        match message {
            ChatMessage::System { content, .. } => system.push(AnthropicContentBlock::text(content.as_str())),
            ChatMessage::User { content, .. } => turns.user(map_content_blocks(content)?),
            ChatMessage::Assistant { model, content, .. } => {
                let replay_thinking = replays_encrypted_reasoning(model.as_ref(), identity);
                turns.assistant(map_assistant_content(content, replay_thinking));
            }
            ChatMessage::ToolCallResult(result) => {
                let (tool_use_id, text, is_error) = tool_result_parts(result);
                let content = match tool_result_media(result) {
                    [] => ToolResultContent::Text(text.to_string()),
                    media => ToolResultContent::Blocks(
                        [AnthropicContentBlock::text(text)].into_iter().chain(map_content_blocks(media)?).collect(),
                    ),
                };
                turns.tool_result(AnthropicContentBlock::ToolResult {
                    tool_use_id: tool_use_id.to_string(),
                    content,
                    is_error: Some(is_error),
                    cache_control: None,
                });
            }
            ChatMessage::Error { .. } | ChatMessage::Summary { .. } => {
                if let Some(note) = message.as_user_note() {
                    turns.user(vec![AnthropicContentBlock::text(note)]);
                }
            }
        }
    }

    Ok((system, turns))
}

fn map_tools(tools: &[ToolDefinition]) -> Vec<Tool> {
    tools
        .iter()
        .map(|tool| Tool {
            name: tool.name.clone(),
            description: tool.description.clone(),
            input_schema: tool.parameters.clone(),
        })
        .collect()
}

fn apply_reasoning(request: &mut Request, control: ReasoningControl, effort: ReasoningEffort) {
    match effort {
        ReasoningEffort::Default => {}
        ReasoningEffort::Disabled => request.thinking = Some(Thinking::Disabled),
        effort => {
            // Anthropic rejects custom sampling when thinking is on.
            request.temperature = None;
            request.top_p = None;
            request.thinking = Some(match control {
                ReasoningControl::Effort => Thinking::Adaptive { display: ThinkingDisplay::Summarized },
                ReasoningControl::Budget | ReasoningControl::BudgetAndEffort => {
                    let budget_tokens = budget_tokens(effort);
                    if request.max_tokens <= budget_tokens {
                        request.max_tokens = budget_tokens + 1024;
                    }
                    Thinking::Enabled { budget_tokens }
                }
            });
            let effort = if effort == ReasoningEffort::Minimal { ReasoningEffort::Low } else { effort };
            request.output_config = (control != ReasoningControl::Budget).then_some(OutputConfig { effort });
        }
    }
}

fn budget_tokens(effort: ReasoningEffort) -> u32 {
    match effort {
        ReasoningEffort::Medium => 4096,
        ReasoningEffort::High | ReasoningEffort::Xhigh => 10240,
        ReasoningEffort::Max => 32768,
        // 1024 is the Anthropic API's minimum thinking budget.
        _ => 1024,
    }
}

fn map_assistant_content(reply: &AssistantReply, replay_thinking: bool) -> Vec<AnthropicContentBlock> {
    let blocks = reply.blocks();
    let replay_thinking =
        replay_thinking && blocks.iter().any(|block| !matches!(block, AssistantContent::Reasoning { .. }));
    blocks
        .iter()
        .filter_map(|block| match block {
            AssistantContent::Text { text } => (!text.is_empty()).then(|| AnthropicContentBlock::text(text.as_str())),
            AssistantContent::ToolCall(call) => Some(AnthropicContentBlock::tool_use(call)),
            AssistantContent::Reasoning { encrypted: Some(encrypted), .. } if replay_thinking => {
                thinking_block(encrypted)
            }
            AssistantContent::Reasoning { .. } => None,
        })
        .collect()
}

fn thinking_block(encrypted: &EncryptedReasoningContent) -> Option<AnthropicContentBlock> {
    serde_json::from_str(&encrypted.content)
        .inspect_err(|error| debug!(%error, "Dropping reasoning that is not an Anthropic thinking block"))
        .ok()
}

fn role(speaker: Speaker) -> Role {
    match speaker {
        Speaker::User => Role::User,
        Speaker::Assistant => Role::Assistant,
    }
}

fn map_content_blocks(parts: &[ContentBlock]) -> Result<Vec<AnthropicContentBlock>> {
    parts
        .iter()
        .map(|part| match part {
            ContentBlock::Text { text } => Ok(AnthropicContentBlock::text(text.as_str())),
            ContentBlock::Image { data, mime_type } => Ok(AnthropicContentBlock::Image {
                source: ImageSource {
                    source_type: "base64".to_string(),
                    media_type: mime_type.clone(),
                    data: data.clone(),
                },
                cache_control: None,
            }),
            ContentBlock::Audio { .. } => {
                Err(LlmError::UnsupportedContent("Anthropic does not support audio input".into()))
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MessageId;
    use crate::types::IsoString;
    use serde_json::json;

    #[test]
    fn images_are_sent_as_base64_sources() {
        let context = user_context(vec![
            ContentBlock::text("Look at this:"),
            ContentBlock::Image { data: "aW1n".to_string(), mime_type: "image/png".to_string() },
        ]);

        let request = serde_json::to_value(build_request(None, &context).unwrap()).unwrap();

        assert_eq!(
            request["messages"][0]["content"],
            json!([
                { "type": "text", "text": "Look at this:" },
                {
                    "type": "image",
                    "source": { "type": "base64", "media_type": "image/png", "data": "aW1n" },
                    "cache_control": { "type": "ephemeral" }
                }
            ])
        );
    }

    #[test]
    fn audio_input_is_unsupported() {
        let audio = ContentBlock::Audio { data: "YXVkaW8=".to_string(), mime_type: "audio/wav".to_string() };
        for content in [vec![ContentBlock::text("Listen:"), audio.clone()], vec![audio]] {
            let result = build_request(None, &user_context(content));

            assert!(matches!(result, Err(LlmError::UnsupportedContent(_))));
        }
    }

    #[test]
    fn test_role_enum_serialization() {
        use super::super::types::Role;

        // Test Role::User serialization
        let user_role = Role::User;
        let serialized = serde_json::to_string(&user_role).unwrap();
        assert_eq!(serialized, "\"user\"");

        // Test Role::Assistant serialization
        let assistant_role = Role::Assistant;
        let serialized = serde_json::to_string(&assistant_role).unwrap();
        assert_eq!(serialized, "\"assistant\"");

        // Test Role deserialization
        let user_role: Role = serde_json::from_str("\"user\"").unwrap();
        assert_eq!(user_role, Role::User);

        let assistant_role: Role = serde_json::from_str("\"assistant\"").unwrap();
        assert_eq!(assistant_role, Role::Assistant);
    }

    #[test]
    fn test_cache_type_enum_serialization() {
        use super::super::types::{CacheControl, CacheType};

        // Test CacheType::Ephemeral serialization
        let ephemeral_type = CacheType::Ephemeral;
        let serialized = serde_json::to_string(&ephemeral_type).unwrap();
        assert_eq!(serialized, "\"ephemeral\"");

        // Test CacheType deserialization
        let ephemeral_type: CacheType = serde_json::from_str("\"ephemeral\"").unwrap();
        assert_eq!(ephemeral_type, CacheType::Ephemeral);

        // Test CacheControl struct serialization
        let cache_control = CacheControl::ephemeral();
        let serialized = serde_json::to_string(&cache_control).unwrap();
        assert_eq!(serialized, "{\"type\":\"ephemeral\"}");

        // Test CacheControl struct deserialization
        let cache_control: CacheControl = serde_json::from_str("{\"type\":\"ephemeral\"}").unwrap();
        assert_eq!(cache_control.cache_type, CacheType::Ephemeral);
    }

    fn user_context(content: Vec<ContentBlock>) -> Context {
        Context::new(
            vec![ChatMessage::User { message_id: MessageId::new(), content, timestamp: IsoString::now() }],
            vec![],
        )
    }
}
