use crate::acp::protocol::{elicitation, notify};
use crate::acp::session::git_diff::GitDiffService;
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
use clankerdiff_protocol::client::ClientCommand;
use clankerdiff_protocol::shared::{DocumentUpdate, Event};
use foxfire_acp::aether::{GitDiffEventPayload, McpNotification};
use foxfire_acp::mcp_status::{McpServerStatus, McpServerStatusEntry};
use futures::{FutureExt, StreamExt, future::BoxFuture};
use llm::catalog::LlmModel;
use llm::{ChatMessage, ContentBlock, MessageId, ProviderConnectionOverrides};
use mcp_utils::client::{Elicitation, ElicitationRequest};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use tokio::process::Command as ProcessCommand;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use super::agent_key::AgentKey;
use super::agents::SessionAgents;
use super::config::{SessionConfigState, Switch};
use super::config_setting::ConfigSetting;
use super::error::SessionError;
use super::hooks::SessionHooks;
use super::model::Modes;
use super::prompts::{PromptQueue, SubmittedPrompt};
use super::runtime::{AgentRuntime, RuntimeFactory};
use crate::acp::protocol::commands::available_commands;
use crate::acp::protocol::events::{NotificationMode, project_agent_event, stop_reason};
use crate::acp::protocol::mcp::map_acp_mcp_servers;
use crate::acp::protocol::mcp_transport::{AttachedClient, ClientLink};
use crate::acp::protocol::replay::replay_to_client;
use crate::acp::state::validate_prompt_support;
use crate::output::print_message;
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
        client_connection: ClientConnection,
    },
    Cancel,
    Attach {
        connection: ConnectionTo<Client>,
        replay: bool,
        cwd: PathBuf,
        mcp_servers: Vec<acp::McpServer>,
        reply: oneshot::Sender<Result<Vec<acp::SessionConfigOption>, Error>>,
    },
    Detach {
        reply: oneshot::Sender<()>,
    },
    SetConfig {
        setting: ConfigSetting,
        responder: Responder<SetSessionConfigOptionResponse>,
    },
    GitDiff {
        command: ClientCommand,
    },
    GitDiffClose,
    AuthenticateMcp {
        server_name: String,
    },
    RefreshConfigOptions,
}

impl SessionCommand {
    pub(crate) fn reject(self, error: Error) {
        match self {
            Self::Prompt { client_connection, .. } => client_connection.respond_with_error(error),
            Self::SetConfig { responder, .. } => {
                let _ = responder.respond_with_error(error);
            }
            Self::Attach { reply, .. } => {
                let _ = reply.send(Err(error));
            }
            Self::Detach { reply } => {
                let _ = reply.send(());
            }
            Self::Cancel
            | Self::GitDiff { .. }
            | Self::GitDiffClose
            | Self::AuthenticateMcp { .. }
            | Self::RefreshConfigOptions => {}
        }
    }
}

pub(crate) enum ClientConnection {
    Attached(Box<Responder<PromptResponse>>),
    Detached,
}

impl ClientConnection {
    pub(crate) fn attached(responder: Responder<PromptResponse>) -> Self {
        Self::Attached(Box::new(responder))
    }

    pub(crate) fn respond(self, response: PromptResponse) {
        if let Self::Attached(responder) = self {
            let _ = responder.respond(response);
        }
    }

    pub(crate) fn respond_with_error(self, error: Error) {
        if let Self::Attached(responder) = self {
            let _ = responder.respond_with_error(error);
        }
    }
}

/// Handle the [`SessionRegistry`](crate::acp::session::registry::SessionRegistry) keeps
/// for the active session: its command channel and joined shutdown.
pub(crate) struct SessionHandle {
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
    client: AttachedClient,
    session_id: SessionId,
}

impl SessionIo {
    pub(crate) fn new(
        connection: Option<ConnectionTo<Client>>,
        mcp_servers: &[acp::McpServer],
        session_id: SessionId,
    ) -> (Self, watch::Sender<Option<ClientLink>>) {
        let (slot, client) = watch::channel(connection.map(|cx| ClientLink::new(cx, mcp_servers)));
        (Self { client, session_id }, slot)
    }

