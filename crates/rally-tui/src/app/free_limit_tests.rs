//! The free usage limit: the transcript notice, the recalled prompt, the OpenCode Go offer (at most
//! once a day) and the suppressed failure toast (2.1.4 `routes/session/index.tsx`).

use super::tests::{app, render};
use super::*;
use crate::keymap::Stroke;
use serde_json::json;

const NOW: i64 = 1_800_000_000_000;

/// The gateway's real refusal for an anonymous free-tier request: it says free models work in
/// OpenCode, i.e. it is refusing this client — not that a daily allowance was used up.
const GATEWAY_REFUSAL: &str =
    "Free usage limit reached. Free models work in OpenCode (https://opencode.ai); subscribe to OpenCode Go to keep going: https://opencode.ai/go";

fn free_limit_session(a: &mut App) -> String {
    let id = "ses_free".to_string();
    a.store.remember(SessionInfo {
        id: id.clone(),
        title: Some("Free".into()),
        agent: Some("build".into()),
        location: LocationRef { directory: "/work/proj".into(), workspace_id: None },
        ..Default::default()
    });
    let msgs: Vec<Message> = serde_json::from_value(json!([
        {"id":"msg_1","type":"user","text":"hello there","time":{"created":NOW - 2000}},
        {"id":"msg_2","type":"assistant","agent":"build","model":{"id":"claude-sonnet","providerID":"anthropic"},
         "time":{"created":NOW - 1000,"completed":NOW},"finish":"error",
         "error":{"type":"provider.free-limit","message":GATEWAY_REFUSAL,"retryAfterMs":49_930_000.0},
         "content":[]},
        {"id":"msg_3","type":"idle","outcome":"failed","time":{"created":NOW},
         "error":{"type":"provider.free-limit","message":GATEWAY_REFUSAL}}
    ]))
    .unwrap();
    a.store.messages.insert(id.clone(), msgs);
    a.store.loaded.insert(format!("session.message:{id}"));
    a.store.loaded.insert(format!("session.pending:{id}"));
    a.route = a.session_route(id.clone());
    a.clock = Some(NOW + 1000);
    id
}

fn step_failed(sid: &str, assistant: &str) -> Event {
    Event {
        id: format!("evt_{}", crate::util::id_body(false)),
        created: NOW,
        kind: "session.step.failed".into(),
        data: json!({ "sessionID": sid, "assistantMessageID": assistant, "error": { "type": "provider.free-limit", "message": GATEWAY_REFUSAL, "retryAfterMs": 49_930_000.0 } }),
        ..Default::default()
    }
}

#[test]
fn notice_keeps_the_gateways_message_and_fabricates_no_reset() {
    let mut a = app();
    free_limit_session(&mut a);
    let lines = render(&mut a, 100, 30);
    let joined = lines.join("\n");
    // The gateway's own wording, wrapped across as many rows as it needs.
    let notice: String = lines.iter().filter_map(|l| l.strip_prefix("     ")).map(str::trim).collect::<Vec<_>>().join(" ");
    assert!(notice.contains(GATEWAY_REFUSAL), "{joined}");    assert!(lines.iter().any(|l| l == "     Upgrade to OpenCode Go → /connect · Switch model → /models"), "{joined}");
    // It does not assert an exhausted allowance, and the gateway's `retry-after` is not shown as a reset.
    assert!(!joined.contains("today's free messages"), "{joined}");
    assert!(!joined.contains("reset"), "{joined}");
    // No "Error:" row: neither on the step nor for the idle marker.
    assert!(!joined.contains("Error:"), "{joined}");
}

#[test]
fn a_server_named_reset_is_shown_and_a_retry_after_is_not() {
    use crate::api::types::{ErrorResponse, SessionError};
    let error = |body: Option<serde_json::Value>| SessionError {
        kind: "provider.free-limit".into(),
        message: GATEWAY_REFUSAL.into(),
        status: Some(429),
        retry_after_ms: Some(49_930_000.0),
        response: body.map(|b| ErrorResponse { body: b.to_string() }),
    };
    use crate::util::usage_limits as ul;
    // Only `retry-after`: no reset is invented.
    assert_eq!(ul::free_limit_text(&error(None), NOW), (GATEWAY_REFUSAL.to_string(), None));
    // The server named `resetsAt`: shown as a reset, next to the gateway's message.
    let named = error(Some(json!({"type": "error", "error": {"type": "FreeUsageLimitError"}, "metadata": {"resetsAt": "2027-01-12T12:00:00.000Z"}})));
    let (text, reset) = ul::free_limit_text(&named, NOW);
    assert_eq!(text, GATEWAY_REFUSAL);
    // The day is the server's, in any timezone (only a midnight reset would drop the time).
    assert!(reset.as_deref().is_some_and(|r| r.starts_with("Jan 12")), "{reset:?}");
    // No message from the server: a neutral sentence, never an assertion that the allowance is gone.
    let mut silent = error(None);
    silent.message.clear();
    let (text, _) = ul::free_limit_text(&silent, NOW);
    assert_eq!(text, "The free tier refused this request.");
    assert!(!text.contains("today's free messages"));
}

