//! Snapshot-style tests of key screens using ratatui's `TestBackend`.

use super::*;
use crate::api::types::FileDiff;
use crate::keymap::Stroke;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;

pub(super) fn app() -> App {
    let opts = TuiOptions {
        url: "http://127.0.0.1:1".into(),
        directory: "/work/proj".into(),
        version: "2.0.26".into(),
        channel: "test".into(),
        ..Default::default()
    };
    let mut cfg = crate::config::Config::from_value(json!({ "tabs": { "mode": "off" }, "animations": false }));
    cfg.terminal_suspend = true;
    let mut app = App::headless(opts, cfg);
    // Isolate from the user's state files.
    app.history = crate::state::History::default();
    app.stash = crate::state::Stash::default();
    app.models = crate::state::ModelPrefs::default();
    app.pins = crate::state::SessionPins::default();
    app.recent_dirs = crate::state::RecentDirs::default();
    app.keyed = crate::state::KeyedStore { dir: std::env::temp_dir().join(format!("rally-tui-keyed-{}", crate::util::id_body(false))) };
    // `App::new` already loaded the user's real tab list before `keyed` was replaced, and the list
    // is fleet-wide now (a `set_tabs` only replaces one machine's slice), so start from blank.
    app.tabs.clear();
    app.closed_tabs.clear();
    app.placeholder = 1;
    app.connection = crate::api::sse::ConnStatus::Connected;
    let loc = app.store.location_mut("/work/proj");
    loc.agents = Some(vec![
        AgentInfo { id: "build".into(), name: "build".into(), mode: "primary".into(), ..Default::default() },
        AgentInfo { id: "plan".into(), name: "plan".into(), mode: "primary".into(), ..Default::default() },
        AgentInfo { id: "explore".into(), name: "explore".into(), mode: "subagent".into(), ..Default::default() },
    ]);
    loc.models = Some(vec![ModelInfo {
        id: "claude-sonnet".into(),
        provider_id: "anthropic".into(),
        name: "Claude Sonnet 4.5".into(),
        variants: vec![ModelVariant { id: "high".into() }],
        limit: ModelLimit { context: 200000.0, output: 8000.0 },
        status: "active".into(),
        enabled: true,
        ..Default::default()
    }]);
    loc.providers = Some(vec![ProviderInfo { id: "anthropic".into(), name: "Anthropic".into(), ..Default::default() }]);
    app.default_model = Some(ModelRef { id: "claude-sonnet".into(), provider_id: "anthropic".into(), variant: None });
    app
}

pub(super) fn render(app: &mut App, w: u16, h: u16) -> Vec<String> {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| app.draw(f)).unwrap();
    let buf = term.backend().buffer().clone();
    (0..h)
        .map(|y| {
            let mut line = String::new();
            for x in 0..w {
                line.push_str(buf[(x, y)].symbol());
            }
            line.trim_end().to_string()
        })
        .collect()
}

fn contains(lines: &[String], needle: &str) -> bool {
    lines.iter().any(|l| l.contains(needle))
}

pub(super) fn session(app: &mut App) -> String {
    let id = "ses_test".to_string();
    app.store.remember(SessionInfo {
        id: id.clone(),
        title: Some("Fix parser bug".into()),
        agent: Some("build".into()),
        model: Some(ModelRef { id: "claude-sonnet".into(), provider_id: "anthropic".into(), variant: None }),
        location: LocationRef { directory: "/work/proj".into(), workspace_id: None },
        cost: 0.12,
        ..Default::default()
    });
    let msgs: Vec<Message> = serde_json::from_value(json!([
        {"id":"msg_1","type":"user","text":"Fix the bug in parser.ts","time":{"created":1000},
         "files":[{"name":"src/parser.ts","mime":"text/plain","data":"","source":{"type":"uri","uri":"file:///work/proj/src/parser.ts"}}]},
        {"id":"msg_2","type":"assistant","agent":"build","model":{"id":"claude-sonnet","providerID":"anthropic"},
         "time":{"created":1100,"streamed":1200,"completed":73100},"finish":"stop",
         "tokens":{"input":12000,"output":300,"reasoning":0,"cache":{"read":0,"write":0}},
         "content":[
            {"type":"reasoning","text":"**Inspecting parser**\n\nLooking at it","time":{"created":1100,"completed":3500}},
            {"type":"tool","id":"t1","name":"read","state":{"status":"completed","input":{"path":"/work/proj/src/parser.ts"},"content":[{"type":"text","text":"x"}]},"time":{"created":1200,"completed":1300}},
            {"type":"tool","id":"t2","name":"grep","state":{"status":"completed","input":{"pattern":"parse"},"metadata":{"matches":3},"content":[{"type":"text","text":"x"}]},"time":{"created":1300,"completed":1400}},
            {"type":"tool","id":"t3","name":"bash","state":{"status":"completed","input":{"command":"bun test"},"content":[{"type":"text","text":"3 pass\n0 fail"}]},"time":{"created":1400,"completed":1500}},
            {"type":"tool","id":"t4","name":"edit","state":{"status":"completed","input":{"path":"src/parser.ts"},
              "metadata":{"files":[{"file":"src/parser.ts","status":"modified","additions":1,"deletions":1,"patch":"@@ -1,3 +1,3 @@\n a\n-b\n+c\n d\n"}]},
              "content":[{"type":"text","text":"ok"}]},"time":{"created":1500,"completed":1600}},
            {"type":"tool","id":"t5","name":"lint","state":{"status":"completed","input":{"count":2},"content":[{"type":"text","text":"ok"}]},"time":{"created":1600,"completed":1700}},
            {"type":"text","text":"I fixed the **bug**.\n\n- updated parser\n- added test"}
         ]},
        {"id":"msg_3","type":"idle","outcome":"succeeded","time":{"created":73200}}
    ]))
    .unwrap();
    app.store.messages.insert(id.clone(), msgs);
    app.store.loaded.insert(format!("session.message:{id}"));
    app.store.loaded.insert(format!("session.pending:{id}"));
    app.route = app.session_route(id.clone());
    id
}

// app-lifecycle.test.tsx (2.3.0, #63321; 2.3.1, #63759): the footer measures tokens/s from the first streamed token
// and no longer shows the time to first token after it.
#[test]
fn footer_leaves_out_time_to_first_token() {
    let mut a = app();
    let id = session(&mut a);
    let msgs: Vec<Message> = serde_json::from_value(json!([
        {"id":"msg_0002","type":"user","text":"Current input","time":{"created":1000}},
        {"id":"msg_0003","type":"assistant","agent":"build","model":{"id":"claude-sonnet","providerID":"anthropic"},
         "time":{"created":2000,"firstToken":2500,"streamed":3000,"completed":5000},"finish":"stop",
         "tokens":{"input":0,"output":20,"reasoning":0,"cache":{"read":0,"write":0}},
         "content":[{"type":"text","text":"Original answer"}]}
    ]))
    .unwrap();
    a.store.messages.insert(id, msgs);
    let lines = render(&mut a, 100, 30);
    let joined = lines.join("\n");
    assert!(contains(&lines, "4.0s · 40.0 tok/s"), "{joined}");
    assert!(!joined.contains("ttft"), "{joined}");
}

#[test]
fn home_wide_logo_and_prompt() {
    let mut a = app();
    let lines = render(&mut a, 100, 30);
    let joined = lines.join("\n");
    // Rally's block wordmark spells "rally": four rows, one per line, each exactly 24 columns.
    let art = [
        "█▀▀▄ ▄▀▀▄ █    █    █  █",
        "█▀▀█ █  █ █    █    █  █",
        "█  ▀ █▀▀█ █    █    ▀▄▄▀",
        "▀    ▀  ▀ ▀    ▀     ▀▀",
    ];
    let top = lines.iter().position(|l| l.contains(art[0])).unwrap_or_else(|| panic!("no wordmark:\n{joined}"));
    let rendered: Vec<&str> = lines[top..top + art.len()].iter().map(|l| l.trim()).collect();
    assert_eq!(rendered, art, "the wordmark spells rally, rows in order:\n{joined}");
    // The old art rendered its `_` markers as shadow-background blocks: no `ra`/`lly` halves with a gap
    // between them, and no fragment of the previous glyphs.
    assert!(!joined.contains("█▀▀▄  █▀▀█"), "{joined}");
    assert!(!joined.contains("▀     ▀▀▀▀   ▀     ▀       ▀"), "{joined}");
    assert!(contains(&lines, "┃  Ask anything… \"What is the tech stack of this project?\""), "{joined}");
    assert!(contains(&lines, "┃  Build · Claude Sonnet 4.5 Anthropic"), "{joined}");
    assert!(contains(&lines, "╹▀▀▀"));
    assert!(contains(&lines, "shift+tab agents  ctrl+p commands"), "{joined}");
    // Dictation is on by default, so the mic key is visible while idle.
    assert!(contains(&lines, "ctrl+d dictate"), "{joined}");
    assert!(contains(&lines, "2.0.26"));
    // Logo is horizontally centered in 100 columns.
    let row = lines.iter().find(|l| l.contains(art[0])).unwrap();
    let width = crate::ui::view_helpers::LOGO_WIDTH;
    assert_eq!(row.chars().position(|c| c == '█').unwrap(), (100 - width) / 2);
}

#[test]
fn home_medium_logo_is_the_whole_wordmark() {
    let mut a = app();
    // 40 columns still fits the 24-column wordmark: never a stacked `ra` over `lly`.
    let lines = render(&mut a, 40, 24);
    let joined = lines.join("\n");
    let top = lines.iter().position(|l| l.contains("█▀▀▄ ▄▀▀▄")).unwrap_or_else(|| panic!("no wordmark:\n{joined}"));
    assert_eq!(lines[top].trim(), "█▀▀▄ ▄▀▀▄ █    █    █  █", "{joined}");
    assert_eq!(lines[top + 3].trim(), "▀    ▀  ▀ ▀    ▀     ▀▀", "{joined}");
    // Narrow: agent label and provider hidden.
    assert!(contains(&lines, "┃ Claude Sonnet 4.5"), "{joined}");
    assert!(!contains(&lines, "shift+tab agents"));
}

#[test]
fn home_narrow_logo_is_one_text_line() {
    let mut a = app();
    // Narrower than the wordmark: the compact word, never block art that would clip or stack.
    let lines = render(&mut a, 20, 24);
    // Everything above the prompt is the logo area; the prompt itself draws `▀` in its cap row.
    let prompt = lines.iter().position(|l| l.contains('┃')).unwrap_or_else(|| panic!("no prompt:\n{lines:#?}"));
    let logo: Vec<&String> = lines[..prompt].iter().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(logo.len(), 1, "one text line, not a fragment:\n{lines:#?}");
    assert_eq!(logo[0].trim(), "rally", "{lines:#?}");
    // The GO mark is no longer the tiny fallback (`ui/go_art.rs` still owns it for the upsell).
    assert!(!lines.join("\n").contains("█▀▀█"), "{lines:#?}");
}

#[test]
fn home_too_narrow_for_the_word_shows_no_logo() {
    let mut a = app();
    let lines = render(&mut a, 4, 24);
    // No block glyph at all: the art is all `█`/`▀`/`▄`, and nothing of it should be left over.
    assert!(!lines.join("\n").contains('█'), "{lines:#?}");
    assert!(!lines.join("\n").contains("rally"), "{lines:#?}");
}

#[test]
fn wordmark_rows_are_all_the_same_width() {
    use crate::ui::view_helpers::{LOGO, LOGO_WIDTH};
    let widths: Vec<usize> = LOGO.iter().map(|r| crate::util::locale::width(r)).collect();
    assert_eq!(widths, vec![LOGO_WIDTH; LOGO.len()], "every row is {LOGO_WIDTH} columns: {LOGO:?}");
    // No `_`: that marker paints a shadow-background cell, which is what made the old art grey blobs.
    assert!(LOGO.iter().all(|r| !r.contains('_')), "{LOGO:?}");
}

