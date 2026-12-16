use aether_cli::acp::testing::AcpTestHarness;
use aether_cli::workspace::testing::init_repo;
use agent_client_protocol::v2::schema::AbsolutePath;
use clankerdiff_core::{DiffScope, RepositoryAction, ReviewTarget};
use clankerdiff_protocol::client::ClientCommand;
use clankerdiff_protocol::shared::{DocumentUpdate, Event, FileEntry, LIVE_PROTOCOL_VERSION};
use foxfire_acp::aether::{GitDiffClosePayload, GitDiffCommandPayload, WorkspaceStatusPayload};
use std::fs;
use utils::testing::{git, git_commit};

#[tokio::test(flavor = "current_thread")]
async fn git_diff_open_publishes_snapshot_over_duplex() {
    AcpTestHarness::run(|mut harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        fs::write(repo.join("changed.txt"), "edited\n").unwrap();
        harness.append_stored_session_in("s1", "2026-05-01T00:00:00Z", &repo);
        live(&harness, "s1", &repo).await;

        initialize(&harness, "s1", DiffScope::Both);
        assert!(matches!(next_event(&mut harness).await, Event::Initialize { .. }));
        let Event::Document(update) = next_event(&mut harness).await else {
            panic!("open must publish a document");
        };
        assert_eq!(update.target, DiffScope::Both.into());
        assert!(
            changed_paths(&update).iter().any(|path| path == "changed.txt"),
            "unexpected files: {:?}",
            changed_paths(&update)
        );
        let Event::Files(files) = next_event(&mut harness).await else {
            panic!("open must list the worktree's files");
        };
        assert!(files.iter().any(|path| path.as_str() == "changed.txt"), "unexpected listing: {files:?}");
        close(&harness, "s1");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn git_diff_serves_committed_and_local_changes_from_the_merge_base() -> super::TestResult {
    AcpTestHarness::run(|mut harness| async move {
        let tmp = tempfile::tempdir()?;
        let repo = init_repo(tmp.path(), "repo");
        let base = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["checkout", "-b", "feature"]);
        fs::write(repo.join("committed.txt"), "branch edit\n")?;
        git_commit(&repo, "branch work");
        fs::write(repo.join("local.txt"), "local edit\n")?;
        harness.append_stored_session_in("s1", "2026-05-01T00:00:00Z", &repo);
        live(&harness, "s1", &repo).await;

        initialize(&harness, "s1", DiffScope::Both);
        assert!(matches!(next_event(&mut harness).await, Event::Initialize { .. }));
        let Event::Document(initial) = next_event(&mut harness).await else {
            panic!("open must publish a document");
        };
        let stack = initial.commits.as_ref().ok_or("missing commit stack")?;
        assert_eq!(stack.base_commit.as_ref().map(ToString::to_string), Some(base));
        assert_eq!(changed_paths(&initial), ["local.txt"]);

        send(&harness, "s1", ClientCommand::SetTarget(ReviewTarget::Branch));
        let branch = command_document(&mut harness).await;
        assert_eq!(branch.target, ReviewTarget::Branch);
        let mut paths = changed_paths(&branch);
        paths.sort();
        assert_eq!(paths, ["committed.txt", "local.txt"]);
        Ok(())
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn git_diff_refresh_tracks_scope_and_reports_status_ref() {
    AcpTestHarness::run(|mut harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        fs::write(repo.join("committed.txt"), "working edit\n").unwrap();
        git(&repo, &["add", "committed.txt"]);
        harness.append_stored_session_in("s1", "2026-05-01T00:00:00Z", &repo);
        live(&harness, "s1", &repo).await;

        initialize(&harness, "s1", DiffScope::Both);
        let _ = next_event(&mut harness).await;
        let _ = next_event(&mut harness).await;
        let _ = next_event(&mut harness).await;

        send(&harness, "s1", ClientCommand::SetTarget(DiffScope::Staged.into()));
        let update = command_document(&mut harness).await;
        assert_eq!(update.target, DiffScope::Staged.into());
        assert!(changed_paths(&update).iter().any(|path| path == "committed.txt"), "staged change must be visible");

        let status = harness
            .client_cx
            .send_request(WorkspaceStatusPayload { session_id: "s1".to_string() })
            .block_task()
            .await
            .expect("status succeeds");
        assert_ne!(status.display_dir, "");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn git_diff_apply_stage_commit_reaches_clean_tree() {
    AcpTestHarness::run(|mut harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        fs::write(repo.join("file.txt"), "two\n").unwrap();
        harness.append_stored_session_in("s1", "2026-05-01T00:00:00Z", &repo);
        live(&harness, "s1", &repo).await;

        initialize(&harness, "s1", DiffScope::Both);
        let _ = next_event(&mut harness).await;
        let _ = next_event(&mut harness).await;
        let _ = next_event(&mut harness).await;

        send(&harness, "s1", ClientCommand::Apply(RepositoryAction::StageAll));
        command_document(&mut harness).await;

        send(&harness, "s1", ClientCommand::Apply(RepositoryAction::Commit { message: "update".to_string() }));
        let update = command_document(&mut harness).await;
        assert!(update.files.is_empty(), "committed tree must be clean");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn git_diff_open_outside_repository_reports_not_repository() {
    AcpTestHarness::run(|mut harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        harness.append_stored_session_in("s1", "2026-05-01T00:00:00Z", tmp.path());
        live(&harness, "s1", tmp.path()).await;

        initialize(&harness, "s1", DiffScope::Both);
        let Event::Error(error) = next_event(&mut harness).await else { panic!("expected an error event") };
        assert!(error.message.contains("not inside a Git worktree"), "unexpected message: {}", error.message);

        let status = harness
            .client_cx
            .send_request(WorkspaceStatusPayload { session_id: "s1".to_string() })
            .block_task()
            .await
            .expect("status succeeds outside a repo");
        assert_eq!(status.git_ref, None);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn git_diff_commands_for_unknown_sessions_are_ignored() {
    AcpTestHarness::run(|mut harness| async move {
        let tmp = tempfile::tempdir().unwrap();
        let repo = init_repo(tmp.path(), "repo");
        fs::write(repo.join("changed.txt"), "edited\n").unwrap();
        harness.append_stored_session_in("s1", "2026-05-01T00:00:00Z", &repo);
        live(&harness, "s1", &repo).await;

        initialize(&harness, "missing", DiffScope::Both);
        initialize(&harness, "s1", DiffScope::Both);

        let first = next_event(&mut harness).await;
        assert!(matches!(first, Event::Initialize { .. }), "the unknown session must not answer, got {first:?}");
        assert!(matches!(next_event(&mut harness).await, Event::Document(_)));
    })
    .await;
}

async fn live(harness: &AcpTestHarness, session_id: &str, cwd: &std::path::Path) {
    use agent_client_protocol::v2::schema::ResumeSessionRequest;
    harness
        .client_cx
        .send_request(ResumeSessionRequest::new(session_id, AbsolutePath::new(cwd)))
        .block_task()
        .await
        .expect("resume session for git diff");
}

fn initialize(harness: &AcpTestHarness, session_id: &str, scope: DiffScope) {
    send(
        harness,
        session_id,
        ClientCommand::Initialize { protocol_version: LIVE_PROTOCOL_VERSION, target: scope.into() },
    );
}

fn close(harness: &AcpTestHarness, session_id: &str) {
    harness
        .client_cx
        .send_notification(GitDiffClosePayload { session_id: session_id.to_string() })
        .expect("close sends");
}

fn send(harness: &AcpTestHarness, session_id: &str, command: ClientCommand) {
    harness
        .client_cx
        .send_notification(GitDiffCommandPayload { session_id: session_id.to_string(), command })
        .expect("git diff command sends");
}

async fn next_event(harness: &mut AcpTestHarness) -> Event<DocumentUpdate> {
    harness.peer.next_git_diff_notification().await.event
}

/// Returns the last document published before a command's successful result.
/// The repository watcher can publish its own documents while a command runs.
async fn command_document(harness: &mut AcpTestHarness) -> DocumentUpdate {
    let mut document = None;
    loop {
        match next_event(harness).await {
            Event::Document(update) => document = Some(update),
            Event::RequestResult(result) => {
                result.expect("command succeeds");
                return document.expect("command must publish a document before its result");
            }
            _ => {}
        }
    }
}

fn changed_paths(update: &DocumentUpdate) -> Vec<String> {
    update
        .files
        .iter()
        .map(|entry| match entry {
            FileEntry::Changed(file) => file.path.as_str().to_string(),
            FileEntry::Unchanged(path) => path.as_str().to_string(),
        })
        .collect()
}
