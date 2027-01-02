use aether_auth::{MemoryCredentialStore, OAuthCredentialStorage, OAuthError};
use foxfire_acp::mcp_status::McpServerStatus;
use mcp_utils::client::{
    ClientError, ClientOptions, Elicitation, ElicitationSink, HttpAuth, McpClient, OAuthClientRegistration,
    OAuthSettings, Transport,
};
use mcp_utils::gateway::{GatewayError, McpGateway};
use mcp_utils::model::{ElicitResult, ElicitationAction, ElicitationCapability, FormElicitationCapability};
use mcp_utils::testing::{
    ACCESS_TOKEN, CHALLENGED_SCOPE, CLIENT_METADATA_URL, FakeAuthServer, FakeMcpServer, OAuthPrompt,
    REGISTERED_CLIENT_ID, call, client_metadata, elicitation_host, wait_until,
};
use serde_json::json;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, yield_now};

#[tokio::test]
async fn connect_reports_the_authorization_challenge() {
    let server = math_auth_server().await;
    let (options, _host) = elicitation_host();

    let error =
        McpClient::connect("linear", server.transport(), &options).await.expect_err("unauthorized connect fails");

    assert!(matches!(
        error,
        ClientError::AuthRequired { server, challenge: Some(challenge) }
            if server == "linear" && challenge.contains("resource_metadata")
    ));
}

#[tokio::test]
async fn servers_without_oauth_settings_are_not_offered_oauth() {
    let server = math_auth_server().await;
    let (options, _host) = elicitation_host();

    let connected = McpClient::connect("linear", server.transport_with(HttpAuth::None), &options).await;
    let authorized = McpClient::authorize("linear", server.transport_with(HttpAuth::None), &options, None).await;

    assert!(matches!(connected, Err(ClientError::Connect { server, .. }) if server == "linear"));
    assert!(matches!(authorized, Err(ClientError::OAuthUnavailable { server }) if server == "linear"));
}

#[tokio::test]
async fn oauth_is_not_offered_without_url_elicitation() {
    let server = math_auth_server().await;
    let (events, _host) = mpsc::channel(1);
    let options = ClientOptions::default().elicitation(ElicitationSink::new(
        events,
        ElicitationCapability::new().with_form(FormElicitationCapability::new()),
    ));

    let error = McpClient::connect("linear", server.transport(), &options).await.expect_err("connect fails");

    assert!(matches!(error, ClientError::Connect { .. }));
}

#[tokio::test]
async fn authorize_requires_an_event_sink() {
    let server = math_auth_server().await;

    let error = McpClient::authorize("linear", server.transport(), &ClientOptions::default(), None)
        .await
        .expect_err("authorization needs a host to present the URL");

    assert!(matches!(error, ClientError::OAuthUnavailable { server } if server == "linear"));
}

#[tokio::test]
async fn authorization_presents_the_client_metadata_and_a_loopback_redirect() {
    let server = math_auth_server().await;
    let mut flow = AuthFlow::start(server.transport());

    let prompt = flow.prompt().await;
    let (client_id, redirect_uri) = (prompt.query("client_id"), prompt.query("redirect_uri"));
    prompt.elicitation.respond(ElicitResult::new(ElicitationAction::Decline));

    assert_eq!(client_id, CLIENT_METADATA_URL);
    assert!(redirect_uri.starts_with("http://localhost:"), "{redirect_uri}");
    assert!(matches!(
        flow.finish().await,
        Err(ClientError::Auth { server, source: OAuthError::UserCancelled }) if server == "linear"
    ));
}

#[tokio::test]
async fn authorization_listens_on_the_configured_callback_port() {
    let server = math_auth_server().await;
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let (options, host) = elicitation_host();
    drop(host);

    let transport = server.transport_with(HttpAuth::OAuth(OAuthSettings { callback_port: port, ..client_metadata() }));
    let error = McpClient::authorize("linear", transport, &options, None).await.expect_err("the port is taken");

    assert!(matches!(
        error,
        ClientError::Auth { source: OAuthError::Io(error), .. } if error.kind() == std::io::ErrorKind::AddrInUse
    ));
}

