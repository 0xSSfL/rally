//! Session history (`core/session/history.ts`), ported from `session-compaction.test.ts` and
//! `session-native.test.ts`: a summary's kept text is rebuilt from `metadata.keepID` (or read from what a
//! pre-v2.1 row stored), and a native window only replays on the model that made it.

use rally_ai::types::{ContentPart, Role};
use rally_core::history::{self, Boundary};
use rally_core::lower::to_llm_messages;
use rally_core::recent_text::kept;
use rally_schema::event::SessionEvent;
use rally_schema::message::CompactionReason;
use rally_schema::types::*;
use rally_schema::{id, Message};
use rally_storage::projector::Committing;
use rally_storage::Database;
use serde_json::{json, Value};

fn commit(db: &Database, e: SessionEvent) -> String {
    let eid = id::event();
    db.commit_session_event(Committing { id: &eid, created: 1, metadata: None, event: &e, media: false, part_rows: false }).unwrap();
    eid
}

fn model() -> ModelRef {
    ModelRef { id: "gpt".into(), provider_id: "openai".into(), variant: None }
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
            location: LocationRef { directory: "/project".into(), workspace_id: None },
            subpath: None,
            parent_id: None,
            slug: "native".into(),
            title: None,
            agent: None,
            model: None,
            metadata: None,
            permissions: None,
            version: "test".into(),
        },
    );
    (db, sid)
}

/// Appends a row at the next sequence, as projection would.
fn store(db: &Database, session: &str, kind: &str, data: Value) -> String {
    let seq = db.session_seq(session).unwrap() + 1;
    let mid = id::message();
    db.with(|c| {
        c.execute(
            "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES (?, ?, ?, ?, 0, 0, ?)",
            rusqlite::params![mid, session, kind, seq, data.to_string()],
        )?;
        rally_storage::projector::reserve_seq(c, session, seq)
    })
    .unwrap();
    mid
}

fn user(db: &Database, session: &str, text: &str) -> String {
    store(db, session, "user", json!({ "time": { "created": 0 }, "text": text }))
}

fn compact(db: &Database, session: &str, native: Option<Value>, by: ModelRef, keep: Option<&str>) {
    let metadata = keep.map(|k| json!({ "keepID": k }).as_object().unwrap().clone());
    let eid = id::event();
    let event = SessionEvent::CompactionEnded {
        session_id: session.into(),
        reason: CompactionReason::Manual,
        model: Some(by),
        text: if native.is_some() { String::new() } else { "local summary".into() },
        native: native.map(|n| n.as_object().unwrap().clone()),
        cost: None,
        tokens: None,
    };
    db.commit_session_event(Committing { id: &eid, created: 1, metadata: metadata.as_ref(), event: &event, media: false, part_rows: false }).unwrap();
}

fn window() -> Value {
    json!({ "messages": [{ "role": "assistant", "content": [{ "type": "compaction", "provider": "openai", "encrypted": "opaque" }] }] })
}

fn texts(messages: &[Message]) -> Vec<String> {
    to_llm_messages(messages, &model(), None)
        .into_iter()
        .map(|m| {
            m.content
                .iter()
                .map(|p| match p {
                    ContentPart::Text(t) => t.text.clone(),
                    ContentPart::Compaction(c) => format!("<{}>", c.encrypted.clone().unwrap_or_default()),
                    _ => String::new(),
                })
                .collect::<Vec<_>>()
                .join("")
        })
        .collect()
}

#[test]
fn summaries_written_before_kept_message_references_keep_their_stored_recent_text() {
    let (db, sid) = setup();
    user(&db, &sid, "Kept question");
    store(
        &db,
        &sid,
        "compaction",
        json!({
            "status": "completed",
            "reason": "auto",
            "summary": "## Objective\n- legacy",
            "recent": "[User]: Kept question as flattened then",
            "time": { "created": 0 },
        }),
    );
    let context = history::load(&db, &sid, Boundary::Latest).unwrap();
    assert_eq!(context.len(), 1);
    assert_eq!(kept(&context[0]), "[User]: Kept question as flattened then");
    let encoded = serde_json::to_value(&context[0]).unwrap();
    assert!(encoded.get("recent").is_none());
    assert_eq!(encoded["metadata"], json!({ "recent": "[User]: Kept question as flattened then" }));
}

#[test]
fn rebuilds_kept_text_from_keep_id_and_forks_rebuild_it_too() {
    let (db, sid) = setup();
    user(&db, &sid, "Earlier question");
    let keep = user(&db, &sid, "Kept question");
    compact(&db, &sid, None, model(), Some(&keep));
    let parent = history::load(&db, &sid, Boundary::Latest).unwrap();
    assert_eq!(parent.len(), 1);
    assert_eq!(kept(&parent[0]), "[User]: Kept question");
    // Only in memory: the stored row keeps the reference.
    let stored: String = db
        .with(|c| c.query_row("SELECT data FROM session_message WHERE type = 'compaction'", [], |r| r.get(0)))
        .unwrap();
    let stored: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(stored["metadata"], json!({ "keepID": keep }));
    assert!(texts(&parent)[0].contains("<recent-context>\n[User]: Kept question\n</recent-context>"));

    let child = id::session();
    commit(
        &db,
        SessionEvent::Forked {
            session_id: child.clone(),
            parent_id: sid.clone(),
            boundary: ForkBoundary { kind: ForkBoundaryType::Through, message_id: parent[0].id().into() },
            instructions: None,
            instruction_entries: None,
        },
    );
    let forked = history::load(&db, &child, Boundary::Latest).unwrap();
    assert_eq!(kept(&forked[0]), "[User]: Kept question");
    let keep_of = |m: &Message| match m {
        Message::Compaction(c) => c.metadata.as_ref().and_then(|m| m.get("keepID")).cloned(),
        _ => None,
    };
    assert_ne!(keep_of(&forked[0]), keep_of(&parent[0]));
}

