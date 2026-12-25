//! The Connect loop that runs while `rally serve` is up: presence + receiving.
//!
//! Polling the relay is what makes this machine show as online on the other
//! machines' login screens, so a plain poll loop is the whole heartbeat. The
//! same poll picks up anything addressed to this device: pushed projects
//! ([`crate::receive`]) and chat requests ([`crate::chat`]) that ask this
//! machine to read its own sessions.
//!
//! Polling is now **peek-based** ([`crate::client::poll_frames_peek`]): frames
//! stay in the queue until the loop explicitly acks the ones it handled. That
//! keeps the queue from being drained out from under a `rally connect chat`
//! requester on the same machine, and lets both features share one queue.
//! Everything this loop handles is acked so the queue cannot grow forever.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rally_storage::Database;

use crate::chat::{self, ChatFrame, Fleet, Machine};
use crate::config::{AccountState, ConnectConfig};
use crate::crypto::Keypair;
use crate::http::HttpBridge;
use crate::protocol::{Device, Frame, now_ms};
use crate::sync::SyncFrame;

/// How long the heartbeat leaves an unclaimed `chat.response` in the relay queue before treating it
/// as an orphan. Must comfortably exceed the requester's poll interval (`chat::POLL_INTERVAL`,
/// 300 ms) plus a slow relay round trip, and stay well under `chat::DEFAULT_TIMEOUT` (20 s) so a
/// timed-out request cannot leave a frame behind indefinitely.
pub const RESPONSE_GRACE_MS: u64 = 5_000;

/// Start the loop in the background. Returns `None` when Connect is not
/// configured (or the config is unreadable), so callers can skip it silently.
/// `db` is the serving machine's own database; it is passed in after the server
/// runtime has been built so chat requests can be answered without SSH.
/// `fleet` is the live permission registry behind `Fleet`/`Reply`; without it
/// (a build with no app, or a test) those two ops answer `ok:false` and the
/// original `List`/`Read` keep working.
///
/// `turn` is this machine's `fleet` config, read once by the caller: whether to
/// accept a driver's credential and from which devices. It is a startup decision
/// here rather than a per-frame config read because it is an operator's trust
/// policy, not a per-request setting — changing it means restarting the server,
/// which is also when the connection to the relay is re-established.
pub fn spawn(
    config_dir: &Path,
    share_root: &Path,
    db: Database,
    fleet: Option<Arc<dyn Fleet>>,
    http: Option<HttpBridge>,
    turn: chat::TurnPolicy,
) -> Option<tokio::task::JoinHandle<()>> {
    let config = ConnectConfig::load_from(config_dir).ok().flatten()?;
    let share_root = share_root.to_path_buf();
    Some(tokio::spawn(heartbeat(config, share_root, db, fleet, http, turn)))
}

async fn heartbeat(
    config: ConnectConfig,
    share_root: PathBuf,
    db: Database,
    fleet: Option<Arc<dyn Fleet>>,
    http: Option<HttpBridge>,
    turn: chat::TurnPolicy,
) {
    let mut receiver = crate::receive::Receiver::new(share_root);
    // Fast enough that a tunnelled `ChatOp::Http` from the local proxy is picked
    // up in well under a second (the requester polls every 300 ms). Polling is a
    // cheap peek and also refreshes presence; the 5 s cadence was only needed
    // when chats were an occasional CLI command.
    let mut ticker = tokio::time::interval(Duration::from_millis(300));
    loop {
        ticker.tick().await;
        // Best effort: a relay hiccup must not take the server down, and every
        // account is polled so all of this machine's devices show online.
        let mut devices: Option<Vec<Device>> = None;
        for account in config.accounts() {
            let frames = match crate::client::poll_frames_peek(&config.relay, &account.token, &account.device.id).await {
                Ok(frames) => frames,
                Err(_) => continue,
            };
            if frames.is_empty() {
                continue;
            }
            if devices.is_none() {
                devices = crate::multi::all_devices(&config).await.ok();
            }
            let Some(devices) = devices.as_deref() else { continue };
            let keypair = match account.keypair() {
                Ok(keypair) => keypair,
                Err(_) => continue,
            };
            let mut acked = Vec::new();
            let mut handled = 0;
            for frame in &frames {
                if handle_frame(&config.relay, &db, fleet.clone(), http.as_ref(), &keypair, &account, devices, frame, &mut receiver, &turn).await {
                    acked.push(frame.id.clone());
                    handled += 1;
                }
            }
            if let Err(e) = crate::client::ack_frames(&config.relay, &account.token, &account.device.id, &acked).await {
                tracing::debug!(error = %e, "connect ack failed");
            }
            match handled {
                0 => tracing::debug!("connect heartbeat"),
                n => tracing::info!(frames = n, "connect frames handled"),
            }
        }
    }
}

