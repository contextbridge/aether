use super::protocol::notify;
use aether_auth::OAuthCredentialStorage;
use aether_telemetry::TelemetryRuntime;
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v2::schema::{
    self as acp, AgentCapabilities, AuthMethod, CancelSessionNotification, CloseSessionRequest, CloseSessionResponse,
    Implementation, InitializeRequest, InitializeResponse, ListSessionsRequest, ListSessionsResponse, LoginAuthRequest,
    LoginAuthResponse, LogoutAuthRequest, LogoutAuthResponse, McpCapabilities, NewSessionRequest, NewSessionResponse,
    PromptAudioCapabilities, PromptCapabilities, PromptEmbeddedContextCapabilities, PromptImageCapabilities,
    PromptRequest, PromptResponse, ResumeSessionRequest, ResumeSessionResponse, SetSessionConfigOptionRequest,
    SetSessionConfigOptionResponse, SetSessionTitleRequest, SetSessionTitleResponse,
};
use agent_client_protocol::{Client, ConnectionTo, Error, Responder};
use foxfire_acp::aether::{
    AetherCapabilities, AetherMeta, McpRequest, PromptSearchParams, PromptSearchResponse, SessionDisplayMeta,
    SessionPreviewParams, SessionPreviewResponse, WorkspaceListParams, WorkspaceListResponse, WorkspaceMoveParams,
    WorkspaceMoveResponse,
};
use llm::ContentBlock;
use llm::catalog::{LlmModel, ModelSpec, Provider};
use mcp_utils::model::{ElicitationCapability, FormElicitationCapability, UrlElicitationCapability};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio::task::spawn_blocking;
use tracing::{error, info};

use super::protocol::content::map_acp_to_content_blocks;
use super::session::actor::SessionCommand;
use super::session::config_setting::ConfigSetting;
use super::session::factory::{SessionFactory, SessionFactoryConfig};
use super::session::{ActiveSession, paginate_summaries};
use crate::workspace::{WorkspaceError, WorkspaceManager};
use aether_sessions::{SessionStore, SessionStoreError};

#[async_trait::async_trait]
pub(crate) trait ProviderLogin: Send + Sync {
    async fn login(&self, provider: Provider, store: &dyn OAuthCredentialStorage) -> Result<(), llm::LlmError>;
}

pub(crate) struct AcpState {
    auth_providers: Vec<&'static LlmModel>,
    login: Arc<dyn ProviderLogin>,
    active: Mutex<ActiveSession>,
    workspace_manager: Arc<WorkspaceManager>,
    factory: SessionFactory,
    telemetry: Option<Arc<TelemetryRuntime>>,
}

pub(crate) struct AcpStateConfig {
    pub(crate) providers: llm::ProviderConnectionOverrides,
    pub(crate) session_store: Arc<SessionStore>,
    pub(crate) workspace_manager: Arc<WorkspaceManager>,
    pub(crate) oauth_credential_store: Arc<dyn OAuthCredentialStorage>,
    pub(crate) telemetry: Option<Arc<TelemetryRuntime>>,
    pub(crate) sessions: SessionFactoryConfig,
}

impl AcpState {
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn sub_agents(&self) -> &aether_core::core::SubAgentSessions {
        self.factory.sub_agents()
    }

    pub(crate) fn new(config: AcpStateConfig) -> Self {
        Self::with_login(config, Arc::new(OAuthLogin))
    }

    pub(crate) fn with_login(config: AcpStateConfig, login: Arc<dyn ProviderLogin>) -> Self {
        let factory = SessionFactory::new(
            config.sessions,
            config.session_store,
            config.oauth_credential_store,
            config.telemetry.as_ref().map(|runtime| runtime.observer_factory()),
        );
        let mut seen = HashSet::new();
        let auth_providers = LlmModel::all()
            .iter()
            .filter(|model| config.providers.allows_model(model) && seen.insert(model.provider()))
            .collect();
        Self {
            auth_providers,
            login,
            active: Mutex::default(),
            workspace_manager: config.workspace_manager,
            factory,
            telemetry: config.telemetry,
        }
    }

