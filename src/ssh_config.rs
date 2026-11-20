//! Parse `~/.ssh/config` to seed the machine list.

use crate::models::{Machine, SshTarget};

/// One parsed block of the ssh config.
#[derive(Debug, Clone, Default)]
pub struct SshBlock {
    pub hosts: Vec<String>,
    pub hostname: String,
    pub port: u16,
    pub user: Option<String>,
    pub identity: Option<String>,
}

/// Parse an ssh_config file. Comments (`#`) and blank lines are skipped;
/// `Host`, `HostName`, `Port`, `User` and `IdentityFile` are collected
/// (only the first occurrence of each is kept, like ssh does).
pub fn parse_ssh_config(text: &str) -> Vec<SshBlock> {
    let mut blocks: Vec<SshBlock> = Vec::new();
    let mut current: Option<SshBlock> = None;

    for raw_line in text.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (key, value) = match line.split_once(char::is_whitespace) {
            Some((k, v)) => (k.to_ascii_lowercase(), v.trim().to_string()),
            None => continue,
        };
        match key.as_str() {
            "host" => {
                if let Some(block) = current.take() {
                    blocks.push(block);
                }
                current = Some(SshBlock {
                    hosts: value.split_whitespace().map(str::to_string).collect(),
                    ..SshBlock::default()
                });
            }
            "hostname" => {
                if let Some(block) = current.as_mut() {
                    if block.hostname.is_empty() {
                        block.hostname = value;
                    }
                }
            }
            "port" => {
                if let Some(block) = current.as_mut() {
                    block.port = value.parse().unwrap_or(22);
                }
            }
            "user" => {
                if let Some(block) = current.as_mut() {
                    if block.user.is_none() {
                        block.user = Some(value);
                    }
                }
            }
            "identityfile" => {
                if let Some(block) = current.as_mut() {
                    if block.identity.is_none() {
                        block.identity = Some(value.trim_matches('"').to_string());
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(block) = current {
        blocks.push(block);
    }
    blocks
}

/// Turn parsed ssh blocks into machines. Blocks that resolve to a real host
/// name and a real alias get their own machine; wildcard aliases are skipped.
pub fn machines_from_blocks(blocks: Vec<SshBlock>) -> Vec<Machine> {
    let mut out: Vec<Machine> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for block in blocks {
        if block.hostname.is_empty() {
            continue;
        }
        let Some(id) = block
            .hosts
            .iter()
            .find(|h| !h.contains('*') && !h.contains('!'))
        else {
            continue;
        };
        let key = format!(
            "{}:{}:{}:{}",
            block.hostname,
            block.port,
            block.user.as_deref().unwrap_or(""),
            block.identity.as_deref().unwrap_or("")
        );
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push(Machine {
            id: id.clone(),
            name: id.clone(),
            ssh: Some(SshTarget {
                host: block.hostname.clone(),
                port: block.port,
                user: block.user.clone(),
                identity: block.identity.clone(),
            }),
        });
    }
    out
}
