//! The factory floor's read-only body: a header, one two-line row per active task, and an expanded
//! detail block with the team plan, agent cards, claims and the observable timeline. Nothing here
//! mutates state; selection and focus live in [`crate::app::factory::Factory`].
//!
//! F4 adds the Connect machines: each machine from a `RemoteFactorySnapshot` gets a header, its
//! task rows (device name as provenance, visibly read-only), and a problem line when the peer
//! could not be read. A machine that answered with an empty floor is shown as empty, never as an
//! error. No action is offered on a remote row.

use crate::app::factory::{Action, Agent, Focus, MISSING, Preview, Task, TeamPlan, clean, rows};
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
    lines_with_remote_height(factory, remote, now, leader, width, None, t)
}

fn lines_with_remote_height(
    factory: &crate::app::factory::Factory,
    remote: Option<&crate::app::fleet::RemoteFactorySnapshot>,
    now: i64,
    leader: &str,
    width: usize,
    viewport_height: Option<usize>,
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
                if on_timeline {
                    "    Detail  · [Timeline]   (tab to switch · ↑↓ scroll)"
                } else {
                    "    [Detail]  · Timeline   (tab to switch · ↑↓ scroll)"
                },
                bold(fg(t.text.base)),
                width,
            ));
            if on_timeline {
                out.extend(timeline_lines(factory, width, t));
            } else {
                let detail = detail_lines(factory, task, now, width, t);
                if let Some(height) = viewport_height {
                    let detail_len = detail.len();
                    let available = height.saturating_sub(out.len()).max(1);
                    let mut scroll = factory.detail_scroll.min(detail_len.saturating_sub(available));
                    if let Some(selected) = detail.iter().position(|line| line.text().contains('▶')) {
                        let card_end = detail
                            .iter()
                            .enumerate()
                            .skip(selected + 1)
                            .find(|(_, line)| line.text().contains('└'))
                            .map(|(index, _)| index)
                            .unwrap_or(selected);
                        let card_height = card_end.saturating_sub(selected) + 1;
                        if selected < scroll {
                            scroll = selected;
                        } else if selected + card_height > scroll + available {
                            scroll = selected.saturating_add(card_height).saturating_sub(available);
                        }
                        scroll = scroll.min(detail_len.saturating_sub(available));
                    }
                    out.extend(detail.into_iter().skip(scroll).take(available));
                } else {
                    out.extend(detail);
                }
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

pub const MIN_BOARD: usize = 48;
pub const TEAM_PREVIEW: usize = 3;

fn board_status_color(status: &str, t: &Theme) -> crate::theme::Rgba {
    match status {
        "working" | "completed" => t.text.feedback.success.base,
        "failed" | "blocked" | "cancelled" | "rate-limited" => t.text.feedback.error.base,
        "retrying" | "waiting" | "idle" => t.text.feedback.warning.base,
        _ => t.text.muted,
    }
}

fn card_rule(gutter: &str, outer: usize, title: Option<&str>, style: ratatui::style::Style) -> SLine {
    if outer < 2 {
        return SLine::new(vec![seg(short(gutter, 160), style)]);
    }
    let inner = outer - 2;
    let mut middle = String::new();
    if let Some(title) = title {
        middle.push_str("─ ");
        middle.push_str(title);
        middle.push(' ');
    }
    let used = sw(&middle);
    middle.push_str(&"─".repeat(inner.saturating_sub(used)));
    SLine::new(vec![seg(gutter, style), seg("┌", style), seg(short(&middle, inner), style), seg("┐", style)])
}

fn card_bottom(gutter: &str, outer: usize, style: ratatui::style::Style) -> SLine {
    let fill = "─".repeat(outer.saturating_sub(2));
    SLine::new(vec![seg(gutter, style), seg("└", style), seg(fill, style), seg("┘", style)])
}

fn card_row(gutter: &str, outer: usize, contents: Vec<Seg>, border: ratatui::style::Style) -> SLine {
    let inner = outer.saturating_sub(2);
    let content_width = inner.saturating_sub(2);
    let mut clipped = Vec::new();
    let mut used = 0usize;
    for content in contents {
        let left = content_width.saturating_sub(used);
        if left == 0 {
            break;
        }
        let text = short(&content.text, left);
        let cells = sw(&text);
        clipped.push(Seg::new(text, content.style));
        used += cells;
        if cells >= left {
            break;
        }
    }
    if used < content_width {
        clipped.push(Seg::new(" ".repeat(content_width - used), fg(Theme::default().text.base)));
    }
    let mut segs = vec![seg(gutter, border), seg("│ ", border)];
    segs.extend(clipped);
    segs.push(seg(" │", border));
    SLine::new(segs)
}

fn status_segment(agent: &Agent, t: &Theme) -> Seg {
    seg(format!("  {}", clean(agent.status)), fg(board_status_color(agent.status, t)))
}

fn agent_header(agent: &Agent, marker: bool, t: &Theme) -> Vec<Seg> {
    let mut out = Vec::new();
    if marker {
        out.push(seg("▶ ", fg(t.accent(400))));
    }
    out.push(seg(short(&agent.name, 24), bold(fg(t.text.base))));
    let mut secondary = Vec::new();
    if agent.agent != MISSING {
        secondary.push(short(&agent.agent, 14));
    }
    if agent.model != MISSING {
        secondary.push(short(&agent.model, 24));
    }
    if !secondary.is_empty() {
        out.push(seg(format!("  {}", secondary.join(" · ")), fg(t.text.muted)));
    }
    out.push(status_segment(agent, t));
    out
}

fn agent_card(
    agent: &Agent,
    lead: bool,
    last_child: bool,
    selected: bool,
    task: &Task,
    objective: Option<&str>,
    now: i64,
    width: usize,
    t: &Theme,
) -> Vec<SLine> {
    let lead_gutter = "    ";
    let child_top = if last_child { "    └── " } else { "    ├── " };
    let child_body = if last_child { "        " } else { "    │   " };
    let (top_gutter, body_gutter, outer) = if lead {
        (lead_gutter, lead_gutter, width.saturating_sub(5))
    } else {
        (child_top, child_body, width.saturating_sub(9))
    };
    let accent = selected && !lead;
    let border_color = if accent { t.accent(400) } else { t.border };
    let border = fg(border_color);
    let mut out = vec![card_rule(top_gutter, outer, lead.then_some("LEAD"), border)];
    out.push(card_row(body_gutter, outer, agent_header(agent, selected, t), border));
    if lead {
        if let Some(objective) = objective {
            out.push(card_row(
                body_gutter,
                outer,
                vec![seg("goal  ", fg(t.text.muted)), seg(short(&objective, 160), fg(t.text.formfield.base))],
                border,
            ));
        }
        if agent.activity != MISSING {
            let mut contents = vec![seg("last  ", fg(t.text.muted)), seg(short(&agent.activity, 160), fg(t.text.formfield.base))];
            if agent.last_seen > 0 {
                contents.push(seg(format!("  · {}", crate::util::locale::time(agent.last_seen)), fg(t.text.muted)));
            }
            out.push(card_row(body_gutter, outer, contents, border));
        }
    } else {
        if agent.tool == MISSING {
            out.push(card_row(body_gutter, outer, vec![seg("# no tool call in flight", fg(t.text.muted))], border));
        } else {
            let mut contents = vec![seg("> ", fg(t.accent(400))), seg(short(&agent.tool, 24), bold(fg(t.text.base)))];
            if agent.target != MISSING {
                contents.push(seg(format!(" {}", short(&agent.target, 160)), fg(t.text.formfield.base)));
            }
            out.push(card_row(body_gutter, outer, contents, border));
        }
        if !agent.preview.is_empty() {
            for item in agent.preview.iter().take(2) {
                let (prefix, value, color) = match item {
                    Preview::Added(value) => ("+ ", value, t.diff.text_added),
                    Preview::Removed(value) => ("- ", value, t.diff.text_removed),
                    Preview::Hunk(value) => ("", value, t.diff.text_hunk_header),
                    Preview::Context(value) => ("  ", value, t.text.formfield.base),
                };
                out.push(card_row(body_gutter, outer, vec![seg(format!("{prefix}{}", short(value, 160)), fg(color))], border));
            }
        } else if agent.activity != MISSING {
            out.push(card_row(body_gutter, outer, vec![seg(format!("# {}", short(&agent.activity, 160)), fg(t.text.muted))], border));
        }
        let claim = task
            .live_claims(now)
            .into_iter()
            .find(|claim| claim.session_id == agent.session_id)
            .map(|claim| {
                claim
                    .path
                    .strip_prefix(&task.directory)
                    .unwrap_or(&claim.path)
                    .trim_start_matches('/')
                    .to_string()
            });
        let mut meta = vec![seg("● ", fg(board_status_color(agent.status, t)))];
        if agent.tool_started > 0 {
            meta.push(seg(crate::util::locale::time(agent.tool_started), fg(t.text.muted)));
            if agent.tool_state != MISSING {
                meta.push(seg(format!(" · {}", clean(&agent.tool_state)), fg(t.text.muted)));
            }
            if matches!(agent.tool_state.as_str(), "running" | "streaming") && now >= agent.tool_started {
                meta.push(seg(format!(" · {:.1}s", (now - agent.tool_started) as f64 / 1000.0), fg(t.text.muted)));
            }
        } else if agent.last_seen > 0 {
            meta.push(seg(format!("last activity {}", crate::util::locale::time(agent.last_seen)), fg(t.text.muted)));
        } else {
            meta.push(seg(clean(agent.status), fg(t.text.muted)));
        }
        if let Some(claim) = claim {
            meta.push(seg(format!(" · claim {}", short(&claim, 40)), fg(t.text.muted)));
        }
        if agent.delivery != MISSING {
            meta.push(seg(format!(" · inbox {}", clean(&agent.delivery)), fg(t.text.muted)));
        }
        if let Some(receipt) = latest_receipt(task, &agent.session_id) {
            meta.push(seg(format!(" · msg {}", clean(receipt.state)), fg(t.text.muted)));
        }
        out.push(card_row(body_gutter, outer, meta, border));
    }
    out.push(card_bottom(body_gutter, outer, border));
    out
}

fn factory_objective(task: &Task) -> Option<String> {
    (!task.objective.trim().is_empty()).then(|| task.objective.trim().to_string())
}

/// Lead and children rendered as a tree of bounded cards. The selection marker remains on the
/// child the existing controls target; the Lead is never selectable.
pub fn board_lines(
    factory: &crate::app::factory::Factory,
    task: &Task,
    now: i64,
    width: usize,
    t: &Theme,
) -> Vec<SLine> {
    let mut out = Vec::new();
    let objective = factory.team_plan.objective().or_else(|| factory_objective(task));
    if width.saturating_sub(9) < MIN_BOARD {
        if let Some(lead) = &task.lead {
            out.push(line(
                format!("      LEAD  {} · {} · {} · {}", lead.name, lead.agent, lead.model, lead.status),
                fg(t.text.formfield.base),
                width,
            ));
        }
        for (i, agent) in task.agents.iter().enumerate() {
            out.push(line(
                format!("      {}{} · {} · {} · {}", if i == factory.selected_child { "▶ " } else { "" }, agent.name, agent.agent, agent.model, agent.status),
                fg(t.text.formfield.base),
                width,
            ));
            let inbox = if agent.delivery == MISSING { String::new() } else { format!(" · inbox {}", agent.delivery) };
            let receipt = latest_receipt(task, &agent.session_id).map(|r| format!(" · msg {}", clean(r.state))).unwrap_or_default();
            let row = if agent.tool != MISSING {
                format!("        > {} {}{inbox}{receipt}", agent.tool, agent.target)
            } else if agent.activity != MISSING {
                format!("        # {}{inbox}{receipt}", agent.activity)
            } else if agent.delivery != MISSING {
                format!("        # inbox {}{receipt}", agent.delivery)
            } else {
                format!("        # {}{receipt}", agent.status)
            };
            out.push(line(row, fg(t.text.muted), width));
        }
    } else {
        if let Some(lead) = &task.lead {
            out.extend(agent_card(lead, true, false, false, task, objective.as_deref(), now, width, t));
        }
        for (i, agent) in task.agents.iter().enumerate() {
            out.extend(agent_card(
                agent,
                false,
                i + 1 == task.agents.len(),
                i == factory.selected_child,
                task,
                objective.as_deref(),
                now,
                width,
                t,
            ));
        }
    }
    if task.agents.is_empty() && task.lead.is_none() {
        out.push(line(format!("      {MISSING}  no session details available"), fg(t.text.muted), width));
    }
    let actions = [Action::OpenSession, Action::SendMessage, Action::Interrupt, Action::OpenWorktree]
        .map(|action| format!("{} {}", action.key(), action.short_label()));
    out.push(line(format!("    ←→ child · {}", actions.join(" · ")), fg(t.text.muted), width));
    out
}

/// Team plan, board, claims. The plan is capped so it cannot push every card off-screen.
fn detail_lines(factory: &crate::app::factory::Factory, task: &Task, now: i64, width: usize, t: &Theme) -> Vec<SLine> {
    let mut out = Vec::new();
    out.push(line("    Team plan  (.rally/team.md, read-only)", bold(fg(t.text.base)), width));
    match &factory.team_plan {
        TeamPlan::Lines(lines) if !lines.is_empty() => {
            for plan_line in lines.iter().take(TEAM_PREVIEW) {
                out.push(line(format!("      {plan_line}"), fg(t.text.formfield.base), width));
            }
            if lines.len() > TEAM_PREVIEW {
                out.push(line(format!("      … {} more lines (see .rally/team.md)", lines.len() - TEAM_PREVIEW), fg(t.text.muted), width));
            }
        }
        TeamPlan::Lines(_) => out.push(line(format!("      {MISSING}"), fg(t.text.muted), width)),
        TeamPlan::Missing(reason) => out.push(line(format!("      {MISSING}  {reason}"), fg(t.text.muted), width)),
    }
    out.extend(team_task_lines(task, width, t));
    out.extend(team_message_lines(task, width, t));
    out.push(line("    Agents", bold(fg(t.text.base)), width));
    out.extend(board_lines(factory, task, now, width, t));
    out.push(line("    Claims", bold(fg(t.text.base)), width));
    let live = task.live_claims(now);
    if live.is_empty() {
        out.push(line(format!("      {MISSING}"), fg(t.text.muted), width));
    }
    for claim in live {
        let conflict = task.attention.contains("claim conflict") && task.attention.contains(&claim.path);
        out.push(line(
            format!("      {} — {} ({}){}", short(&claim.path, 40), short(&claim.owner, 18), short(&claim.session_id, 16), if conflict { "  ! conflict" } else { "" }),
            fg(if conflict { t.text.feedback.error.base } else { t.text.formfield.base }),
            width,
        ));
    }
    out
}

fn team_task_lines(task: &Task, width: usize, t: &Theme) -> Vec<SLine> {
    let mut out = vec![line("    Team tasks  (read-only snapshot)", bold(fg(t.text.base)), width)];
    if task.team_tasks.is_empty() {
        out.push(line(
            format!("      {MISSING}  team board details unavailable"),
            fg(t.text.muted),
            width,
        ));
        return out;
    }
    for item in &task.team_tasks {
        let owner = item.owner.as_deref().map(clean).unwrap_or_else(|| MISSING.into());
        let owner_session = item.owner_session.as_deref().map(clean).unwrap_or_else(|| MISSING.into());
        out.push(line(
            format!(
                "      #{} [{}] {} · owner {} ({}) · rev {}",
                item.id,
                if item.status.is_empty() { MISSING } else { &item.status },
                short(&item.title, width.saturating_sub(48).max(8)),
                short(&owner, 18),
                short(&owner_session, 18),
                item.revision
            ),
            fg(t.text.formfield.base),
            width,
        ));
        if !item.depends_on.is_empty() {
            let dependencies = item
                .depends_on
                .iter()
                .map(|id| match task.team_tasks.iter().find(|candidate| candidate.id == *id) {
                    Some(candidate) if candidate.status == "complete" => format!("#{id} complete"),
                    Some(candidate) if !candidate.status.is_empty() => format!("#{id} {}", candidate.status),
                    Some(_) => format!("#{id} {MISSING}"),
                    None => format!("#{id} {MISSING}"),
                })
                .collect::<Vec<_>>()
                .join(" · ");
            out.push(line(format!("        depends on {dependencies}"), fg(t.text.muted), width));
        }
        if !item.write_scopes.is_empty() {
            let scopes = item.write_scopes.iter().take(3).map(|path| short(path, 32)).collect::<Vec<_>>().join(", ");
            out.push(line(format!("        scopes {scopes}"), fg(t.text.muted), width));
        }
        if let Some(review) = &item.review {
            let state = if review.status.is_empty() { MISSING } else { &review.status };
            out.push(line(
                format!("        review {state} · {} finding(s)", review.findings.len()),
                fg(t.text.muted),
                width,
            ));
            for finding in review.findings.iter().take(2) {
                let location = finding.path.as_deref().map(clean).map(|path| {
                    if let Some(line) = finding.line {
                        format!("{path}:{line}")
                    } else {
                        path
                    }
                });
                let severity = if finding.severity.is_empty() { MISSING } else { &finding.severity };
                let status = if finding.status.is_empty() { MISSING } else { &finding.status };
                let mut detail = format!("          [{severity}/{status}]");
                if let Some(location) = location {
                    detail.push(' ');
                    detail.push_str(&location);
                }
                if !finding.summary.is_empty() {
                    detail.push_str(" — ");
                    detail.push_str(&finding.summary);
                }
                out.push(line(detail, fg(t.text.feedback.warning.base), width));
            }
            if review.findings.len() > 2 {
                out.push(line(
                    format!("          … {} more findings", review.findings.len() - 2),
                    fg(t.text.muted),
                    width,
                ));
            }
        }
    }
    out
}

/// Directed team messages with the strongest delivery evidence observed for each. The state is
/// printed verbatim; nothing is upgraded to "delivered" from absence.
fn team_message_lines(task: &Task, width: usize, t: &Theme) -> Vec<SLine> {
    let mut out = vec![line("    Team messages  (delivery evidence, read-only)", bold(fg(t.text.base)), width)];
    if task.receipts.is_empty() {
        out.push(line(format!("      {MISSING}  no team message delivery observed"), fg(t.text.muted), width));
        return out;
    }
    for receipt in task.receipts.iter().take(8) {
        let at = if receipt.created > 0 { crate::util::locale::time(receipt.created) } else { MISSING.to_string() };
        let route = format!("{} → {}", short(&clean(&receipt.sender), 14), short(&clean(&receipt.target), 14));
        let detail = if receipt.detail.is_empty() { String::new() } else { format!(" · {}", short(&receipt.detail, 64)) };
        let color = match receipt.state {
            "delivered" => t.text.feedback.success.base,
            "failed" | "cancelled" => t.text.feedback.error.base,
            "queued" | "steered" | "resumed" => t.text.feedback.warning.base,
            _ => t.text.formfield.base,
        };
        out.push(line(format!("      {at}  {route} · {}{detail}", clean(receipt.state)), fg(color), width));
    }
    if task.receipts.len() > 8 {
        out.push(line(format!("      … {} more messages", task.receipts.len() - 8), fg(t.text.muted), width));
    }
    out
}

/// The strongest receipt involving one agent, for the card meta line.
fn latest_receipt<'a>(task: &'a Task, session_id: &str) -> Option<&'a crate::app::factory::DeliveryReceipt> {
    task.receipts.iter().find(|receipt| receipt.sender == session_id || receipt.target == session_id)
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
    let body = lines_with_remote_height(factory, remote, now, leader, area.width as usize, Some(area.height as usize), t);
    for (i, l) in body.iter().take(area.height as usize).enumerate() {
        let y = area.y + i as u16;
        if let Some(bg) = l.bg {
            fill(buf, Rect::new(area.x, y, area.width, 1), bg);
        }
        put_segs(buf, area.x, y, &l.segs, area.width as usize);
    }
}
