use crate::{ProviderError, Result};
use google_cloud_auth::credentials::{Builder, CacheableResource, Credentials};
use reqwest::header::HeaderMap;
use std::error::Error;
use std::iter::successors;
use std::time::Duration;
use tokio::time::{Instant, sleep};

/// `google-cloud-auth` returns a transient failure from its cache for 10 seconds before it asks for a token again.
/// The agent's own retries can all finish within that time.
const TRANSIENT_FAILURE_WAIT: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_secs(1);

pub(super) fn credentials() -> Result<Credentials> {
    Builder::default()
        .with_scopes(["https://www.googleapis.com/auth/cloud-platform"])
        .build()
        .map_err(|error| ProviderError::authentication(explain(&error)).into())
}

pub(super) async fn headers(credentials: &Credentials) -> Result<HeaderMap> {
    let deadline = Instant::now() + TRANSIENT_FAILURE_WAIT;
    loop {
        return match credentials.headers(http::Extensions::new()).await {
            Ok(CacheableResource::New { data, .. }) => Ok(data),
            Ok(CacheableResource::NotModified) => {
                Err(ProviderError::authentication("Google credentials returned no headers").into())
            }
            Err(error) if error.is_transient() && Instant::now() < deadline => {
                sleep(POLL_INTERVAL).await;
                continue;
            }
            Err(error) if error.is_transient() => Err(ProviderError::network(explain(&error)).into()),
            Err(error) => Err(ProviderError::authentication(explain(&error)).into()),
        };
    }
}

fn explain(error: &(dyn Error + 'static)) -> String {
    let cause = successors(Some(error), |&error| error.source()).last().unwrap_or(error);
    format!(
        "Cannot get Google credentials. Run `gcloud auth application-default login` or check \
         GOOGLE_APPLICATION_CREDENTIALS. Cause: {cause}"
    )
}
