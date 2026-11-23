//! The fleet: the always-on rail shows the connected environment first, then every other machine
//! with its chats, while the centered `ctrl+x e` picker is the switching surface. Also covers
//! failures that stay contained, the attention dot, the wire contract and the rail's width gate.

use super::fleet::{chat_rows, fleet_rows, selectable_rows, parse_fleet_machine, remote_status, Fleet, FleetRow, FleetSnapshot, FleetSource, LOCAL_MACHINE, PendingPermission, RemoteMachine, RemoteSession, SwitchHook};
use super::tests::{app, render, session};
use super::*;
use crate::api::types::{ModelRef, SessionTime};
use crate::keymap::Stroke;
use crate::ui::dialog::Body;
use serde_json::json;

fn source() -> FleetSource {
    // The tests set `fleet.snapshot` directly; a fetch would need a relay and a runtime.
    FleetSource::new(|| Box::pin(async { Ok(FleetSnapshot::default()) }))
}

/// Tabs on, the vertical rail, and the fleet — the configuration the fleet rail needs.
fn fleet_app() -> App {
    let mut a = app();
    a.config = crate::config::Config::from_value(json!({
        "tabs": { "mode": "on", "layout": "vertical", "fleet": true },
        "animations": false,
    }));
    a.fleet.hook = Some(source());
    a
}

/// Tabs on, the fleet, horizontal layout — the configuration a user who does not want the tab rail
/// still wants the machine list in.
fn horizontal_fleet_app() -> App {
    let mut a = app();
    a.config = crate::config::Config::from_value(json!({
        "tabs": { "mode": "on", "layout": "horizontal", "fleet": true },
        "animations": false,
    }));
    a.fleet.hook = Some(source());
    a
}

fn remote(id: &str, title: &str, pending: Vec<PendingPermission>) -> RemoteSession {
    RemoteSession {
        session: SessionInfo {
            id: id.into(),
            title: Some(title.into()),
            model: Some(ModelRef { id: "deepseek-v4.1-flash-free".into(), provider_id: "100milionseek".into(), variant: None }),
            cost: 0.42,
            location: LocationRef { directory: "/srv/app".into(), workspace_id: None },
            time: SessionTime { created: 1, updated: 2, idle: Some(2), ..Default::default() },
            ..Default::default()
        },
        pending,
    }
}

fn machine(id: &str, name: &str, sessions: Vec<RemoteSession>) -> (RemoteMachine, Vec<RemoteSession>) {
    (RemoteMachine { id: id.into(), name: name.into(), online: true, error: None }, sessions)
}

fn failed(id: &str, name: &str, error: &str) -> (RemoteMachine, Vec<RemoteSession>) {
    (RemoteMachine { id: id.into(), name: name.into(), online: false, error: Some(error.into()) }, vec![])
}

/// One local tab plus two machines, so the picker has something to list.
fn snapshot() -> FleetSnapshot {
    FleetSnapshot { local_id: Some("dev_local".into()), machines: vec![machine("dev_b", "scraping", vec![remote("ses_r1", "Index the crawl", vec![])]), machine("dev_c", "build box", vec![remote("ses_r2", "Ship the release", vec![])])] }
}

fn seeded() -> App {
    let mut a = fleet_app();
    session(&mut a);
    a.tabs = vec!["ses_test".into()];
    a.fleet.snapshot = Some(snapshot());
    // The terminal the tests render at (they pass 120x30 to `render`): the rail only exists when
    // `vertical_tabs_fit` sees that width, so the fixture must describe it. And these tests start
    // from Home — no chat open yet, the rail holding the keyboard — which is the state `enter` on
    // a local chat must leave untouched.
    a.size = (120, 30);
    a.route = Route::Home;
    a
}

/// The picker's option titles and descriptions, for assertions that do not care about rendering.
fn picker_rows(a: &App) -> Vec<(String, String)> {
    let d = a.dialogs.last().expect("a picker dialog");
    let Body::Select(s) = &d.body else { panic!("expected a select dialog") };
    s.options.iter().map(|o| (o.title.clone(), o.description.clone().unwrap_or_default())).collect()
}

fn picker_selected(a: &App) -> Option<usize> {
    match &a.dialogs.last()?.body {
        Body::Select(s) => Some(s.selected),
        _ => None,
    }
}

/// Point the rail's cursor at a chat by session id. With environments listed above the chats,
/// "the first chat" is no longer index 0, so tests address chats by id.
fn select_chat(a: &mut App, id: &str) {
    let groups = a.fleet_groups();
    let rows = fleet_rows(&groups);
    let selectable = selectable_rows(&rows);
    let pos = selectable
        .iter()
        .position(|&r| matches!(rows[r], FleetRow::Chat(g, c) if groups[g].chats[c].id == id))
        .unwrap_or_else(|| panic!("chat {id} is not in the rail: {rows:?}"));
    a.fleet.selected = pos;
}

