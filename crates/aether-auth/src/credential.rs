use async_trait::async_trait;
use oauth2::basic::BasicClient;
use oauth2::http;
use oauth2::{AsyncHttpClient, ClientId, HttpClientError, HttpRequest, RefreshToken, TokenResponse, TokenUrl};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

use crate::OAuthError;

const TOKEN_EXPIRY_GRACE_PERIOD: Duration = Duration::from_mins(1);

/// Credential for a non-MCP OAuth provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthCredential {
    pub client_id: String,
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Unix timestamp in milliseconds when the token expires.
    pub expires_at: Option<u64>,
}

impl OAuthCredential {
    pub fn new(client_id: impl Into<String>, access_token: impl Into<String>) -> Self {
        Self { client_id: client_id.into(), access_token: access_token.into(), refresh_token: None, expires_at: None }
    }

    pub fn refresh_token(mut self, refresh_token: impl Into<String>) -> Self {
        self.refresh_token = Some(refresh_token.into());
        self
    }

    pub fn expires_at(mut self, expires_at: u64) -> Self {
        self.expires_at = Some(expires_at);
        self
    }

    /// Build an `OAuthCredential` from an `OAuth2` token response.
    pub fn from_token_response<T: TokenResponse>(client_id: String, token_response: &T) -> Self {
        Self {
            client_id,
            access_token: token_response.access_token().secret().clone(),
            refresh_token: token_response.refresh_token().map(|token| token.secret().clone()),
            expires_at: expires_at_from_duration(token_response.expires_in()),
        }
    }

    /// Whether the access token is expired or expiring within the refresh skew.
    pub fn needs_refresh(&self) -> bool {
        self.expires_at.is_some_and(|at| {
            current_unix_time_millis() >= at.saturating_sub(duration_millis(TOKEN_EXPIRY_GRACE_PERIOD))
        })
    }

    /// Time remaining before the access token expires, if known and still in the future.
    pub fn expires_in(&self) -> Option<Duration> {
        self.expires_at.and_then(|expires_at| {
            let now = current_unix_time_millis();
            (expires_at > now).then(|| Duration::from_millis(expires_at - now))
        })
    }

    /// Exchange the refresh token for a new access token.
    ///
    /// Preserves the existing refresh token if the response doesn't include a rotated one.
    /// Returns `NoCredentials` if the credential has no refresh token to exchange.
    pub async fn refresh(self, token_url: &TokenUrl) -> Result<Self, OAuthError> {
        self.refresh_with(token_url, &oauth_http_client()?).await
    }

    pub async fn refresh_with(
        self,
        token_url: &TokenUrl,
        client: &impl for<'c> AsyncHttpClient<'c>,
    ) -> Result<Self, OAuthError> {
        let old_refresh_token = self.refresh_token.ok_or_else(|| {
            OAuthError::NoCredentials(
                "OAuth credential expired and no refresh token is available. Re-run OAuth login.".to_string(),
            )
        })?;

        let oauth_client = BasicClient::new(ClientId::new(self.client_id.clone())).set_token_uri(token_url.clone());
        let token_response = oauth_client
            .exchange_refresh_token(&RefreshToken::new(old_refresh_token.clone()))
            .request_async(client)
            .await
            .map_err(|e| OAuthError::TokenExchange(e.to_string()))?;

        let mut refreshed = Self::from_token_response(self.client_id, &token_response);
        if refreshed.refresh_token.is_none() {
            refreshed.refresh_token = Some(old_refresh_token);
        }
        Ok(refreshed)
    }
}

/// Storage for namespaced, opaque OAuth JSON values.
#[async_trait]
pub trait OAuthCredentialStorage: Send + Sync {
    async fn load(&self, key: &str) -> Result<Option<Value>, OAuthError>;

    async fn save(&self, key: &str, value: Value) -> Result<(), OAuthError>;

    async fn delete(&self, key: &str) -> Result<(), OAuthError>;

    fn contains(&self, key: &str) -> bool;

    async fn load_credential(&self, key: &str) -> Result<Option<OAuthCredential>, OAuthError> {
        self.load(key)
            .await?
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| OAuthError::CredentialStore(format!("invalid credential: {error}")))
    }

    async fn save_credential(&self, key: &str, credential: OAuthCredential) -> Result<(), OAuthError> {
        let value = serde_json::to_value(credential)
            .map_err(|error| OAuthError::CredentialStore(format!("failed to serialize credential: {error}")))?;
        self.save(key, value).await
    }
}

