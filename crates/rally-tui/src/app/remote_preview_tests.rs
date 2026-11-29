//! `ctrl+tab` on a rail chat that lives on another machine reads it in place: a read-only
//! transcript in a dialog, with no environment switch. These tests pin the separation — the live
//! route, client and store must never move — and the read-only framing the user sees.

use super::fleet::{FleetRow, RemoteMachine, selectable_rows};
use super::remote_preview::{PURPOSE, RemotePreview};
use super::tests::{app, session};
use super::*;
use crate::api::types::{SessionInfo, SessionTime};
use crate::keymap::Stroke;
use crate::ui::dialog::Body;
use serde_json::json;

fn source() -> fleet::FleetSource {
    fleet::FleetSource::new(|| Box::pin(async { Ok(fleet::FleetSnapshot::default()) }))
}

fn remote(id: &str, title: &str) -> fleet::RemoteSession {
    fleet::RemoteSession {
        session: SessionInfo {
            id: id.into(),
            title: Some(title.into()),
            model: Some(ModelRef { id: "m".into(), provider_id: "p".into(), variant: None }),
            cost: 0.25,
            location: LocationRef { directory: "/srv/app".into(), workspace_id: None },
            time: SessionTime { created: 1, updated: 2, idle: Some(2), viewed: Some(0), ..Default::default() },
            ..Default::default()
        },
        pending: vec![],
    }
}

fn snapshot() -> fleet::FleetSnapshot {
    fleet::FleetSnapshot {
        local_id: Some("dev_local".into()),
        machines: vec![(
            RemoteMachine { id: "dev_b".into(), name: "scraping".into(), online: true, error: None },
            vec![remote("ses_r1", "Index the crawl")],
        )],
    }
}

fn hook() -> fleet::SwitchHook {
    fleet::SwitchHook::new(|m: &RemoteMachine| -> anyhow::Result<Option<crate::api::Endpoint>> {
        Ok(Some(crate::api::Endpoint { url: format!("http://{}:4096", m.name), password: None }))
    })
}

fn seeded() -> App {
    let mut a = app();
    a.config = crate::config::Config::from_value(json!({
        "tabs": { "mode": "on", "layout": "vertical", "fleet": true },
        "animations": false,
    }));
    a.fleet.hook = Some(source());
    session(&mut a);
    a.tabs = vec!["ses_test".into()];
    let mut local = a.store.session("ses_test").cloned().expect("the fixture session");
    local.time = SessionTime { updated: 10, idle: Some(10), viewed: Some(0), ..Default::default() };
    a.store.remember(local);
    a.fleet.snapshot = Some(snapshot());
    a.size = (160, 40);
    a.route = Route::Home;
    a.opts.switch_env = Some(hook());
    a
}

