//! Reading another machine's chats through the relay.
//!
//! This is the request/response counterpart of [`crate::sync`]'s one-way file
//! transfer. The correlation id lives **inside the ciphertext**, so the relay
//! only ever sees two unrelated opaque frames:
//!
//! ```text
//! this machine                         target (`rally serve`)
//!   chat.request(id, op) ─────────────▶  answer against its own DB
//!   poll own device with peek ◀─────────  chat.response(id, ok, data)
//!   ack only the consumed reply
//! ```
//!
//! The requester peeks instead of draining: its own `rally serve` heartbeat
//! polls the same queue, and an ordinary drain would steal the reply before
//! this loop saw it. Both ends ack only what they handle, so the queue cannot
//! grow forever and unrelated frames (e.g. `SyncFrame`s) are left for
//! [`crate::receive`].
//!
//! Nothing here uses SSH or `machines.json` — the relay is the only transport,
//! and every payload is sealed to the recipient's X25519 key.
//!
//! Besides listing and reading chats, the same request/response pair carries the
//! fleet view ([`ChatOp::Fleet`]), remote permission answers ([`ChatOp::Reply`]),
//! and tunnelled HTTP requests ([`ChatOp::Http`]) so another machine's `rally
//! serve` can be entered through the relay (see [`crate::http`]) — no SSH.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use indexmap::IndexMap;
use rally_ai::credentials::CredentialValue;
use rally_server::SessionListQuery;
use rally_server::backend::ParentFilter;
use rally_storage::Database;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;

use crate::config::ConnectConfig;
use crate::crypto::Keypair;
use crate::http::{HttpBridge, HttpReply, forward_local};
use crate::protocol::{Device, Frame, ONLINE_WINDOW_MS, now_ms};
use rally_schema::event::Envelope;

/// Default wait for a reply, used by the CLI when `--timeout` is absent.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
/// How often the requester peeks its own device queue.
/// Poll cadence of `chat::request`'s reply loop. `presence` sizes its response grace window
/// against it, so it is shared rather than duplicated.
pub const POLL_INTERVAL: Duration = Duration::from_millis(300);
/// Bounds for the responder, so one request cannot ask for an unbounded read.
const MAX_SESSIONS: usize = 500;
/// How many of a machine's chats a `Fleet` answer carries when the caller names no limit. It is
/// the ceiling rather than the old 50: the rail wants the machine's chats, and a fleet is not a
/// paged list — truncating it silently is worse than a large frame.
pub const DEFAULT_FLEET_LIMIT: usize = MAX_SESSIONS;
const MAX_MESSAGES: i64 = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum ChatFrame {
    #[serde(rename = "chat.request")]
    Request { id: String, op: ChatOp },
    #[serde(rename = "chat.response")]
    Response {
        id: String,
        ok: bool,
        #[serde(default)]
        data: Value,
        #[serde(default)]
        error: Option<String>,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum ChatOp {
    #[serde(rename = "chat.list")]
    List { limit: Option<usize> },
    #[serde(rename = "chat.read")]
    Read { session: String },
    /// This machine's sessions plus whatever is waiting on them, so one client can show the fleet.
    #[serde(rename = "chat.fleet")]
    Fleet { limit: Option<usize> },
    /// Watch this machine's fleet: the caller holds the watch open and is answered with a fresh
    /// [`ChatOp::Fleet`] snapshot on every change the rail draws.
    ///
    /// A `Fleet` request can only see the state at the moment it is sampled, so a client polling it
    /// always lags a change by up to one poll interval — and a change that comes and goes between
    /// two polls is never seen at all. The watch is what makes a transition visible as it happens.
    ///
    /// The answer to the request itself is the **current snapshot**: a watch doubles as the first
    /// poll, so a caller that opens one needs no separate `Fleet` round trip. Every later snapshot
    /// is delivered to `requester` as an unsolicited `chat.response` carrying the *same* `stream_id`
    /// (see [`fleet_watch`]), which is how the caller ties a push to the watch it opened and orders
    /// it against its replies.
    ///
    /// `cursor` is the streaming contract `chat.http` already uses: it names how many snapshots the
    /// caller has already applied, and is what makes a re-opened watch (new request id, same
    /// `stream_id`) resume where the last one stopped instead of replaying. It is echoed back on
    /// every frame; a watch that is not a resume starts at `0` and the first frame carries `0`.
    #[serde(rename = "chat.fleetWatch")]
    FleetWatch {
        /// The stream the requester reads.
        stream_id: String,
        /// Bytes of this stream the requester already has.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<u64>,
        /// Stop this watch and release its task. The requester's client went away, or it is
        /// switching away from this machine; without it the watch would sit until it idled out.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        close: bool,
    },
    /// Answer a permission request that is waiting on the machine that owns it.
    #[serde(rename = "chat.reply")]
    Reply { session: String, request: String, decision: Decision, message: Option<String> },
    /// Credentials and provider definitions the caller supplies for the turns it drives on this
    /// machine.
    ///
    /// Used for those turns only: never written to disk, never merged into this machine's config,
    /// never visible to this machine's own sessions. The machine has to opt in
    /// (`fleet.accept_turn_config`).
    ///
    /// `credentials` replaces the secret for a provider this machine already has. `providers`
    /// defines a provider this machine may not have at all, as a `providers` config section: it is
    /// applied as a turn-local catalog overlay, so a chat driven from another machine resolves the
    /// model the driver chose even when this machine has never heard of that provider. Both are
    /// optional and independent, so an older peer that only knows `credentials` still works.
    #[serde(rename = "chat.turn")]
    TurnConfig {
        session: String,
        #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
        credentials: IndexMap<String, CredentialValue>,
        /// A `providers` section exactly as a config document spells it (each entry a normalised
        /// provider definition: `package`, `settings`, `headers`, `body`, `models`). Absent means
        /// "nothing carried", which is what every driver sent before this field existed.
        ///
        /// A `Value` and not `rally_config::schema::Provider` because that type carries
        /// `serde_json::Value` inside `settings` and therefore has no `Eq`, which this op needs to
        /// stay comparable in tests; the responder decodes each entry through the schema's own
        /// `Decode`, so the wire is the config document and nothing parallel to it.
        #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
        providers: IndexMap<String, Value>,
        /// The model the driver picked. It wins over this machine's session row for this turn
        /// only: a remote chat's model choice is the caller's, not the server's (Phase 54 stops the
        /// choice being persisted here, and this carries it for the turn instead).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<rally_core::turn_config::ModelRef>,
        /// How long the offer stays usable. Absent uses the responder's default.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ttl_secs: Option<u64>,
    },
    /// One HTTP request for the answering machine's own `rally serve`, tunnelled
    /// through the relay. `body` is base64 (binary-safe); `stream` marks an SSE
    /// request (see `crate::http`).
    ///
    /// A streaming request is answered in **chunks**: the requester names a
    /// `stream_id` and sends the `cursor` (bytes it already has), and the
    /// answering machine replies with the bytes after it, `done: false` while
    /// more follows. Every field after `stream` is additive and defaults to the
    /// pre-streaming behaviour, so an older peer parses the frame and simply
    /// gets the old single-batch answer.
    #[serde(rename = "chat.http")]
    Http {
        method: String,
        path: String,
        /// Raw query string (without `?`), empty when absent.
        #[serde(default)]
        query: String,
        #[serde(default)]
        headers: Vec<(String, String)>,
        /// Base64 request body.
        #[serde(default)]
        body: String,
        #[serde(default)]
        stream: bool,
        /// The stream to read, chosen by the requester. Absent: one batched answer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stream_id: Option<String>,
        /// Bytes of this stream the requester already has.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<u64>,
        /// Stop the stream and release its upstream connection. The requester's
        /// client went away; without this the session would linger until it idled out.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        close: bool,
    },
}

/// What a `ChatOp` prints as, with the one secret it can carry removed.
///
/// [`CredentialValue`] derives `Debug` and prints a provider key in plaintext, so deriving `Debug`
/// on `ChatOp` would make the first `tracing::debug!(?op, …)` a customer's API key in the log —
/// which looks harmless in review, because the derive is invisible at the call site. The redaction
/// belongs here and not on `CredentialValue`: that type is shared with the store and the catalog,
/// where a truncated or hashed key is genuinely useful, and this is the type that travels.
///
/// Only the credentials are special-cased. Every other variant is printed the way the derive would,
/// so nothing an operator debugs today changes shape.
impl std::fmt::Debug for ChatOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChatOp::List { limit } => f.debug_struct("List").field("limit", limit).finish(),
            ChatOp::Read { session } => f.debug_struct("Read").field("session", session).finish(),
            ChatOp::Fleet { limit } => f.debug_struct("Fleet").field("limit", limit).finish(),
            ChatOp::FleetWatch { stream_id, cursor, close } => f
                .debug_struct("FleetWatch")
                .field("stream_id", stream_id)
                .field("cursor", cursor)
                .field("close", close)
                .finish(),
            ChatOp::Reply { session, request, decision, message } => f
                .debug_struct("Reply")
                .field("session", session)
                .field("request", request)
                .field("decision", decision)
                .field("message", message)
                .finish(),
            ChatOp::TurnConfig { session, credentials, providers, model, ttl_secs } => f
                .debug_struct("TurnConfig")
                .field("session", session)
                // Provider names only: a prefix, a length or a hash of the key is useless for
                // debugging and two of those leak, so the value itself says nothing at all.
                .field("credentials", &RedactedCredentials(credentials))
                // A definition can hold `settings.apiKey` and arbitrary auth headers, so it is
                // redacted the same way: the provider ids, and nothing from their bodies.
                .field("providers", &RedactedProviders(providers))
                .field("model", model)
                .field("ttl_secs", ttl_secs)
                .finish(),
            ChatOp::Http { method, path, query, headers, body, stream, stream_id, cursor, close } => f
                .debug_struct("Http")
                .field("method", method)
                .field("path", path)
                .field("query", query)
                .field("headers", headers)
                .field("body", body)
                .field("stream", stream)
                .field("stream_id", stream_id)
                .field("cursor", cursor)
                .field("close", close)
                .finish(),
        }
    }
}