/// Point the rail's cursor at an environment row by machine name.
fn select_env(a: &mut App, name: &str) {
    let groups = a.fleet_groups();
    let rows = fleet_rows(&groups);
    let selectable = selectable_rows(&rows);
    let pos = selectable
        .iter()
        .position(|&r| matches!(rows[r], FleetRow::Machine(g) if groups[g].machine.name == name))
        .unwrap_or_else(|| panic!("environment {name} is not in the rail: {rows:?}"));
    a.fleet.selected = pos;
}

#[test]
fn the_rail_shows_local_first_then_every_machine_and_the_picker_lists_them_all() {
    let mut a = seeded();
    // The rail: the connected environment first, then every machine with its chats.
    let groups = a.fleet_groups();
    assert_eq!(groups.len(), 3, "this machine plus the two remote ones");
    assert_eq!(groups[0].machine.id, "");
    assert_eq!(groups[0].machine.name, LOCAL_MACHINE);
    assert_eq!(groups[0].chats.len(), 1, "the connected server's session");
    assert!(groups[0].chats[0].machine.is_none(), "a local chat has no machine");
    assert_eq!(groups[1].machine.name, "scraping");
    assert_eq!(groups[1].chats[0].machine.as_deref(), Some("dev_b"));
    assert_eq!(groups[1].chats[0].title, "Index the crawl");
    assert_eq!(groups[2].machine.name, "build box");
    assert_eq!(groups[2].chats[0].machine.as_deref(), Some("dev_c"));
    assert_eq!(groups[2].chats[0].title, "Ship the release");
    assert_eq!(fleet_rows(&groups), vec![
        FleetRow::Section("environments"),
        FleetRow::Machine(0),
        FleetRow::Machine(1),
        FleetRow::Machine(2),
        FleetRow::Section("agents"),
        FleetRow::AgentMachine(0),
        FleetRow::Chat(0, 0),
        FleetRow::AgentMachine(1),
        FleetRow::Chat(1, 0),
        FleetRow::AgentMachine(2),
        FleetRow::Chat(2, 0),
    ]);

    // The explicit-snapshot merge (also used by the refresh's transition alerts) is the same.
    let merged = a.fleet_groups_from(a.fleet.snapshot.as_ref());
    assert_eq!(merged.len(), 3, "this machine plus the two remote ones");
    assert_eq!(merged[1].machine.name, "scraping");
    assert_eq!(merged[2].machine.name, "build box");
    assert_eq!(merged[2].chats[0].machine.as_deref(), Some("dev_c"));

    // The picker lists the same machines, connected one first.
    assert!(a.run_command("fleet.focus", None));
    let rows = picker_rows(&a);
    assert_eq!(rows.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), vec![LOCAL_MACHINE, "scraping", "build box"]);
    assert!(rows[0].1.contains("current") && rows[0].1.contains("1 chat"), "{rows:?}");
    assert!(rows[1].1.contains("online"), "{rows:?}");
}

#[test]
fn the_picker_shows_a_failed_machine_with_its_reason() {
    let mut a = seeded();
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![failed("dev_x", "offline box", "offline"), machine("dev_b", "scraping", vec![remote("ses_r1", "Index the crawl", vec![])])],
    });
    a.run_command("fleet.focus", None);
    let rows = picker_rows(&a);
    assert!(rows.iter().any(|(t, d)| t == "offline box" && d.contains("offline")), "{rows:?}");
    assert!(rows.iter().any(|(t, _)| t == "scraping"), "{rows:?}");
    // A failure in the snapshot cannot blank the other rows or the rail.
    let groups = a.fleet_groups();
    assert_eq!(groups.len(), 3, "local plus both machines, even the offline one");
    assert!(groups[1].machine.error.is_some());
    assert!(groups[1].chats.is_empty(), "a machine that did not answer has no chats");
    assert_eq!(groups[2].machine.name, "scraping");
    assert_eq!(rows.len(), 3);
}

#[test]
fn a_pending_permission_raises_the_attention_dot() {
    let mut a = seeded();
    let pending = vec![PendingPermission { id: "per_1".into(), action: "bash".into(), resources: vec!["rm -rf build".into()], agent: Some("build".into()) }];
    a.fleet.snapshot = Some(FleetSnapshot { local_id: Some("dev_local".into()), machines: vec![machine("dev_b", "scraping", vec![remote("ses_r1", "Index the crawl", pending)])] });
    // The rail draws remote chats too, with status computed from the snapshot.
    let groups = a.fleet_groups();
    assert_eq!(groups[1].chats[0].status.attention, Some("permission"));
    let sessions = &a.fleet.snapshot.as_ref().unwrap().machines[0].1;
    assert_eq!(remote_status(&sessions[0]).attention, Some("permission"));
    assert_eq!(groups[0].chats[0].status.attention, None);
}

