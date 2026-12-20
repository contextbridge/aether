use crate::context::{
    CompactionConfig, CompactionError, CompactionResult, Compactor, ContextRecorder, SessionUsageTracker, TokenTracker,
};
use crate::core::prompt_cache_key::derive_prompt_cache_key;
use crate::core::queued_input::QueuedInput;
pub(super) use crate::core::retry_config::RetryConfig;
use crate::core::tool_execution::{ToolAbortPolicy, ToolExecutionUpdate, ToolExecutions};
use crate::core::{AgentBuilder, AgentError, PromptCache};
use crate::events::{
    AgentCommand, AgentEvent, AgentObserver, Command, CompactionId, CompactionOutcome, ContextEvent, LlmCallOutcome,
    ModelEvent, StreamState, TaskOutcome, TaskOutcomeState, ToolEvent, TraceContext, TurnEvent, TurnOutcome,
    UserCommand,
};
use crate::mcp::McpCatalog;
use crate::mcp::tool_bridge::call_tool;
use futures::{FutureExt, Stream};
use llm::{
    AssistantReply, ChatMessage, Context, LlmCallPurpose, LlmError, LlmModel, LlmResponse, MessageId, ModelIdentity,
    SessionUsageEvent, StopReason, StreamingModelProvider, TokenUsage, ToolCallRequest,
};
use mcp_utils::client::{ToolCallEvent, ToolCallOptions};
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};
use tokio_stream::StreamExt;
use tokio_stream::StreamMap;
use tokio_stream::wrappers::ReceiverStream;
use utils::panic::panic_message;

/// Internal event type for merging LLM and tool result streams
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
enum StreamEvent {
    LlmRequestStarted { attempt: u32 },
    Llm(Result<LlmResponse, LlmError>),
    ToolExecution(ToolCallEvent),
    Command(Command),
    InputClosed,
    McpReady,
    McpChanged,
    Compaction(Result<CompactionResult, CompactionError>),
}

type EventStream = Pin<Box<dyn Stream<Item = StreamEvent> + Send>>;

const MCP_READY_TIMEOUT: Duration = Duration::from_secs(10);

/// Keys for the merged stream map. Tool-call IDs come from providers, so the
/// typed key keeps them from colliding with reserved streams.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum StreamKey {
    Input,
    McpReady,
    Mcp,
    Llm,
    Compaction,
    Tool(String),
}

pub struct Agent {
    llm: Arc<dyn StreamingModelProvider>,
    context: Context,
    recorder: ContextRecorder,
    mcp: McpCatalog,
    message_tx: mpsc::Sender<AgentEvent>,
    observers: Observers,
    streams: StreamMap<StreamKey, EventStream>,
    tool_timeout: Duration,
    token_tracker: TokenTracker,
    compaction_config: Option<CompactionConfig>,
    auto_continue: AutoContinue,
    retry_config: RetryConfig,
    tool_executions: ToolExecutions,
    pending_inputs: VecDeque<QueuedInput>,
    queued_inputs: VecDeque<QueuedInput>,
    context_window: Option<u32>,
    prompt_cache: PromptCache,
    turn_active: bool,
    llm_call_active: bool,
    active_compaction: Option<CompactionId>,
    active_model: Option<LlmModel>,
    session_usage: SessionUsageTracker,
}

