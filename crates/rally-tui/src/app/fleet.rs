//! The fleet: every machine's chats in one rail (`docs/FLEET.md`, phase B).
//!
//! With `tabs.fleet` on the rail is a two-level list — a header per machine, that machine's chats
//! beneath — where the other machines' rows come from a source the `rally` crate injects
//! ([`FleetSource`]). It lists what is running or waiting, not history: a chat that finished and
//! was read is gone from it (and stays reachable through `session.list`). The TUI must
//! not link `rally-connect`: that would drag the X25519/AES relay transport into the TUI binary,
//! so the fan-out lives in the binary that already has it and arrives here as a hook, exactly
//! like `ServiceHooks::reconnect` (`app/mod.rs`).
//!
//! A machine that cannot answer is one muted row carrying its reason ("offline", "too old"): a
//! peer being down must never blank the rest of the rail.

use super::tabs::{SESSION_CONTENT_MIN_WIDTH, SESSION_SIDEBAR_WIDTH, TabStatus, is_turn_running};
use super::{App, Route};
use crate::api::types::{ModelRef, SessionInfo};
use crate::theme::{Rgba, Theme, tint};
use crate::ui::dialog::{Action, Body, Dialog, Opt, Select, Size, TextDialog};
use crate::ui::text::*;
use crate::util::locale::{self, width as sw};
use futures::future::BoxFuture;
use crate::state::PromptInfo;
use crate::ui::prompt::Editor;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// The local machine's header. Every other machine is named by its relay device name.
pub const LOCAL_MACHINE: &str = "this machine";
/// Dialog purpose of the centered environment picker (`ctrl+x e`).
pub const ENV_PICKER_PURPOSE: &str = "env";
/// How often the fleet is polled while the rail is on screen. The relay round trip per machine is
/// the cost; a finished turn on another machine is worth knowing about within a few seconds, and
/// `remote_alerts` only compares consecutive snapshots, so this is what makes remote notifications
/// fire at all.
pub const FLEET_POLL: std::time::Duration = std::time::Duration::from_secs(5);
/// The narrowest the auto-sized rail goes: a quiet fleet still needs room for a status dot and a
/// readable title, so the content width is raised to this before it is clamped.
pub const FLEET_RAIL_MIN_WIDTH: u16 = 22;
/// Width the remote-chat dialog wraps its lines to.
const DIALOG_WIDTH: usize = 56;
/// The keyed store holding each environment's workspace (`<state>/<channel>/tui/environments.json`,
/// the same store `layout` lives in). One entry per environment, keyed by [`App::env_key`].
pub(super) const ENV_STORE: &str = "environments";
/// The storage key for "no environment" — the machine the TUI was launched on, before any switch.
/// An empty key would be rejected by [`crate::state::KeyedStore`]'s validation, so it is named.
pub(super) const LOCAL_ENV_KEY: &str = "local";

/// A machine id turned into a [`crate::state::KeyedStore`] key. That store only accepts
/// `^[a-zA-Z0-9][a-zA-Z0-9._-]*$`, and it *silently ignores* a key it rejects — so a device id built
/// from an unusual hostname (a space, a colon, a leading dash) would mean "this environment never
/// remembers anything", with no error anywhere. Characters outside the set become `_`, and a leading
/// one that must be alphanumeric becomes `n`.
///
/// Device ids are `{hostname}-{nonce}`, so this is a no-op in practice; it exists so the one input
/// this code does not control cannot quietly disable the feature.
fn env_store_key(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for c in id.chars() {
        let ok = c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
        out.push(if ok { c } else { '_' });
    }
    // The store's first-character class is narrower than the rest, and it rejects the whole key
    // rather than the character, so a sanitized leading `-`, `_` or `.` would still lose the entry.
    if !out.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        out.insert(0, 'n');
    }
    out
}

/// One environment's workspace: what this terminal was looking at on that machine.
///
/// This is local UI state — the view onto a server, not the server's data — so it is stored on the
/// machine running the TUI and never sent to a peer (`docs/FLEET.md`). Every field is
/// serde-defaulted: an older file, or one written by a build that saved fewer fields, must load as
/// "this much is remembered" and never as a parse failure.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EnvWorkspace {
    /// Open tabs, in order. Session ids only: a tab that the target server no longer has is dropped
    /// on restore, because the server is the authority on what still exists.
    pub tabs: Vec<String>,
    /// The open chat — a session id, on the environment the workspace came from. `None` is Home.
    pub active: Option<String>,
    /// Prompt drafts by session id (`""` for the Home composer), as the prompt store serialises
    /// them. Kept as JSON so one unreadable draft costs that draft, not the whole workspace.
    pub drafts: BTreeMap<String, serde_json::Value>,
    /// Scroll position per session, in lines up from the bottom (0 = following).
    pub scroll: BTreeMap<String, i64>,
    /// The rail's cursor, by the chat's session id. An index would point at a different row after
    /// the chats refresh, so the position is remembered by identity and re-found on restore.
    pub selected: Option<String>,
    /// The rail's first drawn row.
    pub rail_scroll: u16,
    /// The folder this environment was working in — always a path *that machine* reported (its own
    /// launch directory for this machine, the folder adopted at the switch for a peer), so putting
    /// it back never sends one machine's path to another.
    pub directory: String,
}

impl EnvWorkspace {
    /// Is there nothing at all to put back? Almost never: the directory alone is worth an entry,
    /// because the session fetch is scoped by it and coming back to the wrong folder would show the
    /// wrong chats. The check exists so a hand-written or legacy entry with no fields is removed
    /// rather than kept as a no-op "restore".
    fn is_empty(&self) -> bool {
        self.tabs.is_empty()
            && self.active.is_none()
            && self.drafts.is_empty()
            && self.scroll.is_empty()
            && self.selected.is_none()
            && self.directory.is_empty()
    }
}

/// Another machine, as the relay knows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteMachine {
    pub id: String,
    pub name: String,
    pub online: bool,
    /// Why the machine could not be read (`offline`, `too old`, a transport error). `None` when it
    /// answered: a machine with an error shows no chats at all, so the rail says why instead of
    /// pretending it has none.
    pub error: Option<String>,
}

/// One permission a chat is blocked on (`chat.fleet`'s `pending` entries).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct PendingPermission {
    pub id: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub resources: Vec<String>,
    #[serde(default)]
    pub agent: Option<String>,
}

/// A chat on another machine: the session as that machine reports it, plus what blocks it.
#[derive(Clone, Debug)]
pub struct RemoteSession {
    pub session: SessionInfo,
    pub pending: Vec<PendingPermission>,
}

/// Everything the hook could gather in one round: a machine's chats, or its failure.
#[derive(Clone, Debug, Default)]
pub struct FleetSnapshot {
    pub machines: Vec<(RemoteMachine, Vec<RemoteSession>)>,
    /// The relay id of the device running this TUI. The snapshot includes this machine (so the
    /// rail can switch *back* to it), and this is how a row is recognized as "the one we are on"
    /// and not drawn twice.
    pub local_id: Option<String>,
}

/// The injected fleet source (`TuiOptions::fleet`), supplied by the `rally` crate.
#[derive(Clone)]
pub struct FleetSource(Arc<dyn Fn() -> BoxFuture<'static, anyhow::Result<FleetSnapshot>> + Send + Sync>);

impl FleetSource {
    pub fn new(f: impl Fn() -> BoxFuture<'static, anyhow::Result<FleetSnapshot>> + Send + Sync + 'static) -> FleetSource {
        FleetSource(Arc::new(f))
    }
    /// Ask every configured device for its fleet. The future resolves even when machines fail:
    /// a failure is a machine entry with `error` set, not an error for the whole snapshot.
    pub fn fetch(&self) -> BoxFuture<'static, anyhow::Result<FleetSnapshot>> {
        (self.0)()
    }
}

impl std::fmt::Debug for FleetSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FleetSource")
    }
}

/// Injected by the `rally` crate (`TuiOptions::switch_env`): resolve one machine the fleet rail
/// names to the endpoint the TUI should switch to. The TUI cannot read the machine table
/// (`rally-connect`'s relay transport is not linked into it) or build SSH tunnels, so the
/// binary that can does it here — the machine is reached by its url, or over a tunnel to the
/// host running `rally serve`. `Ok(None)` means the machine cannot be entered from here.
#[derive(Clone)]
pub struct SwitchHook(Arc<dyn Fn(&RemoteMachine) -> anyhow::Result<Option<crate::api::Endpoint>> + Send + Sync>);

impl SwitchHook {
    pub fn new(f: impl Fn(&RemoteMachine) -> anyhow::Result<Option<crate::api::Endpoint>> + Send + Sync + 'static) -> SwitchHook {
        SwitchHook(Arc::new(f))
    }

    /// Resolve the machine to the endpoint the TUI switches to.
    pub fn resolve(&self, machine: &RemoteMachine) -> anyhow::Result<Option<crate::api::Endpoint>> {
        (self.0)(machine)
    }
}

impl std::fmt::Debug for SwitchHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SwitchHook")
    }
}

/// Fleet state: the source, the last snapshot, and the rail's keyboard cursor.
#[derive(Clone, Debug, Default)]
pub struct Fleet {
    pub hook: Option<FleetSource>,
    pub snapshot: Option<FleetSnapshot>,
    /// The last fetch's own failure (no relay configured, the device list unreachable). Per-machine
    /// failures live in the snapshot instead.
    pub error: Option<String>,
    pub loading: bool,
    /// Index into the selectable chats, i.e. the chat rows only — a machine header is never a
    /// selection, so the arrow keys cannot land on one.
    pub selected: usize,
    /// The rail owns the arrow keys while it is focused (`fleet.focus`).
    pub focus: bool,
    /// First row drawn (rows are one line each).
    pub scroll: u16,
    /// The environment the app is talking to right now, by machine name. `None` is this machine:
    /// the rail's first header names where you are, so a switch does not leave a stale label.
    pub env: Option<String>,
    /// The relay id behind [`Fleet::env`], set on a switch. The snapshot still names that machine
    /// as remote (it is our own device as far as the relay is concerned), so the id is what keeps
    /// the rail from drawing it a second time. Name is the fallback when no id was recorded.
    pub env_id: Option<String>,
    /// When the last poll was asked for. The fleet is refreshed on a timer as well as on a switch,
    /// because a transition alert needs two snapshots: a machine whose turn finished while you
    /// were somewhere else is only visible by comparing this poll with the previous one.
    pub polled: Option<std::time::Instant>,
    /// The workspace of the environment being entered, loaded when the switch starts and applied by
    /// [`App::restore_workspace`] once that server's session list is in the store. `None` for a
    /// fresh environment, which is what "cleared, then adopted" has always been.
    pub restore: Option<EnvWorkspace>,
    /// This machine's relay device id, kept from every snapshot that named one. The workspace of
    /// this machine is stored under [`LOCAL_ENV_KEY`], not under its device id, so this is only
    /// used to tell "the machine we are on is local" from "a peer we switched to".
    pub local_key: Option<String>,
    /// The directory this TUI was launched in — this machine's own. Every switch to a peer replaces
    /// the working directory with one the peer reported, so returning to this machine needs the
    /// original back: a peer path in `opts.directory` would ask this machine's server about a folder
    /// it does not have. Kept here rather than re-read because it is a launch fact, not a preference.
    pub launch_dir: Option<String>,
    /// Bumped by every switch. A session fetch or workspace restore started for one environment must
    /// not land on the next one: switching A → B → C while B's page is in flight would otherwise put
    /// B's sessions (and B's workspace) into C's store.
    pub switch_epoch: u64,
}

