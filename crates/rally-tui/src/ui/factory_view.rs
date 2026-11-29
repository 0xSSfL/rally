//! The factory floor's read-only body: a header, one two-line row per active task, and an expanded
//! detail block. Nothing here mutates state; selection lives in [`crate::app::factory::Factory`].

use crate::app::factory::{Factory, MISSING, rows};
use crate::theme::Theme;
use crate::ui::text::{SLine, Seg, bold, fg, fill, put_segs};
use crate::util::locale::width as sw;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

/// Markers a rendered string must never carry (defense in depth, even though the floor is local).
const SECRET_MARKERS: [&str; 8] =
    ["authtoken", "auth_token", "api_key", "apikey", "private_key", "privatekey", "turn_offer", "turnoffer"];

fn clean(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if SECRET_MARKERS.iter().any(|m| lower.contains(m)) { "<redacted>".into() } else { text.to_string() }
}

/// Truncate to `max` cells with an ellipsis, measured in display width.
fn short(text: &str, max: usize) -> String {
    let t = clean(text);
    if sw(&t) <= max {
        return t;
    }
    if max <= 1 {
        return "…".into();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in t.chars() {
        let w = sw(&ch.to_string());
        if used + w + 1 > max {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

fn seg(text: impl Into<String>, style: ratatui::style::Style) -> Seg {
    Seg::new(clean(&text.into()), style)
}

/// Drop trailing segments that would not fit in `width` cells.
fn fit(width: usize, segs: Vec<Seg>) -> Vec<Seg> {
    let mut out = Vec::new();
    let mut used = 0;
    for s in segs {
        let w = sw(&s.text);
        if used + w > width {
            break;
        }
        used += w;
        out.push(s);
    }
    out
}

/// The floor's body lines at `width` cells. `leader` is the formatted leader chord from the keymap,
/// so neither the header nor the empty state hard-codes a user override.
pub fn lines(factory: &Factory, now: i64, leader: &str, width: usize, t: &Theme) -> Vec<SLine> {
    let mut out = Vec::new();
    let hint = format!("{leader} shift+F · ↑↓ select · enter details · r refresh · esc back");
    out.push(SLine::new(fit(
        width,
        vec![seg("FACTORY FLOOR", bold(fg(t.text.base))), seg("   ", fg(t.text.muted)), seg(hint, fg(t.text.muted))],
    )));

    if factory.loading {
        out.push(SLine::new(vec![seg(" ", fg(t.text.muted))]));
        out.push(SLine::new(vec![seg("Reading the floor…", fg(t.text.muted))]));
        return out;
    }

    if let Some(notice) = &factory.notice {
        let color = match notice {
            crate::app::factory::Notice::TooOld => t.text.feedback.warning.base,
            crate::app::factory::Notice::Failed(_) => t.text.feedback.error.base,
        };
        out.push(SLine::new(vec![seg(" ", fg(t.text.muted))]));
        out.push(SLine::new(fit(width, vec![seg(notice.message(), fg(color))])));
        if matches!(notice, crate::app::factory::Notice::Failed(_)) {
            out.push(SLine::new(vec![seg("Press r to try again.", fg(t.text.muted))]));
        }
    }

    let floor = rows(&factory.snapshot, now);
    if floor.is_empty() {
        out.push(SLine::new(vec![seg(" ", fg(t.text.muted))]));
        out.push(SLine::new(vec![seg("No active tasks in this environment.", fg(t.text.muted))]));
        out.push(SLine::new(vec![seg("Rows appear when a child session runs in its own worktree.", fg(t.text.muted))]));
        return out;
    }

    let inner = width.saturating_sub(2).max(20);
    for (i, row) in floor.iter().enumerate() {
        let selected = i == factory.selected;
        let bg = t.dec(t.background.raised.base);
        let base = if selected { t.text.base } else { t.text.muted };
        let marker = if selected { "▸ " } else { "  " };
        let mut first = vec![
            seg(marker, fg(t.accent(400))),
            seg(short(&row.slug, 22), bold(fg(base))),
            seg("  ", fg(t.text.muted)),
            seg(short(&row.objective, 28), fg(t.text.formfield.base)),
            seg(format!("  [{}]", row.agents), fg(t.text.muted)),
            seg(format!("  {}", short(&row.machine, 8)), fg(t.text.muted)),
        ];
        if row.attention != MISSING {
            first.push(seg(format!("  ! {}", short(&row.attention, 26)), fg(t.text.feedback.warning.base)));
        }
        let line = SLine::new(fit(width, first));
        out.push(if selected { line.with_bg(Some(bg.tui())) } else { line });

        let detail = format!(
            "    branch {} · {} · diff {} · claims {}",
            short(&row.branch, 18),
            short(&row.worktree, inner.saturating_sub(60).max(10)),
            short(&row.diffstat, 14),
            short(&row.claims, 22),
        );
        out.push(SLine::new(fit(width, vec![seg(detail, fg(t.text.muted))])));

        if selected && factory.expanded {
            let task = &factory.snapshot.tasks[i];
            out.push(SLine::new(vec![seg("    Agents", bold(fg(t.text.base)))]));
            if task.agents.is_empty() {
                out.push(SLine::new(vec![seg(format!("      {MISSING}"), fg(t.text.muted))]));
            }
            for agent in &task.agents {
                let line = format!(
                    "      {} · {} · {} · {} · {}",
                    short(&agent.name, 18),
                    short(&agent.session_id, 18),
                    short(&agent.agent, 12),
                    short(&agent.model, 26),
                    agent.status,
                );
                out.push(SLine::new(fit(width, vec![seg(line, fg(t.text.formfield.base))])));
            }
            out.push(SLine::new(vec![seg("    Claims", bold(fg(t.text.base)))]));
            let live = task.live_claims(now);
            if live.is_empty() {
                out.push(SLine::new(vec![seg(format!("      {MISSING}"), fg(t.text.muted))]));
            }
            for c in live {
                let line = format!("      {} — {} ({})", short(&c.path, 40), short(&c.owner, 18), short(&c.session_id, 16));
                out.push(SLine::new(fit(width, vec![seg(line, fg(t.text.formfield.base))])));
            }
        }
    }
    out
}

/// Draw the floor into `area`, clipped to its height.
pub fn draw(buf: &mut Buffer, area: Rect, t: &Theme, factory: &Factory, now: i64, leader: &str) {
    fill(buf, area, t.background.base.tui());
    let body = lines(factory, now, leader, area.width as usize, t);
    for (i, line) in body.iter().take(area.height as usize).enumerate() {
        let y = area.y + i as u16;
        if let Some(bg) = line.bg {
            fill(buf, Rect::new(area.x, y, area.width, 1), bg);
        }
        put_segs(buf, area.x, y, &line.segs, area.width as usize);
    }
}
