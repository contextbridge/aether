use aether_auth::OAuthCredentialStorage;
use aether_cli::acp::testing::AcpTestHarness;
use agent_client_protocol::{schema::ProtocolVersion, v2::schema as acp};
use foxfire_acp::aether::{AetherCapabilities, AetherMeta};
use llm::testing::FakeLlmProvider;
use mcp_utils::gateway::ServerSpec;
use mcp_utils::testing::FakeMcpServer;
use serde_json::json;

#[tokio::test(flavor = "current_thread")]
async fn initialize_exposes_only_v2_nested_capabilities() {
    AcpTestHarness::run(|harness| async move {
        let response = harness.initialize_response;
        assert_eq!(response.protocol_version, ProtocolVersion::V2);
        assert_eq!(response.info.name, "Aether");
        assert!(response.meta.is_none());
        let wire = serde_json::to_value(&response).unwrap();
        let meta = AetherCapabilities::of(&response.capabilities);
        let every_extension = AetherCapabilities { prompt_search: true, session_preview: true, workspace_move: true };
        assert_eq!(meta, every_extension, "aether advertises every extension its clients gate on");
        assert!(response.capabilities.auth.as_ref().is_some_and(|auth| auth.status.is_some()));
        assert!(response.auth_methods.iter().all(|method| method.description().is_none()));
        let session = response.capabilities.session.unwrap();
        assert!(session.title.is_some());
        let prompt = session.prompt.unwrap();
        assert!(prompt.embedded_context.is_some() && prompt.image.is_some() && prompt.audio.is_some());
        assert!(session.mcp.as_ref().unwrap().stdio.is_some());
        assert!(session.mcp.as_ref().unwrap().http.is_some());
        assert!(session.mcp.as_ref().unwrap().acp.is_some());
        assert_eq!(AetherCapabilities::from_meta(prompt.meta.as_ref()), AetherCapabilities::default());
        for key in ["loadSession", "list", "resume", "close", "sse", "gitDiff", "workspaceStatus"] {
            assert!(!wire.to_string().contains(&format!("\"{key}\":")));
        }
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn login_and_logout_publish_credential_and_config_state() {
    AcpTestHarness::run(|mut harness| async move {
        let session = harness.switching().start().await;
        harness.oauth_store.save("unrelated-provider", json!({"token": "preserved"})).await.unwrap();
        assert!(!harness.oauth_store.contains("codex"));
        let codex = login_label(&harness.initialize_response, "codex");
        let grok = login_label(&harness.initialize_response, "grok-build");
        assert_ne!(codex, grok);
        assert!(!harness.initialize_response.auth_methods.iter().any(|m| m.method_id().0.as_ref() == "xai"));
        assert!(harness.client_cx.send_request(acp::LoginAuthRequest::new("xai")).block_task().await.is_err());
        assert!(!harness.oauth_store.contains("xai"));
        assert!(!harness.oauth_store.contains("grok-build"));
        let status = harness.client_cx.send_request(acp::AuthStatusRequest::new()).block_task().await.unwrap();
        assert!(!signed_in(&status.accounts, &grok));
        assert!(!signed_in(&status.accounts, &codex));

        harness.client_cx.send_request(acp::LoginAuthRequest::new("grok-build")).block_task().await.unwrap();
        assert!(harness.oauth_store.contains("grok-build"));
        assert!(!harness.oauth_store.contains("codex"));
        let update = harness.peer.next_auth_status_update().await;
        assert!(signed_in(&update.accounts, &grok));
        assert!(!signed_in(&update.accounts, &codex));
        let grok_config = next_config(&mut harness, session.session_id()).await;

        harness.client_cx.send_request(acp::LoginAuthRequest::new("codex")).block_task().await.unwrap();
        assert!(harness.oauth_store.contains("codex"));
        let update = harness.peer.next_auth_status_update().await;
        assert_eq!(update.state, acp::AuthState::Authenticated);
        assert!(signed_in(&update.accounts, &codex));
        let status = harness.client_cx.send_request(acp::AuthStatusRequest::new()).block_task().await.unwrap();
        assert!(signed_in(&status.accounts, &codex));
        assert!(signed_in(&status.accounts, &grok));
        let logged_in = next_config(&mut harness, session.session_id()).await;

        harness.client_cx.send_request(acp::LogoutAuthRequest::new()).block_task().await.unwrap();
        assert!(harness.oauth_store.load("codex").await.unwrap().is_none());
        assert!(harness.oauth_store.contains("unrelated-provider"));
        assert!(!harness.oauth_store.contains("grok-build"));
        let update = harness.peer.next_auth_status_update().await;
        assert!(!signed_in(&update.accounts, &codex));
        assert!(!signed_in(&update.accounts, &grok));
        let logged_out = next_config(&mut harness, session.session_id()).await;
        assert_ne!(grok_config, logged_out);
        assert_ne!(grok_config, logged_in);
        assert_ne!(logged_in, logged_out, "credential state changes the model login hints");
        let wire = serde_json::to_value(logged_out).unwrap();
        assert!(wire.to_string().contains("Needs login"));
        assert!(
            wire.as_array()
                .unwrap()
                .iter()
                .all(|option| option.get("configId").is_some() && option.get("id").is_none())
        );

        harness.client_cx.send_request(acp::LogoutAuthRequest::new()).block_task().await.unwrap();
        assert!(!harness.oauth_store.contains("codex"), "logout is idempotent");
        assert!(harness.client_cx.send_request(acp::LoginAuthRequest::new("unknown")).block_task().await.is_err());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn resume_accepts_empty_or_omitted_lists_and_rejects_unknown_cursors() {
    AcpTestHarness::run(|harness| async move {
        harness.transcript("saved").save();
        for wire in [
            json!({"sessionId": "saved", "cwd": "/tmp"}),
            json!({"sessionId": "saved", "cwd": "/tmp", "additionalDirectories": [], "mcpServers": []}),
        ] {
            let request: acp::ResumeSessionRequest = serde_json::from_value(wire).unwrap();
            harness.client_cx.send_request(request).block_task().await.unwrap();
            harness.client_cx.send_request(acp::CloseSessionRequest::new("saved")).block_task().await.unwrap();
        }
        let request: acp::ResumeSessionRequest = serde_json::from_value(
            json!({"sessionId": "saved", "cwd": "/tmp", "replayFrom": {"type": "future_cursor"}}),
        )
        .unwrap();
        assert!(harness.client_cx.send_request(request).block_task().await.is_err());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn set_title_renames_a_stored_session_in_the_session_list() {
    AcpTestHarness::run(|harness| async move {
        harness.transcript("saved").prompt("first prompt").save();

        let response = harness
            .client_cx
            .send_request(acp::SetSessionTitleRequest::new("saved", "  Release notes  "))
            .block_task()
            .await
            .unwrap();
        let listed = harness.client_cx.send_request(acp::ListSessionsRequest::new()).block_task().await.unwrap();

        assert_eq!(response.title, "Release notes");
        assert_eq!(listed.sessions[0].title.as_deref(), Some("Release notes"));
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn set_title_rejects_blank_titles_and_unknown_sessions() {
    AcpTestHarness::run(|harness| async move {
        harness.transcript("saved").save();

        let blank = harness.client_cx.send_request(acp::SetSessionTitleRequest::new("saved", " ")).block_task().await;
        let unknown =
            harness.client_cx.send_request(acp::SetSessionTitleRequest::new("missing", "Title")).block_task().await;

        assert_eq!(blank.unwrap_err().code, acp::ErrorCode::InvalidParams);
        assert_eq!(unknown.unwrap_err().code, acp::ErrorCode::ResourceNotFound);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn close_cannot_stop_a_replacement_session() {
    AcpTestHarness::run(|harness| async move {
        for id in ["original", "replacement"] {
            harness.transcript(id).save();
        }
        let client = &harness.client_cx;
        let resume = |id| client.send_request(acp::ResumeSessionRequest::new(id, "/tmp")).block_task();
        let close = |id| client.send_request(acp::CloseSessionRequest::new(id)).block_task();
        let mut startup = harness.pause_next_runtime();
        let original = resume("original");
        startup.wait_until_started().await;
        let closing = close("original");
        let replacement = resume("replacement");
        // A later, independent request lets both lifecycle handlers queue behind startup.
        client.send_request(acp::AuthStatusRequest::new()).block_task().await.unwrap();
        startup.finish(true);
        original.await.unwrap();
        closing.await.unwrap();
        replacement.await.unwrap();
        close("replacement").await.expect("only the original session was closed");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn client_elicitation_capabilities_reach_mcp_discovery() {
    for (form, url) in [(false, false), (true, false), (false, true)] {
        let elicitation = acp::ElicitationCapabilities::new()
            .form(form.then(acp::ElicitationFormCapabilities::new))
            .url(url.then(acp::ElicitationUrlCapabilities::new));
        let client = acp::ClientCapabilities::new().elicitation(elicitation);
        AcpTestHarness::run_with_client(client, |harness| async move {
            let server = FakeMcpServer::new();
            let state = server.state();
            harness.add_mcp_server(ServerSpec::in_process("discovery", server));
            harness.switching().start().await;
            let advertised = state.client_capabilities().unwrap().elicitation.unwrap_or_default();
            assert_eq!((advertised.form.is_some(), advertised.url.is_some()), (form, url));
        })
        .await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn media_requires_support_from_every_selected_model() {
    AcpTestHarness::run(|harness| async move {
        let image = acp::ContentBlock::Image(acp::ImageContent::new("aW1n", "image/png"));
        let audio = acp::ContentBlock::Audio(acp::AudioContent::new("YXVkaW8=", "audio/wav"));
        for (id, model, media) in [
            ("text", "deepseek:deepseek-v4-pro", image.clone()),
            ("image", "anthropic:claude-sonnet-4-6", audio.clone()),
        ] {
            let session = harness.session(id, FakeLlmProvider::new(vec![])).model(model).insert().await;
            assert_eq!(harness.prompt(&session, media).await.unwrap_err().code, acp::ErrorCode::InvalidParams);
        }
        let session = harness.switching().start().await;
        let model = "anthropic:claude-sonnet-4-6,bedrock:mistral.voxtral-small-24b-2507";
        let change = acp::SetSessionConfigOptionRequest::new(session.session_id().clone(), "model", model);
        harness.client_cx.send_request(change).block_task().await.unwrap();
        for media in [image, audio] {
            assert_eq!(
                harness.prompt(session.session_id(), media).await.unwrap_err().code,
                acp::ErrorCode::InvalidParams
            );
        }
    })
    .await;
}

fn login_label(initialize: &acp::InitializeResponse, id: &str) -> String {
    let mut methods = initialize.auth_methods.iter().filter(|method| method.method_id().0.as_ref() == id);
    let label = methods.next().expect("expected login method").name().to_owned();
    assert!(methods.next().is_none(), "duplicate login method: {id}");
    label
}

fn signed_in(accounts: &[acp::AuthAccount], label: &str) -> bool {
    accounts.iter().any(|account| account.label == label)
}

async fn next_config(harness: &mut AcpTestHarness, session_id: &acp::SessionId) -> Vec<acp::SessionConfigOption> {
    loop {
        let notification = harness.peer.next_session_notification().await;
        if notification.session_id == *session_id
            && let acp::SessionUpdate::ConfigOptionUpdate(update) = notification.update
        {
            return update.config_options;
        }
    }
}
