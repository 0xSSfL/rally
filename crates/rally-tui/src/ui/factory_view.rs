//! The factory floor's read-only body: a header, one two-line row per active task, and an expanded
//! detail block with the team plan, agent cards, claims and the observable timeline. Nothing here
//! mutates state; selection and focus live in [`crate::app::factory::Factory`].
//!
//! F4 adds the Connect machines: each machine from a `RemoteFactorySnapshot` gets a header, its
//! task rows (device name as provenance, visibly read-only), and a problem line when the peer
//! could not be read. A machine that answered with an empty floor is shown as empty, never as an
//! error. No action is offered on a remote row.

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
    lines_with_remote(factory, None, now, leader, width, t)
}

/// The floor with a landed per-machine snapshot. `remote` is the result of
/// `App::gather_remote_factory`; its rows are read-only and carry their device name as provenance.
/// The pure form is testable without an `App` or a network.
pub fn lines_with_remote(
    factory: &crate::app::factory::Factory,
    remote: Option<&crate::app::fleet::RemoteFactorySnapshot>,
    now: i64,
    leader: &str,
    width: usize,
    t: &Theme,
) -> Vec<SLine> {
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
    let has_remote = remote.is_some_and(|s| !s.machines.is_empty());
    if floor.is_empty() && !has_remote {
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

    if let Some(snapshot) = remote {
        out.extend(remote_lines(snapshot, width, t));
    }
    out
}

/// Every Connect machine: its name and online state, its task rows with the device name as
/// provenance, and any problem that explains why the floor could not be read. A peer that
/// answered with zero tasks remains an empty machine — no error line, no fabricated rows.
fn remote_lines(snapshot: &crate::app::fleet::RemoteFactorySnapshot, width: usize, t: &Theme) -> Vec<SLine> {
    use crate::app::fleet::{RemoteFactoryRow, RemoteFactoryStatus};

    let mut out = Vec::new();
    if !snapshot.machines.is_empty() {
        out.push(line(" ", fg(t.text.muted), width));
        out.push(line("MACHINES  (read-only)", bold(fg(t.text.base)), width));
    }
    for machine in &snapshot.machines {
        let local = machine.machine.name == crate::app::fleet::LOCAL_MACHINE || machine.machine.id.is_empty();
        if local {
            // This machine's rows are already on the floor above via `factory.snapshot`.
            continue;
        }
        let name = short(&machine.machine.name, 30);
        let online = if machine.machine.online { "online" } else { "offline" };
        let status = machine.status.label();
        out.push(line(
            format!("  {name}  [{online}]  {status}  · read-only"),
            bold(fg(t.text.base)),
            width,
        ));
        // `problems()` is the data path's own list of machines that could not be read, so the
        // view never has to guess which statuses count as a problem.
        if snapshot.problems().iter().any(|p| p.machine.id == machine.machine.id && p.machine.name == machine.machine.name) {
            let message = machine.status.message();
            let color = match machine.status {
                RemoteFactoryStatus::Ok => t.text.muted,
                RemoteFactoryStatus::TooOld => t.text.feedback.warning.base,
                RemoteFactoryStatus::Offline | RemoteFactoryStatus::Failed(_) => t.text.feedback.error.base,
            };
            out.push(line(format!("    ! {message}"), fg(color), width));
        }
        let tasks: Vec<&crate::api::types::FactoryTask> = machine.tasks.iter().collect();
        if tasks.is_empty() && machine.status == RemoteFactoryStatus::Ok {
            out.push(line("    no active tasks", fg(t.text.muted), width));
        }
        for task in tasks {
            let slug = short(if task.slug.is_empty() { MISSING } else { &task.slug }, 22);
            let branch = short(&task.branch, 20);
            out.push(line(
                format!("    {slug}  · branch {branch}  · {name}  · read-only"),
                fg(t.text.formfield.base),
                width,
            ));
        }
    }
    // Claims are flattened with provenance for a view that wants them; no rendered field comes
    // from outside the landed types and every string has already passed through the redactor.
    for row in snapshot.claims() {
        let RemoteFactoryRow::Claim { machine, claim } = row else { continue };
        if machine == crate::app::fleet::LOCAL_MACHINE {
            continue;
        }
        out.push(line(
            format!("      claim {} — {} ({machine}) · read-only", short(&claim.path, 36), short(&claim.owner, 16)),
            fg(t.text.muted),
            width,
        ));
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
    draw_with_remote(buf, area, t, factory, None, now, leader);
}

/// Draw with the landed per-machine snapshot. Kept separate so the live call site can opt in
/// without changing the existing `draw` signature used by other callers and tests.
pub fn draw_with_remote(
    buf: &mut Buffer,
    area: Rect,
    t: &Theme,
    factory: &crate::app::factory::Factory,
    remote: Option<&crate::app::fleet::RemoteFactorySnapshot>,
    now: i64,
    leader: &str,
) {
    fill(buf, area, t.background.base.tui());
    let body = lines_with_remote(factory, remote, now, leader, area.width as usize, t);
    for (i, l) in body.iter().take(area.height as usize).enumerate() {
        let y = area.y + i as u16;
        if let Some(bg) = l.bg {
            fill(buf, Rect::new(area.x, y, area.width, 1), bg);
        }
        put_segs(buf, area.x, y, &l.segs, area.width as usize);
    }
}