#[test]
fn ignores_non_message_keep_id_strings_when_loading_history() {
    let (db, sid) = setup();
    user(&db, &sid, "Earlier question");
    store(
        &db,
        &sid,
        "compaction",
        json!({ "metadata": { "keepID": "not-a-msg-id" }, "status": "completed", "reason": "manual", "summary": "## Objective\n- plugin summary", "time": { "created": 0 } }),
    );
    let context = history::load(&db, &sid, Boundary::Latest).unwrap();
    assert_eq!(kept(&context[0]), "");
    let Message::Compaction(c) = &context[0] else { panic!("compaction") };
    assert_eq!(c.metadata.as_ref().unwrap().get("keepID"), Some(&json!("not-a-msg-id")));
}

#[test]
fn a_native_window_replays_only_on_the_model_that_made_it() {
    let (db, sid) = setup();
    user(&db, &sid, "original request");
    compact(&db, &sid, Some(window()), model(), None);
    user(&db, &sid, "continue");

    let replayed = history::load(&db, &sid, Boundary::Model(&model())).unwrap();
    assert!(history::is_native_compaction(&replayed[0]));
    assert_eq!(texts(&replayed), vec!["<opaque>", "continue"]);
    let other = ModelRef { id: "other".into(), ..model() };
    let other_provider = ModelRef { provider_id: "other".into(), ..model() };
    for boundary in [Boundary::Local, Boundary::Model(&other), Boundary::Model(&other_provider)] {
        let expanded = history::load(&db, &sid, boundary).unwrap();
        assert!(!expanded.iter().any(history::is_native_compaction));
        assert_eq!(texts(&expanded), vec!["original request", "continue"]);
    }
    // Model-neutral readers start at any compaction.
    let latest = history::load(&db, &sid, Boundary::Latest).unwrap();
    assert_eq!(latest.len(), 2);
}

#[test]
fn falls_back_to_an_earlier_compatible_native_or_local_checkpoint() {
    let (db, sid) = setup();
    user(&db, &sid, "before local");
    compact(&db, &sid, None, model(), None);
    user(&db, &sid, "after local");
    compact(&db, &sid, Some(window()), model(), None);
    user(&db, &sid, "after native");
    compact(&db, &sid, Some(window()), ModelRef { id: "other".into(), ..model() }, None);

    let replayed = history::load(&db, &sid, Boundary::Model(&model())).unwrap();
    assert_eq!(replayed.iter().map(Message::kind).collect::<Vec<_>>(), vec!["compaction", "user"]);
    assert!(history::is_native_compaction(&replayed[0]));
    let local = history::load(&db, &sid, Boundary::Local).unwrap();
    assert_eq!(local.iter().map(Message::kind).collect::<Vec<_>>(), vec!["compaction", "user", "user"]);
    assert!(!history::is_native_compaction(&local[0]));
}

/// A `/responses/compact` window echoes the leading developer message; the Responses lowering drops that one
/// echo because the replay leads with its own system prompt.
#[test]
fn native_window_drops_the_echoed_developer_message() {
    let (db, sid) = setup();
    user(&db, &sid, "original request");
    compact(
        &db,
        &sid,
        Some(json!({"messages": [
            {"role": "system", "content": [{"type": "text", "text": "You are concise."}]},
            {"role": "user", "content": [{"type": "text", "text": "before"}]},
            {"role": "assistant", "content": [{"type": "compaction", "provider": "openai", "encrypted": "opaque"}]},
        ]})),
        model(),
        None,
    );
    user(&db, &sid, "continue");

    let replayed = history::load(&db, &sid, Boundary::Model(&model())).unwrap();
    let settings = json!({"apiKey": "test"}).as_object().unwrap().clone();
    let language_model = rally_ai::providers::language_model("@opencode/ai/providers/openai/responses", "gpt", &settings).unwrap();
    let mut req = rally_ai::LLMRequest::new(language_model).system("You are concise.");
    req.messages = to_llm_messages(&replayed, &model(), None);
    let fields = rally_ai::protocols::open_responses::lower_conversation(
        &req,
        &rally_ai::protocols::open_responses::Adapter::base(),
    )
    .unwrap();
    let input = fields.get("input").and_then(Option::as_ref).unwrap().as_array().unwrap();
    assert_eq!(input.iter().filter(|i| i["role"] == "developer").count(), 1);
    assert_eq!(input[0]["content"], json!("You are concise."));
    assert_eq!(input[2]["type"], "compaction");
}

