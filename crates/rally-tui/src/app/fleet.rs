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

use super::tabs::{AgentState, RailMode, SESSION_CONTENT_MIN_WIDTH, SESSION_SIDEBAR_WIDTH, SESSION_TABS_COMPACT_WIDTH, StateCounts, TabStatus, is_turn_running, state_line, state_since};
use super::{App, Host, Route, Tab, Toast};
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
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// The local machine's header. Every other machine is named by its relay device name.
pub const LOCAL_MACHINE: &str = "this machine";
/// Dialog purpose of the centered environment picker (`ctrl+space e`).
pub const ENV_PICKER_PURPOSE: &str = "env";
/// How often the fleet is polled while the rail is on screen — the **fallback**, not the mechanism.
///
/// A [`FleetWatchSource`] is the live path (the design notes, F3): each machine
/// pushes a fresh snapshot on every change the rail draws, so a finished turn shows up as it
/// happens instead of on the next tick. Polling still runs, for two reasons that are both real: a
/// watch can drop (a peer restart, the relay losing the frame stream, an idle timeout) and nothing
/// would tell the rail again, and a peer too old to know `chat.fleetWatch` answers with an error
/// and never opens one. In both cases polling is what keeps the rail correct, so it is kept and
/// simply never has to be the thing that makes it correct within a few seconds.
///
/// `remote_alerts` only compares consecutive snapshots, so whichever path delivers one is what
/// makes remote notifications fire at all.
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

/// An open watch: whatever the `rally` crate is doing to keep it fed, dropped to stop it.
///
/// The TUI never sees the relay transport, so it cannot close a watch itself — it drops the handle
/// and the binary's `Drop` sends the `close` frame. `None` from a [`WatchFn`] means this machine
/// cannot watch (no runtime, no relay, nothing online), which leaves polling as the only path,
/// exactly as before this phase existed.
pub type WatchHandle = Box<dyn std::any::Any + Send>;

/// What a [`FleetWatchSource`] runs to open a watch: hand it the callback every pushed snapshot
/// goes through, get back the handle that keeps the watch alive.
pub type WatchFn = Arc<dyn Fn(Box<dyn Fn(FleetSnapshot) + Send + Sync>) -> Option<WatchHandle> + Send + Sync>;

/// The live fleet feed, injected by the `rally` crate exactly like [`FleetSource`] — the TUI must
/// not link the relay transport. Each pushed [`FleetSnapshot`] is merged through the same
/// [`App::apply_fleet_snapshot`] a poll uses, so the two paths cannot drift into disagreeing about
/// what the rail holds. `None` keeps polling only.
#[derive(Clone)]
pub struct FleetWatchSource(pub WatchFn);

impl FleetWatchSource {
    pub fn new(f: impl Fn(Box<dyn Fn(FleetSnapshot) + Send + Sync>) -> Option<WatchHandle> + Send + Sync + 'static) -> FleetWatchSource {
        FleetWatchSource(Arc::new(f))
    }

    /// Open the watch. The callback is invoked for every frame until the returned handle is
    /// dropped; it is called from the transport's own task, never on the UI thread.
    pub fn open(&self, on_frame: Box<dyn Fn(FleetSnapshot) + Send + Sync>) -> Option<WatchHandle> {
        (self.0)(on_frame)
    }
}

impl std::fmt::Debug for FleetWatchSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FleetWatchSource")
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

/// How long a resolved endpoint is trusted before it is fetched again. This is deliberately
/// short: `switch_env_hook` hands out a **loopback relay proxy** URL (`rally_connect::http::start`),
/// reusing one listener per device for the life of the process, and the device-side credential
/// behind it can go stale when the relay restarts (its token map is in memory). Re-resolving is
/// cheap — the proxy is cached on that side, so a miss costs one machine-table read — while using
/// a dead one costs a failed switch. Prefer the shorter lifetime.
pub const ENDPOINT_TTL: std::time::Duration = std::time::Duration::from_secs(30);

/// One machine's endpoint, resolved ahead of a switch and kept warm in [`Fleet::endpoints`].
///
/// The endpoint is what `apply_switch` needs to repoint the client; the `Instant` is when it was
/// resolved, so a stale entry is discarded rather than used (a switch onto a dead endpoint is worse
/// than one that pays a resolve).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedEndpoint {
    pub endpoint: crate::api::Endpoint,
    pub resolved: std::time::Instant,
}

impl CachedEndpoint {
    /// Resolved at `resolved`, still inside [`ENDPOINT_TTL`]? A machine id with a cached endpoint
    /// that is not fresh is a miss: the caller drops it and takes the cold path.
    pub fn fresh(&self, now: std::time::Instant) -> bool {
        now.saturating_duration_since(self.resolved) < ENDPOINT_TTL
    }
}

/// A machine id whose endpoint is being resolved right now, and since when. Stored beside the cache
/// so a poll every few seconds cannot start a second resolve for the same machine before the first
/// answered; the timestamp bounds a resolve that never reports, so it cannot pin a machine forever.
type Resolving = HashMap<String, std::time::Instant>;

/// How many prewarmed transcript pages are kept at once (the design notes, F5).
///
/// A prewarm is a guess about which chat is entered next; the rail cursor and `ctrl+tab`'s lookahead
/// only ever need one per machine, so a handful covers a fleet and a long walk leaves the oldest
/// behind. Past this many the least recently fetched entry is dropped — bounded so a rail session
/// left open cannot grow the map without limit.
pub const PREWARM_CAP: usize = 8;

/// The first page of one remote chat's transcript, fetched before the chat is entered so the switch
/// renders rows at once instead of opening empty and filling in.
///
/// It is keyed by `(machine id, session id)` and holds the *raw* newest page exactly as the
/// transcript store reads it (`Client::messages_refs`), so seeding the store is the same
/// `apply_messages` the store's own fetch uses — one shape, not a second transcript format.
///
/// `endpoint` is the endpoint it was read from — kept for diagnostics and for a test to assert the
/// read went to the machine the chat belongs to. Validity at consumption is decided by the machine
/// key (see [`App::take_prewarmed`]), not by the endpoint: the same machine re-resolved to a new
/// tunnel port is still the same server, and its transcript is still that server's.
#[derive(Clone, Debug)]
pub struct PrewarmedPage {
    pub endpoint: crate::api::Endpoint,
    /// Newest-first, exactly the page `messages_refs(id, .., None)` returned.
    pub page: crate::api::types::Page<serde_json::Value>,
    /// When it was fetched, so the cap drops the oldest first.
    pub fetched: std::time::Instant,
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

// ---- remote factory floor: read-only per-machine snapshots (the design notes F4) --------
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
#[derive(Default)]
pub struct Fleet {
    pub hook: Option<FleetSource>,
    /// The live feed (the design notes, F3), when the `rally` crate injected one.
    pub watch: Option<FleetWatchSource>,
    /// The watch that is currently open, if any. Holding it is what keeps the peer pushing: it is
    /// dropped (and so closed) when the source goes away or the fleet is switched, and the next
    /// frame-driven `App::ensure_fleet_watch` opens a fresh one.
    ///
    /// `Clone` on [`Fleet`] must not duplicate this, hence the manual [`std::fmt::Debug`] and the
    /// `Clone` impl below — a cloned `Fleet` is a snapshot of the state, never a second owner of a
    /// live stream.
    pub live: Option<Arc<Mutex<Option<WatchHandle>>>>,
    /// When the live feed was last asked to open. A source that cannot open one is retried on the
    /// poll's cadence, not on every tick of the UI loop.
    pub watch_retry: Option<std::time::Instant>,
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
    /// The name of the machine the app is talking to right now — the rail's first header.
    ///
    /// **Derived, not a second source of truth.** `App::host` is the authority; this pair is a
    /// projection of it kept because three things read it without having a `Host` in hand: the
    /// rail's header (`current_env_group`), `App::on_this_machine`, and the
    /// "is this a remote machine" answer in `health.rs`. [`App::focus_host`] is the **only** writer,
    /// and it copies both fields straight from the host it focuses, so they cannot drift. Anything
    /// that already holds a `Host` should read `host.name` instead and let this be the fallback for
    /// the call sites that do not.
    pub env: Option<String>,
    /// The relay id behind [`Fleet::env`] — [`App::host`]'s id, for the same reason. The snapshot
    /// still names our own device as remote (it is a device to the relay), so this id is what keeps
    /// the rail from drawing the connected machine a second time. Name is the fallback when no id
    /// was recorded.
    pub env_id: Option<String>,
    /// When the last poll was asked for. The fleet is refreshed on a timer as well as on a switch,
    /// because a transition alert needs two snapshots: a machine whose turn finished while you
    /// were somewhere else is only visible by comparing this poll with the previous one.
    pub polled: Option<std::time::Instant>,
    /// A chat a restored view wants opened, held until the post-switch session list arrives so the
    /// id can be checked against *this* server before anything routes to it. It names its machine:
    /// only that machine's list may consume it, never whichever one happens to answer first.
    pub restore_open: Option<(crate::api::HostKey, String)>,
    /// The chat each machine had in front when it was last left, so focusing back to it reopens the
    /// same one instead of starting on Home. Keyed by [`crate::api::HostKey`] rather than by the
    /// environment's name: a peer that reports a new display name is still the same machine with
    /// the same open work. The tabs themselves are one fleet-wide list (`App::tabs`), not a
    /// per-machine snapshot: this map only remembers what to route to.
    pub last_open: HashMap<crate::api::HostKey, String>,
    /// Chats currently held on the rail, keyed by `(machine id, session id)`. A chat present here
    /// stays drawn after its turn ends, until it is read or opened here.
    ///
    /// The machine is the rail group's machine id — an empty string for the connected environment,
    /// which is a real key and cannot collide with a relay device id (those are never empty).
    /// It is *not* the environment name: after a switch the same machine answers under a new
    /// header, and a session of its own must stay the one the user was shown.
    pub rail_memory: HashSet<(String, String)>,
    /// Chats drawn on the *previous* poll that are no longer active, kept for exactly one more poll.
    ///
    /// This is the hold that stops the flicker, and it is a second set rather than a longer-lived
    /// [`Fleet::rail_memory`] because the two mean different things: `rail_memory` is what is live
    /// now, `rail_grace` is what was live a moment ago and must not blink out. A chat in here is
    /// drawn once more and then released — the set is recomputed every poll as `active_last \ active_now`,
    /// so an entry slides out on the very next one. Entries are pruned with `rail_memory`.
    pub rail_grace: HashSet<(String, String)>,
    /// Chats the user opened here, keyed by `(machine id, session id)` → the `updated` they had when
    /// it happened. Such a chat is **not news** any more, so the rail stops drawing it at once and
    /// keeps it off even while the peer still reports it unread — a peer whose `viewed` has not
    /// caught up yet, or a local store that has not, is the race this exists for.
    ///
    /// Keyed by `updated` so a *new* turn is news again: the moment the session changes, the old
    /// entry no longer matches and the chat can come back. Pruned with the sessions themselves.
    pub rail_dismissed: HashMap<(String, String), i64>,
    /// Endpoints resolved **ahead of a switch**, keyed by machine id. Filled when a fleet snapshot
    /// arrives, so `apply_switch` repoints to something already resolved instead of minting one on
    /// the way in. Entries older than [`ENDPOINT_TTL`] are discarded, never used.
    ///
    /// Only the *connected* environment's own device is excluded from warming (it is the server we
    /// are already on), and only machines the snapshot reported as reachable are warmed — a peer
    /// that could not be read is a muted row, and resolving it would only cost a round trip.
    pub endpoints: HashMap<String, CachedEndpoint>,
    /// Machine ids with a resolve in flight, and when it started, so a poll that arrives before the
    /// first answer does not start a second one for the same machine.
    pub resolving: Resolving,
    /// First transcript pages fetched **ahead of entering** a remote chat, keyed by
    /// `(machine id, session id)` (the design notes, F5 / B2).
    ///
    /// Filled when the rail cursor lands on a remote chat and, for `ctrl+tab`, for the chat the next
    /// press would open. Consumed once by the open it was fetched for — a second visit re-reads — and
    /// dropped wholesale by `apply_switch`, because a page for a machine the client has left must
    /// never be shown on the one it landed on.
    pub prewarmed: HashMap<(String, String), PrewarmedPage>,
    /// `(machine id, session id)` whose prewarm read is in flight, so a cursor that rests on a row
    /// (or a repeat `ctrl+tab` lookahead) does not start the same read again before it answers.
    pub prewarming: HashSet<(String, String)>,
}

impl Clone for Fleet {
    /// A clone is a snapshot of the rail's state — the same snapshot pipe, the same fields — but it
    /// owns **no** live watch. Sharing the handle would make two `Fleet`s close one stream between
    /// them; a fresh `live` slot lets whoever uses the clone open its own.
    fn clone(&self) -> Fleet {
        Fleet {
            hook: self.hook.clone(),
            watch: self.watch.clone(),
            live: None,
            watch_retry: self.watch_retry,
            snapshot: self.snapshot.clone(),
            error: self.error.clone(),
            loading: self.loading,
            remote_factory: self.remote_factory.clone(),
            selected: self.selected,
            focus: self.focus,
            scroll: self.scroll,
            env: self.env.clone(),
            env_id: self.env_id.clone(),
            polled: self.polled,
            restore_open: self.restore_open.clone(),
            last_open: self.last_open.clone(),
            rail_memory: self.rail_memory.clone(),
            rail_grace: self.rail_grace.clone(),
            rail_dismissed: self.rail_dismissed.clone(),
            endpoints: self.endpoints.clone(),
            resolving: self.resolving.clone(),
            prewarmed: self.prewarmed.clone(),
            prewarming: self.prewarming.clone(),
        }
    }
}

impl std::fmt::Debug for Fleet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fleet")
            .field("hook", &self.hook)
            .field("watch", &self.watch)
            .field("watching", &self.watching())
            .field("watch_retry", &self.watch_retry)
            .field("snapshot", &self.snapshot)
            .field("error", &self.error)
            .field("loading", &self.loading)
            .field("selected", &self.selected)
            .field("focus", &self.focus)
            .field("env", &self.env)
            .field("env_id", &self.env_id)
            .field("polled", &self.polled)
            .field("restore_open", &self.restore_open)
            .field("last_open", &self.last_open)
            .field("rail_memory", &self.rail_memory)
            .field("rail_grace", &self.rail_grace)
            .field("rail_dismissed", &self.rail_dismissed)
            .field("endpoints", &self.endpoints)
            .field("resolving", &self.resolving)
            .field("prewarmed", &self.prewarmed)
            .field("prewarming", &self.prewarming)
            .finish()
    }
}

