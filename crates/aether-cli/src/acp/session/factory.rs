use aether_auth::OAuthCredentialStorage;
use aether_core::agent_spec::AgentSpec;
use aether_core::core::{AgentDeps, SubAgentSessions};
use aether_core::events::DynObserverFactory;
use aether_project::AgentCatalog;
use aether_sessions::model::{SessionControlEvent, SessionEvent, SessionMeta};
use agent_client_protocol::Error;
use agent_client_protocol::v2::schema::{self as acp, SessionId};
use llm::ProviderConnectionOverrides;
use llm::catalog::{LlmModel, ModelSpec, get_local_models};
use mcp_utils::model::ElicitationCapability;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use tokio::sync::OnceCell;
use tracing::{error, warn};

use super::agent_key::AgentKey;
use super::agents::SessionAgents;
use super::config::SessionConfigState;
use super::hooks::SessionHooks;
use super::model::{Modes, pick_default_model};
use super::runtime::{ProductionRuntimeFactory, RuntimeFactory};
use crate::resolve::{InitialSessionSelection, resolve_agent_from_catalog};
use crate::settings_args::SettingsSourceArgs;
use aether_sessions::{SessionStore, SessionStoreError};

/// Builds the per-session actor for both new and resumed sessions, resolving
/// settings, agent catalog, model discovery, and the runtime factory.
pub(crate) struct SessionFactory {
    config: SessionFactoryConfig,
    oauth_credential_store: Arc<dyn OAuthCredentialStorage>,
    agent_deps: AgentDeps,
    session_store: Arc<SessionStore>,
    available: OnceCell<Arc<[LlmModel]>>,
    elicitation: OnceLock<ElicitationCapability>,
}

/// How [`SessionFactory`] picks the agent and runtime for a session.
pub(crate) struct SessionFactoryConfig {
    pub(crate) initial_selection: InitialSessionSelection,
    pub(crate) settings_source: SettingsSourceArgs,
    pub(crate) provider_connections: ProviderConnectionOverrides,
    pub(crate) runtime_factory: Option<Arc<dyn RuntimeFactory>>,
    pub(crate) hooks: SessionHooks,
}

pub(crate) struct ResolvedSession {
    pub session_id: SessionId,
    /// Whether the session already has saved history, as opposed to being created by this request.
    pub saved: bool,
    pub cwd: PathBuf,
    pub repository: Arc<SessionStore>,
    pub oauth_credential_store: Arc<dyn OAuthCredentialStorage>,
    pub agent_deps: AgentDeps,
    pub specs: SessionAgents,
    pub runtime_factory: Arc<dyn RuntimeFactory>,
    pub transcript: Vec<SessionEvent>,
    pub modes: Modes,
    pub available: Arc<[LlmModel]>,
    pub config: SessionConfigState,
    pub hooks: SessionHooks,
}

impl ResolvedSession {
    pub(crate) fn config_options(&self) -> Vec<acp::SessionConfigOption> {
        self.config.config_options(&self.modes, &self.available, self.oauth_credential_store.as_ref())
    }
}

impl SessionFactory {
    pub(crate) fn new(
        config: SessionFactoryConfig,
        session_store: Arc<SessionStore>,
        oauth_credential_store: Arc<dyn OAuthCredentialStorage>,
        observer_factory: Option<DynObserverFactory>,
    ) -> Self {
        Self {
            config,
            agent_deps: AgentDeps::new(Arc::clone(&oauth_credential_store), observer_factory),
            oauth_credential_store,
            session_store,
            available: OnceCell::new(),
            elicitation: OnceLock::new(),
        }
    }

    pub(crate) fn set_elicitation(&self, capability: ElicitationCapability) {
        let _ = self.elicitation.set(capability);
    }

    pub(crate) async fn available_models(&self) -> Arc<[LlmModel]> {
        Arc::clone(self.available.get_or_init(async || get_local_models().await.into()).await)
    }

    pub(crate) fn sub_agents(&self) -> &SubAgentSessions {
        &self.agent_deps.sub_agents
    }

    pub(crate) async fn forget_cached_credentials(&self) {
        self.agent_deps.forget_cached_credentials().await;
    }

