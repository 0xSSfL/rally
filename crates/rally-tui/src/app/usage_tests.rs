//! 2.2 additions to the session view: OpenCode Console usage limits (`/usage`, the model picker action,
//! the prompt label, the sidebar block, the warnings, the refusal notices; `tui/test/usage-limits.test.tsx`),
//! the `/goal` status and dialog, and the store's refresh rules.

use super::tests::{app, render};
use super::*;
use crate::keymap::Stroke;
use crate::store::{Catalog, Effect};
use crate::ui::dialog::Body;
use serde_json::json;

fn contains(lines: &[String], needle: &str) -> bool {
    lines.iter().any(|l| l.contains(needle))
}

/// The `/usage` dialog's own rows, excluding the app chrome around it. The status bar below the
/// dialog shows the *open session's* cost, not report data, so a whole-frame scan can satisfy (or
/// break) a `$`-value assertion with a number the dashboard never drew.
///
/// The slice starts at the dialog's title row (`Usage  ·  <provider> ▾ / <account> ▾`) and ends at
/// its footer hint (the line carrying `esc close`).
fn dashboard(lines: &[String]) -> String {
    let start = lines
        .iter()
        .position(|l| l.trim_start().starts_with("Usage") && l.contains("▾ /"))
        .unwrap_or_else(|| panic!("no /usage dialog in the frame:\n{}", lines.join("\n")));
    let end = lines[start..]
        .iter()
        .position(|l| l.contains("esc close"))
        .map(|i| start + i)
        .unwrap_or_else(|| panic!("no /usage footer in the frame:\n{}", lines.join("\n")));
    lines[start..=end].join("\n")
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Recorded usage of one assistant message, the way the server reports it
/// (`GET /api/rally/usage/records`).
///
/// The dashboard sums these per-message rows, not a session's lifetime `tokens`: a session touched today would
/// otherwise report everything it ever spent inside "Past 24h". The request itself is covered by the server's route
/// test; this suite has no server, so it seeds the rows the fetch would have delivered.
fn recorded(a: &mut App, provider: &str, model: &str, session: &str, tokens: TokenUsage, cost: f64) {
    a.usage.rows.push(crate::api::types::UsageRecord {
        provider_id: provider.into(),
        model_id: model.into(),
        session_id: session.into(),
        time_created: now_ms(),
        tokens,
        cost,
        credential_label: None,
    });
    a.usage.loaded = true;
}

fn model(id: &str, name: &str, input: f64) -> ModelInfo {
    ModelInfo {
        id: id.into(),
        model_id: id.into(),
        provider_id: "opencode".into(),
        name: name.into(),
        status: "active".into(),
        enabled: true,
        cost: vec![ModelCost { input, output: input * 5.0, cache: Default::default() }],
        limit: ModelLimit { context: 1_000_000.0, output: 64_000.0 },
        ..Default::default()
    }
}

/// One request that fills Sol's context costs $4, so the $6 left won't cover three.
fn limits() -> crate::util::usage_limits::Info {
    serde_json::from_value(json!({
        "workspace": { "id": "wrk_1", "name": "Acme", "usageURL": "https://opencode.ai/wrk_1/activity/overview" },
        "budgets": [{
            "id": "picked", "limit": 50, "spent": 44, "scope": "each", "per": "set", "coverage": "models",
            "models": [
                { "providerID": "opencode", "modelID": "gpt-5.6-sol", "name": "GPT 5.6 Sol" },
                { "providerID": "opencode", "modelID": "claude-opus-5", "name": "Claude Opus 5" }
            ],
            "vendors": [], "picked": true, "shared": false, "resetsAt": 1_793_491_200_000.0
        }]
    }))
    .unwrap()
}

/// The upstream fixture: a session on GPT 5.6 Sol whose last turn the model's budget refused.
fn console_app(loaded: bool) -> (App, String) {
    let mut a = app();
    let loc = a.store.location_mut("/work/proj");
    loc.models = Some(vec![model("gpt-5.6-sol", "GPT 5.6 Sol", 4.0), model("claude-opus-5", "Claude Opus 5", 5.0)]);
    loc.providers = Some(vec![ProviderInfo { id: "opencode".into(), name: "OpenCode".into(), integration_id: Some("opencode".into()), ..Default::default() }]);
    loc.integrations = Some(vec![
        json!({"id": "opencode", "name": "OpenCode Console"}),
        json!({"id": "anthropic", "name": "Anthropic"}),
    ]);
    loc.credentials = Some(vec![
        json!({"id": "cred_console", "integrationID": "opencode", "label": "Acme", "active": true}),
        json!({"id": "cred_anthropic", "integrationID": "anthropic", "label": "personal", "active": true}),
    ]);
    if loaded {
        loc.usage_limits = Some(Some(limits()));
    }
    a.default_model = Some(ModelRef { id: "gpt-5.6-sol".into(), provider_id: "opencode".into(), variant: None });
    let id = "ses_usage_limits".to_string();
    a.store.remember(SessionInfo {
        id: id.clone(),
        title: Some("Usage limits".into()),
        agent: Some("build".into()),
        model: Some(ModelRef { id: "gpt-5.6-sol".into(), provider_id: "opencode".into(), variant: None }),
        cost: 6.5,
        tokens: TokenUsage { input: 1200.0, output: 300.0, ..Default::default() },
        time: SessionTime { created: now_ms(), updated: now_ms(), ..Default::default() },
        location: LocationRef { directory: "/work/proj".into(), workspace_id: None },
        ..Default::default()
    });
    // A second provider with recorded usage, no Console connection needed for it to show up.
    a.store.remember(SessionInfo {
        id: "ses_anthropic_usage".into(),
        title: Some("Other provider".into()),
        model: Some(ModelRef { id: "claude-sonnet".into(), provider_id: "anthropic".into(), variant: None }),
        cost: 2.5,
        tokens: TokenUsage { input: 400.0, output: 100.0, ..Default::default() },
        time: SessionTime { created: now_ms(), updated: now_ms(), ..Default::default() },
        location: LocationRef { directory: "/work/proj".into(), workspace_id: None },
        ..Default::default()
    });
    recorded(&mut a, "opencode", "gpt-5.6-sol", &id, TokenUsage { input: 1200.0, output: 300.0, ..Default::default() }, 6.5);
    recorded(&mut a, "anthropic", "claude-sonnet", "ses_anthropic_usage", TokenUsage { input: 400.0, output: 100.0, ..Default::default() }, 2.5);
    let body = json!({ "type": "error", "error": { "type": "BudgetLimitError", "message": "A budget policy for this model has been reached." }, "metadata": { "coverage": "models", "resetsAt": "2026-11-01T00:00:00.000Z" } }).to_string();
    let msgs: Vec<Message> = serde_json::from_value(json!([
        { "id": "msg_user", "type": "user", "text": "Refactor the parser", "time": { "created": 1 } },
        { "id": "msg_refused", "type": "assistant", "agent": "build", "model": { "providerID": "opencode", "id": "gpt-5.6-sol" }, "content": [], "finish": "error",
          "error": { "type": "provider.model-budget-limit", "message": "You've reached the spend limit for this model. Switch models to keep going.", "status": 429, "response": { "body": body } },
          "time": { "created": 2, "completed": 3 } }
    ]))
    .unwrap();
    a.store.messages.insert(id.clone(), msgs);
    a.store.loaded.insert(format!("session.message:{id}"));
    a.store.loaded.insert(format!("session.pending:{id}"));
    a.route = a.session_route(id.clone());
    (a, id)
}

#[test]
fn shows_what_the_workspaces_limits_leave_and_why_a_refused_turn_stopped() {
    let (mut a, _) = console_app(true);
    let lines = render(&mut a, 110, 36);
    let joined = lines.join("\n");
    // The refused turn says which limit stopped it and how to keep going, instead of `Error:`.
    assert!(contains(&lines, "  ┃ GPT 5.6 Sol usage limit reached"), "{joined}");
    let reset = crate::util::usage_limits::format_reset(1_793_491_200_000.0);
    let key = a.models_key();
    assert!(contains(&lines, &format!("  ┃ Resets {reset}. Switch model with {key} to continue.")), "{joined}");
    assert!(!joined.contains("Error:"), "{joined}");
    // The composer shows what's left once the model runs low.
    assert!(contains(&lines, "GPT 5.6 Sol OpenCode  $6 left"), "{joined}");
    // ...and the session warns once.
    a.tick();
    let t = a.toast.clone().expect("warning toast");
    assert_eq!((t.variant.as_str(), t.title.as_deref()), ("warning", Some("Running low on GPT 5.6 Sol")));
    assert_eq!(t.message, format!("$6 left · resets {reset}"));
    assert_eq!(t.action, Some(("View usage".into(), "usage.show".into())));
    a.toast = None;
    a.tick();
    assert!(a.toast.is_none(), "warned once per process");
}

#[test]
fn sidebar_limit_block_sits_between_context_and_mcp() {
    let (mut a, _) = console_app(true);
    let lines = render(&mut a, 160, 40);
    let joined = lines.join("\n");
    let limit = lines.iter().position(|l| l.trim_end().ends_with("Limit")).unwrap_or_else(|| panic!("{joined}"));
    assert!(lines[limit + 1].trim_end().ends_with("$6 remaining"), "{joined}");
    a.disabled_builtins.insert("opencode.sidebar.limit".into());
    let lines = render(&mut a, 160, 40);
    assert!(!contains(&lines, "$6 remaining"));
}

#[test]
fn usage_dashboard_shows_every_provider_and_the_limits_view() {
    let (mut a, _) = console_app(true);
    a.run_command("usage.show", None);
    let lines = render(&mut a, 120, 40);
    let joined = lines.join("\n");
    // A single large dashboard with the analytics chrome. The default range is "Past 24h", which is an
    // hourly series; the day ranges switch to "Daily processed tokens".
    for label in ["All providers", "All accounts", "Past 24h", "7 days", "30 days", "90 days", "Cost", "Tokens", "Limits", "Hourly processed tokens", "Processed tokens", "Cached input", "Uncached input", "Cache savings", "Tokens by type", "Breakdown", "Model", "Hour"] {
        assert!(contains(&lines, label), "missing {label}: {joined}");
    }
    // The day ranges are bucketed per day, so their toggle says Day again.
    a.on_key(Stroke::key("2"));
    let days = render(&mut a, 120, 40);
    assert!(contains(&days, "Day"), "{}", days.join("\n"));
    assert!(contains(&days, "Daily processed tokens"), "{}", days.join("\n"));
    a.on_key(Stroke::key("1"));
    assert!(!joined.contains("All environments"), "the header must not promise a dimension the data lacks: {joined}");
    assert!(contains(&lines, "OpenCode Console") && contains(&lines, "Anthropic"), "{joined}");
    // The status bar also prints `$6.50` (the open session's cost), so assert the totals inside
    // the dialog's own rows or the check could pass without the dashboard drawing them.
    let view = dashboard(&lines);
    assert!(view.contains("$6.50") && view.contains("$2.50"), "{view}");
    // tab → the Limits view: Console's real quota beside providers with no quota at all.
    a.on_key(Stroke::key("tab"));
    let lines = render(&mut a, 120, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "$6.00 left"), "{joined}");
    assert!(contains(&lines, "no quota reported by this provider"), "{joined}");
    // The old per-model limits detail is still reachable from a breakdown row.
    a.on_key(Stroke::key("tab"));
    a.on_key(Stroke::key("tab"));
    a.on_key(Stroke::key("return"));
    let lines = render(&mut a, 120, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "$6 remaining"), "{joined}");
    assert!(contains(&lines, "$44 used of $50"), "{joined}");
}

