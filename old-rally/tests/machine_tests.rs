//! Machine switcher: ctrl+s filters sessions/chats to one server.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rally::app::{App, Mode};
use rally::models::{
    ChatState, Session, SessionKind, SessionRuntime, SessionSpec, SessionStatus,
};
use std::fs;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rally-machine-test-{name}"));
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

fn chat_session(id: &str, name: &str, machine: &str) -> Session {
    Session {
        spec: SessionSpec {
            id: id.into(),
            name: name.into(),
            kind: SessionKind::Chat,
            provider_id: "opencode".into(),
            machine_id: machine.into(),
            cwd: None,
            model: None,
            connect_task: None,
            created_at: 0,
        },
        status: SessionStatus::Idle,
        runtime: SessionRuntime::Chat(ChatState::default()),
    }
}

fn setup() -> (App, PathBuf) {
    let dir = temp_dir("switch");
    fs::write(dir.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    fs::write(dir.join("providers.json"), r#"{"providers":[]}"#).unwrap();
    let mut app = App::new_at(&dir).unwrap();
    // Deterministic machines and sessions (no real chat detection).
    app.rally.machines = vec![
        rally::models::Machine {
            id: "local".into(),
            name: "Local".into(),
            ssh: None,
        },
        rally::models::Machine {
            id: "remote".into(),
            name: "Remote".into(),
            ssh: Some(rally::models::SshTarget {
                host: "example.invalid".into(),
                port: 22,
                user: None,
                identity: None,
            }),
        },
    ];
    app.sessions = vec![
        chat_session("ses_local", "Local chat", "local"),
        chat_session("ses_remote", "Remote chat", "remote"),
    ];
    app.focus = Some(0);
    (app, dir)
}

#[test]
fn ctrl_s_opens_picker_and_filters_to_one_machine() {
    let (mut app, dir) = setup();
    assert_eq!(app.visible_indices().len(), 2);

    app.handle_key(ctrl('s'));
    let Mode::MachinePicker(p) = &app.mode else {
        panic!("expected machine picker");
    };
    assert_eq!(p.index, 0, "starts on All servers");

    // Down to "local", Enter to select.
    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.active_machine.as_deref(), Some("local"));
    assert_eq!(app.visible_indices(), vec![0]);
    assert_eq!(app.focus, Some(0));
    assert_eq!(app.focused_session().unwrap().spec.name, "Local chat");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tab_cycles_only_visible_sessions_and_all_restores() {
    let (mut app, dir) = setup();
    app.active_machine = Some("remote".into());
    app.focus = app.visible_indices().first().copied();
    assert_eq!(app.focus, Some(1));

    app.handle_key(key(KeyCode::Tab));
    assert_eq!(app.focus, Some(1), "only one visible session, stays put");

    // Back to all servers (picker starts on the current server, so go up).
    app.handle_key(ctrl('s'));
    app.handle_key(key(KeyCode::Up));
    app.handle_key(key(KeyCode::Up));
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.active_machine, None);
    assert_eq!(app.visible_indices().len(), 2);

    app.handle_key(key(KeyCode::Tab));
    assert_eq!(app.focus, Some(1), "tab from session 0 -> 1");
    app.handle_key(key(KeyCode::Tab));
    assert_eq!(app.focus, Some(0), "wraps back to 0");

    let _ = fs::remove_dir_all(&dir);
}
