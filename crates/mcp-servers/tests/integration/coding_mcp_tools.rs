use crate::common::{CodingWorkspace, McpClientExt, TestResult, call_tool_error, test_error};
use aether_core::events::{AgentEvent, ToolEvent};
use aether_core::testing::test_agent;
use base64::{Engine, prelude::BASE64_STANDARD};
use llm::testing::llm_response;
use mcp_servers::CodingMcp;
use mcp_servers::coding::tools::bash::BashInput;
use mcp_servers::coding::tools::read_file::ReadFileArgs;
use mcp_servers::coding::tools::web_fetch::{HttpResponse, WebFetchInput};
use mcp_servers::testing::{FakeHttpClient, TestWorkspace};
use serde_json::json;
use std::fs::{canonicalize, read_to_string};
use utils::tool_result_truncator::saved_path;

#[tokio::test]
async fn read_file_supports_paging_and_snake_case_arguments() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let path = workspace.write("notes.txt", "line 1\nline 2\nline 3\nline 4\nline 5");
    let result =
        workspace.client.call("read_file", serde_json::json!({ "file_path": path, "offset": 2, "limit": 2 })).await?;
    assert_eq!(result["content"], "    2\tline 2\n    3\tline 3");
    assert_eq!(result["totalLines"], 5);
    assert_eq!(result["linesShown"], 2);
    assert_eq!(result["nextOffset"], 4);
    Ok(())
}

#[tokio::test]
async fn read_file_truncates_long_lines() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let long_path = workspace.write("long.txt", &format!("short\n{}", "x".repeat(2500)));
    let result = workspace
        .client
        .call("read_file", ReadFileArgs { file_path: long_path.to_string_lossy().into(), ..Default::default() })
        .await?;
    assert!(result["content"].as_str().unwrap().contains("[truncated, 2500 bytes total]"));
    Ok(())
}

async fn image_workspace(name: &str, bytes: &[u8]) -> CodingWorkspace {
    CodingWorkspace::with(TestWorkspace::new().file(name, bytes), |root| CodingMcp::new(root)).await
}

#[tokio::test]
async fn read_file_returns_an_image_as_an_image() -> TestResult {
    for (name, bytes, mime_type) in [
        ("shot.png", b"\x89PNG\r\n\x1a\npixels".as_slice(), "image/png"),
        ("photo.jpg", b"\xff\xd8\xffpixels", "image/jpeg"),
        ("anim.gif", b"GIF89apixels", "image/gif"),
        ("mislabelled.txt", b"RIFF\x10\0\0\0WEBPpixels", "image/webp"),
    ] {
        let workspace = image_workspace(name, bytes).await;

        let result = workspace.client.call_raw("read_file", json!({ "file_path": workspace.path(name) })).await?;

        let output = result.structured_content.as_ref().ok_or_else(|| test_error("no structured output"))?;
        assert_eq!(output["mimeType"], mime_type);
        assert_eq!(output["size"], bytes.len());
        assert_eq!(output["content"], "");
        let image = result.content.iter().find_map(|block| block.as_image()).ok_or_else(|| test_error(name))?;
        assert_eq!(image.mime_type, mime_type);
        assert_eq!(BASE64_STANDARD.decode(&image.data)?, bytes);
    }
    Ok(())
}

#[tokio::test]
async fn read_file_rejects_images_too_large_for_a_model() -> TestResult {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(3_750_001, 0);
    let workspace = image_workspace("huge.png", &bytes).await;
    let path = workspace.path("huge.png");

    let error = call_tool_error(&workspace.client, "read_file", json!({ "file_path": path })).await;

    assert!(error.contains("3750001 bytes") && error.contains("limit of 3750000"), "{error}");
    Ok(())
}