#[test]
fn a_breakdown_row_for_a_provider_without_limits_still_shows_its_recorded_usage() {
    // Anthropic has no quota endpoint. Clicking its row used to land on "No limits apply", which is
    // a dead end: the row exists precisely because there IS recorded usage behind it.
    let (mut a, _) = console_app(false);
    a.run_command("usage.show", None);
    a.open_usage_model("anthropic/claude-sonnet");
    let lines = render(&mut a, 120, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "500 tokens"), "{joined}");
    assert!(contains(&lines, "1 sessions"), "{joined}");
    assert!(contains(&lines, "$2.50"), "{joined}");
    assert!(contains(&lines, "personal"), "{joined}");
    assert!(contains(&lines, "No remaining allowance reported by this provider"), "{joined}");
    assert!(!contains(&lines, "No limits apply"), "{joined}");
}

#[test]
fn usage_dashboard_works_without_a_console_connection() {    let (mut a, _) = console_app(false);
    a.run_command("usage.show", None);
    assert!(a.store.catalog_active("/work/proj", Catalog::Credentials));
    let lines = render(&mut a, 120, 40);
    let joined = lines.join("\n");
    // Signed out of Console: both providers and local recorded usage remain on the dashboard.
    assert!(contains(&lines, "OpenCode Console") && contains(&lines, "Anthropic"), "{joined}");
    assert!(contains(&lines, "$2.50"), "{joined}");
    assert!(!contains(&lines, "$6.00 left"), "{joined}");
    // With no credentials at all, recorded usage still renders (offline) from cached sessions.
    a.store.location_mut("/work/proj").credentials = Some(vec![]);
    a.refresh_usage_dialog();
    let lines = render(&mut a, 120, 40);
    assert!(contains(&lines, "Anthropic"), "{}", lines.join("\n"));
}

