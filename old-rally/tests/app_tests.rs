//! App-level tests: create/close sessions in a temp rally dir.

use rally::app::App;
use rally::models::{SessionKind, SessionStatus};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rally-test-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn setup_app_with_test_provider() -> (App, PathBuf) {
    let dir = temp_dir("app-sessions");
    fs::write(
        dir.join("rally.json"),
        r#"{"version":1,"sessions":[]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("providers.json"),
        r#"{"providers":[{"id":"testsh","name":"TestSh","type":"cli","command":["sh","-c","echo rally-from-app; sleep 0.2"]}]}"#,
    )
    .unwrap();
    let app = App::new_at(&dir).unwrap();
    (app, dir)
}

#[test]
fn create_close_sessions() {
    let (mut app, dir) = setup_app_with_test_provider();
    app.sessions.retain(|s| s.spec.kind != SessionKind::Chat);
    assert!(app.sessions.is_empty());

    let provider_idx = app
        .rally
        .providers
        .iter()
        .position(|p| p.id == "testsh")
        .unwrap();
    let idx = app.create_session(0, provider_idx, None);
    assert_eq!(app.sessions.len(), 1);
    assert_eq!(app.sessions[idx].spec.provider_id, "testsh");
    assert_eq!(app.focus, Some(idx));

    // The shell should print something we can see on the screen.
    std::thread::sleep(Duration::from_millis(300));
    app.update().unwrap();
    let screen = app.sessions[idx]
        .runtime_cli()
        .and_then(|cs| cs.screen.as_ref())
        .map(|p| p.lock().unwrap().screen().contents());
    let screen = screen.expect("cli state present");
    assert!(screen.contains("rally-from-app"));

    // Close it.
    app.close_session(idx);
    assert!(app.sessions.is_empty());

    // rally.json persisted the empty list.
    let reloaded = rally::config::Rally::load_at(&dir).unwrap();
    assert!(reloaded.sessions.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn status_becomes_idle_after_clean_exit() {
    let (mut app, dir) = setup_app_with_test_provider();
    let provider_idx = app
        .rally
        .providers
        .iter()
        .position(|p| p.id == "testsh")
        .unwrap();
    let idx = app.create_session(0, provider_idx, None);
    std::thread::sleep(Duration::from_millis(600));
    app.update().unwrap();
    assert_eq!(app.sessions[idx].status, SessionStatus::Idle);
    app.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn enter_goes_to_cli_pane_and_api_composer() {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use rally::models::{
        ApiMsg, ApiState, Session, SessionKind, SessionRuntime, SessionSpec, SessionStatus,
    };

    let dir = temp_dir("app-key-routing");
    fs::write(dir.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    fs::write(
        dir.join("providers.json"),
        r#"{"providers":[
            {"id":"testsh","name":"TestSh","type":"cli","command":["sh","-c","echo rally-from-app; sleep 0.2"]},
            {"id":"fakeapi","name":"Fake API","type":"api","api":{"base_url":"https://api.example.invalid/v1","api_key_env":"FAKE_API_TEST_KEY_MISSING","model":"m"}}
        ]}"#,
    )
    .unwrap();
    let mut app = App::new_at(&dir).unwrap();

    let provider_idx = app
        .rally
        .providers
        .iter()
        .position(|p| p.id == "testsh")
        .unwrap();
    let _cli_idx = app.create_session(0, provider_idx, None);

    // Manually attach a fake API session to exercise the composer path.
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

    // Focus the API session: typing accumulates in the composer, Enter sends it.
    app.focus = Some(app.sessions.len() - 1);
    app.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
    assert_eq!(app.composer, "h");
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.composer, "");
    let api_session = app.sessions.last().unwrap();
    assert!(matches!(api_session.runtime_api().unwrap().log[0], ApiMsg::User(_)));
    assert_eq!(api_session.spec.provider_id, "fakeapi");

    // Enter on the CLI session: routed to the pane writer (no panic).
    app.focus = Some(0);
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    app.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sessions_load_from_rally_json_on_startup() {
    let dir = temp_dir("app-load");
    fs::write(
        dir.join("rally.json"),
        r#"{"version":1,"sessions":[{"id":"sabc","name":"Named","type":"cli","provider_id":"missing","machine_id":"local","cwd":"/tmp","created_at":1}]}"#,
    )
    .unwrap();
    let mut app = App::new_at(&dir).unwrap();
    app.sessions.retain(|s| s.spec.kind != SessionKind::Chat);
    assert_eq!(app.sessions.len(), 1);
    assert_eq!(app.sessions[0].spec.name, "Named");
    assert_eq!(app.focus, Some(0));
    let _ = fs::remove_dir_all(&dir);
}
