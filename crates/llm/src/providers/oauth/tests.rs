use crate::ProviderConnectionOverride as Override;
use crate::parser::ModelProviderParser;
use crate::providers::test_capture_server::{CaptureServer, CapturedRequest, hello_context};
use crate::testing::assistant_message;
use crate::{Context, LlmError, ProviderConnectionOverrides, StreamingModelProvider};
use aether_auth::{MemoryCredentialStore, OAuthCredential, OAuthCredentialStorage};
use futures::{StreamExt, TryStreamExt};
use std::sync::Arc;

#[cfg(feature = "codex")]
use crate::providers::test_capture_server::{ProviderFixture, SocketBehavior};
#[cfg(feature = "codex")]
use crate::{ChatMessage, LlmModel, ReasoningEffort, ResponsesTransport};
#[cfg(feature = "codex")]
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

#[cfg(feature = "codex")]
#[tokio::test]
async fn codex_validates_every_subscription_model_before_authentication() {
    let store: Arc<dyn OAuthCredentialStorage> = Arc::new(MemoryCredentialStore::new());
    let parser = ModelProviderParser::default().with_oauth_store(&store);
    let mut context = hello_context();
    context.set_reasoning_effort(ReasoningEffort::Disabled);
    for model in LlmModel::all().iter().filter(|model| model.oauth_provider_id() == Some("codex")) {
        let (provider, _) = parser.parse(&model.to_string(), &ProviderConnectionOverrides::default()).await.unwrap();
        let error = provider.stream_response(&context).try_collect::<Vec<_>>().await.unwrap_err();
        assert!(matches!(error, LlmError::ReasoningValidation(_)), "{model}: {error:?}");
        assert!(!error.is_retryable());
    }
}

#[cfg(feature = "codex")]
#[tokio::test]
async fn codex_rejects_invalid_jwts() {
    for (token, reason) in [
        ("invalid", "3 dot-separated parts"),
        ("header.%%%.signature", "decode payload"),
        ("header.bm90LWpzb24.signature", "parse payload"),
        ("header.e30.signature", "missing chatgpt_account_id"),
    ] {
        let fixture = ProviderFixture::builder(&crate::providers::generic::CODEX)
            .credential(OAuthCredential::new("client", token))
            .build()
            .await;
        let error = fixture.provider.stream_response(&hello_context()).try_collect::<Vec<_>>().await.unwrap_err();
        assert!(matches!(&error, LlmError::InvalidJwt(message) if message.contains(reason)), "{error:?}");
    }
}

#[cfg(feature = "codex")]
#[tokio::test]
async fn codex_routes_by_affinity_and_preserves_subscription_identity() {
    let mut server = CaptureServer::start_responses().await;
    let (store, parser) = authenticated("codex", &jwt("account-1"));
    let mut connection = Override::url(&server.base_url);
    let luna = parse(&parser, "codex:gpt-6-luna", connection.clone()).await;
    let mut context = hello_context();
    context.set_prompt_cache_key(Some("prefix-abc".into()));
    context.set_session_affinity_key(Some("session-abc".into()));
    context.set_reasoning_effort(ReasoningEffort::Max);
    let request = send(&mut server, &*luna, &context).await;
    assert_eq!(request.headers["originator"], "codex_cli_rs");
    assert_eq!(request.headers["version"], "0.177.1");
    assert_eq!(request.headers["accept"], "text/event-stream");
    assert!(!request.headers.contains_key("openai-beta"));
    assert!(!request.headers.contains_key("x-openai-internal-codex-responses-lite"));
    assert_eq!(request.headers["session-id"], "session-abc");
    assert_eq!(request.body["prompt_cache_key"], "session-abc");
    assert_eq!(request.body["model"], "gpt-6-luna");
    assert_eq!(request.body["reasoning"]["effort"], "max");

    connection.request_model = Some("codex-deployment".into());
    let provider = parse(&parser, "codex:gpt-5.5", connection).await;
    assert_eq!(provider.display_name(), "Codex (gpt-5.5)");
    assert_eq!(provider.context_window(), Some(272_000));
    context.set_session_affinity_key(None);
    context.set_reasoning_effort(ReasoningEffort::Default);
    let request = send(&mut server, &*provider, &context).await;
    assert_eq!(request.body["model"], "codex-deployment");
    assert_eq!(request.body["reasoning"]["effort"], "medium");
    assert_eq!(request.body["reasoning"]["summary"], "auto");
    assert!(!request.headers.contains_key("session-id"));
    assert!(request.body.get("prompt_cache_key").is_none());
    logout(&*store, &parser, &*provider).await;
}

