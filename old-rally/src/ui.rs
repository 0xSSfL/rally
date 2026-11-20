//! Rendering: sidebar of sessions, main pane, status bar, wizard.

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

use crate::app::{App, MachinePicker, Mode, ModelPicker, NewSession, RenameState, Step};
use crate::models::{ApiMsg, ChatMsg, Provider, SessionRuntime, SessionStatus};
use crate::theme::palette;

const SIDEBAR_WIDTH: u16 = 30;

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    // The login screen owns the whole terminal — no sidebar/chats visible
    // until an environment (or local fallback) is selected.
    if matches!(app.mode, Mode::Startup) {
        f.render_widget(ratatui::widgets::Clear, area);
        draw_login(f, area, &app.startup);
        return;
    }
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
        Mode::MachinePicker(p) => draw_machine_picker(f, area, p),
        Mode::DevicePicker(p) => draw_device_picker(f, area, p),
        Mode::Startup => {}
    }
}

// ---------- sidebar ----------

fn draw_sidebar(f: &mut Frame, app: &App, area: Rect) {
    let p = palette();
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        " sessions ",
        Style::default().fg(p.accent).add_modifier(Modifier::BOLD),
    )));
    let visible = app.visible_indices();
    if let Some(machine) = &app.active_machine {
        lines.push(Line::from(Span::styled(
            format!(" {} · ctrl+s all", app.machine_name(machine)),
            Style::default().fg(p.accent),
        )));
    }
    if let Some(notice) = &app.startup.notice {
        lines.push(Line::from(Span::styled(
            format!("! {notice}"),
            Style::default().fg(p.accent),
        )));
    }
    if visible.is_empty() {
        lines.push(Line::from(Span::styled(
            "No sessions yet.\nCtrl+N to create one.",
            Style::default().fg(p.muted),
        )));
    } else {
        // Group sessions by machine, like Herdr groups agents by workspace.
        let mut group: Option<&str> = None;
        for &i in &visible {
            let Some(s) = app.sessions.get(i) else { continue };
            let machine = s.spec.machine_id.as_str();
            if group != Some(machine) {
                let label = app.machine_name(machine);
                lines.push(Line::from(Span::styled(
                    format!("▸ {label}"),
                    Style::default().fg(p.muted).add_modifier(Modifier::BOLD),
                )));
                group = Some(machine);
            }
            let style = session_style(i, app, p);
            let mut spans = vec![
                Span::styled(format!("{} ", s.status.icon()), status_style(&s.status, p)),
                Span::styled(
                    if s.spec.connect_task.is_some() {
                        format!("↗ {}", s.spec.name)
                    } else {
                        s.spec.name.clone()
                    },
                    style,
                ),
            ];
            if let Some(model) = &s.spec.model {
                spans.push(Span::styled(
                    format!(" · {}", short_model(model)),
                    Style::default().fg(p.muted),
                ));
            }
            lines.push(Line::from(spans));
        }
    }
    lines.push(Line::from(Span::styled("─".repeat(28), Style::default().fg(p.muted))));
    // Keep each hint on its own line: the sidebar is only 30 columns wide,
    // so a single long line would wrap mid-word.
    for hint in [
        "ctrl+n new · ctrl+r rename",
        "ctrl+shift+c connect · ctrl+s",
        "ctrl+j/k next · ctrl+q",
    ] {
        lines.push(Line::from(Span::styled(
            hint,
            Style::default().fg(p.muted),
        )));
    }
    f.render_widget(
        Paragraph::new(Text::from(lines)).wrap(Wrap { trim: true }),
        area,
    );
}

fn session_style(i: usize, app: &App, p: &crate::theme::Palette) -> Style {
    let style = Style::default().fg(p.text);
    if app.focus == Some(i) {
        style.add_modifier(Modifier::REVERSED).fg(p.accent)
    } else {
        style
    }
}