#[test]
fn usage_dashboard_range_metric_and_day_toggles_work() {
    let (mut a, _) = console_app(true);
    a.run_command("usage.show", None);
    let lines = render(&mut a, 120, 40);
    assert!(contains(&lines, "Past 24h"), "{}", lines.join("\n"));
    a.on_key(Stroke::key("3"));
    let lines = render(&mut a, 120, 40);
    assert!(contains(&lines, "90 days"), "{}", lines.join("\n"));
    a.on_key(Stroke::key("1"));
    a.on_key(Stroke::ctrl("r"));
    assert!(a.store.catalog_active("/work/proj", Catalog::Credentials));
    assert_eq!(a.dialogs.last().map(|d| d.purpose.as_str()), Some(super::usage::PURPOSE));
    a.on_key(Stroke::key("d"));
    let lines = render(&mut a, 120, 40);
    assert!(contains(&lines, "2026") || contains(&lines, "-"), "{}", lines.join("\n"));
}

#[test]
fn the_leader_u_keystroke_opens_the_usage_dashboard() {
    let (mut a, _) = console_app(true);
    assert!(a.dialogs.is_empty());
    a.on_key(a.keybinds.leader.clone());
    a.on_key(Stroke::key("u"));
    assert_eq!(a.dialogs.last().map(|d| d.purpose.as_str()), Some(super::usage::PURPOSE));
    let lines = render(&mut a, 120, 40);
    assert!(contains(&lines, "Breakdown"), "{}", lines.join("\n"));
    // The binding is a real keybind, so the footer/command palette can advertise it.
    let usage_key = format!("{} u", a.keybinds.leader_text);
    assert_eq!(a.keybinds.shortcut("usage.show"), usage_key);
}

