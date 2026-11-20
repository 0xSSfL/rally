//! Left panel layout and click routing.

use std::sync::Arc;

use chrono::Utc;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui::Terminal;
use rally_tui::components::{panel_layout, Prompt, SessionView, SidebarRow};
use rally_tui::context::{
    AppContext, EnvironmentContext, Machine, Session, SessionContext, SidebarMode,
};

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
fn panel_layout_uses_left_column_when_visible() {
    let (panel, main) = panel_layout(Rect::new(0, 0, 100, 30), true);
    assert_eq!(panel.x, 0);
    assert_eq!(panel.width, 42);
    assert_eq!(main.x, 42);
    assert_eq!(main.width, 58);
}

#[test]
fn panel_toggle_restores_full_width() {
    let (_, main) = panel_layout(Rect::new(0, 0, 100, 30), false);
    assert_eq!(main.x, 0);
    assert_eq!(main.width, 100);
}

#[test]
fn click_environment_row_returns_environment_kind() {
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
        sessions.sessions.insert("s1".into(), sample_session("s1", "Chat"));
    }
    *ctx.sidebar_mode.write() = SidebarMode::Show;

    let ctx2 = ctx.clone();
    let mut view = SessionView::new(ctx.clone(), "s1".into());
    let prompt = Prompt::new(ctx2);
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|f| view.render(f, Rect::new(0, 0, 100, 30), &prompt))
        .unwrap();

    let kind = view.sidebar_row_at(3, 2);
    assert!(
        matches!(kind, Some(SidebarRow::Environment(_))),
        "expected env row: {kind:?}"
    );
}
