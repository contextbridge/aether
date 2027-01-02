use super::session::error::SessionError;
use super::session::factory::SessionFactoryConfig;
use super::session::runtime::{AgentRuntime, RuntimeFactory};
use super::state::{AcpState, AcpStateConfig};
use crate::resolve::InitialSessionSelection;
use crate::runtime::RuntimeBuilder;
use crate::settings_args::SettingsSourceArgs;
use crate::workspace::WorkspaceManager;
use crate::workspace::testing::StdCopyCloner;
use aether_auth::{OAuthCredential, OAuthCredentialStorage};
use aether_core::core::SubAgentSession;
use aether_core::events::{
    AgentEvent, Command, ContextEvent, StreamState, SubAgentProgressPayload, TurnOutcome, UserCommand,
};
use aether_sessions::SessionStore;
use aether_sessions::{SessionControlEvent, SessionEvent, SessionMeta, UserEvent};
use agent_client_protocol::v2::schema::{
    AbsolutePath, AvailableCommand, ContentBlock, InitializeResponse, McpServer, McpServerAcp, NewSessionRequest,
    PromptRequest, PromptResponse, ReplayFrom, ReplayFromStart, ResumeSessionRequest, SessionId, SessionUpdate,
    StateUpdate, StopReason,
};
use agent_client_protocol::{Agent, ConnectionTo};
use foxfire_acp::aether::McpNotification;
use foxfire_acp::mcp_status::McpServerStatusEntry;
use foxfire_acp::testing::{ConnectedPair, TestPeer, connect_pair, initialize_request};
use llm::testing::FakeLlmProvider;
use llm::{ChatMessage, Context, LlmResponse, StreamingModelProvider};
use llm::{MessageId, ProviderConnectionOverrides};
use mcp_utils::gateway::ServerSpec;
use mcp_utils::model::{CallToolResult, CreateTaskResult, DetailedTask, Task, TaskPayload, TaskStatus};
use mcp_utils::testing::{FakeMcpServer, FakeTool, FakeToolResponse, Gate, completed_task_payload};
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::LocalSet;

const DEFAULT_MODEL: &str = "anthropic:claude-sonnet-4-6";
pub const PLANNER_REPLY: &str = "planner reply";
pub const CODER_REPLY: &str = "coder reply";

pub struct AcpTestHarness {
    pub client_cx: ConnectionTo<Agent>,
    pub peer: TestPeer,
    pub initialize_response: InitializeResponse,
    connection: Option<ConnectedPair>,
    resume_agent: FakeAcpAgent,
    runtime_control: Arc<Mutex<FakeRuntimeControl>>,
    pub oauth_store: Arc<aether_auth::MemoryCredentialStore>,
    state: Arc<AcpState>,
    session_store: Arc<SessionStore>,
    _tmp: tempfile::TempDir,
}

pub struct FakeAgentSwitchingSession {
    session_id: SessionId,
    planner: FakeAcpAgent,
    coder: FakeAcpAgent,
}

#[derive(Clone)]
pub struct FakeAcpAgent {
    name: String,
    captured_contexts: Arc<Mutex<Vec<Context>>>,
}

pub struct FakeBackgroundTask {
    server: FakeMcpServer,
}

pub struct FakeSubAgents {
    server: FakeMcpServer,
}

/// Builds a session served by one fake agent; see [`AcpTestHarness::session`].
pub struct TestSessionBuilder<'a> {
    harness: &'a AcpTestHarness,
    id: SessionId,
    runtime: ScriptedRuntime,
    model: String,
    client_servers: Vec<McpServer>,
}

struct ScriptedRuntime {
    provider: Arc<dyn StreamingModelProvider>,
    servers: Vec<ServerSpec>,
    background: bool,
}

