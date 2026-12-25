//! The fleet: the always-on rail shows the connected environment first, then every other machine
//! with its chats, while the centered `ctrl+space e` picker is the switching surface. Also covers
//! failures that stay contained, the attention dot, the wire contract and the rail's width gate.

use super::fleet::{chat_rows, fleet_rows, fleet_content_width, heading_rule, selectable_rows, parse_fleet_machine, remote_status, Fleet, FleetChat, FleetRow, FleetSnapshot, FleetSource, FleetWatchSource, MachineGroup, LOCAL_MACHINE, FLEET_EMPTY_HINT, FLEET_RAIL_MIN_WIDTH, PendingPermission, RemoteMachine, RemoteSession, SwitchHook};
use super::tabs::{TabStatus, SESSION_CONTENT_MIN_WIDTH, SESSION_SIDEBAR_MAX_WIDTH, SESSION_SIDEBAR_WIDTH};
use super::tests::{app, render, session};
use super::*;
use crate::api::types::{ModelRef, SessionTime};
use crate::keymap::{Keybinds, Stroke};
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
    FleetSnapshot { local_id: Some("dev_local".into()), machines: vec![machine("dev_b", "buildbox", vec![remote("ses_r1", "Index the crawl", vec![])]), machine("dev_c", "build box", vec![remote("ses_r2", "Ship the release", vec![])])] }
}

fn seeded() -> App {
    let mut a = fleet_app();
    session(&mut a);
    a.set_tabs(&["ses_test"]);
    // The fixture session is finished and not read yet: an open tab alone no longer keeps a chat on
    // the rail, so the fixture has to be genuinely live (unread) for the tests that expect it there.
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
    let rows = a.fleet_rows_for(&groups);
    let selectable = selectable_rows(&rows);
    let pos = selectable
        .iter()
        .position(|&r| matches!(rows[r], FleetRow::Chat(g, c) if groups[g].chats[c].id == id))
        .unwrap_or_else(|| panic!("chat {id} is not in the rail: {rows:?}"));
    a.fleet.selected = pos;
}

/// Put a local chat on the rail: `busy` chats stay there even while open, unread ones leave as
/// soon as they are read. Kept explicit so a test never depends on the fixture's implicit status.
fn make_local(a: &mut App, id: &str, title: &str, updated: i64, busy: bool) {
    a.store.remember(SessionInfo {
        id: id.into(),
        title: Some(title.into()),
        time: SessionTime {
            updated,
            busy: busy.then_some(updated),
            idle: Some(updated - 1),
            viewed: Some(0),
            ..Default::default()
        },
        ..Default::default()
    });
    if busy {
        a.store.active.insert(id.into(), true);
    }
}

/// The chat the rail's *cursor* currently names, by position in `selectable_rows`. This is the
/// stale value the bug left pointing at the wrong chat after a reorder.
fn cursor_chat(a: &App) -> Option<String> {
    let groups = a.fleet_groups();
    let rows = a.fleet_rows_for(&groups);
    let selectable = selectable_rows(&rows);
    let row = *selectable.get(a.fleet.selected)?;
    match rows[row] {
        FleetRow::Chat(g, c) => Some(groups[g].chats[c].id.clone()),
        _ => None,
    }
}

/// Whether the rail row drawing `title` is painted bold — the white highlighted row for a chat.
/// The plain-text `render` helper discards styles, so read the cell's modifier from the buffer.
fn rail_bold(a: &mut App, title: &str) -> bool {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Modifier;
    let w = a.rail_width() as usize;
    let mut term = Terminal::new(TestBackend::new(120, 30)).unwrap();
    term.draw(|f| a.draw(f)).unwrap();
    let buf = term.backend().buffer().clone();
    for y in 0..30u16 {
        let line: String = (0..w).map(|x| buf[(x as u16, y)].symbol().to_string()).collect();
        if let Some(byte) = line.find(title) {
            let col = line[..byte].chars().count() as u16;
            return buf[(col, y)].modifier.contains(Modifier::BOLD);
        }
    }
    panic!("no rail row draws {title:?}:\n{}", rail_lines(a).join("\n"));
}

/// Point the rail's cursor at an environment row by machine name.
fn select_env(a: &mut App, name: &str) {
    let groups = a.fleet_groups();
    let rows = a.fleet_rows_for(&groups);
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
    assert_eq!(groups[1].machine.name, "buildbox");
    assert_eq!(groups[1].chats[0].machine.as_deref(), Some("dev_b"));
    assert_eq!(groups[1].chats[0].title, "Index the crawl");
    assert_eq!(groups[2].machine.name, "build box");
    assert_eq!(groups[2].chats[0].machine.as_deref(), Some("dev_c"));
    assert_eq!(groups[2].chats[0].title, "Ship the release");
    // Chats on top, environments last (the draw pass pins them to the bottom).
    assert_eq!(a.fleet_rows_for(&groups), vec![
        FleetRow::Section("chats"),
        FleetRow::ChatMachine(0),
        FleetRow::Chat(0, 0),
        // What a chat spent sits on its own line under it, never selectable. All three fixtures
        // cost money, so all three have one; a free chat would have none at all.
        FleetRow::ChatMeta(0, 0),
        // One blank row between chat blocks, so the active chats breathe.
        FleetRow::Spacer,
        FleetRow::ChatMachine(1),
        FleetRow::Chat(1, 0),
        FleetRow::ChatMeta(1, 0),
        FleetRow::Spacer,
        FleetRow::ChatMachine(2),
        FleetRow::Chat(2, 0),
        FleetRow::ChatMeta(2, 0),
        FleetRow::Section("environments"),
        FleetRow::Machine(0),
        FleetRow::Machine(1),
        FleetRow::Machine(2),
    ]);
    // Chats and environments are selections: a meta line is context for the row above it.
    let selectable = selectable_rows(&a.fleet_rows_for(&groups));
    assert_eq!(selectable.len(), 6, "three chats, then three environments");
    assert!(
        !selectable.iter().any(|&i| matches!(a.fleet_rows_for(&groups)[i], FleetRow::ChatMeta(..))),
        "a spend subline is never a selection"
    );

    // The explicit-snapshot merge (also used by the refresh's transition alerts) is the same.
    let merged = a.fleet_groups_from(a.fleet.snapshot.as_ref());
    assert_eq!(merged.len(), 3, "this machine plus the two remote ones");
    assert_eq!(merged[1].machine.name, "buildbox");
    assert_eq!(merged[2].machine.name, "build box");
    assert_eq!(merged[2].chats[0].machine.as_deref(), Some("dev_c"));

    // The picker lists the same machines, connected one first.
    assert!(a.run_command("fleet.focus", None));
    let rows = picker_rows(&a);
    assert_eq!(rows.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), vec![LOCAL_MACHINE, "buildbox", "build box"]);
    assert!(rows[0].1.contains("current") && rows[0].1.contains("1 chat"), "{rows:?}");
    assert!(rows[1].1.contains("online"), "{rows:?}");
}

#[test]
fn the_picker_shows_a_failed_machine_but_the_rail_does_not() {
    let mut a = seeded();
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![failed("dev_x", "offline box", "offline"), machine("dev_b", "buildbox", vec![remote("ses_r1", "Index the crawl", vec![])])],
    });
    a.run_command("fleet.focus", None);
    let rows = picker_rows(&a);
    // The picker is the switching surface and still names every device with its status, so the
    // reason is not lost — it is just not on the rail.
    assert!(rows.iter().any(|(t, d)| t == "offline box" && d.contains("offline")), "{rows:?}");
    assert!(rows.iter().any(|(t, _)| t == "buildbox"), "{rows:?}");
    assert_eq!(rows.len(), 3, "the picker still lists every machine: {rows:?}");
    // The rail, though, is only places you can be: the offline machine is not on it at all.
    let groups = a.fleet_groups();
    assert_eq!(groups.len(), 2, "the connected env plus the one machine that answers");
    assert_eq!(groups[0].machine.name, LOCAL_MACHINE);
    assert_eq!(groups[1].machine.name, "buildbox");
    assert!(!groups.iter().any(|g| g.machine.name == "offline box"), "{groups:?}");
    // The unfiltered merge still carries it, so the picker's own row and the alert diff are intact.
    let all = a.fleet_groups_from(a.fleet.snapshot.as_ref());
    assert_eq!(all.len(), 3, "fleet_groups_from stays unfiltered: {all:?}");
    assert!(all[1].machine.error.is_some());
    assert!(all[1].chats.is_empty(), "a machine that did not answer has no chats");
}

#[test]
fn a_pending_permission_raises_the_attention_dot() {
    let mut a = seeded();
    let pending = vec![PendingPermission { id: "per_1".into(), action: "bash".into(), resources: vec!["rm -rf build".into()], agent: Some("build".into()) }];
    a.fleet.snapshot = Some(FleetSnapshot { local_id: Some("dev_local".into()), machines: vec![machine("dev_b", "buildbox", vec![remote("ses_r1", "Index the crawl", pending)])] });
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
fn arrows_move_through_chats_then_environments_and_skip_headings() {
    let mut a = seeded();
    a.fleet.focus = true;
    // The rail: [chats heading + per-machine sub-headings and their chats, environments
    // heading + machines] — only chats and environments are selectable, chats first.
    let groups = a.fleet_groups();
    let rows = a.fleet_rows_for(&groups);
    assert_eq!(rows[0], FleetRow::Section("chats"));
    assert!(matches!(rows[1], FleetRow::ChatMachine(0)));
    let selectable = selectable_rows(&rows);
    // Three chats + three environments.
    assert_eq!(selectable.len(), 6, "{rows:?}");
    assert_eq!(chat_rows(&rows).len(), 3, "local and both remote chats");
    for &i in &selectable {
        assert!(matches!(rows[i], FleetRow::Machine(_) | FleetRow::Chat(..)), "headings are never selectable: {:?}", rows[i]);
    }
    // No heading or second line is selectable, at any position.
    for (i, row) in rows.iter().enumerate() {
        if matches!(row, FleetRow::Section(_) | FleetRow::ChatMachine(_) | FleetRow::ChatMeta(..)) {
            assert!(!selectable.contains(&i), "{row:?} must not be selectable");
        }
    }

    assert_eq!(a.fleet.selected, 0);
    a.on_key(Stroke::key("down"));
    assert_eq!(a.fleet.selected, 1);
    a.on_key(Stroke::key("up"));
    assert_eq!(a.fleet.selected, 0);
    a.on_key(Stroke::key("up"));
    assert_eq!(a.fleet.selected, 5, "wraps at the start to the last row (the last environment)");
    a.on_key(Stroke::key("down"));
    assert_eq!(a.fleet.selected, 0, "and wraps back to the first chat at the end");
    for _ in 0..12 {
        a.on_key(Stroke::key("down"));
    }
    assert_eq!(a.fleet.selected, 0, "twelve downs over six rows lands back at the start, past every heading");
}

#[test]
fn enter_on_an_environment_switches_to_it() {
    let mut a = seeded();
    a.fleet.focus = true;
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    // The first selectable row is the local environment; the next one is buildbox's.
    select_env(&mut a, LOCAL_MACHINE);
    a.on_key(Stroke::key("down"));
    a.on_key(Stroke::key("return"));
    assert_eq!(a.client.base(), "http://buildbox:4096");
    assert_eq!(a.fleet.env.as_deref(), Some("buildbox"));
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
    assert_eq!(a.route, a.session_route("ses_test"));
}

#[test]
fn after_switching_the_rail_lists_the_connected_servers_sessions() {
    let mut a = fleet_app();
    a.size = (120, 30);
    // The switched environment is named, but no tab from the old machine is open here.
    a.fleet.env = Some("buildbox".into());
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
    assert_eq!(groups[0].machine.name, "buildbox");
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
    a.fleet.env = Some("buildbox".into());
    let groups = a.fleet_groups_from(a.fleet.snapshot.as_ref());
    assert_eq!(groups.len(), 2, "the connected machine once, then build box");
    assert_eq!(groups[0].machine.name, "buildbox");
    assert!(groups[0].chats.iter().all(|c| c.machine.is_none()));
    assert_eq!(groups[1].machine.name, "build box");
    assert_eq!(groups[1].machine.id, "dev_c");
    // The snapshot still holds buildbox as a remote device; only the rail's duplicate is gone.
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
    a.set_tabs(&["ses_test", "ses_laptop"]);
    a.closed_tabs = vec![Tab::new(a.host.clone(), "ses_closed")];
    a.view_mut_of("ses_test");
    a.notified.insert("ses_test".into());

    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    a.fleet.focus = true;
    select_env(&mut a, "buildbox");
    a.on_key(Stroke::key("return"));

    assert_eq!(a.client.base(), "http://buildbox:4096");
    assert_eq!(a.fleet.env.as_deref(), Some("buildbox"));
    assert_eq!(a.fleet.env_id.as_deref(), Some("dev_b"));

    // The focused store is buildbox's, and it holds none of the old server's sessions: no stale
    // tab can route to a laptop session, and no stale transcript can be drawn under a new id. The
    // machine we left keeps its own store and its own tabs — they are simply not the ones being
    // read here.
    assert!(a.store.session("ses_test").is_none());
    assert!(a.store.session("ses_laptop").is_none());
    assert!(a.focused_tab_ids().is_empty(), "buildbox has no tab of its own yet");
    // M7: the tab list is fleet-wide. Entering buildbox does not swap laptop's tabs out.
    assert_eq!(a.tabs.len(), 2, "laptop's tabs are still listed");
    assert!(a.tabs.iter().all(|t| t.host.key() == Host::local("laptop").key()), "and still addressed to laptop");
    assert_eq!(a.closed_tabs.len(), 1, "its recently closed tab is kept too");
    assert!(a.view_of("ses_test").is_none(), "and none of laptop's view state");
    assert!(a.store_for(&Host::local("laptop")).is_some(), "laptop's store was kept, not wiped");

    // The relay still lists buildbox as remote, but the first group IS buildbox now: one header.
    let groups = a.fleet_groups();
    assert_eq!(groups.len(), 2, "the connected env plus build box, not a duplicate buildbox");
    assert_eq!(groups[0].machine.name, "buildbox");
    assert_eq!(groups[1].machine.name, "build box");
    let lines = render(&mut a, 120, 30);
    let headers = lines.iter().filter(|l| l.contains("● buildbox")).collect::<Vec<_>>();
    assert_eq!(headers.len(), 1, "exactly one current-environment buildbox row on the rail:\n{}", lines.join("\n"));

    // The async fetch's completion repopulates the store from the NEW server's page — this is the
    // `adopt_switched_sessions` call the `self.call` callback makes. No laptop id is in the page.
    let page: Vec<SessionInfo> = ["ses_scrape_a", "ses_scrape_b"]
        .iter()
        .enumerate()
        .map(|(i, id)| SessionInfo {
            id: (*id).into(),
            title: Some(format!("Buildbox chat {}", i + 1)),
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
    assert!(!a.tabs.iter().any(|t| t.id == "ses_imported"));

    let groups = a.fleet_groups();
    assert_eq!(groups[0].chats.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["ses_imported", "ses_test"], "newest first; tabs are not the source");
    assert_eq!(groups[0].chats[0].title, "Ship the migration");
    assert!(groups[0].chats[0].machine.is_none(), "it stays a local chat");

    a.fleet.focus = true;
    select_chat(&mut a, "ses_imported");
    a.on_key(Stroke::key("return"));
    assert_eq!(a.route, a.session_route("ses_imported"));
    assert!(a.tabs.iter().any(|t| t.id == "ses_imported"), "selecting it opens it as a tab");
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
fn enter_on_a_remote_rail_chat_opens_it_on_its_machine() {
    let mut a = seeded();
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    a.fleet.focus = true;
    // The remote chat "Index the crawl" on `buildbox`.
    select_chat(&mut a, "ses_r1");
    a.on_key(Stroke::key("return"));
    // M4: the chat opens on its own machine — the route names `buildbox`, not a bare id — and the
    // rail's label follows focus. The machine was resolved once, through the hook.
    assert_eq!(a.client.base(), "http://buildbox:4096");
    assert_eq!(a.fleet.env.as_deref(), Some("buildbox"));
    assert_eq!(requested.lock().unwrap().as_slice(), &["dev_b".to_string()][..]);
    assert_eq!(a.route, Route::Session(Host::new(Some("dev_b".into()), "buildbox"), "ses_r1".into()), "opened on the machine that owns it");
    assert!(a.dialogs.is_empty(), "opening the chat is not the read-only summary");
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
    assert!(text.contains("buildbox"), "{text}");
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
    // The local row is selected; `j` lands on buildbox's row, `enter` activates it.
    a.on_key(Stroke::key("j"));
    a.on_key(Stroke::key("return"));
    assert_eq!(a.client.base(), "http://buildbox:4096");
    assert_eq!(a.opts.url, "http://buildbox:4096");
    assert_eq!(a.opts.password.as_deref(), Some("secret"));
    assert_eq!(a.route, Route::Home);
    assert!(a.dialogs.is_empty(), "the picker closed on success");
    assert_eq!(requested.lock().unwrap().as_slice(), &["dev_b".to_string()][..], "the picker asked for the chosen machine");
    assert_eq!(a.fleet.env.as_deref(), Some("buildbox"), "the rail now names the connected environment");
    assert_eq!(a.fleet_groups()[0].machine.name, "buildbox");
    // Idempotent: switching to the same machine again targets the same endpoint.
    let m = a.fleet.snapshot.as_ref().unwrap().machines[0].0.clone();
    a.apply_switch(&m, None);
    assert_eq!(a.client.base(), "http://buildbox:4096");
    assert_eq!(requested.lock().unwrap().len(), 2);
}

#[test]
fn picker_switch_works_for_a_machine_with_no_chats() {
    let mut a = fleet_app();
    a.size = (120, 30);
    a.fleet.snapshot = Some(FleetSnapshot { local_id: Some("dev_local".into()), machines: vec![machine("dev_b", "buildbox", vec![])] });
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(None, &requested));
    assert!(a.run_command("fleet.focus", None));
    a.on_key(Stroke::key("j"));
    a.on_key(Stroke::key("return"));
    assert_eq!(a.client.base(), "http://buildbox:4096");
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
    // The fixture's chat on buildbox lives in /srv/app. Every later request must use a path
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
    assert!(!joined.contains("buildbox"), "{joined}");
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
fn the_rail_gate_is_exactly_sidebar_plus_content_width() {
    // The documented number must be the code's number. `fleet_rail()` gates on
    // `SESSION_SIDEBAR_WIDTH + SESSION_CONTENT_MIN_WIDTH`, so the docs' "at least 74 columns"
    // is right only as long as those two constants add up to 74: pin the sum here so changing
    // either one fails a test instead of quietly making the docs lie.
    let mut a = horizontal_fleet_app();
    let gate = SESSION_SIDEBAR_WIDTH + SESSION_CONTENT_MIN_WIDTH;
    assert_eq!(gate, 74, "docs/ENVIRONMENTS.md states this gate");
    a.size = (gate - 1, 30);
    assert!(!a.fleet_rail(), "one column short hides the rail");
    a.size = (gate, 30);
    assert!(a.fleet_rail(), "the gate itself fits");
    assert!(a.rail_drawn());
}

#[test]
fn fleet_rail_fits_a_ninety_two_column_pane() {
    // Regression: a 92-column pane (a split tmux window) has room for the rail and a readable
    // transcript. The old gate asked for rail + 64 and silently ate `ctrl+space e`.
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
    a.set_tabs(&["ses_test"]);
    a.fleet.snapshot = Some(snapshot());
    a.route = Route::Home;
    let lines = render(&mut a, 140, 30);
    let joined = lines.join("\n");
    assert!(joined.contains(LOCAL_MACHINE), "the rail painted the connected-environment header:\n{joined}");
    assert!(joined.contains("buildbox"), "the rail painted the other machine's header:\n{joined}");
    assert!(joined.contains("Index the crawl"), "the rail painted the other machine's chat:\n{joined}");
    // The header is inside the rail's columns, not at the far left of a strip row.
    let row = lines.iter().find(|l| l.contains(LOCAL_MACHINE)).unwrap();
    assert!(row.find(LOCAL_MACHINE).unwrap() < 30, "the header sits in the rail: {row}");
}

#[test]
fn every_environment_stays_listed_when_nothing_is_live() {
    // Nothing is running, waiting or unread on either machine: the environments stay, and one muted
    // hint explains where the chats went instead of leaving the rail looking broken.
    let mut a = seeded();
    let read = |id: &str, title: &str| {
        let mut s = remote(id, title, vec![]);
        s.session.time.viewed = Some(s.session.time.idle.unwrap_or(0));
        s
    };
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "buildbox", vec![read("ses_r1", "Done and read")]), machine("dev_c", "build box", vec![])],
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
    let rows = a.fleet_rows_for(&groups);
    let selectable = selectable_rows(&rows);

    // Assert: the chats heading + hint sit on top, the environments survive below.
    assert!(groups.iter().all(|g| g.chats.is_empty()), "{groups:?}");
    assert_eq!(
        rows,
        vec![
            FleetRow::Section("chats"),
            FleetRow::Hint(FLEET_EMPTY_HINT),
            FleetRow::Section("environments"),
            FleetRow::Machine(0),
            FleetRow::Machine(1),
            FleetRow::Machine(2),
        ],
        "chats heading and hint, environments, no machine sub-headings"
    );
    // It is drawn, muted, and never selectable.
    let hint = rows.iter().position(|r| matches!(r, FleetRow::Hint(_))).expect("the hint row");
    assert!(!selectable.contains(&hint), "the hint is never a selection");
    assert_eq!(selectable.len(), 3, "three environments, no chats: {rows:?}");
    assert!(selectable.iter().all(|&i| matches!(rows[i], FleetRow::Machine(_))), "only the environments are selectable: {rows:?}");
    // Moving the cursor never lands on the hint, and does not panic on a chat-less rail.
    a.fleet.focus = true;
    for _ in 0..8 {
        a.on_key(Stroke::key("down"));
        let rows = a.fleet_rows_for(&a.fleet_groups());
        let index = selectable_rows(&rows)[a.fleet.selected];
        assert!(matches!(rows[index], FleetRow::Machine(_)), "landed on {:?}", rows[index]);
    }
    let joined = render(&mut a, 120, 30).join("\n");
    assert!(joined.contains("environments"), "{joined}");
    assert!(joined.contains(FLEET_EMPTY_HINT), "the hint is drawn:\n{joined}");
    assert!(!joined.contains("Done and read"), "a read chat is not on the rail:\n{joined}");

    // One chat starts waiting: the hint is gone and only that machine's header comes back.
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "buildbox", vec![remote("ses_r1", "Needs a look", vec![PendingPermission { id: "per_1".into(), action: "bash".into(), resources: vec![], agent: None }])])],
    });
    let rows = fleet_rows(&a.fleet_groups());
    assert!(rows.contains(&FleetRow::Section("chats")), "{rows:?}");
    assert!(!rows.iter().any(|r| matches!(r, FleetRow::Hint(_))), "a live chat replaces the hint: {rows:?}");
    assert!(rows.contains(&FleetRow::ChatMachine(1)), "only the machine with an active chat: {rows:?}");
    assert!(!rows.contains(&FleetRow::ChatMachine(2)), "{rows:?}");
}

