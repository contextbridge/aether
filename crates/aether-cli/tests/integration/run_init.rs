use aether_cli::init::{HarnessIntegration, InitError, InitOutcome, InitTarget, Preset, Wizard, apply_init};
use aether_cli::settings::SettingsInitArgs;
use aether_core::core::Prompt;
use aether_core::mcp::{McpConfig, McpServerConfig, ToolMatcher, mcp};
use aether_project::{AetherSettings, AgentCatalog, McpSourceSpec, PromptSource};
use crossterm::event::KeyCode;
use llm::catalog::Provider;
use llm::{LlmModel, ProviderAuthMode, ReasoningEffort};
use mcp_servers::McpBuilderExt;
use std::collections::BTreeMap;
use std::path::Path;

#[test]
fn writes_user_minimal_preset_for_codex() {
    let dir = tempfile::tempdir().unwrap();
    let outcome = apply(InitTarget::user(dir.path()), Provider::Codex, Preset::Minimal, &[]).expect("apply_init");

    assert!(matches!(outcome, InitOutcome::Applied { .. }), "{outcome:?}");
    assert!(dir.path().join("settings.json").is_file());
    assert!(dir.path().join("SYSTEM.md").is_file());
    assert!(
        !dir.path().join("agents/codebase-explorer/AGENTS.md").exists(),
        "minimal should not write explorer assets"
    );

    let settings = load(&dir.path().join("settings.json"));
    assert_eq!(settings.prompts[0].path(), Some("SYSTEM.md"));
    assert_eq!(settings.prompts[1], PromptSource::file("${WORKSPACE}/AGENTS.md").optional());
    assert_eq!(settings.agents.len(), 1);
    let plan = &settings.agents[0];
    assert_eq!(plan.name, "Default");
    assert_eq!(agent_provider(plan), Provider::Codex);
    assert_eq!(plan.reasoning_effort, Some(ReasoningEffort::Xhigh));
    assert_minimal_mcp_and_tools(plan);
}

#[test]
fn writes_project_minimal_preset_for_codex() {
    let dir = tempfile::tempdir().unwrap();
    let outcome = apply(InitTarget::project(dir.path()), Provider::Codex, Preset::Minimal, &[]).expect("apply_init");

    assert!(matches!(outcome, InitOutcome::Applied { .. }), "{outcome:?}");
    assert!(dir.path().join(".aether/settings.json").is_file());
    assert!(dir.path().join(".aether/SYSTEM.md").is_file());

    let settings = load(&dir.path().join(".aether/settings.json"));
    assert_eq!(settings.prompts[0].path(), Some(".aether/SYSTEM.md"));
    assert_eq!(settings.prompts[1], PromptSource::file("${WORKSPACE}/AGENTS.md").optional());
    assert_minimal_mcp_and_tools(&settings.agents[0]);

    std::fs::write(dir.path().join("AGENTS.md"), "Project instructions").unwrap();
    let catalog = AgentCatalog::from_settings(dir.path(), settings).expect("catalog resolves");
    let prompts = &catalog.default_agent().unwrap().prompts;
    let prompt_path = match &prompts[0] {
        Prompt::File { path, .. } => path,
        other => panic!("expected file prompt, got {other:?}"),
    };
    assert_eq!(prompt_path, &dir.path().join(".aether/SYSTEM.md"));
    let agents_prompt_path = match &prompts[1] {
        Prompt::File { path, .. } => path,
        other => panic!("expected AGENTS.md file prompt, got {other:?}"),
    };
    assert_eq!(agents_prompt_path, &dir.path().join("AGENTS.md"));
}

