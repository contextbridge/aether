use aether_auth::OAuthError;
use rmcp::service::{ClientInitializeError, ServiceError};
use rmcp::transport::{DynamicTransportError, auth::AuthError};
use std::error::Error as _;
use std::io;
use std::path::PathBuf;
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("Failed to spawn '{command}': {source}")]
    Spawn {
        command: String,
        #[source]
        source: io::Error,
    },
    #[error("Failed to connect to MCP socket {}: {source}", path.display())]
    SocketConnect {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("Failed to connect to MCP server '{server}': {source}")]
    Connect {
        server: String,
        #[source]
        source: Box<ClientInitializeError>,
    },
    #[error("MCP server '{server}' requires OAuth authorization")]
    AuthRequired { server: String, challenge: Option<String> },
    #[error("MCP server '{server}' rejected the OAuth client. Check the configured client ID or sign in again.")]
    OAuthClientRejected { server: String },
    #[error("MCP server '{server}' cannot be authorized interactively")]
    OAuthUnavailable { server: String },
    #[error("OAuth failed for MCP server '{server}': {source}")]
    Auth {
        server: String,
        #[source]
        source: OAuthError,
    },
    #[error("OAuth {step} failed for MCP server '{server}': {source}")]
    AuthFlow {
        server: String,
        step: &'static str,
        #[source]
        source: Box<AuthError>,
    },
    #[error("Authentication for MCP server '{server}' timed out after {timeout:?}")]
    AuthTimedOut { server: String, timeout: Duration },
    #[error("Request to MCP server '{server}' failed: {source}")]
    Request {
        server: String,
        #[source]
        source: Box<ServiceError>,
    },
    #[error("MCP server '{server}' requested an input kind this client does not support (sampling or roots)")]
    UnsupportedInput { server: String },
    #[error("MCP server '{server}' disconnected")]
    Disconnected { server: String },
}

impl ClientError {
    pub(crate) fn connect(server: impl Into<String>, source: ClientInitializeError) -> Self {
        let mut cause = &source;
        while let ClientInitializeError::LegacyFallbackFailed { fallback, .. } = cause {
            cause = fallback;
        }
        if let ClientInitializeError::TransportError { error, .. } = cause
            && rejected_client(error)
        {
            return Self::OAuthClientRejected { server: server.into() };
        }
        Self::Connect { server: server.into(), source: Box::new(source) }
    }

    pub(crate) fn request(server: impl Into<String>, source: ServiceError) -> Self {
        Self::Request { server: server.into(), source: Box::new(source) }
    }
}

pub(crate) type Result<T> = std::result::Result<T, ClientError>;

pub(super) fn rejected_client(error: &DynamicTransportError) -> bool {
    let mut causes = std::iter::successors(error.source(), |&cause| cause.source());
    let Some(AuthError::TokenRefreshFailed(message)) = causes.find_map(|cause| cause.downcast_ref()) else {
        return false;
    };
    // rmcp keeps the OAuth error code only in the formatted refresh failure.
    message
        .strip_prefix("Server returned error response: ")
        .is_some_and(|response| response.split([':', ' ']).next() == Some("invalid_client"))
}
