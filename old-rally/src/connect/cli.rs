//! CLI helpers for `rally connect ...`.

use anyhow::{anyhow, Result};

use crate::connect::client;
use crate::connect::config::ConnectConfig;
use crate::connect::crypto::Keypair;
use crate::connect::identity;
use crate::connect::protocol::{Device, Frame, TaskFrame};

/// `rally connect setup --relay URL [--name NAME]`
pub fn setup(relay: &str, name: &str) -> Result<()> {
    let id = identity::github_identity()?;
    let keypair = Keypair::generate();
    let host = std::env::var("HOSTNAME").unwrap_or_else(|_| "host".to_string());
    let nonce = rand::random::<u32>();
    // Report which agent CLIs are installed here so other devices can see.
    let harnesses = crate::environment::local_provider_ids(&crate::config::Rally::load()?.providers);
    let device = Device {
        id: format!("{}-{}-{:08x}", id.account().replace(':', "-"), host, nonce),
        name: name.to_string(),
        public_key: keypair.public_b64(),
        harnesses,
        last_seen: 0,
    };
    let token = client::register(relay, &id.account(), device.clone())?;
    let config = ConnectConfig {
        relay: relay.to_string(),
        account: id.account(),
        device,
        secret: base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            keypair.secret_bytes(),
        ),
        token,
    };
    config.save()?;
    println!("signed in as {} ({})", id.login, id.account());
    println!("device: {} ({})", config.device.name, config.device.id);
    println!("config: {}", ConnectConfig::path().display());
    Ok(())
}

/// `rally connect devices`
pub fn list_devices() -> Result<()> {
    let config = ConnectConfig::load()?.ok_or_else(|| anyhow!("run `rally connect setup` first"))?;
    for d in client::devices(&config.relay, &config.token)? {
        let marker = if d.id == config.device.id { "*" } else { " " };
        println!("{marker} {:<20} {}", d.name, d.id);
    }
    Ok(())
}

/// `rally connect launch <device-id-or-name> <prompt> [--model M]`
pub fn launch(target: &str, prompt: &str, model: Option<&str>) -> Result<()> {
    let config = ConnectConfig::load()?.ok_or_else(|| anyhow!("run `rally connect setup` first"))?;
    let keypair = config.keypair()?;
    let devices = client::devices(&config.relay, &config.token)?;
    let recipient = devices
        .iter()
        .find(|d| d.id == target || d.name == target)
        .ok_or_else(|| anyhow!("device not found: {target}"))?;
    let id = format!("task-{}", std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis());
    let task = TaskFrame::Start {
        id: id.clone(),
        prompt: prompt.to_string(),
        provider: "opencode".to_string(),
        model: model.map(str::to_string),
    };
    let plain = serde_json::to_vec(&task)?;
    let ciphertext = keypair.encrypt(&recipient.public_key, &plain)?;
    client::send_frame(&config.relay, &Frame {
        from: config.device.id.clone(),
        to: recipient.id.clone(),
        ciphertext,
    })?;
    println!("launched {id} on {}", recipient.name);
    Ok(())
}

/// `rally connect poll` — print frames addressed to this device (debug).
pub fn poll() -> Result<()> {
    let config = ConnectConfig::load()?.ok_or_else(|| anyhow!("run `rally connect setup` first"))?;
    let keypair = config.keypair()?;
    let devices = client::devices(&config.relay, &config.token)?;
    for frame in client::poll_frames(&config.relay, &config.token, &config.device.id)? {
        let sender = devices.iter().find(|d| d.id == frame.from);
        if let Some(sender) = sender {
            if let Ok(plain) = keypair.decrypt(&sender.public_key, &frame.ciphertext) {
                if let Ok(task) = serde_json::from_slice::<TaskFrame>(&plain) {
                    match task {
                        TaskFrame::Chunk { text, .. } => print!("{text}"),
                        TaskFrame::Done { ok, .. } => println!("\n[done: {ok}]"),
                        TaskFrame::Start { id, prompt, .. } => println!("[start {id}] {prompt}"),
                    }
                }
            }
        }
    }
    Ok(())
}
