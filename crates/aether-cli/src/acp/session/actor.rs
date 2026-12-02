use crate::acp::protocol::{elicitation, notify};
use crate::acp::session::git_diff::GitDiffService;
use aether_core::events::{AgentCommand, AgentEvent, Command, TurnEvent, TurnOutcome};
use aether_core::mcp::McpCatalog;
use aether_sessions::model::{SessionControlEvent, SessionEvent, SessionMeta, UserEvent, last_session_usage};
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
use llm::{ChatMessage, ContentBlock, MessageId, ProviderConnectionOverrides};
use mcp_utils::client::{Elicitation, ElicitationRequest};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use tokio::process::Command as ProcessCommand;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use super::agent_key::AgentKey;
use super::config::SessionConfigState;
use super::config_setting::ConfigSetting;
use super::error::SessionError;
use super::factory::ResolvedSession;
use super::prompts::{PromptQueue, PromptReplies, submission_message_id};
use super::runtime::AgentRuntime;
use crate::acp::protocol::commands::available_commands;
use crate::acp::protocol::content::map_acp_to_content_blocks;
use crate::acp::protocol::events::{EventProjection, NotificationMode, stop_reason};
use crate::acp::protocol::mcp::map_acp_mcp_servers;
use crate::acp::protocol::mcp_transport::{AttachedClient, ClientLink};
use crate::acp::protocol::replay::replay_to_client;
use crate::acp::state::validate_prompt_support;
use crate::output::print_message;
use crate::slash_commands::{expand_prompt, prompt_commands};

/// Capacity of the per-session command channel feeding the actor loop.
const SESSION_COMMAND_CHANNEL_CAPACITY: usize = 50;
const ELICITATION_CHANNEL_CAPACITY: usize = 32;