/// Status icons use the pywal semantic colors (green/red/yellow).
fn status_style(status: &SessionStatus, p: &crate::theme::Palette) -> Style {
    match status {
        SessionStatus::Running => Style::default().fg(p.green),
        SessionStatus::Failed(_) => Style::default().fg(p.red),
        SessionStatus::Disconnected => Style::default().fg(p.yellow),
        SessionStatus::Idle => Style::default().fg(p.text),
    }
}

// ---------- main pane ----------

fn draw_main(f: &mut Frame, app: &App, area: Rect) {
    let p = palette();
    let title = match app.focused_session() {
        Some(s) => format!(" {} · {} ", s.spec.name, s.spec.provider_id),
        None => " rally ".to_string(),
    };
    let border = Style::default().fg(if app.focus.is_some() { p.accent } else { p.muted });
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border)
        .title(title);
    let inner = block.inner(area);
    f.render_widget(block, area);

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
                            placeholder_text(&s.status, &s.spec.name, inner.width as usize)
                        });
                    lines = bottom(
                        text.lines()
                            .map(|l| Line::from(l.trim_end_matches('\r').to_string()))
                            .collect(),
                        inner.height,
                    );
                }
                SessionRuntime::Cli(None) => lines = bottom(
                    vec![Line::from(placeholder_text(
                        &s.status,
                        &s.spec.name,
                        inner.width as usize,
                    ))],
                    inner.height,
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
                        inner.height.saturating_sub(1).max(1),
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
                    lines = bottom(lines, inner.height.saturating_sub(1).max(1));
                }
            }
        }
    }
    if focused_api {
        while lines.len() >= inner.height as usize {
            lines.remove(0);
        }
        lines.push(Line::from(Span::styled(
            format!("› {}", app.composer),
            Style::default().fg(p.muted),
        )));
    }
    f.render_widget(
        Paragraph::new(Text::from(lines)).wrap(Wrap { trim: true }),
        inner,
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
    let p = palette();
    let sep = Span::styled(" · ", Style::default().fg(p.muted));
    let spans: Vec<Span> = match app.focused_session() {
        Some(s) => {
            let mut v = vec![Span::styled(
                s.status.label(),
                Style::default()
                    .fg(status_color(&s.status, p))
                    .add_modifier(Modifier::BOLD),
            )];
            v.push(sep.clone());
            v.push(Span::styled(s.spec.name.clone(), Style::default().fg(p.text)));
            v.push(sep.clone());
            v.push(Span::styled(
                s.spec.provider_id.clone(),
                Style::default().fg(p.muted),
            ));
            if !s.spec.machine_id.is_empty() && s.spec.machine_id != "local" {
                v.push(sep.clone());
                v.push(Span::from(app.machine_name(&s.spec.machine_id)));
            }
            if let Some(cs) = s.runtime_cli() {
                if cs.scrollback > 0 {
                    v.push(sep.clone());
                    v.push(Span::styled(
                        format!("scrollback +{}", cs.scrollback),
                        Style::default().fg(p.yellow),
                    ));
                }
            }
            v.push(Span::styled(
                "  ctrl+q: quit · ctrl+n: new",
                Style::default().fg(p.muted),
            ));
            v
        }
        None => vec![Span::styled(
            "no sessions — ctrl+n to create one · ctrl+q: quit",
            Style::default().fg(p.muted),
        )],
    };
    let bar = Line::from(spans).style(Style::default().bg(p.panel));
    f.render_widget(
        Paragraph::new(bar),
        Rect::new(area.x, area.bottom() - 1, area.width, 1),
    );
}

fn status_color(status: &SessionStatus, p: &crate::theme::Palette) -> Color {
    match status {
        SessionStatus::Running => p.green,
        SessionStatus::Idle => p.text,
        SessionStatus::Failed(_) => p.red,
        SessionStatus::Disconnected => p.yellow,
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
    draw_modal(f, area, block_area, inner, " new session ", lines);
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
    draw_modal(f, area, block_area, inner, " rename session ", lines);
}

// ---------- model picker overlay ----------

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
    draw_modal(f, area, block_area, inner, " model ", lines);
}