    pub(crate) async fn initialize(&self, args: InitializeRequest) -> Result<InitializeResponse, Error> {
        info!("Received initialize request: {:?}", args);
        self.factory.set_elicitation(mcp_elicitation(&args.capabilities));
        let prompt_capabilities = prompt_capabilities_for_models(&self.factory.available_models().await);
        let aether_capabilities =
            AetherCapabilities { prompt_search: true, session_preview: true, workspace_move: true };
        let session_capabilities = acp::SessionCapabilities::new()
            .prompt(prompt_capabilities)
            .mcp(
                McpCapabilities::new()
                    .stdio(acp::McpStdioCapabilities::new())
                    .http(acp::McpHttpCapabilities::new())
                    .acp(acp::McpAcpCapabilities::new()),
            )
            .title(acp::SessionTitleCapabilities::new())
            .meta(Some(aether_capabilities.to_meta()));

        Ok(InitializeResponse::new(ProtocolVersion::V2, Implementation::new("Aether", "0.1.0"))
            .capabilities(
                AgentCapabilities::new()
                    .session(session_capabilities)
                    .auth(acp::AgentAuthCapabilities::new().status(acp::AuthStatusCapabilities::new())),
            )
            .auth_methods(build_auth_methods(&self.auth_providers)))
    }

    pub(crate) fn auth_status(&self) -> acp::AuthStatusResponse {
        let accounts: Vec<_> = self
            .auth_providers
            .iter()
            .filter_map(|model| provider_account(model, self.factory.oauth_credential_store.as_ref()))
            .collect();
        let state = if accounts.is_empty() { acp::AuthState::Unauthenticated } else { acp::AuthState::Authenticated };
        acp::AuthStatusResponse::new(state).accounts(accounts)
    }

    pub(crate) async fn login(
        &self,
        args: LoginAuthRequest,
        cx: &ConnectionTo<Client>,
    ) -> Result<LoginAuthResponse, Error> {
        info!("Received login request: {:?}", args);
        let method_id = args.method_id.0.as_ref();
        let provider = self
            .auth_providers
            .iter()
            .find(|model| model.oauth_provider_id() == Some(method_id))
            .map(|model| model.provider_enum())
            .ok_or_else(Error::invalid_params)?;
        self.login.login(provider, self.factory.oauth_credential_store.as_ref()).await.map_err(|e| {
            error!("OAuth flow failed for {method_id}: {e}");
            Error::internal_error()
        })?;
        self.factory.forget_cached_credentials().await;
        self.broadcast_auth_state(cx).await;
        Ok(LoginAuthResponse::new())
    }

    pub(crate) async fn new_session(
        &self,
        req: NewSessionRequest,
        cx: &ConnectionTo<Client>,
    ) -> Result<NewSessionResponse, Error> {
        let session = self.factory.prepare_new(req, cx).await?;
        let session_id = session.io.session_id().clone();
        let config_options = self.active.lock().await.activate(session).await?;
        Ok(NewSessionResponse::new(session_id).config_options(config_options))
    }

    pub(crate) async fn logout(
        &self,
        _req: LogoutAuthRequest,
        cx: &ConnectionTo<Client>,
    ) -> Result<LogoutAuthResponse, Error> {
        let mut result = Ok(());
        for id in Provider::ALL.iter().filter_map(|provider| provider.oauth_provider_id()) {
            if let Err(e) = self.factory.oauth_credential_store.delete(id).await {
                result = Err(Error::internal_error().data(e.to_string()));
            }
        }
        self.factory.forget_cached_credentials().await;
        self.broadcast_auth_state(cx).await;
        result?;
        Ok(LogoutAuthResponse::new())
    }

