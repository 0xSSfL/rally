//! Compaction (`core/session/compaction.ts`): algorithm unit tests plus an end-to-end run against an
//! OpenAI-compatible mock provider.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::{body::Body, response::Response, routing::post, Router};
use rally_ai::types::{ContentPart, Message as LlmMessage, ToolDefinition, ToolEntry, ToolNamespace};
use rally_config::schema::CompactionBuffer;
use rally_core::compaction::*;
use rally_core::recent_text::*;
use rally_core::{app::App, inbox::Scope, runner::{Engine, Loaded}, session::{CreateInput, PromptInput}};
use rally_schema::event::SessionEvent;
use rally_schema::message::{AssistantContent, CompactionReason, CompactionStatus, ToolState};
use rally_schema::types::{LocationRef, ModelRef};
use rally_schema::Message;
use serde_json::json;
use tokio_util::sync::CancellationToken;

fn msg(v: serde_json::Value) -> Message {
    serde_json::from_value(v).unwrap()
}

fn user(id: &str, text: &str) -> Message {
    msg(json!({"type": "user", "id": id, "time": {"created": 1}, "text": text}))
}

fn assistant(id: &str, text: &str) -> Message {
    msg(json!({
        "type": "assistant", "id": id, "time": {"created": 1}, "agent": "build",
        "model": {"id": "m1", "providerID": "mock"},
        "content": [{"type": "text", "text": text}]
    }))
}

/// A completed summary as history loads it: the kept text, when there is some, sits in `metadata.recent`.
fn compaction(id: &str, summary: &str, recent: &str) -> Message {
    let mut v = json!({
        "type": "compaction", "id": id, "time": {"created": 1},
        "status": "completed", "reason": "auto", "summary": summary
    });
    if !recent.is_empty() {
        v["metadata"] = json!({"recent": recent});
    }
    msg(v)
}

fn model_ref() -> ModelRef {
    ModelRef { id: "m1".into(), provider_id: "mock".into(), variant: None }
}

/// One decoded config document, for reading a folded setting directly.
fn config_entry(value: serde_json::Value) -> rally_config::schema::Entry {
    use rally_config::decode::Decode;
    let info = rally_config::schema::Info::decode(&value).expect("a valid config document");
    rally_config::schema::Entry::document(None, info)
}

/// An assistant message with one completed tool call and its result.
fn tool_assistant(id: &str, call: &str, name: &str, output: &str) -> Message {
    msg(json!({
        "type": "assistant", "id": id, "agent": "build",
        "model": {"id": "m1", "providerID": "mock"},
        "time": {"created": 1},
        "content": [{
            "type": "tool", "id": call, "name": name, "time": {"created": 1},
            "state": {"status": "completed", "input": {}, "content": [{"type": "text", "text": output}]}
        }]
    }))
}

/// A completed checkpoint that keeps `keep` verbatim.
fn compaction_with_keep(id: &str, summary: &str, keep: &str) -> Message {
    msg(json!({
        "type": "compaction", "id": id, "time": {"created": 1},
        "status": "completed", "reason": "auto", "summary": summary,
        "metadata": {"keepID": keep}
    }))
}

