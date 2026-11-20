//! Chats panel tests: auto-detection of opencode chats, dedupe, switching.

use rally::app::App;
use rally::models::{SessionKind, SessionStatus};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("rally-chats-test-{name}-{n}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn detect_chats_is_idempotent_and_registers_chats() {
    let dir = temp_dir("detect");
    fs::write(dir.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    let mut app = App::new_at(&dir).unwrap();
    app.detect_chats();
    let n = app.sessions.len();
    app.detect_chats();
    assert_eq!(app.sessions.len(), n, "duplicate chats detected");
    assert_eq!(app.sessions.iter().filter(|s| s.spec.kind == SessionKind::Chat).count(), n);
    for s in &app.sessions {
        if s.spec.kind == SessionKind::Chat {
            assert_eq!(s.spec.provider_id, "opencode");
        }
    }
    // rally.json also tracks them, so restarts keep them (when there are any).
    if !app.sessions.is_empty() {
        let saved = fs::read_to_string(dir.join("rally.json")).unwrap();
        assert!(saved.contains("ses_"), "detected chats not persisted: {saved}");
    }
}

#[test]
fn sorted_newest_first_by_created_at() {
    let dir = temp_dir("sort");
    fs::write(dir.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    let mut app = App::new_at(&dir).unwrap();
    // Feed in a fake chat spec through the detection path.
    app.sessions.push(rally::models::Session {
        spec: rally::models::SessionSpec {
            id: "ses_b".into(),
            name: "b".into(),
            kind: SessionKind::Chat,
            provider_id: "opencode".into(),
            machine_id: "local".into(),
            cwd: None,
            model: None,
            created_at: 1,
        },
        status: SessionStatus::Idle,
        runtime: rally::models::SessionRuntime::Chat(Default::default()),
    });
    app.detect_chats();
    let chats: Vec<_> = app.sessions.iter().filter(|s| s.spec.kind == SessionKind::Chat).collect();
    assert!(!chats.is_empty());
    let times: Vec<_> = chats.iter().map(|s| s.spec.created_at).collect();
    let mut sorted = times.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(times, sorted, "sessions not sorted newest first: {times:?}");
}
