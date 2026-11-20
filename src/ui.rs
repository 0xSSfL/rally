//! Rendering: sidebar of sessions, main pane, status bar, wizard.

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

use crate::app::{App, Mode, ModelPicker, NewSession, RenameState, Step};
use crate::models::{ApiMsg, ChatMsg, Provider, SessionRuntime, SessionStatus};

const SIDEBAR_WIDTH: u16 = 30;

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    let chunks = Layout::new(
        Direction::Horizontal,
        [Constraint::Length(SIDEBAR_WIDTH), Constraint::Min(1)],
    )
    .split(area);
    draw_sidebar(f, app, chunks[0]);
    draw_main(f, app, chunks[1]);
    draw_status(f, app, area);
    match &app.mode {
        Mode::Normal => {}
        Mode::NewSession(w) => draw_wizard(f, app, area, w),
        Mode::Rename(r) => draw_rename(f, area, r),
        Mode::ModelPicker(p) => draw_model_picker(f, area, p),
    }
}

// ---------- sidebar ----------

fn draw_sidebar(f: &mut Frame, app: &App, area: Rect) {
    let mut lines: Vec<Line> = Vec::new();
    if app.sessions.is_empty() {
        lines.push(Line::from(Span::styled(
            "No sessions yet.\nCtrl+N to create one.",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        for (i, s) in app.sessions.iter().enumerate() {
            let mut spans = vec![
                Span::styled(format!("{} ", s.status.icon()), session_style(i, app)),
                Span::from(s.spec.name.clone()),
            ];
            if let Some(model) = &s.spec.model {
                spans.push(Span::styled(
                    format!(" · {}", short_model(model)),
                    Style::default().fg(Color::DarkGray),
                ));
            }
            if !s.spec.machine_id.is_empty() && s.spec.machine_id != "local" {
                spans.push(Span::from(format!(
                    " · {}",
                    app.machine_name(&s.spec.machine_id)
                )));
            }
            lines.push(Line::from(spans));
        }
    }
    // Keep each hint on its own line: the sidebar is only 30 columns wide,
    // so a single long line would wrap mid-word.
    for hint in [
        "ctrl+n new · ctrl+r rename",
        "ctrl+p model · ctrl+w close",
        "tab next · ctrl+q quit",
    ] {
        lines.push(Line::from(Span::styled(
            hint,
            Style::default().fg(Color::DarkGray),
        )));
    }
    f.render_widget(
        Paragraph::new(Text::from(lines)).wrap(Wrap { trim: true }),
        area,
    );
}

fn session_style(i: usize, app: &App) -> Style {
    let mut style = Style::default();
    if app.focus == Some(i) {
        style = style.add_modifier(Modifier::REVERSED);
    }
    if let Some(s) = app.sessions.get(i) {
        match s.status {
            SessionStatus::Running => style = style.fg(Color::Green),
            SessionStatus::Failed(_) => style = style.fg(Color::Red),
            _ => {}
        }
    }
    style
}

// ---------- main pane ----------

fn draw_main(f: &mut Frame, app: &App, area: Rect) {
    let mut lines: Vec<Line> = Vec::new();
    let mut focused_api = false;
    if let Some(i) = app.focus {
        if let Some(s) = app.sessions.get(i) {
            focused_api = s.is_api();
            match &s.runtime {
                SessionRuntime::Cli(Some(cs)) => {
                    let text = cs
                        .screen
                        .as_ref()
                        .map(|p| p.lock().unwrap().screen().contents())
                        .unwrap_or_else(|| {
                            placeholder_text(&s.status, &s.spec.name, area.width as usize)
                        });
                    lines = bottom(
                        text.lines()
                            .map(|l| Line::from(l.trim_end_matches('\r').to_string()))
                            .collect(),
                        area.height,
                    );
                }
                SessionRuntime::Cli(None) => lines = bottom(
                    vec![Line::from(placeholder_text(
                        &s.status,
                        &s.spec.name,
                        area.width as usize,
                    ))],
                    area.height,
                ),
                SessionRuntime::Chat(c) => {
                    lines = bottom(
                        c.messages
                            .iter()
                            .map(|m| match m {
                                ChatMsg::User(t) => Line::from(Span::styled(
                                    format!("› {t}"),
                                    Style::default().fg(Color::Cyan),
                                )),
                                ChatMsg::Assistant(t) => Line::from(t.clone()),
                                ChatMsg::System(t) => Line::from(Span::styled(
                                    format!("* {t}"),
                                    Style::default().fg(Color::DarkGray),
                                )),
                            })
                            .collect(),
                        area.height.saturating_sub(1).max(1),
                    );
                    if !c.busy && !c.reply.is_empty() {
                        lines.push(Line::from(c.reply.clone()));
                    }
                    if !app.composer.is_empty() {
                        lines.push(Line::from(Span::styled(
                            format!("› {}", app.composer),
                            Style::default().fg(Color::Cyan),
                        )));
                    }
                }
                SessionRuntime::Api(ap) => {
                    for msg in &ap.log {
                        match msg {
                            ApiMsg::User(t) => lines.push(Line::from(Span::styled(
                                format!("› {t}"),
                                Style::default().fg(Color::Cyan),
                            ))),
                            ApiMsg::Assistant(t) => lines.push(Line::from(t.clone())),
                        }
                    }
                    if !ap.reply.is_empty() {
                        lines.push(Line::from(ap.reply.clone()));
                    }
                    lines = bottom(lines, area.height.saturating_sub(1).max(1));
                }
            }
        }
    }
    if focused_api {
        while lines.len() >= area.height as usize {
            lines.remove(0);
        }
        lines.push(Line::from(Span::styled(
            format!("› {}", app.composer),
            Style::default().fg(Color::DarkGray),
        )));
    }
    f.render_widget(
        Paragraph::new(Text::from(lines)).wrap(Wrap { trim: true }),
        area,
    );
}

fn placeholder_text(status: &SessionStatus, name: &str, max: usize) -> String {
    match status {
        SessionStatus::Failed(m) => one_line(m, max),
        _ => format!("starting {name}…"),
    }
}

/// Collapse a possibly multi-line, unbounded error into one short line so it
/// cannot wrap across the pane or overflow the status bar.
fn one_line(msg: &str, max: usize) -> String {
    let collapsed = msg.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max {
        collapsed
    } else {
        let mut short: String = collapsed.chars().take(max.saturating_sub(1)).collect();
        short.push('…');
        short
    }
}

fn bottom<T>(items: Vec<T>, height: u16) -> Vec<T> {
    let h = height.max(1) as usize;
    let start = items.len().saturating_sub(h);
    items.into_iter().skip(start).collect()
}

// ---------- status bar ----------

fn draw_status(f: &mut Frame, app: &App, area: Rect) {
    let spans = match app.focused_session() {
        Some(s) => {
            let mut v = vec![Span::styled(
                s.status.label(),
                Style::default().fg(status_color(&s.status)).add_modifier(Modifier::BOLD),
            )];
            v.push(Span::from("  ·  "));
            v.push(Span::from(s.spec.name.clone()));
            v.push(Span::from(format!("  ·  {}", s.spec.provider_id)));
            if !s.spec.machine_id.is_empty() && s.spec.machine_id != "local" {
                v.push(Span::from(format!("  ·  {}", app.machine_name(&s.spec.machine_id))));
            }
            if let Some(cwd) = &s.spec.cwd {
                v.push(Span::from(format!("  ·  {cwd}")));
            }
            if let Some(cs) = s.runtime_cli() {
                if cs.scrollback > 0 {
                    v.push(Span::from("  ·  "));
                    v.push(Span::styled(
                        format!("scrollback +{}", cs.scrollback),
                        Style::default().fg(Color::Yellow),
                    ));
                }
            }
            v.push(Span::from("      ctrl+q: quit · ctrl+n: new"));
            v
        }
        None => vec![Span::from("no sessions — ctrl+n to create one · ctrl+q: quit")],
    };
    let bar = Line::from(spans);
    f.render_widget(
        Paragraph::new(bar),
        Rect::new(area.x, area.bottom() - 1, area.width, 1),
    );
}

fn status_color(status: &SessionStatus) -> Color {
    match status {
        SessionStatus::Running => Color::Green,
        SessionStatus::Idle => Color::Cyan,
        SessionStatus::Failed(_) => Color::Red,
        SessionStatus::Disconnected => Color::Yellow,
    }
}

// ---------- new session wizard ----------

fn draw_wizard(f: &mut Frame, app: &App, area: Rect, w: &NewSession) {
    let (title, body, footer): (String, Vec<Line>, String) = match w.step {
        Step::Machine => (
            "New session — machine".into(),
            app.rally
                .machines
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let mut spans = vec![Span::styled(
                        m.name.clone(),
                        if i == w.machine_idx {
                            Style::default().add_modifier(Modifier::REVERSED)
                        } else {
                            Style::default()
                        },
                    )];
                    if let Some(ssh) = &m.ssh {
                        spans.push(Span::from(format!("  [{}:{}]", ssh.host, ssh.port)));
                    }
                    Line::from(spans)
                })
                .collect(),
            "↑/↓ navigate · enter select · esc cancel".into(),
        ),
        Step::Provider => (
            "New session — agent".into(),
            app.rally
                .providers
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    Line::from(vec![
                        Span::styled(
                            p.name.clone(),
                            if i == w.provider_idx {
                                Style::default().add_modifier(Modifier::REVERSED)
                            } else {
                                Style::default()
                            },
                        ),
                        Span::from("   "),
                        Span::styled(provider_target(p), Style::default().fg(Color::DarkGray)),
                    ])
                })
                .collect(),
            "↑/↓ navigate · enter select · esc cancel".into(),
        ),
        Step::Model => (
            "New session — model".into(),
            w.models
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    Line::from(vec![
                        Span::styled(
                            m.id.clone(),
                            if i == w.model_idx {
                                Style::default().add_modifier(Modifier::REVERSED)
                            } else {
                                Style::default()
                            },
                        ),
                        Span::styled(
                            format!("  {}", m.name),
                            Style::default().fg(Color::DarkGray),
                        ),
                    ])
                })
                .collect(),
            "↑/↓ navigate · enter select · esc cancel".into(),
        ),
        Step::Cwd => (
            "New session — cwd".into(),
            vec![Line::from(vec![Span::styled(
                format!("{}█", w.cwd),
                Style::default().fg(Color::Cyan),
            )])],
            "type a path · enter create · esc back".into(),
        ),
        Step::Confirm => {
            let machine = app
                .rally
                .machines
                .get(w.machine_idx)
                .map(|m| m.name.clone())
                .unwrap_or_default();
            let provider = app
                .rally
                .providers
                .get(w.provider_idx)
                .map(|p| p.name.clone())
                .unwrap_or_default();
            let cwd = if w.cwd.trim().is_empty() {
                "(current dir)".to_string()
            } else {
                w.cwd.clone()
            };
            (
                "Create session".into(),
                vec![
                    Line::from(format!("machine: {machine}")),
                    Line::from(format!("agent:   {provider}")),
                    Line::from(format!("cwd:     {cwd}")),
                ],
                "enter create · esc cancel".into(),
            )
        }
    };
    let width = (area.width.saturating_sub(4)).min(70);
    let height = (body.len() + 4) as u16;
    let x = area.x + (area.width - width) / 2;
    let y = area.y + (area.height - height) / 2;
    let block_area = Rect::new(x, y, width, height);
    let inner = Rect::new(x + 1, y + 1, width.saturating_sub(2), height.saturating_sub(2));
    let mut lines: Vec<Line> = vec![Line::from(Span::styled(
        title,
        Style::default().add_modifier(Modifier::BOLD),
    ))];
    lines.extend(body);
    lines.push(Line::from(Span::styled(
        footer,
        Style::default().fg(Color::DarkGray),
    )));
    f.render_widget(
        Block::default()
            .title(" new session ")
            .borders(Borders::ALL),
        block_area,
    );
    f.render_widget(Paragraph::new(Text::from(lines)), inner);
}

