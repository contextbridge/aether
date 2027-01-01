use crate::acp::protocol::{elicitation, notify};
use crate::runtime::RuntimeBuilder;
use aether_auth::OAuthCredentialStorage;
use aether_core::core::AgentDeps;
use aether_core::events::{AgentCommand, AgentEvent, Command, TurnEvent, TurnOutcome};
use aether_core::mcp::McpCatalog;
use aether_sessions::model::{SessionControlEvent, SessionEvent, last_session_usage};
use aether_sessions::transcript::conversation_messages_from_events;
use agent_client_protocol::v2::schema::{
    self as acp, IdleStateUpdate, PromptResponse, RunningStateUpdate, SessionId, SessionUpdate,
    SetSessionConfigOptionResponse, StateUpdate, StopReason,
};
use agent_client_protocol::{Client, ConnectionTo, Error, Responder};
use foxfire_acp::aether::McpNotification;
use foxfire_acp::mcp_status::{McpServerStatus, McpServerStatusEntry};
use futures::{FutureExt, StreamExt, future::BoxFuture};
use llm::catalog::LlmModel;
use llm::{ContentBlock, MessageId, ProviderConnectionOverrides};
use mcp_utils::client::{Elicitation, ElicitationRequest, ElicitationSink};
use mcp_utils::model::ElicitationCapability;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use super::agent_key::AgentKey;
use super::agents::SessionAgents;
use super::config::SessionConfigState;
use super::config_setting::ConfigSetting;
use super::error::SessionError;
use super::model::Modes;
use super::prompts::{PreparingPrompt, PromptQueue, SubmittedPrompt};
use super::runtime::{AgentRuntime, RuntimeFactory};
use crate::acp::protocol::commands::available_commands;
use crate::acp::protocol::events::{NotificationMode, project_agent_event, stop_reason};
use crate::acp::protocol::mcp::{map_acp_mcp_servers, same_servers};
use crate::acp::protocol::mcp_transport::{ServerIds, server_ids};
use crate::acp::protocol::replay::replay_to_client;
use crate::acp::state::validate_prompt_support;
use crate::slash_commands::{expand_slash_command_in_content, prompt_commands};
use aether_sessions::SessionStore;

/// Capacity of the per-session command channel feeding the actor loop.
const SESSION_COMMAND_CHANNEL_CAPACITY: usize = 50;
const ELICITATION_CHANNEL_CAPACITY: usize = 32;

/// A command routed to a single session's actor. The actor is the only consumer
/// of these, so per-session state never needs an additional lock.
pub(crate) enum SessionCommand {
    Prompt {
        content: Vec<ContentBlock>,
        display_content: Vec<acp::ContentBlock>,
        responder: Responder<PromptResponse>,
    },
    Cancel,
    Resume {
        replay: bool,
        cwd: PathBuf,
        mcp_servers: Vec<acp::McpServer>,
        responder: Responder<acp::ResumeSessionResponse>,
    },
    SetConfig {
        setting: ConfigSetting,
        responder: Responder<SetSessionConfigOptionResponse>,
    },
    AuthenticateMcp {
        server_name: String,
    },
    RefreshConfigOptions,
}

impl SessionCommand {
    pub(crate) fn reject(self, error: Error) {
        match self {
            Self::Prompt { responder, .. } => {
                let _ = responder.respond_with_error(error);
            }
            Self::SetConfig { responder, .. } => {
                let _ = responder.respond_with_error(error);
            }
            Self::Resume { responder, .. } => {
                let _ = responder.respond_with_error(error);
            }
            Self::Cancel | Self::AuthenticateMcp { .. } | Self::RefreshConfigOptions => {}
        }
    }
}

/// The command channel and joined shutdown for the one live session.
pub(crate) struct SessionHandle {
    pub(super) id: SessionId,
    cmd_tx: mpsc::Sender<SessionCommand>,
    cancel: CancellationToken,
    join: JoinHandle<()>,
}