/// A command routed to a single session's actor. The actor is the only consumer
/// of these, so per-session state never needs an additional lock.
pub(crate) enum SessionCommand {
    Prompt(acp::PromptRequest, PromptReplies),
    Cancel,
    Attach {
        link: ClientLink,
        replay: bool,
        cwd: PathBuf,
        settings: Vec<ConfigSetting>,
        reply: oneshot::Sender<Result<Vec<acp::SessionConfigOption>, Error>>,
    },
    ConfigOptions {
        cwd: PathBuf,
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
            Self::Prompt(_, replies) => replies.finish(Err(error)),
            Self::SetConfig { responder, .. } => {
                let _ = responder.respond_with_error(error);
            }
            Self::Attach { reply, .. } | Self::ConfigOptions { reply, .. } => {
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
    pub(crate) fn new(link: Option<ClientLink>, session_id: SessionId) -> (Self, watch::Sender<Option<ClientLink>>) {
        let (slot, client) = watch::channel(link);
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

/// The mutable per-session state. The actor loop is the only owner; all mutation
/// is serialized through the command channel.
pub(crate) struct SessionActor {
    session: ResolvedSession,
    active_agent: AgentKey,
    io: SessionIo,
    client: watch::Sender<Option<ClientLink>>,
    git_diff: GitDiffService,
    mcp_servers: Vec<acp::McpServer>,
    cancel: CancellationToken,
    runtimes: HashMap<AgentKey, AgentRuntime>,
    elicitation_tx: mpsc::Sender<Elicitation>,
    elicitation_rx: mpsc::Receiver<Elicitation>,
    prompts: PromptQueue,
    projection: EventProjection,
    command_refresh: Option<BoxFuture<'static, Vec<acp::AvailableCommand>>>,
    advertised_servers: Option<Vec<String>>,
    idle_commands: JoinSet<()>,
    idle_deadline: Option<Instant>,
}

impl SessionActor {
    pub(crate) async fn spawn(
        mut session: ResolvedSession,
        client: Option<ClientLink>,
        replay: bool,
        settings: &[ConfigSetting],
    ) -> Result<(SessionHandle, Vec<acp::SessionConfigOption>), SessionError> {
        let from = session.config.selected_mode.clone();
        session.config.apply_initial(&session.modes, &session.available, settings);
        let mcp_servers = client.as_ref().map_or_default(|link| link.servers.clone());
        let cancel = CancellationToken::new();
        let (io, client) = SessionIo::new(client, session.session_id.clone());
        let git_diff = GitDiffService::new(session.cwd.clone(), io.clone());
        let (elicitation_tx, elicitation_rx) = mpsc::channel(ELICITATION_CHANNEL_CAPACITY);
        let active_agent = session.config.agent_key();
        let mut actor = SessionActor {
            session,
            active_agent,
            io,
            client,
            git_diff,
            mcp_servers,
            cancel: cancel.clone(),
            runtimes: HashMap::new(),
            elicitation_tx,
            elicitation_rx,
            prompts: PromptQueue::default(),
            projection: EventProjection::default(),
            command_refresh: None,
            advertised_servers: None,
            idle_commands: JoinSet::new(),
            idle_deadline: None,
        };
        actor.reset_idle_deadline();
        let active = actor.active_agent.clone();
        let messages = conversation_messages_from_events(&actor.session.transcript);
        actor.ensure_running_with(&active, messages).await?;
        let to = active.agent_name();
        if !actor.session.saved {
            let meta = SessionMeta {
                session_id: actor.session.session_id.to_string(),
                cwd: actor.session.cwd.clone(),
                model: actor.session.config.model.clone(),
                selected_mode: to,
                created_at: llm::types::IsoString::now().0,
            };
            if let Err(error) = actor.session.repository.append_meta(&meta.session_id, &meta) {
                error!(%error, "Failed to write session meta");
            }
        } else if from != to {
            actor.persist_event(SessionEvent::Control(SessionControlEvent::AgentSwitched { from, to }));
        }
        if replay {
            replay_to_client(&actor.session.transcript, &actor.io);
        }
        let options = actor.session.config_options();
        let (cmd_tx, cmd_rx) = mpsc::channel(SESSION_COMMAND_CHANNEL_CAPACITY);
        let join = tokio::spawn(actor.run(cmd_rx));

        Ok((SessionHandle { cmd_tx, cancel, join }, options))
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
                Some((message_id, expansion)) = self.prompts.next_prepared() => {
                    match expansion {
                        Ok(content) => self.submit_prompt(message_id, content).await,
                        Err(error) => {
                            self.prompts.reject(&message_id, error);
                            self.settle().await;
                        }
                    }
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
        let skills = self.client.borrow().as_ref().is_some_and(|link| link.skill_commands);
        self.command_refresh = Some(async move { available_commands(&prompt_commands(&mcp).await, skills) }.boxed());
        self.advertised_servers = Some(connected);
    }

    fn active_runtime(&self) -> &AgentRuntime {
        self.runtimes.get(&self.active_agent).expect("the active agent's runtime runs for the whole session")
    }

    fn active_provider_connections(&self) -> ProviderConnectionOverrides {
        self.session.specs.get(&self.active_agent).map_or_default(|spec| spec.provider_connections.clone())
    }

    /// Brings the running agent in line with the selected config. Only safe while no prompt is in flight.
    async fn reconcile(&mut self) -> Result<(), SessionError> {
        let SessionConfigState { model, reasoning_effort, .. } = self.session.config.clone();
        let target = self.session.config.agent_key();
        if target != self.active_agent {
            let messages = conversation_messages_from_events(&self.session.transcript);
            self.ensure_running_with(&target, messages).await?;
            let from = self.active_agent.agent_name();
            let to = target.agent_name();
            self.active_agent = target;
            self.persist_event(SessionEvent::Control(SessionControlEvent::AgentSwitched { from, to }));
            self.publish_active_mcps();
        }
        if self.active_runtime().model != model {
            let (provider, _) =
                self.session.agent_deps.model_providers().parse(&model, &self.active_provider_connections()).await?;
            let runtime = self.runtimes.get_mut(&self.active_agent).expect("active runtime");
            runtime.send_agent_command(Command::agent(AgentCommand::SwitchModel(provider))).await?;
            runtime.model = model;
        }
        self.send_active_command(Command::agent(AgentCommand::SetReasoningEffort(reasoning_effort))).await
    }

    /// Selects `config`, switching the running agent right away unless a prompt is in flight; `settle` catches up then.
    async fn select(&mut self, config: SessionConfigState) -> Result<(), Error> {
        let previous = std::mem::replace(&mut self.session.config, config);
        if self.prompts.is_idle()
            && let Err(error) = self.reconcile().await
        {
            self.session.config = previous;
            return Err(Error::internal_error().data(error.to_string()));
        }
        Ok(())
    }

    async fn send_active_command(&mut self, command: Command) -> Result<(), SessionError> {
        self.active_runtime().send_agent_command(command).await
    }

    async fn ensure_running_with(&mut self, target: &AgentKey, messages: Vec<ChatMessage>) -> Result<(), SessionError> {
        if let Some(runtime) = self.runtimes.get(target) {
            return runtime.replace_conversation(messages).await;
        }

        let mut spec = self
            .session
            .specs
            .get(target)
            .cloned()
            .ok_or_else(|| SessionError::AgentNotFound(target.display_name()))?;
        spec.model.clone_from(&self.session.config.model);
        spec.reasoning_effort = self.session.config.reasoning_effort;
        let usage_seed = last_session_usage(&self.session.transcript).cloned();
        let client_servers = map_acp_mcp_servers(
            self.mcp_servers.clone(),
            &self.session.cwd,
            &self.client.subscribe(),
            self.io.session_id(),
        );
        let spawned = self.session.runtime_factory.spawn(
            &spec,
            messages,
            usage_seed,
            client_servers,
            self.elicitation_tx.clone(),
        );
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
            self.session.hooks.idle.as_ref().and_then(|idle| Instant::now().checked_add(idle.after))
        } else {
            None
        };
    }

    fn spawn_idle_command(&mut self) {
        let Some(idle) = &self.session.hooks.idle else { return };
        self.idle_commands.spawn(run_idle_command(self.session.cwd.clone(), idle.command.clone()));
    }
}

impl SessionActor {
    async fn on_session_command(&mut self, cmd: SessionCommand) {
        match cmd {
            SessionCommand::Prompt(request, replies) => self.start_prompt(request, replies).await,
            SessionCommand::Attach { link, cwd, settings, replay, reply } => {
                if self.session.cwd != cwd || !same_servers(&self.mcp_servers, &link.servers) {
                    let _ = reply
                        .send(Err(Error::invalid_params().data("live session cwd and MCP servers cannot be changed")));
                    return;
                }
                let mut config = self.session.config.clone();
                config.apply_initial(&self.session.modes, &self.session.available, &settings);
                let servers = link.servers.clone();
                let previous = self.client.send_replace(Some(link));
                if let Err(error) = self.select(config).await {
                    self.client.send_replace(previous);
                    let _ = reply.send(Err(error));
                    return;
                }
                self.mcp_servers = servers;
                self.reconnect_client_servers(previous.as_ref()).await;
                self.reset_idle_deadline();
                if replay {
                    replay_to_client(&self.session.transcript, &self.io);
                }
                let state = if self.prompts.running {
                    StateUpdate::Running(RunningStateUpdate::new())
                } else {
                    StateUpdate::Idle(IdleStateUpdate::new())
                };
                self.io.send_update(acp::SessionUpdate::StateUpdate(state));
                self.publish_active_mcps();
                let _ = reply.send(Ok(self.session.config_options()));
            }
            SessionCommand::ConfigOptions { cwd, reply } => {
                let options = if self.session.cwd == cwd {
                    Ok(self.session.config_options())
                } else {
                    Err(Error::invalid_params().data("live session cwd cannot be changed"))
                };
                let _ = reply.send(options);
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
                let options = self.session.config_options();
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

    async fn start_prompt(&mut self, request: acp::PromptRequest, responder: PromptReplies) {
        let message_id = if let Some(key) = request.idempotency_key {
            let id = submission_message_id(self.io.session_id(), &key);
            if self.inserted(&id) {
                responder.finish(Ok(PromptResponse::new(id.to_string())));
                return;
            }
            if let Some(replies) = self.prompts.replies(&id) {
                replies.0.extend(responder.0);
                return;
            }
            id
        } else {
            MessageId::new()
        };
        let mut prompt = request.prompt;
        let skill = match prompt.first() {
            Some(acp::ContentBlock::Skill(skill)) => {
                let name = skill.name.clone();
                prompt.remove(0);
                Some(name)
            }
            _ => None,
        };
        let mut display_content = map_acp_to_content_blocks(foxfire_acp::content::display_content_blocks(&prompt));
        if let Some(name) = &skill {
            display_content.insert(0, ContentBlock::text(format!("/{name}")));
        }
        let content = map_acp_to_content_blocks(prompt);
        let idle = self.prompts.is_idle();
        let model = if idle { &self.session.config.model } else { &self.active_runtime().model };
        if let Err(error) = validate_prompt_support(model, &content) {
            responder.finish(Err(error));
            return;
        }
        match self.prepare_prompt_runtime(idle).await {
            Ok(mcp) => {
                self.prompts.prepare(message_id, display_content, responder, async move {
                    expand_prompt(&mcp, skill.as_deref(), content).await
                });
                self.reset_idle_deadline();
            }
            Err(error) => {
                error!("Prompt preparation failed: {error}");
                responder.finish(Err(Error::internal_error()));
            }
        }
    }

    async fn submit_prompt(&mut self, message_id: MessageId, content: Vec<ContentBlock>) {
        let command = Command::with_message_id(message_id.clone(), content.clone());
        match self.send_active_command(command).await {
            Ok(()) => self.prompts.submit(&message_id, content),
            Err(error) => {
                error!("Failed to submit prompt: {error}");
                self.prompts.reject(&message_id, Error::internal_error());
                self.settle().await;
            }
        }
    }

    async fn cancel_turn(&mut self) {
        self.prompts.cancel_preparing();
        if self.prompts.is_idle() {
            self.settle().await;
        } else {
            let _ = self.send_active_command(Command::cancel()).await;
        }
    }

    async fn shutdown(&mut self) {
        self.cancel_turn().await;
        self.prompts.cancel_remaining();
        if self.prompts.running {
            self.finish_turn(StopReason::Cancelled).await;
        }
        self.git_diff.close().await;
    }

    async fn on_agent_event(&mut self, event: AgentEvent) {
        match &event {
            AgentEvent::Turn(TurnEvent::Started { .. }) => self.begin_turn(),
            AgentEvent::Turn(TurnEvent::UserMessageInserted { message_id }) => self.insert_prompt(message_id),
            AgentEvent::Turn(TurnEvent::UserMessageDiscarded { message_id }) => {
                self.prompts.reject(message_id, Error::request_cancelled());
            }
            _ => {}
        }
        self.record_agent_event(&event);
        if self.prompts.running
            && let Some(outcome) = event.turn_outcome()
        {
            if let TurnOutcome::Failed { error, .. } = outcome {
                error!("Turn failed: {error}");
            }
            self.finish_turn(stop_reason(outcome)).await;
        }
    }

    fn begin_turn(&mut self) {
        self.prompts.running = true;
        self.reset_idle_deadline();
        self.io.send_update(SessionUpdate::StateUpdate(StateUpdate::Running(RunningStateUpdate::new())));
    }

    fn insert_prompt(&mut self, message_id: &MessageId) {
        let Some((replies, event, echo)) = self.prompts.insert(message_id) else { return };
        self.persist_event(SessionEvent::User(event));
        self.io.send_update(SessionUpdate::UserMessage(echo));
        replies.finish(Ok(PromptResponse::new(message_id.to_string())));
    }

    fn inserted(&self, message_id: &MessageId) -> bool {
        self.session.transcript.iter().any(
            |event| matches!(event, SessionEvent::User(UserEvent::Message { message_id: id, .. }) if id == message_id),
        )
    }

    async fn finish_turn(&mut self, reason: acp::StopReason) {
        info!("Turn completed, stop reason: {reason:?}");
        self.prompts.running = false;
        self.io.send_update(SessionUpdate::StateUpdate(StateUpdate::Idle(IdleStateUpdate::new().stop_reason(reason))));
        self.settle().await;
    }

    async fn settle(&mut self) {
        self.reset_idle_deadline();
        if !self.cancel.is_cancelled()
            && self.prompts.is_idle()
            && let Err(error) = self.reconcile().await
        {
            error!(%error, "Failed to activate selected mode");
        }
    }

    async fn prepare_prompt_runtime(&mut self, idle: bool) -> Result<McpCatalog, SessionError> {
        if idle {
            self.reconcile().await?;
        }
        Ok(self.active_runtime().mcp().clone())
    }

    async fn set_config(&mut self, setting: &ConfigSetting) -> Result<SetSessionConfigOptionResponse, Error> {
        let mut config = self.session.config.clone();
        config.apply_config_change(&self.session.modes, &self.session.available, setting)?;
        self.select(config).await?;
        Ok(SetSessionConfigOptionResponse::new(self.session.config_options()))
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
        if let Some(format) = self.session.hooks.echo
            && let Err(error) = print_message(format, message)
        {
            error!(%error, "Failed to serialize server event");
        }
        self.projection.project(message, NotificationMode::Live, &self.io);
    }

    fn persist_event(&mut self, event: SessionEvent) {
        if !event.is_persisted() {
            return;
        }

        if let Err(e) = self.session.repository.append_event(&self.io.session_id.0, &event) {
            warn!("Failed to append session log entry: {e}");
        }

        self.session.transcript.push(event);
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