    pub(crate) async fn resume_session(
        &self,
        req: ResumeSessionRequest,
        cx: &ConnectionTo<Client>,
        responder: Responder<ResumeSessionResponse>,
    ) {
        let replay = match &req.replay_from {
            Some(acp::ReplayFrom::Start(_)) => true,
            None => false,
            Some(_) => {
                let _ = responder.respond_with_error(Error::invalid_params());
                return;
            }
        };
        let mut active = self.active.lock().await;
        if let Some(sender) = active.sender(&req.session_id) {
            drop(active);
            let command =
                SessionCommand::Resume { cwd: req.cwd.into_inner(), mcp_servers: req.mcp_servers, replay, responder };
            if let Err(closed) = sender.send(command).await {
                closed.0.reject(Error::internal_error());
            }
            return;
        }
        let result = match self.factory.prepare_resume(req, cx, replay).await {
            Ok(session) => {
                active.activate(session).await.map(|options| ResumeSessionResponse::new().config_options(options))
            }
            Err(error) => Err(error),
        };
        let _ = responder.respond_with_result(result);
    }

    pub(crate) async fn close_session(&self, req: CloseSessionRequest) -> Result<CloseSessionResponse, Error> {
        if !self.active.lock().await.close(&req.session_id).await {
            return Err(Error::invalid_params().data(format!("unknown session: {}", req.session_id)));
        }
        Ok(CloseSessionResponse::new())
    }

    pub(crate) fn list_sessions(&self, args: &ListSessionsRequest) -> Result<ListSessionsResponse, Error> {
        info!("Listing sessions, cwd filter: {:?}, cursor: {:?}", args.cwd, args.cursor);
        let mut summaries = self.factory.session_store.list();

        if let Some(cwd) = args.cwd.as_ref() {
            summaries.retain(|s| s.meta.cwd == cwd.0);
        }

        let (summaries, next_cursor) =
            paginate_summaries(summaries, args.cursor.as_ref().map(|cursor| cursor.0.as_ref()))?;
        let sessions: Vec<acp::SessionInfo> = summaries
            .into_iter()
            .map(|s| {
                let cwd = acp::AbsolutePath::new(s.meta.cwd);
                acp::SessionInfo::new(s.meta.session_id, cwd)
                    .updated_at(s.meta.created_at)
                    .title(s.title)
                    .meta(SessionDisplayMeta::new(s.meta.model, s.meta.selected_mode).to_meta())
            })
            .collect();

        info!("Found {} sessions", sessions.len());
        Ok(ListSessionsResponse::new(sessions).next_cursor(next_cursor.map(acp::SessionListCursor::new)))
    }

    pub(crate) fn set_session_title(&self, req: &SetSessionTitleRequest) -> Result<SetSessionTitleResponse, Error> {
        match self.factory.session_store.set_title(&req.session_id.0, &req.title) {
            Ok(title) => Ok(SetSessionTitleResponse::new(title)),
            Err(SessionStoreError::InvalidTitle) => {
                Err(Error::invalid_params().data("session titles must not be blank"))
            }
            Err(SessionStoreError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(acp::Error::session_not_found(req.session_id.clone()).into())
            }
            Err(e) => {
                error!("Failed to set session title: {e}");
                Err(Error::internal_error())
            }
        }
    }

    pub(crate) fn search_prompts(&self, params: &PromptSearchParams) -> Result<PromptSearchResponse, Error> {
        self.factory.session_store.search_prompts(&params.query, params.limit).map_err(|e| {
            error!("Prompt search failed: {e}");
            Error::internal_error()
        })
    }

    pub(crate) fn session_preview(&self, params: &SessionPreviewParams) -> Result<SessionPreviewResponse, Error> {
        self.factory.session_store.preview(&params.session_id).map_err(|e| {
            error!("Session preview failed: {e}");
            match e {
                SessionStoreError::Io(error) if error.kind() == std::io::ErrorKind::NotFound => Error::invalid_params(),
                _ => Error::internal_error(),
            }
        })
    }