impl TestSessionBuilder<'_> {
    pub fn model(mut self, model: &str) -> Self {
        self.model = model.to_string();
        self
    }

    pub fn mcp_server(mut self, server: ServerSpec) -> Self {
        self.runtime.servers.push(server);
        self
    }

    /// Back an ACP client declaration with an in-process server for this session's runtime.
    pub fn client_mcp_server(mut self, binding: McpServerAcp, server: FakeMcpServer) -> Self {
        self.runtime.servers.push(ServerSpec::in_process(&binding.name, server));
        self.client_servers.push(McpServer::Acp(binding));
        self
    }

    /// Serve `task` and a `/plan` prompt, and let the agent end its turn
    /// without auto-continuing so the task outcome arrives as its own turn.
    pub fn background_task(mut self, task: &FakeBackgroundTask) -> Self {
        let prompts = self.harness.runtime_control.lock().unwrap().prompt_server("plan");
        self.runtime.servers.push(ServerSpec::in_process("tasks", task.server.clone()));
        self.runtime.servers.push(ServerSpec::in_process("prompts", prompts));
        self.runtime.background = true;
        self
    }

    pub fn sub_agents(mut self, sub_agents: &FakeSubAgents) -> Self {
        self.runtime.servers.push(ServerSpec::in_process("subagents", sub_agents.server.clone()));
        self
    }

    pub async fn insert(self) -> SessionId {
        let Self { harness, id, runtime, model, client_servers } = self;
        if harness.session_store.session_cwd(&id.0).is_none() {
            let mut transcript = harness.transcript(&id.0);
            transcript.meta.model = model;
            transcript.save();
        }
        harness.runtime_control.lock().unwrap().script = Some(runtime);
        harness
            .client_cx
            .send_request(ResumeSessionRequest::new(id.clone(), "/tmp").mcp_servers(client_servers))
            .block_task()
            .await
            .expect("scripted session starts");
        id
    }
}

pub struct SwitchingSessionBuilder<'a> {
    harness: &'a AcpTestHarness,
    serverless: bool,
}

impl SwitchingSessionBuilder<'_> {
    pub fn serverless_coder(mut self) -> Self {
        self.serverless = true;
        self
    }

    pub async fn start(self) -> FakeAgentSwitchingSession {
        self.open(None).await
    }

    pub async fn resume(self, id: SessionId) -> FakeAgentSwitchingSession {
        self.open(Some(id)).await
    }

    async fn open(self, id: Option<SessionId>) -> FakeAgentSwitchingSession {
        let (planner_def, planner) = fake_agent("Planner", "planner-mcp", "plan", PLANNER_REPLY);
        let (mut coder_def, coder) = fake_agent("Coder", "coder-mcp", "edit", CODER_REPLY);
        if self.serverless {
            coder_def.mcp = None;
        }
        self.harness.runtime_control.lock().unwrap().switching = Some([planner_def, coder_def]);
        let session_id = if let Some(id) = id {
            self.harness.resume(&id).await;
            id
        } else {
            self.harness
                .client_cx
                .send_request(NewSessionRequest::new("/tmp"))
                .block_task()
                .await
                .expect("new session")
                .session_id
        };
        FakeAgentSwitchingSession { session_id, planner, coder }
    }
}

pub struct Transcript<'a> {
    store: &'a SessionStore,
    meta: SessionMeta,
    events: Vec<SessionEvent>,
}

impl Transcript<'_> {
    pub fn created_at(mut self, date: &str) -> Self {
        self.meta.created_at = date.into();
        self
    }

    pub fn cwd(mut self, cwd: &Path) -> Self {
        self.meta.cwd = cwd.into();
        self
    }

    pub fn prompt(self, text: &str) -> Self {
        self.user(vec![llm::ContentBlock::text(text)])
    }

    pub fn user(mut self, content: Vec<llm::ContentBlock>) -> Self {
        self.events.push(SessionEvent::User(UserEvent::Message {
            message_id: MessageId::new(),
            content,
            display_content: Vec::new(),
        }));
        self
    }

    pub fn context(mut self, event: ContextEvent) -> Self {
        self.events.push(SessionEvent::Agent(AgentEvent::Context(event)));
        self
    }

    pub fn reply(mut self, text: &str) -> Self {
        let id = MessageId::new();
        let message = llm::testing::assistant_message().id(id.as_str()).text(text).build();
        self.events.extend([
            SessionEvent::Agent(AgentEvent::text(id.as_str(), text, StreamState::Complete)),
            SessionEvent::Agent(AgentEvent::Context(ContextEvent::ReplyRecorded { message })),
            SessionEvent::Agent(AgentEvent::turn_ended(TurnOutcome::Completed)),
        ]);
        self
    }

    pub fn tool(mut self, id: &str, name: &str, arguments: &str, result: &str) -> Self {
        self.events.push(SessionEvent::Agent(AgentEvent::tool_call(id, name, arguments)));
        self.events.push(SessionEvent::Agent(AgentEvent::tool_result(id, name, "{}", result)));
        self
    }

    pub fn switch(mut self, from: &str, to: &str) -> Self {
        self.events.push(SessionEvent::Control(SessionControlEvent::AgentSwitched {
            from: Some(from.into()),
            to: Some(to.into()),
        }));
        self
    }

    pub fn save(self) -> SessionId {
        let id = &self.meta.session_id;
        self.store.append_meta(id, &self.meta).expect("stored session meta appends");
        for event in self.events {
            self.store.append_event(id, &event).expect("stored session event appends");
        }
        SessionId::new(self.meta.session_id)
    }
}

