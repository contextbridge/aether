pub(crate) mod agent;
pub(crate) mod protocol;
pub mod server;
pub(crate) mod session;
pub(crate) mod state;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use session::hooks::{IdleHook, SessionHooks};

use crate::acp::session::factory::SessionFactoryConfig;
use crate::acp::state::{AcpState, AcpStateConfig};
use crate::credentials::oauth_credential_store_from_config;
use crate::provider_connection_args::ProviderConnectionArgs;
use crate::resolve::{InitialSessionSelection, SelectionConflict};
use crate::settings_args::{ConflictingSettingsSources, SettingsSourceArgs};
use crate::telemetry::build_telemetry_runtime;
use crate::workspace::WorkspaceManager;
use aether_project::AetherSettings;
use aether_sessions::SessionStore;
use aether_telemetry::{AgentTraceContext, TelemetryInitError};
use agent_client_protocol as acp;
use agent_client_protocol::Stdio;
use llm::catalog::{ReasoningEffortError, validate_reasoning_effort};
use llm::{ProviderConnectionOverride, ProviderConnectionOverrides, ReasoningEffort};
use std::collections::BTreeMap;
use std::env::current_dir;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;
use tracing::{info, warn};

use aether_auth::OAuthError;
use aether_project::SettingsError;

#[derive(clap::Args, Debug)]
pub struct AcpArgs {
    /// JSON object with ACP launch options. Intended for SDKs and other programmatic clients.
    #[clap(
        long = "options-json",
        hide = true,
        conflicts_with_all = ["log_dir", "agent", "model", "reasoning_effort", "providers", "settings_json", "settings_file"]
    )]
    pub options_json: Option<String>,

    /// Path to log file directory (default: /tmp/aether-acp-logs)
    #[clap(long)]
    pub log_dir: Option<PathBuf>,

    /// Initial agent (mode) to select for new sessions. Mutually exclusive with `--model` and `--reasoning-effort`.
    #[clap(long, conflicts_with_all = ["model", "reasoning_effort"])]
    pub agent: Option<String>,

    /// Initial model id (e.g. `anthropic:claude-sonnet-4-6`) for new sessions.
    /// Mutually exclusive with `--agent`.
    #[clap(long, conflicts_with = "agent")]
    pub model: Option<String>,

    /// Initial reasoning effort for an explicit model session. Requires `--model` and is mutually exclusive with `--agent`.
    #[clap(
        long,
        value_name = "default|disabled|minimal|low|medium|high|xhigh|max",
        requires = "model",
        conflicts_with = "agent"
    )]
    pub reasoning_effort: Option<ReasoningEffort>,

    #[command(flatten)]
    pub provider_connection: ProviderConnectionArgs,

    #[command(flatten)]
    pub settings_source: SettingsSourceArgs,
}

#[derive(Clone, Debug, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(rename = "AetherAcpOptions")]
pub struct AcpOptions {
    pub log_dir: Option<PathBuf>,
    pub providers: Option<BTreeMap<String, ProviderConnectionOverride>>,
    pub settings: Option<AetherSettings>,
    pub settings_file: Option<PathBuf>,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<ReasoningEffort>,
    pub trace_context: Option<AgentTraceContext>,
}