/// The window decode is protocol neutral: a non-Responses native window keeps its own system message.
#[test]
fn non_responses_native_window_keeps_its_system_message() {
    let window = json!({"messages": [
        {"role": "system", "content": [{"type": "text", "text": "Anthropic system context"}]},
        {"role": "user", "content": [{"type": "text", "text": "before"}]},
        {"role": "assistant", "content": [{"type": "text", "text": "after"}]},
    ]});
    let decoded = history::decode_window(&window["messages"]).unwrap();
    assert_eq!(decoded[0].role, Role::System);
    assert_eq!(decoded.len(), 3);

    let (db, sid) = setup();
    user(&db, &sid, "original request");
    compact(&db, &sid, Some(window), model(), None);
    user(&db, &sid, "continue");
    let replayed = history::load(&db, &sid, Boundary::Model(&model())).unwrap();
    let lowered = to_llm_messages(&replayed, &model(), None);
    assert!(lowered.iter().any(|m| m.role == Role::System && m.content.iter().any(|p| matches!(p, ContentPart::Text(t) if t.text == "Anthropic system context"))));
    assert_eq!(texts(&replayed), vec!["Anthropic system context", "before", "after", "continue"]);
}

#[test]
fn skips_a_malformed_native_window_and_replays_the_history_before_it() {
    let (db, sid) = setup();
    user(&db, &sid, "before");
    compact(&db, &sid, Some(json!({ "messages": [{ "role": "invalid", "content": [] }] })), model(), None);
    user(&db, &sid, "after");
    let history = history::load(&db, &sid, Boundary::Model(&model())).unwrap();
    assert_eq!(texts(&history), vec!["before", "after"]);
    let context = history::load(&db, &sid, Boundary::Latest).unwrap();
    assert_eq!(context.iter().map(Message::kind).collect::<Vec<_>>(), vec!["compaction", "user"]);
}

#[test]
fn loads_and_replays_a_pre_v2_1_provider_context_checkpoint_with_pre_2_0_15_media() {
    let (db, sid) = setup();
    user(&db, &sid, "original request");
    store(
        &db,
        &sid,
        "compaction",
        json!({
            "status": "completed",
            "reason": "manual",
            "model": { "providerID": "openai", "id": "gpt" },
            "summary": "",
            "recent": "",
            "providerContext": {
                "version": 1,
                "provenance": { "providerID": "openai" },
                "messages": [{ "role": "user", "content": [{ "type": "media", "mediaType": "image/png", "data": "AAAA" }] }],
            },
            "time": { "created": 0 },
        }),
    );
    user(&db, &sid, "continue");
    let history = history::load(&db, &sid, Boundary::Model(&model())).unwrap();
    assert!(history.iter().any(history::is_native_compaction));
    let lowered = to_llm_messages(&history, &model(), None);
    assert_eq!(lowered[0].role, Role::User);
    assert!(matches!(&lowered[0].content[0], ContentPart::Media(_)));
    let local = history::load(&db, &sid, Boundary::Local).unwrap();
    assert!(!local.iter().any(history::is_native_compaction));
    assert_eq!(texts(&local), vec!["original request", "continue"]);
}

#[test]
fn system_messages_before_a_native_checkpoint_are_superseded() {
    let (db, sid) = setup();
    user(&db, &sid, "original request");
    store(&db, &sid, "system", json!({ "time": { "created": 0 }, "text": "changed instructions" }));
    compact(&db, &sid, Some(window()), model(), None);
    store(&db, &sid, "system", json!({ "time": { "created": 0 }, "text": "newest instructions" }));
    user(&db, &sid, "continue");
    let replayed = history::load(&db, &sid, Boundary::Model(&model())).unwrap();
    assert_eq!(replayed.iter().map(Message::kind).collect::<Vec<_>>(), vec!["compaction", "system", "user"]);
    let expanded = history::load(&db, &sid, Boundary::Local).unwrap();
    assert_eq!(expanded.iter().map(Message::kind).collect::<Vec<_>>(), vec!["user", "system", "user"]);
}

fn summary(db: &Database, session: &str, text: &str, keep: Option<&str>) -> String {
    let mut data = json!({ "status": "completed", "reason": "auto", "summary": text, "time": { "created": 0 } });
    if let Some(k) = keep {
        data["metadata"] = json!({ "keepID": k });
    }
    store(db, session, "compaction", data)
}

/// Every message of the session, in order (`store.messages({order: "asc"})`).
fn all(db: &Database, session: &str) -> Vec<Message> {
    db.session_messages(session).unwrap().into_iter().map(|(_, m)| m).collect()
}