    pub(crate) fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    pub(crate) fn for_session(&self, session_id: SessionId) -> Self {
        Self { client: self.client.clone(), session_id }
    }

    pub(crate) fn send_update(&self, update: acp::SessionUpdate) {
        self.send(acp::UpdateSessionNotification::new(self.session_id.clone(), update));
    }

    pub(crate) fn send_git_diff_event(&self, event: Event<DocumentUpdate>) {
        self.send(GitDiffEventPayload { session_id: self.session_id.clone(), event });
    }

    pub(crate) fn send(&self, notification: impl agent_client_protocol::JsonRpcNotification) {
        if let Some(client) = self.client.borrow().as_ref() {
            notify(client.cx(), notification);
        }
    }
}

pub(crate) struct SessionActorInit {
    pub session_id: SessionId,
    pub cwd: PathBuf,
    pub mcp_servers: Vec<acp::McpServer>,
    pub connection: Option<ConnectionTo<Client>>,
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
    pub hooks: SessionHooks,
}

/// The mutable per-session state. The actor loop is the only owner; all mutation
/// is serialized through the command channel.
pub(crate) struct SessionActor {
    io: SessionIo,
    client: watch::Sender<Option<ClientLink>>,
    git_diff: GitDiffService,
    cwd: PathBuf,
    mcp_servers: Vec<acp::McpServer>,
    repository: Arc<SessionStore>,
    oauth_credential_store: Arc<dyn OAuthCredentialStorage>,
    agent_deps: AgentDeps,
    cancel: CancellationToken,
    active_agent: AgentKey,
    specs: SessionAgents,
    runtimes: HashMap<AgentKey, AgentRuntime>,
    runtime_factory: Arc<dyn RuntimeFactory>,
    elicitation_tx: mpsc::Sender<Elicitation>,
    elicitation_rx: mpsc::Receiver<Elicitation>,
    transcript: Vec<SessionEvent>,
    config: SessionConfigState,
    modes: Modes,
    available: Arc<[LlmModel]>,
    prompts: PromptQueue,
    command_refresh: Option<BoxFuture<'static, Vec<acp::AvailableCommand>>>,
    advertised_servers: Option<Vec<String>>,
    idle_commands: JoinSet<()>,
    hooks: SessionHooks,
    idle_deadline: Option<Instant>,
}

impl SessionActor {
    pub(crate) async fn spawn(init: SessionActorInit) -> Result<SessionHandle, SessionError> {
        let cancel = CancellationToken::new();
        let (io, client) = SessionIo::new(init.connection, &init.mcp_servers, init.session_id.clone());
        let git_diff = GitDiffService::new(init.cwd.clone(), io.clone());
        let (elicitation_tx, elicitation_rx) = mpsc::channel(ELICITATION_CHANNEL_CAPACITY);
        let mut actor = SessionActor {
            io,
            client,
            git_diff,
            cwd: init.cwd,
            mcp_servers: init.mcp_servers,
            repository: init.repository,
            oauth_credential_store: init.oauth_credential_store,
            agent_deps: init.agent_deps,
            cancel: cancel.clone(),
            active_agent: init.active_agent,
            specs: init.specs,
            runtimes: HashMap::new(),
            runtime_factory: init.runtime_factory,
            elicitation_tx,
            elicitation_rx,
            transcript: init.transcript,
            config: init.config,
            modes: init.modes,
            available: init.available,
            prompts: PromptQueue::default(),
            command_refresh: None,
            advertised_servers: None,
            idle_commands: JoinSet::new(),
            hooks: init.hooks,
            idle_deadline: None,
        };
        actor.reset_idle_deadline();
        let active = actor.active_agent.clone();
        let messages = conversation_messages_from_events(&actor.transcript);
        actor.ensure_running_with(&active, messages).await?;
        if init.replay {
            replay_to_client(&actor.transcript, &actor.io);
        }
        let (cmd_tx, cmd_rx) = mpsc::channel(SESSION_COMMAND_CHANNEL_CAPACITY);
        let join = tokio::spawn(actor.run(cmd_rx));

        Ok(SessionHandle { cmd_tx, cancel, join })
    }