impl Fleet {
    /// Is this snapshot machine the environment we are connected to? The first rail group already
    /// names that environment and holds the connected server's chats, so the snapshot entry must
    /// be skipped — otherwise one machine gets two headers after a switch.
    pub fn is_current_env(&self, machine: &RemoteMachine) -> bool {
        // An id is stable across name changes (and across a fleet refresh), so prefer it when the
        // switch recorded one and the peer reported one. Otherwise fall back to the name `env`
        // holds — that is also how tests and the "this machine" label address the first group.
        if !machine.id.is_empty()
            && let Some(id) = &self.env_id
            && !id.is_empty()
        {
            return machine.id == *id;
        }
        if let Some(name) = self.env.as_deref().filter(|n| !n.is_empty()) {
            return machine.name == name;
        }
        // Not switched: the environment we are on is this machine's own device, which the
        // snapshot now lists too (that is what makes switching back possible).
        self.snapshot
            .as_ref()
            .and_then(|s| s.local_id.as_ref())
            .is_some_and(|id| !id.is_empty() && machine.id == *id)
    }
}

/// A chat row: what the rail needs, from a local tab or from another machine's session.
#[derive(Clone, Debug)]
pub struct FleetChat {
    pub id: String,
    /// `None` for a chat of this machine, `Some(machine id)` for another machine's.
    pub machine: Option<String>,
    pub title: String,
    pub model: Option<String>,
    pub cost: f64,
    pub status: TabStatus,
    pub pending: Vec<PendingPermission>,
}

impl FleetChat {
    /// Is this chat *active*, i.e. does it belong on the live rail?
    ///
    /// A chat is active when any of these holds:
    /// - a turn is running now (`status.busy`),
    /// - something waits on the user (`status.attention` — an approval or a question),
    /// - it finished and has not been read yet (`status.unread`).
    ///
    /// Everything else is history: finished, answered, read. The rail is a board of what needs you
    /// or is working, not an archive, so those rows are not drawn — an open tab does not keep a
    /// finished chat on it, because that turns the rail into a tab list that never self-cleans.
    /// One definition, shared by the rail, the picker's active count and the tests.
    pub fn is_active(&self) -> bool {
        chat_is_active(&self.status)
    }

    /// Does this chat have anything to put on its model line — a model, a cost, or both? A cheap
    /// predicate beside [`fleet_suffix`], so building the rail's rows does not have to format a
    /// string (and allocate one) merely to discover it would be empty. It answers exactly "would
    /// [`fleet_suffix`] be blank", including a peer that reports an empty model id.
    pub fn has_meta(&self) -> bool {
        self.model.as_deref().is_some_and(|m| !m.is_empty()) || self.cost > 0.0
    }
}

/// [`FleetChat::is_active`], borrowed: the single definition, callable before the owned `FleetChat`
/// (title, model, pending) exists. The rail filters every frame, so this is what lets a chat that is
/// history be dropped without cloning its strings first.
///
/// `unread` is what makes the rail self-cleaning: it is `idle > viewed`, so it clears the moment the
/// user opens the chat. "I finished with it, so it disappears" needs no case of its own, and a chat
/// that finished while the user was away still shows up once.
fn chat_is_active(status: &TabStatus) -> bool {
    status.busy || status.attention.is_some() || status.unread.is_some()
}

/// A machine header plus its chats.
#[derive(Clone, Debug)]
pub struct MachineGroup {
    pub machine: RemoteMachine,
    pub chats: Vec<FleetChat>,
}

/// One numbered entry of the active-chat list: a chat, and the machine it runs on. `machine` is
/// `None` for a chat of the environment this TUI is connected to (the rail's first group), which is
/// exactly what decides "open it as a session" versus "switch to the machine it lives on".
///
/// Owned on purpose: [`App::fleet_targets`] hands back the whole list, so the caller can switch
/// environments without holding a borrow of the groups it came from.
#[derive(Clone, Debug)]
pub struct FleetTarget {
    /// `None` for a chat of the connected environment, `Some(machine)` for another machine's.
    pub machine: Option<RemoteMachine>,
    pub chat: FleetChat,
}

/// One rail row. Section, machine, meta and hint rows are drawn but never selected; chats are the
/// only selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FleetRow {
    /// An environment row: the `environments` section, selecting it switches the TUI to it.
    Machine(usize),
    /// A section heading (`environments`, `agents`) that separates and labels the two lists.
    Section(&'static str),
    /// A machine's name inside the `agents` section, above that machine's chats.
    AgentMachine(usize),
    Chat(usize, usize),
    /// The chat's model and cost, on its own line under the title. Drawn, never selectable.
    ChatMeta(usize, usize),
    /// A muted note under the `agents` heading when nothing is running anywhere. Drawn, never
    /// selectable: it explains the empty rail, it is not an entry in it.
    Hint(&'static str),
}

/// The wire shape of a `chat.fleet` answer (`docs/FLEET.md`, "Wire contract"). Unknown fields are
/// ignored and `pending` defaults to empty, so a newer peer stays readable.
#[derive(Deserialize)]
struct FleetPayload {
    #[serde(default)]
    machine: MachineWire,
    #[serde(default)]
    sessions: Vec<SessionWire>,
}

#[derive(Default, Deserialize)]
struct MachineWire {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct SessionWire {
    /// Everything `SessionInfo` knows (id, title, model, cost, tokens, time, outcome, directory)
    /// plus the one field the contract adds to it.
    #[serde(flatten)]
    session: SessionInfo,
    #[serde(default)]
    pending: Vec<PendingPermission>,
}

/// Parse one machine's `chat.fleet` answer. `fallback_name` is the relay device name, used when
/// the peer does not name itself.
pub fn parse_fleet_machine(fallback_name: &str, value: &serde_json::Value) -> anyhow::Result<(RemoteMachine, Vec<RemoteSession>)> {
    let payload: FleetPayload = serde_json::from_value(value.clone()).map_err(|e| anyhow::anyhow!("unexpected fleet reply: {e}"))?;
    let machine = RemoteMachine {
        id: payload.machine.id,
        name: if payload.machine.name.is_empty() { fallback_name.to_string() } else { payload.machine.name },
        online: true,
        error: None,
    };
    // A chat is a root session. The responder filters these out of the query already, but a peer
    // running an older build answers with its whole session list, so filter again here: a
    // subagent's session would otherwise appear in the rail as a chat of its own.
    let sessions = payload
        .sessions
        .into_iter()
        .filter(|s| s.session.parent_id.is_none())
        .map(|s| RemoteSession { session: s.session, pending: s.pending })
        .collect();
    Ok((machine, sessions))
}

/// A model id shortened for the rail: the part after the provider, so
/// `deepseek-v4.1-flash-free` fits where `100milionseek/deepseek-v4.1-flash-free` would not.
pub fn model_short(m: &ModelRef) -> String {
    m.id.rsplit('/').next().unwrap_or(&m.id).to_string()
}

/// Status of another machine's chat. This is `tab_status`'s vocabulary — permission, question,
/// busy, unread — computed from what the peer reports instead of from the local store, so both
/// levels of the rail read the same way.
pub fn remote_status(rs: &RemoteSession) -> TabStatus {
    let s = &rs.session;
    // A turn is running while the last execution start is newer than the last finish.
    let busy = is_turn_running(s);
    let attention = if rs.pending.is_empty() { None } else { Some("permission") };
    let unread = if busy {
        None
    } else if let Some(idle) = s.time.idle {
        // "Read" is `idle <= viewed`, the same rule `local_chat` applies to this machine's own
        // sessions. A peer older than the `viewed` field deserialises it to `None`: with no way
        // to tell whether the chat was read, it counts as unread, i.e. active. That keeps a
        // finished chat on the rail instead of silently dropping it because the peer is old —
        // the lesser of the two annoyances.
        let read = s.time.viewed.is_some_and(|viewed| idle <= viewed);
        if read {
            None
        } else {
            Some(if s.outcome.as_deref() == Some("failed") { "error" } else { "activity" })
        }
    } else if s.outcome.as_deref() == Some("failed") {
        // A failed session that never reported an idle time is still worth showing.
        Some("error")
    } else {
        None
    };
    TabStatus { attention, busy, unread }
}

/// A finishing or blocking change on another machine's chat, for the attention layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteAlert {
    /// `"done"`, `"error"`, `"permission"` or `"question"` — also the key into
    /// `attention.sounds.<kind>`, so a per-kind sound file works for remote chats too.
    pub kind: &'static str,
    /// The machine's relay name, so the notification says where it happened.
    pub machine: String,
    /// The chat's title, so the notification says what finished or what waits.
    pub chat: String,
}

/// Which attention a waiting chat is asking for.
///
/// `chat.fleet` carries only the permission registry (`fleet.pending()`), never forms, so a remote
/// "question" normally cannot be told apart from an approval — and the `question` tool is
/// `Allow`-by-default (`agent.rs`), so it never lands in `pending` at all. The one case where it
/// does is a user who configures `question` to `ask`: that request's `action` is `"question"`, and
/// that is what this looks for. Everything else is an approval.
fn pending_kind(chat: &FleetChat) -> &'static str {
    if chat.pending.iter().any(|p| p.action == "question") { "question" } else { "permission" }
}

/// Alerts for chats whose state changed between two snapshots. Pure: no `App`, no IO.
///
/// Only transitions count. A chat that appears is a session someone just opened, and a chat that
/// disappears was closed — neither is news. Local chats (`machine: None`) are skipped because the
/// SSE handler already notifies for them; alerting here too would ring twice.
pub fn remote_alerts(old: &[MachineGroup], new: &[MachineGroup]) -> Vec<RemoteAlert> {
    // Chats are identified across snapshots by `(machine, session id)`: a title can be renamed
    // between polls, and the same id on two machines is two different chats.
    let mut before: HashMap<(&str, &str), &FleetChat> = HashMap::new();
    for group in old {
        for chat in &group.chats {
            if let Some(machine) = &chat.machine {
                before.insert((machine.as_str(), chat.id.as_str()), chat);
            }
        }
    }
    let mut alerts = Vec::new();
    // `remote_status` sets `attention` exactly when something is pending, so this pair is what
    // "blocked" means on the wire; requiring both keeps a hand-built group honest.
    let blocked = |c: &FleetChat| c.status.attention.is_some() && !c.pending.is_empty();
    for group in new {
        for chat in &group.chats {
            let Some(machine) = &chat.machine else { continue };
            let Some(prev) = before.get(&(machine.as_str(), chat.id.as_str())) else { continue };
            let (now, was) = (blocked(chat), blocked(prev));
            let kind = if now && !was {
                // Newly blocked: the approval/question itself is the news.
                Some(pending_kind(chat))
            } else if prev.status.busy && !chat.status.busy && !now {
                // The turn ended and nothing waits: it finished. A chat that ends blocked emits
                // only the attention alert above, never both. A failed turn keeps its own sound.
                Some(if chat.status.unread == Some("error") { "error" } else { "done" })
            } else {
                None
            };
            if let Some(kind) = kind {
                alerts.push(RemoteAlert { kind, machine: group.machine.name.clone(), chat: chat.title.clone() });
            }
        }
    }
    alerts
}

