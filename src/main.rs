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
        Some("relay") => {
            let port = args
                .iter()
                .position(|a| a == "--port")
                .and_then(|i| args.get(i + 1))
                .and_then(|p| p.parse::<u16>().ok())
                .unwrap_or(7788);
            rally::connect::relay::run(port)
        }
        Some("connect-identity") => {
            let id = rally::connect::identity::github_identity()?;
            println!("{} {}", id.login, id.account());
            Ok(())
        }
        Some("serve") => {
            let relay = args
                .iter()
                .position(|a| a == "--relay")
                .and_then(|i| args.get(i + 1))
                .map(String::as_str)
                .unwrap_or("http://127.0.0.1:7788");
            let name = args
                .iter()
                .position(|a| a == "--name")
                .and_then(|i| args.get(i + 1))
                .map(String::as_str)
                .unwrap_or("server");
            rally::connect::serve::run(relay, name)
        }
        Some("connect") => {
            use rally::connect::cli;
            let sub = args.get(1).map(String::as_str).unwrap_or("");
            let flag = |k: &str| -> Option<&str> {
                args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).map(String::as_str)
            };
            match sub {
                "setup" => cli::setup(
                    flag("--relay").unwrap_or("http://127.0.0.1:7788"),
                    flag("--name").unwrap_or("laptop"),
                ),
                "devices" => cli::list_devices(),
                "launch" => {
                    let target = args.get(2).ok_or_else(|| anyhow::anyhow!("usage: rally connect launch <device> <prompt>"))?;
                    let prompt = args.get(3).ok_or_else(|| anyhow::anyhow!("missing prompt"))?;
                    cli::launch(target, prompt, flag("--model"))
                }
                "poll" => cli::poll(),
                _ => {
                    eprintln!("usage: rally connect setup|devices|launch|poll");
                    Ok(())
                }
            }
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
