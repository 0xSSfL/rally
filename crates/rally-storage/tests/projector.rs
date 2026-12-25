use rally_schema::event::{Delivery, InboxItem, SessionEvent};
use rally_schema::message::{AssistantContent, ToolState};
use rally_schema::types::*;
use rally_schema::{id, Message};
use rally_storage::projector::Committing;
use rally_storage::Database;
use serde_json::json;

fn commit(db: &Database, e: SessionEvent, created: u64) -> (String, i64) {
    commit_part_rows(db, e, created, false)
}

fn commit_part_rows(db: &Database, e: SessionEvent, created: u64, part_rows: bool) -> (String, i64) {
    let eid = id::event();
    let seq = db.commit_session_event(Committing { id: &eid, created, metadata: None, event: &e, media: false, part_rows }).unwrap();
    (eid, seq)
}

fn setup() -> (Database, String) {
    let db = Database::memory().unwrap();
    db.with(|c| {
        c.execute(
            "INSERT INTO project (id, worktree, time_created, time_updated, sandboxes) VALUES ('global', '/', 0, 0, '[]')",
            [],
        )
    })
    .unwrap();
    let sid = id::session();
    commit(
        &db,
        SessionEvent::Created {
            session_id: sid.clone(),
            project_id: "global".into(),
            location: LocationRef { directory: "/tmp/x".into(), workspace_id: None },
            subpath: None,
            parent_id: None,
            slug: "calm-otter".into(),
            title: None,
            agent: Some("build".into()),
            model: Some(ModelRef { id: "m".into(), provider_id: "p".into(), variant: None }),
            metadata: None,
            permissions: None,
            version: "2.0.26".into(),
        },
        1000,
    );
    (db, sid)
}

#[test]
fn fresh_database_has_all_migrations() {
    let db = Database::memory().unwrap();
    let n: i64 = db.with(|c| c.query_row("SELECT count(*) FROM migration", [], |r| r.get(0))).unwrap();
    assert_eq!(n, 62);
}