/// The rail's rows. Two sections, in herdr's order: the **environments** (one row per machine)
/// first, then an **agents** heading and every machine's active chats beneath it. The environment
/// section is what tells you *where* you are and what else you could switch to; the agent section
/// is what you open. No `+ New session` slot — new sessions come from the `session.new` command
/// (the command palette / `ctrl+x n`).
///
/// Only chats [`FleetChat::is_active`] accepts are in `groups` by the time this is called
/// (`App::fleet_groups` filters), so a machine with nothing running, waiting or unread gets no
/// header. When no machine has a chat at all, the `agents` heading stays and carries one muted
/// [`FleetRow::Hint`] ("nothing running · ctrl+x l for all chats") — never selectable, so the rail
/// still says what happened without becoming an entry. The environments stay above it, so the rail
/// is never blank and every machine remains a switch target. The one exception among machines is
/// one that did not answer: its row carries the reason (`offline`, `too old`), which is not an
/// empty chat list and must stay visible.
pub fn fleet_rows(groups: &[MachineGroup]) -> Vec<FleetRow> {
    // One row per machine plus a heading, then per active machine its header plus its chats and
    // their model lines (an upper bound: a chat need not have one). Sized up front so the common
    // path never reallocates while the rail is redrawn.
    let chats: usize = groups.iter().map(|g| g.chats.len()).sum();
    let mut rows = Vec::with_capacity(2 + groups.len() * 2 + chats * 2);
    // Environments: where you can be.
    if !groups.is_empty() {
        rows.push(FleetRow::Section("environments"));
    }
    rows.extend((0..groups.len()).map(FleetRow::Machine));
    // Agents: what you can open, each under its machine's name so a chat is never ambiguous about
    // which machine it runs on. A fleet with nothing running anywhere still gets the heading, so
    // the empty-state hint below has somewhere to sit.
    let quiet = groups.iter().all(|g| g.chats.is_empty());
    if !groups.is_empty() {
        rows.push(FleetRow::Section("agents"));
        for (g, group) in groups.iter().enumerate() {
            if group.chats.is_empty() && group.machine.error.is_none() {
                continue;
            }
            rows.push(FleetRow::AgentMachine(g));
            for (c, chat) in group.chats.iter().enumerate() {
                rows.push(FleetRow::Chat(g, c));
                // The model and cost sit on their own line under the title, so a long model name
                // does not squeeze the title out. Drawn, never selectable.
                if chat.has_meta() {
                    rows.push(FleetRow::ChatMeta(g, c));
                }
            }
        }
        // Nothing is running anywhere: say where the rest of the chats went. A `Hint` row is drawn
        // muted and is never selectable, so the empty rail still explains itself instead of
        // looking broken. The environments above stay, so every machine is still a switch target.
        if quiet {
            rows.push(FleetRow::Hint("nothing running · ctrl+x l for all chats"));
        }
    }
    rows
}

/// The widest line the rail would draw, in columns: machine names, section headings, chat titles
/// and their model sublines, with the indentation and the one-cell margins. The rail's default
/// width is this, clamped — computed from the content, never from what was last drawn, so it
/// cannot oscillate between two widths from frame to frame.
pub fn fleet_content_width(groups: &[MachineGroup], rows: &[FleetRow]) -> u16 {
    // Every row is an index into *these* groups, never into a snapshot the caller filtered
    // differently: a `ChatMeta(1, 0)` measured against another machine's list would draw the wrong
    // model under a chat (or panic). `fleet_rows(groups)` is the only producer, so this holds by
    // construction — the assertion keeps it that way if a caller ever pairs them up wrongly.
    debug_assert!(
        rows.iter().all(|r| match *r {
            FleetRow::Machine(g) | FleetRow::AgentMachine(g) => g < groups.len(),
            FleetRow::Chat(g, c) | FleetRow::ChatMeta(g, c) => groups.get(g).is_some_and(|m| c < m.chats.len()),
            FleetRow::Section(_) | FleetRow::Hint(_) => true,
        }),
        "rail rows must index the groups they are measured against"
    );
    let mut widest = 0usize;
    for row in rows {
        let w = match *row {
            // `● name`: one cell of margin, one of glyph, one of space.
            FleetRow::Machine(g) | FleetRow::AgentMachine(g) => 3 + sw(&groups[g].machine.name),
            // The heading keeps a cell of margin before it and one of rule after it; the rule
            // itself fills whatever is left, so it never asks for more width.
            FleetRow::Section(label) => 1 + sw(label) + 3,
            // `• title`: the dot at x+3, the title two cells later.
            FleetRow::Chat(g, c) => 5 + sw(&groups[g].chats[c].title),
            // The subline starts at the title's column (`area.x + 5`).
            FleetRow::ChatMeta(g, c) => 5 + meta_width(&groups[g].chats[c]),
            // The empty-state note sits where a chat title would, at the same indent.
            FleetRow::Hint(label) => 5 + sw(label),
        };
        widest = widest.max(w);
    }
    // One cell of left margin, one of right margin.
    widest.saturating_add(2).min(u16::MAX as usize) as u16
}

/// Indices of the selectable rows — environments and chats — the arrow keys move through. Section,
/// in-section machine labels and the empty-state hint are not entries: they are never selections.
pub fn selectable_rows(rows: &[FleetRow]) -> Vec<usize> {
    rows.iter()
        .enumerate()
        .filter(|(_, r)| matches!(r, FleetRow::Machine(_) | FleetRow::Chat(..)))
        .map(|(i, _)| i)
        .collect()
}

/// Indices of the chat rows only — the sessions `ctrl+x l` style navigation and `sync_fleet_selection`
/// care about.
pub fn chat_rows(rows: &[FleetRow]) -> Vec<usize> {
    rows.iter().enumerate().filter(|(_, r)| matches!(r, FleetRow::Chat(..))).map(|(i, _)| i).collect()
}

/// The entry `ctrl+n` moves to in a list of `len` entries: the one after `current`, wrapping past the
/// end. `None` for an empty list, which has no target at all.
///
/// Pure and separate from [`App::fleet_next`] so the wrap is testable without an `App`. The
/// arithmetic is written as a boundary test rather than `(i + 1) % len` so there is no addition that
/// could overflow and no modulo whose zero divisor has to be argued about: `current` is first
/// narrowed to a position that really exists (`< len`), so `i + 1 <= len` and the only special case
/// is the last entry coming back to index 0.
pub fn cycle_next(current: Option<usize>, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    // `current` may come from a list that changed between the lookup and the move: out of range
    // means "no chat is current", which starts the cycle at the top instead of indexing wildly.
    let cur = current.filter(|i| *i < len);
    Some(match cur {
        Some(i) if i + 1 < len => i + 1,
        _ => 0,
    })
}

/// Between the model and the cost on a chat's meta line (`docs/FLEET.md`). A cell width, not a
/// byte count: the separator is drawn like the rest of the rail.
const META_SEPARATOR: &str = " · ";

/// `model · $cost`, or nothing when a chat has neither.
fn fleet_suffix(chat: &FleetChat) -> String {
    // One buffer rather than a `Vec<String>` plus a join: this is drawn for every meta row.
    let mut out = String::new();
    if let Some(m) = &chat.model {
        out.push_str(m);
    }
    if chat.cost > 0.0 {
        if !out.is_empty() {
            out.push_str(META_SEPARATOR);
        }
        out.push_str(&locale::usd(chat.cost));
    }
    out
}

/// The width [`fleet_suffix`] would occupy, measured without building the string. The rail's width
/// is computed for every frame it is drawn, so this avoids an allocation per chat in the walk.
/// `locale::usd` still allocates, but only for a chat that actually has a cost.
fn meta_width(chat: &FleetChat) -> usize {
    let model = chat.model.as_deref().map(sw).unwrap_or(0);
    let cost = if chat.cost > 0.0 { sw(&locale::usd(chat.cost)) } else { 0 };
    let sep = if model > 0 && cost > 0 { sw(META_SEPARATOR) } else { 0 };
    model + cost + sep
}

impl App {
    /// `tabs.fleet` with a source injected. The terminal width is checked separately by
    /// [`App::fleet_rail`], so the source can be fetched before the first frame.
    pub fn fleet_enabled(&self) -> bool {
        self.config.tabs_fleet() && self.fleet.hook.is_some()
    }

    /// The rail is the fleet list: enabled and wide enough for it beside a readable transcript.
    /// Deliberately independent of `tabs.layout`: the fleet rail is not the tab rail, and a user
    /// with horizontal tabs still wants to see their machines.
    ///
    /// The gate is still the comfortable rail width plus the minimum content width (30 + 44 = 74
    /// columns), even though the rail now sizes itself to its content: below that a content-fitted
    /// rail would have to squeeze the transcript, and a rail that crowds the chat out is worse than
    /// no rail. The drawn width is clamped by [`super::tabs::clamp_rail`], so whatever the content
    /// asks for, content keeps [`SESSION_CONTENT_MIN_WIDTH`].
    pub fn fleet_rail(&self) -> bool {
        self.fleet_enabled() && self.size.0 >= SESSION_SIDEBAR_WIDTH + SESSION_CONTENT_MIN_WIDTH
    }

    /// Whether the snapshot has anything beyond this machine. A fleet with no remote machine keeps
    /// the rail hidden when no tab is open, exactly as before.
    pub fn fleet_has_remote(&self) -> bool {
        self.fleet.snapshot.as_ref().is_some_and(|s| !s.machines.is_empty())
    }

    /// Is there a machine in the fleet *other than the one this TUI is connected to*? That is what
    /// makes the numbered keys cross-machine: with no such machine the fleet list is only this
    /// machine's chats, so the numbered keys keep their old meaning (session tabs) and nothing a
    /// single-machine user relies on changes. The snapshot lists our own device too (that is what
    /// lets `enter` come back), so a plain `machines.is_empty()` is not enough.
    pub fn fleet_has_other_machine(&self) -> bool {
        self.fleet.snapshot.as_ref().is_some_and(|s| s.machines.iter().any(|(m, _)| !self.fleet.is_current_env(m)))
    }

    /// The local group: the environment this TUI is connected to and its chats. It is the first
    /// group in the rail, named after `fleet.env` (falling back to `LOCAL_MACHINE`), so a switch
    /// does not leave a stale label. Its chats come from the connected server's store, not from
    /// `tabs`: after a switch the server's sessions are what the rail has to show.
    pub fn current_env_group(&self) -> MachineGroup {
        self.local_group(|_| true)
    }

    /// The connected environment's group, with `keep` deciding which chats are built. The one place
    /// the local header is built, so [`App::current_env_group`] and the rail cannot disagree.
    fn local_group(&self, keep: impl Fn(&TabStatus) -> bool) -> MachineGroup {
        let mut chats = Vec::new();
        for s in self.store.session_list() {
            if s.parent_id.is_some() {
                continue;
            }
            let status = self.local_status(s);
            if keep(&status) {
                chats.push(self.local_chat(s, status));
            }
        }
        MachineGroup {
            machine: RemoteMachine {
                id: String::new(),
                name: self.fleet.env.clone().unwrap_or_else(|| LOCAL_MACHINE.into()),
                online: true,
                error: None,
            },
            chats,
        }
    }