#[test]
fn the_usage_dashboard_cycles_the_provider_and_account_filters() {
    let (mut a, _) = console_app(true);
    a.on_key(a.keybinds.leader.clone());
    a.on_key(Stroke::key("u"));
    let lines = render(&mut a, 120, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "All providers ▾ / All accounts ▾"), "{joined}");
    assert!(contains(&lines, "OpenCode Console") && contains(&lines, "Anthropic"), "{joined}");
    let view = dashboard(&lines);
    assert!(view.contains("$6.50") && view.contains("$2.50"), "{view}");
    // p → the first provider: the legend and the totals narrow to it.
    a.on_key(Stroke::key("p"));
    let lines = render(&mut a, 120, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "OpenCode Console ▾"), "{joined}");
    assert!(!contains(&lines, "Anthropic"), "the legend only shows the selected provider: {joined}");
    let view = dashboard(&lines);
    assert!(!view.contains("Anthropic"), "the dashboard only shows the selected provider: {view}");
    assert!(view.contains("$6.50") && !view.contains("$2.50"), "{view}");
    // c → that provider's account label.
    a.on_key(Stroke::key("c"));
    let lines = render(&mut a, 120, 40);
    assert!(dashboard(&lines).contains("Acme ▾"), "{}", lines.join("\n"));
    // p → the next provider: the account label belonged to the previous one and is dropped.
    a.on_key(Stroke::key("p"));
    let lines = render(&mut a, 120, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "Anthropic ▾ / All accounts ▾"), "{joined}");
    let view = dashboard(&lines);
    assert!(view.contains("$2.50") && !view.contains("$6.50"), "{view}");
    assert!(view.contains("500 tokens") || view.contains("claude-sonnet"), "{view}");
    // p again → back to All providers and both rows.
    a.on_key(Stroke::key("p"));
    let lines = render(&mut a, 120, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "All providers ▾ / All accounts ▾"), "{joined}");
    let view = dashboard(&lines);
    assert!(view.contains("$6.50") && view.contains("$2.50"), "{view}");
}

#[test]
fn the_breakdown_cost_column_shows_cost_in_tokens_mode() {
    // The defect: in Tokens mode the COST column printed the token count with a `$` in front
    // (`$1500.00` for a 1.5k-token row). It must print the row's real cost, always.
    let (mut a, _) = console_app(true);
    a.run_command("usage.show", None);
    let lines = render(&mut a, 120, 40);
    let view = dashboard(&lines);
    assert!(view.contains("$6.50") && view.contains("$2.50"), "the rows keep their real cost: {view}");
    assert!(!view.contains("$1500.00") && !view.contains("$1.5k") && !view.contains("$1700.00"), "no token count in the cost column: {view}");
    assert!(view.contains("1.5k") && view.contains("500"), "the token column still holds tokens: {view}");
    // Cost mode prints the same numbers; only the sort and the share basis change.
    a.on_key(Stroke::key("tab"));
    a.on_key(Stroke::key("tab"));
    let lines = render(&mut a, 120, 40);
    let view = dashboard(&lines);
    assert!(view.contains("$6.50") && view.contains("$2.50"), "{view}");
    // The day view keeps cost in the cost column as well.
    a.on_key(Stroke::key("d"));
    let lines = render(&mut a, 120, 40);
    let view = dashboard(&lines);
    assert!(view.contains("$6.50") && view.contains("$2.50"), "{view}");
    assert!(!view.contains("$1500.00"), "{view}");
}

