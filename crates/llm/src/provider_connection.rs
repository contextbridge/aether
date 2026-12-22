use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::time::Duration;

pub(crate) const DEFAULT_STREAM_IDLE_TIMEOUT: Duration = Duration::from_mins(5);

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderAuthMode {
    #[default]
    Default,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ResponsesTransport {
    Http,
    WebSocket,
}

#[derive(Clone, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct ProviderApiKey(pub(crate) String);

impl std::fmt::Debug for ProviderApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProviderConnectionConfig {
    pub base_url: Option<String>,
    pub auth_mode: ProviderAuthMode,
    pub api_key: Option<ProviderApiKey>,
    pub request_model: Option<String>,
    pub inference_profile_arn: Option<String>,
    pub project_id: Option<String>,
    pub idle_timeout: Duration,
    pub transport: Option<ResponsesTransport>,
}

#[doc = include_str!("docs/provider_connection_override.md")]
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderConnectionOverride {
    /// Allowed model IDs without the provider prefix. Setting this on any provider (even to [])
    /// restricts all providers to explicitly listed models. Omit everywhere for normal discovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<String>>,
    /// Base URL override for the provider's API endpoint.
    #[serde(default, rename = "url", skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[schemars(description = "API key for an OpenAI-compatible or Anthropic-compatible gateway.")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<ProviderApiKey>,
    /// Authentication mode. `default` uses the provider's normal credential
    /// chain; `none` disables auth, for local or unauthenticated servers.
    #[serde(default, rename = "auth", skip_serializing_if = "Option::is_none")]
    pub auth_mode: Option<ProviderAuthMode>,
    /// Provider-specific model or deployment target sent in requests without changing catalog identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_model: Option<String>,
    /// AWS Bedrock application inference profile ARN to route requests through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inference_profile_arn: Option<String>,
    /// Bedrock Runtime project ID. Overrides `AETHER_BEDROCK_PROJECT_ID` and does not apply to Mantle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_timeout_secs: Option<NonZeroU64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<ResponsesTransport>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct ProviderConnectionOverrides {
    providers: BTreeMap<String, ProviderConnectionOverride>,
}

pub fn compatible_url(value: &str) -> Result<reqwest::Url, String> {
    reqwest::Url::parse(value)
        .ok()
        .filter(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && !value.contains(char::is_whitespace)
        })
        .ok_or_else(|| "Enter an HTTP(S) base URL without credentials, query or fragment".into())
}

impl ProviderConnectionConfig {
    pub fn from_override(value: ProviderConnectionOverride) -> Self {
        Self {
            base_url: value.base_url,
            api_key: value.api_key,
            auth_mode: value.auth_mode.unwrap_or_default(),
            request_model: value.request_model,
            inference_profile_arn: value.inference_profile_arn,
            project_id: value.project_id,
            idle_timeout: value
                .idle_timeout_secs
                .map_or(DEFAULT_STREAM_IDLE_TIMEOUT, |secs| Duration::from_secs(secs.get())),
            transport: value.transport,
        }
    }
}

impl Default for ProviderConnectionConfig {
    fn default() -> Self {
        Self::from_override(ProviderConnectionOverride::default())
    }
}

impl ProviderConnectionConfig {
    pub(crate) fn responses_transport(&self, preferred: ResponsesTransport) -> ResponsesTransport {
        self.transport.unwrap_or(match self.base_url {
            Some(_) => ResponsesTransport::Http,
            None => preferred,
        })
    }
}

impl ProviderConnectionOverride {
    pub fn url(url: impl Into<String>) -> Self {
        Self { base_url: Some(url.into()), ..Self::default() }
    }

    pub fn auth(auth_mode: ProviderAuthMode) -> Self {
        Self { auth_mode: Some(auth_mode), ..Self::default() }
    }

    pub fn request_model(model: impl Into<String>) -> Self {
        Self { request_model: Some(model.into()), ..Self::default() }
    }

    pub fn inference_profile_arn(arn: impl Into<String>) -> Self {
        Self { inference_profile_arn: Some(arn.into()), ..Self::default() }
    }

    pub fn project_id(id: impl Into<String>) -> Self {
        Self { project_id: Some(id.into()), ..Self::default() }
    }

    pub fn transport(transport: ResponsesTransport) -> Self {
        Self { transport: Some(transport), ..Self::default() }
    }

    pub fn idle_timeout_secs(secs: NonZeroU64) -> Self {
        Self { idle_timeout_secs: Some(secs), ..Self::default() }
    }

    pub fn merge(&mut self, overrides: Self) {
        let base = std::mem::take(self);
        *self = Self {
            models: overrides.models.or(base.models),
            base_url: overrides.base_url.or(base.base_url),
            api_key: overrides.api_key.or(base.api_key),
            auth_mode: overrides.auth_mode.or(base.auth_mode),
            request_model: overrides.request_model.or(base.request_model),
            inference_profile_arn: overrides.inference_profile_arn.or(base.inference_profile_arn),
            project_id: overrides.project_id.or(base.project_id),
            idle_timeout_secs: overrides.idle_timeout_secs.or(base.idle_timeout_secs),
            transport: overrides.transport.or(base.transport),
        };
    }
}

