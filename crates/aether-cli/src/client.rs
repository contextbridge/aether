use agent_client_protocol::v2::schema::SessionId;
use foxfire_acp::websocket::{self, ConnectError, Endpoint};
use foxfire_tui::run_remote_tui;
use foxfire_tui::settings::load_or_create_settings;
use std::path::PathBuf;
use thiserror::Error;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue, Uri};

#[derive(clap::Args)]
pub struct ClientArgs {
    /// Remote Aether WebSocket URL (use wss:// for an authenticating TLS proxy).
    #[arg(default_value = "ws://127.0.0.1:8765")]
    pub url: String,

    /// Saved session to resume instead of the server's current session.
    #[arg(long, value_name = "ID")]
    pub session: Option<String>,

    /// HTTP header for a gateway/proxy, in 'Name: value' format. Repeatable.
    #[arg(short = 'H', long = "header", value_name = "HEADER")]
    pub headers: Vec<String>,

    /// Directory for client UI logs (default: /tmp/foxfire_tui-logs).
    #[arg(long)]
    pub log_dir: Option<PathBuf>,
}

#[derive(Debug, Error)]
pub enum ClientRunError {
    #[error("Invalid remote URL; expected ws:// or wss:// with a host")]
    InvalidUrl,
    #[error("Invalid HTTP header #{index}; expected 'Name: value' with a valid HTTP name and value")]
    InvalidHeader { index: usize },
    #[error("The server already has a client attached; disconnect it before connecting again")]
    ServerOccupied,
    #[error("Failed to establish the remote WebSocket connection; check the address, network, and proxy configuration")]
    Handshake,
    #[error(transparent)]
    Tui(#[from] foxfire_tui::error::AppError),
}

impl ClientArgs {
    /// Validate all connection inputs before performing any network I/O.
    pub fn endpoint(&self) -> Result<Endpoint, ClientRunError> {
        let uri: Uri = self.url.parse().map_err(|_| ClientRunError::InvalidUrl)?;
        if !matches!(uri.scheme_str(), Some("ws" | "wss")) || uri.host().is_none_or(str::is_empty) {
            return Err(ClientRunError::InvalidUrl);
        }
        let mut endpoint = Endpoint::new(self.url.clone());
        for (index, header) in self.headers.iter().enumerate() {
            let invalid = || ClientRunError::InvalidHeader { index: index + 1 };
            let (name, value) = header.split_once(':').ok_or_else(invalid)?;
            let value = value.trim_matches([' ', '\t']);
            HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid())?;
            HeaderValue::from_str(value).map_err(|_| invalid())?;
            endpoint.headers.push((name.to_string(), value.to_string()));
        }
        Ok(endpoint)
    }
}

pub async fn run_client(args: ClientArgs) -> Result<(), ClientRunError> {
    let endpoint = args.endpoint()?;
    let transport = websocket::connect(&endpoint).await.map_err(|error| match error {
        ConnectError::InvalidUrl { .. } => ClientRunError::InvalidUrl,
        ConnectError::InvalidHeader { name } => ClientRunError::InvalidHeader {
            index: endpoint.headers.iter().position(|(header, _)| *header == name).map_or(0, |index| index + 1),
        },
        ConnectError::Occupied => ClientRunError::ServerOccupied,
        ConnectError::Handshake(_) | ConnectError::Timeout => ClientRunError::Handshake,
    })?;

    let settings = load_or_create_settings();
    run_remote_tui(transport, args.session.map(SessionId::new), settings, args.log_dir.as_deref()).await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_rejects_headers_unsupported_by_the_websocket_client() {
        let args = ClientArgs {
            url: "ws://localhost:8765".to_string(),
            session: None,
            headers: vec!["X-Key: value".to_string()],
            log_dir: None,
        };
        let endpoint = args.endpoint().unwrap();
        assert_eq!(endpoint.headers, [("X-Key".to_string(), "value".to_string())]);

        let invalid = ClientArgs { headers: vec!["X-Key: café".to_string()], ..args };
        assert!(matches!(invalid.endpoint(), Err(ClientRunError::InvalidHeader { index: 1 })));

        let invalid = ClientArgs { headers: vec!["X-Key: bad\nvalue".to_string()], ..invalid };
        assert!(matches!(invalid.endpoint(), Err(ClientRunError::InvalidHeader { index: 1 })));
    }
}