#[test]
fn sync_fleet_selection_clamps_when_the_chat_it_was_on_disappears() {
    // Arrange: the cursor sits on the local chat because its turn is running. The turn then ends and
    // is read, so the chat leaves the rail and the rail shrinks under the cursor. Only this machine
    // is in the fleet, so the selectable rows are the chat, then its environment.
    let mut a = seeded();
    a.fleet.snapshot = None;
    a.fleet.focus = true;
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 20, busy: Some(20), idle: Some(10), viewed: Some(0), ..Default::default() },
        ..Default::default()
    });
    a.route = a.session_route("ses_test");
    a.sync_fleet_selection();
    let on_chat = a.fleet.selected;
    assert_eq!(on_chat, 0, "the cursor is on the chat, the first selectable row");

    // The turn ends and is read. Since M6 the chat you are *in* would keep its row, so the user
    // leaves it first — which is exactly the case this guards: a row the cursor was on going away.
    a.route = Route::Home;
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
    let rows = a.fleet_rows_for(&groups);
    let selectable = selectable_rows(&rows);
    assert!(a.fleet.selected < selectable.len(), "the cursor stays on a real row: {} of {}", a.fleet.selected, selectable.len());
    assert_eq!(a.fleet.selected, selectable.len() - 1, "clamped to the last row");
}

#[test]
fn an_unfocused_rail_highlights_the_open_session_after_a_refresh_reorders_chats() {
    // The bug: `selected` is a position, but the main pane renders `Route::Session`. When a poll
    // sorts another chat above the open one, the old cursor position names that other chat while
    // the transcript still shows the original one.
    let mut a = seeded();
    make_local(&mut a, "ses_test", "Review subagent plan", 20, true);
    a.set_tabs(&["ses_test"]);
    a.route = a.session_route("ses_test");
    a.sync_fleet_selection();
    assert_eq!(a.fleet_highlighted_chat().as_deref(), Some("ses_test"));

    // A fleet/session refresh introduces a newer, unread chat that sorts above the open one.
    make_local(&mut a, "ses_new", "DWM Troubleshooting", 50, false);
    let groups = a.fleet_groups();
    assert_eq!(groups[0].chats[0].id, "ses_new", "the refresh sorted it above the open chat");
    assert_eq!(cursor_chat(&a).as_deref(), Some("ses_new"), "the stale positional cursor now names it");
    assert_eq!(a.fleet_highlighted_chat().as_deref(), Some("ses_test"), "the highlight follows the transcript");
    assert!(rail_bold(&mut a, "Review subagent plan"), "the open chat is the white row");
    assert!(!rail_bold(&mut a, "DWM Troubleshooting"), "the newer chat is not");

    // Enough further chats to force scrolling: the *highlighted* row, not the stale cursor, is what
    // the draw pass keeps in view, and its mouse hit names the same selectable position.
    for i in 0..40 {
        make_local(&mut a, &format!("ses_other_{i}"), &format!("Busy chatter {i}"), 100 + i, false);
    }
    let lines = rail_lines(&mut a);
    let y = lines.iter().position(|l| l.contains("Review subagent plan")).expect("the open chat is still drawn") as u16;
    assert!((1..30).contains(&y), "scrolling kept the highlighted row in view: {y}");
    let groups = a.fleet_groups();
    let rows = a.fleet_rows_for(&groups);
    let selectable = selectable_rows(&rows);
    let pos = a.fleet_highlight_pos(&groups, &rows, &selectable).expect("a highlighted row");
    assert!(
        a.fleet_hits.iter().any(|(r, row, _)| r.y == y && *row == selectable[pos] && matches!(rows[*row], FleetRow::Chat(g, c) if groups[g].chats[c].id == "ses_test")),
        "the highlighted row's hit names that row and its chat: {:?}",
        a.fleet_hits
    );

    // The unfocused refresh path re-anchors the cursor to the session actually shown.
    a.sync_fleet_selection_unfocused();
    assert_eq!(cursor_chat(&a).as_deref(), Some("ses_test"));
}

#[test]
fn the_busy_dot_stays_with_its_chat_without_moving_the_highlight() {
    let mut a = seeded();
    make_local(&mut a, "ses_test", "Review subagent plan", 20, true);
    a.set_tabs(&["ses_test"]);
    a.route = a.session_route("ses_test");
    a.sync_fleet_selection();
    // Another chat, newer and unread, sorts above the open busy one.
    make_local(&mut a, "ses_new", "DWM Troubleshooting", 50, false);

    assert_eq!(a.fleet_groups()[0].chats[0].id, "ses_new");
    assert!(a.fleet_groups()[0].chats[1].status.busy, "the open chat carries the busy dot");
    assert_eq!(a.fleet_highlighted_chat().as_deref(), Some("ses_test"), "the dot does not own the highlight");
    assert!(rail_bold(&mut a, "Review subagent plan"));
    assert!(!rail_bold(&mut a, "DWM Troubleshooting"));

    // The dot is computed from each chat's own status, independently of which row is selected:
    // the spinner stays on the busy chat, the unread one keeps its own marker.
    let lines = rail_lines(&mut a);
    let busy = lines.iter().find(|l| l.contains("Review subagent plan")).expect("the busy row");
    assert!(busy.contains('⠋'), "the spinner stays on the busy chat: {busy}");
    let unread = lines.iter().find(|l| l.contains("DWM Troubleshooting")).expect("the unread row");
    assert!(!unread.contains('⠋'), "the unread chat does not borrow the spinner: {unread}");
    assert!(unread.contains('•'), "it keeps its unread dot: {unread}");
}

#[test]
fn a_focused_rail_keeps_arrow_navigation_and_the_numbered_jump_on_the_cursor() {
    let mut a = seeded();
    make_local(&mut a, "ses_test", "Review subagent plan", 20, true);
    make_local(&mut a, "ses_new", "DWM Troubleshooting", 50, true);
    a.set_tabs(&["ses_test", "ses_new"]);
    a.route = a.session_route("ses_test");
    a.sync_fleet_selection();
    assert_eq!(a.fleet_highlighted_chat().as_deref(), Some("ses_test"));

    a.fleet.focus = true;
    let before = a.fleet.selected;
    // The rail owns the keyboard: an arrow moves the cursor and the highlight with it, even though
    // the main pane still shows the chat we started on.
    a.on_key(Stroke::key("up"));
    assert_ne!(a.fleet.selected, before, "the arrow moved the cursor");
    assert_eq!(a.fleet_highlighted_chat().as_deref(), Some("ses_new"), "the highlight follows the cursor");
    assert!(rail_bold(&mut a, "DWM Troubleshooting"));
    assert!(!rail_bold(&mut a, "Review subagent plan"));
    a.fleet_move(1);
    assert_eq!(a.fleet.selected, before);
    assert_eq!(a.fleet_highlighted_chat().as_deref(), Some("ses_test"));

    // A refresh must not steal a focused cursor.
    a.sync_fleet_selection_unfocused();
    assert_eq!(a.fleet.selected, before, "focused navigation is left alone");

    // The numbered jump still opens the Nth drawn chat, and that chat becomes the highlight.
    assert!(a.run_command("fleet.jump.1", None));
    assert_eq!(a.fleet_highlighted_chat().as_deref(), Some("ses_new"));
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
    assert!(a.tabs.iter().any(|t| t.id == "ses_test"), "its tab is open here");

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
fn the_wire_reply_parses_leniently() {
    let value = json!({
        "machine": { "id": "dev_abc", "name": "buildbox" },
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
    assert_eq!(m.name, "buildbox");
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
    let (m, sessions) = parse_fleet_machine("buildbox", &value).unwrap();
    assert_eq!(m.name, "buildbox");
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
        machines: vec![machine("dev_b", "buildbox", vec![read, unread, busy, waiting])],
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

    // A local chat open in a tab is not active on that alone: idle and read, it is history.
    let mut quiet = fleet_app();
    quiet.size = (120, 30);
    quiet.store.remember(SessionInfo {
        id: "ses_open".into(),
        title: Some("Open here".into()),
        time: SessionTime { updated: 3, idle: Some(3), viewed: Some(3), ..Default::default() },
        ..Default::default()
    });
    assert!(quiet.fleet_groups()[0].chats.is_empty(), "not open, not active");
    quiet.set_tabs(&["ses_open"]);
    assert!(quiet.fleet_groups()[0].chats.is_empty(), "an open tab does not keep a finished, read chat on the rail: {:?}", quiet.fleet_groups()[0].chats.iter().map(|c| &c.id).collect::<Vec<_>>());
}

#[test]
fn a_finished_read_local_chat_with_a_tab_open_is_not_on_the_rail() {
    // The reported bug: a local chat whose turn finished and which was read, still open in a tab.
    // It used to stay on the rail forever because "open in a tab here" was a reason of its own.
    let mut a = seeded();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        // Started, finished, and read: idle >= busy, and viewed covers idle.
        time: SessionTime { updated: 30, busy: Some(20), idle: Some(30), viewed: Some(30), ..Default::default() },
        ..Default::default()
    });
    assert!(a.tabs.iter().any(|t| t.id == "ses_test"), "its tab is open here");
    let status = a.tab_status("ses_test");
    assert!(!status.busy, "the turn is over");
    assert_eq!(status.unread, None, "and it was read");

    let groups = a.fleet_groups();
    assert!(
        !groups[0].chats.iter().any(|c| c.id == "ses_test"),
        "an idle, read chat is history even with its tab open: {:?}",
        groups[0].chats.iter().map(|c| &c.id).collect::<Vec<_>>()
    );
    // The predicate itself, independent of how the row was built.
    let row = FleetChat { id: "ses_test".into(), machine: None, title: "Fix parser bug".into(), model: None, cost: 0.0, status, pending: vec![] , updated: 0, state_since: None, directory: String::new() };
    assert!(!row.is_active(), "busy, attention and unread are the only reasons");
}

#[test]
fn a_busy_local_chat_is_on_the_rail() {
    let mut a = seeded();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 29, busy: Some(29), idle: Some(20), ..Default::default() },
        ..Default::default()
    });
    // An open tab takes its status from the live active map, which is what a running turn fills.
    a.store.active.insert("ses_test".into(), true);
    let chat = a.fleet_groups()[0].chats.iter().find(|c| c.id == "ses_test").cloned().expect("a running chat is on the rail");
    assert!(chat.status.busy, "the row carries the spinner");
    assert!(chat.is_active(), "a running chat belongs on the rail");
}

#[test]
fn a_just_finished_unread_local_chat_is_on_the_rail_exactly_once() {
    // A completion must never be swallowed: the turn ended after the chat was last read, so it is
    // unread and shows once. Reading it (`viewed` catching up to `idle`) removes it with no special
    // case — there is no "recently finished" timer anywhere.
    let mut a = seeded();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 30, idle: Some(30), viewed: Some(10), ..Default::default() },
        ..Default::default()
    });
    let before = a.fleet_groups();
    let rows = fleet_rows(&before);
    assert_eq!(before[0].chats.iter().filter(|c| c.id == "ses_test").count(), 1, "on the rail once");
    assert_eq!(chat_rows(&rows).into_iter().filter(|&i| matches!(rows[i], FleetRow::Chat(0, _) if before[0].chats[0].id == "ses_test")).count(), 1, "exactly one Chat row for it");
    assert_eq!(before[0].chats[0].status.unread, Some("activity"));

    // The user opens it: `viewed` catches up, and it leaves the rail on its own.
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 30, idle: Some(30), viewed: Some(30), ..Default::default() },
        ..Default::default()
    });
    assert!(a.fleet_groups()[0].chats.is_empty(), "reading it takes it off the rail, no special case");
}

#[test]
fn a_local_chat_waiting_on_attention_is_on_the_rail() {
    // Nothing is running and the turn was read, but a permission request is waiting on the user —
    // that is the rail's whole job.
    let mut a = seeded();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 30, idle: Some(30), viewed: Some(30), ..Default::default() },
        ..Default::default()
    });
    a.store.permissions.insert(
        "ses_test".into(),
        vec![crate::api::types::PermissionRequest { id: "per_1".into(), action: "bash".into(), resources: vec!["rm -rf build".into()], ..Default::default() }],
    );
    let chat = a.fleet_groups()[0].chats.iter().find(|c| c.id == "ses_test").cloned().expect("a waiting chat is on the rail");
    assert_eq!(chat.status.attention, Some("permission"), "the row carries the attention dot");
    assert!(!chat.status.busy && chat.status.unread.is_none(), "attention alone keeps it there");
    assert!(chat.is_active());
}

#[test]
fn an_inactive_environment_gets_no_row_and_no_agent_group() {
    // An environment you cannot reach is not a place you can be. It must hold no row in the
    // `environments` section and no `chats` sub-group, even if its peers below it are busy.
    let mut a = seeded();
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![
            failed("dev_x", "offline box", "offline"),
            (RemoteMachine { id: "dev_t".into(), name: "too old box".into(), online: true, error: Some("too old".into()) }, vec![]),
            machine("dev_b", "buildbox", vec![remote("ses_r1", "Index the crawl", vec![])]),
        ],
    });
    let groups = a.fleet_groups();
    assert_eq!(groups.iter().map(|g| g.machine.name.as_str()).collect::<Vec<_>>(), vec![LOCAL_MACHINE, "buildbox"], "the inactive machines are gone: {groups:?}");
    assert!(!groups.iter().any(|g| g.machine.name == "offline box" || g.machine.name == "too old box"));
    let rows = fleet_rows(&groups);
    // Neither section mentions them: no `Machine` row, no `ChatMachine` row.
    assert!(!rows.iter().any(|r| matches!(r, FleetRow::Machine(g) if groups[*g].machine.name == "offline box")), "{rows:?}");
    assert!(!rows.iter().any(|r| matches!(r, FleetRow::ChatMachine(g) if groups[*g].machine.name == "too old box")), "{rows:?}");
    // And nothing on the drawn rail says "offline" or "too old" — no count of hidden machines either.
    let joined = render(&mut a, 120, 30).join("\n");
    assert!(!joined.contains("offline box"), "{joined}");
    assert!(!joined.contains("too old box"), "{joined}");
    assert!(joined.contains("environments"), "{joined}");
    assert!(joined.contains("Index the crawl"), "the reachable machine is still listed:\n{joined}");
}

#[test]
fn an_active_environment_with_a_live_chat_keeps_both_rows() {
    // The positive half of the filter: nothing is dropped just because filtering is on.
    let a = seeded();
    let groups = a.fleet_groups();
    assert_eq!(groups.len(), 3, "all three answer: {groups:?}");
    let rows = fleet_rows(&groups);
    assert_eq!(rows.iter().filter(|r| matches!(r, FleetRow::Machine(_))).count(), 3, "one environments row each");
    assert_eq!(rows.iter().filter(|r| matches!(r, FleetRow::ChatMachine(_))).count(), 3, "and one chats sub-group each");
    assert_eq!(chat_rows(&rows).len(), 3, "{rows:?}");
    assert!(!rows.iter().any(|r| matches!(r, FleetRow::Hint(_))), "a live rail has no hint: {rows:?}");
}

#[test]
fn the_connected_environment_is_shown_even_if_its_snapshot_entry_is_unhappy() {
    // You are *in* the connected environment, so it is by definition a place you can be. Its
    // snapshot row may look offline (a stale poll, a relay hiccup); the rail's first row is built
    // from the connected server, not from that entry, and must survive.
    let mut a = seeded();
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        // Our own device, as the relay lists it, unreachable-looking.
        machines: vec![failed("dev_local", "laptop", "offline"), machine("dev_b", "buildbox", vec![remote("ses_r1", "Index the crawl", vec![])])],
    });
    let groups = a.fleet_groups();
    let connected = &groups[0];
    assert_eq!(connected.machine.name, LOCAL_MACHINE, "the connected env is still first");
    assert!(connected.is_active(), "and it is active by construction: online, no error");
    assert!(connected.machine.online && connected.machine.error.is_none());
    let rows = a.fleet_rows_for(&groups);
    assert_eq!(rows[0], FleetRow::Section("chats"));
    let env = rows.iter().position(|r| *r == FleetRow::Section("environments")).expect("environments heading");
    assert_eq!(rows[env + 1], FleetRow::Machine(0), "its row is the first environment: {rows:?}");
    // Its snapshot duplicate is still dropped, so it appears once.
    assert_eq!(groups.iter().filter(|g| g.machine.name == LOCAL_MACHINE).count(), 1, "{groups:?}");
}

#[test]
fn with_every_machine_inactive_the_rail_has_no_headings_and_one_hint() {
    // Every environment unreachable, nothing live anywhere: headings with nothing under them would
    // look broken, so the rail is one muted, never-selectable note.
    let mut a = seeded();
    a.tabs.clear();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 3, idle: Some(3), viewed: Some(3), ..Default::default() },
        ..Default::default()
    });
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![failed("dev_b", "buildbox", "offline"), failed("dev_c", "build box", "too old")],
    });

    // `fleet_groups_from` keeps them (the alerts need every machine); `fleet_groups` drops them.
    assert_eq!(a.fleet_groups_from(a.fleet.snapshot.as_ref()).len(), 3, "the raw merge is unfiltered");
    let groups = a.fleet_groups();
    assert_eq!(groups.len(), 1, "only the connected environment survives: {groups:?}");

    // The rail still has a real row (the environment you are on), so it is *not* headingless — but
    // the point of this test is the headingless case, which is `fleet_rows(&[])`.
    let rows = a.fleet_rows_for(&groups);
    assert_eq!(rows.iter().filter(|r| matches!(r, FleetRow::Section(_))).count(), 2, "both headings survive with one active env: {rows:?}");
    assert!(rows.iter().any(|r| matches!(r, FleetRow::Hint(_))), "and a quiet fleet says so: {rows:?}");

    // No environment at all: no headings, one hint — never a rule with nothing under it.
    let empty = fleet_rows(&[]);
    assert_eq!(empty, vec![FleetRow::Hint(FLEET_EMPTY_HINT)], "no headings with no rows: {empty:?}");
    assert!(selectable_rows(&empty).is_empty(), "nothing to select: {empty:?}");
    let joined = render(&mut a, 120, 30).join("\n");
    assert!(joined.contains(FLEET_EMPTY_HINT), "the quiet rail explains itself:\n{joined}");
    assert!(!joined.contains("offline"), "no reason is printed for a hidden machine:\n{joined}");
    assert!(!joined.contains("too old"), "{joined}");
}

#[test]
fn a_selection_on_a_machine_that_goes_away_clamps_instead_of_panicking() {
    // The rail can shrink under the cursor in two ways now: a chat finishing and being read, and a
    // whole environment dropping off. The stored index is a position into the selectable list, so it
    // must be clamped to the new end.
    let mut a = seeded();
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "buildbox", vec![remote("ses_r1", "Index the crawl", vec![])]), machine("dev_c", "build box", vec![remote("ses_r2", "Ship the release", vec![])])],
    });
    a.fleet.focus = true;
    let before = selectable_rows(&a.fleet_rows_for(&a.fleet_groups()));
    assert_eq!(before.len(), 6, "three chats and three environments");
    // Put the cursor on the last row — the last environment.
    a.fleet.selected = before.len() - 1;

    // That machine stops answering: its rows are gone, so the rail is two rows shorter.
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "buildbox", vec![remote("ses_r1", "Index the crawl", vec![])])],
    });
    let groups = a.fleet_groups();
    let rows = a.fleet_rows_for(&groups);
    let selectable = selectable_rows(&rows);
    assert_eq!(selectable.len(), 4, "two chats and two environments left: {rows:?}");

    // Act: the clamp `sync_fleet_selection` performs on every route change.
    a.sync_fleet_selection();

    // Assert: no panic above, and the cursor is a real row.
    assert!(a.fleet.selected < selectable.len(), "the cursor stays on a real row: {} of {}", a.fleet.selected, selectable.len());
    assert_eq!(a.fleet.selected, selectable.len() - 1, "clamped to the last row");
    // Moving it from there is still safe, and never lands on a heading or past the end.
    for _ in 0..6 {
        a.on_key(Stroke::key("down"));
        let rows = a.fleet_rows_for(&a.fleet_groups());
        let index = selectable_rows(&rows)[a.fleet.selected];
        assert!(matches!(rows[index], FleetRow::Machine(_) | FleetRow::Chat(..)), "landed on {:?}", rows[index]);
    }
    // And drawing it does not panic on the shrunken list.
    let _ = render(&mut a, 120, 30);
}

