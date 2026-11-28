//! The model picker on another machine: this PC's models ∪ the environment's (`plan/control-plane`
//! Phase B). The list is driven through `model_dialog` — the real picker path — and inspected as
//! the `Select` it produced, so a merge that never reaches the dialog fails these tests.

use super::local_models::{FROM_THIS_PC, LocalModels, PROVENANCE, merge_models};
use super::tests::{app, session};
use super::*;
use crate::ui::dialog::{Body, Outcome};
use serde_json::json;

fn model(provider: &str, id: &str, name: &str, price: f64) -> ModelInfo {
    let mut v = json!({ "id": id, "providerID": provider, "name": name, "status": "active", "enabled": true });
    v["cost"] = json!([{ "input": price, "output": price }]);
    serde_json::from_value(v).unwrap()
}

/// An app on another machine: launched against a local server (`local_server: true`, as every
/// managed launch is) but switched to a peer, which is the state `on_this_machine` must reject.
fn remote_app() -> App {
    let mut a = app();
    a.fleet.env = Some("scraping".into());
    a.fleet.env_id = Some("dev_b".into());
    a.opts.local_server = true;
    a
}

/// The option `(title, value, description, disabled)` list of the open picker.
fn options(a: &App) -> Vec<(String, String, String, bool)> {
    let d = a.dialogs.last().expect("the picker is open");
    let Body::Select(s) = &d.body else { panic!("the picker is not a select") };
    s.options.iter().map(|o| (o.title.clone(), o.value.clone(), o.description.clone().unwrap_or_default(), o.disabled)).collect()
}

fn values(a: &App) -> Vec<String> {
    options(a).into_iter().map(|o| o.1).collect()
}

fn row(a: &App, value: &str) -> (String, String, String, bool) {
    options(a).into_iter().find(|o| o.1 == value).unwrap_or_else(|| panic!("{value} is not in the picker: {:?}", values(a)))
}

// ---- the merge itself --------------------------------------------------------------------------

#[test]
fn a_shared_model_keeps_the_environments_metadata() {
    // The env is what executes a remote turn, so its cost is the one that applies. Only provenance
    // could differ, and for a shared model there is none.
    let merged = merge_models(vec![model("hms1", "m", "Shared", 3.0)], vec![model("hms1", "m", "Shared", 99.0), model("cantrust", "c", "Elsewhere", 1.0)]);
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].cost[0].input, 3.0, "the env's entry wins for a model both sides have");
    assert!(merged[0].extra.get(PROVENANCE).is_none(), "a shared model is not marked");
    assert_eq!(merged[1].provider_id, "cantrust");
    assert_eq!(merged[1].extra[PROVENANCE], json!(FROM_THIS_PC));
}

// ---- a remote session's picker -----------------------------------------------------------------

#[test]
fn a_model_only_on_this_pc_is_in_the_pickers_list() {
    let mut a = remote_app();
    let sid = session(&mut a);
    a.store.location_mut("/work/proj").models = Some(vec![model("anthropic", "claude-sonnet", "Claude Sonnet", 3.0)]);
    a.local_models.models = Some(vec![model("cantrust", "deepseek", "DeepSeek via Cantrust", 0.0)]);

    a.run_command("model.list", None);

    let env = row(&a, "anthropic/claude-sonnet");
    assert_eq!(env.2, "", "a model the env has is not marked");
    let pc = row(&a, "cantrust/deepseek");
    assert_eq!(pc.2, "· from this PC");
    assert!(!pc.3, "a PC-only model must be selectable, not disabled");
    assert_eq!(a.model_selection.len(), 0, "only opening the picker does nothing to {sid}");
}

#[test]
fn a_model_on_both_sides_is_listed_exactly_once() {
    let mut a = remote_app();
    session(&mut a);
    a.store.location_mut("/work/proj").models = Some(vec![model("hms1", "m", "Shared", 3.0)]);
    a.local_models.models = Some(vec![model("hms1", "m", "Shared", 99.0)]);

    a.run_command("model.list", None);

    let shared: Vec<String> = values(&a).into_iter().filter(|v| v == "hms1/m").collect();
    assert_eq!(shared.len(), 1, "{:?}", values(&a));
    // And the row carries the env's metadata, which is what will execute there.
    assert_eq!(a.picker_models()[0].cost[0].input, 3.0);
}