    /// The rail's groups: the connected environment first, then every machine in the fleet
    /// snapshot with its chats. Seeing the other machines' agents while working locally is the
    /// whole point of the rail; `ctrl+x e` opens the picker as the switching surface.
    ///
    /// This is the *live board*, so only active chats survive ([`FleetChat::is_active`]): a chat
    /// that finished and was read, or never ran, is history and does not belong on the rail. An
    /// open tab does not keep it there — the rail is not a tab list. The filter lives here rather
    /// than in [`App::fleet_groups_from`] because that merge also feeds `remote_alerts`, which has
    /// to see a chat the moment it finishes — including the poll where it stops being active.
    ///
    /// The filter is applied *while building* the groups rather than by retaining afterwards: the
    /// rail is rebuilt on every frame it is drawn, and a chat that is history must not first have
    /// its title, model and pending permissions cloned only to be dropped.
    pub fn fleet_groups(&self) -> Vec<MachineGroup> {
        self.fleet_groups_where(self.fleet.snapshot.as_ref(), chat_is_active)
    }

    /// Every chat the rail *would* show before the active filter: the raw machine-centric merge
    /// (connected environment first, then every machine in the given snapshot). Shared by the
    /// picker's counts and by the refresh's transition alerts; deliberately unfiltered.
    pub fn fleet_groups_from(&self, snapshot: Option<&FleetSnapshot>) -> Vec<MachineGroup> {
        self.fleet_groups_where(snapshot, |_| true)
    }

    /// The active chats of every machine, in **one ordered list**: this machine's first, then each
    /// remote machine in snapshot order, each machine's chats in the order the rail draws them.
    ///
    /// This is the list the numbered keys address (`ctrl+n` cycles it, `ctrl+1`…`ctrl+9` jump into
    /// it), built from [`App::fleet_groups`] so there is exactly one ordering — the rail's — and it
    /// cannot drift from what the user sees. Only active chats are in it: a finished-and-read chat
    /// is history and is never a target.
    ///
    /// Built once per key press, not once per chat or per frame. The targets are owned, so the
    /// caller can switch environments (which mutates the app and rebuilds the groups) without
    /// holding a borrow of the list it came from.
    pub fn fleet_targets(&self) -> Vec<FleetTarget> {
        let groups = self.fleet_groups();
        let mut out = Vec::with_capacity(groups.iter().map(|g| g.chats.len()).sum());
        for group in groups {
            for chat in group.chats {
                // `chat.machine` is `None` exactly for a chat of the connected environment, which is
                // the same test the rail's `enter` makes — the two cannot disagree.
                let machine = if chat.machine.is_some() { Some(group.machine.clone()) } else { None };
                out.push(FleetTarget { machine, chat });
            }
        }
        out
    }

    /// The position of the chat the app is on, in `targets`. Only a chat of the *connected*
    /// environment can be current: a remote row is a machine we have not switched to, so nothing is
    /// open on it. `None` means "start at the top" (`ctrl+n` from Home lands on the first chat).
    fn fleet_current_target(&self, targets: &[FleetTarget]) -> Option<usize> {
        let current = self.session_id().map(|s| self.store.root(s))?;
        targets.iter().position(|t| t.machine.is_none() && t.chat.id == current)
    }

    /// `ctrl+n`: the next active chat in [`App::fleet_targets`], wrapping at the end — so from the
    /// last chat of this machine it crosses to the next machine's first chat, and past the last
    /// machine it comes back to the first chat here.
    pub fn fleet_next(&mut self) {
        let targets = self.fleet_targets();
        // One list, read twice: the position first, then the entry. `cycle_next` does the wrap so
        // the arithmetic is exercised on its own, and `nth` keeps an impossible index a no-op.
        let Some(next) = cycle_next(self.fleet_current_target(&targets), targets.len()) else { return };
        let Some(target) = targets.into_iter().nth(next) else { return };
        self.fleet_activate(target);
    }

    /// `ctrl+1`…`ctrl+9`: jump straight to entry `slot` (1-based) of the same list `ctrl+n` cycles.
    /// Out of range — including `0`, which no key produces — is a no-op: the key never wraps and
    /// never panics, it just does nothing.
    pub fn fleet_jump(&mut self, slot: usize) {
        let Some(index) = slot.checked_sub(1) else { return };
        let targets = self.fleet_targets();
        let Some(target) = targets.into_iter().nth(index) else { return };
        self.fleet_activate(target);
    }

    /// `ctrl+n` and `ctrl+1`…`ctrl+9` as strokes: the numbered keys of [`App::fleet_targets`].
    ///
    /// There is no keymap id for either, and this is why: the shipped table binds `ctrl+n` to
    /// `dialog.select.next` and `prompt.autocomplete.next`, and `ctrl+N`/`<leader>N` together to
    /// `session.tab.select.N`. Intercepting the plain strokes here — after the dialog,
    /// autocomplete, permission, composer and rail layers have all had their turn — keeps every one
    /// of those bindings exactly as it was while it is in use, and leaves `<leader>N` (a sequence,
    /// not a bare stroke) on the tab list where it belongs. What changes meaning is only the bare
    /// `ctrl+digit`/`ctrl+n` in the base view of a fleet that has another machine, which is the
    /// feature.
    ///
    /// Returns false — "not mine, carry on" — for any other stroke, for a fleet with no other
    /// machine (a single machine keeps every key exactly as it was) and while anything modal is on
    /// screen: switching environments underneath an unanswered prompt would be a surprise.
    pub fn fleet_shortcut(&mut self, s: &crate::keymap::Stroke) -> bool {
        if !s.ctrl || s.meta || s.super_ || s.hyper {
            return false;
        }
        // `ctrl+n`, and also `ctrl+shift+n`: the user writes it as `ctrl+N` and some terminals report
        // the shifted form for it. Nothing else is bound to either, so accepting both is the honest
        // reading of one key. The digits are read the same way, shift or not.
        let slot = match s.name.as_str() {
            "n" => None,
            name => match name.parse::<usize>() {
                Ok(slot @ 1..=9) => Some(slot),
                _ => return false,
            },
        };
        if !self.fleet_enabled() || !self.fleet_has_other_machine() {
            return false;
        }
        // The rail is not drawn on a plugin route (`App::tabs_available_base`), so its keys do not
        // run there: a full-screen plugin owns the keyboard.
        if matches!(self.route, Route::Plugin(_)) {
            return false;
        }
        if !self.dialogs.is_empty()
            || self.tab_menu.is_some()
            || self.permission_ui.is_some()
            || self.form_ui.is_some()
            || self.active_permission().is_some()
            || self.active_form().is_some()
            || self.location_missing().is_some()
            || self.composer_open()
            || self.panel_has_focus()
        {
            return false;
        }
        match slot {
            None => self.fleet_next(),
            Some(slot) => self.fleet_jump(slot),
        }
        true
    }

    /// Act on one numbered entry: a local chat opens as a session (opening its tab if needed, the
    /// way the rail's `enter` does); a remote one switches this TUI to its machine, exactly like
    /// `enter` on the same row — the same [`App::apply_switch`] path, never a second switch
    /// implementation.
    pub fn fleet_activate(&mut self, target: FleetTarget) {
        match target.machine {
            None => {
                self.fleet.focus = false;
                self.navigate(Route::Session(target.chat.id));
            }
            Some(machine) => self.apply_switch(&machine, Some(&target.chat)),
        }
        self.dirty = true;
    }

    /// The one machine-centric merge, with `keep` deciding which chats are built at all. Called by
    /// both the filtered rail and the unfiltered merge so the two cannot drift: `keep` sees the
    /// status, which is everything [`FleetChat::is_active`] needs — so a chat that is history never
    /// has its title, model or pending permissions cloned.
    fn fleet_groups_where(
        &self,
        snapshot: Option<&FleetSnapshot>,
        keep: impl Fn(&TabStatus) -> bool,
    ) -> Vec<MachineGroup> {
        let mut groups = Vec::with_capacity(1 + snapshot.map_or(0, |s| s.machines.len()));
        // The first group is the connected server, built from the sessions its sync put in the
        // store. The open tabs are just a view onto those sessions, not the source of the rail.
        groups.push(self.local_group(&keep));
        if let Some(snapshot) = snapshot {
            for (machine, sessions) in &snapshot.machines {
                // The relay still lists our own device as remote after a switch: the first group
                // is that very machine, built from the connected server's store. Skip it here so
                // the rail shows one header per machine, not a duplicate of the one we are on.
                if self.fleet.is_current_env(machine) {
                    continue;
                }
                let mut chats = Vec::new();
                for rs in sessions {
                    let status = remote_status(rs);
                    if keep(&status) {
                        chats.push(remote_chat(machine, rs, status));
                    }
                }
                groups.push(MachineGroup { machine: machine.clone(), chats });
            }
        }
        groups
    }

    /// The connected server's root sessions, newest first: the local group's chats. A session
    /// opened on another client still belongs here; `tabs` is only the subset opened here.
    fn local_chats(&self) -> Vec<FleetChat> {
        self.store
            .session_list()
            .into_iter()
            .filter(|s| s.parent_id.is_none())
            .map(|s| self.local_chat(s, self.local_status(s)))
            .collect()
    }

    /// This machine's status for a session. An open tab keeps the richer `tab_status`; a session
    /// that is not open here derives its status from the `SessionInfo` the server reported instead.
    /// Separate from [`App::local_chat`] so the rail's active filter can ask about a chat before
    /// building it.
    fn local_status(&self, s: &SessionInfo) -> TabStatus {
        if self.tabs.iter().any(|t| t == &s.id) {
            return self.tab_status(&s.id);
        }
        // A turn is running while its last start is newer than the last finish, the same rule
        // `remote_status` uses for another machine's chat.
        let busy = is_turn_running(s);
        let unread = if busy {
            None
        } else if let Some(idle) = s.time.idle {
            if idle <= s.time.viewed.unwrap_or(0) {
                None
            } else {
                Some(if s.outcome.as_deref() == Some("failed") { "error" } else { "activity" })
            }
        } else {
            None
        };
        TabStatus { attention: None, busy, unread }
    }

    /// This machine's row for a session, with a status the caller already computed.
    fn local_chat(&self, s: &SessionInfo, status: TabStatus) -> FleetChat {
        FleetChat {
            id: s.id.clone(),
            machine: None,
            title: self.tab_title(&s.id),
            model: s.model.as_ref().map(model_short),
            cost: s.cost,
            status,
            pending: Vec::new(),
        }
    }

    /// Periodic upkeep: poll the fleet so the rail stays current and the transition alerts (a turn
    /// finishing, a request appearing on another machine) have a previous snapshot to compare
    /// with. Only while the rail can be seen — with no fleet source or a hidden rail, the relay
    /// round trip buys nothing.
    pub fn fleet_tick(&mut self) {
        if !self.fleet_enabled() {
            return;
        }
        if self.fleet.polled.is_some_and(|t| t.elapsed() < FLEET_POLL) {
            return;
        }
        // No runtime (tests, headless construction): nothing to poll with.
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        self.fleet.polled = Some(std::time::Instant::now());
        self.fleet_refresh();
    }