impl Agent {
    pub(crate) async fn new(
        builder: AgentBuilder,
        command_rx: mpsc::Receiver<Command>,
        message_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<Self, AgentError> {
        let AgentBuilder {
            llm,
            prompts,
            initial_messages,
            mcp,
            channel_capacity: _,
            tool_timeout,
            compaction_config,
            max_auto_continues,
            retry_config,
            context_window,
            model_settings,
            observers,
            session_usage,
            session_affinity_key,
        } = builder;

        let mut prompt_cache = PromptCache::new(prompts);
        let system_content = prompt_cache.render().await?;
        let system_message = (!system_content.is_empty()).then(|| ChatMessage::system(system_content));
        let mut context = Context::new(system_message.into_iter().chain(initial_messages).collect(), Vec::new());
        context.set_model_settings(model_settings);
        context.set_session_affinity_key(Some(session_affinity_key));

        let mut streams: StreamMap<StreamKey, EventStream> = StreamMap::new();
        let input_stream = ReceiverStream::new(command_rx)
            .map(StreamEvent::Command)
            .chain(futures::stream::once(async { StreamEvent::InputClosed }));
        streams.insert(StreamKey::Input, Box::pin(input_stream));

        if mcp.ready_for_model().now_or_never().is_none() {
            let connecting = mcp.clone();
            let ready = futures::stream::once(async move {
                if timeout(MCP_READY_TIMEOUT, connecting.ready_for_model()).await.is_err() {
                    tracing::warn!("Starting without the MCP servers still connecting after {MCP_READY_TIMEOUT:?}");
                }
                StreamEvent::McpReady
            });
            streams.insert(StreamKey::McpReady, Box::pin(ready));
        }
        streams.insert(StreamKey::Mcp, Box::pin(mcp.changes().map(|()| StreamEvent::McpChanged)));

        let context_limit = context_window.or_else(|| llm.context_window());

        Ok(Self {
            llm,
            context,
            recorder: ContextRecorder::default(),
            mcp,
            message_tx,
            observers: Observers(observers),
            streams,
            tool_timeout,
            token_tracker: TokenTracker::new(context_limit),
            compaction_config,
            auto_continue: AutoContinue::new(max_auto_continues),
            retry_config,
            tool_executions: ToolExecutions::default(),
            pending_inputs: VecDeque::new(),
            queued_inputs: VecDeque::new(),
            context_window,
            prompt_cache,
            turn_active: false,
            llm_call_active: false,
            active_compaction: None,
            active_model: None,
            session_usage,
        })
    }

    pub fn current_model_display_name(&self) -> String {
        self.llm.display_name()
    }

    /// Get a reference to the token tracker
    pub fn token_tracker(&self) -> &TokenTracker {
        &self.token_tracker
    }

    pub async fn run(mut self) {
        let Err(panic) = AssertUnwindSafe(self.event_loop()).catch_unwind().await else {
            return;
        };

        let error = format!("Agent panicked: {}", panic_message(&*panic));
        tracing::error!("{error}");

        self.end_in_flight_llm_calls(
            LlmCallOutcome::failed(error.clone(), false),
            CompactionOutcome::Failed { error: error.clone() },
        )
        .await;

        if std::mem::take(&mut self.turn_active) {
            self.emit(AgentEvent::turn_ended(TurnOutcome::failed(error))).await;
        }
    }

    async fn event_loop(&mut self) {
        let mut state = IterationState::default();
        let mut input_closed = false;
        self.sync_mcp().await;

        while let Some((stream_key, event)) = self.streams.next().await {
            match event {
                StreamEvent::Command(Command::UserCommand(UserCommand::Cancel)) => {
                    self.on_user_cancel(&mut state).await;
                }

                StreamEvent::Command(Command::UserCommand(UserCommand::ClearContext)) => {
                    self.on_user_clear_context(&mut state).await;
                }

                StreamEvent::Command(Command::UserCommand(UserCommand::Text { message_id, content })) => {
                    self.receive_input(QueuedInput::User { message_id, content }, &mut state).await;
                }

                StreamEvent::Command(Command::AgentCommand(AgentCommand::SwitchModel(new_provider))) => {
                    self.on_switch_model(new_provider).await;
                }

                StreamEvent::McpReady => {
                    self.streams.remove(&StreamKey::McpReady);
                    self.sync_mcp().await;
                    if self.turn_active {
                        self.start_next_turn().await;
                    }
                }

                StreamEvent::McpChanged => {
                    if !self.turn_active {
                        self.sync_mcp().await;
                    }
                }

                StreamEvent::Command(Command::AgentCommand(AgentCommand::SetReasoningEffort(effort))) => {
                    self.context.set_reasoning_effort(effort.unwrap_or_default());
                }

                StreamEvent::Command(Command::AgentCommand(AgentCommand::ReplaceConversation(messages))) => {
                    self.on_replace_conversation(messages, &mut state).await;
                }

                StreamEvent::InputClosed => {
                    input_closed = true;
                }

                StreamEvent::LlmRequestStarted { attempt } => {
                    self.begin_chat_call(attempt).await;
                }

                StreamEvent::Llm(llm_event) => {
                    self.on_llm_event(llm_event, &mut state).await;
                }

                StreamEvent::ToolExecution(tool_event) => {
                    let StreamKey::Tool(tool_id) = stream_key else {
                        unreachable!("tool events must come from a tool stream")
                    };
                    self.on_tool_execution_event(tool_id, tool_event, &mut state).await;
                }

                StreamEvent::Compaction(result) => {
                    self.on_compaction_complete(result).await;
                }
            }

            if state.is_complete(self.tool_executions.has_foreground())
                && let Some(id) = state.current_message_id.take()
            {
                let iteration = std::mem::take(&mut state);
                self.on_iteration_complete(id, iteration).await;
            }

            if input_closed && !self.turn_active && !self.is_busy() {
                if self.tool_executions.is_empty() {
                    break;
                }
                self.abort_in_flight_work(ToolAbortPolicy::CancelAll).await;
            }
        }

        tracing::debug!("Agent task shutting down - input channel closed");
    }

    async fn on_iteration_complete(&mut self, id: MessageId, iteration: IterationState) {
        let IterationState { content, stop_reason, .. } = iteration;
        let message_content = content.text();
        let reasoning_summary_text = content.reasoning();
        let has_tool_calls = self.recorder.has_tool_results();
        let has_content = !message_content.is_empty() || !reasoning_summary_text.is_empty() || has_tool_calls;
        let should_auto_continue = self.auto_continue.should_continue(stop_reason.as_ref());

        if has_content {
            let model = self.active_model.clone();
            let message = self.recorder.reply(id.clone(), model, content);
            self.emit(AgentEvent::Context(ContextEvent::ReplyRecorded { message })).await;

            self.emit(AgentEvent::text(&id, &message_content, StreamState::Complete)).await;

            if !reasoning_summary_text.is_empty() {
                self.emit(AgentEvent::thought(&id, &reasoning_summary_text, StreamState::Complete)).await;
            }
        }

        let has_queued_input = !self.queued_inputs.is_empty();
        if has_queued_input || has_tool_calls {
            self.auto_continue.reset();
            self.start_next_turn().await;
        } else if should_auto_continue {
            self.auto_continue.advance();
            tracing::info!(
                "LLM stopped with {:?}, auto-continuing (attempt {}/{})",
                stop_reason,
                self.auto_continue.count,
                self.auto_continue.max
            );

            self.inject_continuation_prompt(stop_reason.as_ref()).await;
            self.start_next_turn().await;
        } else {
            tracing::debug!("LLM completed turn with stop reason: {:?}", stop_reason);
            self.auto_continue.reset();
            self.finish_turn(TurnOutcome::Completed).await;
        }
    }

    async fn start_next_turn(&mut self) {
        debug_assert!(self.pending_inputs.is_empty());
        self.pending_inputs.append(&mut self.queued_inputs);
        if self.compaction_needed() {
            self.begin_compaction().await;
        } else {
            self.start_chat_turn().await;
        }
    }

    async fn start_chat_turn(&mut self) {
        self.commit_pending_inputs().await;
        self.start_llm_stream(None, 0).await;
    }

    async fn on_user_cancel(&mut self, state: &mut IterationState) {
        self.abort_in_flight_work(ToolAbortPolicy::PreserveBackgroundAcknowledgements).await;
        *state = IterationState::default();
        self.finish_turn(TurnOutcome::Cancelled).await;
    }

    async fn discard_in_flight_work(&mut self, state: &mut IterationState) {
        self.abort_in_flight_work(ToolAbortPolicy::CancelAll).await;
        let mut inputs = std::mem::take(&mut self.pending_inputs);
        inputs.append(&mut self.queued_inputs);
        self.discard_inputs(inputs, false).await;
        self.auto_continue.reset();
        *state = IterationState::default();
    }

    async fn on_user_clear_context(&mut self, state: &mut IterationState) {
        self.discard_in_flight_work(state).await;
        self.token_tracker.reset_current_usage();
        self.emit(AgentEvent::Context(ContextEvent::Cleared)).await;
        self.finish_turn(TurnOutcome::Cancelled).await;
    }

    async fn on_replace_conversation(&mut self, messages: Vec<ChatMessage>, state: &mut IterationState) {
        self.discard_in_flight_work(state).await;
        self.recorder.replace(&mut self.context, messages);
        self.emit(self.context_usage_message()).await;
        self.finish_turn(TurnOutcome::Cancelled).await;
    }

    async fn begin_turn(&mut self, input: QueuedInput, state: &mut IterationState) {
        *state = IterationState::default();
        self.auto_continue.reset();
        self.turn_active = true;
        let content = input.content_blocks();
        self.emit(AgentEvent::Turn(TurnEvent::Started { content })).await;
        self.queued_inputs.push_back(input);
        if !self.streams.contains_key(&StreamKey::McpReady) {
            self.sync_mcp().await;
            self.start_next_turn().await;
        }
    }

    async fn receive_input(&mut self, input: QueuedInput, state: &mut IterationState) {
        if self.turn_active {
            self.queued_inputs.push_back(input);
        } else {
            self.begin_turn(input, state).await;
        }
    }

    async fn sync_mcp(&mut self) {
        let (instructions, tools) = (self.mcp.instructions(), self.mcp.tool_definitions());

        if self.prompt_cache.set_mcp_instructions(instructions) {
            match self.prompt_cache.render().await {
                Ok(content) => self.context.set_system_content(content),
                Err(e) => tracing::warn!("Failed to rebuild system prompt after instructions update: {e}"),
            }
        }

        if tools != *self.context.tools() {
            self.context.set_tools(tools.clone());
            self.emit(AgentEvent::Tool(ToolEvent::DefinitionsUpdated { tools })).await;
        }
    }

    async fn on_switch_model(&mut self, new_provider: Box<dyn StreamingModelProvider>) {
        let previous = self.llm.display_name();
        let new_context_limit = self.context_window.or_else(|| new_provider.context_window());
        self.llm = Arc::from(new_provider);
        self.token_tracker.reset_current_usage();
        self.token_tracker.set_context_limit(new_context_limit);
        let new = self.llm.display_name();
        self.emit(AgentEvent::Model(ModelEvent::Switched { previous, new })).await;

        self.emit(self.context_usage_message()).await;
    }

    async fn start_llm_stream(&mut self, delay: Option<Duration>, attempt: u32) {
        self.refresh_prompt_cache_key();
        self.streams.remove(&StreamKey::Llm);
        let stream: EventStream = match delay {
            None => {
                self.begin_chat_call(attempt).await;
                Box::pin(self.llm.stream_response(&self.context).map(StreamEvent::Llm))
            }
            Some(delay) => {
                self.emit(AgentEvent::Turn(TurnEvent::RetryScheduled {
                    purpose: LlmCallPurpose::Chat,
                    attempt,
                    max_attempts: self.retry_config.max_attempts,
                    delay_ms: u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                }))
                .await;
                let llm = Arc::clone(&self.llm);
                let context = self.context.clone();
                Box::pin(async_stream::stream! {
                    sleep(delay).await;
                    yield StreamEvent::LlmRequestStarted { attempt };
                    let mut inner = llm.stream_response(&context);
                    while let Some(item) = inner.next().await {
                        yield StreamEvent::Llm(item);
                    }
                })
            }
        };
        self.streams.insert(StreamKey::Llm, stream);
    }

    async fn on_llm_error(&mut self, error: LlmError, state: &mut IterationState) {
        let will_retry = error.is_retryable() && state.retry_attempt < self.retry_config.max_attempts;
        let outcome = LlmCallOutcome::from_llm_error(&error, will_retry);
        let error_message = error.to_string();
        self.finish_chat_call(outcome).await;

        if !will_retry {
            self.finish_turn(TurnOutcome::failed(error_message)).await;
            return;
        }

        state.retry_attempt += 1;
        let delay = self.retry_config.compute_delay(state.retry_attempt);

        tracing::warn!(
            attempt = state.retry_attempt,
            max_attempts = self.retry_config.max_attempts,
            delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
            error = %error,
            "Retrying LLM request after transient failure"
        );

        self.tool_executions.retire_foreground();
        self.start_llm_stream(Some(delay), state.retry_attempt).await;
    }

    fn is_busy(&self) -> bool {
        self.streams.contains_key(&StreamKey::Llm)
            || self.active_compaction.is_some()
            || self.tool_executions.has_foreground()
    }

    async fn abort_in_flight_work(&mut self, tool_policy: ToolAbortPolicy) {
        self.end_in_flight_llm_calls(LlmCallOutcome::Cancelled, CompactionOutcome::Cancelled).await;
        self.streams.remove(&StreamKey::Llm);
        for tool_id in self.tool_executions.abort(&tool_policy) {
            self.streams.remove(&StreamKey::Tool(tool_id));
        }
    }

    async fn end_in_flight_llm_calls(&mut self, call_outcome: LlmCallOutcome, compaction_outcome: CompactionOutcome) {
        self.finish_chat_call(call_outcome.clone()).await;
        if let Some(compaction_id) = self.active_compaction.take() {
            self.streams.remove(&StreamKey::Compaction);
            self.emit(AgentEvent::Turn(TurnEvent::LlmCallEnded {
                purpose: LlmCallPurpose::Compaction,
                outcome: call_outcome,
            }))
            .await;
            self.emit(AgentEvent::Context(ContextEvent::CompactionEnded {
                compaction_id,
                outcome: compaction_outcome,
            }))
            .await;
        }
    }

    /// Inject a continuation prompt when the LLM stops due to a resumable reason.
    async fn inject_continuation_prompt(&mut self, stop_reason: Option<&StopReason>) {
        let reason = stop_reason.map_or_else(|| "Unknown".to_string(), |reason| format!("{reason:?}"));
        let message_id = MessageId::new();
        let content = vec![llm::ContentBlock::text(format!(
            "<system-notification>The LLM API stopped with reason '{reason}'. Continue from where you left off and finish your task.</system-notification>"
        ))];
        self.emit(AgentEvent::Turn(TurnEvent::AutoContinue {
            attempt: self.auto_continue.count,
            max_attempts: self.auto_continue.max,
            message_id,
            content,
        }))
        .await;
    }

    async fn on_llm_event(&mut self, result: Result<LlmResponse, LlmError>, state: &mut IterationState) {
        use LlmResponse::{
            Done, EncryptedReasoning, Error, Reasoning, Start, Text, ToolRequestArg, ToolRequestComplete,
            ToolRequestStart, Usage,
        };

        let response = match result {
            Ok(response) => response,
            Err(e) => {
                self.on_llm_error(e, state).await;
                return;
            }
        };

        state.content.push(&response);
        match response {
            Start => state.on_llm_start(MessageId::new()),

            Text { chunk } => {
                if let Some(id) = state.current_message_id.clone() {
                    self.emit(AgentEvent::text(&id, &chunk, StreamState::Partial)).await;
                }
            }

            Reasoning { chunk } => {
                if let Some(id) = state.current_message_id.clone() {
                    self.emit(AgentEvent::thought(&id, &chunk, StreamState::Partial)).await;
                }
            }

            EncryptedReasoning { .. } => {}

            ToolRequestStart { id, name } => {
                let kind = self.mcp.tool_kind(&name);
                self.emit(AgentEvent::Tool(ToolEvent::InputStarted { id, name, kind })).await;
            }

            ToolRequestArg { id, chunk } => {
                self.emit(AgentEvent::Tool(ToolEvent::InputDelta { id, chunk })).await;
            }

            ToolRequestComplete { tool_call } => {
                self.handle_tool_completion(tool_call, state).await;
            }

            Done { stop_reason } => {
                state.llm_done = true;
                state.stop_reason = stop_reason;
                self.finish_chat_call(LlmCallOutcome::Completed {
                    stop_reason: state.stop_reason.clone(),
                    usage: state.call_usage.take(),
                })
                .await;
            }

            Error { message } => {
                self.finish_chat_call(LlmCallOutcome::failed(message.clone(), false)).await;
                self.finish_turn(TurnOutcome::failed(message)).await;
            }

            Usage { tokens: sample } => {
                self.handle_llm_usage(sample, state).await;
            }
        }
    }

    async fn handle_tool_completion(&mut self, tool_call: ToolCallRequest, state: &mut IterationState) {
        let cancel = self.tool_executions.start(tool_call.clone());

        let tool_id = tool_call.id.clone();
        tracing::debug!("Tool execution started: {} ({})", tool_call.name, tool_id);
        let kind = self.mcp.tool_kind(&tool_call.name);
        self.emit(AgentEvent::Tool(ToolEvent::Call { request: tool_call.clone(), kind })).await;

        let trace_context = self.observers.tool_trace_context(&tool_id);
        let options = ToolCallOptions {
            timeout: Some(self.tool_timeout),
            meta: trace_context.as_ref().map(TraceContext::to_meta),
            cancel,
        };
        match call_tool(&self.mcp, &tool_call, options) {
            Ok(call) => {
                self.streams.insert(StreamKey::Tool(tool_id), Box::pin(call.map(StreamEvent::ToolExecution)));
            }
            Err(rejection) => {
                let update = self.tool_executions.reject(&tool_id, &rejection);
                self.apply_tool_update(tool_id, update, state).await;
            }
        }
    }

    async fn handle_llm_usage(&mut self, sample: TokenUsage, state: &mut IterationState) {
        state.call_usage = Some(sample);
        self.token_tracker.record_usage(sample);
        let ratio_pct = self.token_tracker.usage_ratio().map(|r| r * 100.0);
        let remaining = self.token_tracker.tokens_remaining();
        tracing::debug!(?sample, ?ratio_pct, ?remaining, "Token usage");

        self.record_session_usage(LlmCallPurpose::Chat, sample).await;
    }

    async fn record_session_usage(&mut self, purpose: LlmCallPurpose, tokens: TokenUsage) {
        let model = ModelIdentity::of(self.active_model.as_ref());
        let usage = self.session_usage.record(purpose, model, tokens);
        self.publish_session_usage(usage).await;
    }

    async fn publish_session_usage(&mut self, usage: SessionUsageEvent) {
        self.emit(self.context_usage_message()).await;
        self.emit(AgentEvent::SessionUsage(usage)).await;
    }

    fn context_usage_message(&self) -> AgentEvent {
        AgentEvent::Context(ContextEvent::UsageUpdated {
            usage: self.token_tracker.snapshot().clone(),
            estimated_usd: self.session_usage.totals().estimated_usd,
        })
    }

    fn compaction_needed(&self) -> bool {
        self.compaction_config.as_ref().is_some_and(|config| {
            self.token_tracker.needs_compaction(self.context.estimated_token_count(), config.threshold)
        })
    }

    async fn begin_compaction(&mut self) {
        tracing::info!("Starting context compaction - {} messages", self.context.message_count());
        let compaction_id = CompactionId::new();
        self.active_compaction = Some(compaction_id.clone());
        self.emit(AgentEvent::Context(ContextEvent::CompactionStarted {
            compaction_id,
            message_count: self.context.message_count(),
        }))
        .await;
        let started = self.begin_llm_call(LlmCallPurpose::Compaction, 0);
        self.emit(started).await;

        let compactor = Compactor::new(self.llm.clone());
        let context = self.context.clone();
        let stream: EventStream =
            Box::pin(futures::stream::once(async move { StreamEvent::Compaction(compactor.compact(context).await) }));
        self.streams.insert(StreamKey::Compaction, stream);
    }

    async fn on_compaction_complete(&mut self, result: Result<CompactionResult, CompactionError>) {
        let compaction_id = self.active_compaction.take().expect("completed compaction has an identity");
        if let Ok(result) = &result
            && let Some(usage) = result.usage
        {
            self.record_session_usage(LlmCallPurpose::Compaction, usage).await;
        }
        let outcome = match &result {
            Ok(result) => LlmCallOutcome::Completed { stop_reason: None, usage: result.usage },
            Err(e) => LlmCallOutcome::failed(e.to_string(), false),
        };
        self.emit(AgentEvent::Turn(TurnEvent::LlmCallEnded { purpose: LlmCallPurpose::Compaction, outcome })).await;

        let compaction_outcome = match result {
            Ok(result) => {
                tracing::info!("Context compacted: {} messages removed", result.messages_removed);
                self.token_tracker.reset_current_usage();
                self.emit(AgentEvent::Context(ContextEvent::CompactionResult {
                    compaction_id: compaction_id.clone(),
                    message_id: MessageId::new(),
                    summary: result.summary,
                    messages_removed: result.messages_removed,
                }))
                .await;
                CompactionOutcome::Completed
            }
            Err(e) => {
                tracing::warn!("Context compaction failed: {e}");
                CompactionOutcome::Failed { error: e.to_string() }
            }
        };
        self.emit(AgentEvent::Context(ContextEvent::CompactionEnded { compaction_id, outcome: compaction_outcome }))
            .await;

        self.start_chat_turn().await;
    }

    async fn on_tool_execution_event(&mut self, tool_id: String, event: ToolCallEvent, state: &mut IterationState) {
        let update = self.tool_executions.on_event(&tool_id, event);
        self.apply_tool_update(tool_id, update, state).await;
    }

    async fn apply_tool_update(&mut self, tool_id: String, update: ToolExecutionUpdate, state: &mut IterationState) {
        match update {
            ToolExecutionUpdate::Event(ToolEvent::SubAgentProgress { ref payload, .. })
                if let AgentEvent::SessionUsage(child) = &payload.event =>
            {
                let folded = self.session_usage.record_child(&payload.session_id, child.clone());
                self.publish_session_usage(folded).await;
            }
            ToolExecutionUpdate::Event(event) => self.emit(AgentEvent::Tool(event)).await,
            ToolExecutionUpdate::Completed(event) => {
                self.streams.remove(&StreamKey::Tool(tool_id));
                self.emit(AgentEvent::Tool(event)).await;
            }
            ToolExecutionUpdate::TaskFinished(outcome) => {
                self.streams.remove(&StreamKey::Tool(tool_id));
                if matches!(outcome.state, TaskOutcomeState::Cancelled) {
                    self.record_task_outcome(outcome).await;
                } else {
                    self.receive_input(QueuedInput::TaskOutcome(Box::new(outcome)), state).await;
                }
            }
            ToolExecutionUpdate::Retired => {
                self.streams.remove(&StreamKey::Tool(tool_id));
            }
            ToolExecutionUpdate::Ignored => {
                tracing::debug!(%tool_id, "Ignoring unexpected tool execution event");
            }
        }
    }

    async fn record_task_outcome(&mut self, outcome: TaskOutcome) {
        self.emit(AgentEvent::Tool(outcome.into())).await;
    }

    fn refresh_prompt_cache_key(&mut self) {
        let key = derive_prompt_cache_key(self.llm.as_ref(), &self.context);
        self.context.set_prompt_cache_key(Some(key));
    }

    async fn commit_pending_inputs(&mut self) {
        let inputs = std::mem::take(&mut self.pending_inputs);
        self.commit_inputs(inputs).await;
    }

    async fn discard_inputs(&mut self, inputs: VecDeque<QueuedInput>, keep_task_outcomes: bool) {
        for input in inputs {
            match input {
                QueuedInput::User { message_id, .. } => {
                    self.emit(AgentEvent::Turn(TurnEvent::UserMessageDiscarded { message_id })).await;
                }
                QueuedInput::TaskOutcome(outcome) if keep_task_outcomes => self.record_task_outcome(*outcome).await,
                QueuedInput::TaskOutcome(_) => {}
            }
        }
    }

    async fn commit_inputs(&mut self, inputs: VecDeque<QueuedInput>) {
        for input in inputs {
            match input {
                QueuedInput::User { message_id, content } => {
                    self.recorder.record_user_message(&mut self.context, message_id.clone(), content);
                    self.emit(AgentEvent::Turn(TurnEvent::UserMessageInserted { message_id })).await;
                }
                QueuedInput::TaskOutcome(outcome) => self.record_task_outcome(*outcome).await,
            }
        }
    }

    async fn emit(&mut self, message: AgentEvent) {
        self.recorder.record(&mut self.context, &message);
        self.observers.on_event(&message);

        if let Err(e) = self.message_tx.send(message).await {
            tracing::warn!("Failed to send agent message: {e:?}");
        }
    }

    async fn finish_turn(&mut self, outcome: TurnOutcome) {
        self.commit_pending_inputs().await;
        let queued = std::mem::take(&mut self.queued_inputs);
        self.discard_inputs(queued, true).await;
        if std::mem::take(&mut self.turn_active) {
            self.emit(AgentEvent::turn_ended(outcome)).await;
        }
    }

    async fn begin_chat_call(&mut self, attempt: u32) {
        self.llm_call_active = true;
        let started = self.begin_llm_call(LlmCallPurpose::Chat, attempt);
        if let Some(system_prompt) = self.context.system_content() {
            self.observers.on_system_prompt(system_prompt);
        }
        self.emit(started).await;
    }

    async fn finish_chat_call(&mut self, outcome: LlmCallOutcome) {
        if std::mem::take(&mut self.llm_call_active) {
            self.emit(AgentEvent::Turn(TurnEvent::LlmCallEnded { purpose: LlmCallPurpose::Chat, outcome })).await;
        }
    }

    fn begin_llm_call(&mut self, purpose: LlmCallPurpose, attempt: u32) -> AgentEvent {
        self.active_model = self.llm.model();
        AgentEvent::Turn(TurnEvent::LlmCallStarted {
            purpose,
            model: ModelIdentity::of(self.active_model.as_ref()),
            display_name: self.llm.display_name(),
            attempt,
            max_attempts: self.retry_config.max_attempts,
        })
    }
}

pub(crate) struct AutoContinue {
    max: u32,
    count: u32,
}

impl AutoContinue {
    pub(crate) fn new(max: u32) -> Self {
        Self { max, count: 0 }
    }

