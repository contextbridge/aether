use super::config_setting::{MODE_ID, MODEL_ID, REASONING_EFFORT_ID};
use aether_auth::OAuthCredentialStorage;
use aether_core::agent_spec::AgentSpec;
use agent_client_protocol::v2::schema::{self as acp, SessionConfigOption, SessionConfigOptionCategory};
use foxfire_acp::aether::{ConfigOptionMeta, SelectOptionMeta};
use llm::ReasoningEffort;
use llm::catalog::{LlmModel, ModelSpec};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ValidatedMode {
    pub(crate) name: String,
    pub(crate) model: String,
    pub(crate) reasoning_effort: Option<ReasoningEffort>,
}

/// The user-invocable modes for a session: agent specs whose model is currently
/// available, projected to the `(name, model, reasoning_effort)` a session needs
/// for selection and config-option rendering. Owns all mode lookup/rendering.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Modes(Vec<ValidatedMode>);

impl Modes {
    pub(crate) fn from_specs(specs: &[AgentSpec], available: &[LlmModel]) -> Self {
        Self(
            specs
                .iter()
                .filter(|spec| spec.exposure.user_invocable)
                .filter_map(|spec| {
                    spec.provider_connections.validate_models(&spec.model).ok()?;
                    let model = spec.model.clone();
                    parse_available_spec(available, &model).map(|_| ValidatedMode {
                        name: spec.name.clone(),
                        model,
                        reasoning_effort: spec.reasoning_effort,
                    })
                })
                .collect(),
        )
    }

    pub(crate) fn resolve(&self, name: &str) -> Option<&ValidatedMode> {
        self.0.iter().find(|mode| mode.name == name)
    }

    fn config_option(&self, selected_mode: Option<&str>) -> Option<SessionConfigOption> {
        let current = selected_mode.and_then(|name| self.resolve(name)).or_else(|| self.0.first())?.name.clone();
        let options: Vec<_> = self
            .0
            .iter()
            .map(|mode| acp::SessionConfigSelectOption::new(mode.name.clone(), mode.name.clone()))
            .collect();

        Some(SessionConfigOption::select(MODE_ID, "Mode", current, options).category(SessionConfigOptionCategory::Mode))
    }

    pub(crate) fn config_options(
        &self,
        available: &[LlmModel],
        selected_mode: Option<&str>,
        current_model: &str,
        reasoning_effort: Option<ReasoningEffort>,
        all_models: &[LlmModel],
        credential_store: &dyn OAuthCredentialStorage,
    ) -> Vec<SessionConfigOption> {
        let mut options = Vec::new();

        if let Some(mode_option) = self.config_option(selected_mode) {
            options.push(mode_option);
        }

        options.push(build_model_config_option(available, current_model, all_models, credential_store));

        let levels = current_model.parse::<ModelSpec>().map_or_default(|spec| spec.reasoning_levels());

        if let Some(opt) = build_reasoning_effort_config_option(reasoning_effort, &levels) {
            options.push(opt);
        }

        options
    }
}

/// Pick a default model from the available list.
/// Prefers Claude Sonnet 4.6, then first available.
pub(crate) fn pick_default_model<'a>(
    available: &'a [LlmModel],
    providers: &llm::ProviderConnectionOverrides,
) -> Option<&'a LlmModel> {
    available.iter().filter(|m| providers.allows_model(m)).min_by_key(|m| m.model_id() != "claude-sonnet-4-6")
}

pub(crate) fn get_all_models(discovered: &[LlmModel]) -> Vec<LlmModel> {
    let mut all = LlmModel::all().to_vec();
    for m in discovered {
        if !all.contains(m) {
            all.push(m.clone());
        }
    }
    all
}

/// Parse a model spec, requiring every model in it to be in `available`.
pub(crate) fn parse_available_spec(available: &[LlmModel], model_str: &str) -> Option<ModelSpec> {
    model_str.parse::<ModelSpec>().ok().filter(|spec| spec.models().iter().all(|model| available.contains(model)))
}

fn needs_oauth_login(model: &LlmModel, store: &dyn OAuthCredentialStorage) -> bool {
    model.oauth_provider_id().is_some_and(|id| !store.contains(id))
}

fn unavailable_reason(model: &LlmModel, store: &dyn OAuthCredentialStorage) -> String {
    if needs_oauth_login(model, store) {
        return "Needs login".to_string();
    }
    model
        .required_env_var()
        .map_or_else(|| "Unavailable: provider is not configured".to_string(), |var| format!("Unavailable: set {var}"))
}

/// Build the "Model" select config option with all models from all providers.
/// Display names use "Provider: `ModelName`" format.
/// Fully-unavailable providers are collapsed into a single summary line.
fn build_model_config_option(
    available: &[LlmModel],
    current_model: &str,
    all_models: &[LlmModel],
    credential_store: &dyn OAuthCredentialStorage,
) -> SessionConfigOption {
    let mut groups: BTreeMap<&str, Vec<&LlmModel>> = BTreeMap::new();
    for model in all_models {
        groups.entry(model.provider()).or_default().push(model);
    }

    let mut options: Vec<acp::SessionConfigSelectOption> = Vec::new();
    for (provider, models) in groups {
        let display = models[0].provider_display_name();
        if !models.iter().any(|model| available.contains(model)) {
            let count = models.len();
            let noun = if count == 1 { "model" } else { "models" };
            let reason = unavailable_reason(models[0], credential_store);
            options.push(
                acp::SessionConfigSelectOption::new(
                    format!("__unavailable:{provider}"),
                    format!("{display} ({count} {noun})"),
                )
                .description(reason),
            );
            continue;
        }

        for model in models {
            let needs_login = needs_oauth_login(model, credential_store);
            let login_suffix = if needs_login { " (needs login)" } else { "" };
            let name = format!("{display}: {}{login_suffix}", model.display_name());
            let mut option = acp::SessionConfigSelectOption::new(model.to_string(), name);
            let meta = SelectOptionMeta {
                reasoning_levels: model.effective_reasoning_levels(),
                supports_image: Some(model.supports_image()),
                supports_audio: Some(model.supports_audio()),
            };
            option = option.meta(meta.into_meta());
            if needs_login || !available.contains(model) {
                option = option.description(unavailable_reason(model, credential_store));
            }
            options.push(option);
        }
    }

    let meta = ConfigOptionMeta { multi_select: true };

    SessionConfigOption::select(MODEL_ID, "Model", current_model.to_string(), options)
        .category(SessionConfigOptionCategory::Model)
        .meta(meta.into_meta())
}

fn build_reasoning_effort_config_option(
    current_effort: Option<ReasoningEffort>,
    levels: &[ReasoningEffort],
) -> Option<SessionConfigOption> {
    if levels.is_empty() {
        return None;
    }

    let current = ReasoningEffort::config_str(current_effort).to_string();

    let mut options = vec![acp::SessionConfigSelectOption::new("default", "Default")];
    options.extend(levels.iter().map(|e| {
        let value = e.as_str();
        let mut label = value.to_string();
        label[..1].make_ascii_uppercase();
        acp::SessionConfigSelectOption::new(value, label)
    }));

    Some(
        SessionConfigOption::select(REASONING_EFFORT_ID, "Reasoning Effort", current, options)
            .category(SessionConfigOptionCategory::ThoughtLevel),
    )
}