/// `(hourly, bucket labels)` of the open dashboard, copied out of the dialog body.
fn series_of(a: &App) -> (bool, Vec<String>) {
    match a.dialogs.last().map(|d| &d.body) {
        Some(Body::Usage(v)) => (v.hourly, v.buckets.iter().map(|b| b.date.clone()).collect()),
        _ => panic!("no usage dialog open"),
    }
}

#[test]
fn the_24h_range_is_bucketed_per_hour_and_longer_ranges_per_day() {
    let (mut a, _) = console_app(true);
    // A second message two hours back, still inside the 24h window.
    let now = now_ms();
    a.usage.rows.push(crate::api::types::UsageRecord {
        provider_id: "anthropic".into(),
        model_id: "claude-sonnet".into(),
        session_id: "ses_earlier_today".into(),
        time_created: now - 2 * 3_600_000,
        tokens: TokenUsage { input: 300.0, output: 20.0, ..Default::default() },
        cost: 0.5,
        credential_label: None,
    });
    a.store.remember(SessionInfo {
        id: "ses_earlier_today".into(),
        title: Some("Earlier".into()),
        model: Some(ModelRef { id: "claude-sonnet".into(), provider_id: "anthropic".into(), variant: None }),
        cost: 0.5,
        tokens: TokenUsage { input: 300.0, output: 20.0, ..Default::default() },
        time: SessionTime { created: now - 2 * 3_600_000, updated: now - 2 * 3_600_000, ..Default::default() },
        location: LocationRef { directory: "/work/proj".into(), workspace_id: None },
        ..Default::default()
    });
    a.run_command("usage.show", None);
    let (hourly, labels) = series_of(&a);
    assert!(hourly, "Past 24h is an hourly series");
    assert!(labels.len() > 1 && labels.len() <= 25, "one bucket per hour of the window: {labels:?}");
    assert!(labels.iter().all(|l| l.len() == 16 && l.ends_with(":00")), "{labels:?}");
    // A 7-day range goes back to daily buckets.
    a.on_key(Stroke::key("2"));
    let (hourly, labels) = series_of(&a);
    assert!(!hourly);
    assert!(labels.len() >= 7 && labels.len() <= 8, "{labels:?}");
    assert!(labels.iter().all(|l| l.len() == 10), "{labels:?}");
}

#[test]
fn an_unpriced_model_makes_the_cache_saving_unknown_not_zero() {
    let (mut a, _) = console_app(true);
    a.usage.rows.clear();
    recorded(
        &mut a,
        "opencode",
        "gpt-5.6-sol",
        "ses_cached",
        TokenUsage { input: 10.0, cache: CacheUsage { read: 1_000_000.0, write: 0.0 }, ..Default::default() },
        0.0,
    );
    // A model with no price at all cannot be priced: the saving is unknown (`—`), never `$0.00`.
    a.store.location_mut("/work/proj").models = Some(vec![ModelInfo { id: "gpt-5.6-sol".into(), provider_id: "opencode".into(), name: "GPT 5.6 Sol".into(), cost: vec![], ..Default::default() }]);
    a.run_command("usage.show", None);
    // The value sits on the line under the `Cache savings` label; read that line alone so another
    // column's `$` value cannot satisfy the assertion.
    let savings = |lines: &[String]| {
        let i = lines.iter().position(|l| l.contains("Cache savings")).unwrap_or_else(|| panic!("no strip:\n{}", lines.join("\n")));
        // The labels share a row and their values the row under it; cache savings is the last column.
        lines[i + 1].split_whitespace().last().unwrap_or("").to_string()
    };
    let lines = render(&mut a, 120, 40);
    assert_ne!(savings(&lines), "$0.00", "an unpriced model must not report zero savings");
    // A free model (a declared zero price) honestly saves $0.00.
    a.store.location_mut("/work/proj").models = Some(vec![ModelInfo {
        id: "gpt-5.6-sol".into(),
        provider_id: "opencode".into(),
        name: "GPT 5.6 Sol".into(),
        cost: vec![ModelCost { input: 0.0, output: 0.0, cache: Default::default() }],
        ..Default::default()
    }]);
    a.refresh_usage_dialog();
    let lines = render(&mut a, 120, 40);
    assert_eq!(savings(&lines), "$0.00", "a free model honestly saves nothing");
}