#[test]
fn a_scrolled_rail_that_shrinks_pulls_its_offset_back_into_view() {
    // Scrolling is kept as a row offset. When machines drop off the rail the list gets shorter
    // than that offset, and a stale one would draw an empty panel. The draw pass pulls the offset
    // back to the cursor, which `sync_fleet_selection` has already clamped to a real row.
    let mut a = seeded();
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "buildbox", vec![remote("ses_r1", "Index the crawl", vec![])]), machine("dev_c", "build box", vec![remote("ses_r2", "Ship the release", vec![])])],
    });
    a.fleet.focus = true;
    let rows = fleet_rows(&a.fleet_groups());
    assert!(rows.len() > 4, "enough rows to scroll: {rows:?}");
    a.fleet.scroll = (rows.len() - 1) as u16;
    a.fleet.selected = selectable_rows(&rows).len() - 1;

    // Both remote machines stop answering; the local unread chat is all that is left.
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![failed("dev_b", "buildbox", "offline"), failed("dev_c", "build box", "too old")],
    });
    a.sync_fleet_selection();
    let lines = render(&mut a, 120, 30);
    assert_eq!(a.fleet.scroll, 0, "the offset was pulled back to the list");
    let joined = lines.join("\n");
    assert!(joined.contains("environments"), "{joined}");
    assert!(joined.contains("Fix parser bug"), "the chat that is still live is drawn:\n{joined}");
    assert!(!joined.contains("Index the crawl") && !joined.contains("Ship the release"), "the hidden machines took their chats:\n{joined}");
}

#[test]
fn fleet_jump_renumbers_after_an_environment_drops_off() {
    // The numbered list is the rail's chat rows in draw order. When the first machine disappears,
    // chat 2 must be the *next drawn* chat, not a stale index into the old groups.
    let mut a = seeded();
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "buildbox", vec![remote("ses_r1", "Index the crawl", vec![])]), machine("dev_c", "build box", vec![remote("ses_r2", "Ship the release", vec![])])],
    });
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(None, &requested));
    // Chat 1 is local, chat 2 is buildbox's, chat 3 is build box's.
    assert_eq!(chat_rows(&fleet_rows(&a.fleet_groups())).len(), 3);

    // buildbox goes offline: chat 2 is now build box's.
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![failed("dev_b", "buildbox", "offline"), machine("dev_c", "build box", vec![remote("ses_r2", "Ship the release", vec![])])],
    });
    assert_eq!(chat_rows(&fleet_rows(&a.fleet_groups())).len(), 2, "the hidden machine took its chat with it");
    assert!(a.run_command("fleet.jump.2", None));
    assert_eq!(requested.lock().unwrap().as_slice(), &["dev_c".to_string()][..], "chat 2 is build box's now, not the vanished one");
    assert_eq!(a.route, Route::Session(Host::new(Some("dev_c".into()), "build box"), "ses_r2".into()));
    // Chat 3 no longer exists, and says so instead of jumping somewhere wrong.
    assert!(!a.run_command("fleet.jump.3", None));
    assert_eq!(a.toast.as_ref().map(|t| t.message.contains('3')), Some(true));
}

#[test]
fn a_remote_completion_still_alerts_when_its_machine_is_filtered_from_the_rail() {
    // Constraint: the environment filter lives in `fleet_groups()` only. `remote_alerts` diffs the
    // *unfiltered* merge (`fleet_groups_from`), so a finish is seen even on a poll where the chat,
    // or its whole machine, no longer qualifies for the rail. If the filter had been put in
    // `fleet_groups_from`, both snapshots would be missing the chat and the completion would be
    // swallowed.
    let before = FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "buildbox", vec![RemoteSession {
            session: SessionInfo {
                id: "ses_r1".into(),
                title: Some("Index the crawl".into()),
                time: SessionTime { created: 1, updated: 5, busy: Some(5), idle: Some(2), ..Default::default() },
                ..Default::default()
            },
            pending: vec![],
        }])],
    };
    let after = FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "buildbox", vec![RemoteSession {
            session: SessionInfo {
                id: "ses_r1".into(),
                title: Some("Index the crawl".into()),
                // Finished, and still unread (`viewed` behind `idle`): the rail keeps it, and the
                // alert diff sees busy -> not busy.
                time: SessionTime { created: 1, updated: 9, busy: Some(5), idle: Some(9), viewed: Some(2), ..Default::default() },
                ..Default::default()
            },
            pending: vec![],
        }])],
    };
    let mut a = seeded();
    let old = a.fleet_groups_from(Some(&before));
    let new = a.fleet_groups_from(Some(&after));
    let alerts = super::fleet::remote_alerts(&old, &new);
    assert_eq!(alerts.len(), 1, "the completion is not swallowed: {alerts:?}");
    assert_eq!(alerts[0].kind, "done");
    assert_eq!(alerts[0].machine, "buildbox");
    assert_eq!(alerts[0].chat, "Index the crawl");

    // The rail itself has a different job in the same poll: `fleet_groups()` filters, and a chat
    // that has since been read is gone from it — yet the alert above still fired, because the diff
    // read the unfiltered merge. That combination is the whole point of the split.
    let mut read = after.clone();
    if let Some((_, sessions)) = read.machines.first_mut()
        && let Some(rs) = sessions.first_mut()
    {
        rs.session.time.viewed = Some(rs.session.time.idle.unwrap_or(0));
    }
    a.fleet.snapshot = Some(read.clone());
    assert!(a.fleet_groups()[1].chats.is_empty(), "a read finish leaves the rail: {:?}", a.fleet_groups()[1].chats);
    let alerts = super::fleet::remote_alerts(&old, &a.fleet_groups_from(Some(&read)));
    assert_eq!(alerts.len(), 1, "and the completion alert still fires: {alerts:?}");

    // …and it still fires when the poll is the one where the machine also drops off the rail: the
    // diff input is unfiltered, so the machine's chats are compared either way.
    let mut offline = after.clone();
    offline.machines = vec![failed("dev_b", "buildbox", "offline")];
    let gone = a.fleet_groups_from(Some(&offline));
    a.fleet.snapshot = Some(offline);
    assert!(a.fleet_groups().iter().all(|g| g.machine.name != "buildbox"), "the rail hides it");
    let alerts = super::fleet::remote_alerts(&new, &gone);
    assert!(alerts.is_empty(), "a machine vanishing is not a completion — and it is still *seen*: {alerts:?}");
}

#[test]
fn an_empty_rail_keeps_its_environments_and_one_muted_hint_that_cannot_be_selected() {
    // Requirement 3, on its own: an environment header with no live chats must not look broken.
    let mut a = seeded();
    a.tabs.clear();
    let quiet = |id: &str, title: &str| {
        let mut s = remote(id, title, vec![]);
        s.session.time = SessionTime { created: 1, updated: 2, idle: Some(2), viewed: Some(2), ..Default::default() };
        s
    };
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "buildbox", vec![quiet("ses_r1", "Done and read")])],
    });
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 3, idle: Some(3), viewed: Some(3), ..Default::default() },
        ..Default::default()
    });

    let groups = a.fleet_groups();
    let rows = a.fleet_rows_for(&groups);
    assert_eq!(rows.iter().filter(|r| matches!(r, FleetRow::Hint(_))).count(), 1, "exactly one hint: {rows:?}");
    assert_eq!(rows.iter().filter(|r| matches!(r, FleetRow::Section("chats"))).count(), 1, "the heading is still there so the hint has a home: {rows:?}");
    let hint = rows.iter().position(|r| matches!(r, FleetRow::Hint(_))).unwrap();
    assert!(!selectable_rows(&rows).contains(&hint), "the hint is never selectable: {rows:?}");
    assert_eq!(chat_rows(&rows).len(), 0, "no chat rows at all: {rows:?}");
    assert_eq!(selectable_rows(&rows).len(), groups.len(), "only the environments: {rows:?}");
    // Arrow keys move over the environments and never reach the hint.
    a.fleet.focus = true;
    for _ in 0..6 {
        a.on_key(Stroke::key("down"));
        let rows = a.fleet_rows_for(&a.fleet_groups());
        let index = selectable_rows(&rows)[a.fleet.selected];
        assert!(matches!(rows[index], FleetRow::Machine(_)), "landed on {:?}", rows[index]);
    }
    // And it is drawn, exactly once, under the chats heading.
    let lines = render(&mut a, 120, 30);
    assert_eq!(lines.iter().filter(|l| l.contains(FLEET_EMPTY_HINT)).count(), 1, "{}", lines.join("\n"));
    let heading = lines.iter().position(|l| l.contains("chats")).expect("the chats heading");
    let hint_row = lines.iter().position(|l| l.contains(FLEET_EMPTY_HINT)).unwrap();
    assert!(hint_row > heading, "the hint sits under the heading:\n{}", lines.join("\n"));
}

#[test]
fn the_spend_subline_is_under_the_title_and_never_selectable() {
    let mut a = seeded();
    let groups = a.fleet_groups();
    let rows = fleet_rows(&groups);
    let chat = rows.iter().position(|r| *r == FleetRow::Chat(0, 0)).expect("the local chat");
    assert_eq!(rows[chat + 1], FleetRow::ChatMeta(0, 0), "the spend line follows its chat");
    let selectable = selectable_rows(&rows);
    assert!(!selectable.contains(&(chat + 1)), "the spend line is never a selection");
    // Moving through the rail never lands on it, and it does not shift the selection arithmetic.
    a.fleet.focus = true;
    for _ in 0..20 {
        a.on_key(Stroke::key("down"));
        let rows = a.fleet_rows_for(&a.fleet_groups());
        let index = selectable_rows(&rows)[a.fleet.selected];
        assert!(matches!(rows[index], FleetRow::Machine(_) | FleetRow::Chat(..)), "landed on {:?}", rows[index]);
    }

    // The drawn second line carries the state word and the money, indented under the title.
    let lines = render(&mut a, 120, 30);
    // Only chat rows are mouse targets: the spend line is not a tab hit.
    let local_chats = a.fleet_groups().iter().flat_map(|g| g.chats.iter()).filter(|c| c.machine.is_none()).count();
    let chat_hits = a.tab_hits.iter().filter(|(_, id)| id.is_some()).count();
    assert_eq!(chat_hits, local_chats, "one hit target per chat row, none for the spend line: {:?}", a.tab_hits);
    // The fixture's local chat spent $0.12, and the model it ran on must not appear with it.
    let meta = lines.iter().position(|l| l.contains("$0.12")).unwrap_or_else(|| panic!("{}", lines.join("\n")));
    let title = lines.iter().position(|l| l.contains("Fix parser bug")).expect("the title row");
    assert!(meta > title, "the spend line is below the title:\n{}", lines.join("\n"));
    // Compare columns in characters, not bytes: the status dot is multi-byte.
    let column = |line: &str, needle: &str| line.find(needle).map(|b| line[..b].chars().count());
    assert!(lines[meta].contains("done"), "the state word leads the second line:\n{}", lines.join("\n"));
    assert_eq!(column(&lines[meta], "done"), column(&lines[title], "Fix parser bug"), "the subline starts at the title's column:\n{}", lines.join("\n"));

    // A chat that spent nothing still gets its second line — the state word is the point of
    // the two-line row — but never its model name.
    let free = FleetChat { id: "ses_free".into(), machine: Some("dev_b".into()), title: "Free chat".into(), model: Some("deepseek-v4.1-flash-free".into()), cost: 0.0, status: TabStatus { busy: true, ..Default::default() }, pending: vec![] , updated: 0, state_since: None, directory: String::new() };
    let groups = vec![MachineGroup { machine: RemoteMachine { id: "dev_b".into(), name: "buildbox".into(), online: true, error: None }, chats: vec![free] }];
    assert_eq!(fleet_rows(&groups), vec![FleetRow::Section("chats"), FleetRow::Chat(0, 0), FleetRow::ChatMeta(0, 0), FleetRow::Section("environments"), FleetRow::Machine(0)], "the state line exists without a cost, and one machine needs no chat sub-heading");

    // A chat that spent money keeps the line even with no model to name.
    let paid = FleetChat { id: "ses_paid".into(), machine: Some("dev_b".into()), title: "Paid chat".into(), model: None, cost: 1.5, status: TabStatus { busy: true, ..Default::default() }, pending: vec![] , updated: 0, state_since: None, directory: String::new() };
    let groups = vec![MachineGroup { machine: RemoteMachine { id: "dev_b".into(), name: "buildbox".into(), online: true, error: None }, chats: vec![paid] }];
    let rows = fleet_rows(&groups);
    assert!(rows.contains(&FleetRow::ChatMeta(0, 0)), "the spend still gets its own line: {rows:?}");
}

#[test]
fn no_chat_draws_its_model_name_in_the_rail() {
    // The complaint, as a test: every chat used to repeat its model on the line under the title, so
    // a rail of chats on one model said the same thing over and over. Only the spend is drawn now.
    let mut a = seeded();
    // The rail fits itself to its content, which is narrower than a model id: force it wide, so a
    // model name would really fit if it were still drawn (otherwise this test could pass on
    // clipping alone).
    a.rail_auto = false;
    a.rail_pref = 72;
    let lines = rail_lines(&mut a);
    let rail = lines.join("\n");
    for model in ["deepseek-v4.1-flash-free", "claude-sonnet", "100milionseek"] {
        assert!(!rail.contains(model), "{model:?} must not be drawn in the rail:\n{rail}");
    }
    // The rows themselves are still there — this removed a line, not a chat.
    for title in ["Fix parser bug", "Index the crawl", "Ship the release"] {
        assert!(rail.contains(title), "{title:?} is still drawn:\n{rail}");
    }
    // And the spend, which is not the complaint, is still on its own line under each chat.
    let meta = lines.iter().position(|l| l.contains("$0.12")).expect("the local chat's spend");
    assert!(meta > 0 && lines[meta - 1].contains("Fix parser bug"), "the spend sits under its chat:\n{rail}");
}

#[test]
fn a_chat_with_no_spend_line_is_still_reachable_by_keys_and_click() {
    // The state line under every chat shifts every row under it, so the index arithmetic is
    // the risk here: the chats must still be one arrow key away and one click target each.
    let mut a = seeded();
    free_rail(&mut a);

    let groups = a.fleet_groups();
    let rows = fleet_rows(&groups);
    assert_eq!(rows.iter().filter(|r| matches!(r, FleetRow::ChatMeta(..))).count(), 2, "one state line per chat: {rows:?}");
    assert_eq!(chat_rows(&rows).len(), 2, "both chats are still rows: {rows:?}");

    // Arrow keys: from the last environment (the rail's foot), wrapping down through the
    // chats at the top, never on a heading.
    a.fleet.focus = true;
    a.fleet.selected = selectable_rows(&rows).len() - 1;
    let mut seen: Vec<String> = Vec::new();
    for _ in 0..selectable_rows(&rows).len().saturating_sub(1) {
        a.on_key(Stroke::key("down"));
        let rows = fleet_rows(&a.fleet_groups());
        let index = selectable_rows(&rows)[a.fleet.selected];
        match rows[index] {
            FleetRow::Chat(g, c) => seen.push(groups[g].chats[c].id.clone()),
            FleetRow::Machine(_) => {}
            other => panic!("landed on {other:?}, which is not selectable"),
        }
    }
    assert_eq!(seen, vec!["ses_test".to_string(), "ses_r1".to_string()], "every chat is reachable by the arrow keys");

    // Clicks: one target per chat row, and the chat drawn on a row is the one acted on.
    // An environment row is a place you switch to, not a chat you open, so it has no
    // click target.
    let mut a = seeded();
    free_rail(&mut a);
    let lines = rail_lines(&mut a);
    let groups = a.fleet_groups();
    let chats = chat_rows(&a.fleet_rows_for(&groups));
    assert_eq!(rail_hits(&a).len(), chats.len(), "one target per chat row");
    let local_y = lines.iter().position(|l| l.contains("Fix parser bug")).expect("the local chat") as u16;
    click_rail(&mut a, local_y);
    assert_eq!(a.route, a.session_route("ses_test"), "the local chat opened from its own row");
}

/// A `seeded` app whose chats have all spent nothing (their state lines carry no money).
fn free_rail(a: &mut App) {
    let mut local = a.store.session("ses_test").cloned().expect("the fixture session");
    local.cost = 0.0;
    a.store.remember(local);
    let mut remote_chat = remote("ses_r1", "Index the crawl", vec![]);
    remote_chat.session.cost = 0.0;
    a.fleet.snapshot = Some(FleetSnapshot { local_id: Some("dev_local".into()), machines: vec![machine("dev_b", "buildbox", vec![remote_chat])] });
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
    // instead of hiding the rail. This needs content that really is wide, because the rail fits
    // itself to its content and a plain fleet is narrower than the 30 columns a 74-column
    // terminal would allow.
    let mut clamped = seeded();
    clamped.size = (74, 30);
    clamped.store.remember(SessionInfo {
        id: "ses_long".into(),
        title: Some("An extremely long chat title that needs far more room than the default rail".into()),
        time: SessionTime { updated: 60, idle: Some(60), ..Default::default() },
        ..Default::default()
    });
    assert_eq!(clamped.rail_width(), 74 - SESSION_CONTENT_MIN_WIDTH, "content keeps its minimum");
    assert!(clamped.fleet_rail(), "the rail stays visible at 74 columns");
    // The other way round: a rail whose content is narrower than the clamp does not take the 30
    // columns it could have. Dropping the model subline made this the common case.
    let mut tight = seeded();
    tight.size = (74, 30);
    assert!(tight.rail_width() < 74 - SESSION_CONTENT_MIN_WIDTH, "a narrow rail asks for what it needs, not the maximum: {}", tight.rail_width());
    assert!(tight.rail_width() >= FLEET_RAIL_MIN_WIDTH, "and never below the floor: {}", tight.rail_width());
    assert!(tight.fleet_rail(), "the rail stays visible at 74 columns");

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
            machine("dev_b", "buildbox", vec![remote("ses_r1", "Index the crawl", vec![])]),
        ],
    });

    // Before switching: this machine is the environment we are on, so its snapshot row is not
    // drawn a second time — the rail stays "local group + the peers".
    let groups = a.fleet_groups();
    assert_eq!(groups.iter().map(|g| g.machine.name.as_str()).collect::<Vec<_>>(), vec![LOCAL_MACHINE, "buildbox"]);
    assert!(a.run_command("fleet.focus", None));
    assert_eq!(picker_rows(&a).iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), vec![LOCAL_MACHINE, "buildbox"]);

    // Switch to buildbox through the picker that `fleet.focus` just opened.
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    a.on_key(Stroke::key("j"));
    a.on_key(Stroke::key("return"));
    assert_eq!(a.fleet.env.as_deref(), Some("buildbox"));

    // Now the machine we came from is a peer, listed once, and it is a switch target again.
    let groups = a.fleet_groups();
    assert_eq!(groups.iter().map(|g| g.machine.name.as_str()).collect::<Vec<_>>(), vec!["buildbox", "laptop"]);
    assert_eq!(groups[1].machine.id, "dev_local");
    assert!(a.run_command("fleet.focus", None));
    assert_eq!(picker_rows(&a).iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), vec!["buildbox", "laptop"]);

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
        "machine": { "id": "dev_abc", "name": "buildbox" },
        "sessions": [
            { "id": "ses_root", "title": "Root chat", "parentID": null },
            { "id": "ses_child", "title": "Subagent child", "parentID": "ses_root" },
        ],
    });
    let (_, sessions) = parse_fleet_machine("buildbox", &value).unwrap();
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
    // The fixture's own `ses_test` is a third chat. It arrives unread from `seeded()`, so mark it
    // finished and read here: inactive, which is what keeps "3 chats" and "1 active" apart.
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
    assert!(rows[0].1.contains("3 chats"), "the machine's real total: {rows:?}");
    assert!(rows[0].1.contains("1 active"), "and how many of those the rail lists: {rows:?}");
    assert!(rows[0].1.contains("current"), "{rows:?}");
}


// ---- item 9: per-environment workspace -------------------------------------

/// A two-machine fleet where switching really moves the client: `buildbox` and `build box` each
/// resolve, and the local device is named so a switch *back* has a key to look up.
fn switcher() -> (App, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let mut a = seeded();
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![
            machine("dev_local", "laptop", vec![remote("ses_l1", "Laptop chat", vec![])]),
            machine("dev_b", "buildbox", vec![remote("ses_r1", "Index the crawl", vec![])]),
            machine("dev_c", "build box", vec![remote("ses_r2", "Ship the release", vec![])]),
        ],
    });
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    (a, requested)
}

/// Switch through the picker by the machine's name (the picker's option title).
fn switch_to(a: &mut App, name: &str) {
    a.dialogs.clear();
    a.fleet.focus = true;
    select_env(a, name);
    a.on_key(Stroke::key("return"));
}

#[test]
fn switching_away_and_back_restores_tabs_the_open_chat_scroll_and_drafts() {
    let (mut a, _) = switcher();
    // The local view: two tabs, one in front, scrolled up, with an unsent draft.
    a.set_tabs(&["ses_test", "ses_l1"]);
    a.route = a.session_route("ses_test");
    a.view_mut_of("ses_test").scroll_from_bottom = 42;
    a.put_draft("ses_l1", crate::state::PromptInfo { text: "half a thought".into(), ..Default::default() });

    // Away to buildbox: the focused view is its own, which is empty on a first visit. The local
    // machine's work is untouched and waiting in its own store, and its tabs stay in the one
    // fleet-wide list (M7: entering a machine never swaps the list).
    switch_to(&mut a, "buildbox");
    assert_eq!(a.fleet.env.as_deref(), Some("buildbox"));
    assert!(a.focused_tab_ids().is_empty(), "buildbox has no tab of its own");
    assert_eq!(a.tabs.len(), 2, "laptop's tabs are still listed");
    assert!(a.tabs.iter().all(|t| t.host.key() == Host::local("laptop").key()), "and still addressed to laptop");
    assert!(a.view_of("ses_test").is_none(), "laptop's scroll is not buildbox's");
    assert!(a.draft("ses_l1").is_none(), "nor its draft");
    assert_eq!(a.route, Route::Home, "a first visit has nothing to reopen");
    let laptop = a.store_for(&Host::local("laptop")).expect("laptop keeps its store");
    assert!(laptop.session("ses_test").is_some(), "and its sessions are still loaded");

    // ...and back to this machine: the chat in front reopens, and its scroll and draft are there.
    switch_to(&mut a, "laptop");
    assert_eq!(a.fleet.env.as_deref(), Some("laptop"));
    assert_eq!(a.focused_tab_ids(), vec!["ses_test".to_string(), "ses_l1".to_string()], "the tabs we left open");
    assert_eq!(a.route, a.session_route("ses_test"), "the chat we left in front");
    assert_eq!(a.view_of("ses_test").map(|v| v.scroll_from_bottom), Some(42), "the scroll position");
    assert_eq!(a.draft("ses_l1").map(|d| d.text.as_str()), Some("half a thought"), "the unsent draft");
}