impl SessionHandle {
    /// Clone the command channel so callers can route without holding the
    /// registry lock across an await.
    pub(crate) fn command_sender(&self) -> mpsc::Sender<SessionCommand> {
        self.cmd_tx.clone()
    }

    pub(crate) async fn shutdown(&mut self) {
        self.cancel.cancel();
        let _ = (&mut self.join).await;
    }
}

impl Drop for SessionHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Clone)]
pub(crate) struct SessionIo {
    connection: ConnectionTo<Client>,
    session_id: SessionId,
}

impl SessionIo {
    pub(crate) fn new(connection: ConnectionTo<Client>, session_id: SessionId) -> Self {
        Self { connection, session_id }
    }

    pub(crate) fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    pub(crate) fn for_session(&self, session_id: SessionId) -> Self {
        Self { session_id, ..self.clone() }
    }

    pub(crate) fn send_update(&self, update: acp::SessionUpdate) {
        self.send(acp::UpdateSessionNotification::new(self.session_id.clone(), update));
    }

    pub(crate) fn send(&self, notification: impl agent_client_protocol::JsonRpcNotification) {
        notify(&self.connection, notification);
    }
}

pub(crate) struct Session {
    pub io: SessionIo,
    pub cwd: PathBuf,
    pub mcp_servers: Vec<acp::McpServer>,
    pub elicitation: ElicitationCapability,
    pub repository: Arc<SessionStore>,
    pub oauth_credential_store: Arc<dyn OAuthCredentialStorage>,
    pub agent_deps: AgentDeps,
    pub active_agent: AgentKey,
    pub specs: SessionAgents,
    pub runtime_factory: Arc<dyn RuntimeFactory>,
    pub transcript: Vec<SessionEvent>,
    pub replay: bool,
    pub modes: Modes,
    pub available: Arc<[LlmModel]>,
    pub config: SessionConfigState,
}

impl Session {
    pub(crate) fn config_options(&self) -> Vec<acp::SessionConfigOption> {
        self.config.config_options(
            &self.modes,
            &self.available,
            self.specs.catalog(),
            self.oauth_credential_store.as_ref(),
        )
    }
}

/// The mutable per-session state. The actor loop is the only owner; all mutation
/// is serialized through the command channel.
pub(crate) struct SessionActor {
    session: Session,
    server_ids: watch::Sender<ServerIds>,
    cancel: CancellationToken,
    runtimes: HashMap<AgentKey, AgentRuntime>,
    elicitation_tx: mpsc::Sender<Elicitation>,
    elicitation_rx: mpsc::Receiver<Elicitation>,
    prompts: PromptQueue,
    command_refresh: Option<BoxFuture<'static, Vec<acp::AvailableCommand>>>,
    advertised_servers: Option<Vec<String>>,
}

impl SessionActor {
    pub(crate) async fn spawn(session: Session) -> Result<SessionHandle, SessionError> {
        let cancel = CancellationToken::new();
        let (elicitation_tx, elicitation_rx) = mpsc::channel(ELICITATION_CHANNEL_CAPACITY);
        let mut actor = SessionActor {
            server_ids: watch::Sender::new(server_ids(&session.mcp_servers)),
            session,
            cancel: cancel.clone(),
            runtimes: HashMap::new(),
            elicitation_tx,
            elicitation_rx,
            prompts: PromptQueue::default(),
            command_refresh: None,
            advertised_servers: None,
        };
        let active = actor.session.active_agent.clone();
        actor.ensure_running(&active).await?;
        if actor.session.replay {
            replay_to_client(&actor.session.transcript, &actor.session.io);
        }
        let (cmd_tx, cmd_rx) = mpsc::channel(SESSION_COMMAND_CHANNEL_CAPACITY);
        let id = actor.session.io.session_id.clone();
        let join = tokio::spawn(actor.run(cmd_rx));

        Ok(SessionHandle { id, cmd_tx, cancel, join })
    }