    fn reset(&mut self) {
        self.count = 0;
    }

    fn should_continue(&self, stop_reason: Option<&StopReason>) -> bool {
        matches!(stop_reason, Some(StopReason::Length)) && self.count < self.max
    }

    fn advance(&mut self) {
        self.count += 1;
    }
}

#[derive(Debug, Default)]
struct IterationState {
    current_message_id: Option<MessageId>,
    content: AssistantReply,
    llm_done: bool,
    stop_reason: Option<StopReason>,
    retry_attempt: u32,
    call_usage: Option<TokenUsage>,
}

impl IterationState {
    fn on_llm_start(&mut self, message_id: MessageId) {
        self.current_message_id = Some(message_id);
        self.content = AssistantReply::default();
        self.stop_reason = None;
        self.call_usage = None;
    }

    fn is_complete(&self, has_foreground_tools: bool) -> bool {
        self.llm_done && !has_foreground_tools
    }
}

struct Observers(Vec<Box<dyn AgentObserver>>);

impl Observers {
    fn on_event(&mut self, event: &AgentEvent) {
        self.notify(|observer| observer.on_event(event));
    }

    fn on_system_prompt(&mut self, prompt: &str) {
        self.notify(|observer| observer.on_system_prompt(prompt));
    }

    fn tool_trace_context(&mut self, tool_id: &str) -> Option<TraceContext> {
        let mut trace_context = None;
        self.notify(|observer| trace_context = trace_context.take().or_else(|| observer.tool_trace_context(tool_id)));
        trace_context
    }

    fn notify(&mut self, mut callback: impl FnMut(&mut dyn AgentObserver)) {
        self.0.retain_mut(|observer| {
            catch_unwind(AssertUnwindSafe(|| callback(observer.as_mut())))
                .inspect_err(|panic| {
                    tracing::error!("Removing agent observer that panicked: {}", panic_message(&**panic));
                })
                .is_ok()
        });
    }
}
