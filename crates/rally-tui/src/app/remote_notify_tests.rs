//! Remote attention: the diff that turns two fleet snapshots into notifications.
//!
//! The rail polls `chat.fleet` on every refresh. `remote_alerts` compares the snapshot on screen
//! with the one that just arrived and reports only what changed state — a chat that finished, or
//! one that started waiting on an approval. Everything else (a session opened, a session closed,
//! a poll that changed nothing) is silent, which is what keeps the rail from pinging forever.

use super::fleet::{FleetChat, MachineGroup, PendingPermission, RemoteAlert, RemoteMachine, remote_alerts};
use super::tabs::TabStatus;

/// One chat on `host` in a given state. `attention` is the vocabulary `remote_status` uses:
/// `Some("permission")` / `Some("question")`, and a pending entry is what earns it.
fn chat(id: &str, title: &str, machine: Option<&str>, busy: bool, attention: Option<&'static str>, pending: Vec<PendingPermission>) -> FleetChat {
    FleetChat {
        id: id.into(),
        machine: machine.map(|m| m.to_string()),
        title: title.into(),
        model: None,
        cost: 0.0,
        status: TabStatus { attention, busy, unread: None },
        pending,
        updated: 0,
        state_since: None, directory: String::new(),
    }
}

/// A finished chat: idle, nothing waiting.
fn idle(id: &str, title: &str, machine: Option<&str>) -> FleetChat {
    chat(id, title, machine, false, None, vec![])
}

/// A chat with a turn running.
fn busy(id: &str, title: &str, machine: Option<&str>) -> FleetChat {
    chat(id, title, machine, true, None, vec![])
}

fn permission() -> PendingPermission {
    PendingPermission { id: "per_1".into(), action: "bash".into(), resources: vec!["rm -rf build".into()], agent: None }
}

fn question() -> PendingPermission {
    PendingPermission { id: "per_2".into(), action: "question".into(), resources: vec!["*".into()], agent: None }
}

/// `host` and its chats. The machine name is what the notification shows, so it is part of the
/// fixtures rather than an afterthought.
fn group(machine_id: &str, name: &str, chats: Vec<FleetChat>) -> MachineGroup {
    MachineGroup {
        machine: RemoteMachine { id: machine_id.into(), name: name.into(), online: true, error: None },
        chats,
    }
}

#[test]
fn busy_then_idle_alerts_done() {
    let old = [group("dev_b", "build box", vec![busy("ses_1", "fix the parser", Some("dev_b"))])];
    let new = [group("dev_b", "build box", vec![idle("ses_1", "fix the parser", Some("dev_b"))])];
    assert_eq!(remote_alerts(&old, &new), vec![RemoteAlert { kind: "done", machine: "build box".into(), chat: "fix the parser".into() }]);
}

#[test]
fn attention_appearing_alerts() {
    let old = [group("dev_b", "build box", vec![busy("ses_1", "fix the parser", Some("dev_b"))])];
    let new = [group("dev_b", "build box", vec![chat("ses_1", "fix the parser", Some("dev_b"), false, Some("permission"), vec![permission()])])];
    let alerts = remote_alerts(&old, &new);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].kind, "permission");
    assert_eq!(alerts[0].machine, "build box");
}

/// The `question` tool asks through the permission registry with `action: "question"` when the
/// user configures it to `ask`, so that is what separates "the agent wants an answer" from "the
/// agent wants permission". (By default it is `Allow` and never reaches `pending`; the fleet wire
/// carries no forms, so there is nothing else to read.)
#[test]
fn a_question_uses_the_question_sound() {
    let old = [group("dev_b", "build box", vec![busy("ses_1", "fix the parser", Some("dev_b"))])];
    let new = [group("dev_b", "build box", vec![chat("ses_1", "fix the parser", Some("dev_b"), false, Some("question"), vec![question()])])];
    let alerts = remote_alerts(&old, &new);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].kind, "question");
}

#[test]
fn no_double_alert_when_busy_ends_in_attention() {
    // Busy → blocked is one transition, and the block is the news: one alert, the attention one.
    let old = [group("dev_b", "build box", vec![busy("ses_1", "fix the parser", Some("dev_b"))])];
    let new = [group("dev_b", "build box", vec![chat("ses_1", "fix the parser", Some("dev_b"), false, Some("permission"), vec![permission()])])];
    let alerts = remote_alerts(&old, &new);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].kind, "permission");
}

#[test]
fn new_chat_does_not_alert() {
    // A session someone just opened is not a finish: there is no previous state to transition from.
    let old: [MachineGroup; 0] = [];
    let new = [group("dev_b", "build box", vec![busy("ses_1", "fix the parser", Some("dev_b"))])];
    assert!(remote_alerts(&old, &new).is_empty());
}

#[test]
fn removed_chat_does_not_alert() {
    // A chat that left the snapshot was closed, not finished.
    let old = [group("dev_b", "build box", vec![busy("ses_1", "fix the parser", Some("dev_b"))])];
    let new: [MachineGroup; 0] = [];
    assert!(remote_alerts(&old, &new).is_empty());
}

#[test]
fn unchanged_snapshot_alerts_nothing() {
    // The rail polls: the same finish must not ring on every poll after it.
    let snap = || [group("dev_b", "build box", vec![idle("ses_1", "fix the parser", Some("dev_b"))])];
    assert!(remote_alerts(&snap(), &snap()).is_empty());
}

#[test]
fn local_chats_are_skipped() {
    // Local sessions already notify from the SSE handler; a second alert would ring twice.
    let old = [group("", "this machine", vec![busy("ses_1", "fix the parser", None)])];
    let new = [group("", "this machine", vec![idle("ses_1", "fix the parser", None)])];
    assert!(remote_alerts(&old, &new).is_empty());
}

#[test]
fn first_snapshot_alerts_nothing() {
    // The first load has no predecessor, so every chat would look new. Silence it.
    let new = [group("dev_b", "build box", vec![idle("ses_1", "fix the parser", Some("dev_b")), busy("ses_2", "ship it", Some("dev_b"))])];
    assert!(remote_alerts(&[], &new).is_empty());
}

#[test]
fn machine_and_chat_are_named_in_the_alert() {
    let old = [group("dev_c", "host", vec![busy("ses_1", "fix the parser", Some("dev_c"))])];
    let new = [group("dev_c", "host", vec![idle("ses_1", "fix the parser", Some("dev_c"))])];
    let alerts = remote_alerts(&old, &new);
    assert_eq!(alerts.len(), 1);
    // What `fleet_refresh` puts in the message body.
    assert_eq!(format!("{} · {}", alerts[0].machine, alerts[0].chat), "host · fix the parser");
}

/// The same session id on two machines is two chats, so one finishing must name its own machine.
#[test]
fn chats_are_matched_per_machine() {
    let old = [
        group("dev_b", "build box", vec![busy("ses_1", "fix the parser", Some("dev_b"))]),
        group("dev_c", "buildbox", vec![idle("ses_1", "fix the parser", Some("dev_c"))]),
    ];
    let new = [
        group("dev_b", "build box", vec![idle("ses_1", "fix the parser", Some("dev_b"))]),
        group("dev_c", "buildbox", vec![idle("ses_1", "fix the parser", Some("dev_c"))]),
    ];
    let alerts = remote_alerts(&old, &new);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].machine, "build box");
}
