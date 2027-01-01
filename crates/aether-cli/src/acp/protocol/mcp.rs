use super::mcp_transport::{ServerIds, client_mcp_transport};
use aether_core::mcp::http_transport;
use agent_client_protocol::v2::schema::{HttpHeader, McpServer};
use agent_client_protocol::{Client, ConnectionTo};
use mcp_utils::client::{HeaderMap, Transport};
use mcp_utils::gateway::ServerSpec;
use std::path::Path;
use tokio::sync::watch;

pub(crate) fn map_acp_mcp_servers(
    servers: Vec<McpServer>,
    cwd: &Path,
    connection: &ConnectionTo<Client>,
    ids: &watch::Sender<ServerIds>,
) -> Vec<ServerSpec> {
    servers
        .into_iter()
        .filter_map(|s| {
            try_map_mcp_server(s, cwd, connection, ids).or_else(|| {
                tracing::warn!("Unsupported ACP MCP transport or invalid HTTP headers, skipping server");
                None
            })
        })
        .collect()
}

pub(crate) fn same_servers(a: &[McpServer], b: &[McpServer]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| match (a, b) {
            (McpServer::Acp(a), McpServer::Acp(b)) => a.name == b.name && a.meta == b.meta,
            _ => a == b,
        })
}

fn try_map_mcp_server(
    server: McpServer,
    cwd: &Path,
    connection: &ConnectionTo<Client>,
    ids: &watch::Sender<ServerIds>,
) -> Option<ServerSpec> {
    use McpServer::{Acp, Http, Stdio};
    let (name, transport) = match server {
        Stdio(stdio) => (
            stdio.name,
            Transport::Stdio {
                command: stdio.command.0.to_string_lossy().into_owned(),
                args: stdio.args,
                env: stdio.env.into_iter().map(|e| (e.name, e.value)).collect(),
                cwd: Some(cwd.to_path_buf()),
            },
        ),
        Http(http) => (http.name, http_transport(http.url, header_map(&http.headers)?)),
        Acp(acp) => (acp.name.clone(), client_mcp_transport(connection.clone(), ids.subscribe(), acp.name)),
        _ => return None,
    };
    Some(ServerSpec { name, transport })
}

fn header_map(headers: &[HttpHeader]) -> Option<HeaderMap> {
    headers.iter().map(|header| Some((header.name.parse().ok()?, header.value.parse().ok()?))).collect()
}
