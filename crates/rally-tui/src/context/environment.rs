//! Environment model: local + SSH machines from ~/.ssh/config.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub ssh_host: Option<String>,
}

pub fn local_machine() -> Machine {
    Machine {
        id: "local".to_string(),
        name: "Local".to_string(),
        ssh_host: None,
    }
}

/// Parse `Host` blocks. Wildcards and tokens containing `*` are skipped.
pub fn parse_ssh_config(text: &str) -> Vec<Machine> {
    let mut machines = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("Host ") else {
            continue;
        };
        for token in rest.split_whitespace() {
            if token.contains('*') {
                continue;
            }
            let id = token.to_string();
            machines.push(Machine {
                name: id.clone(),
                id,
                ssh_host: Some(token.to_string()),
            });
        }
    }
    machines
}

#[derive(Debug, Clone, Default)]
pub struct EnvironmentContext {
    pub machines: Vec<Machine>,
    pub active: Option<String>,
}

impl EnvironmentContext {
    pub fn load() -> Self {
        let mut machines = vec![local_machine()];
        if let Some(home) = dirs::home_dir() {
            if let Ok(text) = std::fs::read_to_string(home.join(".ssh/config")) {
                for m in parse_ssh_config(&text) {
                    if !machines.iter().any(|x| x.id == m.id) {
                        machines.push(m);
                    }
                }
            }
        }
        Self {
            machines,
            active: Some("local".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ssh_config_skips_wildcards() {
        let text = "Host *\n  User x\nHost scrap scraping\n  HostName 1.2.3.4\nHost *.foo\n";
        let machines = parse_ssh_config(text);
        assert_eq!(machines.len(), 2);
        assert_eq!(machines[0].id, "scrap");
        assert_eq!(machines[1].id, "scraping");
    }

    #[test]
    fn local_machine_always_present() {
        let ctx = EnvironmentContext::default();
        // default() is empty by design; load() seeds local. Both must be safe.
        let loaded = EnvironmentContext::load();
        assert_eq!(loaded.machines.first().unwrap().id, "local");
        assert!(ctx.machines.is_empty());
    }
}
