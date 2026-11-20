//! Rendering regression tests: errors and hints must fit the TUI.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::Terminal;

use rally::app::App;
use rally::models::SessionStatus;
use rally::ui::draw;

const SIDEBAR: usize = 30;

fn temp_dir(name: &str) -> PathBuf {
    let n = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("rally-ui-test-{name}-{n}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn app_with_provider(command: &str) -> (App, PathBuf) {
    let dir = temp_dir(command);
    fs::write(dir.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    fs::write(
        dir.join("providers.json"),
        format!(
            r#"{{"providers":[{{"id":"p","name":"P","type":"cli","command":["{command}"]}}]}}"#
        ),
    )
    .unwrap();
    let app = App::new_at(&dir).unwrap();
    (app, dir)
}

fn rows(app: &App, width: u16, height: u16) -> Vec<String> {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, app)).unwrap();
    let buf: &Buffer = terminal.backend().buffer();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect()
}

fn main_text(rows: &[String]) -> String {
    // Skip the status bar (last row) and read inside the pane's borders.
    rows[..rows.len() - 1]
        .iter()
        .map(|r| {
            let inner: String = r.chars().skip(SIDEBAR + 1).collect();
            inner.trim_end_matches('│').to_string()
        })
        .filter(|r| !r.contains('─'))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn spawn_failure_does_not_dump_path() {
    let (mut app, _dir) = app_with_provider("definitely-not-a-real-command-xyz");
    let provider = app.rally.providers.iter().position(|p| p.id == "p").unwrap();
    let idx = app.create_session(0, provider, None);
    let msg = match &app.sessions[idx].status {
        SessionStatus::Failed(m) => m.clone(),
        other => panic!("expected Failed, got {other:?}"),
    };
    assert!(!msg.contains("/home/"), "PATH leaked into error: {msg}");
    assert!(
        !msg.contains("No viable candidates"),
        "raw portable-pty error leaked: {msg}"
    );
    assert!(msg.len() <= 120, "error too long: {msg}");
}

#[test]
fn long_error_renders_as_one_short_line() {
    let (mut app, _dir) = app_with_provider("definitely-not-a-real-command-xyz");
    let provider = app.rally.providers.iter().position(|p| p.id == "p").unwrap();
    let idx = app.create_session(0, provider, None);
    if let SessionStatus::Failed(m) = &mut app.sessions[idx].status {
        *m = "a very long error message ".repeat(20);
    }
    let rendered = main_text(&rows(&app, 100, 20));
    let non_empty: Vec<&str> = rendered
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .collect();
    assert!(
        non_empty.len() <= 2,
        "error wrapped across {} lines: {non_empty:?}",
        non_empty.len()
    );
    assert!(non_empty[0].len() <= 80, "error line too long: {:?}", non_empty[0]);
}

#[test]
fn sidebar_hint_does_not_wrap_mid_word() {
    let (mut app, _dir) = app_with_provider("definitely-not-a-real-command-xyz");
    let provider = app.rally.providers.iter().position(|p| p.id == "p").unwrap();
    let idx = app.create_session(0, provider, None);
    // Keep only this session: chat detection on this machine can add many
    // real chats, which would push the hints off a 20-row test terminal.
    let session = app.sessions.swap_remove(idx);
    app.sessions = vec![session];
    app.focus = Some(0);
    if let SessionStatus::Failed(m) = &mut app.sessions[0].status {
        *m = "short error".to_string();
    }
    let rows = rows(&app, 100, 20);
    let i = rows
        .iter()
        .position(|r| r.contains("ctrl+n new"))
        .expect("hint row missing");
    let sidebar = |row: &str| row.chars().take(SIDEBAR).collect::<String>();
    assert_eq!(sidebar(&rows[i]).trim_end(), "ctrl+n new · ctrl+r rename");
    assert_eq!(sidebar(&rows[i + 1]).trim_end(), "ctrl+shift+c connect · ctrl+s");
    assert_eq!(sidebar(&rows[i + 2]).trim_end(), "ctrl+j/k next · ctrl+q");
}
