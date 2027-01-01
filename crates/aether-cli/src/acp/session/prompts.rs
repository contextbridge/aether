use aether_sessions::model::{SessionEvent, UserEvent};
use agent_client_protocol::v2::schema as acp;
use agent_client_protocol::{Error, Responder};
use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::FuturesOrdered;
use llm::{ContentBlock, MessageId};
use std::collections::{HashMap, VecDeque};

#[derive(Default)]
pub(crate) struct PromptQueue {
    running: bool,
    expansions: FuturesOrdered<BoxFuture<'static, Vec<ContentBlock>>>,
    preparing: VecDeque<PreparingPrompt>,
    submitted: HashMap<MessageId, SubmittedPrompt>,
}

pub(crate) struct SubmittedPrompt {
    pub responder: Responder<acp::PromptResponse>,
    pub event: SessionEvent,
    pub echo: acp::UserMessage,
}

pub(super) struct PreparingPrompt {
    pub message_id: MessageId,
    pub responder: Responder<acp::PromptResponse>,
    display_content: Vec<acp::ContentBlock>,
}

impl PromptQueue {
    pub(crate) fn is_idle(&self) -> bool {
        !self.has_agent_work() && !self.is_preparing()
    }

    pub(crate) fn is_running(&self) -> bool {
        self.running
    }

    pub(crate) fn is_preparing(&self) -> bool {
        !self.expansions.is_empty()
    }

    pub(crate) fn has_agent_work(&self) -> bool {
        self.running || !self.submitted.is_empty()
    }

    pub(crate) fn turn_started(&mut self) {
        self.running = true;
    }

    pub(crate) fn turn_ended(&mut self) {
        self.running = false;
    }

    pub(crate) fn prepare(
        &mut self,
        display_content: Vec<acp::ContentBlock>,
        responder: Responder<acp::PromptResponse>,
        expansion: BoxFuture<'static, Vec<ContentBlock>>,
    ) {
        // Keep responders outside the ordered futures so cancellation can answer every request.
        self.preparing.push_back(PreparingPrompt { message_id: MessageId::new(), responder, display_content });
        self.expansions.push_back(expansion);
    }

    pub(super) async fn next_prepared(&mut self) -> Option<(PreparingPrompt, Vec<ContentBlock>)> {
        let content = self.expansions.next().await?;
        Some((self.preparing.pop_front().expect("each expansion has a prompt"), content))
    }

    pub(super) fn submit(&mut self, prompt: PreparingPrompt, content: Vec<ContentBlock>) {
        let PreparingPrompt { message_id, responder, display_content } = prompt;
        let event = SessionEvent::User(UserEvent::message(message_id.clone(), content, &display_content));
        let echo = acp::UserMessage::new(message_id.as_str()).content(display_content);
        self.submitted.insert(message_id, SubmittedPrompt { responder, event, echo });
    }

    pub(crate) fn take_submitted(&mut self, message_id: &MessageId) -> Option<SubmittedPrompt> {
        self.submitted.remove(message_id)
    }

    pub(crate) fn cancel_preparing(&mut self) {
        self.expansions = FuturesOrdered::new();
        for prompt in self.preparing.drain(..) {
            let _ = prompt.responder.respond_with_error(Error::request_cancelled());
        }
    }

    pub(crate) fn cancel_submitted(&mut self) {
        for (_, prompt) in self.submitted.drain() {
            let _ = prompt.responder.respond_with_error(Error::request_cancelled());
        }
    }
}