pub struct PendingRuntime {
    started: oneshot::Receiver<()>,
    release: oneshot::Sender<bool>,
}

impl PendingRuntime {
    pub async fn wait_until_started(&mut self) {
        (&mut self.started).await.expect("runtime startup reached");
    }

    pub fn finish(self, succeed: bool) {
        self.release.send(succeed).expect("runtime startup is waiting");
    }
}

impl AcpTestHarness {
    pub fn pause_next_runtime(&self) -> PendingRuntime {
        let (started, observed) = oneshot::channel();
        let (release, proceed) = oneshot::channel();
        self.runtime_control.lock().unwrap().pending = Some((started, proceed));
        PendingRuntime { started: observed, release }
    }

    pub fn pause_prompt_expansion(&self) -> Gate {
        let gate = Gate::new();
        self.runtime_control.lock().unwrap().prompt_gate = Some(gate.clone());
        gate
    }

    pub fn add_mcp_server(&self, server: ServerSpec) {
        self.runtime_control.lock().unwrap().extra_servers.push(server);
    }

    pub fn script_llm(&self, provider: FakeLlmProvider) {
        self.runtime_control.lock().unwrap().provider = Some(Arc::new(provider));
    }

    pub fn add_stalled_mcp_server(&self) {
        self.runtime_control.lock().unwrap().stalled_server = true;
    }

    pub fn watch_agent_prompts(&self) -> watch::Receiver<usize> {
        self.runtime_control.lock().unwrap().agent_prompts.subscribe()
    }

    pub fn start_sub_agent(&self) -> SubAgentSession {
        self.state.sub_agents().open()
    }

    pub fn live_runtime_count(&self) -> usize {
        self.runtime_control.lock().unwrap().agents.iter().filter(|sender| !sender.is_closed()).count()
    }

    pub async fn disconnect(&mut self) {
        if let Some(connection) = self.connection.take() {
            connection.client_task.abort();
            assert!(connection.client_task.await.unwrap_err().is_cancelled());
            connection.agent_task.await.expect("agent joins").expect("agent cleanup completes");
        }
    }

    pub async fn resume(&self, session_id: &SessionId) {
        self.resume_in(session_id, Path::new("/tmp")).await;
    }

    pub async fn resume_in(&self, session_id: &SessionId, cwd: &Path) {
        self.client_cx
            .send_request(ResumeSessionRequest::new(session_id.clone(), AbsolutePath::new(cwd)))
            .block_task()
            .await
            .expect("session resumes");
    }

    pub async fn resume_with_replay(&self, session_id: &SessionId) {
        self.client_cx
            .send_request(
                ResumeSessionRequest::new(session_id.clone(), AbsolutePath::new("/tmp"))
                    .replay_from(ReplayFrom::Start(ReplayFromStart::new())),
            )
            .block_task()
            .await
            .expect("session resumes with replay");
    }

    pub fn prompt<T: Into<ContentBlock>>(
        &self,
        session_id: &SessionId,
        content: T,
    ) -> impl Future<Output = Result<PromptResponse, agent_client_protocol::Error>> + use<T> {
        self.client_cx.send_request(PromptRequest::new(session_id.clone(), vec![content.into()])).block_task()
    }

    pub async fn shutdown(&mut self) {
        self.disconnect().await;
        self.state.shutdown().await;
    }