#[tokio::test]
async fn authorization_presents_the_client_for_each_registration_mode() {
    for (registration, expected_client_id) in [
        (OAuthClientRegistration::PreRegistered("configured".to_string()), "configured"),
        (OAuthClientRegistration::ClientMetadata(CLIENT_METADATA_URL.to_string()), CLIENT_METADATA_URL),
        (OAuthClientRegistration::Dynamic, REGISTERED_CLIENT_ID),
    ] {
        let server = math_auth_server().await;
        let mut flow =
            AuthFlow::start(server.transport_with(HttpAuth::OAuth(OAuthSettings { registration, callback_port: 0 })));

        let prompt = flow.prompt().await;
        let client_id = prompt.query("client_id");
        drop(prompt);

        assert_eq!(client_id, expected_client_id);
        assert!(matches!(flow.finish().await, Err(ClientError::Auth { source: OAuthError::UserCancelled, .. })));
    }
}

#[tokio::test]
async fn accepted_authorization_waits_for_the_callback_then_connects_with_the_token() {
    let server = math_auth_server().await;
    let mut flow = AuthFlow::start(server.transport());

    let prompt = flow.prompt().await;
    let callback = prompt.callback_url();
    prompt.elicitation.respond(ElicitResult::new(ElicitationAction::Accept));
    yield_now().await;
    assert!(!flow.task.is_finished(), "accepting the prompt does not complete the browser flow");
    reqwest::get(callback).await.expect("loopback callback responds");

    assert!(matches!(
        flow.host.recv().await,
        Some(Elicitation::Complete { server, id }) if server == "linear" && id == "oauth"
    ));
    let client = flow.finish().await.expect("the token authorizes the MCP handshake");
    assert!(client.list_tools().await.unwrap().iter().any(|tool| tool.name == "add_numbers"));
    assert!(server.received_bearer(ACCESS_TOKEN));
}

#[tokio::test]
async fn authorized_credentials_are_stored_and_reused_without_prompting() {
    let server = math_auth_server().await;
    let store = Arc::new(MemoryCredentialStore::new());
    authorize_into(&server, client_metadata(), &store).await;
    let (options, _host) = elicitation_host();

    let client = McpClient::connect("linear", server.transport(), &options.oauth_store(store.clone()))
        .await
        .expect("the stored token authorizes the MCP handshake");

    assert!(client.list_tools().await.unwrap().iter().any(|tool| tool.name == "add_numbers"));
    assert_eq!(store.load("mcp:linear").await.unwrap().unwrap()["client_id"], CLIENT_METADATA_URL);
}

#[tokio::test]
async fn signing_in_replaces_a_rejected_oauth_client() {
    let server = math_auth_server().await;
    for (settings, expected) in
        [(OAuthSettings::default(), REGISTERED_CLIENT_ID), (client_metadata(), CLIENT_METADATA_URL)]
    {
        let (gateway, mut host, store) = refresh_gateway(&server, settings, "invalid_client").await;
        assert_eq!(gateway.statuses()[0].status, McpServerStatus::NeedsOAuth);

        sign_in(&gateway, &mut host).await;
        assert_eq!(gateway.statuses()[0].status, McpServerStatus::Connected { tool_count: 2 });
        assert_eq!(store.load("mcp:linear").await.unwrap().unwrap()["client_id"], expected);
    }
}

#[tokio::test]
async fn rejected_client_during_a_tool_call_requires_sign_in() {
    let server = math_auth_server().await;
    let (gateway, mut host, store) = refresh_gateway(&server, client_metadata(), "invalid_client").await;
    sign_in(&gateway, &mut host).await;
    store
        .save("mcp:linear", expired_grant(CLIENT_METADATA_URL, "invalid_client", &server_issuer(&server)))
        .await
        .unwrap();

    let result = call(gateway.servers()[0].client(), "add_numbers", json!({"a": 1, "b": 2})).await;
    assert!(result.is_err());
    wait_until(&gateway, |gateway| gateway.statuses()[0].status == McpServerStatus::NeedsOAuth).await;
}