    /// Fetch the fleet again (`fleet.refresh`, and once at startup).
    pub fn fleet_refresh(&mut self) {
        let Some(hook) = self.fleet.hook.clone() else { return };
        if self.fleet.loading {
            return;
        }
        // No runtime (tests, headless construction): leave the state alone rather than sticking at
        // `loading` forever.
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        self.fleet.loading = true;
        self.fleet.error = None;
        self.spawn(hook.fetch(), |app, r| {
            app.fleet.loading = false;
            match r {
                Ok(snapshot) => {
                    // Alerts only on a transition, and only from a second poll: on the first load
                    // every chat is new, so nothing would have a previous state to compare with.
                    // A machine that joins or drops out needs no special case — its chats have no
                    // counterpart in `prev`, so they read as new/closed and stay silent.
                    if let Some(prev) = &app.fleet.snapshot
                        && app.config.remote_notifications()
                    {
                        let old = app.fleet_groups_from(Some(prev));
                        let new = app.fleet_groups_from(Some(&snapshot));
                        for a in remote_alerts(&old, &new) {
                            // A remote alert lives on another machine, so it is never the session on
                            // screen here: `None` says "cannot tell" and notifies.
                            crate::attention::notify(app, a.kind, &format!("{} · {}", a.machine, a.chat), None, Some("rally"));
                        }
                    }
                    app.fleet.snapshot = Some(snapshot);
                    app.fleet.error = None;
                    // Keep this machine's device id: the workspace is keyed by environment, and
                    // telling "we are on this machine" from "we switched to a peer" needs it even
                    // when a later poll arrives without one.
                    if let Some(id) = app.fleet.snapshot.as_ref().and_then(|s| s.local_id.clone()).filter(|i| !i.is_empty()) {
                        app.fleet.local_key = Some(id);
                    }
                }
                Err(e) => app.fleet.error = Some(crate::api::error_message(&e)),
            }
            app.dirty = true;
        });
        self.dirty = true;
    }

    /// Keep the rail's cursor on the active session. `ctrl+tab` and the tab-select keys change the
    /// route directly; without this the panel keeps highlighting the previous chat.
    ///
    /// The rail can also shrink under the cursor: the chat it was on may have just finished and been
    /// read, so it is no longer a row. `selected` is clamped to the last selectable row — the same
    /// clamp [`App::fleet_move`] uses — so it never points past the end.
    pub fn sync_fleet_selection(&mut self) {
        let groups = self.fleet_groups();
        let rows = fleet_rows(&groups);
        let selectable = selectable_rows(&rows);
        let clamped = self.fleet.selected.min(selectable.len().saturating_sub(1));
        if clamped != self.fleet.selected {
            self.fleet.selected = clamped;
            self.dirty = true;
        }
        let Some(id) = self.session_id().map(|s| self.store.root(s)) else { return };
        let pos = selectable.iter().position(|&r| match rows[r] {
            FleetRow::Chat(g, c) => groups[g].chats[c].id == id,
            _ => false,
        });
        if let Some(pos) = pos {
            self.fleet.selected = pos;
            self.dirty = true;
        }
    }

    /// Move the rail cursor by `delta` rows, over environments and chats, clamping at the ends.
    pub fn fleet_move(&mut self, delta: isize) {
        let groups = self.fleet_groups();
        let rows = fleet_rows(&groups);
        let selectable = selectable_rows(&rows);
        if selectable.is_empty() {
            self.fleet.selected = 0;
            return;
        }
        let cur = self.fleet.selected.min(selectable.len() - 1) as isize;
        self.fleet.selected = (cur + delta).clamp(0, selectable.len() as isize - 1) as usize;
        self.dirty = true;
    }

    /// A local chat: open it as a session route. (`App::fleet_switch` is the `enter` path; this is
    /// what it falls back to — and what the old behavior was.)
    pub fn fleet_open(&mut self) {
        let groups = self.fleet_groups();
        let rows = fleet_rows(&groups);
        let selectable = selectable_rows(&rows);
        let Some(&row) = selectable.get(self.fleet.selected) else { return };
        let FleetRow::Chat(g, c) = rows[row] else { return };
        let group = &groups[g];
        let chat = &group.chats[c];
        self.fleet.focus = false;
        if chat.machine.is_none() {
            // The same call the numbered keys make (`App::fleet_activate`): `navigate` opens the
            // chat's tab as well (`App::open_tab`), so both paths land identically.
            self.navigate(Route::Session(chat.id.clone()));
        }
        self.dirty = true;
    }

    /// The rail's `enter`: switch this TUI to the selected environment, or open a chat. An
    /// environment row switches even with no chats beneath it; a remote machine's chat switches to
    /// that machine first (phase C will send to it); a local chat opens as a session.
    pub fn fleet_switch(&mut self) {
        let groups = self.fleet_groups();
        let rows = fleet_rows(&groups);
        let selectable = selectable_rows(&rows);
        let Some(&row) = selectable.get(self.fleet.selected) else { return };
        match rows[row] {
            FleetRow::Chat(g, c) => {
                let chat = groups[g].chats[c].clone();
                if chat.machine.is_some() {
                    self.apply_switch(&groups[g].machine, Some(&chat));
                } else {
                    self.fleet_open();
                }
            }
            FleetRow::Machine(g) => {
                // The environment we are already on has nothing to switch to; `apply_switch`
                // ignores an empty id, and a switched-to row is the machine we are on now.
                let machine = groups[g].machine.clone();
                if machine.id.is_empty() || self.fleet.env_id.as_deref() == Some(machine.id.as_str()) {
                    self.fleet.focus = false;
                    self.dirty = true;
                    return;
                }
                self.apply_switch(&machine, None);
            }
            FleetRow::Section(_) | FleetRow::AgentMachine(_) | FleetRow::ChatMeta(..) | FleetRow::Hint(_) => {}
        }
    }

    /// Open the centered environment picker (`ctrl+x e`). Every machine in the fleet snapshot is
    /// one row — the environment we are connected to first, then the remote machines — with its
    /// status, its real chat count and how many of those are active. The rail already shows those
    /// machines and their active chats; this picker is the switching surface, though `enter` on a
    /// remote rail chat switches too, through the same `fleet_switch()` path.
    ///
    /// The total is the machine's chat count, not the rail's length: the rail lists only active
    /// chats, so "3 chats" beside a rail of two would be confusing without the active figure
    /// beside it (`online · 12 chats · 3 active`).
    pub fn open_env_picker(&mut self) {
        let mut machines: Vec<RemoteMachine> = vec![RemoteMachine {
            id: String::new(),
            name: self.fleet.env.clone().unwrap_or_else(|| LOCAL_MACHINE.into()),
            online: true,
            error: None,
        }];
        // The same sessions the server reports, not the tabs opened here (which is 0 after a
        // switch, hence "0 chats" beside a rail listing four).
        let local = self.local_chats();
        let local_chats = local.len();
        let local_active = local.iter().filter(|c| c.is_active()).count();
        if let Some(snapshot) = &self.fleet.snapshot {
            // The connected environment has its own "current" row above; showing its snapshot row
            // again is a duplicate, not a second environment to switch to.
            machines.extend(snapshot.machines.iter().filter(|(m, _)| !self.fleet.is_current_env(m)).map(|(m, _)| m.clone()));
        }
        let mut opts = Vec::with_capacity(machines.len());
        for (i, m) in machines.iter().enumerate() {
            let (status, chats, active) = if i == 0 {
                ("current".to_string(), local_chats, local_active)
            } else {
                let sessions = self.fleet.snapshot.as_ref().and_then(|s| s.machines.iter().find(|(rm, _)| rm.id == m.id).map(|(_, v)| v)).map(|v| v.as_slice()).unwrap_or(&[]);
                let status = if let Some(err) = &m.error {
                    err.clone()
                } else if m.online {
                    "online".to_string()
                } else {
                    "offline".to_string()
                };
                // Only what the peer reports counts: an open tab here says nothing about a chat
                // that lives on another machine. Counted without building the rows.
                let active = sessions.iter().filter(|rs| chat_is_active(&remote_status(rs))).count();
                (status, sessions.len(), active)
            };
            let count = if chats == 1 { "1 chat".to_string() } else { format!("{chats} chats") };
            let mut o = Opt::new(m.name.clone(), m.id.clone()).desc(format!("{status} · {count} · {active} active"));
            if i == 0 {
                o.footer = Some("current".into());
            }
            opts.push(o);
        }
        let mut s = Select::new("Select environment", opts);
        // A pure list: `j`/`k` move the selection instead of typing into a search field.
        s.render_filter = false;
        // Row zero is always the environment we are connected to (named after `fleet.env` once
        // switched), so mark that one as current regardless of its display name.
        s.current = Some(String::new());
        s.hints = vec![("navigate".into(), "↑/↓ j/k".into()), ("switch".into(), "enter".into())];
        // Hidden key actions: the generic select handler turns these into `Outcome::Action`, which
        // `dialog_action` uses to move the cursor without touching any other picker's keybinds.
        s.actions = vec![Action::key("j"), Action::key("k")];
        let mut d = Dialog::select(ENV_PICKER_PURPOSE, s, Size::Medium);
        d.centered = true;
        self.open_dialog(d);
    }

    /// Activate one row of the environment picker. The option value is the machine id; an empty
    /// id is "this machine" (nothing to switch to, so just close). A remote id goes through the
    /// same `apply_switch` path the rail's `enter` used, so `Ok(None)`/`Err` keep their behavior.
    pub(super) fn env_picker_select(&mut self, id: &str) {
        if id.is_empty() {
            self.dialogs.clear();
            self.dirty = true;
            return;
        }
        let machine = self
            .fleet
            .snapshot
            .as_ref()
            .and_then(|s| s.machines.iter().find(|(m, _)| m.id == id).map(|(m, _)| m.clone()));
        if let Some(m) = machine {
            self.apply_switch(&m, None);
        }
        // `apply_switch` clears dialogs on a successful switch; close the picker in every other
        // case too (no hook, `Ok(None)`, an error, or a stale id).
        if self.dialogs.last().is_some_and(|d| d.purpose == ENV_PICKER_PURPOSE) {
            self.dialogs.clear();
        }
        self.dirty = true;
    }

