use crate::TestResult;
use crate::acp_process::{AcpProcess, AcpProcessBuilder, initialize_params};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Stdio;

const SETTINGS: &str = r#"{"credentialsStore":{"type":"memory"},"agents":[]}"#;

#[test]
fn invalid_acp_selections_are_rejected_at_startup() -> TestResult {
    let model = "anthropic:claude-opus-4-6";
    let options = r#"{"model":"anthropic:claude-opus-4-6","reasoningEffort":"xhigh"}"#;
    for args in [
        &["--agent", "planner", "--model", model][..],
        &["--agent", "planner", "--reasoning-effort", "high"],
        &["--reasoning-effort", "high"],
        &["--options-json", "{}", "--model", model],
        &["--model", model, "--reasoning-effort", "xhigh"],
        &["--options-json", options],
        &["--options-json", r#"{"reasoningEffort":"high"}"#],
    ] {
        let output = AcpProcess::builder().into_command().args(args).stderr(Stdio::piped()).output()?;
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && !message.is_empty(), "{args:?}: {message}");
        if !args.contains(&"--options-json") {
            assert!(!message.contains("options-json") && !message.contains("reasoningEffort"), "{message}");
        }
    }
    Ok(())
}

#[test]
fn socket_backed_stdio_serves_acp() -> TestResult {
    let log_dir = tempfile::tempdir()?;
    let (mut child_stdout_reader, child_stdout) = UnixStream::pair()?;
    let (mut child_stdin_writer, child_stdin) = UnixStream::pair()?;
    let mut child = acp_builder(log_dir.path())
        .into_command()
        .stdin(Stdio::from(OwnedFd::from(child_stdin)))
        .stdout(Stdio::from(OwnedFd::from(child_stdout)))
        .spawn()?;

    child_stdin_writer.write_all(
        format!("{}\n", json!({ "jsonrpc": "2.0", "method": "initialize", "params": initialize_params()?, "id": 1 }))
            .as_bytes(),
    )?;
    child_stdin_writer.flush()?;

    let mut response = String::new();
    BufReader::new(&mut child_stdout_reader).read_line(&mut response)?;
    assert_initialize_response(&serde_json::from_str(&response)?);
    let _ = child.kill();
    let _ = child.wait();
    Ok(())
}

#[test]
fn pipe_backed_stdio_serves_acp() -> TestResult {
    let log_dir = tempfile::tempdir()?;
    let mut agent = acp_builder(log_dir.path()).spawn()?;

    assert_initialize_response(&json!({ "id": 1, "result": agent.initialize()? }));
    Ok(())
}

#[test]
fn explicit_flags_and_options_json_select_the_same_model_and_effort() -> TestResult {
    let home = tempfile::tempdir()?;
    let model = "bedrock:us.openai.gpt-6-luna";
    let options = json!({
        "logDir": home.path(), "settings": serde_json::from_str::<Value>(SETTINGS)?,
        "providers": {"bedrock": {"idleTimeoutSecs": 90}},
        "model": model, "reasoningEffort": "high",
        "traceContext": {"traceparent":"00-00112233445566778899aabbccddeeff-0123456789abcdef-01", "tracestate":"vendor=value"}
    });
    for builder in [
        AcpProcess::builder().arg("--options-json").arg(options.to_string()),
        acp_builder(home.path())
            .arg("--model")
            .arg(model)
            .arg("--reasoning-effort")
            .arg("high")
            .arg("--provider")
            .arg("bedrock.idle-timeout-secs=90"),
    ] {
        let mut agent = builder.env("AETHER_HOME", home.path()).env("AWS_REGION", "us-west-2").spawn()?;
        assert_initialize_response(&json!({ "id": 1, "result": agent.initialize()? }));
        let session = agent.request("session/new", &json!({"cwd": home.path()}))?;
        let options = session["configOptions"].as_array().unwrap();
        for (key, value) in [("model", model), ("reasoning_effort", "high")] {
            let option = options.iter().find(|opt| opt["configId"] == key).unwrap();
            assert_eq!(option["currentValue"], value);
        }
    }
    Ok(())
}