    async fn run(mut self, mut cmd_rx: mpsc::Receiver<SessionCommand>) {
        self.publish_active_mcps();
        let shutdown = self.cancel.clone();
        loop {
            let runtime = self.runtimes.get_mut(&self.active_agent).expect("active runtime is running");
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
                () = sleep_until(self.idle_deadline.unwrap_or_else(Instant::now)),
                    if self.idle_deadline.is_some() && self.prompts.is_idle() =>
                {
                    self.idle_deadline = None;
                    self.spawn_idle_command();
                }
                Some(result) = self.idle_commands.join_next(), if !self.idle_commands.is_empty() => {
                    if let Err(error) = result {
                        warn!(%error, "Idle command task failed");
                    }
                }
                Some((message_id, content)) = self.prompts.next_prepared(), if self.prompts.is_preparing() => {
                    self.submit_prompt(message_id, content).await;
                }
                commands = async { self.command_refresh.as_mut().unwrap().await }, if self.command_refresh.is_some() => {
                    self.command_refresh = None;
                    let update = acp::AvailableCommandsUpdate::new(commands);
                    self.io.send_update(SessionUpdate::AvailableCommandsUpdate(update));
                }
                Some(event) = agent_events.recv() => {
                    self.on_agent_event(event).await;
                }
                Some(elicitation) = self.elicitation_rx.recv() => on_elicitation(&self.io, elicitation),
                Some(()) = mcp_changes.next() => {
                    let statuses = self.active_runtime().mcp().statuses();
                    self.publish_mcps(statuses);
                }
                else => break,
            }
        }
        self.idle_commands.shutdown().await;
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
        self.runtimes.get(&self.active_agent).expect("the active agent's runtime runs for the whole session")
    }

    fn active_provider_connections(&self) -> ProviderConnectionOverrides {
        self.specs.get(&self.active_agent).map_or_default(|spec| spec.provider_connections.clone())
    }

    async fn select_agent(&mut self, agent_name: &str) -> Result<Option<SessionEvent>, SessionError> {
        let target = AgentKey::Named(agent_name.to_owned());
        if target == self.active_agent {
            self.sync_active_conversation().await?;
            return Ok(None);
        }

        let messages = conversation_messages_from_events(&self.transcript);
        self.ensure_running_with(&target, messages).await?;

        let from = self.active_agent.agent_name();
        let to = target.agent_name();
        self.active_agent = target;

        Ok(Some(SessionEvent::Control(SessionControlEvent::AgentSwitched { from, to })))
    }

    async fn sync_active_conversation(&mut self) -> Result<(), SessionError> {
        let messages = conversation_messages_from_events(&self.transcript);
        self.active_runtime().replace_conversation(messages).await
    }

    async fn send_active_command(&mut self, command: Command) -> Result<(), SessionError> {
        self.active_runtime().send_agent_command(command).await
    }

    async fn ensure_running_with(&mut self, target: &AgentKey, messages: Vec<ChatMessage>) -> Result<(), SessionError> {
        if let Some(runtime) = self.runtimes.get(target) {
            return runtime.replace_conversation(messages).await;
        }

        let spec = self.specs.get(target).ok_or_else(|| SessionError::AgentNotFound(target.display_name()))?;
        let usage_seed = last_session_usage(&self.transcript).cloned();
        let client_servers = map_acp_mcp_servers(self.mcp_servers.clone(), &self.cwd, &self.client.subscribe());
        let spawned =
            self.runtime_factory.spawn(spec, messages, usage_seed, client_servers, self.elicitation_tx.clone());
        let runtime = tokio::select! {
            biased;
            () = self.cancel.cancelled() => return Err(SessionError::Cancelled),
            runtime = spawned => runtime?,
        };
        self.runtimes.insert(target.clone(), runtime);
        Ok(())
    }

    fn reset_idle_deadline(&mut self) {
        self.idle_deadline = if self.client.borrow().is_none() && self.prompts.is_idle() {
            self.hooks.idle.as_ref().and_then(|idle| Instant::now().checked_add(idle.after))
        } else {
            None
        };
    }

    fn spawn_idle_command(&mut self) {
        let Some(idle) = &self.hooks.idle else { return };
        self.idle_commands.spawn(run_idle_command(self.cwd.clone(), idle.command.clone()));
    }
}

