//! Factory floor: a read-only view of the task worktrees on the connected server and the agents
//! working in them.
//!
//! Task records and path claims come from `GET /api/rally/factory/snapshot` (read-only, rally's
//! own kv). Agents and the observable timeline come from the TUI's own store: no history fetch, no
//! new transport and no new event type. `.rally/team.md` is read from the local filesystem only.
//! Nothing here writes, and nothing is guessed: a value we cannot observe renders as `—`.

use super::App;
use crate::api::types::{Content, Event, FactoryBoardTask, FactorySnapshot, Message, SessionInfo};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Rendered where no value is available.
pub const MISSING: &str = "—";

/// `.rally/team.md`, relative to a task's worktree. Read-only, never executed.
pub const TEAM_FILE: &str = ".rally/team.md";
/// Dialog purposes for the two confirmed F3 controls. Kept here so `input.rs` can route outcomes
/// without a second source of truth.
pub const FACTORY_SEND_PURPOSE: &str = "factory-send";
pub const FACTORY_INTERRUPT_PURPOSE: &str = "factory-interrupt";
/// Above this size the file is not read into the view.
pub const TEAM_LIMIT: usize = 64 * 1024;
/// How many timeline entries may accumulate while the tab is mounted.
const TIMELINE_CAP: usize = 2000;
/// How many delivery receipts one task keeps for the panel.
pub const RECEIPT_CAP: usize = 16;

/// Markers a rendered string must never carry (defense in depth, even though the floor is local).
pub const SECRET_MARKERS: [&str; 12] = [
    "authtoken",
    "auth_token",
    "access_token",
    "api_key",
    "apikey",
    "private_key",
    "privatekey",
    "turn_offer",
    "turnoffer",
    "secret",
    "password",
    "credential",
];

/// Every string shown by the view passes through this before it reaches a buffer. A whole line is
/// replaced, rather than a value scrubbed in place: a secret-shaped key can be followed by anything.
pub fn clean(text: &str) -> String {
    let text = strip_terminal_controls(text);
    let lower = text.to_ascii_lowercase();
    if SECRET_MARKERS.iter().any(|m| lower.contains(m)) {
        "<redacted>".into()
    } else {
        text
    }
}

fn strip_terminal_controls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    let mut esc = false;
                    for c in chars.by_ref() {
                        if c == '\u{7}' || (esc && c == '\\') {
                            break;
                        }
                        esc = c == '\u{1b}';
                    }
                }
                _ => {}
            }
        } else if !ch.is_control() || ch == '\n' || ch == '\t' {
            out.push(ch);
        }
    }
    out
}

/// The notice shown when the connected machine cannot report a floor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// `404`/`501`: the peer's rally has no factory route. An empty floor, not an error.
    TooOld,
    /// Anything else: retryable.
    Failed(String),
}

impl Notice {
    pub fn message(&self) -> String {
        match self {
            Notice::TooOld => "This machine's rally is too old to report the factory floor. Upgrade rally there.".into(),
            Notice::Failed(e) => format!("Could not read the factory floor: {e}"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Claim {
    /// Root session that owns the task this claim belongs to.
    pub root: String,
    /// Absolute path the claim covers.
    pub path: String,
    pub owner: String,
    pub session_id: String,
    /// Epoch milliseconds; live only while this is in the future.
    pub expires: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Preview {
    Added(String),
    Removed(String),
    Hunk(String),
    Context(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub name: String,
    pub session_id: String,
    pub agent: String,
    pub model: String,
    pub status: &'static str,
    pub tool: String,
    pub tool_state: String,
    pub target: String,
    pub preview: Vec<Preview>,
    /// Latest structured pending-inbox state, if any.
    pub delivery: String,
    pub activity: String,
    pub last_seen: i64,
    pub tool_started: i64,
}

/// One directed team message's delivery evidence, gathered only from rally-owned state.
///
/// `state` is the strongest observed fact for the message id and is never upgraded past what the
/// data proves: `queued`/`steered` while it is still in the recipient's inbox, `resumed`/`steered`
/// from the sender's tool receipt, `delivered` once the message is in the transcript, `cancelled`
/// or `failed` when delivery did not happen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeliveryReceipt {
    pub id: String,
    pub sender: String,
    pub target: String,
    pub state: &'static str,
    /// Error text, only for `failed`.
    pub detail: String,
    pub created: i64,
}

impl DeliveryReceipt {
    /// Higher wins when several sources describe the same message id.
    fn rank(&self) -> u8 {
        match self.state {
            "delivered" => 5,
            "cancelled" => 4,
            "failed" => 3,
            "queued" | "steered" => 2,
            "resumed" => 1,
            _ => 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    /// Root session the task record belongs to.
    pub root: String,
    /// The worktree directory: the row's identity and the join key for agents.
    pub directory: String,
    pub slug: String,
    pub objective: String,
    pub machine: String,
    pub branch: String,
    pub claims: Vec<Claim>,
    pub diffstat: String,
    pub attention: String,
    /// The task root's session, separate from children so controls never target the Lead.
    pub lead: Option<Agent>,
    pub agents: Vec<Agent>,
    /// Root-scoped team rows projected by newer servers; empty on older peers.
    pub team_tasks: Vec<FactoryBoardTask>,
    /// Team message delivery evidence, newest first. Empty when none was observed.
    pub receipts: Vec<DeliveryReceipt>,
}

impl Task {
    pub fn running(&self) -> usize {
        self.lead.iter().chain(self.agents.iter()).filter(|a| a.status == "working").count()
    }

    pub fn idle(&self) -> usize {
        self.lead.iter().chain(self.agents.iter()).filter(|a| a.status == "idle").count()
    }

    pub fn agent_mut(&mut self, session_id: &str) -> Option<&mut Agent> {
        self.lead
            .iter_mut()
            .chain(self.agents.iter_mut())
            .find(|a| a.session_id == session_id)
    }

    /// Claims still live at `now`, sorted by path. Expired claims are never shown.
    pub fn live_claims(&self, now: i64) -> Vec<&Claim> {
        let mut live: Vec<&Claim> = self.claims.iter().filter(|c| c.expires > now).collect();
        live.sort_by(|a, b| a.path.cmp(&b.path));
        live
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub tasks: Vec<Task>,
}

/// One floor line after presentation rules are applied, so the `—` degradation is testable
/// without a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub slug: String,
    pub objective: String,
    pub machine: String,
    pub branch: String,
    pub worktree: String,
    pub agents: String,
    pub diffstat: String,
    pub claims: String,
    pub attention: String,
}

/// Where an observed entry came from. F2 renders `local` for everything; the raw variant is kept in
/// the model so a later phase can render remote provenance without another data-model change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Provenance {
    Local,
    Remote(String),
}

impl Provenance {
    pub fn raw(&self) -> &str {
        match self {
            Provenance::Local => "local",
            Provenance::Remote(machine) => machine,
        }
    }
}

/// A control action the floor can take on a task's child sessions. Every variant is disabled for a
/// task whose server is not this machine: remote rows are read-only and never dispatch a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Focus the selected child's session in this TUI (local navigation, never a tool call).
    OpenSession,
    /// Change this TUI's home directory to the task worktree (`App::set_home_location`).
    OpenWorktree,
    /// Ask the selected child to take a user-typed message (the `send_message` path).
    SendMessage,
    /// Stop the selected child's current turn (the `interrupt_agent` path).
    Interrupt,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::OpenSession => "open session",
            Action::OpenWorktree => "open worktree",
            Action::SendMessage => "send message",
            Action::Interrupt => "interrupt",
        }
    }

    /// The unmodified key that invokes this action while a task row is selected.
    pub fn key(self) -> &'static str {
        match self {
            Action::OpenSession => "o",
            Action::OpenWorktree => "w",
            Action::SendMessage => "m",
            Action::Interrupt => "x",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Action::OpenSession => "open",
            Action::OpenWorktree => "worktree",
            Action::SendMessage => "message",
            Action::Interrupt => "interrupt",
        }
    }
}

/// Why an F3 action cannot run. Returned as data so the view can show the reason without owning any
/// control logic, and so a refused key can explain itself in a toast.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Disabled {
    /// The task lives on a peer: opening a local route or sending a control request would target the
    /// wrong machine.
    Remote,
    /// The selected task has no child session in this TUI's store.
    NoChild,
    /// No child is selected in the task's agent list.
    NoSelection,
}

impl Disabled {
    pub fn message(&self) -> String {
        match self {
            Disabled::Remote => "Controls are unavailable for a machine other than this one; this row is read-only.".into(),
            Disabled::NoChild => "This task has no child session to control.".into(),
            Disabled::NoSelection => "Select a child session first.".into(),
        }
    }
}

/// One observable thing in the expanded task's timeline. `text` is already redacted; `seq` is the
/// discovery order, used to keep equal timestamps deterministic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineEntry {
    pub session_id: String,
    /// Epoch milliseconds from the message or event, never a render-time clock.
    pub timestamp: i64,
    /// Short label shown in the view (`prose`, `tool`, `inbox`, `step`, ...).
    pub kind: &'static str,
    pub text: String,
    pub provenance: Provenance,
    pub seq: usize,
}