    pub fn stored_events(&self, session_id: &SessionId) -> Vec<SessionEvent> {
        self.session_store.load(session_id.0.as_ref()).expect("stored session loads").1
    }

    /// Runs `body` with a fresh harness on the current-thread `LocalSet` the
    /// connection needs for its `spawn_local` tasks; tests must be annotated with
    /// `#[tokio::test(flavor = "current_thread")]`.
    pub async fn run<T: Future>(body: impl FnOnce(Self) -> T) -> T::Output {
        use agent_client_protocol::v2::schema as acp;
        let capabilities = acp::ElicitationCapabilities::new()
            .form(acp::ElicitationFormCapabilities::new())
            .url(acp::ElicitationUrlCapabilities::new());
        Self::run_with_client(acp::ClientCapabilities::new().elicitation(capabilities), body).await
    }

    pub async fn run_with_client<T: Future>(
        capabilities: agent_client_protocol::v2::schema::ClientCapabilities,
        body: impl FnOnce(Self) -> T,
    ) -> T::Output {
        LocalSet::new().run_until(Box::pin(async move { body(Self::start(capabilities).await).await })).await
    }

    async fn start(capabilities: agent_client_protocol::v2::schema::ClientCapabilities) -> Self {
        let tmp = tempfile::tempdir().expect("tempdir for session store");
        let session_store = Arc::new(SessionStore::from_path(tmp.path().to_path_buf()));
        let workspace_manager = Arc::new(WorkspaceManager::from_registry_path_with_cloner(
            tmp.path().join("workspaces.json"),
            Arc::new(StdCopyCloner),
        ));
        let (resume_def, resume_agent) = fake_agent("Resume", "resume-mcp", "resume", "resumed reply");
        let runtime_control = Arc::new(Mutex::new(FakeRuntimeControl::default()));
        let runtime_factory = Arc::new(FakeRuntimeFactory { resume: resume_def, control: runtime_control.clone() });
        let oauth_store = Arc::new(aether_auth::MemoryCredentialStore::new());
        let state = Arc::new(AcpState::with_login(
            AcpStateConfig {
                providers: ProviderConnectionOverrides::default(),
                session_store: session_store.clone(),
                workspace_manager,
                oauth_credential_store: oauth_store.clone(),
                telemetry: None,
                sessions: SessionFactoryConfig {
                    initial_selection: InitialSessionSelection::Agent("Planner".into()),
                    settings_source: SettingsSourceArgs {
                        settings_json: Some(serde_json::json!({
                            "prompts":[{"type":"text", "text":"Help with code"}],
                            "agents": [
                                {"name":"Planner", "description":"Planner", "model":DEFAULT_MODEL, "userInvocable":true},
                                {"name":"Coder", "description":"Coder", "model":"deepseek:deepseek-v4-flash", "userInvocable":true}
                            ]
                        }).to_string()),
                        settings_file: None,
                    },
                    provider_connections: ProviderConnectionOverrides::default(),
                    runtime_factory,
                    available: tokio::sync::OnceCell::new_with(Some(llm::LlmModel::all().into())),
                },
            },
            Arc::new(FakeProviderLogin),
        ));

        let (peer, client) = TestPeer::new();
        let connection = connect_pair(super::agent::acp_agent_builder(state.clone()), client).await;
        let client_cx = connection.client.clone();
        let initialize_response = client_cx
            .send_request(initialize_request().capabilities(capabilities))
            .block_task()
            .await
            .expect("initialize harness");
        Self {
            client_cx,
            peer,
            initialize_response,
            connection: Some(connection),
            resume_agent,
            runtime_control,
            oauth_store,
            state,
            session_store,
            _tmp: tmp,
        }
    }

    pub fn resume_agent(&self) -> &FakeAcpAgent {
        &self.resume_agent
    }