impl SessionActor {
    async fn on_session_command(&mut self, cmd: SessionCommand) {
        match cmd {
            SessionCommand::Prompt { content, display_content, client_connection: responder } => {
                self.start_prompt(content, display_content, responder).await;
            }
            SessionCommand::Attach { connection, cwd, mcp_servers, replay, reply } => {
                if self.cwd != cwd || !same_servers(&self.mcp_servers, &mcp_servers) {
                    let _ = reply
                        .send(Err(Error::invalid_params().data("live session cwd and MCP servers cannot be changed")));
                    return;
                }
                let previous = self.client.send_replace(Some(ClientLink::new(connection, &mcp_servers)));
                self.mcp_servers = mcp_servers;
                self.reconnect_client_servers(previous.as_ref()).await;
                self.reset_idle_deadline();
                if replay {
                    replay_to_client(&self.transcript, &self.io);
                }
                let state = if self.prompts.is_running() {
                    StateUpdate::Running(RunningStateUpdate::new())
                } else {
                    StateUpdate::Idle(IdleStateUpdate::new())
                };
                self.io.send_update(acp::SessionUpdate::StateUpdate(state));
                self.publish_active_mcps();
                let _ = reply.send(Ok(self.config_options()));
            }
            SessionCommand::Detach { reply } => {
                self.client.send_replace(None);
                self.reset_idle_deadline();
                let _ = reply.send(());
            }
            SessionCommand::Cancel => self.cancel_turn().await,
            SessionCommand::SetConfig { setting, responder } => {
                let _ = responder.respond_with_result(self.set_config(&setting).await);
            }
            SessionCommand::RefreshConfigOptions => {
                let options = self.config_options();
                self.io.send_update(acp::SessionUpdate::ConfigOptionUpdate(acp::ConfigOptionUpdate::new(options)));
            }
            SessionCommand::AuthenticateMcp { server_name } => {
                let mcp = self.active_runtime().mcp().clone();
                tokio::spawn(async move {
                    if let Err(error) = mcp.authenticate(&server_name).await {
                        warn!(%error, server = server_name, "MCP server authentication failed");
                    }
                });
            }
            SessionCommand::GitDiff { command } => self.git_diff.command(command).await,
            SessionCommand::GitDiffClose => self.git_diff.close().await,
        }
    }

    async fn start_prompt(
        &mut self,
        content: Vec<ContentBlock>,
        display_content: Vec<acp::ContentBlock>,
        responder: ClientConnection,
    ) {
        let idle = self.prompts.is_idle();
        let model = if idle { self.config.effective_model(&self.modes) } else { self.config.active_model.clone() };
        if let Err(error) = validate_prompt_support(&model, &content) {
            responder.respond_with_error(error);
            return;
        }
        match self.prepare_prompt_runtime(idle).await {
            Ok(mcp) => {
                self.prompts.prepare(
                    display_content,
                    responder,
                    async move { expand_slash_command_in_content(&mcp, content).await }.boxed(),
                );
                self.reset_idle_deadline();
            }
            Err(error) => {
                error!("Prompt preparation failed: {error}");
                responder.respond_with_error(Error::internal_error());
            }
        }
    }