#[test]
fn writes_project_batteries_preset_for_anthropic() {
    let dir = tempfile::tempdir().unwrap();
    let outcome = apply(InitTarget::project(dir.path()), Provider::Anthropic, Preset::BatteriesIncluded, &[])
        .expect("apply_init");

    assert!(matches!(outcome, InitOutcome::Applied { .. }), "{outcome:?}");
    assert!(dir.path().join(".aether/agents/codebase-explorer/AGENTS.md").is_file());

    let skill = dir.path().join(".aether/skills/aether-docs/SKILL.md");
    assert!(skill.is_file(), "batteries-included should write the aether docs skill into a scanned skills dir");
    assert!(std::fs::read_to_string(&skill).unwrap().contains("name: aether"));

    let settings = load(&dir.path().join(".aether/settings.json"));
    let names: Vec<&str> = settings.agents.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, vec!["Plan", "Build", "Explore"]);

    for agent in &settings.agents {
        assert_eq!(agent_provider(agent), Provider::Anthropic);
    }
    assert_eq!(settings.agents[0].reasoning_effort, Some(ReasoningEffort::High));
    assert_eq!(settings.agents[1].reasoning_effort, Some(ReasoningEffort::High));

    let plan = &settings.agents[0];
    assert_plan_tools(plan);

    let plan_servers = inline_servers(&plan.mcps[0]);
    let plan_server_names: Vec<&str> = plan_servers.keys().map(String::as_str).collect();
    assert_eq!(plan_server_names, vec!["coding", "skills", "subagents", "tasks"]);

    let explore = &settings.agents[2];
    assert!(explore.agent_invocable);
    assert!(!explore.user_invocable);
    assert_eq!(explore.prompts[0].path(), Some(".aether/agents/codebase-explorer/AGENTS.md"));
    assert_read_only_coding_tools(explore);
    let explore_servers = inline_servers(&explore.mcps[0]);
    let server_names: Vec<&str> = explore_servers.keys().map(String::as_str).collect();
    assert_eq!(server_names, vec!["coding"]);
}

#[test]
fn batteries_included_harness_configurations() {
    use HarnessIntegration::{Agents, Claude};
    for harnesses in [vec![], vec![Claude], vec![Agents], vec![Claude, Agents]] {
        let dir = tempfile::tempdir().unwrap();
        apply(InitTarget::project(dir.path()), Provider::Anthropic, Preset::BatteriesIncluded, &harnesses).unwrap();
        let settings = load(&dir.path().join(".aether/settings.json"));
        let servers = inline_servers(&settings.agents[0].mcps[0]);
        let mut prompts = vec![".aether/SYSTEM.md"];
        let mut skills = vec!["--dir", "${AETHER_HOME}/skills"];
        let mut rules = vec![];
        if harnesses.contains(&Claude) {
            prompts.push("${WORKSPACE}/CLAUDE.md");
            skills.extend(["--dir", "${HOME}/.claude/skills", "--dir", "${WORKSPACE}/.claude/skills"]);
            rules.extend(["--rules-dir", "${HOME}/.claude/rules", "--rules-dir", "${WORKSPACE}/.claude/rules"]);
        }
        if harnesses.contains(&Agents) {
            prompts.push("${WORKSPACE}/AGENTS.md");
            skills.extend(["--dir", "${HOME}/.agents/skills", "--dir", "${WORKSPACE}/.agents/skills"]);
            rules.extend(["--rules-dir", "${HOME}/.agents/rules", "--rules-dir", "${WORKSPACE}/.agents/rules"]);
        }
        skills.extend(["--dir", "${WORKSPACE}/.aether/skills"]);
        assert_eq!(settings.prompts.iter().map(|p| p.path().unwrap()).collect::<Vec<_>>(), prompts);
        assert_eq!(inline_args(servers, "skills"), skills);
        assert_eq!(inline_args(servers, "coding"), rules);
    }
}

#[test]
fn refuses_to_overwrite_existing_user_settings_without_force() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("settings.json"), "{}").unwrap();

    let outcome = apply(InitTarget::user(dir.path()), Provider::Codex, Preset::Minimal, &[]).expect("apply_init");

    assert!(matches!(outcome, InitOutcome::AlreadyInitialized { .. }), "{outcome:?}");
    assert_eq!(std::fs::read_to_string(dir.path().join("settings.json")).unwrap(), "{}");
}

#[test]
fn refuses_to_overwrite_existing_project_settings_without_force() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".aether")).unwrap();
    std::fs::write(dir.path().join(".aether/settings.json"), "{}").unwrap();

    let outcome = apply(InitTarget::project(dir.path()), Provider::Codex, Preset::Minimal, &[]).expect("apply_init");

    assert!(matches!(outcome, InitOutcome::AlreadyInitialized { .. }), "{outcome:?}");
    assert_eq!(std::fs::read_to_string(dir.path().join(".aether/settings.json")).unwrap(), "{}");
}

