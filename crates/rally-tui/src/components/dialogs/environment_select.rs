use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Clear, List, ListItem, ListState},
    Frame,
};

use super::centered_rect;
use crate::theme::Theme;

/// Picker for switching the active machine. Options are (id, display name).
pub struct EnvironmentSelectDialog {
    options: Vec<(String, String)>,
    state: ListState,
    open: bool,
}

impl EnvironmentSelectDialog {
    pub fn new() -> Self {
        Self {
            options: Vec::new(),
            state: ListState::default(),
            open: false,
        }
    }

    pub fn open(&mut self, options: &[(String, String)], current: Option<&str>) {
        self.options = options.to_vec();
        let selected = current
            .and_then(|id| self.options.iter().position(|(oid, _)| oid == id))
            .or_else(|| if self.options.is_empty() { None } else { Some(0) });
        self.state.select(selected);
        self.open = true;
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn move_up(&mut self) {
        if let Some(i) = self.state.selected() {
            if i > 0 {
                self.state.select(Some(i - 1));
            }
        }
    }

    pub fn move_down(&mut self) {
        if let Some(i) = self.state.selected() {
            if i + 1 < self.options.len() {
                self.state.select(Some(i + 1));
            }
        }
    }

    pub fn selected_id(&self) -> Option<String> {
        self.state
            .selected()
            .and_then(|i| self.options.get(i))
            .map(|(id, _)| id.clone())
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &Theme) {
        if !self.open {
            return;
        }
        let popup = centered_rect(46, (self.options.len() as u16 + 4).clamp(6, 20), area);
        frame.render_widget(Clear, popup);
        frame.render_widget(
            Block::default()
                .title(" Switch Environment ")
                .borders(Borders::ALL)
                .style(Style::default().bg(theme.background_panel)),
            popup,
        );

        let inner = Rect {
            x: popup.x + 1,
            y: popup.y + 1,
            width: popup.width.saturating_sub(2),
            height: popup.height.saturating_sub(2),
        };
        let items: Vec<ListItem> = self
            .options
            .iter()
            .map(|(id, name)| {
                let marker = if Some(id.as_str()) == self.selected_id().as_deref() {
                    "● "
                } else {
                    "  "
                };
                ListItem::new(Line::from(format!("{marker}{name}")))
            })
            .collect();
        frame.render_stateful_widget(
            List::new(items)
                .style(Style::default().fg(theme.text))
                .highlight_style(Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            inner,
            &mut self.state.clone(),
        );
    }
}
