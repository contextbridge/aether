#![doc = include_str!(concat!(env!("OUT_DIR"), "/docs/google-vertex.md"))]

mod auth;
mod mappers;
mod streaming;
#[cfg(test)]
mod tests;
mod types;

use super::http::{SseData, extract_json_code, http_client, post_sse};
use super::response_stream::{OpenedStream, error_stream, response_stream};
use crate::catalog::Provider;
use crate::{Context, LlmError, LlmModel, LlmResponseStream, ProviderConnectionConfig, Result, StreamingModelProvider};
use google_cloud_auth::credentials::Credentials;
use std::future::Future;
use std::time::Duration;

#[derive(Clone)]
pub(crate) struct VertexProvider {
    client: reqwest::Client,
    credentials: Credentials,
    base: String,
    model: String,
    idle_timeout: Duration,
}

impl VertexProvider {
    pub(crate) fn new(connection: &ProviderConnectionConfig) -> Result<Self> {
        let idle_timeout = connection.idle_timeout;
        if *connection != (ProviderConnectionConfig { idle_timeout, ..Default::default() }) {
            return Err(LlmError::InvalidArgument(
                "Vertex only supports the models and idleTimeoutSecs settings".into(),
            ));
        }
        let project = resource_id("GOOGLE_VERTEX_PROJECT", "")?;
        let location = resource_id("GOOGLE_VERTEX_LOCATION", "global")?;
        let host = api_host(&location);
        let base = format!("https://{host}/v1/projects/{project}/locations/{location}/publishers/google/models");
        Ok(Self { client: http_client(), credentials: auth::credentials()?, base, model: String::new(), idle_timeout })
    }

    pub(crate) fn with_model(mut self, model: &str) -> Self {
        self.model = model.into();
        self
    }

    fn open(&self, context: &Context) -> Result<impl Future<Output = Result<OpenedStream<SseData>>> + Send + use<>> {
        let model = LlmModel::parse_for(Provider::Vertex, &self.model).map_err(LlmError::InvalidModelSpec)?;
        let request = mappers::build_request(&model, context)?;
        let url = format!("{}/{}:streamGenerateContent?alt=sse", self.base, self.model);
        let (client, credentials) = (self.client.clone(), self.credentials.clone());
        Ok(async move {
            let headers = auth::headers(&credentials).await?;
            post_sse(&client, &url, headers, &request, |body| extract_json_code(body, "/error/status")).await
        })
    }
}

impl StreamingModelProvider for VertexProvider {
    fn model(&self) -> Option<LlmModel> {
        LlmModel::parse_for(Provider::Vertex, &self.model).ok()
    }

    fn stream_response(&self, context: &Context) -> LlmResponseStream {
        self.open(context)
            .map_or_else(error_stream, |opened| response_stream(opened, streaming::decoder(), self.idle_timeout))
    }
}

fn api_host(location: &str) -> String {
    match location {
        "global" => "aiplatform.googleapis.com".into(),
        "us" | "eu" => format!("aiplatform.{location}.rep.googleapis.com"),
        region => format!("{region}-aiplatform.googleapis.com"),
    }
}

fn resource_id(name: &str, default: &str) -> Result<String> {
    let id = std::env::var(name).unwrap_or_else(|_| default.into());
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') {
        return Err(LlmError::InvalidArgument(format!("Missing or invalid {name}")));
    }
    Ok(id)
}
