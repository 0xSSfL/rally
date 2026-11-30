//! The fleet: every machine's chats in one rail (`docs/FLEET.md`, phase B).
//!
//! The rail has always listed this client's open tabs. With `tabs.fleet` on it becomes a
//! two-level list — a header per machine, that machine's chats beneath — where the other
//! machines' rows come from a source the `rally` crate injects ([`FleetSource`]). The TUI must
//! not link `rally-connect`: that would drag the X25519/AES relay transport into the TUI binary,
//! so the fan-out lives in the binary that already has it and arrives here as a hook, exactly
//! like `ServiceHooks::reconnect` (`app/mod.rs`).
//!
//! A machine that cannot answer is one muted row carrying its reason ("offline", "too old"): a
//! peer being down must never blank the rest of the rail.

use super::tabs::{SESSION_CONTENT_MIN_WIDTH, SESSION_SIDEBAR_WIDTH, TabStatus, is_turn_running};
use super::{App, Route, Toast};
use crate::api::types::{FactorySnapshot, FactoryTask, FactoryClaim, ModelRef, SessionInfo};
use crate::theme::{Rgba, Theme, tint};
use crate::ui::dialog::{Action, Body, Dialog, Opt, Select, Size, TextDialog};
use crate::ui::text::*;
use crate::util::locale::{self, width as sw};
use futures::future::BoxFuture;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;

/// The local machine's header. Every other machine is named by its relay device name.
pub const LOCAL_MACHINE: &str = "this machine";
/// Dialog purpose of the centered environment picker (`ctrl+space e`).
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

/// Injected by the `rally` crate (`TuiOptions::turn`): tell the machine being driven to use the
/// driver's own provider credential for the next turn it runs. The TUI cannot send this itself —
/// the relay transport is not linked into it — so the binary that can does it here, exactly as
/// [`SwitchHook`] resolves an endpoint.
///
/// The returned future must be **awaited before the prompt is sent**: the prompt travels over the
/// HTTP proxy while this offer travels over the relay, two transports with no ordering between
/// them, so an offer still in flight can arrive after the peer already admitted the turn — which
/// then runs on the peer's own config and the feature silently does nothing.
#[derive(Clone)]
pub struct TurnHook(Arc<dyn Fn(&RemoteMachine, &str, &ModelRef) -> BoxFuture<'static, anyhow::Result<()>> + Send + Sync>);

impl TurnHook {
    pub fn new(f: impl Fn(&RemoteMachine, &str, &ModelRef) -> BoxFuture<'static, anyhow::Result<()>> + Send + Sync + 'static) -> TurnHook {
        TurnHook(Arc::new(f))
    }

    /// Offer the driver's credential and model choice to `machine`, for the turn `session` is
    /// about to run. Resolves once the peer has answered; an error is the caller's to ignore.
    pub fn offer(&self, machine: &RemoteMachine, session: &str, model: &ModelRef) -> BoxFuture<'static, anyhow::Result<()>> {
        (self.0)(machine, session, model)
    }
}

impl std::fmt::Debug for TurnHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TurnHook")
    }
}

// ---- remote factory floor: read-only per-machine snapshots (`plan/factory-floor.md` F4) --------
//
// The Factory tab's own data path (`app/factory.rs`) reads the connected server through
// `Client::factory_snapshot()`. Putting the *fleet's* machines on that floor needs one read per
// machine. The TUI cannot link `rally-connect`, so it cannot open the relay HTTP proxy itself; the
// binary already resolves a `RemoteMachine` to a loopback endpoint through that proxy in
// `switch_env_hook` (`crates/rally/src/commands/mod.rs`). [`SwitchHook::resolve`] is that same
// seam, and it is a pure `Fn(&RemoteMachine) -> Endpoint`: resolving a machine for a *read* never
// moves this app's client or its environment. Each gather builds a short-lived [`Client`] for the
// resolved endpoint, calls the landed `/api/rally/factory/snapshot`, and drops it. No second
// transport, no control action, no write, no config or credential material in any returned field.

/// Why one machine's factory snapshot could not be read. A machine that answers with an empty
/// floor is [`RemoteFactoryStatus::Ok`] with empty rows — an error is never disguised as emptiness.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RemoteFactoryStatus {
    /// The peer answered (its rows may be empty).
    #[default]
    Ok,
    /// `404`/`501`: the peer runs an older rally without the factory route.
    TooOld,
    /// The peer could not be reached or timed out. Not an empty floor.
    Offline,
    /// Any other failure, with a short, redacted reason.
    Failed(String),
}

impl RemoteFactoryStatus {
    /// A short label for the view, never a transport detail or a secret.
    pub fn label(&self) -> &'static str {
        match self {
            RemoteFactoryStatus::Ok => "ok",
            RemoteFactoryStatus::TooOld => "too old",
            RemoteFactoryStatus::Offline => "offline",
            RemoteFactoryStatus::Failed(_) => "failed",
        }
    }

    /// The message a view may render, with the same redaction applied to the reason.
    pub fn message(&self) -> String {
        match self {
            RemoteFactoryStatus::Ok => String::new(),
            RemoteFactoryStatus::TooOld => "too old — upgrade rally there".into(),
            RemoteFactoryStatus::Offline => "offline".into(),
            RemoteFactoryStatus::Failed(e) => redact_factory_text(e),
        }
    }
}

/// One task or claim row with provenance: where it came from. `machine` is `LOCAL_MACHINE` for
/// this machine's rows and the relay device name for a peer's. Reuses the landed wire types; no
/// credential, config, `authToken` or turn-offer field is added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteFactoryRow {
    Task { machine: String, task: FactoryTask },
    Claim { machine: String, claim: FactoryClaim },
}

impl RemoteFactoryRow {
    pub fn machine(&self) -> &str {
        match self {
            RemoteFactoryRow::Task { machine, .. } | RemoteFactoryRow::Claim { machine, .. } => machine,
        }
    }
}

/// One machine's factory data, including machines that could not be read. Identity comes from the
/// existing [`RemoteMachine`], so the view can show no more than id/name/online state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteFactoryMachine {
    pub machine: RemoteMachine,
    pub status: RemoteFactoryStatus,
    pub tasks: Vec<FactoryTask>,
    pub claims: Vec<FactoryClaim>,
}

impl RemoteFactoryMachine {
    /// This machine's provenance label, for rows built from its snapshot.
    fn provenance(&self) -> &str {
        if self.machine.id.is_empty() || self.machine.name == LOCAL_MACHINE {
            LOCAL_MACHINE
        } else {
            &self.machine.name
        }
    }
}