/// The text of a stored tool result entry.
fn tool_result_text(message: &Message) -> String {
    let Message::Assistant(a) = message else { panic!() };
    let AssistantContent::Tool { state, .. } = &a.content[0] else { panic!() };
    let content = match state {
        ToolState::Completed { content, .. } => content,
        ToolState::Error { content, .. } => content.as_ref().unwrap(),
        other => panic!("{other:?}"),
    };
    content
        .iter()
        .filter_map(|item| match item {
            rally_schema::types::ToolContent::Text { text } => Some(text.as_str()),
            rally_schema::types::ToolContent::File { .. } => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}


// ------------------------------------------------------------------------------------------
// Token estimate, ceiling
// ------------------------------------------------------------------------------------------

#[test]
fn token_estimate_rounds_like_js() {
    assert_eq!(token_estimate(""), 0);
    assert_eq!(token_estimate("a"), 0);
    assert_eq!(token_estimate("ab"), 1); // 0.5 rounds up
    assert_eq!(token_estimate("abc"), 1);
    assert_eq!(token_estimate("abcdef"), 2); // 1.5 rounds up
    assert_eq!(token_estimate("abcdefghi"), 2);
    // UTF-16 length: one astral char is 2 units.
    assert_eq!(token_estimate("😀"), 1);
    assert_eq!(token_estimate("é"), 0);
}

// ------------------------------------------------------------------------------------------
// HO-01: script-aware estimation and calibration
// ------------------------------------------------------------------------------------------

#[test]
fn script_estimate_reports_error_per_script_on_a_fixed_corpus() {
    // (label, text, script-aware estimate, legacy estimate)
    let corpus: [(&str, &str, u64, u64); 5] = [
        ("ASCII", "The quick brown fox jumps over the lazy dog.", 11, 11),
        ("CJK", "你好世界，这是一个中文句子。", 14, 4),
        ("emoji", "😀🎉🚀", 3, 2),
        ("code", "fn main() { println!(\"hi\"); }", 8, 7),
        ("mixed", "mixed 漢字 and ASCII 123", 7, 6),
    ];
    for (label, text, script, legacy) in corpus {
        assert_eq!(token_estimate_script(text), script, "script estimate for {label}");
        assert_eq!(token_estimate(text), legacy, "legacy estimate for {label}");
    }
    // CJK is never underestimated by the script-aware estimate: a real tokenizer produces about
    // one token per character, and the calibrated correction only ever raises the estimate.
    for text in ["你好世界，这是一个中文句子。", "こんにちは世界", "안녕하세요"] {
        let chars = text.chars().count() as u64;
        assert!(token_estimate_script(text) >= chars, "underestimated {text}: {}", token_estimate_script(text));
        assert!(token_estimate(text) < chars, "the legacy estimate is the underestimate this fixes");
    }
    // The correction is applied to the sum and can only move the estimate toward the measured side.
    let corrected = estimate_text(TokenEstimator::calibrated(1_500, 0), "你好世界");
    assert_eq!(corrected, 6, "4 tokens raised by the 1.5x correction");
    assert_eq!(estimate_text(TokenEstimator::calibrated(500, 0), "你好世界"), 2);
    // The band clamps whatever was stored.
    assert_eq!(TokenEstimator::calibrated(10_000, 0).correction, CALIBRATION_MAX);
    assert_eq!(TokenEstimator::calibrated(1, 0).correction, CALIBRATION_MIN);
}

#[test]
fn script_estimate_is_additive_within_one_token() {
    let long = "x".repeat(1_000);
    let corpus: Vec<&str> = vec![
        "",
        "a",
        "hello world",
        "你好世界",
        "fn main() { println!(\"hi\"); }",
        "😀🎉",
        "Привет мир",
        "日本語のテキスト",
        "mixed 漢字 and ASCII 123",
        &long,
    ];
    let calibrated = TokenEstimator::calibrated(1_500, 0);
    for a in &corpus {
        for b in &corpus {
            let text = format!("{a}{b}");
            let together = token_estimate_script(&text);
            let summed = token_estimate_script(a) + token_estimate_script(b);
            assert!(together.abs_diff(summed) <= 1, "script {a:?} + {b:?}: {together} vs {summed}");
            let together = estimate_text(calibrated, &text);
            let summed = estimate_text(calibrated, a) + estimate_text(calibrated, b);
            assert!(together.abs_diff(summed) <= 1, "calibrated {a:?} + {b:?}: {together} vs {summed}");
        }
    }
}

#[test]
fn media_estimate_scales_with_the_payload_and_clamps_to_the_cap() {
    use rally_ai::media::{MediaAsset, MediaInfo};
    use rally_ai::types::MediaPart;
    let media = |bytes: usize, info: Option<MediaInfo>| {
        let mut asset = MediaAsset::bytes(vec![0; bytes], Some("image/png"));
        asset.info = info;
        ContentPart::Media(MediaPart {
            media: asset,
            filename: None,
            cache: None,
            metadata: None,
            provider_metadata: None,
        })
    };
    let calibrated = TokenEstimator::calibrated(1_000, 0);
    let small = media(1024, None);
    let large = media(8 * 1024 * 1024, None);
    assert_eq!(estimate_part_with(calibrated, &small), IMAGE_TOKEN_ESTIMATE);
    assert!(
        estimate_part_with(calibrated, &large) > estimate_part_with(calibrated, &small),
        "a larger payload must estimate larger"
    );
    // Dimensions, when known, decide the size instead of the payload.
    let huge = media(16, Some(MediaInfo { width: Some(2_000.0), height: Some(2_000.0), ..Default::default() }));
    let expected = (2_000.0 * 2_000.0 / IMAGE_PIXELS_PER_TOKEN as f64).ceil() as u64;
    assert_eq!(estimate_part_with(calibrated, &huge), expected);
    // The model's declared input limit caps one attachment.
    let capped = TokenEstimator::calibrated(1_000, 100);
    assert_eq!(estimate_part_with(capped, &large), 100);
    // Legacy is unchanged: the flat constants.
    assert_eq!(estimate_part(&large), IMAGE_TOKEN_ESTIMATE);
    assert_eq!(estimate_part(&huge), IMAGE_TOKEN_ESTIMATE);
}

#[test]
fn calibration_survives_a_restart_and_clamps() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rally.db");
    let previous;
    {
        let db = rally_storage::Database::open(&path, dir.path()).unwrap();
        assert_eq!(load_calibration(&db, "mock", "m1"), None);
        // A 4x underestimate is clamped to the 2x band.
        let c = record_calibration(&db, "mock", "m1", 100, 400, Some("anchor-1")).unwrap();
        assert_eq!((c.ratio, c.samples), (CALIBRATION_MAX, 1));
        // The same measured response is not folded in twice.
        assert_eq!(record_calibration(&db, "mock", "m1", 100, 100, Some("anchor-1")).unwrap(), c);
        // A new sample is damped: (3 * 2000 + 500) / 4 = 1625.
        let c = record_calibration(&db, "mock", "m1", 1_000, 500, Some("anchor-2")).unwrap();
        assert_eq!((c.ratio, c.samples), (1_625, 2));
        // A stored value outside the band is clamped on read.
        db.kv_set(&calibration_key("mock", "m1"), &serde_json::json!({"ratio": 9_000, "samples": 3})).unwrap();
        previous = load_calibration(&db, "mock", "m1").unwrap();
        assert_eq!(previous.ratio, CALIBRATION_MAX);
    }
    // A new process (a reopened database) reads the stored ratio.
    let db = rally_storage::Database::open(&path, dir.path()).unwrap();
    assert_eq!(load_calibration(&db, "mock", "m1").map(|c| c.ratio), Some(previous.ratio));
    assert_eq!(load_calibration(&db, "mock", "other"), None);
}

// ------------------------------------------------------------------------------------------
// HO-13: deterministic tool-result pruning
// ------------------------------------------------------------------------------------------

#[test]
fn prunes_only_old_oversized_tool_results_and_never_keep_id_ones() {
    let large = "0123456789".repeat(1_000); // 10k code points
    let messages = vec![
        compaction_with_keep("c1", "summary", "a1"),
        user("u1", "first"),
        tool_assistant("a1", "call-1", "shell", &large),
        user("u2", "second"),
        tool_assistant("a2", "call-2", "grep", &large),
        user("u3", "third"),
        tool_assistant("a3", "call-3", "read", &large),
    ];
    // `a1` is referenced by the checkpoint's keepID, and the two newest user turns protect a2/a3.
    let (pruned, cuts) = prune_tool_results(&messages);
    assert!(cuts.is_empty(), "{cuts:?}");
    assert_eq!(pruned, messages);

    // Without the checkpoint, a1 is old enough and oversized: only it is pruned.
    let (pruned, cuts) = prune_tool_results(&messages[1..]);
    assert_eq!(cuts.len(), 1, "{cuts:?}");
    assert_eq!(cuts[0].tool, "call-1");
    assert_eq!(cuts[0].original, 10_000);
    assert_eq!(cuts[0].kept, PRUNE_KEEP_CHARS);
    // Pairing: the call entry survives under its id, with a result entry.
    let text = tool_result_text(&pruned[1]);
    assert!(text.contains("tool result pruned: shell"), "{text}");
    assert!(text.starts_with("0123456789"), "the head is kept");
    assert!(text.ends_with("0123456789"), "the tail is kept");
    // Deterministic: the same input gives byte-identical output and cuts.
    assert_eq!(prune_tool_results(&messages[1..]), (pruned.clone(), cuts.clone()));
    // Nothing else changed.
    assert_eq!(&pruned[..1], &messages[1..2]);
    assert_eq!(&pruned[2..], &messages[3..]);
}

#[test]
fn pruning_shrinks_the_summary_request() {
    use rally_core::lower::to_llm_messages;
    let large = "a line of tool output\n".repeat(10_000);
    let messages = vec![user("u1", "q"), tool_assistant("a1", "c1", "shell", &large), user("u2", "q2"), user("u3", "q3")];
    let (pruned, cuts) = prune_tool_results(&messages);
    assert_eq!(cuts.len(), 1);
    let before = estimate_request(&[], &[], &to_llm_messages(&messages, &model_ref(), None));
    let after = estimate_request(&[], &[], &to_llm_messages(&pruned, &model_ref(), None));
    assert!(after < before, "the summary request must shrink: {after} !< {before}");
}

#[test]
fn a_pruned_result_cites_the_saved_output_path_and_keeps_file_parts() {
    let marker = "[showing lines 1-2000 of 9000; full output saved to /data/tool-output/tool_abc.txt]";
    let output = format!("{}{marker}", "x".repeat(5_000));
    let mut message = tool_assistant("a1", "call-1", "shell", &output);
    if let Message::Assistant(a) = &mut message {
        if let AssistantContent::Tool { state, .. } = &mut a.content[0] {
            if let ToolState::Completed { content, .. } = state {
                content.push(rally_schema::types::ToolContent::File {
                    uri: "file:///tmp/report.png".into(),
                    mime: "image/png".into(),
                    name: None,
                });
            }
        }
    }
    let messages = vec![message, user("u2", "second"), user("u3", "third")];
    let (pruned, cuts) = prune_tool_results(&messages);
    assert_eq!(cuts.len(), 1);
    assert_eq!(cuts[0].saved.as_deref(), Some("/data/tool-output/tool_abc.txt"));
    let Message::Assistant(a) = &pruned[0] else { panic!() };
    let AssistantContent::Tool { state, .. } = &a.content[0] else { panic!() };
    let ToolState::Completed { content, .. } = state else { panic!() };
    let text = match &content[0] {
        rally_schema::types::ToolContent::Text { text } => text.clone(),
        other => panic!("{other:?}"),
    };
    assert!(text.contains("full output at /data/tool-output/tool_abc.txt"), "{text}");
    assert!(matches!(&content[1], rally_schema::types::ToolContent::File { uri, .. } if uri == "file:///tmp/report.png"));
}

// ------------------------------------------------------------------------------------------
// HO-14: structured checkpoint
// ------------------------------------------------------------------------------------------

const CHECKPOINT: &str = "## Goal
- Ship the thing

## Pending asks
- [#2] do the thing

## In progress
- wiring

## Next
1. test

## Done
- (none)

## Decisions
- use sqlite

## Constraints
- no new deps

## Exact identifiers
- `crates/rally-core/src/compaction.rs`

## Unverified
- (none)";

#[test]
fn checkpoint_parses_each_heading_and_flags_missing_ones() {
    let parsed = parse_checkpoint(CHECKPOINT);
    assert!(parsed.missing.is_empty(), "{:?}", parsed.missing);
    assert!(!parsed.degraded());
    assert_eq!(parsed.section("Goal"), Some("- Ship the thing"));
    // Headings match case-insensitively.
    assert_eq!(parsed.section("exact identifiers"), Some("- `crates/rally-core/src/compaction.rs`"));
    // An unknown heading is kept, and is not degradation.
    let parsed = parse_checkpoint(&format!("{CHECKPOINT}\n\n## Notes\n- extra"));
    assert!(!parsed.degraded());
    assert_eq!(parsed.section("Notes"), Some("- extra"));
    // A malformed reply is degraded and names every missing heading.
    let parsed = parse_checkpoint("Sure, here is what happened.");
    assert!(parsed.degraded());
    assert!(parsed.sections.is_empty());
    assert_eq!(parsed.missing.len(), CHECKPOINT_HEADINGS.len());
    // A reply missing one heading is degraded and names exactly that one.
    let parsed = parse_checkpoint(&CHECKPOINT.replace("## Done", "## Finished"));
    assert!(parsed.degraded());
    assert_eq!(parsed.missing, vec!["Done"]);
}

#[test]
fn user_messages_are_kept_verbatim_and_carried_on_update() {
    let awkward = "multi\nline 漢字 😀\nwith a trailing space ";
    let messages = vec![user("u1", "first"), user("u2", awkward), user("u3", "newest")];
    let block = verbatim_user_block(None, &messages, messages.len(), 10_000);
    assert!(block.starts_with(&format!("## {CHECKPOINT_USER_HEADING}")), "{block}");
    assert!(block.contains("### u2"), "{block}");
    assert!(block.contains(awkward), "the user's text is byte-identical:\n{block}");
    // The user section is opaque: a heading inside user text does not become a section.
    let hostile = "## Goal\n- not a section";
    let messages = vec![user("u1", hostile)];
    let block = verbatim_user_block(None, &messages, messages.len(), 10_000);
    let parsed = parse_checkpoint(&format!("{CHECKPOINT}\n\n{block}"));
    assert!(!parsed.degraded());
    assert_eq!(parsed.section("Goal"), Some("- Ship the thing"));
    assert!(parsed.section(CHECKPOINT_USER_HEADING).unwrap().contains(hostile));
    // A later compaction carries the previous checkpoint's entries forward, by id.
    let messages = vec![user("u2", "second"), user("u4", "fourth")];
    let updated = verbatim_user_block(Some(&format!("{CHECKPOINT}\n\n{block}")), &messages, messages.len(), 10_000);
    for text in ["second", "fourth", hostile] {
        assert!(updated.contains(text), "{text} missing:\n{updated}");
    }
    // The budget keeps the newest whole messages and says how many were dropped.
    let many: Vec<Message> = (0..20).map(|i| user(&format!("u{i}"), &"x".repeat(1_000))).collect();
    let block = verbatim_user_block(None, &many, many.len(), 5_000);
    assert!(block.contains("### u19"));
    assert!(!block.contains("### u0\n"));
    assert!(block.contains("older user messages omitted"), "{block}");
}

#[test]
fn finish_checkpoint_keeps_the_reply_and_never_duplicates_the_user_block() {
    let verbatim = "## User messages (verbatim)\n### u1\nhi";
    assert_eq!(finish_checkpoint("## Goal\n- x\n", verbatim), format!("## Goal\n- x\n\n{verbatim}"));
    let already = format!("## Goal\n- x\n\n{verbatim}");
    assert_eq!(finish_checkpoint(&already, verbatim), already);
    assert_eq!(finish_checkpoint("## Goal\n- x", ""), "## Goal\n- x");
    // A partly filled checkpoint is kept and flagged; a complete one is not flagged.
    let partial = finish_checkpoint("## Goal\n- only the goal", verbatim);
    assert_eq!(checkpoint_metadata(&partial, None, false).get("degraded"), Some(&json!(true)));
    assert_eq!(checkpoint_metadata(CHECKPOINT, None, false).get("degraded"), None);
    // A checkpoint whose harness part had to omit something is degraded too, and says why.
    let plan = CheckpointPlan {
        verbatim: verbatim.into(),
        degraded: vec!["2 older user messages omitted from the verbatim section".into()],
    };
    let metadata = checkpoint_metadata(CHECKPOINT, Some(&plan), true);
    let reasons = metadata.get("degradedReasons").unwrap().as_array().unwrap();
    assert!(reasons.iter().any(|r| r.as_str().unwrap().contains("2 older user messages")), "{reasons:?}");
    assert!(reasons.iter().any(|r| r.as_str().unwrap().contains("schema reminder")), "{reasons:?}");
}

#[test]
fn the_structured_prompt_keeps_the_schema_and_the_nudge_recognizes_it() {
    let prompt = build_checkpoint_prompt(false, false);
    for heading in CHECKPOINT_HEADINGS {
        assert!(prompt.contains(&format!("## {heading}")), "{heading} missing from the prompt");
    }
    let update = build_checkpoint_prompt(true, true);
    assert!(update.contains("Update the existing checkpoint"));
    assert!(update.contains("earlier format"));
    assert!(checkpoint_has_heading(CHECKPOINT));
    assert!(checkpoint_has_heading("## Goal\n- only one heading"));
    assert!(!checkpoint_has_heading("## Objective\n- the legacy heading is not the schema"));
    assert!(!checkpoint_has_heading("Sure, here is what happened."));
    assert!(filled("## Objective\n- the legacy validator still accepts the old template"));
}

#[test]
fn compaction_settings_read_the_config_keys() {
    // Defaults are today's behaviour: structured checkpoints, the reload contract and pruning on,
    // the guarded precompute policy.
    let defaults = Settings::from_entries(&[]);
    assert!(defaults.checkpoint_schema && defaults.reload_contract && defaults.prune_tool_results);
    assert_eq!(defaults.precompute, PrecomputeMode::Guarded);
    // Every key is read, and the other settings keep their values.
    let entries = [config_entry(json!({
        "compaction": {
            "checkpoint_schema": false,
            "reload_contract": false,
            "prune_tool_results": false,
            "precompute": "legacy"
        }
    }))];
    let settings = Settings::from_entries(&entries);
    assert!(!settings.checkpoint_schema, "checkpoint_schema");
    assert!(!settings.reload_contract, "reload_contract");
    assert!(!settings.prune_tool_results, "prune_tool_results");
    assert_eq!(settings.precompute, PrecomputeMode::Legacy);
    assert_eq!(
        (settings.auto, settings.background, settings.keep),
        (defaults.auto, defaults.background, defaults.keep),
        "no other setting moves"
    );
    // The guarded policy is explicit too.
    let guarded = Settings::from_entries(&[config_entry(json!({"compaction": {"precompute": "guarded"}}))]);
    assert_eq!(guarded.precompute, PrecomputeMode::Guarded);
}

#[test]
fn ceiling() {
    let tokens = CompactionBuffer::Tokens;
    assert_eq!(calculate_ceiling(0, None, None), None);
    assert_eq!(calculate_ceiling(0, Some(0), Some(&tokens(10))), None);
    // 15% beats the 16k reserve
    assert_eq!(calculate_ceiling(200_000, None, None), Some(170_000));
    // 16k reserve beats 15%
    assert_eq!(calculate_ceiling(100_000, None, None), Some(84_000));
    // a window too small to give up 16k keeps 15%
    assert_eq!(calculate_ceiling(20_000, None, None), Some(17_000));
    assert_eq!(calculate_ceiling(31_999, None, None), Some(31_999 - 4_799));
    assert_eq!(calculate_ceiling(32_000, None, None), Some(16_000));
    // input limit wins over context (85% of it, upstream's 231,199/231,200 boundary); 0 input falls back to context
    assert_eq!(calculate_ceiling(400_000, Some(272_000), None), Some(231_200));
    assert_eq!(calculate_ceiling(100_000, Some(0), None), Some(84_000));
    // explicit buffer
    assert_eq!(calculate_ceiling(100_000, None, Some(&tokens(5_000))), Some(95_000));
    // A buffer that leaves the model no room, such as one set for a larger model, falls back to the default reserve.
    assert_eq!(calculate_ceiling(100_000, None, Some(&tokens(150_000))), Some(84_000));
    assert_eq!(calculate_ceiling(100_000, None, Some(&tokens(100_000))), Some(84_000));
    assert_eq!(calculate_ceiling(100_000, None, Some(&tokens(99_999))), Some(1));
    // An input limit above the context window, as some catalogs and config overrides report, cannot be used in
    // full (2.2.5: 108,799 is not due, 108,800 is); with no context window the input limit is the window.
    assert_eq!(calculate_ceiling(128_000, Some(272_000), None), Some(108_800));
    assert_eq!(calculate_ceiling(0, Some(272_000), None), Some(231_200));
    assert_eq!(summary_room(128_000, Some(272_000), None), 112_000);
    // A percentage buffer is a share of the model's window: 25% of 100k is due at 75,000, not at 74,999.
    let percent = |p: &str| CompactionBuffer::Percent(p.into());
    assert_eq!(calculate_ceiling(100_000, None, Some(&percent("25%"))), Some(75_000));
    assert_eq!(calculate_ceiling(128_000, Some(272_000), Some(&percent("20%"))), Some(102_400));
    // Math.round: 12.5% of 99,999 is 12,499.875 → 12,500; 0.5 rounds up.
    assert_eq!(calculate_ceiling(99_999, None, Some(&percent("12.5%"))), Some(87_499));
    assert_eq!(calculate_ceiling(10, None, Some(&percent("5%"))), Some(9));
    assert_eq!(calculate_ceiling(30, None, Some(&percent("5%"))), Some(28));
    assert_eq!(calculate_ceiling(100_000, None, Some(&percent("99%"))), Some(1_000));
}

#[test]
fn summary_room_leaves_reserve_for_the_summary() {
    assert_eq!(summary_room(200_000, None, None), 184_000);
    assert_eq!(summary_room(400_000, Some(272_000), None), 256_000);
    assert_eq!(summary_room(10_000, None, None), 0);
    assert_eq!(summary_room(0, None, None), 0);
    // A request that cannot generate `RESERVE_MIN` leaves only its own output limit free.
    assert_eq!(summary_room(200_000, None, Some(4_096.0)), 195_904);
    assert_eq!(summary_room(200_000, None, Some(32_000.0)), 184_000);
}

#[test]
fn clip_keeps_head_and_tail_code_points() {
    let short = "a".repeat(2_000);
    assert_eq!(clip(&short), short);
    let long = format!("{}{}{}", "h".repeat(1_000), "m".repeat(500), "t".repeat(1_000));
    assert_eq!(clip(&long), format!("{}\n[… 500 characters omitted …]\n{}", "h".repeat(1_000), "t".repeat(1_000)));
    // 1,500 astral chars are 3,000 UTF-16 units but only 1,500 code points: kept whole.
    let emoji = "😀".repeat(1_500);
    assert_eq!(clip(&emoji), emoji);
    let emoji = "😀".repeat(2_001);
    assert_eq!(clip(&emoji), format!("{}\n[… 1 characters omitted …]\n{}", "😀".repeat(1_000), "😀".repeat(1_000)));
}

#[test]
fn fit_output_lowers_limit_to_room_left() {
    let mut request = base_request();
    request.generation = Some(rally_ai::types::GenerationOptions { max_tokens: Some(30_000.0), ..Default::default() });
    // About 160k estimated: the margin leaves 1,024, the floor takes min(32k, 200k - 160k) = 32k → 30k kept.
    request.messages = vec![LlmMessage::user_text("x".repeat(640_000))];
    let fitted = fit_output(request.clone(), 32_000, 200_000, None);
    assert_eq!(fitted.generation.unwrap().max_tokens, Some(30_000.0));
    // About 182k: under 20k of room is left.
    request.messages = vec![LlmMessage::user_text("x".repeat(728_000))];
    let fitted = fit_output(request.clone(), 32_000, 200_000, None);
    assert_eq!(fitted.generation.unwrap().max_tokens, Some(18_000.0));
    // 250k, past the window: the minimum.
    request.messages = vec![LlmMessage::user_text("x".repeat(1_000_000))];
    let fitted = fit_output(request.clone(), 32_000, 200_000, None);
    assert_eq!(fitted.generation.unwrap().max_tokens, Some(1_024.0));
    // No limit set: unchanged.
    request.generation = None;
    assert!(fit_output(request, 32_000, 200_000, None).generation.is_none());
}

#[test]
fn estimates() {
    let image = ContentPart::Media(rally_ai::types::MediaPart {
        media: rally_ai::MediaAsset::base64("aaaa".to_string(), "IMAGE/PNG".to_string()),
        filename: None,
        cache: None,
        metadata: None,
        provider_metadata: None,
    });
    assert_eq!(estimate_part(&image), 1_500);
    let pdf = ContentPart::Media(rally_ai::types::MediaPart {
        media: rally_ai::MediaAsset::base64("aaaa".to_string(), "application/pdf".to_string()),
        filename: None,
        cache: None,
        metadata: None,
        provider_metadata: None,
    });
    assert_eq!(estimate_part(&pdf), 2_000);
    assert_eq!(estimate_part(&ContentPart::text("12345678")), 2);
    let call = ContentPart::ToolCall(rally_ai::types::ToolCallPart {
        id: "c".into(),
        name: "read".into(),
        namespace: None,
        input: json!({"path": "/a"}),
        provider_executed: None,
        cache: None,
        metadata: None,
        provider_metadata: None,
    });
    // "read" + {"path":"/a"} = 4 + 12 = 16 chars
    assert_eq!(estimate_part(&call), 4);
    let effort = LlmMessage::effort(Some("high".into()), None);
    assert_eq!(estimate_message(&effort), 0);

    let tool = ToolEntry::Tool(ToolDefinition::new("ab", "cd", json!({})));
    // "abcd{}" = 6 chars
    assert_eq!(estimate_tool(&tool), 2);
    let ns = ToolEntry::Namespace(ToolNamespace { name: "ns".into(), description: None, tools: vec![tool.clone(), tool] });
    assert_eq!(estimate_tool(&ns), 1 + 2 + 2);
    let sys = vec![rally_ai::types::SystemPart::text("12345678")];
    assert_eq!(estimate_request(&sys, &[], &[LlmMessage::user_text("1234")]), 3);
}

#[test]
fn estimate_prompt_anchors_on_measured_response() {
    let mut a1 = assistant("a1", "first answer");
    if let Message::Assistant(a) = &mut a1 {
        a.tokens = Some(rally_schema::types::TokenUsage {
            input: 100,
            output: 5,
            reasoning: 2,
            cache: rally_schema::types::CacheUsage { read: 10, write: 1 },
        });
    }
    let messages = vec![user("u1", "first question"), a1, user("u2", "hello world!")];
    let system = [rally_ai::types::SystemPart::text("system prompt")];
    let view = |model: ModelRef, agent: Option<&'static str>| PromptView {
        messages: &messages,
        model,
        provider_metadata_key: "mock".into(),
        input_modalities: &[],
        system: &system,
        tools: &[],
        tail: &[],
        agent,
        anchor: AnchorPolicy::Request,
        estimator: TokenEstimator::LEGACY,
    };
    // measured = input + cache.read + cache.write + output + reasoning; estimated = text since (anchor excluded)
    assert_eq!(estimate_prompt_view(&view(model_ref(), Some("build"))), (118, 3));

    // Everything estimated when the anchor is not the same provider, model, variant or agent.
    let expected = token_estimate("system prompt")
        + token_estimate("first question")
        + token_estimate("first answer")
        + token_estimate("hello world!");
    // Another provider's count is not trusted.
    assert_eq!(estimate_prompt_view(&view(ModelRef { id: "m1".into(), provider_id: "other".into(), variant: None }, Some("build"))), (0, expected));
    // Same provider, another model: not trusted either.
    assert_eq!(estimate_prompt_view(&view(ModelRef { id: "m2".into(), ..model_ref() }, Some("build"))), (0, expected));
    // Same model, another agent: the request's system prompt and tools differ, so not trusted.
    assert_eq!(estimate_prompt_view(&view(model_ref(), Some("plan"))), (0, expected));
    // Same model and agent: anchored again.
    assert_eq!(estimate_prompt_view(&view(model_ref(), Some("build"))), (118, 3));
}

#[test]
fn estimate_prompt_counts_the_request_tail() {
    let messages = vec![user("u1", "hello")];
    let system = [rally_ai::types::SystemPart::text("sys")];
    let tail = [LlmMessage::assistant(vec![ContentPart::text("step limit reached")])];
    let view = PromptView {
        messages: &messages,
        model: model_ref(),
        provider_metadata_key: "mock".into(),
        input_modalities: &[],
        system: &system,
        tools: &[],
        tail: &tail,
        agent: None,
        anchor: AnchorPolicy::Request,
        estimator: TokenEstimator::LEGACY,
    };
    let (measured, estimated) = estimate_prompt_view(&view);
    assert_eq!(measured, 0);
    assert_eq!(
        estimated,
        token_estimate("sys") + token_estimate("hello") + token_estimate("step limit reached"),
        "the tail is part of the request"
    );
}

// ------------------------------------------------------------------------------------------
// Prompt text
// ------------------------------------------------------------------------------------------

const EXPECTED_TEMPLATE: &str = r#"You MUST use this format for your response (you may omit sections that aren't applicable). Do not include the <template> tags in your response.
<template>
## Objective
- [one or two brief sentences describing what the user is trying to accomplish]

## Requirements
- [constraints, preferences, requirements, and scope boundaries stated by the user, or "(none)"]

## Decisions
- [decisions already made and why, or "(none)"]

## Work State
Break the objective into smaller goals and report which are completed, which are being worked on, and which are blocked.
### Completed
- [goals that have been completed; otherwise "(none)"]

### Active
- [goals currently being worked on; otherwise "(none)"]

### Blocked
- [anything blocking progress, and why; otherwise "(none)"]

## Next Move
1. [ordered list of next actions, or "(none)"]

## Relevant Files
List the files and directories, other than the current working directory, that another agent would need to open to continue this work. Include at most 15, most important first. Do not list every file that was read or changed. Include paths outside the current working directory when relevant. If none, write "(none)".
- `[file or directory path]`: [brief reason it matters]

## Important Context
- [facts the next agent cannot continue without and cannot easily find on its own; or "(none)"]
</template>"#;

const EXPECTED_RULES: &str = "Rules:
- Keep each section concise. Use terse, single-line bullets, not prose paragraphs or nested lists.
- Prefer short references over detailed restatement. It is fine to leave out information the next agent can recover from the code or the files listed above.
- Preserve exact file paths, symbols, commands, error strings, URLs, and identifiers.
- Carry forward only user questions or requests that remain unanswered or require further action. Do not repeat ones that newer history has answered or resolved. Preserve exact wording when carrying one forward.
- Preserve consequential workflow state, including whether changes are uncommitted, committed, pushed, under review, or merged.
- Do not mention the summary process or that context was compacted.";

fn shared() -> String {
    [
        "Summarize only what the user and the assistant said and did. Leave out instructions and setup the assistant was given rather than told by the user: repository conventions, instruction files such as AGENTS.md, and environment details like the session ID. The next agent receives current versions of all of these separately.",
        EXPECTED_TEMPLATE,
        EXPECTED_RULES,
        "Do not continue the task or call tools.",
        "Return only the structured summary in the requested format. Do not include a preamble, explanation, or other commentary.",
    ]
    .join("\n\n")
}

const UPDATE_TAIL: [&str; 3] = [
    "Newer history always takes precedence over the existing checkpoint. Preserve previous information unless newer history clearly contradicts, supersedes, resolves, or makes it stale. If something is no longer relevant to continuing the work, you may remove it.",
    "Incorporate newer requirements, decisions, progress, and context. Reconcile Work State and Next Move: move completed work out of Active, remove resolved blockers and answered questions, and preserve unresolved or pending work.",
    "Return only the updated Markdown sections. Do not reproduce the `<conversation-checkpoint>`, `<summary>`, or `<recent-context>` wrapper tags from the previous checkpoint.",
];

#[test]
fn prompt_verbatim() {
    assert_eq!(SUMMARY_TEMPLATE, EXPECTED_TEMPLATE);
    assert_eq!(SUMMARY_RULES, EXPECTED_RULES);
    assert_eq!(
        NUDGE,
        "The previous response did not fill in the required summary template. Do not call tools. Return the summary as text using the exact section headings from the template."
    );
    assert_eq!(
        build_prompt(false, false),
        format!(
            "You MUST summarize the conversation above into a structured summary that will be given to another agent to resume the work.\n\n{}",
            shared()
        )
    );
    // `legacy` only matters for updates
    assert_eq!(build_prompt(false, true), build_prompt(false, false));
    assert_eq!(
        build_prompt(true, false),
        format!(
            "Update the existing checkpoint in the conversation above into one consolidated summary.\n\n{}\n\n{}",
            UPDATE_TAIL.join("\n\n"),
            shared()
        )
    );
    assert_eq!(
        build_prompt(true, true),
        format!(
            "Update the existing checkpoint in the conversation above into one consolidated summary.\n\nThe existing checkpoint was written with an earlier format that recorded far more detail than this one asks for. Rewrite it at the level of detail described below rather than carrying its detail forward. Keep its requirements, decisions, and open questions; they came from earlier conversation with the user.\n\n{}\n\n{}",
            UPDATE_TAIL.join("\n\n"),
            shared()
        )
    );
}

#[test]
fn filled_template_detection() {
    assert!(filled("## Objective\n- do it"));
    assert!(filled("intro\n  ## Next Move  \n"));
    // `###` sub-headings start with `##` too
    assert!(filled("### Active"));
    assert!(!filled("Objective: do it"));
    assert!(!filled("## Objective: x"));
    assert!(!filled(""));
}

// ------------------------------------------------------------------------------------------
// messageToText, split
// ------------------------------------------------------------------------------------------

#[test]
fn message_text_rendering() {
    let u = msg(json!({
        "type": "user", "id": "u", "time": {"created": 1}, "text": "look",
        "skills": [{"id": "s1", "name": "Skill One", "text": "skill body"}, {"id": "s2", "name": "No Text"}],
        "files": [
            {"data": "", "mime": "image/png", "source": {"type": "inline"}, "name": "pic.png"},
            {"data": "", "mime": "text/plain", "source": {"type": "uri", "uri": "file:///a.txt"}},
            {"data": "", "mime": "image/gif", "source": {"type": "inline"}}
        ]
    }));
    assert_eq!(
        message_to_text(&u),
        "[Skill activated: Skill One]\nskill body\n[User]: look\n[Attached image/png: pic.png]\n[Attached text/plain: file:///a.txt]\n[Attached image/gif: inline attachment]"
    );

    let a = msg(json!({
        "type": "assistant", "id": "a", "time": {"created": 1}, "agent": "build",
        "model": {"id": "m1", "providerID": "mock"},
        "content": [
            {"type": "reasoning", "text": ""},
            {"type": "reasoning", "text": "thinking"},
            {"type": "text", "text": "hi"},
            {"type": "tool", "id": "t1", "name": "read", "time": {"created": 1},
             "state": {"status": "completed", "input": {"path": "/a"}, "content": [
                {"type": "text", "text": "line"}, {"type": "file", "uri": "data:x", "mime": "image/png", "name": "p"},
                {"type": "file", "uri": "data:y", "mime": "image/jpeg"}]}},
            {"type": "tool", "id": "t2", "name": "shell", "time": {"created": 1},
             "state": {"status": "error", "input": {"command": "ls"}, "error": {"type": "unknown", "message": "boom"}}},
            {"type": "tool", "id": "t3", "name": "edit", "time": {"created": 1},
             "state": {"status": "streaming", "input": "{\"partial"}}
        ]
    }));
    assert_eq!(
        message_to_text(&a),
        "[Assistant]: hi\n[Assistant tool call]: read({\"path\":\"/a\"})\n[Tool result]: line\n[Attached image/png: p]\n[Attached image/jpeg]\n[Assistant tool call]: shell({\"command\":\"ls\"})\n[Tool error]: boom\n[Assistant tool call]: edit({\"partial)"
    );

    let loc = msg(json!({"type": "location-switched", "id": "l", "time": {"created": 1}, "location": {"directory": "/w"}}));
    assert_eq!(message_to_text(&loc), "[User]: The working directory has been changed to /w.");
    let syn = msg(json!({"type": "synthetic", "id": "s", "time": {"created": 1}, "text": "ctx"}));
    assert_eq!(message_to_text(&syn), "[Synthetic context]: ctx");
    let skill = msg(json!({"type": "skill", "id": "k", "time": {"created": 1}, "skill": "x", "name": "X", "text": "body"}));
    assert_eq!(message_to_text(&skill), "[Skill activated: X]\nbody");
    let shell = msg(json!({"type": "shell", "id": "sh", "time": {"created": 1}, "shellID": "s", "command": "ls", "status": "exited",
        "output": {"output": "a\nb", "cursor": 0, "size": 3, "truncated": false}}));
    assert_eq!(message_to_text(&shell), "[Shell]: ls\na\nb");
    let bg = msg(json!({"type": "shell", "id": "sh", "time": {"created": 1}, "shellID": "s", "command": "ls", "status": "running",
        "metadata": {"background": true}}));
    assert_eq!(message_to_text(&bg), "");
    let no_out = msg(json!({"type": "shell", "id": "sh", "time": {"created": 1}, "shellID": "s", "command": "ls", "status": "running"}));
    assert_eq!(message_to_text(&no_out), "[Shell]: ls\n");
    let sys = msg(json!({"type": "system", "id": "y", "time": {"created": 1}, "text": "instr"}));
    assert_eq!(message_to_text(&sys), "");
    assert_eq!(message_to_text(&compaction("c", "S", "R")), "");
    let idle = msg(json!({"type": "idle", "id": "i", "time": {"created": 1}, "outcome": "succeeded"}));
    assert_eq!(message_to_text(&idle), "");
}

#[test]
fn tool_output_truncation_counts_code_points() {
    let exact = "a".repeat(1_250);
    assert_eq!(truncate_tool_output(&exact), exact);
    let over = "a".repeat(1_251);
    assert_eq!(truncate_tool_output(&over), format!("{}\n[truncated]", "a".repeat(1_250)));
    // 700 astral chars: 1,400 UTF-16 units but only 700 code points → kept whole
    let emoji = "😀".repeat(700);
    assert_eq!(truncate_tool_output(&emoji), emoji);
    let emoji = "😀".repeat(1_300);
    assert_eq!(truncate_tool_output(&emoji), format!("{}\n[truncated]", "😀".repeat(1_250)));
}

#[test]
fn oldest_to_drop_walks_from_newest() {
    let sizes = [5u64, 5, 5, 5];
    assert_eq!(oldest_to_drop(&sizes, |s| *s, 100), 0);
    assert_eq!(oldest_to_drop(&sizes, |s| *s, 10), 2);
    assert_eq!(oldest_to_drop(&sizes, |s| *s, 9), 3);
    assert_eq!(oldest_to_drop(&sizes, |s| *s, 0), 4);
    assert_eq!(oldest_to_drop(&sizes, |s| *s, -1), 4);
}

#[test]
fn split_conversation_boundaries() {
    // Nothing to compact.
    assert_eq!(split_conversation(&[], 15_000), None);
    assert_eq!(split_conversation(&[compaction("c", "S", "")], 15_000), None);

    // Everything fits: keep only the latest exchange.
    let msgs = vec![user("u1", "q1"), assistant("a1", "r1"), user("u2", "q2"), assistant("a2", "r2")];
    assert_eq!(split_conversation(&msgs, 15_000), Some(Split { keep_id: Some("u2".into()) }));
    // Nothing fits: the newest entry is still kept, from its exchange's user message.
    assert_eq!(split_conversation(&msgs, 0), Some(Split { keep_id: Some("u2".into()) }));

    // One exchange, nothing older: summarize it all and keep nothing.
    let one = vec![user("u1", "q1"), assistant("a1", "r1")];
    assert_eq!(split_conversation(&one, 15_000), Some(Split { keep_id: None }));

    // One exchange after a summary that kept recent text: keep everything, summarize only the summary.
    let after = vec![compaction("c", "S", "[User]: old"), user("u1", "q1"), assistant("a1", "r1")];
    assert_eq!(split_conversation(&after, 15_000), Some(Split { keep_id: Some("u1".into()) }));
    // ... but a summary without recent text summarizes everything.
    let after = vec![compaction("c", "S", ""), user("u1", "q1"), assistant("a1", "r1")];
    assert_eq!(split_conversation(&after, 15_000), Some(Split { keep_id: None }));

    // Keep budget: the boundary moves back to the user message at or before the first kept entry.
    let big = "x".repeat(4_000); // 1,000 tokens
    let msgs = vec![
        user("u1", &big),
        assistant("a1", &big),
        user("u2", &big),
        assistant("a2", &big),
        assistant("a3", "short"),
        user("u3", "q3"),
        assistant("a4", "r4"),
    ];
    // keep 1,100 tokens: a2 (1,002 tokens with label) does not fit together with the rest → dropped = 4 (a3);
    // the user boundary at or before it is u2 (entry 2).
    let split = split_conversation(&msgs, 1_100).unwrap();
    assert_eq!(split, Split { keep_id: Some("u2".into()) });
}

// ------------------------------------------------------------------------------------------
// flatten
// ------------------------------------------------------------------------------------------

fn base_request() -> rally_ai::LLMRequest {
    let settings = json!({"baseURL": "http://127.0.0.1:1/v1", "apiKey": "k"});
    let lm = rally_ai::providers::language_model("openai-compatible", "m1", settings.as_object().unwrap()).unwrap();
    rally_ai::LLMRequest::new(lm)
}

#[test]
fn flatten_messages() {
    let mut a = LlmMessage::assistant(vec![
        ContentPart::text("answer"),
        ContentPart::text(""),
        ContentPart::ToolCall(rally_ai::types::ToolCallPart {
            id: "c".into(),
            name: "read".into(),
            namespace: None,
            input: json!({"path": "/a"}),
            provider_executed: None,
            cache: None,
            metadata: None,
            provider_metadata: None,
        }),
    ]);
    a.id = Some("a".into());
    assert_eq!(flatten_message(&a, 0), "[Assistant]: answer\n[Assistant tool call]: read({\"path\":\"/a\"})");
    assert_eq!(flatten_message(&a, OUTPUTS_REMOVED), "[Assistant]: answer\n[Assistant tool call]: read({\"path\":\"/a\"})");
    // Only the user's text is kept from USER_ONLY on.
    assert_eq!(flatten_message(&a, USER_ONLY), "");
    let tool = LlmMessage::tool(rally_ai::types::ToolResultPart {
        id: "c".into(),
        name: "read".into(),
        namespace: None,
        result: rally_ai::types::ToolResultValue::Error(json!({"error": "x"})),
        provider_executed: None,
        cache: None,
        metadata: None,
        provider_metadata: None,
    });
    assert_eq!(flatten_message(&tool, 0), "[Tool error]: {\"error\":\"x\"}");
    assert_eq!(flatten_message(&tool, OUTPUTS_CLIPPED), "[Tool error]: {\"error\":\"x\"}");
    assert_eq!(flatten_message(&tool, OUTPUTS_REMOVED), "[Tool error omitted]");
    assert_eq!(flatten_message(&LlmMessage::system("instr"), 0), "");
    let media = LlmMessage::user(vec![
        ContentPart::text("see"),
        ContentPart::Media(rally_ai::types::MediaPart {
            media: rally_ai::MediaAsset::base64("aaaa".to_string(), "image/png".to_string()),
            filename: None,
            cache: None,
            metadata: None,
            provider_metadata: None,
        }),
    ]);
    assert_eq!(flatten_message(&media, 0), "[User]: see\n[image/png omitted]");
    assert_eq!(flatten_message(&media, USER_ONLY), "[User]: see");
    assert_eq!(flatten_message(&media, OMITTED), "");

    // Long tool outputs are whole at level 0 and clipped from OUTPUTS_CLIPPED on; long inputs from OUTPUTS_REMOVED.
    let long = "y".repeat(3_000);
    let clipped = format!("{}\n[… 1000 characters omitted …]\n{}", "y".repeat(1_000), "y".repeat(1_000));
    let result = LlmMessage::tool(rally_ai::types::ToolResultPart {
        id: "c".into(),
        name: "read".into(),
        namespace: None,
        result: rally_ai::types::ToolResultValue::Text(json!(long)),
        provider_executed: None,
        cache: None,
        metadata: None,
        provider_metadata: None,
    });
    assert_eq!(flatten_message(&result, 0), format!("[Tool result]: {long}"));
    assert_eq!(flatten_message(&result, OUTPUTS_CLIPPED), format!("[Tool result]: {clipped}"));
    let call = LlmMessage::assistant(vec![ContentPart::ToolCall(rally_ai::types::ToolCallPart {
        id: "c".into(),
        name: "write".into(),
        namespace: None,
        input: json!(long),
        provider_executed: None,
        cache: None,
        metadata: None,
        provider_metadata: None,
    })]);
    let quoted = format!("\"{long}\"");
    assert_eq!(flatten_message(&call, OUTPUTS_CLIPPED), format!("[Assistant tool call]: write({quoted})"));
    assert_eq!(flatten_message(&call, OUTPUTS_REMOVED), format!("[Assistant tool call]: write({})", clip(&quoted)));
    let user_long = LlmMessage::user_text(long.clone());
    assert_eq!(flatten_message(&user_long, OUTPUTS_REMOVED), format!("[User]: {long}"));
    assert_eq!(flatten_message(&user_long, USER_ONLY), format!("[User]: {clipped}"));
}

#[test]
fn flatten_and_drop_oldest_keeps_newest_exchanges() {
    let history = vec![
        compaction("c1", "S", "[User]: kept before"),
        user("u1", "q1"),
        assistant("a1", "r1"),
        user("u2", "q2"),
        assistant("a2", "r2"),
    ];
    let mut request = base_request();
    request.system = vec![rally_ai::types::SystemPart::text("sys")];
    request.messages = rally_core::lower::to_llm_messages(&history, &model_ref(), None);
    request.messages.insert(1, LlmMessage::system("instruction update"));

    // The previous summary is rebuilt with its kept text emptied.
    let emptied = msg(json!({
        "type": "compaction", "id": "c1", "time": {"created": 1}, "metadata": {"recent": ""},
        "status": "completed", "reason": "auto", "summary": "S"
    }));
    let lead = rally_core::lower::to_llm_messages(&[emptied], &model_ref(), None);
    let all = flatten_and_drop_oldest(&request, &history, &model_ref(), None).unwrap();
    assert_eq!(all.messages.len(), 2);
    assert_eq!(all.messages[0], lead[0]);
    assert_eq!(
        all.messages[1],
        LlmMessage::user_text("[User]: kept before\n\n[User]: q1\n[Assistant]: r1\n\n[User]: q2\n[Assistant]: r2")
    );

    // Room for the size of the newest exchange (plus the note reserve): every exchange is first cut to its user
    // text, then the oldest are omitted until the rest fit. The newest is shortened but never omitted.
    let fixed = estimate_request(&request.system, &[], &lead) as i64;
    let newest = token_estimate("[User]: q2\n[Assistant]: r2") as i64 + 1;
    let reserve = token_estimate("[3 older exchanges omitted]\n\n") as i64;
    let one = flatten_and_drop_oldest(&request, &history, &model_ref(), Some(fixed + reserve + newest)).unwrap();
    assert!(one.tools.is_empty());
    assert_eq!(one.messages[1], LlmMessage::user_text("[1 older exchange omitted]\n\n[User]: q1\n\n[User]: q2"));
    // Not even the newest exchange's user text fits.
    assert!(flatten_and_drop_oldest(&request, &history, &model_ref(), Some(fixed + reserve)).is_none());
    let tiny = token_estimate("[User]: q2") as i64 + 1;
    let last = flatten_and_drop_oldest(&request, &history, &model_ref(), Some(fixed + reserve + tiny)).unwrap();
    assert_eq!(last.messages[1], LlmMessage::user_text("[2 older exchanges omitted]\n\n[User]: q2"));

    // Without a previous compaction the lead is empty and everything is transcript.
    let plain = vec![user("u1", "q1"), assistant("a1", "r1")];
    let mut request2 = base_request();
    request2.messages = rally_core::lower::to_llm_messages(&plain, &model_ref(), None);
    let flat = flatten_and_drop_oldest(&request2, &plain, &model_ref(), Some(1_000)).unwrap();
    assert_eq!(flat.messages, vec![LlmMessage::user_text("[User]: q1\n[Assistant]: r1")]);
}

fn tool_exchange(request: &str, output: &str) -> Vec<LlmMessage> {
    let call = ContentPart::ToolCall(rally_ai::types::ToolCallPart {
        id: format!("call-{request}"),
        name: "web_search".into(),
        namespace: None,
        input: json!({"query": "q"}),
        provider_executed: None,
        cache: None,
        metadata: None,
        provider_metadata: None,
    });
    let result = LlmMessage::tool(rally_ai::types::ToolResultPart {
        id: format!("call-{request}"),
        name: "web_search".into(),
        namespace: None,
        result: rally_ai::types::ToolResultValue::Text(json!(output)),
        provider_executed: None,
        cache: None,
        metadata: None,
        provider_metadata: None,
    });
    vec![
        LlmMessage::user_text(request.to_string()),
        LlmMessage::assistant(vec![call]),
        result,
        LlmMessage::assistant(vec![ContentPart::text(format!("Answer to {request}"))]),
    ]
}

fn render(group: &[LlmMessage], level: usize) -> String {
    group.iter().map(|m| flatten_message(m, level)).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n")
}

fn size(text: &str) -> i64 {
    if text.is_empty() { 0 } else { token_estimate(text) as i64 + 1 }
}

// session-runner.test.ts "drops tool output in serialized compaction history before omitting exchanges": every
// exchange reaches a level before any reaches the next, oldest first.
#[test]
fn transcript_levels_shorten_oldest_first() {
    let first = tool_exchange("Request 0", &"x".repeat(5_000));
    let second = tool_exchange("Request 1", &"y".repeat(5_000));
    let mut request = base_request();
    request.tools = vec![ToolEntry::Tool(ToolDefinition::new("web_search", "search", json!({})))];
    request.messages = [first.clone(), second.clone()].concat();
    let reserve = token_estimate("[2 older exchanges omitted]\n\n") as i64;

    // Everything fits: whole, no note, no tool definitions.
    let whole = flatten_and_drop_oldest(&request, &[], &model_ref(), None).unwrap();
    assert!(whole.tools.is_empty());
    assert_eq!(whole.messages, vec![LlmMessage::user_text(format!("{}\n\n{}", render(&first, 0), render(&second, 0)))]);
    assert!(render(&first, 0).contains(&"x".repeat(5_000)));

    // Room for the oldest without its tool output and the newest with its output clipped.
    let room = size(&render(&first, OUTPUTS_REMOVED)) + size(&render(&second, OUTPUTS_CLIPPED));
    let out = flatten_and_drop_oldest(&request, &[], &model_ref(), Some(room + reserve)).unwrap();
    let LlmMessage { content, .. } = &out.messages[0];
    let ContentPart::Text(text) = &content[0] else { panic!() };
    assert_eq!(text.text, format!("{}\n\n{}", render(&first, OUTPUTS_REMOVED), render(&second, OUTPUTS_CLIPPED)));
    assert!(text.text.contains("[Tool result omitted]"));
    assert!(text.text.contains("Request 0"));
    assert!(text.text.contains("characters omitted"));
    assert!(!text.text.contains("older exchange"));
}

// "shortens the only exchange's user text when it does not fit"
#[test]
fn transcript_clips_the_only_exchange() {
    let mut request = base_request();
    request.messages = vec![
        LlmMessage::user_text(format!("Request 0: {}", "x".repeat(40_000))),
        LlmMessage::assistant(vec![ContentPart::text("Answer 0")]),
    ];
    let out = flatten_and_drop_oldest(&request, &[], &model_ref(), Some(1_500)).unwrap();
    let ContentPart::Text(text) = &out.messages[0].content[0] else { panic!() };
    assert!(text.text.starts_with("[User]: Request 0: "));
    assert!(text.text.contains("characters omitted"));
    assert!(!text.text.contains(&"x".repeat(2_001)));
    assert!(!text.text.contains("Answer 0"));
    // Below even that, it cannot fit.
    assert!(flatten_and_drop_oldest(&request, &[], &model_ref(), Some(100)).is_none());
}

#[test]
fn without_tail_cuts_at_kept_message() {
    let mut request = base_request();
    let mut a = LlmMessage::user_text("a");
    a.id = Some("u1".into());
    let mut b = LlmMessage::user_text("b");
    b.id = Some("u2".into());
    request.messages = vec![a.clone(), b];
    assert_eq!(without_tail(&request, Some("u2")).messages, vec![a]);
    assert_eq!(without_tail(&request, Some("missing")).messages.len(), 2);
    assert_eq!(without_tail(&request, None).messages.len(), 2);
}

#[test]
fn recent_user_messages_within_keep() {
    let msgs = vec![user("u1", &"x".repeat(400)), assistant("a1", "r"), user("u2", "short")];
    let kept = recent_user_messages(&msgs, &model_ref(), &[], 50);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].id.as_deref(), Some("u2"));
    assert_eq!(recent_user_messages(&msgs, &model_ref(), &[], 1_000).len(), 2);
}

