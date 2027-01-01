use aether_cli::acp::testing::AcpTestHarness;
use agent_client_protocol::v2::schema::{self as acp, ElicitationMode, ElicitationScope, StopReason};
use foxfire_acp::aether::{McpRequest, source_mcp_server_name};
use foxfire_acp::mcp_status::{McpServerAuthCapability, McpServerStatus};
use llm::testing::{FakeLlmProvider, llm_response};
use mcp_utils::gateway::ServerSpec;
use mcp_utils::testing::{
    FakeAuthServer, FakeMcpServer, FakeTool, FakeToolResponse, complete_authorization, input_requests, url_request,
};
use rmcp::model::{ElicitRequest, ElicitRequestParams, InputRequest, InputRequiredResult};
use serde_json::{Value, json};

#[tokio::test(flavor = "current_thread")]
async fn tool_forms_preserve_schema_and_metadata_and_return_the_clients_decision() {
    let schema = json!({
        "type": "object", "title": "Settings", "description": "Pick settings",
        "properties": {
            "email": {"type": "string", "format": "email", "minLength": 3, "maxLength": 50, "default": "a@b.c"},
            "ratio": {"type": "number", "minimum": 0.5, "maximum": 2.5, "default": 1.5},
            "count": {"type": "integer", "minimum": 1, "maximum": 9, "default": 3},
            "enabled": {"type": "boolean", "default": true},
            "color": {"type": "string", "enum": ["red", "blue"], "default": "red"},
            "size": {"type": "string", "oneOf": [{"const": "s", "title": "Small"}]},
            "tags": {"type": "array", "items": {"type": "string", "enum": ["a", "b"]}, "minItems": 1, "maxItems": 2, "default": ["a"]},
            "labels": {"type": "array", "items": {"anyOf": [{"const": "x", "title": "X"}]}},
            "legacy": {"type": "string", "enum": ["p", "q"], "enumNames": ["P", "Q"], "default": "q"}
        },
        "required": ["count", "email"]
    });
    let mut expected = schema.clone();
    expected["properties"]["legacy"] = json!({"type": "string", "oneOf": [
        {"const": "p", "title": "P"}, {"const": "q", "title": "Q"}
    ], "default": "q"});
    let accept = json!({"action": "accept", "content": {"enabled": true, "count": 3, "email": "a@b.c", "tags": ["a", "b"]}, "_meta": {"traceId": "trace-1"}});
    let decline = json!({"action": "decline"});
    let cancel = json!({"action": "cancel"});
    for response in [accept, decline, cancel] {
        let (prompt, answer) =
            elicit("review", form(&schema), serde_json::from_value(response.clone()).unwrap(), true).await;
        let prompt = prompt.expect("the client received a form");
        assert_eq!(prompt.message, "Configure");
        assert_eq!(source_mcp_server_name(prompt.meta.as_ref()), Some("review"));
        assert_eq!(prompt.meta.unwrap()["ui"], "artifactReview");
        let ElicitationMode::Form(form) = prompt.mode else { panic!("expected form") };
        let ElicitationScope::Session(scope) = form.scope else { panic!("expected session scope") };
        assert_eq!(scope.session_id, acp::SessionId::new("settings"));
        assert_eq!(serde_json::to_value(form.requested_schema).unwrap(), expected);
        assert_eq!(answer, response);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_forms_and_unsupported_actions_cancel_the_mcp_request() {
    let schema = json!({"type": "object", "properties": {
        "size": {"type": "string", "enum": ["s", "l"], "enumNames": ["Small"]}
    }});
    let accept = serde_json::from_value(json!({"action": "accept"})).unwrap();
    let (_, answer) = elicit("review", form(&schema), accept, false).await;
    assert_eq!(answer, json!({"action": "cancel"}));

    let unsupported = serde_json::from_value(json!({"action":"_defer"})).unwrap();
    let (prompt, answer) =
        elicit("review", form(&json!({"type": "object", "properties": {}})), unsupported, true).await;
    assert!(prompt.is_some());
    assert_eq!(answer, json!({"action": "cancel"}));
}

#[tokio::test(flavor = "current_thread")]
async fn url_ids_keep_server_and_request_boundaries_even_with_colons() {
    let url = "https://example.com/oauth";
    for (server, request_id) in [("alpha:bravo", "oauth"), ("alpha", "bravo:oauth")] {
        let request = url_request("Authorize", url, request_id);
        let response = serde_json::from_value(json!({"action": "accept"})).unwrap();
        let (prompt, _) = elicit(server, request, response, true).await;
        let ElicitationMode::Url(prompt) = prompt.unwrap().mode else { panic!("expected URL") };
        assert_eq!(prompt.url, url);
        assert_eq!(
            serde_json::from_str::<Value>(&prompt.elicitation_id.0).unwrap(),
            json!(["settings", server, request_id])
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn signing_in_to_an_mcp_server_runs_through_the_client_and_reports_completion() {
    AcpTestHarness::run(|mut harness| async move {
        let auth = FakeAuthServer::start(FakeMcpServer::math()).await;
        harness.add_mcp_server(auth.spec("linear"));
        harness.peer.queue_elicitation_response(serde_json::from_value(json!({"action": "accept"})).unwrap());
        let session = harness.switching().start().await;
        let needs_oauth = wait_for_linear(&mut harness, |status| *status == McpServerStatus::NeedsOAuth).await;
        assert_eq!(needs_oauth, McpServerAuthCapability::OAuth);

        let session_id = session.session_id().0.to_string();
        harness
            .client_cx
            .send_notification(McpRequest::Authenticate {
                session_id: session_id.clone(),
                server_name: "linear".to_string(),
            })
            .unwrap();

        let request = harness.peer.next_elicitation_request().await;
        assert_eq!(source_mcp_server_name(request.meta.as_ref()), Some("linear"));
        let ElicitationMode::Url(prompt) = request.mode else { panic!("sign-in asks the client to open a URL") };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&prompt.elicitation_id.0).unwrap(),
            json!([session_id, "linear", "oauth"])
        );
        complete_authorization(&prompt.url).await;
        let completion = harness.peer.next_elicitation_completion().await;
        assert_eq!(completion.elicitation_id, prompt.elicitation_id);
        wait_for_linear(&mut harness, |status| *status == McpServerStatus::Connected { tool_count: 2 }).await;
        harness.shutdown().await;
    })
    .await;
}

fn form(schema: &Value) -> InputRequest {
    let params: ElicitRequestParams = serde_json::from_value(json!({
        "mode": "form", "message": "Configure", "requestedSchema": schema, "_meta": {"ui": "artifactReview"}
    }))
    .unwrap();
    InputRequest::Elicitation(ElicitRequest::new(params))
}

async fn elicit(
    server: &str,
    request: InputRequest,
    response: acp::CreateElicitationResponse,
    expects_prompt: bool,
) -> (Option<acp::CreateElicitationRequest>, Value) {
    AcpTestHarness::run(|mut harness| async move {
        let input = InputRequiredResult::new(Some(input_requests("settings", request)), Some("waiting".into()));
        let tool = FakeTool::new("configure")
            .responds(FakeToolResponse::new(input))
            .when_state("waiting", FakeToolResponse::text("done"));
        let fake = FakeMcpServer::new().with_tool(tool);
        let provider = FakeLlmProvider::new(vec![
            llm_response().tool_call("configure", &format!("{server}__configure"), &["{}"]).build(),
            llm_response().text(&["done"]).build(),
        ]);
        let id = harness
            .session("settings", provider)
            .mcp_server(ServerSpec::in_process(server, fake.clone()))
            .insert()
            .await;
        harness.peer.queue_elicitation_response(response);
        harness.prompt(&id, "configure").await.unwrap();
        harness.expect_idle(&id, StopReason::EndTurn).await;
        let calls = fake.state().calls_for("configure");
        let [_, resumed] = calls.as_slice() else { panic!("expected one resumed tool call") };
        let answer = resumed.request.input_responses.as_ref().unwrap()["settings"].clone();
        let prompt = if expects_prompt { Some(harness.peer.next_elicitation_request().await) } else { None };
        (prompt, answer)
    })
    .await
}

async fn wait_for_linear(
    harness: &mut AcpTestHarness,
    reached: impl Fn(&McpServerStatus) -> bool,
) -> McpServerAuthCapability {
    loop {
        let statuses = harness.next_mcp_server_statuses().await;
        if let Some(linear) = statuses.iter().find(|entry| entry.name == "linear" && reached(&entry.status)) {
            return linear.auth_capability;
        }
    }
}