#[test]
fn wordmark_lines_are_one_width_and_have_no_shadow_blocks() {
    use crate::ui::view_helpers::{LOGO_SPLIT, LOGO_WIDTH, logo};
    let t = crate::theme::Theme::default();
    let lines = logo(&t, 100, 40);
    assert_eq!(lines.len(), 4, "four rows at 100 columns");
    for l in &lines {
        assert_eq!(l.width(), LOGO_WIDTH, "row width: {:?}", l.text());
        // No shadow-background cell: every glyph is a real letter, not a `_` block.
        assert!(l.segs.iter().all(|seg| seg.style.bg.is_none()), "shadow block: {:?}", l.text());
        // The tone split lands on the shared column: `ra` is plain, `lly` is bold, on every row.
        let (muted, base) = l.segs.iter().fold((String::new(), String::new()), |(mut m, mut b), seg| {
            if seg.style.add_modifier.contains(ratatui::style::Modifier::BOLD) { b.push_str(&seg.text) } else { m.push_str(&seg.text) };
            (m, b)
        });
        assert_eq!(muted.chars().count(), LOGO_SPLIT, "muted half: {:?}", l.text());
        assert_eq!(muted.chars().count() + base.chars().count(), LOGO_WIDTH, "{:?}", l.text());
    }
    // Too narrow for the art, wide enough for the word: a single text line.
    let narrow = logo(&t, 20, 40);
    assert_eq!(narrow.len(), 1);
    assert_eq!(narrow[0].text(), "rally");
    assert!(logo(&t, 4, 40).is_empty(), "narrower than the word: nothing to draw");
    assert!(logo(&t, 100, 11).is_empty(), "short terminals show no logo");
}

#[test]
fn epilogue_shows_the_same_wordmark() {
    use crate::ui::view_helpers::LOGO;
    let plain = crate::util::locale::strip_ansi(&crate::ui::view_helpers::session_epilogue("Fix bug", "ses_1"));
    for row in LOGO {
        assert!(plain.contains(row.trim_end()), "epilogue row missing: {row:?}\n{plain}");
    }
}

#[test]
fn session_transcript_narrow() {
    let mut a = app();
    // These rows show at medium verbosity (the default is low since 2.3.0).
    a.config.set("session.verbosity", Some(json!("medium")));
    session(&mut a);
    let lines = render(&mut a, 80, 60);
    let joined = lines.join("\n");
    assert!(contains(&lines, "┃  Fix the bug in parser.ts"), "{joined}");
    assert!(contains(&lines, " file  src/parser.ts"), "{joined}");
    assert!(contains(&lines, "+ Thought: Inspecting parser · 2.4s"), "{joined}");
    assert!(contains(&lines, "→ Explored: 1 read, 1 search"), "{joined}");
    assert!(contains(&lines, "┃  $ bun test"), "{joined}");
    assert!(contains(&lines, "┃  3 pass"), "{joined}");
    assert!(contains(&lines, "┃  ← Edit src/parser.ts"), "{joined}");
    assert!(contains(&lines, "2 - b"), "{joined}");
    assert!(contains(&lines, "2 + c"), "{joined}");
    assert!(contains(&lines, "✓ lint [count=2]"), "{joined}");
    assert!(contains(&lines, "I fixed the bug."), "{joined}");
    assert!(contains(&lines, "- updated parser"), "{joined}");
    assert!(contains(&lines, "Build · Claude Sonnet 4.5 · 1m 12s · 3000.0 tok/s"), "{joined}");
    // Session prompt shows no placeholder and the usage in the footer.
    assert!(contains(&lines, "12.3K (6%) · $0.12"), "{joined}");
    // No sidebar at 80 columns.
    assert!(!contains(&lines, "Fix parser bug"));
}

#[test]
fn session_wide_with_sidebar_and_split_diff() {
    let mut a = app();
    // These rows show at medium verbosity (the default is low since 2.3.0).
    a.config.set("session.verbosity", Some(json!("medium")));
    session(&mut a);
    let lines = render(&mut a, 170, 70);
    let joined = lines.join("\n");
    assert!(contains(&lines, "Fix parser bug"), "{joined}");
    assert!(contains(&lines, "Context"), "{joined}");
    assert!(contains(&lines, "12,300 tokens"), "{joined}");
    assert!(contains(&lines, "6% used"));
    assert!(contains(&lines, "$0.12 spent"));
    // Split diff: both sides on one row.
    let row = lines.iter().find(|l| l.contains("- b")).unwrap();
    assert!(row.contains("+ c"), "{row}");
}

#[test]
fn thinking_show_mode_and_verbosity_low() {
    let mut a = app();
    // These rows show at medium verbosity (the default is low since 2.3.0).
    a.config.set("session.verbosity", Some(json!("medium")));
    session(&mut a);
    a.config.set("session.thinking", Some(json!("show")));
    let lines = render(&mut a, 80, 60);
    assert!(contains(&lines, "┃ Thought: 2.4s"), "{}", lines.join("\n"));
    a.config.set("session.thinking", Some(json!("hide")));
    a.config.set("session.verbosity", Some(json!("low")));
    let lines = render(&mut a, 80, 60);
    assert!(contains(&lines, "+ 1 command, 1 edit, 1 thought, 1 read, 2 tools"), "{}", lines.join("\n"));
}

#[test]
fn palette_dialog() {
    let mut a = app();
    a.on_key(Stroke::ctrl("p"));
    assert_eq!(a.dialogs.len(), 1);
    let lines = render(&mut a, 100, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "Commands"), "{joined}");
    assert!(contains(&lines, "esc"));
    assert!(contains(&lines, "Search"));
    assert!(contains(&lines, "Suggested"));
    assert!(contains(&lines, "Switch model"), "{joined}");
    let model_key = format!("{} m", a.keybinds.leader_text);
    assert!(contains(&lines, &model_key), "{joined}");
    // Title at x = dialog left + 4.
    let row = lines.iter().find(|l| l.contains("Commands")).unwrap();
    assert_eq!(row.find("Commands").unwrap(), (100 - 60) / 2 + 4);
    // Typing filters.
    for c in "theme".chars() {
        a.on_key(Stroke::key(&c.to_string()));
    }
    let lines = render(&mut a, 100, 40);
    assert!(contains(&lines, "Switch theme"), "{}", lines.join("\n"));
    a.on_key(Stroke::key("escape"));
    assert!(a.dialogs.is_empty());
}

#[test]
fn leader_sequences() {
    let mut a = app();
    session(&mut a);
    let leader = a.keybinds.leader.clone();
    a.on_key(leader.clone());
    assert_eq!(a.pending_keys.len(), 1);
    a.on_key(Stroke::key("n"));
    assert_eq!(a.route, Route::Home);
    assert!(a.pending_keys.is_empty());
    // Leader then an unbound key: typed into the prompt. (`f` is on no leader binding;
    // `k` now focuses the terminal pane above.)
    a.on_key(leader.clone());
    a.on_key(Stroke::key("f"));
    assert_eq!(a.editor.text, "f");
    // Leader then escape clears without typing.
    a.on_key(leader);
    a.on_key(Stroke::key("escape"));
    assert!(a.pending_keys.is_empty());
    assert_eq!(a.editor.text, "f");
}

/// A hand-edited `leader.timeout` too large for `Instant` used to panic on the leader key.
#[test]
fn huge_leader_timeout_does_not_overflow() {
    let mut a = app();
    a.config.set("leader", Some(json!({ "timeout": 1e300 })));
    a.keybinds = a.config.keybinds();
    a.on_key(a.keybinds.leader.clone());
    assert_eq!(a.pending_keys.len(), 1);
    a.tick();
    assert_eq!(a.pending_keys.len(), 1);
    a.on_key(Stroke::key("escape"));
    assert!(a.pending_keys.is_empty());
}

/// Agent colors come from the server's agent catalog and are parsed on every frame (prompt bar);
/// a non-ASCII value used to panic in the hex parser in every attached TUI at once.
#[test]
fn non_ascii_agent_color_renders() {
    let mut a = app();
    session(&mut a);
    if let Some(agents) = a.store.location_mut("/work/proj").agents.as_mut() {
        agents[0].color = Some("#aé1234".into());
    }
    let lines = render(&mut a, 100, 30);
    assert!(contains(&lines, "Build"), "{}", lines.join("\n"));
}

#[test]
fn prompt_typing_shell_mode_and_clear() {
    let mut a = app();
    a.on_key(Stroke::key("!"));
    assert!(a.editor.shell);
    let lines = render(&mut a, 100, 30);
    assert!(contains(&lines, "Run a command… \""), "{}", lines.join("\n"));
    assert!(contains(&lines, "esc exit shell mode"));
    assert!(contains(&lines, "Shell"));
    a.on_key(Stroke::key("escape"));
    assert!(!a.editor.shell);
    for c in "hello".chars() {
        a.on_key(Stroke::key(&c.to_string()));
    }
    assert_eq!(a.editor.text, "hello");
    a.on_key(Stroke::ctrl("c"));
    assert_eq!(a.editor.text, "");
    // ctrl+c on an empty prompt exits.
    a.on_key(Stroke::ctrl("c"));
    assert!(a.quit);
}

#[test]
fn slash_autocomplete() {
    let mut a = app();
    a.on_key(Stroke::key("/"));
    let ac = a.autocomplete.clone().expect("autocomplete open");
    assert_eq!(ac.mode, "command");
    assert!(ac.items.iter().any(|i| i.display.trim() == "/models"));
    for c in "them".chars() {
        a.on_key(Stroke::key(&c.to_string()));
    }
    let ac = a.autocomplete.clone().unwrap();
    assert_eq!(ac.items[0].display.trim(), "/themes");
    let lines = render(&mut a, 100, 30);
    assert!(contains(&lines, "/themes"), "{}", lines.join("\n"));
    a.on_key(Stroke::key("return"));
    assert!(a.autocomplete.is_none());
    assert_eq!(a.dialogs.last().map(|d| d.purpose.as_str()), Some("theme"));
}

#[test]
fn permission_prompt() {
    let mut a = app();
    let sid = session(&mut a);
    a.store.permissions.insert(
        sid.clone(),
        vec![PermissionRequest {
            id: "per_1".into(),
            session_id: sid.clone(),
            action: "bash".into(),
            resources: vec!["rm -rf build".into()],
            save: Some(vec!["rm *".into()]),
            metadata: Some(json!({"command": "rm -rf build"})),
            ..Default::default()
        }],
    );
    let lines = render(&mut a, 100, 50);
    let joined = lines.join("\n");
    assert!(contains(&lines, "△ Permission required"), "{joined}");
    assert!(contains(&lines, "$ rm -rf build"), "{joined}");
    assert!(contains(&lines, " Allow once   Always allow   Reject "), "{joined}");
    assert!(contains(&lines, "ctrl+f fullscreen  ⇆ select  enter confirm"), "{joined}");
    a.on_key(Stroke::key("right"));
    let lines = render(&mut a, 100, 50);
    assert!(contains(&lines, "This will always allow the following patterns for this project."), "{}", lines.join("\n"));
    assert!(contains(&lines, "- rm *"));
}

#[test]
fn form_prompt() {
    let mut a = app();
    let sid = session(&mut a);
    a.store.forms.insert(
        sid.clone(),
        vec![(
            FormInfo {
                id: "frm_1".into(),
                session_id: sid.clone(),
                title: "Setup".into(),
                fields: vec![
                    json!({"key":"lang","type":"string","title":"Language","description":"Which language?","options":[{"value":"ts","label":"TypeScript"},{"value":"rs","label":"Rust"}],"custom":true}),
                    json!({"key":"tests","type":"boolean","title":"Tests"}),
                ],
                ..Default::default()
            },
            None,
        )],
    );
    let lines = render(&mut a, 100, 50);
    let joined = lines.join("\n");
    assert!(contains(&lines, "Setup"), "{joined}");
    assert!(contains(&lines, "Language  Tests  Submit"), "{joined}");
    assert!(contains(&lines, "Which language?"));
    assert!(contains(&lines, "1. TypeScript"));
    assert!(contains(&lines, "3. Type your own answer"));
    assert!(contains(&lines, "⇆ tab  ↑↓ select  enter confirm  esc dismiss"), "{joined}");
    a.on_key(Stroke::key("2"));
    let ui = a.form_ui.clone().unwrap();
    assert_eq!(ui.answers.get("lang"), Some(&json!("rs")));
    assert_eq!(ui.tab, 1);
}

/// The permission fixture: a root session asking to run a command.
fn seed_permission(a: &mut App, sid: &str) {
    a.store.permissions.insert(
        sid.to_string(),
        vec![PermissionRequest {
            id: "per_1".into(),
            session_id: sid.to_string(),
            action: "bash".into(),
            resources: vec!["rm -rf build".into()],
            save: Some(vec!["rm *".into()]),
            metadata: Some(json!({"command": "rm -rf build"})),
            ..Default::default()
        }],
    );
}