    pub fn switching(&self) -> SwitchingSessionBuilder<'_> {
        SwitchingSessionBuilder { harness: self, serverless: false }
    }

    pub async fn expect_idle(&mut self, session_id: &SessionId, expected: StopReason) {
        loop {
            let notification = self.peer.next_session_notification().await;
            if notification.session_id == *session_id
                && let SessionUpdate::StateUpdate(StateUpdate::Idle(idle)) = notification.update
            {
                assert_eq!(idle.stop_reason, Some(expected));
                return;
            }
        }
    }

    pub async fn updates_until(
        &mut self,
        session_id: &SessionId,
        last: impl Fn(&SessionUpdate) -> bool,
    ) -> Vec<SessionUpdate> {
        let mut updates = Vec::new();
        loop {
            let notification = self.peer.next_session_notification().await;
            if notification.session_id != *session_id {
                continue;
            }
            let done = last(&notification.update);
            updates.push(notification.update);
            if done {
                return updates;
            }
        }
    }

    pub async fn expect_mcp_server_status(&mut self, expected: &[&str]) {
        let statuses = self.next_mcp_server_statuses().await;
        let names = statuses.iter().map(|server| server.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names, expected);
    }

    pub async fn next_mcp_server_statuses(&mut self) -> Vec<McpServerStatusEntry> {
        let McpNotification::ServerStatus { servers } = self.peer.next_mcp_notification().await;
        servers
    }

    pub async fn expect_available_commands(&mut self, expected: &[&str], unexpected: &[&str]) {
        let commands = self.next_available_commands().await;
        let names = commands.iter().map(AvailableCommand::name).collect::<Vec<_>>();
        for name in expected {
            assert!(names.contains(name), "expected command /{name} in {names:?}");
        }
        for name in unexpected {
            assert!(!names.contains(name), "did not expect command /{name} in {names:?}");
        }
    }

    pub async fn next_available_commands(&mut self) -> Vec<AvailableCommand> {
        loop {
            if let SessionUpdate::AvailableCommandsUpdate(update) = self.peer.next_session_notification().await.update {
                return update.available_commands;
            }
        }
    }

    /// Start building a session whose agent streams from `provider`.
    pub fn session(&self, id: impl Into<SessionId>, provider: FakeLlmProvider) -> TestSessionBuilder<'_> {
        TestSessionBuilder {
            harness: self,
            id: id.into(),
            runtime: ScriptedRuntime { provider: Arc::new(provider), servers: Vec::new(), background: false },
            model: DEFAULT_MODEL.into(),
            client_servers: Vec::new(),
        }
    }

    pub fn transcript(&self, id: &str) -> Transcript<'_> {
        Transcript {
            store: &self.session_store,
            meta: SessionMeta {
                session_id: id.into(),
                cwd: "/tmp".into(),
                model: DEFAULT_MODEL.into(),
                selected_mode: None,
                created_at: "2026-05-01T00:00:00Z".into(),
            },
            events: Vec::new(),
        }
    }
}

impl FakeAgentSwitchingSession {
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    pub fn planner(&self) -> &FakeAcpAgent {
        &self.planner
    }

    pub fn coder(&self) -> &FakeAcpAgent {
        &self.coder
    }
}

impl FakeAcpAgent {
    /// Asserts the agent's most recent turn saw a conversation containing each
    /// of `expected` (user or assistant text), in addition to anything else.
    pub fn assert_saw(&self, expected: &[&str]) {
        let seen = conversation_texts(&self.latest_context());
        for text in expected {
            assert!(seen.iter().any(|m| m == text), "{} should have seen {text:?}; saw {seen:?}", self.name);
        }
    }

    /// Asserts the agent's most recent turn saw *exactly* `expected` and nothing
    /// else — used to prove a freshly-activated agent started with no prior
    /// transcript.
    pub fn assert_saw_exactly(&self, expected: &[&str]) {
        let seen = conversation_texts(&self.latest_context());
        let expected: Vec<String> = expected.iter().map(|t| (*t).to_string()).collect();
        assert_eq!(seen, expected, "{} conversation mismatch", self.name);
    }

    pub fn assert_saw_user_content(&self, expected: &[llm::ContentBlock]) {
        let latest = self.latest_context();
        assert!(
            latest
                .messages()
                .iter()
                .any(|message| matches!(message, ChatMessage::User { content, .. } if content == expected)),
            "{} should have seen user content {expected:?}",
            self.name
        );
    }

    /// Asserts the agent never ran a turn (its LLM was never invoked).
    pub fn assert_never_ran(&self) {
        let contexts = self.captured_contexts.lock().expect("captured contexts lock is healthy");
        assert!(contexts.is_empty(), "{} should not have run; captured {} context(s)", self.name, contexts.len());
    }

