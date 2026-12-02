use aether_auth::OAuthCredentialStorage;
use agent_client_protocol::Error;
use agent_client_protocol::v2::schema::SessionConfigOption;
use llm::ReasoningEffort;
use llm::catalog::{LlmModel, validate_reasoning_effort};
use tracing::error;

use super::agent_key::AgentKey;
use super::config_setting::ConfigSetting;
use super::model::{Modes, get_all_models, parse_available_spec};

/// The desired selection. The actor reconciles the active runtime with it at a safe prompt boundary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SessionConfigState {
    pub(crate) model: String,
    pub(crate) selected_mode: Option<String>,
    pub(crate) reasoning_effort: Option<ReasoningEffort>,
}

impl SessionConfigState {
    pub(crate) fn agent_key(&self) -> AgentKey {
        self.selected_mode.clone().map_or(AgentKey::Default, AgentKey::Named)
    }

    pub(crate) fn config_options(
        &self,
        modes: &Modes,
        available: &[LlmModel],
        credential_store: &dyn OAuthCredentialStorage,
    ) -> Vec<SessionConfigOption> {
        modes.config_options(
            available,
            self.selected_mode.as_deref(),
            &self.model,
            self.reasoning_effort,
            &get_all_models(available),
            credential_store,
        )
    }

    pub(crate) fn with_selection(
        model: String,
        selected_mode: Option<String>,
        reasoning_effort: Option<ReasoningEffort>,
    ) -> Self {
        Self { model, selected_mode, reasoning_effort }
    }

    pub(crate) fn apply_initial(&mut self, modes: &Modes, available: &[LlmModel], settings: &[ConfigSetting]) {
        for setting in settings {
            if let Err(error) = self.apply_config_change(modes, available, setting) {
                tracing::debug!(?setting, %error, "Ignoring initial config option");
            }
        }
    }

    pub(crate) fn apply_config_change(
        &mut self,
        modes: &Modes,
        available: &[LlmModel],
        setting: &ConfigSetting,
    ) -> Result<(), Error> {
        match setting {
            ConfigSetting::Mode(value) => {
                let Some((mode_model, mode_reasoning_effort)) = modes.resolve(value) else {
                    error!("Unknown or invalid mode: {}", value);
                    return Err(Error::invalid_params());
                };

                self.model = mode_model;
                self.reasoning_effort = mode_reasoning_effort;
                self.selected_mode = Some(value.clone());
            }
            ConfigSetting::Model(value) => {
                let Some(spec) = parse_available_spec(available, value) else {
                    error!("Unknown model in set_session_config_option: {}", value);
                    return Err(Error::invalid_params());
                };
                let effort = spec.clamp_reasoning_effort(self.reasoning_effort);
                spec.validate_reasoning_effort(effort)
                    .map_err(|error| Error::invalid_params().data(error.to_string()))?;
                self.model.clone_from(value);
                self.reasoning_effort = effort;
            }
            ConfigSetting::ReasoningEffort(effort) => {
                if let Err(error) = validate_reasoning_effort(&self.model, *effort) {
                    error!("Invalid reasoning effort in set_session_config_option: {error}");
                    return Err(Error::invalid_params());
                }
                self.reasoning_effort = *effort;
            }
        }

        Ok(())
    }
}
