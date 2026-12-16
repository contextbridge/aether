use aether_auth::OAuthCredentialStorage;
use aether_core::core::{AgentDeps, SubAgentSessions};
use aether_core::events::DynObserverFactory;
use aether_project::AgentCatalog;
use aether_sessions::model::{SessionControlEvent, SessionEvent, SessionMeta, last_agent_from_events};
use agent_client_protocol::v2::schema::{self as acp, NewSessionRequest, ResumeSessionRequest, SessionId};
use agent_client_protocol::{Client, ConnectionTo, Error};
use llm::ProviderConnectionOverrides;
use llm::catalog::{LlmModel, ModelSpec, get_local_models};
use llm::types::IsoString;
use mcp_utils::model::ElicitationCapability;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use tokio::sync::OnceCell;
use tracing::{error, info};

use super::actor::SessionActorInit;
use super::agent_key::AgentKey;
use super::agents::SessionAgents;
use super::config::SessionConfigState;
use super::hooks::SessionHooks;
use super::model::{Modes, parse_available_spec, pick_default_model};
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

    pub(crate) async fn prepare_new(
        &self,
        args: NewSessionRequest,
        cx: Option<&ConnectionTo<Client>>,
    ) -> Result<SessionActorInit, Error> {
        let cwd = args.cwd.into_inner();
        info!("Creating new session with cwd: {cwd:?}");
        let session_id = uuid::Uuid::new_v4().to_string();

        let mut mode_catalog = self.load_mode_catalog(&cwd).await?;
        let resolved = mode_catalog.start(&self.config.initial_selection)?;

        let meta = SessionMeta {
            session_id: session_id.clone(),
            cwd: cwd.clone(),
            model: resolved.config.active_model.clone(),
            selected_mode: resolved.config.selected_mode.clone(),
            created_at: IsoString::now().0,
        };
        if let Err(e) = self.session_store.append_meta(&session_id, &meta) {
            error!("Failed to write session meta: {e}");
        }

        Ok(self.prepare_session(
            SessionId::new(session_id),
            cwd,
            args.mcp_servers,
            mode_catalog,
            resolved,
            Vec::new(),
            false,
            cx,
        ))
    }

    pub(crate) async fn prepare_resume(
        &self,
        args: ResumeSessionRequest,
        cx: &ConnectionTo<Client>,
        replay: bool,
    ) -> Result<SessionActorInit, Error> {
        let ResumeSessionRequest { session_id, cwd, mcp_servers, .. } = args;
        let cwd = cwd.into_inner();
        let session_id_string = session_id.0.to_string();
        info!("Restoring session: {session_id_string}");

        let (meta, events) = self.session_store.load(&session_id_string).map_err(|error| match error {
            SessionStoreError::Io(error) if error.kind() == std::io::ErrorKind::NotFound => {
                error!("Session not found: {session_id_string}");
                Error::invalid_params()
            }
            error => {
                error!("Failed to load session {session_id_string}: {error}");
                Error::internal_error()
            }
        })?;

        let mut mode_catalog = self.load_mode_catalog(&cwd).await?;
        let selection = match last_agent_from_events(meta.selected_mode, &events) {
            Some(name) => InitialSessionSelection::Agent(name),
            None => InitialSessionSelection::Model { model: meta.model, reasoning_effort: None },
        };
        let mut resolved = mode_catalog.resolve(&selection)?;
        let config = &mut resolved.config;
        let providers = config.providers(mode_catalog.specs.catalog());
        if let Some(SessionEvent::Control(SessionControlEvent::ModelSelected { model, reasoning_effort })) =
            events.iter().rfind(|event| matches!(event, SessionEvent::Control(_)))
            && let Err(error) = config.select_model(providers, &mode_catalog.available, model, *reasoning_effort)
        {
            tracing::warn!(%model, %error, "Cannot restore saved model; using the session default");
        }
        Ok(self.prepare_session(session_id, cwd, mcp_servers, mode_catalog, resolved, events, replay, Some(cx)))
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

    #[allow(clippy::too_many_arguments)]
    fn prepare_session(
        &self,
        session_id: SessionId,
        cwd: PathBuf,
        mcp_servers: Vec<acp::McpServer>,
        mode_catalog: SessionModeCatalog,
        resolved: ResolvedSession,
        transcript: Vec<SessionEvent>,
        replay: bool,
        cx: Option<&ConnectionTo<Client>>,
    ) -> SessionActorInit {
        let agent_deps = self.session_deps(mode_catalog.specs.catalog(), session_id.0.as_ref());
        let runtime_factory = self
            .config
            .runtime_factory
            .clone()
            .unwrap_or_else(|| self.production_runtime_factory(cwd.clone(), agent_deps.clone()));
        SessionActorInit {
            session_id,
            cwd,
            mcp_servers,
            connection: cx.cloned(),
            repository: self.session_store.clone(),
            oauth_credential_store: Arc::clone(&self.oauth_credential_store),
            agent_deps,
            active_agent: resolved.active_agent,
            specs: mode_catalog.specs,
            runtime_factory,
            transcript,
            replay,
            modes: mode_catalog.modes,
            available: mode_catalog.available,
            config: resolved.config,
            hooks: self.config.hooks.clone(),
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

        let mut available = self.available_models().await.to_vec();
        for agent in catalog.user_invocable() {
            let spec = agent.model.parse::<ModelSpec>().map_err(|_| Error::invalid_params())?;
            for model in spec.models() {
                if model.provider_enum().is_compatible() && !available.contains(model) {
                    available.push(model.clone());
                }
            }
        }
        let modes = Modes::from_specs(catalog.all(), &available);

        Ok(SessionModeCatalog { specs: SessionAgents::new(catalog), modes, available: available.into() })
    }
}

struct SessionModeCatalog {
    specs: SessionAgents,
    modes: Modes,
    available: Arc<[LlmModel]>,
}

struct ResolvedSession {
    active_agent: AgentKey,
    config: SessionConfigState,
}

impl SessionModeCatalog {
    fn start(&mut self, selection: &InitialSessionSelection) -> Result<ResolvedSession, Error> {
        let catalog = self.specs.catalog();
        if matches!(selection, InitialSessionSelection::Default) && catalog.default_agent().is_none() {
            let model = pick_default_model(&self.available, catalog.provider_connections()).ok_or_else(|| {
                Error::invalid_params().data("No models available. Check credentials and provider model lists.")
            })?;
            return self.resolve(&InitialSessionSelection::Model { model: model.to_string(), reasoning_effort: None });
        }
        let resolved = self.resolve(selection)?;
        if parse_available_spec(&self.available, &resolved.config.active_model).is_none() {
            return Err(Error::invalid_params().data(format!("Unavailable model `{}`", resolved.config.active_model)));
        }
        Ok(resolved)
    }

    fn resolve(&mut self, selection: &InitialSessionSelection) -> Result<ResolvedSession, Error> {
        let spec = resolve_agent_from_catalog(self.specs.catalog(), selection)
            .map_err(|error| Error::invalid_params().data(error.to_string()))?;
        let active_agent = if spec.name == "__default__" {
            AgentKey::Default
        } else if spec.exposure.user_invocable {
            AgentKey::Named(spec.name.clone())
        } else {
            return Err(Error::invalid_params());
        };
        let config =
            SessionConfigState::with_selection(spec.model.clone(), active_agent.agent_name(), spec.reasoning_effort);
        if active_agent == AgentKey::Default {
            self.specs.set_default(spec);
        }
        Ok(ResolvedSession { active_agent, config })
    }
}