/// Parse the proposed invalidation-only event shape. The update carries no mutable task payload;
/// its root and revision only identify which snapshot revision prompted a refetch.
pub fn factory_team_board_update(ev: &Event) -> Option<crate::api::types::FactoryTeamBoardUpdate> {
    if ev.kind != crate::api::types::FACTORY_TEAM_BOARD_UPDATED {
        return None;
    }
    let update = serde_json::from_value::<crate::api::types::FactoryTeamBoardUpdate>(ev.data.clone()).ok()?;
    (!update.root_session_id.is_empty()).then_some(update)
}

fn entry(session_id: &str, timestamp: i64, kind: &'static str, text: impl Into<String>) -> TimelineEntry {
    TimelineEntry { session_id: session_id.into(), timestamp, kind, text: clean(&text.into()), provenance: Provenance::Local, seq: 0 }
}

/// Stable chronological order: timestamp first, discovery order next, then the entry's own fields so
/// two sources that happen to share a `seq` still have one deterministic order.
pub fn sort_entries(entries: &mut [TimelineEntry]) {
    entries.sort_by(|a, b| {
        a.timestamp
            .cmp(&b.timestamp)
            .then(a.seq.cmp(&b.seq))
            .then(a.kind.cmp(b.kind))
            .then(a.session_id.cmp(&b.session_id))
            .then(a.text.cmp(&b.text))
    });
}

/// Collapse a tool input/result the way the transcript does (first lines, bounded characters), so a
/// hostile or verbose payload cannot flood the floor. `"…"` marks every truncation.
fn preview(value: &str) -> String {
    crate::ui::transcript::collapse_tool_output(value, 2, 160).0
}

fn json_preview(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => preview(s),
        other => preview(&other.to_string()),
    }
}

pub const PREVIEW_LINES: usize = 2;
pub const PREVIEW_WIDTH: usize = 160;

fn bounded_clean(value: &str) -> String {
    crate::util::locale::truncate_width(&clean(value), PREVIEW_WIDTH)
}

/// Extract only structured tool-input facts. Raw partial JSON strings are deliberately ignored.
pub fn tool_facts(tool: &crate::api::types::ToolPart) -> (String, Vec<Preview>) {
    let Some(input) = tool.state.input.as_object() else { return (MISSING.into(), Vec::new()) };
    let mut target = ["filePath", "command", "pattern", "path", "url", "description"]
        .into_iter()
        .find_map(|key| input.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string));
    if target.is_none()
        && let Some(patch) = input.get("patchText").and_then(Value::as_str)
    {
        target = patch.lines().find_map(|line| {
            let line = line.trim();
            ["*** Add File: ", "*** Update File: ", "*** Delete File: "]
                .into_iter()
                .find_map(|prefix| line.strip_prefix(prefix).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
        });
    }
    if target.is_none() {
        target = input.iter().find_map(|(key, value)| {
            (!["content", "oldString", "newString", "patchText"].contains(&key.as_str()))
                .then(|| value.as_str())
                .flatten()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
    }
    let target = target.map(|s| bounded_clean(&s)).unwrap_or_else(|| MISSING.into());

    let mut preview = Vec::new();
    if tool.name == "write" {
        if let Some(content) = input.get("content").and_then(Value::as_str) {
            preview.extend(
                content
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .take(PREVIEW_LINES)
                    .map(|line| Preview::Added(bounded_clean(line))),
            );
        }
    } else if tool.name == "edit" {
        for (key, kind) in [("oldString", Preview::Removed as fn(String) -> Preview), ("newString", Preview::Added)] {
            if let Some(value) = input.get(key).and_then(Value::as_str).and_then(|s| s.lines().find(|line| !line.trim().is_empty())) {
                preview.push(kind(bounded_clean(value)));
            }
        }
    } else if let Some(patch) = input.get("patchText").and_then(Value::as_str) {
        preview.extend(
            patch
                .lines()
                .filter(|line| !line.starts_with("*** "))
                .take(PREVIEW_LINES)
                .map(|line| {
                    let (kind, text): (fn(String) -> Preview, &str) = if line.starts_with("@@") {
                        (Preview::Hunk as fn(String) -> Preview, line)
                    } else if let Some(text) = line.strip_prefix('+') {
                        (Preview::Added, text)
                    } else if let Some(text) = line.strip_prefix('-') {
                        (Preview::Removed, text)
                    } else {
                        (Preview::Context, line)
                    };
                    kind(bounded_clean(text))
                }),
        );
    }
    (target, preview)
}

fn agent_from_session(s: &SessionInfo, active: &HashMap<String, bool>, now: i64) -> Agent {
    let name = s
        .metadata
        .as_ref()
        .and_then(|m| m.get("agentName"))
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| clean(&s.display_label()));
    Agent {
        name,
        session_id: s.id.clone(),
        agent: s.agent.as_deref().map(clean).unwrap_or_else(|| MISSING.into()),
        model: s.model.as_ref().map(|m| clean(&format!("{}/{}", m.provider_id, m.id))).unwrap_or_else(|| MISSING.into()),
        status: if active.get(&s.id).copied().unwrap_or(false) || busy(s, now) { "working" } else { "unknown" },
        tool: MISSING.into(),
        tool_state: MISSING.into(),
        target: MISSING.into(),
        preview: Vec::new(),
        delivery: MISSING.into(),
        activity: MISSING.into(),
        last_seen: 0,
        tool_started: 0,
    }
}

/// Which panels an expanded row shows, and where unmodified ↑↓ goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Focus {
    #[default]
    Detail,
    Timeline,
}

