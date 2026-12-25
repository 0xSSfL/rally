//! Regression tests for the two leader commands that used to do nothing in a project with no
//! sessions. Both are driven through `App::on_key`, the same seam a real key press uses.

use super::tests::app;
use super::*;
use crate::keymap::Stroke;

/// The leader stroke followed by `key`, exactly as a user types it.
fn press(a: &mut App, key: &str) {
    let leader = a.keybinds.leader.clone();
    a.on_key(leader);
    a.on_key(Stroke::key(key));
}

#[test]
fn leader_n_with_no_session_creates_and_shows_one() {
    let mut a = app();
    assert!(a.session_id().is_none(), "the fixture starts on Home");
    assert!(a.store.sessions.is_empty());

    press(&mut a, "n");

    let sid = a.session_id().expect("a session was created").to_string();
    assert!(a.store.session(&sid).is_some(), "the active session has a row");
    assert_eq!(a.route, a.session_route(sid.clone()));
    assert_eq!(a.store.sessions.len(), 1);
    assert!(a.pending_keys.is_empty(), "the leader sequence completed");
    assert!(a.editor.text.is_empty(), "no stray key was typed into the composer");
}

#[test]
fn leader_t_with_no_session_creates_a_session_and_opens_the_terminal() {
    let mut a = app();
    assert!(a.session_id().is_none());
    assert!(a.editor.text.is_empty());

    press(&mut a, "t");

    let sid = a.session_id().expect("a session was created").to_string();
    assert!(a.store.session(&sid).is_some());
    assert_eq!(a.route, a.session_route(sid.clone()));
    assert!(a.terminal_open, "the terminal pane was opened");
    assert!(a.editor.text.is_empty(), "the `t` did not leak into the composer");
    assert!(a.pending_keys.is_empty());
}

#[test]
fn leader_n_with_a_session_still_starts_a_fresh_prompt_on_home() {
    // The existing behaviour is preserved: an active session moves Home with an empty composer,
    // where the next prompt creates the new session.
    let mut a = app();
    let _ = super::tests::session(&mut a);
    press(&mut a, "n");
    assert!(a.session_id().is_none());
    assert_eq!(a.route, Route::Home);
    assert!(a.editor.text.is_empty());
}
