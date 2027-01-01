pub(crate) mod actor;
pub(crate) mod agent_key;
pub(crate) mod agents;
pub(crate) mod config;
pub(crate) mod config_setting;
pub(crate) mod error;
pub(crate) mod factory;
pub(crate) mod model;
mod pagination;
pub(crate) mod prompts;
pub(crate) mod runtime;

pub(crate) use pagination::paginate_summaries;

use actor::{Session, SessionActor, SessionCommand, SessionHandle};
use agent_client_protocol::Error;
use agent_client_protocol::v2::schema::{SessionConfigOption, SessionId};
use tokio::sync::mpsc;

/// The lifecycle lock covers both shutting down the previous actor and starting its replacement.
#[derive(Default)]
pub(super) struct ActiveSession(Option<SessionHandle>);

impl ActiveSession {
    pub(super) fn current_sender(&self) -> Option<mpsc::Sender<SessionCommand>> {
        self.0.as_ref().map(SessionHandle::command_sender)
    }

    pub(super) fn sender(&self, id: &SessionId) -> Option<mpsc::Sender<SessionCommand>> {
        self.0.as_ref().filter(|handle| &handle.id == id).map(SessionHandle::command_sender)
    }

    pub(super) async fn activate(&mut self, session: Session) -> Result<Vec<SessionConfigOption>, Error> {
        let options = session.config_options();
        self.stop().await;
        let handle =
            SessionActor::spawn(session).await.map_err(|error| Error::internal_error().data(error.to_string()))?;
        self.0 = Some(handle);
        Ok(options)
    }

    pub(super) async fn close(&mut self, id: &SessionId) -> bool {
        if self.0.as_ref().is_none_or(|handle| &handle.id != id) {
            return false;
        }
        self.stop().await;
        true
    }

    pub(super) async fn stop(&mut self) {
        if let Some(handle) = &mut self.0 {
            handle.shutdown().await;
            self.0 = None;
        }
    }
}
