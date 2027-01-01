use super::error::SessionError;
use crate::runtime::{Runtime, RuntimeBuilder};
use aether_core::events::{AgentCommand, AgentEvent, Command};
use aether_core::mcp::McpCatalog;
use futures::Stream;
use llm::ChatMessage;
use mcp_utils::gateway::ServerSpec;
use std::pin::Pin;
use tokio::sync::mpsc;

pub(crate) struct AgentRuntime {
    runtime: Runtime,
    mcp_changes: McpChanges,
}

pub(crate) type McpChanges = Pin<Box<dyn Stream<Item = ()> + Send + Sync>>;

impl AgentRuntime {
    pub(crate) fn new(runtime: Runtime) -> Self {
        let mcp_changes = Box::pin(runtime.mcp.changes());
        Self { runtime, mcp_changes }
    }

    pub(crate) fn events(&mut self) -> (&mut mpsc::Receiver<AgentEvent>, &mut McpChanges) {
        (&mut self.runtime.agent_rx, &mut self.mcp_changes)
    }

    pub(crate) async fn shutdown(self) {
        self.runtime.shutdown().await;
    }

    pub(crate) async fn send_agent_command(&self, command: Command) -> Result<(), SessionError> {
        self.runtime.agent_tx.send(command).await.map_err(|_| SessionError::CommandChannelClosed)
    }

    pub(crate) async fn replace_conversation(&self, messages: Vec<ChatMessage>) -> Result<(), SessionError> {
        self.send_agent_command(Command::agent(AgentCommand::ReplaceConversation(messages))).await
    }

    pub(crate) fn mcp(&self) -> &McpCatalog {
        &self.runtime.mcp
    }
}

#[async_trait::async_trait]
pub(crate) trait RuntimeFactory: Send + Sync {
    async fn spawn(
        &self,
        name: &str,
        builder: RuntimeBuilder,
        messages: Vec<ChatMessage>,
        servers: Vec<ServerSpec>,
    ) -> Result<AgentRuntime, SessionError>;
}

pub(crate) struct ProductionRuntimeFactory;

#[async_trait::async_trait]
impl RuntimeFactory for ProductionRuntimeFactory {
    async fn spawn(
        &self,
        _: &str,
        builder: RuntimeBuilder,
        messages: Vec<ChatMessage>,
        servers: Vec<ServerSpec>,
    ) -> Result<AgentRuntime, SessionError> {
        builder.extra_servers(servers).build(messages).await.map(AgentRuntime::new).map_err(Into::into)
    }
}
