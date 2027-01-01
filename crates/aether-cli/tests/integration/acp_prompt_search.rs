use aether_cli::acp::testing::AcpTestHarness;
use foxfire_acp::aether::{PromptSearchParams, PromptSearchResponse};

#[tokio::test(flavor = "current_thread")]
async fn prompt_search_request_finds_user_prompt_history() {
    AcpTestHarness::run(|harness| async move {
        harness.transcript("s1").prompt("hello world").save();

        let response = search(&harness, "hello").await;

        assert_eq!(response.results.len(), 1);
        let hit = &response.results[0];
        assert_eq!(hit.prompt, "hello world");
        assert_eq!(&hit.prompt[hit.match_start..hit.match_end], "hello");
        assert_eq!(hit.session_id, "s1");
        assert!(!response.truncated);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn prompt_search_request_searches_user_text_only() {
    AcpTestHarness::run(|harness| async move {
        harness.transcript("agent").reply("hello from agent").save();
        harness
            .transcript("media")
            .user(vec![llm::ContentBlock::Image { data: "aW1n".to_string(), mime_type: "image/png".to_string() }])
            .save();
        harness
            .transcript("multi")
            .user(vec![llm::ContentBlock::text("first block"), llm::ContentBlock::text("second block")])
            .save();

        assert_eq!(search(&harness, "agent").await.results.len(), 0);
        assert_eq!(search(&harness, "aW1n").await.results.len(), 0);

        let multi = search(&harness, "second").await;
        assert_eq!(multi.results.len(), 1);
        assert_eq!(multi.results[0].prompt, "first block\nsecond block");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn prompt_search_request_uses_literal_smart_case_unicode_matching() {
    AcpTestHarness::run(|harness| async move {
        harness.transcript("lower").prompt("hello world").save();
        harness.transcript("upper").prompt("HELLO world").save();
        harness.transcript("literal").prompt("hello.world").save();
        harness.transcript("unicode").prompt("café hello").save();

        let literal = search(&harness, "hello.world").await;
        assert_eq!(literal.results.len(), 1);
        assert_eq!(literal.results[0].prompt, "hello.world");

        let lower = search(&harness, "hello").await;
        assert!(lower.results.iter().any(|hit| hit.prompt == "hello world"));
        assert!(lower.results.iter().any(|hit| hit.prompt == "HELLO world"));

        let upper = search(&harness, "Hello").await;
        assert_eq!(upper.results.len(), 0);

        let unicode = search(&harness, "fé").await;
        assert_eq!(unicode.results.len(), 1);
        let hit = &unicode.results[0];
        assert_eq!(&hit.prompt[hit.match_start..hit.match_end], "fé");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn prompt_search_request_limits_results_and_prompt_history() {
    AcpTestHarness::run(|harness| async move {
        let mut transcript = harness.transcript("s1");
        for i in 0..105 {
            transcript = transcript.prompt(&format!("match #{i}"));
        }
        transcript.save();

        let matches = search(&harness, "match").await;
        assert_eq!(matches.results.len(), 20);
        assert!(matches.truncated);
        assert!(matches.results.iter().any(|hit| hit.prompt == "match #104"));

        let old = search(&harness, "match #0").await;
        assert!(old.results.is_empty(), "oldest prompt outside the history window should be ignored");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn prompt_search_request_with_empty_query_returns_no_results() {
    AcpTestHarness::run(|harness| async move {
        harness.transcript("s1").prompt("cached alpha").save();

        let response = search(&harness, "").await;
        assert_eq!(response.results.len(), 0);
        assert!(!response.truncated);
    })
    .await;
}

async fn search(harness: &AcpTestHarness, query: &str) -> PromptSearchResponse {
    harness
        .client_cx
        .send_request(PromptSearchParams { query: query.to_string(), limit: None })
        .block_task()
        .await
        .expect("prompt search succeeds")
}
