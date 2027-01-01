use aether_auth::OAuthCredentialStorage;
use aether_project::AgentCatalog;
use agent_client_protocol::Error;
use agent_client_protocol::v2::schema::SessionConfigOption;
use llm::catalog::{LlmModel, validate_reasoning_effort};
use llm::{ProviderConnectionOverrides, ReasoningEffort};
use tracing::error;

use super::config_setting::ConfigSetting;
use super::model::{Modes, ValidatedMode, get_all_models, parse_available_spec};

/// Agents switch when idle; explicit model overrides wait for the next prompt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SessionConfigState {
    pub(crate) active_model: String,
    pub(crate) selected_mode: Option<String>,
    pub(super) pending_mode: Option<ValidatedMode>,
    pub(super) pending_model: Option<String>,
    pub(crate) reasoning_effort: Option<ReasoningEffort>,
}

impl SessionConfigState {
    pub(crate) fn providers<'a>(&self, catalog: &'a AgentCatalog) -> &'a ProviderConnectionOverrides {
        self.selected_mode
            .as_deref()
            .and_then(|name| catalog.get(name).ok())
            .map_or_else(|| catalog.provider_connections(), |spec| &spec.provider_connections)
    }

    pub(crate) fn config_options(
        &self,
        modes: &Modes,
        available: &[LlmModel],
        catalog: &AgentCatalog,
        credential_store: &dyn OAuthCredentialStorage,
    ) -> Vec<SessionConfigOption> {
        let providers = self.providers(catalog);
        let mut choices = get_all_models(available);
        choices.retain(|model| providers.allows_model(model));
        modes.config_options(
            available,
            self.selected_mode.as_deref(),
            self.effective_model(),
            self.reasoning_effort,
            &choices,
            credential_store,
        )
    }

    pub(crate) fn with_selection(
        active_model: String,
        selected_mode: Option<String>,
        reasoning_effort: Option<ReasoningEffort>,
    ) -> Self {
        Self { active_model, selected_mode, reasoning_effort, ..Self::default() }
    }

    pub(crate) fn effective_model(&self) -> &str {
        self.pending_model.as_deref().unwrap_or_else(|| self.mode_model())
    }

    fn mode_model(&self) -> &str {
        self.pending_mode.as_ref().map_or(&self.active_model, |mode| &mode.model)
    }

    pub(crate) fn select_model(
        &mut self,
        providers: &ProviderConnectionOverrides,
        available: &[LlmModel],
        model: &str,
        effort: Option<ReasoningEffort>,
    ) -> Result<(), Error> {
        providers.validate_models(model).map_err(|message| Error::invalid_params().data(message))?;
        let spec = parse_available_spec(available, model)
            .ok_or_else(|| Error::invalid_params().data(format!("Unavailable model `{model}`")))?;
        let effort = spec.clamp_reasoning_effort(effort);
        spec.validate_reasoning_effort(effort).map_err(|error| Error::invalid_params().data(error.to_string()))?;
        self.pending_model = (self.mode_model() != model).then(|| model.to_owned());
        self.reasoning_effort = effort;
        Ok(())
    }

    pub(crate) fn apply_config_change(
        &mut self,
        providers: &ProviderConnectionOverrides,
        modes: &Modes,
        available: &[LlmModel],
        setting: &ConfigSetting,
    ) -> Result<(), Error> {
        match setting {
            ConfigSetting::Mode(value) => {
                let Some(mode) = modes.resolve(value) else {
                    error!("Unknown or invalid mode: {}", value);
                    return Err(Error::invalid_params());
                };

                if self.selected_mode.as_deref() == Some(value) {
                    return Ok(());
                }
                self.pending_mode = Some(mode.clone());
                self.pending_model = None;
                self.reasoning_effort = mode.reasoning_effort;
                self.selected_mode = Some(value.clone());
            }
            ConfigSetting::Model(value) => self.select_model(providers, available, value, self.reasoning_effort)?,
            ConfigSetting::ReasoningEffort(effort) => {
                if let Err(error) = validate_reasoning_effort(self.effective_model(), *effort) {
                    error!("Invalid reasoning effort in set_session_config_option: {error}");
                    return Err(Error::invalid_params());
                }
                self.reasoning_effort = *effort;
            }
        }

        Ok(())
    }
}
