use crate::init::{HarnessIntegration, Preset};
use crate::provider_connection_args::parse_auth_mode;
use clap::{Args, Subcommand};
use llm::ProviderAuthMode;
use llm::catalog::Provider;
use std::num::NonZeroU32;
use std::path::PathBuf;

#[derive(Debug, Clone, Subcommand)]
pub enum SettingsCommand {
    /// Initialize Aether settings
    Init(SettingsInitArgs),
}

#[derive(Debug, Clone, Default, Args)]
#[command(group(
    clap::ArgGroup::new("scope")
        .required(true)
        .args(["user", "project"])
))]
pub struct SettingsInitArgs {
    /// Initialize user-level settings in `$AETHER_HOME` or `~/.aether`.
    #[arg(long, conflicts_with = "project")]
    pub user: bool,

    /// Initialize project-level settings in `<path>/.aether`.
    #[arg(long, conflicts_with = "user")]
    pub project: bool,

    /// Project directory to initialize when --project is used.
    #[arg(long, default_value = ".", requires = "project", conflicts_with = "user")]
    pub path: PathBuf,

    /// Provider to use (e.g. `anthropic`, `codex`, `bedrock`). Skips the prompt when set.
    #[arg(long)]
    pub provider: Option<Provider>,

    #[arg(long, requires = "provider", help = "API base URL for openai-compatible or anthropic-compatible")]
    pub url: Option<String>,
    #[arg(long, requires = "url", help = "Custom model ID without the provider prefix")]
    pub model: Option<String>,
    #[arg(long, requires = "url", value_parser = parse_auth_mode, help = "Custom endpoint authentication: default (API key) or none")]
    pub auth: Option<ProviderAuthMode>,
    #[arg(long, requires = "url", help = "Custom model token limit for automatic compaction")]
    pub context_window: Option<NonZeroU32>,

    /// Preset to write (`minimal` or `batteries-included`). Skips the prompt when set.
    #[arg(long)]
    pub preset: Option<Preset>,

    /// Harness conventions to auto-load (only with `batteries-included` preset).
    #[arg(long = "harness", value_enum)]
    pub harnesses: Vec<HarnessIntegration>,

    /// Overwrite an existing settings file at the selected target.
    #[arg(long)]
    pub force: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Debug, Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: SettingsCommand,
    }

    fn parse(args: &[&str]) -> Result<TestCli, clap::Error> {
        TestCli::try_parse_from(std::iter::once("test").chain(args.iter().copied()))
    }

    #[test]
    fn accepts_user_scope() {
        let cli = parse(&["init", "--user"]).unwrap();
        let SettingsCommand::Init(args) = cli.command;
        assert!(args.user);
        assert!(!args.project);
    }

    #[test]
    fn accepts_project_scope_and_path() {
        let cli = parse(&["init", "--project", "--path", "/tmp/repo"]).unwrap();
        let SettingsCommand::Init(args) = cli.command;
        assert!(args.project);
        assert_eq!(args.path, PathBuf::from("/tmp/repo"));
    }

    #[test]
    fn accepts_provider_preset_and_force() {
        let cli = parse(&["init", "--user", "--provider", "codex", "--preset", "minimal", "--force"]).unwrap();
        let SettingsCommand::Init(args) = cli.command;
        assert_eq!(args.provider, Some(Provider::Codex));
        assert_eq!(args.preset, Some(Preset::Minimal));
        assert!(args.force);
    }

    #[test]
    fn rejects_missing_scope() {
        assert!(parse(&["init"]).is_err());
    }

    #[test]
    fn rejects_both_scopes() {
        assert!(parse(&["init", "--user", "--project"]).is_err());
    }

    #[test]
    fn rejects_user_path() {
        assert!(parse(&["init", "--user", "--path", "/tmp/repo"]).is_err());
    }

    #[test]
    fn accepts_repeated_harness_flags() {
        let cli =
            parse(&["init", "--user", "--preset", "batteries-included", "--harness", "claude", "--harness", "agents"])
                .unwrap();
        let SettingsCommand::Init(args) = cli.command;
        assert_eq!(args.harnesses, vec![HarnessIntegration::Claude, HarnessIntegration::Agents]);
    }
}