    /// Lists managed workspaces sharing the session's repository.
    pub(crate) async fn workspace_list(&self, params: &WorkspaceListParams) -> Result<WorkspaceListResponse, Error> {
        self.workspace_request(&params.session_id, WorkspaceManager::list)
            .await
            .map(|workspaces| WorkspaceListResponse { workspaces })
    }

    /// Moves the session's uncommitted changes to the target workspace, stops
    /// the session, then relocates the stored session to the target directory.
    pub(crate) async fn workspace_move(&self, params: &WorkspaceMoveParams) -> Result<WorkspaceMoveResponse, Error> {
        let target = params.target.clone();
        let new_cwd =
            self.workspace_request(&params.session_id, move |manager, cwd| manager.move_to(cwd, &target)).await?;

        let mut active = self.active.lock().await;
        active.close(&acp::SessionId::new(params.session_id.clone())).await;
        let (session_store, session_id, relocated_cwd) =
            (Arc::clone(&self.factory.session_store), params.session_id.clone(), new_cwd.clone());
        spawn_blocking(move || session_store.relocate(&session_id, &relocated_cwd))
            .await
            .map_err(|e| Error::internal_error().data(format!("workspace task failed: {e}")))?
            .map_err(|e| Error::internal_error().data(format!("failed to relocate session: {e}")))?;
        drop(active);

        info!("Moved session {} to workspace {}", params.session_id, new_cwd.display());
        Ok(WorkspaceMoveResponse { new_cwd })
    }

    /// Route a prompt to its session actor for validation and acceptance.
    pub(crate) async fn route_prompt(&self, args: PromptRequest, responder: Responder<PromptResponse>) {
        info!("Received prompt for session: {:?}", args.session_id);
        let session_id = args.session_id;
        let display_content = foxfire_acp::content::display_content_blocks(&args.prompt);
        let content = map_acp_to_content_blocks(args.prompt);
        let command = SessionCommand::Prompt { content, display_content, responder };
        let _ = self.dispatch(&session_id, command).await;
    }

    pub(crate) async fn cancel(&self, args: CancelSessionNotification) -> Result<(), Error> {
        info!("Received cancel for session: {:?}", args.session_id);
        let session_id = args.session_id;
        if self.factory.sub_agents().cancel(&session_id.0) {
            return Ok(());
        }
        self.dispatch(&session_id, SessionCommand::Cancel).await
    }

    pub(crate) async fn set_session_config_option(
        &self,
        args: SetSessionConfigOptionRequest,
        responder: Responder<SetSessionConfigOptionResponse>,
    ) {
        match ConfigSetting::try_from(&args) {
            Ok(setting) => {
                let _ = self.dispatch(&args.session_id, SessionCommand::SetConfig { setting, responder }).await;
            }
            Err(error) => {
                let _ = responder.respond_with_error(error);
            }
        }
    }

    pub(crate) async fn on_mcp_request(&self, request: McpRequest) -> Result<(), Error> {
        info!("Received MCP ext request: {:?}", request);
        match request {
            McpRequest::Authenticate { session_id, server_name } => {
                self.dispatch(&acp::SessionId::new(session_id), SessionCommand::AuthenticateMcp { server_name }).await
            }
        }
    }

    pub(super) async fn shutdown(&self) {
        self.active.lock().await.stop().await;
        if let Some(telemetry) = &self.telemetry {
            telemetry.shutdown_or_log();
        }
    }

    async fn dispatch(&self, id: &acp::SessionId, command: SessionCommand) -> Result<(), Error> {
        let Some(sender) = self.active.lock().await.sender(id) else {
            command.reject(Error::invalid_params());
            return Err(Error::invalid_params());
        };
        sender.send(command).await.map_err(|closed| {
            closed.0.reject(Error::internal_error());
            Error::internal_error()
        })
    }