// ---------- login / startup screen ----------

const LOGO: &str = include_str!("../assets/0xSSfL.txt");

fn draw_login(f: &mut Frame, area: Rect, s: &crate::app::Startup) {
    use crate::app::StartupStep;
    let palette = palette();

    // Your original banner. Trim the leading padding so the visible logo
    // starts at column 0 — then the separator + menu align to its left edge.
    let art: Vec<&str> = LOGO.lines().collect();
    let min_lead = art
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    let mut blocks: Vec<Vec<Span<'static>>> = Vec::new();
    let mut logo_w = 0usize;
    for line in &art {
        let trimmed: String = line.chars().skip(min_lead).collect();
        logo_w = logo_w.max(trimmed.chars().count());
        blocks.push(vec![Span::styled(
            trimmed,
            Style::default().fg(palette.accent).add_modifier(Modifier::BOLD),
        )]);
    }
    // A little breathing room between the logo and the line.
    blocks.push(vec![Span::raw("")]);
    // Separator line below the banner — starts at the logo's left edge,
    // exactly like dot-pkg-update (no extra indent), same width as the logo.
    let indent = 0usize;
    blocks.push(vec![Span::styled(
        format!("{}{}", " ".repeat(indent), "─".repeat(logo_w)),
        Style::default().fg(palette.muted),
    )]);
    let pad = " ".repeat(indent);
    if s.step == StartupStep::Checking {
        let frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        let spinner = frames[(s.frame as usize) % frames.len()];
        blocks.push(vec![Span::styled(
            format!("{pad}{spinner}  checking environments…"),
            Style::default().fg(palette.accent),
        )]);
        let dots = ".".repeat((s.frame as usize / 3) % 4);
        blocks.push(vec![Span::styled(
            format!("{pad}   connecting{dots}"),
            Style::default().fg(palette.muted),
        )]);
    } else if s.step == StartupStep::Environment {
        blocks.push(vec![
            Span::raw(pad.clone()),
            Span::styled(
                "select environment",
                Style::default().fg(palette.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled("  ·  choose a machine", Style::default().fg(palette.muted)),
        ]);
        for (i, m) in s.machines.iter().enumerate() {
            let status = format!("{} agent(s)", m.providers.len());
            let selected = i == s.env_index;
            blocks.push(vec![
                Span::raw(pad.clone()),
                Span::styled(
                    if selected { "› " } else { "  " },
                    Style::default().fg(palette.accent),
                ),
                Span::styled(
                    format!("{:<20} {}", m.name, status),
                    if selected {
                        Style::default().fg(palette.accent).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(palette.text)
                    },
                ),
            ]);
        }
        blocks.push(vec![Span::raw("")]);
        blocks.push(vec![Span::styled(
            format!("{pad}j/k navigate · enter connect · esc skip"),
            Style::default().fg(palette.muted),
        )]);
    } else {
        blocks.push(vec![Span::styled(
            format!("{pad}select provider"),
            Style::default().fg(palette.text).add_modifier(Modifier::BOLD),
        )]);
        if s.providers.is_empty() {
            blocks.push(vec![Span::styled(
                format!("{pad}no agents on this environment"),
                Style::default().fg(palette.muted),
            )]);
        }
        for (i, prov) in s.providers.iter().enumerate() {
            let selected = i == s.provider_index;
            blocks.push(vec![
                Span::raw(pad.clone()),
                Span::styled(
                    if selected { "› " } else { "  " },
                    Style::default().fg(palette.accent),
                ),
                Span::styled(
                    prov.clone(),
                    if selected {
                        Style::default().fg(palette.accent).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(palette.text)
                    },
                ),
            ]);
        }
        blocks.push(vec![Span::raw("")]);
        blocks.push(vec![Span::styled(
            format!("{pad}j/k navigate · enter open chats · esc skip"),
            Style::default().fg(palette.muted),
        )]);
    }

    let lines: Vec<Line> = blocks.into_iter().map(Line::from).collect();
    // Center the whole block (logo + picker) horizontally and vertically.
    let w = lines
        .iter()
        .map(|l| l.width() as u16)
        .max()
        .unwrap_or(1)
        .min(area.width);
    let h = (lines.len() as u16).min(area.height);
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    let box_area = Rect::new(x, y, w, h);
    f.render_widget(Paragraph::new(Text::from(lines)), box_area);
}

// ---------- connect device picker ----------

fn draw_device_picker(f: &mut Frame, area: Rect, p: &crate::app::DevicePicker) {
    let palette = palette();
    let width = (area.width.saturating_sub(4)).min(60);
    let height = (p.devices.len() + 4).min(area.height.saturating_sub(2).max(4) as usize) as u16;
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let block_area = Rect::new(x, y, width, height);
    let inner = Rect::new(
        block_area.x + 1,
        block_area.y + 1,
        block_area.width.saturating_sub(2),
        block_area.height.saturating_sub(2),
    );
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        "run on — type a prompt, enter to launch on the selected computer",
        Style::default().fg(palette.muted),
    )));
    for (i, d) in p.devices.iter().enumerate() {
        let selected = i == p.index;
        lines.push(Line::from(vec![
            Span::styled(
                if selected { "› " } else { "  " },
                Style::default().fg(palette.accent),
            ),
            Span::styled(
                format!("{:<20} {}", d.name, d.id),
                if selected {
                    Style::default().fg(palette.accent).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(palette.text)
                },
            ),
        ]));
    }
    lines.push(Line::from(Span::styled(
        "j/k navigate · enter launch · esc cancel",
        Style::default().fg(palette.muted),
    )));
    draw_modal(f, area, block_area, inner, " connect ", lines);
}