#[test]
fn fleet_focus_command_opens_the_picker_without_taking_the_rails_keyboard() {
    let mut a = seeded();
    assert!(!a.fleet.focus);
    assert!(a.run_command("fleet.focus", None));
    assert!(!a.fleet.focus, "the chord must not focus the rail");
    let d = a.dialogs.last().expect("a picker dialog");
    assert_eq!(d.purpose, "env");
    assert!(d.centered, "the picker is centered");
    let Body::Select(s) = &d.body else { panic!("expected a select dialog") };
    assert_eq!(s.title, "Select environment");
    assert_eq!(s.options.len(), 3, "this machine plus both remote machines");
    assert!(!s.render_filter, "j/k navigate instead of typing into a filter");
}

#[test]
fn arrows_and_jk_move_the_picker_selection_and_wrap() {
    let mut a = seeded();
    a.run_command("fleet.focus", None);
    assert_eq!(picker_selected(&a), Some(0));
    a.on_key(Stroke::key("down"));
    assert_eq!(picker_selected(&a), Some(1));
    a.on_key(Stroke::key("j"));
    assert_eq!(picker_selected(&a), Some(2));
    a.on_key(Stroke::key("j"));
    assert_eq!(picker_selected(&a), Some(0), "wraps at the end");
    a.on_key(Stroke::key("k"));
    assert_eq!(picker_selected(&a), Some(2), "wraps at the start");
    a.on_key(Stroke::key("up"));
    assert_eq!(picker_selected(&a), Some(1));
}

#[test]
fn arrows_move_through_environments_and_chats_and_skip_headings() {
    let mut a = seeded();
    a.fleet.focus = true;
    // The rail: [environments heading, local env, scraping env, build box env, agents heading,
    // per-machine agent headings and their chats] — only environments and chats are selectable.
    let groups = a.fleet_groups();
    let rows = fleet_rows(&groups);
    assert_eq!(rows[0], FleetRow::Section("environments"));
    assert!(matches!(rows[1], FleetRow::Machine(0)));
    let selectable = selectable_rows(&rows);
    // Three environments + three chats.
    assert_eq!(selectable.len(), 6, "{rows:?}");
    assert_eq!(chat_rows(&rows).len(), 3, "local and both remote chats");
    for &i in &selectable {
        assert!(matches!(rows[i], FleetRow::Machine(_) | FleetRow::Chat(..)), "headings are never selectable: {:?}", rows[i]);
    }
    // No heading is selectable, at any position.
    for (i, row) in rows.iter().enumerate() {
        if matches!(row, FleetRow::Section(_) | FleetRow::AgentMachine(_)) {
            assert!(!selectable.contains(&i), "{row:?} must not be selectable");
        }
    }

    assert_eq!(a.fleet.selected, 0);
    a.on_key(Stroke::key("down"));
    assert_eq!(a.fleet.selected, 1);
    a.on_key(Stroke::key("up"));
    assert_eq!(a.fleet.selected, 0);
    a.on_key(Stroke::key("up"));
    assert_eq!(a.fleet.selected, 0, "clamped at the start");
    for _ in 0..12 {
        a.on_key(Stroke::key("down"));
    }
    assert_eq!(a.fleet.selected, 5, "clamped at the end, past every heading");
}

#[test]
fn enter_on_an_environment_switches_to_it() {
    let mut a = seeded();
    a.fleet.focus = true;
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    // The first selectable row is the local environment; the next one is scraping's.
    select_env(&mut a, LOCAL_MACHINE);
    a.on_key(Stroke::key("down"));
    a.on_key(Stroke::key("return"));
    assert_eq!(a.client.base(), "http://scraping:4096");
    assert_eq!(a.fleet.env.as_deref(), Some("scraping"));
    assert_eq!(requested.lock().unwrap().as_slice(), &["dev_b".to_string()][..]);
}

#[test]
fn enter_on_this_machine_environment_just_closes_the_rail() {
    let mut a = seeded();
    a.fleet.focus = true;
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    // The local environment is the first selectable row; entering it has nothing to switch to.
    let before = a.client.base().to_string();
    select_env(&mut a, LOCAL_MACHINE);
    a.on_key(Stroke::key("return"));
    assert_eq!(a.client.base(), before, "there is nothing to switch to");
    assert!(requested.lock().unwrap().is_empty());
    assert!(!a.fleet.focus, "enter gives the keyboard back");
}