#[test]
fn two_environments_keep_separate_views() {
    let (mut a, _) = switcher();
    a.set_tabs(&["ses_test"]);
    a.route = a.session_route("ses_test");
    a.view_mut_of("ses_test").scroll_from_bottom = 7;
    a.put_draft("ses_test", crate::state::PromptInfo { text: "local draft".into(), ..Default::default() });

    // Buildbox gets its own view, on a session id that exists over there.
    switch_to(&mut a, "buildbox");
    a.adopt_switched_sessions(vec![SessionInfo {
        id: "ses_scrape".into(),
        title: Some("Scrape chat".into()),
        time: SessionTime { updated: 9, idle: Some(9), ..Default::default() },
        ..Default::default()
    }]);
    a.navigate(a.session_route("ses_scrape"));
    a.view_mut_of("ses_scrape").scroll_from_bottom = 300;
    a.put_draft("ses_scrape", crate::state::PromptInfo { text: "remote draft".into(), ..Default::default() });

    // Back home: the local view, not buildbox's. Both machines' tabs share one list.
    switch_to(&mut a, "laptop");
    assert_eq!(a.focused_tab_ids(), vec!["ses_test".to_string()]);
    assert_eq!(a.tabs.len(), 2, "buildbox's tab was not dropped by the move");
    assert_eq!(a.view_of("ses_test").map(|v| v.scroll_from_bottom), Some(7));
    assert!(a.view_of("ses_scrape").is_none(), "buildbox's view state did not follow us here");
    assert_eq!(a.editor.info().text, "local draft", "the local draft is back in the prompt");
    assert!(a.draft("ses_scrape").is_none(), "nor is buildbox's draft here");

    // And buildbox still has its own when we go back.
    switch_to(&mut a, "buildbox");
    assert_eq!(a.view_of("ses_scrape").map(|v| v.scroll_from_bottom), Some(300));
    assert_eq!(a.editor.info().text, "remote draft", "buildbox's own draft is back in its prompt");
    assert_eq!(a.focused_tab_ids(), vec!["ses_scrape".to_string()], "buildbox's own tab list");
}

#[test]
fn a_restored_tab_that_no_longer_exists_on_the_server_is_dropped() {
    let (mut a, _) = switcher();
    // A tab and a draft for a session id that belongs to this machine only.
    a.set_tabs(&["ses_test"]);
    a.route = a.session_route("ses_test");
    a.view_mut_of("ses_test").scroll_from_bottom = 12;

    switch_to(&mut a, "buildbox");
    // The chat in front comes back when we return...
    switch_to(&mut a, "laptop");
    assert_eq!(a.focused_tab_ids(), vec!["ses_test".to_string()], "restored from the store");

    // ...but the server has since dropped that chat, so the restored tab must not stay routable.
    a.fleet.restore_open = Some((a.host.key(), "ses_test".to_string()));
    // The returned tab is laptop's again, and its `adopt_switched_sessions` prunes to *laptop's*
    // store; the list therefore has to describe laptop, not buildbox.
    a.store = crate::store::Store::new("/work/proj");
    a.adopt_switched_sessions(vec![SessionInfo {
        id: "ses_other".into(),
        title: Some("Still here".into()),
        time: SessionTime { updated: 3, ..Default::default() },
        ..Default::default()
    }]);
    assert!(a.tabs.is_empty(), "a tab the server no longer has is dropped: {:?}", a.tabs);
    assert!(a.view_of("ses_test").is_none(), "and so is its view state");
    assert_eq!(a.route, Route::Home, "nothing routes to the vanished id");
}

#[test]
fn the_open_chat_is_only_entered_once_the_server_confirms_it() {
    let (mut a, _) = switcher();
    a.set_tabs(&["ses_test"]);
    a.route = a.session_route("ses_test");

    switch_to(&mut a, "buildbox");
    // The chat disappears from laptop's store while we are away (deleted elsewhere, or a restart
    // with an older page): returning must not route to an id the server does not prove it has.
    a.stores.get_mut(&Host::local("laptop").key()).expect("laptop's store").sessions.clear();
    switch_to(&mut a, "laptop");
    // Home until the session list proves the id exists: a restore must never route blind.
    assert_eq!(a.fleet.restore_open, Some((Host::local("laptop").key(), "ses_test".to_string())), "the chat is parked, not routed");
    assert_eq!(a.route, Route::Home, "still not routed before the list");

    a.adopt_switched_sessions(vec![SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 5, ..Default::default() },
        ..Default::default()
    }]);
    assert_eq!(a.route, a.session_route("ses_test"), "the remembered chat reopens");
    assert!(a.fleet.restore_open.is_none(), "and the request is consumed once");
}

#[test]
fn an_empty_view_is_not_remembered() {
    let (mut a, _) = switcher();
    a.tabs.clear();
    a.route = Route::Home;
    switch_to(&mut a, "buildbox");
    assert!(
        !a.fleet.last_open.contains_key(&Host::local("laptop").key()),
        "a machine visited and left untouched keeps no blank entry: {:?}",
        a.fleet.last_open.keys().collect::<Vec<_>>()
    );
}

#[test]
fn a_draft_typed_but_never_sent_survives_a_switch() {
    let (mut a, _) = switcher();
    a.route = a.session_route("ses_test");
    a.editor.insert("typed but not sent");
    // `navigate` is what normally moves the editor into `drafts`; a switch has to save it too.
    switch_to(&mut a, "buildbox");
    switch_to(&mut a, "laptop");
    a.adopt_switched_sessions(vec![SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 5, ..Default::default() },
        ..Default::default()
    }]);
    assert_eq!(a.route, a.session_route("ses_test"), "the chat reopens");
    assert_eq!(a.editor.info().text, "typed but not sent", "the prompt is back in the editor");
}

// ---- item 10: `fleet_jump` opens the Nth active chat on any machine ---------
// No key reaches it since `alt+N` was removed; `ctrl+tab` cycles instead. The command stays, so
// its numbering keeps a test.

#[test]
fn fleet_jump_opens_the_nth_active_chat_across_machines() {
    let (mut a, _) = switcher();
    // A running local chat, so it stays on the rail after the first jump: jumping to a chat makes
    // it the current session, and a read chat is history on the live rail.
    a.store.active.insert("ses_test".into(), true);
    // The rail numbers chats in draw order: the local chat first, then each machine's.
    let groups = a.fleet_groups();
    let local_chats = groups[0].chats.iter().filter(|c| c.machine.is_none()).count();
    assert_eq!(local_chats, 1, "the fixture's local chat");
    a.run_command("fleet.jump.1", None);
    assert_eq!(a.route, a.session_route("ses_test"), "chat 1 is the local one");

    // Chat 2 is the first remote one: jumping there switches to its machine.
    assert!(a.run_command("fleet.jump.2", None));
    assert_eq!(a.fleet.env.as_deref(), Some("buildbox"), "chat 2 lives on buildbox");
    assert_eq!(a.client.base(), "http://buildbox:4096");
    assert_eq!(a.route, Route::Session(Host::new(Some("dev_b".into()), "buildbox"), "ses_r1".into()), "and the chat is open on its machine");
}

#[test]
fn fleet_jump_past_the_list_is_a_toast_not_a_crash() {
    let (mut a, _) = switcher();
    let chats = a.fleet_groups().iter().map(|g| g.chats.len()).sum::<usize>();
    assert!(!a.run_command("fleet.jump.9", None), "there is no ninth active chat");
    assert_eq!(a.route, Route::Home, "and nothing routes");
    let toast = a.toast.clone().expect("a toast explains the no-op");
    assert!(toast.message.contains('9'), "{:?}", toast.message);
    assert!(chats < 9);
}

#[test]
fn fleet_jump_says_so_when_the_fleet_rail_is_off() {
    let mut a = app();
    a.config = crate::config::Config::from_value(json!({ "tabs": { "mode": "on", "fleet": false } }));
    assert!(!a.run_command("fleet.jump.1", None));
    let toast = a.toast.clone().expect("a toast explains why nothing happened");
    assert!(toast.message.contains("tabs.fleet"), "{:?}", toast.message);
}

#[test]
fn fleet_jump_to_an_unreachable_machine_says_so_and_does_not_switch() {
    let mut a = seeded();
    // No switch hook: the machine cannot be entered from here.
    assert!(a.opts.switch_env.is_none());
    let before = a.client.base().to_string();
    let groups = a.fleet_groups();
    let remote_index = chat_rows(&fleet_rows(&groups))
        .into_iter()
        .position(|i| matches!(fleet_rows(&groups)[i], FleetRow::Chat(g, _) if groups[g].chats[0].machine.is_some()));
    let n = remote_index.expect("a remote chat in the rail") + 1;
    assert!(!a.run_command(&format!("fleet.jump.{n}"), None));
    assert_eq!(a.client.base(), before, "the client did not move");
    assert_eq!(a.fleet.env, None, "and no environment was claimed");
    let toast = a.toast.clone().expect("the failure is named");
    assert!(toast.message.contains("buildbox"), "{:?}", toast.message);
}

#[test]
fn ctrl_tab_cycles_the_rail_and_alt_digits_are_gone() {
    // The arrangement this area exists to document: `ctrl+tab` walks the rail's active chats (every
    // machine), and it is no longer the tab list — cycling open tabs has no keystroke at all, which
    // is the deliberate trade-off. `alt+N` and leader+digit are gone; `ctrl+1…9` / `ctrl+0` still
    // select a tab.
    let kb = Keybinds::new(None, 2000, true);
    assert_eq!(kb.shortcut_all("fleet.next"), "ctrl+tab");
    assert_eq!(kb.shortcut_all("fleet.previous"), "ctrl+shift+tab");
    assert_eq!(kb.shortcut_all("session.tab.next"), "", "the tab cycle gave the key up");
    assert_eq!(kb.shortcut_all("session.tab.previous"), "");
    // The old owner does not answer to it, and the new one does.
    let tab = Stroke { ctrl: true, ..Stroke::key("tab") };
    assert_eq!(kb.match_command("session.tab.next", &[tab.clone()]), crate::keymap::Match::None);
    assert_eq!(kb.match_command("fleet.next", &[tab]), crate::keymap::Match::Full);
    // No `alt+N` definition survives, so the key resolves to nothing at all.
    for n in 1..=9 {
        let id = format!("fleet.jump.{n}");
        assert!(kb.get(&id).is_empty(), "{id} still has a binding");
        assert_eq!(kb.shortcut(&id), "");
        assert_eq!(kb.match_command(&id, &[Stroke { meta: true, ..Stroke::key(&n.to_string()) }]), crate::keymap::Match::None);
        // Leader+digit selects nothing now; the plain ctrl+digit still belongs to the tabs.
        assert!(kb.get(&format!("session.quick_switch.{n}")).is_empty());
        let id = format!("session.tab.select.{n}");
        assert_eq!(kb.shortcut(&id), format!("ctrl+{n}"));
        assert_eq!(kb.shortcut_all(&id), format!("ctrl+{n}"));
        assert_eq!(kb.match_command(&id, &[kb.leader.clone(), Stroke::key(&n.to_string())]), crate::keymap::Match::None);
        assert_eq!(kb.match_command(&id, &[Stroke::ctrl(&n.to_string())]), crate::keymap::Match::Full);
    }
    assert_eq!(kb.shortcut("session.tab.select.10"), "ctrl+0");
    assert_eq!(kb.match_command("session.tab.select.10", &[kb.leader.clone(), Stroke::key("0")]), crate::keymap::Match::None);
    assert_eq!(kb.match_command("session.tab.select.10", &[Stroke::ctrl("0")]), crate::keymap::Match::Full);
}

// ---- `ctrl+tab` cycles the rail's active chats ------------------------------

/// Three live local chats, the first one open. Each reports a running turn (`busy > idle`), so it
/// stays on the active-only rail whichever one the cycle opens.
///
/// The open tabs are deliberately in an order the rail does not use (`[c, b, a]` against the rail's
/// newest-first `a, b, c`): a key that walked `tabs` instead of the rail would land somewhere else,
/// so the cycle tests below cannot pass by following the wrong list.
fn three_local_chats() -> App {
    let mut a = fleet_app();
    a.size = (120, 30);
    for (id, title, updated) in [("ses_a", "First chat", 30), ("ses_b", "Second chat", 20), ("ses_c", "Third chat", 10)] {
        a.store.remember(SessionInfo {
            id: id.into(),
            title: Some(title.into()),
            time: SessionTime { updated, idle: Some(updated), busy: Some(updated + 1), ..Default::default() },
            ..Default::default()
        });
    }
    a.set_tabs(&["ses_c", "ses_b", "ses_a"]);
    a.route = a.session_route("ses_a");
    a
}

fn ctrl_tab() -> Stroke {
    Stroke { ctrl: true, ..Stroke::key("tab") }
}

fn ctrl_shift_tab() -> Stroke {
    Stroke { ctrl: true, shift: true, ..Stroke::key("tab") }
}

#[test]
fn ctrl_tab_walks_the_rail_chats_in_order_and_wraps() {
    let mut a = three_local_chats();
    assert_eq!(chat_rows(&fleet_rows(&a.fleet_groups())).len(), 3);
    // Driven through `on_key`, so the binding itself is what moves, not just `fleet_cycle`.
    for expected in ["ses_b", "ses_c", "ses_a"] {
        a.on_key(ctrl_tab());
        assert_eq!(a.route, a.session_route(expected), "past the last chat comes the first");
    }
}

#[test]
fn ctrl_shift_tab_from_the_first_chat_wraps_to_the_last() {
    let mut a = three_local_chats();
    a.on_key(ctrl_shift_tab());
    assert_eq!(a.route, a.session_route("ses_c"), "behind the first chat is the last");
    a.on_key(ctrl_shift_tab());
    assert_eq!(a.route, a.session_route("ses_b"), "and backwards from there");
}

#[test]
fn ctrl_tab_reaches_a_remote_chat_and_switches_to_its_machine() {
    let (mut a, requested) = switcher();
    // The rail: the local chat first, then buildbox's, then build box's.
    a.route = a.session_route("ses_test");
    a.on_key(ctrl_tab());
    assert_eq!(requested.lock().unwrap().as_slice(), &["dev_b".to_string()][..], "the remote chat went through the switch hook");
    assert_eq!(a.client.base(), "http://buildbox:4096");
    assert_eq!(a.route, Route::Session(Host::new(Some("dev_b".into()), "buildbox"), "ses_r1".into()), "and is open on its machine");
}

#[test]
fn ctrl_tab_to_a_remote_chat_with_no_switch_path_toasts_and_stays() {
    // `seeded` has no switch hook, so the machine cannot be entered from here.
    let mut a = seeded();
    assert!(a.opts.switch_env.is_none());
    a.route = a.session_route("ses_test");
    let before = a.client.base().to_string();
    a.on_key(ctrl_tab());
    assert_eq!(a.route, a.session_route("ses_test"), "the local chat stays open");
    assert_eq!(a.client.base(), before, "the client did not move");
    assert_eq!(a.fleet.env, None, "and no environment was claimed");
    let toast = a.toast.clone().expect("the failure is named");
    assert!(toast.message.contains("buildbox"), "{:?}", toast.message);
}

#[test]
fn ctrl_tab_with_a_single_chat_stays_on_it() {
    let mut a = fleet_app();
    a.size = (120, 30);
    a.store.remember(SessionInfo {
        id: "ses_only".into(),
        title: Some("Only chat".into()),
        time: SessionTime { updated: 10, idle: Some(10), busy: Some(11), ..Default::default() },
        ..Default::default()
    });
    a.route = a.session_route("ses_only");
    a.on_key(ctrl_tab());
    assert_eq!(a.route, a.session_route("ses_only"), "one chat is its own next");
    assert!(a.toast.is_none(), "and that is not an error");
    a.on_key(ctrl_shift_tab());
    assert_eq!(a.route, a.session_route("ses_only"));
    assert!(a.toast.is_none());
}

#[test]
fn ctrl_tab_with_no_active_chats_says_so() {
    // Every chat finished and was read: the live rail is empty, and the key explains itself instead
    // of doing nothing.
    let mut a = three_local_chats();
    for id in ["ses_a", "ses_b", "ses_c"] {
        let mut s = a.store.session(id).cloned().expect("the fixture chat");
        s.time = SessionTime { updated: 10, idle: Some(10), viewed: Some(10), ..Default::default() };
        a.store.remember(s);
    }
    // Nothing is open: the chat you are *in* keeps its row (M6), so an empty rail is a rail with no
    // focused chat.
    a.route = Route::Home;
    a.on_key(ctrl_tab());
    let toast = a.toast.clone().expect("an empty rail is named");
    assert!(toast.message.contains("No active chats"), "{:?}", toast.message);
}

#[test]
fn alt_digit_does_not_reach_any_command_anymore() {
    let mut a = three_local_chats();
    let before = a.route.clone();
    // `alt+1` used to be `fleet.jump.1`. The id survives as a command, but no key resolves to it.
    a.on_key(Stroke { meta: true, ..Stroke::key("1") });
    assert_eq!(a.route, before, "the digit did nothing");
    assert!(a.toast.is_none(), "and said nothing: it is not a command key");
}


#[test]
fn a_turn_that_is_running_after_a_switch_keeps_its_spinner_from_the_persisted_pair() {
    // Arrange: the state an environment switch leaves behind — the store was replaced, so the
    // in-memory active map `session.execution.*` events fill is empty, and only the session list
    // from the new server has arrived. Its `time` pair still says the turn is running.
    let mut a = seeded();
    a.store.active.clear();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 29, busy: Some(29), idle: Some(20), viewed: Some(20), ..Default::default() },
        ..Default::default()
    });
    assert!(!a.store.is_running("ses_test"), "the live map is empty right after a switch");

    // Act: ask the tab for its status, the way the tab strip draws it.
    let st = a.tab_status("ses_test");

    // Assert: the persisted pair alone is enough to keep the spinner, so the tab does not lie
    // about being idle while the turn is still running on the other machine.
    assert!(st.busy, "a running turn stays busy from time.busy > time.idle with an empty active map");
}

#[test]
fn a_finished_turn_is_not_busy_from_the_persisted_pair_after_a_switch() {
    // Arrange: the mirror case. Same empty active map, but the turn has finished — `idle` is newer
    // than `busy` — so the spinner must not stick.
    let mut a = seeded();
    a.store.active.clear();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 30, busy: Some(20), idle: Some(30), viewed: Some(30), ..Default::default() },
        ..Default::default()
    });

    // Act
    let st = a.tab_status("ses_test");

    // Assert: finished, so no spinner — the same pair, read the other way round.
    assert!(!st.busy, "a finished turn is not busy just because a tab is open");
}

// ---- clicking a rail row (phase D: a remote row is clickable too) --------------------------

/// A frame's rail text, clipped to the rail's own columns: the screen right of it is the
/// transcript, whose words must not be mistaken for rail rows.
fn rail_lines(a: &mut App) -> Vec<String> {
    let w = a.rail_width() as usize;
    render(a, 120, 30).iter().map(|l| l.chars().take(w).collect()).collect()
}

/// The rail rows the mouse can act on, as `(y, position in selectable_rows)` — the position
/// derived from the row the target names, which is the key `fleet_switch` reads.
fn rail_hits(a: &App) -> Vec<(u16, usize)> {
    let groups = a.fleet_groups();
    let rows = a.fleet_rows_for(&groups);
    let selectable = selectable_rows(&rows);
    a.fleet_hits
        .iter()
        .map(|(r, row, _)| (r.y, selectable.iter().position(|&x| x == *row).unwrap_or_else(|| panic!("target row {row} is not selectable: {rows:?}"))))
        .collect()
}

/// The stale frame's own number for the target drawn on row `y`: its position in the
/// `selectable_rows` of the frame that registered it, captured before a poll can replace them.
fn hit_pos(a: &App, y: u16) -> usize {
    let groups = a.fleet_groups();
    let rows = fleet_rows(&groups);
    let selectable = selectable_rows(&rows);
    let (_, row, _) = a.fleet_hits.iter().find(|(r, _, _)| r.y == y).unwrap_or_else(|| panic!("no target on row {y}: {:?}", a.fleet_hits));
    selectable.iter().position(|&x| x == *row).expect("a target names a selectable row")
}

/// The y of the rail row drawing `needle`.
fn rail_row(a: &mut App, needle: &str) -> u16 {
    let lines = rail_lines(a);
    lines
        .iter()
        .position(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no rail row draws {needle:?}:\n{}", lines.join("\n"))) as u16
}

/// The y of the first rail row drawing `needle` *and* nothing in `not`, so a title that also
/// appears in the transcript (an environment's name, say) is never mistaken for a rail row.
fn rail_row_where(a: &mut App, needle: &str, not: &str) -> u16 {
    let lines = rail_lines(a);
    lines
        .iter()
        .position(|l| l.contains(needle) && !l.contains(not))
        .unwrap_or_else(|| panic!("no rail row draws {needle:?}:\n{}", lines.join("\n"))) as u16
}

/// A left press then release at the rail's left margin on row `y` — what a real click sends.
fn click_rail(a: &mut App, y: u16) {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    a.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: 1, row: y, modifiers: KeyModifiers::NONE });
    a.on_mouse(MouseEvent { kind: MouseEventKind::Up(MouseButton::Left), column: 1, row: y, modifiers: KeyModifiers::NONE });
}

