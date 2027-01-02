Parses `"provider:model"` strings into live [`StreamingModelProvider`] instances.

This is the primary entry point for creating providers from user-supplied model specifications at runtime. It handles provider lookup, credential loading, and model configuration in one step.

# Format

- **Single provider** -- `"anthropic:claude-sonnet-4-6"` or `"ollama:llama3.2"`
- **Multiple providers** -- `"anthropic:claude-sonnet-4-6,openai:gpt-4o"` creates an [`AlloyedModelProvider`](crate::alloyed::AlloyedModelProvider) that cycles between them.

# Built-in providers

[`Default::default()`](ModelProviderParser::default) registers all built-in providers: `anthropic`, `openai`, `openrouter`, `gemini`, `ollama`, `llamacpp`, `deepseek`, `moonshot`, `xai`, `xiaomi`, `zai`, and (with feature flags) `bedrock` and `vertex`. Call `with_oauth_store` to register `codex` and `grok-build` when their features are enabled.

# Custom providers

Register additional providers with [`with_generic_provider`](ModelProviderParser::with_generic_provider) (for endpoints described by a [`ProviderConfig`](crate::providers::generic::ProviderConfig)).

# Example

```rust,no_run
# async fn example() {
use llm::parser::ModelProviderParser;
use llm::{ProviderConnectionOverrides, StreamingModelProvider};

let parser = ModelProviderParser::default();
let (provider, model) = parser.parse("ollama:llama3.2", &ProviderConnectionOverrides::default()).await.unwrap();
println!("Provider: {}", provider.display_name());
println!("Model: {model}");
# }
```
