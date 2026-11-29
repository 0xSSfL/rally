//! Factory floor: a read-only view of the task worktrees on the connected server and the agents
//! working in them.
//!
//! Task records and path claims come from `GET /api/rally/factory/snapshot` (read-only, rally's
//! own kv). Agents still come from the TUI's session store, grouped by the worktree directory each
//! child session runs in. Nothing here writes, and nothing is guessed: a value the server does not
//! report renders as `—`.

use super::App;
use crate::api::types::{FactorySnapshot, SessionInfo};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Rendered where no value is available.
pub const MISSING: &str = "—";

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
pub struct Agent {
    pub name: String,
    pub session_id: String,
    pub agent: String,
    pub model: String,
    pub status: &'static str,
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
    pub agents: Vec<Agent>,
}

impl Task {
    pub fn running(&self) -> usize {
        self.agents.iter().filter(|a| a.status == "running").count()
    }

    pub fn idle(&self) -> usize {
        self.agents.len() - self.running()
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

#[derive(Clone, Debug, Default)]
pub struct Factory {
    pub snapshot: Snapshot,
    pub selected: usize,
    pub expanded: bool,
    /// A snapshot request is in flight.
    pub loading: bool,
    /// Why the floor is empty, when the machine could not report one.
    pub notice: Option<Notice>,
}

impl App {
    /// Open the floor from any route; `esc` returns to the route it was opened from.
    pub fn open_factory(&mut self) {
        if !matches!(self.route, crate::Route::Factory) {
            self.previous_route = Some(self.route.clone());
        }
        self.factory = Factory { loading: true, ..Default::default() };
        self.navigate(crate::Route::Factory);
        self.load_factory();
    }

    pub fn close_factory(&mut self) {
        let back = self.previous_route.take().unwrap_or(crate::Route::Home);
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
        self.dirty = true;
    }

    /// The floor's own keys. Unmodified navigation, `r` to refresh, Enter to expand, Esc to leave.
    /// Modified keys fall through so global bindings keep working.
    pub fn factory_key(&mut self, s: &crate::keymap::Stroke) -> bool {
        if !matches!(self.route, crate::Route::Factory) || !self.dialogs.is_empty() || !self.pending_keys.is_empty() {
            return false;
        }
        if s.ctrl || s.meta || s.super_ || s.hyper {
            return false;
        }
        let n = self.factory.snapshot.tasks.len();
        match s.name.as_str() {
            "down" | "j" if n > 0 => {
                self.factory.selected = (self.factory.selected + 1).min(n - 1);
                self.factory.expanded = false;
            }
            "up" | "k" if n > 0 => {
                self.factory.selected = self.factory.selected.saturating_sub(1);
                self.factory.expanded = false;
            }
            "return" if n > 0 => self.factory.expanded = !self.factory.expanded,
            "r" => self.load_factory(),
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
    map_wire(wire, &children, &store.active, &permissions, &forms, now)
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
                let name = s
                    .metadata
                    .as_ref()
                    .and_then(|m: &Value| m.get("agentName"))
                    .and_then(Value::as_str)
                    .filter(|n| !n.is_empty())
                    .map(str::to_string)
                    .or_else(|| s.agent.clone())
                    .unwrap_or_else(|| MISSING.to_string());
                let model = s.model.as_ref().map(|m| format!("{}/{}", m.provider_id, m.id)).unwrap_or_else(|| MISSING.to_string());
                agents.push(Agent {
                    name,
                    session_id: s.id.clone(),
                    agent: s.agent.clone().unwrap_or_else(|| MISSING.to_string()),
                    model,
                    status: if running { "running" } else { "idle" },
                });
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
                diffstat: String::new(),
                attention: attention.unwrap_or_default(),
                agents,
            }
        })
        .collect();
    tasks.sort_by(|a, b| a.slug.cmp(&b.slug).then(a.directory.cmp(&b.directory)));
    Snapshot { tasks }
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
                worktree: t.directory.clone(),
                agents: format!("{} running · {} idle", t.running(), t.idle()),
                diffstat: or_missing(&t.diffstat),
                claims: if live.is_empty() { MISSING.into() } else { live.iter().map(|c| c.path.as_str()).collect::<Vec<_>>().join(", ") },
                attention: or_missing(&t.attention),
            }
        })
        .collect()
}

fn or_missing(v: &str) -> String {
    if v.is_empty() { MISSING.into() } else { v.to_string() }
}