#[test]
fn model_picker_has_no_usage_action() {
    // 2.2.7 (#62927): `/usage` is the way to the limits; the picker does not offer it.
    let (mut a, _) = console_app(true);
    a.run_command("model.list", None);
    let lines = render(&mut a, 110, 36);
    assert!(contains(&lines, "Favorite ctrl+f"), "{}", lines.join("\n"));
    assert!(!contains(&lines, "Usage ctrl+u"), "{}", lines.join("\n"));
}

#[test]
fn prompt_loads_limits_once_for_a_console_model() {
    let (mut a, _) = console_app(false);
    assert!(!a.store.catalog_active("/work/proj", Catalog::UsageLimits));
    a.tick();
    assert!(a.store.catalog_active("/work/proj", Catalog::UsageLimits));
}

#[test]
fn go_limit_and_credit_notices() {
    let (mut a, sid) = console_app(true);
    let body = json!({ "metadata": { "limitName": "5 hour", "workspace": "wrk_01ABC" } }).to_string();
    let m = a.store.messages.get_mut(&sid).unwrap().last_mut().unwrap();
    m.error = Some(SessionError { kind: "provider.go-limit".into(), message: "Go limit".into(), response: Some(ErrorResponse { body }), ..Default::default() });
    m.touch();
    let lines = render(&mut a, 110, 36);
    let joined = lines.join("\n");
    assert!(contains(&lines, "  ┃ OpenCode Go 5 hour usage limit reached"), "{joined}");
    assert!(contains(&lines, "  ┃ Switch to a free model with"), "{joined}");
    assert!(contains(&lines, "  ┃ Or turn on Extra Usage on your Go page to keep going now:"), "{joined}");
    assert!(contains(&lines, "  ┃ https://opencode.ai/console/wrk_01ABC/go"), "{joined}");
    // Out of credits on a Console-served model.
    let m = a.store.messages.get_mut(&sid).unwrap().last_mut().unwrap();
    m.error = Some(SessionError { kind: "provider.unknown".into(), message: "Payment required".into(), status: Some(402), ..Default::default() });
    m.touch();
    let lines = render(&mut a, 110, 36);
    let joined = lines.join("\n");
    assert!(contains(&lines, "  ┃ Acme is out of credits"), "{joined}");
    assert!(contains(&lines, "  ┃ Paid models are paused until an admin adds credits in OpenCode Console."), "{joined}");
}

fn ev(kind: &str, data: serde_json::Value, dir: Option<&str>) -> Event {
    Event {
        id: format!("evt_{}", crate::util::id_body(false)),
        kind: kind.into(),
        data,
        location: dir.map(|d| LocationRef { directory: d.into(), workspace_id: None }),
        ..Default::default()
    }
}

#[test]
fn store_refetches_only_loaded_catalogs() {
    let mut s = crate::store::Store::new("/work/proj");
    // Nothing loaded: an update for another location only invalidates.
    assert!(s.apply(&ev("integration.updated", json!({}), Some("/elsewhere"))).is_empty());
    assert!(s.apply(&ev("vcs.branch.updated", json!({ "branch": "dev" }), Some("/elsewhere"))).is_empty());
    assert!(s.locations.get("/elsewhere").is_none());
    // Loaded catalogs reload; the branch event refetches VCS instead of patching it.
    s.mark_requested("/work/proj", Catalog::Vcs);
    s.mark_requested("/work/proj", Catalog::Models);
    assert_eq!(s.apply(&ev("vcs.branch.updated", json!({ "branch": "dev" }), Some("/work/proj"))), vec![Effect::Catalog("/work/proj".into(), Catalog::Vcs)]);
    assert_eq!(
        s.apply(&ev("integration.updated", json!({}), Some("/work/proj"))),
        vec![Effect::Catalog("/work/proj".into(), Catalog::Integrations), Effect::Catalog("/work/proj".into(), Catalog::Models), Effect::Catalog("/work/proj".into(), Catalog::Providers)]
    );
    // Budget refusals reload loaded usage limits.
    let failed = |kind: &str| ev("session.step.failed", json!({ "sessionID": "ses_x", "assistantMessageID": "msg_x", "error": { "type": kind, "message": "x" } }), Some("/work/proj"));
    assert!(s.apply(&failed("provider.budget-limit")).is_empty());
    s.mark_requested("/work/proj", Catalog::UsageLimits);
    assert_eq!(s.apply(&failed("provider.model-budget-limit")), vec![Effect::Catalog("/work/proj".into(), Catalog::UsageLimits)]);
    assert!(s.apply(&failed("provider.rate-limit")).is_empty());
}

