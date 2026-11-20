//! Prefix (leader) key mappings — pure helpers, no TTY needed.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rally_tui::app::App;
use rally_tui::command::CommandAction;

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

#[test]
fn ctrl_b_and_ctrl_x_start_leader() {
    assert!(App::is_leader_key(&ctrl('b')));
    assert!(App::is_leader_key(&ctrl('x')));
    assert!(!App::is_leader_key(&KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE)));
}

#[test]
fn leader_n_creates_session() {
    assert!(matches!(App::leader_action(KeyCode::Char('n')), Some(CommandAction::NewSession)));
}

#[test]
fn leader_question_mark_opens_help() {
    assert!(matches!(App::leader_action(KeyCode::Char('?')), Some(CommandAction::ShowHelp)));
}
