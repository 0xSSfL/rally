//! `.connect.json`-adjacent machine table: how to reach a Connect device.
//!
//! The relay tells us *which* machines exist and whether they are online, but
//! it carries no address (by design — frames are forwarded, not dialed). To
//! enter rally *on* a machine we need to know how to reach it, so the login
//! screen joins the relay's device list with this table:
//!
//! ```json
//! { "machines": [
//!     { "name": "laptop",  "ssh": "laptop" },
//!     { "name": "scraper", "url": "http://10.0.0.4:4096", "password": "..." }
//! ] }
//! ```
//!
//! `ssh` entries are reached by running `rally serve` over SSH and forwarding
//! its port; `url` entries are used as-is. A device with neither still shows on
//! the login screen (it can run relay tasks) but cannot be entered.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

pub const FILE: &str = "machines.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    /// Matches the relay device name (case-insensitive), or the SSH host.
    pub name: String,
    /// SSH alias/host to run `rally serve` on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<String>,
    /// A `rally serve` already listening here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Basic-auth password for `url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}

impl Machine {
    /// How this machine is entered, if it can be.
    pub fn target(&self) -> Option<Target<'_>> {
        match (&self.url, &self.ssh) {
            (Some(url), _) => Some(Target::Url { url, password: self.password.as_deref() }),
            (None, Some(ssh)) => Some(Target::Ssh(ssh)),
            (None, None) => None,
        }
    }
}

/// Where picking a machine takes you.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target<'a> {
    Url { url: &'a str, password: Option<&'a str> },
    Ssh(&'a str),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Machines {
    #[serde(default)]
    pub machines: Vec<Machine>,
}

impl Machines {
    pub fn path_in(dir: &Path) -> PathBuf {
        dir.join(FILE)
    }

    pub fn load_from(dir: &Path) -> Result<Self> {
        let path = Self::path_in(dir);
        if !path.exists() {
            return Ok(Self::default());
        }
        Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
    }

    /// The entry for a relay device name (case-insensitive), else by SSH host.
    pub fn find(&self, device: &str) -> Option<&Machine> {
        let wanted = device.to_ascii_lowercase();
        self.machines.iter().find(|m| {
            m.name.to_ascii_lowercase() == wanted || m.ssh.as_ref().is_some_and(|s| s.to_ascii_lowercase() == wanted)
        })
    }

    pub fn upsert(&mut self, machine: Machine) {
        match self.machines.iter_mut().find(|m| m.name.eq_ignore_ascii_case(&machine.name)) {
            Some(slot) => *slot = machine,
            None => self.machines.push(machine),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machines() -> Machines {
        Machines {
            machines: vec![
                Machine { name: "Laptop".into(), ssh: Some("laptop".into()), url: None, password: None },
                Machine {
                    name: "scraper".into(),
                    ssh: None,
                    url: Some("http://10.0.0.4:4096".into()),
                    password: Some("pw".into())
                },
                Machine { name: "idle".into(), ssh: None, url: None, password: None },
            ],
        }
    }

    #[test]
    fn missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Machines::load_from(dir.path()).unwrap().machines.is_empty());
    }

    #[test]
    fn save_load_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let text = serde_json::to_string_pretty(&machines()).unwrap();
        std::fs::write(Machines::path_in(dir.path()), text).unwrap();
        let back = Machines::load_from(dir.path()).unwrap();
        assert_eq!(back.machines.len(), 3);
        assert_eq!(back.machines[1].url.as_deref(), Some("http://10.0.0.4:4096"));
    }

    #[test]
    fn lookup_is_case_insensitive_by_name_or_host() {
        let m = machines();
        assert_eq!(m.find("laptop").unwrap().name, "Laptop");
        assert_eq!(m.find("LAPTOP").unwrap().ssh.as_deref(), Some("laptop"));
        assert!(m.find("nope").is_none());
    }

    #[test]
    fn url_wins_over_ssh() {
        let mut m = machines();
        m.machines[0].url = Some("http://x:1".into());
        assert!(matches!(m.find("laptop").unwrap().target(), Some(Target::Url { url: "http://x:1", .. })));
    }

    #[test]
    fn a_machine_without_address_has_no_target() {
        assert!(machines().find("idle").unwrap().target().is_none());
    }
}