    async fn workspace_request<T: Send + 'static>(
        &self,
        id: &str,
        op: impl FnOnce(&WorkspaceManager, &Path) -> Result<T, WorkspaceError> + Send + 'static,
    ) -> Result<T, Error> {
        let store = self.factory.session_store.clone();
        let manager = self.workspace_manager.clone();
        let id = id.to_owned();
        spawn_blocking(move || {
            let cwd =
                store.session_cwd(&id).ok_or_else(|| Error::invalid_params().data(format!("unknown session: {id}")))?;
            op(&manager, &cwd).map_err(|error| workspace_error(&error))
        })
        .await
        .map_err(|error| Error::internal_error().data(format!("workspace task failed: {error}")))?
    }

    async fn broadcast_auth_state(&self, cx: &ConnectionTo<Client>) {
        let status = self.auth_status();
        notify(cx, acp::AuthStatusUpdateNotification::new(status.state).accounts(status.accounts));

        let sender = self.active.lock().await.current_sender();
        if let Some(sender) = sender {
            let _ = sender.send(SessionCommand::RefreshConfigOptions).await;
        }
    }
}

pub(crate) fn validate_prompt_support(model_value: &str, content: &[ContentBlock]) -> Result<(), Error> {
    let image = content.iter().any(ContentBlock::is_image);
    let audio = content.iter().any(|block| matches!(block, ContentBlock::Audio { .. }));
    if !image && !audio {
        return Ok(());
    }

    let spec = model_value.parse::<ModelSpec>().map_err(|_| Error::invalid_params())?;
    let supported =
        spec.models().iter().all(|model| (!image || model.supports_image()) && (!audio || model.supports_audio()));
    if supported { Ok(()) } else { Err(Error::invalid_params()) }
}

struct OAuthLogin;

#[async_trait::async_trait]
impl ProviderLogin for OAuthLogin {
    async fn login(&self, provider: Provider, store: &dyn OAuthCredentialStorage) -> Result<(), llm::LlmError> {
        llm::login(provider, store).await
    }
}

fn workspace_error(e: &WorkspaceError) -> Error {
    if e.is_invalid_input() {
        Error::invalid_params().data(e.to_string())
    } else {
        Error::internal_error().data(e.to_string())
    }
}

fn mcp_elicitation(client: &acp::ClientCapabilities) -> ElicitationCapability {
    let elicitation = client.elicitation.as_ref();
    let mut capability = ElicitationCapability::new();
    if elicitation.is_some_and(|capabilities| capabilities.form.is_some()) {
        capability = capability.with_form(FormElicitationCapability::new());
    }
    if elicitation.is_some_and(|capabilities| capabilities.url.is_some()) {
        capability = capability.with_url(UrlElicitationCapability::new());
    }
    capability
}

fn build_auth_methods(providers: &[&LlmModel]) -> Vec<AuthMethod> {
    let mut seen = HashSet::new();
    providers
        .iter()
        .filter_map(|model| Some((model.oauth_provider_id()?, model.provider_display_name())))
        .filter(|(id, _)| seen.insert(*id))
        .map(|(id, display)| AuthMethod::Agent(acp::AuthMethodAgent::new(id, display)))
        .collect()
}

fn provider_account(model: &LlmModel, store: &dyn OAuthCredentialStorage) -> Option<acp::AuthAccount> {
    let provider = model.provider_display_name();
    if model.oauth_provider_id().is_some_and(|id| store.contains(id)) {
        return Some(acp::AuthAccount::new(provider));
    }
    model
        .required_env_var()
        .filter(|var| std::env::var_os(var).is_some())
        .map(|_| acp::AuthAccount::new(format!("{provider} API key")))
}

fn prompt_capabilities_for_models(models: &[LlmModel]) -> PromptCapabilities {
    PromptCapabilities::new()
        .embedded_context(PromptEmbeddedContextCapabilities::new())
        .image(models.iter().any(LlmModel::supports_image).then(PromptImageCapabilities::new))
        .audio(models.iter().any(LlmModel::supports_audio).then(PromptAudioCapabilities::new))
}