#[test]
fn full_turn_projects_messages() {
    let (db, sid) = setup();
    let info = db.session_get(&sid).unwrap().unwrap();
    assert_eq!(info.agent.as_deref(), Some("build"));
    assert_eq!(info.model.as_ref().unwrap().variant.as_deref(), Some("default"));

    let inbox = id::message();
    let (_, seq) = commit(
        &db,
        SessionEvent::InboxEnqueued {
            session_id: sid.clone(),
            inbox_id: inbox.clone(),
            item: InboxItem { kind: "user".into(), payload: json!({"text": "hi"}), delivery: Delivery::Queue },
        },
        1100,
    );
    assert_eq!(seq, 1);
    commit(&db, SessionEvent::InboxDelivered { session_id: sid.clone(), inbox_id: inbox.clone() }, 1200);
    let aid = id::message();
    let a = aid.clone();
    let s = sid.clone();
    let step = |e| commit(&db, e, 1300);
    step(SessionEvent::StepStarted {
        session_id: s.clone(),
        assistant_message_id: a.clone(),
        agent: "build".into(),
        model: ModelRef { id: "m".into(), provider_id: "p".into(), variant: None },
        snapshot: None,
        started: 1300,
    });
    step(SessionEvent::TextStarted { session_id: s.clone(), assistant_message_id: a.clone(), ordinal: 0, part_ordinal: None });
    step(SessionEvent::TextEnded {
        session_id: s.clone(),
        assistant_message_id: a.clone(),
        ordinal: 0,
        part_ordinal: None,
        text: "Done.".into(),
        native: None,
    });
    step(SessionEvent::ToolInputStarted {
        session_id: s.clone(),
        assistant_message_id: a.clone(),
        id: "call_1".into(),
        name: "read".into(),
        part_ordinal: None,
    });
    step(SessionEvent::ToolCalled {
        session_id: s.clone(),
        assistant_message_id: a.clone(),
        id: "call_1".into(),
        input: json!({"path": "a.ts"}).as_object().unwrap().clone(),
        executed: true,
        native: None,
    });
    step(SessionEvent::ToolSuccess {
        session_id: s.clone(),
        assistant_message_id: a.clone(),
        id: "call_1".into(),
        content: vec![ToolContent::Text { text: "ok".into() }],
        metadata: None,
        executed: false,
        native: None,
    });
    step(SessionEvent::StepEnded {
        session_id: s.clone(),
        assistant_message_id: a.clone(),
        finish: FinishReason::Stop,
        raw_finish: None,
        native: None,
        cost: 0.5,
        tokens: TokenUsage { input: 10, output: 2, reasoning: 0, cache: CacheUsage::default() },
        snapshot: None,
        files: None,
    });
    step(SessionEvent::ExecutionSucceeded { session_id: s.clone() });

    let msgs = db.session_messages(&sid).unwrap();
    let kinds: Vec<_> = msgs.iter().map(|(_, m)| m.kind()).collect();
    assert_eq!(kinds, vec!["user", "assistant", "idle"]);
    assert_eq!(msgs[0].1.id(), inbox);
    let Message::Assistant(asst) = &msgs[1].1 else { panic!() };
    assert_eq!(asst.finish, Some(FinishReason::Stop));
    assert!(matches!(&asst.content[0], AssistantContent::Text { text, .. } if text == "Done."));
    assert!(matches!(
        &asst.content[1],
        AssistantContent::Tool { executed: Some(true), state: ToolState::Completed { .. }, .. }
    ));
    let info = db.session_get(&sid).unwrap().unwrap();
    assert_eq!(info.cost, 0.5);
    assert_eq!(info.tokens.input, 10);
    assert_eq!(info.outcome, Some(Outcome::Succeeded));
    // stored data excludes id/type
    let data: String = db
        .with(|c| c.query_row("SELECT data FROM session_message WHERE type = 'user'", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(data, r#"{"time":{"created":1200},"text":"hi"}"#);
}

// The assistant message's `metadata` comes from the event envelope, and `session.step.started` is
// where the serving account label is stamped (`publisher::Publisher::start_assistant`). A retried
// step re-enters the update branch with the same message id, so the label must be (re)stamped there
// while keys an earlier event put on the message survive.
#[test]
fn step_started_stamps_and_restamps_the_account_label_in_both_branches() {
    let (db, sid) = setup();
    let aid = id::message();
    let commit_meta = |db: &Database, e: SessionEvent, metadata: Option<serde_json::Map<String, serde_json::Value>>, created: u64| {
        let eid = id::event();
        db.commit_session_event(Committing { id: &eid, created, metadata: metadata.as_ref(), event: &e, media: false, part_rows: false })
            .unwrap();
    };
    let started = |a: &str, started: u64| SessionEvent::StepStarted {
        session_id: sid.clone(),
        assistant_message_id: a.to_string(),
        agent: "build".into(),
        model: ModelRef { id: "m".into(), provider_id: "p".into(), variant: None },
        snapshot: None,
        started,
    };
    let label = |value: &str| json!({ "accountLabel": value }).as_object().unwrap().clone();

    // Append branch: the new message carries the stamped label.
    commit_meta(&db, started(&aid, 2000), Some(label("work")), 2000);
    let metadata = |db: &Database| -> Option<serde_json::Map<String, serde_json::Value>> {
        let msgs = db.session_messages(&sid).unwrap();
        match &msgs.iter().find(|(_, m)| m.id() == aid).unwrap().1 {
            Message::Assistant(a) => a.metadata.clone(),
            other => panic!("expected assistant, got {}", other.kind()),
        }
    };
    assert_eq!(metadata(&db).unwrap().get("accountLabel").and_then(|v| v.as_str()), Some("work"));

    // Update branch (same id, a retried step): the new label replaces the old one, and a key another
    // event put on the message is kept.
    db.with(|c| {
        c.execute(
            "UPDATE session_message SET data = json_set(data, '$.metadata.keep', 'yes') WHERE id = ?",
            [&aid],
        )
    })
    .unwrap();
    commit_meta(&db, started(&aid, 3000), Some(label("other")), 3000);
    let meta = metadata(&db).unwrap();
    assert_eq!(meta.get("accountLabel").and_then(|v| v.as_str()), Some("other"), "the serving account is restamped");
    assert_eq!(meta.get("keep").and_then(|v| v.as_str()), Some("yes"), "earlier keys survive the merge");

    // No metadata (a provider with no account dimension) leaves the message untouched.
    commit_meta(&db, started(&aid, 4000), None, 4000);
    let meta = metadata(&db).unwrap();
    assert_eq!(meta.get("accountLabel").and_then(|v| v.as_str()), Some("other"));
    assert_eq!(meta.get("keep").and_then(|v| v.as_str()), Some("yes"));
}

// a5bf17164: a committed revert keeps the instruction baseline unless it removed the update it was folded
// through (or the epoch start), so the prompt cache survives.
#[test]
fn committed_revert_keeps_instruction_baseline() {
    let through = |db: &Database, sid: &str| -> Option<i64> {
        db.with(|c| {
            use rusqlite::OptionalExtension;
            c.query_row("SELECT through_seq FROM instruction_state WHERE session_id = ?", [sid], |r| r.get(0)).optional()
        })
        .unwrap()
    };
    for (fold_through, survives) in [(5, true), (10, false), (12, false)] {
        let (db, sid) = setup();
        db.with(|c| {
            for (id, seq) in [("msg_a", 3), ("msg_b", 10), ("msg_c", 14)] {
                c.execute(
                    "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES (?, ?, 'user', ?, 0, 0, '{\"time\":{\"created\":0},\"text\":\"x\"}')",
                    rusqlite::params![id, sid, seq],
                )?;
            }
            c.execute(
                "INSERT INTO instruction_state (session_id, epoch_start, through_seq, initial_values, current_values) VALUES (?, 0, ?, '{}', '{}')",
                rusqlite::params![sid, fold_through],
            )
        })
        .unwrap();
        commit(&db, SessionEvent::RevertCommitted { session_id: sid.clone(), to: "msg_b".into() }, 2000);
        assert_eq!(through(&db, &sid), survives.then_some(fold_through), "folded through {fold_through}");
        let left: i64 = db.with(|c| c.query_row("SELECT count(*) FROM session_message", [], |r| r.get(0))).unwrap();
        assert_eq!(left, 1);
    }
}

#[test]
fn global_part_ordinal_keeps_text_tool_text_order_when_commits_arrive_out_of_order() {
    let (db, sid) = setup();
    let aid = id::message();
    let step = |e| commit(&db, e, 1300);
    step(SessionEvent::StepStarted {
        session_id: sid.clone(),
        assistant_message_id: aid.clone(),
        agent: "build".into(),
        model: ModelRef { id: "m".into(), provider_id: "p".into(), variant: None },
        snapshot: None,
        started: 1300,
    });
    // Tool (global slot 1) commits before the narration (slot 0) that
    // preceded it; stored order must still be text -> tool -> text.
    step(SessionEvent::ToolInputStarted {
        session_id: sid.clone(),
        assistant_message_id: aid.clone(),
        id: "call_1".into(),
        name: "shell".into(),
        part_ordinal: Some(1),
    });
    step(SessionEvent::TextStarted {
        session_id: sid.clone(),
        assistant_message_id: aid.clone(),
        ordinal: 0,
        part_ordinal: Some(0),
    });
    step(SessionEvent::TextStarted {
        session_id: sid.clone(),
        assistant_message_id: aid.clone(),
        ordinal: 1,
        part_ordinal: Some(2),
    });
    // Ends arrive in reverse; each fills its own slot, not the last text.
    step(SessionEvent::TextEnded {
        session_id: sid.clone(),
        assistant_message_id: aid.clone(),
        ordinal: 1,
        part_ordinal: Some(2),
        text: "Done.".into(),
        native: None,
    });
    step(SessionEvent::TextEnded {
        session_id: sid.clone(),
        assistant_message_id: aid.clone(),
        ordinal: 0,
        part_ordinal: Some(0),
        text: "Checking…".into(),
        native: None,
    });
    let msgs = db.session_messages(&sid).unwrap();
    let Message::Assistant(asst) = msgs.iter().find(|(_, m)| m.id() == aid).map(|(_, m)| m).unwrap() else {
        panic!()
    };
    assert!(matches!(&asst.content[0], AssistantContent::Text { text, .. } if text == "Checking…"));
    assert!(matches!(&asst.content[1], AssistantContent::Tool { id, .. } if id == "call_1"));
    assert!(matches!(&asst.content[2], AssistantContent::Text { text, .. } if text == "Done."));
}

#[test]
fn global_part_ordinal_order_holds_with_part_rows() {
    // Same out-of-order commits with session_part rows on: the tool lands
    // at slot 1 leaving a gap, narration fills slot 0 without shifting
    // the tool, and a later occupied-slot insert shifts without PK
    // collisions.
    let (db, sid) = setup();
    let aid = id::message();
    let step = |e| commit_part_rows(&db, e, 1300, true);
    step(SessionEvent::StepStarted {
        session_id: sid.clone(),
        assistant_message_id: aid.clone(),
        agent: "build".into(),
        model: ModelRef { id: "m".into(), provider_id: "p".into(), variant: None },
        snapshot: None,
        started: 1300,
    });
    step(SessionEvent::ToolInputStarted {
        session_id: sid.clone(),
        assistant_message_id: aid.clone(),
        id: "call_1".into(),
        name: "shell".into(),
        part_ordinal: Some(1),
    });
    step(SessionEvent::TextStarted {
        session_id: sid.clone(),
        assistant_message_id: aid.clone(),
        ordinal: 0,
        part_ordinal: Some(0),
    });
    step(SessionEvent::TextStarted {
        session_id: sid.clone(),
        assistant_message_id: aid.clone(),
        ordinal: 1,
        part_ordinal: Some(2),
    });
    step(SessionEvent::TextEnded {
        session_id: sid.clone(),
        assistant_message_id: aid.clone(),
        ordinal: 1,
        part_ordinal: Some(2),
        text: "Done.".into(),
        native: None,
    });
    step(SessionEvent::TextEnded {
        session_id: sid.clone(),
        assistant_message_id: aid.clone(),
        ordinal: 0,
        part_ordinal: Some(0),
        text: "Checking…".into(),
        native: None,
    });
    let msgs = db.session_messages(&sid).unwrap();
    let Message::Assistant(asst) = msgs.iter().find(|(_, m)| m.id() == aid).map(|(_, m)| m).unwrap() else {
        panic!()
    };
    assert_eq!(asst.content.len(), 3);
    assert!(matches!(&asst.content[0], AssistantContent::Text { text, .. } if text == "Checking…"));
    assert!(matches!(&asst.content[1], AssistantContent::Tool { id, .. } if id == "call_1"));
    assert!(matches!(&asst.content[2], AssistantContent::Text { text, .. } if text == "Done."));
}
