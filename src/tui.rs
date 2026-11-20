//! The terminal event loop: draw, poll, update.

use anyhow::Result;
use ratatui::crossterm::event::{self, Event};
use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode, size};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io::stdout;
use std::time::Duration;

use crate::app::App;
use crate::ui;

pub fn run(mut app: App) -> Result<()> {
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    enable_raw_mode()?;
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
    disable_raw_mode()?;
    Ok(())
}