    fn latest_context(&self) -> Context {
        let contexts = self.captured_contexts.lock().expect("captured contexts lock is healthy");
        contexts.last().cloned().unwrap_or_else(|| panic!("{} should have run a turn", self.name))
    }
}

impl FakeBackgroundTask {
    pub const TOOL: &str = "tasks__start";
    const ID: &str = "background-task";

    pub fn new() -> Self {
        let server = FakeMcpServer::new()
            .with_tool(Self::start_tool())
            .with_task(Self::ID, [DetailedTask::new(background_task(TaskStatus::Working), TaskPayload::Working)]);
        Self { server }
    }

    pub fn complete(&self, output: &str) {
        let result = CallToolResult::success(vec![mcp_utils::model::ContentBlock::text(output)]);
        let completed = DetailedTask::new(background_task(TaskStatus::Completed), completed_task_payload(result));
        self.server.state().script_task(Self::ID, [completed]);
    }

    pub async fn announce_unchanged_tools(&self) {
        let state = self.server.state();
        let listed = state.tool_list_requests();
        state.notify_tools_changed().await;
        state.wait_until(|state| state.tool_list_requests() > listed).await;
    }

    pub async fn add_tool(&self, name: &str) {
        self.server.state().add_tool_and_notify(FakeTool::new(name)).await;
    }

    fn start_tool() -> FakeTool {
        let working = background_task(TaskStatus::Working);
        FakeTool::new("start").responds(FakeToolResponse::task(CreateTaskResult::new(working)))
    }
}

impl Default for FakeBackgroundTask {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeSubAgents {
    pub const TOOL: &str = "subagents__spawn_subagent";

    pub fn new(progress: impl IntoIterator<Item = SubAgentProgressPayload>) -> Self {
        let response = progress.into_iter().zip(0..).fold(
            FakeToolResponse::text("sub-agents finished"),
            |response, (payload, step)| {
                response
                    .progress_message(f64::from(step), serde_json::to_string(&payload).expect("progress serializes"))
            },
        );
        Self { server: FakeMcpServer::new().with_tool(FakeTool::new("spawn_subagent").responds(response)) }
    }
}

/// Spawns each agent's runtime through the real [`AgentRuntime`] wiring, but
/// backed by a [`FakeLlmProvider`] and an in-memory MCP server instead of a
/// network LLM and external MCP processes.
struct FakeRuntimeFactory {
    resume: FakeAgentDef,
    control: Arc<Mutex<FakeRuntimeControl>>,
}

#[derive(Default)]
struct FakeRuntimeControl {
    switching: Option<[FakeAgentDef; 2]>,
    script: Option<ScriptedRuntime>,
    agents: Vec<mpsc::Sender<Command>>,
    pending: Option<(oneshot::Sender<()>, oneshot::Receiver<bool>)>,
    prompt_gate: Option<Gate>,
    agent_prompts: watch::Sender<usize>,
    extra_servers: Vec<ServerSpec>,
    stalled_server: bool,
    provider: Option<Arc<dyn StreamingModelProvider>>,
}

impl FakeRuntimeControl {
    fn servers(&self, def: &FakeAgentDef) -> Vec<ServerSpec> {
        let mut servers = def
            .mcp
            .iter()
            .map(|(server_name, prompt_name)| ServerSpec::in_process(server_name, self.prompt_server(prompt_name)))
            .collect::<Vec<_>>();
        servers.extend(self.extra_servers.iter().cloned());
        if self.stalled_server {
            servers.push(ServerSpec::in_process("stalled-mcp", FakeMcpServer::new().with_tool_list_gate(Gate::new())));
        }
        servers
    }