#[test]
fn enter_opens_the_selected_local_chat() {
    let mut a = seeded();
    a.fleet.focus = true;
    select_chat(&mut a, "ses_test");
    a.on_key(Stroke::key("return"));
    assert_eq!(a.route, Route::Session("ses_test".into()));
}

#[test]
fn after_switching_the_rail_lists_the_connected_servers_sessions() {
    let mut a = fleet_app();
    a.size = (120, 30);
    // The switched environment is named, but no tab from the old machine is open here.
    a.fleet.env = Some("scraping".into());
    assert!(a.tabs.is_empty());
    for (id, title, updated) in [("ses_a", "Index the crawl", 20), ("ses_b", "Ship the release", 10)] {
        a.store.remember(SessionInfo {
            id: id.into(),
            title: Some(title.into()),
            time: SessionTime { updated, ..Default::default() },
            ..Default::default()
        });
    }
    // A child session belongs to its root's transcript, not to the rail.
    a.store.remember(SessionInfo {
        id: "ses_child".into(),
        parent_id: Some("ses_a".into()),
        title: Some("Child session".into()),
        time: SessionTime { updated: 99, ..Default::default() },
        ..Default::default()
    });

    let groups = a.fleet_groups();
    assert_eq!(groups[0].machine.name, "scraping");
    assert_eq!(groups[0].chats.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["ses_a", "ses_b"], "root sessions only, newest first");
    assert!(groups[0].chats.iter().all(|c| c.machine.is_none()), "the switched server's chats are local rows");
}

#[test]
fn the_snapshot_group_matching_the_connected_env_is_not_shown_twice() {
    let mut a = seeded();
    // Name-based fallback (no id recorded): `fleet.env` alone identifies the connected machine.
    a.fleet.env = Some("scraping".into());
    let groups = a.fleet_groups_from(a.fleet.snapshot.as_ref());
    assert_eq!(groups.len(), 2, "the connected machine once, then build box");
    assert_eq!(groups[0].machine.name, "scraping");
    assert!(groups[0].chats.iter().all(|c| c.machine.is_none()));
    assert_eq!(groups[1].machine.name, "build box");
    assert_eq!(groups[1].machine.id, "dev_c");
    // The snapshot still holds scraping as a remote device; only the rail's duplicate is gone.
    assert_eq!(a.fleet.snapshot.as_ref().unwrap().machines.len(), 2);

    // The real switch records an id too; it wins over a display name so a rename cannot bring
    // the duplicate back.
    a.fleet.env_id = Some("dev_b".into());
    a.fleet.env = Some("renamed locally".into());
    let groups = a.fleet_groups_from(a.fleet.snapshot.as_ref());
    assert_eq!(groups.len(), 2, "the id match still drops the snapshot row");
    assert_eq!(groups[0].machine.name, "renamed locally");
}

#[test]
fn after_switching_the_rail_has_one_group_and_loads_the_new_servers_sessions() {
    let mut a = seeded();
    // State belonging to the laptop: store sessions, an open/closed tab, per-session view state.
    a.store.remember(SessionInfo {
        id: "ses_laptop".into(),
        title: Some("Laptop-only chat".into()),
        time: SessionTime { updated: 5, ..Default::default() },
        ..Default::default()
    });
    a.tabs = vec!["ses_test".into(), "ses_laptop".into()];
    a.closed_tabs = vec!["ses_closed".into()];
    a.views.insert("ses_test".into(), Default::default());
    a.notified.insert("ses_test".into());

    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    assert!(a.run_command("fleet.focus", None));
    // Row zero is "this machine"; `j` lands on scraping.
    a.on_key(Stroke::key("j"));
    a.on_key(Stroke::key("return"));

    assert_eq!(a.client.base(), "http://scraping:4096");
    assert_eq!(a.fleet.env.as_deref(), Some("scraping"));
    assert_eq!(a.fleet.env_id.as_deref(), Some("dev_b"));

    // Everything from the old server is gone before the new one's list is fetched: no stale tab
    // can route to a laptop session, and no stale transcript can be drawn under a new id.
    assert!(a.store.session("ses_test").is_none());
    assert!(a.store.session("ses_laptop").is_none());
    assert!(a.tabs.is_empty());
    assert!(a.closed_tabs.is_empty());
    assert!(a.views.is_empty());
    assert!(a.notified.is_empty());
    assert!(a.tcache.is_empty());

    // The relay still lists scraping as remote, but the first group IS scraping now: one header.
    let groups = a.fleet_groups();
    assert_eq!(groups.len(), 2, "the connected env plus build box, not a duplicate scraping");
    assert_eq!(groups[0].machine.name, "scraping");
    assert_eq!(groups[1].machine.name, "build box");
    let lines = render(&mut a, 120, 30);
    let headers = lines.iter().filter(|l| l.contains("scraping")).collect::<Vec<_>>();
    assert_eq!(headers.len(), 1, "exactly one ▾ scraping header on the rail:\n{}", lines.join("\n"));

    // The async fetch's completion repopulates the store from the NEW server's page — this is the
    // `adopt_switched_sessions` call the `self.call` callback makes. No laptop id is in the page.
    let page: Vec<SessionInfo> = ["ses_scrape_a", "ses_scrape_b"]
        .iter()
        .enumerate()
        .map(|(i, id)| SessionInfo {
            id: (*id).into(),
            title: Some(format!("Scraping chat {}", i + 1)),
            time: SessionTime { updated: 20 - i as i64, ..Default::default() },
            ..Default::default()
        })
        .collect();
    a.adopt_switched_sessions(page);

    assert_eq!(a.store.session_list().len(), 2);
    let groups = a.fleet_groups();
    assert_eq!(groups[0].chats.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["ses_scrape_a", "ses_scrape_b"], "newest first");
    assert!(groups[0].chats.iter().all(|c| c.machine.is_none()), "the new server's chats are local rows");
    assert!(a.store.session("ses_laptop").is_none(), "a stale id cannot be opened after the switch");
}