    async fn submit_prompt(&mut self, message_id: MessageId, content: Vec<ContentBlock>) {
        let command = Command::with_message_id(message_id.clone(), content.clone());
        match self.send_active_command(command).await {
            Ok(()) => self.prompts.submit(message_id, content),
            Err(error) => {
                error!("Failed to submit prompt: {error}");
                self.prompts.reject(&message_id, Error::internal_error());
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
        self.git_diff.close().await;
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
        self.reset_idle_deadline();
        self.io.send_update(SessionUpdate::StateUpdate(StateUpdate::Running(RunningStateUpdate::new())));
    }

    fn insert_prompt(&mut self, message_id: &MessageId) {
        let Some(SubmittedPrompt { responder, event, echo }) = self.prompts.take_submitted(message_id) else { return };
        self.persist_event(event);
        self.io.send_update(SessionUpdate::UserMessage(echo));
        responder.respond(PromptResponse::new(message_id.to_string()));
    }

    fn discard_prompt(&mut self, message_id: &MessageId) {
        if let Some(prompt) = self.prompts.take_submitted(message_id) {
            prompt.responder.respond_with_error(Error::request_cancelled());
        }
    }

    async fn finish_turn(&mut self, reason: acp::StopReason) {
        info!("Turn completed, stop reason: {reason:?}");
        self.prompts.turn_ended();
        self.io.send_update(SessionUpdate::StateUpdate(StateUpdate::Idle(IdleStateUpdate::new().stop_reason(reason))));
        self.settle().await;
    }

    async fn settle(&mut self) {
        self.reset_idle_deadline();
        if !self.cancel.is_cancelled() && self.prompts.is_idle() {
            let _ = self.apply_deferred_agent_switch().await;
        }
    }

    async fn prepare_prompt_runtime(&mut self, idle: bool) -> Result<McpCatalog, SessionError> {
        if idle {
            let switch = self.config.begin_prompt(&self.modes);
            self.apply_switch(switch).await?;
            self.send_active_command(Command::agent(AgentCommand::SetReasoningEffort(self.config.reasoning_effort)))
                .await?;
        }
        Ok(self.active_runtime().mcp().clone())
    }

    async fn apply_deferred_agent_switch(&mut self) -> Result<(), SessionError> {
        let switch = self.config.take_agent_switch(&self.modes);
        self.apply_switch(switch).await.inspect_err(|error| error!("Failed to activate selected mode: {error}"))
    }

    async fn set_config(&mut self, setting: &ConfigSetting) -> Result<SetSessionConfigOptionResponse, Error> {
        if let ConfigSetting::Model(value) = setting {
            self.config
                .providers(self.specs.catalog())
                .validate_models(value)
                .map_err(|message| Error::invalid_params().data(message))?;
        }
        self.config.apply_config_change(&self.modes, &self.available, setting)?;
        if self.prompts.is_idle() {
            self.apply_deferred_agent_switch().await.map_err(|_| Error::internal_error())?;
        }
        Ok(SetSessionConfigOptionResponse::new(self.config_options()))
    }

    fn config_options(&self) -> Vec<acp::SessionConfigOption> {
        self.config.config_options(
            &self.modes,
            &self.available,
            self.specs.catalog(),
            self.oauth_credential_store.as_ref(),
        )
    }

    async fn apply_switch(&mut self, switch: Switch) -> Result<(), SessionError> {
        match switch {
            Switch::Agent(agent_name) => {
                if let Some(event) = self.select_agent(&agent_name).await? {
                    self.persist_event(event);
                }
                self.publish_active_mcps();
                Ok(())
            }
            Switch::Model(model) => {
                let (provider, _) =
                    self.agent_deps.model_providers().parse(&model, &self.active_provider_connections()).await?;
                self.send_active_command(Command::agent(AgentCommand::SwitchModel(provider))).await
            }
            Switch::None => Ok(()),
        }
    }

    async fn reconnect_client_servers(&mut self, previous: Option<&ClientLink>) {
        let changed = self.mcp_servers.iter().filter_map(|server| match server {
            acp::McpServer::Acp(server) if !previous.is_some_and(|link| link.hosts(server)) => Some(&server.name),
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
        self.io.send(McpNotification::ServerStatus { servers });
    }

    fn record_agent_event(&mut self, message: &AgentEvent) {
        self.persist_event(SessionEvent::Agent(message.clone()));
        if let Some(format) = self.hooks.echo
            && let Err(error) = print_message(format, message)
        {
            error!(%error, "Failed to serialize server event");
        }
        project_agent_event(message, NotificationMode::Live, &self.io);
    }

    fn persist_event(&mut self, event: SessionEvent) {
        if !event.is_persisted() {
            return;
        }

        if let Err(e) = self.repository.append_event(&self.io.session_id.0, &event) {
            warn!("Failed to append session log entry: {e}");
        }

        self.transcript.push(event);
    }
}

async fn run_idle_command(cwd: PathBuf, command: String) {
    let mut process = ProcessCommand::new("sh");
    process.arg("-c").arg(&command).current_dir(cwd).stdout(Stdio::null()).stderr(Stdio::inherit()).kill_on_drop(true);
    match process.spawn() {
        Ok(mut child) => {
            if let Err(error) = child.wait().await {
                warn!(%error, %command, "Failed to wait for idle command");
            }
        }
        Err(error) => error!(%error, %command, "Failed to spawn idle command"),
    }
}

fn same_servers(a: &[acp::McpServer], b: &[acp::McpServer]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| match (a, b) {
            (acp::McpServer::Acp(a), acp::McpServer::Acp(b)) => a.name == b.name && a.meta == b.meta,
            _ => a == b,
        })
}

fn on_elicitation(io: &SessionIo, elicitation: Elicitation) {
    match elicitation {
        Elicitation::Request(elicitation) => {
            if let Some(client) = io.client.borrow().as_ref() {
                spawn_elicitation_request(client.cx(), &io.session_id, elicitation);
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::session::config::Pending;
    use crate::acp::session::model::ValidatedMode;
    use llm::ReasoningEffort as RE;

    const SONNET: &str = "anthropic:claude-sonnet-4-6";
    const DEEPSEEK: &str = "deepseek:deepseek-v4-flash";
    const NO_MAX_EFFORT: &str = "anthropic:claude-opus-4-5";

    fn available_models() -> Vec<LlmModel> {
        [SONNET, "anthropic:claude-opus-4-6", NO_MAX_EFFORT, DEEPSEEK]
            .into_iter()
            .map(|s| s.parse().expect("valid model"))
            .collect()
    }

    fn validated_modes() -> Modes {
        let m = |name: &str, model: &str, effort| ValidatedMode {
            name: name.into(),
            model: model.into(),
            reasoning_effort: effort,
        };
        Modes::new(vec![m("Planner", SONNET, Some(RE::High)), m("Coder", DEEPSEEK, None)])
    }

    fn apply(
        active: &str,
        effort: Option<RE>,
        mode: Option<&str>,
        setting: &ConfigSetting,
    ) -> (Result<(), Error>, SessionConfigState) {
        let mut state = SessionConfigState::with_selection(active.into(), mode.map(Into::into), effort);
        let result = state.apply_config_change(&validated_modes(), &available_models(), setting);
        (result, state)
    }

    #[test]
    fn unsupported_reasoning_effort_is_rejected() {
        let (result, state) =
            apply(NO_MAX_EFFORT, Some(RE::High), None, &ConfigSetting::ReasoningEffort(Some(RE::Max)));

        assert!(result.is_err());
        assert_eq!(state.reasoning_effort, Some(RE::High));
    }

    #[test]
    fn model_change_preserves_reasoning_effort_for_reasoning_model() {
        let (result, state) = apply(SONNET, Some(RE::High), None, &ConfigSetting::Model(DEEPSEEK.into()));

        assert!(result.is_ok());
        assert_eq!(state.reasoning_effort, Some(RE::High));
    }

    #[test]
    fn model_change_clamps_reasoning_effort_to_nearest_supported_level() {
        let (result, state) =
            apply("anthropic:claude-opus-4-6", Some(RE::Max), None, &ConfigSetting::Model(NO_MAX_EFFORT.into()));

        assert!(result.is_ok());
        assert_eq!(state.reasoning_effort, Some(RE::High));
    }

    #[test]
    fn new_state_has_no_pending_model_or_mode() {
        let s = SessionConfigState::with_selection(DEEPSEEK.into(), None, None);
        assert!(s.pending.is_none());
        assert!(s.reasoning_effort.is_none());
        assert!(s.selected_mode.is_none());
    }

    #[test]
    fn mode_selection_sets_pending_agent_and_reasoning() {
        let (res, s) = apply(DEEPSEEK, None, None, &ConfigSetting::Mode("Planner".into()));
        assert!(res.is_ok());
        assert_eq!(s.pending, Some(Pending::Mode("Planner".into())));
        assert_eq!(s.reasoning_effort, Some(RE::High));
        assert_eq!(s.selected_mode.as_deref(), Some("Planner"));
    }

    #[test]
    fn selecting_current_mode_does_not_set_pending_agent() {
        let (res, s) = apply(SONNET, Some(RE::High), Some("Planner"), &ConfigSetting::Mode("Planner".into()));
        assert!(res.is_ok());
        assert!(s.pending.is_none());
        assert_eq!(s.selected_mode.as_deref(), Some("Planner"));
    }

    #[test]
    fn begin_prompt_commits_pending_mode_as_agent_switch() {
        let mut s = SessionConfigState::with_selection(DEEPSEEK.into(), None, None);
        s.apply_config_change(&validated_modes(), &available_models(), &ConfigSetting::Mode("Planner".into()))
            .expect("mode switch should apply");

        let switch = s.begin_prompt(&validated_modes());

        assert!(matches!(switch, Switch::Agent(ref name) if name == "Planner"));
        assert_eq!(s.active_model, SONNET);
        assert!(s.pending.is_none());
    }

    #[test]
    fn take_agent_switch_commits_pending_mode() {
        let mut s = SessionConfigState::with_selection(SONNET.into(), None, None);
        s.apply_config_change(&validated_modes(), &available_models(), &ConfigSetting::Mode("Coder".into()))
            .expect("mode switch should apply");

        let switch = s.take_agent_switch(&validated_modes());

        assert!(matches!(switch, Switch::Agent(ref name) if name == "Coder"));
        assert_eq!(s.selected_mode.as_deref(), Some("Coder"));
        assert!(s.pending.is_none());
        assert_eq!(s.active_model, DEEPSEEK);
    }

    #[test]
    fn begin_prompt_returns_model_switch_for_explicit_model_override() {
        let mut s = SessionConfigState::with_selection(SONNET.into(), None, None);
        s.selected_mode = Some("Planner".into());
        s.reasoning_effort = Some(RE::Medium);
        s.apply_config_change(&validated_modes(), &available_models(), &ConfigSetting::Model(DEEPSEEK.into()))
            .expect("model switch should apply");

        let switch = s.begin_prompt(&validated_modes());

        assert!(matches!(switch, Switch::Model(ref model) if model == DEEPSEEK));
        assert_eq!(s.active_model, DEEPSEEK);
        assert!(s.pending.is_none());
        assert_eq!(s.selected_mode.as_deref(), Some("Planner"));
        assert_eq!(s.effective_model(&validated_modes()), DEEPSEEK);
    }

    #[test]
    fn model_change_preserves_selected_mode() {
        let modes = Modes::new(vec![
            ValidatedMode { name: "Planner".into(), model: SONNET.into(), reasoning_effort: None },
            ValidatedMode { name: "Coder".into(), model: DEEPSEEK.into(), reasoning_effort: None },
        ]);
        let mut s = SessionConfigState::with_selection(DEEPSEEK.into(), Some("Coder".into()), None);

        s.apply_config_change(&modes, &available_models(), &ConfigSetting::Model(SONNET.into()))
            .expect("model switch should apply");

        assert_eq!(s.pending, Some(Pending::Model(SONNET.into())));
        assert_eq!(s.selected_mode.as_deref(), Some("Coder"));
        assert_eq!(s.effective_model(&modes), SONNET);
    }

    #[test]
    fn unknown_mode_is_rejected() {
        let (res, _) = apply(DEEPSEEK, None, None, &ConfigSetting::Mode("Unknown".into()));
        assert!(res.is_err());
    }

    #[test]
    fn effort_and_model_changes_preserve_mode_selection() {
        let (res, s) = apply(SONNET, Some(RE::High), Some("Planner"), &ConfigSetting::ReasoningEffort(Some(RE::Low)));
        assert!(res.is_ok());
        assert_eq!(s.reasoning_effort, Some(RE::Low));
        assert_eq!(s.selected_mode.as_deref(), Some("Planner"));

        let (res, s) = apply(SONNET, Some(RE::Medium), Some("Planner"), &ConfigSetting::Model(DEEPSEEK.into()));
        assert!(res.is_ok());
        assert_eq!(s.pending, Some(Pending::Model(DEEPSEEK.into())));
        assert_eq!(s.selected_mode.as_deref(), Some("Planner"));
        assert_eq!(s.effective_model(&validated_modes()), DEEPSEEK);
    }
}