/// The credential map as `Debug` may show it: the provider names, and nothing about the values.
struct RedactedCredentials<'a>(&'a IndexMap<String, CredentialValue>);

impl std::fmt::Debug for RedactedCredentials<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut map = f.debug_map();
        for name in self.0.keys() {
            map.entry(name, &Redacted);
        }
        map.finish()
    }
}

struct Redacted;

impl std::fmt::Debug for Redacted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

/// The carried provider definitions as `Debug` may show them: the provider ids, and nothing about
/// what each one holds.
///
/// A definition is a `settings` map that can hold `apiKey`, plus `headers` that can hold an
/// `Authorization`, so printing it the way the derive would is the same leak as printing a
/// credential. The id is what an operator needs to know *which* provider a turn was offered; the
/// rest is a customer's secret with a different shape.
struct RedactedProviders<'a>(&'a IndexMap<String, Value>);

impl std::fmt::Debug for RedactedProviders<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut map = f.debug_map();
        for name in self.0.keys() {
            map.entry(name, &Redacted);
        }
        map.finish()
    }
}

/// What a remote client may do with a pending request. Mirrors `rally_core::permission::Reply`;
/// declared here so the wire type does not drag core (and its provider stack) into this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Once,
    Always,
    Reject,
}

/// One pending permission request, as `Fleet` reports it and as `Reply` checks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub id: String,
    pub session: String,
    pub action: String,
    pub resources: Vec<String>,
    /// The agent that asked, not the session's default: a subagent's request blocks its own row.
    pub agent: Option<String>,
}

/// The live state a responder needs but the database does not hold: the permission registry.
///
/// A trait rather than a `rally_core::App` handle, because this crate is the transport — pulling
/// core in would drag the provider, plugin and tool trees into every Connect client for one
/// mutex. The `rally` binary links both sides already and implements this over its `App`.
/// Sessions need no hook: they come from the same `store::list_sessions` that `List` uses.
pub trait Fleet: Send + Sync {
    /// Every request waiting for a decision, across all sessions.
    fn pending(&self) -> Vec<Pending>;
    /// Forward one decision to the permission layer; `Err` is the message shown to the caller.
    fn reply<'a>(
        &'a self,
        request: &'a str,
        decision: Decision,
        message: Option<String>,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;
    /// Observe this machine's store for `requester`: every session event the app commits, from the
    /// moment of the call.
    ///
    /// This is the seam [`ChatOp::FleetWatch`] is built on. One channel rather than one hook per
    /// transition, because the app already has a single point where session changes happen
    /// (`rally_core::bus::Bus`); [`rail_event`] is the filter that decides which of them the rail
    /// cares about, so an implementation forwards everything and decides nothing.
    ///
    /// `None` means "this app cannot observe its store", and a watch then answers with the current
    /// snapshot and never pushes — the degraded shape of an older peer, so a caller is never left
    /// waiting on a frame that cannot come.
    ///
    /// The requester is named because one `rally serve` answers every device in its account: an
    /// implementation may keep one subscription per device, or ignore it when it serves one.
    fn watch(&self, _requester: &str) -> Option<tokio::sync::broadcast::Receiver<Arc<Envelope>>> {
        None
    }
}


impl ChatFrame {
    pub fn id(&self) -> &str {
        match self {
            ChatFrame::Request { id, .. } | ChatFrame::Response { id, .. } => id,
        }
    }
}