#[test]
fn history_from_the_latest_completed_compaction_matches_the_full_transcript_cut_there() {
    type Build = fn(&Database, &str);
    let scenarios: [(&str, Build); 4] = [
        ("none", |db, s| {
            user(db, s, "a");
            user(db, s, "b");
        }),
        ("one", |db, s| {
            user(db, s, "a");
            summary(db, s, "one", None);
            user(db, s, "b");
        }),
        ("several", |db, s| {
            user(db, s, "a");
            summary(db, s, "one", None);
            user(db, s, "b");
            summary(db, s, "two", None);
            user(db, s, "c");
        }),
        ("failed", |db, s| {
            user(db, s, "a");
            summary(db, s, "one", None);
            user(db, s, "b");
            store(
                db,
                s,
                "compaction",
                json!({ "status": "failed", "reason": "auto", "error": { "type": "unknown", "message": "failed" }, "time": { "created": 0 } }),
            );
            user(db, s, "c");
        }),
    ];
    for (name, build) in scenarios {
        let (db, sid) = setup();
        build(&db, &sid);
        let all = all(&db, &sid);
        let start = all
            .iter()
            .rposition(|m| matches!(m, Message::Compaction(c) if matches!(c.status, rally_schema::message::CompactionStatus::Completed { .. })))
            .unwrap_or(0);
        let history = history::load(&db, &sid, Boundary::Model(&model())).unwrap();
        assert_eq!(texts(&history), texts(&all[start..]), "{name}");
    }
}

#[test]
fn history_never_decodes_rows_before_the_latest_compaction_or_its_kept_tail() {
    let (db, sid) = setup();
    let earlier = [user(&db, &sid, "old 1"), summary(&db, &sid, "one", None), user(&db, &sid, "old 2")];
    let kept_id = user(&db, &sid, "Kept question");
    summary(&db, &sid, "two", Some(&kept_id));
    user(&db, &sid, "After");
    // Rows the model no longer sees, made undecodable: reading any of them would fail the load.
    for id in &earlier {
        db.with(|c| c.execute("UPDATE session_message SET data = json('{}') WHERE id = ?", [id])).unwrap();
    }
    let history = history::load(&db, &sid, Boundary::Model(&model())).unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(kept(&history[0]), "[User]: Kept question");
    assert!(matches!(&history[1], Message::User { text, .. } if text == "After"));
}

/// session-runner.test.ts (2.3.0, #63667) "hides an update a revert left behind once the source is removed": an
/// instruction update before the current baseline's epoch is already covered by it, so the model context hides it.
/// Clients still see every message.
#[test]
fn hides_instruction_updates_before_the_baseline_epoch() {
    let (db, sid) = setup();
    user(&db, &sid, "First");
    let update = store(&db, &sid, "system", json!({ "time": { "created": 0 }, "text": "Entered mode", "metadata": { "notice": "instructions" } }));
    store(&db, &sid, "system", json!({ "time": { "created": 0 }, "text": "Other notice", "metadata": { "notice": "other" } }));
    let second = user(&db, &sid, "Second");
    let seq_of = |id: &str| -> i64 {
        db.with(|c| c.query_row("SELECT seq FROM session_message WHERE id = ?", [id], |r| r.get(0))).unwrap()
    };
    let context = |db: &Database| -> Vec<String> { texts(&history::entries(db, &sid, Boundary::Latest).unwrap().into_iter().map(|(_, m)| m).collect::<Vec<_>>()) };
    let baseline = |epoch: i64| {
        db.with(|c| {
            c.execute(
                "INSERT OR REPLACE INTO instruction_state (session_id, epoch_start, through_seq, initial_values, current_values) VALUES (?, ?, ?, '{}', '{}')",
                rusqlite::params![sid, epoch, epoch],
            )
        })
        .unwrap();
    };
    // A baseline that started at the update keeps it.
    baseline(seq_of(&update));
    assert_eq!(context(&db), ["First", "Entered mode", "Other notice", "Second"]);
    // A fresh baseline rendered at "Second" covers the update before it; other system notices stay.
    baseline(seq_of(&second));
    assert_eq!(context(&db), ["First", "Other notice", "Second"]);
    // Like upstream (`epochStart ?? Infinity`), no instruction state at all hides every instruction update.
    db.with(|c| c.execute("DELETE FROM instruction_state WHERE session_id = ?", [&sid])).unwrap();
    assert_eq!(context(&db), ["First", "Other notice", "Second"]);
    // Clients still see every message.
    assert_eq!(db.session_messages(&sid).unwrap().iter().filter(|(_, m)| matches!(m, Message::System { .. })).count(), 2);
}

// ---------------------------------------------------------------------------------------------
// Phase A′ — a seeded child points at its parent's turns instead of copying them
// ---------------------------------------------------------------------------------------------

/// A child session created with whatever metadata the caller names, so the seed pointer can be set
/// the way `CoreHost::session_set_seed` sets it.
fn child(db: &Database, parent: &str, metadata: Option<Metadata>) -> String {
    let sid = id::session();
    commit(
        db,
        SessionEvent::Created {
            session_id: sid.clone(),
            project_id: "global".into(),
            location: LocationRef { directory: "/project".into(), workspace_id: None },
            subpath: None,
            parent_id: Some(parent.into()),
            slug: "child".into(),
            title: None,
            agent: None,
            model: None,
            metadata,
            permissions: None,
            version: "test".into(),
        },
    );
    sid
}