    /// Resolve the starting state without writing history, connecting MCPs, or spawning an agent.
    pub(crate) async fn resolve(&self, cwd: PathBuf, id: Option<SessionId>) -> Result<ResolvedSession, Error> {
        let mut catalog = self.load_mode_catalog(&cwd).await?;
        let saved = id.is_some();
        let (session_id, config, transcript) = match id {
            Some(id) => {
                let (meta, events) = self.load_session(&id)?;
                (id, resolve_loaded_session(&mut catalog, &meta, &events)?, events)
            }
            None => {
                (SessionId::new(uuid::Uuid::new_v4().to_string()), self.resolve_new_session(&mut catalog)?, Vec::new())
            }
        };
        let agent_deps = self.session_deps(catalog.specs.catalog(), &session_id.0);
        let runtime_factory = self
            .config
            .runtime_factory
            .clone()
            .unwrap_or_else(|| self.production_runtime_factory(cwd.clone(), agent_deps.clone()));
        Ok(ResolvedSession {
            session_id,
            saved,
            cwd,
            agent_deps,
            runtime_factory,
            transcript,
            repository: self.session_store.clone(),
            oauth_credential_store: self.oauth_credential_store.clone(),
            config,
            specs: catalog.specs,
            modes: catalog.modes,
            available: catalog.available,
            hooks: self.config.hooks.clone(),
        })
    }

    fn load_session(&self, session_id: &SessionId) -> Result<(SessionMeta, Vec<SessionEvent>), Error> {
        self.session_store.load(&session_id.0).map_err(|error| match error {
            SessionStoreError::Io(error) if error.kind() == std::io::ErrorKind::NotFound => {
                error!("Session not found: {session_id}");
                acp::Error::session_not_found(session_id.clone()).into()
            }
            error => {
                error!("Failed to load session {session_id}: {error}");
                Error::internal_error()
            }
        })
    }

    fn session_deps(&self, catalog: &AgentCatalog, session_id: &str) -> AgentDeps {
        self.agent_deps
            .clone()
            .with_agent_registry(catalog.registry().clone())
            .with_session_affinity_key(session_id)
            .with_conversation_id(session_id)
    }

    fn production_runtime_factory(&self, cwd: PathBuf, deps: AgentDeps) -> Arc<dyn RuntimeFactory> {
        Arc::new(ProductionRuntimeFactory::new(cwd, deps, self.elicitation.get().cloned().unwrap_or_default()))
    }

    fn resolve_new_session(&self, mode_catalog: &mut SessionModeCatalog) -> Result<SessionConfigState, Error> {
        let default_model = pick_default_model(&mode_catalog.available).cloned().ok_or_else(|| {
            error!("No models available — set an API key env var (e.g. ANTHROPIC_API_KEY)");
            Error::internal_error()
        })?;
        let selection = match &self.config.initial_selection {
            InitialSessionSelection::Agent(agent) => {
                if !mode_catalog.modes.iter().any(|mode| mode.name == *agent) {
                    warn!("Unknown or unavailable agent `{agent}` requested via --agent");
                    return Err(Error::invalid_params());
                }
                self.config.initial_selection.clone()
            }
            InitialSessionSelection::Model { model, reasoning_effort } => {
                let model = parse_available_model(model, &mode_catalog.available)?;
                InitialSessionSelection::Model { model: model.to_string(), reasoning_effort: *reasoning_effort }
            }
            InitialSessionSelection::Default if mode_catalog.specs.catalog().default_agent().is_none() => {
                InitialSessionSelection::Model { model: default_model.to_string(), reasoning_effort: None }
            }
            InitialSessionSelection::Default => self.config.initial_selection.clone(),
        };

        let selected =
            resolve_agent_from_catalog(mode_catalog.specs.catalog().clone(), &selection).map_err(|error| {
                warn!("Failed to resolve initial agent: {error}");
                Error::invalid_params()
            })?;

        if selected.spec.name == "__default__" {
            Ok(resolve_model_spec_session(mode_catalog, selected.spec))
        } else {
            if !mode_catalog.modes.iter().any(|mode| mode.name == selected.spec.name) {
                warn!("Configured default agent `{}` is unavailable", selected.spec.name);
                return Err(Error::invalid_params());
            }
            resolve_named_session(mode_catalog, &selected.spec.name)
        }
    }

