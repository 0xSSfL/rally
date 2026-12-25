//! Multi-environment groundwork (the design notes, M1–M3).
//!
//! These pin the three invisible steps that make more than one machine expressible in the model:
//! a route names its machine (M1), each machine has its own store and focus moves between them
//! without crossing ids (M2), and an event is applied to the store of the machine that sent it, not
//! to whichever one is focused (M3). Nothing here changes what the user sees; the assertions are on
//! the model, which is exactly what M4–M6 will build on.

use super::tests::app;
use super::*;
use crate::api::types::SessionInfo;

fn session_on(id: &str, dir: &str, title: &str) -> SessionInfo {
    SessionInfo {
        id: id.into(),
        title: Some(title.into()),
        location: crate::api::types::LocationRef { directory: dir.into(), workspace_id: None },
        ..Default::default()
    }
}

/// M1: a route carries the machine, and the app starts on the local one.
#[test]
fn the_starting_route_addresses_the_local_machine() {
    let a = app();
    assert!(a.host.is_local(), "the TUI starts on the machine it was launched against");
    assert_eq!(a.host.key(), crate::api::HostKey::local());
    // A session opened on the focused machine names exactly that machine.
    let r = a.session_route("ses_one");
    assert_eq!(r, Route::Session(a.host.clone(), "ses_one".into()));
    assert_eq!(a.route_host().key(), a.host.key(), "no session route reports the focused host");
}

/// M1: the focused host is the one `App::client` and `App::store` resolve to.
#[test]
fn focusing_a_machine_moves_the_client_and_the_store() {
    let mut a = app();
    let local_client_gen = a.client.generation();
    let b = Host::new(Some("dev_b".into()), "buildbox");
    a.focus_host(&b, None, Some("/srv/scrape"));
    assert_eq!(a.host, b, "the app is on the machine it focused");
    assert_eq!(a.opts.directory, "/srv/scrape", "the focused machine's directory is the one in use");
    assert_eq!(a.store.directory, "/srv/scrape", "and so is the store's");
    // The local machine keeps its own store and its own client while it is not focused.
    assert!(a.stores.contains_key(&crate::api::HostKey::local()), "leaving a machine keeps its store");
    assert_eq!(a.host_dirs.get(&crate::api::HostKey::local()).map(String::as_str), Some("/work/proj"));
    // Coming back takes the store back out, and the client it was on is unchanged.
    a.focus_host(&Host::local(fleet::LOCAL_MACHINE), None, None);
    assert!(a.host.is_local());
    assert_eq!(a.client.generation(), local_client_gen, "the local client never moved");
    assert!(!a.stores.contains_key(&crate::api::HostKey::local()), "the focused store lives in App::store");
}

/// M2: two machines' stores hold their own sessions and neither can see the other's.
#[test]
fn two_stores_do_not_cross_ids() {
    let mut a = app();
    a.store.remember(session_on("ses_shared", "/work/proj", "on work"));
    let b = Host::new(Some("dev_b".into()), "buildbox");
    a.focus_host(&b, None, Some("/srv/scrape"));
    // Same id, different content: ids are not a routing key, the host is.
    a.store.remember(session_on("ses_shared", "/srv/scrape", "on buildbox"));
    a.store.remember(session_on("ses_only_scraping", "/srv/scrape", "buildbox only"));

    let here = a.store_for(&b).expect("the focused machine has a store");
    assert_eq!(here.session("ses_shared").unwrap().title.as_deref(), Some("on buildbox"));
    let work = a.store_for(&Host::local(fleet::LOCAL_MACHINE)).expect("the machine left keeps its store");
    assert_eq!(work.session("ses_shared").unwrap().title.as_deref(), Some("on work"), "the other machine's view is untouched");
    assert!(work.session("ses_only_scraping").is_none(), "a session on buildbox is not on work");

    // Back on work, `App::store` is work's store again, not buildbox's.
    a.focus_host(&Host::local(fleet::LOCAL_MACHINE), None, None);
    assert_eq!(a.store.session("ses_shared").unwrap().title.as_deref(), Some("on work"));
    assert!(a.store.session("ses_only_scraping").is_none());
}

/// M3: an event addressed to another machine updates that machine's store and never the focused one.
#[test]
fn an_event_for_another_machine_lands_only_in_its_store() {
    let mut a = app();
    a.store.remember(session_on("ses_w", "/work/proj", "work chat"));
    a.store.remember(session_on("ses_x", "/work/proj", "work other"));
    let b = Host::new(Some("dev_b".into()), "buildbox");
    a.focus_host(&b, None, Some("/srv/scrape"));
    a.store.remember(session_on("ses_s", "/srv/scrape", "buildbox chat"));
    let focused_before = a.store.sessions.len();

    // A rename for a session that exists on work, delivered from work while buildbox is focused.
    let ev = perf::ev("session.renamed", serde_json::json!({ "sessionID": "ses_w", "title": "renamed on work" }));
    a.on_event(crate::api::HostKey::local(), ev);

    assert_eq!(a.store.sessions.len(), focused_before, "the focused store gained nothing");
    assert!(a.store.session("ses_w").is_none(), "work's session was not read into buildbox's store");
    let work = a.store_for(&Host::local(fleet::LOCAL_MACHINE)).expect("work keeps its store");
    assert_eq!(work.session("ses_w").unwrap().title.as_deref(), Some("renamed on work"), "work's store learned the rename");
}

/// M3: an event for the focused machine still goes through the ordinary path.
#[test]
fn an_event_for_the_focused_machine_is_applied_here() {
    let mut a = app();
    a.store.remember(session_on("ses_here", "/work/proj", "before"));
    let ev = perf::ev("session.renamed", serde_json::json!({ "sessionID": "ses_here", "title": "after" }));
    a.on_event(crate::api::HostKey::local(), ev);
    assert_eq!(a.store.session("ses_here").map(|s| s.title.clone().unwrap()), Some("after".into()));
}

/// M1: `Host` folds the fleet's empty id into "here", so two spellings cannot become two hosts.
#[test]
fn an_empty_id_is_this_machine() {
    assert_eq!(Host::new(Some(String::new()), "this machine"), Host::local("this machine"));
    assert!(Host::new(None, "x").is_local());
    assert!(!Host::new(Some("dev_b".into()), "x").is_local());
    assert_eq!(Host::new(Some("dev_b".into()), "a").key(), Host::new(Some("dev_b".into()), "b").key(), "the name does not address a machine");
}

