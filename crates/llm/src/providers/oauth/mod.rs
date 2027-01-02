use aether_auth::{OAuthCredentialStorage, OAuthSession};
use futures::TryStreamExt;
use reqwest::header::HeaderMap;
use std::sync::Arc;

use super::generic::{ProviderConfig, api_headers};
use crate::catalog::Provider;
use crate::{LlmError, LlmResponseStream, ProviderAuthMode, ProviderErrorKind, Result};

#[cfg(feature = "codex")]
mod codex;
#[cfg(feature = "grok")]
pub mod grok;
#[cfg(test)]
mod tests;

pub async fn login(provider: Provider, store: &dyn OAuthCredentialStorage) -> Result<()> {
    match provider {
        #[cfg(feature = "codex")]
        Provider::Codex => codex::login(store).await,
        #[cfg(feature = "grok")]
        Provider::GrokBuild => grok::login(store).await,
        _ => Err(unsupported(provider)),
    }
}

pub(super) async fn headers(
    config: &ProviderConfig,
    session: &OAuthSession,
    affinity: Option<&str>,
) -> Result<HeaderMap> {
    #[cfg(not(feature = "codex"))]
    let _ = affinity;
    match config.provider {
        #[cfg(feature = "codex")]
        Provider::Codex => {
            let token = session.access_token(codex::refresh).await?;
            let mut headers = api_headers(&config.api, &token, ProviderAuthMode::Default)?;
            codex::add_headers(&mut headers, &token, affinity)?;
            Ok(headers)
        }
        #[cfg(feature = "grok")]
        Provider::GrokBuild => {
            let token = session.access_token(grok::refresh).await?;
            api_headers(&config.api, &token, ProviderAuthMode::Default)
        }
        provider => Err(unsupported(provider)),
    }
}

pub(super) fn invalidate_on_auth_failure(stream: LlmResponseStream, session: Arc<OAuthSession>) -> LlmResponseStream {
    Box::pin(stream.or_else(move |error| {
        let session = Arc::clone(&session);
        async move {
            if error.provider().is_some_and(|e| e.kind == ProviderErrorKind::Authentication) {
                session.clear().await;
            }
            Err(error)
        }
    }))
}

fn unsupported(provider: Provider) -> LlmError {
    LlmError::InvalidArgument(format!("Unsupported OAuth provider: {provider}"))
}
