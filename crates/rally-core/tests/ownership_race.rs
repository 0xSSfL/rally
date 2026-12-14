//! Ownership under concurrency (team-collaboration roadmap, capability 2).
//!
//! Two admitted workers race to claim the same path and write the same file, and the ownership
//! guarantees are checked against the real `CoreHost` over a real SQLite database:
//!
//! - exactly one exclusive owner at a time; the loser gets a typed refusal, never the file;
//! - the write permit holds the generation fence across the actual filesystem mutation, so a
//!   revoking board update cannot slip between authorization and write (no TOCTOU window);
//! - a task-owned reservation cannot be overwritten by a generic claim;
//! - a claim transfers only from the Lead, and only to an admitted member;
//! - a dependency-blocked task can neither be claimed nor written.
//!
//! Environment isolation follows `team_collaboration_runtime.rs`: this test executable has one
//! test, so the process-wide `Global::acquire` reads a private HOME/XDG set.
//!
//! Every wait is bounded. The generation fence is a `tokio::sync::RwLock` and is not reentrant, so a
//! wait that never arrives shows up as a labelled timeout instead of a 0%-CPU hang.

use std::sync::Arc;
use std::time::Duration;

use rally_core::{app::App, host::CoreHost, session::CreateInput};
use rally_schema::types::LocationRef;
use rally_tools::host::{TeamClaimOperation, TeamWritePermit, ToolHost};
use serde_json::{Value, json};

/// Far longer than any step here needs: a timeout means a deadlock or a lost wake-up, not slowness.
const BOUND: Duration = Duration::from_secs(30);

/// Await `future` under a hard deadline; a timeout panics with the label of the wait that hung.
async fn bounded<T>(label: &str, future: impl std::future::Future<Output = T>) -> T {
    match tokio::time::timeout(BOUND, future).await {
        Ok(value) => value,
        Err(_) => panic!("timed out after {BOUND:?} waiting: {label}"),
    }
}

/// The outcome of a write authorization, without requiring `Debug` on the permit.
fn describe(result: &Result<Option<TeamWritePermit>, String>) -> String {
    match result {
        Ok(Some(_)) => "permit".to_string(),
        Ok(None) => "not a team member".to_string(),
        Err(error) => error.clone(),
    }
}