// ---- /goal ---------------------------------------------------------------------------------

fn goal(status: &str, reason: Option<&str>) -> serde_json::Value {
    json!({ "id": "goal_1", "objective": "Make every parser test pass", "status": status, "reason": reason, "rounds": 3, "maxRounds": 50, "boot": "b", "updatedAt": 1 })
}

#[test]
fn goal_status_follows_changed_events_and_opens_the_dialog() {
    let (mut a, sid) = console_app(true);
    a.tick();
    a.toast = None;
    assert!(a.goal().is_none());
    // No goal: the footer shows nothing and a click explains how to start one.
    a.on_click(crate::ui::text::Click::Custom(super::goal::CLICK.into()));
    assert_eq!(a.toast.as_ref().map(|t| t.message.as_str()), Some("No goal is set. Start one with /goal <objective>."));
    a.toast = None;
    // Events for other sessions are ignored.
    a.on_event(crate::api::HostKey::local(), ev(super::goal::CHANGED, json!({ "sessionID": "ses_other", "goal": goal("active", None) }), Some("/work/proj")));
    assert!(a.goal().is_none());
    a.on_event(crate::api::HostKey::local(), ev(super::goal::CHANGED, json!({ "sessionID": sid, "goal": goal("active", None) }), Some("/work/proj")));
    let lines = render(&mut a, 110, 36);
    let joined = lines.join("\n");
    let footer = lines.iter().find(|l| l.contains("◎ goal")).unwrap_or_else(|| panic!("{joined}"));
    // The goal alone hides the agents hint and never shows rounds.
    assert!(!footer.contains("agents") && !footer.contains("3/50"), "{footer}");
    // A click on the item opens the dialog.
    let hit = a.hits.iter().find(|(_, c)| *c == crate::ui::text::Click::Custom(super::goal::CLICK.into())).cloned().expect("goal hit");
    a.on_click(hit.1);
    let lines = render(&mut a, 110, 36);
    let joined = lines.join("\n");
    assert!(contains(&lines, "Goal") && contains(&lines, "Make every parser test pass") && contains(&lines, "◎ Active"), "{joined}");
    assert!(contains(&lines, "pause p") && contains(&lines, "clear x") && !contains(&lines, "resume r"), "{joined}");
    // A pause arrives as an event; the dialog follows it.
    a.on_event(crate::api::HostKey::local(), ev(super::goal::CHANGED, json!({ "sessionID": sid, "goal": goal("paused", Some("Paused by the user")) }), Some("/work/proj")));
    let lines = render(&mut a, 110, 36);
    let joined = lines.join("\n");
    assert!(contains(&lines, "◎ Paused") && contains(&lines, "Paused by the user") && contains(&lines, "resume r"), "{joined}");
    a.dialogs.clear();
    let lines = render(&mut a, 110, 36);
    assert!(contains(&lines, "◎ goal paused"), "{}", lines.join("\n"));
    a.on_event(crate::api::HostKey::local(), ev(super::goal::CHANGED, json!({ "sessionID": sid, "goal": goal("complete", None) }), Some("/work/proj")));
    let lines = render(&mut a, 110, 36);
    assert!(contains(&lines, "◎ goal met"), "{}", lines.join("\n"));
    // Clearing removes it.
    a.on_event(crate::api::HostKey::local(), ev(super::goal::CHANGED, json!({ "sessionID": sid, "goal": null }), Some("/work/proj")));
    let lines = render(&mut a, 110, 36);
    assert!(!contains(&lines, "◎ goal"));
}

#[test]
fn goal_kickoff_notice_uses_the_goal_icon() {
    let (mut a, sid) = console_app(true);
    let m: Message = serde_json::from_value(json!({ "id": "msg_goal", "type": "synthetic", "text": "x", "description": "Goal: Make every parser test pass", "metadata": { "source": "goal" }, "time": { "created": 4 } })).unwrap();
    a.store.messages.get_mut(&sid).unwrap().push(m);
    let lines = render(&mut a, 110, 36);
    assert!(contains(&lines, "◎ Goal: Make every parser test pass"), "{}", lines.join("\n"));
}