/// Everything a left click on the rail could change, as a comparable snapshot: so "opened
/// nothing" is proved against the state the click found, rather than against an assumed blank one.
type ClickEffects = (Route, String, Option<String>, Option<String>, Option<(crate::api::HostKey, String)>, usize, Option<String>);

fn click_effects(a: &App) -> ClickEffects {
    (a.route.clone(), a.client.base().to_string(), a.fleet.env.clone(), a.fleet.env_id.clone(), a.fleet.restore_open.clone(), a.dialogs.len(), a.toast.as_ref().map(|t| t.message.clone()))
}

#[test]
fn clicking_a_remote_rail_chat_switches_to_its_machine_and_opens_it() {
    // The Phase D bug: a remote row answered no click at all, so the only way to read it was to
    // switch the environment first and find it again. A click must do what `enter` does.
    let mut a = seeded();
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    let y = rail_row(&mut a, "Index the crawl");
    let before = click_effects(&a);

    click_rail(&mut a, y);

    // One action, exactly like `enter` on that row: the environment moves and the chat is opened.
    assert_eq!(a.client.base(), "http://buildbox:4096");
    assert_eq!(a.opts.url, "http://buildbox:4096");
    assert_eq!(a.opts.password.as_deref(), Some("secret"), "the endpoint the hook resolved is the one used");
    assert_eq!(a.fleet.env.as_deref(), Some("buildbox"), "the rail now names the machine clicked");
    assert_eq!(a.fleet.env_id.as_deref(), Some("dev_b"));
    assert_eq!(requested.lock().unwrap().as_slice(), &["dev_b".to_string()][..], "asked its own machine to switch, once");
    assert_eq!(a.route, Route::Session(Host::new(Some("dev_b".into()), "buildbox"), "ses_r1".into()), "the clicked chat is open on its machine");
    assert!(a.dialogs.is_empty(), "switching is not the read-only fallback");
    assert!(a.toast.is_none(), "and nothing failed");
    assert_ne!(click_effects(&a), before, "the click is what changed all of it");
}

#[test]
fn clicking_a_remote_rail_chat_never_routes_to_the_foreign_session_id() {
    // The rule the spec is emphatic about: a remote id belongs to another server. Opening it
    // locally would draw the wrong session, or nothing — so the switch path is the only one.
    let mut a = seeded();
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    let y = rail_row(&mut a, "Ship the release");

    click_rail(&mut a, y);

    // The chat is open, but only **as that machine's**: the route carries `build box`, and the
    // focused store is build box's, so nothing was read out of the machine we left.
    match &a.route {
        Route::Session(host, id) => {
            assert_eq!(id, "ses_r2", "the chat that owns the row");
            assert_eq!(host.id.as_deref(), Some("dev_c"), "addressed on the machine that owns it");
        }
        other => panic!("expected the chat open on build box, got {other:?}"),
    }
    assert_eq!(a.fleet.env_id.as_deref(), Some("dev_c"), "on the machine that owns it");
}

#[test]
fn clicking_a_remote_rail_chat_without_a_switch_hook_says_why() {
    // A build with no `rally connect` wiring cannot carry us there. The click must not fail
    // silently (a dead row again, from the user's side) and must not fall back to the foreign id.
    let mut a = seeded();
    let y = rail_row(&mut a, "Index the crawl");

    click_rail(&mut a, y);

    assert_eq!(a.route, Route::Home, "no local session route");
    assert_eq!(a.fleet.restore_open, None, "nothing was entered");
    let toast = a.toast.as_ref().expect("a click that cannot switch says why");
    assert!(toast.message.contains("buildbox") && toast.message.contains("cannot be reached"), "{}", toast.message);
}

#[test]
fn clicking_a_local_rail_chat_still_opens_it() {
    // No regression: a local row keeps its old path, a session route — and never asks to switch
    // environments, even though the rail now has a click target for every chat.
    let mut a = seeded();
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    let y = rail_row(&mut a, "Fix parser bug");

    click_rail(&mut a, y);

    assert_eq!(a.route, a.session_route("ses_test"), "a local row behaves exactly as before");
    assert_eq!(a.fleet.env_id, None, "and stays in the environment it was in");
    assert!(requested.lock().unwrap().is_empty(), "no environment switch for one of our own chats");
    assert!(a.toast.is_none());
}

#[test]
fn clicking_the_blank_gap_between_chats_and_environments_opens_nothing() {
    let mut a = seeded();
    let lines = rail_lines(&mut a);
    let w = a.rail_width() as usize;
    let rail: Vec<String> = lines.iter().map(|l| l.chars().take(w).collect()).collect();
    // The environments block is pinned to the bottom, so there is blank rail between the
    // last chat and its heading; a click in that gap opens nothing.
    let env_heading = rail.iter().position(|l| l.contains("environments")).expect("environments heading");
    let gap = (1..env_heading).rev().find(|&y| rail[y].trim().is_empty()).expect("a blank gap row");
    assert!(env_heading > gap + 1 || gap > 2, "the gap is real blank space:\n{}", rail.join("\n"));
    let before = click_effects(&a);
    click_rail(&mut a, gap as u16);
    assert_eq!(click_effects(&a), before, "a click in the blank gap opens nothing");
}

#[test]
fn clicking_an_environment_or_heading_row_opens_nothing() {
    // The other machine is a place, not a chat: a click on its row must not silently switch the
    // environment (that stays the picker's and `enter`'s job), and a heading is not a row at all.
    let mut a = seeded();
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    let lines = rail_lines(&mut a);
    let hit_rows: Vec<u16> = rail_hits(&a).into_iter().map(|(y, _)| y).collect();

    // Both headings and every environment row, which the rail draws but a click must ignore.
    // Matched with the transcript's text excluded: Home names `buildbox` there too.
    let mut targets: Vec<(&str, u16)> = vec![
        ("environments", rail_row_where(&mut a, "environments", "Read-only")),
        ("chats", rail_row_where(&mut a, "chats", "Read-only")),
        ("buildbox", rail_row_where(&mut a, "▾ buildbox", "Read-only")),
        ("build box", rail_row_where(&mut a, "▾ build box", "Read-only")),
    ];
    // The spend subline under a chat is context for it, never a row of its own.
    targets.push(("the spend line", lines.iter().position(|l| l.contains("$0.12")).expect("the spend subline") as u16));

    for (label, y) in targets {
        assert!(!hit_rows.contains(&y), "the {label} row must not be a click target: {hit_rows:?}");
        let before = click_effects(&a);
        click_rail(&mut a, y);
        assert_eq!(click_effects(&a), before, "a click on the {label} row opened or switched something");
    }
    // The chat is still reachable — one click on it — but only from its own row, not by way of a
    // click landing on the machine header above it.
    let child = rail_row_where(&mut a, "Index the crawl", "Read-only");
    let before = click_effects(&a);
    click_rail(&mut a, child);
    assert_ne!(click_effects(&a), before, "the chat row itself is still a target");
}

#[test]
fn one_click_target_per_chat_row_and_no_others() {
    // Targets are exactly the chat rows, or none of the guarantees above hold together.
    // (Adding a non-target row elsewhere on the rail cannot silently make the count agree.)
    let mut a = seeded();
    let _ = rail_lines(&mut a);
    let groups = a.fleet_groups();
    let rows = a.fleet_rows_for(&groups);
    let selectable = selectable_rows(&rows);
    let chats: Vec<usize> = chat_rows(&rows);
    let hits = rail_hits(&a);
    assert_eq!(hits.len(), chats.len(), "one target per chat row: {hits:?}");
    for &(_, n) in &hits {
        assert!(
            chats.contains(&selectable[n]),
            "target {n} names {:?}, which is not a chat",
            rows[selectable[n]]
        );
    }
}

#[test]
fn a_stale_click_index_after_a_fleet_poll_opens_nothing() {
    // A frame drew the rail, then a fleet poll replaced it before the user released the button.
    // The press must not open *some* chat: neither the last row (the old clamping) nor whichever
    // chat now happens to sit at the stale position (the old bug — `fleet.selected = n` while
    // `row = selectable[n]` named a different row).
    let mut a = seeded();
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(None, &requested));
    // The frame: a target on a remote chat, near the end of the rail.
    let y = rail_row(&mut a, "Ship the release");
    let stale = hit_pos(&a, y);

    // A poll lands: both remote machines go away, so the rows they carried — including the
    // one clicked — are gone, and the stale position is past the end of the shorter rail.
    a.fleet.snapshot = Some(FleetSnapshot { local_id: Some("dev_local".into()), machines: vec![] });
    let after = selectable_rows(&fleet_rows(&a.fleet_groups()));
    assert!(stale >= after.len(), "the stale position is past the end of the shorter rail: {stale} of {}", after.len());

    let before = click_effects(&a);
    click_rail(&mut a, y);

    assert_eq!(click_effects(&a), before, "a stale target opens nothing");
    assert!(requested.lock().unwrap().is_empty(), "and switches no environment");
}

/// The fixture with more than one chat under a remote machine, so a poll can drop one and shift
/// the rows the rail draws *below* it (as well as the selectable positions).
fn seeded_two_remote_chats() -> App {
    let mut a = seeded();
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![
            machine("dev_b", "buildbox", vec![remote("ses_r1", "Index the crawl", vec![]), remote("ses_r3", "Sweep the index", vec![])]),
            machine("dev_c", "build box", vec![remote("ses_r2", "Ship the release", vec![])]),
        ],
    });
    a
}

#[test]
fn a_stale_click_index_that_now_names_a_different_row_opens_nothing() {
    // The subtler half of the stale-target bug. The rail shrank, but the position the click names
    // still exists and now holds a different row — the chat *below* the one clicked slid up into
    // it. Opening whatever sits there is the wrong-row bug (and it was silent: the old code set
    // `fleet.selected = n` while acting on a row derived separately). The click is a no-op instead.
    let mut a = seeded_two_remote_chats();
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(None, &requested));
    let y = rail_row(&mut a, "Index the crawl");
    let stale = hit_pos(&a, y);
    let clicked = id_of(&a, "Index the crawl");

    // The next poll reports the clicked chat finished and read: it leaves the rail, and the chat
    // under it (`Sweep the index`) moves into the position the click names.
    let mut buildbox = machine("dev_b", "buildbox", vec![remote("ses_r1", "Index the crawl", vec![]), remote("ses_r3", "Sweep the index", vec![])]);
    buildbox.1[0].session.time = SessionTime { updated: 2, idle: Some(2), viewed: Some(2), ..Default::default() };
    let build = machine("dev_c", "build box", vec![remote("ses_r2", "Ship the release", vec![])]);
    a.fleet.snapshot = Some(FleetSnapshot { local_id: Some("dev_local".into()), machines: vec![buildbox, build] });

    let groups = a.fleet_groups();
    let rows = fleet_rows(&groups);
    let selectable = selectable_rows(&rows);
    let now = selectable.get(stale).copied().expect("the stale position still exists");
    let FleetRow::Chat(g, c) = rows[now] else { panic!("the fixture needs a chat at the stale position: {:?}", rows[now]) };
    assert_eq!(groups[g].chats[c].id, "ses_r3", "the stale position now names the chat below the one clicked");
    assert_ne!(groups[g].chats[c].id, clicked);

    let before = click_effects(&a);
    let cursor_before = a.fleet.selected;
    click_rail(&mut a, y);
    assert_eq!(click_effects(&a), before, "an ambiguous stale target opens nothing");
    assert!(requested.lock().unwrap().is_empty(), "and switches no environment");
    assert_eq!(a.fleet.selected, cursor_before, "nor does the cursor move to the neighbour, which would prime `enter` on it");
}

#[test]
fn a_click_on_a_rail_row_names_the_chat_drawn_on_it() {
    // The off-by-one guard. Every hit carries a position in `selectable_rows`; if the draw pass and
    // that index ever disagreed, a click would act on the neighbouring chat. Check the mapping for
    // every target, then click several rows (headings and meta lines above them) and confirm the
    // chat that was drawn there is the one chosen.
    let mut a = seeded();
    let lines = rail_lines(&mut a);
    let groups = a.fleet_groups();
    let rows = a.fleet_rows_for(&groups);
    let selectable = selectable_rows(&rows);
    let hits = rail_hits(&a);
    assert!(!hits.is_empty(), "chat rows are drawn");
    for &(y, n) in &hits {
        let expected = match rows[selectable[n]] {
            FleetRow::Chat(g, c) => groups[g].chats[c].title.clone(),
            other => panic!("target {n} names {other:?}, which is not a chat"),
        };
        assert!(
            lines[y as usize].contains(expected.as_str()),
            "hit {n} names {expected:?} but row {y} draws {:?}:\n{}",
            lines[y as usize],
            lines.join("\n")
        );
    }

    // And the click itself, on each chat in turn, with the headings above them: the target
    // registered on the drawn row names that row's chat, and clicking it acts on that chat. A local
    // row opens on this machine; a remote one opens on *its* machine (M4), so its proof is the
    // route's chat and the host it is addressed on.
    for (title, local) in [("Fix parser bug", Some("ses_test")), ("Index the crawl", None), ("Ship the release", None)] {
        let mut a = seeded();
        let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        a.opts.switch_env = Some(switch_hook(None, &requested));
        let expected = id_of(&a, title);
        let y = rail_row(&mut a, title);
        // Which row did the draw pass register on the line that draws `title`, and which chat does
        // that position in `selectable_rows` name? If the two ever drifted, this is the neighbour.
        let n = hit_pos(&a, y);
        let groups = a.fleet_groups();
        let rows = a.fleet_rows_for(&groups);
        let named = match rows[selectable_rows(&rows)[n]] {
            FleetRow::Chat(g, c) => groups[g].chats[c].title.clone(),
            other => panic!("the row at y={y} registered {other:?}, which is not a chat"),
        };
        assert_eq!(named, title, "the target on the row drawing {title:?} names that chat, not its neighbour");

        click_rail(&mut a, y);

        match local {
            Some(id) => assert_eq!(a.route, a.session_route(id), "{title} opened the old way"),
            None => assert!(
                matches!(&a.route, Route::Session(host, id) if id == &expected && !host.is_local()),
                "{title} opened on its own machine, got {:?}",
                a.route
            ),
        }
    }
}

/// The session id of the rail chat titled `title`.
fn id_of(a: &App, title: &str) -> String {
    a.fleet_groups()
        .iter()
        .flat_map(|g| g.chats.iter())
        .find(|c| c.title == title)
        .unwrap_or_else(|| panic!("no rail chat titled {title}"))
        .id
        .clone()
}

// ---- remote factory floor (F4 data half) -------------------------------------------------------

use super::fleet::{
    RemoteFactoryRow, RemoteFactoryStatus, combine_remote_factory, factory_failure, parse_factory_machine, redact_factory_text,
};

/// A factory snapshot reply as a peer's `/api/rally/factory/snapshot` answers it.
fn factory_reply(slug: &str, claim_path: &str) -> serde_json::Value {
    json!({
        "tasks": [{
            "key": format!("subagent-task:ses_root:{slug}"),
            "root": "ses_root",
            "slug": slug,
            "directory": format!("/w/{slug}"),
            "branch": format!("feat/{slug}"),
            "created": 1_700_000_000_000i64,
            "createdBy": "ses_root"
        }],
        "claims": [{
            "key": format!("subagent-claim:ses_root:{claim_path}"),
            "root": "ses_root",
            "path": claim_path,
            "owner": "builder",
            "sessionID": "ses_child",
            "expires": 1_800_000_000_000u64
        }]
    })
}

#[test]
fn remote_factory_combines_local_and_online_machines_with_provenance() {
    let fleet = FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![
            machine("dev_b", "buildbox", vec![]),
            failed("dev_x", "offline box", "offline"),
            machine("dev_c", "build box", vec![]),
        ],
    };
    let local = factory_reply("local-task", "/w/local-task/src");
    let mut replies = HashMap::new();
    replies.insert("dev_b".into(), factory_reply("scrape-task", "/w/scrape-task/src"));
    replies.insert("dev_c".into(), json!({ "tasks": [], "claims": [] }));

    let combined = combine_remote_factory(&fleet, Some(&local), &replies);
    assert_eq!(combined.machines.len(), 4, "local + three fleet machines (including the offline one)");
    assert_eq!(combined.machines[0].machine.name, LOCAL_MACHINE);
    assert_eq!(combined.machines[0].status, RemoteFactoryStatus::Ok);
    assert_eq!(combined.machines[1].machine.name, "buildbox");
    assert_eq!(combined.machines[2].machine.name, "offline box");
    assert_eq!(combined.machines[2].status, RemoteFactoryStatus::Offline);
    assert!(combined.machines[2].tasks.is_empty(), "an offline machine has no rows");
    assert_eq!(combined.machines[3].machine.name, "build box");
    assert_eq!(combined.machines[3].status, RemoteFactoryStatus::Ok);

    let tasks = combined.tasks();
    assert_eq!(tasks.len(), 2, "one task from local, one from buildbox");
    assert_eq!(tasks[0].machine(), LOCAL_MACHINE);
    assert_eq!(tasks[1].machine(), "buildbox");
    let claims = combined.claims();
    assert_eq!(claims.len(), 2);
    assert_eq!(claims[0].machine(), LOCAL_MACHINE);
    assert_eq!(claims[1].machine(), "buildbox");
    let RemoteFactoryRow::Task { task, .. } = &tasks[1] else { panic!("a task row") };
    assert_eq!(task.slug, "scrape-task");
    assert_eq!(task.branch, "feat/scrape-task");
    assert_eq!(combined.problems().len(), 1, "only the offline machine is a problem");
}

#[test]
fn a_missing_reply_is_offline_not_an_empty_machine() {
    let fleet = FleetSnapshot {
        local_id: None,
        machines: vec![machine("dev_b", "buildbox", vec![])],
    };
    // No reply for `dev_b` — the read timed out. That must read as offline, not as a machine with
    // no tasks and no explanation.
    let combined = combine_remote_factory(&fleet, Some(&json!({ "tasks": [], "claims": [] })), &HashMap::new());
    assert_eq!(combined.machines.len(), 2);
    assert_eq!(combined.machines[1].status, RemoteFactoryStatus::Offline);
    assert_eq!(combined.machines[1].status.label(), "offline");
    assert!(combined.tasks().is_empty());
    assert_eq!(combined.problems().len(), 1);
}

#[test]
fn a_404_or_501_reply_is_too_old_for_that_machine() {
    let too_old = |status: u16| {
        let e = crate::api::ApiError { status, tag: "ServiceUnavailable".into(), message: "no route".into(), body: json!({}) };
        factory_failure(&anyhow::Error::from(e))
    };
    assert_eq!(too_old(404), RemoteFactoryStatus::TooOld);
    assert_eq!(too_old(501), RemoteFactoryStatus::TooOld);
    assert_eq!(too_old(500).label(), "failed", "a 500 is not 'too old'");
    // The view-facing message is explicit, so a later phase can render it without re-deriving.
    assert!(too_old(404).message().contains("too old"));
}

#[test]
fn transport_and_timeout_failures_are_offline_not_empty() {
    let offline = |text: &str| factory_failure(&anyhow::anyhow!("{text}"));
    for text in ["offline", "request timed out", "connection refused", "peer unreachable"] {
        assert_eq!(offline(text), RemoteFactoryStatus::Offline, "{text}");
    }
    assert!(matches!(offline("database is locked"), RemoteFactoryStatus::Failed(_)));
}

#[test]
fn remote_factory_rows_are_redacted_defensively() {
    let fleet = FleetSnapshot { local_id: None, machines: vec![] };
    let reply = json!({
        "tasks": [{
            "key": "subagent-task:ses_root:authToken-abc",
            "root": "ses_root",
            "slug": "feature",
            "directory": "/w/private_key/path",
            "branch": "feat/apiKEY-nope",
            "created": 0,
            "createdBy": "ses_root"
        }],
        "claims": [{
            "key": "subagent-claim:ses_root:turn-offer-material",
            "root": "ses_root",
            "path": "/w/secret/path",
            "owner": "bearer-token",
            "sessionID": "ses_child",
            "expires": 9999
        }]
    });
    let combined = combine_remote_factory(&fleet, Some(&reply), &HashMap::new());
    let tasks = combined.tasks();
    let claims = combined.claims();
    let RemoteFactoryRow::Task { task, .. } = &tasks[0] else { panic!("a task row") };
    let RemoteFactoryRow::Claim { claim, .. } = &claims[0] else { panic!("a claim row") };
    assert_eq!(task.key, "[redacted]");
    assert_eq!(task.directory, "[redacted]");
    assert_eq!(task.branch, "[redacted]");
    assert_eq!(task.slug, "feature", "an ordinary slug is not a secret");
    assert_eq!(claim.path, "[redacted]");
    assert_eq!(claim.owner, "[redacted]");
    assert_eq!(claim.session_id, "ses_child", "an ordinary session id is not a secret");
    // No field anywhere in the combined result carries the secret text.
    let rendered = format!("{combined:?}");
    for secret in ["authToken-abc", "private_key/path", "apiKEY-nope", "turn-offer-material", "bearer-token"] {
        assert!(!rendered.contains(secret), "a secret leaked into the result: {secret}");
    }
    assert_eq!(redact_factory_text("plain/path"), "plain/path");
}

#[test]
fn a_malformed_factory_reply_is_a_failed_machine_not_an_empty_one() {
    let reply = json!({ "tasks": "not an array" });
    let m = parse_factory_machine(machine("dev_b", "buildbox", vec![]).0, &reply);
    assert!(matches!(m.status, RemoteFactoryStatus::Failed(_)));
    assert_eq!(m.status.label(), "failed");
    assert!(m.tasks.is_empty() && m.claims.is_empty());
}

