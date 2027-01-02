use llm::ReasoningEffort;
use llm::catalog::{
    AnthropicModel, BedrockFoundationModel, BedrockModel, CodexModel, GrokBuildModel, LlmModel, OpenRouterModel,
    OpenaiModel, Provider, XAiModel, ZAiModel,
};

use super::build_settings::ModelChoice;
use ReasoningEffort::{High, Medium, Xhigh};

pub(super) fn recommended_for_provider(provider: Provider) -> Option<[ModelChoice; 3]> {
    use AnthropicModel::{ClaudeHaiku45, ClaudeOpus47, ClaudeSonnet46};
    use BedrockFoundationModel::{AnthropicClaudeHaiku4520251001V10, AnthropicClaudeOpus47, AnthropicClaudeSonnet46};
    use BedrockModel::Foundation;
    use OpenRouterModel::{AnthropicClaudeOpus47 as Opus, DeepseekDeepseekV4Flash, OpenaiGpt55};
    Some(match provider {
        Provider::Codex => {
            [choice(CodexModel::Gpt55, Xhigh), choice(CodexModel::Gpt55, Medium), choice(CodexModel::Gpt6Luna, High)]
        }
        Provider::GrokBuild => [High, Medium, Medium].map(|effort| choice(GrokBuildModel::Grok47, effort)),
        Provider::XAi => [High, Medium, Medium].map(|effort| choice(XAiModel::Grok47, effort)),
        Provider::Openai => {
            [choice(OpenaiModel::Gpt55, High), choice(OpenaiModel::Gpt55, Medium), choice(OpenaiModel::Gpt54Mini, High)]
        }
        Provider::Anthropic => [ClaudeOpus47, ClaudeSonnet46, ClaudeHaiku45].map(|m| choice(m, High)),
        Provider::Bedrock => [AnthropicClaudeOpus47, AnthropicClaudeSonnet46, AnthropicClaudeHaiku4520251001V10]
            .map(|m| choice(Foundation(m), High)),
        Provider::ZAi => {
            [choice(ZAiModel::Glm51, High), choice(ZAiModel::Glm51, Medium), choice(ZAiModel::Glm47, High)]
        }
        Provider::OpenRouter => [OpenaiGpt55, Opus, DeepseekDeepseekV4Flash].map(|m| choice(m, High)),
        _ => return None,
    })
}

fn choice(model: impl Into<LlmModel>, effort: ReasoningEffort) -> ModelChoice {
    let model = model.into();
    (model.to_string(), model.reasoning_levels().contains(&effort).then_some(effort))
}
