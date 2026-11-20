//! Login flow: environment picker → provider picker → filtered chats.

use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use rally::app::{App, Mode, StartupStep};
use rally::environment::MachineStatus;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn dir(name: &str) -> PathBuf {
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!("rally-startup-{name}-{n}"));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}
fn key(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

#[test]
fn login_flow_selects_environment_then_provider_and_filters_chats() {
    let d = dir("flow");
    fs::write(d.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    let mut app = App::new_at(&d).unwrap();

    // Seed a fake environment check (no real ssh/network in the test).
    app.startup.machines = vec![
        MachineStatus {
            machine_id: "scraping".into(),
            name: "scraping".into(),
            available: true,
            providers: vec!["opencode".into(), "codex".into()],
        },
        MachineStatus {
            machine_id: "vocallremote-dev".into(),
            name: "vocallremote-dev".into(),
            available: false,
            providers: vec![],
        },
    ];
    app.startup.env_index = 0;
    app.startup.step = StartupStep::Environment;
    app.mode = Mode::Startup;

    // Enter: connect to scraping → provider step.
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.startup.step, StartupStep::Provider);
    assert_eq!(app.active_machine.as_deref(), Some("scraping"));
    assert_eq!(app.startup.providers, vec!["opencode", "codex"]);

    // Down to codex, Enter: provider chosen, back to Normal.
    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.active_provider.as_deref(), Some("codex"));
    assert_eq!(app.startup.step, StartupStep::Done);
}

#[test]
fn provider_filter_hides_other_providers_chats() {
    let d = dir("filter");
    fs::write(d.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    let mut app = App::new_at(&d).unwrap();
    // Add two sessions via the create path with different providers.
    let opencode = app.rally.providers.iter().position(|p| p.id == "opencode").unwrap();
    let _ = app.create_session(0, opencode, None);
    let codex = app.rally.providers.iter().position(|p| p.id == "codex").unwrap();
    let _ = app.create_session(0, codex, None);

    app.active_provider = Some("codex".into());
    let visible = app.visible_indices();
    assert_eq!(visible.len(), 1);
    assert_eq!(app.sessions[visible[0]].spec.provider_id, "codex");
}

#[test]
fn vim_jk_navigate_the_login_pickers() {
    let d = dir("vim");
    fs::write(d.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    let mut app = App::new_at(&d).unwrap();
    app.startup.machines = vec![
        MachineStatus { machine_id: "a".into(), name: "a".into(), available: true, providers: vec!["opencode".into(), "codex".into()] },
        MachineStatus { machine_id: "b".into(), name: "b".into(), available: true, providers: vec![] },
    ];
    app.startup.step = StartupStep::Environment;
    app.mode = Mode::Startup;

    // j moves down the environment list, k back up.
    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(app.startup.env_index, 1);
    app.handle_key(key(KeyCode::Char('k')));
    assert_eq!(app.startup.env_index, 0);

    // Enter → provider step; j/k move there too.
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.startup.step, StartupStep::Provider);
    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(app.startup.provider_index, 1);
}

#[test]
fn login_screen_renders_logo_and_environments() {
    let d = dir("render");
    fs::write(d.join("rally.json"), r#"{"version":1,"sessions":[]}"#).unwrap();
    let mut app = App::new_at(&d).unwrap();
    app.startup.machines = vec![MachineStatus {
        machine_id: "local".into(),
        name: "Local".into(),
        available: true,
        providers: vec!["opencode".into()],
    }];
    app.startup.step = StartupStep::Environment;
    app.mode = Mode::Startup;

    let backend = TestBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| rally::ui::draw(f, &app)).unwrap();
    let buf = terminal.backend().buffer();
    let text: String = (0..buf.area.height)
        .flat_map(|y| (0..buf.area.width).map(move |x| buf[(x, y)].symbol().to_string()))
        .collect();
    assert!(text.contains("/ _|"), "logo missing from login screen: {text:?}");
    assert!(text.contains("select environment"), "env picker missing");
}