/// The form fixture: one option field.
fn seed_form(a: &mut App, sid: &str) {
    a.store.forms.insert(
        sid.to_string(),
        vec![(
            FormInfo {
                id: "frm_1".into(),
                session_id: sid.to_string(),
                title: "Setup".into(),
                fields: vec![json!({"key":"lang","type":"string","title":"Language","options":[{"value":"ts","label":"TypeScript"}],"custom":true})],
                ..Default::default()
            },
            None,
        )],
    );
}

#[test]
fn permission_ctrl_d_still_rejects_without_quitting_or_voice() {
    let mut a = app();
    let sid = session(&mut a);
    seed_permission(&mut a, &sid);
    a.on_key(Stroke::ctrl("d"));
    assert!(!a.quit);
    assert!(a.voice.session_id.is_none());
    assert_eq!(a.voice.phase, super::voice::Phase::Idle);
    assert!(a.permission_ui.is_none(), "the root permission is answered");
    assert!(a.store.permissions.get(&sid).is_none_or(|list| list.is_empty()));
}

#[test]
fn permission_ctrl_d_collapses_an_expanded_prompt_before_rejecting() {
    let mut a = app();
    let sid = session(&mut a);
    seed_permission(&mut a, &sid);
    a.on_key(Stroke::ctrl("f"));
    assert!(a.permission_ui.as_ref().is_some_and(|ui| ui.expanded));
    a.on_key(Stroke::ctrl("d"));
    assert!(a.permission_ui.as_ref().is_some_and(|ui| !ui.expanded), "the first ctrl+d only collapses");
    assert!(a.store.permissions.get(&sid).is_some_and(|list| !list.is_empty()), "not rejected yet");
    a.on_key(Stroke::ctrl("d"));
    assert!(a.permission_ui.is_none(), "the second ctrl+d rejects");
}

#[test]
fn permission_ctrl_alt_d_does_not_reject() {
    let mut a = app();
    let sid = session(&mut a);
    seed_permission(&mut a, &sid);
    let mut stroke = Stroke::ctrl("d");
    stroke.meta = true;
    a.on_key(stroke);
    assert!(!a.quit);
    assert!(a.permission_ui.is_some());
    assert!(a.store.permissions.get(&sid).is_some_and(|list| !list.is_empty()));
}

#[test]
fn form_ctrl_d_still_cancels_without_quitting_or_voice() {
    let mut a = app();
    let sid = session(&mut a);
    seed_form(&mut a, &sid);
    a.on_key(Stroke::ctrl("d"));
    assert!(!a.quit);
    assert!(a.voice.session_id.is_none());
    assert!(a.form_ui.is_none(), "the form is dismissed");
    assert!(a.store.forms.get(&sid).is_none_or(|list| list.is_empty()));
}

#[test]
fn form_ctrl_alt_d_does_not_cancel() {
    let mut a = app();
    let sid = session(&mut a);
    seed_form(&mut a, &sid);
    let mut stroke = Stroke::ctrl("d");
    stroke.meta = true;
    a.on_key(stroke);
    assert!(a.form_ui.is_some());
    assert!(a.store.forms.get(&sid).is_some_and(|list| !list.is_empty()));
}

#[test]
fn a_custom_voice_key_does_not_change_modal_ctrl_d() {
    let mut a = app();
    let sid = session(&mut a);
    a.config = crate::config::Config::from_value(json!({ "tabs": { "mode": "off" }, "animations": false, "keybinds": { "voice.dictate": "alt+v", "app.exit": "ctrl+x" } }));
    a.keybinds = a.config.keybinds();
    seed_permission(&mut a, &sid);
    // A custom app.exit binding is still accepted for the modal reject.
    a.on_key(Stroke::ctrl("x"));
    assert!(a.permission_ui.is_none());
    // The custom voice key does not reject...
    seed_permission(&mut a, &sid);
    let alt_v = Stroke { name: "v".into(), meta: true, ..Default::default() };
    a.on_key(alt_v);
    assert!(a.permission_ui.is_some());
    assert!(a.store.permissions.get(&sid).is_some_and(|list| !list.is_empty()));
    // ...and plain ctrl+d still does, independently of the voice override.
    a.on_key(Stroke::ctrl("d"));
    assert!(a.permission_ui.is_none());
}

#[test]
fn toast_rendering() {
    let mut a = app();
    a.toast(Toast::new("error", "Something failed badly").title("Failed to load theme: x"));
    let lines = render(&mut a, 100, 30);
    let joined = lines.join("\n");
    assert!(contains(&lines, "Failed to load theme: x"), "{joined}");
    assert!(contains(&lines, "Something failed badly"));
    let row = lines.iter().find(|l| l.contains("Something failed")).unwrap();
    assert!(row.trim_end().ends_with('┃'));
}

/// The prompt box's metadata row (the `┃` row naming the model), trimmed.
fn meta_row(lines: &[String]) -> String {
    lines.iter().find(|l| l.trim_start().starts_with('┃') && l.contains("Claude Sonnet 4.5")).map(|l| l.trim().to_string()).unwrap_or_default()
}

/// Bind the fixture session to a credential, as `session.get` projects it.
fn bind_account(a: &mut App, credential_id: &str, label: &str) {
    let mut info = a.store.session("ses_test").cloned().expect("the fixture session");
    info.account = Some(SessionAccount { integration: "anthropic".into(), label: label.into(), credential_id: Some(credential_id.into()), missing: false });
    a.store.remember(info);
}

/// Bind the fixture session to a credential that no longer exists, as the projection reports it.
fn bind_missing_account(a: &mut App, label: &str) {
    let mut info = a.store.session("ses_test").cloned().expect("the fixture session");
    info.account = Some(SessionAccount { integration: "anthropic".into(), label: label.into(), credential_id: None, missing: true });
    a.store.remember(info);
}

/// The integration catalog the account manager reads: one integration with these credentials.
fn seed_accounts(a: &mut App, accounts: &[(&str, &str)]) {
    let connections: Vec<serde_json::Value> = accounts.iter().map(|(id, label)| json!({ "type": "credential", "id": id, "label": label })).collect();
    a.store.location_mut("/work/proj").integrations = Some(vec![json!({ "id": "anthropic", "name": "Anthropic", "connections": connections })]);
}

#[test]
fn status_line_shows_the_session_account_between_provider_and_variant() {
    let mut a = app();
    session(&mut a);
    a.models.set_variant("anthropic/claude-sonnet", Some("high"));
    // Unbound: exactly the pre-account row.
    let lines = render(&mut a, 100, 40);
    assert_eq!(meta_row(&lines), "┃  Build · Claude Sonnet 4.5 Anthropic · high", "{}", lines.join("\n"));
    bind_account(&mut a, "cred_kh", "Anthropic KH");
    let lines = render(&mut a, 100, 40);
    assert_eq!(meta_row(&lines), "┃  Build · Claude Sonnet 4.5 Anthropic Anthropic KH · high", "{}", lines.join("\n"));
}

#[test]
fn status_line_marks_an_account_whose_credential_is_gone() {
    let mut a = app();
    session(&mut a);
    a.models.set_variant("anthropic/claude-sonnet", Some("high"));
    bind_missing_account(&mut a, "Anthropic Gone");
    // The dead binding is reported, never rendered as a connected account.
    let lines = render(&mut a, 100, 40);
    assert_eq!(meta_row(&lines), "┃  Build · Claude Sonnet 4.5 Anthropic Anthropic Gone (missing) · high", "{}", lines.join("\n"));
}

#[test]
fn status_line_drops_the_account_before_the_model() {
    let mut a = app();
    session(&mut a);
    a.models.set_variant("anthropic/claude-sonnet", Some("high"));
    bind_account(&mut a, "cred_kh", "Anthropic KH");
    // 64 columns: the provider goes first…
    let lines = render(&mut a, 64, 40);
    assert_eq!(meta_row(&lines), "┃  Build · Claude Sonnet 4.5 Anthropic KH · high", "{}", lines.join("\n"));
    // …then the account. The model name is never cut to keep it.
    let lines = render(&mut a, 56, 40);
    assert_eq!(meta_row(&lines), "┃  Build · Claude Sonnet 4.5 · high", "{}", lines.join("\n"));
}

#[test]
fn model_picker_rows_carry_the_account_suffix_only_with_several_connections() {
    let titles = |a: &mut App| -> Vec<String> {
        a.run_command("model.list", None);
        let titles = a.dialogs.last_mut().and_then(|d| d.sel()).map(|s| s.options.iter().map(|o| o.title.clone()).collect()).unwrap_or_default();
        a.close_dialog();
        titles
    };
    let mut a = app();
    session(&mut a);
    seed_accounts(&mut a, &[("cred_so", "Anthropic So")]);
    assert_eq!(titles(&mut a), vec!["Claude Sonnet 4.5".to_string()], "one saved connection is not a choice");
    seed_accounts(&mut a, &[("cred_so", "Anthropic So"), ("cred_kh", "Anthropic KH")]);
    assert_eq!(titles(&mut a), vec!["Claude Sonnet 4.5 · So".to_string()]);
    // A bound session reports its own account while the row is that session's.
    bind_account(&mut a, "cred_kh", "Anthropic KH");
    assert_eq!(titles(&mut a), vec!["Claude Sonnet 4.5 · KH".to_string()]);
}

#[test]
fn session_account_dialog_lists_the_integrations_credentials() {
    let mut a = app();
    let sid = session(&mut a);
    seed_accounts(&mut a, &[("cred_so", "Anthropic So"), ("cred_kh", "Anthropic KH")]);
    assert!(a.commands().iter().any(|c| c.id == "session.account" && c.palette), "the palette offers the switch");
    a.run_command("session.account", None);
    let lines = render(&mut a, 100, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "Select Anthropic account for this session"), "{joined}");
    assert!(contains(&lines, "Anthropic So (active)"), "{joined}");
    assert!(contains(&lines, "Anthropic KH"), "{joined}");
    assert!(a.dialogs.last().is_some_and(|d| d.purpose == "session-account"));
    // Escape leaves the session alone.
    a.on_key(Stroke::key("escape"));
    assert!(a.dialogs.is_empty());
    assert_eq!(a.session_id(), Some(sid.as_str()));
}

