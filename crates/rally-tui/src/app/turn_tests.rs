//! The driver's credential reaches the turn it drives (`chat.turn`).
//!
//! The prompt travels over the HTTP proxy and the credential offer over the relay: two transports
//! with no ordering between them. The whole feature is therefore an ordering rule — the offer must
//! be *awaited* before the prompt is sent — so the tests here prove the order, not just the call.

use super::catchup227_tests::{Log, drive_until, serve};
use super::fleet::{FleetSnapshot, RemoteMachine, TurnHook};
use super::tests::{app, session};
use super::*;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// What a prompt turn needs from the mock server: one `POST …/prompt` that records it happened and
/// answers with an inbox item.
fn prompt_route(seen: Arc<Mutex<Vec<&'static str>>>) -> super::catchup227_tests::Handler {
    Arc::new(move |method: &str, path: &str| -> (u16, Value) {
        if method == "POST" && path.ends_with("/prompt") {
            seen.lock().unwrap().push("prompt");
            return (200, json!({ "data": { "id": "msg_prompt", "sessionID": "ses_test", "type": "user" } }));
        }
        (200, json!({ "data": {} }))
    })
}

/// An app driving a *remote* environment: the rail has switched to `scraping` (id `dev_b`), and
/// the fixture session's model is `anthropic/claude-sonnet`.
fn remote_app() -> App {
    let mut a = app();
    a.opts.local_server = true; // launched here, so the switch is what makes it remote
    a.fleet.env = Some("scraping".into());
    a.fleet.env_id = Some("dev_b".into());
    a
}