/// Ask `target` (a device id or name) for data and wait for its reply.
///
/// The target must be online — seen by the relay within [`ONLINE_WINDOW_MS`] —
/// and running `rally serve`, which is what answers the request.
pub async fn request(config: &ConnectConfig, target: &str, op: ChatOp, timeout: Duration) -> Result<Value> {
    // A turn config carries a credential, so it must never be routed by a *name*: a name is whatever
    // the registering device chose and is not unique, so two machines called `scraping` (or one
    // hostile device claiming the name) would make the key seal to the wrong public key — while the
    // driver still sees `Ok`, so neither it nor the user ever learns the key went elsewhere. Ids are
    // assigned per registration and are what the relay's device list is keyed by.
    //
    // Every other op keeps accepting a name: they carry no secret, and callers have always addressed
    // them that way.
    let id_only = matches!(&op, ChatOp::TurnConfig { .. });
    // Resolve the recipient and the account group that can address it.
    let grouped = crate::multi::devices_by_account(config).await;
    let (group, recipient) = grouped
        .iter()
        .find_map(|(group, devices)| {
            devices
                .iter()
                .find(|d| d.id == target || (!id_only && d.name == target))
                .map(|d| (group.clone(), d.clone()))
        })
        .with_context(|| {
            if id_only {
                format!("a turn config can only be addressed by device id, not by name: {target}")
            } else {
                format!("device not found: {target}")
            }
        })?;
    let sender = config
        .accounts()
        .into_iter()
        .find(|a| a.account == group)
        .context("account group not found")?;
    let keypair = sender.keypair()?;

    let id = format!("chat-{}-{:08x}", now_ms(), rand::random::<u32>());
    let sealed = keypair.encrypt(&recipient.public_key, &serde_json::to_vec(&ChatFrame::Request { id: id.clone(), op })?)?;
    crate::client::send_frame(
        &config.relay,
        &Frame {
            from: sender.device.id.clone(),
            to: recipient.id.clone(),
            ciphertext: sealed,
            id: String::new(),
            time: 0,
        },
    )
    .await?;

    let deadline = Instant::now() + timeout;
    // Public keys come from the relay's device list, never from `frame.from`: that field is only a
    // claim an attacker can forge. Fetched once, outside the poll loop — the account's device set
    // does not change while a single request is outstanding, and re-fetching it re-ran the whole
    // multi-account fan-out on every ~300 ms tick.
    //
    // A failed fetch fails the whole request instead of retrying or falling back to an empty list:
    // without the relay's keys no frame can be verified, so continuing would poll until the
    // deadline and report "the device is offline", which is the wrong cause. `?` keeps the error
    // `request` already returns, so callers see the real transport failure.
    let devices = crate::multi::all_devices(config)
        .await
        .context("could not fetch the relay's device list to verify the reply")?;
    loop {
        let frames = crate::client::poll_frames_peek(&config.relay, &sender.token, &sender.device.id).await?;

        let mut consumed: Vec<String> = Vec::new();
        let mut reply: Option<Value> = None;
        let mut failure: Option<String> = None;
        for frame in &frames {
            let Some(from) = devices.iter().find(|d| d.id == frame.from && d.id == recipient.id) else {
                continue;
            };
            let Ok(plain) = keypair.decrypt(&from.public_key, &frame.ciphertext) else {
                continue;
            };
            let Ok(ChatFrame::Response { id: rid, ok, data, error }) = serde_json::from_slice::<ChatFrame>(&plain) else {
                continue;
            };
            if rid != id {
                continue;
            }
            consumed.push(frame.id.clone());
            if ok {
                reply = Some(data);
            } else {
                failure = Some(error.unwrap_or_else(|| "the device could not answer the request".into()));
            }
            break;
        }

        // Ack only what we consumed; SyncFrames and other traffic stay for `receive`.
        if let Err(e) = crate::client::ack_frames(&config.relay, &sender.token, &sender.device.id, &consumed).await {
            tracing::debug!(error = %e, "could not ack chat reply");
        }
        if let Some(error) = failure {
            bail!("{error}");
        }
        if let Some(data) = reply {
            return Ok(data);
        }
        if Instant::now() >= deadline {
            bail!(
                "timed out waiting for {target} to answer; make sure the device is online \
                 (seen by the relay within {}s) and running `rally serve` there",
                ONLINE_WINDOW_MS / 1000
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Who is answering: reported in `Fleet` so the client can label the machine header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub id: String,
    pub name: String,
}

/// What this machine accepts from the machines that drive its chats (`fleet` in its own config).
///
/// The default is refusal: taking a peer's credential is an operator decision, and a build that
/// never loaded a config must behave like one that declined.
#[derive(Debug, Clone, Default)]
pub struct TurnPolicy {
    /// `fleet.accept_turn_config`: whether a `chat.turn` request is honoured at all.
    pub accept: bool,
    /// `fleet.trusted_devices`: the only relay device ids allowed to send one. `None` means the
    /// list was never set, so the account's relay group is the trust boundary; `Some([])` means the
    /// operator wrote an empty list and trusts nobody.
    pub trusted: Option<Vec<String>>,
}

impl TurnPolicy {
    /// Whether a frame from `requester` may set turn config here. The reason is what the driver is
    /// told, so it names the setting to change rather than just failing.
    fn admit(&self, requester: Option<&str>) -> std::result::Result<(), String> {
        if !self.accept {
            return Err(
                "this machine does not accept turn config; set \"fleet\": { \"accept_turn_config\": true } \
                 in its config (rally.json) to use a model from the machine driving the chat"
                    .into(),
            );
        }
        let Some(trusted) = &self.trusted else {
            // No list: the relay already proved the sender is a device in this account's group, so
            // sharing an account is the documented trust boundary.
            return Ok(());
        };
        // The frame's `from` is the only identity this layer has; the relay's device list is what
        // proves a public key belongs to it, and the caller resolves that before answering.
        match requester {
            Some(id) if trusted.iter().any(|t| t == id) => Ok(()),
            Some(_) => Err("this machine does not trust the device driving this chat, so it will not take \
                            its credential; add the device id to \"fleet\": { \"trusted_devices\": [...] } \
                            in its config (rally.json)"
                .into()),
            None => Err("this machine cannot tell which device is driving the chat, so it will not take \
                         its credential"
                .into()),
        }
    }
}

/// Turn one operation into a value the responder can seal back, or an error string.
///
/// Never panics on malformed input: every failure becomes `ok: false` with an
/// `error` field so the requester gets a useful message instead of silence.
///
/// `fleet` is `None` on a build that has no live app to answer permissions from; `List` and
/// `Read` still work then, so an old deployment keeps serving the ops it always had.
/// `http` is the answering machine's local `rally serve` bridge; it is required only
/// for [`ChatOp::Http`]. `requester` is the device that asked (the frame's `from`), used
/// to key a stream buffer so two clients never share a cursor.
///
/// A turn config needs a named requester to be checked against `trusted_devices`, so this
/// convenience (which has none) refuses [`ChatOp::TurnConfig`]; [`answer_as`] is the real entry.
pub async fn answer(
    db: &Database,
    fleet: Option<&dyn Fleet>,
    machine: &Machine,
    op: &ChatOp,
    http: Option<&HttpBridge>,
) -> std::result::Result<Value, String> {
    answer_as(db, fleet, machine, op, http, None, &TurnPolicy::default()).await
}

/// [`answer`] with the requesting device named, so a streaming request's buffer
/// is keyed by who asked and two clients can never share a cursor — and so a turn
/// config can be checked against the devices this machine trusts.
pub async fn answer_as(
    db: &Database,
    fleet: Option<&dyn Fleet>,
    machine: &Machine,
    op: &ChatOp,
    http: Option<&HttpBridge>,
    requester: Option<&str>,
    turn: &TurnPolicy,
) -> std::result::Result<Value, String> {
    match op {
        ChatOp::List { limit } => {
            let take = limit.unwrap_or(50).clamp(1, MAX_SESSIONS) as i64;
            let sessions = rally_backend::store::list_sessions(db, &SessionListQuery::default(), Some(take))
                .map_err(|e| format!("listing sessions: {e}"))?;
            serde_json::to_value(sessions).map_err(|e| format!("encoding sessions: {e}"))
        }
        ChatOp::Read { session } => {
            // `store::messages` on an unknown id just returns an empty vec, so
            // check existence explicitly — a typo should not look like a blank chat.
            db.session_get(session)
                .map_err(|e| format!("reading session: {e}"))?
                .ok_or_else(|| format!("session not found: {session}"))?;
            let rows = rally_backend::store::messages(db, session, Some(MAX_MESSAGES), false, None, None)
                .map_err(|e| format!("reading messages: {e}"))?;
            let messages: Vec<Value> = rows.iter().filter_map(|row| row.json()).collect();
            serde_json::to_value(messages).map_err(|e| format!("encoding messages: {e}"))
        }
        ChatOp::Fleet { limit } => {
            let fleet = fleet.ok_or("this machine cannot report its fleet")?;
            // Same bound as `List`, so a fleet refresh cannot ask for more than a session list.
            let take = limit.unwrap_or(DEFAULT_FLEET_LIMIT).clamp(1, MAX_SESSIONS) as i64;
            let sessions = sessions_snapshot(db, fleet, take)?;
            Ok(json!({
                "machine": { "id": machine.id, "name": machine.name },
                "sessions": sessions,
            }))
        }
        ChatOp::FleetWatch { stream_id, cursor, close } => {
            let fleet = fleet.ok_or("this machine cannot report its fleet")?;
            // A driver that cannot be named still gets the snapshot below, but nothing is held
            // open for it — a watch needs an address to push to.
            let owner = requester.unwrap_or("");
            // A close names the stream and nothing else: the driver is done with it, so the task
            // holding it and the traffic it would push both stop now.
            if *close {
                crate::fleet_watch::close(owner, stream_id);
                return Ok(json!({ "ok": true, "stream": stream_id }));
            }
            // The snapshot is read here so the reply is a correct `chat.fleet` answer even when
            // nothing else can be done. The pushes are started by the transport, not here: it is
            // the layer that holds this machine's identity, keypair and the way to send a frame,
            // and a reply must be on the wire before the first push arrives.
            let take = DEFAULT_FLEET_LIMIT as i64;
            let sessions = sessions_snapshot(db, fleet, take)?;
            // `cursor` is `chat.http`'s streaming contract: how much of this stream the requester
            // already has. Nothing is replayed, so a re-opened watch continues the numbering and a
            // client can tell its frames from those of the watch it replaced. The reply *is* the
            // frame at `cursor`; the first push is `cursor + 1`.
            let from = cursor.unwrap_or(0);
            Ok(json!({
                "machine": { "id": machine.id, "name": machine.name },
                "stream": stream_id,
                "cursor": from,
                "sessions": sessions,
            }))
        }
        ChatOp::Reply { session, request, decision, message } => {
            let fleet = fleet.ok_or("this machine cannot answer permission requests")?;
            // Mirror `session_permission_reply`: the request must exist *and* belong to the
            // session the caller named. Without this a client could answer any request on the
            // machine just by guessing its id.
            let owned = fleet.pending().into_iter().any(|p| p.id == *request && p.session == *session);
            if !owned {
                return Err("permission not found".into());
            }
            fleet.reply(request, *decision, message.clone()).await?;
            Ok(json!({ "ok": true }))
        }
        ChatOp::TurnConfig { session, credentials, providers, model, ttl_secs } => {
            turn.admit(requester)?;
            // An unknown session is a typo or a stale chat id, exactly as for `Read`: answer it the
            // same way, rather than accepting a credential for a session that can never run a turn.
            db.session_get(session)
                .map_err(|e| format!("reading session: {e}"))?
                .ok_or_else(|| format!("session not found: {session}"))?;
            // Nothing to apply is a no-op, not a request to clear: this op only ever adds, and
            // clearing would be a different decision with nothing to say about it. A model with no
            // credential and no definition is a real offer — a provider this machine already holds
            // still needs the caller's pick of model, because Phase 54 keeps that pick on the
            // caller's side rather than in this machine's session row.
            if credentials.is_empty() && providers.is_empty() && model.is_none() {
                return Ok(json!({ "session": session, "expires_in": 0 }));
            }
            // Every definition is checked before any of them is stored: a driver told *which*
            // provider cannot travel can fix its config, while a silently dropped one becomes a
            // `ProviderNotFound` several steps later with nothing pointing at the cause. The check
            // lives in core next to the store, so the wire does not have to know the rules.
            let definitions = rally_core::turn_config::decode_definitions(providers)?;
            // The responder owns the ceiling, not the requester. The credential is supposed to wait
            // "for exactly one turn", so a peer may ask for a shorter window than the default but
            // never a longer one; an unbounded ttl would also make `now + ttl` panic in
            // `turn_config::install` and take the caller down with it. Clamping is silent because
            // refusing a generous ttl would turn a best-effort optimisation into a failed prompt.
            let ttl = ttl_secs
                .map(Duration::from_secs)
                .unwrap_or(rally_core::turn_config::DEFAULT_TTL)
                .min(rally_core::turn_config::DEFAULT_TTL);
            rally_core::turn_config::install(session, credentials.clone(), definitions, model.clone(), ttl);
            Ok(json!({ "session": session, "expires_in": ttl.as_secs() }))
        }
        ChatOp::Http { method, path, query, headers, body, stream, stream_id, cursor, close } => {
            let bridge = http.ok_or("this machine has no local HTTP bridge")?;
            // The requester is the device that asked; a stream buffer is keyed by
            // it so two clients never share a cursor. `respond` supplies the live
            // sender id; `answer` on its own has no requester (a test or a one-shot
            // read), so the stream id alone addresses it.
            let requester = requester.unwrap_or("");
            if let Some(stream_id) = stream_id {
                if *close {
                    crate::http::close_stream(requester, stream_id);
                    return Ok(json!({ "ok": true }));
                }
                let bytes = B64.decode(body).map_err(|e| format!("bad request body: {e}"))?;
                let reply = crate::http::answer_stream(
                    bridge, requester, stream_id, method, path, query, headers, &bytes, *cursor,
                )
                .await?;
                return serde_json::to_value(reply).map_err(|e| format!("encoding http reply: {e}"));
            }
            // No stream id: an older requester, or a plain request. Keep the old
            // single-batch behaviour byte for byte.
            let bytes = B64.decode(body).map_err(|e| format!("bad request body: {e}"))?;
            let reply: HttpReply = forward_local(bridge, method, path, query, headers, &bytes, *stream).await?;
            serde_json::to_value(reply).map_err(|e| format!("encoding http reply: {e}"))
        }
    }
}

/// The sessions array of a fleet snapshot: this machine's chats, each with what waits on it.
///
/// Shared by [`ChatOp::Fleet`] and [`ChatOp::FleetWatch`] — the watch answers with the same shape a
/// poll does, so a client merges a pushed snapshot through the code it already has and the two can
/// never drift into disagreeing about what a chat is.
pub(crate) fn sessions_snapshot(db: &Database, fleet: &dyn Fleet, take: i64) -> std::result::Result<Vec<Value>, String> {
    // The rail lists chats, and a chat is a root session: a subagent's session belongs to
    // its parent's transcript, not to the machine's list. Filtering here — in the query,
    // not after the fact — matters because the limit is applied to the rows: with 47 of
    // the newest 50 being children, a post-filter would return three roots out of a
    // machine that has hundreds.
    let query = SessionListQuery { parent_id: Some(ParentFilter::Root), ..Default::default() };
    let rows = rally_backend::store::list_sessions(db, &query, Some(take))
        .map_err(|e| format!("listing sessions: {e}"))?;
    // One snapshot for every session, so two sessions can never disagree about a request.
    let pending = fleet.pending();
    let sessions: Vec<Value> = rows
        .iter()
        .map(|s| {
            let waiting: Vec<Value> = pending
                .iter()
                .filter(|p| p.session == s.id)
                .map(|p| {
                    json!({
                        "id": p.id,
                        "action": p.action,
                        "resources": p.resources,
                        "agent": p.agent,
                    })
                })
                .collect();
            json!({
                "id": s.id,
                "parentID": s.parent_id,
                "title": s.title,
                "model": s.model.as_ref().map(|m| json!({ "providerID": m.provider_id, "id": m.id })),
                "cost": s.cost,
                "tokens": {
                    "input": s.tokens.input,
                    "output": s.tokens.output,
                    "reasoning": s.tokens.reasoning,
                    "cache": { "read": s.tokens.cache.read, "write": s.tokens.cache.write },
                },
                "time": {
                    "created": s.time.created,
                    "updated": s.time.updated,
                    // Absent means "never ran" / "never finished"; 0 keeps the field a
                    // number so a client can compare it without null checks.
                    "busy": s.time.busy.unwrap_or(0),
                    "idle": s.time.idle.unwrap_or(0),
                    // When the user last read this chat. Without it a client can only see
                    // that a turn finished, never whether it was read — and a remote chat
                    // would stay "unread" forever. 0 means "never viewed", the same
                    // number-not-null convention as `idle`.
                    "viewed": s.time.viewed.unwrap_or(0),
                },
                "outcome": s.outcome,
                "directory": s.location.directory,
                // Never omitted: a client must tell "nothing waits" from "old peer".
                "pending": waiting,
            })
        })
        .collect();
    Ok(sessions)
}

fn response(id: String, result: std::result::Result<Value, String>) -> ChatFrame {
    match result {
        Ok(data) => ChatFrame::Response { id, ok: true, data, error: None },
        Err(error) => ChatFrame::Response { id, ok: false, data: Value::Null, error: Some(error) },
    }
}

/// Whether a committed session event changes anything the fleet rail draws.
///
/// A watch re-sends a whole snapshot on every event it accepts, so this is the filter that keeps
/// the rail cheap and quiet: a turn streams thousands of text, reasoning and tool-input deltas, and
/// none of them moves a row, a dot or a spinner. The events kept here are exactly the ones the
/// snapshot's fields are made of — `time.busy`/`time.idle` (a turn starting or ending),
/// `pending` (a permission queued or gone), `time.viewed` (a chat marked read `unread`), and a
/// session appearing, being retired, renamed, or arriving with different roots (created, deleted,
/// archived, unarchived, forked, moved — a move changes `directory`, and a fork creates a root).
///
/// Matching on the envelope's `kind` rather than on a decoded [`SessionEvent`]: the bus is a
/// [`Envelope`] channel for every event, ephemeral ones included, and a kind that is not in this
/// list is one this filter has decided to ignore. A kind the app adds later is ignored too, which
/// is the safe direction — an unhandled event costs a missed push that the fallback poll covers,
/// while guessing wrong costs the rail a wake-up per token.
///
/// `session.usage.updated` is deliberately absent: the snapshot carries cost and tokens, but no
/// row, dot or spinner depends on them, and `StepEnded` already brought the turn's real end.
pub fn rail_event(kind: &str) -> bool {
    matches!(
        kind,
        "session.execution.started"
            | "session.execution.succeeded"
            | "session.execution.failed"
            | "session.execution.interrupted"
            // A permission is queued and answered outside the event log (it is live state in the
            // permission registry), so `chat.fleetWatch` is told directly instead (`fleet_watch::note`).
            | "session.viewed"
            | "session.created"
            | "session.deleted"
            | "session.archived"
            | "session.unarchived"
            | "session.renamed"
            | "session.forked"
            | "session.moved"
    )
}

/// Answer a decrypted request and seal the response back to its sender.
///
/// `devices` is the relay's device list: the requester's public key is looked up
/// there by id, exactly like [`crate::receive`] does for incoming transfers.
/// Async because a `Reply` reaches the permission layer, whose `reply` awaits the
/// re-evaluation of the other requests an "always" answer allows.
/// Seal an answer to the requester.
///
/// `local_device` is this machine (the frame's `from`); `requester` is the device that asked, and
/// is where the reply must go. Conflating the two addresses the answer back to this machine: the
/// requester then waits out its timeout and the rail reports `too old`.
///
/// `turn` is this machine's own `fleet` config: a request here always comes from another device,
/// so this is where the operator's answer to "may a driver supply its own credential" is applied.
pub async fn respond(
    db: &Database,
    fleet: Option<&dyn Fleet>,
    machine: &Machine,
    request: &ChatFrame,
    local_device: &str,
    requester: &str,
    keypair: &Keypair,
    devices: &[Device],
    http: Option<&HttpBridge>,
    turn: &TurnPolicy,
) -> Option<Frame> {
    let ChatFrame::Request { id, op } = request else {
        return None;
    };
    let recipient = devices.iter().find(|d| d.id == requester)?;
    let frame = response(id.clone(), answer_as(db, fleet, machine, op, http, Some(requester), turn).await);
    let plain = serde_json::to_vec(&frame).ok()?;
    let ciphertext = keypair.encrypt(&recipient.public_key, &plain).ok()?;
    Some(Frame { from: local_device.to_string(), to: recipient.id.clone(), ciphertext, id: String::new(), time: 0 })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use serde_json::json;

    fn machine() -> Machine {
        Machine { id: "dev_bob".into(), name: "scraping".into() }
    }

    /// Records what reached the permission layer, and reports a fixed set of pending requests.
    #[derive(Default)]
    struct StubFleet {
        pending: Vec<Pending>,
        replied: Mutex<Vec<(String, Decision, Option<String>)>>,
        fail: Option<String>,
    }

    impl Fleet for StubFleet {
        fn pending(&self) -> Vec<Pending> {
            self.pending.clone()
        }

        fn reply<'a>(
            &'a self,
            request: &'a str,
            decision: Decision,
            message: Option<String>,
        ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
            if let Some(fail) = &self.fail {
                let fail = fail.clone();
                return Box::pin(async move { Err(fail) });
            }
            self.replied.lock().unwrap().push((request.to_string(), decision, message));
            Box::pin(async { Ok(()) })
        }
    }

    /// One session row, enough for `list_sessions` to decode a `SessionInfo`. The project row is
    /// seeded once because `session_v2.project_id` is a foreign key.
    fn seed_session(db: &Database, id: &str, title: &str, updated: i64) {
        seed_session_with_parent(db, id, title, updated, None);
    }

    fn seed_session_with_parent(db: &Database, id: &str, title: &str, updated: i64, parent: Option<&str>) {
        db.with(|c| {
            c.execute(
                "INSERT INTO project (id, worktree, time_created, time_updated, sandboxes) \
                 VALUES ('prj_1', '/srv/app', 0, 0, '[]') ON CONFLICT DO NOTHING",
                (),
            )?;
            c.execute(
                "INSERT INTO session_v2 (id, project_id, slug, directory, title, version, time_created, time_updated, parent_id) \
                 VALUES (?1, 'prj_1', 'slug', '/srv/app', ?2, '2.3.0', ?3, ?3, ?4)",
                (id, title, updated, parent),
            )?;
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn frames_round_trip_with_kind_and_op_tags() {
        let request = ChatFrame::Request {
            id: "chat-1".into(),
            op: ChatOp::List { limit: Some(7) },
        };
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(json["kind"], "chat.request");
        // `ChatOp` is itself internally tagged, so the nested object carries the `op` tag.
        assert_eq!(json["op"]["op"], "chat.list");
        assert_eq!(json["op"]["limit"], 7);
        assert_eq!(serde_json::from_value::<ChatFrame>(json).unwrap(), request);
        assert_eq!(request.id(), "chat-1");

        let read = ChatFrame::Request {
            id: "chat-2".into(),
            op: ChatOp::Read { session: "ses_1".into() },
        };
        let value = serde_json::to_value(&read).unwrap();
        assert_eq!(value["op"]["op"], "chat.read");
        assert_eq!(value["op"]["session"], "ses_1");
        assert_eq!(serde_json::from_value::<ChatFrame>(value).unwrap(), read);

        let response = response("chat-1".into(), Ok(json!({"ok": true})));
        let value = serde_json::to_value(&response).unwrap();
        assert_eq!(value["kind"], "chat.response");
        assert_eq!(serde_json::from_value::<ChatFrame>(value).unwrap(), response);
    }

    #[test]
    fn fleet_and_reply_use_the_frozen_tags_and_snake_case_decisions() {
        let fleet = ChatFrame::Request { id: "c".into(), op: ChatOp::Fleet { limit: None } };
        let value = serde_json::to_value(&fleet).unwrap();
        assert_eq!(value["op"]["op"], "chat.fleet");
        assert_eq!(serde_json::from_value::<ChatFrame>(value).unwrap(), fleet);

        let reply = ChatFrame::Request {
            id: "c".into(),
            op: ChatOp::Reply {
                session: "ses_1".into(),
                request: "per_1".into(),
                decision: Decision::Always,
                message: None,
            },
        };
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(value["op"]["op"], "chat.reply");
        // The contract fixes the wire spelling: snake_case, not the core enum's lowercase.
        assert_eq!(value["op"]["decision"], "always");
        assert_eq!(value["op"]["request"], "per_1");
        assert_eq!(serde_json::from_value::<ChatFrame>(value).unwrap(), reply);
        assert_eq!(serde_json::to_value(Decision::Once).unwrap(), json!("once"));
        assert_eq!(serde_json::to_value(Decision::Reject).unwrap(), json!("reject"));
    }

    #[tokio::test]
    async fn unknown_session_returns_an_error_response() {
        let db = Database::memory().unwrap();
        let result = answer(&db, None, &machine(), &ChatOp::Read { session: "ses_missing".into() }, None).await;
        assert!(result.is_err(), "unknown session must not look like an empty chat");
        let response = response("chat-9".into(), result);
        let ChatFrame::Response { id, ok, error, .. } = response else {
            panic!("expected a response");
        };
        assert_eq!(id, "chat-9");
        assert!(!ok);
        assert!(error.unwrap().contains("session not found"));
    }

    #[tokio::test]
    async fn listing_sessions_on_an_empty_db_is_ok() {
        let db = Database::memory().unwrap();
        let value = answer(&db, None, &machine(), &ChatOp::List { limit: None }, None).await.unwrap();
        assert_eq!(value, json!([]));
    }

    #[tokio::test]
    async fn a_reply_is_addressed_to_the_requester_not_to_this_machine() {
        // Regression: `respond` sealed the answer with the responder's own id as both `from` and
        // `to`, so the reply landed in the responder's queue. The requester waited out its timeout
        // and the rail reported "too old (no fleet answer)".
        let db = Database::memory().unwrap();
        let local = Keypair::generate();
        let asker = Keypair::generate();
        let device = |id: &str, name: &str, key: &Keypair| Device {
            id: id.into(),
            name: name.into(),
            public_key: key.public_b64(),
            harnesses: vec![],
            last_seen: 0,
        };
        let devices = vec![device("dev_bob", "scraping", &local), device("dev_alice", "laptop", &asker)];
        let request = ChatFrame::Request { id: "chat-1".into(), op: ChatOp::List { limit: None } };

        let reply = respond(&db, None, &machine(), &request, "dev_bob", "dev_alice", &local, &devices, None, &TurnPolicy::default()).await.unwrap();

        assert_eq!(reply.from, "dev_bob");
        assert_eq!(reply.to, "dev_alice", "the answer must go back to the machine that asked");
        // And the asker can read it: sealed with the responder's key, opened with its public key.
        let plain = asker.decrypt(&local.public_b64(), &reply.ciphertext).unwrap();
        let ChatFrame::Response { id, ok, .. } = serde_json::from_slice::<ChatFrame>(&plain).unwrap() else {
            panic!("expected a response");
        };
        assert_eq!(id, "chat-1");
        assert!(ok);
    }

    #[tokio::test]
    async fn fleet_reports_the_machine_identity_and_sessions_with_no_pending() {
        let db = Database::memory().unwrap();
        seed_session(&db, "ses_1", "Fix the parser", 20);
        seed_session(&db, "ses_2", "Older", 10);
        let fleet = StubFleet::default();

        let value = answer(&db, Some(&fleet), &machine(), &ChatOp::Fleet { limit: None }, None).await.unwrap();

        assert_eq!(value["machine"], json!({ "id": "dev_bob", "name": "scraping" }));
        let sessions = value["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 2);
        // Newest first, like `List`.
        assert_eq!(sessions[0]["id"], "ses_1");
        assert_eq!(sessions[1]["id"], "ses_2");
        for session in sessions {
            // Never omitted, so a client can tell "nothing waits" from an old peer.
            assert_eq!(session["pending"], json!([]));
        }
        assert_eq!(sessions[0]["directory"], "/srv/app");
        assert_eq!(sessions[0]["title"], "Fix the parser");
        assert_eq!(sessions[0]["time"]["updated"], 20);
    }

    #[tokio::test]
    async fn fleet_lists_only_root_sessions_and_the_limit_does_not_eat_them() {
        let db = Database::memory().unwrap();
        // One root, then four children that are all *newer*. Applying the limit to the unfiltered
        // rows would spend the whole budget on children and report a machine with a chat as empty.
        seed_session(&db, "ses_root", "The real chat", 10);
        for (i, id) in ["ses_c1", "ses_c2", "ses_c3", "ses_c4"].iter().enumerate() {
            seed_session_with_parent(&db, id, "Subagent child", 20 + i as i64, Some("ses_root"));
        }
        let fleet = StubFleet::default();

        let value = answer(&db, Some(&fleet), &machine(), &ChatOp::Fleet { limit: Some(2) }, None).await.unwrap();

        let sessions = value["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 1, "children are not chats: {sessions:?}");
        assert_eq!(sessions[0]["id"], "ses_root");
        assert_eq!(sessions[0]["parentID"], json!(null));
    }

    #[tokio::test]
    async fn fleet_carries_the_pending_permission_of_its_session() {
        let db = Database::memory().unwrap();
        seed_session(&db, "ses_1", "Fix the parser", 20);
        seed_session(&db, "ses_2", "Other", 10);
        let fleet = StubFleet {
            pending: vec![Pending {
                id: "per_1".into(),
                session: "ses_1".into(),
                action: "bash".into(),
                resources: vec!["rm -rf build".into()],
                agent: Some("build".into()),
            }],
            ..Default::default()
        };

        let value = answer(&db, Some(&fleet), &machine(), &ChatOp::Fleet { limit: None }, None).await.unwrap();
        let sessions = value["sessions"].as_array().unwrap();
        let first = sessions.iter().find(|s| s["id"] == "ses_1").unwrap();
        assert_eq!(
            first["pending"],
            json!([{ "id": "per_1", "action": "bash", "resources": ["rm -rf build"], "agent": "build" }])
        );
        // A request only shows on the session that owns it.
        let second = sessions.iter().find(|s| s["id"] == "ses_2").unwrap();
        assert_eq!(second["pending"], json!([]));
    }

    #[tokio::test]
    async fn fleet_respects_the_limit() {
        let db = Database::memory().unwrap();
        seed_session(&db, "ses_1", "a", 30);
        seed_session(&db, "ses_2", "b", 20);
        seed_session(&db, "ses_3", "c", 10);
        let fleet = StubFleet::default();

        let value = answer(&db, Some(&fleet), &machine(), &ChatOp::Fleet { limit: Some(2) }, None).await.unwrap();
        let ids: Vec<&str> = value["sessions"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["ses_1", "ses_2"]);
    }

    #[tokio::test]
    async fn fleet_without_a_live_app_answers_with_an_error_string() {
        let db = Database::memory().unwrap();
        // `List` still works with no registry, so an old deployment keeps its original ops.
        assert!(answer(&db, None, &machine(), &ChatOp::List { limit: None }, None).await.is_ok());
        let err = answer(&db, None, &machine(), &ChatOp::Fleet { limit: None }, None).await.unwrap_err();
        assert!(err.contains("cannot report its fleet"), "{err}");
    }

    #[tokio::test]
    async fn reply_with_an_unknown_request_is_not_found() {
        let db = Database::memory().unwrap();
        let fleet = StubFleet::default();
        let err = answer(
            &db,
            Some(&fleet),
            &machine(),
            &ChatOp::Reply {
                session: "ses_1".into(),
                request: "per_missing".into(),
                decision: Decision::Once,
                message: None,
            },
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(err, "permission not found");
        assert!(fleet.replied.lock().unwrap().is_empty(), "nothing may reach the permission layer");
    }

    #[tokio::test]
    async fn reply_for_another_sessions_request_is_refused() {
        let db = Database::memory().unwrap();
        let fleet = StubFleet {
            pending: vec![Pending {
                id: "per_1".into(),
                session: "ses_owner".into(),
                action: "bash".into(),
                resources: vec!["ls".into()],
                agent: None,
            }],
            ..Default::default()
        };
        // The id exists, but not on the session the caller claims: never trust `session`.
        let err = answer(
            &db,
            Some(&fleet),
            &machine(),
            &ChatOp::Reply {
                session: "ses_attacker".into(),
                request: "per_1".into(),
                decision: Decision::Reject,
                message: None,
            },
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(err, "permission not found");
        assert!(fleet.replied.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn reply_reaches_the_permission_layer_with_its_decision() {
        let db = Database::memory().unwrap();
        let fleet = StubFleet {
            pending: vec![Pending {
                id: "per_1".into(),
                session: "ses_1".into(),
                action: "bash".into(),
                resources: vec!["ls".into()],
                agent: None,
            }],
            ..Default::default()
        };
        let value = answer(
            &db,
            Some(&fleet),
            &machine(),
            &ChatOp::Reply {
                session: "ses_1".into(),
                request: "per_1".into(),
                decision: Decision::Always,
                message: Some("go ahead".into()),
            },
            None,
        )
        .await
        .unwrap();
        assert_eq!(value, json!({ "ok": true }));
        let replied = fleet.replied.lock().unwrap();
        assert_eq!(replied.as_slice(), [("per_1".to_string(), Decision::Always, Some("go ahead".into()))]);
    }

    #[tokio::test]
    async fn reply_surfaces_the_permission_layers_error() {
        let db = Database::memory().unwrap();
        let fleet = StubFleet {
            pending: vec![Pending {
                id: "per_1".into(),
                session: "ses_1".into(),
                action: "bash".into(),
                resources: vec!["ls".into()],
                agent: None,
            }],
            // Answered between the ownership check and the forward: the layer says so.
            fail: Some("permission not found".into()),
            ..Default::default()
        };
        let err = answer(
            &db,
            Some(&fleet),
            &machine(),
            &ChatOp::Reply {
                session: "ses_1".into(),
                request: "per_1".into(),
                decision: Decision::Once,
                message: None,
            },
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(err, "permission not found");
    }

    /// A stubbed responder is enough to exercise real keypairs, real relay
    /// frames and the correlation id — no full agent database on this side.
    #[cfg(feature = "relay")]
    #[tokio::test]
    async fn request_and_stubbed_responder_exchange_encrypted_frames() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(axum::serve(listener, crate::relay::router(crate::relay::state())).into_future());

        let alice_key = Keypair::generate();
        let bob_key = Keypair::generate();
        let config = |name: &str, key: &Keypair, account: &str| {
            let device = Device {
                id: format!("{name}-device"),
                name: name.into(),
                public_key: key.public_b64(),
                harnesses: vec![],
                last_seen: 0,
            };
            let secret = key.secret_b64();
            let relay = url.clone();
            let account = account.to_string();
            async move {
                let token = crate::client::register(&relay, &account, device.clone()).await.unwrap();
                ConnectConfig { relay, account, device, secret, token, extra: vec![] }
            }
        };
        let alice = config("alice", &alice_key, "gh:1").await;
        let bob = config("bob", &bob_key, "gh:1").await;

        let stub = {
            let relay = url.clone();
            let bob = bob.clone();
            let bob_key = bob_key.clone();
            let alice_public = alice_key.public_b64();
            tokio::spawn(async move {
                for _ in 0..200 {
                    let frames = crate::client::poll_frames(&relay, &bob.token, &bob.device.id).await.unwrap_or_default();
                    for frame in frames {
                        let Ok(plain) = bob_key.decrypt(&alice_public, &frame.ciphertext) else { continue };
                        let Ok(ChatFrame::Request { id, op }) = serde_json::from_slice::<ChatFrame>(&plain) else {
                            continue;
                        };
                        let reply = match op {
                            ChatOp::List { .. } => response(id, Ok(json!([{"id": "ses_1"}]))),
                            ChatOp::Read { session } => response(id, Err(format!("session not found: {session}"))),
                            // The frozen wire has more ops than this stub answers; anything else
                            // must not stall the requester.
                            _ => response(id, Err("unsupported".into())),
                        };
                        let ct = bob_key
                            .encrypt(&alice_public, &serde_json::to_vec(&reply).unwrap())
                            .unwrap();
                        crate::client::send_frame(
                            &relay,
                            &Frame {
                                from: bob.device.id.clone(),
                                to: "alice-device".into(),
                                ciphertext: ct,
                                id: String::new(),
                                time: 0,
                            },
                        )
                        .await
                        .unwrap();
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
        };

        let data = request(&alice, "bob", ChatOp::List { limit: Some(3) }, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(data, json!([{"id": "ses_1"}]));

        // The error path is correlated too: this must not pick up the earlier reply.
        let err = request(
            &alice,
            "bob-device",
            ChatOp::Read { session: "ses_missing".into() },
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("session not found"), "{err}");

        stub.abort();
        server.abort();
    }

    // ---- `chat.turn` -------------------------------------------------------

    fn key_credential(secret: &str) -> CredentialValue {
        CredentialValue::Key { key: secret.into(), metadata: None }
    }

    fn turn_op(session: &str, secret: &str) -> ChatOp {
        turn_op_with_ttl(session, secret, None)
    }

    fn turn_op_with_ttl(session: &str, secret: &str, ttl_secs: Option<u64>) -> ChatOp {
        let mut credentials = IndexMap::new();
        credentials.insert("hms1".to_string(), key_credential(secret));
        ChatOp::TurnConfig { session: session.to_string(), credentials, providers: IndexMap::new(), model: None, ttl_secs }
    }

    /// One carried provider definition, in the config document's own shape.
    fn carried(id: &str, base_url: &str) -> Value {
        json!({
            "name": "Carried",
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": { "baseURL": base_url },
            "models": { "m1": { "name": "Carried One" } }
        })
    }

    fn turn_op_with_providers(session: &str, providers: Vec<(&str, Value)>) -> ChatOp {
        ChatOp::TurnConfig {
            session: session.to_string(),
            credentials: IndexMap::new(),
            providers: providers.into_iter().map(|(id, p)| (id.to_string(), p)).collect(),
            model: None,
            ttl_secs: None,
        }
    }

    fn accepting() -> TurnPolicy {
        TurnPolicy { accept: true, trusted: None }
    }

    #[test]
    fn turn_config_has_a_frozen_wire_shape() {
        let request = ChatFrame::Request { id: "c".into(), op: turn_op("ses_1", "sk-wire") };
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(value["op"]["op"], "chat.turn");
        assert_eq!(value["op"]["session"], "ses_1");
        // The credential is `CredentialValue` verbatim, not a parallel type: one shape for the
        // store, the wire and the catalog, so a change there cannot drift here.
        assert_eq!(value["op"]["credentials"]["hms1"], json!({ "type": "key", "key": "sk-wire" }));
        assert_eq!(serde_json::from_value::<ChatFrame>(value).unwrap(), request);

        // An empty map and an absent ttl are both omitted, so a caller with nothing to say sends
        // the smallest frame rather than `{ "credentials": {}, "ttl_secs": null }`. `providers` is
        // additive: absent means an A1-only driver, and that frame stays byte-for-byte what it was.
        let bare = ChatOp::TurnConfig {
            session: "ses_1".into(),
            credentials: IndexMap::new(),
            providers: IndexMap::new(),
            model: None,
            ttl_secs: None,
        };
        let value = serde_json::to_value(&bare).unwrap();
        assert_eq!(value, json!({ "op": "chat.turn", "session": "ses_1" }));
    }

    #[test]
    fn a_carried_provider_has_a_frozen_wire_shape() {
        let op = turn_op_with_providers("ses_1", vec![("cantrust", carried("cantrust", "https://api.cantrustai.xyz/v1"))]);
        let value = serde_json::to_value(&op).unwrap();

        // A definition is the config document's own shape, not a parallel wire type: what a driver
        // holds in `rally.json` is what travels.
        assert_eq!(value["op"], "chat.turn");
        assert_eq!(value["providers"]["cantrust"]["package"], "@opencode/ai/providers/openai-compatible");
        assert_eq!(value["providers"]["cantrust"]["settings"]["baseURL"], "https://api.cantrustai.xyz/v1");
        assert_eq!(value["providers"]["cantrust"]["models"]["m1"]["name"], "Carried One");
        // And an absent `credentials` map stays absent rather than `{}`.
        assert!(value.get("credentials").is_none(), "{value}");
        assert_eq!(serde_json::from_value::<ChatOp>(value).unwrap(), op);
    }

    /// A model with no credential and no definition is a real offer, not an empty one: the peer may
    /// already hold the provider and still need the caller's pick, because Phase 54 keeps a remote
    /// chat's model choice on the caller's side instead of in this machine's session row.
    #[tokio::test]
    async fn a_model_alone_is_accepted_and_waiting() {
        let session = "ses_turn_model_only";
        let db = Database::memory().unwrap();
        seed_session(&db, session, "Remote chat", 10);

        let op = ChatOp::TurnConfig {
            session: session.into(),
            credentials: IndexMap::new(),
            providers: IndexMap::new(),
            model: Some(rally_core::turn_config::ModelRef {
                id: "deepseek".into(),
                provider_id: "cantrust".into(),
                variant: None,
            }),
            ttl_secs: None,
        };
        let value = answer_as(&db, None, &machine(), &op, None, Some("dev_alice"), &accepting()).await.unwrap();

        assert_eq!(value["session"], session);
        assert!(value["expires_in"].as_u64().unwrap() > 0, "a model-only offer is not the no-op answer");
        let taken = rally_core::turn_config::take(session).expect("the offer is there");
        assert_eq!(taken.model.map(|m| format!("{}/{}", m.provider_id, m.id)).as_deref(), Some("cantrust/deepseek"));
        assert!(taken.credentials.is_empty(), "and it carries no credential it was not given");
    }

    #[test]
    fn a_carried_model_has_a_frozen_wire_shape() {
        let op = ChatOp::TurnConfig {
            session: "ses_1".into(),
            credentials: IndexMap::new(),
            providers: IndexMap::new(),
            model: Some(rally_core::turn_config::ModelRef {
                id: "deepseek".into(),
                provider_id: "cantrust".into(),
                variant: Some("high".into()),
            }),
            ttl_secs: None,
        };
        let value = serde_json::to_value(&op).unwrap();
        // The same `ModelRef` the HTTP API and the session row use, `providerID` and all: one shape
        // end to end, so a change there cannot drift here.
        assert_eq!(value["model"], json!({ "id": "deepseek", "providerID": "cantrust", "variant": "high" }));
        assert_eq!(serde_json::from_value::<ChatOp>(value).unwrap(), op);

        // An absent model stays absent, so an A1/A2-only driver's frame is byte-for-byte unchanged.
        let value = serde_json::to_value(turn_op("ses_1", "sk-wire")).unwrap();
        assert!(value.get("model").is_none(), "{value}");
    }

    #[tokio::test]
    async fn an_accepted_turn_config_is_waiting_for_the_next_turn() {
        // Every test here uses its own session id: the store is process-global (it has to be, it is
        // reached from model resolution), so a shared id would let one test see another's offer.
        let session = "ses_turn_accepted";
        let db = Database::memory().unwrap();
        seed_session(&db, session, "Remote chat", 10);

        let value = answer_as(&db, None, &machine(), &turn_op(session, "sk-accepted"), None, Some("dev_alice"), &accepting())
            .await
            .unwrap();

        assert_eq!(value["session"], session);
        let ttl = value["expires_in"].as_u64().unwrap();
        assert!(ttl > 0 && ttl <= rally_core::turn_config::DEFAULT_TTL.as_secs());
        assert!(rally_core::turn_config::pending(session), "the turn that follows must find the credential");
        let taken = rally_core::turn_config::take(session).expect("and it is there");
        assert!(matches!(taken.credentials.get("hms1"), Some(CredentialValue::Key { key, .. }) if key == "sk-accepted"));
    }

    #[test]
    fn debug_output_of_a_turn_config_never_shows_the_secret() {
        let op = turn_op("ses_1", "sk-must-not-be-printed");

        let printed = format!("{op:?}");

        assert!(!printed.contains("sk-must-not-be-printed"), "the secret reached a Debug print: {printed}");
        // Useful for debugging, though: the shape, the session and the provider name are all there.
        assert!(printed.contains("TurnConfig"), "{printed}");
        assert!(printed.contains("ses_1"), "{printed}");
        assert!(printed.contains("hms1"), "{printed}");
        assert!(printed.contains("<redacted>"), "{printed}");
    }

    #[test]
    fn debug_output_of_a_carried_definition_never_shows_its_secrets() {
        // A definition is a second way a secret can arrive: `settings.apiKey` and arbitrary auth
        // headers. Printing it the way the derive would is the same leak as printing a credential.
        let mut provider = carried("cantrust", "https://api.cantrustai.xyz/v1");
        provider["settings"]["apiKey"] = json!("sk-definition-must-not-print");
        provider["headers"] = json!({ "authorization": "Bearer sk-header-must-not-print" });
        let op = turn_op_with_providers("ses_1", vec![("cantrust", provider)]);

        let printed = format!("{op:?}");

        assert!(!printed.contains("sk-definition-must-not-print"), "the definition's key reached a Debug print: {printed}");
        assert!(!printed.contains("sk-header-must-not-print"), "a header secret reached a Debug print: {printed}");
        // The id is what an operator needs to know which provider was offered; nothing else is.
        assert!(printed.contains("cantrust"), "{printed}");
        assert!(printed.contains("<redacted>"), "{printed}");
    }

    #[tokio::test]
    async fn a_carried_definition_is_waiting_for_the_next_turn() {
        let session = "ses_turn_definition";
        let db = Database::memory().unwrap();
        seed_session(&db, session, "Remote chat", 10);

        let op = turn_op_with_providers(session, vec![("cantrust", carried("cantrust", "https://api.cantrustai.xyz/v1"))]);
        let value = answer_as(&db, None, &machine(), &op, None, Some("dev_alice"), &accepting()).await.unwrap();

        assert_eq!(value["session"], session);
        let taken = rally_core::turn_config::take(session).expect("the offer is there");
        // Decoded through the schema, not kept as raw JSON: the peer holds a definition, not a blob.
        let provider = taken.providers.get("cantrust").expect("the definition travelled");
        assert_eq!(provider.package.as_deref(), Some("@opencode/ai/providers/openai-compatible"));
        assert_eq!(
            provider.settings.as_ref().and_then(|s| s.rest.get("baseURL")).and_then(Value::as_str),
            Some("https://api.cantrustai.xyz/v1")
        );
        assert!(taken.credentials.is_empty(), "this offer carried no credential");
    }

    #[tokio::test]
    async fn a_loopback_definition_is_refused_and_the_error_says_loopback() {
        let session = "ses_turn_loopback";
        let db = Database::memory().unwrap();
        seed_session(&db, session, "Remote chat", 10);

        let op = turn_op_with_providers(session, vec![("ollama", carried("ollama", "http://127.0.0.1:11434/v1"))]);
        let err = answer_as(&db, None, &machine(), &op, None, Some("dev_alice"), &accepting()).await.unwrap_err();

        // The driver is told *which* provider and *why*: a silently dropped definition would become a
        // `ProviderNotFound` several steps later with nothing pointing at the cause.
        assert!(err.contains("ollama"), "{err}");
        assert!(err.contains("loopback"), "{err}");
        assert!(err.contains("127.0.0.1:11434"), "the error names the endpoint: {err}");
        assert!(!rally_core::turn_config::pending(session), "a refused offer is not stored");
    }

    #[tokio::test]
    async fn an_env_or_canonical_definition_is_refused_by_name() {
        let db = Database::memory().unwrap();

        let env_session = "ses_turn_env";
        seed_session(&db, env_session, "Remote chat", 10);
        let mut env = carried("hms1", "https://api.example.com/v1");
        env["env"] = json!(["HMS1_API_KEY"]);
        let err = answer_as(
            &db,
            None,
            &machine(),
            &turn_op_with_providers(env_session, vec![("hms1", env)]),
            None,
            Some("dev_alice"),
            &accepting(),
        )
        .await
        .unwrap_err();
        assert!(err.contains("env"), "{err}");
        assert!(err.contains("HMS1_API_KEY"), "{err}");
        assert!(!rally_core::turn_config::pending(env_session));

        let canonical_session = "ses_turn_canonical";
        seed_session(&db, canonical_session, "Remote chat", 10);
        let mut canonical = carried("alias", "https://api.example.com/v1");
        canonical["canonical"] = json!("openai");
        let err = answer_as(
            &db,
            None,
            &machine(),
            &turn_op_with_providers(canonical_session, vec![("alias", canonical)]),
            None,
            Some("dev_alice"),
            &accepting(),
        )
        .await
        .unwrap_err();
        assert!(err.contains("canonical"), "{err}");
        assert!(err.contains("openai"), "{err}");
        assert!(!rally_core::turn_config::pending(canonical_session));
    }

    #[tokio::test]
    async fn a_definition_that_is_not_a_provider_is_refused_rather_than_ignored() {
        let session = "ses_turn_malformed";
        let db = Database::memory().unwrap();
        seed_session(&db, session, "Remote chat", 10);

        // `settings` must be an object; a string is not a definition the schema would accept either.
        let op = turn_op_with_providers(session, vec![("broken", json!({ "settings": "nope" }))]);
        let err = answer_as(&db, None, &machine(), &op, None, Some("dev_alice"), &accepting()).await.unwrap_err();

        assert!(err.contains("broken"), "{err}");
        assert!(err.contains("not a valid provider definition"), "{err}");
        assert!(!rally_core::turn_config::pending(session));
    }

    #[test]
    fn debug_output_of_other_ops_keeps_its_fields() {
        // The redaction must not cost the diagnostics of the ops that carry no secret.
        assert_eq!(
            format!("{:?}", ChatOp::Read { session: "ses_9".into() }),
            "Read { session: \"ses_9\" }"
        );
        assert_eq!(format!("{:?}", ChatOp::List { limit: Some(3) }), "List { limit: Some(3) }");
    }

    #[tokio::test]
    async fn a_turn_config_may_shorten_its_ttl_but_never_extend_it() {
        let db = Database::memory().unwrap();
        let default = rally_core::turn_config::DEFAULT_TTL.as_secs();

        // A ttl nobody can represent must not reach `Instant + Duration`: that panics, and it would
        // panic inside the responder answering a peer, not inside the peer that asked.
        let accepted = "ses_turn_ttl_overflow";
        seed_session(&db, accepted, "Remote chat", 10);
        let value = answer_as(
            &db,
            None,
            &machine(),
            &turn_op_with_ttl(accepted, "sk-ttl-overflow", Some(u64::MAX)),
            None,
            Some("dev_alice"),
            &accepting(),
        )
        .await
        .expect("an absurd ttl is clamped, not refused: refusing would fail a best-effort prompt");
        assert_eq!(value["expires_in"], default, "the responder's default is the ceiling");
        rally_core::turn_config::forget(accepted);

        // Shorter is honoured: the driver may know its prompt is about to be dropped.
        let shorter = "ses_turn_ttl_short";
        seed_session(&db, shorter, "Remote chat", 10);
        let value = answer_as(
            &db,
            None,
            &machine(),
            &turn_op_with_ttl(shorter, "sk-ttl-short", Some(5)),
            None,
            Some("dev_alice"),
            &accepting(),
        )
        .await
        .unwrap();
        assert_eq!(value["expires_in"], 5);
        rally_core::turn_config::forget(shorter);
    }

    #[tokio::test]
    async fn a_turn_config_is_refused_when_the_machine_has_not_opted_in() {
        let session = "ses_turn_refused";
        let db = Database::memory().unwrap();
        seed_session(&db, session, "Remote chat", 10);

        let err = answer_as(&db, None, &machine(), &turn_op(session, "sk-refused"), None, Some("dev_alice"), &TurnPolicy::default())
            .await
            .unwrap_err();

        // The driver is told how to fix it, not just that it failed: this is an operator setting on
        // the machine being driven, and the person reading the error is the one who can set it.
        assert!(err.contains("accept_turn_config"), "{err}");
        assert!(!rally_core::turn_config::pending(session), "nothing is stored for a refused request");
    }

    #[tokio::test]
    async fn a_policy_without_the_requesting_device_refuses_it() {
        let session = "ses_turn_untrusted";
        let db = Database::memory().unwrap();
        seed_session(&db, session, "Remote chat", 10);
        let policy = TurnPolicy { accept: true, trusted: Some(vec!["dev_someone_else".into()]) };

        let err = answer_as(&db, None, &machine(), &turn_op(session, "sk-untrusted"), None, Some("dev_alice"), &policy)
            .await
            .unwrap_err();

        assert!(err.contains("trusted_devices"), "{err}");
        assert!(!rally_core::turn_config::pending(session));

        // The device that is named is admitted, which is what makes the list mean something.
        let policy = TurnPolicy { accept: true, trusted: Some(vec!["dev_alice".into()]) };
        answer_as(&db, None, &machine(), &turn_op(session, "sk-trusted"), None, Some("dev_alice"), &policy)
            .await
            .unwrap();
        assert!(rally_core::turn_config::pending(session));
        rally_core::turn_config::forget(session);
    }

    #[tokio::test]
    async fn an_explicitly_empty_trust_list_refuses_everyone() {
        let session = "ses_turn_nobody_trusted";
        let db = Database::memory().unwrap();
        seed_session(&db, session, "Remote chat", 10);
        // `"trusted_devices": []` is a deliberate restriction, not a missing one: reading it as
        // "trust the whole account" would turn an operator's "nobody" into "everybody".
        let policy = TurnPolicy { accept: true, trusted: Some(Vec::new()) };

        let err = answer_as(&db, None, &machine(), &turn_op(session, "sk-nobody"), None, Some("dev_alice"), &policy)
            .await
            .unwrap_err();

        assert!(err.contains("does not trust"), "{err}");
        assert!(!rally_core::turn_config::pending(session));
    }

    #[tokio::test]
    async fn a_turn_config_for_an_unknown_session_is_not_stored() {
        let db = Database::memory().unwrap();

        let err = answer_as(&db, None, &machine(), &turn_op("ses_turn_missing", "sk-orphan"), None, Some("dev_alice"), &accepting())
            .await
            .unwrap_err();

        // Same answer as `Read`: a credential for a session that cannot run a turn is either a typo
        // or a stale chat id, and silently keeping it would hide the bug.
        assert_eq!(err, "session not found: ses_turn_missing");
        assert!(!rally_core::turn_config::pending("ses_turn_missing"));
    }

    #[tokio::test]
    async fn an_empty_turn_config_is_a_no_op_not_a_clear() {
        let session = "ses_turn_empty";
        let db = Database::memory().unwrap();
        seed_session(&db, session, "Remote chat", 10);
        let mut earlier = IndexMap::new();
        earlier.insert("hms1".to_string(), key_credential("sk-earlier"));
        rally_core::turn_config::install(session, earlier, IndexMap::new(), None, rally_core::turn_config::DEFAULT_TTL);

        let op = ChatOp::TurnConfig {
            session: session.into(),
            credentials: IndexMap::new(),
            providers: IndexMap::new(),
            model: None,
            ttl_secs: None,
        };
        let value = answer_as(&db, None, &machine(), &op, None, Some("dev_alice"), &accepting()).await.unwrap();

        assert_eq!(value["expires_in"], 0);
        // `chat.turn` only ever adds; the earlier offer is untouched.
        assert!(rally_core::turn_config::pending(session));
        rally_core::turn_config::forget(session);
    }

    #[tokio::test]
    async fn the_answer_never_echoes_the_credential_back() {
        let session = "ses_turn_no_echo";
        let db = Database::memory().unwrap();
        seed_session(&db, session, "Remote chat", 10);

        let value = answer_as(&db, None, &machine(), &turn_op(session, "sk-never-echoed"), None, Some("dev_alice"), &accepting())
            .await
            .unwrap();

        let text = serde_json::to_string(&value).unwrap();
        assert!(!text.contains("sk-never-echoed"), "the reply must not carry the secret back: {text}");
        assert_eq!(value.as_object().unwrap().len(), 2, "and it carries only the session and its ttl");
        rally_core::turn_config::forget(session);
    }

    /// Two devices that chose the same name must not be addressable by it: a name is peer-chosen and
    /// not unique, so resolving one would seal a credential to whichever copy the relay listed first
    /// — including a hostile device that claimed the name — and the driver would still see `Ok`.
    #[cfg(feature = "relay")]
    #[tokio::test]
    async fn a_turn_config_is_refused_by_name_even_when_every_name_matches() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(axum::serve(listener, crate::relay::router(crate::relay::state())).into_future());

        let alice_key = Keypair::generate();
        let first_key = Keypair::generate();
        let second_key = Keypair::generate();

        // Explicit ids, because the whole point is two devices whose ids differ and names do not.
        let register = |id: &'static str, name: &'static str, key: &Keypair| {
            let url = url.clone();
            let device = Device {
                id: id.into(),
                name: name.into(),
                public_key: key.public_b64(),
                harnesses: vec![],
                last_seen: 0,
            };
            let secret = key.secret_b64();
            async move {
                let token = crate::client::register(&url, "gh:1", device.clone()).await.unwrap();
                ConnectConfig { relay: url, account: "gh:1".into(), device, secret, token, extra: vec![] }
            }
        };
        let alice = register("alice-device", "laptop", &alice_key).await;
        let first = register("dev_first", "scraping", &first_key).await;
        let second = register("dev_second", "scraping", &second_key).await;

        let err = request(&alice, "scraping", turn_op("ses_1", "sk-name-routed"), Duration::from_secs(5))
            .await
            .unwrap_err();
        // Actionable, and never a hint of the credential: `ChatOp` carries the secret, so the op is
        // not formatted into the message.
        let text = err.to_string();
        assert!(text.contains("device id"), "{text}");
        assert!(!text.contains("sk-name-routed"), "{text}");

        // The id resolves, and it is the device with that id — not the same-named one.
        let stub = {
            let relay = url.clone();
            let first = first.clone();
            let first_key = first_key.clone();
            let alice_public = alice_key.public_b64();
            tokio::spawn(async move {
                for _ in 0..200 {
                    let frames = crate::client::poll_frames(&relay, &first.token, &first.device.id).await.unwrap_or_default();
                    for frame in frames {
                        let Ok(plain) = first_key.decrypt(&alice_public, &frame.ciphertext) else { continue };
                        let Ok(ChatFrame::Request { id, .. }) = serde_json::from_slice::<ChatFrame>(&plain) else {
                            continue;
                        };
                        let reply = response(id, Ok(json!({ "session": "ses_1", "expires_in": 60 })));
                        let ct = first_key.encrypt(&alice_public, &serde_json::to_vec(&reply).unwrap()).unwrap();
                        crate::client::send_frame(
                            &relay,
                            &Frame {
                                from: first.device.id.clone(),
                                to: "alice-device".into(),
                                ciphertext: ct,
                                id: String::new(),
                                time: 0,
                            },
                        )
                        .await
                        .unwrap();
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
        };

        let value = request(&alice, "dev_first", turn_op("ses_1", "sk-id-routed"), Duration::from_secs(5))
            .await
            .expect("an id always resolves");
        assert_eq!(value["expires_in"], 60);
        // The other same-named device never received the credential.
        let stolen = crate::client::poll_frames(&url, &second.token, &second.device.id).await.unwrap();
        assert!(stolen.is_empty(), "the same-named device must not be handed the offer");

        stub.abort();
        server.abort();
    }

    /// The whole point of the feature: the machine being driven keeps no trace of the secret.
    ///
    /// The secret is generated per run, so any hit is this test's. The scan covers the directories
    /// rally writes to (resolved the way `rally_util::Global` resolves them: `XDG_*` else `$HOME`),
    /// which is where a persisted offer would land, and the temporary directory a careless
    /// implementation would reach for. The store itself takes no path and holds no directory handle,
    /// so this is what would fail the day someone made it persist the offer "just until restart".
    #[tokio::test]
    async fn an_accepted_credential_never_reaches_disk() {
        fn base(var: &str, fallback: &str) -> std::path::PathBuf {
            match std::env::var_os(var).filter(|v| !v.is_empty()) {
                Some(dir) => std::path::PathBuf::from(dir),
                None => match std::env::var_os("HOME").filter(|v| !v.is_empty()) {
                    Some(home) => std::path::PathBuf::from(home).join(fallback),
                    // No home to scan: the memory-only assertion below still runs.
                    None => std::path::PathBuf::new(),
                },
            }
        }
        let roots = [
            base("XDG_CONFIG_HOME", ".config").join("rally"),
            base("XDG_DATA_HOME", ".local/share").join("rally"),
            base("XDG_STATE_HOME", ".local/state").join("rally"),
            base("XDG_CACHE_HOME", ".cache").join("rally"),
        ];
        // `rally` falls back to the upstream config directory, so a leak could also land there.
        let upstream = base("XDG_CONFIG_HOME", ".config").join("opencode");
        let temp = std::env::temp_dir();

        let secret = format!("sk-never-on-disk-{}", Keypair::generate().public_b64());
        let db = Database::memory().unwrap();
        seed_session(&db, "ses_turn_config_disk", "Remote chat", 10);
        let op = turn_op("ses_turn_config_disk", &secret);
        answer_as(&db, None, &machine(), &op, None, Some("dev_alice"), &accepting()).await.unwrap();
        // Proven to have been accepted, so a clean scan is not a scan of nothing.
        assert!(rally_core::turn_config::pending("ses_turn_config_disk"));
        let taken = rally_core::turn_config::take("ses_turn_config_disk").expect("the offer was there");
        assert!(matches!(taken.credentials.get("hms1"), Some(CredentialValue::Key { key, .. }) if key == &secret));

        fn scan(dir: &std::path::Path, secret: &str, hits: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else { return };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    scan(&path, secret, hits);
                } else if std::fs::read(&path).is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains(secret)) {
                    hits.push(path);
                }
            }
        }

        let mut hits = Vec::new();
        for root in roots.iter().chain([&upstream]) {
            if !root.as_os_str().is_empty() {
                scan(root, &secret, &mut hits);
            }
        }
        // Only the entries this test could have created are checked in `temp`: scanning all of it
        // would read gigabytes of other people's files.
        if let Ok(entries) = std::fs::read_dir(&temp) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("rally-turn-config")) {
                    scan(&path, &secret, &mut hits);
                }
            }
        }
        assert!(hits.is_empty(), "the credential reached disk: {hits:?}");
    }

    /// A carried definition is a secret with a different shape: `settings.apiKey` and auth headers.
    /// It is held in memory for one turn and must not be persisted either — not into the config
    /// directory it could be mistaken for, and not into the SQLite store that outlives the process.
    #[tokio::test]
    async fn an_accepted_definition_never_reaches_disk() {
        let root = tempfile::tempdir().unwrap();
        let config_dir = root.path().join("config");
        let data_dir = root.path().join("data");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        // A config document that would be the natural home for a definition, if anything wrote one.
        std::fs::write(config_dir.join("rally.json"), "{\"providers\":{}}").unwrap();

        let db = Database::open(&data_dir.join("opencode.db"), &data_dir).unwrap();
        let session = "ses_turn_definition_disk";
        seed_session(&db, session, "Remote chat", 10);

        let key = format!("sk-definition-never-on-disk-{}", Keypair::generate().public_b64());
        let mut definition = carried("cantrust", "https://api.cantrustai.xyz/v1");
        definition["settings"]["apiKey"] = json!(key);
        definition["headers"] = json!({ "authorization": format!("Bearer {key}") });
        let op = turn_op_with_providers(session, vec![("cantrust", definition)]);
        answer_as(&db, None, &machine(), &op, None, Some("dev_alice"), &accepting()).await.unwrap();

        // Proven accepted, so a clean scan is not a scan of nothing.
        assert!(rally_core::turn_config::pending(session));
        let taken = rally_core::turn_config::take(session).expect("the offer was there");
        assert_eq!(
            taken
                .providers
                .get("cantrust")
                .and_then(|p| p.settings.as_ref())
                .and_then(|s| s.rest.get("apiKey"))
                .and_then(Value::as_str),
            Some(key.as_str())
        );
        drop(taken);

        fn scan(dir: &std::path::Path, secret: &str, hits: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else { return };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    scan(&path, secret, hits);
                } else if std::fs::read(&path).is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains(secret)) {
                    hits.push(path);
                }
            }
        }

        // The store is closed first so its WAL is folded into the file being scanned.
        drop(db);
        let mut hits = Vec::new();
        scan(root.path(), &key, &mut hits);
        assert!(hits.is_empty(), "the definition reached disk: {hits:?}");
    }
}