    async fn load_mode_catalog(&self, cwd: &Path) -> Result<SessionModeCatalog, Error> {
        let catalog = self
            .config
            .settings_source
            .load_agent_catalog(cwd)
            .map_err(|e| {
                error!("Failed to load agent catalog: {e}");
                Error::invalid_params()
            })?
            .with_provider_connections(self.config.provider_connections.clone());

        let available = self.available_models().await;
        let modes = Modes::from_specs(catalog.all(), &available);

        Ok(SessionModeCatalog { specs: SessionAgents::new(catalog), modes, available })
    }
}

struct SessionModeCatalog {
    specs: SessionAgents,
    modes: Modes,
    available: Arc<[LlmModel]>,
}

fn resolve_loaded_session(
    mode_catalog: &mut SessionModeCatalog,
    meta: &SessionMeta,
    events: &[SessionEvent],
) -> Result<SessionConfigState, Error> {
    let last_switch = events.iter().rev().find_map(|event| match event {
        SessionEvent::Control(SessionControlEvent::AgentSwitched { to, .. }) => Some(to.as_deref()),
        _ => None,
    });
    if let Some(Some(name)) = last_switch {
        return resolve_named_session(mode_catalog, name);
    }
    let model = meta.model.parse::<ModelSpec>().map_err(|error| {
        error!(%error, "Failed to parse restored model '{}'", meta.model);
        Error::invalid_params()
    })?;
    if last_switch.is_none()
        && let Some(name) = &meta.selected_mode
    {
        let mut config = resolve_named_session(mode_catalog, name)?;
        config.model = model.to_string();
        config.reasoning_effort = model.clamp_reasoning_effort(config.reasoning_effort);
        return Ok(config);
    }
    let mut spec = mode_catalog.specs.catalog().default_spec(&model.models()[0], None);
    spec.model = model.to_string();
    Ok(resolve_model_spec_session(mode_catalog, spec))
}

fn resolve_model_spec_session(mode_catalog: &mut SessionModeCatalog, spec: AgentSpec) -> SessionConfigState {
    let config = SessionConfigState::with_selection(spec.model.clone(), None, spec.reasoning_effort);
    mode_catalog.specs.set_default(spec);
    config
}

fn resolve_named_session(mode_catalog: &SessionModeCatalog, name: &str) -> Result<SessionConfigState, Error> {
    let spec = mode_catalog.specs.get(&AgentKey::Named(name.to_owned())).ok_or_else(|| {
        error!("Failed to resolve runtime inputs for mode '{name}'");
        Error::invalid_params()
    })?;
    Ok(SessionConfigState::with_selection(spec.model.clone(), Some(name.to_string()), spec.reasoning_effort))
}

fn parse_available_model(model: &str, available: &[LlmModel]) -> Result<LlmModel, Error> {
    let parsed = model.parse().map_err(|e: String| {
        warn!("Failed to parse --model `{model}`: {e}");
        Error::invalid_params()
    })?;

    if available.contains(&parsed) {
        Ok(parsed)
    } else {
        warn!("Requested model `{model}` is not available");
        Err(Error::invalid_params())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SONNET: &str = "anthropic:claude-sonnet-4-5";
    const DEEPSEEK: &str = "deepseek:deepseek-v4-flash";
    const BEDROCK_ARN_AS_MODEL_REJECTED: &str =
        "bedrock:arn:aws:bedrock:us-west-2:000000000000:application-inference-profile/000000000000";

    #[test]
    fn parse_available_model_rejects_bedrock_inference_profile_arn() {
        let available: Vec<LlmModel> = Vec::new();
        let error = parse_available_model(BEDROCK_ARN_AS_MODEL_REJECTED, &available).unwrap_err();
        assert_eq!(error, Error::invalid_params());
    }

    #[test]
    fn parse_available_model_rejects_unknown_catalog_model() {
        let available: Vec<LlmModel> = vec![DEEPSEEK.parse().unwrap()];
        assert!(parse_available_model(SONNET, &available).is_err());
    }

    #[test]
    fn parse_available_model_accepts_catalog_model_when_present() {
        let sonnet: LlmModel = SONNET.parse().unwrap();
        let available = vec![sonnet.clone()];
        assert_eq!(parse_available_model(SONNET, &available).unwrap(), sonnet);
    }
}