impl Fleet {
    /// Whether a watch is open right now — what the fallback poll and the tests read.
    pub fn watching(&self) -> bool {
        self.live.as_ref().is_some_and(|slot| slot.lock().is_ok_and(|held| held.is_some()))
    }

    /// Close the open watch, if any. Dropping the handle is the close: the `rally` crate's handle
    /// sends `close: true` for every stream it opened. Polling carries the rail until the next
    /// [`App::ensure_fleet_watch`].
    pub fn close_watch(&mut self) {
        // Forgotten too, so the re-open after a switch is not held back by the tick's own cadence.
        self.watch_retry = None;
        if let Some(slot) = self.live.take()
            && let Ok(mut held) = slot.lock()
        {
            held.take();
        }
    }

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

    /// The cached endpoint for `id`, if one was resolved and is still inside [`ENDPOINT_TTL`].
    /// A stale entry is dropped on the way out, so the next snapshot re-resolves it — a cache that
    /// keeps returning a dead endpoint is worse than no cache.
    pub fn warm_endpoint(&mut self, id: &str) -> Option<crate::api::Endpoint> {
        let now = std::time::Instant::now();
        match self.endpoints.get(id) {
            Some(c) if c.fresh(now) => Some(c.endpoint.clone()),
            Some(_) => {
                self.endpoints.remove(id);
                None
            }
            None => None,
        }
    }

    /// Drop cache entries no snapshot can justify: a machine that is gone from the fleet, one that
    /// has gone offline or unreadable, and one whose entry has aged past [`ENDPOINT_TTL`]. Called
    /// with every snapshot, so the cache can only ever hold machines the rail is still drawing.
    ///
    /// The connected environment's own device is exempt from the *offline* rule — the server we are
    /// talking to is `error: None` by construction — and it is simply not warmed at all.
    pub fn retain_endpoints(&mut self, snapshot: &FleetSnapshot) {
        let now = std::time::Instant::now();
        let reachable: HashSet<&str> = snapshot
            .machines
            .iter()
            .filter(|(m, _)| m.online && m.error.is_none() && !m.id.is_empty())
            .map(|(m, _)| m.id.as_str())
            .collect();
        self.endpoints.retain(|id, c| reachable.contains(id.as_str()) && c.fresh(now));
        // A resolve that never reports (no runtime, a hook that panicked) would stop that machine
        // ever being warmed again. Bound the marker by time rather than by a poll, so a stuck one
        // costs a re-resolve, not a permanently cold switch.
        self.resolving.retain(|id, started| reachable.contains(id.as_str()) && now.saturating_duration_since(*started) < ENDPOINT_TTL);
    }
}

impl App {
    /// Resolve endpoints for the machines a snapshot names **in the background**, so a switch does
    /// not pay a round trip on the way in.
    ///
    /// This is the warm half of B1 (the design notes): the fleet already visits
    /// every machine on each poll, so the resolve a switch needs has usually happened by the time
    /// the user presses `enter`. Nothing here runs on the UI thread — the resolve happens inside a
    /// spawned task, and only the finished endpoint is applied, through the same channel every
    /// other async result uses.
    ///
    /// Skipped, on purpose:
    /// - the machine we are connected to (the server we are already on needs no switch);
    /// - a machine already warmed and still fresh;
    /// - a machine with a resolve in flight (a poll every few seconds would multiply them);
    /// - a machine the snapshot reported as unreachable — a muted row is not a place to enter.
    pub(super) fn warm_endpoints(&mut self, snapshot: &FleetSnapshot) {
        self.fleet.retain_endpoints(snapshot);
        let Some(hook) = self.opts.switch_env.clone() else { return };
        // No runtime (tests, headless construction): a resolve would never run, so nothing is
        // marked in flight and `apply_switch` keeps taking the cold path.
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let now = std::time::Instant::now();
        let targets: Vec<RemoteMachine> = snapshot
            .machines
            .iter()
            .map(|(m, _)| m.clone())
            .filter(|m| {
                !m.id.is_empty()
                    && m.online
                    && m.error.is_none()
                    && !self.fleet.is_current_env(m)
                    && !self.fleet.resolving.contains_key(&m.id)
                    && !self.fleet.endpoints.get(&m.id).is_some_and(|c| c.fresh(now))
            })
            .collect();
        for machine in targets {
            let id = machine.id.clone();
            self.fleet.resolving.insert(id.clone(), now);
            let hook = hook.clone();
            self.spawn(
                async move { hook.resolve(&machine) },
                move |app, r| {
                    app.fleet.resolving.remove(&id);
                    let Ok(Some(endpoint)) = r else {
                        // Not a success: nothing is cached, so the next snapshot tries again and a
                        // switch for this machine takes the cold path exactly as it always did.
                        return;
                    };
                    app.fleet.endpoints.insert(id.clone(), CachedEndpoint { endpoint, resolved: std::time::Instant::now() });
                    // NOTE: the *connection* half of B1 (a warm HTTP pool) is NOT done here — it
                    // needs a seam on `crate::api::Client`, which this task does not own
                    // (`crates/rally-tui/src/api/`). The endpoint cache alone is the shippable part
                    // of this phase; see the report.
                },
            );
        }
    }

    // ---- F5: transcript prewarm (the design notes, B2) ------------------------
    //
    // `apply_switch` repoints the client, restores the workspace and then opens the chat, whose
    // transcript starts empty and fills from the peer — that fill is the wait after a switch. A
    // prewarm fetches the newest page *before* the chat is entered, with a **private** client of its
    // own (see [`App::prewarm_chat`]), so entering can render rows at once.
    //
    // Read-only and side-effect-free by construction: the private client owns its own `Conn`, so a
    // prewarm never moves the shared one, never touches `set_endpoint`, and never runs on the UI
    // thread (the fetch is a spawned task, and only the finished page is applied through the same
    // channel every other async result uses).

    /// The rail cursor has come to rest on a row: prewarm it when it is another machine's chat.
    ///
    /// Called from [`App::fleet_move`], [`App::fleet_cycle`]'s post-open lookahead and
    /// [`App::sync_fleet_selection_unfocused`]; each is free to call it every time the cursor moves,
    /// because it is a no-op for a local chat, for a row with no machine, and for one already
    /// fetched or already being fetched.
    pub(super) fn prewarm_selected_row(&mut self) {
        let groups = self.fleet_groups();
        let rows = self.fleet_rows_for(&groups);
        let selectable = selectable_rows(&rows);
        let Some(&row) = selectable.get(self.fleet.selected) else { return };
        if let FleetRow::Chat(g, c) = rows[row] {
            self.prewarm_rail_row(&groups, g, c);
        }
    }

    /// Prewarm one rail row, by its indices into `groups`.
    pub(super) fn prewarm_rail_row(&mut self, groups: &[MachineGroup], g: usize, c: usize) {
        let Some(chat) = groups.get(g).and_then(|grp| grp.chats.get(c)) else { return };
        let Some(machine_id) = chat.machine.as_deref() else { return }; // this machine's own: no read
        let machine = groups[g].machine.clone();
        self.prewarm_chat(machine_id, &machine, &chat.id);
    }

