use super::*;
use crate::providers::test_capture_server::{CaptureServer, CapturedRequest, ResponseSpec, hello_context};
use crate::testing::{assistant_message, tool_error, tool_result_with_media};
use crate::{
    AssistantReply, ChatMessage, ContentBlock, LlmResponse, MessageId, ReasoningEffort, StopReason, ToolCallResult,
    ToolDefinition,
};
use futures::StreamExt;
use google_cloud_auth::credentials::{
    CacheableResource, CredentialsProvider, EntityTag, api_key_credentials, testing::error_credentials,
};
use google_cloud_auth::errors::CredentialsError;
use reqwest::header::HeaderMap;
use serde_json::json;
use std::future::ready;
use tokio::time::Instant;

const PARALLEL_CALLS: &str = include_str!("../../../tests/fixtures/vertex/parallel.sse");

#[tokio::test]
async fn native_stream_maps_to_llm_responses() {
    let mut vertex = VertexFixture::new(ResponseSpec::sse(PARALLEL_CALLS)).await;
    let tool = ToolDefinition::new("read", "read file", json!({ "type": "object" }));
    let mut context = Context::new(vec![ChatMessage::system("system"), ChatMessage::user("read")], vec![tool]);
    context.set_reasoning_effort(ReasoningEffort::Xhigh);

    let (request, events) = vertex.run(&context).await;

    assert_eq!(request.headers["x-goog-api-key"], "test-key");
    assert!(request.path.ends_with("/publishers/google/models/gemini-4-neon:streamGenerateContent"));
    assert_eq!(
        request.body,
        json!({
            "systemInstruction": { "parts": [{ "text": "system" }] },
            "contents": [{ "role": "user", "parts": [{ "text": "read" }] }],
            "tools": [{ "functionDeclarations": [
                { "name": "read", "description": "read file", "parametersJsonSchema": { "type": "object" } }
            ] }],
            "generationConfig": { "thinkingConfig": { "includeThoughts": true, "thinkingLevel": "XHIGH" } }
        })
    );
    let events = events.into_iter().map(Result::unwrap).collect::<Vec<_>>();
    let reply = reply(&events);
    assert_eq!((reply.reasoning().as_str(), reply.text().as_str()), ("Check", "Read both"));
    let [.., LlmResponse::Usage { tokens }, done] = events.as_slice() else { panic!("{events:?}") };
    assert_eq!((tokens.input_tokens.get(), tokens.output_tokens.get()), (20, 18));
    assert_eq!(tokens.cache_read_tokens, Some(5.into()));
    assert_eq!(done, &LlmResponse::done_with_stop_reason(StopReason::ToolCalls));
}

