//! Sidebar shows only the current environment, plus sessions.

use std::sync::Arc;

use chrono::Utc;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::Terminal;
use rally_tui::components::{Sidebar, SidebarState};
use rally_tui::context::{AppContext, EnvironmentContext, Machine, Session, SessionContext};

fn sample_session(id: &str, title: &str) -> Session {
    Session {
        id: id.to_string(),
        title: title.to_string(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
        parent_id: None,
        share: None,
    }
}

#[test]
fn sidebar_shows_only_current_environment() {
    let ctx = Arc::new(AppContext::new());
    {
        let mut env = ctx.environments.write();
        *env = EnvironmentContext {
            machines: vec![
                Machine { id: "local".into(), name: "Local".into(), ssh_host: None },
                Machine { id: "scrap".into(), name: "scrap".into(), ssh_host: Some("scrap".into()) },
            ],
            active: Some("local".into()),
        };
    }
    {
        let mut sessions = ctx.session.write();
        *sessions = SessionContext::new();
        sessions.sessions.insert("s1".into(), sample_session("s1", "Fix auth bug"));
        sessions.sessions.insert("s2".into(), sample_session("s2", "Refactor API"));
    }

    let backend = TestBackend::new(48, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut state = SidebarState::default();
    terminal
        .draw(|f| {
            let sidebar = Sidebar::new(ctx.clone(), "s1".into());
            sidebar.render(f, Rect::new(0, 0, 48, 30), &mut state, false);
        })
        .unwrap();

    let buf = terminal.backend().buffer();
    let text: String = (0..buf.area.height)
        .flat_map(|y| (0..buf.area.width).map(move |x| Buffer::get(buf, x, y).symbol().to_string()))
        .collect::<Vec<_>>()
        .join("");
    assert!(text.contains("Environment"), "current environment section missing: {text:?}");
    assert!(!text.contains("Environments"), "full environment list should not be shown: {text:?}");
    assert!(text.contains("Local"), "active machine missing: {text:?}");
    assert!(!text.contains("scrap"), "inactive machine should not be listed: {text:?}");
    assert!(text.contains("Sessions"), "sessions section missing: {text:?}");
    assert!(text.contains("Fix auth bug"), "session title missing: {text:?}");
    assert!(text.contains("Refactor API"), "second session missing: {text:?}");
}
