//! The reviewer's authority over one team board, exercised through the real `CoreHost` against a
//! real SQLite database: structured findings persist, the board revision is a compare-and-set, a
//! task owner can never approve its own work, and correction rounds are bounded.
//!
//! No model is involved: every step is the same host call an agent's tool call makes, so a failure
//! is a failure of the contract rather than of a scripted conversation.

use std::sync::Arc;

use rally_core::{app::App, host::CoreHost, session::CreateInput};
use rally_schema::types::LocationRef;
use rally_tools::host::{
    TeamReviewFinding, TeamReviewSeverity, TeamReviewStatus, TeamReviewUpdate, ToolHost,
};
use serde_json::{Value, json};

fn global(root: &std::path::Path) -> rally_util::Global {
    rally_util::Global {
        home: root.to_path_buf(),
        data: root.join("data"),
        cache: root.join("cache"),
        config: root.join("config"),
        state: root.join("state"),
        tmp: root.join("tmp"),
        bin: root.join("bin"),
        log: root.join("log"),
        repos: root.join("repos"),
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    app: Arc<App>,
    host: CoreHost,
    lead: String,
    owner: String,
    reviewer: String,
    generation: String,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("temporary fixture");
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).expect("project directory");
    let app = App::new(
        global(dir.path()),
        rally_storage::Database::memory().expect("memory database"),
        "team-review-test",
    );
    let lead = app
        .sessions
        .create(CreateInput {
            location: Some(LocationRef { directory: project.display().to_string(), workspace_id: None }),
            title: Some("Lead".into()),
            ..Default::default()
        })
        .await
        .expect("lead session")
        .id;
    let owner = app
        .sessions
        .create(CreateInput {
            parent_id: Some(lead.clone()),
            title: Some("owner".into()),
            ..Default::default()
        })
        .await
        .expect("owner session")
        .id;
    // The collaboration role comes from the selected agent identity, so the reviewer session must
    // actually run the `reviewer` agent.
    let reviewer = app
        .sessions
        .create(CreateInput {
            parent_id: Some(lead.clone()),
            title: Some("reviewer".into()),
            agent: Some("reviewer".into()),
            ..Default::default()
        })
        .await
        .expect("reviewer session")
        .id;
    let host = CoreHost { app: app.clone(), skills: Arc::default(), mcp: None, location: None, engine: None };
    let generation = host.team_open(&lead, &lead, 64, 16).await.expect("open team").id;
    host.team_admit_member(&lead, &generation, &lead, &owner).await.expect("admit owner");
    host.team_admit_member(&lead, &generation, &lead, &reviewer).await.expect("admit reviewer");
    Fixture { _dir: dir, app, host, lead, owner, reviewer, generation }
}

fn finding(path: &str, line: u64, title: &str) -> TeamReviewFinding {
    TeamReviewFinding {
        severity: TeamReviewSeverity::Blocking,
        title: title.into(),
        details: format!("{path}:{line} does not match the task contract"),
        path: Some(path.into()),
        line: Some(line),
    }
}

fn review(status: TeamReviewStatus, summary: &str, findings: Vec<TeamReviewFinding>) -> TeamReviewUpdate {
    TeamReviewUpdate { status, summary: summary.into(), findings }
}

impl Fixture {
    async fn create_task(&self) -> u64 {
        self.host
            .team_task_create(
                &self.lead,
                &self.generation,
                &self.lead,
                json!({"title": "Rate limit the quote endpoint", "writeScopes": ["src/quote.rs"]}),
            )
            .await
            .expect("create task")
            .task["id"]
            .as_u64()
            .expect("task id")
    }

    /// Claim the task as its owner and submit it for review (HO-30: `complete` needs an
    /// approved review or a recorded waiver, so a review test prepares a `submitted` task).
    async fn claim_and_submit(&self, id: u64, expected_revision: u64) -> rally_tools::host::TeamTaskMutation {
        let claimed = self
            .host
            .team_task_claim(&self.lead, &self.generation, id, &self.owner, expected_revision)
            .await
            .expect("claim task");
        self.host
            .team_task_update(
                &self.lead,
                &self.generation,
                id,
                &self.owner,
                json!({"expectedRevision": claimed.task["revision"], "status": "submitted"}),
            )
            .await
            .expect("submit task for review")
    }