    /// Drop every piece of state that belongs to the server we just left. User preferences
    /// (models, pins, prompt history, keybinds, config) are local and survive the move; anything
    /// keyed by a session id from that server does not. In particular a stale tab id must not stay
    /// open and let `ctrl+x l` route to a session that only exists on the old machine.
    ///
    /// The workspace of the environment being entered is put back by
    /// [`App::restore_workspace`], once the target server's session list has been adopted. Until
    /// then this is the whole state: cleared, exactly as a fresh environment has always been.
    pub(super) fn clear_switched_state(&mut self) {
        let dir = self.store.directory.clone();
        self.store = crate::store::Store::new(&dir);
        self.tabs.clear();
        self.closed_tabs.clear();
        self.views.clear();
        // The transcript renderer caches rows by session id; without this a switch could show the
        // old server's transcript under a new session id (or reuse it for a stale tab). It is not
        // saved per environment: rendered rows are large, and a cache that came from another server
        // is exactly the bug this line prevents, so it always starts empty.
        self.tcache = Default::default();
        self.prompt_pulses.clear();
        self.view_acked.clear();
        self.view_retry = (None, 0);
        self.title_generating.clear();
        self.pending_actions.clear();
        self.shell_output.clear();
        self.drafts.clear();
        self.terminal_lists.clear();
        self.terminal_states.clear();
        self.terminal_open = false;
        self.link_lookups.clear();
        self.notified.clear();
        self.busy.clear();
        self.session_search = Default::default();
        self.open_sessions = Default::default();
        self.diff = None;
        self.panel = None;
        self.stats = None;
        self.composer = None;
        self.selection = None;
        self.copy_mode = None;
        self.last_frame = None;
        self.diff_cache.borrow_mut().clear();
        self.previous_route = None;
        // The prompt on screen belongs to the server we left: its text, its mention chips and its
        // history are that environment's. A workspace restore puts back the one belonging to the
        // environment we enter.
        self.editor = Editor::new();
        self.history.reset();
        self.autocomplete = None;
        self.fleet.selected = 0;
        self.fleet.scroll = 0;
        // A fetch started before the switch must not block the one that repopulates the machine we
        // just left; its own completion is harmless (the snapshot is machine-level, not per-server).
        self.fleet.loading = false;
    }

    /// The storage key for the environment the app is on: that machine's relay device id, or
    /// [`LOCAL_ENV_KEY`] for this machine (before any switch, after switching back to it, and for a
    /// plain `--server`, which has no environment at all).
    ///
    /// Ids, not names or indices: a machine can be renamed without losing its workspace, and an
    /// index would point at a different environment the moment the fleet list changes. The local
    /// machine gets one fixed key rather than its device id, so the workspace saved while leaving it
    /// is the one found when coming back — whether or not a snapshot had arrived by then.
    pub(super) fn env_key(&self) -> String {
        match self.fleet.env_id.as_deref().filter(|id| !id.is_empty()) {
            Some(id) if Some(id) != self.local_env_id() => env_store_key(id),
            _ => LOCAL_ENV_KEY.to_string(),
        }
    }

    /// This machine's device id, from the last snapshot that named it. Kept in [`Fleet::local_key`]
    /// as well as the snapshot so a refresh that arrives without `local_id` cannot re-key the
    /// environment under a device id (and strand the workspace saved as [`LOCAL_ENV_KEY`]).
    fn local_env_id(&self) -> Option<&str> {
        self.fleet
            .local_key
            .as_deref()
            .filter(|id| !id.is_empty())
            .or_else(|| self.fleet.snapshot.as_ref().and_then(|s| s.local_id.as_deref()).filter(|id| !id.is_empty()))
    }

    /// The workspace this terminal is looking at now: open tabs, the open chat, the drafts and the
    /// scroll positions. Local UI state — never sent to the peer (`docs/FLEET.md`).
    fn workspace(&self) -> EnvWorkspace {
        // The rail cursor is stored by session id: row indices shift as chats come and go.
        let groups = self.fleet_groups();
        let rows = fleet_rows(&groups);
        let selectable = selectable_rows(&rows);
        let selected = selectable.get(self.fleet.selected.min(selectable.len().saturating_sub(1))).and_then(|&r| match rows[r] {
            FleetRow::Chat(g, c) => Some(groups[g].chats[c].id.clone()),
            _ => None,
        });
        // The live prompt is a draft too: `drafts` only holds the prompts of sessions navigated away
        // from, and the text being typed is still in the editor. Both are serialised the same way, so
        // the restored prompt reads back through `PromptInfo::parse` like any other.
        let dir = self.session_id().unwrap_or_default().to_string();
        let mut drafts: BTreeMap<String, serde_json::Value> =
            self.drafts.iter().filter_map(|(k, v)| serde_json::to_value(v).ok().map(|v| (k.clone(), v))).collect();
        if !self.editor.is_empty()
            && let Ok(value) = serde_json::to_value(self.editor.info())
        {
            drafts.insert(dir, value);
        }
        EnvWorkspace {
            tabs: self.tabs.clone(),
            active: self.session_id().map(str::to_string),
            drafts,
            // A scroll offset is a `usize` in memory and a JSON number on disk; `try_from` keeps a
            // value too large for an i64 from wrapping into a negative position.
            scroll: self.tabs.iter().map(|id| (id.clone(), i64::try_from(self.views.get(id).map(|v| v.scroll_from_bottom).unwrap_or(0)).unwrap_or(i64::MAX))).collect(),
            selected,
            rail_scroll: self.fleet.scroll,
            directory: self.opts.directory.clone(),
        }
    }

    /// Remember the workspace of the environment we are on, under its own key. Other environments'
    /// entries are left untouched, so a machine that has gone away (or a corrupt entry) cannot
    /// damage the rest. A workspace with nothing in it removes the entry instead of writing one, so
    /// a legacy or hand-cleared entry cannot linger as a no-op restore.
    ///
    /// Nothing is written while the environment's own restore is still pending ([`Fleet::restore`]):
    /// the switch cleared the screen and the target's session page has not arrived, so the tabs and
    /// chat on screen belong to nobody. Writing that would erase the workspace we are still waiting
    /// to put back — and it is exactly what a failed fetch or an immediate quit would do.
    pub fn save_workspace(&self) {
        if self.fleet.restore.is_some() {
            tracing::debug!("workspace: not saving over a restore that has not been applied yet");
            return;
        }
        // `KeyedStore::get` answers `None` both for "no file" and for "unreadable file", and `update`
        // would then start from `{}` — wiping every other environment's entry because one is corrupt.
        // A file that exists but does not parse is left alone; a known-good key of ours is preferred
        // to no workspace at all.
        let path = self.keyed.dir.join(format!("{ENV_STORE}.json"));
        if path.exists() && self.keyed.get(ENV_STORE).is_none() {
            tracing::debug!(path = %path.display(), "workspace: the environment store is unreadable, not overwriting it");
            return;
        }
        let workspace = self.workspace();
        let key = self.env_key();
        // Persisted state is a cache of what the terminal was looking at, so a write failure costs a
        // restore, never a switch: the keyed store ignores IO errors for the same reason.
        self.keyed.update(ENV_STORE, move |v| {
            if !v.is_object() {
                *v = serde_json::json!({});
            }
            let Some(map) = v.as_object_mut() else { return };
            if workspace.is_empty() {
                map.remove(&key);
                return;
            }
            match serde_json::to_value(&workspace) {
                Ok(value) => {
                    map.insert(key, value);
                }
                Err(e) => tracing::debug!("workspace for {key} could not be stored: {e}"),
            }
        });
    }

    /// Load the environment's saved workspace, if any. Anything unreadable — a file written by an
    /// older build, a hand-edited entry, a value of the wrong shape — degrades to `None`, i.e. "a
    /// fresh environment", never to a panic or a half-applied workspace.
    pub(super) fn load_workspace(&self) -> Option<EnvWorkspace> {
        let key = self.env_key();
        let stored = self.keyed.get(ENV_STORE)?.get(&key)?.clone();
        match serde_json::from_value::<EnvWorkspace>(stored) {
            Ok(ws) => Some(ws),
            Err(e) => {
                tracing::debug!("workspace for {key} is unreadable, starting fresh: {e}");
                None
            }
        }
    }

    /// Put back the environment's workspace, now that the target server's session list has been
    /// adopted ([`App::adopt_switched_sessions`]).
    ///
    /// The **server is the authority**: a tab, an open chat, a draft or a scroll position whose
    /// session is not in the freshly adopted store belongs to something that machine no longer has,
    /// so it is dropped silently — a chat deleted on the server is not an error to report. That is
    /// also what makes a stale id from another environment unopenable here: ids are only kept when
    /// *this* server's list contains them.
    pub(super) fn restore_workspace(&mut self) {
        let Some(ws) = self.fleet.restore.take() else { return };
        // The ids the target server just reported, collected once so nothing below has to borrow
        // the store while the app is mutated around it.
        let known: std::collections::HashSet<String> = self.store.session_list().into_iter().map(|s| s.id.clone()).collect();
        let mut tabs: Vec<String> = Vec::with_capacity(ws.tabs.len());
        for id in &ws.tabs {
            let root = self.store.root(id);
            if !known.contains(&root) {
                tracing::debug!(session = %id, "workspace: dropping a tab the target server no longer has");
                continue;
            }
            if !tabs.contains(&root) {
                tabs.push(root);
            }
        }
        // Drafts and scroll belong to a session, so they follow the same rule; the Home composer
        // (`""`) is the one key that is not a session.
        for (key, value) in ws.drafts {
            if (key.is_empty() || known.contains(&key))
                && let Some(p) = PromptInfo::parse(&value)
            {
                self.drafts.insert(key, p);
            }
        }
        for (id, lines) in ws.scroll {
            if known.contains(&id) {
                // A hand-edited or absurd value must not wrap into a huge offset; anything that
                // cannot be a `usize` is treated as "at the top" (0), which is always safe.
                let lines = usize::try_from(lines.max(0)).unwrap_or(0);
                self.view(&id).scroll_from_bottom = lines;
            }
        }
        self.tabs = tabs;
        self.fleet.scroll = ws.rail_scroll;
        // The open chat: only when that server still has it. `navigate` restores its draft into the
        // prompt and syncs the session, exactly as opening it by hand would.
        match ws.active.filter(|id| known.contains(id)) {
            Some(id) => self.navigate(Route::Session(id)),
            None => {
                self.route = Route::Home;
                // The prompt on screen belongs to the environment we left: replace it with this
                // one's, or with nothing. A draft is user state, so it never travels between
                // environments.
                self.editor = Editor::new();
                self.history.reset();
                self.autocomplete = None;
                if let Some(d) = self.drafts.remove("") {
                    self.editor.set(&d);
                }
            }
        }
        // The rail cursor, by identity; when that chat is not on the rail any more (it finished and
        // was read while we were away) `navigate`'s own selection stands.
        if let Some(id) = ws.selected {
            let groups = self.fleet_groups();
            let rows = fleet_rows(&groups);
            let selectable = selectable_rows(&rows);
            if let Some(pos) = selectable.iter().position(|&r| matches!(rows[r], FleetRow::Chat(g, c) if groups[g].chats[c].id == id)) {
                self.fleet.selected = pos;
            }
        }
        self.dirty = true;
    }

    /// Completion of the post-switch session fetch: put the new server's sessions in the store so
    /// the rail's first group and `ctrl+x l` show that machine's chats, then restore the workspace
    /// that environment had. Kept separate from the async call so the repopulation is exercised
    /// directly by tests without a runtime.
    pub(super) fn adopt_switched_sessions(&mut self, sessions: Vec<SessionInfo>) {
        for s in sessions {
            self.store.remember(s);
        }
        self.restore_workspace();
        self.dirty = true;
    }