#[test]
fn pipe_backed_stdio_rejects_removed_v1_methods() -> TestResult {
    let log_dir = tempfile::tempdir()?;
    let mut agent = acp_builder(log_dir.path()).spawn()?;
    agent.initialize()?;

    for (id, method) in [(2u64, "session/load"), (3, "authenticate")] {
        agent.send(&json!({"jsonrpc": "2.0", "method": method, "params": {}, "id": id}))?;
        let response = agent.read_message()?;
        assert_eq!(response["id"], json!(id), "response should echo the request id: {response}");
        let message = response["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains("Method not found"), "expected Method not found: {response}");
    }
    Ok(())
}

#[test]
fn an_agent_with_an_open_session_exits_once_its_client_hangs_up() -> TestResult {
    let home = tempfile::tempdir()?;
    let mut agent = acp_builder(home.path()).env("HOME", home.path()).env("AETHER_HOME", home.path()).spawn()?;
    agent.initialize()?;
    agent.request("session/new", &json!({ "cwd": home.path(), "mcpServers": [] }))?;

    let status = agent.hang_up()?;

    assert!(status.success(), "{status}");
    Ok(())
}

fn acp_builder(log_dir: &Path) -> AcpProcessBuilder {
    AcpProcess::builder().log_dir(log_dir).settings_json(SETTINGS)
}

fn assert_initialize_response(response: &Value) {
    assert_eq!(response["id"], json!(1), "response should echo the request id: {response}");
    assert_eq!(response["result"]["protocolVersion"], 2);
    assert_eq!(response["result"]["info"]["name"], "Aether");
    assert!(response["result"]["capabilities"]["session"].is_object());
    assert!(response["result"]["capabilities"].get("loadSession").is_none());
}

#[test]
fn session_filters_catalog_models_and_offers_configured_compatible_models() -> TestResult {
    let home = tempfile::tempdir()?;
    let settings = json!({
        "credentialsStore": {"type":"memory"},
        "providers": {
            "bedrock": {"models":["anthropic.claude-sonnet-4-5-20250929-v1:0"]},
            "anthropic": {"idleTimeoutSecs":90},
            "openai-compatible": {"models":["vendor/code"], "url":"http://localhost:8000/v1", "auth":"none"},
            "anthropic-compatible": {"models":["vendor/plan"], "url":"http://localhost:8000", "auth":"none"}
        },
        "prompts":[{"type":"text", "text":"Help with code"}],
        "agents":[
            {"name":"Build", "description":"Build", "model":"openai-compatible:vendor/code", "userInvocable":true},
            {"name":"Plan", "description":"Plan", "model":"anthropic-compatible:vendor/plan", "userInvocable":true}
        ]
    });
    let mut agent = AcpProcess::builder()
        .log_dir(home.path())
        .env("AETHER_HOME", home.path())
        .env("AWS_REGION", "us-west-2")
        .settings_json(&settings.to_string())
        .spawn()?;
    agent.initialize()?;
    let session = agent.request("session/new", &json!({ "cwd": home.path(), "mcpServers": [] }))?;
    let options = session["configOptions"].to_string();
    assert!(!options.contains("codex:") && !options.contains("__unavailable:"));
    assert!(options.contains("bedrock:anthropic.claude-sonnet-4-5-20250929-v1:0"));
    assert_eq!(options.matches("bedrock:").count(), 1);
    assert!(!options.contains("anthropic:") && !options.contains("__unavailable:anthropic"));
    assert!(options.contains("openai-compatible:vendor/code"));
    assert!(options.contains("anthropic-compatible:vendor/plan"));

    let change = json!({
        "sessionId": session["sessionId"], "configId": "model", "type": "id",
        "value": "bedrock:anthropic.claude-haiku-4-5-20251001-v1:0"
    });
    let error = agent.request("session/set_config_option", &change).unwrap_err();
    assert!(error.to_string().contains("providers.bedrock.models"), "{error}");
    Ok(())
}

#[test]
fn xai_api_key_is_an_account_not_a_subscription_login() -> TestResult {
    let home = tempfile::tempdir()?;
    let mut agent = acp_builder(home.path()).env("XAI_API_KEY", "test-key").spawn()?;
    let init: agent_client_protocol::v2::schema::InitializeResponse = serde_json::from_value(agent.initialize()?)?;
    assert!(!init.auth_methods.iter().any(|method| method.method_id().0.as_ref() == "xai"));
    let status = agent.request("auth/status", &json!({}))?;
    assert!(status["accounts"].as_array().unwrap().iter().any(|account| account["label"] == "xAI API key"));
    assert!(!status.to_string().contains("Grok Build"));
    Ok(())
}

#[test]
fn bedrock_only_allowlist_hides_other_providers_even_with_credentials() -> TestResult {
    let home = tempfile::tempdir()?;
    let mut agent = bedrock_agent(home.path()).env("ANTHROPIC_API_KEY", "test-key").spawn()?;
    let init: agent_client_protocol::v2::schema::InitializeResponse = serde_json::from_value(agent.initialize()?)?;
    assert_eq!(init.auth_methods, []);
    let status = agent.request("auth/status", &json!({}))?;
    assert!(!status.to_string().contains("Anthropic"));
    let session = agent.request("session/new", &json!({ "cwd": home.path(), "mcpServers": [] }))?;
    let model = session["configOptions"].as_array().unwrap().iter().find(|opt| opt["configId"] == "model").unwrap();
    let mut ids: Vec<_> =
        model["options"].as_array().unwrap().iter().map(|opt| opt["value"].as_str().unwrap()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["bedrock:us.openai.gpt-6-luna", "bedrock:us.openai.gpt-6.3-astra"]);
    Ok(())
}

#[test]
fn cold_resume_preserves_model_and_effort_without_changing_agent() -> TestResult {
    let home = tempfile::tempdir()?;
    let start = || -> TestResult<AcpProcess> {
        let mut agent = bedrock_agent(home.path()).spawn()?;
        agent.initialize()?;
        Ok(agent)
    };
    let mut agent = start()?;
    let session = agent.request("session/new", &json!({ "cwd": home.path() }))?;
    let id = &session["sessionId"];
    let changes = [("model", "bedrock:us.openai.gpt-6-luna"), ("reasoning_effort", "high")];
    for (key, value) in changes {
        let change = json!({ "sessionId": id, "configId": key, "type": "id", "value": value });
        agent.request("session/set_config_option", &change)?;
    }
    assert!(agent.hang_up()?.success());

    let mut restarted = start()?;
    let resumed = restarted.request("session/resume", &json!({ "cwd": home.path(), "sessionId": id }))?;
    let options = resumed["configOptions"].as_array().unwrap();
    for (key, value) in changes.into_iter().chain([("mode", "Build")]) {
        let option = options.iter().find(|opt| opt["configId"] == key).unwrap();
        assert_eq!(option["currentValue"], value, "{key}");
    }
    Ok(())
}

fn bedrock_agent(home: &Path) -> AcpProcessBuilder {
    let settings = json!({
        "credentialsStore": {"type": "memory"},
        "providers": {"bedrock": {"models": ["us.openai.gpt-6.3-astra", "us.openai.gpt-6-luna"]}},
        "prompts": [{"type": "text", "text": "Help with code"}],
        "agent": "Build",
        "agents": [{
            "name": "Build", "description": "Build", "userInvocable": true,
            "model": "bedrock:us.openai.gpt-6.3-astra", "reasoningEffort": "medium"
        }]
    });
    AcpProcess::builder()
        .log_dir(home)
        .env("AETHER_HOME", home)
        .env("AWS_REGION", "us-west-2")
        .settings_json(&settings.to_string())
}
