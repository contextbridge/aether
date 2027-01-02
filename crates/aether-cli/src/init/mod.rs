mod build_settings;
mod harness;
mod recommendations;
mod tui_runner;
use crate::settings::SettingsInitArgs;
use aether_project::user_settings_path;
pub use build_settings::{Preset, build_batteries_included_settings};
pub use harness::HarnessIntegration;
use llm::catalog::{Provider, parse_gateway_model};
use llm::{ProviderAuthMode, provider_connection::compatible_url};
use std::fs;
use std::io;
use std::path::PathBuf;
use thiserror::Error;
pub use tui_runner::Wizard;

use crate::init::build_settings::supported_providers;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitScope {
    User,
    Project,
}

impl InitScope {
    pub fn asset_path(self, asset_rel_path: &str) -> String {
        match self {
            Self::User => asset_rel_path.to_string(),
            Self::Project => format!(".aether/{asset_rel_path}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitTarget {
    pub scope: InitScope,
    pub settings_path: PathBuf,
    pub asset_root: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitOutcome {
    Applied { settings_path: PathBuf, provider: Provider, credential_hint: Option<String> },
    Cancelled,
    AlreadyInitialized { settings_path: PathBuf },
}

#[derive(Debug, Error)]
pub enum InitError {
    #[error("could not determine user home directory; set $AETHER_HOME or $HOME")]
    NoHomeDir,
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("provider `{provider}` does not have a curated preset; supported: {supported}")]
    UnsupportedProvider { provider: Provider, supported: String },
    #[error("{0}")]
    InvalidSetup(String),
    #[error("terminal error: {0}")]
    Terminal(#[from] io::Error),
    #[error("setup cancelled")]
    Cancelled,
}

impl InitTarget {
    pub fn user(aether_home: impl Into<PathBuf>) -> Self {
        let asset_root = aether_home.into();
        Self { scope: InitScope::User, settings_path: asset_root.join("settings.json"), asset_root }
    }

    pub fn project(project_root: impl Into<PathBuf>) -> Self {
        let project_root = project_root.into();
        let asset_root = project_root.join(".aether");
        Self { scope: InitScope::Project, settings_path: asset_root.join("settings.json"), asset_root }
    }
}

pub fn run_init(args: SettingsInitArgs) -> Result<InitOutcome, InitError> {
    let target = if args.user {
        let path = user_settings_path().ok_or(InitError::NoHomeDir)?;
        InitTarget::user(path.parent().ok_or(InitError::NoHomeDir)?)
    } else {
        InitTarget::project(args.path.canonicalize().unwrap_or_else(|_| args.path.clone()))
    };
    apply_init(target, args)
}

pub fn apply_init(target: InitTarget, mut args: SettingsInitArgs) -> Result<InitOutcome, InitError> {
    if target.settings_path.is_file() && !args.force {
        return Ok(InitOutcome::AlreadyInitialized { settings_path: target.settings_path });
    }
    if args.provider.is_some_and(Provider::is_compatible) {
        let (Some(url), Some(model)) = (&args.url, &args.model) else {
            return Err(InitError::InvalidSetup("Custom setup requires --url and --model".into()));
        };
        compatible_url(url).map_err(InitError::InvalidSetup)?;
        parse_gateway_model(model).map_err(InitError::InvalidSetup)?;
    } else if args.url.is_some() {
        return Err(InitError::InvalidSetup("--url requires openai-compatible or anthropic-compatible".into()));
    }
    let selection = match (args.provider, args.preset) {
        (Some(provider), Some(preset)) => Ok((provider, preset)),
        _ => tui_runner::run(&mut args),
    };
    let (provider, preset) = match selection {
        Err(InitError::Cancelled) => return Ok(InitOutcome::Cancelled),
        result => result?,
    };
    let built = build_settings::build_preset(provider, preset, target.scope, &args)?;
    fs::create_dir_all(&target.asset_root).map_err(|e| InitError::Io { path: target.asset_root.clone(), source: e })?;

    for file in built.files {
        let dest = target.asset_root.join(file.path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| InitError::Io { path: parent.to_path_buf(), source: e })?;
        }
        fs::write(&dest, file.body).map_err(|e| InitError::Io { path: dest, source: e })?;
    }

    let serialized = serde_json::to_string_pretty(&built.settings).expect("AetherSettings always serializes");
    fs::write(&target.settings_path, format!("{serialized}\n"))
        .map_err(|e| InitError::Io { path: target.settings_path.clone(), source: e })?;

    let credential_hint = match args.auth {
        Some(ProviderAuthMode::None) => None,
        _ if provider.is_compatible() => Some(format!(
            "Set providers.{provider}.apiKey alongside the URL in your user settings. Do not commit API keys."
        )),
        _ => provider
            .required_env_var()
            .filter(|var| std::env::var_os(var).is_none())
            .map(|var| format!("Set ${var} in your shell.")),
    };
    Ok(InitOutcome::Applied { settings_path: target.settings_path, provider, credential_hint })
}

pub fn next_steps_message(outcome: &InitOutcome) -> Option<String> {
    match outcome {
        InitOutcome::Applied { settings_path, provider, credential_hint } => {
            let hint = match (credential_hint.as_deref(), provider) {
                (Some(hint), _) => hint,
                (_, Provider::Codex) => "Aether will prompt you to sign in with ChatGPT if needed.",
                (_, Provider::GrokBuild) => "Aether will prompt you to sign in with Grok if needed.",
                (_, Provider::Bedrock) => {
                    "Bedrock uses your AWS credentials, such as an AWS profile, SSO, or IAM role."
                }
                _ => return Some(format!("Wrote {}", settings_path.display())),
            };
            Some(format!("Wrote {}. {hint}", settings_path.display()))
        }
        InitOutcome::AlreadyInitialized { settings_path } => {
            Some(format!("Already initialized at {}; pass --force to overwrite.", settings_path.display()))
        }
        InitOutcome::Cancelled => None,
    }
}