    async fn review(
        &self,
        id: u64,
        board: u64,
        status: TeamReviewStatus,
        summary: &str,
        findings: Vec<TeamReviewFinding>,
    ) -> Result<rally_tools::host::TeamTaskMutation, String> {
        self.review_as(&self.reviewer, id, board, status, summary, findings).await
    }

    async fn review_as(
        &self,
        caller: &str,
        id: u64,
        board: u64,
        status: TeamReviewStatus,
        summary: &str,
        findings: Vec<TeamReviewFinding>,
    ) -> Result<rally_tools::host::TeamTaskMutation, String> {
        self.host
            .team_review_update(&self.lead, &self.generation, caller, id, board, review(status, summary, findings))
            .await
    }
}

/// Round-trip the review row: the reviewer's identity and round metadata are host-owned, while the
/// findings it submitted survive as structured records, not prose.
#[tokio::test]
async fn a_blocking_review_persists_its_findings_and_returns_the_task_to_the_queue() {
    let f = fixture().await;
    let id = f.create_task().await;
    let submitted = f.claim_and_submit(id, 0).await;
    let board = submitted.board_revision;

    let stale = f
        .review(id, board - 1, TeamReviewStatus::ChangesRequested, "Not done", vec![finding("src/quote.rs", 42, "the limiter is never consulted")])
        .await
        .expect_err("a stale board revision must be refused");
    assert!(stale.contains("TEAM_BOARD_STALE_REVISION"), "{stale}");
    assert!(stale.contains(&format!("at revision {board}")), "the refusal names the current revision: {stale}");

    let reviewed = f
        .review(id, board, TeamReviewStatus::ChangesRequested, "Not done", vec![finding("src/quote.rs", 42, "the limiter is never consulted")])
        .await
        .expect("review");
    assert!(reviewed.board_revision > board, "a review is a board mutation");
    let task = &reviewed.task;
    assert_eq!(task["status"].as_str(), Some("pending"), "a requested correction returns the task to the queue");
    assert_eq!(task["ownerSession"], Value::Null);
    let stored = &task["review"];
    assert_eq!(stored["status"].as_str(), Some("changes_requested"));
    assert_eq!(stored["round"].as_u64(), Some(1));
    assert_eq!(stored["correctionRounds"].as_u64(), Some(1));
    assert_eq!(stored["reviewerSessionID"].as_str(), Some(f.reviewer.as_str()));
    assert_eq!(stored["reviewer"].as_str(), Some("reviewer"));
    let findings = stored["findings"].as_array().expect("findings");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["severity"].as_str(), Some("blocking"));
    assert_eq!(findings[0]["status"].as_str(), Some("open"));
    assert_eq!(findings[0]["path"].as_str(), Some("src/quote.rs"));
    assert_eq!(findings[0]["line"].as_u64(), Some(42));
    assert!(findings[0]["id"].as_str().is_some_and(|id| !id.is_empty()), "each finding gets its own id");

    // Nothing may silently overwrite a stale review: the board revision is the CAS token.
    let replay = f.review(id, board, TeamReviewStatus::Approved, "Looks fine", vec![]).await;
    let replay = replay.expect_err("a review on the old row must not overwrite the new one");
    assert!(replay.contains("TEAM_REVIEW_NOT_READY") || replay.contains("TEAM_BOARD_STALE_REVISION"), "{replay}");
}

/// The reviewer cannot repair what it judges, and it cannot approve a task it worked on.
#[tokio::test]
async fn a_task_owner_cannot_review_its_own_task_even_through_owner_history() {
    let f = fixture().await;
    let id = f.create_task().await;
    let done = f.claim_and_submit(id, 0).await;

    let denied = f
        .review_as(&f.owner, id, done.board_revision, TeamReviewStatus::Approved, "Mine", vec![])
        .await
        .expect_err("a teammate cannot review");
    assert!(denied.contains("TEAM_REVIEW_DENIED"), "{denied}");

    // A reviewer cannot claim a task, so a reviewer id only reaches ownerHistory through a forged
    // or corrupted row. The defence must hold for that row too: this is the fixture, not a path.
    let key = format!("team:{}:task:{}", f.lead, id);
    forge_owner_history(&f.app, &key, &f.reviewer);

    let self_review = f
        .review(id, done.board_revision, TeamReviewStatus::Approved, "Looks good to me", vec![])
        .await
        .expect_err("a past owner cannot approve its own task");
    assert!(self_review.contains("TEAM_REVIEW_SELF_APPROVAL"), "{self_review}");
}