/// Build an `OAuth2` HTTP client that never follows redirects.
pub fn oauth_http_client()
-> Result<impl for<'c> AsyncHttpClient<'c, Error = HttpClientError<reqwest::Error>, Future: Send>, OAuthError> {
    let client = reqwest::Client::builder()
        .redirect(Policy::none())
        .build()
        .map_err(|e| OAuthError::TokenExchange(format!("failed to build HTTP client: {e}")))?;

    Ok(move |request: HttpRequest| {
        let client = client.clone();
        async move {
            let response = client.execute(request.try_into().map_err(Box::new)?).await.map_err(Box::new)?;
            let mut builder = http::Response::builder().status(response.status()).version(response.version());
            for (name, value) in response.headers() {
                builder = builder.header(name, value);
            }
            builder.body(response.bytes().await.map_err(Box::new)?.to_vec()).map_err(HttpClientError::Http)
        }
    })
}

fn expires_at_from_duration(duration: Option<Duration>) -> Option<u64> {
    duration.map(|duration| current_unix_time_millis().saturating_add(duration_millis(duration)))
}

fn current_unix_time_millis() -> u64 {
    u64::try_from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis())
        .unwrap_or(u64::MAX)
}

fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
pub(crate) async fn assert_storage_contract(store: &dyn OAuthCredentialStorage) {
    let credential = OAuthCredential::new("client", "v1").refresh_token("refresh").expires_at(1234);
    let rotated = OAuthCredential::new("client", "v2");
    let other = OAuthCredential::new("other-client", "other");
    let secret = serde_json::json!({"client_id": "c", "granted_scopes": ["read"]});

    assert_eq!(store.load_credential("server").await.unwrap(), None);
    assert!(!store.contains("server"));

    store.save_credential("server", credential.clone()).await.unwrap();
    store.save_credential("other", other.clone()).await.unwrap();
    store.save("mcp:secret", secret.clone()).await.unwrap();
    assert_eq!(store.load_credential("server").await.unwrap(), Some(credential));
    assert!(store.contains("server"));

    store.save_credential("server", rotated.clone()).await.unwrap();
    assert_eq!(store.load_credential("server").await.unwrap(), Some(rotated));
    assert_eq!(store.load_credential("other").await.unwrap(), Some(other.clone()));
    assert_eq!(store.load("mcp:secret").await.unwrap(), Some(secret));

    store.delete("server").await.unwrap();
    store.delete("never-saved").await.unwrap();
    assert_eq!(store.load_credential("server").await.unwrap(), None);
    assert!(!store.contains("server"));
    assert_eq!(store.load_credential("other").await.unwrap(), Some(other));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn standard_refresh_exchanges_the_saved_grant_and_keeps_or_rotates_it() {
        let url = TokenUrl::new("https://issuer.test/token".into()).unwrap();
        for rotated in [None, Some("new")] {
            let issuer = |request: HttpRequest| {
                assert_eq!(request.method(), http::Method::POST);
                assert_eq!(request.uri(), "https://issuer.test/token");
                let form: std::collections::HashMap<_, _> = url::form_urlencoded::parse(request.body()).collect();
                assert_eq!(form["client_id"], "client");
                assert_eq!(form["grant_type"], "refresh_token");
                assert_eq!(form["refresh_token"], "old");
                let mut grant = serde_json::json!({"access_token":"fresh", "token_type":"Bearer", "expires_in":3600});
                if let Some(token) = rotated {
                    grant["refresh_token"] = token.into();
                }
                std::future::ready(http::Response::builder().body(grant.to_string().into_bytes()))
            };
            let old = OAuthCredential::new("client", "expired").refresh_token("old");
            let saved = old.refresh_with(&url, &issuer).await.unwrap();
            assert_eq!(saved.access_token, "fresh");
            assert_eq!(saved.refresh_token.as_deref(), rotated.or(Some("old")));
            assert!(!saved.needs_refresh());
        }
    }

    #[test]
    fn needs_refresh_is_false_when_no_expiry() {
        assert!(!build_credential(None).needs_refresh());
    }

    #[test]
    fn needs_refresh_is_false_when_far_in_future() {
        assert!(!build_credential(Some(u64::MAX)).needs_refresh());
    }

    #[test]
    fn needs_refresh_is_true_when_past() {
        assert!(build_credential(Some(0)).needs_refresh());
    }

    #[test]
    fn needs_refresh_is_true_when_within_skew() {
        let cred = build_credential(expires_at_from_duration(Some(Duration::from_millis(59_999))));
        assert!(cred.needs_refresh());
    }

    #[test]
    fn expires_in_is_none_when_no_expiry() {
        assert!(build_credential(None).expires_in().is_none());
    }

    #[test]
    fn expires_in_is_none_when_already_past() {
        assert!(build_credential(Some(0)).expires_in().is_none());
    }

    #[test]
    fn expires_in_returns_remaining_duration_when_future() {
        let cred = build_credential(expires_at_from_duration(Some(Duration::from_hours(1))));
        let remaining = cred.expires_in().expect("expires_in should be Some for future expiry");
        assert!(remaining > Duration::from_mins(58));
        assert!(remaining <= Duration::from_hours(1));
    }

    fn build_credential(expires_at: Option<u64>) -> OAuthCredential {
        OAuthCredential { expires_at, ..OAuthCredential::new("client", "access") }
    }
}
