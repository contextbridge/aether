use crate::TestResult;
use aether_cli::acp::testing::{AcpTestHarness, CODER_REPLY, FakeAgentSwitchingSession, PLANNER_REPLY};
use agent_client_protocol::v2::schema::{
    CloseSessionRequest, ContentBlock, ImageContent, SetSessionConfigOptionRequest, StopReason,
};

const MODE_ID: &str = "mode";

#[tokio::test(flavor = "current_thread")]
async fn mode_selection_while_idle_refreshes_mcp_surface_before_next_prompt() {
    AcpTestHarness::run(|mut harness| async move {
        let fake = harness.switching().start().await;
        harness.expect_mcp_server_status(&["planner-mcp"]).await;
        harness.expect_available_commands(&["plan"], &["edit"]).await;

        select_mode(&harness, &fake, "Coder").await;

        harness.expect_mcp_server_status(&["coder-mcp"]).await;
        harness.expect_available_commands(&["edit"], &["plan"]).await;
        fake.planner().assert_never_ran();
        fake.coder().assert_never_ran();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn switching_to_agent_without_mcp_sends_empty_status() {
    AcpTestHarness::run(|mut harness| async move {
        let fake = harness.switching().serverless_coder().start().await;
        harness.expect_mcp_server_status(&["planner-mcp"]).await;
        harness.expect_available_commands(&["plan"], &["edit"]).await;

        select_mode(&harness, &fake, "Coder").await;

        harness.expect_mcp_server_status(&[]).await;
        harness.expect_available_commands(&[], &["plan", "edit"]).await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn mode_switch_routes_next_prompt_to_target_agent_and_refreshes_ui_state() {
    AcpTestHarness::run(|mut harness| async move {
        let fake = harness.switching().start().await;
        harness.expect_mcp_server_status(&["planner-mcp"]).await;
        harness.expect_available_commands(&["plan"], &["edit"]).await;

        select_mode(&harness, &fake, "Coder").await;
        let prompt = harness.prompt(fake.session_id(), "implement it");

        harness.expect_mcp_server_status(&["coder-mcp"]).await;
        harness.expect_available_commands(&["edit"], &["plan"]).await;

        let response = prompt.await.expect("prompt succeeds");
        assert_eq!(serde_json::to_value(&response).unwrap(), serde_json::json!({"messageId": response.message_id}));
        harness.expect_idle(fake.session_id(), StopReason::EndTurn).await;
        fake.coder().assert_saw_exactly(&["implement it"]);
        fake.planner().assert_never_ran();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn switch_to_coder_receives_shared_prior_transcript() {
    AcpTestHarness::run(|mut harness| async move {
        let fake = harness.switching().start().await;
        harness.expect_mcp_server_status(&["planner-mcp"]).await;
        harness.expect_available_commands(&["plan"], &["edit"]).await;

        harness.prompt(fake.session_id(), "make a plan").await.expect("first prompt accepted");
        harness.expect_idle(fake.session_id(), StopReason::EndTurn).await;
        fake.planner().assert_saw(&["make a plan"]);

        select_mode(&harness, &fake, "Coder").await;
        let second_prompt = harness.prompt(fake.session_id(), "write code");

        harness.expect_mcp_server_status(&["coder-mcp"]).await;
        harness.expect_available_commands(&["edit"], &["plan"]).await;
        second_prompt.await.expect("second prompt accepted");
        harness.expect_idle(fake.session_id(), StopReason::EndTurn).await;
        fake.coder().assert_saw(&["make a plan", PLANNER_REPLY, "write code"]);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn switching_back_reuses_warm_runtime_and_syncs_latest_transcript() {
    AcpTestHarness::run(|mut harness| async move {
        let fake = harness.switching().start().await;
        harness.expect_mcp_server_status(&["planner-mcp"]).await;
        harness.expect_available_commands(&["plan"], &["edit"]).await;

        select_mode(&harness, &fake, "Coder").await;
        let coder_prompt = harness.prompt(fake.session_id(), "write code");

        harness.expect_mcp_server_status(&["coder-mcp"]).await;
        harness.expect_available_commands(&["edit"], &["plan"]).await;
        coder_prompt.await.expect("coder prompt accepted");
        harness.expect_idle(fake.session_id(), StopReason::EndTurn).await;
        fake.coder().assert_saw_exactly(&["write code"]);

        assert_eq!(harness.live_runtime_count(), 2);
        select_mode(&harness, &fake, "Planner").await;
        assert_eq!(harness.live_runtime_count(), 2, "switching back keeps the warm runtime");
        let planner_prompt = harness.prompt(fake.session_id(), "review code");

        harness.expect_mcp_server_status(&["planner-mcp"]).await;
        harness.expect_available_commands(&["plan"], &["edit"]).await;
        planner_prompt.await.expect("planner prompt accepted");
        harness.expect_idle(fake.session_id(), StopReason::EndTurn).await;
        fake.planner().assert_saw(&["write code", CODER_REPLY, "review code"]);
        harness.shutdown().await;
        assert_eq!(harness.live_runtime_count(), 0, "shutdown joins all cached runtimes");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn mode_change_applies_at_next_prompt_boundary() {
    AcpTestHarness::run(|mut harness| async move {
        let fake = harness.switching().start().await;
        harness.expect_mcp_server_status(&["planner-mcp"]).await;
        harness.expect_available_commands(&["plan"], &["edit"]).await;

        harness.prompt(fake.session_id(), "stay planner for this turn").await.expect("prompt accepted");
        harness.expect_idle(fake.session_id(), StopReason::EndTurn).await;
        fake.planner().assert_saw(&["stay planner for this turn"]);

        select_mode(&harness, &fake, "Coder").await;
        let next = harness.prompt(fake.session_id(), "now coder");

        harness.expect_mcp_server_status(&["coder-mcp"]).await;
        harness.expect_available_commands(&["edit"], &["plan"]).await;
        next.await.expect("next prompt accepted");
        harness.expect_idle(fake.session_id(), StopReason::EndTurn).await;
        fake.coder().assert_saw(&["stay planner for this turn", PLANNER_REPLY, "now coder"]);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn prompt_sent_before_a_deferred_mode_switch_is_validated_against_the_agent_that_runs_it() -> TestResult {
    AcpTestHarness::run(|mut harness| async move {
        let expansion = harness.pause_prompt_expansion();
        let fake = harness.switching().start().await;
        harness.expect_mcp_server_status(&["planner-mcp"]).await;
        let in_flight = harness.prompt(fake.session_id(), "/plan");
        expansion.reached().await;

        select_mode(&harness, &fake, "Coder").await;
        let image = harness.prompt(fake.session_id(), ContentBlock::Image(ImageContent::new("aW1n", "image/png")));
        expansion.open();

        in_flight.await?;
        image.await?;
        harness.expect_mcp_server_status(&["coder-mcp"]).await;
        fake.planner().assert_saw_user_content(&[llm::ContentBlock::Image {
            data: "aW1n".into(),
            mime_type: "image/png".into(),
        }]);
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn loaded_session_restores_last_active_agent_from_control_events() {
    AcpTestHarness::run(|mut harness| async move {
        let saved = harness.transcript("loaded").prompt("previous request").switch("Planner", "Coder").save();
        let fake = harness.switching().resume(saved).await;

        harness.prompt(fake.session_id(), "continue").await.expect("prompt accepted");
        harness.expect_idle(fake.session_id(), StopReason::EndTurn).await;
        fake.coder().assert_saw(&["previous request", "continue"]);
        fake.planner().assert_never_ran();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn new_session_reports_initial_mcp_server_status() {
    AcpTestHarness::run(|mut harness| async move {
        let _fake = harness.switching().start().await;

        harness.expect_mcp_server_status(&["planner-mcp"]).await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn loaded_session_reports_initial_mcp_server_status_for_restored_agent() {
    AcpTestHarness::run(|mut harness| async move {
        let saved = harness.transcript("loaded").prompt("previous request").switch("Planner", "Coder").save();
        let _fake = harness.switching().resume(saved).await;

        harness.expect_mcp_server_status(&["coder-mcp"]).await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn close_interrupts_runtime_startup_during_mode_switch() {
    AcpTestHarness::run(|harness| async move {
        let fake = harness.switching().start().await;
        let mut pending = harness.pause_next_runtime();
        let switching = harness
            .client_cx
            .send_request(SetSessionConfigOptionRequest::new(fake.session_id().clone(), MODE_ID, "Coder"))
            .block_task();
        pending.wait_until_started().await;
        harness
            .client_cx
            .send_request(CloseSessionRequest::new(fake.session_id().clone()))
            .block_task()
            .await
            .expect("close interrupts startup");
        assert!(switching.await.is_err());
        assert_eq!(harness.live_runtime_count(), 0);
    })
    .await;
}

async fn select_mode(harness: &AcpTestHarness, fake: &FakeAgentSwitchingSession, mode: &str) {
    harness
        .client_cx
        .send_request(SetSessionConfigOptionRequest::new(fake.session_id().clone(), MODE_ID, mode))
        .block_task()
        .await
        .expect("mode selection succeeds");
}
