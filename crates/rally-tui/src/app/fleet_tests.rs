//! The fleet: the always-on rail shows the connected environment first, then every other machine
//! with its chats, while the centered `ctrl+x e` picker is the switching surface. Also covers
//! failures that stay contained, the attention dot, the wire contract and the rail's width gate.

use super::fleet::{chat_rows, cycle_next, fleet_rows, fleet_content_width, selectable_rows, parse_fleet_machine, remote_status, Fleet, FleetChat, FleetRow, FleetSnapshot, FleetSource, MachineGroup, LOCAL_MACHINE, FLEET_RAIL_MIN_WIDTH, PendingPermission, RemoteMachine, RemoteSession, SwitchHook};
use super::tabs::{TabStatus, SESSION_CONTENT_MIN_WIDTH, SESSION_SIDEBAR_MAX_WIDTH, SESSION_TABS_COMPACT_WIDTH};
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
            // Idle 2, viewed 0: the peer reported a finished turn nobody has read, which is what
            // keeps these chats on the rail (`FleetChat::is_active`).
            time: SessionTime { created: 1, updated: 2, idle: Some(2), viewed: Some(0), ..Default::default() },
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
    // The fixture session is finished and not read yet: that is what keeps it on the rail now that
    // an open tab alone is not a reason. Older than the two remote chats so the ordering the
    // assertions read stays "newest first".
    let mut local = a.store.session("ses_test").cloned().expect("the fixture session");
    local.time = SessionTime { updated: 10, idle: Some(10), viewed: Some(0), ..Default::default() };
    a.store.remember(local);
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
        // The model and cost now sit on their own line under the chat, never selectable.
        FleetRow::ChatMeta(0, 0),
        FleetRow::AgentMachine(1),
        FleetRow::Chat(1, 0),
        FleetRow::ChatMeta(1, 0),
        FleetRow::AgentMachine(2),
        FleetRow::Chat(2, 0),
        FleetRow::ChatMeta(2, 0),
    ]);
    // Only environments and chats are selections: a meta line is context for the chat above it.
    let selectable = selectable_rows(&fleet_rows(&groups));
    assert_eq!(selectable.len(), 6, "three environments and three chats");
    assert!(
        !selectable.iter().any(|&i| matches!(fleet_rows(&groups)[i], FleetRow::ChatMeta(..))),
        "a model subline is never a selection"
    );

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
            // Finished and not read yet: that is what keeps a chat on the active-only rail.
            time: SessionTime { updated, idle: Some(updated), ..Default::default() },
            ..Default::default()
        });
    }
    // A child session belongs to its root's transcript, not to the rail.
    a.store.remember(SessionInfo {
        id: "ses_child".into(),
        parent_id: Some("ses_a".into()),
        title: Some("Child session".into()),
        time: SessionTime { updated: 99, idle: Some(99), ..Default::default() },
        ..Default::default()
    });

    let groups = a.fleet_groups();
    assert_eq!(groups[0].machine.name, "scraping");
    assert_eq!(groups[0].chats.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["ses_a", "ses_b"], "root sessions only, newest first");
    assert!(groups[0].chats.iter().all(|c| c.machine.is_none()), "the switched server's chats are local rows");
    // The unfiltered merge (the alert diff's input, and the picker's total) still holds both.
    let all = a.fleet_groups_from(a.fleet.snapshot.as_ref());
    assert_eq!(all[0].chats.len(), 2);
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
            time: SessionTime { updated: 20 - i as i64, idle: Some(20 - i as i64), ..Default::default() },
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
        // Finished and not read: an active chat, so it is on the rail and can be opened.
        time: SessionTime { updated: 50, idle: Some(50), ..Default::default() },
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
fn a_running_chat_open_as_a_tab_stays_busy_after_an_environment_switch() {
    // Arrange: a switch replaced the whole store, so the live `active` map is empty and only the
    // persisted timestamps are left. `ses_test` is an open tab with a turn in flight.
    let mut a = seeded();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 30, busy: Some(29), idle: Some(20), viewed: Some(0), ..Default::default() },
        ..Default::default()
    });

    // Act
    let status = a.tab_status("ses_test");
    let groups = a.fleet_groups();
    let chat = groups[0].chats.iter().find(|c| c.id == "ses_test").expect("the running tab is on the rail");

    // Assert
    assert!(a.store.active.is_empty(), "the post-switch store has no live active entry");
    assert!(!a.store.is_running("ses_test"));
    assert!(status.busy, "tab_status falls back to time.busy > time.idle");
    assert!(chat.is_active(), "a running chat belongs on the rail");
    assert!(chat.status.busy, "the rail row shows the spinner, not the idle dot");
}

#[test]
fn a_finished_read_chat_open_as_a_tab_is_not_on_the_rail_after_a_switch() {
    // Arrange: an open tab whose last turn finished after it started and which was read. This used
    // to stay on the rail (an open tab was its own reason to be there), so the rail never shrank.
    let mut a = seeded();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 30, busy: Some(20), idle: Some(30), viewed: Some(30), ..Default::default() },
        ..Default::default()
    });

    // Act
    let status = a.tab_status("ses_test");
    let groups = a.fleet_groups();
    let chat = groups[0].chats.iter().find(|c| c.id == "ses_test");

    // Assert
    assert!(a.store.active.is_empty(), "the post-switch store has no live active entry");
    assert!(!status.busy, "time.idle >= time.busy means the turn is over");
    assert_eq!(status.unread, None, "idle <= viewed means it was read");
    assert!(chat.is_none(), "a finished, read chat is history even with its tab open: {:?}", groups[0].chats.iter().map(|c| &c.id).collect::<Vec<_>>());
    assert!(!FleetChat { id: "ses_test".into(), machine: None, title: "Fix parser bug".into(), model: None, cost: 0.0, status, pending: vec![] }.is_active(), "nothing is running, waiting or unread");
}

