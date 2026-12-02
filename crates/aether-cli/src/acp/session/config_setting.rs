use agent_client_protocol::Error;
use agent_client_protocol::v2::schema::{InitialSessionConfigOption, SessionConfigOptionValue};
use foxfire_acp::config_option_id::{ConfigOptionId, UnknownConfigOptionId};
use llm::ReasoningEffort;
use std::collections::HashSet;
use thiserror::Error;
use tracing::debug;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConfigSetting {
    Mode(String),
    Model(String),
    ReasoningEffort(Option<ReasoningEffort>),
}

/// The settings a session setup request asks to start with, in order. Entries a session cannot apply are skipped, as
/// the protocol asks, but a repeated config ID or an unsupported value type rejects the whole request.
pub(crate) fn initial_settings(options: &[InitialSessionConfigOption]) -> Result<Vec<ConfigSetting>, Error> {
    let mut seen = HashSet::new();
    let mut settings = Vec::new();
    for option in options {
        let config_id = option.config_id.0.as_ref();
        if !seen.insert(config_id) {
            return Err(Error::invalid_params().data(format!("Duplicate initial config option '{config_id}'")));
        }
        match ConfigSetting::from_acp(config_id, &option.value) {
            Ok(setting) => settings.push(setting),
            Err(error @ ConfigSettingError::UnsupportedValueType { .. }) => {
                return Err(Error::invalid_params().data(error.to_string()));
            }
            Err(error) => debug!(%error, "Ignoring initial config option"),
        }
    }
    Ok(settings)
}

impl ConfigSetting {
    pub(crate) fn from_acp(config_id: &str, value: &SessionConfigOptionValue) -> Result<Self, ConfigSettingError> {
        match value {
            SessionConfigOptionValue::Id { value } => Self::parse(config_id, &value.0),
            SessionConfigOptionValue::Boolean { value } => Self::parse(config_id, &value.to_string()),
            _ => Err(ConfigSettingError::UnsupportedValueType { config_id: config_id.to_string() }),
        }
    }

    pub(crate) fn parse(config_id: &str, value: &str) -> Result<Self, ConfigSettingError> {
        match config_id.parse()? {
            ConfigOptionId::Mode => Ok(Self::Mode(value.to_string())),
            ConfigOptionId::Model => Ok(Self::Model(value.to_string())),
            ConfigOptionId::ReasoningEffort => {
                let effort = ReasoningEffort::parse(value).map_err(|_| ConfigSettingError::InvalidValue {
                    config_id: config_id.to_string(),
                    value: value.to_string(),
                })?;
                Ok(Self::ReasoningEffort(effort))
            }
        }
    }
}

#[derive(Debug, Error)]
pub(crate) enum ConfigSettingError {
    #[error(transparent)]
    UnknownConfigId(#[from] UnknownConfigOptionId),
    #[error("Invalid value '{value}' for config option '{config_id}'")]
    InvalidValue { config_id: String, value: String },
    #[error("Unsupported value type for config option '{config_id}'")]
    UnsupportedValueType { config_id: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_each_config_option() {
        let cases = [
            ("mode", "Planner", ConfigSetting::Mode("Planner".into())),
            ("model", "anthropic:claude-sonnet-4-5", ConfigSetting::Model("anthropic:claude-sonnet-4-5".into())),
            ("reasoning_effort", "high", ConfigSetting::ReasoningEffort(Some(ReasoningEffort::High))),
            ("reasoning_effort", "max", ConfigSetting::ReasoningEffort(Some(ReasoningEffort::Max))),
            ("reasoning_effort", "", ConfigSetting::ReasoningEffort(None)),
        ];
        for (config_id, value, expected) in cases {
            assert_eq!(ConfigSetting::parse(config_id, value).unwrap(), expected, "{config_id}={value}");
        }
    }

    #[test]
    fn rejects_unknown_ids_and_invalid_values() {
        let err = ConfigSetting::parse("unknown", "value").unwrap_err();
        assert!(matches!(err, ConfigSettingError::UnknownConfigId(UnknownConfigOptionId(ref id)) if id == "unknown"));
        assert!(err.to_string().contains("unknown"));

        let err = ConfigSetting::parse("reasoning_effort", "ultra").unwrap_err();
        assert!(matches!(err, ConfigSettingError::InvalidValue { .. }));
        assert_eq!(err.to_string(), "Invalid value 'ultra' for config option 'reasoning_effort'");
    }
}