/// A one-shot server for `session.account`: records the request and answers `204`.
async fn account_server() -> (String, std::sync::Arc<std::sync::Mutex<Option<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
    let slot = seen.clone();
    tokio::spawn(async move {
        let Ok((mut sock, _)) = listener.accept().await else { return };
        let mut buf = vec![0u8; 8192];
        let n = sock.read(&mut buf).await.unwrap_or(0);
        *slot.lock().unwrap() = Some(String::from_utf8_lossy(&buf[..n]).to_string());
        let _ = sock.write_all(b"HTTP/1.1 204 No Content\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await;
    });
    (url, seen)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_account_picker_moves_the_session() {
    let (url, seen) = account_server().await;
    let (tx, mut rx) = unbounded_channel();
    let mut a = app();
    a.tx = tx;
    a.client = crate::api::Client::new(&url, None, "/work/proj");
    session(&mut a);
    seed_accounts(&mut a, &[("cred_so", "Anthropic So"), ("cred_kh", "Anthropic KH")]);
    a.run_command("session.account", None);
    // Unbound: the picker starts on the integration's active connection; move to the next.
    a.on_key(Stroke::key("down"));
    a.on_key(Stroke::key("return"));
    assert!(a.dialogs.is_empty());
    let msg = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await.expect("the request completed").expect("a message");
    if let AppMsg::Apply(f) = msg {
        f(&mut a);
    }
    let req = seen.lock().unwrap().clone().expect("the request reached the server");
    assert!(req.starts_with("POST /api/session/ses_test/account "), "{req}");
    assert!(req.ends_with(r#"{"credentialID":"cred_kh"}"#), "{req}");
    assert!(a.toast.as_ref().is_some_and(|t| t.message.contains("Anthropic KH")), "{:?}", a.toast);
}

#[test]
fn model_and_settings_dialogs() {
    let mut a = app();
    a.run_command("model.list", None);
    let lines = render(&mut a, 100, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "Select model"), "{joined}");
    assert!(contains(&lines, "Anthropic"));
    assert!(contains(&lines, "● Claude Sonnet 4.5") || contains(&lines, "●    Claude Sonnet 4.5"), "{joined}");
    a.close_dialog();
    a.run_command("opencode.settings", None);
    let lines = render(&mut a, 100, 60);
    let joined = lines.join("\n");
    assert!(contains(&lines, "Settings"), "{joined}");
    assert!(contains(&lines, "Appearance"));
    assert!(contains(&lines, "change ←/→"), "{joined}");
}

#[test]
fn streaming_events_update_view() {
    let mut a = app();
    let sid = session(&mut a);
    let ev = |kind: &str, data: serde_json::Value| Event { id: format!("evt_{}", crate::util::id_body(false)), created: 80000, kind: kind.into(), data, ..Default::default() };
    a.on_event(crate::api::HostKey::local(), ev("session.execution.started", json!({"sessionID": sid})));
    a.on_event(crate::api::HostKey::local(), ev("session.step.started", json!({"sessionID": sid, "assistantMessageID": "msg_9", "agent": "build", "model": {"id":"claude-sonnet","providerID":"anthropic"}, "started": 80000})));
    a.on_event(crate::api::HostKey::local(), ev("session.text.started", json!({"sessionID": sid, "assistantMessageID": "msg_9", "ordinal": 0})));
    a.on_event(crate::api::HostKey::local(), ev("session.text.delta", json!({"sessionID": sid, "assistantMessageID": "msg_9", "ordinal": 0, "delta": "Streaming reply"})));
    let lines = render(&mut a, 80, 60);
    assert!(contains(&lines, "Streaming reply"), "{}", lines.join("\n"));
    assert!(contains(&lines, "esc interrupt"), "{}", lines.join("\n"));
    a.on_key(Stroke::key("escape"));
    let lines = render(&mut a, 80, 60);
    assert!(contains(&lines, "esc again to interrupt"));
}

#[test]
fn vertical_rail_and_tab_menu() {
    let mut a = app();
    a.config.set("tabs", Some(json!({"mode": "on", "layout": "vertical"})));
    let sid = session(&mut a);
    a.set_tabs(&[&sid]);
    let lines = render(&mut a, 140, 70);
    let joined = lines.join("\n");
    // Row 0 is blank, row 1 the `sessions · n` heading; chats start at row 2
    // (title, then meta), with a blank spacing row before `+ New session`.
    assert!(lines[1].contains("sessions · 1"), "{joined}");
    assert!(lines[2].contains("Fix parser bug"), "{joined}");
    assert!(lines[3].contains("proj"), "{joined}");
    assert!(lines[5].contains("+ New session"), "{joined}");
    // Content starts right of the 30-column rail.
    let row = lines.iter().find(|l| l.contains("Fix the bug in parser.ts")).unwrap_or_else(|| panic!("{joined}"));
    assert!(row.find("Fix the bug").unwrap() > 30);
    // Right click opens the context menu.
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    a.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Right), column: 5, row: 2, modifiers: KeyModifiers::NONE });
    assert!(a.tab_menu.is_some());
    let lines = render(&mut a, 140, 70);
    assert!(contains(&lines, "Copy session ID"), "{}", lines.join("\n"));
    assert!(contains(&lines, "Rename"));
    a.on_key(Stroke::key("escape"));
    assert!(a.tab_menu.is_none());
    // Compact rail.
    a.rail_pref = 8;
    let lines = render(&mut a, 140, 70);
    assert!(lines[1].contains('⌕'), "{}", lines.join("\n"));
}

#[test]
fn diff_viewer_route() {
    let mut a = app();
    session(&mut a);
    // Inside a session /diff opens the side panel; the route stays on the session.
    a.run_command("diff.open", None);
    assert_eq!(a.route, a.session_route("ses_test"));
    assert!(a.active_panel().is_some());
    let d = a.diff.as_mut().unwrap();
    d.loading = false;
    d.base = Some("main".into());
    d.files = vec![
        FileDiff { file: "src/a.ts".into(), patch: "@@ -1,2 +1,2 @@\n-x\n+y\n z\n".into(), additions: 1, deletions: 1, status: Some("modified".into()) },
        FileDiff { file: "README.md".into(), patch: "@@ -0,0 +1 @@\n+hello\n".into(), additions: 1, deletions: 0, status: Some("added".into()) },
    ];
    let lines = render(&mut a, 140, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "All · vs main"), "{joined}");
    assert!(contains(&lines, "0/2"), "{joined}");
    assert!(contains(&lines, "src/a.ts"), "{joined}");
    assert!(contains(&lines, "+1 -1"), "{joined}");
    assert!(contains(&lines, "+ hello"), "{joined}");
    a.on_key(Stroke::key("m"));
    let lines = render(&mut a, 140, 40);
    assert!(contains(&lines, "1/2"), "{}", lines.join("\n"));
    a.on_key(Stroke::key("g"));
    a.on_key(Stroke::key("g"));
    assert_eq!(a.diff.as_ref().unwrap().scroll, 0);
    a.on_key(Stroke::key("q"));
    assert_eq!(a.route, a.session_route("ses_test"));
    assert!(a.panel.is_none());
    // Narrow: header line instead of tree.
    a.run_command("diff.open", None);
    a.diff.as_mut().unwrap().loading = false;
    let lines = render(&mut a, 80, 20);
    assert!(contains(&lines, "No changes to show"), "{}", lines.join("\n"));
}

#[test]
fn stats_route() {
    let mut a = app();
    a.run_command("stats.open", None);
    let lines = render(&mut a, 100, 40);
    assert!(contains(&lines, "Gathering your stats…"));
    a.stats.as_mut().unwrap().data = Some(json!({
        "range": {"from": 1767225600000i64, "to": 1770000000000i64},
        "sessions": 12, "subagents": 0, "prompts": 30, "steps": 50,
        "tokens": {"input": 1200000, "output": 30000, "reasoning": 0, "cache": {"read": 0, "write": 0}},
        "cost": 1.5, "tools": {"mode": "none"}, "activeDays": 9, "streak": 4,
        "activity": [{"date": "2026-01-05", "steps": 3}], "models": []
    }));
    let lines = render(&mut a, 120, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "rally / stats"), "{joined}");
    assert!(contains(&lines, "TOKENS"));
    assert!(contains(&lines, "4 days"));
    assert!(contains(&lines, "active days"));
    assert!(contains(&lines, "opencode.ai"));
    a.on_key(Stroke::key("escape"));
    assert_eq!(a.route, Route::Home);
}

#[test]
fn composer_drawer_and_message_navigation() {
    let mut a = app();
    let sid = session(&mut a);
    a.store.remember(SessionInfo { id: "ses_child".into(), parent_id: Some(sid.clone()), agent: Some("explore".into()), title: Some("find config loader".into()), ..Default::default() });
    a.store.active.insert("ses_child".into(), true);
    a.on_key(Stroke::key("down"));
    assert!(a.composer.is_some());
    let lines = render(&mut a, 100, 60);
    let joined = lines.join("\n");
    assert!(contains(&lines, "Subagents  Shell"), "{joined}");
    assert!(contains(&lines, "Explore: find config loader"), "{joined}");
    assert!(contains(&lines, "Running"), "{joined}");
    assert!(contains(&lines, "interrupt ctrl+d  show inactive ctrl+a  tabs ←/→"), "{joined}");
    a.on_key(Stroke::key("escape"));
    assert!(a.composer.is_none());
    // Message navigation: previous user message brings it to the top.
    let _ = render(&mut a, 100, 20);
    assert!(a.navigate_message("session.message.user.previous"));
    let lines = render(&mut a, 100, 20);
    assert!(lines[1].contains("Fix the bug in parser.ts"), "{}", lines.join("\n"));
}

#[test]
fn export_options_dialog() {
    let mut a = app();
    session(&mut a);
    a.run_command("session.export", None);
    let lines = render(&mut a, 100, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "Export session"), "{joined}");
    assert!(contains(&lines, "Export as:  ◉ Markdown   ○ JSON"), "{joined}");
    assert!(contains(&lines, "[x] Include thinking"));
    assert!(contains(&lines, "Copy") && contains(&lines, "Export"));
    a.on_key(Stroke::key("tab"));
    a.on_key(Stroke::key("return"));
    let lines = render(&mut a, 100, 40);
    assert!(contains(&lines, "[ ] Sanitize sensitive data"), "{}", lines.join("\n"));
}

#[test]
fn open_worktrees_and_pair_dialogs() {
    let mut a = app();
    a.store.remember(SessionInfo { id: "ses_other".into(), title: Some("Refactor tabs".into()), location: LocationRef { directory: "/work/proj".into(), workspace_id: None }, ..Default::default() });
    a.run_command("open.menu", None);
    a.refresh_open_options(vec![json!({ "id": "prj_1", "canonical": "/work/other", "name": "other", "vcs": "git" })]);
    let lines = render(&mut a, 100, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "Open"), "{joined}");
    assert!(contains(&lines, "Search sessions and projects…"), "{joined}");
    assert!(contains(&lines, "Sessions") && contains(&lines, "Projects"), "{joined}");
    assert!(contains(&lines, "Refactor tabs"), "{joined}");
    assert!(contains(&lines, "/work/other →"), "{joined}");
    // Right on a git project opens its worktrees view; left goes back.
    for c in "other".chars() {
        a.on_key(Stroke::key(&c.to_string()));
    }
    a.on_key(Stroke::key("right"));
    assert_eq!(a.dialogs.last().unwrap().purpose, "open-worktrees");
    let lines = render(&mut a, 100, 40);
    assert!(contains(&lines, "other / Worktrees"), "{}", lines.join("\n"));
    a.on_key(Stroke::ctrl("n"));
    let lines = render(&mut a, 100, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "other / New worktree"), "{joined}");
    assert!(contains(&lines, "Leave blank for a random name."), "{joined}");
    a.on_key(Stroke::key("tab"));
    let generated = match &a.dialogs.last().unwrap().body {
        crate::ui::dialog::Body::Prompt(p) => p.value.clone(),
        _ => panic!(),
    };
    assert!(generated.contains('-'));
    a.dialogs.clear();

    // Worktrees dialog without project info reports an error toast.
    a.run_command("session.move", None);
    assert!(a.dialogs.is_empty());
    a.store.location_mut("/work/proj").info = Some(LocationInfo { directory: "/work/proj".into(), project: ProjectRef { id: "prj_1".into(), canonical: "/work/proj".into(), ..Default::default() } });
    a.run_command("session.move", None);
    let lines = render(&mut a, 140, 40);
    let joined = lines.join("\n");
    assert!(contains(&lines, "Worktrees"), "{joined}");
    assert!(contains(&lines, "Loading worktrees…"), "{joined}");
    assert!(contains(&lines, "new ctrl+a"), "{joined}");
    a.dialogs.clear();

    // Pair dialog.
    a.run_command("server.pair", None);
    let lines = render(&mut a, 100, 40);
    assert!(contains(&lines, "Pair"), "{}", lines.join("\n"));
    assert!(contains(&lines, "Loading server information…"));
}

#[test]
fn mouse_drag_select_copies() {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let mk = |kind, column, row| MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE };
    let mut a = app();
    // Copy on select is the default everywhere but Windows, where it is `manual`.
    a.config = crate::config::Config::from_value(json!({ "tabs": { "mode": "off" }, "animations": false, "terminal": { "copy": "select" } }));
    let lines = render(&mut a, 100, 30);
    let (row, line) = lines.iter().enumerate().find(|(_, l)| l.contains("ctrl+p commands")).map(|(i, l)| (i as u16, l.clone())).unwrap();
    let col = line.find("ctrl+p").unwrap() as u16;
    crate::clipboard::TEST_CLIPBOARD.with(|c| *c.borrow_mut() = None);
    a.on_mouse(mk(MouseEventKind::Down(MouseButton::Left), col, row));
    a.on_mouse(mk(MouseEventKind::Drag(MouseButton::Left), col + 5, row));
    let _ = render(&mut a, 100, 30);
    a.on_mouse(mk(MouseEventKind::Up(MouseButton::Left), col + 5, row));
    let copied = crate::clipboard::TEST_CLIPBOARD.with(|c| c.borrow().clone());
    assert_eq!(copied.as_deref(), Some("ctrl+p"));
    assert_eq!(a.toast.as_ref().map(|t| t.message.as_str()), Some("Copied to clipboard"));
    assert!(a.selection.is_some());
    // escape clears the selection (consumed because it had text).
    a.on_key(Stroke::key("escape"));
    assert!(a.selection.is_none());
    // Plain click: no copy.
    crate::clipboard::TEST_CLIPBOARD.with(|c| *c.borrow_mut() = None);
    a.on_mouse(mk(MouseEventKind::Down(MouseButton::Left), col, row));
    a.on_mouse(mk(MouseEventKind::Up(MouseButton::Left), col, row));
    assert!(crate::clipboard::TEST_CLIPBOARD.with(|c| c.borrow().is_none()));
    // Manual mode: right-click copies.
    a.config = crate::config::Config::from_value(json!({ "tabs": { "mode": "off" }, "terminal": { "copy": "manual" } }));
    a.on_mouse(mk(MouseEventKind::Down(MouseButton::Left), col, row));
    a.on_mouse(mk(MouseEventKind::Drag(MouseButton::Left), col + 5, row));
    a.on_mouse(mk(MouseEventKind::Up(MouseButton::Left), col + 5, row));
    assert!(crate::clipboard::TEST_CLIPBOARD.with(|c| c.borrow().is_none()));
    a.on_mouse(mk(MouseEventKind::Down(MouseButton::Right), col, row));
    assert_eq!(crate::clipboard::TEST_CLIPBOARD.with(|c| c.borrow().clone()).as_deref(), Some("ctrl+p"));
}

