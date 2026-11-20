//! Rally config loading: defaults, roundtrip, user files.

use rally::config::Rally;
use rally::providers;
use rally::ssh_config::machines_from_blocks;
use std::fs;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rally-test-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn default_sessions_exist_and_roundtrip() {
    let dir = temp_dir("config-roundtrip");
    let rally = Rally::load_at(&dir).unwrap();
    // Three built-in CLI providers: opencode, codex, claude.
    let ids: Vec<&str> = rally.sessions.iter().map(|s| s.provider_id.as_str()).collect();
    assert_eq!(ids, vec!["opencode", "codex", "claude"]);
    // Local machine first.
    assert!(rally.machines[0].is_local());
    // Providers exist for every session.
    for spec in &rally.sessions {
        assert!(rally.providers.iter().any(|p| p.id == spec.provider_id));
    }
    rally.save_sessions().unwrap();
    let rally2 = Rally::load_at(&dir).unwrap();
    assert_eq!(rally2.sessions.len(), 3);
    assert_eq!(rally2.sessions[0].provider_id, "opencode");
    // The example providers file was created on first load.
    assert!(dir.join("providers.json").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn user_providers_json_is_loaded_and_merged() {
    let dir = temp_dir("config-user-providers");
    fs::write(
        dir.join("providers.json"),
        r#"{"providers": [{"id": "claude", "name": "My Claude", "type": "cli", "command": ["claude", "--debug"]}, {"id": "my-api", "name": "My API", "type": "api", "api": {"base_url": "https://api.example.com/v1", "api_key_env": "MY_KEY", "model": "m1"}}]}"#,
    )
    .unwrap();
    let rally = Rally::load_at(&dir).unwrap();
    let claude = rally.providers.iter().find(|p| p.id == "claude").unwrap();
    assert_eq!(claude.command.as_ref().unwrap()[1], "--debug");
    let my_api = rally.providers.iter().find(|p| p.id == "my-api").unwrap();
    assert!(my_api.is_api());
    assert_eq!(my_api.api.as_ref().unwrap().api_key_env, "MY_KEY");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn user_machines_are_added() {
    let dir = temp_dir("config-user-machines");
    fs::write(
        dir.join("machines.json"),
        r#"{"machines": [{"id": "home-lab", "name": "Home Lab", "ssh": {"host": "192.168.1.50", "port": 22}}]}"#,
    )
    .unwrap();
    let rally = Rally::load_at(&dir).unwrap();
    let lab = rally.machines.iter().find(|m| m.id == "home-lab").unwrap();
    assert!(lab.ssh.as_ref().unwrap().user.is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn write_example_providers_creates_file() {
    let dir = temp_dir("providers-example");
    let path = dir.join("providers.json");
    providers::write_example_providers(&path).unwrap();
    let parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(!parsed["providers"].as_array().unwrap().is_empty());
    // Does not overwrite an existing file.
    fs::write(&path, "{}").unwrap();
    providers::write_example_providers(&path).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "{}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn machines_from_blocks_roundtrip_through_rally() {
    // The machine list comes from ~/.ssh/config when rally.json is absent.
    // Just assert the helper is used by Rally::load_at without panicking.
    let rally = Rally::load_at(&temp_dir("rally-machines-sanity")).unwrap();
    assert!(rally.machines.iter().any(|m| m.is_local()));
    // machines_from_blocks is the shared helper; call it directly too.
    let blocks = rally::ssh_config::parse_ssh_config("Host x\n  HostName 10.0.0.1\n");
    assert!(machines_from_blocks(blocks).iter().any(|m| m.id == "x"));
}