#[tokio::test]
async fn one_exclusive_owner_through_a_claim_and_write_race() {
    let scratch = tempfile::tempdir().unwrap();
    let scratch_path = scratch.path();
    let project = scratch_path.join("project");
    std::fs::create_dir_all(&project).unwrap();
    for (key, dir) in [
        ("HOME", "home"),
        ("RALLY_TEST_HOME", "home"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_CONFIG_HOME", "config"),
        ("RALLY_CONFIG_DIR", "config/rally"),
        ("XDG_STATE_HOME", "state"),
        ("XDG_CACHE_HOME", "cache"),
        ("TMPDIR", "tmp"),
    ] {
        std::fs::create_dir_all(scratch_path.join(dir)).unwrap();
        unsafe { std::env::set_var(key, scratch_path.join(dir)) };
    }
    unsafe { std::env::set_var("RALLY_DISABLE_MODELS_FETCH", "1") };

    let global = rally_util::Global::acquire().unwrap();
    let db = rally_storage::Database::open(&global.data.join("rally.db"), &global.data).unwrap();
    let app = App::new(global, db, "2.0.26");
    let lead = bounded(
        "create the Lead session",
        app.sessions.create(CreateInput {
            title: Some("Lead".into()),
            location: Some(LocationRef { directory: project.display().to_string(), workspace_id: None }),
            ..Default::default()
        }),
    )
    .await
    .unwrap()
    .id;
    let child = |title: &str| CreateInput {
        title: Some(title.into()),
        parent_id: Some(lead.clone()),
        ..Default::default()
    };
    let worker_a = bounded("create Worker A", app.sessions.create(child("Worker A"))).await.unwrap().id;
    let worker_b = bounded("create Worker B", app.sessions.create(child("Worker B"))).await.unwrap().id;
    // A direct child that is never admitted: a team outsider.
    let outsider = bounded("create the outsider", app.sessions.create(child("Outsider"))).await.unwrap().id;

    let host = CoreHost { app: app.clone(), skills: Arc::default(), mcp: None, location: None, engine: None };
    let generation = bounded("team open", host.team_open(&lead, &lead, 8, 8)).await.unwrap().id;
    for member in [worker_a.as_str(), worker_b.as_str()] {
        bounded("admit a member", host.team_admit_member(&lead, &generation, &lead, member)).await.unwrap();
    }

    let workspace = std::fs::canonicalize(&project).unwrap();
    let shared = workspace.join("shared.txt");
    let shared_text = shared.to_string_lossy().into_owned();

    // ---- 1. Two workers race to claim overlapping task scopes ------------------------------
    let first = bounded(
        "create the first task",
        host.team_task_create(&lead, &generation, &lead, json!({"title": "Write shared.txt (A)", "writeScopes": ["shared.txt"]})),
    )
    .await
    .unwrap();
    let second = bounded(
        "create the second task",
        host.team_task_create(&lead, &generation, &lead, json!({"title": "Write shared.txt (B)", "writeScopes": ["shared.txt"]})),
    )
    .await
    .unwrap();
    let first_id = first.task["id"].as_u64().unwrap();
    let second_id = second.task["id"].as_u64().unwrap();

    let (a, b) = bounded("claim race", async {
        tokio::join!(
            host.team_task_claim(&lead, &generation, first_id, &worker_a, 0),
            host.team_task_claim(&lead, &generation, second_id, &worker_b, 0),
        )
    })
    .await;
    let (winner, loser, winner_task, winner_revision) = match (a, b) {
        (Ok(mutation), Err(error)) => {
            assert!(error.contains("TEAM_WRITE_SCOPE_CONFLICT"), "the loser is told the scope is taken: {error}");
            (&worker_a, &worker_b, first_id, mutation.task["revision"].as_u64().unwrap())
        }
        (Err(error), Ok(mutation)) => {
            assert!(error.contains("TEAM_WRITE_SCOPE_CONFLICT"), "the loser is told the scope is taken: {error}");
            (&worker_b, &worker_a, second_id, mutation.task["revision"].as_u64().unwrap())
        }
        _ => panic!("exactly one worker must win the overlapping claim"),
    };

    // Exactly one exclusive owner, on the board and in the reservation store.
    let rows = [
        bounded("read the first task", host.team_task_get(&lead, first_id)).await.unwrap().unwrap(),
        bounded("read the second task", host.team_task_get(&lead, second_id)).await.unwrap().unwrap(),
    ];
    let owned: Vec<&Value> = rows
        .iter()
        .filter(|row| row.get("status").and_then(Value::as_str) == Some("in_progress"))
        .collect();
    assert_eq!(owned.len(), 1, "exactly one exclusive owner at a time: {rows:?}");
    assert_eq!(owned[0].get("ownerSession").and_then(Value::as_str), Some(winner.as_str()), "the owner is the winning claimant");
    let team_claims = bounded("scan the team claims", host.team_claim_scan(&lead, &generation, &worker_a)).await.unwrap();
    let reservations: Vec<_> = team_claims.iter().filter(|(path, _)| path == &shared_text).collect();
    assert_eq!(reservations.len(), 1, "one reservation for the path: {team_claims:?}");
    assert_eq!(reservations[0].1["sessionID"], json!(winner));
    assert_eq!(reservations[0].1["taskID"], json!(winner_task));

    // A task-owned reservation is not generic-claim territory. These calls take the generation's
    // exclusive fence, so they must run before the permit below is held: the fence is a tokio
    // RwLock and is not reentrant, and awaiting a write guard in the task that holds the read
    // guard deadlocks (the first version of this test did exactly that, at 0% CPU).
    let steal = bounded(
        "a generic claim cannot take a task-owned path",
        host.team_claim_mutate(&lead, &generation, loser.as_str(), &shared, TeamClaimOperation::Acquire, None, 600_000),
    )
    .await;
    let steal = steal.expect_err("a generic claim cannot take a task-owned path");
    assert!(steal.contains("TEAM_CLAIM_TASK_OWNED"), "{steal}");
    let overwrite = bounded(
        "the generic claim store cannot overwrite a team reservation",
        host.claim_set(&lead, &shared_text, json!({"owner": "loser", "sessionID": loser, "expires": u64::MAX})),
    )
    .await;
    let overwrite = overwrite.expect_err("the generic claim store cannot overwrite a team reservation");
    assert!(overwrite.contains("TEAM_CLAIM_TEAM_OWNED"), "{overwrite}");
    assert!(
        bounded("read the generic claim", host.claim_get(&lead, &shared_text)).await.unwrap().is_none(),
        "the failed generic claim wrote nothing"
    );

    // Both workers race for write authorization: only the owner may mutate the file.
    let (pa, pb) = bounded("write authorization race", async {
        tokio::join!(
            host.team_write_begin(&worker_a, std::slice::from_ref(&shared)),
            host.team_write_begin(&worker_b, std::slice::from_ref(&shared)),
        )
    })
    .await;
    let summary = (describe(&pa), describe(&pb));
    let (permit, denied) = match (pa, pb) {
        (Ok(Some(permit)), Err(error)) => (permit, error),
        (Err(error), Ok(Some(permit))) => (permit, error),
        _ => panic!("exactly one write is authorized: {summary:?}"),
    };
    assert!(denied.contains("TEAM_WRITE_SCOPE_DENIED"), "the loser gets a typed refusal: {denied}");

    // ---- 2. The write fence is held through the mutation (no TOCTOU window) ----------------
    // Poll the revoking update exactly once: it must stop on the generation's exclusive fence,
    // which the permit's shared guard holds. Then mutate the file, drop the permit, and it runs.
    let mut releasing = std::pin::pin!(host.team_task_update(
        &lead,
        &generation,
        winner_task,
        winner,
        json!({"expectedRevision": winner_revision, "release": true}),
    ));
    let first_poll =
        bounded("first poll of the revoking update", std::future::poll_fn(|cx| std::task::Poll::Ready(releasing.as_mut().poll(cx)))).await;
    assert!(first_poll.is_pending(), "a revoking board update waits while the write permit is held");
    // The actual filesystem mutation, inside the permit's lifetime.
    std::fs::write(&shared, "winner\n").unwrap();
    drop(permit);
    let released = bounded("release after the permit drops", releasing)
        .await
        .expect("the release proceeds once the permit is dropped");
    assert_eq!(released.task["status"], json!("pending"), "the released task returns to the queue");
    let after = match bounded("write after the release", host.team_write_begin(winner, std::slice::from_ref(&shared))).await {
        Err(error) => error,
        Ok(_) => panic!("the released task no longer authorizes a write"),
    };
    assert!(after.contains("TEAM_WRITE_SCOPE_DENIED"), "{after}");
    assert_eq!(std::fs::read_to_string(&shared).unwrap(), "winner\n", "the file holds exactly the authorized write");

    // ---- 3. A generic claim race: one holder, the loser is told who it is ------------------
    let generic = workspace.join("generic.txt");
    let generic_text = generic.to_string_lossy().into_owned();
    let (ga, gb, go) = bounded("generic claim race", async {
        tokio::join!(
            host.team_claim_mutate(&lead, &generation, &worker_a, &generic, TeamClaimOperation::Acquire, None, 600_000),
            host.team_claim_mutate(&lead, &generation, &worker_b, &generic, TeamClaimOperation::Acquire, None, 600_000),
            host.team_claim_mutate(&lead, &generation, &outsider, &generic, TeamClaimOperation::Acquire, None, 600_000),
        )
    })
    .await;
    let outsider_refusal = go.expect_err("an unadmitted session cannot claim");
    assert!(outsider_refusal.contains("TEAM_MEMBER_REQUIRED"), "{outsider_refusal}");
    let ga = ga.unwrap().expect("the acquire reports the path holder");
    let gb = gb.unwrap().expect("the acquire reports the path holder");
    assert_eq!(ga["sessionID"], gb["sessionID"], "both callers are told the same one holder: {ga} / {gb}");
    let holder = ga["sessionID"].as_str().unwrap();
    assert!(holder == worker_a.as_str() || holder == worker_b.as_str(), "the holder is one of the two workers: {holder}");
    let claims = bounded("scan the generic claims", host.team_claim_scan(&lead, &generation, &worker_a)).await.unwrap();
    let on_path: Vec<_> = claims.iter().filter(|(path, _)| path == &generic_text).collect();
    assert_eq!(on_path.len(), 1, "exactly one claim record for the path: {claims:?}");
    assert_eq!(on_path[0].1["sessionID"], json!(holder), "the loser did not overwrite the holder");

    // ---- 4. Transfer is Lead-only, to an admitted member -----------------------------------
    let review = workspace.join("review.txt");
    let held = bounded(
        "A takes review.txt",
        host.team_claim_mutate(&lead, &generation, &worker_a, &review, TeamClaimOperation::Acquire, None, 600_000),
    )
    .await
    .unwrap()
    .expect("A takes review.txt");
    assert_eq!(held["sessionID"], json!(worker_a));
    let by_worker = bounded(
        "a worker cannot transfer",
        host.team_claim_mutate(&lead, &generation, &worker_b, &review, TeamClaimOperation::Transfer, Some(worker_a.as_str()), 0),
    )
    .await;
    let by_worker = by_worker.expect_err("a worker cannot transfer a claim");
    assert!(by_worker.contains("TEAM_CLAIM_LEAD_REQUIRED"), "{by_worker}");
    let to_member = bounded(
        "the Lead transfers to a member",
        host.team_claim_mutate(&lead, &generation, &lead, &review, TeamClaimOperation::Transfer, Some(worker_b.as_str()), 0),
    )
    .await
    .unwrap()
    .expect("the Lead transfers to a member");
    assert_eq!(to_member["sessionID"], json!(worker_b));
    let to_outsider = bounded(
        "transfer to an outsider",
        host.team_claim_mutate(&lead, &generation, &lead, &review, TeamClaimOperation::Transfer, Some(outsider.as_str()), 0),
    )
    .await;
    let to_outsider = to_outsider.expect_err("only an admitted member may receive a claim");
    assert!(to_outsider.contains("TEAM_MEMBER_REQUIRED"), "{to_outsider}");
    let nowhere = bounded(
        "transfer of an unheld path",
        host.team_claim_mutate(
            &lead,
            &generation,
            &lead,
            &workspace.join("absent.txt"),
            TeamClaimOperation::Transfer,
            Some(worker_a.as_str()),
            0,
        ),
    )
    .await;
    let nowhere = nowhere.expect_err("there is nothing to transfer on an unheld path");
    assert!(nowhere.contains("TEAM_CLAIM_NOT_HELD"), "{nowhere}");

    // ---- 5. A dependency-blocked task cannot claim, and the fence re-checks dependencies ----
    let base = bounded(
        "create the base task",
        host.team_task_create(&lead, &generation, &lead, json!({"title": "Design the schema"})),
    )
    .await
    .unwrap()
    .task["id"]
    .as_u64()
    .unwrap();
    let blocked = bounded(
        "create the blocked task",
        host.team_task_create(
            &lead,
            &generation,
            &lead,
            json!({"title": "Build on the schema", "dependsOn": [base], "writeScopes": ["dep.txt"]}),
        ),
    )
    .await
    .unwrap()
    .task["id"]
    .as_u64()
    .unwrap();
    let blocked_claim = bounded("claim a blocked task", host.team_task_claim(&lead, &generation, blocked, &worker_a, 0)).await;
    let blocked_claim = blocked_claim.expect_err("a task with an incomplete dependency cannot be claimed");
    assert!(blocked_claim.contains("TEAM_TASK_BLOCKED"), "{blocked_claim}");

    let dependent = bounded(
        "create the dependent task",
        host.team_task_create(&lead, &generation, &lead, json!({"title": "Write dep.txt", "writeScopes": ["dep.txt"]})),
    )
    .await
    .unwrap();
    let dependent_id = dependent.task["id"].as_u64().unwrap();
    let dependent_claim = bounded("claim the dependent task", host.team_task_claim(&lead, &generation, dependent_id, &worker_b, 0))
        .await
        .unwrap();
    let dependent_revision = dependent_claim.task["revision"].as_u64().unwrap();
    // The Lead adds the dependency after the claim: authorization is re-read at write time.
    bounded(
        "add a dependency after the claim",
        host.team_task_update(&lead, &generation, dependent_id, &lead, json!({"expectedRevision": dependent_revision, "dependsOn": [base]})),
    )
    .await
    .unwrap();
    let dep = workspace.join("dep.txt");
    let fenced = match bounded("write with an incomplete dependency", host.team_write_begin(&worker_b, std::slice::from_ref(&dep))).await {
        Err(error) => error,
        Ok(_) => panic!("an incomplete dependency revokes the write"),
    };
    assert!(fenced.contains("TEAM_WRITE_SCOPE_DENIED"), "{fenced}");

    let base_claim = bounded("claim the base task", host.team_task_claim(&lead, &generation, base, &worker_a, 0)).await.unwrap();
    let base_revision = base_claim.task["revision"].as_u64().unwrap();
    // HO-30: completion needs an approved review or a recorded Lead waiver. This test is about
    // dependency authorization, not review, so the Lead records the waiver explicitly.
    let waived = bounded(
        "waive the base review",
        host.team_task_update(
            &lead,
            &generation,
            base,
            &lead,
            json!({"expectedRevision": base_revision, "review": "waived", "reviewReason": "dependency fixture: no reviewer in this test"}),
        ),
    )
    .await
    .unwrap();
    bounded(
        "complete the base task",
        host.team_task_update(&lead, &generation, base, &worker_a, json!({"expectedRevision": waived.task["revision"], "status": "complete"})),
    )
    .await
    .unwrap();
    let permit = match bounded("write after the dependency completes", host.team_write_begin(&worker_b, std::slice::from_ref(&dep))).await.unwrap() {
        Some(permit) => permit,
        None => panic!("the completed dependency authorizes the write"),
    };
    drop(permit);
}