fn seed_metadata(from: &str, seq: i64) -> Metadata {
    let mut map = Metadata::new();
    map.insert("seed".into(), json!({ "from": from, "seq": seq }));
    map
}

/// The prefix is the parent's turns up to the pointer, and the child's own turns follow it. Nothing
/// is copied: the parent's rows are read, not rewritten.
#[test]
fn a_seeded_child_reads_its_parents_turns_from_the_pointer() {
    let (db, parent) = setup();
    user(&db, &parent, "First");
    let second = user(&db, &parent, "Second");
    let pointer = db.session_seq(&parent).unwrap();

    let kid = child(&db, &parent, Some(seed_metadata(&parent, pointer)));
    // The child's own store holds only what it said itself.
    user(&db, &kid, "Mine");

    let seen = texts(&history::load(&db, &kid, Boundary::Latest).unwrap());
    assert_eq!(seen, ["First", "Second", "Mine"], "parent prefix, then the child's own turns");

    // A parent turn added *after* the spawn is not silently inherited.
    user(&db, &parent, "Later");
    let seen = texts(&history::load(&db, &kid, Boundary::Latest).unwrap());
    assert_eq!(seen, ["First", "Second", "Mine"], "the pointer is a snapshot, not a subscription");

    // And nothing was duplicated: the child's message table has one row, its own prompt.
    let own = db.session_messages(&kid).unwrap().len();
    assert_eq!(own, 1, "a seeded child stores no copy of the parent's turns");
    assert_eq!(db.session_seq(&kid).unwrap(), 1);
    let _ = second;
}

/// A child with no pointer is a plain child: its history is exactly its own turns.
#[test]
fn an_unseeded_child_reads_only_its_own_turns() {
    let (db, parent) = setup();
    user(&db, &parent, "Parent said this");
    let kid = child(&db, &parent, None);
    user(&db, &kid, "Mine");
    assert_eq!(texts(&history::load(&db, &kid, Boundary::Latest).unwrap()), ["Mine"]);
}

/// A pointer that cannot be resolved degrades to an unseeded child rather than failing the turn: the
/// child still has its own brief, so a shorter context is better than no answer.
#[test]
fn a_broken_seed_degrades_to_a_fresh_child() {
    let (db, parent) = setup();
    user(&db, &parent, "Parent said this");
    for metadata in [
        seed_metadata("ses_missing", 5),
        seed_metadata(&parent, 0),
        {
            let mut map = Metadata::new();
            map.insert("seed".into(), json!({}));
            map
        },
        {
            let mut map = Metadata::new();
            map.insert("seed".into(), json!("not an object"));
            map
        },
    ] {
        let kid = child(&db, &parent, Some(metadata));
        user(&db, &kid, "Mine");
        assert_eq!(
            texts(&history::load(&db, &kid, Boundary::Latest).unwrap()),
            ["Mine"],
            "an unusable pointer reads as no pointer"
        );
    }
}

/// A self-pointer would make `load` recurse forever, so it is ignored rather than followed.
#[test]
fn a_self_seed_is_ignored() {
    let (db, parent) = setup();
    user(&db, &parent, "First");
    let kid = child(&db, &parent, None);
    user(&db, &kid, "Mine");
    let pointer = db.session_seq(&kid).unwrap();
    // Rewrite the child's metadata to point at itself.
    commit(
        &db,
        SessionEvent::MetadataUpdated { session_id: kid.clone(), metadata: seed_metadata(&kid, pointer) },
    );
    assert_eq!(texts(&history::load(&db, &kid, Boundary::Latest).unwrap()), ["Mine"]);
}

/// Once a seeded child compacts, its summary covers the prefix, so the raw turns must not be
/// prepended again — that would send the parent's history twice.
#[test]
fn a_compaction_retires_the_seeded_prefix() {
    let (db, parent) = setup();
    user(&db, &parent, "First");
    user(&db, &parent, "Second");
    let pointer = db.session_seq(&parent).unwrap();
    let kid = child(&db, &parent, Some(seed_metadata(&parent, pointer)));
    let kid_turn = user(&db, &kid, "Mine");

    // Before compaction the child sees the prefix.
    let before = texts(&history::load(&db, &kid, Boundary::Latest).unwrap());
    assert_eq!(before, ["First", "Second", "Mine"]);

    // After it, the summary stands in for everything before it.
    compact(&db, &kid, None, model(), Some(&kid_turn));
    let after = texts(&history::load(&db, &kid, Boundary::Latest).unwrap());
    assert_eq!(after.len(), 1, "one summary message: {after:?}");
    assert!(after[0].contains("local summary"), "{}", after[0]);
    assert!(!after[0].contains("First"), "the retired prefix must not be re-sent: {}", after[0]);
    assert!(!after[0].contains("Second"), "the retired prefix must not be re-sent: {}", after[0]);
}

// ------------------------------------------------------------------------------------------
// HO-16: the post-compaction reload contract
// ------------------------------------------------------------------------------------------

fn skill(db: &Database, session: &str, id: &str, name: &str, text: &str) -> String {
    store(db, session, "skill", json!({ "time": { "created": 0 }, "skill": id, "name": name, "text": text }))
}

