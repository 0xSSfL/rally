//! `/health` tests: the panel reads `~/.local/state/rally/health.json` and shows it, or says
//! `unknown (remote)` when the location does not run here.

use super::tests::{app, render};
use super::*;
use rally_core::health::{Health, State};
use rally_util::Global;

const NOW: i64 = 1_700_000_000_000;

/// An app on this machine, with a fixed clock so cooldowns read deterministically.
fn local_app() -> App {
    let mut a = app();
    a.opts.local_server = true;
    a.clock = Some(NOW);
    a
}

/// A `Global` under a fresh temp directory (never the user's `~/.local/state/rally`).
fn fixture_global(name: &str) -> (std::path::PathBuf, Global) {
    let root = std::env::temp_dir().join(format!("rally-tui-health-{name}-{}", crate::util::id_body(false)));
    let dir = |p: &str| {
        let d = root.join(p);
        std::fs::create_dir_all(&d).unwrap();
        d
    };
    let global = Global {
        home: dir("home"),
        data: dir("data"),
        cache: dir("cache"),
        config: dir("config"),
        state: dir("state"),
        tmp: dir("tmp"),
        bin: dir("bin"),
        log: dir("log"),
        repos: dir("repos"),
    };
    (root, global)
}

/// Write the registry file in its real on-disk shape and load it back the way the panel does.
fn fixture_health(name: &str, records: serde_json::Value) -> (std::path::PathBuf, Health) {
    let (root, global) = fixture_global(name);
    let body = serde_json::json!({ "version": 1, "records": records });
    std::fs::write(Health::path(&global), serde_json::to_string_pretty(&body).unwrap()).unwrap();
    let health = Health::load(&global);
    assert!(health.records().next().is_some(), "the fixture must load");
    (root, health)
}

fn record(provider: &str, account: Option<&str>, model: &str, state: &str, retry_at: f64, failures: u32, kind: &str) -> serde_json::Value {
    serde_json::json!({
        "provider": provider,
        "account": account,
        "model": model,
        "state": state,
        "retry_at": retry_at,
        "last_ok": 0.0,
        "last_error": if retry_at > 0.0 { NOW as f64 } else { 0.0 },
        "failures": failures,
        "kind": kind,
    })
}

fn frame(a: &mut App) -> Vec<String> {
    render(a, 110, 40)
}

fn contains(lines: &[String], needle: &str) -> bool {
    lines.iter().any(|l| l.contains(needle))
}

