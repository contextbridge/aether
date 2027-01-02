use crate::LlmError;
use crate::catalog::Provider;
use aether_auth::{OAuthCredential, OAuthCredentialStorage, OAuthError, authorize_in_browser, oauth_http_client};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use oauth2::basic::BasicClient;
use oauth2::url::Url;
use oauth2::{AuthUrl, AuthorizationCode, ClientId, CsrfToken, PkceCodeChallenge, RedirectUrl, Scope, TokenUrl};
use reqwest::header::{HeaderMap, HeaderValue};

const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const AUTHORIZE_URL: &str = "https://auth.openai.com/oauth/authorize";
const TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
const REDIRECT_URI: &str = "http://localhost:1455/auth/callback";
const SCOPES: [&str; 4] = ["openid", "profile", "email", "offline_access"];

pub(super) async fn login(store: &dyn OAuthCredentialStorage) -> Result<(), LlmError> {
    let oauth_client = BasicClient::new(ClientId::new(CLIENT_ID.to_string()))
        .set_auth_uri(AuthUrl::new(AUTHORIZE_URL.to_string()).expect("hardcoded Codex authorize URL is valid"))
        .set_token_uri(TokenUrl::new(TOKEN_URL.to_string()).expect("hardcoded Codex token URL is valid"))
        .set_redirect_uri(RedirectUrl::new(REDIRECT_URI.to_string()).expect("hardcoded Codex redirect URI is valid"));

    let (pkce_challenge, pkce_verifier) = PkceCodeChallenge::new_random_sha256();
    let (auth_url, state) = oauth_client
        .authorize_url(CsrfToken::new_random)
        .add_scopes(SCOPES.map(|scope| Scope::new(scope.to_string())))
        .set_pkce_challenge(pkce_challenge)
        .add_extra_param("id_token_add_organizations", "true")
        .add_extra_param("codex_cli_simplified_flow", "true")
        .add_extra_param("originator", "codex_cli_rs")
        .url();

    let callback_url = authorize_in_browser(auth_url.as_str(), 1455).await?;
    let callback = Url::parse(&callback_url)
        .map_err(|error| OAuthError::InvalidCallback(format!("Invalid callback URL: {error}")))?;
    let param = |name: &str| callback.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned());
    if param("state").as_deref() != Some(state.secret().as_str()) {
        return Err(OAuthError::StateMismatch.into());
    }
    let code =
        param("code").ok_or_else(|| OAuthError::InvalidCallback("No authorization code in callback".to_string()))?;

    let http_client = oauth_http_client()?;

    let token_response = oauth_client
        .exchange_code(AuthorizationCode::new(code))
        .set_pkce_verifier(pkce_verifier)
        .request_async(&http_client)
        .await
        .map_err(|e| OAuthError::TokenExchange(e.to_string()))?;

    let credential = OAuthCredential::from_token_response(CLIENT_ID.to_string(), &token_response);
    store.save_credential(Provider::Codex.oauth_provider_id().expect("Codex is OAuth"), credential).await?;

    Ok(())
}

pub(super) async fn refresh(credential: OAuthCredential) -> Result<OAuthCredential, OAuthError> {
    credential.refresh(&TokenUrl::new(TOKEN_URL.into()).expect("valid Codex token endpoint")).await
}

pub(super) fn add_headers(headers: &mut HeaderMap, token: &str, session: Option<&str>) -> Result<(), LlmError> {
    let account = extract_account_id(token)?;
    headers.insert("chatgpt-account-id", HeaderValue::from_str(&account)?);
    headers.insert("originator", HeaderValue::from_static("codex_cli_rs"));
    headers.insert("version", HeaderValue::from_static("0.177.1"));
    if let Some(key) = session {
        headers.insert("session-id", HeaderValue::from_str(key)?);
    }
    Ok(())
}

fn extract_account_id(access_token: &str) -> Result<String, LlmError> {
    let parts: Vec<&str> = access_token.split('.').collect();
    if parts.len() != 3 {
        return Err(LlmError::InvalidJwt("expected 3 dot-separated parts".to_string()));
    }

    let decoded =
        URL_SAFE_NO_PAD.decode(parts[1]).map_err(|e| LlmError::InvalidJwt(format!("failed to decode payload: {e}")))?;

    let payload: serde_json::Value =
        serde_json::from_slice(&decoded).map_err(|e| LlmError::InvalidJwt(format!("failed to parse payload: {e}")))?;

    let account_id = payload
        .get("https://api.openai.com/auth")
        .and_then(|auth| auth.get("chatgpt_account_id"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| LlmError::InvalidJwt("missing chatgpt_account_id in token".to_string()))?;

    Ok(account_id.to_string())
}
