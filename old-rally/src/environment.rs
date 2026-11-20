//! Environment checker — find which machines and agents are reachable.
//!
//! On startup rally checks every configured machine (local + SSH hosts) and,
//! for each, which provider CLIs are installed there. The login screen shows
//! only the environments that are available, so the user picks a real server
//! (e.g. `scraping`, `vocallremote-dev`) and then a provider on it.

use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use crate::models::{Machine, Provider};
use crate::pty_session::ssh_args;

const CHECK_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineStatus {
    pub machine_id: String,
    pub name: String,
    pub available: bool,
    /// Provider ids installed/available on the machine.
    pub providers: Vec<String>,
}

impl MachineStatus {
    pub fn unavailable(machine: &Machine) -> Self {
        Self {
            machine_id: machine.id.clone(),
            name: machine.name.clone(),
            available: false,
            providers: Vec::new(),
        }
    }
}

/// Check one machine in a bounded amount of time. Local is always reachable;
/// SSH hosts get a short BatchMode connection test.
pub fn check_machine(machine: &Machine, providers: &[Provider]) -> MachineStatus {
    let (tx, rx) = mpsc::channel();
    let m = machine.clone();
    let p = providers.to_vec();
    std::thread::spawn(move || {
        let _ = tx.send(check_inner(&m, &p));
    });
    match rx.recv_timeout(CHECK_TIMEOUT) {
        Ok(status) => status,
        Err(_) => MachineStatus::unavailable(machine),
    }
}

fn check_inner(machine: &Machine, providers: &[Provider]) -> MachineStatus {
    if machine.is_local() {
        return MachineStatus {
            machine_id: machine.id.clone(),
            name: machine.name.clone(),
            available: true,
            providers: local_providers(providers),
        };
    }
    let Some(ssh) = machine.ssh.as_ref() else {
        return MachineStatus::unavailable(machine);
    };
    let mut argv = fast_ssh_args(ssh);
    // A quiet, one-shot connection test.
    argv.push("true".to_string());
    let ok = Command::new(&argv[0])
        .args(&argv[1..])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !ok {
        return MachineStatus::unavailable(machine);
    }
    MachineStatus {
        machine_id: machine.id.clone(),
        name: machine.name.clone(),
        available: true,
        providers: remote_providers(ssh, providers),
    }
}

/// Provider ids whose CLI is installed on this machine (for Connect devices).
pub fn local_provider_ids(providers: &[Provider]) -> Vec<String> {
    providers
        .iter()
        .filter(|p| p.is_cli())
        .filter(|p| {
            p.command
                .as_ref()
                .and_then(|c| c.first())
                .is_some_and(|exe| command_exists(exe))
        })
        .map(|p| p.id.clone())
        .collect()
}

/// Fast, non-interactive ssh args for environment checks.
fn fast_ssh_args(ssh: &crate::models::SshTarget) -> Vec<String> {
    let mut argv = ssh_args(ssh); // ["ssh", "-p", …, "user@host"]
    // Insert options right after the program name.
    argv.splice(
        1..1,
        [
            "-o".to_string(),
            "BatchMode=yes".to_string(),
            "-o".to_string(),
            "ConnectTimeout=5".to_string(),
        ],
    );
    argv
}

fn local_providers(providers: &[Provider]) -> Vec<String> {
    providers
        .iter()
        .filter(|p| p.is_cli())
        .filter(|p| {
            p.command
                .as_ref()
                .and_then(|c| c.first())
                .is_some_and(|exe| command_exists(exe))
        })
        .map(|p| p.id.clone())
        .collect()
}

fn remote_providers(
    ssh: &crate::models::SshTarget,
    providers: &[Provider],
) -> Vec<String> {
    let exes: Vec<&str> = providers
        .iter()
        .filter(|p| p.is_cli())
        .filter_map(|p| p.command.as_ref().and_then(|c| c.first()).map(String::as_str))
        .collect();
    if exes.is_empty() {
        return Vec::new();
    }
    let mut script = String::from("for c in");
    for exe in &exes {
        script.push(' ');
        script.push_str(exe);
    }
    script.push_str("; do command -v \"$c\" >/dev/null 2>&1 && echo \"$c\"; done");
    let mut argv = fast_ssh_args(ssh);
    argv.push(script);
    let out = match Command::new(&argv[0]).args(&argv[1..]).output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_string(),
        _ => return Vec::new(),
    };
    providers
        .iter()
        .filter(|p| p.is_cli())
        .filter(|p| {
            p.command
                .as_ref()
                .and_then(|c| c.first())
                .is_some_and(|exe| out.lines().any(|l| l.trim() == exe))
        })
        .map(|p| p.id.clone())
        .collect()
}

fn command_exists(exe: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {exe} >/dev/null 2>&1")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Check all machines in parallel, returning statuses in config order.
pub fn check_all(machines: &[Machine], providers: &[Provider]) -> Vec<MachineStatus> {
    use std::sync::Arc;
    let machines = Arc::new(machines.to_vec());
    let providers = Arc::new(providers.to_vec());
    let mut handles = Vec::new();
    for i in 0..machines.len() {
        let m = Arc::clone(&machines);
        let p = Arc::clone(&providers);
        handles.push(std::thread::spawn(move || check_machine(&m[i], &p)));
    }
    handles
        .into_iter()
        .map(|h| h.join().unwrap_or_else(|_| MachineStatus {
            machine_id: String::new(),
            name: String::new(),
            available: false,
            providers: Vec::new(),
        }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine() -> Machine {
        Machine {
            id: "local".into(),
            name: "Local".into(),
            ssh: None,
        }
    }

    #[test]
    fn local_machine_is_available() {
        let status = check_machine(&machine(), &[]);
        assert!(status.available);
        assert_eq!(status.machine_id, "local");
    }

    #[test]
    fn local_detects_installed_cli_providers() {
        let providers = vec![Provider {
            id: "opencode".into(),
            name: "OpenCode".into(),
            kind: crate::models::ProviderKind::Cli,
            command: Some(vec!["opencode".into()]),
            env: vec![],
            api: None,
        }];
        let status = check_machine(&machine(), &providers);
        assert!(status.available);
        assert!(status.providers.contains(&"opencode".to_string()));
    }

    #[test]
    fn fast_ssh_args_start_with_ssh_program() {
        let ssh = crate::models::SshTarget {
            host: "h".into(),
            port: 7264,
            user: Some("u".into()),
            identity: None,
        };
        let argv = fast_ssh_args(&ssh);
        assert_eq!(argv[0], "ssh");
        assert!(argv.iter().any(|a| a == "BatchMode=yes"));
        assert!(argv.iter().any(|a| a == "-p"));
    }

    #[test]
    #[ignore = "requires scraping SSH host to be reachable"]
    fn live_ssh_host_is_reported_online() {
        // Local scratch host from the user's config — must be reachable.
        let ssh = crate::models::SshTarget {
            host: "5.75.147.151".into(),
            port: 7264,
            user: Some("souhaib".into()),
            identity: None,
        };
        let machine = Machine {
            id: "scraping".into(),
            name: "scraping".into(),
            ssh: Some(ssh),
        };
        let status = check_machine(&machine, &[]);
        assert!(status.available, "scraping should be online: {status:?}");
    }

    #[test]
    fn check_all_keeps_config_order() {
        let machines = vec![machine()];
        let out = check_all(&machines, &[]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].machine_id, "local");
    }
}
