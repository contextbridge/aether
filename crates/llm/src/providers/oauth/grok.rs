use aether_auth::{OAuthCredential, OAuthCredentialStorage, OAuthError, oauth_http_client};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use oauth2::{AsyncHttpClient, HttpResponse, http, url};
use serde::Deserialize;
use serde_json::Value;
use std::time::Duration;
use tokio::time::sleep;

const CLIENT_ID: &str = "b1a00492-073a-47ea-816f-4c329264a828";
const ISSUER: &str = "https://auth.x.ai/oauth2";
const SCOPE: &str = "openid profile email offline_access grok-cli:access api:access";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

pub(super) async fn login(store: &dyn OAuthCredentialStorage) -> Result<(), crate::LlmError> {
    device_flow(store, &oauth_http_client()?, |uri| {
        if uri.starts_with("https://") {
            let _ = aether_auth::open_browser(uri);
        }
    })
    .await
    .map_err(Into::into)
}

pub(super) async fn refresh(credential: OAuthCredential) -> Result<OAuthCredential, OAuthError> {
    refresh_with(&oauth_http_client()?, credential).await
}

pub async fn refresh_with(
    client: &impl for<'c> AsyncHttpClient<'c>,
    credential: OAuthCredential,
) -> Result<OAuthCredential, OAuthError> {
    let previous = credential
        .refresh_token
        .filter(|s| !s.is_empty())
        .ok_or_else(|| OAuthError::NoCredentials("Missing Grok refresh token. Re-run OAuth login.".into()))?;
    let response = post(client, "token", &[("grant_type", "refresh_token"), ("refresh_token", &previous)]).await?;
    grant(&response, Some(previous))
}

pub async fn device_flow(
    store: &dyn OAuthCredentialStorage,
    client: &impl for<'c> AsyncHttpClient<'c>,
    open: impl FnOnce(&str),
) -> Result<(), OAuthError> {
    let response = post(client, "device/code", &[("scope", SCOPE), ("referrer", "aether")]).await?;
    let device: DeviceAuthorization = decode(&response)?;
    let deadline = sleep(Duration::from_secs(device.expires_in.filter(|&n| n > 0).unwrap_or(300)));
    tokio::pin!(deadline);
    eprintln!("Open {} on any device and enter code: {}", device.verification_uri, device.user_code);
    open(device.verification_uri_complete.as_deref().unwrap_or(&device.verification_uri));

    let mut delay = device.interval.filter(|&n| n > 0).unwrap_or(5).saturating_add(3);
    let fields = [("grant_type", DEVICE_GRANT), ("device_code", device.device_code.as_str())];
    loop {
        let response = tokio::select! {
            biased;
            () = &mut deadline => return Err(OAuthError::TokenExchange("Grok device authorization timed out. Re-run OAuth login.".into())),
            result = async {
                sleep(Duration::from_secs(delay)).await;
                post(client, "token", &fields).await
            } => result?,
        };
        if response.status().is_success() {
            let provider = crate::catalog::Provider::GrokBuild.oauth_provider_id().expect("Grok Build is OAuth");
            return store.save_credential(provider, grant(&response, None)?).await;
        }
        let error = GrantError::from_response(&response);
        match error.error.as_deref() {
            Some("authorization_pending") => {}
            Some("slow_down") => delay = delay.saturating_add(5),
            Some("access_denied" | "authorization_denied") => return Err(OAuthError::UserCancelled),
            Some("expired_token") => {
                return Err(OAuthError::TokenExchange("Grok device code expired. Re-run OAuth login.".into()));
            }
            _ => return Err(error.into_error(response.status())),
        }
    }
}

#[derive(Deserialize)]
struct DeviceAuthorization {
    device_code: String,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: Option<String>,
    expires_in: Option<u64>,
    interval: Option<u64>,
}

#[derive(Deserialize)]
struct Grant {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
}

async fn post(
    client: &impl for<'c> AsyncHttpClient<'c>,
    path: &str,
    fields: &[(&str, &str)],
) -> Result<HttpResponse, OAuthError> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", CLIENT_ID)
        .extend_pairs(fields)
        .finish();
    let request = http::Request::post(format!("{ISSUER}/{path}"))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .header("User-Agent", concat!("aether/", env!("CARGO_PKG_VERSION")))
        .body(body.into_bytes())
        .map_err(|e| OAuthError::TokenExchange(e.to_string()))?;
    client.call(request).await.map_err(|e| OAuthError::TokenExchange(e.to_string()))
}

#[derive(Default, Deserialize)]
struct GrantError {
    error: Option<String>,
    error_description: Option<String>,
}

impl GrantError {
    fn from_response(response: &HttpResponse) -> Self {
        serde_json::from_slice(response.body()).unwrap_or_default()
    }

    fn into_error(self, status: http::StatusCode) -> OAuthError {
        let detail = self.error_description.or(self.error).unwrap_or_else(|| "unknown error".into());
        OAuthError::TokenExchange(format!("Grok OAuth request failed ({status}): {detail}"))
    }
}

fn decode<T: serde::de::DeserializeOwned>(response: &HttpResponse) -> Result<T, OAuthError> {
    if !response.status().is_success() {
        return Err(GrantError::from_response(response).into_error(response.status()));
    }
    serde_json::from_slice(response.body())
        .map_err(|e| OAuthError::TokenExchange(format!("Invalid Grok response: {e}")))
}