#[test]
fn a_model_only_on_the_environment_is_still_listed_and_selectable() {
    let mut a = remote_app();
    session(&mut a);
    a.store.location_mut("/work/proj").models = Some(vec![model("opencode", "pickle", "Big Pickle", 0.0)]);
    a.local_models.models = Some(vec![model("cantrust", "deepseek", "DeepSeek", 0.0)]);

    a.run_command("model.list", None);

    let env = row(&a, "opencode/pickle");
    assert_eq!(env.2, "");
    assert!(!env.3);
    assert_eq!(values(&a).len(), 2);
}

#[test]
fn selecting_a_pc_only_model_records_it_locally() {
    let mut a = remote_app();
    session(&mut a);
    a.store.location_mut("/work/proj").models = Some(vec![model("anthropic", "claude-sonnet", "Claude Sonnet", 3.0)]);
    a.local_models.models = Some(vec![model("cantrust", "deepseek", "DeepSeek", 0.0)]);

    a.run_command("model.list", None);
    let value = row(&a, "cantrust/deepseek").1;
    a.dialog_outcome(Outcome::Select(value));

    assert!(a.dialogs.is_empty(), "choosing closes the picker");
    let m = a.model_selection.get("ses_test:build").expect("the choice is recorded for the session and agent");
    assert_eq!((m.provider_id.as_str(), m.id.as_str()), ("cantrust", "deepseek"));
    // And it is what the next turn resolves: the local record outranks the session's own model.
    assert_eq!(a.current_model().map(|m| format!("{}/{}", m.provider_id, m.id)).as_deref(), Some("cantrust/deepseek"));
}

#[test]
fn a_pc_only_model_is_valid_for_sending_on_a_remote_session() {
    // The picker offers it, so `prompt` must not reject it as "not available in this location".
    let mut a = remote_app();
    session(&mut a);
    a.store.location_mut("/work/proj").models = Some(vec![model("anthropic", "claude-sonnet", "Claude Sonnet", 3.0)]);
    a.local_models.models = Some(vec![model("cantrust", "deepseek", "DeepSeek", 0.0)]);

    assert!(a.model_valid(&ModelRef { provider_id: "cantrust".into(), id: "deepseek".into(), variant: None }));
}

// ---- a local session's picker is untouched -----------------------------------------------------

#[test]
fn the_local_picker_never_merges_this_pcs_catalog() {
    // On this machine the env's list *is* this PC's list. Even with a hook and a cached local
    // catalog, the picker must be exactly what it was before the merge existed: same rows, same
    // order, no provenance markers.
    let mut a = app();
    // A normal managed launch: the server runs here, so this app *is* on this machine.
    a.opts.local_server = true;
    session(&mut a);
    a.store.location_mut("/work/proj").models = Some(vec![model("anthropic", "claude-sonnet", "Claude Sonnet", 3.0), model("opencode", "pickle", "Big Pickle", 0.0)]);
    a.local_models.hook = Some(LocalModels::new(|| Box::pin(async { Ok(Vec::new()) })));
    // A catalog this PC reports that differs from the env's: on this machine it must be ignored.
    a.local_models.models = Some(vec![model("cantrust", "deepseek", "DeepSeek", 0.0)]);

    assert!(a.on_this_machine());
    assert_eq!(a.picker_models().len(), 2, "the local catalog contributed nothing");

    a.run_command("model.list", None);
    let mut got = values(&a);
    got.sort();
    assert_eq!(got, ["anthropic/claude-sonnet", "opencode/pickle"]);
    assert!(options(&a).iter().all(|o| o.2.is_empty()), "no provenance noise locally: {:?}", options(&a));
}