// ---- M4: opening a remote chat is a focus, not a move --------------------------------------

/// Mint a client for `host` the way `open_remote_tab` does when the machine was reached before, so
/// the synchronous path runs in a test with no relay and no runtime.
fn reachable(a: &mut App, host: &Host) {
    let c = crate::api::Client::new("http://127.0.0.1:1", None, "");
    a.clients.insert(host.key(), c);
}

fn buildbox() -> Host {
    Host::new(Some("dev_b".into()), "buildbox")
}

/// M4: two machines' tabs sit in one list and both survive a focus change.
#[test]
fn two_machines_tabs_coexist_and_survive_a_focus_change() {
    let mut a = app();
    a.store.remember(session_on("ses_work", "/work/proj", "work chat"));
    a.set_tabs(&["ses_work"]);
    let b = buildbox();
    reachable(&mut a, &b);
    a.focus_host(&b, None, Some("/srv/scrape"));
    a.store.remember(session_on("ses_scr", "/srv/scrape", "buildbox chat"));
    a.set_tabs(&["ses_scr"]);

    assert_eq!(a.tabs.len(), 2, "both machines' tabs are open at once");
    // On buildbox, only its own tab is "here".
    assert_eq!(a.focused_tab_ids(), vec!["ses_scr".to_string()]);
    assert!(a.has_tab("ses_scr"));
    assert!(!a.has_tab("ses_work"), "a work tab is not a tab of this machine");

    // Focus back to work: its tab is the one that resolves here, and buildbox's is untouched.
    a.focus_host(&Host::local(fleet::LOCAL_MACHINE), None, None);
    assert_eq!(a.focused_tab_ids(), vec!["ses_work".to_string()]);
    assert!(a.tabs.iter().any(|t| t.id == "ses_scr" && t.host.key() == b.key()), "buildbox's tab is still listed");
}

/// M4: opening a remote chat keeps the other machine's store, tabs and drafts.
#[test]
fn opening_a_remote_chat_leaves_the_other_machine_intact() {
    let mut a = app();
    // Tabs on: opening a chat is what makes a tab, and the point is that it lands on *its* machine.
    a.config = crate::config::Config::from_value(serde_json::json!({ "tabs": { "mode": "on" }, "animations": false }));
    a.store.remember(session_on("ses_work", "/work/proj", "work chat"));
    a.set_tabs(&["ses_work"]);
    a.put_draft("ses_work", crate::state::PromptInfo::default());
    a.view_mut_of("ses_work").scroll_from_bottom = 12;

    let b = buildbox();
    reachable(&mut a, &b);
    // The peer's session is known (its list already landed), so the open is synchronous.
    a.stores.clear();
    let mut store = crate::store::Store::new("/srv/scrape");
    store.remember(session_on("ses_scr", "/srv/scrape", "buildbox chat"));
    a.stores.insert(b.key(), store);

    a.open_remote_tab(&super::fleet::RemoteMachine { id: "dev_b".into(), name: "buildbox".into(), online: true, error: None }, "ses_scr");

    // We are now on buildbox, with its chat open.
    assert_eq!(a.host.key(), b.key());
    assert_eq!(a.route, Route::Session(b.clone(), "ses_scr".into()));
    // Work's view is exactly as it was left.
    let work = a.store_for(&Host::local(fleet::LOCAL_MACHINE)).expect("work keeps its store");
    assert!(work.session("ses_work").is_some(), "work's store survived the open");
    let work_key = Host::local(fleet::LOCAL_MACHINE).key();
    // The tab list is fleet-wide: work's tab is still in it, addressed to work, not swapped out.
    assert!(a.tabs.iter().any(|t| t.host.key() == work_key && t.id == "ses_work"), "work's tab was kept in the one list");
    assert!(a.drafts.get(&(work_key.clone(), "ses_work".into())).is_some(), "work's draft was not thrown away");
    assert_eq!(a.views.get(&(work_key, "ses_work".into())).map(|v| v.scroll_from_bottom), Some(12), "work's scroll survived");
    // And buildbox's chat became a tab of its own machine, not work's.
    assert!(a.tabs.iter().any(|t| t.id == "ses_scr" && t.host.key() == b.key()));
}

/// M4: a route naming an unfocused host focuses it before anything reads a store.
#[test]
fn a_route_for_an_unfocused_host_focuses_it() {
    let mut a = app();
    a.store.remember(session_on("ses_work", "/work/proj", "work chat"));
    let b = buildbox();
    reachable(&mut a, &b);
    let mut store = crate::store::Store::new("/srv/scrape");
    store.remember(session_on("ses_scr", "/srv/scrape", "buildbox chat"));
    a.stores.insert(b.key(), store);

    a.navigate(Route::Session(b.clone(), "ses_scr".into()));
    assert_eq!(a.host.key(), b.key(), "the route's machine is now the focused one");
    assert_eq!(a.session().map(|s| s.title.clone().unwrap()), Some("buildbox chat".into()), "the id resolved in *that* machine's store");
}

/// M4: a route for a machine with no client is refused, never read from the focused store.
#[test]
fn a_route_for_a_machine_without_a_client_is_refused() {
    let mut a = app();
    a.store.remember(session_on("ses_shared", "/work/proj", "work chat"));
    let before = a.route.clone();
    // No client was ever minted for this machine: its endpoint is unknown.
    a.navigate(Route::Session(Host::new(Some("dev_unknown".into()), "ghost"), "ses_shared".into()));
    assert_eq!(a.route, before, "the route did not move");
    assert!(a.host.is_local(), "and focus stayed where it was");
}

// ---- M5: focus is a swap, and the rail has a keyboard cursor --------------------------------