fn grant(response: &HttpResponse, previous: Option<String>) -> Result<OAuthCredential, OAuthError> {
    let Grant { access_token, refresh_token, expires_in } = decode(response)?;
    let refresh = refresh_token
        .or(previous)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| OAuthError::TokenExchange("Grok token response is missing refresh_token".into()))?;
    if access_token.is_empty() {
        return Err(OAuthError::TokenExchange("Grok token response is missing access_token".into()));
    }
    let now = chrono::Utc::now().timestamp_millis().cast_unsigned();
    let expiry = expires_in
        .filter(|&n| n > 0)
        .map(|seconds| now.saturating_add(seconds.saturating_mul(1000)))
        .or_else(|| {
            let payload = URL_SAFE_NO_PAD.decode(access_token.split('.').nth(1)?).ok()?;
            let claims: Value = serde_json::from_slice(&payload).ok()?;
            claims["exp"].as_u64().filter(|&n| n > 0)?.checked_mul(1000)
        })
        .unwrap_or(now + 3_600_000);
    Ok(OAuthCredential::new(CLIENT_ID, access_token).refresh_token(refresh).expires_at(expiry))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_auth::MemoryCredentialStore;
    use serde_json::json;
    use std::cell::RefCell;
    use tokio::time::Instant;

    fn issuer(tokens: impl IntoIterator<Item = Value>) -> impl for<'c> AsyncHttpClient<'c> {
        let tokens = RefCell::new(tokens.into_iter());
        move |request: oauth2::HttpRequest| {
            let form: std::collections::HashMap<_, _> = url::form_urlencoded::parse(request.body()).collect();
            assert_eq!(form["client_id"], CLIENT_ID);
            if request.uri().path() == "/oauth2/device/code" {
                assert_eq!(form["referrer"], "aether");
                assert_eq!(form["scope"], SCOPE);
            } else if form["grant_type"] == DEVICE_GRANT {
                assert_eq!(form["device_code"], "d");
            } else {
                assert_eq!(form["grant_type"], "refresh_token");
                assert_eq!(form["refresh_token"], "old");
            }
            let body = match request.uri().path() {
                "/oauth2/device/code" => json!({"device_code":"d", "user_code":"ABCD", "interval":2,
                    "verification_uri":"https://login", "verification_uri_complete":"https://login/ABCD"}),
                "/oauth2/token" => tokens.borrow_mut().next().unwrap(),
                path => panic!("unexpected path: {path}"),
            };
            let status = if body.get("error").is_some() { 400 } else { 200 };
            std::future::ready(http::Response::builder().status(status).body(body.to_string().into_bytes()))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn polls_with_safety_delay_and_backoff() {
        let client = issuer([
            json!({"error":"authorization_pending"}),
            json!({"error":"slow_down"}),
            json!({"access_token":"opaque", "refresh_token":"refresh"}),
        ]);
        let start = Instant::now();
        let now = || chrono::Utc::now().timestamp_millis().cast_unsigned() + 3_600_000;
        let earliest = now();
        let store = MemoryCredentialStore::new();
        device_flow(&store, &client, |uri| assert_eq!(uri, "https://login/ABCD")).await.unwrap();
        let token = store.load_credential("grok-build").await.unwrap().unwrap();
        assert_eq!(token.access_token, "opaque");
        assert_eq!(token.refresh_token.as_deref(), Some("refresh"));
        assert_eq!(start.elapsed(), Duration::from_secs(5 + 5 + 10));
        assert!((earliest..=now()).contains(&token.expires_at.unwrap()));
    }

    #[tokio::test(start_paused = true)]
    async fn stops_at_deadline_or_terminal_error() {
        let original = OAuthCredential::new(CLIENT_ID, "existing");
        let store = MemoryCredentialStore::new().with_credential("grok-build", original.clone());
        let pending = issuer(std::iter::repeat_n(json!({"error":"authorization_pending"}), 59));
        let start = Instant::now();
        assert!(device_flow(&store, &pending, |_| {}).await.unwrap_err().to_string().contains("timed out"));
        assert_eq!(start.elapsed(), Duration::from_secs(300));
        for (body, message) in [
            (json!({"error":"access_denied"}), "cancelled"),
            (json!({"error":"authorization_denied"}), "cancelled"),
            (json!({"error":"expired_token"}), "expired"),
            (json!({"access_token":"new"}), "missing refresh_token"),
        ] {
            let error = device_flow(&store, &issuer([body]), |_| {}).await.unwrap_err();
            assert!(error.to_string().contains(message));
            assert_eq!(store.load_credential("grok-build").await.unwrap().as_ref(), Some(&original));
        }
    }

    #[tokio::test]
    async fn refresh_handles_rotation_and_jwt_expiry() {
        let payload = URL_SAFE_NO_PAD.encode(r#"{"exp":4102444800}"#);
        for rotated in [None, Some("new")] {
            let client = issuer([json!({"access_token":format!("h.{payload}.s"), "refresh_token":rotated})]);
            let old = OAuthCredential::new(CLIENT_ID, "expired").refresh_token("old");
            let token = refresh_with(&client, old).await.unwrap();
            assert_eq!(token.refresh_token.as_deref(), rotated.or(Some("old")));
            assert_eq!(token.expires_at, Some(4_102_444_800_000));
        }
    }
}