#[test]
fn force_overwrites_selected_target_only() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("settings.json"), "{}").unwrap();
    std::fs::create_dir_all(dir.path().join(".aether")).unwrap();
    std::fs::write(dir.path().join(".aether/settings.json"), "{}").unwrap();

    let args = SettingsInitArgs {
        provider: Some(Provider::Anthropic),
        preset: Some(Preset::Minimal),
        force: true,
        ..Default::default()
    };
    let outcome = apply_init(InitTarget::user(dir.path()), args).unwrap();

    assert!(matches!(outcome, InitOutcome::Applied { .. }), "{outcome:?}");
    let settings = load(&dir.path().join("settings.json"));
    assert_eq!(agent_provider(&settings.agents[0]), Provider::Anthropic);
    assert_eq!(std::fs::read_to_string(dir.path().join(".aether/settings.json")).unwrap(), "{}");
}

#[tokio::test]
async fn every_inline_mcp_in_init_presets_spawns_with_its_args() {
    for preset in [Preset::Minimal, Preset::BatteriesIncluded] {
        for harnesses in
            [vec![], vec![HarnessIntegration::Claude], vec![HarnessIntegration::Claude, HarnessIntegration::Agents]]
        {
            let dir = tempfile::tempdir().unwrap();
            apply(InitTarget::user(dir.path()), Provider::Anthropic, preset, &harnesses).expect("apply_init");
            let settings = load(&dir.path().join("settings.json"));

            for agent in &settings.agents {
                let inline = agent.mcps.iter().filter_map(|source| match source {
                    McpSourceSpec::Inline(config) => Some(config.clone()),
                    McpSourceSpec::File(_) => None,
                });
                let config = inline.collect::<McpConfig>();
                let spawned = mcp(dir.path()).with_builtin_servers().with_config(config).spawn();
                let catalog = spawned.unwrap_or_else(|error| {
                    panic!("{preset:?} agent `{}` harnesses={harnesses:?} failed to spawn: {error}", agent.name)
                });
                catalog.shutdown().await;
            }
        }
    }
}

#[test]
fn unsupported_provider_returns_error_without_writing_files() {
    let dir = tempfile::tempdir().unwrap();
    let err =
        apply(InitTarget::user(dir.path()), Provider::Gemini, Preset::Minimal, &[]).expect_err("Gemini has no preset");

    assert!(matches!(err, InitError::UnsupportedProvider { provider: Provider::Gemini, .. }), "{err:?}");
    assert!(!dir.path().join("settings.json").exists(), "no settings.json should be written");
    assert!(!dir.path().join("SYSTEM.md").exists(), "no SYSTEM.md should be written");
}

#[test]
fn curated_presets_only_use_supported_models_and_efforts() {
    use Provider::{Anthropic, Bedrock, Codex, GrokBuild, OpenRouter, Openai, XAi, ZAi};
    for &provider in Provider::ALL {
        let dir = tempfile::tempdir().unwrap();
        let result = apply(InitTarget::user(dir.path()), provider, Preset::BatteriesIncluded, &[]);
        if !matches!(provider, Codex | GrokBuild | XAi | Openai | Anthropic | Bedrock | ZAi | OpenRouter) {
            assert!(result.is_err());
            continue;
        }
        result.unwrap();
        for agent in load(&dir.path().join("settings.json")).agents {
            let model = agent.model.parse::<LlmModel>().unwrap();
            assert_eq!(model.provider_enum(), provider);
            assert!(agent.reasoning_effort.is_none_or(|e| model.reasoning_levels().contains(&e)));
        }
    }
}

#[test]
fn grok_providers_initialize_with_distinct_credentials() {
    for (provider, hint) in [("grok-build", "sign in with Grok"), ("xai", "$XAI_API_KEY")] {
        for preset in ["minimal", "batteries-included"] {
            let dir = tempfile::tempdir().unwrap();
            let output =
                custom_init(dir.path(), provider, &["--preset", preset]).env_remove("XAI_API_KEY").output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            assert!(String::from_utf8_lossy(&output.stdout).contains(hint));
            let settings = load(&dir.path().join(".aether/settings.json"));
            for agent in settings.agents {
                assert_eq!(agent.model, format!("{provider}:grok-4.7"));
            }
        }
    }
}

