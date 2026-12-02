//! The peer half of [`crate::chat::ChatOp::FleetWatch`]: open watches, and the frames they push.
//!
//! A watch is opened by the answer to a `chat.fleetWatch` request — the current snapshot goes back
//! as the reply, so a watch is also its own first poll — and from then on this module does the work
//! in one background task per watch:
//!
//! ```text
//! peer                          driver
//!   chat.request(fleetWatch) ──▶
//!   ◀── chat.response(id, snapshot, stream, cursor 0)    the reply
//!   ◀── chat.response(id, snapshot, stream, cursor 1)    one frame per change the rail draws
//!   ◀── chat.response(id, snapshot, stream, cursor 2)
//! ```
//!
//! Every pushed frame reuses the **request's id** and adds `stream` and `cursor`. Reusing the id is
//! what lets the driver tie a push to the watch it opened: a `chat.response` is matched by id, and
//! a requester that has finished waiting for its reply never looks at another frame with that id.
//! `cursor` is the field `chat.http` already streams with; here it counts snapshots, so a re-opened
//! watch knows which frames it has already applied.
//!
//! ## Only on a change
//!
//! The task wakes only when the bus publishes an event [`crate::chat::rail_event`] accepts, so an
//! idle machine sends nothing at all — which is the whole point over polling. The snapshot is then
//! a fresh read of the peer's store through the same function a `chat.fleet` answer uses.
//!
//! A lagging receiver does not lose the rail: `Lagged` means changes were dropped, so a frame is
//! sent anyway (the next snapshot is complete by construction) and the watch continues.
//!
//! ## What ends a watch
//!
//! - the driver closing it (`ChatOp::FleetWatch { close: true }` on the same `stream_id`);
//! - no change for [`IDLE_TIMEOUT`] (a driver that went away without saying so);
//! - the bus being dropped (the app is shutting down);
//! - a failed send, which means the watch cannot deliver any more.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::sync::broadcast::{self, Receiver};

use crate::chat::{ChatFrame, Fleet, rail_event, sessions_snapshot};
use crate::crypto::Keypair;
use crate::protocol::{Device, Frame, now_ms};
use rally_schema::event::Envelope;
use rally_storage::Database;

/// How long a watch may sit unchanged before it is dropped.
///
/// A machine idle overnight should not hold a task alive for nothing; a driver that is still there
/// re-opens on its next attempt (its fallback poll covers the gap) and one that is not reaps itself.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

/// The relay address used by [`start`]. A stream listener that must not touch the network (a test,
/// or a build without the relay) replaces it with one that collects frames instead.
pub const RELAY: &str = "relay";

/// What one open watch needs in order to answer.
struct Open {
    /// The requester's device id: the address every pushed frame goes to.
    requester: String,
    /// The request id the reply was sent under; every push reuses it.
    request: String,
    stream: String,
    /// The peer's identity, for the `machine` block of every snapshot.
    machine: (String, String),
    /// The request id of the *current* watch on this stream, so a replaced task can tell.
    slot: String,
    /// The sealing key the request was answered with, and the requester's key to seal to.
    keypair: Keypair,
    to: String,
    public_key: String,
    /// The limit a `chat.fleet` answer would use.
    take: i64,
}

/// Every watch this process is serving, so a close can find the one it means and a re-open can
/// replace it. A handful at most (one per driver per machine), so a plain mutex is enough; nothing
/// is held across an await.
static WATCHES: Mutex<Vec<Open>> = Mutex::new(Vec::new());