    async fn run(mut self, mut cmd_rx: mpsc::Receiver<SessionCommand>) {
        self.publish_active_mcps();
        let shutdown = self.cancel.clone();
        loop {
            let runtime = self.runtimes.get_mut(&self.session.active_agent).expect("active runtime is running");
            let (agent_events, mcp_changes) = runtime.events();
            tokio::select! {
                biased;
                () = shutdown.cancelled() => {
                    self.shutdown().await;
                    break;
                }
                Some(cmd) = cmd_rx.recv() => {
                    self.on_session_command(cmd).await;
                }
                Some((prompt, content)) = self.prompts.next_prepared(), if self.prompts.is_preparing() => {
                    self.submit_prompt(prompt, content).await;
                }
                commands = async { self.command_refresh.as_mut().unwrap().await }, if self.command_refresh.is_some() => {
                    self.command_refresh = None;
                    let update = acp::AvailableCommandsUpdate::new(commands);
                    self.session.io.send_update(SessionUpdate::AvailableCommandsUpdate(update));
                }
                Some(event) = agent_events.recv() => {
                    self.on_agent_event(event).await;
                }
                Some(elicitation) = self.elicitation_rx.recv() => on_elicitation(&self.session.io, elicitation),
                Some(()) = mcp_changes.next() => {
                    let statuses = self.active_runtime().mcp().statuses();
                    self.publish_mcps(statuses);
                }
                else => break,
            }
        }
        for runtime in self.runtimes.into_values() {
            runtime.shutdown().await;
        }
    }

    fn refresh_available_commands(&mut self, servers: &[McpServerStatusEntry]) {
        let connected = servers
            .iter()
            .filter(|server| matches!(server.status, McpServerStatus::Connected { .. }))
            .map(|server| server.name.clone())
            .collect::<Vec<_>>();
        if self.advertised_servers.as_ref() == Some(&connected) {
            return;
        }
        let mcp = self.active_runtime().mcp().clone();
        self.command_refresh = Some(async move { available_commands(&prompt_commands(&mcp).await) }.boxed());
        self.advertised_servers = Some(connected);
    }

    fn active_runtime(&self) -> &AgentRuntime {
        self.runtimes.get(&self.session.active_agent).expect("the active agent's runtime runs for the whole session")
    }

    fn active_provider_connections(&self) -> ProviderConnectionOverrides {
        self.session.specs.get(&self.session.active_agent).map_or_default(|spec| spec.provider_connections.clone())
    }

    async fn select_agent(&mut self, agent_name: &str) -> Result<Option<SessionEvent>, SessionError> {
        let target = AgentKey::Named(agent_name.to_owned());
        self.ensure_running(&target).await?;
        if target == self.session.active_agent {
            return Ok(None);
        }

        let from = self.session.active_agent.agent_name();
        let to = target.agent_name();
        self.session.active_agent = target;

        Ok(Some(SessionEvent::Control(SessionControlEvent::AgentSwitched { from, to })))
    }

    async fn send_active_command(&mut self, command: Command) -> Result<(), SessionError> {
        self.active_runtime().send_agent_command(command).await
    }

    async fn ensure_running(&mut self, target: &AgentKey) -> Result<(), SessionError> {
        let messages = conversation_messages_from_events(&self.session.transcript);
        if let Some(runtime) = self.runtimes.get(target) {
            return runtime.replace_conversation(messages).await;
        }

        let spec = self.session.specs.get(target).ok_or_else(|| SessionError::AgentNotFound(target.display_name()))?;
        let usage_seed = last_session_usage(&self.session.transcript).cloned();
        let client_servers = map_acp_mcp_servers(
            self.session.mcp_servers.clone(),
            &self.session.cwd,
            &self.session.io.connection,
            &self.server_ids,
        );
        let builder = RuntimeBuilder::from_spec(self.session.cwd.clone(), spec.clone())
            .agent_deps(self.session.agent_deps.clone())
            .elicitation(ElicitationSink::new(self.elicitation_tx.clone(), self.session.elicitation.clone()))
            .resume_usage(usage_seed);
        let spawned = self.session.runtime_factory.spawn(&spec.name, builder, messages, client_servers);
        let runtime = tokio::select! {
            biased;
            () = self.cancel.cancelled() => return Err(SessionError::Cancelled),
            runtime = spawned => runtime?,
        };
        self.runtimes.insert(target.clone(), runtime);
        Ok(())
    }
}