#[test]
fn the_switched_servers_active_set_repopulates_a_tabs_spinner() {
    // Arrange: post-switch, with a finished-looking persisted pair and no live entry, the tab is
    // idle — only the new server's active set can say otherwise.
    let mut a = seeded();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 30, busy: Some(20), idle: Some(30), viewed: Some(30), ..Default::default() },
        ..Default::default()
    });
    assert!(!a.tab_status("ses_test").busy, "no live entry yet, and the timestamps say finished");

    // Act: what `Effect::ActiveSync` / the post-switch read hands the store.
    a.adopt_switched_active(&json!({ "ses_test": { "type": "running" } }));

    // Assert
    assert!(a.store.is_running("ses_test"), "the active set is the live source again");
    assert!(a.tab_status("ses_test").busy, "and the tab shows its spinner");
    let groups = a.fleet_groups();
    let chat = groups[0].chats.iter().find(|c| c.id == "ses_test").expect("the running tab is on the rail");
    assert!(chat.status.busy);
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
fn switching_to_a_machine_adopts_a_directory_that_machine_reported() {
    let mut a = seeded();
    a.opts.directory = "/home/me/project".into();
    a.client.directory = "/home/me/project".into();
    let groups = a.fleet_groups();
    let machine = groups[1].machine.clone();
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(None, &requested));
    a.apply_switch(&machine, None);
    // The fixture's chat on scraping lives in /srv/app. Every later request must use a path
    // that machine has, not the directory this PC was launched in.
    assert_eq!(a.opts.directory, "/srv/app");
    assert_eq!(a.client.directory, "/srv/app");
    assert_eq!(a.store.directory, "/srv/app");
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
fn every_environment_is_still_listed_when_nothing_is_running() {
    // Arrange: nothing is running, waiting or unread on any machine. The rail used to be an empty
    // environments list with no explanation of where the chats went.
    let mut a = seeded();
    let read = |id: &str, title: &str| {
        let mut s = remote(id, title, vec![]);
        s.session.time.viewed = Some(s.session.time.idle.unwrap_or(0));
        s
    };
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "scraping", vec![read("ses_r1", "Done and read")]), machine("dev_c", "build box", vec![])],
    });
    // The local fixture chat is finished and read too, and its tab is closed.
    a.tabs.clear();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 3, idle: Some(3), viewed: Some(3), ..Default::default() },
        ..Default::default()
    });

    // Act
    let groups = a.fleet_groups();
    let rows = fleet_rows(&groups);
    let selectable = selectable_rows(&rows);

    // Assert: the environments survive, and the hint explains the empty agents list.
    assert!(groups.iter().all(|g| g.chats.is_empty()), "{groups:?}");
    assert_eq!(
        rows,
        vec![
            FleetRow::Section("environments"),
            FleetRow::Machine(0),
            FleetRow::Machine(1),
            FleetRow::Machine(2),
            FleetRow::Section("agents"),
            FleetRow::Hint("nothing running · ctrl+x l for all chats"),
        ],
        "no machine headers, one hint: {rows:?}"
    );
    // It is drawn, muted, and never selectable — the environments stay the only cursor targets.
    let hint = rows.iter().position(|r| matches!(r, FleetRow::Hint(_))).expect("the hint row");
    assert!(!selectable.contains(&hint), "the hint is never a selection");
    assert_eq!(selectable.len(), 3, "three environments, no chats: {rows:?}");
    assert!(selectable.iter().all(|&i| matches!(rows[i], FleetRow::Machine(_))), "only environments are selectable: {rows:?}");
    let joined = render(&mut a, 120, 30).join("\n");
    assert!(joined.contains("environments"), "{joined}");
    assert!(joined.contains("nothing running · ctrl+x l for all chats"), "the hint is drawn:\n{joined}");
    assert!(!joined.contains("Done and read"), "a read chat is not on the rail:\n{joined}");

    // Moving the cursor never lands on the hint, and does not panic on a chat-less rail.
    a.fleet.focus = true;
    for _ in 0..8 {
        a.on_key(Stroke::key("down"));
        let rows = fleet_rows(&a.fleet_groups());
        let index = selectable_rows(&rows)[a.fleet.selected];
        assert!(matches!(rows[index], FleetRow::Machine(_)), "landed on {:?}", rows[index]);
    }

    // One chat starts waiting: the hint is gone and only that machine's header comes back.
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "scraping", vec![remote("ses_r1", "Needs a look", vec![PendingPermission { id: "per_1".into(), action: "bash".into(), resources: vec![], agent: None }])])],
    });
    let rows = fleet_rows(&a.fleet_groups());
    assert!(rows.contains(&FleetRow::Section("agents")), "{rows:?}");
    assert!(!rows.iter().any(|r| matches!(r, FleetRow::Hint(_))), "a live chat replaces the hint: {rows:?}");
    assert!(rows.contains(&FleetRow::AgentMachine(1)), "only the machine with an active chat: {rows:?}");
    assert!(!rows.contains(&FleetRow::AgentMachine(2)), "{rows:?}");
}

#[test]
fn sync_fleet_selection_clamps_when_the_chat_it_was_on_disappears() {
    // Arrange: the cursor sits on the local chat because its turn is running. The turn then ends and
    // is read, so the chat leaves the rail and the rail shrinks under the cursor. Only this machine
    // is in the fleet, so the chat is the last selectable row — the position a stale cursor would
    // fall off.
    let mut a = seeded();
    a.fleet.snapshot = None;
    a.fleet.focus = true;
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 20, busy: Some(20), idle: Some(10), viewed: Some(0), ..Default::default() },
        ..Default::default()
    });
    a.route = Route::Session("ses_test".into());
    a.sync_fleet_selection();
    let on_chat = a.fleet.selected;
    assert!(on_chat > 0, "the cursor is on a chat, past the environments");

    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 30, busy: Some(20), idle: Some(30), viewed: Some(30), ..Default::default() },
        ..Default::default()
    });
    assert!(a.fleet_groups()[0].chats.is_empty(), "the chat left the rail with nothing running");

    // Act
    a.sync_fleet_selection();

    // Assert: clamped to the last selectable row, never past the end.
    let groups = a.fleet_groups();
    let rows = fleet_rows(&groups);
    let selectable = selectable_rows(&rows);
    assert!(a.fleet.selected < selectable.len(), "the cursor stays on a real row: {} of {}", a.fleet.selected, selectable.len());
    assert_eq!(a.fleet.selected, selectable.len() - 1, "clamped to the last row");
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
fn a_remote_chat_is_unread_only_while_viewed_lags_idle() {
    let status = |idle: i64, viewed: Option<i64>| {
        let mut rs = remote("ses_1", "Fix the parser", vec![]);
        rs.session.time.idle = Some(idle);
        rs.session.time.viewed = viewed;
        remote_status(&rs)
    };
    // The wire now reports `viewed`, so the same rule as a local chat applies: read from `idle`.
    assert_eq!(status(10, Some(10)).unread, None, "read at exactly the finish");
    assert_eq!(status(10, Some(12)).unread, None, "read after the finish");
    assert_eq!(status(10, Some(9)).unread, Some("activity"), "a finish newer than the read is unread");
    assert_eq!(status(10, Some(0)).unread, Some("activity"), "never viewed is unread");
    // A failed turn keeps its own marker, read or not.
    let mut failed = remote("ses_2", "Failed", vec![]);
    failed.session.time = SessionTime { idle: Some(10), viewed: Some(9), ..Default::default() };
    failed.session.outcome = Some("failed".into());
    assert_eq!(remote_status(&failed).unread, Some("error"));

    // An old peer sends no `viewed` at all. Deserialised as `None`, that is "cannot tell", so the
    // chat counts as unread — and therefore active — rather than vanishing off the rail.
    assert_eq!(status(10, None).unread, Some("activity"), "a missing `viewed` is not read");
}

#[test]
fn only_active_chats_are_on_the_rail() {
    let mut a = seeded();
    // Idle and read: history, not the live board.
    let mut read = remote("ses_read", "Old and read", vec![]);
    read.session.time = SessionTime { created: 1, updated: 2, idle: Some(2), viewed: Some(2), ..Default::default() };
    // Finished, not read: still needs a look.
    let unread = remote("ses_unread", "Finished, unread", vec![]);
    // A turn running now.
    let mut busy = remote("ses_busy", "Working", vec![]);
    busy.session.time = SessionTime { created: 1, updated: 5, busy: Some(5), idle: Some(2), viewed: Some(2), ..Default::default() };
    // Waiting on an approval.
    let waiting = remote("ses_wait", "Needs approval", vec![PendingPermission { id: "per_1".into(), action: "bash".into(), resources: vec!["rm -rf build".into()], agent: None }]);
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "scraping", vec![read, unread, busy, waiting])],
    });
    a.tabs.clear();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 3, idle: Some(3), viewed: Some(3), ..Default::default() },
        ..Default::default()
    });

    let ids: Vec<String> = a.fleet_groups()[1].chats.iter().map(|c| c.id.clone()).collect();
    assert_eq!(ids, vec!["ses_unread", "ses_busy", "ses_wait"], "the read chat is gone");
    // The raw merge keeps it: the alert diff compares consecutive snapshots and must see it.
    let all = a.fleet_groups_from(a.fleet.snapshot.as_ref());
    assert_eq!(all[1].chats.len(), 4, "`fleet_groups_from` stays unfiltered");

    // An open tab is not a reason on its own: idle and read, it is history even in a tab here.
    let mut quiet = fleet_app();
    quiet.size = (120, 30);
    quiet.store.remember(SessionInfo {
        id: "ses_open".into(),
        title: Some("Open here".into()),
        time: SessionTime { updated: 3, idle: Some(3), viewed: Some(3), ..Default::default() },
        ..Default::default()
    });
    assert!(quiet.fleet_groups()[0].chats.is_empty(), "not open, not active");
    quiet.tabs = vec!["ses_open".into()];
    assert!(quiet.fleet_groups()[0].chats.is_empty(), "an open tab does not keep a finished, read chat on the rail: {:?}", quiet.fleet_groups()[0].chats.iter().map(|c| &c.id).collect::<Vec<_>>());
}