fn tool_call(db: &Database, session: &str, tool: &str, path: &str) -> String {
    store(
        db,
        session,
        "assistant",
        json!({
            "agent": "build",
            "model": { "id": "gpt", "providerID": "openai" },
            "time": { "created": 0 },
            "content": [{
                "type": "tool", "id": format!("call-{path}"), "name": tool,
                "time": { "created": 0 },
                "state": { "status": "completed", "input": { "path": path },
                           "content": [{ "type": "text", "text": "done" }] }
            }]
        }),
    )
}

/// Every kind of item has a documented fate, and none is listed twice.
#[test]
fn the_reload_table_documents_every_item_kind() {
    use rally_core::history::Reload;
    let actions: Vec<Reload> = history::RELOAD_TABLE.iter().map(|i| i.action).collect();
    for kind in [Reload::Reload, Reload::Summarize, Reload::Drop] {
        assert!(actions.contains(&kind), "{kind:?} missing from {:?}", history::RELOAD_TABLE);
    }
    assert!(actions.iter().any(|a| matches!(a, Reload::Reattach { .. })), "no re-attach item");
    let mut items: Vec<&str> = history::RELOAD_TABLE.iter().map(|i| i.item).collect();
    items.sort_unstable();
    let unique = items.len();
    items.dedup();
    assert_eq!(items.len(), unique, "a duplicate item");
    for item in history::RELOAD_TABLE {
        assert!(!item.why.is_empty(), "{} has no reason", item.item);
    }
}