#[test]
fn the_fleet_gather_uses_the_switch_hook_without_moving_the_app_client() {
    let mut a = seeded();
    let requested = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    // A closed loopback port: the read fails fast and deterministically, without DNS or a live peer.
    let sink = requested.clone();
    a.opts.switch_env = Some(SwitchHook::new(move |m: &RemoteMachine| {
        sink.lock().unwrap().push(m.id.clone());
        Ok(Some(crate::api::Endpoint { url: "http://127.0.0.1:1".into(), password: None }))
    }));
    let before = a.client.base();
    // reqwest needs a Tokio reactor: the real gather is spawned by `App::spawn` on the UI runtime.
    let runtime = tokio::runtime::Runtime::new().expect("a test runtime");
    let gathered = runtime.block_on(a.gather_remote_factory()).expect("a gather");
    assert_eq!(a.client.base(), before, "a read never switches the app's environment");
    assert_eq!(a.fleet.env, None, "a read never records an environment switch");
    // Local + both online machines from `snapshot()`; no endpoint was resolved for the local
    // machine's duplicate relay id, and the switch hook was used once per distinct machine.
    let ids = requested.lock().unwrap().clone();
    assert!(ids.contains(&"dev_b".to_string()) && ids.contains(&"dev_c".to_string()), "{ids:?}");
    assert_eq!(gathered.machines.len(), 3, "this machine plus the two online peers: {gathered:?}");
    // The two peers' loopback endpoints have no real server in the test, so they are offline rows,
    // not empty floors — and the whole gather still resolved.
    assert_eq!(gathered.machines[0].machine.name, LOCAL_MACHINE);
    assert!(gathered.machines.iter().skip(1).all(|m| m.status == RemoteFactoryStatus::Offline), "{gathered:?}");
}

#[test]
fn a_gather_without_a_switch_hook_reports_a_single_error() {
    let mut a = app();
    a.opts.switch_env = None;
    let result = futures::executor::block_on(a.gather_remote_factory());
    assert!(result.is_err(), "no proxy seam: report it rather than fabricate a floor");
}

// ---- remote factory floor: view half (F4) ----------------------------------------------------
//
// The floor renders `RemoteFactorySnapshot` rows read-only, with the device name as provenance and
// a visible reason for a peer that could not be read. Tests call the pure `lines_with_remote` with
// a fixture snapshot: no relay, no Tokio reactor, no terminal needed.

use crate::api::types::{FactoryClaim, FactoryTask};

/// One remote machine's task with a device name as provenance.
fn floor_snapshot() -> super::fleet::RemoteFactorySnapshot {
    use super::fleet::{RemoteFactoryMachine, RemoteFactorySnapshot, RemoteFactoryStatus};

    let local = RemoteFactoryMachine {
        machine: RemoteMachine { id: String::new(), name: LOCAL_MACHINE.into(), online: true, error: None },
        status: RemoteFactoryStatus::Ok,
        tasks: vec![FactoryTask {
            slug: "local-task".into(),
            directory: "/w/local-task".into(),
            branch: "feat/local-task".into(),
            ..Default::default()
        }],
        claims: vec![],
    };
    let remote = RemoteFactoryMachine {
        machine: RemoteMachine { id: "dev_b".into(), name: "buildbox".into(), online: true, error: None },
        status: RemoteFactoryStatus::Ok,
        tasks: vec![FactoryTask {
            slug: "scrape-task".into(),
            directory: "/w/scrape-task".into(),
            branch: "feat/scrape-task".into(),
            ..Default::default()
        }],
        claims: vec![FactoryClaim {
            path: "/w/scrape-task/src/lib.rs".into(),
            owner: "builder".into(),
            session_id: "ses_child".into(),
            ..Default::default()
        }],
    };
    RemoteFactorySnapshot { machines: vec![local, remote] }
}

/// Render the floor body with a fixture snapshot at a readable width.
fn floor_lines(remote: Option<&super::fleet::RemoteFactorySnapshot>) -> Vec<String> {
    let t = crate::theme::Theme::default();
    let factory = crate::app::factory::Factory::default();
    crate::ui::factory_view::lines_with_remote(&factory, remote, 10_000, "ctrl+space", 120, &t)
        .iter()
        .map(|l| l.text())
        .collect()
}

/// Render with a local task on the floor (from `factory.snapshot`) plus the remote machines.
fn floor_lines_with_local(remote: Option<&super::fleet::RemoteFactorySnapshot>) -> Vec<String> {
    use crate::app::factory::{Snapshot, Task};
    let t = crate::theme::Theme::default();
    let mut factory = crate::app::factory::Factory::default();
    factory.snapshot = Snapshot {
        tasks: vec![Task {
            root: "root".into(),
            directory: "/w/local-task".into(),
            slug: "local-task".into(),
            objective: String::new(),
            machine: "local".into(),
            branch: "feat/local-task".into(),
            claims: vec![],
            diffstat: String::new(),
            attention: String::new(),
            lead: None,
            agents: vec![],
            team_tasks: vec![],
            receipts: vec![],
        }],
    };
    crate::ui::factory_view::lines_with_remote(&factory, remote, 10_000, "ctrl+space", 120, &t)
        .iter()
        .map(|l| l.text())
        .collect()
}

#[test]
fn remote_rows_render_the_device_name_as_provenance() {
    let snapshot = floor_snapshot();
    let lines = floor_lines(Some(&snapshot));
    let joined = lines.join("\n");
    assert!(joined.contains("buildbox"), "device name must be on the floor: {joined}");
    assert!(joined.contains("scrape-task"), "remote task row must be rendered: {joined}");
    assert!(joined.contains("claim /w/scrape-task/src/lib.rs — builder (buildbox)"), "claim provenance: {joined}");
    // The whole remote block is marked read-only; no action is offered on it.
    assert!(joined.contains("read-only"), "remote rows must be marked read-only: {joined}");
}

#[test]
fn an_offline_machine_shows_why_it_is_not_empty() {
    use super::fleet::{RemoteFactoryMachine, RemoteFactorySnapshot, RemoteFactoryStatus};

    let empty = RemoteFactoryMachine {
        machine: RemoteMachine { id: "dev_e".into(), name: "empty box".into(), online: true, error: None },
        status: RemoteFactoryStatus::Ok,
        tasks: vec![],
        claims: vec![],
    };
    let offline = RemoteFactoryMachine {
        machine: RemoteMachine { id: "dev_o".into(), name: "offline box".into(), online: false, error: Some("offline".into()) },
        status: RemoteFactoryStatus::Offline,
        tasks: vec![],
        claims: vec![],
    };
    let snapshot = RemoteFactorySnapshot { machines: vec![empty, offline] };
    let lines = floor_lines(Some(&snapshot));
    let joined = lines.join("\n");
    assert!(joined.contains("empty box"), "an answering empty machine stays visible: {joined}");
    assert!(joined.contains("no active tasks"), "an empty floor is not an error: {joined}");
    assert!(joined.contains("offline"), "a failed read must say why: {joined}");
    assert!(joined.contains("[offline]"), "the machine's online state is shown: {joined}");
    // The reason is a distinct line so an unreadable peer is never mistaken for an empty one.
    assert!(joined.contains("! offline"), "the problem message must be visible: {joined}");
}

#[test]
fn a_too_old_machine_renders_the_upgrade_hint() {
    use super::fleet::{RemoteFactoryMachine, RemoteFactorySnapshot, RemoteFactoryStatus};

    let snapshot = RemoteFactorySnapshot {
        machines: vec![RemoteFactoryMachine {
            machine: RemoteMachine { id: "dev_old".into(), name: "old box".into(), online: true, error: None },
            status: RemoteFactoryStatus::TooOld,
            tasks: vec![],
            claims: vec![],
        }],
    };
    let joined = floor_lines(Some(&snapshot)).join("\n");
    assert!(joined.contains("too old"), "the status must be visible: {joined}");
    assert!(joined.contains("upgrade rally there"), "the view-facing message must be rendered: {joined}");
}

#[test]
fn local_rows_still_render_as_local() {
    let snapshot = floor_snapshot();
    let lines = floor_lines_with_local(Some(&snapshot));
    let joined = lines.join("\n");
    assert!(joined.contains("local-task"), "the local task is still rendered: {joined}");
    // The local provenance is the literal `local`, from the landed factory model, not a device name.
    let local_line = lines.iter().find(|l| l.contains("local-task")).expect("a local row line");
    assert!(local_line.contains("local"), "local provenance must say local: {local_line}");
    assert!(!local_line.contains("buildbox"), "a local row must not wear a remote device name: {local_line}");
    // A remote row still carries its device name on the same floor.
    let remote_line = lines.iter().find(|l| l.contains("scrape-task")).expect("a remote row line");
    assert!(remote_line.contains("buildbox"), "a remote row names its machine: {remote_line}");
}

#[test]
fn a_redacted_marker_never_leaks_its_original_text_into_the_floor() {
    use super::fleet::{RemoteFactoryMachine, RemoteFactorySnapshot, RemoteFactoryStatus};

    let secret = "authToken=sk-live-abcdef";
    let snapshot = RemoteFactorySnapshot {
        machines: vec![RemoteFactoryMachine {
            machine: RemoteMachine { id: "dev_s".into(), name: "secret box".into(), online: true, error: None },
            status: RemoteFactoryStatus::Ok,
            tasks: vec![FactoryTask {
                slug: secret.into(),
                directory: "/w/task".into(),
                branch: "feat/task".into(),
                ..Default::default()
            }],
            claims: vec![],
        }],
    };
    // The landed data path redacts before the view; the view also passes every string through
    // the factory redactor. Render both the already-redacted shape and a raw one to assert that
    // neither leaks the original marker text.
    let joined = floor_lines(Some(&snapshot)).join("\n");
    assert!(!joined.contains(secret), "the secret must not reach the buffer: {joined}");
    assert!(!joined.contains("sk-live-abcdef"), "the secret value must not reach the buffer: {joined}");
    assert!(joined.contains("<redacted>") || joined.contains("[redacted]") || joined.contains("…"), "redaction must be visible: {joined}");
}

// ---- F1: the rail remembers what it has drawn ---------------------------------

/// A fleet whose source answers with `sessions` — one machine, `buildbox`. Every poll in these tests
/// goes through the real `fleet_refresh` path: the hook is the seam the binary fills in with the
/// relay, so replacing it is the same call the TUI makes with a live machine.
fn polling_app() -> App {
    let mut a = seeded();
    a.fleet.snapshot = None;
    a.fleet.rail_memory.clear();
    // The fixture's own session is unread and would ride the rail; these tests are about the machine
    // under test, so this machine starts with no chats at all.
    a.store.remove_session("ses_test");
    a.tabs.clear();
    a
}

fn answer_with(a: &mut App, sessions: Vec<RemoteSession>) {
    let snapshot = FleetSnapshot { local_id: Some("dev_local".into()), machines: vec![machine("dev_b", "buildbox", sessions)] };
    // The outer `move` is required: `FleetSource::new` needs a `'static` closure, and without it the
    // closure would only borrow `snapshot`, which dies when this function returns.
    a.fleet.hook = Some(FleetSource::new(move || {
        let snapshot = snapshot.clone();
        Box::pin(async move { Ok(snapshot) })
    }));
}

/// One poll through `fleet_refresh`, then the callback it queued is applied to the app — exactly what
/// the event loop does when the fetch comes back.
async fn poll(a: &mut App, rx: &mut tokio::sync::mpsc::UnboundedReceiver<super::AppMsg>) {
    a.fleet.loading = false;
    a.fleet_refresh();
    let msg = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
        .await
        .expect("the fleet fetch answers")
        .expect("a queued app message");
    let super::AppMsg::Apply(f) = msg else { panic!("a fleet fetch applies to the app") };
    f(a);
    // Drain anything else this refresh queued (a follow-up refresh, a session sync): the app must be
    // settled before the assertions, or they would read a mid-flight state rather than the poll's.
    while let Ok(super::AppMsg::Apply(f)) = rx.try_recv() {
        f(a);
    }
    a.fleet.loading = false;
}

/// Let spawned work queued by a poll land — the endpoint warm-up is a task of its own, so a test
/// that switches immediately after a poll would otherwise race it and take the cold path.
async fn settle(a: &mut App, rx: &mut tokio::sync::mpsc::UnboundedReceiver<super::AppMsg>) {
    for _ in 0..2_000 {
        if a.fleet.resolving.is_empty() {
            break;
        }
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        while let Ok(super::AppMsg::Apply(f)) = rx.try_recv() {
            f(a);
        }
    }
}

/// The ids drawn in the rail's group `g`.
fn rail_ids(a: &App, g: usize) -> Vec<String> {
    a.fleet_groups()[g].chats.iter().map(|c| c.id.clone()).collect()
}