/// The brief's item 5, taken literally: **byte-identical**, not merely "the same set". A picker
/// rendered by an app that *could* merge (a hook is injected and a local catalog is cached) must
/// produce the same options, in the same order, with the same title/value/description/category/
/// footer/disabled, as one that has no merge machinery at all — the pre-Phase-B state.
#[test]
fn the_local_pickers_options_are_byte_identical_to_the_pre_merge_picker() {
    let models = || vec![model("anthropic", "claude-sonnet", "Claude Sonnet", 3.0), model("opencode", "pickle", "Big Pickle", 0.0), model("anthropic", "opus", "Opus", 15.0)];

    // After Phase B, on this machine, with everything the merge could use present.
    let mut after = app();
    after.opts.local_server = true;
    session(&mut after);
    after.store.location_mut("/work/proj").models = Some(models());
    after.local_models.hook = Some(LocalModels::new(|| Box::pin(async { Ok(Vec::new()) })));
    after.local_models.models = Some(vec![model("cantrust", "deepseek", "DeepSeek", 0.0)]);
    after.run_command("model.list", None);

    // Before Phase B: no hook, no cached catalog, nothing to merge.
    let mut before = app();
    before.opts.local_server = true;
    session(&mut before);
    before.store.location_mut("/work/proj").models = Some(models());
    assert!(before.local_models.hook.is_none() && before.local_models.models.is_none());
    before.run_command("model.list", None);

    let full = |a: &App| -> Vec<(String, String, Option<String>, Option<String>, Option<String>, bool)> {
        let d = a.dialogs.last().expect("the picker is open");
        let Body::Select(s) = &d.body else { panic!("the picker is not a select") };
        s.options.iter().map(|o| (o.title.clone(), o.value.clone(), o.description.clone(), o.category.clone(), o.footer.clone(), o.disabled)).collect()
    };
    assert_eq!(full(&after), full(&before), "a local session's picker is untouched by Phase B");
    assert!(!full(&after).is_empty(), "and the comparison is not vacuous");
}

#[test]
fn on_this_machine_the_local_models_hook_is_not_asked() {
    // No request, no state: `local_models_refresh` is a no-op where the two lists are the same.
    let mut a = app();
    a.opts.local_server = true;
    a.local_models.hook = Some(LocalModels::new(|| Box::pin(async { panic!("the hook must not run on this machine") })));
    a.local_models_refresh();
    assert!(!a.local_models.loading);
    assert!(a.local_models.models.is_none());
}

/// The fetch shape is unchanged: **one** request when the picker opens, none while the user types.
/// Filtering is a local operation on the option list (`dialog_outcome(Outcome::Filter)` only flips
/// `disabled` flags), so it must not reach the hook — an extra round trip per keystroke would put
/// a request on the typing path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_picker_fetches_once_on_open_and_never_per_keystroke() {
    use super::catchup227_tests::drive_until;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut a = remote_app();
    a.tx = tx;
    session(&mut a);
    a.store.location_mut("/work/proj").models = Some(vec![model("anthropic", "claude-sonnet", "Claude Sonnet", 3.0)]);
    a.local_models.hook = Some(LocalModels::new(move || {
        let counted = counted.clone();
        Box::pin(async move {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(vec![model("cantrust", "deepseek", "DeepSeek", 0.0)])
        })
    }));

    a.run_command("model.list", None);
    // The hook runs on the app's runtime; wait for the answer to be applied.
    drive_until(&mut a, &mut rx, 3000, |app| app.local_models.models.is_some()).await;
    assert!(a.local_models.models.is_some(), "the open's fetch landed");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "opening the picker asks once");

    // Typing into the picker: a filter change per character, as the editor would emit.
    for f in ["d", "de", "dee", "deep"] {
        a.dialog_outcome(Outcome::Filter(f.to_string()));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1, "no fetch per keystroke");

    // Reopening asks again — the catalog is deliberately not cached across opens (a provider
    // signed in while sitting on a peer must show up), which is the one fetch this design keeps.
    a.run_command("model.list", None);
    drive_until(&mut a, &mut rx, 3000, |app| !app.local_models.loading && app.local_models.models.is_some()).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2, "each open asks once, and only once");
}

// ---- the injected hook, end to end -------------------------------------------------------------