#[tokio::test]
async fn temporary_refresh_failures_preserve_credentials_and_allow_manual_sign_in() {
    let server = math_auth_server().await;
    let (gateway, mut host, store) = refresh_gateway(&server, client_metadata(), "temporarily_unavailable").await;
    let status = &gateway.statuses()[0];
    assert!(matches!(status.status, McpServerStatus::Failed { .. }));
    assert_eq!(
        store.load("mcp:linear").await.unwrap(),
        Some(expired_grant("old-client", "temporarily_unavailable", &server_issuer(&server)))
    );
    assert!(status.can_authenticate());
    sign_in(&gateway, &mut host).await;
}

#[tokio::test]
async fn rejected_preregistered_client_reports_a_configuration_error() {
    let server = math_auth_server().await;
    let registration = OAuthClientRegistration::PreRegistered("old-client".to_string());
    let settings = OAuthSettings { registration, callback_port: 0 };
    let (gateway, _host, _) = refresh_gateway(&server, settings, "invalid_client").await;
    assert!(
        matches!(&gateway.statuses()[0].status, McpServerStatus::Failed { error } if error.contains("configured client ID"))
    );
}

#[tokio::test]
async fn stored_credentials_for_another_client_are_ignored() {
    let server = math_auth_server().await;
    let store = Arc::new(MemoryCredentialStore::new());
    authorize_into(&server, client_metadata(), &store).await;
    let configured = OAuthSettings {
        registration: OAuthClientRegistration::PreRegistered("configured".to_string()),
        callback_port: 0,
    };
    let (options, _host) = elicitation_host();

    let error = McpClient::connect(
        "linear",
        server.transport_with(HttpAuth::OAuth(configured)),
        &options.oauth_store(store.clone()),
    )
    .await
    .expect_err("another client's token is not used");

    assert!(matches!(error, ClientError::AuthRequired { .. }), "{error}");
    assert_eq!(store.load("mcp:linear").await.unwrap().unwrap()["client_id"], CLIENT_METADATA_URL);
}

#[tokio::test]
async fn undecodable_stored_credentials_fall_back_to_authorization() {
    let server = math_auth_server().await;
    let store = Arc::new(MemoryCredentialStore::new().with_value("mcp:linear", json!("invalid")));
    let (options, _host) = elicitation_host();

    let error = McpClient::connect("linear", server.transport(), &options.oauth_store(store))
        .await
        .expect_err("undecodable credentials are not used");

    assert!(matches!(error, ClientError::AuthRequired { .. }), "{error}");
}

#[tokio::test]
async fn gateway_servers_that_demand_oauth_need_it() {
    let server = math_auth_server().await;
    let (gateway, _host) = oauth_gateway(&server);

    gateway.ready().await;

    let status = &gateway.statuses()[0];
    assert_eq!(status.status, McpServerStatus::NeedsOAuth);
    assert!(status.can_authenticate());
    assert!(gateway.servers().is_empty());
}

#[tokio::test]
async fn gateway_servers_that_demand_oauth_fail_without_url_elicitation() {
    let server = math_auth_server().await;
    let (events, _host) = mpsc::channel(1);
    let options = ClientOptions::default().elicitation(ElicitationSink::new(
        events,
        ElicitationCapability::new().with_form(FormElicitationCapability::new()),
    ));
    let gateway = McpGateway::new(vec![server.spec("linear")], &options);

    gateway.ready().await;
    let status = &gateway.statuses()[0];
    assert!(matches!(status.status, McpServerStatus::Failed { .. }));
    assert!(!status.can_authenticate());
}

#[tokio::test]
async fn gateway_authentication_reconnects_the_server_once_authorized() {
    let server = math_auth_server().await;
    let (gateway, mut host) = oauth_gateway(&server);
    gateway.ready().await;

    let authentication = authenticate(&gateway, "linear");
    let prompt = next_prompt(&mut host).await;
    let callback = prompt.callback_url();
    prompt.elicitation.respond(ElicitResult::new(ElicitationAction::Accept));
    reqwest::get(callback).await.expect("loopback callback responds");

    authentication.await.unwrap().expect("authentication succeeds");
    assert_eq!(gateway.statuses()[0].status, McpServerStatus::Connected { tool_count: 2 });
    assert!(gateway.statuses()[0].can_authenticate());
    assert!(gateway.servers()[0].tools().iter().any(|tool| tool.name == "add_numbers"));
    assert!(matches!(host.recv().await, Some(Elicitation::Complete { server, .. }) if server == "linear"));
}

