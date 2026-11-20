//! The terminal event loop: draw, poll, update.

use anyhow::Result;
use ratatui::crossterm::event::{self, Event};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, size, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io::stdout;
use std::time::Duration;

use crate::app::App;
use crate::ui;

pub fn run(mut app: App) -> Result<()> {
    enable_raw_mode()?;
    let mut out = stdout();
    // Use a private screen so shell output from before rally started is not
    // visible behind the UI, and clear it before the first draw.
    execute!(out, EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(out))?;
    terminal.clear()?;
    if let Ok((w, h)) = size() {
        app.set_size(w, h);
    }
    loop {
        app.update()?;
        terminal.draw(|f| ui::draw(f, &app))?;
        if app.quit {
            break;
        }
        while event::poll(Duration::from_millis(25))? {
            match event::read()? {
                Event::Key(key) => app.handle_key(key),
                Event::Resize(w, h) => app.set_size(w, h),
                _ => {}
            }
            if app.quit {
                break;
            }
        }
    }
    app.shutdown();
    // Show a goodbye screen inside the TUI, then leave the alternate screen.
    terminal.draw(|f| {
        use ratatui::layout::Alignment;
        use ratatui::style::{Modifier, Style};
        use ratatui::widgets::{Block, Paragraph};
        let area = f.area();
        let bye = Paragraph::new("bye")
            .alignment(Alignment::Center)
            .style(
                Style::default()
                    .fg(ratatui::style::Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
            .block(Block::default());
        let y = area.y + area.height / 2;
        f.render_widget(bye, ratatui::layout::Rect::new(area.x, y, area.width, 1));
    })?;
    std::thread::sleep(Duration::from_millis(900));
    terminal.clear()?;
    execute!(stdout(), LeaveAlternateScreen)?;
    disable_raw_mode()?;
    Ok(())
}