/// The combined result: one entry per machine in fleet order (this machine first), each with the
/// landed `FactorySnapshot` rows and its own status. Pure data; the view owns rendering.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteFactorySnapshot {
    pub machines: Vec<RemoteFactoryMachine>,
}

impl RemoteFactorySnapshot {
    /// Every task row with its provenance, in machine order.
    pub fn tasks(&self) -> Vec<RemoteFactoryRow> {
        self.machines
            .iter()
            .flat_map(|m| m.tasks.iter().map(|t| RemoteFactoryRow::Task { machine: m.provenance().to_string(), task: t.clone() }))
            .collect()
    }

    /// Every claim row with its provenance, in machine order.
    pub fn claims(&self) -> Vec<RemoteFactoryRow> {
        self.machines
            .iter()
            .flat_map(|m| m.claims.iter().map(|c| RemoteFactoryRow::Claim { machine: m.provenance().to_string(), claim: c.clone() }))
            .collect()
    }

    /// Machines that could not be read, for a view that wants to explain an empty floor.
    pub fn problems(&self) -> Vec<&RemoteFactoryMachine> {
        self.machines.iter().filter(|m| m.status != RemoteFactoryStatus::Ok).collect()
    }
}

/// Markers that mean "this is secret material", matched case-insensitively. The same policy the
/// server applies before crossing the relay, applied again on the client so a peer that skipped it
/// cannot turn the floor into a config/credential viewer.
const FACTORY_SECRET_MARKERS: &[&str] = &[
    "token", "apikey", "api_key", "secret", "password", "credential", "bearer", "private_key", "private-key", "authtoken", "auth_token", "auth-token", "turn_offer", "turn-offer", "turnoffer",
];

/// Replace secret-looking text before it reaches a returned field. Ordinary paths and names pass.
pub fn redact_factory_text(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    if FACTORY_SECRET_MARKERS.iter().any(|m| lower.contains(m)) {
        "[redacted]".to_string()
    } else {
        s.to_string()
    }
}

/// Apply the redaction policy to one wire task, field by field. Unknown fields are dropped by
/// serde already; this covers a peer that echoes a secret-looking value in a rendered field.
fn clean_task(mut t: FactoryTask) -> FactoryTask {
    t.key = redact_factory_text(&t.key);
    t.root = redact_factory_text(&t.root);
    t.slug = redact_factory_text(&t.slug);
    t.directory = redact_factory_text(&t.directory);
    t.branch = redact_factory_text(&t.branch);
    t.created_by = redact_factory_text(&t.created_by);
    t
}

/// Apply the redaction policy to one wire claim, field by field.
fn clean_claim(mut c: FactoryClaim) -> FactoryClaim {
    c.key = redact_factory_text(&c.key);
    c.root = redact_factory_text(&c.root);
    c.path = redact_factory_text(&c.path);
    c.owner = redact_factory_text(&c.owner);
    c.session_id = redact_factory_text(&c.session_id);
    c
}