#[tokio::test]
async fn compatible_providers_initialize_both_presets() {
    for (provider, preset, count) in
        [("openai-compatible", "minimal", 1), ("anthropic-compatible", "batteries-included", 3)]
    {
        let dir = tempfile::tempdir().unwrap();
        let url = "http://localhost:8080/gateway";
        let output = custom_init(dir.path(), provider, &["--url", url, "--model", "vendor/model:latest"])
            .args(["--preset", preset, "--auth", "none", "--context-window", "32000"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(!stdout.contains("API_KEY") && !stdout.contains("apiKey"));
        let settings = load(&dir.path().join(".aether/settings.json"));
        let connection = settings.providers.config_for(provider);
        assert_eq!(connection.base_url.as_deref(), Some(url));
        assert_eq!(connection.auth_mode, ProviderAuthMode::None);
        let catalog = AgentCatalog::from_settings(dir.path(), settings).unwrap();
        assert_eq!(catalog.all().len(), count);
        let parser = llm::parser::ModelProviderParser::default();
        for agent in catalog.all() {
            let (_, identity) = parser.parse(&agent.model, &agent.provider_connections).await.unwrap();
            assert_eq!(identity.to_string(), agent.model);
            assert_eq!(agent.model, format!("{provider}:vendor/model:latest"));
            assert_eq!(agent.context_window, Some(32000));
            assert_eq!(agent.reasoning_effort, None);
        }
    }
}

#[test]
fn invalid_custom_setup_fails_before_the_picker_without_writing_files_or_echoing_credentials() {
    let dir = tempfile::tempdir().unwrap();
    for (flags, error) in [
        (&["--url", "https://user:secret@gateway.test", "--model", "id"][..], "base URL"),
        (&["--url", "file:///tmp", "--model", "id"], "base URL"),
        (&["--url", "https://gateway.test", "--model", "a,b"], "model ID"),
        (&["--url", "https://gateway.test", "--model", ""], "model ID"),
        (&[], "requires --url and --model"),
    ] {
        let output = custom_init(dir.path(), "openai-compatible", flags).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && stderr.contains(error) && !stderr.contains("secret"), "{stderr}");
        assert!(!dir.path().join(".aether").exists());
    }
}

#[test]
fn authenticated_custom_setup_points_to_json_api_key() {
    let dir = tempfile::tempdir().unwrap();
    let flags = ["--url", "https://gateway.test", "--model", "vendor/id", "--preset", "minimal"];
    let output = custom_init(dir.path(), "anthropic-compatible", &flags)
        .env("ANTHROPIC_API_KEY", "official-key")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("providers.anthropic-compatible.apiKey"));
    assert!(!std::fs::read_to_string(dir.path().join(".aether/settings.json")).unwrap().contains("official-key"));
}

#[test]
fn picker_separates_key_presence_from_unchecked_providers_and_cancels() {
    let mut wizard = Wizard(|lines: Vec<ratatui::text::Line<'static>>| {
        let screen = lines.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
        let (keys, other) = screen.split_once("Other providers").unwrap();
        assert!(keys.contains("did not read their values"));
        assert!(keys.contains("$OPENAI_API_KEY set") && keys.contains("$ANTHROPIC_API_KEY not set"));
        assert!(other.contains("If you don't want to use an API key"));
        assert!(other.lines().any(|line| line.contains("AWS Bedrock") && line.contains("Uses default provider chain")));
        assert!(keys.contains("$XAI_API_KEY not set"));
        assert!(other.contains("Grok") && other.contains("Sign in with Grok"));
        assert!(other.contains("Codex") && other.contains("Custom"));
        assert!(!other.contains('✓') && !other.contains("ready"));
        Ok(KeyCode::Esc)
    });
    let result = wizard.configure(&mut SettingsInitArgs::default(), |key| match key {
        "OPENAI_API_KEY" => true,
        "ANTHROPIC_API_KEY" | "OPENROUTER_API_KEY" | "ZAI_API_KEY" | "XAI_API_KEY" => false,
        _ => panic!("unexpected credential check: {key}"),
    });
    assert!(matches!(result, Err(InitError::Cancelled)));
}