// ---------- machine picker overlay ----------

fn draw_machine_picker(f: &mut Frame, area: Rect, p: &MachinePicker) {
    let palette = palette();
    let width = (area.width.saturating_sub(4)).min(60);
    let height = (p.options.len() + 4).min(area.height.saturating_sub(2).max(4) as usize) as u16;
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let block_area = Rect::new(x, y, width, height);
    let inner = Rect::new(
        block_area.x + 1,
        block_area.y + 1,
        block_area.width.saturating_sub(2),
        block_area.height.saturating_sub(2),
    );
    let lines: Vec<Line> = p
        .options
        .iter()
        .enumerate()
        .map(|(i, option)| {
            let label = match option {
                None => "All servers".to_string(),
                Some(id) => {
                    let count = 0usize; // filled below via closure is not possible; UI only
                    let _ = count;
                    id.clone()
                }
            };
            let selected = i == p.index;
            Line::from(vec![
                Span::styled(
                    if selected { "› " } else { "  " },
                    Style::default().fg(palette.accent),
                ),
                Span::styled(
                    label,
                    if selected {
                        Style::default()
                            .fg(palette.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(palette.text)
                    },
                ),
            ])
        })
        .chain(std::iter::once(Line::from(Span::styled(
            "↑/↓ navigate · enter switch · esc cancel",
            Style::default().fg(palette.muted),
        ))))
        .collect();
    draw_modal(f, area, block_area, inner, " server ", lines);
}

/// Modal chrome: clear the area behind it, then draw an accent-bordered panel.
fn draw_modal(
    f: &mut Frame,
    area: Rect,
    block_area: Rect,
    inner: Rect,
    title: &str,
    lines: Vec<Line>,
) {
    let p = palette();
    let _ = area; // the caller already clamped the popup to the screen
    f.render_widget(Clear, block_area);
    let block = Block::default()
        .title(Span::styled(title, Style::default().fg(p.accent).add_modifier(Modifier::BOLD)))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(p.accent))
        .style(Style::default().bg(p.panel));
    f.render_widget(block, block_area);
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
