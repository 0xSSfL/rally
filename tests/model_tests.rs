//! Model catalog + picker tests (ported from RallyCode's model system).

use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use rally::app::{App, Mode};
use rally::catalog::{self, ModelInfo};
use rally::config::Rally;
use rally::models::{
    ApiState, Session, SessionKind, SessionRuntime, SessionSpec, SessionStatus,
};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("rally-model-test-{name}-{n}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}
fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

#[test]
fn catalog_starts_with_default_choice() {
    let models = catalog::models_for("codex");
    assert_eq!(models[0], ModelInfo::default_choice("codex"));
    assert!(models.len() > 1, "expected static codex models");
}

/// Live smoke test: needs `opencode` on PATH. Run with
/// `cargo test --test model_tests real_opencode -- --ignored --nocapture`.
#[test]
#[ignore]
fn real_opencode_catalog() {
    let models = catalog::models_for("opencode");
    println!("{} models", models.len());
    assert!(models.len() > 1);
    assert!(models.iter().any(|m| m.id.starts_with("opencode/")));
}

#[test]
fn model_roundtrips_through_config() {
    let dir = temp_dir("roundtrip");
    fs::write(
        dir.join("rally.json"),
        r#"{"version":1,"sessions":[{"id":"s1","name":"Codex","type":"cli","provider_id":"codex","machine_id":"local","model":"codex/gpt-5","created_at":1}]}"#,
    )
    .unwrap();
    let rally = Rally::load_at(&dir).unwrap();
    assert_eq!(rally.sessions[0].model.as_deref(), Some("codex/gpt-5"));
}

#[test]
fn ctrl_p_picker_changes_the_focused_chat_model() {
    let dir = temp_dir("picker");
    fs::write(dir.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    fs::write(
        dir.join("providers.json"),
        r#"{"providers":[{"id":"fakeapi","name":"Fake API","type":"api","api":{"base_url":"https://api.example.invalid/v1","api_key_env":"MISSING","model":"m"}}]}"#,
    )
    .unwrap();
    let mut app = App::new_at(&dir).unwrap();
    app.sessions.push(Session {
        spec: SessionSpec {
            id: "fake-api".into(),
            name: "Fake API".into(),
            kind: SessionKind::Api,
            provider_id: "codex".into(),
            machine_id: "local".into(),
            cwd: None,
            model: None,
            connect_task: None,
            created_at: 0,
        },
        status: SessionStatus::Idle,
        runtime: SessionRuntime::Api(ApiState {
            log: vec![],
            reply: String::new(),
            rx: None,
        }),
    });
    app.focus = Some(0);

    app.handle_key(ctrl('p'));
    assert!(matches!(app.mode, Mode::ModelPicker(_)));
    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Enter));

    assert!(app.sessions[0].spec.model.is_some());
    assert_ne!(app.sessions[0].spec.model.as_deref(), Some("default"));
    let saved = fs::read_to_string(dir.join("rally.json")).unwrap();
    assert!(saved.contains("\"model\""), "model not persisted: {saved}");
}

#[test]
fn model_picker_renders_in_the_tui() {
    let dir = temp_dir("render");
    fs::write(dir.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    let mut app = App::new_at(&dir).unwrap();
    // No focused chat: nothing opens. Attach a fake session instead of
    // spawning a real CLI in a test.
    app.sessions.push(Session {
        spec: SessionSpec {
            id: "fake".into(),
            name: "Fake".into(),
            kind: SessionKind::Api,
            provider_id: "codex".into(),
            machine_id: "local".into(),
            cwd: None,
            model: None,
            connect_task: None,
            created_at: 0,
        },
        status: SessionStatus::Idle,
        runtime: SessionRuntime::Api(ApiState {
            log: vec![],
            reply: String::new(),
            rx: None,
        }),
    });
    app.focus = Some(0);
    app.handle_key(ctrl('p'));
    assert!(matches!(app.mode, Mode::ModelPicker(_)));

    let backend = TestBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| rally::ui::draw(f, &app)).unwrap();
    let buf = terminal.backend().buffer();
    let text: String = (0..buf.area.height)
        .flat_map(|y| {
            (0..buf.area.width).map(move |x| buf[(x, y)].symbol().to_string())
        })
        .collect();
    assert!(text.contains("model"), "picker title missing");
    assert!(text.contains("Default"), "default model row missing");
}