#[test]
fn a_finished_read_chat_is_not_on_the_rail_even_with_a_tab_open() {
    // Arrange: the exact bug — a chat left open in a tab whose turn finished and which was read.
    // The old rule added "open in a tab here" as a reason of its own, so it never left the rail.
    let mut a = seeded();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 30, busy: Some(20), idle: Some(30), viewed: Some(30), ..Default::default() },
        ..Default::default()
    });
    assert!(a.tabs.iter().any(|t| t == "ses_test"), "its tab is open here");

    // Act
    let groups = a.fleet_groups();

    // Assert: not busy, not unread, so history — the open tab is not a reason.
    assert!(!groups[0].chats.iter().any(|c| c.id == "ses_test"), "an idle, fully read chat is off the rail even with its tab open: {:?}", groups[0].chats.iter().map(|c| &c.id).collect::<Vec<_>>());
}

#[test]
fn a_running_chat_is_on_the_rail() {
    // Arrange: a turn is in flight (`time.busy` newer than `time.idle`).
    let mut a = seeded();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 29, busy: Some(29), idle: Some(20), ..Default::default() },
        ..Default::default()
    });

    // Act
    let groups = a.fleet_groups();

    // Assert
    let chat = groups[0].chats.iter().find(|c| c.id == "ses_test").expect("a running chat is on the rail");
    assert!(chat.status.busy, "the row carries the spinner");
}

#[test]
fn an_unread_finished_chat_stays_on_the_rail_until_it_is_read() {
    // Arrange: finished, never looked at (`idle` newer than `viewed`) — the one thing that keeps a
    // finished chat on the rail, so it shows up once and then clears itself.
    let mut a = seeded();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 30, idle: Some(30), viewed: Some(10), ..Default::default() },
        ..Default::default()
    });

    // Act
    let before = a.fleet_groups();

    // Assert: unread, so present.
    assert!(before[0].chats.iter().any(|c| c.id == "ses_test"), "a finished, unread chat stays until it is read: {:?}", before[0].chats.iter().map(|c| &c.id).collect::<Vec<_>>());

    // Act: the user opens it, which records the view (`idle <= viewed`).
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 30, idle: Some(30), viewed: Some(30), ..Default::default() },
        ..Default::default()
    });
    let after = a.fleet_groups();

    // Assert: read, so gone — no special case needed.
    assert!(!after[0].chats.iter().any(|c| c.id == "ses_test"), "reading it takes it off the rail: {:?}", after[0].chats.iter().map(|c| &c.id).collect::<Vec<_>>());
}

#[test]
fn a_chat_with_a_pending_permission_stays_on_the_rail_even_when_idle() {
    // Arrange: nothing is running and the turn is read, but a permission request is waiting on the
    // user — that is the rail's whole job.
    let mut a = seeded();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 30, idle: Some(30), viewed: Some(30), ..Default::default() },
        ..Default::default()
    });
    a.store.permissions.insert(
        "ses_test".into(),
        vec![PermissionRequest { id: "per_1".into(), action: "bash".into(), resources: vec!["rm -rf build".into()], ..Default::default() }],
    );

    // Act
    let groups = a.fleet_groups();

    // Assert
    let chat = groups[0].chats.iter().find(|c| c.id == "ses_test").expect("a waiting chat is on the rail");
    assert_eq!(chat.status.attention, Some("permission"), "the row carries the attention dot");
    assert!(!chat.status.busy && chat.status.unread.is_none(), "attention alone keeps it there");
}

#[test]
fn the_model_subline_is_under_the_title_and_never_selectable() {
    let mut a = seeded();
    let groups = a.fleet_groups();
    let rows = fleet_rows(&groups);
    let chat = rows.iter().position(|r| *r == FleetRow::Chat(0, 0)).expect("the local chat");
    assert_eq!(rows[chat + 1], FleetRow::ChatMeta(0, 0), "the model line follows its chat");
    let selectable = selectable_rows(&rows);
    assert!(!selectable.contains(&(chat + 1)), "the model line is never a selection");
    // Moving through the rail never lands on it, and it does not shift the selection arithmetic.
    a.fleet.focus = true;
    for _ in 0..20 {
        a.on_key(Stroke::key("down"));
        let rows = fleet_rows(&a.fleet_groups());
        let index = selectable_rows(&rows)[a.fleet.selected];
        assert!(matches!(rows[index], FleetRow::Machine(_) | FleetRow::Chat(..)), "landed on {:?}", rows[index]);
    }

    // The drawn line carries the model and cost, on its own row, indented under the title.
    let lines = render(&mut a, 120, 30);
    // Only chat rows are mouse targets: the model line is not a tab hit.
    let local_chats = a.fleet_groups().iter().flat_map(|g| g.chats.iter()).filter(|c| c.machine.is_none()).count();
    let chat_hits = a.tab_hits.iter().filter(|(_, id)| id.is_some()).count();
    assert_eq!(chat_hits, local_chats, "one hit target per chat row, none for the model line: {:?}", a.tab_hits);
    let meta = lines.iter().position(|l| l.contains("deepseek-v4.1-flash-free")).unwrap_or_else(|| panic!("{}", lines.join("\n")));
    assert!(lines[meta].contains("$0.42") || lines[meta].contains("0.42"), "model and cost share the line: {}", lines[meta]);
    let title = lines.iter().position(|l| l.contains("Fix parser bug")).expect("the title row");
    assert!(meta > title, "the model line is below the title:\n{}", lines.join("\n"));
    assert!(!lines[title].contains("deepseek"), "the title row no longer carries the model: {}", lines[title]);
    // Compare columns in characters, not bytes: the status dot is multi-byte.
    let column = |line: &str, needle: &str| line.find(needle).map(|b| line[..b].chars().count());
    assert_eq!(column(&lines[meta], "deepseek"), column(&lines[title], "Fix parser bug"), "the subline starts at the title's column:\n{}", lines.join("\n"));

    // A chat with neither model nor cost gets no line at all.
    let bare = FleetChat { id: "ses_bare".into(), machine: Some("dev_b".into()), title: "No model".into(), model: None, cost: 0.0, status: TabStatus { busy: true, ..Default::default() }, pending: vec![] };
    let groups = vec![MachineGroup { machine: RemoteMachine { id: "dev_b".into(), name: "scraping".into(), online: true, error: None }, chats: vec![bare] }];
    assert_eq!(fleet_rows(&groups), vec![FleetRow::Section("environments"), FleetRow::Machine(0), FleetRow::Section("agents"), FleetRow::AgentMachine(0), FleetRow::Chat(0, 0)], "no meta row without a model or cost");

    // Nor does a peer that reports an empty model id: the line would be blank, which is the same
    // as having none.
    let blank = FleetChat { id: "ses_blank".into(), machine: Some("dev_b".into()), title: "Blank model".into(), model: Some(String::new()), cost: 0.0, status: TabStatus { busy: true, ..Default::default() }, pending: vec![] };
    let groups = vec![MachineGroup { machine: RemoteMachine { id: "dev_b".into(), name: "scraping".into(), online: true, error: None }, chats: vec![blank] }];
    assert_eq!(fleet_rows(&groups), vec![FleetRow::Section("environments"), FleetRow::Machine(0), FleetRow::Section("agents"), FleetRow::AgentMachine(0), FleetRow::Chat(0, 0)], "an empty model id draws no blank line");
}

