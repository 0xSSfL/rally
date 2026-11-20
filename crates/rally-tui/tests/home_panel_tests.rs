//! Home screen shows the persistent left panel.

use std::sync::Arc;

use chrono::Utc;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui::Terminal;
use rally_tui::components::{HomeView, Prompt};
use rally_tui::context::{
    AppContext, EnvironmentContext, Machine, Session, SessionContext, SidebarMode,
};

#[test]
fn home_renders_environment_and_session_panel() {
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
        sessions.sessions.insert(
            "s1".into(),
            Session {
                id: "s1".into(),
                title: "First chat".into(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
                parent_id: None,
                share: None,
            },
        );
    }
    *ctx.sidebar_mode.write() = SidebarMode::Show;
    *ctx.show_sidebar.write() = true;

    let prompt = Prompt::new(ctx.clone());
    let home = HomeView::new(ctx);
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|f| home.render_with_prompt(f, Rect::new(0, 0, 100, 30), &prompt))
        .unwrap();

    let buf = terminal.backend().buffer();
    let text: String = (0..buf.area.height)
        .flat_map(|y| {
            (0..buf.area.width)
                .map(move |x| ratatui::buffer::Buffer::get(buf, x, y).symbol().to_string())
        })
        .collect::<Vec<_>>()
        .join("");
    assert!(text.contains("Environments"), "home panel missing: {text:?}");
    assert!(text.contains("Local"), "home env missing: {text:?}");
    assert!(text.contains("Sessions"), "home sessions missing: {text:?}");
    assert!(text.contains("First chat"), "home session row missing: {text:?}");
}