/// A switch through the environment row keeps the machine being left exactly as it was.
#[test]
fn focusing_another_machine_keeps_the_one_left_behind() {
    let mut a = app();
    a.config = crate::config::Config::from_value(serde_json::json!({ "tabs": { "mode": "on", "fleet": true }, "animations": false }));
    a.fleet.hook = Some(super::fleet::FleetSource::new(|| Box::pin(async { Ok(super::fleet::FleetSnapshot::default()) })));
    a.fleet.snapshot = Some(super::fleet::FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![
            super::fleet::RemoteMachine { id: "dev_local".into(), name: "laptop".into(), online: true, error: None },
            super::fleet::RemoteMachine { id: "dev_b".into(), name: "buildbox".into(), online: true, error: None },
        ]
        .into_iter()
        .map(|m| (m, vec![]))
        .collect(),
    });
    a.store.remember(session_on("ses_work", "/work/proj", "work chat"));
    a.set_tabs(&["ses_work"]);
    a.view_mut_of("ses_work").scroll_from_bottom = 9;
    a.put_draft("ses_work", crate::state::PromptInfo { text: "half typed".into(), ..Default::default() });

    let b = buildbox();
    let c = crate::api::Client::new("http://127.0.0.1:1", None, "");
    a.clients.insert(b.key(), c);
    a.focus_host(&b, None, Some("/srv/scrape"));

    // Nothing of the machine we left was cleared: its store, tab, scroll and draft are still here.
    let work = a.store_for(&Host::local(fleet::LOCAL_MACHINE)).expect("work keeps its store");
    assert!(work.session("ses_work").is_some(), "the store survived the focus change");
    assert!(a.tabs.iter().any(|t| t.id == "ses_work"), "the tab survived");
    let work_key = Host::local(fleet::LOCAL_MACHINE).key();
    assert_eq!(a.views.get(&(work_key.clone(), "ses_work".into())).map(|v| v.scroll_from_bottom), Some(9), "scroll survived");
    assert_eq!(a.drafts.get(&(work_key, "ses_work".into())).map(|d| d.text.as_str()), Some("half typed"), "draft survived");
    // And the machine we entered has its own, empty view.
    assert!(a.view_of("ses_work").is_none(), "work's scroll is not buildbox's");
    assert!(a.draft("ses_work").is_none(), "nor is its draft");
}

/// The rail's keyboard cursor: the binding focuses it, `j` moves, `enter` opens a remote chat.
#[test]
fn the_rail_key_reaches_a_remote_chat() {
    let mut a = app();
    a.config = crate::config::Config::from_value(serde_json::json!({ "tabs": { "mode": "on", "fleet": true }, "animations": false }));
    a.fleet.hook = Some(super::fleet::FleetSource::new(|| Box::pin(async { Ok(super::fleet::FleetSnapshot::default()) })));
    a.fleet.snapshot = Some(super::fleet::FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![super::fleet::RemoteMachine { id: "dev_b".into(), name: "buildbox".into(), online: true, error: None }]
            .into_iter()
            .map(|m| (m, vec![]))
            .collect(),
    });
    // The peer's chat, from the snapshot it reported — what the rail draws.
    a.fleet.snapshot.as_mut().unwrap().machines[0].1.push(super::fleet::RemoteSession {
        session: SessionInfo {
            id: "ses_remote".into(),
            title: Some("Remote chat".into()),
            time: crate::api::types::SessionTime { created: 1, updated: 2, idle: Some(2), viewed: Some(0), ..Default::default() },
            ..Default::default()
        },
        pending: vec![],
    });
    // One local chat, so the rail has a row above the remote one.
    a.store.remember(session_on("ses_here", "/work/proj", "here"));
    a.store.active.insert("ses_here".into(), true);
    a.clients.insert(buildbox().key(), crate::api::Client::new("http://127.0.0.1:1", None, ""));

    // `alt+r` focuses the rail (the binding is `fleet.rail`).
    a.on_key(crate::keymap::Stroke { meta: true, ..crate::keymap::Stroke::key("r") });
    assert!(a.fleet.focus, "the rail owns the keyboard now");

    // Walk down to the remote chat (the rail's rows are the local chat, then the peer's) and open it.
    for _ in 0..4 {
        let groups = a.fleet_groups();
        let rows = super::fleet::fleet_rows(&groups);
        let selectable = super::fleet::selectable_rows(&rows);
        let at = selectable.get(a.fleet.selected).copied().map(|r| rows[r].clone());
        if matches!(&at, Some(super::fleet::FleetRow::Chat(g, c)) if groups[*g].chats[*c].id == "ses_remote") {
            break;
        }
        a.on_key(crate::keymap::Stroke::key("j"));
    }
    a.on_key(crate::keymap::Stroke::key("return"));

    assert!(!a.fleet.focus, "opening a chat gives the keyboard back");
    assert!(
        matches!(&a.route, Route::Session(host, id) if id == "ses_remote" && host.id.as_deref() == Some("dev_b")),
        "the remote chat opened on its own machine, got {:?}",
        a.route
    );
    assert_eq!(a.host.key(), buildbox().key(), "and focus followed it there");
}

/// `alt+r` twice hands the keyboard back to the prompt.
#[test]
fn the_rail_key_escapes_back_to_the_editor() {
    let mut a = app();
    a.config = crate::config::Config::from_value(serde_json::json!({ "tabs": { "mode": "on", "fleet": true }, "animations": false }));
    a.fleet.hook = Some(super::fleet::FleetSource::new(|| Box::pin(async { Ok(super::fleet::FleetSnapshot::default()) })));
    a.on_key(crate::keymap::Stroke { meta: true, ..crate::keymap::Stroke::key("r") });
    assert!(a.fleet.focus);
    a.on_key(crate::keymap::Stroke::key("escape"));
    assert!(!a.fleet.focus, "escape leaves the rail");
    a.on_key(crate::keymap::Stroke::key("x"));
    assert_eq!(a.editor.text, "x", "the prompt receives text again");
}