#[tokio::test]
async fn enter_key_submits_from_home() {
    let mut a = app();
    for c in "hi".chars() {
        a.on_key(Stroke::key(&c.to_string()));
    }
    let ev = crossterm::event::KeyEvent::new(crossterm::event::KeyCode::Enter, crossterm::event::KeyModifiers::NONE);
    a.on_key(crate::keymap::stroke_from_event(&ev).unwrap());
    assert_eq!(a.editor.text, "");
    assert!(matches!(a.route, Route::Session(..)), "{:?}", a.route);
}

// ---- v1 → v2 migration badge (upstream component/migration-overlay.tsx) ----

pub(super) fn render_buf(app: &mut App, w: u16, h: u16) -> ratatui::buffer::Buffer {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| app.draw(f)).unwrap();
    term.backend().buffer().clone()
}

fn running(label: &str, n: Option<u64>, d: Option<u64>) -> migration::MigrationStatus {
    let mut progress = json!({ "label": label });
    if let Some(n) = n {
        progress["numerator"] = json!(n);
    }
    if let Some(d) = d {
        progress["denominator"] = json!(d);
    }
    migration::MigrationStatus::parse(&json!({ "status": "running", "progress": progress }))
}

#[test]
fn migration_status_parse_and_count() {
    use migration::{MigrationStatus as S, badge_text};
    assert_eq!(S::parse(&json!({"status": "required"})), S::Required);
    assert_eq!(S::parse(&json!({"status": "completed"})), S::Completed);
    assert_eq!(S::parse(&json!({"status": "error", "error": "boom"})), S::Error("boom".into()));
    assert_eq!(S::parse(&json!({"status": "weird"})), S::Other);
    let text = |s: S| match s {
        S::Running(Some(p)) => badge_text(&p),
        other => panic!("{other:?}"),
    };
    assert_eq!(text(running("Clearing old events", None, None)), "Clearing old events");
    assert_eq!(text(running("Migrating sessions", Some(3), None)), "Migrating sessions 3");
    assert_eq!(text(running("Migrating sessions", Some(2419), Some(20000))), "Migrating sessions 2419/20000");
    // Template-string formatting of explicit nulls (`${null}`); a missing numerator hides the counts.
    let p = json!({"status": "running", "progress": {"label": "X", "numerator": null, "denominator": 4}});
    assert_eq!(text(S::parse(&p)), "X null/4");
    let p = json!({"status": "running", "progress": {"label": "X", "denominator": 4}});
    assert_eq!(text(S::parse(&p)), "X");
    assert_eq!(S::parse(&json!({"status": "running"})), S::Running(None));
}

#[test]
fn migration_badge_running_layout_and_colors() {
    let mut a = app();
    a.config.set("animations", Some(json!(true)));
    a.on_migration_status(running("Migrating sessions", Some(2419), Some(20000)));
    assert!(a.animating());
    let buf = render_buf(&mut a, 100, 30);
    let row = |y: u16| (0..100).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>();
    // Same cells as upstream at 100x30: border at col 62, spinner at 65, text 67..=95, 2-column margin.
    assert_eq!(row(1).trim_end(), format!("{}┃", " ".repeat(62)));
    let r2 = row(2);
    assert!(r2.ends_with("Migrating sessions 2419/20000    "), "{r2:?}");
    assert_eq!(buf[(62, 2)].symbol(), "┃");
    assert!(crate::ui::text::SPINNER_FRAMES.contains(&buf[(65, 2)].symbol()));
    assert_eq!(buf[(67, 2)].symbol(), "M");
    assert_eq!(buf[(95, 2)].symbol(), "0");
    assert_eq!(row(3).trim_end(), format!("{}┃", " ".repeat(62)));
    let t = a.theme().clone();
    let info = t.text.feedback.info.base.tui();
    let high = t.background.raised.high.tui();
    for (x, y) in [(62, 1), (62, 2), (62, 3), (65, 2), (67, 2), (95, 2)] {
        assert_eq!(buf[(x, y)].fg, info, "fg at {x},{y}");
        assert_eq!(buf[(x, y)].bg, high, "bg at {x},{y}");
    }
    for (x, y) in [(63, 1), (97, 3), (96, 2)] {
        assert_eq!(buf[(x, y)].bg, high, "bg at {x},{y}");
    }
    for (x, y) in [(61, 2), (98, 2), (99, 1), (70, 0), (70, 4)] {
        assert_ne!(buf[(x, y)].bg, high, "outside at {x},{y}");
    }
}

#[test]
fn migration_badge_without_counts_and_without_animations() {
    let mut a = app(); // animations off
    a.on_migration_status(running("Clearing old events", None, None));
    let lines = render(&mut a, 100, 30);
    assert_eq!(lines[2], format!("{}┃  ⋯ Clearing old events", " ".repeat(100 - 2 - 26)));
    assert_eq!(lines[1].trim_start(), "┃");
}

#[test]
fn migration_badge_narrow_terminal() {
    use migration::Badge;
    let p = match running("Migrating sessions", Some(1643), Some(20000)) {
        migration::MigrationStatus::Running(Some(p)) => p,
        _ => unreachable!(),
    };
    // Measured from upstream: at 32 columns the text keeps "Migrating sessions 1643/" and the border sits one
    // column off-screen; at 25 columns "Migrating sessions " and three columns off-screen.
    assert_eq!(Badge::layout(&p, true, 32), Badge { x: -1, width: 31, spinner: true, text: "Migrating sessions 1643/".into() });
    assert_eq!(Badge::layout(&p, true, 25), Badge { x: -3, width: 26, spinner: true, text: "Migrating sessions ".into() });
    assert_eq!(Badge::layout(&p, true, 38).x, 0);
    let mut a = app();
    a.config.set("animations", Some(json!(true)));
    a.on_migration_status(migration::MigrationStatus::Running(Some(p)));
    let lines = render(&mut a, 32, 20);
    assert_eq!(&lines[2][lines[2].char_indices().nth(3).unwrap().0..], " Migrating sessions 1643/");
    assert_eq!(lines[1], "");
}

#[test]
fn migration_badge_hides_and_reports_errors() {
    use migration::MigrationStatus as S;
    let mut a = app();
    a.on_migration_status(running("Migrating sessions", Some(1), Some(2)));
    assert!(contains(&render(&mut a, 100, 30), "⋯ Migrating sessions 1/2"));
    // The spinner phase restarts only when the badge reappears.
    let since = a.migration.as_ref().unwrap().1;
    a.on_migration_status(running("Migrating sessions", Some(2), Some(2)));
    assert_eq!(a.migration.as_ref().unwrap().1, since);
    for hidden in [S::Required, S::Other, S::Running(None), S::Completed] {
        a.on_migration_status(running("Migrating sessions", Some(1), Some(2)));
        a.on_migration_status(hidden);
        assert!(a.migration.is_none());
        assert!(!contains(&render(&mut a, 100, 30), "Migrating sessions"));
    }
    assert!(a.toast.is_none());
    a.on_migration_status(running("Migrating sessions", Some(1), Some(2)));
    a.on_migration_status(S::Error("Incompatible rally-next.db: project is missing required columns: worktree".into()));
    assert!(a.migration.is_none());
    let toast = a.toast.clone().unwrap();
    assert_eq!(toast.title.as_deref(), Some("Data migration failed"));
    assert_eq!(toast.variant, "error");
    assert_eq!(toast.duration, 10_000);
    let lines = render(&mut a, 100, 30);
    assert!(contains(&lines, "Data migration failed"));
    assert!(contains(&lines, "Incompatible rally-next.db: project is missing"), "{}", lines.join("\n"));
    // `new Error("")` falls back to the error name.
    a.toast = None;
    a.on_migration_status(S::Error(String::new()));
    assert_eq!(a.toast.clone().unwrap().message, "Error");
}

#[test]
fn migration_badge_draws_over_toasts() {
    let mut a = app();
    a.toast(Toast::new("info", "Saved"));
    a.on_migration_status(running("Migrating sessions", Some(5), Some(9)));
    let lines = render(&mut a, 100, 30);
    assert!(lines[2].ends_with("┃  ⋯ Migrating sessions 5/9"), "{:?}", lines[2]);
}

#[test]
fn toast_border_keeps_underlying_background() {
    let mut a = app();
    a.toast(Toast::new("error", "Something failed badly"));
    let buf = render_buf(&mut a, 100, 30);
    let y = (0..30).find(|&y| (0..100).any(|x| buf[(x, y)].symbol() == "S")).unwrap();
    let left = (0..100).find(|&x| buf[(x, y)].symbol() == "┃").unwrap();
    let t = a.theme().clone();
    assert_eq!(buf[(left, y)].bg, t.background.base.tui_or_reset());
    assert_eq!(buf[(left + 1, y)].bg, t.background.raised.high.tui());
}

/// Minimal HTTP server answering `GET /api/experimental/migration/v1` with `bodies` in order (the last one
/// repeats). Returns the base URL and the request counter.
async fn migration_server(bodies: Vec<&'static str>) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let hits = std::sync::Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            assert!(req.starts_with("GET /api/experimental/migration/v1 "), "{req}");
            let i = counter.fetch_add(1, Ordering::SeqCst);
            let body = bodies[i.min(bodies.len() - 1)];
            let resp = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });
    (url, hits)
}