/// A turn hook that records each offer and returns immediately. The record is the machine, the
/// session and the model as `provider/id`, so a test can tell *which* model was carried and not just
/// which provider it belongs to.
fn turn_hook(offers: &Arc<Mutex<Vec<(String, String, String)>>>) -> TurnHook {
    let sink = offers.clone();
    TurnHook::new(move |m: &RemoteMachine, session: &str, model: &ModelRef| {
        let record = (m.id.clone(), session.to_string(), format!("{}/{}", model.provider_id, model.id));
        sink.lock().unwrap().push(record);
        Box::pin(async { Ok(()) })
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_prompt_offers_the_drivers_key_once() {
    let log = Log::default();
    let url = serve(prompt_route(Arc::new(Mutex::new(Vec::new()))), log.clone()).await;
    let (tx, mut rx) = unbounded_channel();
    let mut a = remote_app();
    a.tx = tx;
    a.client = crate::api::Client::new(&url, None, "/work/proj");
    session(&mut a);

    let offers: Arc<Mutex<Vec<(String, String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    a.opts.turn = Some(turn_hook(&offers));

    a.paste("hello");
    a.submit("steer");
    drive_until(&mut a, &mut rx, 3000, |_| log.calls().iter().any(|c| c.ends_with("/prompt"))).await;

    assert_eq!(
        offers.lock().unwrap().as_slice(),
        &[("dev_b".to_string(), "ses_test".to_string(), "anthropic/claude-sonnet".to_string())],
        "one offer, naming the machine, the session and the model the driver picked"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_prompt_never_offers_a_key() {
    let log = Log::default();
    let url = serve(prompt_route(Arc::new(Mutex::new(Vec::new()))), log.clone()).await;
    let (tx, mut rx) = unbounded_channel();
    let mut a = app();
    a.opts.local_server = true; // and no fleet switch: this machine
    a.tx = tx;
    a.client = crate::api::Client::new(&url, None, "/work/proj");
    session(&mut a);

    let offers: Arc<Mutex<Vec<(String, String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    a.opts.turn = Some(turn_hook(&offers));

    a.paste("hello");
    a.submit("steer");
    drive_until(&mut a, &mut rx, 3000, |_| log.calls().iter().any(|c| c.ends_with("/prompt"))).await;

    assert!(offers.lock().unwrap().is_empty(), "a local turn uses this machine's own key already");
    assert!(log.calls().iter().any(|c| c.ends_with("/prompt")), "and the prompt is unchanged");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_prompt_without_a_hook_is_unchanged() {
    let log = Log::default();
    let url = serve(prompt_route(Arc::new(Mutex::new(Vec::new()))), log.clone()).await;
    let (tx, mut rx) = unbounded_channel();
    let mut a = remote_app();
    a.tx = tx;
    a.client = crate::api::Client::new(&url, None, "/work/proj");
    session(&mut a);
    // No `opts.turn`: a build that never injected the hook must behave exactly as before.
    assert!(a.opts.turn.is_none());

    a.paste("hello");
    a.submit("steer");
    drive_until(&mut a, &mut rx, 3000, |_| log.calls().iter().any(|c| c.ends_with("/prompt"))).await;

    assert_eq!(log.calls(), ["POST /api/session/ses_test/prompt"], "the prompt is the only request");
    assert!(a.toast.is_none(), "and nothing reports the missing feature");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_offer_is_awaited_before_the_prompt_is_sent() {
    // The offer's own future is held open until the test releases it. If the prompt did not wait
    // for it, the prompt request would reach the server inside that window.
    let seen: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(Vec::new()));
    let log = Log::default();
    let url = serve(prompt_route(seen.clone()), log.clone()).await;
    let (tx, mut rx) = unbounded_channel();
    let mut a = remote_app();
    a.tx = tx;
    a.client = crate::api::Client::new(&url, None, "/work/proj");
    session(&mut a);

    let started = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let (s, r, out) = (started.clone(), release.clone(), seen.clone());
    a.opts.turn = Some(TurnHook::new(move |_: &RemoteMachine, _: &str, _: &ModelRef| {
        let (s, r, out) = (s.clone(), r.clone(), out.clone());
        Box::pin(async move {
            s.store(true, Ordering::SeqCst);
            while !r.load(Ordering::SeqCst) {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            out.lock().unwrap().push("offer");
            Ok(())
        })
    }));

    a.paste("hello");
    a.submit("steer");

    // The offer has started and has not resolved: nothing may have been sent yet.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while !started.load(Ordering::SeqCst) {
        assert!(tokio::time::Instant::now() < deadline, "the offer never started");
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    assert!(seen.lock().unwrap().is_empty(), "the prompt must not be sent while the offer is pending");
    assert!(log.calls().is_empty(), "not even the HTTP request may leave");

    release.store(true, Ordering::SeqCst);
    drive_until(&mut a, &mut rx, 3000, |_| log.calls().iter().any(|c| c.ends_with("/prompt"))).await;

    assert_eq!(seen.lock().unwrap().as_slice(), &["offer", "prompt"], "the offer lands first, the prompt after it");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_offer_does_not_block_the_prompt() {
    let log = Log::default();
    let url = serve(prompt_route(Arc::new(Mutex::new(Vec::new()))), log.clone()).await;
    let (tx, mut rx) = unbounded_channel();
    let mut a = remote_app();
    a.tx = tx;
    a.client = crate::api::Client::new(&url, None, "/work/proj");
    session(&mut a);
    a.opts.turn = Some(TurnHook::new(|_: &RemoteMachine, _: &str, _: &ModelRef| {
        Box::pin(async { Err(anyhow::anyhow!("peer has not opted in")) })
    }));

    a.paste("hello");
    a.submit("steer");
    drive_until(&mut a, &mut rx, 3000, |_| log.calls().iter().any(|c| c.ends_with("/prompt"))).await;

    assert!(log.calls().iter().any(|c| c.ends_with("/prompt")), "the turn still goes out");
    assert!(a.toast.is_none(), "and a peer that declined is not the driver's problem");
}

/// A machine known only by name — `--server`, or a restored workspace — has no address to seal a
/// key to. The offer is skipped silently; the prompt is not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_machine_without_a_relay_id_offers_nothing() {
    let log = Log::default();
    let url = serve(prompt_route(Arc::new(Mutex::new(Vec::new()))), log.clone()).await;
    let (tx, mut rx) = unbounded_channel();
    let mut a = remote_app();
    a.fleet.env_id = None; // named, never resolved: no snapshot entry either
    a.tx = tx;
    a.client = crate::api::Client::new(&url, None, "/work/proj");
    session(&mut a);

    let offers: Arc<Mutex<Vec<(String, String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    a.opts.turn = Some(turn_hook(&offers));

    assert!(a.turn_offer().is_none(), "a name is not an address");

    a.paste("hello");
    a.submit("steer");
    drive_until(&mut a, &mut rx, 3000, |_| log.calls().iter().any(|c| c.ends_with("/prompt"))).await;

    assert!(offers.lock().unwrap().is_empty(), "nothing is sealed to a machine we cannot address");
    assert!(log.calls().iter().any(|c| c.ends_with("/prompt")), "and the prompt still runs, on the peer's own key");
}

/// A recorded relay id is a real address even when the fleet never listed the machine: the id came
/// from the switch, not from a name, so the offer goes out under it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recorded_id_addresses_a_machine_the_snapshot_never_listed() {
    let log = Log::default();
    let url = serve(prompt_route(Arc::new(Mutex::new(Vec::new()))), log.clone()).await;
    let (tx, mut rx) = unbounded_channel();
    let mut a = remote_app();
    a.fleet.env = Some("nowhere".into()); // matches no snapshot entry, and there is none
    a.tx = tx;
    a.client = crate::api::Client::new(&url, None, "/work/proj");
    session(&mut a);

    let offers: Arc<Mutex<Vec<(String, String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    a.opts.turn = Some(turn_hook(&offers));

    a.paste("hello");
    a.submit("steer");
    drive_until(&mut a, &mut rx, 3000, |_| log.calls().iter().any(|c| c.ends_with("/prompt"))).await;

    assert_eq!(
        offers.lock().unwrap().as_slice(),
        &[("dev_b".to_string(), "ses_test".to_string(), "anthropic/claude-sonnet".to_string())],
        "the offer is addressed by the recorded id, not by the name"
    );
}

/// The snapshot is where a name is *allowed* to be used — as a lookup, whose answer carries the
/// relay's own id. That is the normal case and must keep working.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_snapshot_entry_supplies_the_id_when_none_was_recorded() {
    let log = Log::default();
    let url = serve(prompt_route(Arc::new(Mutex::new(Vec::new()))), log.clone()).await;
    let (tx, mut rx) = unbounded_channel();
    let mut a = remote_app();
    a.fleet.env_id = None; // the name is the only handle the switch left behind
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![(
            RemoteMachine { id: "dev_resolved".into(), name: "scraping".into(), online: true, error: None },
            vec![],
        )],
    });
    a.tx = tx;
    a.client = crate::api::Client::new(&url, None, "/work/proj");
    session(&mut a);

    let offers: Arc<Mutex<Vec<(String, String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    a.opts.turn = Some(turn_hook(&offers));

    a.paste("hello");
    a.submit("steer");
    drive_until(&mut a, &mut rx, 3000, |_| log.calls().iter().any(|c| c.ends_with("/prompt"))).await;

    assert_eq!(
        offers.lock().unwrap().as_slice(),
        &[("dev_resolved".to_string(), "ses_test".to_string(), "anthropic/claude-sonnet".to_string())],
        "the snapshot's id is the address, and the name only found the entry"
    );
}

/// The variant is part of the choice, not decoration on the model's name. A local turn persists it
/// on the session row; a remote turn persists nothing, so without it the peer would run the model
/// the caller picked at whatever effort *its* own row holds — the same model, a different answer.
#[test]
fn the_offer_carries_the_variant_the_driver_picked() {
    let mut a = remote_app();
    session(&mut a);
    a.opts.turn = Some(turn_hook(&Arc::new(Mutex::new(Vec::new()))));

    // `default` is the *absence* of a choice, not a variant called `default`: the picker stores it
    // as a sentinel, and putting that string on the wire would ask the peer for a variant that does
    // not exist.
    a.models.set_variant("anthropic/claude-sonnet", Some("default"));
    let (_, _, model) = a.turn_offer().expect("a remote app with a hook has something to offer");
    assert_eq!((model.provider_id.as_str(), model.id.as_str()), ("anthropic", "claude-sonnet"));
    assert_eq!(model.variant, None, "`default` means no choice, and must not travel as a name");

    a.models.set_variant("anthropic/claude-sonnet", Some("high"));
    let (_, _, model) = a.turn_offer().expect("a remote app with a hook has something to offer");
    assert_eq!(
        model.variant.as_deref(),
        Some("high"),
        "the effort the driver picked travels with the model it was picked for"
    );
}
