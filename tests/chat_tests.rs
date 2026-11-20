//! Chat turn tests: one message starts a turn that streams and completes.

use rally::app::App;
use rally::models::{ChatMsg, SessionRuntime, SessionStatus};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("rally-chat-test-{name}-{n}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn chat_turn_streams_and_completes() {
    let dir = temp_dir("turn");
    fs::write(dir.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    let mut app = App::new_at(&dir).unwrap();
    let idx = app.create_session(0, 0, None);
    app.sessions[idx].runtime = SessionRuntime::Chat(Default::default());

    // Give the chat a transcript + session id like a real one.
    {
        let sid = app.sessions[idx].spec.id.clone();
        let c = app.sessions[idx].chat_mut().unwrap();
        c.session_id = sid;
        c.messages.push(ChatMsg::User("Hello, reply in one word.".into()));
    }

    app.send_chat_message(idx, "Hello, reply in one word.".into());
    assert!(app.sessions[idx].is_chat());
    assert!(app.sessions[idx].chat().unwrap().busy);
    assert!(matches!(app.sessions[idx].status, SessionStatus::Running));

    // Wait for the turn to finish (bounded).
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        app.update().unwrap();
        if !app.sessions[idx].chat().unwrap().busy {
            break;
        }
        if Instant::now() > deadline {
            panic!("turn did not complete");
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    let c = app.sessions[idx].chat().unwrap();
    // The turn ran: we have the user message plus the agent's reply or
    // error, and the busy flag is cleared.
    assert!(!c.busy);
    assert!(c.messages.len() >= 2, "no reply recorded: {:?}", c.messages);
}
