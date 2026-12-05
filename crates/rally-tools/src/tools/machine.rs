//! The `machine` namespace: read-only views of the Connect fleet.
//!
//! Rally's fleet comes from its own relay device list, which the TUI's fleet rail and the server's
//! presence heartbeat already fetch. This tool only projects the last snapshot the host has: it
//! never opens a socket, reads another tool's storage, or returns key material.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::host::FleetDevice;
use crate::tool::{DefinitionContext, Namespace, Tool, ToolContext, ToolDefinition, ToolError, ToolOptions, ToolResult};

pub const NAMESPACE_DESCRIPTION: &str = "The other computers in your Rally Connect fleet. Use machine.list to see which devices are online and which agent CLIs they advertise before driving work on another machine.";

pub const LIST_DESCRIPTION: &str = "List the devices in your Rally Connect fleet: each device's id, name, whether it is online, when the relay last saw it (last_seen, epoch millis), and its advertised agents. Read-only; use the id to address a device in Connect. No credentials, keys or turn-offer material are returned.";

pub fn namespace() -> Namespace {
    Namespace { name: "machine".into(), description: NAMESPACE_DESCRIPTION.into() }
}

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(MachineListTool)]
}

/// The model-facing projection of a fleet snapshot.
///
/// Ordering is `online` first, then name, then id, matching `rally-connect`'s environment picker.
/// Only the five public fields are read from `FleetDevice`, so a future field added to the host's
/// device record cannot leak into a tool result by accident. The field order below is the wire
/// order: `serde_json` is built with `preserve_order` in this workspace.
pub fn machine_list_output(devices: Vec<FleetDevice>) -> Value {
    let mut devices = devices;
    devices.sort_by(|a, b| b.online.cmp(&a.online).then_with(|| a.name.cmp(&b.name)).then_with(|| a.id.cmp(&b.id)));
    let machines: Vec<Value> = devices
        .into_iter()
        .map(|d| {
            json!({
                "id": d.id,
                "name": d.name,
                "online": d.online,
                "last_seen": d.last_seen,
                "agents": d.agents,
            })
        })
        .collect();
    json!({ "machines": machines })
}

pub struct MachineListTool;

#[async_trait]
impl Tool for MachineListTool {
    fn name(&self) -> &str {
        "list"
    }

    fn options(&self) -> ToolOptions {
        ToolOptions { namespace: Some("machine".into()), codemode: true, pinned: true, ..ToolOptions::default() }
    }

    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::ReadOnly }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("machine_list", LIST_DESCRIPTION, include_str!("../../schemas/machine_list.json"))
    }

    async fn execute(&self, _input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let devices = ctx.host.fleet_devices().await.map_err(ToolError::new)?;
        // No text part: `run` stringifies the declared output for direct callers, while Code Mode
        // reads the structured value as-is.
        Ok(ToolResult::default().with_output(machine_list_output(devices)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::to_string;

    fn device(id: &str, name: &str, online: bool, last_seen: u64, agents: &[&str]) -> FleetDevice {
        FleetDevice {
            id: id.into(),
            name: name.into(),
            online,
            last_seen,
            agents: agents.iter().map(|a| a.to_string()).collect(),
        }
    }

    #[test]
    fn list_shape_field_order_and_stable_ordering() {
        // Deliberately out of order: two offline names that tie, resolved by id.
        let devices = vec![
            device("b2", "scraping", false, 1_000, &["codex"]),
            device("b1", "scraping", false, 2_000, &[]),
            device("a1", "laptop", true, 9_000, &["opencode", "claude"]),
        ];
        let value = machine_list_output(devices);
        assert_eq!(
            to_string(&value).unwrap(),
            r#"{"machines":[{"id":"a1","name":"laptop","online":true,"last_seen":9000,"agents":["opencode","claude"]},{"id":"b1","name":"scraping","online":false,"last_seen":2000,"agents":[]},{"id":"b2","name":"scraping","online":false,"last_seen":1000,"agents":["codex"]}]}"#
        );
    }

    #[test]
    fn list_exposes_no_credential_fields() {
        let value = machine_list_output(vec![device("d", "box", true, 42, &["rally"])]);
        let text = to_string(&value).unwrap();
        for secret in ["public_key", "publicKey", "token", "credential", "private_key", "privateKey", "key"] {
            assert!(!text.contains(secret), "{secret} leaked into {text}");
        }
    }

    #[test]
    fn empty_fleet_has_the_same_shape() {
        assert_eq!(to_string(&machine_list_output(Vec::new())).unwrap(), r#"{"machines":[]}"#);
    }

    #[test]
    fn catalog_path_and_definition_are_registered() {
        let tool = MachineListTool;
        assert_eq!(format!("{}.{}", tool.options().namespace.as_deref().unwrap(), tool.name()), "machine.list");
        let definition = tool.definition(&DefinitionContext::default());
        assert!(definition.output_schema.is_some());
        assert_eq!(definition.input_schema["type"], "object");
        assert_eq!(definition.input_schema["additionalProperties"], false);
    }
}