#[test]
fn a_store_session_without_a_tab_is_listed_and_can_be_opened() {
    let mut a = seeded();
    a.store.remember(SessionInfo {
        id: "ses_imported".into(),
        title: Some("Ship the migration".into()),
        time: SessionTime { updated: 50, ..Default::default() },
        ..Default::default()
    });
    assert!(!a.tabs.iter().any(|id| id == "ses_imported"));

    let groups = a.fleet_groups();
    assert_eq!(groups[0].chats.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["ses_imported", "ses_test"], "newest first; tabs are not the source");
    assert_eq!(groups[0].chats[0].title, "Ship the migration");
    assert!(groups[0].chats[0].machine.is_none(), "it stays a local chat");

    a.fleet.focus = true;
    select_chat(&mut a, "ses_imported");
    a.on_key(Stroke::key("return"));
    assert_eq!(a.route, Route::Session("ses_imported".into()));
    assert!(a.tabs.iter().any(|id| id == "ses_imported"), "selecting it opens it as a tab");
}

#[test]
fn a_non_tab_session_derives_its_status_from_the_session_info() {
    let mut a = fleet_app();
    a.store.remember(SessionInfo {
        id: "ses_busy".into(),
        title: Some("Working now".into()),
        time: SessionTime { updated: 20, busy: Some(9), idle: Some(8), ..Default::default() },
        ..Default::default()
    });
    a.store.remember(SessionInfo {
        id: "ses_failed".into(),
        title: Some("Failed run".into()),
        outcome: Some("failed".into()),
        time: SessionTime { updated: 10, idle: Some(7), ..Default::default() },
        ..Default::default()
    });

    let groups = a.fleet_groups();
    let chats = &groups[0].chats;
    assert_eq!(chats.len(), 2, "neither is an open tab, both are on the rail");
    assert!(chats[0].status.busy, "busy from time.busy > time.idle");
    assert_eq!(chats[0].status.unread, None);
    assert!(!chats[1].status.busy);
    assert_eq!(chats[1].status.unread, Some("error"), "a failed last turn reads as an error");
}

#[test]
fn an_open_tab_keeps_tab_status() {
    let mut a = seeded();
    a.store.active.insert("ses_test".into(), true);
    let groups = a.fleet_groups();
    let tab = groups[0].chats.iter().find(|c| c.id == "ses_test").unwrap();
    assert!(tab.status.busy, "an open tab uses tab_status, not the SessionInfo fallback");
}

#[test]
fn enter_on_a_remote_rail_chat_switches_through_fleet_switch() {
    let mut a = seeded();
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    a.fleet.focus = true;
    // The remote chat "Index the crawl" on `scraping`.
    select_chat(&mut a, "ses_r1");
    a.on_key(Stroke::key("return"));
    assert_eq!(a.client.base(), "http://scraping:4096");
    assert_eq!(a.fleet.env.as_deref(), Some("scraping"));
    assert_eq!(requested.lock().unwrap().as_slice(), &["dev_b".to_string()][..]);
    assert!(a.dialogs.is_empty(), "switching does not open a read-only summary dialog");
}