    /// Completion of the post-switch active-set read: replace `Store::active` with the new server's
    /// running sessions, the way `Effect::ActiveSync` does on `server.connected`.
    ///
    /// `apply_switch` needs this because `clear_switched_state` replaces the whole store, so the
    /// live map a tab's spinner reads is empty until the new server reports its active set — and
    /// the new endpoint's `server.connected` may never refire (the SSE stream is already up, only
    /// re-pointed). Without it an open tab in the environment we switched to would have no live
    /// "running" evidence at all and would draw the idle dot while its turn is in flight.
    ///
    /// Like the effect, this trusts what the server reported: an unreachable peer leaves the map
    /// empty, which is exactly what [`App::tab_status`]' persisted-timestamp fallback is for.
    pub(super) fn adopt_switched_active(&mut self, active: &serde_json::Value) {
        self.store.apply_active(active);
        self.dirty = true;
    }

    /// Ask the environment we just switched to for its running sessions (see
    /// [`App::adopt_switched_active`]). `epoch` is the switch that asked, and the reply is dropped
    /// unless it is still the current one: a read still in flight when the user switches again
    /// belongs to an environment the app has left, so it must not repopulate this one's map. A
    /// failure is silent — the persisted timestamps cover the gap, so a peer that cannot answer
    /// the active-set query should not toast on every switch.
    fn sync_switched_active(&self, epoch: u64) {
        let c = self.client.clone();
        self.spawn(
            async move { c.session_active().await },
            move |app, r| {
                if let Ok(active) = r
                    && app.fleet.switch_epoch == epoch
                {
                    app.adopt_switched_active(&active);
                }
            },
        );
    }

    /// Is this machine the one running the TUI? Switching back to it keeps the launch directory;
    /// there is no reason to replace a path that is already on this filesystem.
    fn is_local_machine(&self, machine: &RemoteMachine) -> bool {
        self.fleet.snapshot.as_ref().and_then(|s| s.local_id.as_deref()).is_some_and(|id| id == machine.id)
    }

    /// A directory the target machine reported: the chat being entered, else that machine's
    /// newest chat. The fleet snapshot came from the peer, so the path exists there.
    fn switch_directory(&self, machine: &RemoteMachine, chat: Option<&FleetChat>) -> Option<String> {
        let sessions = self.fleet.snapshot.as_ref()?.machines.iter().find(|(m, _)| !m.id.is_empty() && m.id == machine.id).map(|(_, s)| s)?;
        let chosen = chat
            .and_then(|c| sessions.iter().find(|r| r.session.id == c.id))
            .or_else(|| sessions.iter().max_by_key(|r| r.session.time.updated))?;
        Some(chosen.session.location.directory.clone()).filter(|d| !d.is_empty())
    }

    /// Did this machine report a chat in `dir`? A remembered directory cannot be checked from here
    /// — it is a path on the peer, which this machine cannot stat — so the one proof that it still
    /// exists is the peer reporting a chat in it. Adopting a folder that is gone would make
    /// `sync_location` answer `LocationNotFoundError` and leave the location screen stuck on
    /// "Choose directory", so an unverified folder falls back to one the peer definitely has.
    fn peer_has_directory(&self, machine: &RemoteMachine, dir: &str) -> bool {
        self.fleet
            .snapshot
            .as_ref()
            .and_then(|s| s.machines.iter().find(|(m, _)| !m.id.is_empty() && m.id == machine.id).map(|(_, s)| s))
            .is_some_and(|sessions| sessions.iter().any(|r| r.session.location.directory == dir))
    }

    /// Adopt a directory that belongs to the server we switched to. The launch directory is this
    /// machine's; keeping it would send the peer a path it may not have when a new chat or a
    /// scoped listing starts. `sync_location` re-reads the location and catalogs for the new server.
    pub(super) fn adopt_directory(&mut self, dir: String) {
        self.opts.directory = dir.clone();
        self.client.directory = dir.clone();
        self.store.directory = dir;
        self.sync_location();
        self.dirty = true;
    }

    /// Move this TUI to another machine's environment: the client and the stored options move
    /// to the endpoint the injected switch hook resolves — the machine's `url`, or an SSH
    /// tunnel to the host running `rally serve` (`connection::Resolved`'s endpoint: `service`
    /// is `None`, we own no child, and `standalone` stays `None`). The client's swappable Conn
    /// moves every clone — the SSE stream included — to the new server at once.
    ///
    /// When the machine cannot be switched to from here (no hook, `Ok(None)`), the chat's
    /// summary dialog is shown as before; a hook error toasts.
    pub(super) fn apply_switch(&mut self, machine: &RemoteMachine, chat: Option<&FleetChat>) {
        if machine.id.is_empty() {
            return; // "this machine": there is no other environment to switch to
        }
        let Some(hook) = self.opts.switch_env.clone() else {
            if let Some(chat) = chat {
                self.open_remote_chat(machine, chat);
            }
            return;
        };
        match hook.resolve(machine) {
            Ok(Some(endpoint)) => {
                // The workspace of the environment we are leaving is remembered under its own key
                // before anything about it is dropped, so coming back to it restores the same tabs,
                // open chat, scroll and drafts.
                self.save_workspace();
                self.client.set_endpoint(&endpoint);
                self.opts.url = endpoint.url;
                self.opts.password = endpoint.password;
                // The rail's first header names where the app is now, so a switch does not leave
                // the vague "this machine" label pointing at a server that is somewhere else.
                // Remember the id too: the snapshot keeps listing our own device as remote, and
                // the id is how `fleet_groups_from` drops that duplicate row.
                self.fleet.env = Some(machine.name.clone());
                self.fleet.env_id = Some(machine.id.clone());
                // Everything we knew came from the server we just left: drop its sessions,
                // transcripts, tabs and per-session view state before showing the new one. The
                // workspace we are entering is loaded now (its key is the one we just set) and
                // applied by `restore_workspace` once that server's sessions are in the store.
                self.fleet.restore = self.load_workspace();
                let remembered = self.fleet.restore.as_ref().map(|w| w.directory.clone()).filter(|d| !d.is_empty());
                self.clear_switched_state();
                // Views and dialogs from the old server do not survive the move: back to Home.
                self.route = Route::Home;
                self.dialogs.clear();
                self.fleet.focus = false;
                self.dirty = true;
                // Every async result of the *previous* environment (its session page, its location)
                // is stale now, and must not be applied to this one.
                self.fleet.switch_epoch = self.fleet.switch_epoch.wrapping_add(1);
                let epoch = self.fleet.switch_epoch;

                // The snapshot was taken on the old machine: refresh it so the group for the
                // machine we just left (the row that takes us back) shows its current chats.
                self.fleet_refresh();

                // The launch directory is this machine's, but every later request — a new chat,
                // `ctrl+x l`, the catalogs — would carry it to the peer. Move to a directory the
                // target reported instead: the one this environment was last working in, else the
                // chat being entered, else its newest chat. A machine with no chats is asked for
                // its own default location. Coming back to this machine, the peer's directory must
                // not stay either, so the launch directory is put back.
                //
                // A remembered folder is only reused when the peer still reports a chat there: this
                // machine cannot stat a peer path, so that report is the only proof the folder still
                // exists. An unverified one would leave the location screen stuck on "Choose
                // directory".
                let remembered = remembered.filter(|dir| self.is_local_machine(machine) || self.peer_has_directory(machine, dir));
                if let Some(dir) = remembered {
                    self.adopt_directory(dir);
                } else if self.is_local_machine(machine) {
                    // Coming back to this machine with nothing saved: the working directory is still
                    // the peer's, and its paths mean nothing here. Return to the launch directory.
                    if let Some(dir) = self.fleet.launch_dir.clone().filter(|d| !d.is_empty())
                        && dir != self.opts.directory
                    {
                        self.adopt_directory(dir);
                    }
                } else {
                    match self.switch_directory(machine, chat) {
                        Some(dir) => self.adopt_directory(dir),
                        None => {
                            let c = self.client.clone();
                            self.call(async move { c.location_default().await }, |app, info| app.adopt_directory(info.directory));
                        }
                    }
                }

                // The client's swappable Conn has already moved every clone — this one included —
                // to the new endpoint, so this reads the machine we just switched to. The first
                // call follows the parent's `session_list(&[])` shape; cursors cover a fleet with
                // more sessions than the server's default page size (the relay forwards the query
                // unchanged, so a bare call asks for 50).
                let c = self.client.clone();
                self.call(
                    async move {
                        let mut sessions: Vec<SessionInfo> = Vec::new();
                        let mut params: Vec<(&str, String)> = Vec::new();
                        for _ in 0..64 {
                            let page = c.session_list(&params).await?;
                            sessions.extend(page.data);
                            match page.cursor.next {
                                Some(cursor) => params = vec![("cursor", cursor)],
                                None => break,
                            }
                        }
                        Ok(sessions)
                    },
                    move |app, sessions| {
                        // Another switch happened while this page was in flight: its sessions belong
                        // to an environment the app has already left, so they must not enter the
                        // store of the one it is on now.
                        if app.fleet.switch_epoch == epoch {
                            app.adopt_switched_sessions(sessions);
                        }
                    },
                );

                self.sync_switched_active(epoch);
            }
            // Nothing to switch to here: the chat's summary is still useful.
            Ok(None) => {
                if let Some(chat) = chat {
                    self.open_remote_chat(machine, chat);
                }
            }
            Err(e) => self.toast_error(&e),
        }
    }

    /// The fleet rail's keys, while it is focused: arrows move through the chats, `enter`
    /// switches the environment (or opens a local chat), `R` refreshes, `esc` (or the focus
    /// binding again) gives the keyboard back. Everything else is swallowed, so a key meant for
    /// the rail can never land in the prompt behind it.
    pub fn fleet_key(&mut self, s: &crate::keymap::Stroke) -> bool {
        if !self.fleet_rail() {
            self.fleet.focus = false;
            return false;
        }
        if !self.fleet.focus {
            return false;
        }
        let kb = self.keybinds.clone();
        if kb.match_command("fleet.focus", std::slice::from_ref(s)) == crate::keymap::Match::Full {
            self.fleet.focus = false;
            self.dirty = true;
            return true;
        }
        // A leader sequence still belongs to the keymap: `fleet.focus` must be able to fire again,
        // and every other binding keeps working while the rail has the keyboard.
        if kb.is_leader(s) {
            return false;
        }
        match s.name.as_str() {
            "up" | "k" if !s.ctrl && !s.meta => self.fleet_move(-1),
            "down" | "j" if !s.ctrl && !s.meta => self.fleet_move(1),
            "return" if !s.shift && !s.meta => self.fleet_switch(),
            "escape" | "q" => self.fleet.focus = false,
            // `R`: an uppercase letter arrives as `r` with `shift` set (`stroke_from_event`).
            "r" if s.shift && !s.ctrl && !s.meta => self.fleet_refresh(),
            // Unmodified keys belong to the rail; a modified one keeps its global binding, so
            // ctrl+c still quits and ctrl+p still opens the palette from here.
            _ if !s.ctrl && !s.meta && !s.super_ && !s.hyper => {}
            _ => return false,
        }
        self.dirty = true;
        true
    }

