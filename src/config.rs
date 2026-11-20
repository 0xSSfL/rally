//! Persistent configuration: providers, machines, sessions.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

use crate::models::*;
use crate::providers;
use crate::ssh_config::{machines_from_blocks, parse_ssh_config};
use crate::util;

/// Everything rally knows about the world: providers, machines, sessions.
pub struct Rally {
    pub dir: PathBuf,
    pub providers: Vec<Provider>,
    pub machines: Vec<Machine>,
    pub sessions: Vec<SessionSpec>,
}

impl Rally {
    pub fn dir_for() -> PathBuf {
        dirs::home_dir()
            .map(|h| h.join(".config").join("rally"))
            .unwrap_or_else(|| PathBuf::from("rally"))
    }

    pub fn load() -> Result<Rally> {
        Rally::load_at(&Rally::dir_for())
    }

    pub fn load_at(dir: &Path) -> Result<Rally> {
        let ssh_text = ssh_config_path().and_then(|p| std::fs::read_to_string(p).ok());
        let mut machines = vec![Machine {
            id: LOCAL_MACHINE.to_string(),
            name: "Local".to_string(),
            ssh: None,
        }];
        if let Some(text) = ssh_text {
            machines.extend(machines_from_blocks(parse_ssh_config(&text)));
        }
        if let Ok(text) = std::fs::read_to_string(dir.join("machines.json")) {
            if let Ok(data) = serde_json::from_str::<MachinesFile>(&text) {
                for m in data.machines {
                    if !machines.iter().any(|x| x.id == m.id) {
                        machines.push(m);
                    }
                }
            }
        }

        let providers = providers::merge_providers(
            providers::merge_providers(
                providers::built_in_providers(),
                providers::import_opencode_providers(),
            ),
            providers::load_user_providers(&dir.join("providers.json")),
        );

        let providers_path = dir.join("providers.json");
        if !providers_path.exists() {
            let _ = providers::write_example_providers(&providers_path);
        }

        let sessions = match std::fs::read_to_string(dir.join("rally.json")) {
            Ok(text) => serde_json::from_str::<SessionsFile>(&text)
                .map(|f| f.sessions)
                .unwrap_or_else(|_| default_sessions(&providers)),
            Err(_) => default_sessions(&providers),
        };

        Ok(Rally {
            dir: dir.to_path_buf(),
            providers,
            machines,
            sessions,
        })
    }

    /// Persist the session list.
    pub fn save_sessions(&self) -> Result<()> {
        let file = self.dir.join("rally.json");
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::json!({ "version": VERSION, "sessions": self.sessions });
        std::fs::write(&file, serde_json::to_string_pretty(&json)? + "\n")
            .with_context(|| format!("writing {}", file.display()))
    }
}

fn ssh_config_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".ssh").join("config"))
}

#[derive(serde::Deserialize)]
struct SessionsFile {
    #[allow(dead_code)]
    version: u32,
    sessions: Vec<SessionSpec>,
}

#[derive(serde::Deserialize)]
struct MachinesFile {
    machines: Vec<Machine>,
}

fn default_sessions(providers: &[Provider]) -> Vec<SessionSpec> {
    let cwd = dirs::home_dir()
        .map(|h| h.to_string_lossy().into_owned())
        .unwrap_or_default();
    providers
        .iter()
        .filter(|p| p.is_cli())
        .map(|p| SessionSpec {
            id: util::new_id(),
            name: p.name.clone(),
            kind: SessionKind::Cli,
            provider_id: p.id.clone(),
            machine_id: LOCAL_MACHINE.to_string(),
            cwd: if cwd.is_empty() { None } else { Some(cwd.clone()) },
            model: None,
            connect_task: None,
            created_at: util::now_secs(),
        })
        .collect()
}
