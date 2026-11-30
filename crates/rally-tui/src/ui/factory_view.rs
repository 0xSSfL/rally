//! The factory floor's read-only body: a header, one two-line row per active task, and an expanded
//! detail block with the team plan, agent cards, claims and the observable timeline. Nothing here
//! mutates state; selection and focus live in [`crate::app::factory::Factory`].

use crate::app::factory::{Focus, MISSING, TeamPlan, clean, rows};
use crate::theme::Theme;
use crate::ui::text::{SLine, Seg, bold, fg, fill, put_segs};
use crate::util::locale::width as sw;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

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

fn line(text: impl Into<String>, style: ratatui::style::Style, width: usize) -> SLine {
    let text: String = text.into();
    SLine::new(fit(width, vec![seg(short(&text, width), style)]))
}

/// The floor's body lines at `width` cells. `leader` is the formatted leader chord from the keymap,
/// so neither the header nor the empty state hard-codes a user override.
pub fn lines(factory: &crate::app::factory::Factory, now: i64, leader: &str, width: usize, t: &Theme) -> Vec<SLine> {
    let mut out = Vec::new();
    let hint = format!("{leader} shift+F · ↑↓ select · enter details · tab panels · r refresh · esc back");
    out.push(SLine::new(fit(
        width,
        vec![seg("FACTORY FLOOR", bold(fg(t.text.base))), seg("   ", fg(t.text.muted)), seg(hint, fg(t.text.muted))],
    )));

    if factory.loading {
        out.push(line(" ", fg(t.text.muted), width));
        out.push(line("Reading the floor…", fg(t.text.muted), width));
        return out;
    }

    if let Some(notice) = &factory.notice {
        let color = match notice {
            crate::app::factory::Notice::TooOld => t.text.feedback.warning.base,
            crate::app::factory::Notice::Failed(_) => t.text.feedback.error.base,
        };
        out.push(line(" ", fg(t.text.muted), width));
        out.push(line(notice.message(), fg(color), width));
        if matches!(notice, crate::app::factory::Notice::Failed(_)) {
            out.push(line("Press r to try again.", fg(t.text.muted), width));
        }
    }

    let floor = rows(&factory.snapshot, now);
    if floor.is_empty() {
        out.push(line(" ", fg(t.text.muted), width));
        out.push(line("No active tasks in this environment.", fg(t.text.muted), width));
        out.push(line("Rows appear when a child session runs in its own worktree.", fg(t.text.muted), width));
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
        let line0 = SLine::new(fit(width, first));
        out.push(if selected { line0.with_bg(Some(bg.tui())) } else { line0 });

        let detail = format!(
            "    branch {} · {} · diff {} · claims {}",
            short(&row.branch, 18),
            short(&row.worktree, inner.saturating_sub(60).max(10)),
            short(&row.diffstat, 14),
            short(&row.claims, 22),
        );
        out.push(line(detail, fg(t.text.muted), width));

        if selected && factory.expanded {
            let task = &factory.snapshot.tasks[i];
            let on_timeline = factory.focus == Focus::Timeline;
            out.push(line(
                if on_timeline { "    Detail  · [Timeline]   (tab to switch)" } else { "    [Detail]  · Timeline   (tab to switch)" },
                bold(fg(t.text.base)),
                width,
            ));
            if on_timeline {
                out.extend(timeline_lines(factory, width, t));
            } else {
                out.extend(detail_lines(factory, task, now, width, t));
            }
        }
    }
    out
}

/// The team plan, agent cards and claims. Everything is read-only and every string has already
/// passed through the redactor.
fn detail_lines(
    factory: &crate::app::factory::Factory,
    task: &crate::app::factory::Task,
    now: i64,
    width: usize,
    t: &Theme,
) -> Vec<SLine> {
    let mut out = Vec::new();
    out.push(line("    Team plan  (.rally/team.md, read-only)", bold(fg(t.text.base)), width));
    match &factory.team_plan {
        TeamPlan::Lines(lines) if !lines.is_empty() => {
            for l in lines {
                out.push(line(format!("      {l}"), fg(t.text.formfield.base), width));
            }
        }
        TeamPlan::Lines(_) => out.push(line(format!("      {MISSING}"), fg(t.text.muted), width)),
        TeamPlan::Missing(reason) => out.push(line(format!("      {MISSING}  {reason}"), fg(t.text.muted), width)),
    }
    out.push(line("    Agents", bold(fg(t.text.base)), width));
    if task.agents.is_empty() {
        out.push(line(format!("      {MISSING}"), fg(t.text.muted), width));
    }
    for agent in &task.agents {
        out.push(line(
            format!("      {} · {} · {} · {} · {}", short(&agent.name, 18), short(&agent.session_id, 18), short(&agent.agent, 12), short(&agent.model, 26), agent.status),
            fg(t.text.formfield.base),
            width,
        ));
        out.push(line(
            format!("        step {} · tool {} · last {}", short(&agent.step, 20), short(&agent.tool, 22), short(&agent.activity, width.saturating_sub(48).max(10))),
            fg(t.text.muted),
            width,
        ));
    }
    out.push(line("    Claims", bold(fg(t.text.base)), width));
    let live = task.live_claims(now);
    if live.is_empty() {
        out.push(line(format!("      {MISSING}"), fg(t.text.muted), width));
    }
    for c in live {
        out.push(line(
            format!("      {} — {} ({})", short(&c.path, 40), short(&c.owner, 18), short(&c.session_id, 16)),
            fg(t.text.formfield.base),
            width,
        ));
    }
    out
}

/// The single chronological stream. The timestamp is local time, the kind is a plain label, and
/// prose is shown as data — never interpreted as instructions.
fn timeline_lines(factory: &crate::app::factory::Factory, width: usize, t: &Theme) -> Vec<SLine> {
    let mut out = Vec::new();
    let entries = factory.timeline();
    let scroll = factory.timeline_scroll;
    out.push(line(
        format!("    Observable timeline — {} entries · local · ↑↓ scroll", entries.len()),
        fg(t.text.muted),
        width,
    ));
    if entries.is_empty() {
        out.push(line("      No events observed since the floor was opened.", fg(t.text.muted), width));
        return out;
    }
    for e in entries.iter().skip(scroll) {
        let at = crate::util::locale::time(e.timestamp);
        let text = format!("      {at}  [{}] {} · {} · {}", short(e.kind, 12), short(&e.session_id, 16), e.provenance.raw(), e.text);
        out.push(line(text, fg(t.text.formfield.base), width));
    }
    if scroll > 0 {
        out.push(line(format!("      … {scroll} earlier entries hidden"), fg(t.text.muted), width));
    }
    out
}

/// Draw the floor into `area`, clipped to its height.
pub fn draw(buf: &mut Buffer, area: Rect, t: &Theme, factory: &crate::app::factory::Factory, now: i64, leader: &str) {
    fill(buf, area, t.background.base.tui());
    let body = lines(factory, now, leader, area.width as usize, t);
    for (i, l) in body.iter().take(area.height as usize).enumerate() {
        let y = area.y + i as u16;
        if let Some(bg) = l.bg {
            fill(buf, Rect::new(area.x, y, area.width, 1), bg);
        }
        put_segs(buf, area.x, y, &l.segs, area.width as usize);
    }
}