// ------------------------------------------------------------------------------------------
// End to end
// ------------------------------------------------------------------------------------------

fn sse(chunks: &[serde_json::Value]) -> Response {
    let mut body = String::new();
    for c in chunks {
        body.push_str(&format!("data: {c}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    Response::builder().header("content-type", "text/event-stream").body(Body::from(body)).unwrap()
}

fn text_reply(id: &str, text: &str, prompt: u64) -> Response {
    sse(&[
        json!({"id": id, "choices": [{"index": 0, "delta": {"role": "assistant", "content": text}}]}),
        json!({"id": id, "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
               "usage": {"prompt_tokens": prompt, "completion_tokens": 7, "total_tokens": prompt + 7}}),
    ])
}

const SUMMARY: &str = "## Goal
- Answer questions about the project

## Pending asks
- (none)

## In progress
- (none)

## Next
1. (none)

## Done
- (none)

## Decisions
- (none)

## Constraints
- (none)

## Exact identifiers
- (none)

## Unverified
- (none)";

struct NoStore;
#[async_trait::async_trait]
impl rally_tools::websearch::WebSearchStore for NoStore {
    async fn kv_get(&self, _: &str) -> Option<serde_json::Value> {
        None
    }
    async fn kv_set(&self, _: &str, _: serde_json::Value) {}
    async fn kv_remove(&self, _: &str) {}
    async fn api_key(&self, _: &str) -> Option<String> {
        None
    }
}

async fn prompt(app: &Arc<App>, session: &str, text: &str) {
    app.sessions.prompt(session, PromptInput { text: text.into(), ..Default::default() }).await.unwrap();
    app.coordinator().wake(session, Scope::Input);
    tokio::time::sleep(Duration::from_millis(50)).await;
    tokio::time::timeout(Duration::from_secs(20), app.coordinator().await_idle(session)).await.unwrap();
}

/// HO-02: with no measured response, the estimate must be the request's own components, summed
/// by the same size math the estimator uses.
fn assert_estimate_is_the_request(engine: &Engine, loaded: &Loaded, step_limit: bool) -> rally_ai::LLMRequest {
    let (request, _, size) = engine.request_with_size(loaded, step_limit);
    assert!(!size.anchored, "no measured response in this context");
    assert_eq!(size.anchor_measured, 0);
    let estimator = engine.estimator(loaded);
    assert_eq!(
        size.remainder_estimated,
        estimate_request_with(estimator, &request.system, &request.tools, &request.messages),
        "the estimate is the request, component by component"
    );
    request
}

fn last_message(app: &Arc<App>, session: &str) -> Message {
    app.db.session_messages(session).unwrap().into_iter().map(|(_, m)| m).last().unwrap()
}

fn user_id(app: &Arc<App>, session: &str, text: &str) -> String {
    app.db
        .session_messages(session)
        .unwrap()
        .into_iter()
        .find_map(|(_, m)| matches!(&m, Message::User { text: t, .. } if t == text).then(|| m.id().to_string()))
        .unwrap()
}

fn raw_row(app: &Arc<App>, id: &str) -> serde_json::Value {
    let data: String = app.db.with(|c| c.query_row("SELECT data FROM session_message WHERE id = ?", [id], |r| r.get(0))).unwrap();
    serde_json::from_str(&data).unwrap()
}

#[tokio::test]
async fn compacts_against_mock_provider() {
    let root = std::env::temp_dir().join(format!("rally-compaction-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    for (k, v) in [("XDG_DATA_HOME", "data"), ("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")] {
        unsafe { std::env::set_var(k, root.join(v)) };
    }
    unsafe {
        std::env::set_var("RALLY_DISABLE_MODELS_FETCH", "1");
        std::env::set_var("RALLY_TEST_HOME", root.join("home"));
    }

    // mode 0: template summary; 1: ignore the template once, then comply after the nudge; 2: never comply.
    let mode = Arc::new(AtomicUsize::new(0));
    let primary = Arc::new(AtomicUsize::new(0));
    let compactions = Arc::new(parking_lot::Mutex::new(Vec::<serde_json::Value>::new()));
    let primaries = Arc::new(parking_lot::Mutex::new(Vec::<serde_json::Value>::new()));
    let (m2, p2, c2, b2) = (mode.clone(), primary.clone(), compactions.clone(), primaries.clone());
    let router = Router::new().route(
        "/v1/chat/completions",
        post(move |body: axum::Json<serde_json::Value>| {
            let raw = body.0.to_string();
            let reply = if raw.contains("You name conversations") {
                text_reply("t", "Title", 3)
            } else if raw.contains("You MUST summarize the conversation above") || raw.contains("Update the existing checkpoint") {
                c2.lock().push(body.0.clone());
                let nudged = raw.contains("did not fill in the required summary template");
                match m2.load(Ordering::SeqCst) {
                    0 => text_reply("s", SUMMARY, 50),
                    1 if nudged => text_reply("s", SUMMARY, 60),
                    _ => text_reply("s", "Sure, here is what happened.", 40),
                }
            } else {
                b2.lock().push(body.0.clone());
                let n = p2.fetch_add(1, Ordering::SeqCst) + 1;
                text_reply("c", &format!("answer {n}"), 20)
            };
            async move { reply }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    std::fs::write(
        project.join("rally.json"),
        json!({
            "model": "mock/m1",
            "providers": {"mock": {
                "name": "Mock",
                "package": "@opencode/ai/providers/openai-compatible",
                "settings": {"baseURL": format!("http://127.0.0.1:{port}/v1"), "apiKey": "test"},
                "models": {"m1": {"name": "Mock One", "limit": {"context": 100000, "output": 4096}}}
            }}
        })
        .to_string(),
    )
    .unwrap();

    let global = rally_util::Global::acquire().unwrap();
    let db = rally_storage::Database::open(&global.database("latest"), &global.data).unwrap();
    let app = App::new(global, db, "2.0.26");
    let services = rally_tools::tools::Services {
        formatter: Arc::new(rally_tools::formatter::Formatter::new()),
        ripgrep: Arc::new(rally_tools::ripgrep::Ripgrep::new(app.global.bin.clone(), reqwest::Client::new())),
        shell: rally_tools::shell::service::ShellService::new(app.global.data.clone(), None),
        websearch: Arc::new(rally_tools::websearch::WebSearch::new(Arc::new(NoStore), reqwest::Client::new())),
        http: reqwest::Client::new(),
    };
    let engine = Engine::new(app.clone(), &services);
    engine.install();

    let s = app
        .sessions
        .create(CreateInput { location: Some(LocationRef { directory: project.display().to_string(), workspace_id: None }), ..Default::default() })
        .await
        .unwrap();
    prompt(&app, &s.id, "first question").await;
    prompt(&app, &s.id, "second question").await;

    // HO-02: the estimate is built from the request actually assembled, not from a parallel
    // reconstruction. A session with no response yet has no anchor, so the estimate must equal the
    // request's own components (system, tools, messages), step-limit message included.
    let fresh = app
        .sessions
        .create(CreateInput { location: Some(LocationRef { directory: project.display().to_string(), workspace_id: None }), ..Default::default() })
        .await
        .unwrap();
    app.sessions.prompt(&fresh.id, PromptInput { text: "estimate this".into(), ..Default::default() }).await.unwrap();
    let selected = engine.select(&fresh.id).await.unwrap();
    rally_core::instruction_state::prepare(&app.bus, &selected.sources, &fresh.id).unwrap();
    let unanchored = engine.load(selected).await.unwrap();
    let request = assert_estimate_is_the_request(&engine, &unanchored, true);
    // The step-limit message is sent, so it is counted.
    assert!(
        matches!(request.messages.last().and_then(|m| m.content.last()), Some(ContentPart::Text(t)) if t.text == rally_core::retry::MAX_STEPS_PROMPT),
        "the step-limit message is the request's tail"
    );
    // The request's tools, not the snapshot's pre-hook set: patch is not advertised for this model.
    let names: Vec<&str> = request.tools.iter().map(ToolEntry::name).collect();
    assert!(!names.contains(&"patch"), "{names:?}");
    assert!(names.contains(&"edit") && names.contains(&"write"), "{names:?}");
    let defaults = unanchored.sel.snapshot.definitions(&rally_tools::DefinitionContext::default(), None);
    let default_description =
        |name: &str| defaults.iter().find(|d| d.name == name).unwrap_or_else(|| panic!("{name} in {defaults:?}")).description.clone();
    let sent_description = |name: &str| match request.tools.iter().find(|t| t.name() == name).unwrap() {
        ToolEntry::Tool(t) => t.description.clone(),
        ToolEntry::Namespace(_) => panic!("{name} is a namespace"),
    };
    // The shell tool names the shell that will run, not the bare registered description.
    assert!(sent_description("shell").contains("Commands run on"), "{}", sent_description("shell"));
    assert_ne!(sent_description("shell"), default_description("shell"));
    // The subagent tool lists the agents it can dispatch.
    assert!(sent_description("subagent").contains("Available subagents:"), "{}", sent_description("subagent"));
    assert_ne!(sent_description("subagent"), default_description("subagent"));
    // A disabled web search is dropped from the request, and the estimate follows the request.
    assert!(defaults.iter().any(|d| d.name == "websearch"), "web search is advertised by default");
    let mut no_search = unanchored.clone();
    no_search.websearch_disabled = true;
    let request = assert_estimate_is_the_request(&engine, &no_search, false);
    assert!(!request.tools.iter().any(|t| t.name() == "websearch"));

    // Auto: a small conversation in a 100k window is not due.
    let loaded = engine.load(engine.select(&s.id).await.unwrap()).await.unwrap();
    let (request, _) = engine.request(&loaded, false);
    assert!(!request.tools.iter().any(|t| t.name() == "patch"));
    let (measured, estimated) = engine.estimate_prompt(&loaded);
    assert_eq!(measured, 27, "latest response's prompt + output");
    assert_eq!(estimated, 0, "nothing after the anchor");
    let out = engine.compact(&loaded, Trigger::Auto, CancellationToken::new()).await.unwrap();
    assert_eq!(out, CompactOutcome::Skipped);
    assert!(compactions.lock().is_empty());

    // Overflow: summarize the first exchange, keep the second verbatim.
    let out = engine.compact(&loaded, Trigger::Overflow, CancellationToken::new()).await.unwrap();
    assert_eq!(out, CompactOutcome::Completed);
    let Message::Compaction(c) = last_message(&app, &s.id) else { panic!("{:#?}", last_message(&app, &s.id)) };
    // The kept messages are referenced by their first message, not stored as text.
    let second = user_id(&app, &s.id, "second question");
    assert_eq!(c.metadata.as_ref().and_then(|m| m.get("keepID")), Some(&json!(second)));
    assert!(raw_row(&app, &c.id).get("recent").is_none());
    match &c.status {
        CompactionStatus::Completed { reason, summary, model, tokens, cost, .. } => {
            assert_eq!(*reason, CompactionReason::Auto);
            assert!(summary.starts_with(SUMMARY), "{summary}");
            // HO-14: the user's own words ride along, verbatim. The kept tail starts at the
            // second question, so the block carries what came before it.
            assert!(summary.contains(&format!("## {CHECKPOINT_USER_HEADING}")), "{summary}");
            assert!(summary.contains("first question"), "{summary}");
            assert_eq!(model.as_ref().map(|m| m.id.as_str()), Some("m1"));
            assert_eq!(tokens.as_ref().map(|t| t.input), Some(50));
            assert_eq!(*cost, Some(0.0));
        }
        other => panic!("{other:?}"),
    }
    // HO-15: the checkpoint names the range it shadows, and the kept tail is its boundary.
    let shadowed = c.metadata.as_ref().and_then(|m| m.get("shadowed")).expect("the shadowed range");
    assert_eq!(shadowed["provider"], "mock");
    assert_eq!(shadowed["model"], "m1");
    let second_seq: i64 = app
        .db
        .with(|conn| conn.query_row("SELECT seq FROM session_message WHERE session_id = ? AND id = ?", [s.id.as_str(), second.as_str()], |r| r.get(0)))
        .unwrap();
    assert_eq!(shadowed["endSeq"], json!(second_seq), "the kept message starts the tail");
    assert!(shadowed["startSeq"].as_i64().unwrap() < second_seq);
    assert!(shadowed["tokenCount"].as_u64().unwrap() > 0);
    // HO-17: the handoff is derived from the same checkpoint and stored beside the range.
    assert!(c.metadata.as_ref().and_then(|m| m.get("handoff")).is_some(), "{:?}", c.metadata);
    // The shadowed exchange is retrievable on demand, and is not in the normal view.
    let (range, recovered) = rally_core::history::recover_shadowed(&app.db, &s.id).unwrap().expect("a recorded range");
    assert_eq!(range.end_seq, second_seq);
    let recovered = recovered.into_iter().map(|(_, m)| m).collect::<Vec<_>>();
    let recovered_text = serde_json::to_string(&recovered).unwrap();
    assert!(recovered_text.contains("first question") && recovered_text.contains("answer 1"), "{recovered_text}");
    assert!(!recovered_text.contains("second question"), "{recovered_text}");
    let normal = rally_core::runner::history_for_runner(&app.bus, &s.id, &model_ref()).unwrap();
    let normal_text = serde_json::to_string(&normal).unwrap();
    assert!(!normal_text.contains("answer 1"), "the shadowed assistant text is not re-injected: {normal_text}");
    {
        let bodies = compactions.lock();
        assert_eq!(bodies.len(), 1);
        let messages = bodies[0]["messages"].as_array().unwrap();
        let last = messages.last().unwrap();
        assert_eq!(last["role"], "user");
        assert_eq!(last["content"].as_str().map(str::to_string).unwrap_or_else(|| last["content"][0]["text"].as_str().unwrap().to_string()), build_checkpoint_prompt(false, false));
        let raw = serde_json::to_string(messages).unwrap();
        assert!(raw.contains("first question") && raw.contains("answer 1"));
        assert!(!raw.contains("second question"), "{raw}");
        assert_eq!(bodies[0]["max_completion_tokens"], 4096);
    }

    // History after it starts from the checkpoint, whose kept text is rebuilt from `keepID`.
    let history = rally_core::runner::history_for_runner(&app.bus, &s.id, &model_ref()).unwrap();
    assert!(matches!(&history[0], Message::Compaction(c) if matches!(c.status, CompactionStatus::Completed { .. })));
    // HO-17: the structured handoff is re-attached right after the checkpoint, in memory only.
    assert_eq!(history.len(), 2);
    assert!(matches!(&history[1], Message::Synthetic { text, .. } if text.contains("<handoff")), "{:?}", history[1]);
    assert_eq!(kept(&history[0]), "[User]: second question\n\n[Assistant]: answer 2");
    // The completed compaction is the last message: auto is not due right after it.
    // The reload event fires once per checkpoint and lists what came back and what was left out.
    let mut events = app.bus.subscribe();
    let loaded = engine.load(engine.select(&s.id).await.unwrap()).await.unwrap();
    let mut reloaded = None;
    while let Ok(event) = events.try_recv() {
        if event.kind == "session.compaction.reloaded" {
            reloaded = Some(event.data.clone());
        }
    }
    let reloaded = reloaded.expect("the reload event");
    assert_eq!(reloaded["checkpoint"], json!(history[0].id()), "{reloaded}");
    assert!(reloaded["restored"].is_array() && reloaded["dropped"].is_array(), "{reloaded}");
    assert_eq!(engine.compact(&loaded, Trigger::Auto, CancellationToken::new()).await.unwrap(), CompactOutcome::Skipped);
    // Nothing to compact yet: only the checkpoint is loaded.
    let out = engine.compact(&loaded, Trigger::Overflow, CancellationToken::new()).await.unwrap();
    assert_eq!(out, CompactOutcome::Failed(rally_schema::types::SessionError::new("compaction.unavailable", "Nothing to compact yet")));

    // The next request opens with the checkpoint.
    // HO-03: one estimate per step. This turn is one step (the mock replies with text), and the
    // end-of-turn precompute is guard-skipped when the session goes idle with no queued input.
    let estimates_before = rally_core::runner::estimate_calls();
    prompt(&app, &s.id, "third question").await;
    assert_eq!(rally_core::runner::estimate_calls() - estimates_before, 1, "one prompt assembly and estimate per step");
    {
        let bodies = primaries.lock();
        let body = bodies.last().unwrap();
        let raw = body["messages"].to_string();
        assert!(raw.contains("<conversation-checkpoint>"), "{raw}");
        assert!(raw.contains("<recent-context>\\n[User]: second question"), "{raw}");
        // The summarized assistant text is gone; the user's asks survive verbatim in the checkpoint.
        assert!(!raw.contains("answer 1"), "{raw}");
        assert!(raw.contains("first question"), "{raw}");
    }

    // Manual compaction with a nudge: the update prompt is used, the reply is retried once.
    mode.store(1, Ordering::SeqCst);
    let input_id = rally_schema::id::message();
    app.bus
        .commit_one(SessionEvent::CompactionStarted {
            session_id: s.id.clone(),
            reason: CompactionReason::Manual,
            input_id: Some(input_id.clone()),
        })
        .unwrap();
    let loaded = engine.load(engine.select(&s.id).await.unwrap()).await.unwrap();
    let out = engine.compact(&loaded, Trigger::Manual { input_id: input_id.clone() }, CancellationToken::new()).await.unwrap();
    assert_eq!(out, CompactOutcome::Completed);
    {
        let bodies = compactions.lock();
        assert_eq!(bodies.len(), 3, "first reply + nudged retry");
        let raw = bodies[2]["messages"].to_string();
        assert!(raw.contains("Update the existing checkpoint"));
        assert!(raw.contains(NUDGE));
    }
    let Message::Compaction(c) = last_message(&app, &s.id) else { panic!() };
    assert_eq!(c.id, input_id);
    // One exchange after a summary that kept recent text: keep it all verbatim.
    let third = user_id(&app, &s.id, "third question");
    assert_eq!(c.metadata.as_ref().and_then(|m| m.get("keepID")), Some(&json!(third)));
    // HO-15: every compaction row names its range, this update included.
    assert!(c.metadata.as_ref().and_then(|m| m.get("shadowed")).is_some(), "{:?}", c.metadata);
    let history = rally_core::runner::history_for_runner(&app.bus, &s.id, &model_ref()).unwrap();
    assert_eq!(kept(&history[0]), "[User]: third question\n\n[Assistant]: answer 3");
    match &c.status {
        CompactionStatus::Completed { reason, summary, tokens, .. } => {
            assert_eq!(*reason, CompactionReason::Manual);
            assert!(summary.starts_with(SUMMARY), "{summary}");
            // The update carried the first checkpoint's user block forward. The kept tail starts
            // at the third question, so that one is not in the block yet.
            assert!(summary.contains("first question"), "{summary}");
            // both calls are billed on the compaction message
            assert_eq!(tokens.as_ref().map(|t| t.input), Some(100));
        }
        other => panic!("{other:?}"),
    }

    // A reply that never fills the template fails the compaction.
    mode.store(2, Ordering::SeqCst);
    prompt(&app, &s.id, "fourth question").await;
    let loaded = engine.load(engine.select(&s.id).await.unwrap()).await.unwrap();
    let out = engine.compact(&loaded, Trigger::Overflow, CancellationToken::new()).await.unwrap();
    let expected = rally_schema::types::SessionError::new("compaction.failed", "Compaction summary did not match the required template");
    assert_eq!(out, CompactOutcome::Failed(expected.clone()));
    let Message::Compaction(c) = last_message(&app, &s.id) else { panic!() };
    match &c.status {
        CompactionStatus::Failed { error, tokens, .. } => {
            assert_eq!(error, &expected);
            assert_eq!(tokens.as_ref().map(|t| t.input), Some(80));
        }
        other => panic!("{other:?}"),
    }
    // A failed compaction does not move the history boundary.
    let history = rally_core::runner::history_for_runner(&app.bus, &s.id, &model_ref()).unwrap();
    assert_eq!(history[0].id(), input_id);

    // Automatic compaction off: overflow skips too.
    std::fs::write(
        project.join("rally.json"),
        json!({
            "model": "mock/m1",
            "compaction": {"auto": false},
            "providers": {"mock": {
                "name": "Mock",
                "package": "@opencode/ai/providers/openai-compatible",
                "settings": {"baseURL": format!("http://127.0.0.1:{port}/v1"), "apiKey": "test"},
                "models": {"m1": {"name": "Mock One", "limit": {"context": 100000, "output": 4096}}}
            }}
        })
        .to_string(),
    )
    .unwrap();
    engine.invalidate_locations();
    let loaded = engine.load(engine.select(&s.id).await.unwrap()).await.unwrap();
    assert_eq!(engine.compact(&loaded, Trigger::Overflow, CancellationToken::new()).await.unwrap(), CompactOutcome::Skipped);

    std::fs::remove_dir_all(&root).ok();
}
