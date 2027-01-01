use agent_client_protocol::Error;
use agent_client_protocol::v2::schema::{SessionConfigOptionValue, SetSessionConfigOptionRequest};
use llm::ReasoningEffort;

pub(super) const MODE_ID: &str = "mode";
pub(super) const MODEL_ID: &str = "model";
pub(super) const REASONING_EFFORT_ID: &str = "reasoning_effort";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConfigSetting {
    Mode(String),
    Model(String),
    ReasoningEffort(Option<ReasoningEffort>),
}

impl TryFrom<&SetSessionConfigOptionRequest> for ConfigSetting {
    type Error = Error;

    fn try_from(request: &SetSessionConfigOptionRequest) -> Result<Self, Error> {
        let value = match &request.value {
            SessionConfigOptionValue::Id { value } => value.0.to_string(),
            SessionConfigOptionValue::Boolean { value } => value.to_string(),
            _ => return Err(Error::invalid_params()),
        };
        match request.config_id.0.as_ref() {
            MODE_ID => Ok(Self::Mode(value)),
            MODEL_ID => Ok(Self::Model(value)),
            REASONING_EFFORT_ID => {
                ReasoningEffort::parse(&value).map(Self::ReasoningEffort).map_err(|_| Error::invalid_params())
            }
            _ => Err(Error::invalid_params()),
        }
    }
}