impl ProviderConnectionOverrides {
    pub fn new(providers: BTreeMap<String, ProviderConnectionOverride>) -> Self {
        Self { providers }
    }

    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
    }

    pub fn merge(&mut self, overrides: ProviderConnectionOverrides) {
        for (provider, override_value) in overrides.providers {
            self.providers.entry(provider).or_default().merge(override_value);
        }
    }

    pub fn allows_model(&self, model: &crate::catalog::LlmModel) -> bool {
        self.allows_id(model.provider(), &model.model_id())
    }

    pub fn validate_models(&self, spec: &str) -> Result<(), String> {
        for pair in spec.split(',').map(str::trim) {
            if let Some((provider, id)) = pair.split_once(':')
                && !self.allows_id(provider, id)
            {
                return Err(format!("Model `{pair}` is not allowed by providers.{provider}.models"));
            }
        }
        Ok(())
    }

    pub fn config_for(&self, provider: &str) -> ProviderConnectionConfig {
        self.providers.get(provider).cloned().map_or_default(ProviderConnectionConfig::from_override)
    }

    pub fn into_inner(self) -> BTreeMap<String, ProviderConnectionOverride> {
        self.providers
    }

    fn allows_id(&self, provider: &str, id: &str) -> bool {
        match self.providers.get(provider).and_then(|p| p.models.as_ref()) {
            Some(ids) => ids.iter().any(|m| m == id),
            None => self.providers.values().all(|p| p.models.is_none()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_lists_form_one_allowlist_across_providers() {
        let mut providers: ProviderConnectionOverrides =
            serde_json::from_str(r#"{"anthropic":{"idleTimeoutSecs":90}}"#).unwrap();
        let sonnet = "anthropic:claude-sonnet-4-6".parse().unwrap();
        let codex = "codex:gpt-6-luna".parse().unwrap();
        assert!(providers.allows_model(&sonnet));
        assert!(providers.allows_model(&codex));
        providers.merge(serde_json::from_str(r#"{"bedrock":{"models":[]}}"#).unwrap());
        assert!(!providers.allows_model(&sonnet));
        assert!(!providers.allows_model(&codex));
        providers.merge(serde_json::from_str(r#"{"anthropic":{"models":["claude-sonnet-4-6"]}}"#).unwrap());
        assert!(providers.allows_model(&sonnet));
        assert!(providers.validate_models("anthropic:claude-sonnet-4-6,codex:gpt-6-luna").is_err());
        providers.merge(serde_json::from_str(r#"{"codex":{"models":["gpt-6-luna"]}}"#).unwrap());
        assert!(providers.validate_models("anthropic:claude-sonnet-4-6,codex:gpt-6-luna").is_ok());
    }

    #[test]
    fn provider_models_are_replaced_only_when_specified() {
        let mut providers: ProviderConnectionOverrides =
            serde_json::from_str(r#"{"anthropic":{"models":["claude-sonnet-4-6"]}}"#).unwrap();
        providers.merge(serde_json::from_str(r#"{"anthropic":{"idleTimeoutSecs":90}}"#).unwrap());
        let sonnet = "anthropic:claude-sonnet-4-6".parse().unwrap();
        assert!(providers.allows_model(&sonnet));
        assert!(!providers.allows_model(&"anthropic:claude-opus-4-6".parse().unwrap()));
        providers.merge(serde_json::from_str(r#"{"anthropic":{"models":[]}}"#).unwrap());
        assert!(!providers.allows_model(&sonnet));
    }

    #[test]
    fn deserializes_and_merges_request_model() {
        let mut first: ProviderConnectionOverrides =
            serde_json::from_str(r#"{"azure-foundry":{"requestModel":"first"}}"#).unwrap();
        first.merge(ProviderConnectionOverrides::new(BTreeMap::from([(
            "azure-foundry".to_string(),
            ProviderConnectionOverride::request_model("second"),
        )])));

        assert_eq!(first.config_for("azure-foundry").request_model.as_deref(), Some("second"));
    }

    #[test]
    fn project_id_survives_unrelated_overrides_and_can_be_replaced() {
        let mut providers: ProviderConnectionOverrides =
            serde_json::from_str(r#"{"bedrock":{"projectId":"proj_first"}}"#).unwrap();
        providers.merge(serde_json::from_str(r#"{"bedrock":{"auth":"none"}}"#).unwrap());
        assert_eq!(providers.config_for("bedrock").project_id.as_deref(), Some("proj_first"));
        providers.merge(serde_json::from_str(r#"{"bedrock":{"projectId":"proj_second"}}"#).unwrap());
        assert_eq!(providers.config_for("bedrock").project_id.as_deref(), Some("proj_second"));
    }

    #[test]
    fn deserializes_and_merges_inference_profile_arn() {
        let mut profiles: ProviderConnectionOverrides =
            serde_json::from_str(r#"{"bedrock":{"inferenceProfileArn":"arn:first"}}"#).unwrap();
        profiles.merge(serde_json::from_str(r#"{"bedrock":{"inferenceProfileArn":"arn:second"}}"#).unwrap());
        assert_eq!(profiles.config_for("bedrock").inference_profile_arn.as_deref(), Some("arn:second"));
    }

    #[test]
    fn idle_timeout_defaults_and_deserializes() {
        let overrides: ProviderConnectionOverrides =
            serde_json::from_str(r#"{"ollama":{"idleTimeoutSecs":900}}"#).unwrap();

        assert_eq!(overrides.config_for("ollama").idle_timeout, Duration::from_mins(15));
        assert_eq!(overrides.config_for("anthropic").idle_timeout, Duration::from_mins(5));
        assert!(serde_json::from_str::<ProviderConnectionOverrides>(r#"{"ollama":{"idleTimeoutSecs":0}}"#).is_err());
    }
}