impl SessionActor {
    async fn on_session_command(&mut self, cmd: SessionCommand) {
        match cmd {
            SessionCommand::Prompt { content, display_content, responder } => {
                self.start_prompt(content, display_content, responder).await;
            }
            SessionCommand::Resume { cwd, mcp_servers, replay, responder } => {
                if self.session.cwd != cwd || !same_servers(&self.session.mcp_servers, &mcp_servers) {
                    let _ = responder.respond_with_error(
                        Error::invalid_params().data("live session cwd and MCP servers cannot be changed"),
                    );
                    return;
                }
                let previous = self.server_ids.send_replace(server_ids(&mcp_servers));
                self.session.mcp_servers = mcp_servers;
                self.reconnect_client_servers(&previous).await;
                if replay {
                    replay_to_client(&self.session.transcript, &self.session.io);
                }
                let state = if self.prompts.is_running() {
                    StateUpdate::Running(RunningStateUpdate::new())
                } else {
                    StateUpdate::Idle(IdleStateUpdate::new())
                };
                self.session.io.send_update(acp::SessionUpdate::StateUpdate(state));
                self.publish_active_mcps();
                let _ =
                    responder.respond(acp::ResumeSessionResponse::new().config_options(self.session.config_options()));
            }
            SessionCommand::Cancel => self.cancel_turn().await,
            SessionCommand::SetConfig { setting, responder } => {
                let _ = responder.respond_with_result(self.set_config(&setting).await);
            }
            SessionCommand::RefreshConfigOptions => {
                let options = self.session.config_options();
                self.session
                    .io
                    .send_update(acp::SessionUpdate::ConfigOptionUpdate(acp::ConfigOptionUpdate::new(options)));
            }
            SessionCommand::AuthenticateMcp { server_name } => {
                let mcp = self.active_runtime().mcp().clone();
                tokio::spawn(async move {
                    if let Err(error) = mcp.authenticate(&server_name).await {
                        warn!(%error, server = server_name, "MCP server authentication failed");
                    }
                });
            }
        }
    }

    async fn start_prompt(
        &mut self,
        content: Vec<ContentBlock>,
        display_content: Vec<acp::ContentBlock>,
        responder: Responder<PromptResponse>,
    ) {
        let idle = self.prompts.is_idle();
        let model = if idle { self.session.config.effective_model() } else { &self.session.config.active_model };
        if let Err(error) = validate_prompt_support(model, &content) {
            let _ = responder.respond_with_error(error);
            return;
        }
        match self.prepare_prompt_runtime(idle).await {
            Ok(mcp) => {
                self.prompts.prepare(
                    display_content,
                    responder,
                    async move { expand_slash_command_in_content(&mcp, content).await }.boxed(),
                );
            }
            Err(error) => {
                error!("Prompt preparation failed: {error}");
                let _ = responder.respond_with_error(Error::internal_error());
            }
        }
    }

    async fn submit_prompt(&mut self, prompt: PreparingPrompt, content: Vec<ContentBlock>) {
        let command = Command::with_message_id(prompt.message_id.clone(), content.clone());
        match self.send_active_command(command).await {
            Ok(()) => self.prompts.submit(prompt, content),
            Err(error) => {
                error!("Failed to submit prompt: {error}");
                let _ = prompt.responder.respond_with_error(Error::internal_error());
                self.settle().await;
            }
        }
    }

