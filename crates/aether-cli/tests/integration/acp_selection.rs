use aether_cli::acp::testing::AcpTestHarness;
use agent_client_protocol::v2::schema as acp;
use foxfire_acp::aether::{ConfigOptionMeta, SelectOptionMeta};

#[tokio::test(flavor = "current_thread")]
async fn overriding_the_model_does_not_cancel_a_deferred_agent_switch() {
    AcpTestHarness::run(|mut harness| async move {
        let expansion = harness.pause_prompt_expansion();
        let session = harness.switching().start().await;
        let id = session.session_id();
        let prompt = harness.prompt(id, "/plan");
        expansion.reached().await;
        select(&harness, id, "mode", "Coder").await.unwrap();
        select(&harness, id, "model", "codex:gpt-5.5").await.unwrap();
        expansion.open();
        prompt.await.unwrap();
        harness.expect_idle(id, acp::StopReason::EndTurn).await;
        harness.resume(id).await;
        let events = harness.stored_events(id);
        assert_eq!(aether_sessions::model::last_agent_from_events(None, &events).as_deref(), Some("Coder"));
        harness.client_cx.send_request(acp::CloseSessionRequest::new(id.clone())).block_task().await.unwrap();
        let resumed = harness
            .client_cx
            .send_request(acp::ResumeSessionRequest::new(id.clone(), "/tmp"))
            .block_task()
            .await
            .unwrap();
        assert_eq!(current(&resumed.config_options, "model"), "codex:gpt-5.5");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn repeated_mode_selection_preserves_a_deferred_switch() {
    AcpTestHarness::run(|harness| async move {
        let expansion = harness.pause_prompt_expansion();
        let session = harness.switching().start().await;
        let id = session.session_id();
        let prompt = harness.prompt(id, "/plan");
        expansion.reached().await;
        let first = select(&harness, id, "mode", "Coder").await.unwrap();
        let second = select(&harness, id, "mode", "Coder").await.unwrap();
        expansion.open();
        prompt.await.unwrap();
        assert_eq!(current(&second, "model"), current(&first, "model"));
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn model_overrides_preserve_mode_and_clamp_effort_before_the_next_prompt() {
    AcpTestHarness::run(|harness| async move {
        let session = harness.switching().start().await;
        let id = session.session_id();
        let newer = "codex:gpt-5.6-sol";
        let older = "codex:gpt-5.5";
        for (key, value, model, effort) in [
            ("model", newer, newer, "default"),
            ("reasoning_effort", "max", newer, "max"),
            ("model", older, older, "xhigh"),
            ("model", newer, newer, "xhigh"),
            ("reasoning_effort", "", newer, "default"),
        ] {
            let options = select(&harness, id, key, value).await.unwrap();
            assert_eq!(current(&options, "mode"), "Planner");
            assert_eq!(current(&options, "model"), model);
            assert_eq!(current(&options, "reasoning_effort"), effort);
            if model == older {
                assert!(select(&harness, id, "reasoning_effort", "max").await.is_err());
            }
        }
        session.planner().assert_never_ran();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_selections_leave_the_selected_mode_and_model_intact() {
    AcpTestHarness::run(|harness| async move {
        let session = harness.switching().start().await;
        let id = session.session_id();
        let model = "codex:gpt-5.5,codex:gpt-5.6-sol";
        select(&harness, id, "model", model).await.unwrap();
        for (key, value) in [
            ("mode", "Unknown"),
            ("unknown", "value"),
            ("reasoning_effort", "ultra"),
            ("model", "anthropic:not-real"),
            ("model", "codex:gpt-5.5,mystery:nope"),
        ] {
            assert!(select(&harness, id, key, value).await.is_err(), "{key}={value}");
        }
        let options = select(&harness, id, "reasoning_effort", "high").await.unwrap();
        assert_eq!(current(&options, "model"), model);
        assert_eq!(current(&options, "mode"), "Planner");
        let options = select(&harness, id, "mode", "Coder").await.unwrap();
        assert_eq!(current(&options, "mode"), "Coder");
        assert_ne!(current(&options, "model"), model);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn config_options_advertise_categories_and_model_capabilities() {
    AcpTestHarness::run(|harness| async move {
        use acp::SessionConfigOptionCategory::{Mode, Model, ThoughtLevel};
        let session = harness.switching().start().await;
        let options = select(&harness, session.session_id(), "mode", "Planner").await.unwrap();
        assert_eq!(option(&options, "mode").category, Some(Mode));
        assert_eq!(option(&options, "reasoning_effort").category, Some(ThoughtLevel));
        let model = option(&options, "model");
        assert_eq!(model.category, Some(Model));
        assert!(ConfigOptionMeta::from_meta(model.meta.as_ref()).multi_select);
        let acp::SessionConfigKind::Select(select) = &model.kind else { panic!("expected model select") };
        let acp::SessionConfigSelectOptions::Ungrouped(choices) = &select.options else { panic!("expected models") };
        assert!(choices.iter().any(|choice| choice.value.0.as_ref() == "codex:gpt-5.5"));
        for choice in choices {
            if choice.value.0.starts_with("__unavailable:") {
                assert!(choice.description.is_some());
                continue;
            }
            let meta = SelectOptionMeta::from_meta(choice.meta.as_ref());
            assert!(meta.supports_image.is_some() && meta.supports_audio.is_some(), "{}", choice.value.0);
        }
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn resume_skips_invalid_http_credentials_and_unsupported_transports() {
    AcpTestHarness::run(|mut harness| async move {
        let id = harness.transcript("invalid-servers").save();
        let request = acp::ResumeSessionRequest::new(id, "/tmp").mcp_servers(vec![
            acp::McpServer::Http(
                acp::McpServerHttp::new("invalid", "https://example.invalid/mcp")
                    .headers(vec![acp::HttpHeader::new("Authorization", "invalid\nvalue")]),
            ),
            serde_json::from_value(
                serde_json::json!({"type":"sse", "name":"unsupported", "url":"https://example.invalid/sse"}),
            )
            .unwrap(),
        ]);
        harness.client_cx.send_request(request).block_task().await.unwrap();
        harness.expect_mcp_server_status(&["resume-mcp"]).await;
    })
    .await;
}

async fn select(
    harness: &AcpTestHarness,
    id: &acp::SessionId,
    key: &str,
    value: &str,
) -> Result<Vec<acp::SessionConfigOption>, agent_client_protocol::Error> {
    let request = acp::SetSessionConfigOptionRequest::new(id.clone(), key, value);
    Ok(harness.client_cx.send_request(request).block_task().await?.config_options)
}

fn option<'a>(options: &'a [acp::SessionConfigOption], key: &str) -> &'a acp::SessionConfigOption {
    options.iter().find(|opt| opt.config_id.0.as_ref() == key).unwrap_or_else(|| panic!("missing {key}"))
}

fn current<'a>(options: &'a [acp::SessionConfigOption], key: &str) -> &'a str {
    let acp::SessionConfigKind::Select(select) = &option(options, key).kind else { panic!("expected select") };
    select.current_value.0.as_ref()
}