/// The read-only contents of `.rally/team.md`, or why it is unavailable on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TeamPlan {
    /// Redacted lines, already bounded by [`TEAM_LIMIT`] and by a line cap.
    Lines(Vec<String>),
    Missing(&'static str),
}

impl Default for TeamPlan {
    fn default() -> Self {
        TeamPlan::Missing("team plan unavailable on this machine")
    }
}

impl TeamPlan {
    pub fn objective(&self) -> Option<String> {
        let Self::Lines(lines) = self else { return None };
        lines.iter().find_map(|line| {
            let trimmed = line.trim();
            let (key, value) = trimmed.split_once(':')?;
            (key.trim_start_matches('-').trim().eq_ignore_ascii_case("objective"))
                .then(|| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
    }
}

/// Pure: turn bytes from a team file into bounded, redacted display lines. Bytes (not a path) so the
/// size cap and redaction are testable without a filesystem or a clock. Text is only ever shown as
/// prose: nothing here executes, parses or obeys it.
pub fn team_plan_from_bytes(bytes: &[u8], local: bool) -> TeamPlan {
    if !local {
        return TeamPlan::Missing("team plan unavailable on this machine");
    }
    if bytes.len() > TEAM_LIMIT {
        return TeamPlan::Missing("team plan is larger than 64 KiB");
    }
    let Ok(text) = std::str::from_utf8(bytes) else { return TeamPlan::Missing("team plan is not text") };
    let lines: Vec<String> = text.lines().take(200).map(clean).collect();
    TeamPlan::Lines(lines)
}

/// Read a task's `.rally/team.md` on **this** machine only. A remote server's path means nothing to
/// the local TUI, so it degrades to a note rather than guessing or reading a local lookalike.
pub fn read_team_plan(directory: &str, local: bool) -> TeamPlan {
    if !local {
        return TeamPlan::Missing("team plan unavailable on this machine");
    }
    if directory.is_empty() {
        return TeamPlan::Missing("team plan unavailable on this machine");
    }
    let path = Path::new(directory).join(TEAM_FILE);
    // Check the size before reading so an enormous file never becomes an enormous allocation.
    match std::fs::metadata(&path) {
        Ok(meta) if meta.len() as usize > TEAM_LIMIT => return TeamPlan::Missing("team plan is larger than 64 KiB"),
        Ok(_) => {}
        Err(_) => return TeamPlan::Missing("team plan unavailable on this machine"),
    }
    match std::fs::read(&path) {
        Ok(bytes) => team_plan_from_bytes(&bytes, local),
        Err(_) => TeamPlan::Missing("team plan unavailable on this machine"),
    }
}

#[derive(Clone, Debug, Default)]
pub struct Factory {
    pub snapshot: Snapshot,
    pub selected: usize,
    pub expanded: bool,
    /// A snapshot request is in flight.
    pub loading: bool,
    /// Why the floor is empty, when the machine could not report one.
    pub notice: Option<Notice>,
    /// Which half of the expanded detail owns ↑↓.
    pub focus: Focus,
    /// Where the timeline view starts.
    pub timeline_scroll: usize,
    /// Vertical offset into expanded detail content; ↑↓ scroll it while Detail is focused.
    pub detail_scroll: usize,
    /// Redacted lines from the selected task's `.rally/team.md`, or a note.
    pub team_plan: TeamPlan,
    /// Which child of the selected task the F3 controls act on (index into `Task.agents`).
    pub selected_child: usize,
    /// Message parts already in the store, rebuilt on expand/refresh.
    message_entries: Vec<TimelineEntry>,
    /// Events that arrived while the tab was mounted, appended by `App::on_event`.
    event_entries: Vec<TimelineEntry>,
}

impl Factory {
    pub fn selected_task(&self) -> Option<&Task> {
        self.snapshot.tasks.get(self.selected)
    }

    pub fn selected_task_mut(&mut self) -> Option<&mut Task> {
        self.snapshot.tasks.get_mut(self.selected)
    }

    /// Message-derived and event-derived entries in one stable order. An event that happens to
    /// equal a message-derived entry (same session, time, kind and text) is shown once.
    pub fn timeline(&self) -> Vec<TimelineEntry> {
        let mut out = self.message_entries.clone();
        for e in &self.event_entries {
            if !out.contains(e) {
                out.push(e.clone());
            }
        }
        sort_entries(&mut out);
        out
    }

    fn clear_detail(&mut self) {
        self.focus = Focus::Detail;
        self.timeline_scroll = 0;
        self.detail_scroll = 0;
        self.team_plan = TeamPlan::Missing("team plan unavailable on this machine");
        self.selected_child = 0;
        self.message_entries.clear();
        self.event_entries.clear();
    }

    /// Why `action` cannot run on the selected task right now. Remote rows are refused for every
    /// action, including local navigation: a session or worktree shown by a peer is not ours to open.
    pub fn action_disabled(&self, action: Action, local: bool) -> Option<Disabled> {
        if !local {
            return Some(Disabled::Remote);
        }
        let task = self.selected_task()?;
        if task.agents.is_empty() {
            return Some(Disabled::NoChild);
        }
        if action != Action::OpenWorktree && self.selected_child >= task.agents.len() {
            return Some(Disabled::NoSelection);
        }
        None
    }

    /// Session ID of the child the controls act on. `task.agents[selected_child]` is built from the
    /// session store by [`enrich_agents`], so its `session_id` is the same ID `send_message` resolves.
    pub fn selected_child_id(&self) -> Option<&str> {
        let task = self.selected_task()?;
        task.agents.get(self.selected_child).map(|a| a.session_id.as_str())
    }
}

impl App {
    /// Open the floor from any route; `esc` returns to the route it was opened from **on the
    /// machine it was opened on**.
    pub fn open_factory(&mut self) {
        if !matches!(self.route, crate::Route::Factory) {
            self.previous_route.insert(self.host.key(), self.route.clone());
        }
        self.factory = Factory { loading: true, ..Default::default() };
        self.navigate(crate::Route::Factory);
        self.load_factory();
    }

    pub fn close_factory(&mut self) {
        // Only this machine's entry: a floor opened on A and closed on B returns to B's own
        // route (Home if it has none), never to A's.
        let back = self.previous_route.remove(&self.host.key()).unwrap_or(crate::Route::Home);
        self.navigate(back);
    }

    /// Ask the connected server for its floor. Best effort: a failure becomes a notice, never a
    /// crash, and an older peer is an empty floor rather than an error.
    pub fn load_factory(&mut self) {
        self.factory.loading = true;
        self.factory.notice = None;
        self.dirty = true;
        let client = self.client.clone();
        self.spawn(async move { client.factory_snapshot().await }, |app, r| app.factory_loaded(r));
    }

    fn factory_loaded(&mut self, result: anyhow::Result<FactorySnapshot>) {
        self.factory.loading = false;
        match result {
            Ok(wire) => {
                let now = self.now();
                self.factory.snapshot = from_wire(&wire, &self.store, now);
                self.factory.notice = None;
            }
            Err(e) => {
                self.factory.snapshot = Snapshot::default();
                self.factory.notice = Some(match too_old(&e) {
                    true => Notice::TooOld,
                    false => Notice::Failed(crate::api::error_message(&e)),
                });
            }
        }
        if self.factory.selected >= self.factory.snapshot.tasks.len() {
            self.factory.selected = self.factory.snapshot.tasks.len().saturating_sub(1);
        }
        if self.factory.expanded {
            self.refresh_factory_detail();
        }
        self.dirty = true;
    }

    /// Rebuild the expanded task's detail from what the store already holds. No network read, no
    /// history fetch: entries are the messages we have seen in this TUI session plus events that
    /// arrived while the tab was mounted.
    pub fn refresh_factory_detail(&mut self) {
        let Some(task) = self.factory.selected_task().cloned() else {
            self.factory.clear_detail();
            return;
        };
        self.factory.team_plan = read_team_plan(&task.directory, self.on_this_machine());
        if task.objective.is_empty()
            && let Some(objective) = self.factory.team_plan.objective()
            && let Some(current) = self.factory.selected_task_mut()
        {
            current.objective = objective;
        }
        self.factory.timeline_scroll = 0;
        // Agent cards also come from the store: refresh them so status/tool/activity are current.
        let now = self.now();
        enrich_agents(&mut self.factory.snapshot, &self.store, now);
        self.factory.selected_child = self.factory.selected_child.min(task.agents.len().saturating_sub(1));
        let sessions = task_sessions(&self.store, &task);
        let messages: Vec<(String, &[Message])> = sessions.iter().map(|id| (id.clone(), self.store.messages(id))).collect();
        self.factory.message_entries = entries_from_messages(&messages);
    }

    /// Append an observable event to the mounted timeline. Called from `App::on_event`, after the
    /// store applied it, so the entry uses the event's own timestamp rather than a render clock.
    pub fn factory_on_event(&mut self, ev: &Event) {
        if !matches!(self.route, crate::Route::Factory) {
            return;
        }
        if let Some(_update) = factory_team_board_update(ev) {
            self.load_factory();
            return;
        }
        if !self.factory.expanded {
            return;
        }
        let Some(task) = self.factory.selected_task().cloned() else { return };
        let Some(sid) = ev.session_id() else { return };
        // A team member may run outside the task worktree; its message still belongs to the task
        // when the event names the task root or an inbox id the floor already shows.
        let team_root = inbox_team_root(ev);
        let inbox_ev = inbox_id(ev);
        if !task_sessions(&self.store, &task).iter().any(|s| s == sid)
            && team_root != Some(task.root.as_str())
            && !inbox_ev.is_some_and(|id| task.receipts.iter().any(|receipt| receipt.id == id))
        {
            return;
        }
        let now = self.now();
        // Re-derive only the affected session's evidence: a streaming delta must not rescan the team.
        let receipts = store_receipts(sid, &self.store);
        if let Some(task) = self.factory.selected_task_mut() {
            if let Some(agent) = task.agent_mut(sid) {
                enrich_agent(agent, &self.store, now);
            }
            for receipt in receipts {
                merge_receipt(&mut task.receipts, receipt);
            }
            apply_inbox_event(task, ev);
            task.receipts.sort_by(|a, b| b.created.cmp(&a.created).then(a.id.cmp(&b.id)));
            task.receipts.truncate(RECEIPT_CAP);
            self.dirty = true;
        }
        let Some(e) = entry_from_event(ev) else { return };
        if self.factory.event_entries.contains(&e) {
            return;
        }
        self.factory.event_entries.push(e);
        if self.factory.event_entries.len() > TIMELINE_CAP {
            let excess = self.factory.event_entries.len() - TIMELINE_CAP;
            self.factory.event_entries.drain(..excess);
        }
    }

    /// Run one F3 control against the selected task. Refusals are surfaced as an info toast with the
    /// reason; a remote row never reaches a request or a local route change.
    pub fn factory_action(&mut self, action: Action) {
        let local = self.on_this_machine();
        if let Some(why) = self.factory.action_disabled(action, local) {
            self.info(&why.message());
            return;
        }
        let task = self.factory.selected_task().cloned().expect("action_disabled checked the task");
        match action {
            Action::OpenSession => {
                let sid = self.factory.selected_child_id().expect("action_disabled checked the selection").to_string();
                self.close_factory();
                self.navigate(self.session_route(sid));
            }
            Action::OpenWorktree => {
                let dir = task.directory.clone();
                self.close_factory();
                self.set_home_location(&dir);
            }
            Action::SendMessage => self.open_factory_send_prompt(),
            Action::Interrupt => self.open_factory_interrupt_confirm(),
        }
    }

    /// Ask for a message with a Prompt dialog, then send it through the same HTTP endpoint the
    /// `send_message` control tool backs: `POST /api/session/{id}/prompt` with `resume=true`. The
    /// text is whatever the person typed; no text is ever invented or taken from a tool result.
    fn open_factory_send_prompt(&mut self) {
        use crate::ui::dialog::{Body, Dialog, PromptDialog};
        let sid = self.factory.selected_child_id().unwrap_or("").to_string();
        let name = self.factory.selected_task().and_then(|t| t.agents.get(self.factory.selected_child)).map(|a| a.name.clone()).unwrap_or_else(|| sid.clone());
        let mut d = Dialog::new(FACTORY_SEND_PURPOSE, Body::Prompt(PromptDialog::new(
            "Send message to child",
            "Message",
            "",
        )));
        d.data = serde_json::json!({ "session": sid, "name": name });
        self.open_dialog(d);
    }

    /// Confirm before stopping the selected child's current turn. This is the `interrupt_agent`
    /// path: `POST /api/session/{id}/interrupt?resume=false` stops the turn without touching inbox.
    fn open_factory_interrupt_confirm(&mut self) {
        use crate::ui::dialog::{Body, Dialog};
        let sid = self.factory.selected_child_id().unwrap_or("").to_string();
        let name = self.factory.selected_task().and_then(|t| t.agents.get(self.factory.selected_child)).map(|a| a.name.clone()).unwrap_or_else(|| sid.clone());
        let mut d = Dialog::new(FACTORY_INTERRUPT_PURPOSE, Body::Confirm {
            title: "Interrupt child?".into(),
            message: format!("Stop {name}'s current turn? Its inbox is left alone."),
            confirm: false,
        });
        d.data = serde_json::json!({ "session": sid, "name": name });
        self.open_dialog(d);
    }

    /// The floor's own keys. Unmodified navigation, `r` to refresh, Enter to expand, Tab to switch
    /// the expanded detail's panel, Esc to collapse then leave. Modified keys fall through so
    /// global bindings keep working.
    pub fn factory_key(&mut self, s: &crate::keymap::Stroke) -> bool {
        if !matches!(self.route, crate::Route::Factory) || !self.dialogs.is_empty() || !self.pending_keys.is_empty() {
            return false;
        }
        if s.ctrl || s.meta || s.super_ || s.hyper {
            return false;
        }
        let n = self.factory.snapshot.tasks.len();
        match s.name.as_str() {
            "down" | "j" if n > 0 && self.factory.focus == Focus::Timeline && self.factory.expanded => {
                self.factory.timeline_scroll = self.factory.timeline_scroll.saturating_add(1);
            }
            "up" | "k" if n > 0 && self.factory.focus == Focus::Timeline && self.factory.expanded => {
                self.factory.timeline_scroll = self.factory.timeline_scroll.saturating_sub(1);
            }
            "down" | "j" if n > 0 && self.factory.focus == Focus::Detail && self.factory.expanded => {
                self.factory.detail_scroll = self.factory.detail_scroll.saturating_add(1);
            }
            "up" | "k" if n > 0 && self.factory.focus == Focus::Detail && self.factory.expanded => {
                self.factory.detail_scroll = self.factory.detail_scroll.saturating_sub(1);
            }
            "down" | "j" if n > 0 => {
                self.factory.selected = (self.factory.selected + 1).min(n - 1);
                self.factory.expanded = false;
                self.factory.clear_detail();
            }
            "up" | "k" if n > 0 => {
                self.factory.selected = self.factory.selected.saturating_sub(1);
                self.factory.expanded = false;
                self.factory.clear_detail();
            }
            "return" if n > 0 => {
                self.factory.expanded = !self.factory.expanded;
                if self.factory.expanded {
                    self.refresh_factory_detail();
                } else {
                    self.factory.clear_detail();
                }
            }
            // Plain `tab` / `shift+tab` toggle the two expanded panels. `tab` is bound in dialogs,
            // autocomplete and panel/diff views, but those are different routes/modal states: this
            // arm runs only on Route::Factory with no dialog and no pending leader sequence.
            "tab" | "backtab" if self.factory.expanded => {
                self.factory.focus = match self.factory.focus {
                    Focus::Detail => Focus::Timeline,
                    Focus::Timeline => Focus::Detail,
                };
                self.factory.timeline_scroll = 0;
                self.factory.detail_scroll = 0;
            }
            // F3 controls. They need an expanded detail (a selected child); every action is
            // gated by `factory_action` on `on_this_machine()`, so a remote row cannot dispatch
            // a control to the peer or navigate to a session/worktree that is not local.
            "o" if self.factory.expanded => self.factory_action(Action::OpenSession),
            "w" if self.factory.expanded => self.factory_action(Action::OpenWorktree),
            "m" if self.factory.expanded => self.factory_action(Action::SendMessage),
            "x" if self.factory.expanded => self.factory_action(Action::Interrupt),
            // Move the child selection in the expanded detail's agent list.
            "left" | "h" if self.factory.expanded => {
                self.factory.selected_child = self.factory.selected_child.saturating_sub(1);
            }
            "right" | "l" if self.factory.expanded => {
                let n = self.factory.selected_task().map(|t| t.agents.len()).unwrap_or(0);
                if n > 0 {
                    self.factory.selected_child = (self.factory.selected_child + 1).min(n - 1);
                }
            }
            "r" => {
                self.load_factory();
                self.refresh_remote_factory();
            },
            // Esc retains F1's return-to-prior-route when no detail is open; with one open it first
            // collapses the detail, so a second Esc is needed to leave.
            "escape" if self.factory.expanded => {
                self.factory.expanded = false;
                self.factory.clear_detail();
            }
            "escape" => self.close_factory(),
            // A printable key is not a floor key, and it must not land in a prompt the floor covers.
            _ if s.is_char().is_some() => {}
            _ => return false,
        }
        self.dirty = true;
        true
    }
}

/// `404`/`501` with `tag = "ServiceUnavailable"`: the peer has no factory route.
pub fn too_old(e: &anyhow::Error) -> bool {
    let Some(api) = e.downcast_ref::<crate::api::ApiError>() else { return false };
    matches!(api.status, 404 | 501)
}

/// Sessions that belong to a task: the Lead (task root) and every session running in the task's
/// worktree — the same directory grouping F1 uses for agents. Sorted and deduplicated so equal
/// timestamps have a deterministic source order.
pub fn task_sessions(store: &crate::store::Store, task: &Task) -> Vec<String> {
    let mut ids = vec![task.root.clone()];
    if !task.directory.is_empty() {
        for (id, s) in &store.sessions {
            if s.location.directory == task.directory {
                ids.push(id.clone());
            }
        }
    }
    // Team members can run outside the task worktree; their messages are still the task's.
    for receipt in &task.receipts {
        ids.push(receipt.sender.clone());
        ids.push(receipt.target.clone());
    }
    for item in &task.team_tasks {
        if let Some(owner) = &item.owner_session {
            ids.push(owner.clone());
        }
    }
    ids.retain(|id| !id.is_empty());
    ids.sort();
    ids.dedup();
    ids
}

/// Map the server's snapshot to the floor. Agents come from the session store, grouped by the
/// worktree directory a child session runs in; claims attach only to their own task.
pub fn from_wire(wire: &FactorySnapshot, store: &crate::store::Store, now: i64) -> Snapshot {
    let parents: HashMap<&str, &str> = store.sessions.iter().map(|(id, s)| (id.as_str(), s.location.directory.as_str())).collect();
    let children: Vec<&SessionInfo> = store
        .session_list()
        .into_iter()
        .filter(|s| {
            let parent = s.parent_id.as_deref().and_then(|p| parents.get(p)).copied().unwrap_or("");
            !s.location.directory.is_empty() && s.location.directory != parent
        })
        .collect();
    let permissions: HashSet<String> = store.permissions.iter().filter(|(_, l)| !l.is_empty()).map(|(id, _)| id.clone()).collect();
    let forms: HashSet<String> = store.forms.iter().filter(|(_, l)| !l.is_empty()).map(|(id, _)| id.clone()).collect();
    let mut snap = map_wire(wire, &children, &store.active, &permissions, &forms, now);
    for task in &mut snap.tasks {
        task.lead = store.sessions.get(&task.root).map(|s| agent_from_session(s, &store.active, now));
    }
    enrich_agents(&mut snap, store, now);
    snap
}

/// Pure mapping from a wire snapshot plus the sessions that live in each worktree.
pub fn map_wire(
    wire: &FactorySnapshot,
    sessions: &[&SessionInfo],
    active: &HashMap<String, bool>,
    permissions: &HashSet<String>,
    forms: &HashSet<String>,
    now: i64,
) -> Snapshot {
    let mut by_dir: HashMap<&str, Vec<&SessionInfo>> = HashMap::new();
    for s in sessions {
        by_dir.entry(s.location.directory.as_str()).or_default().push(s);
    }
    let mut tasks: Vec<Task> = wire
        .tasks
        .iter()
        .filter(|t| !t.directory.is_empty())
        .map(|t| {
            let mut agents = Vec::new();
            let mut attention: Option<String> = None;
            let mut failed = false;
            for s in by_dir.get(t.directory.as_str()).map(Vec::as_slice).unwrap_or(&[]) {
                let running = active.get(&s.id).copied().unwrap_or(false) || busy(s, now);
                failed |= s.outcome.as_deref() == Some("failed");
                if permissions.contains(&s.id) {
                    attention = Some("permission needed".into());
                } else if forms.contains(&s.id) && attention.is_none() {
                    attention = Some("question pending".into());
                }
                let mut agent = agent_from_session(s, active, now);
                if running {
                    agent.status = "working";
                }
                if permissions.contains(&s.id) || forms.contains(&s.id) {
                    agent.status = "blocked";
                }
                agents.push(agent);
            }
            let mut claims: Vec<Claim> = wire
                .claims
                .iter()
                .filter(|c| c.root == t.root && path_inside(&c.path, &t.directory))
                .map(|c| Claim {
                    root: c.root.clone(),
                    path: c.path.clone(),
                    owner: c.owner.clone(),
                    session_id: c.session_id.clone(),
                    expires: c.expires as i64,
                })
                .collect();
            claims.sort_by(|a, b| a.path.cmp(&b.path));
            let live: Vec<&Claim> = claims.iter().filter(|c| c.expires > now).collect();
            if let Some(c) = conflict(&live) {
                attention = Some(format!("claim conflict: {}", c.path));
            } else if failed && attention.is_none() {
                attention = Some("failed turn".into());
            }
            Task {
                root: t.root.clone(),
                directory: t.directory.clone(),
                slug: if t.slug.is_empty() { MISSING.to_string() } else { t.slug.clone() },
                objective: String::new(),
                machine: "local".into(),
                branch: if t.branch.is_empty() { MISSING.to_string() } else { t.branch.clone() },
                claims,
                // F2: no diffstat read seam exists in the store/server; degrade with `—` rather
                // than adding a new endpoint solely for it.
                diffstat: String::new(),
                attention: attention.unwrap_or_default(),
                lead: None,
                agents,
                team_tasks: t.team_tasks.clone(),
                receipts: Vec::new(),
            }
        })
        .collect();
    // `teamBoards` is generation-scoped and independent of worktree records. Preserve an open
    // board as a synthetic floor row when no task-worktree record exists for its root.
    let worktree_roots: HashSet<&str> = wire
        .tasks
        .iter()
        .filter(|task| !task.directory.is_empty())
        .map(|task| task.root.as_str())
        .collect();
    for board in wire.team_boards.iter().filter(|board| board.status == "open") {
        if worktree_roots.contains(board.root_session_id.as_str()) {
            continue;
        }
        tasks.push(Task {
            root: board.root_session_id.clone(),
            directory: String::new(),
            slug: format!("team-{}", board.generation_id),
            objective: String::new(),
            machine: "local".into(),
            branch: board.generation_id.clone(),
            claims: board
                .claims
                .iter()
                .filter(|claim| claim.expires as i64 > now)
                .map(|claim| Claim {
                    root: board.root_session_id.clone(),
                    path: claim.path.clone(),
                    owner: claim.owner.clone(),
                    session_id: claim.session_id.clone(),
                    expires: claim.expires as i64,
                })
                .collect(),
            diffstat: String::new(),
            attention: String::new(),
            lead: None,
            agents: Vec::new(),
            team_tasks: board.tasks.clone(),
            receipts: board_receipts(board),
        });
    }
    // A worktree task has no board row of its own, so attach its root's open-generation receipts.
    for task in &mut tasks {
        if task.receipts.is_empty()
            && let Some(board) = wire
                .team_boards
                .iter()
                .find(|board| board.status == "open" && board.root_session_id == task.root)
        {
            task.receipts = board_receipts(board);
        }
    }
    tasks.sort_by(|a, b| a.slug.cmp(&b.slug).then(a.directory.cmp(&b.directory)));
    Snapshot { tasks }
}

fn board_receipts(board: &crate::api::types::FactoryTeamBoard) -> Vec<DeliveryReceipt> {
    board
        .messages
        .iter()
        .map(|message| DeliveryReceipt {
            id: message.id.clone(),
            sender: message.sender_session_id.clone(),
            target: message.target_session_id.clone(),
            state: match message.state.as_str() {
                "queued" => "queued",
                "steered" => "steered",
                "delivered" => "delivered",
                "cancelled" => "cancelled",
                "failed" => "failed",
                _ => "unknown",
            },
            detail: String::new(),
            created: message.created,
        })
        .collect()
}

/// Fill each agent card from the session's own messages and merge the task's delivery evidence.
/// Only observed values are used: no message means `—`, and child prose stays data (never an
/// instruction).
fn enrich_agents(snap: &mut Snapshot, store: &crate::store::Store, now: i64) {
    for task in &mut snap.tasks {
        enrich_task(task, store, now);
    }
}

fn enrich_task(task: &mut Task, store: &crate::store::Store, now: i64) {
    if let Some(lead) = &mut task.lead {
        enrich_agent(lead, store, now);
    }
    for agent in &mut task.agents {
        enrich_agent(agent, store, now);
    }
    let sessions = task_sessions(store, task);
    for session in sessions {
        for receipt in store_receipts(&session, store) {
            merge_receipt(&mut task.receipts, receipt);
        }
    }
    task.receipts.sort_by(|a, b| b.created.cmp(&a.created).then(a.id.cmp(&b.id)));
    task.receipts.truncate(RECEIPT_CAP);
}

/// Keep the strongest fact per message id; ties keep the newer observation.
fn merge_receipt(receipts: &mut Vec<DeliveryReceipt>, receipt: DeliveryReceipt) {
    match receipts.iter_mut().find(|existing| existing.id == receipt.id) {
        Some(existing) if existing.rank() < receipt.rank() => *existing = receipt,
        Some(_) => {}
        None => receipts.push(receipt),
    }
}

/// Delivery evidence the TUI already holds from SSE: pending inbox rows, delivered messages and
/// the send tool's own receipt. Nothing here is inferred from prose.
fn store_receipts(session: &str, store: &crate::store::Store) -> Vec<DeliveryReceipt> {
    let mut out = Vec::new();
    for item in store.pending.get(session).into_iter().flatten() {
        let Some((sender, target)) = item.payload.get("metadata").and_then(team_message) else { continue };
        out.push(DeliveryReceipt {
            id: item.id.clone(),
            sender,
            target,
            state: if item.delivery == "queue" { "queued" } else { "steered" },
            detail: String::new(),
            created: item.time.created,
        });
    }
    for message in store.messages(session) {
        if let Some((sender, target)) = message.metadata.as_ref().and_then(team_message) {
            out.push(DeliveryReceipt {
                id: message.id.clone(),
                sender,
                target,
                state: "delivered",
                detail: String::new(),
                created: message.time.created,
            });
        }
        for part in &message.content {
            let Content::Tool(tool) = part else { continue };
            if tool.name != "send_message" {
                continue;
            }
            if tool.state.status == "error" {
                let detail = tool.state.error.as_ref().map(|error| clean(&error.message)).unwrap_or_default();
                if detail.starts_with("TEAM_") {
                    out.push(DeliveryReceipt {
                        id: format!("{}:{}", message.id, tool.id),
                        sender: session.to_string(),
                        target: String::new(),
                        state: "failed",
                        detail,
                        created: tool.time.created,
                    });
                }
                continue;
            }
            for content in tool.state.content.iter().flatten() {
                let Some(value) = content.text.as_deref().and_then(|text| serde_json::from_str::<Value>(text).ok()) else { continue };
                if value.get("status").and_then(Value::as_str) != Some("sent") {
                    continue;
                }
                let Some(id) = value.get("messageID").and_then(Value::as_str) else { continue };
                let state = match value.get("delivery").and_then(Value::as_str) {
                    Some("resumed") => "resumed",
                    Some("steered") => "steered",
                    // An unknown receipt value is not relabelled as a known one.
                    _ => continue,
                };
                out.push(DeliveryReceipt {
                    id: id.to_string(),
                    sender: session.to_string(),
                    target: value.get("sessionID").and_then(Value::as_str).unwrap_or("").to_string(),
                    state,
                    detail: String::new(),
                    created: tool.time.created,
                });
            }
        }
    }
    out
}

/// `(sender, target)` from a trusted `teamMessage` metadata object.
fn team_message(metadata: &Value) -> Option<(String, String)> {
    let message = metadata.get("teamMessage")?;
    Some((
        message.get("senderSessionID").and_then(Value::as_str)?.to_string(),
        message.get("targetSessionID").and_then(Value::as_str)?.to_string(),
    ))
}

fn inbox_team_root(ev: &Event) -> Option<&str> {
    ev.data.get("item")?.get("payload")?.get("metadata")?.get("teamMessage")?.get("rootSessionID")?.as_str()
}

fn inbox_id(ev: &Event) -> Option<&str> {
    ev.data.get("inboxID").and_then(Value::as_str)
}

/// Apply one live inbox event to the receipts. The store has already applied it; this keeps the
/// floor's delivery evidence exact for events the store no longer retains (delivery, cancellation).
fn apply_inbox_event(task: &mut Task, ev: &Event) {
    let Some(id) = inbox_id(ev) else { return };
    match ev.kind.as_str() {
        "session.inbox.enqueued" => {
            let Some(item) = ev.data.get("item") else { return };
            let Some((sender, target)) = item.get("payload").and_then(|payload| payload.get("metadata")).and_then(team_message) else { return };
            let delivery = item.get("delivery").and_then(Value::as_str).unwrap_or("steer");
            merge_receipt(&mut task.receipts, DeliveryReceipt {
                id: id.to_string(),
                sender,
                target,
                state: if delivery == "queue" { "queued" } else { "steered" },
                detail: String::new(),
                created: ev.created,
            });
        }
        "session.inbox.delivered" => {
            if let Some(receipt) = task.receipts.iter_mut().find(|receipt| receipt.id == id) {
                receipt.state = "delivered";
            }
        }
        "session.inbox.cancelled" => {
            if let Some(receipt) = task.receipts.iter_mut().find(|receipt| receipt.id == id) {
                receipt.state = "cancelled";
            }
        }
        "session.inbox.delivery.changed" => {
            let delivery = ev.data.get("delivery").and_then(Value::as_str).unwrap_or("");
            if let Some(receipt) = task.receipts.iter_mut().find(|receipt| receipt.id == id) {
                receipt.state = if delivery == "queue" { "queued" } else { "steered" };
            }
        }
        _ => {}
    }
}

/// Rebuild one card only from structured session/store state and its observed messages.
pub fn enrich_agent(agent: &mut Agent, store: &crate::store::Store, now: i64) {
    let messages = store.messages(&agent.session_id);
    let session = store.sessions.get(&agent.session_id);
    let mut latest_tool = None;
    let mut activity = None;
    let mut last_seen = 0i64;
    for message in messages.iter().rev() {
        last_seen = last_seen.max(message.time.created).max(message.time.completed.unwrap_or(0));
        for part in message.content.iter().rev() {
            if let Content::Tool(tool) = part {
                if latest_tool.is_none() {
                    latest_tool = Some(tool);
                }
                last_seen = last_seen.max(tool.time.created).max(tool.time.completed.unwrap_or(0));
            }
        }
        if activity.is_none() {
            activity = message
                .content
                .iter()
                .rev()
                .find_map(|part| match part {
                    Content::Text { text, .. } if !text.trim().is_empty() => Some(preview(text)),
                    _ => None,
                })
                .or_else(|| match message.kind.as_str() {
                    "idle" => message.outcome.as_deref().map(|outcome| format!("execution {outcome}")),
                    "user" | "synthetic" => message.text.as_deref().filter(|text| !text.trim().is_empty()).map(preview),
                    "model-switched" => message.model.as_ref().map(|model| format!("model {}/{}", model.provider_id, model.id)),
                    _ => None,
                });
        }
    }
    if let Some(tool) = latest_tool {
        let (target, facts) = tool_facts(tool);
        agent.tool = clean(&tool.name);
        agent.tool_state = clean(&tool.state.status);
        agent.target = target;
        agent.preview = facts;
        agent.tool_started = tool.time.created;
        if matches!(tool.state.status.as_str(), "streaming" | "running") {
            activity = Some(format!("tool {}", clean(&tool.name)));
        }
    } else {
        agent.tool = MISSING.into();
        agent.tool_state = MISSING.into();
        agent.target = MISSING.into();
        agent.preview.clear();
        agent.tool_started = 0;
    }
    agent.last_seen = last_seen;
    agent.activity = activity.as_deref().map(clean).unwrap_or_else(|| MISSING.into());

    let sid = agent.session_id.as_str();
    let blocked = store.permissions.get(sid).is_some_and(|requests| !requests.is_empty())
        || store.forms.get(sid).is_some_and(|forms| !forms.is_empty());
    let latest_idle = messages
        .iter()
        .filter(|message| message.kind == "idle")
        .map(|message| message.time.created)
        .max()
        .unwrap_or(0)
        .max(session.and_then(|s| s.time.idle).unwrap_or(0));
    let retry = messages
        .iter()
        .rev()
        .filter_map(|message| message.retry.as_ref())
        .find(|retry| latest_idle == 0 || retry.at > latest_idle);
    let outcome = session
        .and_then(|s| s.outcome.as_deref())
        .or_else(|| messages.iter().rev().find(|m| m.kind == "idle").and_then(|m| m.outcome.as_deref()));
    agent.delivery = store
        .pending
        .get(sid)
        .and_then(|items| items.iter().rev().find(|item| item.kind == "user"))
        .and_then(|item| store.pending_status(sid, &item.id))
        .map(str::to_string)
        .unwrap_or_else(|| MISSING.into());
    let waiting = matches!(agent.delivery.as_str(), "queued" | "starting" | "stranded" | "steering");
    let tool_running = agent.tool_state == "running" || agent.tool_state == "streaming";
    let running = store.active.get(sid).copied().unwrap_or(false) || session.is_some_and(|s| busy(s, now)) || tool_running;
    agent.status = if blocked {
        "blocked"
    } else if let Some(retry) = retry {
        let kind = retry.error.kind.to_ascii_lowercase();
        if matches!(kind.as_str(), "provider.rate-limit" | "provider.free-limit" | "provider.go-limit") {
            "rate-limited"
        } else {
            "retrying"
        }
    } else if running {
        "working"
    } else {
        match outcome.map(str::to_ascii_lowercase).as_deref() {
            Some("succeeded") => "completed",
            Some("failed") => "failed",
            Some("interrupted") => "cancelled",
            _ if waiting => "waiting",
            _ if session.is_some_and(|s| s.time.idle.is_some()) => "idle",
            _ => "unknown",
        }
    };
}

/// Is `path` inside `directory`? Separator-aware, so `/w/task` never claims `/w/task-2/a.rs`.
pub fn path_inside(path: &str, directory: &str) -> bool {
    let dir = directory.trim_end_matches('/');
    if dir.is_empty() {
        return false;
    }
    path == dir || path.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/'))
}

/// Two live claims on one path held by different sessions.
fn conflict<'a>(claims: &[&'a Claim]) -> Option<&'a Claim> {
    let mut seen: HashMap<&str, &str> = HashMap::new();
    for c in claims {
        if let Some(other) = seen.insert(c.path.as_str(), c.session_id.as_str())
            && other != c.session_id
        {
            return Some(c);
        }
    }
    None
}