    fn prompt_server(&self, prompt_name: &str) -> FakeMcpServer {
        let mut server = FakeMcpServer::new().with_prompt(prompt_name, format!("expanded {prompt_name}"));
        if let Some(gate) = self.prompt_gate.clone() {
            server = server.with_prompt_gate(gate);
        }
        server
    }
}

struct FakeAgentDef {
    provider: Arc<dyn StreamingModelProvider>,
    mcp: Option<(String, String)>,
}

#[async_trait::async_trait]
impl RuntimeFactory for FakeRuntimeFactory {
    async fn spawn(
        &self,
        name: &str,
        builder: RuntimeBuilder,
        initial_messages: Vec<ChatMessage>,
        client_servers: Vec<ServerSpec>,
    ) -> Result<AgentRuntime, SessionError> {
        let pending = self.control.lock().unwrap().pending.take();
        if let Some((started, proceed)) = pending {
            let _ = started.send(());
            if !proceed.await.unwrap_or(false) {
                return Err(SessionError::AgentNotFound("injected startup failure".to_string()));
            }
        }
        let (provider, servers, wait, background, prompts) = {
            let mut control = self.control.lock().unwrap();
            if let Some(script) = control.script.take() {
                // Scripted client declarations already have in-process replacements.
                (script.provider, script.servers, true, script.background, Some(control.agent_prompts.clone()))
            } else {
                let def = match (&control.switching, name) {
                    (Some([planner, _]), "Planner") => planner,
                    (Some([_, coder]), "Coder") => coder,
                    _ => &self.resume,
                };
                let mut servers = control.servers(def);
                servers.extend(client_servers);
                (
                    control.provider.clone().unwrap_or_else(|| def.provider.clone()),
                    servers,
                    !control.stalled_server,
                    false,
                    None,
                )
            }
        };
        let builder = builder.provider(provider).extra_servers(servers);
        let builder = if wait { builder.wait_for_mcp() } else { builder };
        let mut runtime = builder
            .build_with(initial_messages, |agent| if background { agent.max_auto_continues(0) } else { agent })
            .await?;
        self.control.lock().unwrap().agents.push(runtime.agent_tx.clone());
        if let Some(prompts) = prompts {
            runtime.agent_tx = count_prompts(runtime.agent_tx, prompts);
        }
        Ok(AgentRuntime::new(runtime))
    }
}

fn count_prompts(agent_tx: mpsc::Sender<Command>, prompts: watch::Sender<usize>) -> mpsc::Sender<Command> {
    let (tx, mut rx) = mpsc::channel(32);
    tokio::spawn(async move {
        while let Some(command) = rx.recv().await {
            let is_prompt = matches!(command, Command::UserCommand(UserCommand::Text { .. }));
            if agent_tx.send(command).await.is_err() {
                return;
            }
            if is_prompt {
                prompts.send_modify(|count| *count += 1);
            }
        }
    });
    tx
}

fn background_task(status: TaskStatus) -> Task {
    const CREATED_AT: &str = "2026-01-01T00:00:00Z";
    Task::new(FakeBackgroundTask::ID, status, CREATED_AT.to_string(), CREATED_AT.to_string()).with_poll_interval_ms(10)
}

fn fake_agent(name: &str, server_name: &str, prompt_name: &str, reply: &str) -> (FakeAgentDef, FakeAcpAgent) {
    const SCRIPTED_TURNS: usize = 2;
    let provider = FakeLlmProvider::new(vec![
        vec![LlmResponse::Start, LlmResponse::text(reply), LlmResponse::done()];
        SCRIPTED_TURNS
    ])
    .with_display_name(name);
    let captured_contexts = provider.captured_contexts();
    let def =
        FakeAgentDef { provider: Arc::new(provider), mcp: Some((server_name.to_string(), prompt_name.to_string())) };
    let observer = FakeAcpAgent { name: name.to_string(), captured_contexts };
    (def, observer)
}

struct FakeProviderLogin;

#[async_trait::async_trait]
impl super::state::ProviderLogin for FakeProviderLogin {
    async fn login(
        &self,
        provider: llm::catalog::Provider,
        store: &dyn OAuthCredentialStorage,
    ) -> Result<(), llm::LlmError> {
        let id = provider.oauth_provider_id().expect("OAuth provider");
        store.save_credential(id, OAuthCredential::new("fake-client", "fake-access")).await?;
        Ok(())
    }
}

fn conversation_texts(context: &Context) -> Vec<String> {
    context
        .messages()
        .iter()
        .filter_map(|message| match message {
            ChatMessage::User { content, .. } => llm::ContentBlock::first_text(content).map(str::to_string),
            ChatMessage::Assistant { content, .. } => Some(content.text()).filter(|text| !text.is_empty()),
            _ => None,
        })
        .collect()
}