fn forge_owner_history(app: &App, key: &str, session: &str) {
    app.db
        .with(|c| {
            let raw: String = c.query_row("SELECT value FROM kv WHERE key = ?", [key], |row| row.get(0))?;
            let mut row: Value = serde_json::from_str(&raw).expect("task row is JSON");
            let mut history = row.get("ownerHistory").and_then(Value::as_array).cloned().unwrap_or_default();
            history.push(json!(session));
            row["ownerHistory"] = Value::Array(history);
            c.execute("UPDATE kv SET value = ? WHERE key = ?", [row.to_string(), key.to_string()])
        })
        .expect("forge owner history");
}

/// Three correction cycles are the bound; after that only a terminal verdict can close the review.
#[tokio::test]
async fn correction_rounds_are_bounded_and_a_terminal_review_closes_the_task() {
    let f = fixture().await;
    let id = f.create_task().await;
    let mut done = f.claim_and_submit(id, 0).await;
    for round in 1..=3u64 {
        let reviewed = f
            .review(id, done.board_revision, TeamReviewStatus::ChangesRequested, &format!("Round {round}"), vec![finding("src/quote.rs", round, "still wrong")])
            .await
            .expect("changes requested");
        assert_eq!(reviewed.task["review"]["correctionRounds"].as_u64(), Some(round));
        assert_eq!(reviewed.task["review"]["round"].as_u64(), Some(round));
        let revision = reviewed.task["revision"].as_u64().expect("task revision");
        done = f.claim_and_submit(id, revision).await;
    }

    let refused = f
        .review(id, done.board_revision, TeamReviewStatus::ChangesRequested, "Round 4", vec![finding("src/quote.rs", 4, "still wrong")])
        .await
        .expect_err("a fourth correction cycle is refused");
    assert!(refused.contains("TEAM_REVIEW_ROUND_LIMIT"), "{refused}");

    let approved = f
        .review(id, done.board_revision, TeamReviewStatus::Approved, "Finally correct", vec![])
        .await
        .expect("a terminal verdict is still allowed");
    assert_eq!(approved.task["review"]["status"].as_str(), Some("approved"));

    let terminal = f
        .review(id, approved.board_revision, TeamReviewStatus::Approved, "Again", vec![])
        .await
        .expect_err("a terminal review cannot be replaced");
    assert!(terminal.contains("TEAM_REVIEW_TERMINAL"), "{terminal}");
}

/// Isolation is enforced by the host, not only by the tool descriptions: a reviewer cannot claim,
/// message, write or mutate the board, and an approval cannot smuggle a blocking finding.
#[tokio::test]
async fn a_reviewer_is_isolated_read_only_and_cannot_join_the_message_bus() {
    let f = fixture().await;
    let id = f.create_task().await;

    let claim = f
        .host
        .team_task_claim(&f.lead, &f.generation, id, &f.reviewer, 0)
        .await
        .expect_err("a reviewer cannot claim work");
    assert!(claim.contains("TEAM_REVIEWER_READ_ONLY"), "{claim}");

    let message = f
        .host
        .team_message_send(&f.lead, &f.generation, &f.reviewer, &f.owner, "hello")
        .await
        .expect_err("a reviewer is isolated from team messages");
    assert!(message.contains("TEAM_REVIEWER_ISOLATED"), "{message}");

    let write = f.host.team_write_begin(&f.reviewer, &[std::path::PathBuf::from("/tmp/team-review-proof.txt")]).await;
    let Err(write) = write else { panic!("a reviewer must never receive a write permit") };
    assert!(write.contains("TEAM_REVIEWER_READ_ONLY"), "{write}");

    let update = f
        .host
        .team_task_update(&f.lead, &f.generation, id, &f.reviewer, json!({"expectedRevision": 0, "title": "x"}))
        .await
        .expect_err("a reviewer cannot mutate the board");
    assert!(update.contains("TEAM_REVIEWER_READ_ONLY"), "{update}");

    let invalid = f
        .review(id, 0, TeamReviewStatus::Approved, "Looks fine", vec![finding("src/quote.rs", 3, "but this is blocking")])
        .await
        .expect_err("an approval cannot carry a blocking finding");
    assert!(invalid.contains("TEAM_REVIEW_INVALID"), "{invalid}");
}
