//! rally — one fast app for all your coding agents.

use anyhow::Result;
use rally::app::App;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("rally — one fast app for all your coding agents\n");
        println!("  (none)       start the TUI");
        println!("  --list       list sessions");
        println!("  --providers  list providers");
        println!("  --machines   list machines");
        println!("  --version    print version");
        return Ok(());
    }
    if args.iter().any(|a| a == "--version") {
        println!("rally {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    match args.first().map(String::as_str) {
        Some("--list") => {
            let rally = rally::config::Rally::load()?;
            for spec in &rally.sessions {
                let machine = rally
                    .machines
                    .iter()
                    .find(|m| m.id == spec.machine_id)
                    .map(|m| m.name.clone())
                    .unwrap_or_else(|| spec.machine_id.clone());
                println!(
                    "[{:?}] {:<16} {:<16} {:<10} {:<10}",
                    spec.kind, spec.id, spec.name, spec.provider_id, machine
                );
            }
            Ok(())
        }
        Some("--providers") => {
            let rally = rally::config::Rally::load()?;
            for p in &rally.providers {
                let target = match &p.command {
                    Some(c) => c.join(" "),
                    None => format!(
                        "{}/{}",
                        p.api.as_ref().map(|a| a.base_url.as_str()).unwrap_or(""),
                        p.api.as_ref().map(|a| a.model.as_str()).unwrap_or("")
                    ),
                };
                println!("{:<12} {:<16} {target}", p.id, p.name);
            }
            Ok(())
        }
        Some("--machines") => {
            let rally = rally::config::Rally::load()?;
            for m in &rally.machines {
                match &m.ssh {
                    Some(ssh) => println!(
                        "{:<16} ssh {}@{}:{}",
                        m.name,
                        ssh.user.as_deref().unwrap_or(""),
                        ssh.host,
                        ssh.port
                    ),
                    None => println!("{:<16} local", m.name),
                }
            }
            Ok(())
        }
        Some("api-relay") => {
            let mut base_url = None;
            let mut model = None;
            let mut key_env = None;
            let mut it = args.iter().skip(1);
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--base-url" => base_url = it.next().cloned(),
                    "--model" => model = it.next().cloned(),
                    "--key-env" => key_env = it.next().cloned(),
                    _ => {}
                }
            }
            match (base_url, model, key_env) {
                (Some(b), Some(m), Some(k)) => rally::api::run_api_relay(b, m, k),
                _ => {
                    eprintln!("usage: rally api-relay --base-url <url> --model <model> --key-env <VAR>");
                    Ok(())
                }
            }
        }
        _ => {
            let mut app = App::new()?;
            app.begin_login();
            rally::tui::run(app)
        }
    }
}