async fn drive(app: &mut App, rx: &mut tokio::sync::mpsc::UnboundedReceiver<AppMsg>, secs: u64) -> Vec<Option<String>> {
    let mut seen = Vec::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(secs);
    while let Ok(Some(msg)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        if let AppMsg::Apply(f) = msg {
            f(app);
            seen.push(app.migration.as_ref().map(|(p, _)| migration::badge_text(p)));
        }
    }
    seen
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn migration_poll_until_completed() {
    let (url, hits) = migration_server(vec![
        r#"{"status":"running","progress":{"label":"Clearing old events"}}"#,
        r#"{"status":"running","progress":{"label":"Migrating sessions","numerator":1,"denominator":2}}"#,
        r#"{"status":"completed"}"#,
    ])
    .await;
    let (tx, mut rx) = unbounded_channel();
    let mut a = app();
    a.tx = tx;
    a.client = crate::api::Client::new(&url, None, "/work/proj");
    let started = std::time::Instant::now();
    a.start_migration_poll();
    let seen = drive(&mut a, &mut rx, 5).await;
    assert_eq!(seen, vec![Some("Clearing old events".into()), Some("Migrating sessions 1/2".into()), None]);
    // First poll after 1 s, then every second; nothing after `completed`.
    assert!(started.elapsed() >= std::time::Duration::from_millis(3000));
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert!(a.toast.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn migration_poll_stops_on_error() {
    let (url, hits) = migration_server(vec![
        r#"{"status":"required"}"#,
        r#"{"status":"error","error":"disk full\nCaused by: boom"}"#,
    ])
    .await;
    let (tx, mut rx) = unbounded_channel();
    let mut a = app();
    a.tx = tx;
    a.client = crate::api::Client::new(&url, None, "/work/proj");
    a.start_migration_poll();
    let seen = drive(&mut a, &mut rx, 4).await;
    assert_eq!(seen, vec![None, None]);
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
    let toast = a.toast.clone().unwrap();
    assert_eq!((toast.title.as_deref(), toast.message.as_str()), (Some("Data migration failed"), "disk full\nCaused by: boom"));
}

fn busy_ev(kind: &str, data: serde_json::Value) -> Event {
    Event { id: format!("evt_{}", crate::util::id_body(false)), created: 80000, kind: kind.into(), data, ..Default::default() }
}

/// A running session whose busy turn started 12.4 s ago.
fn busy_fixture(a: &mut App) -> String {
    let sid = session(a);
    a.on_event(crate::api::HostKey::local(), busy_ev("session.execution.started", json!({"sessionID": sid})));
    let now = a.now();
    a.busy.get_mut(&sid).unwrap().started = now - 12_000;
    sid
}

/// The status row, with the elapsed time normalised (a debug-build render can take over a second).
fn busy_row(lines: &[String]) -> String {
    let row = lines.iter().find(|l| l.contains("Waiting for") || l.contains("Running shell") || l.contains("Sending")).cloned().unwrap_or_default();
    regex::Regex::new(r"\(1[2-4]s").unwrap().replace(&row, "(12s").to_string()
}

#[test]
fn busy_status_line_wide_and_narrow() {
    let mut a = app();
    let sid = busy_fixture(&mut a);
    // Request out, no tokens yet: animations are off in the fixture, so the glyph is static.
    let lines = render(&mut a, 100, 40);
    assert_eq!(busy_row(&lines).trim(), "⋯ Waiting for Claude Sonnet 4.5… (12s · esc to interrupt)", "{}", lines.join("\n"));
    // The line sits one blank row above the prompt box; upstream's footer bar stays.
    let row = lines.iter().position(|l| l.contains("Waiting for")).unwrap();
    assert!(lines[row + 1].trim().is_empty(), "{}", lines.join("\n"));
    assert!(lines[row + 2].trim_start().starts_with('┃'), "{}", lines.join("\n"));
    assert!(contains(&lines, "[⋯] esc interrupt"), "{}", lines.join("\n"));
    let lines = render(&mut a, 40, 30);
    assert_eq!(busy_row(&lines).trim(), "⋯ Waiting for Claude Sonnet 4.5… (12s)", "{}", lines.join("\n"));
    // A running tool.
    a.on_event(crate::api::HostKey::local(), busy_ev("session.step.started", json!({"sessionID": sid, "assistantMessageID": "msg_9", "agent": "build", "model": {"id":"claude-sonnet","providerID":"anthropic"}, "started": 80000})));
    a.on_event(crate::api::HostKey::local(), busy_ev("session.tool.input.started", json!({"sessionID": sid, "assistantMessageID": "msg_9", "id": "t9", "name": "bash"})));
    a.on_event(crate::api::HostKey::local(), busy_ev("session.tool.called", json!({"sessionID": sid, "assistantMessageID": "msg_9", "id": "t9", "input": {"command": "npm test"}})));
    // The command goes on its own row under the status, then a blank row, then the prompt box.
    let lines = render(&mut a, 100, 40);
    assert_eq!(busy_row(&lines).trim(), "⋯ Running shell… (12s · ↓ ~6 tokens · esc to interrupt)", "{}", lines.join("\n"));
    let row = lines.iter().position(|l| l.contains("Running shell…")).unwrap();
    assert_eq!(lines[row + 1].trim(), "$ npm test", "{}", lines.join("\n"));
    assert!(lines[row + 2].trim().is_empty(), "{}", lines.join("\n"));
    assert!(lines[row + 3].trim_start().starts_with('┃'), "{}", lines.join("\n"));
    let lines = render(&mut a, 40, 30);
    assert_eq!(busy_row(&lines).trim(), "⋯ Running shell… (12s · ↓ ~6 tokens)", "{}", lines.join("\n"));
    // Armed interrupt.
    a.on_key(Stroke::key("escape"));
    let lines = render(&mut a, 100, 40);
    assert!(busy_row(&lines).ends_with("esc again to interrupt)"), "{}", lines.join("\n"));
    // Idle: gone.
    a.on_event(crate::api::HostKey::local(), busy_ev("session.execution.succeeded", json!({"sessionID": sid})));
    let lines = render(&mut a, 100, 40);
    assert!(!lines.iter().any(|l| l.contains("Running shell…") || l.contains("$ npm test") || l.contains("to interrupt")), "{}", lines.join("\n"));
    assert!(a.busy.is_empty());
}

#[test]
fn busy_status_replaces_the_live_thinking_row() {
    let mut a = app();
    // These rows show at medium verbosity (the default is low since 2.3.0).
    a.config.set("session.verbosity", Some(json!("medium")));
    let sid = busy_fixture(&mut a);
    a.on_event(crate::api::HostKey::local(), busy_ev("session.step.started", json!({"sessionID": sid, "assistantMessageID": "msg_9", "agent": "build", "model": {"id":"claude-sonnet","providerID":"anthropic"}, "started": 80000})));
    a.on_event(crate::api::HostKey::local(), busy_ev("session.reasoning.started", json!({"sessionID": sid, "assistantMessageID": "msg_9", "ordinal": 0})));
    a.on_event(crate::api::HostKey::local(), busy_ev("session.reasoning.delta", json!({"sessionID": sid, "assistantMessageID": "msg_9", "ordinal": 0, "delta": "**Planning the tests**\n\nFirst"})));
    let lines = render(&mut a, 100, 40);
    // Thinking shows once: in the status line, with the thought's title, between blank rows.
    let rows: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.contains("Thinking")).map(|(i, _)| i).collect();
    assert_eq!(rows.len(), 1, "{}", lines.join("\n"));
    assert!(lines[rows[0]].trim().starts_with("⋯ Thinking: Planning the tests… (12s"), "{}", lines.join("\n"));
    assert!(lines[rows[0] - 1].trim().is_empty() && lines[rows[0] + 1].trim().is_empty(), "{}", lines.join("\n"));
    // Once the thought completes, the transcript shows it as usual.
    a.on_event(crate::api::HostKey::local(), busy_ev("session.reasoning.ended", json!({"sessionID": sid, "assistantMessageID": "msg_9", "ordinal": 0, "text": "**Planning the tests**\n\nFirst"})));
    a.on_event(crate::api::HostKey::local(), busy_ev("session.text.started", json!({"sessionID": sid, "assistantMessageID": "msg_9", "ordinal": 0})));
    let lines = render(&mut a, 100, 40);
    assert!(contains(&lines, "+ Thought: Planning the tests"), "{}", lines.join("\n"));
    assert!(!lines.iter().any(|l| l.contains("Thinking")), "{}", lines.join("\n"));
}

#[test]
fn busy_status_animated_spinner() {
    let mut a = app();
    a.config.set("animations", Some(json!(true)));
    busy_fixture(&mut a);
    let lines = render(&mut a, 100, 40);
    let row = busy_row(&lines);
    let glyph = row.trim().chars().next().unwrap().to_string();
    assert!(crate::ui::text::SPINNER_FRAMES.contains(&glyph.as_str()), "{row}");
}

/// A running tool row caches its transcript line with the spinner *placeholder*. The end-of-draw
/// pass must still see that placeholder: passing a fixed frame to `draw_line_iter` used to bake
/// frame 0 into the buffer, so the transcript spinner froze while the busy status line animated.
#[test]
fn transcript_spinner_animates_without_rebuilding_cached_rows() {
    let mut a = app();
    a.config.set("animations", Some(json!(true)));
    let sid = session(&mut a);
    let msgs: Vec<Message> = serde_json::from_value(json!([
        {"id":"msg_spin_user","type":"user","text":"read the parser","time":{"created":1000}},
        {"id":"msg_spin_tools","type":"assistant","agent":"build","time":{"created":2000},
         "content":[{"type":"tool","id":"call_read","name":"read","time":{"created":2000},
                     "state":{"status":"running","input":{"path":"/work/proj/src/parser.ts"}}}]}
    ]))
    .unwrap();
    a.store.messages.insert(sid, msgs);
    a.tcache = Default::default();

    let spinner_at = |buf: &ratatui::buffer::Buffer| -> (u16, u16) {
        for y in 0..40 {
            let row: String = (0..100).map(|x| buf[(x, y)].symbol().to_string()).collect();
            if row.contains("Running read…") {
                for x in 0..100 {
                    if crate::ui::text::SPINNER_FRAMES.contains(&buf[(x, y)].symbol()) {
                        return (x, y);
                    }
                }
            }
        }
        panic!("no spinner next to the running tool row:\n{}", (0..40).map(|y| (0..100).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>()).collect::<Vec<_>>().join("\n"));
    };

    a.start = Instant::now();
    let first = render_buf(&mut a, 100, 40);
    let (x, y) = spinner_at(&first);
    let expected_first = a.spinner_frame().to_string();
    assert_eq!(first[(x, y)].symbol(), expected_first, "the transcript row can use any frame, but it must be the current one");
    let rows = a.tcache.len();
    let rendered = a.tcache.stats.rendered;

    // Three phases later (~240 ms): the same cell must show a different frame, with the cached
    // line layout untouched — that is the whole reason the placeholder survives into the draw.
    a.start = Instant::now() - Duration::from_millis(240);
    let second = render_buf(&mut a, 100, 40);
    let expected_second = a.spinner_frame().to_string();
    assert_eq!(second[(x, y)].symbol(), expected_second);
    assert_ne!(second[(x, y)].symbol(), first[(x, y)].symbol(), "the transcript spinner was frozen");
    assert_eq!(a.tcache.len(), rows, "the cached row count changed with the phase");
    assert_eq!(a.tcache.stats.rendered, rendered, "an animation frame rebuilt cached rows");
}

#[test]
fn busy_turn_from_submit_until_idle() {
    let mut a = app();
    let sid = session(&mut a);
    a.turn_begin(&sid);
    let lines = render(&mut a, 100, 40);
    assert!(contains(&lines, "⋯ Sending… (0s)"), "{}", lines.join("\n"));
    a.turn_acked(&sid, true, false);
    assert!(a.busy[&sid].acked.is_some());
    // A failed submission while idle ends the turn.
    a.turn_acked(&sid, false, false);
    assert!(a.busy.is_empty());
    // Acknowledged turns whose execution never starts are dropped.
    a.turn_begin(&sid);
    a.busy.get_mut(&sid).unwrap().acked = Some(a.now() - super::busy::STALE_MS - 1);
    a.tick();
    assert!(a.busy.is_empty());
    // A run observed without a turn (resumed session) is adopted.
    a.store.active.insert(sid.clone(), true);
    a.tick();
    assert!(a.busy.contains_key(&sid));
}

/// Managed-service hooks handing out `url`; counts restarts.
fn managed(url: &str) -> (ServiceHooks, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = calls.clone();
    let endpoint = crate::api::Endpoint { url: url.to_string(), password: Some("next".into()) };
    let e2 = endpoint.clone();
    let hooks = ServiceHooks {
        reconnect: std::sync::Arc::new(move || {
            let e = endpoint.clone();
            Box::pin(async move { Ok(e) })
        }),
        restart: std::sync::Arc::new(move || {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let e = e2.clone();
            Box::pin(async move { Ok(e) })
        }),
    };
    (hooks, calls)
}

/// `service.restart` (`/restart`) exists only with a managed service (`...(client.restart ? [...] : [])`).
#[test]
fn service_restart_only_when_managed() {
    let mut a = app();
    assert!(!a.commands().iter().any(|c| c.id == "service.restart"));
    assert!(!a.run_command("service.restart", None));
    let (hooks, _) = managed("http://127.0.0.1:2");
    a.opts.service = Some(hooks);
    let cmds = a.commands();
    let pos = |id: &str| cmds.iter().position(|c| c.id == id).unwrap();
    let c = &cmds[pos("service.restart")];
    assert_eq!((c.title.as_str(), c.group, c.slash), ("Restart service", "System", Some("restart")));
    // Between "Pair device" and "Reload configuration", as upstream lists it.
    assert_eq!(pos("service.restart"), pos("server.pair") + 1);
    assert_eq!(pos("location.reload"), pos("service.restart") + 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn service_restart_toasts_and_moves_client() {
    let (tx, mut rx) = unbounded_channel();
    let mut a = app();
    a.tx = tx;
    let (hooks, calls) = managed("http://127.0.0.1:3");
    a.opts.service = Some(hooks);
    a.run_command("help.show", None);
    assert!(!a.dialogs.is_empty());
    assert!(a.run_command("service.restart", None));
    assert!(a.dialogs.is_empty());
    let t = a.toast.clone().unwrap();
    assert_eq!((t.variant.as_str(), t.message.as_str(), t.duration), ("info", "Restarting service…", 30000));
    let msg = tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv()).await.unwrap().unwrap();
    let AppMsg::Apply(f) = msg else { panic!("expected apply") };
    f(&mut a);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    let t = a.toast.clone().unwrap();
    assert_eq!((t.variant.as_str(), t.message.as_str()), ("success", "Service restarted"));
    assert_eq!(a.client.base(), "http://127.0.0.1:3");
}

/// `<Reconnecting managed>`: a managed service says it is restarting, otherwise the connection is lost.
#[test]
fn reconnecting_banner_managed_text() {
    let mut a = app();
    a.opts.local_server = true;
    a.connection = crate::api::sse::ConnStatus::Reconnecting;
    a.ever_connected = true;
    a.connection_since = std::time::Instant::now() - std::time::Duration::from_secs(2);
    let lines = render(&mut a, 100, 30);
    assert!(contains(&lines, "Connection lost…"), "{}", lines.join("\n"));
    assert!(contains(&lines, "Reconnecting to the server automatically."));
    let (hooks, _) = managed("http://127.0.0.1:2");
    a.opts.service = Some(hooks);
    let lines = render(&mut a, 100, 30);
    assert!(contains(&lines, "Restarting service…"), "{}", lines.join("\n"));
    assert!(contains(&lines, "Your session will resume automatically."));
}

/// A deliberate environment switch reattaches the event stream without a failure. The app keeps
/// `Connected`, so the reconnect modal never covers the remote chat being opened; a real
/// disconnect still takes the status path and draws the banner.
#[test]
fn a_switch_status_does_not_enter_the_reconnecting_state() {
    let mut a = app();
    a.ever_connected = true;
    a.connection = crate::api::sse::ConnStatus::Connected;
    let stable_since = a.connection_since;
    a.on_sse(crate::api::sse::SseMsg::Status {
        status: crate::api::sse::ConnStatus::Connecting,
        attempt: 0,
        error: None,
        switch: true,
    });
    assert_eq!(a.connection, crate::api::sse::ConnStatus::Connected, "a switch is not a disconnect");
    assert_eq!(a.connection_since, stable_since, "the connection clock must not be reset by a switch");
    let (hooks, _) = managed("http://127.0.0.1:2");
    a.opts.service = Some(hooks);

    // A remote reattach can miss the SSE handshake and report an ordinary timeout before it
    // settles. That failure still belongs to the switch, not to a lost connection.
    for attempt in 1..=4 {
        a.on_sse(crate::api::sse::SseMsg::Status {
            status: crate::api::sse::ConnStatus::Reconnecting,
            attempt,
            error: Some("Timed out connecting to server".into()),
            switch: false,
        });
    }
    assert_eq!(a.connection, crate::api::sse::ConnStatus::Connected, "switch retries are not a disconnect");
    a.connection_since = std::time::Instant::now() - std::time::Duration::from_secs(10);
    let lines = render(&mut a, 100, 30);
    assert!(!contains(&lines, "Restarting service…"), "{}", lines.join("\n"));

    // A failure after the grace window is real and still draws the modal on our own server.
    a.switching_until = None;
    a.fleet.env = None;
    a.fleet.env_id = None;
    a.opts.local_server = true;
    a.on_sse(crate::api::sse::SseMsg::Status {
        status: crate::api::sse::ConnStatus::Reconnecting,
        attempt: 1,
        error: Some("boom".into()),
        switch: false,
    });
    assert_eq!(a.connection, crate::api::sse::ConnStatus::Reconnecting);
    a.connection_since = std::time::Instant::now() - std::time::Duration::from_secs(2);
    let lines = render(&mut a, 100, 30);
    assert!(contains(&lines, "Restarting service…"), "{}", lines.join("\n"));

    // On a remote environment a relay SSE hiccup resumes from its cursor. It must not cover the
    // chat with a modal that claims our local service restarted.
    a.fleet.env = Some("buildbox".into());
    a.fleet.env_id = Some("host-1".into());
    let lines = render(&mut a, 100, 30);
    assert!(!contains(&lines, "Restarting service…"), "{}", lines.join("\n"));
    assert!(!contains(&lines, "Connection lost…"), "{}", lines.join("\n"));
}

/// OpenTUI's `MacOSScrollAccel`: 1 line for a tick that starts a streak or follows within 6 ms,
/// more the tighter the streak, at most 6; a pause over 150 ms starts over.
#[test]
fn wheel_acceleration_follows_opentui() {
    let mut w = input::Wheel::default();
    assert_eq!(w.tick(1_000), 1.0);
    assert_eq!(w.tick(1_003), 1.0);
    let m = w.tick(1_100);
    assert!((m - (1.0 + 0.8 * ((1.0f64 / 3.0).exp() - 1.0))).abs() < 1e-9, "{m}");
    let m = w.tick(1_120);
    assert!((m - (1.0 + 0.8 * ((100.0 / 60.0 / 3.0f64).exp() - 1.0))).abs() < 1e-9, "{m}");
    for t in [1_130, 1_140, 1_150] {
        w.tick(t);
    }
    assert_eq!(w.tick(1_160), 6.0);
    assert_eq!(w.tick(1_400), 1.0);
}

/// Wheel ticks move `scroll.speed` lines, fractions carrying over within one direction; with
/// `scroll.acceleration` a fast streak moves further.
#[test]
fn wheel_scroll_speed_and_acceleration() {
    let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
    let mut app = super::perf::perf_app();
    let sid = super::perf::long_session(&mut app, 8);
    term.draw(|f| app.draw(f)).unwrap();
    app.transcript_complete();
    let pos = |app: &App| app.view_of(&sid).map(|v| v.scroll_from_bottom).unwrap();
    app.wheel_scroll(true);
    assert_eq!(pos(&app), 3);
    app.wheel_scroll(false);
    assert_eq!(pos(&app), 0);
    app.config = crate::config::Config::from_value(json!({ "tabs": { "mode": "off" }, "scroll": { "speed": 0.5 } }));
    let moves: Vec<usize> = (0..4).map(|_| {
        app.wheel_scroll(true);
        pos(&app)
    }).collect();
    assert_eq!(moves, [0, 1, 1, 2]);
    // Turning around drops the remainder.
    app.wheel_scroll(false);
    app.wheel_scroll(false);
    assert_eq!(pos(&app), 1);
    app.config = crate::config::Config::from_value(json!({ "tabs": { "mode": "off" }, "scroll": { "acceleration": true } }));
    app.wheel = Default::default();
    app.view_mut_of(&sid).scroll_from_bottom = 0;
    let mut t = 10_000;
    for _ in 0..8 {
        app.clock = Some(t);
        app.wheel_scroll(true);
        t += 10;
    }
    assert!(pos(&app) > 30, "a fast streak moved {} lines", pos(&app));
}

// ---- voice dictation ----

fn voice_event(session: u64, kind: rally_voice::EventKind) -> rally_voice::Event {
    rally_voice::Event { session, kind }
}

/// A finished transcript's toast is the only way to see a discard, so tests read it directly.
fn toast_message(a: &App) -> Option<String> {
    a.toast.as_ref().map(|t| t.message.clone())
}

#[test]
fn ctrl_d_resolves_to_voice_dictate_without_stealing_other_ctrl_d_bindings() {
    let a = app();
    let ctrl_d = Stroke::ctrl("d");
    assert_eq!(a.keybinds.match_command("voice.dictate", std::slice::from_ref(&ctrl_d)), crate::keymap::Match::Full);
    // Alt+V is no longer a default alias.
    let alt_v = Stroke { name: "v".into(), meta: true, ..Default::default() };
    assert_eq!(a.keybinds.match_command("voice.dictate", std::slice::from_ref(&alt_v)), crate::keymap::Match::None);
    // The two prompt-level defaults moved off ctrl+d...
    assert_eq!(a.keybinds.match_command("app.exit", std::slice::from_ref(&ctrl_d)), crate::keymap::Match::None);
    assert_eq!(a.keybinds.match_command("input.delete", std::slice::from_ref(&ctrl_d)), crate::keymap::Match::None);
    // ...while every context-specific ctrl+d action keeps its meaning.
    for id in [
        "session.delete",
        "queued_prompt.delete",
        "stash.delete",
        "diff.half_page.down",
        "dialog.integration.delete",
        "dialog.move_session.delete",
    ] {
        assert_eq!(a.keybinds.match_command(id, std::slice::from_ref(&ctrl_d)), crate::keymap::Match::Full, "{id}");
    }
    // There is no leader+d alias either, with the default or a custom leader.
    assert_eq!(a.keybinds.match_command("voice.dictate", &[a.keybinds.leader.clone(), Stroke::key("d")]), crate::keymap::Match::None);
    let mut b = app();
    b.config = crate::config::Config::from_value(json!({ "keybinds": { "leader": "ctrl+x" } }));
    b.keybinds = b.config.keybinds();
    assert_eq!(b.keybinds.match_command("voice.dictate", &[Stroke::ctrl("x"), Stroke::key("d")]), crate::keymap::Match::None);
}

#[test]
fn an_explicit_voice_key_override_is_honoured() {
    let mut a = app();
    a.config = crate::config::Config::from_value(json!({ "keybinds": { "voice.dictate": "alt+v" } }));
    a.keybinds = a.config.keybinds();
    let alt_v = Stroke { name: "v".into(), meta: true, ..Default::default() };
    assert_eq!(a.keybinds.match_command("voice.dictate", std::slice::from_ref(&alt_v)), crate::keymap::Match::Full);
    assert_eq!(a.keybinds.match_command("voice.dictate", std::slice::from_ref(&Stroke::ctrl("d"))), crate::keymap::Match::None);
}

#[test]
fn transcript_inserts_at_the_cursor_with_a_separator() {
    let mut a = app();
    a.voice.auto_send = false;
    a.editor.insert("fix the parser");
    a.begin_voice_for_test(7);
    a.on_voice_event(voice_event(7, rally_voice::EventKind::Transcript(" in parser.ts ".into())));
    assert_eq!(a.editor.text, "fix the parser in parser.ts");
    assert_eq!(a.editor.cursor, a.editor.text.len());
    // The text before the cursor already ends in whitespace: no second space. A second
    // recording is needed because the first transcript was terminal for session 7.
    a.editor.insert(" ");
    a.begin_voice_for_test(8);
    a.on_voice_event(voice_event(8, rally_voice::EventKind::Transcript("now".into())));
    assert_eq!(a.editor.text, "fix the parser in parser.ts now");
}

#[test]
fn empty_transcript_toasts_no_speech() {
    let mut a = app();
    a.begin_voice_for_test(3);
    a.on_voice_event(voice_event(3, rally_voice::EventKind::Transcript("   ".into())));
    let toast = a.toast.clone().unwrap();
    assert_eq!((toast.variant.as_str(), toast.message.as_str()), ("info", "No speech detected"));
    assert!(a.editor.is_empty());
    // A `NoSpeech` event says the same thing, and closes its session too.
    a.toast = None;
    a.begin_voice_for_test(4);
    a.on_voice_event(voice_event(4, rally_voice::EventKind::NoSpeech));
    assert_eq!(a.toast.unwrap().message, "No speech detected");
    assert!(a.voice.session_id.is_none());
}

#[test]
fn stale_voice_session_events_are_ignored() {
    let mut a = app();
    a.begin_voice_for_test(4);
    let generation = a.editor.generation();
    a.on_voice_event(voice_event(3, rally_voice::EventKind::Transcript("old".into())));
    assert!(a.editor.is_empty());
    assert!(a.toast.is_none());
    assert_eq!(a.editor.generation(), generation);
}

#[test]
fn transcript_while_a_dialog_is_open_is_kept_not_sent() {
    let mut a = app();
    a.voice.auto_send = true;
    a.begin_voice_for_test(9);
    a.run_command("help.show", None);
    assert!(!a.dialogs.is_empty());
    a.on_voice_event(voice_event(9, rally_voice::EventKind::Transcript("hello".into())));
    assert_eq!(a.editor.text, "hello");
    assert_eq!(toast_message(&a).as_deref(), Some("Transcript ready"));
    assert!(a.busy.is_empty(), "nothing was submitted behind the dialog");
}

#[test]
fn voice_indicator_renders_only_while_capturing() {
    let mut a = app();
    assert!(!contains(&render(&mut a, 100, 30), "listening"));
    a.voice.phase = super::voice::Phase::Recording;
    a.voice.level = 1.0;
    let joined = render(&mut a, 100, 30).join("\n");
    assert!(joined.contains("● listening ████████ ctrl+d finish · esc cancel"), "{joined}");
    a.voice.phase = super::voice::Phase::Transcribing;
    assert!(contains(&render(&mut a, 100, 30), "… transcribing"));
    a.voice.phase = super::voice::Phase::Idle;
    let joined = render(&mut a, 100, 30).join("\n");
    assert!(!joined.contains("listening") && !joined.contains("transcribing"), "{joined}");
}

#[test]
fn escape_cancels_a_recording() {
    let mut a = app();
    a.begin_voice_for_test(1);
    // Only a plain escape: a modified one keeps its own meaning.
    a.on_key(Stroke::ctrl("escape"));
    assert_eq!(a.voice.phase, super::voice::Phase::Recording);
    a.on_key(Stroke::key("escape"));
    assert_eq!(a.voice.phase, super::voice::Phase::Idle);
}

#[test]
fn escape_cancels_transcription_too() {
    // The transcript is already being produced: cancelling must discard it rather than let
    // auto-send submit words the user backed out of.
    let mut a = app();
    a.begin_voice_for_test(2);
    a.on_voice_event(voice_event(2, rally_voice::EventKind::Transcribing));
    assert_eq!(a.voice.phase, super::voice::Phase::Transcribing);
    a.on_key(Stroke::key("escape"));
    assert_eq!(a.voice.phase, super::voice::Phase::Idle);
    // A queued or late transcript from the cancelled session is ignored.
    a.on_voice_event(voice_event(2, rally_voice::EventKind::Transcript("late".into())));
    assert!(a.editor.is_empty());
}

#[test]
fn ctrl_d_finishes_the_recording_and_keeps_the_session_accepted() {
    let mut a = app();
    a.voice.auto_send = false;
    a.editor.insert("keep me");
    let generation = a.editor.generation();
    a.begin_voice_for_test(5);
    a.on_key(Stroke::ctrl("d"));
    assert!(!a.quit);
    // Finish is not cancel: the accepted id (and the origin) survive until the outcome arrives.
    assert_eq!(a.voice.session_id, Some(5));
    assert_eq!(a.voice.phase, super::voice::Phase::Recording);
    assert_eq!(a.editor.text, "keep me", "ctrl+d neither deletes nor types 'd'");
    assert_eq!(a.editor.generation(), generation);
    a.on_voice_event(voice_event(5, rally_voice::EventKind::Transcribing));
    assert_eq!(a.voice.phase, super::voice::Phase::Transcribing);
    a.on_voice_event(voice_event(5, rally_voice::EventKind::Transcript("done".into())));
    assert_eq!(a.editor.text, "keep me done");
}

#[test]
fn ctrl_d_cancels_a_transcription_and_rejects_its_late_result() {
    let mut a = app();
    a.begin_voice_for_test(6);
    a.on_voice_event(voice_event(6, rally_voice::EventKind::Transcribing));
    a.on_key(Stroke::ctrl("d"));
    assert!(!a.quit);
    assert_eq!(a.voice.session_id, None, "the accepted id is cleared before the worker stops");
    assert_eq!(a.voice.phase, super::voice::Phase::Idle);
    for kind in [rally_voice::EventKind::Transcript("late".into()), rally_voice::EventKind::Started, rally_voice::EventKind::Level(0.5)] {
        a.on_voice_event(voice_event(6, kind));
    }
    assert!(a.editor.is_empty(), "the late result is rejected and no 'd' was typed");
}

#[test]
fn ctrl_d_on_an_empty_draft_does_not_quit_and_offers_voice_settings() {
    let mut a = app();
    // A model the catalog does not know: the real preflight fails before the microphone
    // opens, without touching any model file.
    a.config = crate::config::Config::from_value(json!({ "tabs": { "mode": "off" }, "animations": false, "voice": { "model": "definitely-missing" } }));
    a.on_key(Stroke::ctrl("d"));
    assert!(!a.quit, "ctrl+d no longer exits at the prompt");
    assert!(a.voice.session_id.is_none());
    assert_eq!(a.voice.phase, super::voice::Phase::Idle);
    assert!(a.editor.is_empty());
    let toast = a.toast.clone().expect("the preflight error is shown");
    assert_eq!(toast.variant, "error");
    assert_eq!(toast.action, Some(("Voice settings".into(), "voice.settings".into())));
    assert!(toast.message.to_lowercase().contains("voice"), "{}", toast.message);
}

#[test]
fn ctrl_d_with_dictation_opted_out_points_at_voice_settings() {
    let mut a = app();
    a.config = crate::config::Config::from_value(json!({ "tabs": { "mode": "off" }, "animations": false, "voice": { "enabled": false } }));
    a.on_key(Stroke::ctrl("d"));
    assert!(!a.quit);
    assert!(a.voice.session_id.is_none(), "no recording starts while opted out");
    assert_eq!(a.voice.phase, super::voice::Phase::Idle);
    let toast = a.toast.clone().expect("the opt-out is explained, not silent");
    assert!(toast.message.contains("voice.enabled: false"), "{}", toast.message);
    assert_eq!(toast.action, Some(("Voice settings".into(), "voice.settings".into())));
}

#[test]
fn ctrl_d_with_text_or_a_cursor_does_not_delete_or_quit() {
    let mut a = app();
    a.config = crate::config::Config::from_value(json!({ "tabs": { "mode": "off" }, "animations": false, "voice": { "model": "definitely-missing" } }));
    a.editor.insert("hello");
    a.editor.cursor = 2;
    a.on_key(Stroke::ctrl("d"));
    assert!(!a.quit);
    assert_eq!(a.editor.text, "hello", "ctrl+d no longer deletes a character");
    assert_eq!(a.editor.cursor, 2);
}

#[test]
fn ctrl_d_does_not_start_voice_while_a_dialog_is_open() {
    let mut a = app();
    a.run_command("help.show", None);
    a.on_key(Stroke::ctrl("d"));
    assert!(a.voice.session_id.is_none());
    assert!(!a.dialogs.is_empty(), "the dialog owns the key");
}

#[test]
fn delete_backspace_and_ctrl_c_keep_their_prompt_meaning() {
    let mut a = app();
    a.editor.insert("hello");
    a.on_key(Stroke::key("backspace"));
    assert_eq!(a.editor.text, "hell");
    a.editor.cursor = 1;
    a.on_key(Stroke::key("delete"));
    assert_eq!(a.editor.text, "hll");
    // ctrl+c still clears a non-empty prompt, and exits when there is nothing to clear.
    a.on_key(Stroke::ctrl("c"));
    assert!(a.editor.is_empty());
    assert!(!a.quit);
    a.on_key(Stroke::ctrl("c"));
    assert!(a.quit);
}

#[test]
fn escape_invalidates_the_session_before_queued_and_late_events() {
    let mut a = app();
    a.begin_voice_for_test(6);
    a.on_voice_event(voice_event(6, rally_voice::EventKind::Level(0.8)));
    assert_eq!(a.voice.level, 0.8);
    a.on_key(Stroke::key("escape"));
    assert_eq!(a.voice.phase, super::voice::Phase::Idle);
    assert_eq!(a.voice.level, 0.0);
    for kind in [
        rally_voice::EventKind::Started,
        rally_voice::EventKind::Level(0.9),
        rally_voice::EventKind::Transcribing,
        rally_voice::EventKind::Transcript("late".into()),
    ] {
        a.on_voice_event(voice_event(6, kind));
    }
    assert_eq!(a.voice.phase, super::voice::Phase::Idle);
    assert_eq!(a.voice.level, 0.0);
    assert!(a.editor.is_empty());
}

#[test]
fn a_terminal_event_accepts_no_duplicates() {
    let mut a = app();
    a.voice.auto_send = false;
    a.begin_voice_for_test(10);
    a.on_voice_event(voice_event(10, rally_voice::EventKind::Transcript("once".into())));
    assert_eq!(a.editor.text, "once");
    a.on_voice_event(voice_event(10, rally_voice::EventKind::Transcript(" twice".into())));
    a.on_voice_event(voice_event(10, rally_voice::EventKind::Started));
    a.on_voice_event(voice_event(10, rally_voice::EventKind::Level(0.7)));
    assert_eq!(a.editor.text, "once");
    assert_eq!(a.voice.phase, super::voice::Phase::Idle);
    assert_eq!(a.voice.level, 0.0);
}

#[test]
fn transcript_is_discarded_when_the_conversation_changes() {
    let mut a = app();
    let _ = session(&mut a);
    a.voice.auto_send = false;
    a.begin_voice_for_test(11);
    a.navigate(Route::Home);
    a.on_voice_event(voice_event(11, rally_voice::EventKind::Transcript("wrong place".into())));
    assert!(a.editor.is_empty());
    let toast = a.toast.clone().unwrap();
    assert_eq!(toast.variant.as_str(), "warning");
    assert!(toast.message.contains("conversation changed"), "{}", toast.message);
}

#[test]
fn transcript_is_discarded_after_switching_away_and_back() {
    let mut a = app();
    let id = session(&mut a);
    a.voice.auto_send = false;
    a.begin_voice_for_test(12);
    a.navigate(Route::Home);
    let back = a.session_route(id);
    a.navigate(back);
    a.on_voice_event(voice_event(12, rally_voice::EventKind::Transcript("too late".into())));
    assert!(a.editor.is_empty());
    assert!(toast_message(&a).is_some_and(|m| m.contains("discarded")), "{:?}", a.toast);
}

#[test]
fn transcript_is_discarded_when_the_tab_changes() {
    let mut a = app();
    let id = session(&mut a);
    a.voice.auto_send = false;
    a.begin_voice_for_test(13);
    let host = a.host.clone();
    a.tabs.push(Tab::new(host, id));
    a.on_voice_event(voice_event(13, rally_voice::EventKind::Transcript("other tab".into())));
    assert!(a.editor.is_empty());
    assert!(toast_message(&a).is_some_and(|m| m.contains("conversation changed")), "{:?}", a.toast);
}

#[test]
fn transcript_is_discarded_when_the_location_changes() {
    let mut a = app();
    let id = session(&mut a);
    a.voice.auto_send = false;
    a.begin_voice_for_test(14);
    a.store.sessions.get_mut(&id).unwrap().location.directory = "/work/elsewhere".into();
    a.on_voice_event(voice_event(14, rally_voice::EventKind::Transcript("other dir".into())));
    assert!(a.editor.is_empty());
    assert!(toast_message(&a).is_some_and(|m| m.contains("conversation changed")), "{:?}", a.toast);
}

#[test]
fn transcript_is_discarded_after_type_then_undo() {
    let mut a = app();
    a.voice.auto_send = false;
    a.begin_voice_for_test(15);
    a.editor.insert("typed");
    a.editor.undo();
    assert!(a.editor.is_empty());
    a.on_voice_event(voice_event(15, rally_voice::EventKind::Transcript("hello".into())));
    assert!(a.editor.is_empty());
    assert!(toast_message(&a).is_some_and(|m| m.contains("draft changed")), "{:?}", a.toast);
}

#[test]
fn auto_send_submits_only_the_untouched_same_origin_draft() {
    let mut a = app();
    let _ = session(&mut a);
    a.voice.auto_send = true;
    a.begin_voice_for_test(16);
    a.run_command("voice.dictate", None);
    a.on_voice_event(voice_event(16, rally_voice::EventKind::Transcribing));
    a.on_voice_event(voice_event(16, rally_voice::EventKind::Transcript("send me".into())));
    assert!(a.editor.is_empty(), "the submitted prompt was consumed");
    assert!(!a.busy.is_empty(), "the turn began");
}

#[test]
fn a_mismatched_transcript_is_not_inserted_or_submitted() {
    let mut a = app();
    let _ = session(&mut a);
    a.voice.auto_send = true;
    a.begin_voice_for_test(17);
    a.navigate(Route::Home);
    a.on_voice_event(voice_event(17, rally_voice::EventKind::Transcript("nope".into())));
    assert!(a.editor.is_empty());
    assert!(a.busy.is_empty());
}

#[test]
fn a_cancelled_recording_never_inserts_or_submits() {
    let mut a = app();
    let _ = session(&mut a);
    a.voice.auto_send = true;
    a.begin_voice_for_test(18);
    a.on_key(Stroke::key("escape"));
    a.on_voice_event(voice_event(18, rally_voice::EventKind::Transcript("nope".into())));
    assert!(a.editor.is_empty());
    assert!(a.busy.is_empty());
}