#[tokio::test]
async fn a_grant_revoked_after_connecting_needs_oauth_again() {
    let server = math_auth_server().await;
    let (gateway, mut host) = oauth_gateway(&server);
    gateway.ready().await;
    sign_in(&gateway, &mut host).await;

    server.revoke_tokens();
    let rejected = call(gateway.servers()[0].client(), "add_numbers", json!({"a": 1, "b": 2})).await;
    wait_until(&gateway, |gateway| gateway.statuses()[0].status == McpServerStatus::NeedsOAuth).await;

    assert!(rejected.is_err());
    assert!(gateway.statuses()[0].can_authenticate());
    assert!(gateway.servers().is_empty());
}

#[tokio::test]
async fn signing_in_again_after_a_revoked_grant_reconnects_the_server() {
    let server = math_auth_server().await;
    let (gateway, mut host) = oauth_gateway(&server);
    gateway.ready().await;
    sign_in(&gateway, &mut host).await;
    server.revoke_tokens();
    let _rejected = call(gateway.servers()[0].client(), "add_numbers", json!({"a": 1, "b": 2})).await;
    wait_until(&gateway, |gateway| gateway.statuses()[0].status == McpServerStatus::NeedsOAuth).await;

    sign_in(&gateway, &mut host).await;
    let result = call(gateway.servers()[0].client(), "add_numbers", json!({"a": 1, "b": 2})).await;

    assert_eq!(result.unwrap().structured_content, Some(json!({"sum": 3})));
}

#[tokio::test]
async fn gateway_authentication_requests_only_the_challenged_scope() {
    let server = math_auth_server().await;
    let (gateway, mut host) = oauth_gateway(&server);
    gateway.ready().await;

    let _authentication = authenticate(&gateway, "linear");
    let prompt = next_prompt(&mut host).await;

    assert_eq!(prompt.query("scope"), CHALLENGED_SCOPE);
}

#[tokio::test]
async fn gateway_authentication_reports_a_declined_authorization_and_allows_a_retry() {
    let server = math_auth_server().await;
    let (gateway, mut host) = oauth_gateway(&server);
    gateway.ready().await;

    let authentication = authenticate(&gateway, "linear");
    wait_until(&gateway, |gateway| gateway.statuses()[0].status == McpServerStatus::Authenticating).await;
    next_prompt(&mut host).await.elicitation.respond(ElicitResult::new(ElicitationAction::Decline));

    let declined = authentication.await.unwrap();
    assert!(
        matches!(declined, Err(GatewayError::Client(ClientError::Auth { server, source: OAuthError::UserCancelled })) if server == "linear")
    );
    let status = gateway.statuses().remove(0);
    assert!(matches!(status.status, McpServerStatus::Failed { .. }));
    assert!(status.can_authenticate());
    let retry = authenticate(&gateway, "linear");
    drop(next_prompt(&mut host).await);
    assert!(matches!(
        retry.await.unwrap(),
        Err(GatewayError::Client(ClientError::Auth { source: OAuthError::UserCancelled, .. }))
    ));
}

#[tokio::test]
async fn authenticating_again_cancels_the_pending_authentication() {
    let server = math_auth_server().await;
    let (gateway, mut host) = oauth_gateway(&server);
    gateway.ready().await;
    let authentication = authenticate(&gateway, "linear");
    let _prompt = next_prompt(&mut host).await;

    let _again = authenticate(&gateway, "linear");

    let cancelled = authentication.await.unwrap();
    assert!(
        matches!(cancelled, Err(GatewayError::Client(ClientError::Auth { server, source: OAuthError::UserCancelled })) if server == "linear")
    );
}

#[tokio::test]
async fn shutting_down_abandons_a_pending_authentication() {
    let server = math_auth_server().await;
    let (gateway, mut host) = oauth_gateway(&server);
    gateway.ready().await;
    let authentication = authenticate(&gateway, "linear");
    let _prompt = next_prompt(&mut host).await;

    gateway.shutdown().await;

    assert!(matches!(authentication.await.unwrap(), Err(GatewayError::Closed)));
}

