use aether_core::mcp::McpCatalog;
use agent_client_protocol::Error;
use llm::ContentBlock as MessageContent;
use mcp_utils::gateway::{GatewayError, ServerPrompt};
use mcp_utils::model::{ContentBlock, GetPromptResult};
use mcp_utils::prompt_skill::declared_skill_path;
use std::collections::HashSet;
use thiserror::Error;
use tracing::{debug, error};

pub(crate) async fn expand_prompt(
    mcp: &McpCatalog,
    skill: Option<&str>,
    mut content: Vec<MessageContent>,
) -> Result<Vec<MessageContent>, Error> {
    if let Some(name) = skill {
        let args = MessageContent::join_text(&content);
        let expanded = invoke(mcp, name, args.trim(), true).await.map_err(|error| match error {
            SlashCommandError::NotFound(_) => Error::invalid_params().data(format!("unknown skill '{name}'")),
            error => {
                error!(%error, name, "Failed to expand skill");
                Error::internal_error()
            }
        })?;
        content.insert(0, MessageContent::text(expanded));
    } else if let Some(MessageContent::Text { text }) = content.first_mut() {
        *text = expand_slash_command_text(mcp, std::mem::take(text)).await;
    }
    Ok(content)
}

pub(crate) async fn expand_slash_command_text(mcp: &McpCatalog, text: String) -> String {
    let Some((name, args)) = parse_slash_command(&text) else { return text };
    invoke(mcp, name, args, false).await.unwrap_or_else(|error| {
        match error {
            SlashCommandError::NotFound(name) => debug!(name, "Passing an unknown slash command through unexpanded"),
            error => error!(%error, "Failed to expand slash command"),
        }
        text
    })
}

pub(crate) async fn prompt_commands(mcp: &McpCatalog) -> Vec<ServerPrompt> {
    let mut seen_names = HashSet::new();
    let mut prompts = mcp.list_prompts().await;
    prompts.retain(|listed| seen_names.insert(listed.prompt.name.clone()));
    prompts
}

#[derive(Error, Debug)]
enum SlashCommandError {
    #[error("MCP operation failed: {0}")]
    McpOperation(#[from] GatewayError),
    #[error("slash command '/{0}' not found")]
    NotFound(String),
    #[error("prompt result contains no text content")]
    NoTextContent,
}

fn parse_slash_command(text: &str) -> Option<(&str, &str)> {
    let command = text.strip_prefix('/')?;
    Some(command.split_once(char::is_whitespace).map_or((command, ""), |(name, args)| (name, args.trim())))
}

async fn invoke(
    mcp: &McpCatalog,
    command_name: &str,
    args_text: &str,
    skill: bool,
) -> Result<String, SlashCommandError> {
    let command = prompt_commands(mcp)
        .await
        .into_iter()
        .find(|listed| listed.prompt.name == command_name)
        .filter(|listed| !skill || declared_skill_path(&listed.prompt).is_some())
        .ok_or_else(|| SlashCommandError::NotFound(command_name.to_string()))?;
    let arguments = parse_slash_command_arguments(args_text);
    let prompt_result = mcp.get_prompt(&command.server, &command.prompt.name, arguments).await?;
    prompt_result_text(&prompt_result)
}

fn prompt_result_text(prompt_result: &GetPromptResult) -> Result<String, SlashCommandError> {
    prompt_result
        .messages
        .first()
        .and_then(|message| match &message.content {
            ContentBlock::Text(text) => Some(text.text.clone()),
            _ => None,
        })
        .ok_or(SlashCommandError::NoTextContent)
}

fn parse_slash_command_arguments(args_text: &str) -> serde_json::Map<String, serde_json::Value> {
    let mut arg_map = serde_json::Map::new();
    if args_text.is_empty() {
        return arg_map;
    }
    arg_map.insert("ARGUMENTS".to_string(), serde_json::Value::String(args_text.to_string()));
    for (i, arg) in args_text.split_whitespace().enumerate() {
        arg_map.insert((i + 1).to_string(), serde_json::Value::String(arg.to_string()));
    }
    arg_map
}