#[test]
fn a_remote_chat_still_opens_a_read_only_summary() {
    let mut a = seeded();
    // With no switch hook, `apply_switch` falls back to the read-only summary.
    let groups = a.fleet_groups();
    let machine = groups[1].machine.clone();
    let chat = groups[1].chats[0].clone();
    a.apply_switch(&machine, Some(&chat));
    // Still on the local route: nothing was opened for writing.
    assert_eq!(a.route, Route::Home);
    let d = a.dialogs.last().expect("a summary dialog");
    assert_eq!(d.purpose, "fleet-chat");
    let text = match &d.body {
        Body::Text(t) => t.lines.iter().map(|l| l.segs.iter().map(|s| s.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n"),
        _ => panic!("expected a text dialog"),
    };
    assert!(text.contains("scraping"), "{text}");
    assert!(text.contains("Read-only"), "the banner says it is another machine's: {text}");
}

/// A switch hook for the tests: resolves any machine to an endpoint that names it in the URL,
/// and records each request. Returns `Some(endpoint)`; the `password` is set in the first test.
fn switch_hook(password: Option<&str>, requested: &std::sync::Arc<std::sync::Mutex<Vec<String>>>) -> SwitchHook {
    let password = password.map(|p| p.to_string()); // the hook must be `'static`
    let sink = requested.clone();
    SwitchHook::new(move |m: &RemoteMachine| -> anyhow::Result<Option<crate::api::Endpoint>> {
        sink.lock().unwrap().push(m.id.clone());
        Ok(Some(crate::api::Endpoint { url: format!("http://{}:4096", m.name.to_lowercase()), password: password.clone() }))
    })
}

#[test]
fn picker_enter_on_a_remote_machine_switches_the_environment() {
    let mut a = seeded();
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    assert!(a.run_command("fleet.focus", None));
    assert_eq!(a.dialogs.last().map(|d| d.purpose.as_str()), Some("env"));
    // The local row is selected; `j` lands on scraping's row, `enter` activates it.
    a.on_key(Stroke::key("j"));
    a.on_key(Stroke::key("return"));
    assert_eq!(a.client.base(), "http://scraping:4096");
    assert_eq!(a.opts.url, "http://scraping:4096");
    assert_eq!(a.opts.password.as_deref(), Some("secret"));
    assert_eq!(a.route, Route::Home);
    assert!(a.dialogs.is_empty(), "the picker closed on success");
    assert_eq!(requested.lock().unwrap().as_slice(), &["dev_b".to_string()][..], "the picker asked for the chosen machine");
    assert_eq!(a.fleet.env.as_deref(), Some("scraping"), "the rail now names the connected environment");
    assert_eq!(a.fleet_groups()[0].machine.name, "scraping");
    // Idempotent: switching to the same machine again targets the same endpoint.
    let m = a.fleet.snapshot.as_ref().unwrap().machines[0].0.clone();
    a.apply_switch(&m, None);
    assert_eq!(a.client.base(), "http://scraping:4096");
    assert_eq!(requested.lock().unwrap().len(), 2);
}

#[test]
fn picker_switch_works_for_a_machine_with_no_chats() {
    let mut a = fleet_app();
    a.size = (120, 30);
    a.fleet.snapshot = Some(FleetSnapshot { local_id: Some("dev_local".into()), machines: vec![machine("dev_b", "scraping", vec![])] });
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(None, &requested));
    assert!(a.run_command("fleet.focus", None));
    a.on_key(Stroke::key("j"));
    a.on_key(Stroke::key("return"));
    assert_eq!(a.client.base(), "http://scraping:4096");
    assert_eq!(requested.lock().unwrap().as_slice(), &["dev_b".to_string()][..]);
}

#[test]
fn esc_dismisses_the_picker_without_switching() {
    let mut a = seeded();
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(None, &requested));
    a.run_command("fleet.focus", None);
    a.on_key(Stroke::key("j"));
    a.on_key(Stroke::key("escape"));
    assert!(a.dialogs.is_empty(), "esc closes the picker");
    assert!(requested.lock().unwrap().is_empty(), "no switch was requested");
    assert_eq!(a.fleet.env, None, "the connected environment did not change");
}

#[test]
fn picking_this_machine_just_closes_the_picker() {
    let mut a = seeded();
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(None, &requested));
    a.run_command("fleet.focus", None);
    // Row zero (value "") is the connected environment; activating it changes nothing.
    a.on_key(Stroke::key("return"));
    assert!(a.dialogs.is_empty());
    assert!(requested.lock().unwrap().is_empty());
}