/// Decrypt one frame and act on it. Returns `true` when it is safe to ack.
///
/// Sender public keys come from the relay's device list, not the frame: a frame
/// only names ids, and anyone could claim one. No database lock is held across
/// an await — the DB reads in `chat::answer` finish before a `Reply` reaches the
/// permission layer, which is the only part that awaits.
async fn handle_frame(
    relay: &str,
    db: &Database,
    fleet: Option<Arc<dyn Fleet>>,
    http: Option<&HttpBridge>,
    keypair: &Keypair,
    account: &AccountState,
    devices: &[Device],
    frame: &Frame,
    receiver: &mut crate::receive::Receiver,
    turn: &chat::TurnPolicy,
) -> bool {
    let Some(sender) = devices.iter().find(|d| d.id == frame.from) else {
        return true; // unknown sender: don't let an undeliverable frame pile up
    };
    let Ok(plain) = keypair.decrypt(&sender.public_key, &frame.ciphertext) else {
        return true; // malformed or sealed to a different device
    };

    if let Ok(chat) = serde_json::from_slice::<ChatFrame>(&plain) {
        if let ChatFrame::Request { id, .. } = &chat {
            tracing::info!(id, from = %sender.name, "chat request");
            // The machine identity is this device's: the fleet header on the client names the
            // machine the answer came from, not the account it signed in with.
            let machine = Machine { id: account.device.id.clone(), name: account.device.name.clone() };
            if let Some(reply) = chat::respond(db, fleet.as_deref(), &machine, &chat, &account.device.id, &frame.from, keypair, devices, http, turn).await {
                if let Err(e) = crate::client::send_frame(relay, &reply).await {
                    tracing::warn!(error = %e, "could not answer chat request");
                }
                // A watch is opened only once its reply is on the wire: a push that arrives before
                // the driver knows the stream's id would be a frame for a stream it has not been
                // told about. `chat.respond` already refused one this app cannot observe, so a
                // `None` subscription here means the peer answered with the snapshot and nothing
                // more — the shape an older peer has, and the driver falls back to polling.
                if let ChatFrame::Request { id, op: chat::ChatOp::FleetWatch { stream_id, cursor, close: false } } = &chat
                    && let Some(fleet) = fleet
                    && let Some(receiver) = fleet.watch(&frame.from)
                {
                    crate::fleet_watch::start(
                        &frame.from,
                        stream_id,
                        id,
                        cursor.unwrap_or(0),
                        &machine,
                        chat::DEFAULT_FLEET_LIMIT as i64,
                        keypair.clone(),
                        sender,
                        db.clone(),
                        fleet,
                        receiver,
                        Arc::new(|relay: &'static str, frame: crate::protocol::Frame| {
                            Box::pin(async move { crate::client::send_frame(relay, &frame).await })
                        }),
                    );
                }
            }
            return true;
        }
        // A `chat.response` belongs to a requester running on this machine (a CLI call or the
        // relay HTTP proxy), which acks its own reply. Acking it here would race that poller:
        // both peek at roughly the same cadence, so a reply can sit in the queue briefly before
        // its requester reads it — and this loop would have taken it.
        // Only a reply that has gone unclaimed past the grace window is an orphan (its requester
        // timed out and exited) and safe to drop, so the queue still cannot grow forever.
        return response_is_orphan(frame.time, now_ms());
    }

    if let Ok(sync) = serde_json::from_slice::<SyncFrame>(&plain) {
        match receiver.handle(sync) {
            Ok(Some(root)) => tracing::info!(path = %root.display(), from = %sender.name, "received a shared project"),
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %e, from = %sender.name, "bad transfer frame"),
        }
    }
    // Anything else (tasks, unknown payloads) is acked too.
    true
}

/// Path to `connect.json` for a config folder, for callers that only have the folder.
pub fn config_path(dir: &Path) -> PathBuf {
    ConnectConfig::path_in(dir)
}

/// Where pushed projects land by default: `<data>/share`.
pub fn default_share_root(data: &Path) -> PathBuf {
    data.join("share")
}

/// Whether an unclaimed `chat.response` may be acked by the heartbeat.
///
/// `false` (leave it queued) while the frame is younger than [`RESPONSE_GRACE_MS`]: a requester on
/// this machine may still be about to peek it. `true` once it is old enough that no requester can
/// still be waiting, so the frame is an orphan and the queue must not keep it.
///
/// A frame stamped `0` predates the field (an older relay, or a hand-built test frame). It carries no
/// age, so it is treated as an orphan — the pre-grace behaviour — rather than leaking forever.
fn response_is_orphan(time: u64, now: u64) -> bool {
    if time == 0 {
        return true;
    }
    now.saturating_sub(time) >= RESPONSE_GRACE_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_response_is_left_for_the_local_requester() {
        // The requester peeks every 300 ms; a reply that just arrived is still in flight to it.
        assert!(!response_is_orphan(1_000, 1_000));
        assert!(!response_is_orphan(1_000, 1_000 + chat::POLL_INTERVAL.as_millis() as u64));
        // The whole heartbeat period, plus a slow relay round trip, is still inside the window.
        assert!(!response_is_orphan(1_000, 1_000 + 5_000 - 1));
    }

    #[test]
    fn an_unclaimed_response_becomes_an_orphan_after_the_grace_window() {
        assert!(response_is_orphan(1_000, 1_000 + RESPONSE_GRACE_MS));
        assert!(response_is_orphan(1_000, 1_000 + RESPONSE_GRACE_MS + 60_000));
        // A timed-out request (`DEFAULT_TIMEOUT` 20 s) is always collectable, so the queue drains.
        assert!(response_is_orphan(1_000, 1_000 + chat::DEFAULT_TIMEOUT.as_millis() as u64));
    }

    #[test]
    fn an_unstamped_frame_is_treated_as_an_orphan() {
        // Older relay or a hand-built frame: no age, so keep the historic behaviour of acking it.
        assert!(response_is_orphan(0, 1_000));
    }

    #[test]
    fn a_clock_that_went_backwards_does_not_pin_a_frame_forever() {
        // `saturating_sub` floors at 0, which is "young" — the frame stays queued for one more
        // heartbeat rather than being acked early. It ages out as soon as the clock catches up.
        assert!(!response_is_orphan(2_000, 1_000));
    }
}
