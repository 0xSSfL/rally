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
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum ChatOp {
    #[serde(rename = "chat.list")]
    List { limit: Option<usize> },
    #[serde(rename = "chat.read")]
    Read { session: String },
    /// This machine's sessions plus whatever is waiting on them, so one client can show the fleet.
    #[serde(rename = "chat.fleet")]
    Fleet { limit: Option<usize> },
    /// Answer a permission request that is waiting on the machine that owns it.
    #[serde(rename = "chat.reply")]
    Reply { session: String, request: String, decision: Decision, message: Option<String> },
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
    // Resolve the recipient and the account group that can address it.
    let grouped = crate::multi::devices_by_account(config).await;
    let (group, recipient) = grouped
        .iter()
        .find_map(|(group, devices)| {
            devices
                .iter()
                .find(|d| d.id == target || d.name == target)
                .map(|d| (group.clone(), d.clone()))
        })
        .with_context(|| format!("device not found: {target}"))?;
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
pub async fn answer(
    db: &Database,
    fleet: Option<&dyn Fleet>,
    machine: &Machine,
    op: &ChatOp,
    http: Option<&HttpBridge>,
) -> std::result::Result<Value, String> {
    answer_as(db, fleet, machine, op, http, None).await
}

/// [`answer`] with the requesting device named, so a streaming request's buffer
/// is keyed by who asked and two clients can never share a cursor.
pub async fn answer_as(
    db: &Database,
    fleet: Option<&dyn Fleet>,
    machine: &Machine,
    op: &ChatOp,
    http: Option<&HttpBridge>,
    requester: Option<&str>,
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
            Ok(json!({
                "machine": { "id": machine.id, "name": machine.name },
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

fn response(id: String, result: std::result::Result<Value, String>) -> ChatFrame {
    match result {
        Ok(data) => ChatFrame::Response { id, ok: true, data, error: None },
        Err(error) => ChatFrame::Response { id, ok: false, data: Value::Null, error: Some(error) },
    }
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
) -> Option<Frame> {
    let ChatFrame::Request { id, op } = request else {
        return None;
    };
    let recipient = devices.iter().find(|d| d.id == requester)?;
    let frame = response(id.clone(), answer_as(db, fleet, machine, op, http, Some(requester)).await);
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

        let reply = respond(&db, None, &machine(), &request, "dev_bob", "dev_alice", &local, &devices, None).await.unwrap();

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
}