/// The persisted `busy`/`idle` pair: a turn is running while the last start is newer than the last
/// idle mark, which is what survives an environment switch where `active` starts empty.
fn busy(s: &SessionInfo, now: i64) -> bool {
    let Some(b) = s.time.busy else { return false };
    b > s.time.idle.unwrap_or(0) && b <= now
}

/// Map the snapshot to the floor's columns. Unknown values are [`MISSING`], never a guess.
pub fn rows(snapshot: &Snapshot, now: i64) -> Vec<Row> {
    snapshot
        .tasks
        .iter()
        .map(|t| {
            let live = t.live_claims(now);
            Row {
                slug: or_missing(&t.slug),
                objective: or_missing(&t.objective),
                machine: or_missing(&t.machine),
                branch: or_missing(&t.branch),
                worktree: if t.directory.is_empty() { "team board (no worktree)".into() } else { t.directory.clone() },
                agents: status_summary(t),
                diffstat: or_missing(&t.diffstat),
                claims: if live.is_empty() { MISSING.into() } else { live.iter().map(|c| c.path.as_str()).collect::<Vec<_>>().join(", ") },
                attention: or_missing(&t.attention),
            }
        })
        .collect()
}

fn status_summary(task: &Task) -> String {
    let mut counts = HashMap::<&'static str, usize>::new();
    for agent in task.lead.iter().chain(task.agents.iter()) {
        *counts.entry(agent.status).or_default() += 1;
    }
    let summary = [
        "working",
        "waiting",
        "retrying",
        "rate-limited",
        "blocked",
        "failed",
        "cancelled",
        "completed",
        "idle",
        "unknown",
    ]
    .into_iter()
    .filter_map(|status| counts.get(status).map(|count| format!("{count} {status}")))
    .collect::<Vec<_>>()
    .join(" · ");
    if summary.is_empty() { MISSING.into() } else { summary }
}

