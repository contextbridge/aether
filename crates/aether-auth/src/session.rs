use std::sync::Arc;
use tokio::sync::Mutex;

use crate::{OAuthCredential, OAuthCredentialStorage, OAuthError};

pub struct OAuthSession {
    store: Arc<dyn OAuthCredentialStorage>,
    key: &'static str,
    display_name: &'static str,
    cached: Mutex<Option<OAuthCredential>>,
}

impl OAuthSession {
    pub fn new(store: Arc<dyn OAuthCredentialStorage>, key: &'static str, display_name: &'static str) -> Self {
        Self { store, key, display_name, cached: Mutex::new(None) }
    }

    pub async fn access_token<T>(&self, refresh: impl FnOnce(OAuthCredential) -> T) -> Result<String, OAuthError>
    where
        T: Future<Output = Result<OAuthCredential, OAuthError>>,
    {
        let mut cached = self.cached.lock().await;
        if let Some(current) = cached.as_ref().filter(|c| !c.needs_refresh()) {
            return Ok(current.access_token.clone());
        }
        let mut credential = self.store.load_credential(self.key).await?.ok_or_else(|| {
            OAuthError::NoCredentials(format!(
                "No {} OAuth credentials found. Select a {} model in Aether to sign in.",
                self.display_name, self.key
            ))
        })?;
        if credential.needs_refresh() {
            credential = refresh(credential).await?;
            self.store.save_credential(self.key, credential.clone()).await?;
        }
        let token = credential.access_token.clone();
        *cached = Some(credential);
        Ok(token)
    }

    pub async fn clear(&self) {
        *self.cached.lock().await = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemoryCredentialStore;

    #[tokio::test]
    async fn concurrent_requests_share_rotation_until_logout() {
        let expired = OAuthCredential::new("client", "old").refresh_token("once").expires_at(0);
        let store = Arc::new(MemoryCredentialStore::new().with_credential("provider", expired));
        let session = OAuthSession::new(store.clone(), "provider", "Provider");
        let grant = Mutex::new(Some("once"));
        let grant = &grant;
        let refresh = |credential: OAuthCredential| async move {
            tokio::task::yield_now().await;
            assert_eq!(credential.refresh_token.as_deref(), grant.lock().await.take());
            Ok(OAuthCredential::new("client", "new").refresh_token("rotated"))
        };
        let (first, second) = tokio::join!(session.access_token(refresh), session.access_token(refresh));
        assert_eq!(first.unwrap(), "new");
        assert_eq!(second.unwrap(), "new");
        let saved = store.load_credential("provider").await.unwrap().unwrap();
        assert_eq!(saved.refresh_token.as_deref(), Some("rotated"));
        store.delete("provider").await.unwrap();
        session.clear().await;
        assert!(matches!(session.access_token(refresh).await, Err(OAuthError::NoCredentials(_))));
    }

    #[tokio::test]
    async fn failed_refresh_preserves_stored_credentials() {
        let expired = OAuthCredential::new("client", "old").expires_at(0);
        let store = Arc::new(MemoryCredentialStore::new().with_credential("provider", expired.clone()));
        let session = OAuthSession::new(store.clone(), "provider", "Provider");
        let result = session.access_token(|_| async { Err(OAuthError::TokenExchange("invalid grant".into())) }).await;
        assert!(matches!(result, Err(OAuthError::TokenExchange(_))));
        assert_eq!(store.load_credential("provider").await.unwrap(), Some(expired));
    }
}