/// Opening a chat on a machine whose list has not landed yet is remembered, then opened once the
/// peer proves it has it — never routed blind, never silently dropped.
#[test]
fn a_chat_opened_before_its_machines_list_opens_when_the_list_arrives() {
    let mut a = app();
    a.config = crate::config::Config::from_value(serde_json::json!({ "tabs": { "mode": "on", "fleet": true }, "animations": false }));
    let b = buildbox();
    reachable(&mut a, &b);
    // The rail drew the chat from the snapshot, but this machine's store is empty.
    a.stores.insert(b.key(), crate::store::Store::new("/srv/scrape"));
    a.enter_host(&b);
    a.fleet.restore_open = Some((b.key(), "ses_late".into()));
    assert_eq!(a.route, Route::Home, "not routed before the list");

    // The peer's list lands and confirms the chat.
    a.adopt_switched_sessions(vec![session_on("ses_late", "/srv/scrape", "late chat")]);
    assert_eq!(a.route, Route::Session(b.clone(), "ses_late".into()), "opened on its machine once confirmed");
    assert!(a.fleet.restore_open.is_none(), "the request is consumed once");
}

/// The same, but the peer no longer has the chat: nothing is routed and the user is told.
#[test]
fn a_remembered_chat_the_peer_no_longer_has_is_reported_not_routed() {
    let mut a = app();
    let b = buildbox();
    reachable(&mut a, &b);
    a.stores.insert(b.key(), crate::store::Store::new("/srv/scrape"));
    a.enter_host(&b);
    a.fleet.restore_open = Some((b.key(), "ses_gone".into()));
    a.adopt_switched_sessions(vec![session_on("ses_other", "/srv/scrape", "other")]);
    assert_eq!(a.route, Route::Home, "nothing routes to a chat the peer does not have");
}

/// The defect the live run exposed: a machine whose client is **already minted** (warmed by the
/// fleet) but whose store is empty. `open_remote_tab` took the "already reachable" branch, which
/// never fetched the list, so the chat was remembered and never opened.
#[test]
fn a_warm_machine_with_no_store_still_fetches_the_list_that_opens_the_chat() {
    let mut a = app();
    a.config = crate::config::Config::from_value(serde_json::json!({ "tabs": { "mode": "on", "fleet": true }, "animations": false }));
    a.fleet.snapshot = Some(super::fleet::FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![super::fleet::RemoteMachine { id: "dev_b".into(), name: "buildbox".into(), online: true, error: None }]
            .into_iter()
            .map(|m| (m, vec![]))
            .collect(),
    });
    let b = buildbox();
    // The client is minted — this is the normal state on a warm fleet — but the store is empty.
    reachable(&mut a, &b);
    a.stores.insert(b.key(), crate::store::Store::new("/srv/scrape"));
    let machine = super::fleet::RemoteMachine { id: "dev_b".into(), name: "buildbox".into(), online: true, error: None };

    assert_eq!(a.host_session_fetches, 0, "nothing has asked for a list yet");
    a.open_remote_tab(&machine, "ses_late");

    // The decision, observed: the "already reachable" branch had to ask for the list. Without that
    // ask nothing would ever confirm the chat, which is the defect this pins — so the assertion is
    // on the fetch having been *issued*, not on the store being empty.
    assert_eq!(a.host_session_fetches, 1, "the warm branch fetched the target's session list");
    assert_eq!(a.route, Route::Home, "not routed before the list confirms the id");
    assert_eq!(a.fleet.restore_open, Some((b.key(), "ses_late".to_string())), "the chat is remembered with its machine, not dropped");
    // The fetch's answer opens it.
    a.adopt_switched_sessions(vec![session_on("ses_late", "/srv/scrape", "late chat")]);
    assert_eq!(a.route, Route::Session(b.clone(), "ses_late".into()), "opened on its machine once the list lands");
}

/// The reverse: a chat the store already has needs no list, so no redundant fetch is asked for.
#[test]
fn opening_a_chat_the_store_already_has_asks_for_no_list() {
    let mut a = app();
    a.config = crate::config::Config::from_value(serde_json::json!({ "tabs": { "mode": "on", "fleet": true }, "animations": false }));
    let b = buildbox();
    reachable(&mut a, &b);
    let mut store = crate::store::Store::new("/srv/scrape");
    store.remember(session_on("ses_known", "/srv/scrape", "known"));
    a.stores.insert(b.key(), store);
    let machine = super::fleet::RemoteMachine { id: "dev_b".into(), name: "buildbox".into(), online: true, error: None };

    assert_eq!(a.host_session_fetches, 0);
    a.open_remote_tab(&machine, "ses_known");

    assert_eq!(a.route, Route::Session(b.clone(), "ses_known".into()), "opened straight away");
    // No fetch was *issued*: a chat the store already has needs no list.
    assert_eq!(a.host_session_fetches, 0, "opening a known chat asked for no session list");
    assert!(a.fleet.restore_open.is_none(), "nothing was parked for a later list");
}

/// Tab persistence is per machine but restores one fleet-wide list: saving writes each machine's
/// slice to its own slot, and a restart (a fresh `App` loading from the same store) puts back both
/// machines' tabs in one list.
#[test]
fn two_machines_tabs_survive_a_save_and_reload() {
    let dir = std::env::temp_dir().join(format!("rally-tabs-{}", crate::util::id_body(false)));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = crate::config::Config::from_value(serde_json::json!({ "tabs": { "mode": "on", "scope": "cwd" }, "animations": false }));
    let make = |cfg: &crate::config::Config| {
        let mut a = App::headless(crate::app::TuiOptions { directory: "/work/proj".into(), ..Default::default() }, cfg.clone());
        a.keyed = crate::state::KeyedStore { dir: dir.clone() };
        // Construction loaded the user's real list; start blank so the test owns every tab.
        a.tabs.clear();
        a.closed_tabs.clear();
        a
    };

    let mut a = make(&cfg);
    // On this machine: one tab.
    a.set_tabs(&["ses_work"]);
    a.save_tabs();
    // On a peer: another tab, saved from *its* slot while this machine's stays in the list.
    let b = buildbox();
    reachable(&mut a, &b);
    a.enter_host(&b);
    a.opts.directory = "/srv/scrape".into();
    a.set_tabs(&["ses_scr"]);
    a.save_tabs();
    assert_eq!(a.tabs.len(), 2, "both machines' tabs are in the one list");
    // Back home: its own slice is re-saved unchanged, and the peer's slot is untouched.
    a.enter_host(&Host::local(fleet::LOCAL_MACHINE));
    a.save_tabs();

    // A "restart": one fresh app loads every machine's slice into the one list.
    let mut again = make(&cfg);
    again.load_tabs();
    assert_eq!(again.tab_ids(), vec!["ses_work".to_string(), "ses_scr".to_string()], "both machines' tabs came back");
    assert_eq!(again.focused_tab_ids(), vec!["ses_work".to_string()], "the local machine's are the ones open here");
    assert!(again.tabs.iter().any(|t| t.host.key() == b.key() && t.id == "ses_scr"), "the peer's tab is still addressed to it");

    std::fs::remove_dir_all(&dir).ok();
}