#[tokio::test]
async fn a_configured_callback_port_that_is_taken_fails_authorization() {
    let server = math_auth_server().await;
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let oauth = OAuthSettings { callback_port: taken.local_addr().unwrap().port(), ..client_metadata() };
    let (options, _host) = elicitation_host();

    let error = McpClient::authorize("linear", server.transport_with(HttpAuth::OAuth(oauth)), &options, None)
        .await
        .expect_err("the callback port is in use");

    assert!(matches!(
        error,
        ClientError::Auth { source: OAuthError::Io(error), .. } if error.kind() == std::io::ErrorKind::AddrInUse
    ));
}

struct AuthFlow {
    task: JoinHandle<Result<McpClient, ClientError>>,
    host: mpsc::Receiver<Elicitation>,
}

impl AuthFlow {
    fn start(transport: Transport) -> Self {
        let (options, host) = elicitation_host();
        let task = tokio::spawn(async move { McpClient::authorize("linear", transport, &options, None).await });
        Self { task, host }
    }

    async fn prompt(&mut self) -> OAuthPrompt {
        next_prompt(&mut self.host).await
    }

    async fn finish(self) -> Result<McpClient, ClientError> {
        self.task.await.unwrap()
    }
}

async fn refresh_gateway(
    server: &FakeAuthServer,
    settings: OAuthSettings,
    error: &str,
) -> (McpGateway, mpsc::Receiver<Elicitation>, Arc<MemoryCredentialStore>) {
    let store = Arc::new(
        MemoryCredentialStore::new()
            .with_value("mcp:linear", expired_grant("old-client", error, &server_issuer(server))),
    );
    let (options, host) = elicitation_host();
    let mut spec = server.spec("linear");
    spec.transport = server.transport_with(HttpAuth::OAuth(settings));
    let gateway = McpGateway::new(vec![spec], &options.oauth_store(store.clone()));
    gateway.ready().await;
    (gateway, host, store)
}

fn expired_grant(client_id: &str, refresh_error: &str, issuer: &str) -> serde_json::Value {
    json!({
        "client_id": client_id, "issuer": issuer, "token_received_at": 0,
        "token_response": {"access_token": "expired", "token_type": "Bearer", "expires_in": 1, "refresh_token": refresh_error},
    })
}

fn server_issuer(server: &FakeAuthServer) -> String {
    let Transport::Http { url, .. } = server.transport() else { unreachable!() };
    url.strip_suffix("/mcp").expect("fake auth server URL ends with /mcp").to_string()
}

async fn authorize_into(server: &FakeAuthServer, oauth: OAuthSettings, store: &Arc<MemoryCredentialStore>) {
    let (options, mut host) = elicitation_host();
    let options = options.oauth_store(store.clone());
    let transport = server.transport_with(HttpAuth::OAuth(oauth));
    let authorization = tokio::spawn(async move { McpClient::authorize("linear", transport, &options, None).await });
    next_prompt(&mut host).await.approve().await;
    authorization.await.unwrap().expect("authorization succeeds");
}

fn oauth_gateway(server: &FakeAuthServer) -> (McpGateway, mpsc::Receiver<Elicitation>) {
    let (options, host) = elicitation_host();
    (McpGateway::new(vec![server.spec("linear")], &options), host)
}

async fn sign_in(gateway: &McpGateway, host: &mut mpsc::Receiver<Elicitation>) {
    let authentication = authenticate(gateway, "linear");
    next_prompt(host).await.approve().await;
    authentication.await.unwrap().expect("authentication succeeds");
    assert!(matches!(host.recv().await, Some(Elicitation::Complete { .. })));
}

fn authenticate(gateway: &McpGateway, server: &str) -> JoinHandle<Result<(), GatewayError>> {
    let (gateway, server) = (gateway.clone(), server.to_string());
    tokio::spawn(async move { gateway.authenticate(&server).await })
}

async fn next_prompt(host: &mut mpsc::Receiver<Elicitation>) -> OAuthPrompt {
    let prompt = OAuthPrompt::receive(host).await;
    assert_eq!(prompt.elicitation.server, "linear");
    prompt
}

async fn math_auth_server() -> FakeAuthServer {
    FakeAuthServer::start(FakeMcpServer::math()).await
}
