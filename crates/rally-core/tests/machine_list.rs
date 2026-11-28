//! Integration: `machine.list` is a real Code Mode builtin over a fake fleet snapshot.
//!
//! The tool is reached the same way a model reaches it — `execute` → `tools.machine.list()` — with
//! no direct call to the tool's Rust type. The fake host stands in for the Connect reader.

use std::sync::Arc;

use async_trait::async_trait;
use rally_core::codemode;
use rally_tools::host::{FleetDevice, PermissionError, PermissionRequest, ToolHost};
use rally_tools::tool::ToolConfig;
use rally_tools::{Registry, ToolContext};
use serde_json::{Value, json};

struct FleetHost;

#[async_trait]
impl ToolHost for FleetHost {
    async fn ask_permission(&self, _request: PermissionRequest) -> Result<(), PermissionError> {
        Ok(())
    }

    async fn fleet_devices(&self) -> Result<Vec<FleetDevice>, String> {
        Ok(vec![
            // Out of order: the tool must sort by online, then name, then id.
            FleetDevice {
                id: "dev-2".into(),
                name: "scraping".into(),
                online: false,
                last_seen: 1_000,
                agents: vec!["codex".into()],
            },
            FleetDevice {
                id: "dev-1".into(),
                name: "laptop".into(),
                online: true,
                last_seen: 9_000,
                agents: vec!["opencode".into(), "claude".into()],
            },
        ])
    }
}

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry.namespace(rally_tools::tools::machine::namespace()).unwrap();
    for tool in rally_tools::tools::machine::tools() {
        registry.add(tool).unwrap();
    }
    registry
}

fn context() -> ToolContext {
    let dir = std::env::temp_dir();
    ToolContext {
        session_id: "ses_machine".into(),
        message_id: "msg_machine".into(),
        call_id: "call_execute".into(),
        agent: "build".into(),
        directory: dir.clone(),
        worktree: dir,
        project_id: "prj".into(),
        workspace_id: None,
        global: Arc::new(rally_util::Global::resolve()),
        cancel: tokio_util::sync::CancellationToken::new(),
        stop: Default::default(),
        progress: Arc::new(|_: rally_schema::Metadata| {}),
        config: Arc::new(ToolConfig::default()),
        host: Arc::new(FleetHost),
    }
}

#[tokio::test]
async fn machine_list_is_callable_from_code_mode() {
    let snapshot = registry().snapshot(&[]);
    let result = codemode::execute(
        &snapshot,
        json!({ "code": "return await tools.machine.list()" }),
        context(),
    )
    .await
    .unwrap();
    let output = result.output.unwrap();
    assert_eq!(output["error"], Value::Null);
    let machines: Value = serde_json::from_str(output["output"].as_str().unwrap()).unwrap();
    assert_eq!(
        machines,
        json!({ "machines": [
            { "id": "dev-1", "name": "laptop", "online": true, "last_seen": 9000, "agents": ["opencode", "claude"] },
            { "id": "dev-2", "name": "scraping", "online": false, "last_seen": 1000, "agents": ["codex"] },
        ]})
    );
    assert_eq!(
        output["toolCalls"],
        // An empty input object is omitted from the progress row (`display_input`).
        json!([{ "tool": "machine.list", "status": "completed" }])
    );
    // No key or turn-offer field can appear in the tool's declared output.
    let text = machines.to_string();
    for secret in ["public_key", "token", "credential", "private_key", "offer"] {
        assert!(!text.contains(secret), "{secret} leaked into {text}");
    }
}

#[test]
fn catalog_lists_the_builtin_with_its_schema_signature() {
    let snapshot = registry().snapshot(&[]);
    let inventory = codemode::catalog_inventory(&snapshot);
    let tools: Vec<_> = inventory
        .iter()
        .filter_map(|entry| match entry {
            rally_codemode::catalog::CatalogEntry::Namespace(ns) if ns.name == "machine" => Some(ns.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].tools.len(), 1);
    // `lookup` keys catalog paths without the JS `tools.` prefix.
    let listing = rally_codemode::catalog::lookup(&inventory)("machine.list").unwrap();
    assert_eq!(listing.path, "machine.list");
    assert!(listing.line.contains("tools.machine.list(): Promise<"));
    assert!(listing.line.contains("List the devices in your Rally Connect fleet"));
}