/// Errors that terminate the ACP server run.
#[derive(Debug, Error)]
pub enum AcpRunError {
    #[error("ACP protocol error: {0}")]
    Protocol(#[from] acp::Error),

    #[error("Invalid ACP configuration: {0}")]
    Config(#[from] AcpConfigError),

    #[error("Failed to load settings: {0}")]
    Settings(#[from] SettingsError),

    #[error("Failed to initialize OAuth credential store: {0}")]
    CredentialStore(#[from] OAuthError),

    #[error("Failed to initialize session store: {0}")]
    SessionStore(#[source] aether_sessions::SessionStoreError),

    #[error("Failed to initialize workspace manager: {0}")]
    WorkspaceManager(#[source] io::Error),

    #[error("Failed to initialize telemetry: {0}")]
    Telemetry(#[source] TelemetryInitError),
}

#[derive(Debug, Error)]
pub enum AcpConfigError {
    #[error("could not parse --options-json: {0}")]
    OptionsJson(#[from] serde_json::Error),
    #[error(transparent)]
    ConflictingSettingsSources(#[from] ConflictingSettingsSources),
    #[error(transparent)]
    Selection(#[from] SelectionConflict),
    #[error(transparent)]
    ReasoningEffort(#[from] ReasoningEffortError),
}

pub async fn run_acp(args: AcpArgs) -> Result<(), AcpRunError> {
    info!("Starting Aether ACP server");

    let cwd = current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let state = Arc::new(create_acp_state(args, &cwd, SessionHooks::default())?);
    let connect_result = state.serve(Stdio::new(), state.stop_token()).await;
    state.shutdown_all().await;
    connect_result.map_err(AcpRunError::Protocol)
}

#[derive(Debug)]
struct AcpRunConfig {
    log_dir: PathBuf,
    initial_selection: InitialSessionSelection,
    trace_context: Option<AgentTraceContext>,
    provider_connections: ProviderConnectionOverrides,
    settings_source: SettingsSourceArgs,
}

impl AcpRunConfig {
    fn from_args(args: AcpArgs) -> Result<Self, AcpConfigError> {
        if let Some(json) = args.options_json {
            return Self::from_options(serde_json::from_str(&json)?);
        }

        Self {
            log_dir: args.log_dir.unwrap_or_else(default_log_dir),
            initial_selection: InitialSessionSelection::from_flags(args.agent, args.model, args.reasoning_effort)?,
            trace_context: None,
            provider_connections: args.provider_connection.into_overrides(),
            settings_source: args.settings_source,
        }
        .validated()
    }

    fn from_options(options: AcpOptions) -> Result<Self, AcpConfigError> {
        Self {
            log_dir: options.log_dir.unwrap_or_else(default_log_dir),
            initial_selection: InitialSessionSelection::from_flags(
                options.agent,
                options.model,
                options.reasoning_effort,
            )?,
            trace_context: options.trace_context,
            provider_connections: ProviderConnectionOverrides::new(options.providers.unwrap_or_default()),
            settings_source: SettingsSourceArgs::from_json_options(options.settings, options.settings_file)?,
        }
        .validated()
    }

    fn validated(self) -> Result<Self, AcpConfigError> {
        if let InitialSessionSelection::Model { model, reasoning_effort } = &self.initial_selection {
            validate_reasoning_effort(model, *reasoning_effort)?;
        }
        Ok(self)
    }
}

fn create_acp_state(args: AcpArgs, cwd: &Path, hooks: SessionHooks) -> Result<AcpState, AcpRunError> {
    let config = AcpRunConfig::from_args(args)?;
    foxfire_tui::init_file_logging(&config.log_dir, "aether-acp.log", "warn");

    let settings = config.settings_source.load_settings(cwd)?;
    let telemetry = match build_telemetry_runtime(settings.telemetry.as_ref(), config.trace_context) {
        Ok(telemetry) => telemetry,
        Err(error @ TelemetryInitError::InvalidTraceContext(_)) => return Err(AcpRunError::Telemetry(error)),
        Err(error) => {
            warn!("Telemetry disabled: {error}");
            None
        }
    };

    let mut providers = settings.providers;
    providers.merge(config.provider_connections.clone());
    Ok(AcpState::new(AcpStateConfig {
        providers,
        session_store: Arc::new(SessionStore::new().map_err(AcpRunError::SessionStore)?),
        workspace_manager: Arc::new(WorkspaceManager::new().map_err(AcpRunError::WorkspaceManager)?),
        oauth_credential_store: oauth_credential_store_from_config(settings.credentials_store)?,
        telemetry,
        cwd: cwd.to_path_buf(),
        sessions: SessionFactoryConfig {
            initial_selection: config.initial_selection,
            settings_source: config.settings_source,
            provider_connections: config.provider_connections,
            runtime_factory: None,
            hooks,
        },
    }))
}

fn default_log_dir() -> PathBuf {
    PathBuf::from("/tmp/aether-acp-logs")
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Debug, Parser)]
    struct TestCli {
        #[command(flatten)]
        args: AcpArgs,
    }

    #[test]
    fn selection_flags_conflict_or_require_each_other() {
        use clap::error::ErrorKind::{ArgumentConflict, MissingRequiredArgument};
        let options_json = r#"{"model":"anthropic:claude-sonnet-4-6"}"#;
        let cases = [
            (vec!["--agent", "planner", "--model", "anthropic:claude-sonnet-4-6"], ArgumentConflict),
            (vec!["--agent", "planner", "--reasoning-effort", "high"], ArgumentConflict),
            (vec!["--reasoning-effort", "high"], MissingRequiredArgument),
            (vec!["--options-json", options_json, "--model", "anthropic:claude-sonnet-4-6"], ArgumentConflict),
        ];
        for (args, expected) in cases {
            let err = TestCli::try_parse_from(std::iter::once("test").chain(args.clone())).unwrap_err();
            assert_eq!(err.kind(), expected, "{args:?}");
        }

        let cli =
            TestCli::try_parse_from(["test", "--model", "anthropic:claude-sonnet-4-6", "--reasoning-effort", "high"])
                .expect("reasoning effort can configure an explicit model session");
        assert_eq!(cli.args.reasoning_effort, Some(ReasoningEffort::High));
    }

    #[test]
    fn resolves_options_json() {
        let cli = TestCli::try_parse_from([
            "test",
            "--options-json",
            r#"{"logDir":"/tmp/custom-aether-logs","settings":{"agents":[]},"model":"anthropic:claude-sonnet-4-6","reasoningEffort":"high","providers":{"bedrock":{"url":"http://127.0.0.1:8787","auth":"none"}}}"#,
        ])
        .unwrap();

        let config = AcpRunConfig::from_args(cli.args).unwrap();

        assert_eq!(config.log_dir, PathBuf::from("/tmp/custom-aether-logs"));
        assert_eq!(
            config.initial_selection,
            InitialSessionSelection::Model {
                model: "anthropic:claude-sonnet-4-6".to_string(),
                reasoning_effort: Some(ReasoningEffort::High),
            }
        );
        assert!(config.trace_context.is_none());
        assert!(config.settings_source.settings_json.as_deref().unwrap().contains(r#""agents":[]"#));
        let bedrock = config.provider_connections.config_for("bedrock");
        assert_eq!(bedrock.base_url.as_deref(), Some("http://127.0.0.1:8787"));
        assert_eq!(bedrock.auth_mode, llm::ProviderAuthMode::None);
    }

    #[test]
    fn flag_errors_name_neither_options_json_nor_json_keys() {
        let cli =
            TestCli::try_parse_from(["test", "--model", "anthropic:claude-opus-4-6", "--reasoning-effort", "xhigh"])
                .unwrap();

        let message = AcpRunError::from(AcpRunConfig::from_args(cli.args).unwrap_err()).to_string();

        assert!(!message.contains("options-json") && !message.contains("reasoningEffort"), "{message}");
    }

    #[test]
    fn options_json_rejects_unsupported_reasoning_effort() {
        let error = AcpRunConfig::from_options(AcpOptions {
            model: Some("anthropic:claude-opus-4-6".to_string()),
            reasoning_effort: Some(ReasoningEffort::Xhigh),
            ..AcpOptions::default()
        })
        .unwrap_err();

        assert!(matches!(error, AcpConfigError::ReasoningEffort(_)));
    }

    #[test]
    fn options_json_validates_selection_rules() {
        let err = AcpRunConfig::from_options(AcpOptions {
            reasoning_effort: Some(ReasoningEffort::High),
            ..AcpOptions::default()
        })
        .unwrap_err();

        assert!(matches!(err, AcpConfigError::Selection(SelectionConflict::ReasoningEffortWithoutModel)));
    }
}