/// A save from before the fleet-wide list is still readable: one slot per machine, and the older
/// `cwd` map as the fallback when this machine has no slot.
#[test]
fn old_saved_tab_slots_still_load() {
    let dir = std::env::temp_dir().join(format!("rally-tabs-{}", crate::util::id_body(false)));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = crate::config::Config::from_value(serde_json::json!({ "tabs": { "mode": "on", "scope": "cwd" }, "animations": false }));
    let mut a = App::headless(crate::app::TuiOptions { directory: "/work/proj".into(), ..Default::default() }, cfg);
    a.keyed = crate::state::KeyedStore { dir: dir.clone() };

    // The pre-M7 save: hosts is a map of one machine's list each.
    std::fs::write(
        dir.join("tabs.json"),
        serde_json::json!({
            "hosts": {
                "": { "tabs": [{ "sessionID": "ses_work" }] },
                "dev_b": { "tabs": [{ "sessionID": "ses_scr", "host": "dev_b" }] },
            }
        })
        .to_string(),
    )
    .unwrap();
    a.load_tabs();
    assert_eq!(a.tab_ids(), vec!["ses_work".to_string(), "ses_scr".to_string()], "both slots merged");
    assert!(a.tabs[0].host.is_local(), "a slot with no host field belongs to the machine it was saved under");

    // An even older save has only the `cwd` map, and it still loads when there is no host slot.
    std::fs::write(
        dir.join("tabs.json"),
        serde_json::json!({ "cwd": { "/work/proj": { "tabs": [{ "sessionID": "ses_legacy" }] } } }).to_string(),
    )
    .unwrap();
    a.load_tabs();
    assert_eq!(a.tab_ids(), vec!["ses_legacy".to_string()], "the legacy cwd list is the fallback");

    std::fs::remove_dir_all(&dir).ok();
}

// ---- M7: one fleet-wide tab list ------------------------------------------------------------

/// Entering a machine is a focus change, never a swap: the tab list and the recently closed list
/// are the app's, shared by every machine.
#[test]
fn entering_a_machine_leaves_the_tab_lists_untouched() {
    let mut a = app();
    a.store.remember(session_on("ses_work", "/work/proj", "work chat"));
    a.set_tabs(&["ses_work"]);
    a.closed_tabs = vec![Tab::new(a.host.clone(), "ses_closed")];
    let before = a.tabs.clone();
    let closed = a.closed_tabs.clone();

    let b = buildbox();
    reachable(&mut a, &b);
    a.enter_host(&b);
    assert_eq!(a.tabs, before, "entering buildbox did not swap the tab list");
    assert_eq!(a.closed_tabs, closed, "nor the recently closed one");

    a.enter_host(&Host::local(fleet::LOCAL_MACHINE));
    assert_eq!(a.tabs, before, "and coming back does not swap it either");
    assert_eq!(a.closed_tabs, closed);
}

/// A session list is one machine's: it prunes that machine's stale tabs and no other's.
#[test]
fn a_session_list_prunes_only_its_machines_tabs() {
    let mut a = app();
    let b = buildbox();
    reachable(&mut a, &b);
    // The local machine is focused, with one live tab and one the server no longer has; the peer
    // has a tab of its own, whose id this machine's store knows nothing about.
    a.set_tabs(&["ses_here", "ses_stale"]);
    a.tabs.push(Tab::new(b.clone(), "ses_peer"));
    a.adopt_switched_sessions(vec![session_on("ses_here", "/work/proj", "here")]);
    assert!(a.tabs.iter().any(|t| t.id == "ses_here"), "the live tab stays");
    assert!(!a.tabs.iter().any(|t| t.id == "ses_stale"), "the stale one is pruned");
    assert!(a.tabs.iter().any(|t| t.id == "ses_peer" && t.host.key() == b.key()), "buildbox's tab is not pruned by work's list");
}

/// Closing another machine's tab from here removes it from that machine's slice, and the route it
/// was on falls back to a neighbour on any machine.
#[test]
fn closing_a_foreign_tab_falls_back_to_a_neighbour_anywhere() {
    let mut a = app();
    let b = buildbox();
    reachable(&mut a, &b);
    a.store.remember(session_on("ses_work", "/work/proj", "work chat"));
    a.set_tabs(&["ses_work"]);
    a.tabs.push(Tab::new(b.clone(), "ses_peer"));
    // The route is the foreign tab, while this machine stays focused.
    a.route = Route::Session(b.clone(), "ses_peer".into());

    a.close_tab_on(&b, "ses_peer");
    assert!(!a.tabs.iter().any(|t| t.id == "ses_peer" && t.host.key() == b.key()), "removed from buildbox's slice");
    assert!(a.tabs.iter().any(|t| t.id == "ses_work"), "work's tab is untouched");
    assert_eq!(a.route, a.session_route("ses_work"), "the route fell back to the neighbour on another machine");
    assert!(a.closed_tabs.iter().any(|t| t.id == "ses_peer" && t.host.key() == b.key()), "and it is reopenable");
}

// ---- M7b: the renderers and the mouse over the fleet-wide list --------------------------------

/// A foreign tab's title comes from **its** store: the same session id on two machines can have
/// two titles, and the tab that lives on the other machine shows that machine's.
#[test]
fn a_foreign_tabs_title_comes_from_its_own_store() {
    let mut a = app();
    let b = buildbox();
    a.store.remember(session_on("ses_same", "/work/proj", "work's title"));
    let mut peer = crate::store::Store::new("/srv/scrape");
    peer.remember(session_on("ses_same", "/srv/scrape", "buildbox's title"));
    a.stores.insert(b.key(), peer);
    a.set_tabs(&["ses_same"]);
    a.tabs.push(Tab::new(b.clone(), "ses_same"));

    assert_eq!(a.tab_label(&a.tabs[0]), "work's title", "the focused tab keeps the plain title");
    assert_eq!(a.tab_label(&a.tabs[1]), "buildbox · buildbox's title", "the foreign tab resolves its own store and names its machine");
}