    /// The rail's status glyph: `!` approval, `?` question, the spinner while busy, `✗` a failed
    /// chat, `•` a finished one, `·` idle.
    fn fleet_dot(&self, st: &TabStatus, t: &Theme, bg: Rgba) -> (String, Rgba) {
        let idle = tint(t.text.formfield.base, bg, 0.55);
        match (st.attention, st.busy, st.unread) {
            (Some("permission"), ..) => ("!".into(), t.accent(200)),
            (Some(_), ..) => ("?".into(), t.accent(200)),
            (_, true, _) => (if self.config.animations() { SPINNER_GLYPH.to_string() } else { "⠋".into() }, t.interactive(200)),
            (_, _, Some("error")) => ("✗".into(), t.text.feedback.error.base),
            (_, _, Some(_)) => ("•".into(), t.accent(200)),
            _ => ("·".into(), idle),
        }
    }

    /// The rail: an `environments` section (one row per machine, the connected one first), then an
    /// `agents` section listing each machine's active chats, with the model and cost of each chat
    /// on a line of its own beneath the title. Environments are what you switch to; agents are what
    /// you open.
    pub(super) fn draw_fleet_rail(&mut self, buf: &mut Buffer, area: Rect, t: &Theme, _delta: f64) {
        let bg = t.background.raised.base;
        fill(buf, area, bg.tui());
        let w = area.width;
        let groups = self.fleet_groups();
        let rows = fleet_rows(&groups);
        let selectable = selectable_rows(&rows);
        // Chat rows are still the ones `sync_fleet_selection` can point at (the active session).
        let open_session = self.session_id().map(|s| self.store.root(s));
        let active_chat = selectable
            .iter()
            .find(|&&r| match rows[r] {
                FleetRow::Chat(g, c) => groups[g].chats[c].machine.is_none() && Some(groups[g].chats[c].id.as_str()) == open_session.as_deref(),
                _ => false,
            })
            .copied();
        let selected_bg = t.background.action.primary.selected;
        let sel_row = selectable.get(self.fleet.selected.min(selectable.len().saturating_sub(1))).copied();
        // One padding row at the top, as in the single-level rail.
        let top = area.y + 1;
        let visible = area.bottom().saturating_sub(top) as usize;
        // Keep the selected row in view: it is what `enter` acts on next.
        if let Some(row) = sel_row {
            let scroll = self.fleet.scroll as usize;
            if row < scroll {
                self.fleet.scroll = row as u16;
            } else if visible > 0 && row >= scroll + visible {
                self.fleet.scroll = (row + 1 - visible) as u16;
            }
        }
        let scroll = self.fleet.scroll as usize;
        let lw = (w as usize).saturating_sub(2);
        for (i, row) in rows.iter().enumerate().skip(scroll).take(visible.max(1)) {
            let y = top + (i - scroll) as u16;
            if y >= area.bottom() {
                break;
            }
            match *row {
                FleetRow::Machine(g) => {
                    let m = &groups[g].machine;
                    let selected = sel_row == Some(i);
                    let is_current = m.id.is_empty() || self.fleet.env_id.as_deref() == Some(m.id.as_str());
                    let rowbg = if selected { selected_bg } else { bg };
                    if rowbg.a > 0 {
                        fill(buf, Rect::new(area.x, y, w, 1), rowbg.tui());
                    }
                    let effective_bg = if rowbg.a > 0 { rowbg } else { bg };
                    // `●` the environment we are on, `▾` another one we can switch to, `·` one
                    // that did not answer.
                    let (glyph, glyph_c) = if m.error.is_some() {
                        ("·", tint(t.text.muted, effective_bg, 0.55))
                    } else if is_current {
                        ("●", t.accent(200))
                    } else {
                        ("▾", tint(t.text.muted, effective_bg, 0.55))
                    };
                    put(buf, area.x + 1, y, glyph, fg(glyph_c).bg(effective_bg.tui()), 1);
                    let title_fg = if selected || is_current { t.text.base } else { t.text.muted };
                    let mut st = fg(title_fg).bg(effective_bg.tui());
                    if selected || is_current {
                        st = st.add_modifier(Modifier::BOLD);
                    }
                    let tw = lw.saturating_sub(2);
                    put(buf, area.x + 3, y, &locale::take_width(&m.name, tw), st, tw);
                    if let Some(err) = &m.error {
                        let x = area.x + 3 + sw(&m.name) as u16 + 1;
                        put(buf, x, y, err, fg(t.text.feedback.error.base).bg(effective_bg.tui()), (area.right() as usize).saturating_sub(x as usize));
                    }
                }
                FleetRow::Section(label) => {
                    // A muted lowercase heading with a rule, like the reference layout.
                    let st = fg(tint(t.text.muted, bg, 0.55)).bg(bg.tui());
                    put(buf, area.x + 1, y, label, st.add_modifier(Modifier::BOLD), lw);
                    let rule_x = area.x + 1 + sw(label) as u16 + 1;
                    let rule_w = (area.right() as usize).saturating_sub(rule_x as usize + 1);
                    if rule_w > 0 {
                        let rule = "─".repeat(rule_w);
                        put(buf, rule_x, y, &rule, fg(tint(t.text.muted, bg, 0.3)).bg(bg.tui()), rule_w);
                    }
                }
                FleetRow::AgentMachine(g) => {
                    // The machine a chat belongs to, muted and indented, above its chats.
                    let m = &groups[g].machine;
                    let st = fg(tint(t.text.muted, bg, 0.5)).bg(bg.tui());
                    let tw = lw.saturating_sub(2);
                    put(buf, area.x + 3, y, &locale::take_width(&m.name, tw), st, tw);
                    // A machine that did not answer says why here, where its chats would be.
                    if let Some(err) = &m.error {
                        let x = area.x + 3 + sw(&m.name) as u16 + 1;
                        put(buf, x, y, err, fg(t.text.feedback.error.base).bg(bg.tui()), (area.right() as usize).saturating_sub(x as usize));
                    }
                }
                FleetRow::Chat(g, c) => {
                    let chat = &groups[g].chats[c];
                    let selected = sel_row == Some(i);
                    let rowbg = if selected { selected_bg } else { bg };
                    if rowbg.a > 0 {
                        fill(buf, Rect::new(area.x, y, w, 1), rowbg.tui());
                    }
                    let effective_bg = if rowbg.a > 0 { rowbg } else { bg };
                    let (dot, dot_c) = self.fleet_dot(&chat.status, t, effective_bg);
                    // Chats are indented two cells under their machine's name.
                    let x = area.x + 3;
                    put(buf, x, y, &dot, fg(dot_c).bg(effective_bg.tui()), 1);
                    let title_fg = if selected { t.text.base } else { t.text.muted };
                    let mut st = fg(title_fg).bg(effective_bg.tui());
                    if selected {
                        st = st.add_modifier(Modifier::BOLD);
                    }
                    // The title owns the whole line: the model and cost moved to their own row
                    // below (`ChatMeta`), so a long model name no longer squeezes it out.
                    let tw = (w as usize).saturating_sub(5);
                    put(buf, x + 2, y, &locale::take_width(&chat.title, tw), st, tw);
                    // A local row is a tab id the mouse can open; a remote chat is informational
                    // (its `enter` switches through `fleet_switch`, not this hit test).
                    if chat.machine.is_none() {
                        self.tab_hits.push((Rect::new(area.x, y, w, 1), Some(chat.id.clone())));
                    }
                    // The chat the app is actually on keeps a marker, so a switch does not lose it.
                    if active_chat == Some(i) && !selected {
                        let mx = area.right().saturating_sub(2);
                        put(buf, mx, y, "•", fg(t.accent(200)).bg(effective_bg.tui()), 1);
                    }
                }
                FleetRow::ChatMeta(g, c) => {
                    // `model · $cost` on its own line, indented to the title's column and muted:
                    // context for the chat above it, never a target of its own.
                    let meta = fleet_suffix(&groups[g].chats[c]);
                    let tw = (w as usize).saturating_sub(6);
                    let st = fg(tint(t.text.muted, bg, 0.4)).bg(bg.tui());
                    put(buf, area.x + 5, y, &locale::take_width(&meta, tw), st, tw);
                }
                FleetRow::Hint(label) => {
                    // The rail is empty of chats: a muted note where the first title would be,
                    // telling the user where they went. Never bold, never highlighted, never a
                    // target — `selectable_rows` does not name it.
                    let tw = (w as usize).saturating_sub(6);
                    let st = fg(tint(t.text.muted, bg, 0.4)).bg(bg.tui());
                    put(buf, area.x + 5, y, &locale::take_width(label, tw), st, tw);
                }
            }
        }
        if self.resizing == Some(super::tabs::Resizing::Rail) {
            for yy in area.top()..area.bottom() {
                buf[(area.right() - 1, yy)].set_bg(t.background.raised.high.tui());
            }
        }
    }

    /// Another machine's chat, read-only: the summary the peer reported, with the banner that says
    /// where it lives. Sending to it is phase C, so there is no prompt here.
    fn open_remote_chat(&mut self, machine: &RemoteMachine, chat: &FleetChat) {
        let t = self.theme().clone();
        // The banner is wrapped, so it occupies one row per wrapped line: flattening the wrap
        // back into a single `SLine` would clip every row after the first and drop the end of
        // the sentence (including the machine name, on a long one).
        let mut lines: Vec<SLine> = wrap(
            &[
                seg("Read-only: ", fg(t.text.feedback.warning.base)),
                seg(format!("this chat lives on {}, another machine. Replying from here comes in a later phase.", machine.name), fg(t.text.muted)),
            ],
            DIALOG_WIDTH,
            Wrap::Word,
        )
        .into_iter()
        .map(SLine::new)
        .collect();
        lines.push(SLine::blank());
        let mut row = |label: &str, value: String| {
            lines.push(SLine::new(clip(&[seg(format!("{label:<10}"), fg(t.text.muted)), seg(value, fg(t.text.base))], DIALOG_WIDTH)));
        };
        row("Machine", machine.name.clone());
        row("Model", chat.model.clone().unwrap_or_else(|| "—".into()));
        row("Cost", locale::usd(chat.cost));
        let status = match (&chat.status.attention, chat.status.busy, chat.status.unread) {
            (Some("permission"), ..) => "waiting for approval",
            (Some(_), ..) => "waiting for an answer",
            (_, true, _) => "working",
            (_, _, Some("error")) => "failed",
            (_, _, Some(_)) => "finished",
            _ => "idle",
        };
        row("Status", status.into());
        row("Session", chat.id.clone());
        if !chat.pending.is_empty() {
            lines.push(SLine::blank());
            for p in &chat.pending {
                let mut text = format!("{} {}", p.action, p.resources.join(" "));
                if let Some(agent) = &p.agent {
                    text.push_str(&format!(" ({agent})"));
                }
                lines.push(SLine::new(clip(&[seg("pending    ", fg(t.text.feedback.warning.base)), seg(text, fg(t.text.base))], DIALOG_WIDTH)));
            }
        }
        self.open_dialog(Dialog::new("fleet-chat", Body::Text(Box::new(TextDialog::new(chat.title.clone(), lines)))));
    }
}

/// Another machine's row for the rail.
fn remote_chat(machine: &RemoteMachine, rs: &RemoteSession, status: TabStatus) -> FleetChat {
    FleetChat {
        id: rs.session.id.clone(),
        machine: Some(machine.id.clone()),
        title: rs.session.display_title(),
        model: rs.session.model.as_ref().map(model_short),
        cost: rs.session.cost,
        status,
        pending: rs.pending.clone(),
    }
}
