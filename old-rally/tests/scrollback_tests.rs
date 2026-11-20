//! Scrollback tests: clamp math + pgup/pgdn navigation in CLI panes.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rally::app::{clamp_scrollback, App};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rally-test-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn setup_app_with_test_provider() -> (App, PathBuf) {
    let dir = temp_dir("app-scrollback");
    fs::write(dir.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    fs::write(
        dir.join("providers.json"),
        r#"{"providers":[{"id":"testsh","name":"TestSh","type":"cli","command":["sh","-c","for i in $(seq 1 120); do echo line-$i; done; sleep 2"]}]}"#,
    )
    .unwrap();
    let app = App::new_at(&dir).unwrap();
    (app, dir)
}

#[test]
fn clamp_scrollback_stays_in_range() {
    assert_eq!(clamp_scrollback(0, 10, 50), 10);
    assert_eq!(clamp_scrollback(0, -10, 50), 0);
    assert_eq!(clamp_scrollback(45, 10, 50), 50);
    assert_eq!(clamp_scrollback(5, -10, 50), 0);
}

#[test]
fn pageup_scrolls_and_typing_returns_to_live() {
    let (mut app, dir) = setup_app_with_test_provider();
    let provider_idx = app
        .rally
        .providers
        .iter()
        .position(|p| p.id == "testsh")
        .unwrap();
    let idx = app.create_session(0, provider_idx, None);
    std::thread::sleep(Duration::from_millis(800));
    app.update().unwrap();

    let scrollback_len = app.sessions[idx]
        .runtime_cli()
        .and_then(|cs| cs.screen.as_ref())
        .map(|p| p.lock().unwrap().screen().scrollback_len())
        .unwrap_or(0);
    assert!(scrollback_len > 0, "expected overflow into scrollback");
    let live = app.sessions[idx].runtime_cli().unwrap().scrollback;
    assert_eq!(live, 0);

    // PageUp: scroll one page into the scrollback.
    app.handle_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    let scrolled = app.sessions[idx].runtime_cli().unwrap().scrollback;
    assert!(scrolled > 0, "PageUp should scroll");

    // Typing returns to the live view.
    app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
    let live = app.sessions[idx].runtime_cli().unwrap().scrollback;
    assert_eq!(live, 0, "typing should reset to live view");

    app.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