/// Classify a read failure. `404`/`501` means "older peer" — a real answer saying the route is
/// absent — while every transport/timeout failure means "offline". Never a crash or empty floor.
pub fn factory_failure(e: &anyhow::Error) -> RemoteFactoryStatus {
    if let Some(api) = e.downcast_ref::<crate::api::ApiError>() && matches!(api.status, 404 | 501) {
        return RemoteFactoryStatus::TooOld;
    }
    // reqwest's top-level message is "error sending request for url (…)" — the real reason is in
    // the source chain ("connection refused", "dns error", "operation timed out"). Walk it so a
    // transport failure reads as offline, never as a floor with no explanation.
    let mut text = crate::api::error_message(e).to_ascii_lowercase();
    let mut source: Option<&(dyn std::error::Error + 'static)> = e.source();
    while let Some(cause) = source {
        text.push(' ');
        text.push_str(&cause.to_string().to_ascii_lowercase());
        source = cause.source();
    }
    if text.contains("offline")
        || text.contains("timed out")
        || text.contains("timeout")
        || text.contains("connection")
        || text.contains("connect")
        || text.contains("unreachable")
        || text.contains("dns")
        || text.contains("error sending request")
    {
        RemoteFactoryStatus::Offline
    } else {
        RemoteFactoryStatus::Failed(redact_factory_text(&crate::api::error_message(e)))
    }
}

/// Pure mapping: one machine plus its per-machine JSON reply → that machine's factory data.
/// `reply` is the already-decoded `/api/rally/factory/snapshot` body. A parse failure is reported
/// as a failed machine, never as an empty one.
pub fn parse_factory_machine(machine: RemoteMachine, reply: &serde_json::Value) -> RemoteFactoryMachine {
    let status = if !machine.online || machine.error.is_some() {
        RemoteFactoryStatus::Offline
    } else {
        RemoteFactoryStatus::Ok
    };
    match serde_json::from_value::<FactorySnapshot>(reply.clone()) {
        Ok(wire) if status == RemoteFactoryStatus::Ok => RemoteFactoryMachine {
            machine,
            status,
            tasks: wire.tasks.into_iter().map(clean_task).collect(),
            claims: wire.claims.into_iter().map(clean_claim).collect(),
        },
        Ok(_) => RemoteFactoryMachine { machine, status, tasks: Vec::new(), claims: Vec::new() },
        Err(e) => RemoteFactoryMachine {
            machine,
            status: RemoteFactoryStatus::Failed(redact_factory_text(&format!("unexpected factory reply: {e}"))),
            tasks: Vec::new(),
            claims: Vec::new(),
        },
    }
}

/// Pure mapping: the combined result from a fleet snapshot and one reply per machine id. A
/// machine with no reply is `offline` (a timeout), not empty. `local` is this machine and is read
/// from `local_reply`, so a later phase can put both local and remote rows on one floor.
pub fn combine_remote_factory(
    fleet: &FleetSnapshot,
    local_reply: Option<&serde_json::Value>,
    replies: &HashMap<String, serde_json::Value>,
) -> RemoteFactorySnapshot {
    let mut machines = Vec::new();
    // This machine first, named `local`, with the same identity shape a `RemoteMachine` has.
    let local = RemoteMachine { id: String::new(), name: LOCAL_MACHINE.to_string(), online: true, error: None };
    match local_reply {
        Some(reply) => machines.push(parse_factory_machine(local, reply)),
        None => machines.push(RemoteFactoryMachine { machine: local, status: RemoteFactoryStatus::Offline, tasks: Vec::new(), claims: Vec::new() }),
    }
    for (m, _) in &fleet.machines {
        if fleet.local_id.as_deref().is_some_and(|id| !id.is_empty() && id == m.id) {
            // The relay lists this machine too; it is already the `local` entry above.
            continue;
        }
        if !m.online || m.error.is_some() {
            machines.push(RemoteFactoryMachine { machine: m.clone(), status: RemoteFactoryStatus::Offline, tasks: Vec::new(), claims: Vec::new() });
            continue;
        }
        match replies.get(&m.id) {
            Some(reply) => machines.push(parse_factory_machine(m.clone(), reply)),
            None => machines.push(RemoteFactoryMachine { machine: m.clone(), status: RemoteFactoryStatus::Offline, tasks: Vec::new(), claims: Vec::new() }),
        }
    }
    RemoteFactorySnapshot { machines }
}

impl App {
    /// Gather every machine's factory floor through the same proxy path the fleet rail uses.
    /// For each online machine (this machine included) the injected [`SwitchHook`] resolves a
    /// loopback endpoint; a short-lived `Client` reads `/api/rally/factory/snapshot` from it. The
    /// app's own client and environment are never touched — this is a read, not a switch. The
    /// returned future resolves even when machines fail: failures are per-machine statuses.
    pub fn gather_remote_factory(&self) -> BoxFuture<'static, anyhow::Result<RemoteFactorySnapshot>> {
        let Some(hook) = self.opts.switch_env.clone() else {
            return Box::pin(async { Err(anyhow::anyhow!("run `rally connect setup` to see your other machines")) });
        };
        let fleet = self.fleet.snapshot.clone().unwrap_or_default();
        let local_id = fleet.local_id.clone();
        let directory = self.client.directory.clone();
        Box::pin(async move {
            // One short-lived client per machine. Clones of `App::client` would share its swappable
            // `Conn`, so a switch mid-gather would redirect reads to the wrong peer; a fresh Client
            // pins each machine's endpoint for the life of its own request.
            let mut targets: Vec<(RemoteMachine, Option<crate::api::Client>)> = Vec::new();
            let local = RemoteMachine { id: String::new(), name: LOCAL_MACHINE.to_string(), online: true, error: None };
            for m in std::iter::once(local).chain(fleet.machines.iter().map(|(m, _)| m.clone())) {
                if local_id.as_deref().is_some_and(|id| !id.is_empty() && id == m.id) {
                    continue;
                }
                // A machine the fleet reported offline/error is not asked: it is a timeout row.
                if !m.online || m.error.is_some() {
                    targets.push((m, None));
                    continue;
                }
                let client = match hook.resolve(&m) {
                    Ok(Some(endpoint)) => crate::api::Client::new(&endpoint.url, endpoint.password.as_deref(), &directory),
                    // No endpoint means this machine cannot be reached from here: offline, not empty.
                    Ok(None) | Err(_) => {
                        targets.push((m, None));
                        continue;
                    }
                };
                targets.push((m, Some(client)));
            }
            let reads = targets.into_iter().map(|(m, client)| async move {
                let Some(client) = client else {
                    return RemoteFactoryMachine { machine: m, status: RemoteFactoryStatus::Offline, tasks: Vec::new(), claims: Vec::new() };
                };
                match client.factory_snapshot().await {
                    Ok(wire) => RemoteFactoryMachine {
                        machine: m,
                        status: RemoteFactoryStatus::Ok,
                        tasks: wire.tasks.into_iter().map(clean_task).collect(),
                        claims: wire.claims.into_iter().map(clean_claim).collect(),
                    },
                    Err(e) => RemoteFactoryMachine { machine: m, status: factory_failure(&e), tasks: Vec::new(), claims: Vec::new() },
                }
            });
            Ok(RemoteFactorySnapshot { machines: futures::future::join_all(reads).await })
        })
    }

    /// Spawn a read-only remote gather and keep the result in [`Fleet::remote_factory`]. The floor
    /// calls this from its `r` refresh path; a whole-gather failure leaves the previous snapshot in
    /// place and is reported as a toast, never as an empty floor. Per-machine failures are already
    /// statuses inside the snapshot.
    pub fn refresh_remote_factory(&mut self) {
        let fut = self.gather_remote_factory();
        self.spawn(fut, |app, result| match result {
            Ok(snapshot) => {
                app.fleet.remote_factory = Some(snapshot);
                app.dirty = true;
            }
            Err(e) => {
                app.toast(crate::app::Toast::new("error", format!("Could not read other machines: {e}")));
            }
        });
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
    /// The last read-only factory snapshot gathered across every Connect machine. `None` until
    /// the first gather; per-machine failures are statuses inside it, never an error that blanks
    /// the floor. Refreshed from the same `r` key that reloads the local floor.
    pub remote_factory: Option<RemoteFactorySnapshot>,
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
    /// A chat a restored workspace wants opened, held until the post-switch session list arrives so
    /// the id can be checked against *this* server before anything routes to it.
    pub restore_open: Option<String>,
    /// Each environment's own workspace, keyed by the environment name a switch recorded in
    /// [`Fleet::env`]. Switching away saves the workspace you were in and switching back restores
    /// it, so tabs, the open chat, scroll positions and drafts survive the move — while a tab id
    /// from another server can never be restored onto the one you are on.
    pub workspaces: HashMap<String, Workspace>,
}

/// What one environment's workspace remembers across a switch: the tabs open there, which chat was
/// in front, where each transcript was scrolled, and the drafts typed but not sent.
///
/// Every id in here belongs to the server that environment runs. Restoring it is only ever safe on
/// that same environment, which is why the map is keyed by name and a restore happens only after a
/// switch back to it — never on a switch to a different machine.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Workspace {
    /// Open tabs, in order (`App::tabs`).
    pub tabs: Vec<String>,
    /// Recently closed tabs, so `ctrl+shift+t` still works after a return (`App::closed_tabs`).
    pub closed_tabs: Vec<String>,
    /// The chat in front, if any (`Route::Session`).
    pub open: Option<String>,
    /// Lines scrolled up from the bottom, per session (`App::views`).
    pub scroll: HashMap<String, usize>,
    /// Unsent prompts, per session (`App::drafts`).
    pub drafts: HashMap<String, crate::state::PromptInfo>,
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

/// The workspace key for a machine a switch is entering: the same name `apply_switch` writes into
/// [`Fleet::env`], so saving on the way out and restoring on the way in always agree.
fn workspace_key(machine: &RemoteMachine) -> String {
    if machine.name.is_empty() {
        LOCAL_MACHINE.to_string()
    } else {
        machine.name.clone()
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
    /// Everything parked stays reachable through `ctrl+space l`. One definition, shared by the rail,
    /// the picker's active count and the tests.
    pub fn is_active(&self) -> bool {
        self.status.busy || self.status.attention.is_some() || self.status.unread.is_some()
    }
}

/// A machine header plus its chats.
#[derive(Clone, Debug)]
pub struct MachineGroup {
    pub machine: RemoteMachine,
    pub chats: Vec<FleetChat>,
}

impl MachineGroup {
    /// Is this environment *active*, i.e. does it belong on the rail at all?
    ///
    /// An environment is a place you can be, so it is active only when it answers. Two fields say
    /// that, and both must be happy:
    ///
    /// - `online` — the relay saw the device inside its online window (the hook derives it from
    ///   `last_seen`, then narrows it once the request comes back);
    /// - `error` — why the machine could not be read (`offline`, `too old`, a transport error).
    ///
    /// In practice they agree: the binary's fleet hook builds every machine with
    /// `online: error.is_none()`, and a peer that answers is built by [`parse_fleet_machine`] with
    /// `online: true, error: None`. Requiring both keeps a hand-built or future snapshot honest —
    /// either field being unhappy means "not a place you can be", and a machine you cannot switch
    /// to must not hold a row in either rail section.
    ///
    /// The *connected* environment is the exception, and it is not special-cased here: it is built
    /// by [`App::current_env_group`] with `online: true, error: None`, because you are in it and it
    /// is by definition a place you can be.
    pub fn is_active(&self) -> bool {
        self.machine.online && self.machine.error.is_none()
    }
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
    /// What the chat has spent, on its own line under the title. Drawn, never selectable.
    ChatMeta(usize, usize),
    /// A muted note under the `agents` heading when nothing is running anywhere. Drawn, never
    /// selectable: it explains the empty rail, it is not an entry in it.
    Hint(&'static str),
}

/// What an empty `agents` section says: the rail is not broken, it is quiet, and where the rest of
/// the chats are. Drawn muted, never selectable.
pub const FLEET_EMPTY_HINT: &str = "nothing running · ctrl+space l for all chats";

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
/// (the command palette / `ctrl+space n`).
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
    // Indices are kept into `groups` (never renumbered), because `FleetRow::Machine(g)` /
    // `Chat(g, c)` and `fleet_content_width` both address the slice the caller passed in.
    let shown: Vec<(usize, &MachineGroup)> = groups.iter().enumerate().filter(|(_, g)| g.is_active()).collect();
    if shown.is_empty() {
        // Nothing to show at all: a heading with nothing under it would look broken, so the rail is
        // one muted, never-selectable note.
        return vec![FleetRow::Hint(FLEET_EMPTY_HINT)];
    }
    let mut rows = Vec::with_capacity(shown.len() * 2 + 3);
    // Environments: where you can be.
    rows.push(FleetRow::Section("environments"));
    for &(g, _) in &shown {
        rows.push(FleetRow::Machine(g));
    }
    // Agents: what you can open, each under its machine's name so a chat is never ambiguous about
    // which machine it runs on. A quiet fleet still gets the heading, so the hint below has
    // somewhere to sit.
    rows.push(FleetRow::Section("agents"));
    let mut quiet = true;
    for &(g, group) in &shown {
        if group.chats.is_empty() {
            continue;
        }
        quiet = false;
        rows.push(FleetRow::AgentMachine(g));
        for c in 0..group.chats.len() {
            rows.push(FleetRow::Chat(g, c));
            // What the chat has spent, on its own line under the title so the title keeps the
            // whole row's width. Only a chat that cost something gets the line; one that spent
            // nothing has no second line at all, which is the clean rail. Drawn, never selectable.
            if !fleet_suffix(&group.chats[c]).is_empty() {
                rows.push(FleetRow::ChatMeta(g, c));
            }
        }
    }
    // Nothing is live anywhere: say where the rest of the chats went. Drawn muted and never
    // selectable, so the empty rail explains itself without becoming an entry.
    if quiet {
        rows.push(FleetRow::Hint(FLEET_EMPTY_HINT));
    }
    rows
}

/// The widest line the rail would draw, in columns: machine names, section headings, chat titles
/// and their spend sublines, with the indentation and the one-cell margins. The rail's default
/// width is this, clamped — computed from the content, never from what was last drawn, so it
/// cannot oscillate between two widths from frame to frame.
pub fn fleet_content_width(groups: &[MachineGroup], rows: &[FleetRow]) -> u16 {
    let mut widest = 0usize;
    for row in rows {
        let (indent, text, tail) = match *row {
            // `● name` with one cell of left margin, one of glyph, one of space.
            FleetRow::Machine(g) | FleetRow::AgentMachine(g) => (3, groups[g].machine.name.clone(), 0),
            // The heading keeps a cell of margin before it and one of rule after it; the rule
            // itself fills whatever is left, so it never asks for more width.
            FleetRow::Section(label) => (1, label.to_string(), 3),
            // `• title`: the dot at x+3, the title two cells later.
            FleetRow::Chat(g, c) => (5, groups[g].chats[c].title.clone(), 0),
            FleetRow::ChatMeta(g, c) => (5, fleet_suffix(&groups[g].chats[c]), 0),
            // The empty-state note sits where a chat title would, at the same indent.
            FleetRow::Hint(label) => (5, label.to_string(), 0),
        };
        widest = widest.max(indent + sw(&text) + tail);
    }
    // One cell of left margin, one of right margin.
    (widest + 2).min(u16::MAX as usize) as u16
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

/// Indices of the chat rows only — the sessions `ctrl+space l` style navigation and `sync_fleet_selection`
/// care about.
pub fn chat_rows(rows: &[FleetRow]) -> Vec<usize> {
    rows.iter().enumerate().filter(|(_, r)| matches!(r, FleetRow::Chat(..))).map(|(i, _)| i).collect()
}

/// `$cost`, or nothing when a chat has spent nothing.
///
/// The model used to sit on this line too. It does not any more: a rail of chats that all run the
/// same model repeated the same string under every title and read as noise, so the subline now
/// carries only the one figure that differs between chats. A chat that has spent nothing — the
/// common case, and every chat on a free model — draws no subline at all.
fn fleet_suffix(chat: &FleetChat) -> String {
    if chat.cost > 0.0 { locale::usd(chat.cost) } else { String::new() }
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

    /// The machine this TUI is driving, when it is not this one — and only when a real relay device
    /// id addresses it.
    ///
    /// A switch records both the name and the relay id (`Fleet::env`, `Fleet::env_id`), and the
    /// snapshot still lists that device, so a name may *find* the snapshot entry; the id that comes
    /// back is the snapshot's, not the name's. The name is never an address of its own: the returned
    /// machine is what [`App::turn_offer`] hands to the hook, which seals the driver's provider key
    /// over the relay, and the peer resolves the target by `id == target || name == target` across
    /// every account group. A device name is whatever the registering device chose, so it is neither
    /// unique nor authenticated — an id made from a name can deliver the key to a different machine
    /// that shares it (or registered it first), and the driver would see success while its real peer
    /// never got an offer.
    ///
    /// `None` therefore means "not identified": a local turn, or `--server`/a restored workspace to
    /// a peer the fleet never resolved. That is a silent skip, not a failure — the prompt still runs,
    /// on the peer's own key.
    fn driven_machine(&self) -> Option<RemoteMachine> {
        let id = self.fleet.env_id.clone().filter(|i| !i.is_empty());
        let name = self.fleet.env.clone().filter(|n| !n.is_empty());
        // Only an entry with an id of its own can answer for the peer: the local group's machine has
        // an empty id and is the one we are already on.
        if let Some(snapshot) = &self.fleet.snapshot
            && let Some((machine, _)) = snapshot.machines.iter().find(|(m, _)| {
                !m.id.is_empty() && (id.as_deref() == Some(m.id.as_str()) || name.as_deref() == Some(m.name.as_str()))
            })
        {
            return Some(machine.clone());
        }
        // No snapshot entry to borrow an id from, so only a recorded id can address the machine.
        let id = id?;
        Some(RemoteMachine { id, name: name.unwrap_or_default(), online: true, error: None })
    }

    /// What the prompt about to be sent needs so a driven peer runs its turn on this machine's
    /// provider key *and* this machine's model choice: the hook, the machine, and the model.
    /// `None` — and therefore an unchanged prompt path — for a local turn, for a build with no
    /// hook, and when the machine or the model cannot be named. Skipping is silent on purpose: a
    /// peer that has not opted in must never make sending a prompt fail.
    ///
    /// The model travels with the offer because a remote chat's picker writes here, not to the
    /// peer's session row: without it the peer would run whatever model *it* last had, which is
    /// the exact substitution the picker promised not to make.
    ///
    /// The machine comes from [`App::driven_machine`], which only ever returns a real relay device
    /// id: the hook seals the key to whatever public key the relay lists under that id, so a target
    /// derived from a name could hand the key to the wrong machine.
    pub fn turn_offer(&self) -> Option<(TurnHook, RemoteMachine, ModelRef)> {
        if !self.health_remote() {
            return None;
        }
        let hook = self.opts.turn.clone()?;
        let machine = self.driven_machine()?;
        let mut model = self.current_model()?;
        // The variant is part of the choice, not decoration: `submit` writes it onto the model it
        // persists, and a remote turn persists nothing, so without it the peer would run the model
        // the caller picked at whatever effort *its* row holds — a different answer from the one
        // the picker showed.
        model.variant = self.current_variant();
        Some((hook, machine, model))
    }

    /// The local group: the environment this TUI is connected to and its chats. It is the first
    /// group in the rail, named after `fleet.env` (falling back to `LOCAL_MACHINE`), so a switch
    /// does not leave a stale label. Its chats come from the connected server's store, not from
    /// `tabs`: after a switch the server's sessions are what the rail has to show.
    pub fn current_env_group(&self) -> MachineGroup {
        MachineGroup {
            machine: RemoteMachine {
                id: String::new(),
                name: self.fleet.env.clone().unwrap_or_else(|| LOCAL_MACHINE.into()),
                online: true,
                error: None,
            },
            chats: self.local_chats(),
        }
    }

    /// The rail's groups: the connected environment first, then every machine in the fleet
    /// snapshot with its chats. Seeing the other machines' agents while working locally is the
    /// whole point of the rail; `ctrl+space e` opens the picker as the switching surface.
    ///
    /// This is the *live board*, so only active chats survive ([`FleetChat::is_active`]): a chat
    /// that finished and was read, or never ran, is history and does not belong on the rail. An
    /// open tab does not keep it there — the rail is not a tab list. The filter lives here rather
    /// than in [`App::fleet_groups_from`] because that merge also feeds `remote_alerts`, which has
    /// to see a chat the moment it finishes — including the poll where it stops being active.
    pub fn fleet_groups(&self) -> Vec<MachineGroup> {
        self.fleet_groups_from(self.fleet.snapshot.as_ref())
            .into_iter()
            .filter(MachineGroup::is_active)
            .map(|mut g| {
                g.chats.retain(FleetChat::is_active);
                g
            })
            .collect()
    }

    /// Every chat the rail *would* show before the active filter: the raw machine-centric merge
    /// (connected environment first, then every machine in the given snapshot). Shared by the
    /// picker's counts and by the refresh's transition alerts; deliberately unfiltered.
    pub fn fleet_groups_from(&self, snapshot: Option<&FleetSnapshot>) -> Vec<MachineGroup> {
        // The first group is the connected server, built from the sessions its sync put in the
        // store. The open tabs are just a view onto those sessions, not the source of the rail.
        let mut groups = vec![self.current_env_group()];
        if let Some(snapshot) = snapshot {
            for (machine, sessions) in &snapshot.machines {
                // The relay still lists our own device as remote after a switch: the first group
                // is that very machine, built from the connected server's store. Skip it here so
                // the rail shows one header per machine, not a duplicate of the one we are on.
                if self.fleet.is_current_env(machine) {
                    continue;
                }
                groups.push(MachineGroup {
                    machine: machine.clone(),
                    chats: sessions.iter().map(|rs| remote_chat(machine, rs)).collect(),
                });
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
            .map(|s| self.local_chat(&s.id))
            .collect()
    }

    /// This machine's row for a session in the connected server's store. An open tab keeps the
    /// richer `tab_status`; a session that is not open here derives its status from the
    /// `SessionInfo` the server reported instead.
    fn local_chat(&self, id: &str) -> FleetChat {
        let s = self.store.session(id);
        let status = if self.tabs.iter().any(|t| t == id) {
            self.tab_status(id)
        } else if let Some(s) = s {
            // A turn is running while its last start is newer than the last finish, the same
            // rule `remote_status` uses for another machine's chat.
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
        } else {
            TabStatus::default()
        };
        FleetChat {
            id: id.to_string(),
            machine: None,
            title: self.tab_title(id),
            model: s.and_then(|s| s.model.as_ref()).map(model_short),
            cost: s.map(|s| s.cost).unwrap_or(0.0),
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
                    // A poll can reorder the chats under the cursor. Follow the open session while
                    // the rail does not own the keyboard; while it does, the cursor stays the
                    // user's to move.
                    app.sync_fleet_selection_unfocused();
                }
                Err(e) => app.fleet.error = Some(crate::api::error_message(&e)),
            }
            app.dirty = true;
        });
        self.dirty = true;
    }

    /// Keep the rail's cursor on the active session. `ctrl+tab`, `ctrl+1…9` and the rail's own
    /// `enter` change the route directly; without this the panel keeps highlighting the previous
    /// chat.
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

    /// The position in `selectable` the rail draws as highlighted, from the same groups and rows
    /// the draw pass uses.
    ///
    /// The cursor is the highlight only while the rail owns the keyboard — arrows, `enter` and the
    /// numbered jump must act on exactly the row drawn as selected. Otherwise the highlight follows
    /// the session in the main pane (resolved through the store root), so a fleet poll or a session
    /// refresh that reorders `local_chats()` cannot leave the white row on a different chat than
    /// the transcript. A session with no row on the rail (Home, or a chat that was read) falls back
    /// to the clamped cursor. The busy dot is independent: it is computed from each chat's own
    /// status, never from this position.
    pub(super) fn fleet_highlight_pos(&self, groups: &[MachineGroup], rows: &[FleetRow], selectable: &[usize]) -> Option<usize> {
        if selectable.is_empty() {
            return None;
        }
        let cursor = self.fleet.selected.min(selectable.len() - 1);
        if self.fleet.focus {
            return Some(cursor);
        }
        let open = self.session_id().map(|id| self.store.root(id));
        let on_rail = open.and_then(|id| {
            selectable.iter().position(|&r| match rows[r] {
                FleetRow::Chat(g, c) => groups[g].chats[c].machine.is_none() && groups[g].chats[c].id == id,
                _ => false,
            })
        });
        Some(on_rail.unwrap_or(cursor))
    }

    /// The id of the chat the rail highlights, when that row is a chat. Named by id rather than by
    /// index so callers (and tests) cannot mistake a position for a session after the list moves.
    #[cfg(test)]
    pub(super) fn fleet_highlighted_chat(&self) -> Option<String> {
        let groups = self.fleet_groups();
        let rows = fleet_rows(&groups);
        let selectable = selectable_rows(&rows);
        let row = *selectable.get(self.fleet_highlight_pos(&groups, &rows, &selectable)?)?;
        match rows[row] {
            FleetRow::Chat(g, c) => Some(groups[g].chats[c].id.clone()),
            _ => None,
        }
    }

    /// Follow the open session after a refresh changed the rail's rows, but never while the rail
    /// owns the keyboard: there the cursor is the user's, not ours to move.
    pub(super) fn sync_fleet_selection_unfocused(&mut self) {
        if !self.fleet.focus {
            self.sync_fleet_selection();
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
            self.navigate(Route::Session(chat.id.clone()));
        }
        self.dirty = true;
    }

    /// The rail's `enter`: switch this TUI to the selected environment, or open a chat. An    /// environment row switches even with no chats beneath it; a remote machine's chat switches to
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

    /// The rail's chat rows in draw order, with the groups they index into. The numbered list
    /// [`App::fleet_jump`] counts and the order [`App::fleet_cycle`] walks are the same one, so
    /// both take it from here instead of each deriving it and drifting apart.
    fn rail_chats(&self) -> (Vec<MachineGroup>, Vec<(usize, usize)>) {
        let groups = self.fleet_groups();
        let rows = fleet_rows(&groups);
        let chats = chat_rows(&rows)
            .into_iter()
            .filter_map(|i| match rows[i] {
                FleetRow::Chat(g, c) => Some((g, c)),
                _ => None,
            })
            .collect();
        (groups, chats)
    }

    /// Open one rail chat. A local chat becomes the session route; a remote one moves the client
    /// through `apply_switch`, which reports its own failures — the only case worth naming here is
    /// the missing hook, where nothing can carry us to that machine. Shared by
    /// [`App::fleet_jump`] and [`App::fleet_cycle`] so the two cannot disagree about what opening
    /// a chat means, or what a failure says.
    fn open_rail_chat(&mut self, groups: &[MachineGroup], g: usize, c: usize) -> bool {
        self.open_rail_chat_mode(groups, g, c, false)
    }

    /// The same open, with `preview` selecting the read-only path. `ctrl+tab` previews a remote
    /// chat in place; `enter` and `fleet.jump.N` still switch the environment.
    fn open_rail_chat_mode(&mut self, groups: &[MachineGroup], g: usize, c: usize, preview: bool) -> bool {
        let chat = groups[g].chats[c].clone();
        if chat.machine.is_none() {
            self.navigate(Route::Session(chat.id.clone()));
            return true;
        }
        let machine = groups[g].machine.clone();
        if preview {
            return self.open_remote_preview(machine, &chat);
        }
        if self.opts.switch_env.is_none() {
            self.toast(Toast::new("warning", format!("{} cannot be reached from here", machine.name)));
            return false;
        }
        self.apply_switch(&machine, Some(&chat));
        true
    }

    /// Jump straight to the Nth *active* chat on any machine — the same list the rail draws,
    /// numbered top to bottom. It is the keyboard twin of the rail: where `enter` needs the cursor
    /// moved to a row first, this names the chat directly.
    ///
    /// No key reaches this any more: `ctrl+tab` cycles the rail ([`App::fleet_cycle`]) and the
    /// `alt+N` family is gone. It stays as a command so a number can still name a chat from the
    /// palette path and the tests, and so the numbering keeps one owner. Everything it cannot do —
    /// no fleet source, a number past the list, an unreachable machine — is a toast, never a
    /// silent no-op and never a route to an id that belongs to another server.
    pub fn fleet_jump(&mut self, n: usize) -> bool {
        if !self.fleet_enabled() {
            self.toast(Toast::new("info", "The fleet rail is off (tabs.fleet in cli.json)"));
            return false;
        }
        let (groups, chats) = self.rail_chats();
        let Some(&(g, c)) = chats.get(n.saturating_sub(1)) else {
            self.toast(Toast::new("info", format!("No active chat {n} in the fleet")));
            return false;
        };
        self.open_rail_chat(&groups, g, c)
    }

    /// `ctrl+tab` / `ctrl+shift+tab`: walk the rail's active chats by `delta`, wrapping at both
    /// ends. It is a cycle, so past the last chat comes the first and behind the first comes the
    /// last.
    ///
    /// The position is the one [`App::sync_fleet_selection`] keeps the cursor on: the open session
    /// matched against the chat rows. A session that is not on the rail (Home, or a chat that
    /// finished and was read) has no position to move from, so forward starts at the first chat and
    /// backward at the last — the same choice a reader makes pressing the key on an empty screen.
    pub fn fleet_cycle(&mut self, delta: isize) -> bool {
        if !self.fleet_enabled() {
            self.toast(Toast::new("info", "The fleet rail is off (tabs.fleet in cli.json)"));
            return false;
        }
        let (groups, chats) = self.rail_chats();
        if chats.is_empty() {
            self.toast(Toast::new("info", "No active chats in the fleet"));
            return false;
        }
        let open = self.session_id().map(|s| self.store.root(s));
        let at = open.and_then(|id| chats.iter().position(|&(g, c)| groups[g].chats[c].id == id));
        let n = chats.len() as isize;
        let next = match at {
            Some(i) => (i as isize + delta).rem_euclid(n),
            None if delta < 0 => n - 1,
            None => 0,
        };
        let (g, c) = chats[next as usize];
        self.open_rail_chat_mode(&groups, g, c, true)
    }

    /// Open the centered environment picker (`ctrl+space e`). Every machine in the fleet snapshot is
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
                // Remote chats are opened in no tab here, so only what the peer reports counts.
                let active = sessions.iter().map(|rs| remote_chat(m, rs)).filter(|c| c.is_active()).count();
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

    /// Save the workspace of the environment we are about to leave, so a switch back to it can
    /// restore it. Keyed by the same name `apply_switch` writes into [`Fleet::env`]: the rail's
    /// header for that environment, and therefore the identity a later switch back looks up.
    pub(super) fn save_workspace(&mut self) {
        let key = self.current_env_key();
        // The prompt being typed is not in `drafts` yet (only `navigate` moves it there), so take a
        // copy now: otherwise a draft typed and never sent is the one thing a switch loses.
        let mut drafts = self.drafts.clone();
        if !self.editor.is_empty() {
            let sid = self.session_id().unwrap_or("").to_string();
            drafts.insert(sid, self.editor.info());
        }
        let workspace = Workspace {
            tabs: self.tabs.clone(),
            closed_tabs: self.closed_tabs.clone(),
            open: self.session_id().map(|s| s.to_string()),
            scroll: self.views.iter().map(|(id, v)| (id.clone(), v.scroll_from_bottom)).collect(),
            drafts,
        };
        // An empty workspace is the same as none: do not keep a growing map of blank entries for
        // machines visited once and never used.
        if workspace == Workspace::default() {
            self.fleet.workspaces.remove(&key);
        } else {
            self.fleet.workspaces.insert(key, workspace);
        }
    }

    /// Put an environment's workspace back after [`App::clear_switched_state`] wiped the previous
    /// server's state. Ids in a workspace belong to that environment's server, so this only ever
    /// runs for the environment the workspace was saved from.
    ///
    /// The session list has not arrived yet at this point (the post-switch fetch is still in
    /// flight), so the open chat is only *remembered* here and entered in
    /// [`App::adopt_switched_sessions`] once the ids can be checked against that server. A tab or
    /// chat that no longer exists there is dropped rather than routed to.
    pub(super) fn restore_workspace(&mut self, key: &str) {
        let Some(w) = self.fleet.workspaces.get(key).cloned() else { return };
        self.tabs = w.tabs;
        self.closed_tabs = w.closed_tabs;
        for (id, scroll) in w.scroll {
            self.views.insert(id, super::SessionView { scroll_from_bottom: scroll, ..Default::default() });
        }
        self.drafts = w.drafts;
        self.fleet.restore_open = w.open;
        self.dirty = true;
    }

    /// The name of the environment this app is on, as a workspace key. After a switch that is
    /// exactly [`Fleet::env`]. Before any switch it is this machine's relay device name (which is
    /// what a switch *back* to it will look up), falling back to the local label when the snapshot
    /// does not name our own device.
    fn current_env_key(&self) -> String {
        if let Some(name) = self.fleet.env.as_deref().filter(|n| !n.is_empty()) {
            return name.to_string();
        }
        let local = self.fleet.snapshot.as_ref().and_then(|s| {
            let id = s.local_id.as_deref().filter(|i| !i.is_empty())?;
            s.machines.iter().find(|(m, _)| m.id == id).map(|(m, _)| m.name.clone())
        });
        local.filter(|n| !n.is_empty()).unwrap_or_else(|| LOCAL_MACHINE.to_string())
    }

    /// Drop every piece of state that belongs to the server we just left. User preferences
    /// (models, pins, prompt history, keybinds, config) are local and survive the move; anything
    /// keyed by a session id from that server does not. In particular a stale tab id must not stay
    /// open and let `ctrl+space l` route to a session that only exists on the old machine.
    pub(super) fn clear_switched_state(&mut self) {
        let dir = self.store.directory.clone();
        self.store = crate::store::Store::new(&dir);
        self.tabs.clear();
        self.closed_tabs.clear();
        self.views.clear();
        // The transcript renderer caches rows by session id; without this a switch could show the
        // old server's transcript under a new session id (or reuse it for a stale tab).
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
        self.fleet.selected = 0;
        self.fleet.scroll = 0;
        // A fetch started before the switch must not block the one that repopulates the machine we
        // just left; its own completion is harmless (the snapshot is machine-level, not per-server).
        self.fleet.loading = false;
        // This PC's models are keyed to this machine, not to the server we are leaving, so they
        // survive the move. `loading` is cleared because a fetch that started before the switch
        // belongs to the previous dialog; the next picker open asks again.
        self.local_models.loading = false;
        // Recorded usage is the *server's* database, so the previous machine's rows must not be
        // drawn for this one; the next `/usage` open (or tick) fetches again.
        self.usage = Default::default();
    }

    /// Completion of the post-switch session fetch: put the new server's sessions in the store so
    /// the rail's first group and `ctrl+space l` show that machine's chats. Kept separate from the
    /// async call so the repopulation is exercised directly by tests without a runtime.
    pub(super) fn adopt_switched_sessions(&mut self, sessions: Vec<SessionInfo>) {
        for s in sessions {
            self.store.remember(s);
        }
        // A restored workspace asked for a chat before this server's list existed. Now that it
        // does, drop whatever this server no longer has, then open the remembered chat only if it
        // is really here — a tab, view or draft that was deleted on the machine while we were away
        // must never be routed to. An id belongs to one machine's server, so this runs only for the
        // environment the workspace was saved from.
        let remembered = self.fleet.restore_open.take();
        let here = |id: &str| self.store.session(id).is_some();
        self.tabs.retain(|t| here(t));
        self.views.retain(|id, _| here(id));
        self.drafts.retain(|id, _| here(id));
        if let Some(id) = remembered.filter(|id| here(id)) {
            self.navigate(Route::Session(id));
        }
        self.sync_fleet_selection_unfocused();
        self.dirty = true;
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
                self.client.set_endpoint(&endpoint);
                self.opts.url = endpoint.url;
                self.opts.password = endpoint.password;
                // The rail's first header names where the app is now, so a switch does not leave
                // the vague "this machine" label pointing at a server that is somewhere else.
                // Remember the id too: the snapshot keeps listing our own device as remote, and
                // the id is how `fleet_groups_from` drops that duplicate row.
                //
                // Before the label moves, save the workspace of the environment we are leaving, so
                // coming back to it restores its tabs, open chat, scroll positions and drafts.
                self.save_workspace();
                let key = workspace_key(machine);
                self.fleet.env = Some(machine.name.clone());
                self.fleet.env_id = Some(machine.id.clone());
                // Everything we knew came from the server we just left: drop its sessions,
                // transcripts, tabs and per-session view state before showing the new one.
                self.clear_switched_state();
                // Views and dialogs from the old server do not survive the move: back to Home.
                self.route = Route::Home;
                self.dialogs.clear();
                self.fleet.focus = false;
                self.dirty = true;
                // Then put back what the environment we are entering remembers. A first visit has
                // nothing saved and stays on Home, which is what `clear_switched_state` left.
                self.restore_workspace(&key);
                // An explicitly requested chat (the rail's `enter`, `ctrl+tab`) wins over the one
                // the workspace remembered: open it once this machine's session list confirms it.
                if let Some(chat) = chat {
                    self.fleet.restore_open = Some(chat.id.clone());
                }

                // The snapshot was taken on the old machine: refresh it so the group for the
                // machine we just left (the row that takes us back) shows its current chats.
                self.fleet_refresh();

                // The launch directory is this machine's, but every later request — a new chat,
                // `ctrl+space l`, the catalogs — would carry it to the peer. Move to a directory the
                // target reported instead: the chat being entered, else its newest chat. A machine
                // with no chats is asked for its own default location.
                if !self.is_local_machine(machine) {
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
                    |app, sessions| app.adopt_switched_sessions(sessions),
                );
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
    /// `agents` section listing each machine's active chats, with what a chat spent on a line of
    /// its own beneath the title. Environments are what you switch to; agents are what you open.
    pub(super) fn draw_fleet_rail(&mut self, buf: &mut Buffer, area: Rect, t: &Theme, _delta: f64) {
        let bg = t.background.raised.base;
        fill(buf, area, bg.tui());
        let w = area.width;
        let groups = self.fleet_groups();
        let rows = fleet_rows(&groups);
        let selectable = selectable_rows(&rows);
        // Where each row sits in `selectable`. The mouse needs that position, not the row index:
        // `fleet_switch` reads `selectable.get(self.fleet.selected)`, so a hit must name a position
        // in the very same list or a click would act on the neighbouring chat. Built from
        // `selectable` itself, so it cannot disagree with what the cursor moves over; `None` is a
        // row the rail cannot select (a heading, a meta line, the empty-state hint).
        let mut pos_of_row = vec![None; rows.len()];
        for (pos, &row) in selectable.iter().enumerate() {
            pos_of_row[row] = Some(pos);
        }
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
        // One highlight for the drawn row, the scroll and the mouse targets: focused it is the
        // positional cursor, unfocused it is the open session's row. `pos_of_row` above numbers
        // those same selectable rows, so a hit always names the row actually drawn as selected.
        let sel_row = self
            .fleet_highlight_pos(&groups, &rows, &selectable)
            .and_then(|pos| selectable.get(pos).copied());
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
        // The rail can shrink under a stale offset: environments are filtered out unless they
        // answer, so a machine that goes offline takes its rows with it and the offset may now
        // point past the end, drawing an empty panel below the headings. Clamp it into view.
        let max_scroll = rows.len().saturating_sub(visible.max(1));
        if self.fleet.scroll as usize > max_scroll {
            self.fleet.scroll = max_scroll as u16;
        }
        let scroll = self.fleet.scroll as usize;
        let lw = (w as usize).saturating_sub(2);
        for (i, row) in rows.iter().enumerate().skip(scroll).take(visible.max(1)) {
            let y = top + (i - scroll) as u16;
            if y >= area.bottom() {
                break;
            }
            // Every row the cursor can land on is clickable, remote chats included: the click runs
            // `fleet_switch`, which is exactly what `enter` does. Only drawn rows are registered —
            // a scrolled-away row must not answer a click on the blank cell it would have used.
            if let Some(pos) = pos_of_row[i] {
                self.fleet_hits.push((Rect::new(area.x, y, w, 1), pos));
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
                    // The title owns the whole line: what the chat spent moved to its own row
                    // below (`ChatMeta`), so the title is never squeezed by a second column.
                    let tw = (w as usize).saturating_sub(5);
                    put(buf, x + 2, y, &locale::take_width(&chat.title, tw), st, tw);
                    // A local row also carries a tab id the mouse can open directly; a remote chat
                    // has no such id here (it belongs to another server), so it is served only by
                    // the `fleet_hits` entry above, which switches the environment and opens it.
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
                    // The spend on its own line, indented to the title's column and muted:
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
fn remote_chat(machine: &RemoteMachine, rs: &RemoteSession) -> FleetChat {
    FleetChat {
        id: rs.session.id.clone(),
        machine: Some(machine.id.clone()),
        title: rs.session.display_title(),
        model: rs.session.model.as_ref().map(model_short),
        cost: rs.session.cost,
        status: remote_status(rs),
        pending: rs.pending.clone(),
    }
}