fn preview_pre(a: &App) -> String {
    let d = a.dialogs.last().expect("a preview dialog");
    let Body::Text(t) = &d.body else { panic!("expected a text dialog") };
    t.pre.iter().map(|l| l.segs.iter().map(|s| s.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n")
}

/// Point the rail at a chat by id.
fn select_chat(a: &mut App, id: &str) {
    let groups = a.fleet_groups();
    let rows = fleet::fleet_rows(&groups);
    let selectable = selectable_rows(&rows);
    a.fleet.selected = selectable
        .iter()
        .position(|&r| matches!(rows[r], FleetRow::Chat(g, c) if groups[g].chats[c].id == id))
        .unwrap_or_else(|| panic!("chat {id} is not on the rail"));
}

/// The live client and route are what a switch would change; the preview must leave both alone.
#[test]
fn a_remote_preview_leaves_the_environment_where_it_was() {
    let mut a = seeded();
    let base = a.client.base();
    let url = a.opts.url.clone();
    let dir = a.opts.directory.clone();
    a.fleet.focus = true;
    let groups = a.fleet_groups();
    assert_eq!(groups.len(), 2, "this machine plus scraping: {:?}", groups.iter().map(|g| &g.machine.name).collect::<Vec<_>>());
    let remote = groups[1].clone();
    select_chat(&mut a, "ses_r1");
    // `ctrl+tab` on a remote chat previews it; the key path goes through `fleet_cycle`.
    a.open_remote_preview(remote.machine.clone(), &remote.chats[0]);

    assert_eq!(a.client.base(), base, "the live client did not move");
    assert_eq!(a.opts.url, url);
    assert_eq!(a.opts.directory, dir);
    assert_eq!(a.route, Route::Home, "no session was opened on this machine");
    let p = a.remote_preview.as_ref().expect("a scoped preview");
    assert_eq!(p.machine.name, "scraping");
    assert_eq!(p.sid, "ses_r1");
    assert_eq!(p.client.base(), "http://scraping:4096", "the preview has its own client at the machine");
}

#[test]
fn the_preview_is_read_only_and_names_the_machine() {
    let mut a = seeded();
    a.open_remote_preview(a.fleet_groups()[1].machine.clone(), &a.fleet_groups()[1].chats[0].clone());
    let pre = preview_pre(&a);
    assert!(pre.contains("Read-only"), "{pre}");
    assert!(pre.contains("scraping"), "the banner names the machine: {pre}");
    assert!(pre.contains("Loading chat"), "it says it is fetching rather than looking empty: {pre}");
}

#[test]
fn an_answer_for_a_closed_preview_is_dropped() {
    let mut a = seeded();
    a.open_remote_preview(a.fleet_groups()[1].machine.clone(), &a.fleet_groups()[1].chats[0].clone());
    // Closing the dialog clears the preview: the in-flight fetch must land nowhere.
    a.close_dialog();
    assert!(a.remote_preview.is_none());
    assert!(a.dialogs.is_empty());
}

#[test]
fn ctrl_tab_on_a_remote_chat_previews_instead_of_switching() {
    let mut a = seeded();
    let base = a.client.base();
    // Start on the local chat, so the next `ctrl+tab` lands on scraping's chat.
    a.route = Route::Session("ses_test".into());
    // `fleet.next` is bound to `ctrl+tab`; drive the real key, not the method.
    a.on_key(ctrl_tab());
    let p = a.remote_preview.as_ref().expect("ctrl+tab opened the read-only preview");
    assert_eq!(p.machine.name, "scraping", "the cycle landed on the remote chat");
    assert_eq!(p.sid, "ses_r1");
    assert_eq!(a.client.base(), base, "and did not move the environment");
    assert_eq!(a.dialogs.last().map(|d| d.purpose.as_str()), Some(PURPOSE));
    assert_eq!(a.route, Route::Session("ses_test".into()), "the local chat is still the routed one");
}

fn ctrl_tab() -> Stroke {
    Stroke { ctrl: true, ..Stroke::key("tab") }
}

#[test]
fn opening_another_remote_chat_replaces_the_previous_preview() {
    let mut a = seeded();
    let groups = a.fleet_groups();
    let machine = groups[1].machine.clone();
    let first = groups[1].chats[0].clone();
    a.open_remote_preview(machine.clone(), &first);
    assert_eq!(a.remote_preview.as_ref().map(|p| p.sid.clone()), Some("ses_r1".into()));
    a.open_remote_preview(machine, &first);
    assert_eq!(a.dialogs.iter().filter(|d| d.purpose == PURPOSE).count(), 1, "one preview dialog, replaced not stacked");
}

#[test]
fn a_preview_without_a_hook_says_the_machine_is_unreachable() {
    let mut a = seeded();
    a.opts.switch_env = None;
    let groups = a.fleet_groups();
    assert!(!a.open_remote_preview(groups[1].machine.clone(), &groups[1].chats[0].clone()));
    assert!(a.remote_preview.is_none());
    assert_eq!(a.toast.as_ref().map(|t| t.variant.as_str()), Some("warning"));
}

#[test]
fn a_preview_renders_its_store_not_the_live_one() {
    let a = seeded();
    let mut p = RemotePreview::new(
        a.fleet_groups()[1].machine.clone(),
        "ses_r9".into(),
        crate::api::Endpoint { url: "http://scraping:4096".into(), password: None },
        "/srv/app".into(),
    );
    // Seed the scoped store with a session and one user message.
    p.store.remember(SessionInfo { id: "ses_r9".into(), title: Some("Remote chat".into()), location: LocationRef { directory: "/srv/app".into(), workspace_id: None }, ..Default::default() });
    let mut m: crate::api::types::Message = serde_json::from_value(json!({
        "id": "msg_1", "type": "user", "text": "hello from scraping", "content": []
    }))
    .unwrap();
    m.rev = crate::api::types::Rev(0);
    p.store.messages.insert("ses_r9".into(), vec![m]);
    let lines = a.render_store_transcript_lines(&p.store, &p.shell_output, "ses_r9", 80, "/srv/app".into());
    let text: String = lines.iter().map(|l| l.segs.iter().map(|s| s.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n");
    assert!(text.contains("hello from scraping"), "{text}");
    // The live store never learned that message.
    assert!(a.store.messages("ses_r9").is_empty());
}
