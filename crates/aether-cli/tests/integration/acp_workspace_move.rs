use aether_cli::acp::testing::AcpTestHarness;
use aether_cli::workspace::DirectoryCloner;
use aether_cli::workspace::testing::{StdCopyCloner, init_repo};
use agent_client_protocol::v2::schema::{ListSessionsRequest, StopReason};
use foxfire_acp::aether::{
    WorkspaceListParams, WorkspaceListResponse, WorkspaceMoveParams, WorkspaceMoveResponse, WorkspaceMoveTarget,
};
use std::fs;
use utils::testing::{git, git_commit};

#[tokio::test(flavor = "current_thread")]
async fn workspace_list_registers_source_repo_and_marks_it_current() {
    AcpTestHarness::run(|harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        let sub = repo.join("sub");
        fs::create_dir_all(&sub).unwrap();
        harness.transcript("s1").cwd(&sub).save();

        let response = list(&harness, "s1").await;

        assert_eq!(response.workspaces.len(), 1);
        let entry = &response.workspaces[0];
        assert!(entry.is_current);
        assert_eq!(entry.path, repo.canonicalize().unwrap());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn workspace_move_to_new_sibling_clones_changes_and_resets_source() {
    AcpTestHarness::run(|harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        harness.transcript("s1").cwd(&repo).save();

        fs::write(repo.join("committed.txt"), "modified\n").unwrap();
        git(&repo, &["add", "committed.txt"]);
        fs::write(repo.join("untracked.txt"), "new file\n").unwrap();

        let response = move_workspace(&harness, "s1", WorkspaceMoveTarget::New { name: "repo-2".to_string() })
            .await
            .expect("move succeeds");

        let clone = tmp.path().join("repo-2");
        assert_eq!(response.new_cwd, clone.canonicalize().unwrap());
        assert_eq!(fs::read_to_string(clone.join("committed.txt")).unwrap(), "modified\n");
        assert_eq!(fs::read_to_string(clone.join("untracked.txt")).unwrap(), "new file\n");
        assert!(git(&repo, &["status", "--porcelain"]).is_empty(), "source should be clean after move");

        let sessions =
            harness.client_cx.send_request(ListSessionsRequest::new()).block_task().await.expect("list sessions");
        let session = sessions.sessions.iter().find(|s| s.session_id.0.as_ref() == "s1").expect("session exists");
        assert_eq!(session.cwd.0, response.new_cwd);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn workspace_move_to_existing_clean_target_applies_changes() {
    AcpTestHarness::run(|harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        let clone = tmp.path().join("clone");
        StdCopyCloner.clone_dir(&repo, &clone).unwrap();
        harness.transcript("s1").cwd(&repo).save();

        fs::write(repo.join("committed.txt"), "edited\n").unwrap();

        let response = move_workspace(&harness, "s1", WorkspaceMoveTarget::Existing { path: clone.clone() })
            .await
            .expect("move succeeds");

        assert_eq!(response.new_cwd, clone.canonicalize().unwrap());
        assert_eq!(fs::read_to_string(clone.join("committed.txt")).unwrap(), "edited\n");
        assert!(git(&repo, &["status", "--porcelain"]).is_empty(), "source should be clean after move");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn workspace_move_to_existing_target_on_different_head_fails_actionably() {
    AcpTestHarness::run(|harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        let clone = tmp.path().join("clone");
        StdCopyCloner.clone_dir(&repo, &clone).unwrap();
        harness.transcript("s1").cwd(&repo).save();

        fs::write(clone.join("target-only.txt"), "target commit\n").unwrap();
        git_commit(&clone, "target diverges");
        fs::write(repo.join("committed.txt"), "edited\n").unwrap();

        let error = move_workspace(&harness, "s1", WorkspaceMoveTarget::Existing { path: clone })
            .await
            .expect_err("move should fail");

        assert!(error.to_string().contains("different commit"), "unexpected error: {error}");
        assert_eq!(fs::read_to_string(repo.join("committed.txt")).unwrap(), "edited\n");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn workspace_move_to_dirty_target_fails_and_leaves_source_untouched() {
    AcpTestHarness::run(|harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        let clone = tmp.path().join("clone");
        StdCopyCloner.clone_dir(&repo, &clone).unwrap();
        harness.transcript("s1").cwd(&repo).save();

        fs::write(repo.join("committed.txt"), "edited\n").unwrap();
        fs::write(clone.join("dirty.txt"), "target change\n").unwrap();

        let error = move_workspace(&harness, "s1", WorkspaceMoveTarget::Existing { path: clone })
            .await
            .expect_err("move should fail");

        assert!(error.to_string().contains("uncommitted changes"), "unexpected error: {error}");
        assert_eq!(fs::read_to_string(repo.join("committed.txt")).unwrap(), "edited\n");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn workspace_move_rejects_workspace_from_different_repository() {
    AcpTestHarness::run(|harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        let other = init_repo(tmp.path(), "other");
        harness.transcript("s1").cwd(&repo).save();

        let error = move_workspace(&harness, "s1", WorkspaceMoveTarget::Existing { path: other })
            .await
            .expect_err("move should fail");

        assert!(error.to_string().contains("different repository"), "unexpected error: {error}");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn workspace_move_rejects_invalid_new_names() {
    AcpTestHarness::run(|harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        init_repo(tmp.path(), "taken");
        harness.transcript("s1").cwd(&repo).save();

        for name in ["", "a/b", "..", "taken"] {
            let result = move_workspace(&harness, "s1", WorkspaceMoveTarget::New { name: name.to_string() }).await;
            assert!(result.is_err(), "name {name:?} should be rejected");
        }
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn workspace_list_omits_deleted_workspaces() {
    AcpTestHarness::run(|harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        harness.transcript("s1").cwd(&repo).save();

        move_workspace(&harness, "s1", WorkspaceMoveTarget::New { name: "repo-2".to_string() })
            .await
            .expect("move succeeds");
        harness.transcript("s2").cwd(&repo).save();
        assert_eq!(list(&harness, "s2").await.workspaces.len(), 2);

        fs::remove_dir_all(tmp.path().join("repo-2")).unwrap();

        let response = list(&harness, "s2").await;
        assert_eq!(response.workspaces.len(), 1);
        assert!(response.workspaces[0].is_current);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn workspace_move_relocates_session_to_matching_subdirectory() {
    AcpTestHarness::run(|harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        let sub = repo.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("file.txt"), "content\n").unwrap();
        git_commit(&repo, "add subdir");
        harness.transcript("s1").cwd(&sub).save();

        let response = move_workspace(&harness, "s1", WorkspaceMoveTarget::New { name: "repo-2".to_string() })
            .await
            .expect("move succeeds");

        assert_eq!(response.new_cwd, tmp.path().join("repo-2").canonicalize().unwrap().join("sub"));
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn live_workspace_move_stops_old_actor_and_allows_restore_in_new_cwd() {
    AcpTestHarness::run(|mut harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        let live = harness.transcript("live").cwd(&repo).save();
        harness.resume_in(&live, &repo).await;
        let moved = move_workspace(&harness, "live", WorkspaceMoveTarget::New { name: "moved".into() })
            .await
            .expect("move live workspace");
        assert!(harness.prompt(&live, "old actor").await.is_err(), "move must remove the old actor");
        harness.resume_in(&live, &moved.new_cwd).await;
        harness.prompt(&live, "new workspace").await.expect("prompt restored actor");
        harness.expect_idle(&live, StopReason::EndTurn).await;
        harness.resume_agent().assert_saw(&["new workspace"]);
        harness.shutdown().await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn live_workspace_move_keeps_every_event_persisted_before_the_move() {
    AcpTestHarness::run(|mut harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        let live = harness.transcript("live").cwd(&repo).save();
        harness.resume_in(&live, &repo).await;
        harness.prompt(&live, "before the move").await.expect("prompt accepted");
        harness.expect_idle(&live, StopReason::EndTurn).await;
        let persisted = harness.stored_events(&live);

        move_workspace(&harness, "live", WorkspaceMoveTarget::New { name: "moved".into() })
            .await
            .expect("move live workspace");

        assert!(harness.prompt(&live, "after the move").await.is_err(), "move must remove the old actor");
        assert_eq!(harness.stored_events(&live), persisted);
        harness.shutdown().await;
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn failed_and_unrelated_moves_preserve_live_actor() {
    AcpTestHarness::run(|mut harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        harness.transcript("other").cwd(&repo).save();
        let active = harness.transcript("active").cwd(&repo).save();
        harness.resume_in(&active, &repo).await;
        assert!(move_workspace(&harness, &active.0, WorkspaceMoveTarget::New { name: "..".into() }).await.is_err());
        move_workspace(&harness, "other", WorkspaceMoveTarget::New { name: "moved".into() })
            .await
            .expect("move unrelated saved session");
        harness.prompt(&active, "still here").await.expect("original actor still accepts prompts");
        harness.expect_idle(&active, StopReason::EndTurn).await;
        harness.resume_agent().assert_saw(&["still here"]);
        harness.shutdown().await;
    })
    .await;
}

async fn list(harness: &AcpTestHarness, session_id: &str) -> WorkspaceListResponse {
    harness
        .client_cx
        .send_request(WorkspaceListParams { session_id: session_id.to_string() })
        .block_task()
        .await
        .expect("workspace list succeeds")
}

async fn move_workspace(
    harness: &AcpTestHarness,
    session_id: &str,
    target: WorkspaceMoveTarget,
) -> Result<WorkspaceMoveResponse, agent_client_protocol::Error> {
    harness
        .client_cx
        .send_request(WorkspaceMoveParams { session_id: session_id.to_string(), target })
        .block_task()
        .await
}
