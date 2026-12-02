use crate::acp::protocol::content::map_user_message;
use aether_sessions::model::UserEvent;
use agent_client_protocol::v2::schema as acp;
use agent_client_protocol::{Error, Responder};
use futures::future::BoxFuture;
use futures::stream::FuturesOrdered;
use futures::{FutureExt, StreamExt};
use llm::{ContentBlock, MessageId};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct PromptQueue {
    pub(crate) running: bool,
    expansions: FuturesOrdered<BoxFuture<'static, (MessageId, Expansion)>>,
    pending: HashMap<MessageId, PendingPrompt>,
}

#[derive(Default)]
pub(crate) struct PromptReplies(pub(crate) Vec<Responder<acp::PromptResponse>>);

impl PromptReplies {
    pub(crate) fn finish(mut self, result: Result<acp::PromptResponse, Error>) {
        if let Some(last) = self.0.pop() {
            for reply in self.0 {
                let _ = reply.respond_with_result(result.clone());
            }
            let _ = last.respond_with_result(result);
        }
    }
}

/// Stable across restarts, but does not expose the client's key in the echoed message ID.
pub(crate) fn submission_message_id(session_id: &acp::SessionId, key: &acp::IdempotencyKey) -> MessageId {
    const NAMESPACE: Uuid = Uuid::from_u128(0x58a8_0a3c_3f45_48e6_9262_7c29_0c23_9e7b);
    let name = format!("{}:{session_id}{key}", session_id.0.len());
    Uuid::new_v5(&NAMESPACE, name.as_bytes()).to_string().into()
}

type Expansion = Result<Vec<ContentBlock>, Error>;

struct PendingPrompt {
    replies: PromptReplies,
    display: Vec<ContentBlock>,
    submitted: Option<Vec<ContentBlock>>,
}

impl PromptQueue {
    pub(crate) fn is_idle(&self) -> bool {
        !self.running && self.pending.is_empty()
    }

    pub(crate) fn replies(&mut self, id: &MessageId) -> Option<&mut PromptReplies> {
        self.pending.get_mut(id).map(|p| &mut p.replies)
    }

    pub(crate) fn prepare(
        &mut self,
        id: MessageId,
        display: Vec<ContentBlock>,
        replies: PromptReplies,
        expansion: impl Future<Output = Expansion> + Send + 'static,
    ) {
        self.pending.insert(id.clone(), PendingPrompt { replies, display, submitted: None });
        self.expansions.push_back(expansion.map(move |result| (id, result)).boxed());
    }

    pub(crate) async fn next_prepared(&mut self) -> Option<(MessageId, Expansion)> {
        self.expansions.next().await
    }

    pub(crate) fn submit(&mut self, id: &MessageId, content: Vec<ContentBlock>) {
        self.pending.get_mut(id).expect("prepared prompt").submitted = Some(content);
    }

    pub(crate) fn insert(&mut self, id: &MessageId) -> Option<(PromptReplies, UserEvent, acp::UserMessage)> {
        let PendingPrompt { replies, display, submitted } = self.pending.remove(id)?;
        let content = submitted.expect("only submitted prompts can be inserted");
        let echo = map_user_message(id.to_string().into(), &display);
        let event = UserEvent::Message {
            message_id: id.clone(),
            display_content: (content != display).then_some(display),
            content,
        };
        Some((replies, event, echo))
    }

    pub(crate) fn reject(&mut self, id: &MessageId, error: Error) {
        if let Some(prompt) = self.pending.remove(id) {
            prompt.replies.finish(Err(error));
        }
    }

    pub(crate) fn cancel_preparing(&mut self) {
        self.expansions.clear();
        for (_, prompt) in self.pending.extract_if(|_, p| p.submitted.is_none()) {
            prompt.replies.finish(Err(Error::request_cancelled()));
        }
    }

    pub(crate) fn cancel_remaining(&mut self) {
        for (_, prompt) in self.pending.drain() {
            prompt.replies.finish(Err(Error::request_cancelled()));
        }
    }
}