#[test]
fn wizard_configures_custom_endpoint_and_selected_harnesses() {
    let script = "up enter down enter https://gateway.test/ enter vendor/model enter down enter 32000 enter \
                  down enter space enter";
    let mut keys = script.split(' ').flat_map(|step| match step {
        "up" => vec![KeyCode::Up],
        "down" => vec![KeyCode::Down],
        "enter" => vec![KeyCode::Enter],
        "space" => vec![KeyCode::Char(' ')],
        text => text.chars().map(KeyCode::Char).collect(),
    });
    let mut args = SettingsInitArgs::default();
    let mut wizard = Wizard(|_| Ok(keys.next().expect("unexpected prompt")));
    let selection = wizard.configure(&mut args, |_| false).unwrap();
    assert_eq!(selection, (Provider::AnthropicCompatible, Preset::BatteriesIncluded));
    assert_eq!(args.url.as_deref(), Some("https://gateway.test"));
    assert_eq!(args.model.as_deref(), Some("vendor/model"));
    assert_eq!(args.auth, Some(ProviderAuthMode::None));
    assert_eq!(args.context_window.unwrap().get(), 32000);
    assert_eq!(args.harnesses, [HarnessIntegration::Agents]);
}

fn apply(
    target: InitTarget,
    provider: Provider,
    preset: Preset,
    harnesses: &[HarnessIntegration],
) -> Result<InitOutcome, InitError> {
    apply_init(
        target,
        SettingsInitArgs {
            provider: Some(provider),
            preset: Some(preset),
            harnesses: harnesses.to_vec(),
            ..Default::default()
        },
    )
}

fn load(settings_path: &Path) -> AetherSettings {
    let content = std::fs::read_to_string(settings_path).expect("settings.json");
    AetherSettings::try_from(content.as_str()).expect("settings parses")
}

fn agent_provider(agent: &aether_project::AgentConfig) -> Provider {
    agent.model.parse::<LlmModel>().expect("model parses").provider_enum()
}

fn inline_args<'a>(servers: &'a BTreeMap<String, McpServerConfig>, name: &str) -> &'a [String] {
    let McpServerConfig::InMemory(in_memory) = servers.get(name).unwrap_or_else(|| panic!("{name} server")) else {
        panic!("expected in-memory {name}");
    };
    &in_memory.args
}

fn inline_servers(spec: &McpSourceSpec) -> &BTreeMap<String, McpServerConfig> {
    let McpSourceSpec::Inline(config) = spec else {
        panic!("expected inline MCPs, got a file spec");
    };
    &config.servers
}

fn assert_plan_tools(agent: &aether_project::AgentConfig) {
    assert_eq!(
        agent.tools.allow,
        vec![
            ToolMatcher::read_only(),
            ToolMatcher::name("aether__*"),
            ToolMatcher::name("subagents__*"),
            ToolMatcher::name("tasks__*"),
            ToolMatcher::name("coding__write_file"),
            ToolMatcher::name("coding__edit_file"),
        ]
    );
    assert_eq!(agent.tools.deny.len(), 0);
}

fn assert_read_only_coding_tools(agent: &aether_project::AgentConfig) {
    assert_eq!(
        agent.tools.allow,
        vec![
            ToolMatcher::read_only(),
            ToolMatcher::name("aether__*"),
            ToolMatcher::name("subagents__*"),
            ToolMatcher::name("tasks__*"),
        ]
    );
    assert_eq!(agent.tools.deny.len(), 0);
}

fn assert_minimal_mcp_and_tools(agent: &aether_project::AgentConfig) {
    let McpSourceSpec::Inline(config) = &agent.mcps[0] else { panic!("minimal MCPs should be inline") };
    let names: Vec<&str> = config.servers.keys().map(String::as_str).collect();
    assert_eq!(names, vec!["coding", "skills"]);
    assert_eq!(agent.tools.allow, vec![ToolMatcher::name("coding__bash"), ToolMatcher::name("aether__*")]);
    assert_eq!(agent.tools.deny.len(), 0);
}

fn custom_init(dir: &Path, provider: &str, flags: &[&str]) -> std::process::Command {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_aether"));
    command.current_dir(dir).args(["settings", "init", "--project", "--provider", provider]).args(flags);
    command
}