#[test]
fn the_model_subline_counts_toward_the_rail_width() {
    // If the subline were left out of the measurement the rail would size itself to the title and
    // then clip the model, so the very thing the extra line exists for would be cut off.
    let remote = |model: Option<&str>| MachineGroup {
        machine: RemoteMachine { id: "dev_b".into(), name: "m".into(), online: true, error: None },
        chats: vec![FleetChat {
            id: "ses_1".into(),
            machine: Some("dev_b".into()),
            title: "t".into(),
            model: model.map(String::from),
            cost: 0.0,
            status: TabStatus { busy: true, ..Default::default() },
            pending: vec![],
        }],
    };
    let measure = |g: MachineGroup| fleet_content_width(std::slice::from_ref(&g), &fleet_rows(std::slice::from_ref(&g)));
    let without = measure(remote(None));
    let with = measure(remote(Some("a-model-name-longer-than-any-title")));
    assert!(with > without, "the longest subline sets the width: {without} -> {with}");
}

#[test]
fn the_rail_width_fits_the_content_and_is_clamped() {
    let mut a = seeded();
    a.size = (120, 30);
    assert!(a.rail_auto, "content fitting is the default");
    let narrow = a.rail_width();
    // A long title on the rail asks for more columns.
    a.store.remember(SessionInfo {
        id: "ses_long".into(),
        title: Some("An extremely long chat title that needs far more room than the default rail".into()),
        time: SessionTime { updated: 60, idle: Some(60), ..Default::default() },
        ..Default::default()
    });
    let wide = a.rail_width();
    assert!(wide > narrow, "the width grew with the content: {narrow} -> {wide}");
    assert!(wide <= SESSION_SIDEBAR_MAX_WIDTH, "never past the rail ceiling: {wide}");
    // Frame to frame it is stable: computed from the content, not from the drawn result.
    assert_eq!(a.rail_width(), wide);
    let _ = render(&mut a, 120, 30);
    assert_eq!(a.rail_width(), wide, "drawing does not feed back into the width");

    // A quiet fleet does not collapse to nothing.
    let mut quiet = fleet_app();
    quiet.size = (120, 30);
    assert!(quiet.rail_width() >= FLEET_RAIL_MIN_WIDTH, "the floor holds: {}", quiet.rail_width());
    // The content measurement itself: the widest line plus its margins.
    let groups = a.fleet_groups();
    let measured = fleet_content_width(&groups, &fleet_rows(&groups));
    assert!(measured > 0, "a measured width for the content");
    assert!(a.rail_width() <= SESSION_SIDEBAR_MAX_WIDTH, "the clamped width never passes the ceiling: {}", a.rail_width());

    // A terminal too narrow for content-fitted width: the clamp keeps the transcript readable
    // instead of hiding the rail.
    let mut tight = seeded();
    tight.size = (74, 30);
    assert_eq!(tight.rail_width(), 74 - SESSION_CONTENT_MIN_WIDTH, "content keeps its minimum");
    assert!(tight.fleet_rail(), "the rail stays visible at 74 columns");

    // A terminal narrower than the rail's own floor: `clamp_rail`'s `term_w - 44` would underflow
    // plainly, so it must stay saturating and keep the much smaller compact floor.
    let mut tiny = seeded();
    tiny.size = (20, 30);
    assert!(!tiny.fleet_rail(), "the rail hides below the 74-column gate");
    assert!(tiny.rail_width() >= SESSION_TABS_COMPACT_WIDTH, "no underflow at 20 columns: {}", tiny.rail_width());

    // Once dragged, the width is the user's and auto-sizing stops; a double-click returns to auto.
    a.rail_auto = false;
    a.rail_pref = 40;
    assert_eq!(a.rail_width(), 40, "a manual width wins over the content");
    // The manual width and the mode are stored together in the `layout` keyed store, so a restart
    // keeps the user's choice; auto is stored as well, so the next drag can flip it back.
    a.save_rail_width();
    let layout = a.keyed.get("layout").expect("the layout store");
    assert_eq!(layout["verticalTabsWidth"], 40);
    assert_eq!(layout["verticalTabsWidthAuto"], false);
    a.rail_auto = true;
    a.save_rail_width();
    let layout = a.keyed.get("layout").expect("the layout store");
    assert_eq!(layout["verticalTabsWidthAuto"], true, "auto-sizing is remembered too");
    assert!(a.rail_width() != 0, "auto sizing keeps a usable width");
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
    // to count `tabs` and said "0 chats" beside a rail listing them. Its total is now the machine's
    // real chat count, with the active figure beside it so a shorter rail reconciles.
    let mut a = seeded();
    a.tabs.clear();
    // `ses_a` finished and is unread (active), `ses_b` is finished and read (history).
    a.store.remember(SessionInfo {
        id: "ses_a".into(),
        title: Some("ses_a".into()),
        time: SessionTime { updated: 20, idle: Some(20), ..Default::default() },
        ..Default::default()
    });
    a.store.remember(SessionInfo {
        id: "ses_b".into(),
        title: Some("ses_b".into()),
        time: SessionTime { updated: 10, idle: Some(10), viewed: Some(10), ..Default::default() },
        ..Default::default()
    });
    // The fixture's own `ses_test` is a third chat: finished, read and not open, so inactive.
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 5, idle: Some(5), viewed: Some(5), ..Default::default() },
        ..Default::default()
    });
    let rail_chats = a.fleet_groups()[0].chats.len();
    assert_eq!(rail_chats, 1, "only the unread one is active: {:?}", a.fleet_groups()[0].chats);
    assert!(a.run_command("fleet.focus", None));
    let rows = picker_rows(&a);
    // The fixture's own `ses_test` is a third chat: finished, read and not open, so inactive.
    assert!(rows[0].1.contains("3 chats"), "the machine's real total: {rows:?}");
    assert!(rows[0].1.contains("1 active"), "and how many of those the rail lists: {rows:?}");
    assert!(rows[0].1.contains("current"), "{rows:?}");
}


// ---- per-environment workspace ---------------------------------------------------------------
//
// Switching environments used to *destroy* the workspace being left: tabs, the open chat, scroll and
// drafts were reset and never came back. Each environment is now its own workspace, saved on the
// machine running the TUI (never on the peer) and restored when you return to it.

/// A machine's chat as its own server reports it, in that machine's folder.
fn target_session(id: &str, title: &str, directory: &str, updated: i64) -> SessionInfo {
    SessionInfo {
        id: id.into(),
        title: Some(title.into()),
        location: LocationRef { directory: directory.into(), workspace_id: None },
        time: SessionTime { created: 1, updated, idle: Some(updated), viewed: Some(updated), ..Default::default() },
        ..Default::default()
    }
}

/// A fleet of three machines where *this* one is listed too (as the relay reports it), so both
/// directions of a switch are real: local → scraping, and scraping → the machine we came from.
fn workspace_app() -> App {
    let mut a = seeded();
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![
            machine("dev_local", "laptop", vec![remote("ses_l1", "Laptop chat", vec![])]),
            machine("dev_b", "scraping", vec![remote("ses_r1", "Index the crawl", vec![])]),
            machine("dev_c", "build box", vec![remote("ses_r2", "Ship the release", vec![])]),
        ],
    });
    a.size = (120, 30);
    a
}

/// Leave the connected environment for `machine`, the way the picker's `enter` does.
fn switch_to(a: &mut App, machine: &str) {
    let groups = a.fleet_groups();
    let rows = fleet_rows(&groups);
    let selectable = selectable_rows(&rows);
    let pos = selectable
        .iter()
        .position(|&r| matches!(rows[r], FleetRow::Machine(g) if groups[g].machine.name == machine))
        .unwrap_or_else(|| panic!("environment {machine} is not on the rail: {rows:?}"));
    a.fleet.selected = pos;
    a.fleet_switch();
}

/// The page the target server would answer with, applied the way the switch's async callback does.
fn adopt(a: &mut App, sessions: Vec<SessionInfo>) {
    a.adopt_switched_sessions(sessions);
}