/// How a watch delivers its frames. A parameter rather than a direct `client::send_frame` call so a
/// test can collect frames without a relay, and so the relay address is not baked into the task.
pub type Sender = Arc<dyn Fn(&'static str, Frame) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send>> + Send + Sync>;

/// Register a watch and start pushing on it.
///
/// `slot` is the request id being answered now. `cursor` continues a re-opened stream's numbering.
/// The first pushed frame is therefore `cursor + 1` — the reply the caller sends is the frame at
/// `cursor`, so the two never claim the same number.
#[allow(clippy::too_many_arguments)]
pub(crate) fn start(
    requester: &str,
    stream: &str,
    slot: &str,
    cursor: u64,
    machine: &crate::chat::Machine,
    take: i64,
    keypair: Keypair,
    device: &Device,
    db: Database,
    fleet: Arc<dyn Fleet>,
    receiver: Receiver<Arc<Envelope>>,
    send: Sender,
) {
    let open = Open {
        requester: requester.to_string(),
        request: slot.to_string(),
        stream: stream.to_string(),
        machine: (machine.id.clone(), machine.name.clone()),
        slot: slot.to_string(),
        keypair,
        to: device.id.clone(),
        public_key: device.public_key.clone(),
        take,
    };
    let request = slot.to_string();
    {
        let mut held = WATCHES.lock().unwrap();
        // A re-open replaces the watch already on this stream: two tasks would push two frames per
        // change, and the old one's cursor would be behind the new one's.
        held.retain(|w| !(w.requester == requester && w.stream == stream));
        held.push(open);
    }
    let key = (requester.to_string(), stream.to_string(), request);
    let gone = key.clone();
    tokio::spawn(async move {
        run(db, fleet, key, cursor, receiver, send).await;
        // Remove **this** watch only, matched on its slot as well: a re-open replaced this task's
        // entry with the new one's, and removing by `(requester, stream)` alone would delete the
        // replacement's registration and leave a live task that nothing can close.
        WATCHES.lock().unwrap().retain(|w| !(w.requester == gone.0 && w.stream == gone.1 && w.slot == gone.2));
        tracing::debug!(stream = %gone.1, "fleet watch closed");
    });
}

/// Drop the watch a driver named, if it is still open. `true` when there was one.
pub fn close(requester: &str, stream: &str) -> bool {
    let mut held = WATCHES.lock().unwrap();
    let before = held.len();
    held.retain(|w| !(w.requester == requester && w.stream == stream));
    before != held.len()
}

/// Whether the next frame belongs to the watch that is current now.
///
/// A task outlives the watch it was started for only when the watch was closed or re-opened, and a
/// frame from the old one would either resurrect a closed watch or arrive with a cursor behind the
/// replacement's. Both are answered by looking the key up before every frame.
fn current(key: &(String, String, String)) -> bool {
    WATCHES.lock().unwrap().iter().any(|w| &w.requester == &key.0 && &w.stream == &key.1 && &w.slot == &key.2)
}

/// How often a watch that has heard nothing checks that it is still wanted.
///
/// `IDLE_TIMEOUT` bounds a watch whose *driver* vanished; this bounds one the driver actively
/// closed or replaced. Without it a closed watch would keep the task and the peer's CPU until the
/// 24 h idle timeout, because closing only removes the registry entry and nothing else ever wakes
/// the task — it is parked on `receiver.recv()`, which the app's bus will not close.
///
/// One shared clock read per second per watched machine, which is nothing against that machine's
/// own poll traffic.
const LIVENESS_CHECK: Duration = Duration::from_secs(1);

async fn run(
    db: Database,
    fleet: Arc<dyn Fleet>,
    key: (String, String, String),
    cursor: u64,
    mut receiver: Receiver<Arc<Envelope>>,
    send: Sender,
) {
    let mut cursor = cursor;
    loop {
        let wake = tokio::time::timeout(IDLE_TIMEOUT, async {
            loop {
                // Also stop when this watch stopped being the current one — closed by its driver,
                // or replaced by a re-open. Checked here as a timeout so the wait still returns as
                // soon as a real event arrives.
                let received = tokio::time::timeout(LIVENESS_CHECK, receiver.recv()).await;
                let env = match received {
                    Ok(Ok(env)) => env,
                    Ok(Err(broadcast::error::RecvError::Lagged(n))) => {
                        // Frames were dropped: a snapshot is complete, so send one anyway.
                        tracing::debug!(dropped = n, "fleet watch lagged; sending a snapshot");
                        return Wake::Changed;
                    }
                    Ok(Err(broadcast::error::RecvError::Closed)) => return Wake::Closed,
                    Err(_) => {
                        // Nothing to push. Is this watch still wanted?
                        if !current(&key) {
                            return Wake::Closed;
                        }
                        continue;
                    }
                };
                if rail_event(&env.kind) {
                    return Wake::Changed;
                }
            }
        })
        .await;
        match wake {
            Ok(Wake::Changed) => {}
            Ok(Wake::Closed) => break,
            Err(_) => {
                tracing::debug!(stream = %key.1, "fleet watch idle; closing");
                break;
            }
        }
        if !current(&key) {
            break;
        }
        // Everything the frame needs, copied out from under the lock before any await.
        let Some((keypair, to, public_key, machine, stream, request, take)) = ({
            let held = WATCHES.lock().unwrap();
            held.iter()
                .find(|w| w.requester == key.0 && w.stream == key.1 && w.slot == key.2)
                .map(|w| (w.keypair.clone(), w.to.clone(), w.public_key.clone(), w.machine.clone(), w.stream.clone(), w.request.clone(), w.take))
        }) else {
            break;
        };
        let Ok(sessions) = sessions_snapshot(&db, fleet.as_ref(), take) else { break };
        let data = json!({
            "machine": { "id": machine.0, "name": machine.1 },
            "stream": stream,
            "cursor": cursor + 1,
            "sessions": sessions,
        });
        let Ok(frame) = seal(&keypair, &public_key, &machine.0, &to, &request, data) else { break };
        if send(RELAY, frame).await.is_err() {
            break;
        }
        cursor += 1;
    }
}

fn seal(keypair: &Keypair, public_key: &str, from: &str, to: &str, request: &str, data: serde_json::Value) -> anyhow::Result<Frame> {
    let frame = ChatFrame::Response { id: request.to_string(), ok: true, data, error: None };
    let ciphertext = keypair.encrypt(public_key, &serde_json::to_vec(&frame)?)?;
    Ok(Frame { from: from.to_string(), to: to.to_string(), ciphertext, id: String::new(), time: now_ms() })
}

enum Wake {
    Changed,
    Closed,
}

/// How many watches this process holds — a leak check for tests and a log field for an operator.
pub fn watching() -> usize {
    WATCHES.lock().unwrap().len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{ChatOp, Decision, Machine, Pending, TurnPolicy, answer_as};
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// `WATCHES` is process-wide, so these tests would see each other's watches if they ran at the
    /// same time. Cargo runs a module's tests on separate threads of one process, so each test takes
    /// this lock first: one at a time, and a count means what it says.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn machine() -> Machine {
        Machine { id: "dev_bob".into(), name: "scraping".into() }
    }

    fn device(id: &str, name: &str, key: &Keypair) -> Device {
        Device { id: id.into(), name: name.into(), public_key: key.public_b64(), harnesses: vec![], last_seen: 0 }
    }

    fn seed_session(db: &Database, id: &str, title: &str, updated: i64) {
        db.with(|c| {
            c.execute(
                "INSERT INTO project (id, worktree, time_created, time_updated, sandboxes) \
                 VALUES ('prj_1', '/srv/app', 0, 0, '[]') ON CONFLICT DO NOTHING",
                (),
            )?;
            c.execute(
                "INSERT INTO session_v2 (id, project_id, slug, directory, title, version, time_created, time_updated, parent_id) \
                 VALUES (?1, 'prj_1', 'slug', '/srv/app', ?2, '2.3.0', ?3, ?3, NULL)",
                (id, title, updated),
            )?;
            Ok(())
        })
        .unwrap();
    }

    /// A registry whose pending list the test can change, and whose bus the test publishes on.
    struct StubFleet {
        pending: Mutex<Vec<Pending>>,
        tx: broadcast::Sender<Arc<Envelope>>,
    }

    impl StubFleet {
        fn new() -> Self {
            let (tx, _) = broadcast::channel(64);
            StubFleet { pending: Mutex::new(Vec::new()), tx }
        }

        fn emit(&self, kind: &str) {
            let _ = self.tx.send(Arc::new(Envelope {
                id: "evt_1".into(),
                created: 1,
                metadata: None,
                kind: kind.to_string(),
                durable: None,
                location: None,
                data: serde_json::json!({}),
            }));
        }
    }

    impl Fleet for StubFleet {
        fn pending(&self) -> Vec<Pending> {
            self.pending.lock().unwrap().clone()
        }
        fn reply<'a>(
            &'a self,
            _request: &'a str,
            _decision: Decision,
            _message: Option<String>,
        ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }
        fn watch(&self, _requester: &str) -> Option<Receiver<Arc<Envelope>>> {
            Some(self.tx.subscribe())
        }
    }

    /// Frames a watch delivered, decrypted, as `(cursor, sessions)`.
    #[derive(Clone, Default)]
    struct Collected(Arc<Mutex<Vec<(u64, serde_json::Value)>>>);

    impl Collected {
        fn sender(&self, key: &Keypair, driver: &Keypair) -> Sender {
            let collected = self.clone();
            let key = key.clone();
            let public = driver.public_b64();
            let count = Arc::new(AtomicUsize::new(0));
            Arc::new(move |_relay: &'static str, frame: Frame| {
                let collected = collected.clone();
                let key = key.clone();
                let public = public.clone();
                let count = count.clone();
                Box::pin(async move {
                    let plain = key.decrypt(&public, &frame.ciphertext)?;
                    let ChatFrame::Response { ok, data, .. } = serde_json::from_slice::<ChatFrame>(&plain)? else {
                        anyhow::bail!("not a response");
                    };
                    assert!(ok);
                    collected.0.lock().unwrap().push((data["cursor"].as_u64().unwrap(), data["sessions"].clone()));
                    count.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
            })
        }

        fn frames(&self) -> Vec<(u64, serde_json::Value)> {
            self.0.lock().unwrap().clone()
        }
    }

    /// Yield until `n` frames have arrived, or fail the test.
    async fn wait_for(collected: &Collected, n: usize) {
        for _ in 0..20_000 {
            if collected.frames().len() >= n {
                return;
            }
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        panic!("expected {n} frames, got {}", collected.frames().len());
    }

    /// Drive one watch end to end and return what it pushed.
    async fn drive(stream: &str) -> (Collected, Arc<StubFleet>, Database) {
        let db = Database::memory().unwrap();
        seed_session(&db, "ses_1", "Fix the parser", 20);
        let fleet = Arc::new(StubFleet::new());
        let responder = Keypair::generate();
        let driver = Keypair::generate();
        let asker = device("dev_alice", "laptop", &driver);
        let collected = Collected::default();
        start(
            "dev_alice",
            stream,
            "chat-watch-1",
            0,
            &machine(),
            50,
            responder.clone(),
            &asker,
            db.clone(),
            fleet.clone(),
            fleet.watch("dev_alice").unwrap(),
            collected.sender(&responder, &driver),
        );
        (collected, fleet, db)
    }

    #[tokio::test]
    async fn a_finished_turn_and_a_permission_each_push_one_snapshot() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (collected, fleet, _db) = drive("s1").await;
        // A turn ending is the transition that used to only be visible on the next poll.
        fleet.emit("session.execution.succeeded");
        wait_for(&collected, 1).await;
        // A permission queued is not a session event: the rail sees it in `pending`.
        fleet.pending.lock().unwrap().push(Pending {
            id: "per_1".into(),
            session: "ses_1".into(),
            action: "bash".into(),
            resources: vec!["ls".into()],
            agent: None,
        });
        fleet.emit("session.viewed");
        wait_for(&collected, 2).await;

        let frames = collected.frames();
        assert_eq!(frames.len(), 2, "one frame per transition: {frames:?}");
        // Cursors are consecutive, starting after the reply's `0`.
        assert_eq!(frames[0].0, 1);
        assert_eq!(frames[1].0, 2);
        assert_eq!(frames[1].1[0]["pending"][0]["id"], "per_1");
    }

    #[tokio::test]
    async fn a_token_delta_pushes_nothing() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (collected, fleet, _db) = drive("s2").await;
        for kind in ["session.text.delta", "session.reasoning.delta", "session.tool.input.delta", "session.usage.updated"] {
            fleet.emit(kind);
        }
        // Nothing arrives: give the task every chance to send before asserting it did not.
        for _ in 0..200 {
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(collected.frames().is_empty(), "deltas must not wake the rail: {:?}", collected.frames());
        // And the watch is still live: the next real transition still reaches the driver.
        fleet.emit("session.execution.started");
        wait_for(&collected, 1).await;
        assert_eq!(collected.frames()[0].0, 1);
    }

    #[tokio::test]
    async fn a_closed_watch_stops_its_task_instead_of_waiting_out_the_idle_timeout() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // Closing removes the registry entry, but the task is parked on the bus, which the app will
        // not close — so without a liveness check it sits there for `IDLE_TIMEOUT` (24 h) holding a
        // snapshot path and a CPU wakeup per watched machine. The observable is the task's own
        // subscription: `broadcast::Sender::receiver_count` drops exactly when the task returns.
        // Counted against a baseline because `WATCHES` is process-wide — another test's watch may
        // still be subscribed to its own bus, but not to this one.
        let before = watching();
        let (collected, fleet, _db) = drive("s-closed").await;
        assert_eq!(watching(), before + 1, "this test opened exactly one watch");
        assert_eq!(fleet.tx.receiver_count(), 1, "and it holds the only subscription on this bus");

        assert!(close("dev_alice", "s-closed"));
        // A push would not free it (the loop breaks *before* sending, so frames stay empty either
        // way), and idling gets it nowhere; the liveness check is the only way the task can learn it
        // is not wanted.
        for _ in 0..100 {
            if fleet.tx.receiver_count() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(fleet.tx.receiver_count(), 0, "the closed watch's task exited");
        assert_eq!(watching(), before, "and the registry is clean");
        assert!(collected.frames().is_empty(), "it pushed nothing after closing");
    }

    #[tokio::test]
    async fn closing_a_watch_stops_it() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // `WATCHES` is process-wide and cargo runs this module's tests on threads of one process, so
        // an absolute count is only meaningful against what this test itself started. A leftover
        // watch from another test would otherwise make `watching()` 3 where 1 is expected — which is
        // exactly the failure this assertion used to have.
        let before = watching();
        let (collected, fleet, _db) = drive("s3").await;
        assert_eq!(watching(), before + 1, "this test opened exactly one watch");
        assert!(close("dev_alice", "s3"));
        assert_eq!(watching(), before, "and closing it took exactly that one away");
        fleet.emit("session.execution.succeeded");
        for _ in 0..200 {
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(collected.frames().is_empty());
        // Closing one that is already gone is a no-op, not a panic.
        assert!(!close("dev_alice", "s3"));
    }

    #[tokio::test]
    async fn a_reopened_watch_replaces_the_old_one_and_continues_the_cursor() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let before = watching();
        let db = Database::memory().unwrap();
        seed_session(&db, "ses_1", "Fix the parser", 20);
        let fleet = Arc::new(StubFleet::new());
        let responder = Keypair::generate();
        let driver = Keypair::generate();
        let asker = device("dev_alice", "laptop", &driver);
        let collected = Collected::default();
        for slot in ["chat-a", "chat-b"] {
            start(
                "dev_alice",
                "same-stream",
                slot,
                5,
                &machine(),
                50,
                responder.clone(),
                &asker,
                db.clone(),
                fleet.clone(),
                fleet.watch("dev_alice").unwrap(),
                collected.sender(&responder, &driver),
            );
        }
        assert_eq!(watching(), before + 1, "one watch per stream, not two");
        fleet.emit("session.execution.succeeded");
        wait_for(&collected, 1).await;
        // The reply was frame 5, so the first push is 6 — and there is exactly one of it.
        let frames = collected.frames();
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert_eq!(frames[0].0, 6);
        close("dev_alice", "same-stream");
    }
}