/// With the same id open on two machines, only the focused machine's tab is active.
#[test]
fn the_active_tab_is_matched_by_machine_and_id() {
    let mut a = app();
    let b = buildbox();
    reachable(&mut a, &b);
    a.store.remember(session_on("ses_same", "/work/proj", "work"));
    let mut peer = crate::store::Store::new("/srv/scrape");
    peer.remember(session_on("ses_same", "/srv/scrape", "scrape"));
    a.stores.insert(b.key(), peer);
    a.set_tabs(&["ses_same"]);
    a.tabs.push(Tab::new(b.clone(), "ses_same"));

    a.route = Route::Session(Host::local(fleet::LOCAL_MACHINE), "ses_same".into());
    assert_eq!(a.active_tab_index(), Some(0), "on work, work's tab is the active one");
    a.focus_host(&b, None, Some("/srv/scrape"));
    a.route = Route::Session(b.clone(), "ses_same".into());
    assert_eq!(a.active_tab_index(), Some(1), "on buildbox, the same id selects buildbox's tab, not the first match");
}

/// A click on a foreign tab's hit target opens it on its own machine.
#[test]
fn clicking_a_foreign_tab_opens_it_on_its_machine() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let mut a = app();
    let b = buildbox();
    reachable(&mut a, &b);
    a.tab_hits = vec![(ratatui::layout::Rect::new(0, 0, 5, 1), Some(Tab::new(b.clone(), "ses_peer")))];

    let handled = a.tab_mouse(MouseEventKind::Up(MouseButton::Left), 1, 0);
    assert!(handled, "the click is consumed by the tab under it");
    assert_eq!(a.route, Route::Session(b.clone(), "ses_peer".into()), "navigated to the tab's host and id");
    assert_eq!(a.host.key(), b.key(), "which focuses that machine");
}

/// `session.tab.next` walks the whole fleet-wide list: after the last tab of one machine comes
/// the first tab of the next, and focus follows the tab.
#[test]
fn the_tab_cycle_crosses_machines_and_follows_the_tab() {
    let mut a = app();
    let b = buildbox();
    reachable(&mut a, &b);
    a.store.remember(session_on("ses_a1", "/work/proj", "a1"));
    let mut peer = crate::store::Store::new("/srv/scrape");
    peer.remember(session_on("ses_b1", "/srv/scrape", "b1"));
    a.stores.insert(b.key(), peer);
    a.set_tabs(&["ses_a1"]);
    a.tabs.push(Tab::new(b.clone(), "ses_b1"));
    a.route = Route::Session(Host::local(fleet::LOCAL_MACHINE), "ses_a1".into());

    assert!(a.run_command("session.tab.next", None));
    assert_eq!(a.route, Route::Session(b.clone(), "ses_b1".into()), "next after work's last tab is buildbox's first");
    assert_eq!(a.host.key(), b.key(), "and buildbox becomes the focused machine");
    assert!(a.run_command("session.tab.next", None));
    assert_eq!(a.route, Route::Session(Host::local(fleet::LOCAL_MACHINE), "ses_a1".into()), "the cycle wraps over the whole list");
}

// ---- view state that belongs to one machine -------------------------------------------------

/// A panel (and the diff it shows) belongs to the machine its session lives on: focusing another
/// machine closes it, focusing back does not reopen it, and re-pointing the same machine's
/// endpoint is not a focus change.
#[test]
fn a_panel_does_not_follow_focus_to_another_machine() {
    let mut a = app();
    a.store.remember(session_on("ses_work", "/work/proj", "work chat"));
    a.route = a.session_route("ses_work");
    a.open_diff();
    assert!(a.panel.is_some(), "the diff panel is open");
    assert!(a.diff.is_some());

    let b = buildbox();
    reachable(&mut a, &b);
    a.focus_host(&b, None, Some("/srv/scrape"));
    assert!(a.panel.is_none(), "the panel was A's session's, not B's");
    assert!(a.diff.is_none(), "and its diff went with it");
    assert_eq!(a.panel_requested, super::panel::Presentation::Panel, "presentation is back to its default");

    a.focus_host(&Host::local(fleet::LOCAL_MACHINE), None, None);
    assert!(a.panel.is_none(), "focusing back does not reopen a closed panel");
    assert!(a.diff.is_none());

    // Re-pointing the same machine's endpoint is not a focus change: an open panel stays open.
    a.open_diff();
    assert!(a.panel.is_some());
    let here = a.host.clone();
    let endpoint = crate::api::Endpoint { url: "http://127.0.0.1:2".into(), password: None };
    a.focus_host(&here, Some(&endpoint), None);
    assert!(a.panel.is_some(), "the same host key with a new endpoint keeps the panel");
    assert!(a.diff.is_some());
}

/// The factory floor remembers where it was opened per machine: closing it on B returns to B's
/// own route and leaves A's entry alone.
#[test]
fn closing_the_factory_returns_on_the_machine_it_closes_on() {
    let mut a = app();
    let b = buildbox();
    reachable(&mut a, &b);
    let work = Host::local(fleet::LOCAL_MACHINE);
    a.store.remember(session_on("ses_work", "/work/proj", "work chat"));
    a.route = a.session_route("ses_work");
    let opened = a.session_route("ses_work");
    a.open_factory();
    assert_eq!(a.previous_route.get(&work.key()), Some(&opened), "A recorded where the floor was opened from");

    a.focus_host(&b, None, Some("/srv/scrape"));
    a.close_factory();
    assert_eq!(a.route, Route::Home, "B had nothing open before the floor, so it lands on Home");
    assert_eq!(a.previous_route.get(&work.key()), Some(&opened), "A's entry was left alone");

    // Back on A, from its own chat: open and close returns to it.
    a.focus_host(&work, None, None);
    a.navigate(opened.clone());
    a.open_factory();
    a.close_factory();
    assert_eq!(a.route, opened, "A's own remembered route");
}