#[tokio::test]
async fn images_read_by_the_agent_reach_the_llm_as_images() -> TestResult {
    let bytes = b"\x89PNG\r\n\x1a\npixels";
    let workspace = image_workspace("shot.png", bytes).await;
    let path = workspace.path("shot.png");
    let arguments =
        serde_json::to_string(&ReadFileArgs { file_path: path.to_string_lossy().into(), ..Default::default() })?;

    let events = test_agent()
        .mcp_server("coding", CodingMcp::new(workspace.root()))
        .llm_responses(&[
            llm_response().tool_call("read", "coding__read_file", &[&arguments]).build(),
            llm_response().text(&["saw it"]).build(),
        ])
        .user_text("look at the screenshot")
        .run()
        .await?;

    let media = events
        .iter()
        .find_map(|event| match event {
            AgentEvent::Tool(ToolEvent::Result { result, .. }) => Some(result.media.as_slice()),
            _ => None,
        })
        .ok_or_else(|| test_error("read_file did not return a result"))?;
    assert_eq!(media, [llm::ContentBlock::image(BASE64_STANDARD.encode(bytes), "image/png")]);
    Ok(())
}

#[tokio::test]
async fn full_read_file_pages_reach_the_llm_whole() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let content = (1..=5_000).map(|n| format!("let line_{n} = \"{}\";", "x".repeat(20))).collect::<Vec<_>>();
    let path = workspace.write("big.rs", &content.join("\n"));
    let arguments =
        serde_json::to_string(&ReadFileArgs { file_path: path.to_string_lossy().into(), ..Default::default() })?;

    let events = test_agent()
        .mcp_server("coding", CodingMcp::new(workspace.root()))
        .llm_responses(&[
            llm_response().tool_call("read", "coding__read_file", &[&arguments]).build(),
            llm_response().text(&["read it"]).build(),
        ])
        .user_text("read the file")
        .run()
        .await?;

    let result = events
        .iter()
        .find_map(|event| match event {
            AgentEvent::Tool(ToolEvent::Result { result, .. }) => Some(result.result.as_str()),
            _ => None,
        })
        .ok_or_else(|| test_error("read_file did not return a result"))?;
    assert!(!result.contains("bytes omitted"), "{result}");
    assert!(result.contains("nextOffset"), "{result}");
    Ok(())
}

#[tokio::test]
async fn long_bash_output_keeps_head_and_tail_and_saves_the_full_output() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let result =
        workspace.client.call("bash", BashInput { command: "seq 1 20000".into(), ..Default::default() }).await?;
    let output = result["output"].as_str().unwrap();
    assert!(output.starts_with("1\n2\n3\n"), "{output}");
    assert!(output.ends_with("19999\n20000\n"), "{output}");
    let saved = saved_path(output).ok_or_else(|| test_error("output should name its saved file"))?;
    assert_eq!(read_to_string(saved)?, (1..=20000).map(|n| format!("{n}\n")).collect::<Vec<_>>().concat());
    assert_eq!(result["exitCode"], 0);
    Ok(())
}

#[tokio::test]
async fn long_web_pages_keep_head_and_tail_and_save_the_full_page() -> TestResult {
    let url = "https://example.com/long.txt";
    let page = (1..=20_000).map(|n| format!("line {n}\n")).collect::<Vec<_>>().concat();
    let response = HttpResponse {
        final_url: url.into(),
        status_code: 200,
        body: page.clone(),
        content_type: Some("text/plain".into()),
    };
    let workspace = CodingWorkspace::with_http(FakeHttpClient::default().with_response(url, response)).await;

    let result =
        workspace.client.call("web_fetch", WebFetchInput { url: url.into(), prompt: None, timeout: None }).await?;

    let content = result["content"].as_str().unwrap();
    assert!(content.starts_with("line 1\nline 2\n"), "{content}");
    assert!(content.ends_with("line 19999\nline 20000\n"), "{content}");
    let saved = saved_path(content).ok_or_else(|| test_error("content should name its saved file"))?;
    assert_eq!(read_to_string(saved)?, page);
    Ok(())
}

#[tokio::test]
async fn short_output_is_returned_whole() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let result = workspace.client.call("bash", BashInput { command: "seq 1 3".into(), ..Default::default() }).await?;
    assert_eq!(result["output"], "1\n2\n3\n");
    Ok(())
}

#[tokio::test]
async fn read_file_reports_invalid_and_missing_paths() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let path = workspace.write("present.txt", "present");
    let invalid = workspace.client.call_raw("read_file", serde_json::json!({ "filePath": path, "offset": 0 })).await?;
    assert!(invalid.is_error.unwrap_or(false), "invalid offset should fail: {invalid:?}");
    let missing = workspace
        .client
        .call_raw("read_file", serde_json::json!({ "filePath": workspace.path("missing.txt") }))
        .await?;
    assert!(missing.is_error.unwrap_or(false), "missing file should fail: {missing:?}");
    Ok(())
}

