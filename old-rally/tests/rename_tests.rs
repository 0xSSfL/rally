//! Rename tests: ctrl+r prefills, enter commits, esc and empty cancel.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rally::app::{App, Mode};
use rally::config::Rally;
use rally::models::{
    ApiState, Session, SessionKind, SessionRuntime, SessionSpec, SessionStatus,
};
use std::fs;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rally-test-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn setup_app(name: &str) -> (App, PathBuf) {
    let dir = temp_dir(name);
    fs::write(dir.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    fs::write(
        dir.join("providers.json"),
        r#"{"providers":[{"id":"fakeapi","name":"Fake API","type":"api","api":{"base_url":"https://api.example.invalid/v1","api_key_env":"MISSING","model":"m"}}]}"#,
    )
    .unwrap();
    let mut app = App::new_at(&dir).unwrap();
    app.sessions.retain(|s| s.spec.kind != rally::models::SessionKind::Chat);
    app.sessions.push(Session {
        spec: SessionSpec {
            id: "fake-api".into(),
            name: "Fake API".into(),
            kind: SessionKind::Api,
            provider_id: "fakeapi".into(),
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
    (app, dir)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

#[test]
fn ctrl_r_prefills_and_enter_renames() {
    let (mut app, dir) = setup_app("rename-prefill");
    app.handle_key(ctrl('r'));
    match &app.mode {
        Mode::Rename(r) => {
            assert_eq!(r.index, 0);
            assert_eq!(r.buffer, "Fake API");
        }
        _ => panic!("expected rename mode"),
    }

    for c in "Two".chars() {
        app.handle_key(key(KeyCode::Char(c)));
    }
    app.handle_key(key(KeyCode::Backspace));
    app.handle_key(key(KeyCode::Enter));

    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.sessions[0].spec.name, "Fake APITw");
    let reloaded = Rally::load_at(&dir).unwrap();
    assert_eq!(reloaded.sessions[0].name, "Fake APITw");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn esc_cancels_rename() {
    let (mut app, dir) = setup_app("rename-esc");
    app.handle_key(ctrl('r'));
    app.handle_key(key(KeyCode::Char('x')));
    match &app.mode {
        Mode::Rename(r) => assert_eq!(r.buffer, "Fake APIx"),
        _ => panic!("expected rename mode"),
    }

    app.handle_key(key(KeyCode::Esc));

    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.sessions[0].spec.name, "Fake API");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn empty_name_is_rejected() {
    let (mut app, dir) = setup_app("rename-empty");
    app.handle_key(ctrl('r'));
    for _ in 0.."Fake API".chars().count() {
        app.handle_key(key(KeyCode::Backspace));
    }
    match &app.mode {
        Mode::Rename(r) => assert!(r.buffer.is_empty()),
        _ => panic!("expected rename mode"),
    }

    app.handle_key(key(KeyCode::Enter));

    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.sessions[0].spec.name, "Fake API");
    let _ = fs::remove_dir_all(&dir);
}
