use agent_client_protocol::v2::schema::{
    self as acp, CompleteElicitationNotification, CreateElicitationRequest, CreateElicitationResponse, Meta, SessionId,
};
use foxfire_acp::aether::AETHER_META_NAMESPACE;
use rmcp::model::{self as mcp, ElicitRequestParams, ElicitResult};
use serde_json::{Value, json};

#[derive(Debug, thiserror::Error)]
pub(crate) enum ElicitationConversionError {
    #[error("unsupported {0}")]
    Unsupported(&'static str),
    #[error("legacy MCP enum has a different number of values and titles")]
    MismatchedEnumTitles,
    #[error("elicitation could not be converted: {0}")]
    Json(#[from] serde_json::Error),
}

pub(crate) fn map_mcp_elicitation_request_to_acp(
    server_name: &str,
    session_id: &SessionId,
    request: &ElicitRequestParams,
) -> Result<CreateElicitationRequest, ElicitationConversionError> {
    let scope = || acp::ElicitationSessionScope::new(session_id.clone());
    let (request, meta) = match request {
        ElicitRequestParams::FormElicitationParams { meta, message, requested_schema } => (
            CreateElicitationRequest::new(
                acp::ElicitationFormMode::new(scope(), map_mcp_elicitation_schema_to_acp(requested_schema)?),
                message.clone(),
            ),
            meta,
        ),
        ElicitRequestParams::UrlElicitationParams { meta, message, url, elicitation_id } => (
            CreateElicitationRequest::new(
                acp::ElicitationUrlMode::new(
                    scope(),
                    build_scoped_elicitation_id(session_id, server_name, elicitation_id),
                    url.clone(),
                ),
                message.clone(),
            ),
            meta,
        ),
        _ => return Err(ElicitationConversionError::Unsupported("MCP elicitation request variant")),
    };
    Ok(request.meta(map_mcp_meta_to_acp(meta.as_ref(), server_name)))
}

pub(crate) fn map_acp_elicitation_response_to_mcp(
    response: CreateElicitationResponse,
) -> Result<ElicitResult, ElicitationConversionError> {
    let mut result = match response.action {
        acp::ElicitationAction::Accept(accept) => {
            let mut result = ElicitResult::new(mcp::ElicitationAction::Accept);
            result.content = accept.content.map(serde_json::to_value).transpose()?;
            result
        }
        acp::ElicitationAction::Decline => ElicitResult::new(mcp::ElicitationAction::Decline),
        acp::ElicitationAction::Cancel => ElicitResult::new(mcp::ElicitationAction::Cancel),
        _ => return Err(ElicitationConversionError::Unsupported("ACP elicitation response action")),
    };
    result.meta = response.meta.map(mcp::MetaObject::from);
    Ok(result)
}

pub(crate) fn build_acp_elicitation_completion_notification(
    session_id: &SessionId,
    server_name: &str,
    elicitation_id: &str,
) -> CompleteElicitationNotification {
    CompleteElicitationNotification::new(build_scoped_elicitation_id(session_id, server_name, elicitation_id))
}

fn map_mcp_elicitation_schema_to_acp(
    schema: &mcp::ElicitationSchema,
) -> Result<acp::ElicitationSchema, ElicitationConversionError> {
    let mut schema = serde_json::to_value(schema)?;
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        properties.values_mut().try_for_each(title_legacy_enum)?;
    }
    Ok(serde_json::from_value(schema)?)
}

fn title_legacy_enum(property: &mut Value) -> Result<(), ElicitationConversionError> {
    let Some(property) = property.as_object_mut() else { return Ok(()) };
    let Some(Value::Array(titles)) = property.remove("enumNames") else { return Ok(()) };
    let values = match property.remove("enum") {
        Some(Value::Array(values)) if values.len() == titles.len() => values,
        _ => return Err(ElicitationConversionError::MismatchedEnumTitles),
    };
    let options = values.into_iter().zip(titles).map(|(value, title)| json!({ "const": value, "title": title }));
    property.insert("oneOf".to_string(), options.collect());
    Ok(())
}

fn map_mcp_meta_to_acp(meta: Option<&mcp::RequestMetaObject>, server_name: &str) -> Meta {
    let mut meta: Meta =
        meta.map_or_default(|meta| meta.iter().map(|(key, value)| (key.clone(), value.clone())).collect());
    let source = meta.entry(AETHER_META_NAMESPACE.to_string()).or_insert_with(|| json!({}));
    if !source.is_object() {
        *source = json!({});
    }
    source["mcpServer"] = json!(server_name);
    meta
}

fn build_scoped_elicitation_id(session_id: &SessionId, server_name: &str, elicitation_id: &str) -> String {
    json!([session_id.0.as_ref(), server_name, elicitation_id]).to_string()
}