/// A checkpoint shadows loaded skills, but the newest invocation of each is re-attached whole,
/// and only that one: rally.db keeps every older row.
#[test]
fn a_compaction_reattaches_the_newest_body_of_each_skill() {
    let (db, sid) = setup();
    let old = skill(&db, &sid, "deploy", "Deploy", "old deploy body");
    skill(&db, &sid, "review", "Review", "review body");
    let new = skill(&db, &sid, "deploy", "Deploy", "new deploy body");
    compact(&db, &sid, None, model(), None);

    let (messages, report) = history::load_with_reload(&db, &sid, Boundary::Latest).unwrap();
    assert!(matches!(messages[0], Message::Compaction(_)), "the checkpoint stays first");
    let skills: Vec<&str> = messages
        .iter()
        .filter_map(|m| match m {
            Message::Skill { skill, .. } => Some(skill.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(skills, ["review", "deploy"], "one per skill, in the order they happened");
    let deploy: Vec<&Message> = messages.iter().filter(|m| matches!(m, Message::Skill { skill, .. } if skill == "deploy")).collect();
    assert_eq!(deploy.len(), 1);
    assert_eq!(deploy[0].id(), new);
    assert_ne!(deploy[0].id(), old);
    assert!(report.restored.iter().any(|r| r.contains("skill Deploy")), "{report:?}");
    assert_eq!(report.checkpoint, messages[0].id());
    // Everything is still stored: the reload is a view.
    assert_eq!(db.session_messages(&sid).unwrap().len(), 4, "3 skills + checkpoint");
}

/// The skill budget is respected newest-first, and what it drops is reported, not lost.
#[test]
fn the_skill_reattach_budget_drops_the_oldest_and_reports_it() {
    let (db, sid) = setup();
    let half = "x".repeat(history::SKILL_REATTACH_BUDGET / 2);
    for i in 0..3 {
        skill(&db, &sid, &format!("s{i}"), &format!("Skill {i}"), &half);
    }
    compact(&db, &sid, None, model(), None);
    let (messages, report) = history::load_with_reload(&db, &sid, Boundary::Latest).unwrap();
    let kept = messages.iter().filter(|m| matches!(m, Message::Skill { .. })).count();
    assert_eq!(kept, 2, "two half-budget skills fit");
    assert!(report.skills_used <= history::SKILL_REATTACH_BUDGET);
    assert!(report.dropped.iter().any(|r| r.contains("over the re-attach budget")), "{report:?}");
    // The oldest was the one dropped.
    assert!(!messages.iter().any(|m| matches!(m, Message::Skill { skill, .. } if skill == "s0")));
}

/// Files read or edited before the checkpoint come back as a short, newest-first note.
#[test]
fn a_compaction_reloads_the_recent_files_as_a_note() {
    let (db, sid) = setup();
    tool_call(&db, &sid, "read", "src/a.rs");
    tool_call(&db, &sid, "edit", "src/b.rs");
    compact(&db, &sid, None, model(), None);
    let (messages, report) = history::load_with_reload(&db, &sid, Boundary::Latest).unwrap();
    let note = messages
        .iter()
        .find_map(|m| match m {
            Message::Synthetic { id, text, .. } if id == "reload:recent-files" => Some(text.clone()),
            _ => None,
        })
        .expect("the recent-files note");
    assert!(note.contains("- src/b.rs") && note.contains("- src/a.rs"), "{note}");
    assert!(note.find("src/b.rs").unwrap() < note.find("src/a.rs").unwrap(), "most recent first: {note}");
    assert!(report.restored.iter().any(|r| r.contains("recent files")), "{report:?}");
    // The tool rows themselves are still stored, only left out of the view.
    assert_eq!(db.session_messages(&sid).unwrap().len(), 3);
}

/// A degraded checkpoint says so when it is lowered, so the next agent knows what may be missing.
#[test]
fn a_degraded_checkpoint_says_so_when_lowered() {
    let (db, sid) = setup();
    store(
        &db,
        &sid,
        "compaction",
        json!({
            "time": { "created": 0 },
            "status": "completed", "reason": "manual", "summary": "## Goal\n- x",
            "metadata": {
                "degraded": true,
                "degradedReasons": ["missing headings: Done", "3 older user messages omitted from the verbatim section"]
            }
        }),
    );
    let messages = history::load(&db, &sid, Boundary::Latest).unwrap();
    let text = texts(&messages).join("\n");
    assert!(text.contains("[checkpoint degraded"), "{text}");
    assert!(text.contains("missing headings: Done"), "{text}");
    assert!(text.contains("3 older user messages omitted"), "{text}");
    assert!(text.contains("The original messages remain in the session store"), "{text}");
}

// ------------------------------------------------------------------------------------------
// HO-15: shadowed ranges and the compaction lock
// ------------------------------------------------------------------------------------------

fn seq_of(db: &Database, session: &str, id: &str) -> i64 {
    db.with(|c| c.query_row("SELECT seq FROM session_message WHERE session_id = ? AND id = ?", [session, id], |r| r.get(0)))
        .unwrap()
}

/// A recorded range is retrievable on demand and never re-injected into the normal view.
#[test]
fn a_shadowed_range_is_recorded_retrievable_and_never_reinjected() {
    let (db, sid) = setup();
    let hidden = user(&db, &sid, "the hidden ask");
    let kept = user(&db, &sid, "kept");
    let (start, end) = (seq_of(&db, &sid, &hidden), seq_of(&db, &sid, &kept));
    store(
        &db,
        &sid,
        "compaction",
        json!({
            "time": { "created": 0 },
            "status": "completed", "reason": "manual", "summary": "## Goal\n- x",
            "metadata": {
                "keepID": kept,
                "shadowed": { "startSeq": start, "endSeq": end, "tokenCount": 3, "messages": 1,
                              "provider": "openai", "model": "gpt" }
            }
        }),
    );
    // The normal request starts at the checkpoint: the shadowed ask is not in it.
    let normal = texts(&history::load(&db, &sid, Boundary::Latest).unwrap()).join("\n");
    assert!(!normal.contains("the hidden ask"), "{normal}");
    // The explicit recovery path reads it on demand, and names the range.
    let (range, recovered) = history::recover_shadowed(&db, &sid).unwrap().expect("a recorded range");
    assert_eq!((range.start_seq, range.end_seq), (start, end));
    assert_eq!((range.provider.as_str(), range.model.as_str()), ("openai", "gpt"));
    let shown = texts(&recovered.into_iter().map(|(_, m)| m).collect::<Vec<_>>());
    assert_eq!(shown, ["the hidden ask"], "the kept message is not shadowed");
    // The rows are still there: recovery reads, it never removes.
    assert_eq!(db.session_messages(&sid).unwrap().len(), 3);
}

/// A lock whose compaction died is detected as an orphan, and the next attempt recovers it.
#[test]
fn a_crashed_compaction_lock_is_detected_and_recovered() {
    use rally_core::compaction::{clear_orphaned_lock, lock_info, lock_state, CompactionLock, LockState};
    let (db, sid) = setup();
    assert_eq!(lock_state(&db, &sid).unwrap(), LockState::None);

    // A compaction in flight: a lock and a running row.
    let running = store(&db, &sid, "compaction", json!({ "time": { "created": 0 }, "status": "running", "reason": "auto", "summary": "" }));
    let (lock, orphaned) = CompactionLock::acquire(&db, &sid, "auto").unwrap();
    assert_eq!(orphaned, None);
    assert!(matches!(lock_state(&db, &sid).unwrap(), LockState::Live(_)));
    // A second compaction is refused rather than racing the first.
    assert!(CompactionLock::acquire(&db, &sid, "manual").is_err());
    drop(lock);
    assert_eq!(lock_info(&db, &sid), None, "dropping the guard releases the lock");

    // A crash: the guard is forgotten, the process dies, the row stays running.
    let (dead, _) = CompactionLock::acquire(&db, &sid, "overflow").unwrap();
    std::mem::forget(dead);
    let orphan = lock_info(&db, &sid).expect("the lock survives the crash");
    assert_eq!(orphan.trigger, "overflow");
    // The next process settles the running row (settle_stale's job) and then sees the orphan.
    commit(
        &db,
        SessionEvent::CompactionFailed {
            session_id: sid.clone(),
            reason: CompactionReason::Auto,
            error: rally_schema::types::SessionError::new("compaction.interrupted", "Compaction was interrupted"),
            input_id: Some(running),
            cost: None,
            tokens: None,
        },
    );
    assert!(matches!(lock_state(&db, &sid).unwrap(), LockState::Orphaned(_)));
    assert_eq!(clear_orphaned_lock(&db, &sid).unwrap(), Some(orphan.clone()));
    assert_eq!(lock_info(&db, &sid), None);
    // Recovered: the next compaction takes the lock cleanly.
    let (next, orphaned) = CompactionLock::acquire(&db, &sid, "manual").unwrap();
    assert_eq!(orphaned, None);
    drop(next);
}

// HO-17: a handoff is a structured, validated projection of the checkpoint.

#[test]
fn a_handoff_never_trusts_a_checkpoint_done_item() {
    let text = "## Goal\n- Fix the parser\n\n## In progress\n- wire the tokenizer\n\n## Next\n1. run the tests\n\n## Done\n- read the file\n\n## Decisions\n- keep the old API\n\n## Constraints\n- no new deps\n\n## Exact identifiers\n- crates/rally-core/src/history.rs\n\n## Unverified\n- the parser test might still fail\n";
    let handoff = history::Handoff::from_checkpoint(text, &json!({ "startSeq": 3, "endSeq": 9 }));
    assert_eq!(handoff.objective, "Fix the parser");
    assert_eq!(handoff.next_step, "run the tests");
    assert_eq!(handoff.derived_from, Some(history::HandoffRange { start_seq: 3, end_seq: 9 }));
    let done = handoff.tasks.iter().find(|t| t.title == "read the file").unwrap();
    assert_eq!(
        done.status,
        history::HandoffStatus::NeedsVerification,
        "a summary's Done is a claim, not a verification"
    );
    assert_eq!(handoff.decisions, ["keep the old API"]);
    assert_eq!(handoff.constraints, ["no new deps"]);
    // Only a trusted writer can supply a verification note; then Done survives validation.
    let mut trusted = history::Handoff {
        tasks: vec![history::HandoffTask {
            title: "x".into(),
            status: history::HandoffStatus::Done,
            verification: Some("cargo test -p rally-core passed".into()),
        }],
        ..Default::default()
    };
    assert!(trusted.validate().is_empty());
    assert_eq!(trusted.tasks[0].status, history::HandoffStatus::Done);
}

#[test]
fn a_handoff_render_is_bounded() {
    let handoff = history::Handoff {
        objective: "x".repeat(10_000),
        tasks: vec![history::HandoffTask {
            title: "y".repeat(10_000),
            status: history::HandoffStatus::InProgress,
            verification: None,
        }],
        ..Default::default()
    };
    assert!(handoff.render().chars().count() <= history::HANDOFF_BUDGET);
}

#[test]
fn a_handoff_reloads_after_compaction_and_no_row_is_removed() {
    let (db, sid) = setup();
    let first = user(&db, &sid, "Fix the parser");
    let text = "## Goal\n- Fix the parser\n\n## Next\n1. run the tests\n\n## Done\n- read the file\n";
    let handoff = history::Handoff::from_checkpoint(text, &json!({ "startSeq": 1, "endSeq": 2 }));
    store(
        &db,
        &sid,
        "compaction",
        json!({
            "status": "completed",
            "reason": "auto",
            "summary": text,
            "metadata": { "handoff": handoff },
            "time": { "created": 0 },
        }),
    );
    let rows_before: i64 = db.with(|c| c.query_row("SELECT count(*) FROM session_message", [], |r| r.get(0))).unwrap();
    let (view, report) = history::load_with_reload(&db, &sid, Boundary::Latest).unwrap();
    assert!(matches!(view[0], Message::Compaction(_)));
    let Message::Synthetic { text, .. } = &view[1] else { panic!("expected the handoff after the checkpoint") };
    assert!(text.contains("<handoff"));
    assert!(text.contains("Objective: Fix the parser"));
    assert!(text.contains("[needs_verification] read the file"));
    assert!(text.contains("Next move: run the tests"));
    assert!(report.restored.iter().any(|r| r.starts_with("handoff:")));
    let rows_after: i64 = db.with(|c| c.query_row("SELECT count(*) FROM session_message", [], |r| r.get(0))).unwrap();
    assert_eq!(rows_before, rows_after, "loading the view writes nothing");
    let exists: i64 = db
        .with(|c| c.query_row("SELECT count(*) FROM session_message WHERE id = ?", [&first], |r| r.get(0)))
        .unwrap();
    assert_eq!(exists, 1, "the shadowed original is still in rally.db");
    // `handoff.enabled: false` leaves the handoff out of the model-visible view, and says so.
    let (view, report) =
        history::load_with_reload_options(&db, &sid, Boundary::Latest, history::ReloadOptions { handoff: false }).unwrap();
    assert!(matches!(view[0], Message::Compaction(_)));
    assert!(
        !view.iter().any(|m| matches!(m, Message::Synthetic { id, .. } if id.starts_with("reload:handoff:"))),
        "{view:?}"
    );
    assert!(report.dropped.iter().any(|r| r.contains("handoff.enabled")), "{report:?}");
    // The checkpoint still stores the handoff: the gate is a view, not a deletion.
    let stored = db.session_messages(&sid).unwrap();
    assert!(stored.iter().any(|(_, m)| m.metadata().is_some_and(|md| md.contains_key("handoff"))));
}