    async fn cancel_turn(&mut self) {
        self.prompts.cancel_preparing();
        if self.prompts.has_agent_work() {
            let _ = self.send_active_command(Command::cancel()).await;
        } else {
            self.settle().await;
        }
    }

    async fn shutdown(&mut self) {
        self.cancel_turn().await;
        self.prompts.cancel_submitted();
        if self.prompts.is_running() {
            self.finish_turn(StopReason::Cancelled).await;
        }
    }

    async fn on_agent_event(&mut self, event: AgentEvent) {
        match &event {
            AgentEvent::Turn(TurnEvent::Started { .. }) => self.begin_turn(),
            AgentEvent::Turn(TurnEvent::UserMessageInserted { message_id }) => self.insert_prompt(message_id),
            AgentEvent::Turn(TurnEvent::UserMessageDiscarded { message_id }) => self.discard_prompt(message_id),
            _ => {}
        }
        self.record_agent_event(&event);
        if self.prompts.is_running()
            && let Some(outcome) = event.turn_outcome()
        {
            if let TurnOutcome::Failed { error, .. } = outcome {
                error!("Turn failed: {error}");
            }
            self.finish_turn(stop_reason(outcome)).await;
        }
    }

    fn begin_turn(&mut self) {
        self.prompts.turn_started();
        self.session.io.send_update(SessionUpdate::StateUpdate(StateUpdate::Running(RunningStateUpdate::new())));
    }

    fn insert_prompt(&mut self, message_id: &MessageId) {
        let Some(SubmittedPrompt { responder, event, echo }) = self.prompts.take_submitted(message_id) else { return };
        self.persist_event(event);
        self.session.io.send_update(SessionUpdate::UserMessage(echo));
        let _ = responder.respond(PromptResponse::new(message_id.to_string()));
    }

    fn discard_prompt(&mut self, message_id: &MessageId) {
        if let Some(prompt) = self.prompts.take_submitted(message_id) {
            let _ = prompt.responder.respond_with_error(Error::request_cancelled());
        }
    }

    async fn finish_turn(&mut self, reason: acp::StopReason) {
        info!("Turn completed, stop reason: {reason:?}");
        self.prompts.turn_ended();
        self.session
            .io
            .send_update(SessionUpdate::StateUpdate(StateUpdate::Idle(IdleStateUpdate::new().stop_reason(reason))));
        self.settle().await;
    }

    async fn settle(&mut self) {
        if !self.cancel.is_cancelled()
            && self.prompts.is_idle()
            && let Err(error) = self.activate_selected_mode().await
        {
            error!(%error, "Failed to activate selected mode");
        }
    }

    async fn prepare_prompt_runtime(&mut self, idle: bool) -> Result<McpCatalog, SessionError> {
        if idle {
            self.activate_selected_mode().await?;
            if let Some(model) = self.session.config.pending_model.clone() {
                let (provider, _) = self
                    .session
                    .agent_deps
                    .model_providers()
                    .parse(&model, &self.active_provider_connections())
                    .await?;
                self.send_active_command(Command::agent(AgentCommand::SwitchModel(provider))).await?;
                self.session.config.active_model = model;
                self.session.config.pending_model = None;
            }
            self.send_active_command(Command::agent(AgentCommand::SetReasoningEffort(
                self.session.config.reasoning_effort,
            )))
            .await?;
        }
        Ok(self.active_runtime().mcp().clone())
    }

    async fn set_config(&mut self, setting: &ConfigSetting) -> Result<SetSessionConfigOptionResponse, Error> {
        let providers = self.session.config.providers(self.session.specs.catalog());
        self.session.config.apply_config_change(providers, &self.session.modes, &self.session.available, setting)?;
        if self.prompts.is_idle() {
            self.activate_selected_mode().await.map_err(|_| Error::internal_error())?;
        }
        if self.session.config.pending_mode.is_none() && !matches!(setting, ConfigSetting::Mode(_)) {
            self.persist_model();
        }
        Ok(SetSessionConfigOptionResponse::new(self.session.config_options()))
    }