/// A `GET /api/model` server that records nothing and answers with `models`.
async fn models_server(models: serde_json::Value) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let models = models.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let _ = sock.read(&mut buf).await;
                let body = json!({ "location": { "directory": "/work/proj" }, "data": models }).to_string();
                let resp = format!("HTTP/1.1 200 X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    url
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_the_picker_on_a_peer_asks_this_pc_and_adds_its_models() {
    let url = models_server(json!([{ "id": "deepseek", "providerID": "cantrust", "name": "DeepSeek", "status": "active", "cost": [{ "input": 1, "output": 1 }] }])).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut a = remote_app();
    a.tx = tx;
    session(&mut a);
    a.store.location_mut("/work/proj").models = Some(vec![model("anthropic", "claude-sonnet", "Claude Sonnet", 3.0)]);
    let directory = "/work/proj".to_string();
    let hook = {
        let (url, directory) = (url.clone(), directory.clone());
        LocalModels::new(move || {
            let (url, directory) = (url.clone(), directory.clone());
            Box::pin(async move {
                let c = crate::api::Client::new(&url, None, &directory);
                c.models(Some(&directory)).await
            })
        })
    };
    a.local_models.hook = Some(hook);

    a.run_command("model.list", None);
    // The dialog opens on the env's list at once; the fetch fills it in.
    assert_eq!(values(&a), ["anthropic/claude-sonnet"]);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(3000);
    while a.local_models.models.is_none() {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(AppMsg::Apply(f))) => f(&mut a),
            _ => break,
        }
    }

    assert!(a.local_models.models.is_some(), "the hook's answer was never applied");
    // The picker on screen was rebuilt in place, without the user reopening it.
    let pc = row(&a, "cantrust/deepseek");
    assert_eq!(pc.2, "· from this PC");
    assert_eq!(values(&a).len(), 2);
}

// ---- the refresh keeps the dialog's own state --------------------------------------------------

#[test]
fn a_rebuild_keeps_the_filter_and_the_highlighted_row() {
    let mut a = remote_app();
    session(&mut a);
    a.store.location_mut("/work/proj").models = Some(vec![model("anthropic", "claude-sonnet", "Claude Sonnet", 3.0)]);
    a.run_command("model.list", None);
    {
        let sel = a.dialogs.last_mut().and_then(|d| d.sel()).unwrap();
        sel.set_filter("claude".into());
        sel.selected = 0;
    }
    let before = a.dialogs.last_mut().and_then(|d| d.sel()).map(|s| (s.filter.clone(), s.selected_value())).unwrap();

    a.adopt_local_models(vec![model("cantrust", "deepseek", "DeepSeek", 0.0)]);

    let sel = a.dialogs.last().and_then(|d| match &d.body {
        Body::Select(s) => Some(s),
        _ => None,
    }).unwrap();
    assert_eq!((sel.filter.clone(), sel.selected_value()), before.clone(), "the filter and the row survive");
    assert_eq!(values(&a).len(), 2, "and the new model is there, filtered out of view");
}

#[test]
fn a_non_model_dialog_is_left_alone_by_the_refresh() {
    let mut a = remote_app();
    a.run_command("session.list", None);
    let purpose = a.dialogs.last().map(|d| d.purpose.clone());
    a.adopt_local_models(vec![model("cantrust", "deepseek", "DeepSeek", 0.0)]);
    assert_eq!(a.dialogs.last().map(|d| d.purpose.clone()), purpose, "the settings dialog was not replaced by a picker");
    assert!(a.local_models.models.is_some(), "the catalog is still remembered");
}

// ---- the picker and the turn agree -------------------------------------------------------------