    /// Prewarm the chat a `ctrl+tab` press in `direction` would open next, so a second press lands on
    /// a transcript already fetched. `groups` are the rail's current groups (taken before the open
    /// reorders them), and `delta` is the same step `fleet_cycle` just took. The cursor it steps
    /// from is resolved exactly as `fleet_cycle` resolves it, against the chats it walks.
    pub(super) fn prewarm_fleet_lookahead(&mut self, groups: &[MachineGroup], delta: isize) {
        if delta == 0 {
            return;
        }
        let rows = self.fleet_rows_for(groups);
        let chats: Vec<(usize, usize)> = chat_rows(&rows)
            .into_iter()
            .filter_map(|i| match rows[i] {
                FleetRow::Chat(g, c) => Some((g, c)),
                _ => None,
            })
            .collect();
        if chats.is_empty() {
            return;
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
        self.prewarm_rail_row(groups, g, c);
    }

    /// Fetch the first page of `session` on `machine` into [`Fleet::prewarmed`], unless it is already
    /// there or already in flight.
    ///
    /// The read uses a **short-lived client minted for that machine** ([`crate::api::Client::new`]),
    /// not the app's shared client: `Client::set_endpoint` moves every clone of the shared `Conn`,
    /// so reading through it would move the whole app to the peer and undo the switch it was meant
    /// to speed up. This is the same construction `gather_remote_factory` uses for its per-machine
    /// reads.
    ///
    /// The endpoint is taken from the F4 cache when it is fresh, and resolved through the switch hook
    /// otherwise — the same two-step `apply_switch` uses, so a prewarm never reaches a machine a
    /// switch would treat as cold or unreachable. An endpoint that cannot be resolved is **not** an
    /// error to show: the chat still opens the ordinary way, starting empty, exactly as before.
    pub(super) fn prewarm_chat(&mut self, machine_id: &str, machine: &RemoteMachine, session: &str) {
        if machine_id.is_empty() || session.is_empty() {
            return;
        }
        // The connected environment's own machine is already the server we are on; its transcripts
        // are read normally and there is nothing to prewarm ahead of a switch that never happens.
        if self.fleet.is_current_env(machine) {
            return;
        }
        let key = (machine_id.to_string(), session.to_string());
        if self.fleet.prewarmed.contains_key(&key) || self.fleet.prewarming.contains(&key) {
            return;
        }
        // No runtime (tests, headless construction): a fetch would never run, so nothing is marked
        // in flight and the chat opens exactly as it always did.
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let Some(hook) = self.opts.switch_env.clone() else { return };
        let known = self.fleet.warm_endpoint(machine_id);
        self.fleet.prewarming.insert(key.clone());
        let machine = machine.clone();
        self.spawn(
            async move {
                let endpoint = match known {
                    Some(endpoint) => endpoint,
                    None => match hook.resolve(&machine)? {
                        Some(endpoint) => endpoint,
                        None => anyhow::bail!("{machine_name} is not reachable", machine_name = machine.name),
                    },
                };
                // A private client: it owns its own `Conn`, so reading here cannot move the app's
                // shared one the way `Client::set_endpoint` would.
                let client = crate::api::Client::new(&endpoint.url, endpoint.password.as_deref(), "");
                let page = client.messages_refs(&machine.id, 100, None).await?;
                Ok((endpoint, page))
            },
            move |app, r| {
                app.fleet.prewarming.remove(&key);
                let Ok((endpoint, page)) = r else {
                    // A failed prewarm is not news: the chat opens the ordinary way, reading its
                    // transcript as it always has. Nothing is cached, so a later look returns.
                    return;
                };
                // Stored under the machine it was read for. A page that arrives after the client
                // moved to another machine is simply never taken (its machine id no longer matches
                // the one this app is on), so it is never drawn rather than needing dropping here.
                if app.fleet.prewarmed.len() >= PREWARM_CAP
                    && let Some(oldest) = app.fleet.prewarmed.iter().min_by_key(|(_, p)| p.fetched).map(|(k, _)| k.clone())
                {
                    app.fleet.prewarmed.remove(&oldest);
                }
                app.fleet.prewarmed.insert(key, PrewarmedPage { endpoint, page, fetched: std::time::Instant::now() });
            },
        );
    }

    /// Take the prewarmed page for `session` on `machine_id`, removing it so the next open re-reads.
    /// `None` when there is no entry (consumed already, never fetched, or the fetch failed).
    ///
    /// **What makes a page stale is the machine, not the client's generation.** The caller always
    /// passes the machine this app is on now ([`Fleet::env_id`]), and a switch keeps only the entry
    /// for the machine being entered ([`App::clear_prewarmed_except`]) — so an entry that is still
    /// here was read for the server whose session id this is. Gating on the generation would be
    /// wrong: a prewarm for the chat you are entering is read *before* the switch, and the switch
    /// bumps the generation by design, which is precisely the page this open wants.
    pub(super) fn take_prewarmed(&mut self, machine_id: &str, session: &str) -> Option<PrewarmedPage> {
        let key = (machine_id.to_string(), session.to_string());
        self.fleet.prewarmed.remove(&key)
    }

    /// Drop prewarmed pages for machines other than `keep` (the one a switch is entering). A page for
    /// a machine we are not moving to is stale for this open, but the page for the machine being
    /// entered is precisely what `seed_prewarmed` will consume. In-flight markers are narrowed the
    /// same way, since a read for another machine should not keep that key "busy" after a move.
    pub(super) fn clear_prewarmed_except(&mut self, keep: &str) {
        self.fleet.prewarmed.retain(|(machine, _), _| machine == keep);
        self.fleet.prewarming.retain(|(machine, _)| machine == keep);
    }
}

impl App {
    /// The [`Host`] a fleet machine addresses.
    ///
    /// A machine is "this machine" in two shapes the rail uses: the empty id (the local group), and
    /// the snapshot's `local_id` (our own device, which the relay lists as remote so switching back
    /// is possible). Both are the host the TUI started on — otherwise the same machine would be two
    /// hosts with two stores and two tab lists, and coming back would not find what was left here.
    pub(super) fn fleet_host(&self, machine: &RemoteMachine) -> Host {
        let name = if machine.name.is_empty() { LOCAL_MACHINE.to_string() } else { machine.name.clone() };
        if machine.id.is_empty() {
            // The first rail group is the server this TUI is connected to, and after a switch
            // that is a peer: it is the focused host, not the machine the TUI launched on.
            self.host.clone()
        } else if self.is_local_machine(machine) {
            Host::local(name)
        } else {
            Host::new(Some(machine.id.clone()), name)
        }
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
    /// The session's own `time.updated`, carried so a row can be identified by *which* turn it is
    /// showing rather than only by its id. [`Fleet::rail_dismissed`] keys on it: opening a chat
    /// dismisses the turn that was on screen, not the chat forever.
    pub updated: i64,
    /// When the chat entered its current state (turn start while working, turn end when done),
    /// for the second line's age. `None` when no trustworthy timestamp exists.
    pub state_since: Option<i64>,
    /// The project directory the session runs in (`SessionInfo.location.directory`), local and
    /// remote alike; empty when the server did not report one.
    pub directory: String,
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

/// One rail row. Section, machine, meta and hint rows are drawn but never selected; chats and
/// environments are the selections. Visual order is navigation order: the `chats` section first
/// (top of the rail), the `environments` section last (pinned to the rail's bottom).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FleetRow {
    /// A section heading (`chats`, `environments`) that separates and labels the two lists.
    Section(&'static str),
    /// A machine's name inside the `chats` section, above that machine's chats (only drawn
    /// when more than one machine is shown).
    ChatMachine(usize),
    Chat(usize, usize),
    /// The chat's state, age and spend, on its own line under the title. Drawn, never selectable.
    ChatMeta(usize, usize),
    /// One blank row between two chat blocks, so each active chat breathes instead of the
    /// list reading as one wall of text. Drawn (as nothing), never selectable, never a
    /// click target, and it never carries the selected chat's background — the highlight
    /// stays exactly the chat's own two lines.
    Spacer,
    /// A muted note under the `chats` heading when nothing is running anywhere. Drawn, never
    /// selectable: it explains the empty rail, it is not an entry in it.
    Hint(&'static str),
    /// An environment row: the `environments` section at the rail's bottom, selecting it
    /// switches the TUI to that machine.
    Machine(usize),
}

/// What an empty `chats` section says: the rail is not broken, it is quiet, and where the rest of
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

/// Where a section heading's rule may draw, as `(offset from the rail's left edge, width)`:
/// after the heading text and one blank cell, ending one cell before the rail's right edge.
/// `None` when no rule fits. Bounded by the rail width alone, so the rule can never bleed
/// past the rail however long (or wide-charactered) the heading is.
pub fn heading_rule(heading_width: usize, rail_width: usize) -> Option<(usize, usize)> {
    let start = 1 + heading_width + 1;
    let end = rail_width.saturating_sub(1);
    if end > start { Some((start, end - start)) } else { None }
}

/// The rail's rows. Two sections, separated like herdr's panel: **chats** at the top (every
/// machine's active chats, two lines each) and **environments** at the bottom (one row per
/// machine, pinned to the rail's foot by the draw pass). Chats are what you open; environments
/// are where you switch to. No `+ New session` slot — new sessions come from the `session.new`
/// command (the command palette / `ctrl+space n`).
///
/// Only chats [`FleetChat::is_active`] accepts are in `groups` by the time this is called
/// (`App::fleet_groups` filters), so a machine with nothing running, waiting or unread gets
/// no chat sub-heading. When no machine has a chat at all, the `chats` heading stays and
/// carries one muted [`FleetRow::Hint`] — never selectable, so the rail still says what
/// happened without becoming an entry. The environments stay below it, so the rail is never
/// blank and every machine remains a switch target.
pub fn fleet_rows(groups: &[MachineGroup]) -> Vec<FleetRow> {
    fleet_rows_sorted(groups, false)
}

/// [`fleet_rows`] with the chats ordering chosen by `tabs.fleet_sort`.
///
/// - `chats` (`priority == false`, the default): chats grouped under their machine, in fleet
///   order — where a chat lives is the primary fact. With a single shown machine the
///   per-machine sub-heading is dropped: the environments row at the bottom already names it,
///   and `this machine` twice is one fact said twice.
/// - `priority`: one flat chats list sorted **blocked > done > working > idle** (newest
///   first inside a state), with no per-machine sub-headings; the chat title carries its
///   machine instead. The environments section keeps the connected machine first and orders
///   the rest by their worst chat state, so the machine that needs you floats up there too.
///
/// Either way the environments section is last: rows are in visual (and navigation) order,
/// chats first, environments last, and the draw pass pins that last section to the bottom.
pub fn fleet_rows_sorted(groups: &[MachineGroup], priority: bool) -> Vec<FleetRow> {
    // Indices are kept into `groups` (never renumbered), because `FleetRow::Machine(g)` /
    // `Chat(g, c)` and `fleet_content_width` both address the slice the caller passed in.
    let shown: Vec<(usize, &MachineGroup)> = groups.iter().enumerate().filter(|(_, g)| g.is_active()).collect();
    if shown.is_empty() {
        // Nothing to show at all: a heading with nothing under it would look broken, so the rail is
        // one muted, never-selectable note.
        return vec![FleetRow::Hint(FLEET_EMPTY_HINT)];
    }
    let chat_count: usize = shown.iter().map(|(_, g)| g.chats.len()).sum();
    let mut rows = Vec::with_capacity(shown.len() * 2 + chat_count * 2 + 2);
    // Chats: what you can open, at the top. A quiet fleet still gets the heading, so the
    // hint below has somewhere to sit.
    rows.push(FleetRow::Section("chats"));
    if priority {
        let mut chats: Vec<(usize, usize)> = shown
            .iter()
            .flat_map(|&(g, group)| (0..group.chats.len()).map(move |c| (g, c)))
            .collect();
        chats.sort_by(|&(g1, c1), &(g2, c2)| {
            let (a, b) = (&groups[g1].chats[c1], &groups[g2].chats[c2]);
            AgentState::of(&a.status).cmp(&AgentState::of(&b.status)).then(b.updated.cmp(&a.updated))
        });
        if chats.is_empty() {
            rows.push(FleetRow::Hint(FLEET_EMPTY_HINT));
        }
        let last = chats.len().saturating_sub(1);
        for (n, (g, c)) in chats.into_iter().enumerate() {
            rows.push(FleetRow::Chat(g, c));
            rows.push(FleetRow::ChatMeta(g, c));
            if n != last {
                rows.push(FleetRow::Spacer);
            }
        }
    } else {
        let mut quiet = true;
        let mut drawn_chats = 0usize;
        for &(g, group) in &shown {
            if group.chats.is_empty() {
                continue;
            }
            quiet = false;
            if shown.len() > 1 {
                rows.push(FleetRow::ChatMachine(g));
            }
            for c in 0..group.chats.len() {
                rows.push(FleetRow::Chat(g, c));
                // The two-line row: state word, its age and what the chat spent, on their own
                // line under the title so the title keeps the whole row's width. Drawn, never
                // selectable.
                rows.push(FleetRow::ChatMeta(g, c));
                drawn_chats += 1;
                // Breathing space between chat blocks (and before the next machine's
                // sub-heading), never after the last chat: the gap under the chats is
                // already the separation from the environments.
                if drawn_chats < chat_count {
                    rows.push(FleetRow::Spacer);
                }
            }
        }
        // Nothing is live anywhere: say where the rest of the chats went. Drawn muted and
        // never selectable, so the empty rail explains itself without becoming an entry.
        if quiet {
            rows.push(FleetRow::Hint(FLEET_EMPTY_HINT));
        }
    }
    // Environments: where you can be, last — the draw pass anchors this section to the
    // rail's bottom, with a blank gap under the chats when the rail has room.
    rows.push(FleetRow::Section("environments"));
    let mut env_order: Vec<usize> = shown.iter().map(|&(g, _)| g).collect();
    if priority && env_order.len() > 1 {
        // The connected environment stays first (it is where you are); the rest sort by rollup.
        let (_, rest) = env_order.split_at_mut(1);
        rest.sort_by_key(|&g| group_counts(&groups[g]).worst().unwrap_or(AgentState::Idle));
    }
    for g in env_order {
        rows.push(FleetRow::Machine(g));
    }
    rows
}

/// The state rollup of one environment's chats.
pub fn group_counts(group: &MachineGroup) -> StateCounts {
    let mut counts = StateCounts::default();
    for chat in &group.chats {
        counts.add(&chat.status);
    }
    counts
}

/// The state rollup of every shown environment's chats — the `chats` heading's counts.
pub fn fleet_counts(groups: &[MachineGroup]) -> StateCounts {
    let mut counts = StateCounts::default();
    for group in groups.iter().filter(|g| g.is_active()) {
        for chat in &group.chats {
            counts.add(&chat.status);
        }
    }
    counts
}

/// The suffix a heading/row carries after its name: ` · 2 blocked · 1 working`, or nothing
/// when there is nothing to count.
fn counts_suffix(counts: &StateCounts) -> String {
    let summary = counts.summary();
    if summary.is_empty() { String::new() } else { format!(" · {summary}") }
}

/// The rollup suffix for one machine's environment/chat-machine row. On a single-machine
/// rail whose chats are all idle, that suffix would repeat the `chats` heading's
/// `· N idle` on the environment row for no new fact, so
/// the heading keeps the count and the machine rows drop it. Blocked/done/working counts
/// are never suppressed, and with several machines each row's count is its own.
fn machine_counts_suffix(groups: &[MachineGroup], g: usize) -> String {
    let shown = groups.iter().filter(|group| group.is_active()).count();
    let counts = fleet_counts(groups);
    if shown == 1 && counts.idle > 0 && counts.blocked == 0 && counts.done == 0 && counts.working == 0 {
        return String::new();
    }
    counts_suffix(&group_counts(&groups[g]))
}

/// The widest line the rail would draw, in columns: machine names, section headings, chat titles
/// and their spend sublines, with the indentation and the one-cell margins. The rail's default
/// width is this, clamped — computed from the content, never from what was last drawn, so it
/// cannot oscillate between two widths from frame to frame.
pub fn fleet_content_width(groups: &[MachineGroup], rows: &[FleetRow]) -> u16 {
    fleet_content_width_sorted(groups, rows, false)
}

/// [`fleet_content_width`] for the chosen chats ordering: priority rows carry their machine
/// in the title, and every heading/row carries its rollup suffix, so the auto-sized rail is
/// wide enough for the counts it draws.
pub fn fleet_content_width_sorted(groups: &[MachineGroup], rows: &[FleetRow], priority: bool) -> u16 {
    let mut widest = 0usize;
    for row in rows {
        let (indent, text, tail) = match *row {
            // `● name · 1 blocked` with one cell of left margin, one of glyph, one of space.
            FleetRow::Machine(g) | FleetRow::ChatMachine(g) => {
                (3, format!("{}{}", groups[g].machine.name, machine_counts_suffix(groups, g)), 0)
            }
            // The heading keeps a cell of margin before it and one of rule after it; the rule
            // itself fills whatever is left, so it never asks for more width.
            FleetRow::Section(label) => (1, section_text(groups, label), 3),
            // `• title`: the dot at x+3, the title two cells later. In priority order the
            // title is prefixed with its machine, there being no sub-heading to name it.
            FleetRow::Chat(g, c) => (5, chat_title(groups, g, c, priority), 0),
            FleetRow::ChatMeta(g, c) => (5, fleet_meta(&groups[g].chats[c], None), 0),
            // The empty-state note sits where a chat title would, at the same indent.
            FleetRow::Hint(label) => (5, label.to_string(), 0),
            // A blank row asks for no width.
            FleetRow::Spacer => (0, String::new(), 0),
        };
        widest = widest.max(indent + sw(&text) + tail);
    }
    // One cell of left margin, one of right margin.
    (widest + 2).min(u16::MAX as usize) as u16
}

/// A section heading with its rollup: `chats · 1 done · 2 working`, `environments · 3`.
pub fn section_text(groups: &[MachineGroup], label: &str) -> String {
    match label {
        "environments" => {
            let n = groups.iter().filter(|g| g.is_active()).count();
            format!("{label} · {n}")
        }
        _ => format!("{label}{}", counts_suffix(&fleet_counts(groups))),
    }
}

/// A chat row's title: plain under its machine sub-heading, `machine · title` in the flat
/// priority list where nothing else names the machine.
pub fn chat_title(groups: &[MachineGroup], g: usize, c: usize, priority: bool) -> String {
    if priority {
        format!("{} · {}", groups[g].machine.name, groups[g].chats[c].title)
    } else {
        groups[g].chats[c].title.clone()
    }
}

/// Indices of the selectable rows — chats first, then environments, in visual order — the
/// arrow keys move through. Section headings, second lines, in-section machine labels and
/// the empty-state hint are not entries: they are never selections.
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

/// A chat's second line: `working · 3m · $0.42` — the state word first, its age when a
/// trustworthy timestamp exists, then what the chat spent. `now_ms` is `None` when measuring
/// width, where an age is budgeted at its widest common shape (` · 00m`) so the rail does not
/// resize as the clock ticks.
fn fleet_meta(chat: &FleetChat, now_ms: Option<i64>) -> String {
    match now_ms {
        Some(now) => state_line(&chat.status, now, chat.state_since, chat.cost),
        None => {
            let mut line = AgentState::label(&chat.status).to_string();
            if chat.state_since.is_some() {
                line.push_str(" · 00m");
            }
            if chat.cost > 0.0 {
                line.push_str(" · ");
                line.push_str(&locale::usd(chat.cost));
            }
            line
        }
    }
}

impl App {
    /// `tabs.fleet` is on. The injected source is *not* required: with no relay hook the rail
    /// is the local-only panel (this machine's chats/environments sections), which is
    /// reachable on a single machine with no Connect setup. The terminal width is checked
    /// separately by [`App::fleet_rail`], so the source can be fetched before the first frame.
    pub fn fleet_enabled(&self) -> bool {
        self.config.tabs_fleet()
    }

    /// The rail's rows in the configured chats ordering (`tabs.fleet_sort`). Every App-side
    /// caller goes through here so draw, cursor, mouse and `ctrl+tab` can never disagree
    /// about the order; the pure [`fleet_rows`] stays the grouped-order default.
    pub fn fleet_rows_for(&self, groups: &[MachineGroup]) -> Vec<FleetRow> {
        fleet_rows_sorted(groups, self.config.tabs_fleet_sort() == "priority")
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
        if !self.fleet_enabled() || self.rail_mode == RailMode::Hidden {
            return false;
        }
        // A compact strip needs only its glyphs beside the transcript; the full rail keeps
        // the comfortable gate documented above.
        let rail = if self.rail_mode == RailMode::Compact { SESSION_TABS_COMPACT_WIDTH } else { SESSION_SIDEBAR_WIDTH };
        self.size.0 >= rail + SESSION_CONTENT_MIN_WIDTH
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
    /// This is the *live board*. A chat belongs on it while it is active ([`FleetChat::is_active`])
    /// or while [`Fleet::rail_memory`] remembers it — a chat that was drawn stays until the user
    /// reads or opens it, instead of vanishing the moment its turn ends and the next poll recomputes
    /// `busy`. Everything else is history and does not belong on the rail; an open tab does not keep
    /// it there, because the rail is not a tab list, and the memory is not a tab list either — it is
    /// written only on a refresh, from chats that really were drawn.
    ///
    /// A machine that is not reachable drops all of its rows ([`MachineGroup::is_active`]), memory or
    /// not: memory decides which chats of a shown machine stay, never which machines are shown.
    ///
    /// The filter lives here rather than in [`App::fleet_groups_from`] because that merge also feeds
    /// `remote_alerts`, which has to see a chat the moment it finishes — including the poll where it
    /// stops being active.
    pub fn fleet_groups(&self) -> Vec<MachineGroup> {
        self.rail_groups(self.fleet.snapshot.as_ref())
    }

    /// [`App::fleet_groups`] against an explicit snapshot — the same filtering, so a caller holding
    /// a snapshot of its own sees exactly what the rail would draw for it.
    pub(super) fn rail_groups(&self, snapshot: Option<&FleetSnapshot>) -> Vec<MachineGroup> {
        self.rail_groups_with(snapshot, &self.rail_memory_with_grace())
    }

    /// What the rail draws beyond the chats that are active right now: the live set plus the
    /// one-poll grace that keeps a row from blinking out as it changes state.
    pub(super) fn rail_memory_with_grace(&self) -> HashSet<(String, String)> {
        let mut memory = self.fleet.rail_memory.clone();
        memory.extend(self.fleet.rail_grace.iter().cloned());
        memory
    }

    /// The rail's groups for `snapshot`, keeping the chats `memory` holds in addition to the active
    /// ones — and no longer counting a chat's *completion* as news once the user has opened it.
    ///
    /// Opening a chat says one thing: I have seen this turn finish. It does not say the chat stopped
    /// working, so `busy` and a waiting permission still keep their row — `ctrl+tab` has to keep
    /// finding a chat that is still running underneath you. Only the `unread` half of being active
    /// is dropped, and only for the turn the user saw ([`FleetChat::updated`]), which is what stops
    /// a just-opened row from flashing back while the peer's `viewed` catches up.
    pub(super) fn rail_groups_with(&self, snapshot: Option<&FleetSnapshot>, memory: &HashSet<(String, String)>) -> Vec<MachineGroup> {
        self.fleet_groups_from(snapshot)
            .into_iter()
            .filter(MachineGroup::is_active)
            .map(|mut g| {
                let machine = g.machine.id.clone();
                let dismissed = &self.fleet.rail_dismissed;
                let key_of = |c: &FleetChat| (machine.clone(), c.id.clone());
                g.chats.retain(|c| {
                    let key = key_of(c);
                    let seen = dismissed.get(&key).is_some_and(|&seen| seen == c.updated);
                    let still_working = c.status.busy || c.status.attention.is_some();
                    let unread = c.status.unread.is_some() && !seen;
                    // A chat the user has opened stops being news for *that* turn, so neither its
                    // unread flag nor the memory that was holding it may draw the row back.
                    //
                    // The chat you are *in* is the exception: opening it marks it viewed, so once
                    // its turn finishes it is neither busy nor unread and the row would vanish from
                    // under you — the second half of the original complaint. It is kept by
                    // [`App::is_open_chat`], which names exactly one chat (the focused route's), so
                    // this is not the rail becoming a tab list. A *new* turn moves `updated`, which
                    // stops `seen` matching, so it draws back as news through the `unread` term
                    // above; leaving it drops the row again. Deliberately **not** by `memory`:
                    // memory means "drawn because it was active", and the focused chat is drawn for
                    // a different reason.
                    still_working || unread || (!seen && memory.contains(&key)) || self.is_open_chat(c)
                });
                g
            })
            .collect()
    }

    /// Is `chat` the session this app is routed to right now?
    ///
    /// The rail keeps the focused chat's row even when it is no longer news, so the chat you are
    /// reading does not disappear from under you the moment its turn finishes and its `viewed`
    /// flag catches up. It compares **both** halves of the address — the machine and the id — so a
    /// peer's session id can never match this machine's row or another peer's; a local group
    /// carries an empty machine id, which is `None` on the chat, and a peer carries its device id.
    pub(super) fn is_open_chat(&self, chat: &FleetChat) -> bool {
        let Route::Session(host, id) = &self.route else { return false };
        if id != &chat.id {
            return false;
        }
        match &chat.machine {
            // The connected machine's group — which is whichever machine is focused now, not
            // necessarily the one the TUI launched on. Its rows belong to the focused host, so the
            // route must be on that same host.
            None => host.key() == self.host.key(),
            Some(machine) => host.id.as_deref() == Some(machine.as_str()),
        }
    }

    /// The live set for `snapshot`: every chat that is active *now* — busy, unread, or waiting on a
    /// permission.
    ///
    /// Nothing is visible until the caller stores it, so a poll can work out what the rail will
    /// hold before committing. This is only the live half; the hold that keeps a just-changed row
    /// from blinking out is [`Fleet::rail_grace`], computed beside it as the difference from the
    /// previous poll's set. Pruned with the snapshot by construction: a chat not in `snapshot` is
    /// never inserted, and a machine that went offline has no group at all.
    pub(super) fn rail_memory_for(&self, snapshot: Option<&FleetSnapshot>) -> HashSet<(String, String)> {
        let mut next: HashSet<(String, String)> = HashSet::new();
        for group in self.fleet_groups_from(snapshot) {
            let machine = group.machine.id.clone();
            for chat in &group.chats {
                // Drawn this poll because it is active: held.
                if chat.is_active() {
                    next.insert((machine.clone(), chat.id.clone()));
                }
            }
        }
        next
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
        let status = if self.has_tab(id) {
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
            title: self.tab_title(&Tab::new(self.host.clone(), id)),
            model: s.and_then(|s| s.model.as_ref()).map(model_short),
            cost: s.map(|s| s.cost).unwrap_or(0.0),
            state_since: s.and_then(|s| state_since(&status, &s.time)),
            status,
            pending: Vec::new(),
            updated: s.map(|s| s.time.updated).unwrap_or(0),
            directory: s.map(|s| s.location.directory.clone()).unwrap_or_default(),
        }
    }

    /// Periodic upkeep: poll the fleet so the rail stays current and the transition alerts (a turn
    /// finishing, a request appearing on another machine) have a previous snapshot to compare
    /// with. Only while the rail can be seen — with no fleet source or a hidden rail, the relay
    /// round trip buys nothing.
    pub fn fleet_tick(&mut self) {
        if !self.fleet_enabled() || (self.fleet.hook.is_none() && self.fleet.watch.is_none()) {
            // Local-only rail: the connected store is already live, there is nothing to poll.
            return;
        }
        // The live feed is kept open here rather than only at startup: a watch that dropped (a
        // peer restart, an idle close, a relay blink) is re-opened on the next tick, and the poll
        // below keeps the rail correct in the meantime. A source that kept failing is only retried
        // every `FLEET_POLL`, not on every frame, so a rail with no relay does not re-attempt the
        // whole thing on each tick of the UI loop.
        if self.fleet.watch_retry.map_or(true, |t| t.elapsed() >= FLEET_POLL) {
            self.fleet.watch_retry = Some(std::time::Instant::now());
            self.ensure_fleet_watch();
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

    /// Fetch the fleet again (`fleet.refresh`, and once at startup). The fallback path: a live
    /// watch delivers the same snapshots sooner, through [`App::apply_fleet_snapshot`].
    ///
    /// The live feed is deliberately *not* touched here. It is opened by [`App::fleet_tick`] and
    /// re-opened after a switch, so a caller that refreshes — including a test with a runtime and
    /// no relay — still does exactly what it did before this phase existed.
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
                Ok(snapshot) => app.apply_fleet_snapshot(snapshot),
                Err(e) => app.fleet.error = Some(crate::api::error_message(&e)),
            }
            app.dirty = true;
        });
        self.dirty = true;
    }

    /// Merge one fleet snapshot into the rail. **The** path a snapshot takes, whether it came from
    /// the fallback poll or from a pushed watch frame (the design notes, F3): the
    /// two ways of learning the same thing must not disagree about what the rail holds.
    ///
    /// **`partial`** says the snapshot carries only the machines it heard from — which is what a
    /// watch frame is: the driver holds one watch per machine, so a push names exactly one. A
    /// partial snapshot is merged into the current one instead of replacing it; replacing would take
    /// every machine that did not push this instant off the rail, so one peer's change would blank
    /// the others. A poll always answers for the whole fleet and is therefore not partial.
    ///
    /// Everything a poll used to do with its answer lives here, unchanged:
    /// - the transition alerts, compared against the snapshot this one replaces;
    /// - the rail memory, carried forward so a chat that just finished keeps its row;
    /// - the endpoint warm-up for the machines the snapshot names;
    /// - the cursor re-anchor, so a row leaving does not strand the selection.
    ///
    /// It deliberately does **not** touch [`Fleet::polled`]: a frame must not change when the
    /// fallback poll fires, or a watch would silently become the only path — which is the one
    /// thing F3 says it must not be.
    pub(super) fn apply_fleet_snapshot(&mut self, snapshot: FleetSnapshot) {
        self.merge_fleet_snapshot(snapshot, false)
    }

    /// A watch frame: one machine's current state, merged into the rest of the fleet.
    pub(super) fn apply_fleet_frame(&mut self, snapshot: FleetSnapshot) {
        self.merge_fleet_snapshot(snapshot, true)
    }

    fn merge_fleet_snapshot(&mut self, snapshot: FleetSnapshot, partial: bool) {
        let snapshot = if partial { self.merge_partial(snapshot) } else { snapshot };
        // Alerts only on a transition, and only from a second snapshot: on the first load every
        // chat is new, so nothing would have a previous state to compare with. A machine that
        // joins or drops out needs no special case — its chats have no counterpart in `prev`, so
        // they read as new/closed and stay silent.
        if let Some(prev) = &self.fleet.snapshot
            && self.config.remote_notifications()
        {
            let old = self.fleet_groups_from(Some(prev));
            let new = self.fleet_groups_from(Some(&snapshot));
            for a in remote_alerts(&old, &new) {
                // A remote alert lives on another machine, so it is never the session on screen
                // here: `None` says "cannot tell" and notifies.
                crate::attention::notify(self, a.kind, &format!("{} · {}", a.machine, a.chat), None, Some("rally"));
            }
        }
        // Which chat the rail is pointing at right now, named by identity, before the snapshot
        // moves: the cursor is kept on that row across the poll.
        let was_on = self.highlighted_chat_identity();
        // The memory this poll leaves, and the grace beside it.
        //
        // `next` is what is active *now*; `grace` is the part of what was active last poll that is
        // no longer, so it is drawn exactly one more time. Together they are the whole flicker fix:
        // a chat that turns from busy to finished-and-unread, or from unread to read, left
        // `rail_memory` the moment it changed — and `grace` is what keeps its row from blinking out
        // on that poll. The poll after starts from `next`, so the entry is gone by then.
        let next = self.rail_memory_for(Some(&snapshot));
        let grace: HashSet<(String, String)> = self
            .fleet
            .rail_memory
            .iter()
            .filter(|k| !next.contains(*k))
            .cloned()
            .collect();
        self.fleet.snapshot = Some(snapshot);
        self.fleet.rail_memory = next;
        self.fleet.rail_grace = grace;
        self.fleet.error = None;
        // Both the grace and the dismissed set are keyed by chats of this snapshot, so they are
        // pruned to it: a session a peer deleted, or a machine that went offline, must not keep an
        // entry here for the life of the process. A dismissed entry whose `updated` no longer
        // matches is inert by construction — the next turn is news again — so pruning it here only
        // keeps the map from growing.
        let present: HashSet<(String, String)> = self
            .fleet
            .snapshot
            .as_ref()
            .map(|s| {
                self.fleet_groups_from(Some(s))
                    .into_iter()
                    .flat_map(|g| {
                        let machine = g.machine.id.clone();
                        g.chats.into_iter().map(move |c| (machine.clone(), c.id))
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.fleet.rail_grace.retain(|k| present.contains(k));
        self.fleet.rail_dismissed.retain(|k, _| present.contains(k));
        // Resolve this snapshot's machines ahead of a switch (B1): the endpoint `enter` needs is
        // fetched now, in the background, not paid for on the way in.
        if let Some(snapshot) = self.fleet.snapshot.clone() {
            self.warm_endpoints(&snapshot);
        }
        // Follow the open session while the rail does not own the keyboard; while it does, the
        // cursor stays the user's to move. A snapshot can reorder the chats under the cursor, so
        // this runs against the groups this snapshot actually draws, grace included.
        let groups = self.rail_groups(self.fleet.snapshot.as_ref());
        self.reanchor_or_clamp(&groups, was_on);
        self.dirty = true;
    }

    /// A partial snapshot merged into the one the rail holds: the machines it names are replaced,
    /// every other machine is left exactly as it was.
    ///
    /// A machine that a push reports as gone (offline, or an error) is **kept**, as an unreadable
    /// row: `parse_fleet_machine` always reports `online: true` for a machine that answered, so the
    /// only thing a frame can say about another machine is nothing at all.
    fn merge_partial(&self, incoming: FleetSnapshot) -> FleetSnapshot {
        let mut merged = self.fleet.snapshot.clone().unwrap_or_default();
        if incoming.local_id.is_some() {
            merged.local_id = incoming.local_id;
        }
        for (machine, sessions) in incoming.machines {
            match merged.machines.iter_mut().find(|(m, _)| m.id == machine.id) {
                Some(slot) => *slot = (machine, sessions),
                None => merged.machines.push((machine, sessions)),
            }
        }
        merged
    }

    /// Make sure the live feed is open — the F3 watch, or nothing when no watch source was
    /// injected (a build, a test, or a machine with no relay).
    ///
    /// Idempotent on purpose: it is cheap to call and is called from several places that all only
    /// care that *a* watch is running — app start, after a switch, and after a poll reported a
    /// peer the watch has not covered. The handle is shared through [`Fleet::live`] so the
    /// transport-side callback (which runs on the tokio runtime, not the UI thread) can mark the
    /// slot dead when its stream ends.
    pub(super) fn ensure_fleet_watch(&mut self) {
        let Some(src) = self.fleet.watch.clone() else { return };
        // No runtime or no source: polling is the whole path, exactly as before F3.
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        if self.fleet.watching() {
            return;
        }
        let slot: Arc<Mutex<Option<WatchHandle>>> = Arc::new(Mutex::new(None));
        let tx = self.tx.clone();
        // Frames arrive on the transport's task, so they are not applied here: each one is turned
        // into the same queued application a poll's result uses, and the UI thread merges it. That
        // keeps every write to the rail on one thread, and keeps a frame that lands while the
        // user is typing from borrowing `App` underneath them.
        // A frame carries one machine, so it is merged rather than applied wholesale: a watch is
        // held per machine, and letting one peer's push replace the snapshot would blank the rail
        // for every other machine that did not happen to push in the same instant.
        let on_frame: Box<dyn Fn(FleetSnapshot) + Send + Sync> = Box::new(move |snapshot| {
            let _ = tx.send(super::AppMsg::Apply(Box::new(move |app| app.apply_fleet_frame(snapshot))));
        });
        // No watch could be opened (nothing online, no relay this instant) leaves `live` empty, so
        // polling covers the rail and the next `ensure_fleet_watch` tries again.
        let handle = match src.open(on_frame) {
            Some(handle) => handle,
            None => return,
        };
        // The lock guard must be gone before `slot` is moved into `live`: it borrows `slot`.
        match slot.lock() {
            Ok(mut held) => *held = Some(handle),
            Err(_) => return,
        }
        self.fleet.live = Some(slot);
    }

    /// After a poll has replaced the snapshot and its memory: keep the rail's cursor honest against
    /// the groups this poll will actually draw.
    ///
    /// The cursor is only ever *clamped* here, never reset — a chat leaving the rail must leave the
    /// cursor on a real row, not send it back to the top. It is clamped in both cases because
    /// `selected` indexes `selectable_rows` and the rail may have shrunk under it.
    ///
    /// The cursor is *moved* to the open session only while the rail does not own the keyboard; while
    /// it does, the cursor is the user's, so only the clamp applies.
    /// `was_on` is the `(machine id, chat id)` the rail was highlighting before this poll replaced
    /// the snapshot: the cursor keeps that row rather than re-finding it by id.
    pub(super) fn reanchor_or_clamp(&mut self, groups: &[MachineGroup], was_on: Option<(String, String)>) {
        let rows = self.fleet_rows_for(groups);
        let selectable = selectable_rows(&rows);
        let clamped = if selectable.is_empty() { 0 } else { self.fleet.selected.min(selectable.len() - 1) };
        if clamped != self.fleet.selected {
            self.fleet.selected = clamped;
            self.dirty = true;
        }
        // Keep the cursor on the row it was on. Rows above it may have appeared (a chat that just
        // became active), so its *index* moves even though the user did nothing — and holding the
        // index instead would silently re-point `enter` at a different chat. That is not the rail
        // stealing the cursor; it is the cursor staying put while the list moves under it, which is
        // why it applies whether or not the rail owns the keyboard.
        let was_on_pos = was_on.as_ref().and_then(|(machine, chat)| {
            selectable.iter().position(|&r| match rows[r] {
                FleetRow::Chat(g, c) => groups[g].machine.id == *machine && groups[g].chats[c].id == *chat,
                _ => false,
            })
        });
        if let Some(pos) = was_on_pos
            && pos != self.fleet.selected
        {
            self.fleet.selected = pos;
            self.dirty = true;
        }
        // The chat it was on left the rail. Holding the numeric position is right when the
        // next chat slid into it, but when it was the *last* chat that position now names
        // the first environment — silently re-pointing `enter` at a machine switch. Land
        // on the last remaining chat instead; with no chats left, the environment is the
        // only row there is.
        if was_on.is_some() && was_on_pos.is_none() {
            let on_env = selectable.get(self.fleet.selected).is_some_and(|&r| matches!(rows[r], FleetRow::Machine(_)));
            let last_chat = selectable.iter().rposition(|&r| matches!(rows[r], FleetRow::Chat(..)));
            if on_env
                && let Some(pos) = last_chat
                && pos != self.fleet.selected
            {
                self.fleet.selected = pos;
                self.dirty = true;
            }
        }
        // With the keyboard on the rail the cursor is the user's, so it is not *re-pointed* at the
        // open session — only kept on the row it already named, above.
        if self.fleet.focus {
            return;
        }
        // Not focused: the highlight follows the open session when that session has a row. The row
        // is matched by identity (machine and id) because two rows can share an id.
        let open = self.session_id().map(|s| self.store.root(s));
        let pos = open.as_deref().and_then(|id| {
            selectable.iter().position(|&r| match rows[r] {
                FleetRow::Chat(g, c) => groups[g].chats[c].id == id,
                _ => false,
            })
        });
        if let Some(pos) = pos
            && pos != self.fleet.selected
        {
            self.fleet.selected = pos;
            self.dirty = true;
        }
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
        let rows = self.fleet_rows_for(&groups);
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

    /// The `(machine id, chat id)` the rail is pointing at, from the groups as they stand now.
    ///
    /// Read *before* a poll replaces the snapshot, so the cursor can be kept on the same row rather
    /// than re-found by id — which two rows can share.
    pub(super) fn highlighted_chat_identity(&self) -> Option<(String, String)> {
        let groups = self.fleet_groups();
        let rows = self.fleet_rows_for(&groups);
        let selectable = selectable_rows(&rows);
        let row = *selectable.get(self.fleet_highlight_pos(&groups, &rows, &selectable)?)?;
        match rows[row] {
            FleetRow::Chat(g, c) => Some((groups[g].machine.id.clone(), groups[g].chats[c].id.clone())),
            _ => None,
        }
    }

    /// The id of the chat the rail highlights, when that row is a chat. Named by id rather than by
    /// index so callers (and tests) cannot mistake a position for a session after the list moves.
    #[cfg(test)]
    pub(super) fn fleet_highlighted_chat(&self) -> Option<String> {
        let groups = self.fleet_groups();
        let rows = self.fleet_rows_for(&groups);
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
            // The highlight now rests on some row; when it is another machine's chat, that is the
            // chat the rail is pointing at, so prewarm it (B2).
            self.prewarm_selected_row();
        }
    }

    /// Move the rail cursor by `delta` rows, over chats then environments, **wrapping** at
    /// both ends (past the last row comes the first, like the picker and `ctrl+tab`).
    pub fn fleet_move(&mut self, delta: isize) {
        let groups = self.fleet_groups();
        let rows = self.fleet_rows_for(&groups);
        let selectable = selectable_rows(&rows);
        if selectable.is_empty() {
            self.fleet.selected = 0;
            return;
        }
        let cur = self.fleet.selected.min(selectable.len() - 1) as isize;
        self.fleet.selected = (cur + delta).rem_euclid(selectable.len() as isize) as usize;
        self.dirty = true;
        // B2: the chat the cursor just landed on is the one `enter` would open — fetch its first
        // page now, so entering it renders rows at once instead of opening empty.
        if let Some(&row) = selectable.get(self.fleet.selected) {
            let target = match rows[row] {
                FleetRow::Chat(g, c) => Some((g, c)),
                _ => None,
            };
            if let Some((g, c)) = target {
                self.prewarm_rail_row(&groups, g, c);
            }
        }
    }

    /// Put the rail cursor on selectable position `pos` (`g`/`G`, and the digit jump's chat
    /// numbering resolved by the caller), prewarming the chat it lands on.
    pub fn fleet_cursor_to(&mut self, pos: usize) {
        let groups = self.fleet_groups();
        let rows = self.fleet_rows_for(&groups);
        let selectable = selectable_rows(&rows);
        if selectable.is_empty() {
            self.fleet.selected = 0;
            return;
        }
        self.fleet.selected = pos.min(selectable.len() - 1);
        self.dirty = true;
        if let Some(&row) = selectable.get(self.fleet.selected) {
            let target = match rows[row] {
                FleetRow::Chat(g, c) => Some((g, c)),
                _ => None,
            };
            if let Some((g, c)) = target {
                self.prewarm_rail_row(&groups, g, c);
            }
        }
    }

    /// The digit jump in rail focus: `1`–`9` move the cursor to the Nth **chat** in draw
    /// order, leaving `enter` to open it. (`fleet.jump.N` keeps the same chat numbering as a
    /// global command.) A number past the list does nothing — the cursor stays where it was.
    pub fn fleet_cursor_chat(&mut self, n: usize) {
        let groups = self.fleet_groups();
        let rows = self.fleet_rows_for(&groups);
        let selectable = selectable_rows(&rows);
        let Some(&row) = chat_rows(&rows).get(n.saturating_sub(1)) else { return };
        if let Some(pos) = selectable.iter().position(|&r| r == row) {
            self.fleet_cursor_to(pos);
        }
    }

    /// A local chat: open it as a session route. (`App::fleet_switch` is the `enter` path; this is
    /// what it falls back to — and what the old behavior was.)
    pub fn fleet_open(&mut self) {
        let groups = self.fleet_groups();
        let rows = self.fleet_rows_for(&groups);
        let selectable = selectable_rows(&rows);
        let Some(&row) = selectable.get(self.fleet.selected) else { return };
        let FleetRow::Chat(g, c) = rows[row] else { return };
        let group = &groups[g];
        let chat = &group.chats[c];
        self.fleet.focus = false;
        if chat.machine.is_none() {
            self.navigate(self.session_route(chat.id.clone()));
        }
        self.dirty = true;
    }

    /// The user opened a live chat: it leaves the rail at once, because a row that was there for
    /// being busy or unread has now been seen. It is cleared here rather than by a status rule:
    /// opening a chat is the user's action, and on this machine `viewed` may not catch up before the
    /// next poll (a replay, a test, a slow server).
    ///
    /// Two things are removed, because the rail draws from both: the live set (`rail_memory`) and
    /// the one-poll grace (`rail_grace`). Clearing only one would leave the row on screen for the
    /// poll it was just released from. The chat is also recorded in [`Fleet::rail_dismissed`], so a
    /// poll that still reports it unread — the peer has not caught up — cannot raise the row again.
    ///
    /// Called from `navigate`, which is the one route every open goes through (`ctrl+tab`, the
    /// rail's `enter`, a click, the session list, a restored workspace). A chat of another machine
    /// opens through a switch rather than a route, so [`App::open_rail_chat`] clears it directly.
    pub(super) fn rail_opened(&mut self, id: &str) {
        let root = self.store.root(id);
        let updated = self.store.session(&root).map(|s| s.time.updated).unwrap_or(0);
        let key = (String::new(), root);
        let cleared = self.rail_cleared(&key);
        self.fleet.rail_dismissed.insert(key, updated);
        if cleared {
            self.dirty = true;
        }
    }

    /// Forget a chat on another machine once it has been opened there. Keyed by the machine id the
    /// rail's group carries, so it names the same entry `rail_memory_for` wrote.
    pub(super) fn rail_opened_remote(&mut self, machine: &str, id: &str) {
        let key = (machine.to_string(), id.to_string());
        let updated = self
            .fleet
            .snapshot
            .as_ref()
            .and_then(|s| s.machines.iter().find(|(m, _)| m.id == machine))
            .and_then(|(_, sessions)| sessions.iter().find(|rs| rs.session.id == id))
            .map(|rs| rs.session.time.updated)
            .unwrap_or(0);
        let cleared = self.rail_cleared(&key);
        self.fleet.rail_dismissed.insert(key, updated);
        if cleared {
            self.dirty = true;
        }
    }

    /// Take `key` off every set the rail draws from. Says whether it was on one, so the caller can
    /// mark the screen dirty only when something really left.
    fn rail_cleared(&mut self, key: &(String, String)) -> bool {
        let live = self.fleet.rail_memory.remove(key);
        let grace = self.fleet.rail_grace.remove(key);
        live || grace
    }

    /// The rail's `enter`: switch this TUI to the selected environment, or open a chat. An
    /// environment row switches even with no chats beneath it; a remote machine's chat switches to
    /// that machine first (phase C will send to it); a local chat opens as a session.
    pub fn fleet_switch(&mut self) {
        let groups = self.fleet_groups();
        let rows = self.fleet_rows_for(&groups);
        let selectable = selectable_rows(&rows);
        let Some(&row) = selectable.get(self.fleet.selected) else { return };
        // Acting on a row ends the rail's keyboard mode: `enter` is the last thing you asked it
        // for, and the chat it opened should get the keys next.
        self.fleet.focus = false;
        self.dirty = true;
        self.fleet_activate(&groups, &rows, row);
    }

    /// Act on one rail row, by row index into `rows`: what `enter` does, and therefore what a
    /// click does too. Split out of [`App::fleet_switch`] so the mouse cannot invent a second
    /// path of its own — a click writes the row's position into `fleet.selected` and calls this,
    /// which is exactly the keyboard's sequence. A chat switches to its machine and opens there
    /// when it lives on another one, and opens as a session when it is this machine's (that check
    /// lives in [`App::open_rail_chat`], the same owner `ctrl+tab` uses).
    pub(super) fn fleet_activate(&mut self, groups: &[MachineGroup], rows: &[FleetRow], row: usize) {
        match rows[row] {
            FleetRow::Chat(g, c) => {
                self.open_rail_chat(groups, g, c);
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
            FleetRow::Section(_) | FleetRow::ChatMachine(_) | FleetRow::ChatMeta(..) | FleetRow::Hint(_) | FleetRow::Spacer => {}
        }
    }

    /// The rail's chat rows in draw order, with the groups they index into. The numbered list
    /// [`App::fleet_jump`] counts and the order [`App::fleet_cycle`] walks are the same one, so
    /// both take it from here instead of each deriving it and drifting apart.
    fn rail_chats(&self) -> (Vec<MachineGroup>, Vec<(usize, usize)>) {
        let groups = self.fleet_groups();
        let rows = self.fleet_rows_for(&groups);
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
        let chat = groups[g].chats[c].clone();
        if chat.machine.is_none() {
            self.navigate(self.session_route(chat.id.clone()));
            return true;
        }
        let machine = groups[g].machine.clone();
        // Opened, so it stops being news: the next poll takes the row away instead of holding a chat
        // that has now been seen. The id belongs to that machine, so it is cleared by machine id.
        self.rail_opened_remote(&machine.id, &chat.id);
        self.open_remote_tab(&machine, &chat.id)
    }

    /// Open a remote chat **beside** what is already open: focus its machine and route to the chat,
    /// without the teardown `apply_switch` performs.
    ///
    /// This is the whole point of multi-environment tabs (the design notes,
    /// M4): opening a `buildbox` chat from `work` keeps `work`'s tabs, store and drafts, because the
    /// only thing that moves is *focus*. A machine reached for the first time is minted once — from
    /// the warm endpoint cache when it is fresh, else through the switch hook, exactly as a switch
    /// resolved it — and a machine with no client is an error the user sees, never a route to a
    /// server we cannot name.
    pub(super) fn open_remote_tab(&mut self, machine: &RemoteMachine, chat: &str) -> bool {
        let host = self.fleet_host(machine);
        let key = host.key();
        // Already reachable: its client is minted, so this is a pure focus and the route follows.
        if self.clients.contains_key(&key) {
            let chat = chat.to_string();
            self.enter_host(&host);
            self.open_chat_on(&host, &chat);
            // The list may still be missing — a machine whose client was warmed by `warm_endpoints`
            // has an endpoint but no store yet. `open_chat_on` could then only remember the chat, so
            // the list that would confirm it has to be fetched here too, exactly as on a cold open.
            if self.needs_host_sessions(&chat) {
                self.fetch_host_sessions();
            }
            return true;
        }
        let Some(hook) = self.opts.switch_env.clone() else {
            self.toast(Toast::new("warning", format!("{} cannot be reached from here", machine.name)));
            return false;
        };
        let resolved = match self.fleet.warm_endpoint(&machine.id) {
            Some(endpoint) => Ok(Some(endpoint)),
            None => hook.resolve(machine),
        };
        let chat = chat.to_string();
        match resolved {
            Ok(Some(endpoint)) => {
                // The directory a peer uses is its own: the chat being entered, else its newest one.
                let dir = self.switch_directory(machine, None);
                self.enter_host_with(&host, Some(&endpoint), dir.as_deref());
                if let Some(dir) = dir {
                    self.adopt_directory(dir);
                }
                self.open_chat_on(&host, &chat);
                // A machine reached for the first time has no list yet, so the chat above could only
                // be remembered. Fetch its sessions with its own client; `adopt_switched_sessions`
                // opens the remembered chat once the id is confirmed there.
                if self.needs_host_sessions(&chat) {
                    self.fetch_host_sessions();
                }
                true
            }
            Ok(None) => {
                self.toast(Toast::new("warning", format!("{} cannot be reached from here", machine.name)));
                false
            }
            Err(e) => {
                self.toast_error(&e);
                false
            }
        }
    }

    /// Would opening `chat` on the focused machine need that machine's session list?
    ///
    /// Yes exactly when the focused store does not have the chat: the route cannot be built without
    /// the id being in the store, so the list is what will confirm it. No otherwise — a chat already
    /// in the store needs no list, and fetching one would be a redundant round trip on the common
    /// path (a machine visited earlier in the session).
    pub(super) fn needs_host_sessions(&self, chat: &str) -> bool {
        self.store.session(chat).is_none()
    }

    /// Fetch the focused machine's session list through **its own** client, and adopt it.
    ///
    /// A return to a machine finds its store already populated, so the list mostly confirms what is
    /// there; a first visit is what fills it, and what lets a remembered chat be opened once the
    /// peer proves it has it.
    pub(super) fn fetch_host_sessions(&mut self) {
        // Counted before the spawn: a headless test has no runtime, so nothing after this line ever
        // runs, and this is the only moment at which "the fetch was asked for" is still true.
        self.host_session_fetches = self.host_session_fetches.saturating_add(1);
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

    /// Focus `host`, restoring only what belongs to it: the chat it had in front, never the tab
    /// list. `tabs` and `closed_tabs` are fleet-wide (the design notes, M7),
    /// so entering a machine must leave both exactly as they are.
    ///
    /// The prompt typed but not sent belongs to the machine being left (it is not in `drafts` yet:
    /// only a route change moves it there), so it is stashed under that machine's own key first.
    pub(super) fn enter_host(&mut self, host: &Host) {
        self.enter_host_with(host, None, None)
    }

    fn enter_host_with(&mut self, host: &Host, endpoint: Option<&crate::api::Endpoint>, dir: Option<&str>) {
        if host.key() == self.host.key() {
            self.focus_host(host, endpoint, dir);
            return;
        }
        let leaving = self.host.key();
        if !self.editor.is_empty() {
            let sid = self.session_id().unwrap_or("").to_string();
            let info = self.editor.info();
            self.drafts.insert((leaving.clone(), sid), info);
            self.editor = Default::default();
        }
        let open = match &self.route {
            Route::Session(h, id) if h.key() == leaving => Some(id.clone()),
            _ => None,
        };
        self.remember_open(leaving, open);
        // The route is the leaving machine's view. Until the target's is chosen there is none, and
        // clearing it first also stops a later `navigate` from filing this prompt under the target.
        self.route = Route::Home;
        self.focus_host(host, endpoint, dir);
        self.dirty = true;
        let key = host.key();
        // An explicit open parked before this machine's session list arrived is more specific than
        // what was last in front there, so it wins. A request addressed to another machine is left
        // for that machine's list.
        let parked = match self.fleet.restore_open.take() {
            Some((h, id)) if h == key => Some(id),
            other => {
                self.fleet.restore_open = other;
                None
            }
        };
        let Some(id) = parked.or_else(|| self.restore_open_for(&key)) else { return };
        if self.store.session(&id).is_some() {
            // Its store still has the chat: reopen it the normal way, which also brings its draft.
            self.navigate(Route::Session(host.clone(), id));
        } else {
            // The list that will prove the id exists on this machine has not landed yet: park it
            // for [`App::adopt_switched_sessions`] instead of routing blind.
            self.fleet.restore_open = Some((key, id));
        }
    }

    /// Remember which chat `key` had in front, so focusing back to it can reopen the same one.
    /// `None` forgets it: a machine left on Home has nothing to reopen.
    pub(super) fn remember_open(&mut self, key: crate::api::HostKey, id: Option<String>) {
        match id {
            Some(id) => {
                self.fleet.last_open.insert(key, id);
            }
            None => {
                self.fleet.last_open.remove(&key);
            }
        }
    }

    /// The chat `key` had in front, if any.
    pub(super) fn restore_open_for(&self, key: &crate::api::HostKey) -> Option<String> {
        self.fleet.last_open.get(key).cloned()
    }

    /// Route to `chat` on `host`, once that host is focused and its client exists.
    ///
    /// The fleet snapshot already carries the peer's own `SessionInfo` for every chat the rail drew,
    /// so that is what seeds the peer's store before the route is built: the id is then one this
    /// machine's store really has, and the transcript loads from **that** server. A route is never
    /// built for an id no store holds.
    fn open_chat_on(&mut self, host: &Host, chat: &str) {
        if self.store.session(chat).is_none()
            && let Some(info) = self.snapshot_session(host, chat)
        {
            self.store.remember(info);
        }
        if self.store.session(chat).is_some() {
            self.navigate(Route::Session(host.clone(), chat.to_string()));
        } else {
            // The peer's list has not landed yet, so the id cannot be checked against its store.
            // Routing blind would draw another machine's transcript (or none), so the request is
            // *remembered* instead: [`App::adopt_switched_sessions`] opens it once the list proves
            // it exists there, and says so if the peer no longer has it. A machine visited for the
            // first time is exactly this case — the row came from the fleet snapshot, not the store.
            self.fleet.restore_open = Some((host.key(), chat.to_string()));
        }
    }

    /// This peer's `SessionInfo` for `chat`, from the last fleet snapshot.
    fn snapshot_session(&self, host: &Host, chat: &str) -> Option<SessionInfo> {
        let Some(id) = &host.id else { return None };
        self.fleet
            .snapshot
            .as_ref()?
            .machines
            .iter()
            .find(|(m, _)| m.id == *id)
            .and_then(|(_, sessions)| sessions.iter().find(|s| s.session.id == chat))
            .map(|s| s.session.clone())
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
        // B2: the target was computed synchronously, so the *next* one in this direction is known
        // too — fetch it now, while the user is still arriving at this one, so a second `ctrl+tab`
        // lands on a transcript already fetched. The groups are the rail as it was before the open
        // reorders it, which is exactly what the next press will step through.
        self.prewarm_fleet_lookahead(&groups, delta);
        self.open_rail_chat(&groups, g, c)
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

    /// Completion of the post-switch session fetch: put the new server's sessions in the store so
    /// the rail's first group and `ctrl+space l` show that machine's chats. Kept separate from the
    /// async call so the repopulation is exercised directly by tests without a runtime.
    pub(super) fn adopt_switched_sessions(&mut self, sessions: Vec<SessionInfo>) {
        for s in sessions {
            self.store.remember(s);
        }
        let key = self.host.key();
        // A restore is addressed to one machine. Now that this server's list exists, its own
        // request can be checked; a request for another machine is left parked for that machine.
        let remembered = match self.fleet.restore_open.clone() {
            Some((h, id)) if h == key => {
                self.fleet.restore_open = None;
                Some(id)
            }
            _ => None,
        };
        let here = |id: &str| self.store.session(id).is_some();
        // Only tabs of this server are checked: a tab of another machine is addressed to it, and
        // `here` only knows this store.
        self.tabs.retain(|t| t.host.key() != key || here(&t.id));
        // Only this machine's entries are checked: the other machines' views and drafts are theirs,
        // and their ids are not in this store by definition.
        self.views.retain(|(h, id), _| *h != key || here(id));
        self.drafts.retain(|(h, id), _| *h != key || here(id));
        match remembered {
            Some(id) if here(&id) => {
                // B2: seed the transcript from the page prewarmed for the chat about to be shown, so
                // it renders rows at once instead of opening empty and filling in. `apply_messages`
                // marks the session's messages loaded, which is what tells `navigate`'s
                // `sync_session` below not to re-fetch — the prewarm replaces the first read rather
                // than preceding it. A chat with no prewarmed page (a first visit, a failed fetch)
                // simply falls through to the ordinary read.
                self.seed_prewarmed(&id);
                self.navigate(self.session_route(id));
            }
            Some(id) => {
                // The chat the restore asked for is gone from this machine. If it was the one in
                // front, do not keep a route to an id no store has.
                if matches!(&self.route, Route::Session(h, rid) if h.key() == key && *rid == id) {
                    self.navigate(Route::Home);
                }
            }
            None => {}
        }
        self.sync_fleet_selection_unfocused();
        self.dirty = true;
    }

    /// Seed one session's transcript from its prewarmed first page, when a page is held for the
    /// machine this app is on now.
    ///
    /// This only fills the store — it never routes. The caller opens the session the normal way, and
    /// the session id still had to be confirmed against *this* server by the caller's `here` check
    /// first; a prewarm is a read, and a foreign id is never a route.
    pub(super) fn seed_prewarmed(&mut self, id: &str) {
        let Some(machine_id) = self.fleet.env_id.clone() else { return };
        let Some(prewarmed) = self.take_prewarmed(&machine_id, id) else { return };
        let msgs: Vec<crate::api::types::Message> =
            prewarmed.page.data.into_iter().filter_map(crate::api::types::Message::from_value).collect();
        self.store.apply_messages(id, msgs, prewarmed.page.cursor.next);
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
        self.store.directory = dir.clone();
        // The directory belongs to the machine using it: remember it under that host so a return
        // lands here again, and so a machine whose own location was never learned does not fall
        // back to another machine's path.
        self.host_dirs.insert(self.host.key(), dir);
        self.sync_location();
        self.dirty = true;
    }

    /// Move the app's focus to another machine — what an environment row and the picker mean.
    ///
    /// This is a **focus change, not a teardown** (the design notes, §4/§5a).
    /// Nothing is wiped to get here: each machine keeps its own store, tabs, views and drafts, so
    /// moving to one only swaps which of those `App::client`/`App::store` point at. The view the
    /// machine being left was showing is remembered first, and the view the one being entered was
    /// left with is adopted after, which is what makes a switch back land where you were.
    ///
    /// A machine visited for the first time has no remembered view and no sessions yet: it lands on
    /// Home and its session list is fetched, exactly as opening it for the first time should. An
    /// explicitly requested chat (the rail's `enter`, `ctrl+tab`) is entered once that list confirms
    /// it exists there — never routed to blind.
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
        // The warm half of a switch (B1): an endpoint resolved when this machine's fleet snapshot
        // arrived is already in hand, so entering it costs no relay round trip. Miss or stale entry
        // → the cold resolve below, exactly as before.
        let resolved = match self.fleet.warm_endpoint(&machine.id) {
            Some(endpoint) => Ok(Some(endpoint)),
            None => hook.resolve(machine),
        };
        match resolved {
            Ok(Some(endpoint)) => {
                // A directory the target reported is what every later request from this machine
                // carries: the chat being entered, else its newest chat. A first visit has none and
                // asks the peer for its own default below; a machine visited before keeps the
                // directory it was last on, from `host_dirs`.
                let target_dir = self.switch_directory(machine, chat);
                let target = self.fleet_host(machine);
                // Remember the view of the machine we are leaving, focus the target, and adopt the
                // target's own — the same swap opening a chat uses, so the two cannot disagree.
                self.enter_host_with(&target, Some(&endpoint), target_dir.as_deref());
                // B2: every prewarm was fetched for a machine we are leaving (or a server this
                // client no longer talks to). A page read from there is not evidence of anything on
                // the machine we just entered, so it is dropped here rather than risked on the open
                // below — except the page for the machine being entered, which `seed_prewarmed`
                // consumes.
                self.clear_prewarmed_except(&machine.id);
                self.dialogs.clear();
                self.fleet.focus = false;
                self.dirty = true;
                // An explicitly requested chat wins over the one the view remembered; it is
                // entered once this machine's session list confirms it.
                if let Some(chat) = chat {
                    self.fleet.restore_open = Some((target.key(), chat.id.clone()));
                }

                // The snapshot was taken on the old machine: refresh it so the group for the
                // machine we just left (the row that takes us back) shows its current chats.
                self.fleet.close_watch();
                self.fleet_refresh();

                // A machine's catalogs and location are its own; read them for the one we are on.
                if !self.is_local_machine(machine) {
                    match target_dir {
                        Some(dir) => self.adopt_directory(dir),
                        None => {
                            let c = self.client.clone();
                            self.call(async move { c.location_default().await }, |app, info| app.adopt_directory(info.directory));
                        }
                    }
                }
                self.sync_location();

                self.fetch_host_sessions();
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
        if kb.match_command("fleet.focus", std::slice::from_ref(s)) == crate::keymap::Match::Full
            || kb.match_command("fleet.rail", std::slice::from_ref(s)) == crate::keymap::Match::Full
        {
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
            // `g`/`G` (and home/end): first / last selectable row.
            "g" if !s.shift && !s.ctrl && !s.meta => self.fleet_cursor_to(0),
            "g" if s.shift && !s.ctrl && !s.meta => self.fleet_cursor_to(usize::MAX),
            "home" if !s.ctrl && !s.meta => self.fleet_cursor_to(0),
            "end" if !s.ctrl && !s.meta => self.fleet_cursor_to(usize::MAX),
            // `1`–`9`: jump the cursor to the Nth chat; `enter` opens it.
            d @ ("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9") if !s.ctrl && !s.meta => {
                self.fleet_cursor_chat(d.parse().unwrap_or(1))
            }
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

    /// The selected rail row's background: the accent tinted over the rail background.
    /// The theme's `background.action.primary.selected` is near-invisible against the
    /// raised rail background in the default theme, so selection was bold-only in
    /// practice; a 28% accent tint reads clearly in dark and light themes alike while
    /// keeping base/muted text legible on it.
    fn rail_selected_bg(t: &Theme, bg: Rgba) -> Rgba {
        tint(bg, t.accent(200), 0.28)
    }

    /// The compact left panel: glyphs only, one per chat and environment, in rail order —
    /// chat glyphs at the top, environment glyphs pinned to the bottom, exactly the full
    /// rail's split. An environment shows its rollup glyph (`!` blocked, `•` done, spinner
    /// working, `●` current, `▾` other); a chat shows its status dot. Headings and second
    /// lines are gone, but selection, clicks and keyboard focus behave exactly as in the
    /// full rail.
    fn draw_fleet_rail_compact(&mut self, buf: &mut Buffer, area: Rect, t: &Theme) {
        let bg = t.background.raised.base;
        fill(buf, area, bg.tui());
        let w = area.width;
        let groups = self.fleet_groups();
        let rows = self.fleet_rows_for(&groups);
        let selectable = selectable_rows(&rows);
        let sel_row = self
            .fleet_highlight_pos(&groups, &rows, &selectable)
            .and_then(|pos| selectable.get(pos).copied());
        let selected_bg = Self::rail_selected_bg(t, bg);
        // Only selectable rows draw. Chats scroll in the space above the environments; the
        // environment glyphs are anchored to the bottom and stay visible at small heights
        // (reserving one row for chats when there are any), scrolling only among themselves
        // when there are more machines than rows.
        let top = area.y + 1;
        let visible = area.bottom().saturating_sub(top) as usize;
        if visible == 0 {
            return;
        }
        let chats: Vec<usize> = selectable.iter().copied().filter(|&i| matches!(rows[i], FleetRow::Chat(..))).collect();
        let envs: Vec<usize> = selectable.iter().copied().filter(|&i| matches!(rows[i], FleetRow::Machine(_))).collect();
        let env_h = if envs.is_empty() {
            0
        } else if !chats.is_empty() && visible > 1 {
            envs.len().min(visible - 1)
        } else {
            envs.len().min(visible)
        };
        let chats_h = visible - env_h;
        // `fleet.scroll` is the chats window's offset (in chat glyphs), kept on the
        // selected chat and clamped so a shrunken rail cannot scroll past its end.
        let mut scroll = (self.fleet.scroll as usize).min(chats.len().saturating_sub(chats_h.max(1)));
        if let Some(sel) = sel_row.and_then(|r| chats.iter().position(|&i| i == r)) {
            if sel < scroll {
                scroll = sel;
            } else if chats_h > 0 && sel >= scroll + chats_h {
                scroll = sel + 1 - chats_h;
            }
        }
        self.fleet.scroll = scroll as u16;
        // The environment window keeps the selected machine in view; otherwise it starts
        // at the first machine.
        let env_scroll = match sel_row.and_then(|r| envs.iter().position(|&i| i == r)) {
            Some(sel) if env_h > 0 && sel >= env_h => sel + 1 - env_h,
            _ => 0,
        };
        let mut drawn: Vec<(usize, u16)> = Vec::new();
        for (n, &i) in chats.iter().enumerate().skip(scroll).take(chats_h) {
            drawn.push((i, top + (n - scroll) as u16));
        }
        for (n, &i) in envs.iter().enumerate().skip(env_scroll).take(env_h) {
            drawn.push((i, area.bottom() - env_h as u16 + (n - env_scroll) as u16));
        }
        for (i, y) in drawn {
            if y >= area.bottom() {
                break;
            }
            let selected = sel_row == Some(i);
            let rowbg = if selected { selected_bg } else { bg };
            if rowbg.a > 0 {
                fill(buf, Rect::new(area.x, y, w, 1), rowbg.tui());
            }
            let effective_bg = if rowbg.a > 0 { rowbg } else { bg };
            let (glyph, glyph_c) = match rows[i] {
                FleetRow::Machine(g) => {
                    let m = &groups[g].machine;
                    let is_current = m.id.is_empty() || self.fleet.env_id.as_deref() == Some(m.id.as_str());
                    match group_counts(&groups[g]).worst() {
                        Some(AgentState::Blocked) => ("!".to_string(), t.accent(200)),
                        Some(AgentState::Done) => ("•".to_string(), t.accent(200)),
                        Some(AgentState::Working) => {
                            (if self.config.animations() { SPINNER_GLYPH.to_string() } else { "⠋".into() }, t.interactive(200))
                        }
                        _ if is_current => ("●".to_string(), t.accent(200)),
                        _ => ("▾".to_string(), tint(t.text.muted, effective_bg, 0.55)),
                    }
                }
                FleetRow::Chat(g, c) => {
                    let chat = &groups[g].chats[c];
                    self.fleet_hits.push((Rect::new(area.x, y, w, 1), i, chat.id.clone()));
                    if chat.machine.is_none() {
                        self.tab_hits.push((Rect::new(area.x, y, w, 1), Some(Tab::new(self.fleet_host(&groups[g].machine), chat.id.clone()))));
                    }
                    self.fleet_dot(&chat.status, t, effective_bg)
                }
                _ => continue,
            };
            let x = area.x + w.saturating_sub(1) / 2;
            put(buf, x, y, &glyph, fg(glyph_c).bg(effective_bg.tui()), 1);
        }
    }

    /// The rail: a `chats` section at the top listing each machine's active chats (status
    /// glyph + title, state/age/spend on the line beneath), and an `environments` section
    /// (one row per machine, the connected one first) pinned to the rail's bottom, with a
    /// blank gap between the sections when the rail has room — herdr's separation, and one
    /// blank row between chat blocks so the active chats breathe. Chats
    /// are what you open; environments are what you switch to. The selected row is a filled
    /// background block across both of its lines, not bold alone.
    pub(super) fn draw_fleet_rail(&mut self, buf: &mut Buffer, area: Rect, t: &Theme, _delta: f64) {
        if self.rail_mode == RailMode::Compact {
            self.draw_fleet_rail_compact(buf, area, t);
            return;
        }
        let bg = t.background.raised.base;
        fill(buf, area, bg.tui());
        let w = area.width;
        let groups = self.fleet_groups();
        let rows = self.fleet_rows_for(&groups);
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
        let selected_bg = Self::rail_selected_bg(t, bg);
        // One highlight for the drawn row, the scroll and the mouse targets: focused it is the
        // positional cursor, unfocused it is the open session's row, so a hit always names
        // the row actually drawn as selected.
        let sel_row = self
            .fleet_highlight_pos(&groups, &rows, &selectable)
            .and_then(|pos| selectable.get(pos).copied());
        // One padding row at the top, as in the single-level rail.
        let top = area.y + 1;
        let visible = area.bottom().saturating_sub(top) as usize;
        if visible == 0 {
            return;
        }
        // Split the rows at the environments heading: everything above it is the chats
        // section, drawn from the top and scrolling in whatever height the environments
        // leave; the environments block is anchored to the rail's bottom, so a tall rail
        // shows a blank gap between the sections instead of environments drifting up
        // under the chats. At small heights the environments stay visible (reserving one
        // row for the chats heading when there is a chats section) and the chats scroll.
        let env_start = rows
            .iter()
            .position(|r| *r == FleetRow::Section("environments"))
            .unwrap_or(rows.len());
        let env_len = rows.len() - env_start;
        let env_h = if env_len == 0 {
            0
        } else if env_start > 0 && visible > 1 {
            env_len.min(visible - 1)
        } else {
            env_len.min(visible)
        };
        let chats_h = visible - env_h;
        // `fleet.scroll` is the chats section's offset. Keep the selected chat in view —
        // it is what `enter` acts on next — and clamp a stale offset (a machine that went
        // offline takes its rows with it) so the panel cannot draw empty below its heading.
        // The chat is two rows (title, then its state · age · cost meta line), so the
        // window must end below the meta line, not below the title: scrolling the title
        // onto the last chats row would clip exactly the line that says what the
        // selected chat is doing. With only one chats row the title wins.
        if let Some(row) = sel_row.filter(|&r| r < env_start) {
            let last = if chats_h >= 2 && matches!(rows.get(row + 1), Some(FleetRow::ChatMeta(..))) {
                row + 1
            } else {
                row
            };
            let scroll = self.fleet.scroll as usize;
            if row < scroll {
                self.fleet.scroll = row as u16;
            } else if chats_h > 0 && last >= scroll + chats_h {
                self.fleet.scroll = (last + 1 - chats_h) as u16;
            }
        }
        let max_scroll = env_start.saturating_sub(chats_h.max(1));
        if self.fleet.scroll as usize > max_scroll {
            self.fleet.scroll = max_scroll as u16;
        }
        let scroll = self.fleet.scroll as usize;
        // The environments window keeps the selected machine in view when there are more
        // machines than rows; otherwise it starts at its heading.
        let env_scroll = match sel_row {
            Some(row) if row >= env_start && env_h > 0 && row - env_start >= env_h => row - env_start + 1 - env_h,
            _ => 0,
        };
        // Row index -> drawn y, chats from the top, environments from the bottom. The gap
        // between them is simply rows nobody draws.
        let mut drawn: Vec<(usize, u16)> = Vec::new();
        for i in scroll..env_start.min(scroll + chats_h) {
            drawn.push((i, top + (i - scroll) as u16));
        }
        for i in (env_start + env_scroll)..rows.len().min(env_start + env_scroll + env_h) {
            drawn.push((i, area.bottom() - env_h as u16 + (i - env_start - env_scroll) as u16));
        }
        let lw = (w as usize).saturating_sub(2);
        for (i, y) in drawn {
            let row = &rows[i];
            if y >= area.bottom() {
                break;
            }
            // Chat rows are clickable, remote chats included: the click runs the same
            // activation `enter` does ([`App::fleet_switch`] -> [`App::fleet_activate`]).
            // Only drawn rows are registered — a scrolled-away row must not answer a click
            // on the blank cell it would have used. Headings, second lines, environment
            // rows and the empty-state hint get no target (switching environment stays
            // `enter`'s and the picker's job). The target's id is recorded with the row
            // so a click landing on a frame the fleet has since replaced can tell that
            // its target moved (see `fleet_hits`). Hit rects use the drawn y, so chats
            // above the bottom-pinned environments answer clicks where they are drawn.
            match rows[i] {
                FleetRow::Chat(g, c) => {
                    self.fleet_hits.push((Rect::new(area.x, y, w, 1), i, groups[g].chats[c].id.clone()));
                }
                _ => {}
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
                    // The environment's rollup: `buildbox · 1 blocked · 2 working`, so the
                    // machine that needs you reads from its environments row alone.
                    let suffix = machine_counts_suffix(&groups, g);
                    if !suffix.is_empty() && m.error.is_none() {
                        let x = area.x + 3 + sw(&locale::take_width(&m.name, tw)) as u16;
                        let avail = (area.right() as usize).saturating_sub(x as usize + 1);
                        put(buf, x, y, &locale::take_width(&suffix, avail), fg(tint(t.text.muted, effective_bg, 0.45)).bg(effective_bg.tui()), avail);
                    }
                    if let Some(err) = &m.error {
                        let x = area.x + 3 + sw(&m.name) as u16 + 1;
                        put(buf, x, y, err, fg(t.text.feedback.error.base).bg(effective_bg.tui()), (area.right() as usize).saturating_sub(x as usize));
                    }
                }
                FleetRow::Section(label) => {
                    // A muted lowercase heading with its rollup and a rule:
                    // `chats · 1 blocked · 2 working ─────`.
                    let heading = section_text(&groups, label);
                    let st = fg(tint(t.text.muted, bg, 0.55)).bg(bg.tui());
                    let shown = locale::take_width(&heading, lw);
                    put(buf, area.x + 1, y, &shown, st.add_modifier(Modifier::BOLD), lw);
                    // The rule fills to one cell before the rail's right edge and no
                    // further (`heading_rule` is bounded by the rail width alone).
                    if let Some((off, rule_w)) = heading_rule(sw(&shown), w as usize) {
                        let rule = "─".repeat(rule_w);
                        put(buf, area.x + off as u16, y, &rule, fg(tint(t.text.muted, bg, 0.3)).bg(bg.tui()), rule_w);
                    }
                }
                FleetRow::ChatMachine(g) => {
                    // The machine a chat belongs to, muted and indented, above its chats.
                    let m = &groups[g].machine;
                    let st = fg(tint(t.text.muted, bg, 0.5)).bg(bg.tui());
                    let tw = lw.saturating_sub(2);
                    let heading = format!("{}{}", m.name, machine_counts_suffix(&groups, g));
                    put(buf, area.x + 3, y, &locale::take_width(&heading, tw), st, tw);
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
                    let title = chat_title(&groups, g, c, self.config.tabs_fleet_sort() == "priority");
                    put(buf, x + 2, y, &locale::take_width(&title, tw), st, tw);
                    // A local row also carries a tab the mouse can open directly, addressed to the
                    // machine that row belongs to (the connected group is the focused host, even
                    // after a switch). A remote chat is served only by the `fleet_hits` entry
                    // above, which switches the environment and opens it.
                    if chat.machine.is_none() {
                        self.tab_hits.push((Rect::new(area.x, y, w, 1), Some(Tab::new(self.fleet_host(&groups[g].machine), chat.id.clone()))));
                    }
                    // The chat the app is actually on keeps a marker, so a switch does not lose it.
                    if active_chat == Some(i) && !selected {
                        let mx = area.right().saturating_sub(2);
                        put(buf, mx, y, "•", fg(t.accent(200)).bg(effective_bg.tui()), 1);
                    }
                }
                FleetRow::ChatMeta(g, c) => {
                    // State, age and spend on their own line, indented to the title's column:
                    // context for the chat above it, never a target of its own. It shares the
                    // selected chat's background so the two lines read as one block.
                    let selected = sel_row == Some(i - 1);
                    let rowbg = if selected { selected_bg } else { bg };
                    if rowbg.a > 0 {
                        fill(buf, Rect::new(area.x, y, w, 1), rowbg.tui());
                    }
                    let effective_bg = if rowbg.a > 0 { rowbg } else { bg };
                    let meta = fleet_meta(&groups[g].chats[c], Some(self.now()));
                    let tw = (w as usize).saturating_sub(6);
                    let st = fg(tint(t.text.muted, effective_bg, 0.4)).bg(effective_bg.tui());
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
                FleetRow::Spacer => {
                    // Nothing: the rail background `fill` above already painted the row.
                    // Deliberately not the selected chat's background, so the highlight
                    // block ends at the chat's meta line and the blank row separates it
                    // from the next chat.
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
    let status = remote_status(rs);
    FleetChat {
        id: rs.session.id.clone(),
        machine: Some(machine.id.clone()),
        title: rs.session.display_title(),
        model: rs.session.model.as_ref().map(model_short),
        cost: rs.session.cost,
        state_since: state_since(&status, &rs.session.time),
        status,
        pending: rs.pending.clone(),
        updated: rs.session.time.updated,
        directory: rs.session.location.directory.clone(),
    }
}
