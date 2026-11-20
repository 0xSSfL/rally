//! Spawn a real shell through portable-pty and read its screen via vt100.

use rally::models::{Machine, Provider, ProviderKind, SessionKind, SessionSpec};
use rally::pty_session::spawn_cli_session;
use std::time::{Duration, Instant};

fn sh_provider() -> Provider {
    Provider {
        id: "testsh".to_string(),
        name: "TestSh".to_string(),
        kind: ProviderKind::Cli,
        command: Some(vec![
            "sh".to_string(),
            "-c".to_string(),
            "echo rally-ok; sleep 0.3".to_string(),
        ]),
        env: vec![],
        api: None,
    }
}

fn spec() -> SessionSpec {
    SessionSpec {
        id: "testsh-1".to_string(),
        name: "TestSh".to_string(),
        kind: SessionKind::Cli,
        provider_id: "testsh".to_string(),
        machine_id: "local".to_string(),
        cwd: None,
        model: None,
        connect_task: None,
        created_at: 0,
    }
}

fn local_machine() -> Machine {
    Machine {
        id: "local".to_string(),
        name: "Local".to_string(),
        ssh: None,
    }
}

fn screen_contains(cs: &rally::models::CliState, needle: &str) -> Option<String> {
    let screen = cs.screen.as_ref()?;
    let text = screen.lock().unwrap().screen().contents();
    if text.contains(needle) {
        Some(text)
    } else {
        None
    }
}

#[test]
fn spawns_session_and_reads_screen() {
    let cs = spawn_cli_session(&spec(), &sh_provider(), &local_machine()).unwrap();
    let mut seen = None;
    for _ in 0..100 {
        if let Some(text) = screen_contains(&cs, "rally-ok") {
            seen = Some(text);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let text = seen.expect("screen should contain rally-ok");
    assert!(text.contains("rally-ok"));
}

#[test]
fn waits_for_exit_and_reports_status() {
    let mut cs = spawn_cli_session(&spec(), &sh_provider(), &local_machine()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(child) = cs.child.as_mut() {
            if let Ok(Some(status)) = child.try_wait() {
                assert!(status.success(), "expected clean exit, got {status:?}");
                break;
            }
        }
        assert!(Instant::now() < deadline, "child did not exit in time");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn spawn_fails_for_missing_command() {
    let provider = Provider {
        command: Some(vec!["definitely-not-a-real-binary-xyz".to_string()]),
        ..sh_provider()
    };
    let result = spawn_cli_session(&spec(), &provider, &local_machine());
    assert!(result.is_err());
}