/// The whole point of the merge: the model is pickable **and** the turn that follows carries its
/// credential to the peer. Phase A1's hook takes a provider name, so recording the choice without
/// offering that provider's key would leave the peer running on its own config — the picker would
/// be telling the truth about the list and lying about what happens next.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selecting_a_pc_only_model_offers_its_credential_on_the_turn() {
    use super::catchup227_tests::{Log, drive_until, serve};
    use super::fleet::{RemoteMachine, TurnHook};
    use std::sync::{Arc, Mutex};

    let log = Log::default();
    let url = serve(
        Arc::new(|method: &str, path: &str| -> (u16, serde_json::Value) {
            if method == "POST" && path.ends_with("/prompt") {
                return (200, json!({ "data": { "id": "msg_prompt", "sessionID": "ses_test", "type": "user" } }));
            }
            (200, json!({ "data": {} }))
        }),
        log.clone(),
    )
    .await;
    let (tx, mut rx) = unbounded_channel();
    let mut a = remote_app();
    a.tx = tx;
    a.client = crate::api::Client::new(&url, None, "/work/proj");
    session(&mut a);
    a.store.location_mut("/work/proj").models = Some(vec![model("anthropic", "claude-sonnet", "Claude Sonnet", 3.0)]);
    a.local_models.models = Some(vec![model("cantrust", "deepseek", "DeepSeek", 0.0)]);

    let offers: Arc<Mutex<Vec<(String, String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = offers.clone();
    a.opts.turn = Some(TurnHook::new(move |m: &RemoteMachine, session: &str, model: &ModelRef| {
        let record = (m.id.clone(), session.to_string(), format!("{}/{}", model.provider_id, model.id));
        let sink = sink.clone();
        Box::pin(async move {
            sink.lock().unwrap().push(record);
            Ok(())
        })
    }));

    // Pick it the way a user does: the real dialog, then its outcome.
    a.run_command("model.list", None);
    let value = row(&a, "cantrust/deepseek").1;
    a.dialog_outcome(Outcome::Select(value));

    a.paste("hello");
    a.submit("steer");
    drive_until(&mut a, &mut rx, 3000, |_| log.calls().iter().any(|c| c.ends_with("/prompt"))).await;

    assert_eq!(
        offers.lock().unwrap().as_slice(),
        &[("dev_b".to_string(), "ses_test".to_string(), "cantrust/deepseek".to_string())],
        "the offer names the machine, the session and the picked model itself"
    );
    assert!(log.calls().iter().any(|c| c.ends_with("/prompt")), "and the prompt goes out");
}

/// The other side of the same coin: a model only the environment has still offers a credential
/// under **its** provider, unchanged from before the merge.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selecting_an_env_only_model_offers_its_own_provider() {
    use super::catchup227_tests::{Log, drive_until, serve};
    use super::fleet::{RemoteMachine, TurnHook};
    use std::sync::{Arc, Mutex};

    let log = Log::default();
    let url = serve(
        Arc::new(|method: &str, path: &str| -> (u16, serde_json::Value) {
            if method == "POST" && path.ends_with("/prompt") {
                return (200, json!({ "data": { "id": "msg_prompt", "sessionID": "ses_test", "type": "user" } }));
            }
            (200, json!({ "data": {} }))
        }),
        log.clone(),
    )
    .await;
    let (tx, mut rx) = unbounded_channel();
    let mut a = remote_app();
    a.tx = tx;
    a.client = crate::api::Client::new(&url, None, "/work/proj");
    session(&mut a);
    a.store.location_mut("/work/proj").models = Some(vec![model("opencode", "pickle", "Big Pickle", 0.0)]);
    a.local_models.models = Some(vec![model("cantrust", "deepseek", "DeepSeek", 0.0)]);

    let offers: Arc<Mutex<Vec<(String, String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = offers.clone();
    a.opts.turn = Some(TurnHook::new(move |m: &RemoteMachine, session: &str, model: &ModelRef| {
        let record = (m.id.clone(), session.to_string(), format!("{}/{}", model.provider_id, model.id));
        let sink = sink.clone();
        Box::pin(async move {
            sink.lock().unwrap().push(record);
            Ok(())
        })
    }));

    a.run_command("model.list", None);
    let value = row(&a, "opencode/pickle").1;
    a.dialog_outcome(Outcome::Select(value));

    a.paste("hello");
    a.submit("steer");
    drive_until(&mut a, &mut rx, 3000, |_| log.calls().iter().any(|c| c.ends_with("/prompt"))).await;

    assert_eq!(
        offers.lock().unwrap().as_slice(),
        &[("dev_b".to_string(), "ses_test".to_string(), "opencode/pickle".to_string())],
        "an env-only model keeps offering itself"
    );
}