#[test]
fn shows_every_account_of_a_provider_separately() {
    let (root, health) = fixture_health(
        "accounts",
        serde_json::json!([
            record("opencode", Some("personal"), "gpt-5", "ok", 0.0, 0, ""),
            record("opencode", Some("work"), "gpt-5", "ok", 0.0, 0, ""),
        ]),
    );
    let mut a = local_app();
    a.show_health(Some(health));
    let lines = frame(&mut a);
    let joined = lines.join("\n");

    // Both accounts of the same provider/model are rows of their own, each labelled.
    assert!(contains(&lines, "personal"), "{joined}");
    assert!(contains(&lines, "work"), "{joined}");
    let personal = lines.iter().position(|l| l.contains("personal") && l.contains("gpt-5")).unwrap_or_else(|| panic!("{joined}"));
    let work = lines.iter().position(|l| l.contains("work") && l.contains("gpt-5")).unwrap_or_else(|| panic!("{joined}"));
    assert_ne!(personal, work, "one row per account: {joined}");
    // The account column is the second field, so the rows line up on it too.
    assert_eq!(lines[personal].find("personal").unwrap(), lines[work].find("work").unwrap(), "{joined}");
    // Sorted case-insensitively by account: `personal` before `work`.
    assert!(personal < work, "{joined}");
    // One provider heading, not one per account.
    assert_eq!(lines.iter().filter(|l| l.trim() == "opencode").count(), 1, "{joined}");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn an_unavailable_model_shows_its_remaining_cooldown() {
    let (root, health) = fixture_health(
        "cooldown",
        serde_json::json!([
            record("opencode", None, "big-pickle", "rate_limited", (NOW + 45_000) as f64, 2, "provider.rate-limit"),
            record("opencode", None, "gpt-5", "ok", 0.0, 0, ""),
        ]),
    );
    let mut a = local_app();
    a.show_health(Some(health));
    let lines = frame(&mut a);
    let joined = lines.join("\n");

    let row = lines.iter().find(|l| l.contains("big-pickle")).unwrap_or_else(|| panic!("{joined}"));
    assert!(row.contains("rate_limited"), "{row}");
    assert!(row.contains("in 45s"), "{row}");
    assert!(row.contains("provider.rate-limit"), "{row}");
    assert!(row.contains(" 2 ") || row.contains("2  "), "failure count: {row}");
    // An available model says nothing about a wait.
    let ok = lines.iter().find(|l| l.contains("gpt-5")).unwrap_or_else(|| panic!("{joined}"));
    assert!(ok.contains("ok"), "{ok}");
    assert!(!ok.contains("in "), "{ok}");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn the_header_counts_available_and_cooling_down() {
    let (root, health) = fixture_health(
        "header",
        serde_json::json!([
            record("opencode", None, "a", "ok", 0.0, 0, ""),
            record("opencode", None, "b", "ok", 0.0, 0, ""),
            record("openai", None, "c", "quota_exhausted", (NOW + 180_000) as f64, 1, "provider.quota"),
        ]),
    );
    let mut a = local_app();
    a.show_health(Some(health));
    let lines = frame(&mut a);
    let joined = lines.join("\n");
    assert!(contains(&lines, "2 available · 1 cooling down"), "{joined}");

    // Nothing available: the header adds the earliest retry.
    let (root2, health) = fixture_health(
        "header-none",
        serde_json::json!([
            record("openai", None, "c", "quota_exhausted", (NOW + 180_000) as f64, 1, "provider.quota"),
            record("openai", None, "d", "unreachable", (NOW + 7_200_000) as f64, 4, "provider.transport"),
        ]),
    );
    let mut a = local_app();
    a.show_health(Some(health));
    let lines = frame(&mut a);
    let joined = lines.join("\n");
    assert!(contains(&lines, "0 available · 2 cooling down"), "{joined}");
    assert!(contains(&lines, "next retry in 3m"), "{joined}");

    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(root2);
}

#[test]
fn the_empty_state_says_no_data_has_been_recorded_yet() {
    let (root, global) = fixture_global("empty");
    // No file at all: the registry loads as empty.
    let health = Health::load(&global);
    assert_eq!(health.records().count(), 0);

    let mut a = local_app();
    a.show_health(Some(health));
    let lines = frame(&mut a);
    let joined = lines.join("\n");
    assert!(contains(&lines, "No health data recorded yet"), "{joined}");
    assert!(contains(&lines, "once a request to it fails"), "{joined}");
    assert!(!contains(&lines, "available ·"), "no counts with nothing to count: {joined}");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn states_are_readable_without_colour() {
    let (root, health) = fixture_health(
        "states",
        serde_json::json!([
            record("p", None, "ok-model", "ok", 0.0, 0, ""),
            record("p", None, "rate-model", "rate_limited", (NOW + 30_000) as f64, 1, "provider.rate-limit"),
            record("p", None, "quota-model", "quota_exhausted", (NOW + 60_000) as f64, 1, "provider.quota"),
            record("p", None, "auth-model", "auth_failed", 0.0, 1, "provider.auth"),
            record("p", None, "overloaded-model", "overloaded", (NOW + 5_000) as f64, 1, "provider.internal"),
            record("p", None, "unreachable-model", "unreachable", (NOW + 10_000) as f64, 1, "provider.transport"),
        ]),
    );
    let mut a = local_app();
    a.show_health(Some(health));
    let lines = frame(&mut a);
    let joined = lines.join("\n");

    // Every state carries its text label, so the view reads the same without colour.
    for state in [State::Ok, State::RateLimited, State::QuotaExhausted, State::AuthFailed, State::Overloaded, State::Unreachable] {
        assert!(contains(&lines, state.as_str()), "missing {}: {joined}", state.as_str());
    }
    // A row pairs its model with its state, one line each.
    for (model, state) in [
        ("ok-model", "ok"),
        ("rate-model", "rate_limited"),
        ("quota-model", "quota_exhausted"),
        ("auth-model", "auth_failed"),
        ("overloaded-model", "overloaded"),
        ("unreachable-model", "unreachable"),
    ] {
        let row = lines.iter().find(|l| l.contains(model)).unwrap_or_else(|| panic!("{joined}"));
        assert!(row.contains(state), "{row}");
    }

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_remote_location_shows_unknown_instead_of_local_state() {
    let mut a = app();
    a.opts.local_server = false; // `--server`: the server may be another machine
    a.clock = Some(NOW);
    assert!(a.health_remote());
    assert!(a.health_snapshot().is_none());

    a.show_health(None);
    let lines = frame(&mut a);
    let joined = lines.join("\n");
    assert!(contains(&lines, "unknown (remote)"), "{joined}");
    assert!(contains(&lines, "does not describe it"), "{joined}");

    // A fleet switch makes the location remote even with a local server flag.
    let mut a = local_app();
    a.fleet.env = Some("scraping".into());
    assert!(a.health_remote());
    a.show_health(None);
    assert!(contains(&frame(&mut a), "unknown (remote)"));

    // On this machine the registry is read from rally's own state directory.
    let a = local_app();
    assert!(!a.health_remote());
    assert!(a.health_snapshot().is_some());
}

#[test]
fn the_slash_command_opens_the_health_view() {
    let mut a = local_app();
    a.clock = Some(NOW);
    assert!(a.commands().iter().any(|c| c.id == "health.show" && c.slash == Some("health")));
    assert!(a.run_command("health.show", None));
    assert_eq!(a.dialogs.last().map(|d| d.purpose.as_str()), Some(super::health::PURPOSE));

    // `ctrl+r` reloads from disk and keeps the dialog open where it was.
    a.on_key(crate::keymap::Stroke::ctrl("r"));
    assert_eq!(a.dialogs.last().map(|d| d.purpose.as_str()), Some(super::health::PURPOSE));
    // A plain `r` does not close or reload it.
    a.on_key(crate::keymap::Stroke::key("r"));
    assert_eq!(a.dialogs.last().map(|d| d.purpose.as_str()), Some(super::health::PURPOSE));
    // `esc` closes it like any other text dialog.
    a.on_key(crate::keymap::Stroke::key("escape"));
    assert!(a.dialogs.is_empty());
}

#[test]
fn relative_cooldowns_read_as_durations() {
    assert_eq!(super::health::format_until(45_000.0, 0.0), "in 45s");
    assert_eq!(super::health::format_until(3.0 * 60_000.0, 0.0), "in 3m");
    assert_eq!(super::health::format_until(2.0 * 3_600_000.0 + 5.0 * 60_000.0, 0.0), "in 2h 5m");
    assert_eq!(super::health::format_until(2.0 * 3_600_000.0, 0.0), "in 2h");
    assert_eq!(super::health::format_until(26.0 * 3_600_000.0, 0.0), "in 1d 2h");
    // Sub-second remainders round up rather than reading `in 0s`.
    assert_eq!(super::health::format_until(200.0, 0.0), "in 1s");
    // A past instant, and the instant itself, read as now.
    assert_eq!(super::health::format_until(-1_000.0, 0.0), "now");
    assert_eq!(super::health::format_until(0.0, 0.0), "now");
    assert_eq!(super::health::format_until(1_000.0, 5_000.0), "now");
}

/// What the panel looks like, for the report and as a guard against layout drift.
#[test]
fn the_panel_reads_as_a_table() {
    let (root, health) = fixture_health(
        "frame",
        serde_json::json!([
            record("opencode", Some("work"), "gpt-5", "rate_limited", (NOW + 45_000) as f64, 3, "provider.rate-limit"),
            record("opencode", None, "big-pickle", "ok", 0.0, 0, ""),
            record("openai", Some("personal"), "gpt-5", "quota_exhausted", (NOW + 7_500_000) as f64, 1, "provider.quota"),
        ]),
    );
    let mut a = local_app();
    a.show_health(Some(health));
    let lines = frame(&mut a);
    let joined = lines.join("\n");
    assert!(contains(&lines, "Provider health"), "{joined}");
    assert!(contains(&lines, "ACCOUNT"), "{joined}");
    assert!(contains(&lines, "MODEL"), "{joined}");
    assert!(contains(&lines, "STATE"), "{joined}");
    assert!(contains(&lines, "RETRY"), "{joined}");
    assert!(contains(&lines, "FAILURES"), "{joined}");
    assert!(contains(&lines, "LAST ERROR"), "{joined}");
    assert!(contains(&lines, "1 available · 2 cooling down"), "{joined}");
    assert!(contains(&lines, "esc close"), "{joined}");
    assert!(contains(&lines, "ctrl+r"), "{joined}");
    // Providers are grouped in a deterministic order: openai before opencode.
    let opencode = lines.iter().position(|l| l.trim() == "opencode").unwrap_or_else(|| panic!("{joined}"));
    let openai = lines.iter().position(|l| l.trim() == "openai").unwrap_or_else(|| panic!("{joined}"));
    assert!(openai < opencode, "providers sort by name: {joined}");
    // A provider's own rows sit between its heading and the next one; account `-` first, then `work`.
    assert!(lines[opencode + 1].contains("big-pickle"), "{joined}");
    assert!(lines[opencode + 2].contains("gpt-5") && lines[opencode + 2].contains("work"), "{joined}");

    let _ = std::fs::remove_dir_all(root);
}
