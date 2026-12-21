use super::types::{ApiError, FinishReason, Part, PartData, Response, UsageMetadata};
use crate::providers::response_stream::StreamAssembler;
use crate::{LlmResponse, ProviderError, Result, StopReason, TokenUsage, Tokens, ToolCallRequest};
use std::mem::take;
use uuid::Uuid;

pub(super) fn decoder() -> impl FnMut(String, &mut StreamAssembler<usize>) -> Result<Vec<LlmResponse>> {
    // The agent runs completed tools immediately, so calls are held until the turn finishes successfully.
    let mut held = Vec::new();
    move |data, turn| {
        let response: Response = serde_json::from_str(&data)?;
        if let Some(error) = response.error {
            return Err(stream_error(error).into());
        }
        if let Some(usage) = response.usage_metadata {
            turn.record_usage(usage.into());
        }
        if response.prompt_feedback.is_some_and(|feedback| feedback.block_reason.is_some()) {
            turn.stop(StopReason::ContentFilter);
            turn.allow_eof();
        }
        let mut responses = Vec::new();
        let Some(candidate) = response.candidates.into_iter().next() else { return Ok(responses) };
        for part in candidate.content.into_iter().flat_map(|content| content.parts) {
            let follows_call = part.function_call().is_some() || !held.is_empty();
            if follows_call { &mut held } else { &mut responses }.extend(decode_part(part, turn)?);
        }
        if let Some(reason) = candidate.finish_reason {
            turn.stop(stop_reason(&reason, !held.is_empty())?);
            turn.allow_eof();
            let finished = take(&mut held);
            if matches!(reason, FinishReason::Stop) {
                responses.extend(finished);
            }
        }
        Ok(responses)
    }
}

fn decode_part(mut part: Part, turn: &mut StreamAssembler<usize>) -> Result<Vec<LlmResponse>> {
    if let Some(PartData::FunctionCall(call)) = &mut part.data {
        if call.name.is_empty() {
            return Err(ProviderError::api("Incomplete Vertex function call").into());
        }
        let id = call.id.clone().unwrap_or_else(|| Uuid::new_v4().to_string());
        let arguments = serde_json::to_string(&take(&mut call.args))?;
        let request = ToolCallRequest { id: id.clone(), name: call.name.clone(), arguments };
        let mut responses = vec![LlmResponse::EncryptedReasoning { id, content: serde_json::to_string(&part)? }];
        responses.extend(turn.complete_tool_with(&0, request));
        return Ok(responses);
    }

    let mut responses = Vec::new();
    if let Some(PartData::Text(text)) = &part.data {
        responses.push(if part.thought { LlmResponse::reasoning(text) } else { LlmResponse::text(text) });
    }
    if part.thought_signature.is_some() {
        responses.push(LlmResponse::encrypted_reasoning("vertex:part", &serde_json::to_string(&part)?));
    }
    Ok(responses)
}

fn stop_reason(reason: &FinishReason, has_calls: bool) -> Result<StopReason> {
    use FinishReason::{
        Blocklist, MalformedFunctionCall, MaxTokens, ModelArmor, ProhibitedContent, Recitation, Safety, Spii, Stop,
        UnexpectedToolCall, Unknown,
    };
    match reason {
        Stop if has_calls => Ok(StopReason::ToolCalls),
        Stop => Ok(StopReason::EndTurn),
        MaxTokens => Ok(StopReason::Length),
        Safety | Recitation | Blocklist | ProhibitedContent | Spii | ModelArmor => Ok(StopReason::ContentFilter),
        MalformedFunctionCall | UnexpectedToolCall => {
            Err(ProviderError::api(format!("Vertex returned {reason:?}")).into())
        }
        Unknown(reason) => Ok(StopReason::Unknown(reason.clone())),
    }
}

fn stream_error(error: ApiError) -> ProviderError {
    ProviderError::from_http_status(error.code.unwrap_or(400), "Vertex stream failed").with_code(error.status)
}

impl From<UsageMetadata> for TokenUsage {
    fn from(usage: UsageMetadata) -> Self {
        let thoughts = usage.thoughts_token_count;
        let audio = usage.prompt_tokens_details.iter().find(|detail| detail.modality == "AUDIO");
        Self {
            reasoning_tokens: thoughts.map(Tokens::new),
            cache_read_tokens: usage.cached_content_token_count.map(Tokens::new),
            input_audio_tokens: audio.map(|detail| Tokens::new(detail.token_count)),
            ..Self::new(
                usage.prompt_token_count,
                usage.candidates_token_count.saturating_add(thoughts.unwrap_or_default()),
            )
        }
    }
}