#[tokio::test]
async fn saved_history_replays_signed_parts_and_orders_results_by_call() {
    let mut vertex = VertexFixture::new(ResponseSpec::sse(PARALLEL_CALLS)).await;
    let mut context = hello_context();
    let (_, events) = vertex.run(&context).await;
    let reply = reply(&events.into_iter().map(Result::unwrap).collect::<Vec<_>>());
    let mut results = reply
        .tool_calls()
        .cloned()
        .map(|call| {
            let result = format!("read {}", call.arguments);
            Ok(ToolCallResult { id: call.id, name: call.name, arguments: call.arguments, result, media: vec![] })
        })
        .collect::<Vec<_>>();
    results.reverse();
    context.add_message(ChatMessage::assistant_reply(MessageId::new(), vertex.provider.model(), reply, &results));
    for result in results {
        context.add_message(ChatMessage::ToolCallResult(result));
    }
    let saved = serde_json::to_string(&context).unwrap();

    let (request, _) = vertex.run(&serde_json::from_str(&saved).unwrap()).await;

    assert_eq!(
        request.body["contents"].as_array().unwrap()[1..],
        [
            json!({ "role": "model", "parts": [
                { "text": "Read " },
                { "text": "both", "thoughtSignature": "text-sig" },
                { "functionCall": { "name": "read", "args": { "path": "a" } }, "thoughtSignature": "call-sig" },
                { "functionCall": { "id": "native", "name": "read", "args": { "path": "b" } } }
            ] }),
            json!({ "role": "user", "parts": [
                { "functionResponse": { "name": "read", "response": { "output": r#"read {"path":"a"}"# } } },
                { "functionResponse": { "id": "native", "name": "read", "response": { "output": r#"read {"path":"b"}"# } } }
            ] })
        ]
    );
}

#[tokio::test]
async fn calls_from_another_model_skip_signature_validation() {
    let mut vertex = VertexFixture::new(ResponseSpec::sse("")).await;
    let reply = assistant_message()
        .model("anthropic:claude-sonnet-4-6")
        .encrypted_reasoning("msg_1", "claude thinking")
        .tool_call("call_1", "read", "{}")
        .tool_call("call_2", "read", "{}")
        .build();
    let image = tool_result_with_media("call_1", "read", "{}", "ok", vec![ContentBlock::image("aW1n", "image/png")]);
    let context = Context::new(vec![reply, tool_error("call_2", "read", "missing"), image], vec![]);

    let (request, _) = vertex.run(&context).await;

    assert_eq!(
        request.body["contents"],
        json!([
            { "role": "model", "parts": [
                {
                    "functionCall": { "name": "read", "args": {} },
                    "thoughtSignature": "skip_thought_signature_validator"
                },
                { "functionCall": { "name": "read", "args": {} } }
            ] },
            { "role": "user", "parts": [
                { "functionResponse": {
                    "name": "read",
                    "response": { "output": "ok" },
                    "parts": [{ "inlineData": { "mimeType": "image/png", "data": "aW1n" } }]
                } },
                { "functionResponse": { "name": "read", "response": { "error": "missing" } } }
            ] }
        ])
    );
}

#[tokio::test]
async fn unfinished_turns_never_release_tool_calls() {
    for (finish, stop_reason) in [("", None), (r#","finishReason":"MAX_TOKENS""#, Some(StopReason::Length))] {
        let call = r#"{"content":{"parts":[{"functionCall":{"name":"write"}}]}"#;
        let body = format!("data: {{\"candidates\":[{call}{finish}}}]}}\n\n");

        let (_, events) = VertexFixture::new(ResponseSpec::sse(&body)).await.run(&hello_context()).await;

        assert!(!events.iter().any(|event| matches!(event, Ok(LlmResponse::ToolRequestComplete { .. }))), "{events:?}");
        match stop_reason {
            Some(reason) => {
                assert_eq!(events.last().unwrap().as_ref().unwrap(), &LlmResponse::done_with_stop_reason(reason));
            }
            None => assert!(events.last().unwrap().as_ref().unwrap_err().is_retryable()),
        }
    }
}

#[tokio::test]
async fn nameless_tool_call_is_an_error() {
    let body =
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{}}]},\"finishReason\":\"STOP\"}]}\n\n";

    let (_, events) = VertexFixture::new(ResponseSpec::sse(body)).await.run(&hello_context()).await;

    assert!(matches!(events.last(), Some(Err(LlmError::Provider(_)))), "{events:?}");
}

#[tokio::test]
async fn capacity_errors_are_retryable() {
    let error = r#"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED"}}"#;
    for spec in [ResponseSpec::sse(error).with_status(429), ResponseSpec::sse(&format!("data: {error}\n\n"))] {
        let (_, events) = VertexFixture::new(spec).await.run(&hello_context()).await;

        let error = events.last().unwrap().as_ref().unwrap_err();
        assert!(error.is_retryable());
        assert_eq!(error.provider().unwrap().code.as_deref(), Some("RESOURCE_EXHAUSTED"));
    }
}

#[tokio::test(start_paused = true)]
async fn credential_failures_explain_their_cause() {
    for retryable in [true, false] {
        let mut vertex = VertexFixture::new(ResponseSpec::sse("")).await;
        vertex.provider.credentials = error_credentials(retryable);
        let cause = vertex.provider.credentials.headers(http::Extensions::new()).await.unwrap_err().to_string();

        let events = vertex.provider.stream_response(&hello_context()).collect::<Vec<_>>().await;

        let error = events.last().unwrap().as_ref().unwrap_err();
        assert!(error.to_string().contains(&cause), "{error}");
        assert!(error.to_string().contains("gcloud auth application-default login"), "{error}");
        assert_eq!(error.is_retryable(), retryable);
        assert!(vertex.server.drain().is_empty());
    }
}

#[tokio::test]
async fn unsupported_effort_is_rejected_before_inference() {
    let mut vertex = VertexFixture::new(ResponseSpec::sse("")).await;
    let mut context = hello_context();
    context.set_reasoning_effort(ReasoningEffort::Xhigh);

    let events = vertex.provider.with_model("gemini-4-argon").stream_response(&context).collect::<Vec<_>>().await;

    assert!(matches!(events.as_slice(), [Err(LlmError::ReasoningValidation(_))]), "{events:?}");
    assert!(vertex.server.drain().is_empty());
}

#[tokio::test]
async fn blocked_prompt_is_a_content_filter_stop() {
    let blocked = ResponseSpec::sse("data: {\"promptFeedback\":{\"blockReason\":\"SAFETY\"}}\n\n");

    let (_, events) = VertexFixture::new(blocked).await.run(&hello_context()).await;

    let done = events.last().unwrap().as_ref().unwrap();
    assert_eq!(done, &LlmResponse::done_with_stop_reason(StopReason::ContentFilter));
}

#[test]
fn google_credentials_are_never_sent_to_a_custom_endpoint() {
    let connection =
        ProviderConnectionConfig { base_url: Some("https://example.invalid".into()), ..Default::default() };
    assert!(matches!(VertexProvider::new(&connection), Err(LlmError::InvalidArgument(_))));
}

#[test]
fn each_location_uses_its_documented_host() {
    for (location, host) in [
        ("global", "aiplatform.googleapis.com"),
        ("us-central1", "us-central1-aiplatform.googleapis.com"),
        ("us", "aiplatform.us.rep.googleapis.com"),
        ("eu", "aiplatform.eu.rep.googleapis.com"),
    ] {
        assert_eq!(api_host(location), host);
    }
}

#[tokio::test(start_paused = true)]
async fn authorization_outlasts_a_cached_transient_failure() {
    let credentials = FakeCredentials::failing_for(Duration::from_secs(10));

    assert!(auth::headers(&credentials).await.is_ok());
}

/// Returns the same transient failure until its next token refresh, as the Google credentials cache does.
#[derive(Debug)]
struct FakeCredentials {
    refreshed_at: Instant,
}

impl FakeCredentials {
    fn failing_for(duration: Duration) -> Credentials {
        Self { refreshed_at: Instant::now() + duration }.into()
    }
}

impl CredentialsProvider for FakeCredentials {
    fn headers(
        &self,
        _extensions: http::Extensions,
    ) -> impl Future<Output = std::result::Result<CacheableResource<HeaderMap>, CredentialsError>> + Send {
        ready(if Instant::now() < self.refreshed_at {
            Err(CredentialsError::from_msg(true, "token exchange failed"))
        } else {
            Ok(CacheableResource::New { entity_tag: EntityTag::new(), data: HeaderMap::new() })
        })
    }
}

struct VertexFixture {
    provider: VertexProvider,
    server: CaptureServer,
}

impl VertexFixture {
    async fn new(spec: ResponseSpec) -> Self {
        let server = CaptureServer::start_with_spec(spec).await;
        let provider = VertexProvider {
            client: http_client(),
            credentials: api_key_credentials::Builder::new("test-key").build(),
            base: format!("{}/v1/projects/test/locations/global/publishers/google/models", server.base_url),
            model: "gemini-4-neon".into(),
            idle_timeout: ProviderConnectionConfig::default().idle_timeout,
        };
        Self { provider, server }
    }

    async fn run(&mut self, context: &Context) -> (CapturedRequest, Vec<Result<LlmResponse>>) {
        let events = self.provider.stream_response(context).collect().await;
        (self.server.captured().await, events)
    }
}

fn reply(events: &[LlmResponse]) -> AssistantReply {
    let mut reply = AssistantReply::default();
    for event in events {
        reply.push(event);
    }
    reply
}