#[test]
fn fleet_off_leaves_the_rail_exactly_as_it_was() {
    // The same app, once with the fleet and once without it: the rail must not change a cell.
    // `on` and `off` differ by `tabs.fleet`, not by the layout — the fleet is what turns the rail
    // into the environment list, so that is the key the comparison has to flip.
    let on = seeded();
    let mut off = seeded();
    off.config = crate::config::Config::from_value(json!({ "tabs": { "mode": "on", "layout": "vertical", "fleet": false }, "animations": false }));
    assert!(on.fleet_rail());
    assert!(!off.fleet_rail());
    assert!(!off.fleet_enabled(), "the key is off, so no fleet either");
    let with_hook_off = render(&mut off, 120, 30);
    // …and with no hook at all, which is what every existing user has.
    let mut bare = seeded();
    bare.config = off.config.clone();
    bare.fleet = Fleet::default();
    let without = render(&mut bare, 120, 30);
    assert_eq!(with_hook_off, without);
    let joined = with_hook_off.join("\n");
    assert!(joined.contains("Fix parser bug"), "the old rail lists the tab: {joined}");
    assert!(!joined.contains("this machine"), "{joined}");
    assert!(!joined.contains("scraping"), "{joined}");
}

#[test]
fn fleet_rail_does_not_need_vertical_layout() {
    // The fleet is a fleet concept: horizontal tabs plus the fleet key still gets the environment rail.
    let mut a = horizontal_fleet_app();
    a.size = (140, 30);
    assert!(a.fleet_rail());
    assert!(!a.vertical_tabs_fit(), "the tab rail still needs the vertical layout");
    assert!(a.rail_drawn(), "the rail is laid out even though the tabs are a horizontal strip");
}

#[test]
fn fleet_rail_still_needs_width() {
    let mut a = horizontal_fleet_app();
    // 70 columns: the rail would eat the transcript, so it stays hidden.
    a.size = (70, 30);
    assert!(!a.fleet_rail());
    assert!(!a.rail_drawn());
    // But the picker is a centered modal, like ctrl+p: it works at ANY width.
    assert!(a.run_command("fleet.focus", None));
    assert!(!a.dialogs.is_empty());
}

#[test]
fn fleet_rail_fits_a_ninety_two_column_pane() {
    // Regression: a 92-column pane (a split tmux window) has room for the rail and a readable
    // transcript. The old gate asked for rail + 64 and silently ate `ctrl+x e`.
    let mut a = horizontal_fleet_app();
    a.size = (92, 47);
    assert!(a.fleet_rail(), "92 columns fits a 30-column rail plus content");
    assert!(a.rail_drawn());
    assert!(a.run_command("fleet.focus", None), "the picker opens at 92 columns too");
}

#[test]
fn fleet_rail_still_needs_the_config_key() {
    let mut a = horizontal_fleet_app();
    a.config = crate::config::Config::from_value(json!({
        "tabs": { "mode": "on", "layout": "horizontal", "fleet": false },
        "animations": false,
    }));
    a.size = (200, 30);
    assert!(!a.fleet_rail(), "no key, no rail, however wide the terminal");
    assert!(!a.rail_drawn());
}

#[test]
fn the_tab_rail_still_requires_vertical_layout() {
    // Guard against the regression: decoupling the fleet must not decouple the *tab* rail.
    let mut a = horizontal_fleet_app();
    a.size = (200, 30);
    assert!(!a.vertical_tabs_fit());
    assert!(!a.vertical_tabs(), "the tab rail needs `tabs.layout == vertical`");
}

#[test]
fn the_rail_paints_under_horizontal_tabs() {
    // The predicate being true is not enough: the draw path must reserve the columns and paint.
    let mut a = horizontal_fleet_app();
    session(&mut a);
    a.tabs = vec!["ses_test".into()];
    a.fleet.snapshot = Some(snapshot());
    a.route = Route::Home;
    let lines = render(&mut a, 140, 30);
    let joined = lines.join("\n");
    assert!(joined.contains(LOCAL_MACHINE), "the rail painted the connected-environment header:\n{joined}");
    assert!(joined.contains("scraping"), "the rail painted the other machine's header:\n{joined}");
    assert!(joined.contains("Index the crawl"), "the rail painted the other machine's chat:\n{joined}");
    // The header is inside the rail's columns, not at the far left of a strip row.
    let row = lines.iter().find(|l| l.contains(LOCAL_MACHINE)).unwrap();
    assert!(row.find(LOCAL_MACHINE).unwrap() < 30, "the header sits in the rail: {row}");
}

