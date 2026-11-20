//! Switching environments exposes a command, a leader key, and a picker.

use ratatui::crossterm::event::KeyCode;
use rally_tui::app::App;
use rally_tui::command::{CommandAction, CommandRegistry};
use rally_tui::components::EnvironmentSelectDialog;

fn options() -> Vec<(String, String)> {
    vec![
        ("local".into(), "Local".into()),
        ("scrap".into(), "scrap".into()),
    ]
}

#[test]
fn leader_e_maps_to_switch_environment() {
    assert!(matches!(
        App::leader_action(KeyCode::Char('e')),
        Some(CommandAction::SwitchEnvironment)
    ));
}

#[test]
fn env_slash_command_is_registered() {
    let registry = CommandRegistry::new();
    let cmd = registry.get("/env").expect("/env should exist");
    assert!(matches!(cmd.action, CommandAction::SwitchEnvironment));
}

#[test]
fn env_dialog_starts_on_current_and_navigates() {
    let opts = options();
    let mut dialog = EnvironmentSelectDialog::new();
    dialog.open(&opts, Some("scrap"));
    assert_eq!(dialog.selected_id().as_deref(), Some("scrap"));
    dialog.move_up();
    assert_eq!(dialog.selected_id().as_deref(), Some("local"));
}