    fn persist_model(&mut self) {
        self.persist_event(SessionEvent::Control(SessionControlEvent::ModelSelected {
            model: self.session.config.effective_model().to_owned(),
            reasoning_effort: self.session.config.reasoning_effort,
        }));
    }

    async fn activate_selected_mode(&mut self) -> Result<(), SessionError> {
        let Some(mode) = self.session.config.pending_mode.clone() else { return Ok(()) };
        if let Some(event) = self.select_agent(&mode.name).await? {
            self.persist_event(event);
        }
        let config = &mut self.session.config;
        config.pending_mode = None;
        config.active_model = mode.model;
        if config.pending_model.is_some() || config.reasoning_effort != mode.reasoning_effort {
            self.persist_model();
        }
        self.publish_active_mcps();
        Ok(())
    }

    async fn reconnect_client_servers(&mut self, previous: &ServerIds) {
        let changed = self.session.mcp_servers.iter().filter_map(|server| match server {
            acp::McpServer::Acp(server) if previous.get(&server.name) != Some(&server.server_id) => Some(&server.name),
            _ => None,
        });
        for server in changed {
            for runtime in self.runtimes.values() {
                if let Err(error) = runtime.mcp().reconnect(server).await {
                    warn!(%error, server, "Failed to reconnect client MCP server");
                }
            }
        }
    }

    fn publish_active_mcps(&mut self) {
        let statuses = self.active_runtime().mcp().statuses();
        self.advertised_servers = None;
        self.publish_mcps(statuses);
    }

    fn publish_mcps(&mut self, servers: Vec<McpServerStatusEntry>) {
        self.refresh_available_commands(&servers);
        self.session.io.send(McpNotification::ServerStatus { servers });
    }

    fn record_agent_event(&mut self, message: &AgentEvent) {
        self.persist_event(SessionEvent::Agent(message.clone()));
        project_agent_event(message, NotificationMode::Live, &self.session.io);
    }

    fn persist_event(&mut self, event: SessionEvent) {
        if !event.is_persisted() {
            return;
        }

        if let Err(e) = self.session.repository.append_event(&self.session.io.session_id.0, &event) {
            warn!("Failed to append session log entry: {e}");
        }

        self.session.transcript.push(event);
    }
}

fn on_elicitation(io: &SessionIo, elicitation: Elicitation) {
    match elicitation {
        Elicitation::Request(elicitation) => {
            spawn_elicitation_request(&io.connection, &io.session_id, elicitation);
        }
        Elicitation::Complete { server, id } => {
            io.send(elicitation::build_acp_elicitation_completion_notification(&io.session_id, &server, &id));
        }
    }
}

fn spawn_elicitation_request(
    connection: &ConnectionTo<Client>,
    session_id: &SessionId,
    elicitation: Box<ElicitationRequest>,
) {
    let task_connection = connection.clone();
    let session_id = session_id.clone();
    let spawned = connection.spawn(async move {
        let result = async {
            let request =
                elicitation::map_mcp_elicitation_request_to_acp(&elicitation.server, &session_id, &elicitation.request)
                    .map_err(|error| error.to_string())?;
            let response =
                task_connection.send_request(request).block_task().await.map_err(|error| format!("{error:?}"))?;
            elicitation::map_acp_elicitation_response_to_mcp(response).map_err(|error| error.to_string())
        }
        .await;

        match result {
            Ok(result) => elicitation.respond(result),
            Err(error) => error!("ACP elicitation failed: {error}"),
        }
        Ok(())
    });
    if let Err(e) = spawned {
        error!("Failed to spawn elicitation request handler: {e:?}");
    }
}