/// A switch hook that resolves every machine; the tests never reach a network.
fn any_hook() -> SwitchHook {
    switch_hook(None, &std::sync::Arc::new(std::sync::Mutex::new(Vec::new())))
}

#[test]
fn switching_away_and_back_restores_the_tabs_open_chat_scroll_and_drafts() {
    let mut a = workspace_app();
    a.opts.switch_env = Some(any_hook());
    // This machine's workspace: an open chat, a second tab, a draft, and a scrolled transcript.
    a.tabs = vec!["ses_test".into(), "ses_l1".into()];
    a.route = Route::Session("ses_test".into());
    a.editor.insert("half a thought");
    a.view("ses_l1").scroll_from_bottom = 7;
    a.fleet.scroll = 3;

    switch_to(&mut a, "scraping");
    assert_eq!(a.fleet.env.as_deref(), Some("scraping"));
    assert!(a.tabs.is_empty(), "the workspace of the machine we left is not shown on the new one");
    assert_eq!(a.route, Route::Home);
    assert!(a.editor.is_empty(), "a draft belongs to the environment it was typed on");

    // Scraping's own workspace, as the user leaves it.
    adopt(&mut a, vec![target_session("ses_r1", "Index the crawl", "/srv/app", 20)]);
    a.tabs = vec!["ses_r1".into()];
    a.navigate(Route::Session("ses_r1".into()));
    a.editor.insert("crawl notes");
    a.view("ses_r1").scroll_from_bottom = 11;

    // Back to this machine: the same tabs, chat, draft, scroll and rail cursor as when we left.
    switch_to(&mut a, "laptop");
    assert_eq!(a.fleet.env.as_deref(), Some("laptop"));
    adopt(&mut a, vec![target_session("ses_l1", "Laptop chat", "/work/proj", 30), target_session("ses_test", "Fix parser bug", "/work/proj", 29)]);
    assert_eq!(a.tabs, vec!["ses_test".to_string(), "ses_l1".to_string()], "the same tabs, in the same order");
    assert_eq!(a.route, Route::Session("ses_test".into()), "the same chat is open");
    assert_eq!(a.editor.text, "half a thought", "and its draft is back in the prompt");
    assert_eq!(a.views.get("ses_l1").map(|v| v.scroll_from_bottom), Some(7), "the transcript is where it was");
    assert_eq!(a.fleet.scroll, 3, "and so is the rail's own scroll");

    // And scraping kept its own workspace all along: nothing leaked into it.
    let scraping = a.keyed.get(super::fleet::ENV_STORE).and_then(|v| v.get("dev_b").cloned()).expect("scraping's workspace");
    assert_eq!(scraping["tabs"], json!(["ses_r1"]));
    assert_eq!(scraping["active"], json!("ses_r1"));
    assert_eq!(scraping["scroll"]["ses_r1"], json!(11));
    assert_eq!(scraping["drafts"]["ses_r1"]["text"], json!("crawl notes"));
}

#[test]
fn each_environment_keeps_its_own_workspace_and_nothing_bleeds() {
    let mut a = workspace_app();
    a.opts.switch_env = Some(any_hook());
    a.tabs = vec!["ses_test".into()];

    switch_to(&mut a, "scraping");
    adopt(&mut a, vec![target_session("ses_r1", "Index the crawl", "/srv/app", 20)]);
    a.tabs = vec!["ses_r1".into()];
    a.navigate(Route::Session("ses_r1".into()));

    switch_to(&mut a, "build box");
    adopt(&mut a, vec![target_session("ses_r2", "Ship the release", "/srv/build", 21)]);
    a.tabs = vec!["ses_r2".into()];
    a.navigate(Route::Session("ses_r2".into()));
    assert_eq!(a.tabs, vec!["ses_r2".to_string()], "build box only ever shows build box's tabs");

    // Back to scraping: its own tab and chat, never build box's.
    switch_to(&mut a, "scraping");
    adopt(&mut a, vec![target_session("ses_r1", "Index the crawl", "/srv/app", 20)]);
    assert_eq!(a.tabs, vec!["ses_r1".to_string()]);
    assert_eq!(a.route, Route::Session("ses_r1".into()));
    assert!(!a.tabs.iter().any(|t| t == "ses_r2"), "a build box tab cannot open on scraping");
    assert!(a.store.session("ses_r2").is_none(), "…and its session is not even in the store");

    // Three workspaces, three keys, all still readable independently.
    let store = a.keyed.get(super::fleet::ENV_STORE).expect("the environment store");
    assert_eq!(store["dev_b"]["tabs"], json!(["ses_r1"]));
    assert_eq!(store["dev_c"]["tabs"], json!(["ses_r2"]));
    assert_eq!(store[super::fleet::LOCAL_ENV_KEY]["tabs"], json!(["ses_test"]));
}

#[test]
fn a_tab_the_target_server_no_longer_has_is_dropped_and_the_rest_restore() {
    let mut a = workspace_app();
    a.opts.switch_env = Some(any_hook());
    a.tabs = vec!["ses_test".into(), "ses_deleted".into()];
    a.route = Route::Session("ses_test".into());
    a.view("ses_test").scroll_from_bottom = 4;
    a.view("ses_deleted").scroll_from_bottom = 9;

    switch_to(&mut a, "scraping");
    adopt(&mut a, vec![target_session("ses_r1", "Index the crawl", "/srv/app", 20)]);
    a.tabs.clear();
    switch_to(&mut a, "laptop");

    // The server answers with `ses_test` but not `ses_deleted`: the server is the authority.
    adopt(&mut a, vec![target_session("ses_test", "Fix parser bug", "/work/proj", 29)]);
    assert_eq!(a.tabs, vec!["ses_test".to_string()], "the vanished tab is gone, the rest restored");
    assert_eq!(a.route, Route::Session("ses_test".into()));
    assert_eq!(a.views.get("ses_test").map(|v| v.scroll_from_bottom), Some(4));
    assert_eq!(a.views.get("ses_deleted").map(|v| v.scroll_from_bottom), None, "no view state for a session the server does not have");
    assert!(a.toast.is_none(), "a deleted chat is not an error to report");
}

#[test]
fn a_fresh_environment_with_nothing_saved_is_cleared_then_adopted() {
    let mut a = workspace_app();
    a.opts.switch_env = Some(any_hook());
    a.tabs = vec!["ses_test".into()];
    a.route = Route::Session("ses_test".into());
    a.drafts.insert("ses_test".into(), Default::default());
    a.views.insert("ses_test".into(), Default::default());

    switch_to(&mut a, "scraping");
    // Exactly today's behavior: everything from the old server is dropped before anything of the
    // new one arrives, and nothing is invented in its place.
    assert!(a.store.session("ses_test").is_none(), "no session of the old server survives");
    assert!(a.tabs.is_empty());
    assert!(a.drafts.is_empty());
    assert!(a.views.is_empty());
    assert_eq!(a.route, Route::Home);
    assert!(a.tcache.is_empty(), "no stale transcript can render under a new session id");
    assert!(a.fleet.restore.is_none(), "a fresh environment has no saved workspace");

    let before = (a.tabs.clone(), a.route.clone(), a.drafts.len());
    adopt(&mut a, vec![target_session("ses_r1", "Index the crawl", "/srv/app", 20)]);
    assert_eq!((a.tabs.clone(), a.route.clone(), a.drafts.len()), before, "adopting a page restores nothing when nothing was saved");
    assert_eq!(a.store.session_list().len(), 1, "the new server's page is in the store");
}