#[test]
fn toast_click_runs_its_action() {
    let (mut a, _) = console_app(true);
    a.tick();
    assert!(a.toast.is_some());
    let _ = render(&mut a, 110, 36);
    let hit = a.hits.first().cloned().expect("toast hit");
    assert_eq!(hit.1, crate::ui::text::Click::Custom(super::view::TOAST_CLICK.into()));
    a.on_click(hit.1);
    assert!(a.toast.is_none());
    assert_eq!(a.dialogs.last().map(|d| d.purpose.as_str()), Some(super::usage::PURPOSE));
}

#[test]
fn a_range_reports_the_messages_in_it_not_each_sessions_lifetime() {
    // The defect: every session touched in the range contributed its whole lifetime `tokens`, so "Past 24h"
    // reported 474M input where the messages spent today were 148M, and the chart put a session's whole history
    // on the day it was last updated. The dashboard must sum the per-message rows the server sends.
    let (mut a, _) = console_app(true);
    a.usage.rows.clear();
    // A session updated today whose messages are split: one spent inside the window, one three days ago.
    let now = now_ms();
    a.store.remember(SessionInfo {
        id: "ses_long".into(),
        title: Some("Long".into()),
        model: Some(ModelRef { id: "gpt-5.6-sol".into(), provider_id: "opencode".into(), variant: None }),
        cost: 90.0,
        tokens: TokenUsage { input: 90_000.0, output: 9_000.0, ..Default::default() },
        time: SessionTime { created: now - 5 * 86_400_000, updated: now, ..Default::default() },
        location: LocationRef { directory: "/work/proj".into(), workspace_id: None },
        ..Default::default()
    });
    let row = |at: i64, input: f64| crate::api::types::UsageRecord {
        provider_id: "opencode".into(),
        model_id: "gpt-5.6-sol".into(),
        session_id: "ses_long".into(),
        time_created: at,
        tokens: TokenUsage { input, output: 0.0, ..Default::default() },
        cost: 0.0,
        credential_label: None,
    };
    a.usage.rows = vec![row(now - 60_000, 1_000.0), row(now - 3 * 86_400_000, 89_000.0)];
    a.usage.loaded = true;
    a.run_command("usage.show", None);
    let view = dashboard(&render(&mut a, 120, 40));
    // Past 24h: only the message spent an hour ago, never the session's 90k lifetime total.
    assert!(view.contains("1.0k"), "the range sums its own messages: {view}");
    assert!(!view.contains("90.0k") && !view.contains("90k"), "no lifetime total leaks in: {view}");
    // The 7-day range reaches the older message, and only then.
    a.on_key(Stroke::key("2"));
    let view = dashboard(&render(&mut a, 120, 40));
    assert!(view.contains("90.0k"), "the wider range reaches the older row: {view}");
}

#[test]
fn the_usage_price_table_never_invents_a_cache_price() {
    // Defect 4: the dashboard said "Cache savings $0.00" for 13M cached tokens on
    // `deepseek-v4.1-flash-free`. Two different situations must not look the same:
    let (mut a, _) = console_app(false);
    let json = |cost: serde_json::Value| -> ModelInfo {
        serde_json::from_value(json!({
            "id": "m", "modelID": "m", "providerID": "hms3", "name": "M",
            "cost": cost, "limit": {"context": 1000000, "output": 64000}
        }))
        .unwrap()
    };
    // A model the catalog calls free (a declared zero price) is priced at zero, honestly.
    a.store.location_mut("/work/proj").models = Some(vec![json(json!([{"input": 0, "output": 0, "cache": {"read": 0, "write": 0}}]))]);
    let prices = a.usage_prices();
    let free = prices.get("hms3/m").expect("a free model is priced");
    assert_eq!((free.input, free.cache_read), (0.0, 0.0));
    // A paid model whose cache-read price the TUI's compact `ModelCost` drops must not be treated as
    // `input − 0` (that would claim the whole input price as saved). It is left out, so the figure
    // reads `—` (unknown) rather than a made-up number.
    a.store.location_mut("/work/proj").models = Some(vec![json(json!([{"input": 0.12, "output": 0.48, "cache": {"read": 0.0024, "write": 0}}]))]);
    assert!(a.usage_prices().get("hms3/m").is_none(), "no invented cache price");
    // A model with no cost entry at all is unknown too.
    a.store.location_mut("/work/proj").models = Some(vec![json(json!([]))]);
    assert!(a.usage_prices().is_empty());
}