fn or_missing(v: &str) -> String {
    if v.is_empty() { MISSING.into() } else { v.to_string() }
}

/// Build the observable timeline from message parts the store already holds. Sessions arrive in a
/// deterministic (sorted) order from [`task_sessions`]; no clock, network or history read is used.
pub fn entries_from_messages(sessions: &[(String, &[Message])]) -> Vec<TimelineEntry> {
    let mut out = Vec::new();
    // The closure is scoped so its mutable borrow of `out` ends before the sort below.
    {
        let mut seq = 0usize;
        let mut push = |sid: &str, at: i64, kind: &'static str, text: String| {
            let mut e = entry(sid, at, kind, text);
            e.seq = seq;
            seq += 1;
            out.push(e);
        };
        for (sid, msgs) in sessions {
        for m in msgs.iter() {
            let at = m.time.created;
            match m.kind.as_str() {
                "assistant" => {
                    push(sid, at, "step", format!("step started · {}", m.agent.as_deref().unwrap_or(MISSING)));
                    for part in &m.content {
                        match part {
                            Content::Text { text, .. } if !text.trim().is_empty() => {
                                push(sid, m.time.first_token.unwrap_or(at), "prose", preview(text));
                            }
                            Content::Tool(t) => {
                                let input = json_preview(&t.state.input);
                                push(sid, t.time.created.max(at.min(t.time.created)), "tool", format!("tool {} · {} {}", t.name, t.state.status, input).trim().to_string());
                                if let Some(done) = t.time.completed {
                                    let result = t
                                        .state
                                        .content
                                        .as_ref()
                                        .map(|cs| {
                                            cs.iter()
                                                .filter_map(|c| c.text.as_deref())
                                                .collect::<Vec<_>>()
                                                .join(" ")
                                        })
                                        .unwrap_or_default();
                                    let kind = if t.state.status == "error" { "failure" } else { "tool result" };
                                    push(sid, done, kind, format!("{} {}", t.name, preview(&result)).trim().to_string());
                                }
                            }
                            _ => {}
                        }
                    }
                    if let Some(done) = m.time.completed {
                        push(sid, done, "step", format!("step ended · {}", m.finish.as_deref().unwrap_or(MISSING)));
                    }
                    if let Some(err) = &m.error {
                        push(sid, m.time.completed.unwrap_or(at), "failure", format!("step failed · {} {}", err.kind, err.message).trim().to_string());
                    }
                }
                "user" | "synthetic" => {
                    let text = m.text.as_deref().unwrap_or("");
                    let kind = if text.contains("<subagent") {
                        "completion"
                    } else if m.agents.as_ref().is_some_and(|a| !a.is_empty()) {
                        "lead message"
                    } else {
                        "message"
                    };
                    push(sid, at, kind, preview(text));
                }
                "model-switched" => {
                    let to = m.model.as_ref().map(|x| format!("{}/{}", x.provider_id, x.id)).unwrap_or_else(|| MISSING.into());
                    push(sid, at, "model", format!("model switch → {to}"));
                }
                "idle" => {
                    let outcome = m.outcome.as_deref().unwrap_or(MISSING);
                    let kind = if outcome == "failed" { "failure" } else { "execution" };
                    let err = m.error.as_ref().map(|e| e.message.as_str()).unwrap_or("");
                    push(sid, at, kind, format!("execution {outcome} {err}").trim().to_string());
                }
                "shell" => {
                    let cmd = m.command.as_deref().unwrap_or("");
                    push(sid, at, "tool", format!("shell · {} · {}", m.status.as_deref().unwrap_or(MISSING), preview(cmd)).trim().to_string());
                }
                "compaction" => {
                    push(sid, at, "notice", format!("compaction {}", m.status.as_deref().unwrap_or(MISSING)));
                }
                _ => {
                    let text = m.text.as_deref().filter(|t| !t.trim().is_empty()).map(preview).unwrap_or_default();
                    if !text.is_empty() {
                        push(sid, at, "notice", text);
                    }
                }
            }
            }
        }
    }
    sort_entries(&mut out);
    out
}

/// Map one live event to a timeline entry. Only kinds the store already emits are handled; claim
/// and release markers are included if they ever appear, but nothing is invented to fill gaps.
pub fn entry_from_event(ev: &Event) -> Option<TimelineEntry> {
    let sid = ev.session_id()?;
    let (kind, text) = match ev.kind.as_str() {
        "session.inbox.enqueued" => ("inbox", format!("inbox queued · {}", ev.str("delivery").unwrap_or(MISSING))),
        "session.inbox.delivered" => ("inbox", "inbox delivered".to_string()),
        "session.inbox.cancelled" => ("inbox", "inbox cancelled".to_string()),
        "session.execution.interrupted" => ("interrupt", format!("interrupted · {}", ev.str("reason").unwrap_or(MISSING))),
        "session.claim" | "session.claim.released" => ("claim", ev.kind.clone()),
        _ => return None,
    };
    Some(entry(sid, ev.created, kind, text))
}
