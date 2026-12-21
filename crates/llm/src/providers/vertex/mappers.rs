use super::types::{
    Blob, Content, FunctionCall, FunctionDeclaration, FunctionOutput, FunctionResponse, GenerationConfig, Part,
    PartData, Request, Role, ThinkingConfig, Tool,
};
use crate::assistant_reply::replays_encrypted_reasoning;
use crate::providers::turns::{Speaker, Turns};
use crate::{
    AssistantContent, AssistantReply, ChatMessage, ContentBlock, Context, LlmError, LlmModel, ReasoningEffort, Result,
    ToolCallError, ToolCallRequest, ToolCallResult, ToolDefinition, tool_result_media, tool_result_parts,
};

type ToolOutcome = std::result::Result<ToolCallResult, ToolCallError>;

pub(super) fn build_request(model: &LlmModel, context: &Context) -> Result<Request> {
    let effort = context.reasoning_effort();
    model.validate_reasoning_effort(effort)?;
    let settings = context.model_settings();
    if settings.temperature.is_some() {
        return Err(LlmError::InvalidArgument(format!("{model} does not support temperature")));
    }
    let (system, turns) = map_messages(model, context.messages())?;
    Ok(Request {
        system_instruction: (!system.is_empty()).then_some(Content { role: None, parts: system }),
        contents: turns.into_turns().map(|(speaker, parts)| Content { role: Some(role(speaker)), parts }).collect(),
        tools: map_tools(context.tools()),
        generation_config: GenerationConfig {
            thinking_config: ThinkingConfig {
                include_thoughts: true,
                thinking_level: (effort != ReasoningEffort::Default).then(|| effort.as_str().to_ascii_uppercase()),
            },
            max_output_tokens: settings.max_tokens,
            top_p: settings.top_p,
        },
    })
}

fn map_messages(model: &LlmModel, messages: &[ChatMessage]) -> Result<(Vec<Part>, Turns<Part>)> {
    let mut system = Vec::new();
    let mut turns = Turns::default();
    for (index, message) in messages.iter().enumerate() {
        match message {
            ChatMessage::System { content, .. } => system.push(Part::text(content)),
            ChatMessage::User { content, .. } => turns.user(content.iter().map(content_part).collect()),
            ChatMessage::Assistant { model: author, content, .. } => {
                let parts = assistant_parts(content, replays_encrypted_reasoning(author.as_ref(), Some(model)))?;
                let native_ids: Vec<_> =
                    parts.iter().filter_map(Part::function_call).map(|call| call.id.clone()).collect();
                turns.assistant(parts);
                // Gemini may omit call IDs and then matches results by order, but parallel tools finish in any order.
                for (call, native_id) in content.tool_calls().zip(native_ids) {
                    let mut results = messages[index + 1..].iter().map_while(as_tool_result);
                    if let Some(result) = results.find(|result| tool_result_parts(result).0 == call.id) {
                        turns.tool_result(function_response(call, native_id, result));
                    }
                }
            }
            ChatMessage::ToolCallResult(_) => {}
            ChatMessage::Summary { .. } | ChatMessage::Error { .. } => {
                if let Some(note) = message.as_user_note() {
                    turns.user(vec![Part::text(note)]);
                }
            }
        }
    }
    Ok((system, turns))
}

fn assistant_parts(reply: &AssistantReply, replay_signatures: bool) -> Result<Vec<Part>> {
    let mut parts = Vec::new();
    let mut saved_call = None;
    for block in reply.blocks() {
        match block {
            AssistantContent::Text { text } => parts.push(Part::text(text)),
            AssistantContent::Reasoning { encrypted: Some(encrypted), .. } if replay_signatures => {
                let part: Part = serde_json::from_str(&encrypted.content)?;
                if part.function_call().is_some() {
                    saved_call = Some((encrypted.id.as_str(), part));
                } else {
                    split_signed_text(&mut parts, &part);
                    parts.push(part);
                }
            }
            AssistantContent::Reasoning { .. } => {}
            AssistantContent::ToolCall(call) => {
                let saved = saved_call.take().filter(|(id, _)| *id == call.id).map(|(_, part)| part);
                let mut part = call_part(call, saved.unwrap_or_default());
                // Gemini rejects a step whose first call is unsigned, as calls made by another model are.
                if part.thought_signature.is_none() && !parts.iter().any(|part| part.function_call().is_some()) {
                    part.thought_signature = Some("skip_thought_signature_validator".into());
                }
                parts.push(part);
            }
        }
    }
    Ok(parts)
}

/// `AssistantReply` merges streamed text, but Gemini wants a signed part back exactly as it was sent.
fn split_signed_text(parts: &mut Vec<Part>, signed: &Part) {
    let (Some(PartData::Text(suffix)), false) = (&signed.data, signed.thought) else { return };
    let Some(Part { data: Some(PartData::Text(text)), thought_signature: None, .. }) = parts.last_mut() else { return };
    if let Some(prefix) = text.strip_suffix(suffix.as_str()).map(str::len) {
        text.truncate(prefix);
    }
    if text.is_empty() {
        parts.pop();
    }
}

fn call_part(call: &ToolCallRequest, saved: Part) -> Part {
    let id = saved.function_call().and_then(|call| call.id.clone());
    let args = serde_json::from_str(&call.arguments).unwrap_or_default();
    Part { data: Some(PartData::FunctionCall(FunctionCall { id, name: call.name.clone(), args })), ..saved }
}

fn function_response(call: &ToolCallRequest, id: Option<String>, result: &ToolOutcome) -> Part {
    let (_, text, failed) = tool_result_parts(result);
    let output = if failed { FunctionOutput::Error } else { FunctionOutput::Output };
    let parts = tool_result_media(result).iter().map(content_part).collect();
    PartData::FunctionResponse(FunctionResponse { id, name: call.name.clone(), response: output(text.into()), parts })
        .into()
}

fn as_tool_result(message: &ChatMessage) -> Option<&ToolOutcome> {
    match message {
        ChatMessage::ToolCallResult(result) => Some(result),
        _ => None,
    }
}

fn map_tools(tools: &[ToolDefinition]) -> Vec<Tool> {
    let declare = |tool: &ToolDefinition| FunctionDeclaration {
        name: tool.name.clone(),
        description: tool.description.clone(),
        parameters_json_schema: tool.parameters.clone(),
    };
    if tools.is_empty() {
        return Vec::new();
    }
    vec![Tool { function_declarations: tools.iter().map(declare).collect() }]
}

fn role(speaker: Speaker) -> Role {
    match speaker {
        Speaker::User => Role::User,
        Speaker::Assistant => Role::Model,
    }
}

fn content_part(block: &ContentBlock) -> Part {
    match block {
        ContentBlock::Text { text } => Part::text(text),
        ContentBlock::Image { data, mime_type } | ContentBlock::Audio { data, mime_type } => {
            PartData::InlineData(Blob { mime_type: mime_type.clone(), data: data.clone() }).into()
        }
    }
}
