use agent_client_protocol::v2::schema::{self as acp, AvailableCommandInput, TextCommandInput};
use mcp_utils::gateway::ServerPrompt;
use mcp_utils::prompt_skill::declared_skill_path;

/// Offers skill prompts as skills when the client can invoke them that way, and every other prompt as a command.
pub(crate) fn available_commands(prompts: &[ServerPrompt], skills: bool) -> Vec<acp::AvailableCommand> {
    prompts
        .iter()
        .map(|listed| match declared_skill_path(&listed.prompt).filter(|_| skills) {
            Some(path) => {
                let path = (listed.shares_filesystem && path.is_absolute()).then(|| acp::AbsolutePath::new(path));
                acp::AvailableCommand::Skill(
                    acp::Skill::new(&listed.prompt.name, description(&listed.prompt)).path(path),
                )
            }
            None => available_command(&listed.prompt),
        })
        .collect()
}

fn description(prompt: &mcp_utils::model::Prompt) -> String {
    prompt.description.clone().unwrap_or_else(|| "No description available".to_string())
}

fn available_command(prompt: &mcp_utils::model::Prompt) -> acp::AvailableCommand {
    let hint = prompt
        .arguments
        .as_ref()
        .and_then(|args| args.iter().find(|a| a.name.as_str() == "ARGUMENTS").and_then(|a| a.description.as_deref()))
        .unwrap_or("optional arguments");
    acp::AvailableCommand::Command(
        acp::Command::new(&prompt.name, description(prompt))
            .input(AvailableCommandInput::Text(TextCommandInput::new(hint))),
    )
}