#[test]
fn the_wire_reply_parses_leniently() {
    let value = json!({
        "machine": { "id": "dev_abc", "name": "scraping" },
        "sessions": [{
            "id": "ses_1",
            "title": "Fix the parser",
            "model": { "providerID": "100milionseek", "id": "deepseek-v4.1-flash-free" },
            "cost": 0.42,
            "tokens": { "input": 100, "output": 20, "reasoning": 0, "cache": { "read": 0, "write": 0 } },
            "time": { "created": 0, "updated": 0, "busy": 5, "idle": 4 },
            "outcome": "succeeded",
            "directory": "/srv/app",
            "pending": [{ "id": "per_1", "action": "bash", "resources": ["rm -rf build"], "agent": "build" }],
            // A newer peer may add fields: they must not break the parse.
            "futureField": true
        }, {
            "id": "ses_2",
            "title": "No permissions",
            // `pending` omitted entirely, as a peer older than the field would send it.
            "cost": 0,
            "location": { "directory": "/srv/app" }
        }]
    });
    let (m, sessions) = parse_fleet_machine("fallback", &value).unwrap();
    assert_eq!(m.name, "scraping");
    assert!(m.online && m.error.is_none());
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0].pending.len(), 1);
    assert_eq!(sessions[0].pending[0].action, "bash");
    assert!(sessions[1].pending.is_empty(), "a missing `pending` is empty, not an error");
    // Busy while the last start is newer than the last finish.
    assert_eq!(remote_status(&sessions[0]).busy, true);
}

#[test]
fn a_reply_without_a_name_falls_back_to_the_device_name() {
    let value = json!({ "machine": { "id": "dev_abc" }, "sessions": [] });
    let (m, sessions) = parse_fleet_machine("scraping", &value).unwrap();
    assert_eq!(m.name, "scraping");
    assert!(sessions.is_empty());
}

#[test]
fn the_machine_you_switched_away_from_stays_a_switch_target() {
    // The snapshot lists this machine's own device too (the hook no longer filters it out), which
    // is the only row that can take you back after a switch.
    let mut a = seeded();
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![
            machine("dev_local", "laptop", vec![remote("ses_l1", "Laptop chat", vec![])]),
            machine("dev_b", "scraping", vec![remote("ses_r1", "Index the crawl", vec![])]),
        ],
    });

    // Before switching: this machine is the environment we are on, so its snapshot row is not
    // drawn a second time — the rail stays "local group + the peers".
    let groups = a.fleet_groups();
    assert_eq!(groups.iter().map(|g| g.machine.name.as_str()).collect::<Vec<_>>(), vec![LOCAL_MACHINE, "scraping"]);
    assert!(a.run_command("fleet.focus", None));
    assert_eq!(picker_rows(&a).iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), vec![LOCAL_MACHINE, "scraping"]);

    // Switch to scraping through the picker that `fleet.focus` just opened.
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    a.on_key(Stroke::key("j"));
    a.on_key(Stroke::key("return"));
    assert_eq!(a.fleet.env.as_deref(), Some("scraping"));

    // Now the machine we came from is a peer, listed once, and it is a switch target again.
    let groups = a.fleet_groups();
    assert_eq!(groups.iter().map(|g| g.machine.name.as_str()).collect::<Vec<_>>(), vec!["scraping", "laptop"]);
    assert_eq!(groups[1].machine.id, "dev_local");
    assert!(a.run_command("fleet.focus", None));
    assert_eq!(picker_rows(&a).iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), vec!["scraping", "laptop"]);

    // And entering that environment row really moves the client back to it. The rail has the
    // keyboard here, so the env rows are selectable directly.
    a.dialogs.clear();
    a.fleet.focus = true;
    select_env(&mut a, "laptop");
    a.on_key(Stroke::key("return"));
    assert_eq!(a.client.base(), "http://laptop:4096");
    assert_eq!(a.fleet.env.as_deref(), Some("laptop"));
}

#[test]
fn a_remote_reply_lists_only_root_sessions() {
    // A peer running a newer responder filters children in its query; an older one still sends its
    // whole session list. The rail lists chats, so a subagent's session must not appear as one.
    let value = json!({
        "machine": { "id": "dev_abc", "name": "scraping" },
        "sessions": [
            { "id": "ses_root", "title": "Root chat", "parentID": null },
            { "id": "ses_child", "title": "Subagent child", "parentID": "ses_root" },
        ],
    });
    let (_, sessions) = parse_fleet_machine("scraping", &value).unwrap();
    assert_eq!(sessions.iter().map(|s| s.session.id.as_str()).collect::<Vec<_>>(), vec!["ses_root"]);
}

#[test]
fn the_picker_counts_the_same_chats_the_rail_shows() {
    // After a switch no tab is open here, but the connected server still has chats. The picker used
    // to count `tabs` and said "0 chats" beside a rail listing them.
    let mut a = seeded();
    a.tabs.clear();
    for (id, updated) in [("ses_a", 20), ("ses_b", 10)] {
        a.store.remember(SessionInfo {
            id: id.into(),
            title: Some(id.into()),
            time: SessionTime { updated, ..Default::default() },
            ..Default::default()
        });
    }
    let rail_chats = a.fleet_groups()[0].chats.len();
    assert!(a.run_command("fleet.focus", None));
    let rows = picker_rows(&a);
    assert!(rows[0].1.contains(&format!("{rail_chats} chats")), "picker must agree with the rail: {rows:?}");
}