// ---------- rename overlay ----------

fn draw_rename(f: &mut Frame, area: Rect, r: &RenameState) {
    let width = (area.width.saturating_sub(4)).min(60);
    let height = 5u16;
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let block_area = Rect::new(x, y, width.min(area.width), height.min(area.height));
    let inner = Rect::new(
        block_area.x + 1,
        block_area.y + 1,
        block_area.width.saturating_sub(2),
        block_area.height.saturating_sub(2),
    );
    let lines = vec![
        Line::from(Span::styled(
            "rename session",
            Style::default().add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("{}█", r.buffer),
            Style::default().fg(Color::Cyan),
        )),
        Line::from(Span::styled(
            "enter save · esc cancel",
            Style::default().fg(Color::DarkGray),
        )),
    ];
    f.render_widget(
        Block::default()
            .title(" rename session ")
            .borders(Borders::ALL),
        block_area,
    );
    f.render_widget(Paragraph::new(Text::from(lines)), inner);
}

// ---------- model picker overlay (PandaCode-style) ----------

fn draw_model_picker(f: &mut Frame, area: Rect, p: &ModelPicker) {
    let width = (area.width.saturating_sub(4)).min(70);
    let inner_h = area.height.saturating_sub(4).max(1);
    let visible = p.items.len().min(inner_h as usize).max(1);
    let height = (visible + 4) as u16;
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let block_area = Rect::new(x, y, width.min(area.width), height.min(area.height));
    let inner = Rect::new(
        block_area.x + 1,
        block_area.y + 1,
        block_area.width.saturating_sub(2),
        block_area.height.saturating_sub(2),
    );
    let start = p
        .index
        .saturating_sub(visible / 2)
        .min(p.items.len().saturating_sub(visible));
    let mut lines = Vec::new();
    for (i, m) in p.items.iter().enumerate().skip(start).take(visible) {
        lines.push(Line::from(vec![
            Span::styled(
                if i == p.index { "› " } else { "  " },
                Style::default().fg(Color::Cyan),
            ),
            Span::styled(
                m.id.clone(),
                if i == p.index {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                },
            ),
            Span::styled(
                format!("  {}", m.name),
                Style::default().fg(Color::DarkGray),
            ),
        ]));
    }
    lines.push(Line::from(Span::styled(
        "↑/↓ navigate · enter use model · esc cancel",
        Style::default().fg(Color::DarkGray),
    )));
    f.render_widget(
        Block::default().title(" model ").borders(Borders::ALL),
        block_area,
    );
    f.render_widget(Paragraph::new(Text::from(lines)), inner);
}

/// Short model label for the narrow sidebar.
fn short_model(model: &str) -> String {
    match model.rsplit_once('/') {
        Some((_, last)) => last.to_string(),
        None => model.to_string(),
    }
}

fn provider_target(p: &Provider) -> String {
    if p.is_api() {
        match &p.api {
            Some(api) => format!("{}/{}", api.base_url, api.model),
            None => p.id.clone(),
        }
    } else {
        p.command_or_empty().join(" ")
    }
}