#[cfg(feature = "codex")]
#[tokio::test]
async fn codex_reuses_the_socket_until_the_account_changes() {
    let mut server = CaptureServer::start_responses_with_sockets(SocketBehavior::Remembers).await;
    let (store, parser) = authenticated("codex", &jwt("account-1"));
    let mut connection = Override::url(&server.base_url);
    connection.transport = Some(ResponsesTransport::WebSocket);
    let provider = parse(&parser, "codex:gpt-5.5", connection).await;
    let mut context = hello_context();
    context.set_session_affinity_key(Some("session-abc".into()));
    for (account, socket, previous) in
        [("account-1", 0, None), ("account-1", 0, Some("resp_0_0")), ("account-2", 1, None)]
    {
        let token = jwt(account);
        store.save_credential("codex", OAuthCredential::new("client", &token)).await.unwrap();
        parser.forget_cached_credentials().await;
        let request = send(&mut server, &*provider, &context).await;
        assert_eq!(request.socket, Some(socket));
        assert_eq!(request.headers["authorization"], format!("Bearer {token}"));
        assert_eq!(request.headers["chatgpt-account-id"], account);
        assert_eq!(request.headers["session-id"], "session-abc");
        assert_eq!(request.body["previous_response_id"].as_str(), previous);
        context.add_message(assistant_message().text("hi").build());
        context.add_message(ChatMessage::user("Again?"));
    }
}

#[cfg(feature = "grok")]
#[tokio::test]
async fn grok_replays_encrypted_reasoning_and_tools_and_forgets_credentials() {
    let mut server = CaptureServer::start_responses().await;
    let (store, parser) = authenticated("grok-build", "subscription");
    let spec = "grok-build:grok-4.7";
    let provider = parse(&parser, spec, Override::url(&server.base_url)).await;
    let mut context = hello_context();
    context.add_message(
        assistant_message().model(spec).encrypted_reasoning("r1", "opaque").tool_call("c1", "read", "{}").build(),
    );
    context.add_message(crate::testing::tool_result("c1", "read", "{}", "contents"));
    let request = send(&mut server, &*provider, &context).await;
    assert_eq!(request.headers["authorization"], "Bearer subscription");
    assert!(!request.headers.contains_key("chatgpt-account-id"));
    assert_eq!(request.body["model"], "grok-4.7");
    let input = &request.body["input"];
    assert_eq!(input[1]["encrypted_content"], "opaque");
    for item in [&input[2], &input[3]] {
        assert_eq!(item["call_id"], "c1");
    }
    logout(&*store, &parser, &*provider).await;
}

#[cfg(feature = "grok")]
#[tokio::test]
async fn rejected_subscription_token_is_not_reused_by_other_models() {
    use crate::providers::test_capture_server::ResponseSpec;
    let failed = CaptureServer::start_with_spec(ResponseSpec::sse("unauthorized").with_status(401)).await;
    let mut server = CaptureServer::start_responses().await;
    let (store, parser) = authenticated("grok-build", "expired");
    let old = parse(&parser, "grok-build:grok-4.7", Override::url(&failed.base_url)).await;
    let other = parse(&parser, "grok-build:grok-4.6", Override::url(&server.base_url)).await;
    let first = send(&mut server, &*other, &hello_context()).await;
    assert_eq!(first.headers["authorization"], "Bearer expired");
    store.save_credential("grok-build", OAuthCredential::new("client", "replacement")).await.unwrap();
    assert!(old.stream_response(&hello_context()).try_collect::<Vec<_>>().await.is_err());
    let next = send(&mut server, &*other, &hello_context()).await;
    assert_eq!(next.headers["authorization"], "Bearer replacement");
}

#[cfg(feature = "codex")]
fn jwt(account: &str) -> String {
    let payload = serde_json::json!({"https://api.openai.com/auth": {"chatgpt_account_id": account}});
    format!("header.{}.signature", URL_SAFE_NO_PAD.encode(payload.to_string()))
}

fn authenticated(id: &str, token: &str) -> (Arc<dyn OAuthCredentialStorage>, ModelProviderParser) {
    let store: Arc<dyn OAuthCredentialStorage> =
        Arc::new(MemoryCredentialStore::new().with_credential(id, OAuthCredential::new("client", token)));
    let parser = ModelProviderParser::default().with_oauth_store(&store);
    (store, parser)
}

async fn parse(parser: &ModelProviderParser, spec: &str, connection: Override) -> Box<dyn StreamingModelProvider> {
    let id = spec.split_once(':').unwrap().0;
    let connections = ProviderConnectionOverrides::new([(id.into(), connection)].into());
    let (provider, identity) = parser.parse(spec, &connections).await.unwrap();
    assert_eq!(identity.oauth_provider_id(), Some(id));
    assert_eq!(provider.model().unwrap().to_string(), spec);
    provider
}

async fn send(server: &mut CaptureServer, provider: &dyn StreamingModelProvider, context: &Context) -> CapturedRequest {
    provider.stream_response(context).try_collect::<Vec<_>>().await.unwrap();
    server.captured().await
}

async fn logout(
    store: &dyn OAuthCredentialStorage,
    parser: &ModelProviderParser,
    provider: &dyn StreamingModelProvider,
) {
    let model = provider.model().unwrap();
    store.delete(model.oauth_provider_id().unwrap()).await.unwrap();
    parser.forget_cached_credentials().await;
    let error = provider.stream_response(&hello_context()).next().await.unwrap().unwrap_err();
    let expected = format!("No {} OAuth credentials found", model.provider_display_name());
    assert!(matches!(&error, LlmError::OAuthError(message) if message.contains(&expected)), "{error}");
}