/// A focused terminal shares `right_focus` with the panel: a focus change with no panel open must
/// not steal it, while closing a real panel still releases it.
#[test]
fn focusing_another_machine_keeps_a_terminals_focus_when_no_panel_is_open() {
    let mut a = app();
    let b = buildbox();
    reachable(&mut a, &b);
    a.right_focus = true;
    a.focus_host(&b, None, Some("/srv/scrape"));
    assert!(a.right_focus, "the terminal keeps the keyboard across a focus change when no panel is open");

    // With a panel open the same move closes it and gives the focus back.
    a.store.remember(session_on("ses_scr", "/srv/scrape", "buildbox chat"));
    a.route = Route::Session(b.clone(), "ses_scr".into());
    a.open_diff();
    assert!(a.panel.is_some());
    a.right_focus = true;
    a.focus_host(&Host::local(fleet::LOCAL_MACHINE), None, None);
    assert!(a.panel.is_none(), "the panel belonged to the other machine's session");
    assert!(!a.right_focus, "closing the panel releases the focus it held");
}

/// Program status covers every machine's tabs: a peer's busy session and pending permission are
/// reported with the peer's titles while this machine stays focused, and a host with no store
/// contributes nothing rather than being read from the focused store.
#[test]
fn program_status_covers_every_machines_tabs() {
    use super::program_status::Pending;
    let mut a = app();
    a.config = crate::config::Config::from_value(serde_json::json!({ "tabs": { "mode": "on" }, "animations": false }));
    a.store.remember(session_on("ses_local", "/work/proj", "Local chat"));
    if let Some(s) = a.store.sessions.get_mut("ses_local") {
        s.time = crate::api::types::SessionTime { updated: 5, idle: Some(4), busy: Some(5), ..Default::default() };
    }
    a.set_tabs(&["ses_local"]);

    let b = buildbox();
    reachable(&mut a, &b);
    let mut peer = crate::store::Store::new("/srv/scrape");
    peer.remember(session_on("ses_peer_busy", "/srv/scrape", "Peer busy"));
    if let Some(s) = peer.sessions.get_mut("ses_peer_busy") {
        s.time = crate::api::types::SessionTime { updated: 9, idle: Some(8), busy: Some(9), ..Default::default() };
    }
    peer.remember(session_on("ses_peer_perm", "/srv/scrape", "Peer permission"));
    peer.permissions.insert("ses_peer_perm".into(), vec![crate::api::types::PermissionRequest::default()]);
    a.stores.insert(b.key(), peer);
    a.tabs.push(Tab::new(b.clone(), "ses_peer_busy"));
    a.tabs.push(Tab::new(b.clone(), "ses_peer_perm"));
    // A machine with no store yet, carrying an id that *does* exist here: it must be skipped,
    // never resolved against the focused store.
    a.tabs.push(Tab::new(Host::new(Some("dev_ghost".into()), "ghost"), "ses_local"));

    let pending = a.program_status_sessions();
    assert!(
        pending.iter().any(|p| matches!(p, Pending::Working { id, title } if id == "ses_peer_busy" && title.as_deref() == Some("Peer busy"))),
        "the peer's busy tab is reported with its own title: {pending:?}"
    );
    assert!(
        pending.iter().any(|p| matches!(p, Pending::Blocked { id, title, kind, .. } if id == "ses_peer_perm" && title.as_deref() == Some("Peer permission") && kind == "permission")),
        "the peer's pending permission is reported: {pending:?}"
    );
    assert!(
        pending.iter().any(|p| matches!(p, Pending::Working { id, title } if id == "ses_local" && title.as_deref() == Some("Local chat"))),
        "this machine's own entry is unchanged: {pending:?}"
    );
    let locals = pending.iter().filter(|p| matches!(p, Pending::Working { id, .. } | Pending::Blocked { id, .. } if id == "ses_local")).count();
    assert_eq!(locals, 1, "the storeless host added no entry: {pending:?}");
}

/// Animation state is per tab, and a tab is a session on a machine: the same id elsewhere is not
/// marked "title generating".
#[test]
fn tab_animation_state_is_keyed_by_machine() {
    let mut a = app();
    let b = buildbox();
    a.generate_title("ses_same");
    let here = a.fx_key(&a.host.clone(), "ses_same");
    let there = a.fx_key(&b, "ses_same");
    assert!(a.title_generating.contains(&here), "this machine's tab is marked");
    assert!(!a.title_generating.contains(&there), "the same id on another machine is a different tab");
}

// ---- M6: the chat you are in keeps its row ------------------------------------------------

/// A peer `RemoteSession` that is **read**: idle == viewed, so it is not busy and not unread.
fn read_remote(id: &str, title: &str, updated: i64) -> super::fleet::RemoteSession {
    super::fleet::RemoteSession {
        session: SessionInfo {
            id: id.into(),
            title: Some(title.into()),
            location: crate::api::types::LocationRef { directory: "/srv/app".into(), workspace_id: None },
            time: crate::api::types::SessionTime { created: 1, updated, idle: Some(updated), viewed: Some(updated), ..Default::default() },
            ..Default::default()
        },
        pending: vec![],
    }
}

/// The rail's chat ids for `machine` (`""` for the connected machine, whatever it is, and a device
/// id for a peer). The connected machine's group always carries the empty id, including after a
/// focus change onto a peer — that is the group whose rows come from the focused store.
fn rail_ids(a: &App, machine: &str) -> Vec<String> {
    a.fleet_groups()
        .into_iter()
        .find(|g| g.machine.id == machine)
        .map(|g| g.chats.into_iter().map(|c| c.id).collect())
        .unwrap_or_default()
}

/// Every chat id the rail draws, whichever group it is in.
fn all_rail_ids(a: &App) -> Vec<String> {
    a.fleet_groups().into_iter().flat_map(|g| g.chats.into_iter().map(|c| c.id)).collect()
}