#[tokio::test]
async fn write_file_handles_empty_content_and_overwrites() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let path = workspace.path("nested/output.txt");
    let (result, meta) =
        workspace.client.call_displayed("write_file", serde_json::json!({ "file_path": path, "content": "" })).await?;
    assert_eq!(result["bytesWritten"], 0);
    assert_eq!(result.get("_meta"), None, "display metadata stays out of the model-facing output");
    assert_eq!(meta["file_diff"]["old_text"], serde_json::Value::Null);
    assert_eq!(meta["file_diff"]["new_text"], "");
    workspace
        .client
        .call("read_file", ReadFileArgs { file_path: path.to_string_lossy().into(), ..Default::default() })
        .await?;
    let (result, meta) = workspace
        .client
        .call_displayed("write_file", serde_json::json!({ "filePath": path, "content": "new content" }))
        .await?;
    assert_eq!(result["bytesWritten"], 11);
    assert_eq!(meta["file_diff"]["new_text"], "new content");
    assert_eq!(workspace.read("nested/output.txt")?, "new content");
    Ok(())
}

#[tokio::test]
async fn edit_file_supports_batch_edits_and_response_metadata() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let path = workspace.write("source.txt", "alpha\nbeta\ngamma\n");
    workspace
        .client
        .call("read_file", ReadFileArgs { file_path: path.to_string_lossy().into(), ..Default::default() })
        .await?;
    let (result, meta) = workspace
        .client
        .call_displayed(
            "edit_file",
            serde_json::json!({
                "file_path": path,
                "edits": [
                    { "old_string": "alpha", "new_string": "ALPHA" },
                    { "old_string": "gamma", "new_string": "GAMMA" }
                ]
            }),
        )
        .await?;
    let fields: Vec<_> = result.as_object().into_iter().flat_map(|fields| fields.keys()).collect();
    assert_eq!(fields, ["filePath"], "edit_file should return a minimal success response");
    assert_eq!(meta["file_diff"]["old_text"], "alpha\nbeta\ngamma\n");
    assert_eq!(meta["file_diff"]["new_text"], "ALPHA\nbeta\nGAMMA\n");
    assert_eq!(workspace.read("source.txt")?, "ALPHA\nbeta\nGAMMA\n");
    Ok(())
}

#[tokio::test]
async fn edit_file_applies_each_edit_to_the_result_of_the_previous_one() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let path = workspace.write("source.txt", "foobar\n");
    workspace.client.call("read_file", json!({ "filePath": path })).await?;

    let edits = json!([{ "oldString": "foob", "newString": "X" }, { "oldString": "Xar", "newString": "Y" }]);
    workspace.client.call("edit_file", json!({ "filePath": path, "edits": edits })).await?;

    assert_eq!(workspace.read("source.txt")?, "Y\n");
    Ok(())
}

#[tokio::test]
async fn edit_file_writes_the_edits_that_apply_and_reports_the_ones_that_do_not() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let path = workspace.write("source.txt", "alpha\nbeta\ngamma\n");
    workspace.client.call("read_file", json!({ "filePath": path })).await?;

    let edits = json!([
        { "oldString": "alpha", "newString": "ALPHA" },
        { "oldString": "missing", "newString": "x" },
        { "oldString": "gamma", "newString": "GAMMA" }
    ]);
    let error = call_tool_error(&workspace.client, "edit_file", json!({ "filePath": path, "edits": edits })).await;

    assert_eq!(workspace.read("source.txt")?, "ALPHA\nbeta\nGAMMA\n");
    assert!(error.contains("edits[1]: oldString not found"), "{error}");
    assert!(!error.contains("edits[0]") && !error.contains("edits[2]"), "{error}");
    Ok(())
}