#[test]
fn switching_environments_keeps_every_user_preference() {
    let mut a = workspace_app();
    a.opts.switch_env = Some(any_hook());
    // Preferences live on this machine and belong to no environment.
    a.models.add_recent("anthropic", "claude-sonnet");
    a.pins.toggle("ses_test");
    a.keyed.update("layout", |v| v["verticalTabsWidth"] = json!(41));
    let config = a.config.raw.clone();
    let keybinds = a.keybinds.clone();

    switch_to(&mut a, "scraping");
    adopt(&mut a, vec![target_session("ses_r1", "Index the crawl", "/srv/app", 20)]);
    switch_to(&mut a, "laptop");
    adopt(&mut a, vec![target_session("ses_test", "Fix parser bug", "/work/proj", 29)]);

    assert_eq!(a.models.recent.first().map(|m| m.model_id.as_str()), Some("claude-sonnet"));
    assert_eq!(a.pins.pinned, vec!["ses_test".to_string()]);
    assert_eq!(a.config.raw, config);
    assert_eq!(a.keyed.get("layout").unwrap()["verticalTabsWidth"], json!(41), "the rail width is global, not per environment");
    assert_eq!(a.keybinds.leader, keybinds.leader, "the same keybinds");
}

#[test]
fn an_unreadable_workspace_degrades_to_nothing_saved() {
    let mut a = workspace_app();
    a.opts.switch_env = Some(any_hook());
    // A file written by an older build, or one that got mangled on disk.
    a.keyed.update(super::fleet::ENV_STORE, |v| {
        *v = json!({ "dev_b": "not a workspace", super::fleet::LOCAL_ENV_KEY: { "tabs": 7 } });
    });
    a.tabs = vec!["ses_test".into()];

    switch_to(&mut a, "scraping");
    adopt(&mut a, vec![target_session("ses_r1", "Index the crawl", "/srv/app", 20)]);
    // No panic, and no half-applied workspace: a fresh environment, as if nothing were stored.
    assert!(a.tabs.is_empty());
    assert_eq!(a.route, Route::Home);
}

#[test]
fn a_workspace_is_keyed_by_machine_id_not_name_or_index() {
    let mut a = workspace_app();
    a.opts.switch_env = Some(any_hook());
    a.tabs = vec!["ses_test".into()];
    switch_to(&mut a, "scraping");
    adopt(&mut a, vec![target_session("ses_r1", "Index the crawl", "/srv/app", 20)]);
    a.tabs = vec!["ses_r1".into()];
    // The same machine, renamed: the workspace is still found, because the key is the device id.
    a.save_workspace();
    let before = a.keyed.get(super::fleet::ENV_STORE).unwrap();
    assert!(before.get("dev_b").is_some(), "keyed by device id, not by name");
    a.fleet.env = Some("scraping (renamed)".into());
    a.fleet.restore = a.load_workspace();
    assert!(a.fleet.restore.is_some(), "a rename does not strand the workspace");
}

#[test]
fn switching_inside_an_environment_never_writes_tabs_keyed_by_a_peer_directory() {
    let mut a = workspace_app();
    a.opts.switch_env = Some(any_hook());
    switch_to(&mut a, "scraping");
    adopt(&mut a, vec![target_session("ses_r1", "Index the crawl", "/srv/app", 20)]);
    a.tabs = vec!["ses_r1".into()];
    a.navigate(Route::Session("ses_r1".into()));
    // `open_tab` saves the tab list; the peer's session ids must not land in the local, directory
    // keyed `tabs` store, where a local project at the same path could open them.
    assert_eq!(a.keyed.get("tabs"), None, "a peer's tabs stay in its own workspace entry");
}

#[test]
fn a_pending_restore_is_never_overwritten_by_the_workspace_it_is_waiting_for() {
    // Switching clears the screen and then waits for the target's session page. If that page never
    // arrives (the peer is down) and the user quits, saving what is on screen — nothing — would
    // erase the workspace we were about to restore. It must stay untouched instead.
    let mut a = workspace_app();
    a.opts.switch_env = Some(any_hook());
    a.tabs = vec!["ses_test".into(), "ses_l1".into()];
    a.route = Route::Session("ses_test".into());
    a.editor.insert("keep me");

    switch_to(&mut a, "scraping");
    adopt(&mut a, vec![target_session("ses_r1", "Index the crawl", "/srv/app", 20)]);
    a.tabs = vec!["ses_r1".into()];
    a.navigate(Route::Session("ses_r1".into()));
    switch_to(&mut a, "laptop");
    // The page never lands: the stored workspace is still pending.
    assert!(a.fleet.restore.is_some(), "scraping's workspace is waiting to be applied");
    a.save_workspace();
    let store = a.keyed.get(super::fleet::ENV_STORE).expect("the environment store");
    assert_eq!(store["local"]["tabs"], json!(["ses_test", "ses_l1"]), "the workspace being restored is untouched");
    assert_eq!(store["dev_b"]["tabs"], json!(["ses_r1"]), "and so is the one we left");
}

#[test]
fn coming_back_to_this_machine_restores_its_own_launch_directory() {
    // A switch to a peer replaces the working directory with one that peer reported. Coming back
    // with nothing saved must not leave the peer's path in place: this machine's server would be
    // asked about a folder it does not have. The launch directory is put back instead.
    let mut a = workspace_app();
    a.opts.switch_env = Some(any_hook());
    a.opts.directory = "/home/me/local-project".into();
    a.client.directory = "/home/me/local-project".into();
    a.fleet.launch_dir = Some("/home/me/local-project".into());

    switch_to(&mut a, "scraping");
    adopt(&mut a, vec![target_session("ses_r1", "Index the crawl", "/srv/app", 20)]);
    assert_eq!(a.opts.directory, "/srv/app", "the peer's folder is adopted on the way in");
    assert_eq!(a.client.directory, "/srv/app");

    // Never opened a tab here, so returning leaves nothing saved for `local`.
    a.tabs.clear();
    switch_to(&mut a, "laptop");
    adopt(&mut a, vec![target_session("ses_l1", "Laptop chat", "/home/me/local-project", 30)]);
    assert_eq!(a.opts.directory, "/home/me/local-project", "this machine's own folder, not the peer's");
    assert_eq!(a.client.directory, "/home/me/local-project", "and the client asks about it, not the peer's path");
}

#[test]
fn a_hostile_device_id_still_produces_a_key_the_store_accepts() {
    // `KeyedStore` silently ignores a key its regex rejects, so a device id with a space, a slash or
    // a leading dash would mean "this environment never remembers anything" with no error anywhere.
    let mut a = workspace_app();
    a.opts.switch_env = Some(any_hook());
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![
            machine("dev_local", "laptop", vec![]),
            machine("box/one: two", "odd host", vec![remote("ses_o1", "Odd", vec![])]),
        ],
    });
    a.fleet.env = Some("odd host".into());
    a.fleet.env_id = Some("box/one: two".into());
    a.tabs = vec!["ses_o1".into()];
    a.save_workspace();
    let store = a.keyed.get(super::fleet::ENV_STORE).expect("the store was written");
    assert!(store.get("box_one__two").is_some(), "sanitised into a valid key: {store}");
    // And it round-trips: the same id finds the same entry again.
    assert!(a.load_workspace().is_some(), "the entry is readable under the same key");
}

#[test]
fn a_corrupt_environment_store_is_not_overwritten_with_one_entry() {
    // `KeyedStore::get` answers `None` for an unreadable file just as for a missing one, so a plain
    // `update` would start from `{}` and wipe every other environment's workspace. The file is left
    // exactly as it was instead, so the other environments survive to be repaired.
    let mut a = workspace_app();
    a.opts.switch_env = Some(any_hook());
    let path = a.keyed.dir.join(format!("{}.json", super::fleet::ENV_STORE));
    std::fs::create_dir_all(&a.keyed.dir).unwrap();
    std::fs::write(&path, "{ not json at all").unwrap();
    a.tabs = vec!["ses_test".into()];
    a.save_workspace();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json at all", "the unreadable file is untouched");
    // And loading degrades to "nothing saved" rather than panicking.
    assert!(a.load_workspace().is_none());
}