/// A fleet app with one read chat on this machine and one on a peer, both `idle == viewed`.
fn rail_app() -> App {
    let mut a = app();
    a.config = crate::config::Config::from_value(serde_json::json!({ "tabs": { "mode": "on", "fleet": true }, "animations": false }));
    a.fleet.snapshot = Some(super::fleet::FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![(
            super::fleet::RemoteMachine { id: "dev_b".into(), name: "buildbox".into(), online: true, error: None },
            vec![read_remote("ses_remote", "remote chat", 5)],
        )],
    });
    a.store.remember(session_on("ses_local", "/work/proj", "local chat"));
    // The peer's own store holds its chat: focusing a machine draws its rows from *its* store, not
    // from the snapshot group (which is skipped while that machine is the connected one).
    let mut peer_store = crate::store::Store::new("/srv/app");
    peer_store.remember(session_on("ses_remote", "/srv/app", "remote chat"));
    if let Some(s) = peer_store.sessions.get_mut("ses_remote") {
        s.time = crate::api::types::SessionTime { created: 1, updated: 5, idle: Some(5), viewed: Some(5), ..Default::default() };
    }
    a.stores.insert(buildbox().key(), peer_store);
    // Mark this machine's chat read too: idle == viewed.
    if let Some(s) = a.store.sessions.get_mut("ses_local") {
        s.time = crate::api::types::SessionTime { created: 1, updated: 7, idle: Some(7), viewed: Some(7), ..Default::default() };
    }
    a.fleet.rail_memory.clear();
    a.fleet.rail_dismissed.clear();
    a
}

/// M6: the focused chat keeps its row while it is read — on this machine and on a peer.
#[test]
fn the_focused_chat_keeps_its_row_while_it_is_read() {
    let mut a = rail_app();
    reachable(&mut a, &buildbox());
    // Focused on the local chat, which is read.
    a.route = Route::Session(Host::local(fleet::LOCAL_MACHINE), "ses_local".into());
    assert_eq!(rail_ids(&a, ""), vec!["ses_local".to_string()], "the chat being read is still on the rail");
    // Focused on the peer's chat, which is read.
    a.focus_host(&buildbox(), None, Some("/srv/app"));
    a.route = Route::Session(buildbox(), "ses_remote".into());
    assert_eq!(all_rail_ids(&a), vec!["ses_remote".to_string()], "and so is the peer's, drawn from its own store");
}

/// The regression guard: a read chat you are **not** in has no row. This is what keeps the rail
/// from turning into a tab list.
#[test]
fn a_read_chat_that_is_not_focused_has_no_row() {
    let mut a = rail_app();
    reachable(&mut a, &buildbox());
    // Routed to the local chat: the peer's read chat must not be drawn.
    a.route = Route::Session(Host::local(fleet::LOCAL_MACHINE), "ses_local".into());
    assert!(rail_ids(&a, "dev_b").is_empty(), "a read chat on another machine is history");
    // Routed to the peer: this machine's read chat must not be drawn.
    a.focus_host(&buildbox(), None, Some("/srv/app"));
    a.route = Route::Session(buildbox(), "ses_remote".into());
    assert!(!all_rail_ids(&a).contains(&"ses_local".to_string()), "a read chat on the machine we left is history");
}

/// Leaving the chat drops the row: the clause holds exactly the focused chat, nothing wider.
#[test]
fn leaving_the_chat_drops_its_row() {
    let mut a = rail_app();
    a.route = Route::Session(Host::local(fleet::LOCAL_MACHINE), "ses_local".into());
    assert_eq!(rail_ids(&a, ""), vec!["ses_local".to_string()]);
    a.route = Route::Home;
    assert!(rail_ids(&a, "").is_empty(), "Home keeps nothing: the row was the route's, not a memory");
}

/// A new turn on the focused chat draws back as **news**, not merely as the focused row.
#[test]
fn a_new_turn_in_the_focused_chat_is_news_again() {
    let mut a = rail_app();
    let b = buildbox();
    reachable(&mut a, &b);
    a.focus_host(&b, None, Some("/srv/app"));
    a.route = Route::Session(b.clone(), "ses_remote".into());
    assert_eq!(rail_ids(&a, ""), vec!["ses_remote".to_string()]);
    assert!(!a.fleet_groups().iter().flat_map(|g| g.chats.clone()).find(|c| c.id == "ses_remote").unwrap().is_active(), "kept, but not news");

    // A new turn: `updated` moves, idle follows it, and the chat becomes unread for it. The row is
    // drawn from the focused machine's store, so that is where the turn lands.
    if let Some(s) = a.store.sessions.get_mut("ses_remote") {
        s.time.updated = 9;
        s.time.idle = Some(9);
        s.time.viewed = Some(5); // not read yet
    }
    let chat = a.fleet_groups().iter().flat_map(|g| g.chats.clone()).find(|c| c.id == "ses_remote").unwrap();
    assert_eq!(all_rail_ids(&a), vec!["ses_remote".to_string()], "still drawn");
    assert_eq!(chat.status.unread.as_deref(), Some("activity"), "and drawn as news, not just as the focused row");
}

/// The helper itself, for both addresses, including the id-collision case.
#[test]
fn is_open_chat_compares_the_machine_and_the_id() {
    let mut a = rail_app();
    let local = super::fleet::FleetChat { id: "ses_local".into(), machine: None, title: String::new(), model: None, cost: 0.0, status: Default::default(), pending: vec![], updated: 1, state_since: None, directory: String::new() };
    let peer = super::fleet::FleetChat { id: "ses_remote".into(), machine: Some("dev_b".into()), title: String::new(), model: None, cost: 0.0, status: Default::default(), pending: vec![], updated: 1, state_since: None, directory: String::new() };
    a.route = Route::Session(Host::local(fleet::LOCAL_MACHINE), "ses_local".into());
    assert!(a.is_open_chat(&local), "the local route names the local row");
    assert!(!a.is_open_chat(&peer), "and not the peer's");
    // A peer chat with the *same id* as the focused local one is still not it.
    let same_id_peer = super::fleet::FleetChat { id: "ses_local".into(), machine: Some("dev_b".into()), ..peer.clone() };
    assert!(!a.is_open_chat(&same_id_peer), "the machine is part of the address");
    let same_id_local = super::fleet::FleetChat { id: "ses_remote".into(), machine: None, ..local.clone() };
    a.route = Route::Session(buildbox(), "ses_remote".into());
    assert!(!a.is_open_chat(&same_id_local), "a peer route does not keep this machine's row with the same id");
}