#[tokio::test]
async fn edit_file_writes_nothing_when_no_edit_applies() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let path = workspace.write("source.txt", "alpha\n");
    workspace.client.call("read_file", json!({ "filePath": path })).await?;

    let edits = json!([{ "oldString": "missing", "newString": "x" }, { "oldString": "absent", "newString": "y" }]);
    let error = call_tool_error(&workspace.client, "edit_file", json!({ "filePath": path, "edits": edits })).await;

    assert_eq!(workspace.read("source.txt")?, "alpha\n");
    assert!(error.contains("edits[0]") && error.contains("edits[1]"), "{error}");
    Ok(())
}

#[tokio::test]
async fn file_tools_locate_the_file_and_line_they_start_at() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let path = workspace.write("source.txt", "alpha\nbeta\ngamma\n");
    let at = |line: Option<u32>| match line {
        Some(line) => serde_json::json!([{ "path": path, "line": line }]),
        None => serde_json::json!([{ "path": path }]),
    };

    let (_, meta) = workspace.client.call_displayed("read_file", serde_json::json!({ "filePath": path })).await?;
    assert_eq!(meta["locations"], at(None));
    let (_, meta) =
        workspace.client.call_displayed("read_file", serde_json::json!({ "filePath": path, "offset": 2 })).await?;
    assert_eq!(meta["locations"], at(Some(2)));
    let edits = serde_json::json!([{ "old_string": "gamma", "new_string": "GAMMA" }]);
    let (_, meta) =
        workspace.client.call_displayed("edit_file", serde_json::json!({ "filePath": path, "edits": edits })).await?;
    assert_eq!(meta["locations"], at(Some(3)), "an edit starts at its first changed line");
    Ok(())
}

#[tokio::test]
async fn test_bash_pwd_uses_workspace_root() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let parsed = workspace.client.call("bash", BashInput { command: "pwd".to_string(), ..Default::default() }).await?;
    let pwd = parsed["output"].as_str().ok_or_else(|| test_error("Expected output string"))?.trim();
    assert_eq!(canonicalize(pwd)?, canonicalize(workspace.root())?);
    Ok(())
}

#[tokio::test]
async fn coding_tool_catalog_advertises_presentation_kinds() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let catalog = workspace.client.list_tools().await?;
    for (name, kind) in [
        ("read_file", "read"),
        ("write_file", "edit"),
        ("edit_file", "edit"),
        ("bash", "execute"),
        ("web_fetch", "fetch"),
    ] {
        let tool = catalog.iter().find(|tool| tool.name == name).expect("tool is listed");
        let actual = tool.meta.as_ref().and_then(|meta| meta.0.get("aether-agent.io/tool-kind"));
        assert_eq!(actual, Some(&json!(kind)), "advertised kind for {name}");
    }
    Ok(())
}

#[tokio::test]
async fn coding_tool_catalog_uses_bash_for_search_and_directory_listings() -> TestResult {
    let workspace = CodingWorkspace::new().await;
    let catalog = workspace.client.list_tools().await?;
    let names: Vec<_> = catalog.iter().map(|tool| tool.name.as_ref()).collect();
    for retained in ["bash", "read_file", "write_file", "edit_file"] {
        assert!(names.contains(&retained), "missing tool {retained}: {names:?}");
    }
    for removed in ["find", "grep", "ast_grep", "list_files", "lsp_document", "lsp_workspace_search"] {
        assert!(!names.contains(&removed), "unexpected removed tool {removed}: {names:?}");
    }
    Ok(())
}

#[tokio::test]
async fn lsp_tools_are_listed_and_described_only_when_lsp_is_enabled() -> TestResult {
    for (workspace, lsp) in
        [(CodingWorkspace::new().await, false), (CodingWorkspace::with_lsp(TestWorkspace::new()).await, true)]
    {
        let names: Vec<_> =
            workspace.client.list_tools().await?.into_iter().map(|tool| tool.name.to_string()).collect();
        let instructions = workspace.client.instructions().unwrap_or_default();

        for tool in ["lsp_check_errors", "lsp_symbol", "lsp_rename"] {
            assert_eq!(names.iter().any(|name| name == tool), lsp, "lsp={lsp} {tool}: {names:?}");
            assert_eq!(instructions.contains(tool), lsp, "lsp={lsp} {tool}: {instructions}");
        }
        assert!(!names.iter().any(|name| name == "web_search"), "no searcher was configured: {names:?}");
    }
    Ok(())
}