#[test]
fn free_limit_recalls_the_prompt_and_offers_go_once_a_day() {
    let mut a = app();
    let sid = free_limit_session(&mut a);
    a.on_event(crate::api::HostKey::local(), step_failed(&sid, "msg_2"));
    assert_eq!(a.editor.text, "hello there");
    assert_eq!(a.dialogs.last().map(|d| d.purpose.as_str()), Some("go-upsell"));
    let lines = render(&mut a, 100, 30);
    let joined = lines.join("\n");
    // The 60-column dialog is centered in 100 columns: its body sits at its 3-column inset.
    let body = lines.iter().find(|l| l.contains("OpenCode Go gives you reliable access")).unwrap();
    assert_eq!(body.find("OpenCode Go gives you"), Some(23), "{joined}");
    // The offer repeats the gateway's reason, not an assertion about today's allowance.
    let body: String = lines.iter().filter_map(|l| l.trim().strip_prefix(" ")).map(str::trim).collect::<Vec<_>>().join(" ");
    assert!(joined.contains("Free usage limit reached. Free models work in OpenCode"), "{joined}");
    assert!(!body.contains("today's free messages"), "{joined}");
    assert!(joined.contains("OpenCode Go gives you reliable access to the best"), "{joined}");
    assert!(joined.contains("https://opencode.ai/go"), "{joined}");
    let buttons = lines.iter().find(|l| l.contains("don't show again")).unwrap();
    assert!(buttons.contains("don't show again             dismiss     subscribe"), "{buttons:?}");
    // Arrows move between the buttons; dismiss closes.
    a.on_key(Stroke::key("left"));
    a.on_key(Stroke::key("return"));
    assert!(a.dialogs.is_empty());
    // The same failure is handled once; another one within a day keeps the offer closed.
    a.editor.clear();
    a.on_event(crate::api::HostKey::local(), step_failed(&sid, "msg_2"));
    assert!(a.editor.is_empty());
    a.store.messages.get_mut(&sid).unwrap().push(serde_json::from_value(json!({"id":"msg_4","type":"user","text":"again","time":{"created":NOW + 10}})).unwrap());
    a.store.messages.get_mut(&sid).unwrap().push(serde_json::from_value(json!({"id":"msg_5","type":"assistant","time":{"created":NOW + 20},"content":[]})).unwrap());
    a.on_event(crate::api::HostKey::local(), step_failed(&sid, "msg_5"));
    assert_eq!(a.editor.text, "again");
    assert!(a.dialogs.is_empty());
    let stored = a.keyed.get("go-upsell").unwrap();
    assert_eq!(stored["lastSeenAt"], json!(NOW + 1000));
}

#[test]
fn a_typed_prompt_is_kept_and_dont_show_again_sticks() {
    let mut a = app();
    let sid = free_limit_session(&mut a);
    a.editor.insert("draft");
    a.on_event(crate::api::HostKey::local(), step_failed(&sid, "msg_2"));
    assert_eq!(a.editor.text, "draft");
    assert!(a.dialogs.is_empty());
    // Don't show again: stored and remembered, even past a day.
    let mut a = app();
    let sid = free_limit_session(&mut a);
    a.on_event(crate::api::HostKey::local(), step_failed(&sid, "msg_2"));
    a.on_key(Stroke::key("left"));
    a.on_key(Stroke::key("left"));
    a.on_key(Stroke::key("return"));
    assert!(a.dialogs.is_empty());
    assert_eq!(a.keyed.get("go-upsell").unwrap()["dontShow"], json!(true));
    a.clock = Some(NOW + 3 * 86_400_000);
    a.editor.clear();
    a.store.messages.get_mut(&sid).unwrap().push(serde_json::from_value(json!({"id":"msg_6","type":"assistant","time":{"created":NOW + 20},"content":[]})).unwrap());
    a.on_event(crate::api::HostKey::local(), step_failed(&sid, "msg_6"));
    assert!(a.dialogs.is_empty());
}

#[test]
fn free_limit_failures_skip_the_failed_toast() {
    let mut a = app();
    let sid = free_limit_session(&mut a);
    let ev = |t: &str| Event { kind: "session.execution.failed".into(), created: NOW, data: json!({ "sessionID": sid, "error": { "type": t, "message": "boom" } }), ..Default::default() };
    a.on_event(crate::api::HostKey::local(), ev("provider.free-limit"));
    assert!(a.toast.is_none());
    a.on_event(crate::api::HostKey::local(), ev("unknown"));
    assert_eq!(a.toast.as_ref().and_then(|t| t.title.as_deref()), Some("Session failed"));
}

#[test]
fn compact_offer_on_short_terminals() {
    let mut a = app();
    let sid = free_limit_session(&mut a);
    a.on_event(crate::api::HostKey::local(), step_failed(&sid, "msg_2"));
    // Short: centered, no art, the body and link without gaps.
    let lines = render(&mut a, 100, 20);
    let joined = lines.join("\n");
    let y = lines.iter().position(|l| l.contains("Free limit reached")).unwrap();
    // Compact: the gateway's reason starts under the header, and the body ends before the link.
    assert!(lines[y + 1].contains("Free usage limit reached."), "{joined}");
    assert!(!joined.contains("today's free messages"), "{joined}");
    let last = lines.iter().position(|l| l.contains("open-source models for ")).unwrap();
    assert!(lines[last].contains("$10/month."), "{joined}");
    assert!(lines[last + 1].contains("https://opencode.ai/go"), "{joined}");
    assert!(lines[last + 2].contains("don't show again"), "{joined}");
    // Narrow: the buttons stack.
    let lines = render(&mut a, 50, 30);
    let joined = lines.join("\n");
    let y = lines.iter().position(|l| l.contains("don't show again")).unwrap();
    assert!(lines[y + 1].contains("dismiss") && lines[y + 2].contains("subscribe"), "{joined}");
}

/// 2.2.5: in shell mode the prompt does not come back and the offer does not open.
#[test]
fn shell_mode_keeps_the_composer_and_skips_the_offer() {
    let mut a = app();
    let sid = free_limit_session(&mut a);
    a.editor.shell = true;
    a.on_event(crate::api::HostKey::local(), step_failed(&sid, "msg_2"));
    assert_eq!(a.editor.text, "");
    assert!(a.editor.shell);
    assert!(a.dialogs.is_empty());
}