// ---- ctrl+n / ctrl+1..ctrl+9: one numbered list across every machine ----

/// The numbered list, as `(machine id, session id)` with `""` for this machine — the same shape the
/// assertions below read, so ordering is checked by identity and never by an index guess.
fn numbered(a: &App) -> Vec<(String, String)> {
    a.fleet_targets().into_iter().map(|t| (t.machine.map(|m| m.id).unwrap_or_default(), t.chat.id)).collect()
}

fn ids(entries: &[(String, String)]) -> Vec<&str> {
    entries.iter().map(|(_, id)| id.as_str()).collect()
}

/// A fleet with two active chats here and one on each of two remote machines, plus one finished and
/// read chat on a machine of its own — the history row that must never be a target.
fn numbered_app() -> App {
    let mut a = fleet_app();
    a.size = (120, 30);
    // This machine: two active chats. `ses_l1` is busy (a turn is running), `ses_l2` finished unread.
    a.store.remember(SessionInfo {
        id: "ses_l1".into(),
        title: Some("Busy here".into()),
        time: SessionTime { updated: 40, busy: Some(40), idle: Some(30), ..Default::default() },
        ..Default::default()
    });
    a.store.remember(SessionInfo {
        id: "ses_l2".into(),
        title: Some("Done here".into()),
        time: SessionTime { updated: 30, idle: Some(30), viewed: Some(0), ..Default::default() },
        ..Default::default()
    });
    // `ses_l3`: finished and read — history, so it is on no list.
    a.store.remember(SessionInfo {
        id: "ses_l3".into(),
        title: Some("Read here".into()),
        location: LocationRef { directory: "/work/proj".into(), workspace_id: None },
        time: SessionTime { updated: 20, idle: Some(20), viewed: Some(20), ..Default::default() },
        ..Default::default()
    });
    // The rail draws newest first: `ses_l1` (40) then `ses_l2` (30), then the read one is dropped.
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![
            // Empty on purpose: a machine with no active chat contributes nothing to the numbering.
            machine("dev_quiet", "quiet box", vec![]),
            machine("dev_b", "scraping", vec![remote("ses_r1", "Index the crawl", vec![])]),
            machine("dev_c", "build box", vec![remote("ses_r2", "Ship the release", vec![]), remote("ses_r3", "Read elsewhere", vec![])]),
        ],
    });
    // The last remote chat is finished and read on its own machine: history, not a target.
    let build_box = &mut a.fleet.snapshot.as_mut().unwrap().machines[2].1;
    build_box[1].session.time = SessionTime { updated: 5, idle: Some(5), viewed: Some(5), ..Default::default() };
    a.route = Route::Session("ses_l1".into());
    a.tabs = vec!["ses_l1".into()];
    a
}

#[test]
fn ctrl_n_reaches_the_next_active_chat_on_another_machine() {
    let mut a = numbered_app();
    let listed = numbered(&a);
    assert_eq!(ids(&listed), vec!["ses_l1", "ses_l2", "ses_r1", "ses_r2"], "this machine first, then each machine's in rail order: {listed:?}");
    assert_eq!(listed[0].0, "", "the first two are this machine's");
    assert_eq!(listed[1].0, "");
    assert_eq!(listed[2].0, "dev_b");
    assert_eq!(listed[3].0, "dev_c");

    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));

    // From the first local chat, `ctrl+n` opens the second one here. Both are marked as running:
    // opening an unread chat reads it and it leaves the rail, and this test is about crossing to
    // another machine, not about the rail shrinking mid-cycle.
    a.store.remember(SessionInfo {
        id: "ses_l2".into(),
        title: Some("Done here".into()),
        time: SessionTime { updated: 30, busy: Some(30), idle: Some(20), viewed: Some(0), ..Default::default() },
        ..Default::default()
    });
    a.on_key(Stroke::ctrl("n"));
    assert_eq!(a.route, Route::Session("ses_l2".into()), "a local chat is opened as a session");
    assert_eq!(a.fleet.env, None, "still on this machine");

    a.on_key(Stroke::ctrl("n"));
    assert_eq!(a.fleet.env.as_deref(), Some("scraping"), "the next active chat lives on another machine");
    assert_eq!(a.client.base(), "http://scraping:4096");
    assert_eq!(requested.lock().unwrap().as_slice(), &["dev_b".to_string()][..], "it went through the rail's own switch path");
    assert_eq!(a.route, Route::Home, "a switch lands on Home, exactly like `enter` on the same rail row");
}

#[test]
fn ctrl_n_wraps_from_the_last_entry_back_to_the_first() {
    let mut a = numbered_app();
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(None, &requested));
    // Four entries: [l1, l2, r1, r2]. From the second-to-last (`r1`) `ctrl+n` reaches the last.
    a.fleet_jump(3);
    assert_eq!(a.fleet.env.as_deref(), Some("scraping"));

    // A list that ends on a chat of this machine: quiet remotes contribute nothing, so `ctrl+n` from
    // the last entry comes back to the first instead of running off the end.
    let mut b = numbered_app();
    // Nothing active on any remote machine any more: every chat is history there.
    for (_, sessions) in &mut b.fleet.snapshot.as_mut().unwrap().machines {
        for s in sessions.iter_mut() {
            s.session.time = SessionTime { updated: 5, idle: Some(5), viewed: Some(5), ..Default::default() };
        }
    }
    let listed = numbered(&b);
    assert_eq!(ids(&listed), vec!["ses_l1", "ses_l2"], "the local chats are the whole list: {listed:?}");
    b.route = Route::Session("ses_l2".into());
    b.on_key(Stroke::ctrl("n"));
    assert_eq!(b.route, Route::Session("ses_l1".into()), "past the last entry it wraps to the first");
}

#[test]
fn ctrl_n_never_targets_a_history_chat() {
    let a = numbered_app();
    let listed = numbered(&a);
    assert!(!ids(&listed).contains(&"ses_l3"), "a finished-and-read chat here is history: {listed:?}");
    assert!(!ids(&listed).contains(&"ses_r3"), "…and so is one on another machine: {listed:?}");

    // Every slot of the list, visited on a fresh app (a switch renumbers the list), lands on one of
    // the four active chats — never on the read one, never on the quiet machine.
    let allowed = ["ses_l1", "ses_l2", "ses_r1", "ses_r2"];
    for slot in 1..=9 {
        let mut b = numbered_app();
        let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        b.opts.switch_env = Some(switch_hook(None, &requested));
        let before = (b.fleet.env.clone(), b.session_id().map(str::to_string), requested.lock().unwrap().len());
        b.fleet_jump(slot);
        let landed = b.session_id().map(str::to_string).unwrap_or_default();
        let switched = b.fleet.env.clone();
        // A slot inside the list either opened a local chat or switched to the machine it lives on.
        assert!(
            allowed.contains(&landed.as_str()) || switched.is_some(),
            "slot {slot} landed on something that is not an active chat: {landed:?} / {switched:?}"
        );
        assert_ne!(landed.as_str(), "ses_l3", "slot {slot} must never open the read chat");
        assert!(requested.lock().unwrap().iter().all(|id| id != "dev_quiet"), "slot {slot}: a machine with no active chat is never a target");
        // Slots past the end did nothing at all.
        if slot > 4 {
            assert_eq!((b.fleet.env.clone(), b.session_id().map(str::to_string), requested.lock().unwrap().len()), before, "slot {slot} is past the end");
        }
    }
}

