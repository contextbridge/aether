use aether_cli::acp::testing::{AcpTestHarness, FakeAgentSwitchingSession};
use agent_client_protocol::ErrorCode;
use agent_client_protocol::v2::schema::{
    AbsolutePath, AvailableCommand, AvailableCommandInput, ClientCapabilities, ClientSessionCapabilities, Command,
    CommandsCapabilities, CommandsSkillCapabilities, ContentBlock, PromptRequest, Skill, SkillReference, StopReason,
};
use foxfire_acp::testing::initialize_request;
use mcp_utils::client::{HeaderMap, HttpAuth};
use mcp_utils::gateway::ServerSpec;
use mcp_utils::model::{Prompt, PromptArgument};
use mcp_utils::prompt_skill::skill_prompt_meta;
use mcp_utils::testing::{FakeHttpServer, FakeMcpServer};
use std::path::Path;

#[tokio::test(flavor = "current_thread")]
async fn reattaching_projects_skills_for_the_new_client_with_only_agent_local_paths() {
    AcpTestHarness::run(|mut harness| async move {
        let remote = Prompt::new("remote", Some("Remote skill"), None)
            .with_meta(skill_prompt_meta(Path::new("/remote/SKILL.md")));
        let server = FakeHttpServer::start(FakeMcpServer::new().with_prompt_definition(remote, "Remote")).await;
        let transport = server.transport(HeaderMap::new(), HttpAuth::None);
        harness.add_mcp_server(ServerSpec { name: "remote".into(), transport });
        harness.add_mcp_server(review_skill());
        let session = harness.insert_agent_switching_session().await;
        let commands = harness.next_available_commands().await;
        assert!(matches!(command(&commands, "review"), AvailableCommand::Command(_)));

        harness.disconnect().await;
        harness.reconnect_with(initialize_request().capabilities(skill_client())).await;
        harness.resume(session.session_id()).await;
        let commands = harness.next_available_commands().await;
        let skill = Skill::new("review", "Review changes").path(AbsolutePath::new("/skills/review/SKILL.md"));
        assert_eq!(command(&commands, "review"), &AvailableCommand::Skill(skill));
        assert_eq!(command(&commands, "remote"), &AvailableCommand::Skill(Skill::new("remote", "Remote skill")));
        assert!(matches!(command(&commands, "plan"), AvailableCommand::Command(_)));
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_skill_block_invokes_the_skill_and_keeps_the_rest_of_the_prompt_as_its_arguments() {
    AcpTestHarness::run(|mut harness| async move {
        harness.add_mcp_server(review_skill());
        let session = harness.insert_agent_switching_session().await;

        invoke(&harness, &session, "review", Some("the diff")).await.expect("skill runs");
        harness.expect_idle(session.session_id(), StopReason::EndTurn).await;
        invoke(&harness, &session, "review", None).await.expect("skill runs without arguments");
        harness.expect_idle(session.session_id(), StopReason::EndTurn).await;

        session.planner().assert_saw(&["review the diff", "review {ARGUMENTS}"]);
        let kept = [llm::ContentBlock::text("review the diff"), llm::ContentBlock::text("the diff")];
        session.planner().assert_saw_user_content(&kept);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_skill_block_must_name_a_skill() {
    AcpTestHarness::run(|harness| async move {
        harness.add_mcp_server(review_skill());
        let session = harness.insert_agent_switching_session().await;

        for name in ["missing", "plan"] {
            let error = invoke(&harness, &session, name, None).await.expect_err("only skills can be invoked");
            assert_eq!(error.code, ErrorCode::INVALID_PARAMS, "{name}");
        }
        session.planner().assert_never_ran();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn slash_command_arguments_fill_the_prompt_template() {
    AcpTestHarness::run(|mut harness| async move {
        harness.add_mcp_server(ServerSpec::in_process(
            "docs",
            FakeMcpServer::new().with_prompt("greet", "{ARGUMENTS}|{1}|{3}"),
        ));
        let session = harness.insert_agent_switching_session().await;

        send(&mut harness, &session, "/greet do a  thing").await;

        session.planner().assert_saw(&["do a  thing|do|thing"]);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn unknown_slash_commands_reach_the_agent_unchanged() {
    AcpTestHarness::run(|mut harness| async move {
        let session = harness.insert_agent_switching_session().await;

        send(&mut harness, &session, "/missing").await;

        session.planner().assert_saw(&["/missing"]);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn commands_keep_the_names_their_servers_gave_them() {
    AcpTestHarness::run(|mut harness| async move {
        harness.add_mcp_server(ServerSpec::in_process(
            "docs",
            FakeMcpServer::new().with_prompt("release__notes", "notes for {1}"),
        ));
        harness.add_mcp_server(ServerSpec::in_process(
            "deep__docs",
            FakeMcpServer::new().with_prompt("outline", "outline for {1}"),
        ));
        let session = harness.insert_agent_switching_session().await;

        harness.expect_available_commands(&["release__notes", "outline"], &["notes", "deep__docs__outline"]).await;
        send(&mut harness, &session, "/release__notes v2").await;
        send(&mut harness, &session, "/outline v3").await;

        session.planner().assert_saw(&["notes for v2", "outline for v3"]);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn the_first_server_offering_a_prompt_name_owns_the_command() {
    AcpTestHarness::run(|mut harness| async move {
        harness
            .add_mcp_server(ServerSpec::in_process("second", FakeMcpServer::new().with_prompt("plan", "second plan")));
        let session = harness.insert_agent_switching_session().await;

        let commands = harness.next_available_commands().await;
        send(&mut harness, &session, "/plan").await;

        assert_eq!(commands.iter().filter(|command| command.name() == "plan").count(), 1);
        session.planner().assert_saw(&["expanded plan"]);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn commands_carry_the_prompt_description_and_argument_hint() {
    AcpTestHarness::run(|mut harness| async move {
        let argument = PromptArgument::new("ARGUMENTS").with_description("[query]").with_required(false);
        let search = Prompt::new("search", Some("Search code"), Some(vec![argument]));
        harness.add_mcp_server(ServerSpec::in_process(
            "code",
            FakeMcpServer::new().with_prompt_definition(search, "search"),
        ));
        harness.insert_agent_switching_session().await;

        let commands = harness.next_available_commands().await;

        assert_eq!(command(&commands, "search").description(), "Search code");
        assert_eq!(hint(&commands, "search"), "[query]");
        assert_eq!(hint(&commands, "plan"), "optional arguments");
    })
    .await;
}

fn skill_client() -> ClientCapabilities {
    let commands = CommandsCapabilities::new().skill(CommandsSkillCapabilities::new());
    ClientCapabilities::new().session(ClientSessionCapabilities::new().commands(commands))
}

fn review_skill() -> ServerSpec {
    let meta = skill_prompt_meta(Path::new("/skills/review/SKILL.md"));
    let review = Prompt::new("review", Some("Review changes"), None).with_meta(meta);
    ServerSpec::in_process("skills", FakeMcpServer::new().with_prompt_definition(review, "review {ARGUMENTS}"))
}

async fn invoke(
    harness: &AcpTestHarness,
    session: &FakeAgentSwitchingSession,
    skill: &str,
    arguments: Option<&str>,
) -> Result<agent_client_protocol::v2::schema::PromptResponse, agent_client_protocol::Error> {
    let mut prompt = vec![ContentBlock::Skill(SkillReference::new(skill))];
    prompt.extend(arguments.map(ContentBlock::from));
    harness.request(PromptRequest::new(session.session_id().clone(), prompt)).await
}

async fn send(harness: &mut AcpTestHarness, session: &FakeAgentSwitchingSession, text: &str) {
    harness.prompt(session.session_id(), text).await.unwrap();
    harness.expect_idle(session.session_id(), StopReason::EndTurn).await;
}

fn command<'a>(commands: &'a [AvailableCommand], name: &str) -> &'a AvailableCommand {
    commands.iter().find(|command| command.name() == name).unwrap_or_else(|| panic!("expected /{name} in {commands:?}"))
}

fn hint(commands: &[AvailableCommand], name: &str) -> String {
    match command(commands, name) {
        AvailableCommand::Command(Command { input: Some(AvailableCommandInput::Text(input)), .. }) => {
            input.hint.clone()
        }
        other => panic!("expected /{name} to take text input, got {other:?}"),
    }
}
