use aether_cli::acp::SessionHooks;
use aether_cli::acp::testing::AcpTestHarness;
use aether_sessions::{SessionControlEvent, SessionEvent};
use agent_client_protocol::v2::schema::{
    AbsolutePath, CloseSessionRequest, InitialSessionConfigOption as Initial, NewSessionRequest, NewSessionResponse,
    ResumeSessionRequest, SessionConfigKind, SessionConfigOption, SessionConfigOptionValue, SessionId,
    SessionOptionsRequest, SessionUpdate, SetSessionConfigOptionRequest, StateUpdate, StopReason,
};
use agent_client_protocol::{Error, ErrorCode};
use llm::testing::FakeLlmProvider;

const SONNET: &str = "anthropic:claude-sonnet-4-5";

#[tokio::test(flavor = "current_thread")]
async fn sessions_start_with_the_initial_options_they_can_apply_whether_new_saved_or_live() {
    AcpTestHarness::run(|harness| async move {
        let options = initial([("reasoning_effort", "high"), ("unknown", "ignored"), ("model", "not-a-model")]);
        let started = new_session(&harness, options).await.expect("session starts").config_options;
        assert_eq!(current_value(&started, "reasoning_effort"), Some("high"));

        harness.append_stored_session("saved", "2026-05-01T00:00:00Z");
        for effort in ["high", "low"] {
            let resumed = resume(&harness, "saved", initial([("reasoning_effort", effort)])).await.unwrap();
            assert_eq!(current_value(&resumed, "reasoning_effort"), Some(effort));
        }
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn an_initial_mode_and_model_run_the_resumed_session_on_that_agent() {
    initial_mode(false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn an_initial_mode_and_model_wait_for_a_pending_prompt() {
    initial_mode(true).await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_model_change_clamps_the_effort_and_an_unsupported_effort_is_rejected() {
    AcpTestHarness::run(|harness| async move {
        let id =
            harness.session("efforts", FakeLlmProvider::new(vec![])).model("anthropic:claude-opus-4-6").insert().await;
        let set = |config, value| harness.request(SetSessionConfigOptionRequest::new(id.clone(), config, value));
        set("reasoning_effort", "max").await.expect("opus supports max effort");

        let options = set("model", SONNET).await.expect("model changes").config_options;

        assert_eq!(current_value(&options, "reasoning_effort"), Some("high"));
        assert_eq!(set("reasoning_effort", "max").await.unwrap_err().code, ErrorCode::INVALID_PARAMS);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn failed_initial_mode_switch_does_not_change_the_live_session() {
    AcpTestHarness::run(|mut harness| async move {
        let session = harness.insert_agent_switching_session().await;
        let id = session.session_id();
        harness.append_stored_session(&id.0, "2026-05-01T00:00:00Z");
        harness.pause_next_runtime().finish(false);
        assert_eq!(resume(&harness, &id.0, coder()).await.unwrap_err().code, ErrorCode::INTERNAL_ERROR);
        let options = session_options(&harness, Some(&id.0)).await.unwrap();
        assert_eq!(current_value(&options, "mode"), Some("Planner"));
        assert_eq!(harness.stored_events(id), []);
        harness.prompt(id, "still here").await.unwrap();
        harness.expect_idle(id, StopReason::EndTurn).await;
        session.planner().assert_saw(&["still here"]);
        session.coder().assert_never_ran();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn failed_saved_mode_switch_leaves_no_switch_in_history() {
    let model = llm::catalog::available_models().into_iter().next().expect("catalog has an available model");
    let settings = serde_json::json!({ "agents": [coder_agent(&model.to_string())] });
    AcpTestHarness::run_configured(SessionHooks::default(), settings.to_string(), |harness| async move {
        let id = SessionId::new("saved");
        harness.append_stored_session(&id.0, "2026-05-01T00:00:00Z");
        harness.pause_next_runtime().finish(false);
        assert_eq!(resume(&harness, &id.0, coder()).await.unwrap_err().code, ErrorCode::INTERNAL_ERROR);
        assert_eq!(harness.stored_events(&id), []);

        let resumed = resume(&harness, &id.0, coder()).await.unwrap();
        assert_eq!(current_value(&resumed, "mode"), Some("Coder"));
        let switched = SessionControlEvent::AgentSwitched { from: None, to: Some("Coder".into()) };
        assert!(matches!(&harness.stored_events(&id)[..], [SessionEvent::Control(event)] if event == &switched));
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn malformed_initial_options_reject_the_session() {
    AcpTestHarness::run(|harness| async move {
        let duplicate = initial([("reasoning_effort", "high"), ("reasoning_effort", "low")]);
        let unsupported = vec![Initial::new(
            "reasoning_effort",
            serde_json::from_value::<SessionConfigOptionValue>(serde_json::json!({"type": "future", "value": 1}))
                .expect("unknown value types deserialize"),
        )];
        for options in [duplicate, unsupported] {
            let error = new_session(&harness, options).await.expect_err("session is rejected");

            assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        }
        assert_eq!(harness.live_runtime_count(), 0);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn session_options_preview_what_a_new_or_resumed_session_would_start_with() {
    AcpTestHarness::run(|harness| async move {
        harness.append_stored_session("saved", "2026-05-01T00:00:00Z");
        let new_preview = session_options(&harness, None).await.expect("new session options");
        let saved_preview = session_options(&harness, Some("saved")).await.expect("saved session options");
        let missing = session_options(&harness, Some("missing")).await.expect_err("unknown session");
        assert_eq!(missing.code, ErrorCode::RESOURCE_NOT_FOUND);
        assert_eq!(harness.live_runtime_count(), 0, "previewing starts no session");

        assert_eq!(new_preview, new_session(&harness, Vec::new()).await.unwrap().config_options);
        let resumed = resume(&harness, "saved", Vec::new()).await.unwrap();
        assert_eq!(saved_preview, resumed);
        let live_preview = session_options(&harness, Some("saved")).await.expect("live session options");
        assert_eq!(live_preview, resumed);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn cold_sessions_use_persist_and_restore_the_requested_model_for_named_and_alloyed_selections() {
    let models: Vec<_> = llm::catalog::available_models().into_iter().take(2).map(|model| model.to_string()).collect();
    for agents in [vec![], vec![coder_agent(&models[0])]] {
        let settings = serde_json::json!({ "agents": agents }).to_string();
        let alloy = models.join(",");
        AcpTestHarness::run_configured(SessionHooks::default(), settings, |harness| async move {
            let defaults = session_options(&harness, None).await.unwrap();
            let started = new_session(&harness, initial([("model", &alloy)])).await.unwrap();
            let id = &started.session_id;
            assert_eq!(current_value(&started.config_options, "model"), Some(alloy.as_str()));
            assert_eq!(harness.spawned_model(), alloy);

            harness.request(CloseSessionRequest::new(id.clone())).await.unwrap();
            let saved = session_options(&harness, Some(&id.0)).await.unwrap();
            assert_eq!(saved, resume(&harness, &id.0, Vec::new()).await.unwrap());
            assert_eq!(current_value(&saved, "model"), Some(alloy.as_str()));
            assert_eq!(harness.spawned_model(), alloy);

            harness.request(CloseSessionRequest::new(id.clone())).await.unwrap();
            let previous = current_value(&defaults, "model").unwrap();
            resume(&harness, &id.0, initial([("model", previous)])).await.unwrap();
            assert_eq!(harness.spawned_model(), previous);
        })
        .await;
    }
}

async fn initial_mode(busy: bool) {
    AcpTestHarness::run(|mut harness| async move {
        let gate = harness.pause_prompt_expansion();
        let session = harness.insert_agent_switching_session().await;
        let id = session.session_id();
        let pending = busy.then(|| harness.prompt(id, "/plan"));
        if busy {
            gate.reached().await;
        }

        let options = resume(&harness, &id.0, initial([("mode", "Coder"), ("model", SONNET)])).await.unwrap();

        assert_eq!(current_value(&options, "mode"), Some("Coder"));
        assert_eq!(current_value(&options, "model"), Some(SONNET));
        harness.updates_until(id, |update| matches!(update, SessionUpdate::StateUpdate(StateUpdate::Idle(_)))).await;
        gate.open();
        if let Some(pending) = pending {
            pending.await.expect("pending prompt accepted");
            harness.expect_idle(id, StopReason::EndTurn).await;
        } else {
            session.planner().assert_never_ran();
        }
        harness.prompt(id, "hello").await.expect("prompt accepted");
        harness.expect_idle(id, StopReason::EndTurn).await;
        session.coder().assert_saw(&["hello"]);
        assert_eq!(harness.spawned_model(), SONNET);
    })
    .await;
}

fn coder_agent(model: &str) -> serde_json::Value {
    serde_json::json!({
        "name": "Coder", "description": "Coder", "model": model,
        "userInvocable": true, "prompts": [{ "type": "text", "text": "Code" }]
    })
}

fn coder() -> Vec<Initial> {
    initial([("mode", "Coder")])
}

fn initial<const N: usize>(options: [(&str, &str); N]) -> Vec<Initial> {
    options.into_iter().map(|(config, value)| Initial::new(config, value)).collect()
}

async fn resume(harness: &AcpTestHarness, id: &str, options: Vec<Initial>) -> Result<Vec<SessionConfigOption>, Error> {
    let request = ResumeSessionRequest::new(id, AbsolutePath::new("/tmp")).config_options(options);
    harness.request(request).await.map(|response| response.config_options)
}

async fn new_session(harness: &AcpTestHarness, options: Vec<Initial>) -> Result<NewSessionResponse, Error> {
    harness.request(NewSessionRequest::new(AbsolutePath::new("/tmp")).config_options(options)).await
}

async fn session_options(
    harness: &AcpTestHarness,
    session_id: Option<&str>,
) -> Result<Vec<SessionConfigOption>, Error> {
    let request = SessionOptionsRequest::new(AbsolutePath::new("/tmp")).session_id(session_id.map(Into::into));
    harness.request(request).await.map(|response| response.config_options)
}

fn current_value<'a>(options: &'a [SessionConfigOption], config_id: &str) -> Option<&'a str> {
    let option = options.iter().find(|option| option.config_id.0.as_ref() == config_id)?;
    match &option.kind {
        SessionConfigKind::Select(select) => Some(&select.current_value.0),
        _ => None,
    }
}