#[test]
fn a_machine_with_no_active_chats_contributes_nothing_to_the_numbering() {
    let a = numbered_app();
    // `quiet box` is in the snapshot but has no chats at all.
    let listed = numbered(&a);
    assert!(!listed.iter().any(|(machine, _)| machine == "dev_quiet"), "{listed:?}");
    assert_eq!(listed.len(), 4, "two here plus one on each of two machines: {listed:?}");

    // The slots are contiguous: each `ctrl+N` lands on the Nth real chat, with no gap where the
    // quiet machine would have been. Each slot is checked on a fresh app, because a switch to a
    // remote machine (intentionally) drops the connected server's chats and so renumbers the list.
    for (slot, expected) in [(3usize, "dev_b"), (4, "dev_c")] {
        let mut b = numbered_app();
        let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        b.opts.switch_env = Some(switch_hook(None, &requested));
        b.fleet_jump(slot);
        assert_eq!(requested.lock().unwrap().as_slice(), &[expected.to_string()][..], "slot {slot}");
    }
}

#[test]
fn ctrl_digits_address_the_same_list_ctrl_n_cycles_and_out_of_range_is_a_no_op() {
    let mut a = numbered_app();
    let listed = numbered(&a);
    // The same ordering, entry for entry: `fleet_jump` and `fleet_next` read one list.
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(None, &requested));
    a.fleet_jump(3);
    assert_eq!(a.fleet.env.as_deref(), Some("scraping"), "slot 3 is the third entry: {listed:?}");
    assert_eq!(requested.lock().unwrap().as_slice(), &["dev_b".to_string()][..]);

    // `ctrl+1` from the same start lands on the first entry (this machine's chat) through the real
    // key path, not just the method.
    let mut b = numbered_app();
    b.opts.switch_env = Some(switch_hook(None, &std::sync::Arc::new(std::sync::Mutex::new(Vec::new()))));
    b.on_key(Stroke::ctrl("1"));
    assert_eq!(b.route, Route::Session("ses_l1".into()), "ctrl+1 is entry 1");

    // Out of range: consumed, and nothing happens — no switch, no wrap, no panic.
    let before = (a.fleet.env.clone(), a.route.clone(), requested.lock().unwrap().len());
    for slot in [6usize, 9, 10, usize::MAX] {
        a.fleet_jump(slot);
    }
    a.fleet_jump(0);
    assert_eq!((a.fleet.env.clone(), a.route.clone(), requested.lock().unwrap().len()), before, "out of range never moves the app");
    // …and through the key path, `ctrl+9` on a four-entry list changes nothing either.
    let mut c = numbered_app();
    c.opts.switch_env = Some(switch_hook(None, &std::sync::Arc::new(std::sync::Mutex::new(Vec::new()))));
    let before = (c.fleet.env.clone(), c.route.clone());
    c.on_key(Stroke::ctrl("9"));
    assert_eq!((c.fleet.env.clone(), c.route.clone()), before, "ctrl+9 past the end is a no-op");
}

#[test]
fn with_only_local_chats_ctrl_n_and_the_digits_keep_todays_behaviour() {
    // No snapshot, or one that holds only this machine: there is nothing cross-machine to number, so
    // `ctrl+n` and `ctrl+1`…`ctrl+9` are exactly what they were — the local tab list, untouched.
    for snapshot in [None, Some(FleetSnapshot { local_id: Some("dev_local".into()), machines: vec![machine("dev_local", "laptop", vec![])] })] {
        let mut a = fleet_app();
        a.size = (120, 30);
        for (id, updated) in [("ses_a", 30), ("ses_b", 20)] {
            a.store.remember(SessionInfo {
                id: id.into(),
                title: Some(id.into()),
                time: SessionTime { updated, idle: Some(updated), viewed: Some(0), ..Default::default() },
                ..Default::default()
            });
        }
        a.tabs = vec!["ses_a".into(), "ses_b".into()];
        a.route = Route::Session("ses_a".into());
        a.fleet.snapshot = snapshot;
        assert!(!a.fleet_has_other_machine(), "nothing beyond this machine");

        // Today's tabs both stay reachable by the same keys.
        a.on_key(Stroke::ctrl("2"));
        assert_eq!(a.route, Route::Session("ses_b".into()), "ctrl+2 is still tab 2");
        // `ctrl+n` did not cycle the fleet list (that would have moved to some other chat); the
        // key is left exactly as it was before this feature.
        let route = a.route.clone();
        a.on_key(Stroke::ctrl("n"));
        assert_eq!(a.route, route, "with no other machine, ctrl+n does not cycle the fleet list");
    }
}

#[test]
fn cycle_next_wraps_and_never_indexes_out_of_range() {
    assert_eq!(cycle_next(None, 0), None, "an empty list has no target");
    assert_eq!(cycle_next(Some(0), 0), None, "…and a stale position does not resurrect one");
    assert_eq!(cycle_next(None, 3), Some(0), "no current chat starts at the top");
    assert_eq!(cycle_next(Some(0), 3), Some(1));
    assert_eq!(cycle_next(Some(2), 3), Some(0), "wraps past the end");
    // A position from a list that has since shrunk is treated as "no current chat", never an index.
    assert_eq!(cycle_next(Some(9), 3), Some(0));
    assert_eq!(cycle_next(Some(usize::MAX), 3), Some(0));
}

#[test]
fn the_fleet_keys_never_take_ctrl_n_from_an_open_dialog() {
    // `dialog.select.next` owns `ctrl+n` while a select dialog is up. The fleet is on and has another
    // machine, so only the dialog layer's priority keeps the key: the cursor moves, nothing switches.
    let mut a = numbered_app();
    a.opts.switch_env = Some(switch_hook(None, &std::sync::Arc::new(std::sync::Mutex::new(Vec::new()))));
    a.run_command("open.menu", None);
    assert!(!a.dialogs.is_empty(), "the open dialog is up");
    let before = picker_selected(&a);
    a.on_key(Stroke::ctrl("n"));
    assert_eq!(a.fleet.env, None, "no environment switch while a dialog owns the keyboard");
    assert_eq!(a.route, Route::Session("ses_l1".into()), "…and the open chat did not change");
    assert_eq!(picker_selected(&a), before.map(|i| i + 1), "the dialog's own `select.next` ran");
}

#[test]
fn leader_digits_still_select_session_tabs_and_ctrl_0_is_still_tab_ten() {
    // The numbered fleet list is `ctrl+N` only. `<leader>N` is a different key on the same id, and it
    // must keep selecting a session tab — the two numberings stay separate.
    let mut a = numbered_app();
    a.tabs = vec!["ses_l1".into(), "ses_l2".into()];
    a.opts.switch_env = Some(switch_hook(None, &std::sync::Arc::new(std::sync::Mutex::new(Vec::new()))));
    a.on_key(Stroke::ctrl("x"));
    a.on_key(Stroke::key("2"));
    assert_eq!(a.route, Route::Session("ses_l2".into()), "<leader>2 is still session tab 2");
    assert_eq!(a.fleet.env, None, "and it did not switch machines");

    // `ctrl+0` is tab 10, outside the 1–9 fleet list: it keeps its old meaning too.
    let mut b = numbered_app();
    b.tabs = (1..=10).map(|i| format!("ses_l{i}")).collect();
    b.opts.switch_env = Some(switch_hook(None, &std::sync::Arc::new(std::sync::Mutex::new(Vec::new()))));
    b.on_key(Stroke::ctrl("0"));
    assert_eq!(b.fleet.env, None, "ctrl+0 never jumps in the fleet list");
}

#[test]
fn with_the_fleet_off_ctrl_n_and_the_digits_are_untouched() {
    // `tabs.fleet` off (the default): no fleet rail, no numbered fleet list, and `ctrl+n` is the
    // unbound key it always was.
    let mut a = numbered_app();
    a.config = crate::config::Config::from_value(json!({ "tabs": { "mode": "on" }, "animations": false }));
    a.fleet.hook = None;
    assert!(!a.fleet_enabled());
    let before = (a.fleet.env.clone(), a.route.clone());
    a.on_key(Stroke::ctrl("n"));
    a.on_key(Stroke::ctrl("1"));
    assert_eq!((a.fleet.env.clone(), a.route.clone()), before, "with the fleet off nothing moves");
}