/// A peer's chat at a point in time, exactly as `chat.fleet` would report it:
///
/// - `busy` — the start of the latest execution;
/// - `idle` — the finish of the latest execution (`None` while the turn is still running);
/// - `viewed` — the last read.
///
/// A turn is *running* while `busy > idle` (or `idle` is `None`), the rule `is_turn_running` applies.
fn remote_chat_at(id: &str, title: &str, busy: Option<i64>, idle: Option<i64>, viewed: i64) -> RemoteSession {
    RemoteSession {
        session: SessionInfo {
            id: id.into(),
            title: Some(title.into()),
            time: SessionTime { created: 1, updated: idle.or(busy).unwrap_or(0), busy, idle, viewed: Some(viewed), ..Default::default() },
            ..Default::default()
        },
        pending: vec![],
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_that_finishes_stays_for_one_poll_then_leaves() {
    // The reported flicker, as the exact sequence: busy, finished-and-unread, then read. The rail
    // holds a chat across the poll where its turn ended, so the row does not vanish on that poll;
    // the poll after the one that sees it inactive drops it.
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    let chat = |busy: Option<i64>, idle: Option<i64>, viewed: i64| remote_chat_at("ses_r1", "Index the crawl", busy, idle, viewed);

    // 1. busy → drawn.
    answer_with(&mut a, vec![chat(Some(10), None, 20)]);
    poll(&mut a, &mut rx).await;
    assert_eq!(rail_ids(&a, 1), vec!["ses_r1"], "a running chat is drawn");

    // 2. the turn ended, still unread → drawn, and remembered.
    answer_with(&mut a, vec![chat(Some(10), Some(40), 20)]);
    poll(&mut a, &mut rx).await;
    assert_eq!(rail_ids(&a, 1), vec!["ses_r1"], "the poll that ended the turn still draws it");
    assert!(a.fleet.rail_memory.contains(&("dev_b".into(), "ses_r1".into())), "and remembers it");

    // 3. now read → inactive, but drawn on this one poll and released.
    answer_with(&mut a, vec![chat(Some(10), Some(40), 99)]);
    poll(&mut a, &mut rx).await;
    assert_eq!(rail_ids(&a, 1), vec!["ses_r1"], "the poll where it becomes read still draws it, once");
    assert!(!a.fleet.rail_memory.contains(&("dev_b".into(), "ses_r1".into())), "and releases it: {:?}", a.fleet.rail_memory);

    // 4. inactive and no longer held → gone.
    answer_with(&mut a, vec![chat(Some(10), Some(40), 99)]);
    poll(&mut a, &mut rx).await;
    assert!(rail_ids(&a, 1).is_empty(), "the poll after leaves it off the rail: {:?}", rail_ids(&a, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_a_remembered_remote_chat_removes_it_on_the_next_poll() {
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    // Busy, then finished and unread: the state that used to vanish, and the state you can open.
    answer_with(&mut a, vec![remote_chat_at("ses_r1", "Index the crawl", Some(10), None, 20)]);
    poll(&mut a, &mut rx).await;
    answer_with(&mut a, vec![remote_chat_at("ses_r1", "Index the crawl", Some(10), Some(40), 20)]);
    poll(&mut a, &mut rx).await;
    assert!(a.fleet.rail_memory.contains(&("dev_b".into(), "ses_r1".into())), "held across the poll that ended it");

    // Opening it clears it immediately, without waiting for the peer to report it read.
    a.rail_opened_remote("dev_b", "ses_r1");
    assert!(!a.fleet.rail_memory.iter().any(|(_, id)| id == "ses_r1"), "opening it releases it: {:?}", a.fleet.rail_memory);
    answer_with(&mut a, vec![remote_chat_at("ses_r1", "Index the crawl", Some(10), Some(40), 20)]);
    poll(&mut a, &mut rx).await;
    assert!(rail_ids(&a, 1).is_empty(), "the next poll has no row for it: {:?}", rail_ids(&a, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clicking_a_remembered_remote_chat_row_removes_it_on_the_next_poll() {
    // The same rule through the real open path: the rail's `enter` on a remote chat (what a click
    // does too) runs `open_rail_chat`, which must clear the memory entry.
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));
    answer_with(&mut a, vec![remote_chat_at("ses_r1", "Index the crawl", Some(10), Some(40), 20)]);
    poll(&mut a, &mut rx).await;
    assert!(a.fleet.rail_memory.contains(&("dev_b".into(), "ses_r1".into())), "drawn while unread");
    // The row is on screen for a while before it is clicked, so the poll's warm-up has landed: the
    // switch then reuses that endpoint instead of resolving the same machine a second time.
    settle(&mut a, &mut rx).await;

    a.fleet.focus = true;
    select_chat(&mut a, "ses_r1");
    a.fleet_switch();
    assert_eq!(requested.lock().unwrap().as_slice(), &["dev_b".to_string()][..], "it switched to the chat's machine");
    assert!(!a.fleet.rail_memory.iter().any(|(_, id)| id == "ses_r1"), "and released its row: {:?}", a.fleet.rail_memory);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_offline_machine_drops_its_rows_even_when_they_are_remembered() {
    // Memory decides which chats of a shown machine stay, never which machines are shown.
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    answer_with(&mut a, vec![remote_chat_at("ses_r1", "Index the crawl", Some(10), Some(40), 20)]);
    poll(&mut a, &mut rx).await;
    assert_eq!(rail_ids(&a, 1), vec!["ses_r1"], "drawn while unread");
    a.fleet.rail_memory.insert(("dev_b".into(), "ses_r1".into()));

    // The snapshot now reports the machine offline, with no sessions.
    a.fleet.hook = Some(FleetSource::new(|| {
        Box::pin(async { Ok(FleetSnapshot { local_id: Some("dev_local".into()), machines: vec![failed("dev_b", "buildbox", "offline")] }) })
    }));
    poll(&mut a, &mut rx).await;
    assert!(a.fleet_groups().iter().all(|g| g.machine.name != "buildbox"), "an unreachable machine is not on the rail: {:?}", a.fleet_groups());
    assert!(!a.fleet.rail_memory.contains(&("dev_b".into(), "ses_r1".into())), "and its chats are pruned with it: {:?}", a.fleet.rail_memory);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_disappears_is_pruned_from_the_rail_memory() {
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    answer_with(&mut a, vec![remote_chat_at("ses_gone", "Deleted later", Some(10), Some(40), 20)]);
    poll(&mut a, &mut rx).await;
    assert!(a.fleet.rail_memory.contains(&("dev_b".into(), "ses_gone".into())), "{:?}", a.fleet.rail_memory);

    // The peer's session list no longer has it.
    answer_with(&mut a, vec![]);
    poll(&mut a, &mut rx).await;
    assert!(!a.fleet.rail_memory.contains(&("dev_b".into(), "ses_gone".into())), "a vanished session is pruned: {:?}", a.fleet.rail_memory);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_chat_whose_turn_ended_stays_for_one_poll_then_leaves() {
    // The same hold on this machine's own chats: the header is always shown, so a finished chat must
    // not vanish the moment the store stops reporting it active either.
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    a.fleet.snapshot = None;
    make_local(&mut a, "ses_test", "Fix parser bug", 20, true);
    poll(&mut a, &mut rx).await;
    assert_eq!(rail_ids(&a, 0), vec!["ses_test"], "drawn while its turn runs");

    // The turn ends and the store does not yet know it was read.
    a.store.active.clear();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 20, idle: Some(19), viewed: Some(0), ..Default::default() },
        ..Default::default()
    });
    poll(&mut a, &mut rx).await;
    assert_eq!(rail_ids(&a, 0), vec!["ses_test"], "held on the poll that ended it, still unread");

    // The user reads it: `viewed` catches `idle` up, and the row is drawn this once more.
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 20, idle: Some(19), viewed: Some(19), ..Default::default() },
        ..Default::default()
    });
    poll(&mut a, &mut rx).await;
    assert_eq!(rail_ids(&a, 0), vec!["ses_test"], "the poll that read it still draws it once");

    poll(&mut a, &mut rx).await;
    assert!(rail_ids(&a, 0).is_empty(), "and dropped on the poll after: {:?}", rail_ids(&a, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_a_local_chat_through_navigate_removes_it_on_the_next_poll() {
    // `navigate` is the one route every open goes through, so it carries the hook that clears a row.
    // The chat opened here has *finished* (unread, not busy): a running chat keeps its row — that is
    // what lets `ctrl+tab` find it — so a running fixture could never be released by opening it.
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    a.fleet.snapshot = None;
    make_local(&mut a, "ses_test", "Fix parser bug", 20, true);
    poll(&mut a, &mut rx).await;
    assert_eq!(rail_ids(&a, 0), vec!["ses_test"], "drawn while its turn runs");

    // The turn ends, unread: the state a row is held for and the state the user can open.
    a.store.active.clear();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 20, idle: Some(19), viewed: Some(0), ..Default::default() },
        ..Default::default()
    });
    poll(&mut a, &mut rx).await;
    assert_eq!(rail_ids(&a, 0), vec!["ses_test"], "held after the turn ended, unread");

    a.navigate(a.session_route("ses_test"));
    assert!(a.fleet.rail_memory.is_empty(), "opening it releases it: {:?}", a.fleet.rail_memory);
    poll(&mut a, &mut rx).await;
    // M6: memory released it, but the chat you are *in* keeps its row — the complaint this phase
    // fixes is exactly that it used to vanish. Leaving it drops the row.
    assert_eq!(rail_ids(&a, 0), vec!["ses_test"], "the focused chat keeps its row after the poll");
    a.route = Route::Home;
    assert!(rail_ids(&a, 0).is_empty(), "and leaves when you leave it: {:?}", rail_ids(&a, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_poll_that_grows_the_rail_does_not_move_the_cursor() {
    // The cursor is the user's while the rail owns the keyboard: a poll may only clamp it, never move
    // it to another row just because chats came or went.
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    a.fleet.focus = true;
    answer_with(&mut a, vec![remote_chat_at("ses_r1", "One", Some(10), None, 20)]);
    poll(&mut a, &mut rx).await;
    select_chat(&mut a, "ses_r1");
    let on_r1 = a.fleet.selected;

    answer_with(&mut a, vec![remote_chat_at("ses_r2", "Two", Some(10), None, 20), remote_chat_at("ses_r1", "One", Some(10), None, 20)]);
    poll(&mut a, &mut rx).await;
    assert_eq!(cursor_chat(&a).as_deref(), Some("ses_r1"), "the cursor stayed on the chat the user left it on, not on the new first row");
    assert_eq!(on_r1, 0, "the fixture put it on the first chat");
    assert_eq!(a.fleet.selected, 1, "and it followed that chat down one row, not staying at the top");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_poll_that_drops_a_remembered_chat_clamps_the_cursor_and_does_not_reset_it() {
    // The rail shrinks when a remembered chat leaves. The cursor must stay on a real row and
    // never land on the first environment below the chats, which would silently re-point
    // `enter` at a machine switch.
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    a.fleet.focus = true;
    // Three chats so there is a middle and a last: the cursor is put on the last one.
    answer_with(&mut a, vec![
        remote_chat_at("ses_a", "A", Some(10), None, 20),
        remote_chat_at("ses_b", "B", Some(10), None, 20),
        remote_chat_at("ses_c", "C", Some(10), Some(40), 20),
    ]);
    poll(&mut a, &mut rx).await;
    select_chat(&mut a, "ses_c");
    let last = a.fleet.selected;
    assert_eq!(last, 2, "the cursor is on `ses_c`, the last chat");

    // `ses_c` is read (its turn was over already), so it leaves; the first two go on running.
    answer_with(&mut a, vec![
        remote_chat_at("ses_a", "A", Some(10), None, 20),
        remote_chat_at("ses_b", "B", Some(10), None, 20),
        remote_chat_at("ses_c", "C", Some(10), Some(40), 99),
    ]);
    poll(&mut a, &mut rx).await;
    assert_eq!(rail_ids(&a, 1), vec!["ses_a", "ses_b", "ses_c"], "the poll that read it still draws it once");
    let after_one = a.fleet.selected;

    answer_with(&mut a, vec![
        remote_chat_at("ses_a", "A", Some(10), None, 20),
        remote_chat_at("ses_b", "B", Some(10), None, 20),
        remote_chat_at("ses_c", "C", Some(10), Some(40), 99),
    ]);
    poll(&mut a, &mut rx).await;
    assert_eq!(rail_ids(&a, 1), vec!["ses_a", "ses_b"], "and the poll after drops it");
    assert!(a.fleet.selected < selectable_rows(&a.fleet_rows_for(&a.fleet_groups())).len(), "the cursor is a real row");
    assert_eq!(a.fleet.selected, after_one.saturating_sub(1), "clamped by exactly the one row that left");
    assert_eq!(cursor_chat(&a).as_deref(), Some("ses_b"), "it landed on the chat below the one that left");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unfocused_poll_follows_the_open_session_without_moving_a_focused_cursor() {
    // Unfocused, the cursor follows the chat on screen — that is the documented behaviour the poll
    // keeps. Focused, it is the user's and nothing but a clamp applies.
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    a.fleet.snapshot = None;
    make_local(&mut a, "ses_open", "Open chat", 20, true);
    let open_row = a.fleet.selected;
    answer_with(&mut a, vec![remote_chat_at("ses_r1", "Later", Some(30), None, 30)]);
    poll(&mut a, &mut rx).await;
    // The newer remote chat sorts above this machine's group only within its own section; the open
    // local chat keeps the cursor.
    assert_eq!(a.fleet.selected, open_row, "unfocused, the cursor stays on the open chat");
}


// ---- F3: the live watch, with the poll as fallback -------------------------------------------
//
// the design notes A3. These drive the injected source directly: the transport is
// the `rally` crate's, so what belongs to the TUI is that a frame moves the rail, that a source that
// cannot open one leaves polling in charge, and that a closed watch is re-opened.

/// A watch source whose frames the test pushes by hand, and which counts how often it was opened.
fn manual_watch() -> (FleetWatchSource, std::sync::Arc<std::sync::Mutex<Vec<std::sync::Arc<dyn Fn(FleetSnapshot) + Send + Sync>>>>) {
    let sinks: std::sync::Arc<std::sync::Mutex<Vec<std::sync::Arc<dyn Fn(FleetSnapshot) + Send + Sync>>>> =
        std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let keep = sinks.clone();
    let source = FleetWatchSource::new(move |on_frame| {
        keep.lock().unwrap().push(std::sync::Arc::from(on_frame));
        Some(Box::new(()) as super::fleet::WatchHandle)
    });
    (source, sinks)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_watch_frame_updates_the_rail_without_a_poll() {
    // The whole point of A: a peer's change reaches the rail with no `fleet_refresh` at all.
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    let (source, sinks) = manual_watch();
    a.fleet.watch = Some(source);
    a.fleet.snapshot = None;
    a.ensure_fleet_watch();
    assert!(a.fleet.watching(), "the watch is open");
    assert_eq!(sinks.lock().unwrap().len(), 1, "and it was opened once");

    // The peer pushes a snapshot — no `fleet_refresh`, no `hook.fetch`.
    let push = sinks.lock().unwrap()[0].clone();
    push(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "buildbox", vec![remote_chat_at("ses_live", "Pushed", Some(10), None, 20)])],
    });
    // The frame is applied through the same queued message a poll's answer uses.
    while let Ok(super::AppMsg::Apply(f)) = rx.try_recv() {
        f(&mut a);
    }
    assert_eq!(rail_ids(&a, 1), vec!["ses_live"], "the row arrived from the frame: {:?}", rail_ids(&a, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_that_cannot_open_a_watch_leaves_polling_in_charge() {
    // An older peer, or no relay this instant: the poll must keep the rail correct rather than the
    // rail waiting on a stream that will never come.
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    a.fleet.watch = Some(FleetWatchSource::new(|_| None));
    a.fleet.snapshot = None;
    a.ensure_fleet_watch();
    assert!(!a.fleet.watching(), "nothing was opened");

    answer_with(&mut a, vec![remote_chat_at("ses_poll", "Polled", Some(10), None, 20)]);
    poll(&mut a, &mut rx).await;
    assert_eq!(rail_ids(&a, 1), vec!["ses_poll"], "the poll still draws the rail");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_a_watch_twice_does_not_open_a_second_one() {
    // `ensure_fleet_watch` is called from app start, after a switch and after a poll: it has to be
    // idempotent, or every call would leak a stream on the peer.
    let mut a = polling_app();
    let (source, sinks) = manual_watch();
    a.fleet.watch = Some(source);
    a.ensure_fleet_watch();
    a.ensure_fleet_watch();
    a.ensure_fleet_watch();
    assert_eq!(sinks.lock().unwrap().len(), 1, "opened exactly once");
}

// ---- F4: the endpoint cache, filled before the switch -----------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switch_uses_the_endpoint_the_poll_already_resolved() {
    // B1: the resolve happens when the snapshot arrives, so `enter` costs no round trip. The count is
    // the proof — one resolve for the poll, none for the switch.
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    let requested: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    a.opts.switch_env = Some(switch_hook(Some("secret"), &requested));

    answer_with(&mut a, vec![remote_chat_at("ses_r1", "Index the crawl", Some(10), None, 20)]);
    poll(&mut a, &mut rx).await;
    settle(&mut a, &mut rx).await;
    assert!(a.fleet.endpoints.contains_key("dev_b"), "the poll cached the machine's endpoint: {:?}", a.fleet.endpoints.keys().collect::<Vec<_>>());
    assert_eq!(requested.lock().unwrap().as_slice(), &["dev_b".to_string()][..], "the poll warmed exactly one endpoint");

    // The switch reuses it: no second entry in `requested`.
    let groups = a.fleet_groups();
    let rows = fleet_rows(&groups);
    let selectable = selectable_rows(&rows);
    let row = *selectable
        .iter()
        .find(|&&r| matches!(rows[r], FleetRow::Chat(g, c) if groups[g].chats[c].id == "ses_r1"))
        .expect("the chat has a row");
    a.fleet_activate(&groups, &rows, row);
    assert_eq!(requested.lock().unwrap().as_slice(), &["dev_b".to_string()][..], "the switch resolved nothing again");
    assert_eq!(a.client.base(), "http://buildbox:4096", "and still moved to the machine");
}

#[test]
fn a_cached_endpoint_expires_so_a_stale_password_is_never_used() {
    let mut a = seeded();
    let mut fleet = Fleet {
        endpoints: Default::default(),
        ..Default::default()
    };
    fleet.endpoints.insert(
        "dev_b".into(),
        super::fleet::CachedEndpoint {
            endpoint: crate::api::Endpoint { url: "http://old:4096".into(), password: Some("stale".into()) },
            resolved: std::time::Instant::now() - super::fleet::ENDPOINT_TTL - std::time::Duration::from_secs(1),
        },
    );
    assert!(fleet.warm_endpoint("dev_b").is_none(), "an entry past its TTL is not handed out");
    assert!(fleet.endpoints.is_empty(), "and it is dropped rather than kept around");
    let _ = &mut a;
}

// ---- F5: a transcript fetched before the chat is entered --------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn entering_a_prewarmed_chat_shows_its_transcript_at_once() {
    // B2: the open must render rows on the first frame, from the page read ahead of time, instead of
    // starting empty and filling in. `seed_prewarmed` is what `apply_switch` calls for that.
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    a.opts.switch_env = Some(switch_hook(Some("secret"), &Default::default()));
    answer_with(&mut a, vec![remote_chat_at("ses_r1", "Index the crawl", Some(10), None, 20)]);
    poll(&mut a, &mut rx).await;

    // The page the prewarm read, as `messages_refs` would have returned it.
    let page: crate::api::types::Page<serde_json::Value> = serde_json::from_value(json!({
        "data": [{ "id": "msg_1", "type": "user", "text": "index the crawl", "time": { "created": 5 } }],
        "cursor": { "next": null }
    }))
    .expect("a page");

    a.fleet.env_id = Some("dev_b".into());
    a.fleet.prewarmed.insert(
        ("dev_b".into(), "ses_r1".into()),
        super::fleet::PrewarmedPage {
            endpoint: crate::api::Endpoint { url: "http://buildbox:4096".into(), password: None },
            page,
            fetched: std::time::Instant::now(),
        },
    );
    a.seed_prewarmed("ses_r1");
    assert_eq!(a.store.messages("ses_r1").len(), 1, "the transcript is already in the store");
    assert!(a.fleet.prewarmed.is_empty(), "and the page is consumed, so a second visit re-reads");
}

#[test]
fn a_prewarm_for_another_machine_is_discarded_on_a_switch() {
    // B3: a page read for a machine we are not entering is not evidence of anything on the one we
    // are, so it is dropped rather than risked on the open.
    let mut a = seeded();
    let page: crate::api::types::Page<serde_json::Value> =
        serde_json::from_value(json!({ "data": [], "cursor": { "next": null } })).expect("a page");
    for machine in ["dev_b", "dev_c"] {
        a.fleet.prewarmed.insert(
            (machine.into(), "ses_1".into()),
            super::fleet::PrewarmedPage {
                endpoint: crate::api::Endpoint { url: format!("http://{machine}:4096"), password: None },
                page: page.clone(),
                fetched: std::time::Instant::now(),
            },
        );
    }
    a.fleet.prewarming.insert(("dev_c".into(), "ses_1".into()));
    a.clear_prewarmed_except("dev_b");
    assert_eq!(a.fleet.prewarmed.keys().cloned().collect::<Vec<_>>(), vec![("dev_b".to_string(), "ses_1".to_string())], "only the machine being entered survives");
    assert!(a.fleet.prewarming.is_empty(), "and an in-flight read for the machine we left is not left marked");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_frame_for_one_machine_leaves_the_other_machines_on_the_rail() {
    // A watch is held per machine, so a push names exactly one. Applying it wholesale would take
    // every machine that did not push this instant off the rail — one peer's change blanking the
    // rest of the fleet. A frame is merged; a poll, which answers for the whole fleet, replaces.
    let mut a = polling_app();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    a.tx = tx;
    let (source, sinks) = manual_watch();
    a.fleet.watch = Some(source);

    // Two machines, from a poll.
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![
            machine("dev_b", "buildbox", vec![remote_chat_at("ses_r1", "Index the crawl", Some(10), None, 20)]),
            machine("dev_c", "build box", vec![remote_chat_at("ses_r2", "Ship the release", Some(10), None, 20)]),
        ],
    });
    a.fleet.rail_memory = a.rail_memory_for(a.fleet.snapshot.as_ref());
    assert_eq!(rail_ids(&a, 1).len() + rail_ids(&a, 2).len(), 2, "both machines' chats are drawn");

    // `buildbox` pushes: its chat finished.
    a.ensure_fleet_watch();
    let push = sinks.lock().unwrap()[0].clone();
    push(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "buildbox", vec![remote_chat_at("ses_r1", "Index the crawl", Some(10), Some(40), 20)])],
    });
    while let Ok(super::AppMsg::Apply(f)) = rx.try_recv() {
        f(&mut a);
    }

    let groups = a.fleet_groups();
    assert!(groups.iter().any(|g| g.machine.name == "build box"), "the machine that did not push is still on the rail: {:?}", groups.iter().map(|g| &g.machine.name).collect::<Vec<_>>());
    let build = groups.iter().find(|g| g.machine.name == "build box").expect("build box");
    assert_eq!(build.chats.iter().map(|c| c.id.clone()).collect::<Vec<_>>(), vec!["ses_r2"], "with its own chat");
    let buildbox = groups.iter().find(|g| g.machine.name == "buildbox").expect("buildbox");
    assert_eq!(buildbox.chats[0].status.unread, Some("activity"), "and the pushed machine shows what it pushed");
}

// ---- Herdr-inspired left panel: rollup, priority sort, collapse, navigation ----------------
// Patterns after Herdr's sidebar (herdrdev/herdr, Apache-2.0): behaviour only, no code copied.

fn state_chat(id: &str, status: TabStatus, updated: i64) -> FleetChat {
    FleetChat {
        id: id.into(),
        machine: Some("dev_b".into()),
        title: id.into(),
        model: None,
        cost: 0.0,
        status,
        pending: vec![],
        updated,
        state_since: None, directory: String::new(),
    }
}

#[test]
fn state_priority_is_blocked_done_working_idle_and_rollups_count_it() {
    use super::fleet::{fleet_counts, group_counts};
    use super::tabs::{AgentState, StateCounts};
    let blocked = TabStatus { attention: Some("permission"), busy: true, unread: None };
    let done = TabStatus { attention: None, busy: true, unread: Some("activity") };
    let working = TabStatus { attention: None, busy: true, unread: None };
    let idle = TabStatus::default();
    assert_eq!(AgentState::of(&blocked), AgentState::Blocked, "blocked outranks working");
    assert_eq!(AgentState::of(&done), AgentState::Done, "done outranks working");
    assert_eq!(AgentState::of(&working), AgentState::Working);
    assert_eq!(AgentState::of(&idle), AgentState::Idle);
    assert_eq!(AgentState::label(&TabStatus { unread: Some("error"), ..Default::default() }), "failed");

    let group = MachineGroup {
        machine: RemoteMachine { id: "dev_b".into(), name: "buildbox".into(), online: true, error: None },
        chats: vec![
            state_chat("a", blocked, 4),
            state_chat("b", done.clone(), 3),
            state_chat("c", working, 2),
            state_chat("d", idle, 1),
        ],
    };
    let counts = group_counts(&group);
    assert_eq!(counts, StateCounts { blocked: 1, done: 1, working: 1, idle: 1 });
    assert_eq!(counts.worst(), Some(AgentState::Blocked));
    assert_eq!(counts.summary(), "1 blocked · 1 done · 1 working", "idle is omitted beside louder states");
    assert_eq!(fleet_counts(std::slice::from_ref(&group)), counts);
    assert_eq!(StateCounts { idle: 2, ..Default::default() }.summary(), "2 idle");
    assert_eq!(StateCounts::default().summary(), "");
}

#[test]
fn headings_and_environment_rows_carry_the_rollup() {
    let mut a = seeded();
    // buildbox's chat waits on an approval; the rest are done-unread.
    let pending = vec![PendingPermission { id: "per_1".into(), action: "bash".into(), resources: vec![], agent: None }];
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![
            machine("dev_b", "buildbox", vec![remote("ses_r1", "Index the crawl", pending)]),
            machine("dev_c", "build box", vec![remote("ses_r2", "Ship the release", vec![])]),
        ],
    });
    a.rail_auto = false;
    a.rail_pref = 72;
    let rail = rail_lines(&mut a).join("\n");
    assert!(rail.contains("environments · 3"), "environment count on the heading:\n{rail}");
    assert!(rail.contains("chats · 1 blocked · 2 done"), "chats rollup on the heading:\n{rail}");
    assert!(rail.contains("buildbox · 1 blocked"), "environment row rollup:\n{rail}");
    assert!(rail.contains("blocked"), "the chat's second line names its state:\n{rail}");
}

#[test]
fn priority_sort_is_one_flat_blocked_first_chats_list() {
    use super::fleet::fleet_rows_sorted;
    let mk = |name: &str, chats: Vec<FleetChat>| MachineGroup {
        machine: RemoteMachine { id: name.into(), name: name.into(), online: true, error: None },
        chats,
    };
    let groups = vec![
        mk("local", vec![state_chat("working-local", TabStatus { busy: true, ..Default::default() }, 10)]),
        mk("buildbox", vec![
            state_chat("idle-remote", TabStatus::default(), 30),
            state_chat("blocked-remote", TabStatus { attention: Some("permission"), ..Default::default() }, 5),
        ]),
        mk("build", vec![state_chat("done-build", TabStatus { unread: Some("activity"), ..Default::default() }, 20)]),
    ];
    let rows = fleet_rows_sorted(&groups, true);
    let titles: Vec<&str> = chat_rows(&rows)
        .iter()
        .map(|&i| match rows[i] {
            FleetRow::Chat(g, c) => groups[g].chats[c].title.as_str(),
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(titles, vec!["blocked-remote", "done-build", "working-local", "idle-remote"]);
    assert!(!rows.iter().any(|r| matches!(r, FleetRow::ChatMachine(_))), "flat list, no sub-headings: {rows:?}");
    assert_eq!(rows.iter().filter(|r| **r == FleetRow::Spacer).count(), 3, "four chats breathe with three blank rows, none after the last: {rows:?}");
    // Environments: connected first, then by worst state (buildbox blocked before build done).
    let envs: Vec<&str> = rows
        .iter()
        .filter_map(|r| match r {
            FleetRow::Machine(g) => Some(groups[*g].machine.name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(envs, vec!["local", "buildbox", "build"]);
    // Grouped order is untouched, and environments are last in both.
    let grouped = fleet_rows(&groups);
    assert!(grouped.iter().any(|r| matches!(r, FleetRow::ChatMachine(_))));
    for rows in [&rows, &grouped] {
        let chats_at = rows.iter().position(|r| *r == FleetRow::Section("chats")).unwrap();
        let env_at = rows.iter().position(|r| *r == FleetRow::Section("environments")).unwrap();
        assert!(chats_at < env_at, "chats before environments: {rows:?}");
        assert!(matches!(rows.last(), Some(FleetRow::Machine(_))), "environments last: {rows:?}");
    }
}

#[test]
fn priority_sort_config_orders_the_drawn_rail_and_titles_name_the_machine() {
    let mut a = seeded();
    a.config = crate::config::Config::from_value(json!({
        "tabs": { "mode": "on", "layout": "vertical", "fleet": true, "fleet_sort": "priority" },
        "animations": false,
    }));
    a.rail_auto = false;
    a.rail_pref = 72;
    let rail = rail_lines(&mut a).join("\n");
    assert!(rail.contains("buildbox · Index the crawl"), "flat rows name their machine:\n{rail}");
    // The toggle command flips it back and persists through config.
    assert!(a.run_command("fleet.sort.toggle", None));
    assert_eq!(a.config.tabs_fleet_sort(), "chats");
}

#[test]
fn rail_focus_g_g_and_digits_jump_and_movement_wraps() {
    let mut a = seeded();
    a.fleet.focus = true;
    let selectable = selectable_rows(&a.fleet_rows_for(&a.fleet_groups())).len();
    assert_eq!(selectable, 6, "three chats, three environments");
    // G to the last row, g back to the first.
    let mut shift_g = Stroke::key("g");
    shift_g.shift = true;
    a.on_key(shift_g);
    assert_eq!(a.fleet.selected, selectable - 1, "G lands on the last row");
    a.on_key(Stroke::key("g"));
    assert_eq!(a.fleet.selected, 0, "g lands on the first row");
    // Digits jump to the Nth chat in draw order.
    a.on_key(Stroke::key("2"));
    let groups = a.fleet_groups();
    let rows = a.fleet_rows_for(&groups);
    assert_eq!(rows[selectable_rows(&rows)[a.fleet.selected]], FleetRow::Chat(1, 0), "2 is the second chat");
    let at = a.fleet.selected;
    a.on_key(Stroke::key("9"));
    assert_eq!(a.fleet.selected, at, "a number past the chats does not move");
    // Wrap both ways.
    a.fleet.selected = selectable - 1;
    a.fleet_move(1);
    assert_eq!(a.fleet.selected, 0);
    a.fleet_move(-1);
    assert_eq!(a.fleet.selected, selectable - 1);
}

#[test]
fn left_panel_cycles_full_compact_hidden_without_touching_the_right_sidebar() {
    use super::tabs::RailMode;
    let mut a = seeded();
    assert_eq!(a.rail_mode, RailMode::Full);
    assert!(a.rail_drawn());
    let full_w = a.rail_width();
    assert!(full_w > 5);

    assert!(a.run_command("session.rail.toggle", None));
    assert_eq!(a.rail_mode, RailMode::Compact);
    assert_eq!(a.rail_width(), 5, "compact is a glyph strip");
    assert!(a.rail_drawn(), "compact still draws");
    let lines = render(&mut a, 120, 30);
    let rail: Vec<String> = lines.iter().map(|l| l.chars().take(5).collect()).collect();
    assert!(!rail.join("\n").contains("buildbox"), "no names in compact:\n{}", rail.join("\n"));
    assert!(!a.fleet_hits.is_empty(), "compact chats stay clickable");

    assert!(a.run_command("session.rail.toggle", None));
    assert_eq!(a.rail_mode, RailMode::Hidden);
    assert!(!a.rail_drawn(), "hidden draws no rail");
    assert_eq!(a.rail_width(), 0);
    let lines = render(&mut a, 120, 30);
    assert!(!lines.join("\n").contains("environments"), "and no strip in its place:\n{}", lines.join("\n"));

    assert!(a.run_command("session.rail.toggle", None));
    assert_eq!(a.rail_mode, RailMode::Full);
    assert!(a.rail_drawn());
    // The right sidebar's own state was never touched by any of this.
    assert!(a.views.values().all(|v| v.sidebar_open.is_none()));
}

#[test]
fn compact_rail_fits_a_narrower_terminal_than_the_full_rail() {
    use super::tabs::RailMode;
    let mut a = horizontal_fleet_app();
    a.size = (60, 30);
    assert!(!a.fleet_rail(), "60 columns cannot hold the full rail plus content");
    a.rail_mode = RailMode::Compact;
    assert!(a.fleet_rail(), "but the glyph strip fits");
    a.rail_mode = RailMode::Hidden;
    assert!(!a.fleet_rail());
}

#[test]
fn fleet_rail_is_reachable_local_only_without_a_relay_hook() {
    let mut a = seeded();
    a.fleet.hook = None;
    a.fleet.watch = None;
    a.fleet.snapshot = None;
    assert!(a.fleet_enabled(), "tabs.fleet alone enables the local chats panel");
    assert!(a.fleet_rail());
    let rail = rail_lines(&mut a).join("\n");
    assert!(rail.contains("environments · 1"), "one environment, this machine:\n{rail}");
    assert!(rail.contains(LOCAL_MACHINE), "{rail}");
    assert!(rail.contains("Fix parser bug"), "local chats are on the rail:\n{rail}");
    // And with the key off it is still exactly the plain rail.
    a.config = crate::config::Config::from_value(json!({
        "tabs": { "mode": "on", "layout": "vertical", "fleet": false },
        "animations": false,
    }));
    assert!(!a.fleet_enabled());
    assert!(!a.fleet_rail());
}

#[test]
fn plain_rail_heading_rollup_and_state_second_line() {
    let mut a = seeded();
    a.config = crate::config::Config::from_value(json!({
        "tabs": { "mode": "on", "layout": "vertical", "fleet": false },
        "animations": false,
    }));
    a.rail_auto = false;
    a.rail_pref = 40;
    let rail = rail_lines(&mut a).join("\n");
    assert!(rail.contains("sessions · 1"), "plain heading counts tabs:\n{rail}");
    assert!(rail.contains("1 done"), "plain heading rollup:\n{rail}");
    assert!(rail.contains("done"), "second line names the state:\n{rail}");
}

#[test]
fn state_line_age_only_when_the_timestamp_is_trustworthy() {
    use super::tabs::{age_label, state_line};
    let now = 1_700_000_000_000i64;
    assert_eq!(age_label(now, Some(now - 12_000)).as_deref(), Some("12s"));
    assert_eq!(age_label(now, Some(now - 180_000)).as_deref(), Some("3m"));
    assert_eq!(age_label(now, Some(now - 7_200_000)).as_deref(), Some("2h"));
    assert_eq!(age_label(now, Some(2)), None, "epoch fixtures claim no age");
    assert_eq!(age_label(now, Some(now + 60_000)), None, "the future claims no age");
    assert_eq!(age_label(now, None), None);
    let working = TabStatus { busy: true, ..Default::default() };
    assert_eq!(state_line(&working, now, Some(now - 180_000), 0.42), "working · 3m · $0.42");
    assert_eq!(state_line(&working, now, None, 0.0), "working");
}

#[test]
fn tick_dirties_rail_ages_when_nothing_is_animating() {
    // A done chat's age must keep moving even though no spinner is running: the event loop
    // only redraws on `dirty || animating()`, so the tick has to dirty the frame itself —
    // throttled to a once-a-second check, and only when a label actually changed.
    let mut a = seeded();
    a.fleet.hook = None;
    a.fleet.watch = None;
    a.fleet.snapshot = None;
    let now = 1_700_000_000_000i64;
    let mut local = a.store.session("ses_test").cloned().expect("the fixture session");
    local.time = SessionTime { updated: now - 5_000, idle: Some(now - 5_000), viewed: Some(0), ..Default::default() };
    a.store.remember(local);

    a.clock = Some(now);
    a.dirty = false;
    a.tick();
    assert!(!a.dirty, "the first tick is the baseline, the drawn frame is fresh");
    a.clock = Some(now + 500);
    a.tick();
    assert!(!a.dirty, "the age check is throttled to once a second");
    a.clock = Some(now + 1_000);
    a.tick();
    assert!(a.dirty, "5s became 6s: the idle/done rail redraws without an animation");

    // Past a minute the label is minute-granular: no dirtying until it changes.
    a.dirty = false;
    a.clock = Some(now + 55_000);
    a.tick();
    assert!(a.dirty, "59s became 1m");
    a.dirty = false;
    a.clock = Some(now + 85_000);
    a.tick();
    assert!(!a.dirty, "still 1m half a minute later: no frame dirtied");
    a.clock = Some(now + 115_000);
    a.tick();
    assert!(a.dirty, "1m became 2m");

    // A hidden rail draws no ages, so its tick dirties nothing.
    a.rail_mode = super::tabs::RailMode::Hidden;
    a.dirty = false;
    a.clock = Some(now + 175_000);
    a.tick();
    assert!(!a.dirty, "hidden rail ages are not drawn and not dirtied");
}

#[test]
fn fleet_rail_command_cannot_focus_a_hidden_or_narrow_rail() {
    use super::tabs::RailMode;
    let mut a = seeded();
    // Hidden: `alt+r` must not focus a panel nobody can see and trap the keyboard there.
    a.rail_mode = RailMode::Hidden;
    assert!(!a.fleet_rail());
    assert!(!a.run_command("fleet.rail", None), "the command refuses a hidden rail");
    assert!(!a.fleet.focus);
    a.on_key(Stroke { meta: true, ..Stroke::key("r") });
    assert!(!a.fleet.focus, "alt+r on a hidden rail focuses nothing");
    a.on_key(Stroke::key("x"));
    assert_eq!(a.editor.text, "x", "and the prompt still receives text");

    // Too narrow for the full rail: same refusal. Compact fits there and may focus.
    a.rail_mode = RailMode::Full;
    a.size = (60, 30);
    assert!(!a.fleet_rail());
    assert!(!a.run_command("fleet.rail", None));
    assert!(!a.fleet.focus);
    a.rail_mode = RailMode::Compact;
    assert!(a.fleet_rail(), "the glyph strip fits at 60 columns");
    assert!(a.run_command("fleet.rail", None));
    assert!(a.fleet.focus, "a drawn compact rail may own the keyboard");
}

#[test]
fn single_machine_idle_rollup_is_said_once_on_the_chats_heading() {
    let mut a = seeded();
    a.fleet.hook = None;
    a.fleet.watch = None;
    a.fleet.snapshot = None;
    // One idle chat, held on the rail by memory (as after its turn ended and was read).
    let mut local = a.store.session("ses_test").cloned().expect("the fixture session");
    local.time = SessionTime { updated: 10, idle: Some(10), viewed: Some(10), ..Default::default() };
    a.store.remember(local);
    a.fleet.rail_memory.insert((String::new(), "ses_test".into()));
    let rail = rail_lines(&mut a).join("\n");
    assert!(rail.contains("chats · 1 idle"), "the heading keeps the count:\n{rail}");
    assert_eq!(rail.matches("1 idle").count(), 1, "env/machine rows do not repeat it:\n{rail}");
    assert!(!rail.contains("this machine · 1 idle"), "{rail}");

    // Done is news: its count stays on the heading and the environment row (a single
    // machine gets no chats sub-heading — the environments row already names it).
    let mut local = a.store.session("ses_test").cloned().expect("the fixture session");
    local.time.viewed = Some(0);
    a.store.remember(local);
    let rail = rail_lines(&mut a).join("\n");
    assert!(rail.contains("chats · 1 done"), "{rail}");
    assert_eq!(rail.matches("1 done").count(), 2, "done counts are never suppressed:\n{rail}");

    // Working likewise.
    let mut local = a.store.session("ses_test").cloned().expect("the fixture session");
    local.time = SessionTime { updated: 20, busy: Some(20), idle: Some(10), viewed: Some(10), ..Default::default() };
    a.store.remember(local);
    let rail = rail_lines(&mut a).join("\n");
    assert_eq!(rail.matches("1 working").count(), 2, "working counts are never suppressed:\n{rail}");

    // Several machines, all idle: each machine's count is its own fact, so all stay.
    let mut a = seeded();
    let mut local = a.store.session("ses_test").cloned().expect("the fixture session");
    local.time = SessionTime { updated: 10, idle: Some(10), viewed: Some(10), ..Default::default() };
    a.store.remember(local);
    a.fleet.rail_memory.insert((String::new(), "ses_test".into()));
    let mut idle_remote = remote("ses_r1", "Index the crawl", vec![]);
    idle_remote.session.time.viewed = Some(2);
    a.fleet.snapshot = Some(FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![machine("dev_b", "buildbox", vec![idle_remote])],
    });
    a.fleet.rail_memory.insert(("dev_b".into(), "ses_r1".into()));
    a.rail_auto = false;
    a.rail_pref = 72;
    let rail = rail_lines(&mut a).join("\n");
    assert!(rail.contains("chats · 2 idle"), "{rail}");
    assert!(rail.contains("buildbox · 1 idle"), "a second machine keeps its own count:\n{rail}");
}

// ---- chats on top, environments pinned to the bottom (herdr separation) ----

#[test]
fn chats_are_on_top_and_environments_pinned_to_the_bottom_with_a_gap() {
    let mut a = seeded();
    a.rail_auto = false;
    a.rail_pref = 40;
    let rail = rail_lines(&mut a);
    assert_eq!(rail.len(), 30);
    let joined = rail.join("\n");
    assert!(!joined.contains("spaces"), "no spaces section:\n{joined}");
    let chats_at = rail.iter().position(|l| l.contains("chats")).expect("chats heading");
    let env_at = rail.iter().position(|l| l.contains("environments")).expect("environments heading");
    assert_eq!(chats_at, 1, "chats heading at the top:\n{joined}");
    // The environments block (heading + three machines) is anchored to the rail's foot:
    // its heading sits four rows from the bottom, not directly under the chats.
    assert_eq!(env_at, rail.len() - 4, "environments pinned to the bottom:\n{joined}");
    for (n, name) in [LOCAL_MACHINE, "buildbox", "build box"].iter().enumerate() {
        assert!(rail[env_at + 1 + n].contains(name), "environment row {n} at the bottom:\n{joined}");
    }
    // A clear blank gap separates the sections.
    let last_chat = rail.iter().rposition(|l| l.contains("Ship the release")).expect("last chat");
    let gap: Vec<&String> = rail[last_chat + 2..env_at].iter().collect();
    assert!(gap.len() >= 3 && gap.iter().all(|l| l.trim().is_empty()), "blank gap between chats and environments:\n{joined}");
    // Chat rows are two-line with their agent status clear: title, then state · age · cost.
    assert!(rail.iter().any(|l| l.contains("done") && l.contains("$0.42")), "chat meta line:\n{joined}");
    // Mouse targets match the drawn chat rows, above the gap.
    for (y, _) in rail_hits(&a) {
        assert!((y as usize) < env_at, "chat hit at y={y} is in the chats section:\n{joined}");
    }
}

#[test]
fn environments_stay_visible_at_small_heights_and_chats_scroll() {
    let mut a = seeded();
    a.rail_auto = false;
    a.rail_pref = 40;
    a.fleet.focus = true;
    // Cursor on the last chat: the chats section must scroll to show it, and the
    // environments block must still be pinned to the bottom of a short rail.
    select_chat(&mut a, "ses_r2");
    let w = a.rail_width() as usize;
    let rail: Vec<String> = render(&mut a, 120, 12).iter().map(|l| l.chars().take(w).collect()).collect();
    let joined = rail.join("\n");
    let env_at = rail.iter().position(|l| l.contains("environments")).expect("environments heading");
    assert_eq!(env_at, rail.len() - 4, "environments stay pinned at small height:\n{joined}");
    assert!(rail[rail.len() - 1].contains("build box"), "last environment at the foot:\n{joined}");
    // Both lines of the selected chat: scrolling only its title into view would leave
    // the state · age · cost meta line clipped by the environments block.
    let title_at = rail.iter().position(|l| l.contains("Ship the release")).expect("the selected chat scrolled into view");
    assert!(
        rail[title_at + 1].contains("done") && rail[title_at + 1].contains("$0.42"),
        "the selected chat's meta line stays visible under its title:\n{joined}"
    );
}

#[test]
fn quiet_fleet_keeps_chats_heading_and_hint_on_top_environments_below() {
    let mut a = seeded();
    a.fleet.snapshot = None;
    a.tabs.clear();
    a.store.remember(SessionInfo {
        id: "ses_test".into(),
        title: Some("Fix parser bug".into()),
        time: SessionTime { updated: 3, idle: Some(3), viewed: Some(3), ..Default::default() },
        ..Default::default()
    });
    let rail = rail_lines(&mut a);
    let joined = rail.join("\n");
    let chats_at = rail.iter().position(|l| l.contains("chats")).expect("chats heading");
    let hint_at = rail.iter().position(|l| l.contains(FLEET_EMPTY_HINT)).expect("the hint");
    let env_at = rail.iter().position(|l| l.contains("environments")).expect("environments heading");
    assert!(chats_at < hint_at && hint_at < env_at, "hint under chats, environments below:\n{joined}");
    assert_eq!(env_at, rail.len() - 2, "one environment pinned to the bottom:\n{joined}");
    assert!(rail[rail.len() - 1].contains(LOCAL_MACHINE), "{joined}");
}

#[test]
fn digits_jump_to_chats_and_enter_opens_the_chat() {
    let mut a = seeded();
    a.fleet.focus = true;
    a.on_key(Stroke::key("2"));
    let groups = a.fleet_groups();
    let rows = a.fleet_rows_for(&groups);
    let selectable = selectable_rows(&rows);
    assert_eq!(rows[selectable[a.fleet.selected]], FleetRow::Chat(1, 0), "digits name chats in draw order");
    a.on_key(Stroke::key("1"));
    assert_eq!(rows[selectable[a.fleet.selected]], FleetRow::Chat(0, 0));
    a.on_key(Stroke::key("return"));
    assert_eq!(a.route, a.session_route("ses_test"), "enter on the chat opens it");
}

#[test]
fn navigation_wraps_from_last_environment_to_first_chat() {
    let mut a = seeded();
    a.fleet.focus = true;
    let groups = a.fleet_groups();
    let rows = a.fleet_rows_for(&groups);
    let selectable = selectable_rows(&rows);
    // Last selectable is the last environment; down wraps to the first chat, up wraps back.
    a.fleet.selected = selectable.len() - 1;
    assert!(matches!(rows[selectable[a.fleet.selected]], FleetRow::Machine(_)));
    a.on_key(Stroke::key("down"));
    assert_eq!(rows[selectable[a.fleet.selected]], FleetRow::Chat(0, 0), "wrap: environments -> chats");
    a.on_key(Stroke::key("up"));
    assert!(matches!(rows[selectable[a.fleet.selected]], FleetRow::Machine(_)), "wrap back: chats -> environments");
    // And walking down from the last chat reaches the first environment.
    select_chat(&mut a, "ses_r2");
    a.on_key(Stroke::key("down"));
    assert_eq!(rows[selectable[a.fleet.selected]], FleetRow::Machine(0), "chats, then environments");
}

#[test]
fn compact_rail_pins_environment_glyphs_to_the_bottom() {
    use super::tabs::RailMode;
    let mut a = seeded();
    a.rail_mode = RailMode::Compact;
    let rail = rail_lines(&mut a);
    let joined = rail.join("\n");
    assert!(!rail[1].trim().is_empty(), "chat glyphs at the top:\n{joined}");
    // Three environment glyphs anchored to the foot, blank gap above them.
    for y in rail.len() - 3..rail.len() {
        assert!(!rail[y].trim().is_empty(), "environment glyph at y={y}:\n{joined}");
    }
    assert!(rail[rail.len() - 4].trim().is_empty(), "gap above the environments:\n{joined}");
    assert!(!a.fleet_hits.is_empty(), "compact chats stay clickable");
    for (rect, _, _) in &a.fleet_hits {
        assert!((rect.y as usize) < rail.len() - 3, "chat hits stay in the top section");
    }
}

#[test]
fn a_single_machine_rail_never_repeats_this_machine() {
    let mut a = seeded();
    a.fleet.snapshot = None;
    let rail = rail_lines(&mut a).join("\n");
    assert_eq!(rail.matches(LOCAL_MACHINE).count(), 1, "one environments row, no chats sub-heading:\n{rail}");
    assert!(rail.contains("chats"), "{rail}");
    assert!(!rail.contains("spaces"), "no spaces section:\n{rail}");
}

#[test]
fn heading_rule_never_bleeds_past_the_rail() {
    for rail in [0usize, 1, 4, 10, 22, 40, 72] {
        for heading in [0usize, 3, 9, 21, 39, 71, 200] {
            if let Some((off, w)) = heading_rule(heading, rail) {
                assert!(off + w < rail, "rule ends before the right edge: heading={heading} rail={rail} off={off} w={w}");
                assert!(off > heading, "rule starts after the heading text");
            }
        }
    }
    assert_eq!(heading_rule(9, 30), Some((11, 18)));
    assert_eq!(heading_rule(29, 30), None, "a heading filling the rail gets no rule");
}

#[test]
fn selected_rail_row_background_is_clearly_visible() {
    let mut a = seeded();
    a.fleet.snapshot = None;
    a.route = a.session_route("ses_test");
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    let mut term = Terminal::new(TestBackend::new(120, 30)).unwrap();
    term.draw(|f| a.draw(f)).unwrap();
    let buf = term.backend().buffer().clone();
    let w = a.rail_width();
    let row_bg = |needle: &str| {
        for y in 0..30u16 {
            let line: String = (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect();
            if line.contains(needle) {
                return buf[(0, y)].bg;
            }
        }
        panic!("no rail row draws {needle:?}");
    };
    let selected = row_bg("Fix parser bug");
    let heading = row_bg("chats");
    assert_ne!(selected, heading, "selected row bg differs from the rail bg");
    // Channel distance: clearly visible, not a one-step tint.
    let dist = |c: ratatui::style::Color| match c {
        ratatui::style::Color::Rgb(r, g, b) => (r as i32, g as i32, b as i32),
        other => panic!("expected rgb, got {other:?}"),
    };
    let (sr, sg, sb) = dist(selected);
    let (hr, hg, hb) = dist(heading);
    let delta = (sr - hr).abs() + (sg - hg).abs() + (sb - hb).abs();
    assert!(delta > 60, "selected bg {selected:?} vs rail bg {heading:?}: delta {delta}");
}

#[test]
fn chat_blocks_breathe_with_a_blank_row_between_them() {
    // Rows: a spacer between chat blocks, never after the last chat, never selectable.
    let mut a = seeded();
    let groups = a.fleet_groups();
    let rows = a.fleet_rows_for(&groups);
    let spacers: Vec<usize> = rows.iter().enumerate().filter(|(_, r)| **r == FleetRow::Spacer).map(|(i, _)| i).collect();
    assert_eq!(spacers.len(), 2, "three chats, two gaps between them: {rows:?}");
    for &i in &spacers {
        assert!(matches!(rows[i - 1], FleetRow::ChatMeta(..)), "the gap follows a chat's meta line: {rows:?}");
        assert!(!selectable_rows(&rows).contains(&i), "a blank row is never a selection");
    }
    let env_at = rows.iter().position(|r| *r == FleetRow::Section("environments")).unwrap();
    assert!(matches!(rows[env_at - 1], FleetRow::ChatMeta(..)), "no spacer after the last chat, before environments: {rows:?}");

    // Rendered: the row under a chat's meta line is blank, and the selected chat's
    // background ends at its meta line instead of bleeding into the gap.
    a.route = a.session_route("ses_test");
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    let mut term = Terminal::new(TestBackend::new(120, 30)).unwrap();
    term.draw(|f| a.draw(f)).unwrap();
    let buf = term.backend().buffer().clone();
    let w = a.rail_width();
    let line = |y: u16| -> String { (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect() };
    let title_y = (0..30u16).find(|&y| line(y).contains("Fix parser bug")).expect("the selected chat draws");
    assert!(!line(title_y + 1).trim().is_empty(), "meta line under the title: {:?}", line(title_y + 1));
    assert_eq!(buf[(0, title_y)].bg, buf[(0, title_y + 1)].bg, "title and meta share the selected block");
    assert!(line(title_y + 2).trim().is_empty(), "a blank row breathes under the chat block: {:?}", line(title_y + 2));
    assert_ne!(buf[(0, title_y + 2)].bg, buf[(0, title_y)].bg, "the blank row keeps the rail bg, not the highlight");
    // No click target sits on a blank spacer row.
    for (rect, _, _) in &a.fleet_hits {
        assert!(!line(rect.y).trim().is_empty(), "hit target on a blank row y={}", rect.y);
    }
}
